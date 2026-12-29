import { act, render, renderHook, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { RECENT, STREAM_QUIET_MS, applyEvent, useLives } from "./fxStream";

afterEach(() => vi.unstubAllGlobals());

const bar = (t: number, c = 150) => ({ t, bid: [c, c, c, c] as [number, number, number, number], ask: [c, c, c, c] as [number, number, number, number], ticks: 1, first: t, last: t, gap: false });

it("applies the pushed events: a snapshot replaces, live moves the minute being made, a bar is added once", () => {
  let l = applyEvent({}, "snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(120_000), bars: [bar(0)], last: null });
  l = applyEvent(l, "live", { pair: "USD_JPY", current: bar(120_000, 151), last: { bid: 151, ask: 151.002, t: 125_000, received: 125_100 } });
  expect(l.USD_JPY.current!.bid[3]).toBe(151);
  expect(l.USD_JPY.as_of).toBe(125_100);
  l = applyEvent(l, "bar", { pair: "USD_JPY", bar: bar(120_000, 151) });
  l = applyEvent(l, "bar", { pair: "USD_JPY", bar: bar(120_000, 151) });
  expect(l.USD_JPY.bars.map(b => b.t)).toEqual([0, 120_000]);
  expect(l.USD_JPY.current).toBeNull();
  // A pair first seen in a live event starts empty; odd data is ignored; the bars kept stay at RECENT.
  expect(applyEvent({}, "live", { pair: "EUR_JPY", current: bar(0) }).EUR_JPY.bars).toEqual([]);
  expect(applyEvent(l, "live", null)).toBe(l);
  let many = applyEvent({}, "snapshot", { pair: "X", provider: null, current: null, bars: Array.from({ length: RECENT }, (_, i) => bar(i * 60_000)), last: null });
  many = applyEvent(many, "bar", { pair: "X", bar: bar(RECENT * 60_000) });
  expect(many.X.bars).toHaveLength(RECENT);
  expect(many.X.bars[0].t).toBe(60_000);
});

class FakeSource {
  static last: FakeSource | undefined;
  listeners: Record<string, (e: MessageEvent) => void> = {};
  onopen?: () => void; onerror?: () => void; closed = false;
  constructor(public url: string) { FakeSource.last = this; }
  addEventListener(type: string, f: (e: MessageEvent) => void) { this.listeners[type] = f; }
  close() { this.closed = true; }
  send(type: string, data: unknown) { this.listeners[type]({ data: JSON.stringify(data) } as MessageEvent); }
}

function Show({ pairs }: { pairs: string }) {
  const s = useLives(pairs);
  return <p>{s.way}:{s.events}:{s.lives?.USD_JPY?.current?.bid[3] ?? "-"}</p>;
}

it("takes the pushed minutes when the stream opens, and reads every 2 s when it never opens", async () => {
  vi.stubGlobal("EventSource", FakeSource);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => { asked.push(url); return new Response(JSON.stringify({ pair: "USD_JPY", provider: "gmo-fx", current: bar(0, 149), bars: [], last: null }), { status: 200, headers: { "content-type": "application/json" } }); }));
  const { unmount } = render(<Show pairs="USD_JPY,EUR_JPY" />);
  expect(FakeSource.last!.url).toBe("/api/fx/stream?pairs=USD_JPY,EUR_JPY");
  act(() => { FakeSource.last!.onopen!(); FakeSource.last!.send("snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(0), bars: [], last: null }); FakeSource.last!.send("live", { pair: "USD_JPY", current: bar(0, 152) }); });
  expect(await screen.findByText("push:2:152")).toBeInTheDocument();
  expect(asked).toEqual([]);
  unmount();
  // An older Service without the stream: the source errs before opening, so the pairs are read instead.
  render(<Show pairs="USD_JPY" />);
  act(() => FakeSource.last!.onerror!());
  expect(FakeSource.last!.closed).toBe(true);
  expect(await screen.findByText("poll:0:149")).toBeInTheDocument();
  expect(asked).toContain("/api/fx/live/USD_JPY");
});

const liveBody = (c: number) => JSON.stringify({ pair: "USD_JPY", provider: "gmo-fx", current: bar(0, c), bars: [], last: null });
const json = { "content-type": "application/json" };

it("keeps the stream while only its ping comes, and reads instead and says the updates stopped once nothing comes for a while", async () => {
  vi.useFakeTimers();
  try {
    vi.stubGlobal("EventSource", FakeSource);
    let answer: "ok" | "down" = "down";
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      asked.push(url);
      if (answer === "down") throw new TypeError("network");
      return new Response(liveBody(153), { status: 200, headers: json });
    }));
    const { result, unmount } = renderHook(() => useLives("USD_JPY"));
    const first = FakeSource.last!;
    act(() => { first.onopen!(); first.send("snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(0, 150), bars: [], last: null }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.lives?.USD_JPY.current?.bid[3]).toBe(150);
    // A closed market: only the ping, every 15 s. Not lost, and the stream is kept.
    for (let i = 0; i < 6; i++) await act(async () => { await vi.advanceTimersByTimeAsync(15_000); first.send("ping", {}); });
    expect(first.closed).toBe(false);
    expect(result.current.lost).toBeFalsy();
    expect(result.current.way).toBe("push");
    expect(asked).toEqual([]);
    // Nothing at all (a relay cut, the Service gone): the stream is let go, the reads begin, and with no answer it is said; what was held stays.
    await act(async () => { await vi.advanceTimersByTimeAsync(STREAM_QUIET_MS + 6000); });
    expect(first.closed).toBe(true);
    expect(asked.some(u => u.startsWith("/api/fx/live/USD_JPY"))).toBe(true);
    expect(result.current.lost).toBe(true);
    expect(result.current.lives?.USD_JPY.current?.bid[3]).toBe(150);
    // The Service answers again: the latest is shown, and it is not said any more.
    answer = "ok";
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(result.current.lost).toBe(false);
    expect(result.current.lives?.USD_JPY.current?.bid[3]).toBe(153);
    expect(result.current.way).toBe("poll");
    unmount();
  } finally { vi.useRealTimers(); }
});

it("says the updates stopped when two reads in a row fail, not for one, and not when the stream comes back", async () => {
  vi.useFakeTimers();
  try {
    vi.stubGlobal("EventSource", FakeSource);
    let fail = false;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (fail) throw new TypeError("network");
      return new Response(liveBody(149), { status: 200, headers: json });
    }));
    const { result, unmount } = renderHook(() => useLives("USD_JPY"));
    // An older Service: the stream never opens, so the pairs are read.
    act(() => FakeSource.last!.onerror!());
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.way).toBe("poll");
    fail = true;
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(result.current.lost).toBeFalsy();
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(result.current.lost).toBe(true);
    expect(result.current.lives?.USD_JPY.current?.bid[3]).toBe(149);
    fail = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(2100); });
    expect(result.current.lost).toBe(false);
    unmount();
  } finally { vi.useRealTimers(); }
});

it("a stream that drops and comes back while the reads fail clears the note with its first event", async () => {
  vi.useFakeTimers();
  try {
    vi.stubGlobal("EventSource", FakeSource);
    vi.stubGlobal("fetch", vi.fn(async () => { throw new TypeError("network"); }));
    const { result, unmount } = renderHook(() => useLives("USD_JPY"));
    const source = FakeSource.last!;
    act(() => { source.onopen!(); source.send("snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(0, 150), bars: [], last: null }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    // The connection drops (the browser tries again by itself) and the reads fail meanwhile.
    act(() => source.onerror!());
    await act(async () => { await vi.advanceTimersByTimeAsync(4100); });
    expect(result.current.lost).toBe(true);
    act(() => source.send("snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(0, 151), bars: [], last: null }));
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.lost).toBe(false);
    expect(result.current.way).toBe("push");
    expect(result.current.lives?.USD_JPY.current?.bid[3]).toBe(151);
    unmount();
  } finally { vi.useRealTimers(); }
});
