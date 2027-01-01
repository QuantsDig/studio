import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { CryptoTrade } from "./api";
import { addTrades, applyPush, emptyHeld, liveOf, mergeBefore, MINUTES_KEPT, RECENT_KEPT, TAPE } from "./cryptoStream";
import { liveBars } from "./FxView";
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
  // The trades are shown from the push; the files are read once, for the minutes before the first snapshot's trades (not again for a reconnect that lost nothing).
  expect(asked).toEqual(["/api/crypto/live/BTC_JPY/1"]);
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
    expect(asked).toEqual(["/api/crypto/live/BTC_JPY/1"]);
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


const M = 60_000, T0 = Date.UTC(2026, 0, 1);
const px = (t: number, price: number): CryptoTrade => [t, "BUY", price, 1];
const snap = (seq: number, trades: CryptoTrade[]) => ({ symbol: "BTC_JPY", writing: true, seq, trades });

it("makes each traded minute of the trades by their time (open: the earliest, close: the latest, a later arrival among equals closes), and leaves an untraded minute out", () => {
  const m = addTrades([], [px(T0 + 30_000, 105), px(T0 + 10_000, 100), px(T0 + 50_000, 90), px(T0 + 50_000, 95), px(T0 + 2 * M + 1, 7)]);
  expect(m.map(x => x.t)).toEqual([T0, T0 + 2 * M]);
  expect(m[0].bid).toEqual([100, 105, 90, 95]);
  expect(m[0].ask).toEqual(m[0].bid);
  expect([m[0].ticks, m[0].first, m[0].last, m[0].gap]).toEqual([4, T0 + 10_000, T0 + 50_000, false]);
  // A trade of a past minute received late joins it, and the minutes stay in time order; the minute made before is not changed under the chart.
  const before = m[0];
  const later = addTrades(m, [px(T0 + 59_000, 120), px(T0 + M + 5, 50)]);
  expect(later.map(x => x.t)).toEqual([T0, T0 + M, T0 + 2 * M]);
  expect(later[0].bid).toEqual([100, 120, 90, 120]);
  expect(before.bid).toEqual([100, 105, 90, 95]);
  // At most a day of minutes.
  const many = addTrades([], Array.from({ length: MINUTES_KEPT + 5 }, (_, i) => px(T0 + i * M, i)));
  expect(many).toHaveLength(MINUTES_KEPT);
  expect(many[0].t).toBe(T0 + 5 * M);
});

it("keeps the minutes through a snapshot that reaches back to what was applied, counts a trade once, and begins them again when the Service started again or trades were lost", () => {
  const trades = [px(T0 + 1_000, 1), px(T0 + 2_000, 2), px(T0 + M + 1_000, 3)];
  let h = applyPush(emptyHeld, "BTC_JPY", "snapshot", snap(3, trades));
  expect(h.minutes!.map(x => [x.t, x.ticks])).toEqual([[T0, 2], [T0 + M, 1]]);
  expect(h.origin).toBe(T0 + 1_000);
  // The first minute of a run may lack trades (what came before is read once); the others were seen whole.
  expect(h.minutes!.map(x => x.gap)).toEqual([true, false]);
  h = applyPush(h, "BTC_JPY", "trades", { symbol: "BTC_JPY", seq: 4, trades: [px(T0 + M + 2_000, 4)] });
  // A stream that came back: the snapshot repeats three trades and brings one more: only that one is counted.
  const back = applyPush(h, "BTC_JPY", "snapshot", snap(5, [trades[2], px(T0 + M + 2_000, 4), px(T0 + M + 3_000, 5)]));
  expect(back.minutes!.map(x => [x.t, x.ticks, x.bid[3]])).toEqual([[T0, 2, 2], [T0 + M, 3, 5]]);
  expect(back.origin).toBe(h.origin);
  // The Service started again (the number is lower): the minutes are those of the snapshot.
  const restarted = applyPush(back, "BTC_JPY", "snapshot", snap(2, [px(T0 + 5 * M, 9), px(T0 + 5 * M + 1, 8)]));
  expect(restarted.minutes!.map(x => [x.t, x.ticks])).toEqual([[T0 + 5 * M, 2]]);
  expect(restarted.origin).toBe(T0 + 5 * M);
  // Trades lost past what the Service keeps (the snapshot's first number is past the last applied): begun again, so the files fill the hole.
  const lost = applyPush(back, "BTC_JPY", "snapshot", snap(40, [px(T0 + 9 * M, 1), px(T0 + 9 * M + 5, 2)]));
  expect(lost.minutes!.map(x => x.t)).toEqual([T0 + 9 * M]);
  expect(lost.origin).toBe(T0 + 9 * M);
  // Written down no more: the minutes go, and the next snapshot begins them.
  const off = applyPush(back, "BTC_JPY", "writing", { symbol: "BTC_JPY", writing: false });
  expect(off.minutes).toBeUndefined();
  expect(applyPush(off, "BTC_JPY", "snapshot", snap(6, [px(T0 + 7 * M, 3)])).minutes!.map(x => x.t)).toEqual([T0 + 7 * M]);
});

