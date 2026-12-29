import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { CryptoTrade } from "./api";
import { applyPush, emptyHeld, RECENT_KEPT, TAPE } from "./cryptoStream";
import { STREAM_QUIET_MS, useRecentTrades } from "./CryptoView";

afterEach(() => vi.unstubAllGlobals());

const trade = (t: number, price = 100): CryptoTrade => [t, "BUY", price, 0.1];

it("applies the pushed events: a snapshot replaces, trades add once and in time order, a stop clears, other symbols are not taken", () => {
  let h = applyPush(emptyHeld, "BTC_JPY", "snapshot", { symbol: "BTC_JPY", writing: true, seq: 3, trades: [trade(1, 1), trade(2, 2), trade(3, 3)] });
  expect(h.seen.map(q => q.bid)).toEqual([1, 2, 3]);
  expect(h.tape.map(r => r[2])).toEqual([3, 2, 1]);
  // After the snapshot: the trades after it, once (a number not past the held is not applied again).
  h = applyPush(h, "BTC_JPY", "trades", { symbol: "BTC_JPY", seq: 5, trades: [trade(5, 5), trade(4, 4)] });
  expect(h.seen.map(q => q.bid)).toEqual([1, 2, 3, 4, 5]);
  expect(h.seq).toBe(5);
  expect(applyPush(h, "BTC_JPY", "trades", { symbol: "BTC_JPY", seq: 5, trades: [trade(9, 9)] })).toBe(h);
  expect(applyPush(h, "BTC_JPY", "trades", { symbol: "ETH_JPY", seq: 9, trades: [trade(9, 9)] })).toBe(h);
  expect(applyPush(h, "BTC_JPY", "trades", null)).toBe(h);
  // A stream that came back: its snapshot replaces what was held (nothing repeated).
  const again = applyPush(h, "BTC_JPY", "snapshot", { symbol: "BTC_JPY", writing: true, seq: 7, trades: [trade(3, 3), trade(4, 4), trade(5, 5), trade(6, 6), trade(7, 7)] });
  expect(again.seen.map(q => q.bid)).toEqual([3, 4, 5, 6, 7]);
  // Written down no more: nothing is shown; the numbers go on.
  expect(applyPush(again, "BTC_JPY", "writing", { symbol: "BTC_JPY", writing: false })).toEqual({ seen: [], tape: [], writing: false, seq: 7 });
  expect(applyPush(again, "BTC_JPY", "snapshot", { symbol: "BTC_JPY", writing: false, seq: 8, trades: [] }).writing).toBe(false);
});

it("keeps the newest trades and lists the newest few", () => {
  const many = Array.from({ length: RECENT_KEPT + 10 }, (_, i) => trade(i, i));
  const h = applyPush(emptyHeld, "BTC_JPY", "snapshot", { symbol: "BTC_JPY", writing: true, seq: many.length, trades: many });
  expect(h.seen).toHaveLength(RECENT_KEPT);
  expect(h.seen.at(-1)!.bid).toBe(RECENT_KEPT + 9);
  expect(h.tape).toHaveLength(TAPE);
  expect(h.tape[0][2]).toBe(RECENT_KEPT + 9);
});

class FakeSource {
  static all: FakeSource[] = [];
  static get last() { return FakeSource.all[FakeSource.all.length - 1]; }
  listeners: Record<string, (e: MessageEvent) => void> = {};
  onopen?: () => void; onerror?: () => void; closed = false; readyState = 0;
  constructor(public url: string) { FakeSource.all.push(this); }
  addEventListener(type: string, f: (e: MessageEvent) => void) { this.listeners[type] = f; }
  close() { this.closed = true; this.readyState = 2; }
  open() { this.readyState = 1; this.onopen?.(); }
  send(type: string, data: unknown) { this.listeners[type]({ data: JSON.stringify(data) } as MessageEvent); }
}

it("shows the pushed trades at once without reading the files, follows a reconnect without repeats, and lets go of the stream when the symbol changes or the page goes", async () => {
  FakeSource.all = [];
  vi.stubGlobal("EventSource", FakeSource);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => { asked.push(url); return new Response("{}", { status: 200, headers: { "content-type": "application/json" } }); }));
  const { result, rerender, unmount } = renderHook(({ symbol }) => useRecentTrades(symbol, true), { initialProps: { symbol: "BTC_JPY" } });
  expect(FakeSource.last.url).toBe("/api/crypto/stream?symbols=BTC_JPY");
  const first = FakeSource.last;
  act(() => { first.open(); first.send("snapshot", { symbol: "BTC_JPY", writing: true, seq: 2, trades: [trade(1, 10), trade(2, 11)] }); });
  await waitFor(() => expect(result.current.quote?.now.bid).toBe(11));
  expect(result.current.way).toBe("push");
  expect(result.current.tape).toHaveLength(2);
  act(() => first.send("trades", { symbol: "BTC_JPY", seq: 3, trades: [trade(3, 12)] }));
  await waitFor(() => expect(result.current.quote?.now.bid).toBe(12));
  // The connection drops and comes back (the browser does it): the snapshot replaces, so the trades are not listed twice.
  act(() => { first.onerror!(); });
  expect(first.closed).toBe(false);
  act(() => first.send("snapshot", { symbol: "BTC_JPY", writing: true, seq: 4, trades: [trade(2, 11), trade(3, 12), trade(4, 13)] }));
  await waitFor(() => expect(result.current.quote?.now.bid).toBe(13));
  expect(result.current.quote!.seen.map(q => q.bid)).toEqual([11, 12, 13]);
  expect(result.current.tape.map(r => r[2])).toEqual([13, 12, 11]);
  // The writing down stopped at the screen: nothing is shown.
  act(() => first.send("writing", { symbol: "BTC_JPY", writing: false }));
  await waitFor(() => expect(result.current.writing).toBe(false));
  expect(result.current.quote).toBeUndefined();
  // Another symbol: the stream of the first is let go and one of the second opens.
  rerender({ symbol: "ETH_JPY" });
  expect(first.closed).toBe(true);
  expect(FakeSource.last.url).toBe("/api/crypto/stream?symbols=ETH_JPY");
  expect(result.current.way).toBe("none");
  const second = FakeSource.last;
  unmount();
  expect(second.closed).toBe(true);
  expect(asked).toEqual([]);
});

