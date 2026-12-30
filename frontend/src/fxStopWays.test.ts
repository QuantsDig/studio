import { expect, it } from "vitest";
import { STOP_DEFAULTS, atrOf, finished, floor1, lastSwing, resolveStop, trailOf, type StopBars, type StopTerms } from "./fxStopWays";

const terms = (t: Partial<StopTerms>): StopTerms => ({ stopWay: "none", takeWay: "none", ...STOP_DEFAULTS, ...t } as StopTerms);
// 10 finished 1-minute bars of USD/JPY: BID lows falling to 149.80 at bar 4, then rising; ASK = BID + 0.004 (the middle's low is 0.002 over the BID's).
const lows = [150.2, 150.1, 150.0, 149.9, 149.8, 149.95, 150.05, 150.1, 150.2, 150.3];
const bid = [lows.map(l => l + 0.1), lows.map(l => l + 0.2), lows, lows.map(l => l + 0.15)];
const bars: StopBars = { t: lows.map((_, i) => i * 60_000), bid, ask: bid.map(c => c.map(v => v + 0.004)), frameLabel: "1分足", width: 60_000 };
const quote = { pair: "USD_JPY", bid: 150.4, ask: 150.404, t: 0 };

it("sets the stop below the low of the last N finished bars (the middle's lows, as the trial's m.low), as pips from the ASK now", () => {
  const r = resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2 }), "BUY", quote, bars, 0.01, 3);
  // The middle's low of the last 8 bars is 149.802; 2 pips under it is 149.782; from 150.404 that is 62.2 pips.
  expect(r.stopPips).toBe(62.2);
  expect(r.stopText).toContain("確定した直近8本（1分足）の安値の2pips下 149.782");
  // The bar still forming (its end after now) is not counted: with the last bar forming and lower, the stop stays.
  const forming: StopBars = { ...bars, bid: bars.bid.map((c, k) => k === 2 ? [...c.slice(0, 9), 149.0] : c), ask: bars.ask.map((c, k) => k === 2 ? [...c.slice(0, 9), 149.004] : c) };
  expect(resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2 }), "BUY", quote, forming, 0.01, 3, 9 * 60_000 + 30_000).stopPips).toBe(62.2);
  expect(finished(forming, 9 * 60_000 + 30_000).low).toHaveLength(9);
});

it("sets the stop under the last valley with k bars on each side (none counted before its right side is there)", () => {
  expect(lastSwing(lows, 2, true)).toEqual({ i: 4, v: 149.8 });
  expect(lastSwing(lows.slice(0, 6), 2, true)).toBeUndefined();
  const r = resolveStop(terms({ stopWay: "swing", swingK: 2, stopBuffer: 0 }), "BUY", quote, bars, 0.01, 3);
  // The middle's low there is 149.802: 60.2 pips under the ASK 150.404.
  expect(r.stopPips).toBe(60.2);
});

it("says so and sends nothing when the price is already past the level", () => {
  const r = resolveStop(terms({ stopWay: "low", stopBars: 3, stopBuffer: 0 }), "SELL", { ...quote, bid: 150.6, ask: 150.604 }, bars, 0.01, 3);
  // A sell's stop is over the middle's high of the last 3 bars (150.502); the BID now is 150.6, over it.
  expect(r.stopPips).toBeUndefined();
  expect(r.problem).toContain("上回って");
});

it("sets the stop at m times the ATR and the take at R times the stop's width", () => {
  const atr = atrOf(finished(bars, Date.now()), 5)!;
  expect(atr).toBeGreaterThan(0);
  const r = resolveStop(terms({ stopWay: "atr", atrBars: 5, atrMult: 2, takeWay: "r", takeR: 1.5 }), "BUY", quote, bars, 0.01, 3);
  expect(r.stopPips).toBe(Math.round(atr * 2 / 0.01 * 10) / 10);
  expect(r.takePips).toBe(Math.round(r.stopPips! * 1.5 * 10) / 10);
  expect(resolveStop(terms({ takeWay: "r" }), "BUY", quote, bars, 0.01, 3).problem).toContain("損切りが要ります");
});

