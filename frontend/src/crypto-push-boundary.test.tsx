import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useRecentTrades } from "./CryptoView";
import { liveBars } from "./FxView";

// The push of the trades: a frame after it the page shows it, same-price prints and bursts are kept, and the minute before the
// one a trade falls in is kept while the minute bars taken in are behind (a trade a little before and one a little after the
// turn of the minute are two minutes, not one).
class Push extends EventTarget {
  static source: Push;
  constructor() { super(); Push.source = this; }
  close() {}
}
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

const symbol = "BTC_JPY", m = 60_000, t0 = Date.UTC(2026, 0, 1);
const last = { o: 100, h: 100, l: 100, c: 100 };
function withStream(check: (hook: { readonly current: ReturnType<typeof useRecentTrades> }) => void) {
  vi.useFakeTimers();
  vi.stubGlobal("EventSource", Push);
  const { result, unmount } = renderHook(() => useRecentTrades(symbol, true));
  try {
    send("snapshot", 0, []);
    frame();
    check(result);
  } finally { unmount(); }
}
function send(type: string, seq: number, trades: unknown[]) {
  act(() => { Push.source.dispatchEvent(new MessageEvent(type, { data: JSON.stringify({ symbol, seq, writing: true, trades }) })); });
}
function frame() { act(() => { vi.advanceTimersByTime(17); }); }
it("updates on a frame and keeps same-price prints and bursts without waiting for polling", () => withStream(r => {
  send("trades", 1, [[t0 + m + 100, "BUY", 101, 1]]);
  frame();
  expect(r.current.way).toBe("push");
  expect(r.current.quote?.now.bid).toBe(101);
  send("trades", 2, [[t0 + m + 104, "BUY", 101, 2]]);
  send("trades", 3, [[t0 + m + 107, "SELL", 99, 3]]);
  frame();
  expect(r.current.tape.map(t => t[3])).toEqual([3, 2, 1]);
  expect(r.current.quote?.now.bid).toBe(99);
  expect(liveBars(r.current.quote!, t0, m, last, "mid")[0]).toMatchObject({ at: 1, h: 101, l: 99, c: 99 });
}));
it("retains the previous traded minute on a new push while imports are behind", () => withStream(r => {
  send("trades", 1, [[t0 + 2 * m - 10, "BUY", 101, 1]]);
  frame();
  const slots = () => liveBars(r.current.quote!, t0, m, last, "mid").map(b => b.at);
  expect(slots()).toEqual([1]);
  send("trades", 2, [[t0 + 2 * m + 10, "SELL", 99, 2]]);
  frame();
  expect(r.current.quote?.seen).toHaveLength(2);
  expect(slots()).toEqual([1, 2]);
}));
