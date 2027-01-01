import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useRecentTrades } from "./CryptoView";
import { liveBars } from "./FxView";

afterEach(() => vi.unstubAllGlobals());
class Push extends EventTarget {
  static source: Push;
  constructor() { super(); Push.source = this; }
  close() {}
}

it("keeps each traded minute after the last imported bar, leaving untraded minutes empty", async () => {
  vi.stubGlobal("EventSource", Push);
  const m = 60_000, t0 = Date.UTC(2026, 0, 1), symbol = "BTC_JPY";
  const { result, unmount } = renderHook(() => useRecentTrades(symbol, true));
  try {
    const slots = [1, 2, 4, 5, 6, 7, 8, 9, 10];
    const trades = slots.map(n => [t0 + n * m + 1200, "BUY", 100 + n, 1]);
    act(() => { Push.source.dispatchEvent(new MessageEvent("snapshot", {data: JSON.stringify({symbol, seq: trades.length, writing: true, trades})})); });
    await waitFor(() => expect(result.current.quote?.seen).toHaveLength(slots.length));
    const q = result.current.quote!;
    const base = {o: 100, h: 100, l: 100, c: 100};
    const actual = liveBars(q, t0, m, base, "mid").map(b => b.at);
    console.log("ticks:", q.seen.length, "expected slots:", slots.join(","), "actual slots:", actual.join(","));
    expect(actual).toEqual(slots);
  } finally { unmount(); }
});