it("keeps the fixed pips and asks for bars only for the ways that need them", () => {
  expect(resolveStop(terms({ stopWay: "pips", stopPips: 15, takeWay: "pips", takePips: 30 }), "BUY", quote, undefined, 0.01, 3)).toMatchObject({ stopPips: 15, takePips: 30 });
  expect(resolveStop(terms({ stopWay: "low" }), "BUY", quote, undefined, 0.01, 3).problem).toContain("足がまだ無い");
});

it("draws a buy's trailing line from the best price since the fill, only upward, and calls a close where a finished bar's close went under it", () => {
  // 1-minute bars: up to a high middle of 150.5 at bar 3, then a fall; the fill at 150.0 in bar 0.
  const hi = [150.1, 150.3, 150.4, 150.5, 150.45, 150.3, 150.2];
  const cl = [150.05, 150.25, 150.35, 150.45, 150.4, 150.35, 150.1];
  const col = (v: number[]) => v;
  const b: StopBars = { t: hi.map((_, i) => i * 60_000), bid: [col(cl), col(hi), cl.map(c => c - 0.1), col(cl)], ask: [col(cl), col(hi), cl.map(c => c - 0.1), col(cl)], frameLabel: "1分足", width: 60_000 };
  const tr = trailOf(terms({ trailWay: "pips", trailPips: 20 }), { position: "9", side: "BUY", opened_at: 10_000, avg_price: "150.0" }, b, 0.01, 7 * 60_000)!;
  // Bar 1 is judged against the fill less 20 pips (149.8); then the best high of the bars after the fill's bar: 150.3 → 150.1, … 150.5 → 150.3.
  expect(tr.line.map(p => Number(p.v.toFixed(3)))).toEqual([149.8, 150.1, 150.2, 150.3, 150.3, 150.3]);
  // Bar 6 closes at 150.1, under 150.3: the call, on that bar.
  expect(tr.crossed).toEqual({ t: 6 * 60_000, close: 150.1, level: expect.closeTo(150.3, 6) });
  expect(trailOf(terms({ trailWay: "none" }), { position: "9", side: "BUY", opened_at: 10_000, avg_price: "150.0" }, b, 0.01)).toBeUndefined();
  // A sell mirrors it: the line from the lowest low, only downward, crossed by a close above.
  const sell = trailOf(terms({ trailWay: "pips", trailPips: 20 }), { position: "8", side: "SELL", opened_at: 10_000, avg_price: "150.0" }, b, 0.01, 7 * 60_000)!;
  expect(sell.crossed?.t).toBe(60_000);
});

// A stop's width is cut down to the 0.1 pips step, never rounded up: the loss is not larger than the rule says.
it("cuts a stop's width down to 0.1 pips (62.27 → 62.2, not 62.3), and sends nothing when it would cut down to 0", () => {
  const down = resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2 }), "BUY", { ...quote, ask: 150.4047 }, bars, 0.01, 3);
  expect(down.stopPips).toBe(62.2);
  const none = resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2 }), "BUY", { ...quote, ask: 149.7827 }, bars, 0.01, 3);
  expect(none.stopPips).toBeUndefined();
  expect(none.problem).toContain("0.1pips に満たないので、損切りを決められません");
  // Already under the level: the other sentence.
  expect(resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2 }), "BUY", { ...quote, ask: 149.7 }, bars, 0.01, 3).problem).toContain("もう下回っています");
  expect(floor1(4.299999999999999)).toBe(4.3);
  expect(floor1(5.6 - 1.3)).toBe(4.3);
  expect(floor1(0.09)).toBe(0);
});

it("cuts a take worked out as a multiple of the stop down too: the cut-down stop times the multiple, cut down again; nothing is sent when it is 0", () => {
  const r = resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2, takeWay: "r", takeR: 1.5 }), "BUY", { ...quote, ask: 150.4047 }, bars, 0.01, 3);
  // The stop is 62.27 → 62.2; 62.2 × 1.5 = 93.3 (not from 62.27 × 1.5 = 93.405 → 93.4).
  expect(r.stopPips).toBe(62.2);
  expect(r.takePips).toBe(93.3);
  expect(floor1(0.1 * 0.9)).toBe(0);
  const tiny = resolveStop(terms({ stopWay: "low", stopBars: 8, stopBuffer: 2, takeWay: "r", takeR: 0.5 }), "BUY", { ...quote, ask: 149.7832 }, bars, 0.01, 3);
  expect(tiny.problem).toContain("利確を決められません");
});