it("puts the minutes the Service made of the earlier trades under the page's own, joining the minute the cut falls in, and marks them as possibly short of trades", () => {
  const own = addTrades([], [px(T0 + 30_000, 105), px(T0 + 40_000, 103), px(T0 + M + 5_000, 110)]);
  const door = [
    { t: T0 - M, bid: [90, 91, 89, 91], ask: [90, 91, 89, 91], ticks: 3, first: T0 - M + 1, last: T0 - M + 9, gap: true },
    { t: T0, bid: [100, 107, 99, 100], ask: [100, 107, 99, 100], ticks: 2, first: T0 + 1_000, last: T0 + 20_000, gap: true },
  ] as Parameters<typeof mergeBefore>[1];
  const merged = mergeBefore(own, door);
  expect(merged.map(x => x.t)).toEqual([T0 - M, T0, T0 + M]);
  // The minute the cut is in: the open of the earlier trades, the extremes of both, the close of the later ones, the counts added.
  expect(merged[1].bid).toEqual([100, 107, 99, 103]);
  expect([merged[1].ticks, merged[1].first, merged[1].last]).toEqual([4, T0 + 1_000, T0 + 40_000]);
  expect(merged.map(x => x.gap)).toEqual([true, true, false]);
  // A minute the page holds and the Service does not is the page's.
  expect(merged[2]).toBe(own[1]);
});

it("is a live minute set for the chart: the minute of the newest trade is the one being made, and a minute after the last taken in only is drawn", () => {
  const h = applyPush(emptyHeld, "BTC_JPY", "snapshot", snap(4, [px(T0 + 1_000, 1), px(T0 + M + 1_000, 2), px(T0 + 3 * M + 1_000, 3), px(T0 + 3 * M + 9_000, 4)]));
  const live = liveOf("BTC_JPY", h.minutes, h.seen)!;
  expect(live.current?.t).toBe(T0 + 3 * M);
  expect(live.bars.map(x => x.t)).toEqual([T0, T0 + M]);
  expect(live.as_of).toBe(T0 + 3 * M + 9_000);
  expect(liveOf("BTC_JPY", [], [])).toBeUndefined();
  // Drawn from the last minute taken in (T0 - M's bar): the minutes after it, each at its own place, the untraded minute left empty.
  const q = { now: h.seen.at(-1)!, seen: h.seen, live };
  const base = { o: 1, h: 1, l: 1, c: 1 };
  expect(liveBars(q, T0 - M, M, base, "mid", T0 - M).map(b => [b.at, b.forming])).toEqual([[1, false], [2, false], [4, true]]);
  // The minutes the held bars have caught up to are not drawn twice.
  expect(liveBars(q, T0 + M, M, base, "mid", T0 + M).map(b => b.at)).toEqual([2]);
});