it("reads the trades every second when the stream never opens", async () => {
  FakeSource.all = [];
  vi.stubGlobal("EventSource", FakeSource);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    asked.push(url);
    return new Response(JSON.stringify({ pair: "BTC_JPY", writing: true, trades: [trade(1, 20)], next: { day: "2026-12-28", at: 10 }, cut: false, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const { result, unmount } = renderHook(() => useRecentTrades("BTC_JPY", true));
  act(() => { FakeSource.last.onerror!(); });
  expect(FakeSource.last.closed).toBe(true);
  await waitFor(() => expect(result.current.quote?.now.bid).toBe(20));
  expect(result.current.way).toBe("poll");
  expect(asked[0]).toBe("/api/crypto/ticks/recent/BTC_JPY");
  // A second error of the closed source does not start a second reader.
  act(() => { FakeSource.last.onerror!(); });
  expect(asked.filter(u => u.startsWith("/api/crypto/ticks/recent/"))).toHaveLength(1);
  unmount();
});

it("keeps the stream while only its ping comes, and reads instead and says so once nothing comes for a while", async () => {
  vi.useFakeTimers();
  try {
    FakeSource.all = [];
    vi.stubGlobal("EventSource", FakeSource);
    let answer: "ok" | "down" = "down";
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      asked.push(url);
      if (answer === "down") throw new TypeError("network");
      return new Response(JSON.stringify({ pair: "BTC_JPY", writing: true, trades: [trade(9, 31)], next: { day: "2026-12-28", at: 10 }, cut: false, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    }));
    const { result, unmount } = renderHook(() => useRecentTrades("BTC_JPY", true));
    const first = FakeSource.last;
    act(() => { first.open(); first.send("snapshot", { symbol: "BTC_JPY", writing: true, seq: 1, trades: [trade(1, 30)] }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.quote?.now.bid).toBe(30);
    // Few trades: only the ping, every 15 s. Not lost, and the stream is kept.
    for (let i = 0; i < 6; i++) { await act(async () => { await vi.advanceTimersByTimeAsync(15_000); first.send("ping", {}); }); }
    expect(first.closed).toBe(false);
    expect(result.current.lost).toBeFalsy();
    expect(result.current.way).toBe("push");
    expect(asked).toEqual([]);
    // Nothing at all (the Service stopped, the browser keeps trying again): the stream is let go, the reads begin, and with no answer it is said.
    await act(async () => { await vi.advanceTimersByTimeAsync(STREAM_QUIET_MS + 6000); });
    expect(first.closed).toBe(true);
    expect(result.current.lost).toBe(true);
    expect(asked.some(u => u.startsWith("/api/crypto/ticks/recent/BTC_JPY"))).toBe(true);
    expect(result.current.quote?.now.bid).toBe(30);
    // The Service answers again: the reads show the latest, and it is not said any more.
    answer = "ok";
    await act(async () => { await vi.advanceTimersByTimeAsync(3000); });
    expect(result.current.lost).toBe(false);
    expect(result.current.quote?.now.bid).toBe(31);
    expect(result.current.way).toBe("poll");
    unmount();
  } finally { vi.useRealTimers(); }
});

it("says the trades stopped when the reads fail twice in a row, and not for one failure", async () => {
  vi.useFakeTimers();
  try {
    vi.stubGlobal("EventSource", undefined);
    let fail = false;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (fail) throw new TypeError("network");
      return new Response(JSON.stringify({ pair: "BTC_JPY", writing: true, trades: [trade(1, 20)], next: { day: "2026-12-28", at: 10 }, cut: false, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    }));
    const { result, unmount } = renderHook(() => useRecentTrades("BTC_JPY", true));
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(result.current.quote?.now.bid).toBe(20);
    fail = true;
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(result.current.lost).toBeFalsy();
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(result.current.lost).toBe(true);
    fail = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(1100); });
    expect(result.current.lost).toBeFalsy();
    unmount();
  } finally { vi.useRealTimers(); }
});
