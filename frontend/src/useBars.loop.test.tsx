import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import { useBars, type BarsRead } from "./FxView";
import { KEEP } from "./fxViewLogic";

const MINUTE = 60_000, DAY = 1440 * MINUTE;
const T = Date.UTC(2026, 11, 1, 8, 10);

/**
 * A Service with a bar every minute (every day, as a crypto symbol's) that sends the newest 5000 of a longer span, cut. It stops answering
 * after 200 reads, so a chart that reads without end ends the test instead of hanging it.
 */
function service(everyDay = true) {
  const asks: [number, number][] = [];
  const read: BarsRead = async (_p, _f, from, to) => {
    asks.push([from, to]);
    if (asks.length > 200) return new Promise(() => {});
    let t: number[] = [];
    for (let x = Math.ceil(from / MINUTE) * MINUTE; x < to; x += MINUTE) if (everyDay || ![0, 6].includes(new Date(x).getUTCDay())) t.push(x);
    const truncated = t.length > 5000;
    if (truncated) t = t.slice(-5000);
    const c = t.map(() => 1);
    return { t, bid: [c, c, c, c], ask: [c, c, c, c], truncated, elapsed_ms: 1 } as never;
  };
  return { read, asks };
}

/**
 * 2026-12-22 本番 /crypto: 1分 picked on a span of weeks read the bars about 10 times a second (818 reads in 67 s) until
 * the screen was left. The span needs more bars than a frame keeps (KEEP): each read before the left edge was dropped again by the trim, the
 * edge stayed where it was, and the read was asked again.
 */
it.each([["a crypto symbol (every day)", true], ["a currency pair (weekdays)", false]])("reads a span of minutes wider than what is kept a few times, not without end: %s", async (_name, everyDay) => {
  const s = service(everyDay);
  renderHook(() => useBars(everyDay ? "BTC_JPY" : "USD_JPY", "m1", { from: T - 20 * DAY, to: T }, T - 120 * DAY, T, s.read, false));
  await act(async () => { await new Promise(r => setTimeout(r, 1000)); });
  expect(s.asks.length).toBeLessThan(20);
});

/**
 *: 1分 on a span of a month (more bars than a frame keeps) read ahead 7 to 8 times, each cut to 5,000 bars, and about half of what
 * came was dropped again. The reads stop once the frame keeps as many as it can: the same bars are shown (KEEP), in fewer reads.
 */
it.each([["a crypto symbol (every day)", true], ["a currency pair (weekdays)", false]])("stops reading ahead once a span of a month of minutes fills what is kept: %s", async (_name, everyDay) => {
  const s = service(everyDay);
  const { result } = renderHook(() => useBars(everyDay ? "BTC_JPY" : "USD_JPY", "m1", { from: T - 30 * DAY, to: T }, T - 400 * DAY, T, s.read, false));
  for (let i = 0; i < 20; i++) await act(async () => { await new Promise(r => setTimeout(r, 50)); });
  expect(result.current.kept!.t.length).toBe(KEEP);
  expect(s.asks.length).toBe(4);
});
