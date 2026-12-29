import { describe, expect, it } from "vitest";
import { DAY, frameOf, isSecondFrame, jstText, secondsOf, tradedFrame, tradedFrameWithSeconds, callsBeside, trialWithoutCall, HOUR, MINUTE, ago, autoFrame, closeSpread, covers, cutShown, summaryText, tradeSummary, trialTotals, join, lastBarsFrom, pairNumbers, sortRows, wanted, sideOf, closeBefore, type Kept } from "./fxViewLogic";
import type { FxBarColumns, FxPairRow } from "./api";

it("reads a span in the shortest frame that keeps about 600 bars or fewer", () => {
  expect(autoFrame(6 * HOUR)).toBe("m1");
  expect(autoFrame(2 * DAY)).toBe("m5");
  expect(autoFrame(7 * DAY)).toBe("m15");
  expect(autoFrame(30 * DAY)).toBe("h1");
  expect(autoFrame(91 * DAY)).toBe("h4");
  expect(autoFrame(365 * DAY)).toBe("d1");
});

it("reads one screen more on each side, and joins the pieces read into one ordered set", () => {
  expect(wanted(100, 200)).toEqual([0, 300]);
  const piece = (t: number[]): FxBarColumns => ({ pair: "USD_JPY", frame: "m1", pip_size: 0.01, t, bid: [t, t, t, t], ask: [t, t, t, t], minutes: t.map(() => 1), total: t.length, truncated: false, elapsed_ms: 1 });
  const first = join(undefined, piece([10, 11, 12]), 10, 13, 11);
  expect(covers(first, 10, 13)).toBe(true);
  expect(covers(first, 9, 13)).toBe(false);
  // The earlier piece read on scrolling left touches the first: one set.
  const both = join(first, piece([7, 8, 9]), 7, 10, 9);
  expect(both.t).toEqual([7, 8, 9, 10, 11, 12]);
  expect(both.bid[3]).toEqual([7, 8, 9, 10, 11, 12]);
  expect([both.from, both.to]).toEqual([7, 13]);
  // A piece apart from what is kept replaces it.
  expect(join(both, piece([50]), 50, 51, 50).t).toEqual([50]);
});

it("sorts the pairs by a column and keeps the pairs without bars at the end", () => {
  const row = (pair: string, bid: number | null, prev?: number): FxPairRow => ({
    pair, pip_size: 0.01, held: bid === null ? null : { first_day: 0, last_day: 0, days: 2 },
    last: bid === null ? null : { t: 1, bid, ask: bid + 0.002 }, previous_close: prev === undefined ? null : { t: 0, bid: prev, ask: prev + 0.002 },
  });
  const rows = [row("EUR_JPY", null), row("USD_JPY", 150, 149.5), row("GBP_JPY", 190, 190.3)];
  expect(sortRows(rows, "change", false).map(r => r.pair)).toEqual(["USD_JPY", "GBP_JPY", "EUR_JPY"]);
  expect(sortRows(rows, "change", true).map(r => r.pair)).toEqual(["GBP_JPY", "USD_JPY", "EUR_JPY"]);
  expect(sortRows(rows, "pair", true).map(r => r.pair)).toEqual(["EUR_JPY", "GBP_JPY", "USD_JPY"]);
  const n = pairNumbers(rows[1]);
  expect(n.change).toBeCloseTo(50);
  expect(n.spread).toBeCloseTo(0.2);
  expect(ago(90 * MINUTE)).toBe("1時間");
});

it("the last bar and the rate follow the live minutes when they are newer than the bars taken in", () => {
  const row: FxPairRow = { pair: "USD_JPY", pip_size: 0.01, held: { first_day: 0, last_day: 0, days: 1 }, last: { t: 10 * MINUTE, bid: 150, ask: 150.002 }, previous_close: null };
  const bar = (t: number, c: number) => ({ t, bid: [c, c, c, c] as [number, number, number, number], ask: [c + 0.004, c + 0.004, c + 0.004, c + 0.004] as [number, number, number, number], ticks: 5, first: t, last: t, gap: false });
  const live = { pair: "USD_JPY", provider: "gmo", current: null, bars: [bar(48 * MINUTE, 151)], last: null };
  expect(pairNumbers(row, live).lastT).toBe(48 * MINUTE);
  expect(pairNumbers(row, live).mid).toBeCloseTo(151.002);
  expect(pairNumbers(row, { ...live, last: { bid: 151.1, ask: 151.102, t: 49 * MINUTE, received: 49 * MINUTE } }).mid).toBeCloseTo(151.101);
  // Older live minutes leave the bars taken in as they are.
  expect(pairNumbers(row, { ...live, bars: [bar(5 * MINUTE, 149)] }).lastT).toBe(10 * MINUTE);
  expect(pairNumbers(row).lastT).toBe(10 * MINUTE);
});

it("reads the pair and the frame an FX Strategy trades from the Service's reading, and the trades of a trial as marks", async () => {
  const { fxMarket, pairOfAsset, assetOfPair, tradeMarks, linesFit, markRoom } = await import("./fxViewLogic");
  expect(fxMarket({ fx: { asset: "gmo.fx.usdjpy.m1", frame: "m5" } })).toEqual({ pair: "USD_JPY", frame: "m5" });
  // No pair written: it trades any pair it is bound to or tried on.
  expect(fxMarket({ fx: { asset: null, frame: "h1" } })).toEqual({ pair: null, frame: "h1" });
  expect(fxMarket({})).toBeUndefined();
  // A Strategy that names the made-up pair (`synth.fx.xtsjpy.m1`) trades DIG/JPY; a name that is no FX asset is no FX market.
  expect(fxMarket({ fx: { asset: "synth.fx.xtsjpy.m1", frame: "m15" } })).toEqual({ pair: "XTS_JPY", frame: "m15" });
  expect(fxMarket({ fx: { asset: "jquants.x", frame: "m15" } })).toBeUndefined();
  expect(pairOfAsset("gmo.fx.eurusd.m1")).toBe("EUR_USD");
  expect(pairOfAsset("jquants.x")).toBeUndefined();
  expect(assetOfPair("GBP_JPY")).toBe("gmo.fx.gbpjpy.m1");
  const marks = tradeMarks(["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"], [
    ["2024-03-18T09:20+09:00", "short", 150.2, "2024-03-18T09:40+09:00", 150.4, "STOP", 4, -0.0013],
    ["2024-03-18T09:05+09:00", "long", 150.1, "2024-03-18T09:15+09:00", 150.25, "TAKE", 2, 0.001],
  ]);
  expect(marks.map(m => [m.side, m.won])).toEqual([["long", true], ["short", false]]);
  expect(marks[0].entry).toBe(Date.UTC(2024, 2, 18, 0, 5));
  expect(markRoom(1200)).toBe(100);
  expect([linesFit("m1", "m5"), linesFit("h1", "m5")]).toEqual([true, false]);
});

it("leaves the room on the right in bars of the frame shown", async () => {
  const { RIGHT_BARS, rightPad, blankBars, FIRST_SPAN, autoFrame, MINUTE, HOUR } = await import("./fxViewLogic");
  expect(RIGHT_BARS).toBe(26);
  expect(rightPad("m1")).toBe(26 * MINUTE);
  expect(rightPad("h1")).toBe(26 * HOUR);
  // The room is the same number of bars on any frame, and none when the span stops before the last bar.
  expect(blankBars(1000 + rightPad("m5"), 1000, 5 * MINUTE)).toBe(26);
  expect(blankBars(900, 1000, MINUTE)).toBe(0);
  // A pair opens on its latest three hours, which the automatic frame shows in 1-minute bars.
  expect(autoFrame(FIRST_SPAN + rightPad("m1"))).toBe("m1");
});

it("a bar's spread is its close's ASK − BID in pips, as the formula's m.spread", () => {
  const k = { from: 0, to: 2, t: [0, 1], bid: [[1, 1], [1, 1], [1, 1], [150.002, 150.01]], ask: [[1, 1], [1, 1], [1, 1], [150.005, 150.043]] };
  expect(closeSpread(k, 0.01)).toEqual([0.3, 3.3]);
});

it("sums the trial's closed trades in pips (a short gains when the price falls), the share won and the mean, and leaves one still held out", () => {
  const m = (side: "long" | "short", entryPrice: number, exitPrice: number, won: boolean) => ({ entry: 0, exit: 1, side, entryPrice, exitPrice, won, reason: "" });
  const s = tradeSummary([m("long", 150, 150.1, true), m("short", 150, 150.3, false), m("long", 150, NaN, false)], 0.01)!;
  expect(s).toEqual({ n: 2, winRate: 0.5, pips: -20, avg: -10 });
  expect(summaryText(s)).toBe("2回・勝率 50.0%・合計 −20 pips・1回平均 −10 pips");
  expect(tradeSummary([], 0.01)).toBeUndefined();
  // The trial's own pips column, when given, is what is summed.
  expect(tradeSummary([{ ...m("long", 150, 150.1, true), pips: 9.5 }], 0.01)!.pips).toBe(9.5);
  // The year from the Service's summary.all (every trade, not only the rows sent).
  expect(trialTotals({ all: { trades: 18076, wins: 4526, win_rate: 0.2504, sum_pips: -10213.43, mean_pips: -0.5650 } })).toEqual({ n: 18076, winRate: 0.2504, pips: -10213.4, avg: -0.565 });
  expect(summaryText(trialTotals({ all: { trades: 18076, win_rate: 0.2504, sum_pips: -10213.43, mean_pips: -0.565 } })!)).toBe("18,076回・勝率 25.0%・合計 −10,213.4 pips・1回平均 −0.565 pips");
  expect(trialTotals(undefined)).toBeUndefined();
});

it("works out the middle of the bars held once: the same columns while the bars are the same, new ones for new bars", () => {
  const col = (v: number) => [v, v + 1];
  const k: Kept = { from: 0, to: 2, t: [0, 1], bid: [col(1), col(2), col(0.5), col(1.5)], ask: [col(1.2), col(2.2), col(0.7), col(1.7)] };
  const mid = sideOf(k, "mid");
  expect(mid[3]).toEqual([1.6, 2.6].map(v => expect.closeTo(v, 9)));
  // The chart asks on every move of the span; the lines over the bars are worked out again only for new columns.
  expect(sideOf(k, "mid")).toBe(mid);
  expect(sideOf({ ...k }, "mid")).not.toBe(mid);
});

it("starts an upper chart at the last 60 bars, counted in bars across a weekend, not in 60 bars' length of time", () => {
  // 1時間 bars: Friday 00:00 to 21:00 UTC, none over the weekend, Monday 00:00 to 09:00 (the user's screen on Monday: a dozen bars).
  const fri = Date.UTC(2026, 10, 27), mon = Date.UTC(2026, 10, 30);
  const t = [...Array.from({ length: 22 }, (_, i) => fri + i * HOUR), ...Array.from({ length: 10 }, (_, i) => mon + i * HOUR)];
  const k = (from: number, ts: number[]): Kept => ({ from, to: mon + 10 * HOUR, t: ts, bid: [], ask: [] });
  const upTo = mon + 9 * HOUR + 30 * MINUTE;
  expect(lastBarsFrom(k(fri, t), upTo, 20, 0)).toBe(fri + 12 * HOUR);
  // 60 hours back from upTo is Saturday: by time, only Monday's 10 bars would show.
  expect(upTo - 60 * HOUR).toBeGreaterThan(fri + 21 * HOUR);
  // Fewer kept than asked: wait for more, unless nothing is held before them.
  expect(lastBarsFrom(k(fri, t), upTo, 60, 0)).toBeUndefined();
  expect(lastBarsFrom(k(fri, t), upTo, 60, fri)).toBe(fri);
  expect(lastBarsFrom(undefined, upTo, 60, 0)).toBeUndefined();
  // A bar starting at upTo or after is not counted.
  expect(lastBarsFrom(k(fri, t), mon + 9 * HOUR, 1, 0)).toBe(mon + 8 * HOUR);
});

it("finds the fill of the day in the bar a call was to fill in, and how far it was from the price written down", () => {
  const w = 5 * MINUTE, t = Date.UTC(2026, 10, 30, 1, 0);
  const call = { strategy: { id: "s", version: 1 }, entry: true, side: "long" as const, decided: t, filled: t, price: 150.1, reason: null, recorded: t + 1000 };
  const fill = (at: number, side: "BUY" | "SELL", price: string) =>
    ({ fill_id: String(at), at, pair: "USD_JPY", side, position_effect: "OPEN" as const, size: "100", price, fee: "0", realized_pnl: null, origin: "qrp" as const });
  const [a] = callsBeside([call], undefined, [fill(t - MINUTE, "BUY", "150.000"), fill(t + 2 * MINUTE, "SELL", "150.000"), fill(t + 3 * MINUTE, "BUY", "150.105")], "USD_JPY", w, 0.01, t);
  expect(a.trial).toBeUndefined();
  expect(a.fill).toEqual({ price: 150.105, at: t + 3 * MINUTE, pips: 0.5 });
  // A sell filled lower than written is the side it pays (plus); outside the bar, no fill.
  const [b] = callsBeside([{ ...call, side: "short" }], [], [fill(t + MINUTE, "SELL", "150.080"), fill(t + w, "SELL", "150.000")], "USD_JPY", w, 0.01, t);
  expect(b.fill?.pips).toBe(2);
  expect(b.trial).toBe("waiting");
  expect(callsBeside([call], [], [], "USD_JPY", w, 0.01, t + 10 * w)[0].trial).toBe("missing");
  // Another Strategy's call is not set beside this one's trial.
  expect(callsBeside([call], [], [], "USD_JPY", w, 0.01, t + 10 * w, { id: "s35", version: 2 })[0].trial).toBeUndefined();
  expect(callsBeside([call], [], [], "USD_JPY", w, 0.01, t + 10 * w, { id: "s", version: 1 })[0].trial).toBe("missing");
  const marks = [{ entry: t, exit: t + w, side: "long" as const, entryPrice: 150, exitPrice: 150.2, won: true, reason: "EXIT" },
    { entry: t + 2 * w, exit: t + 3 * w, side: "long" as const, entryPrice: 150, exitPrice: 150.2, won: true, reason: "EXIT" }];
  expect(trialWithoutCall([call], marks, t, t + 2 * w)).toBe(1);
  expect(trialWithoutCall([call], marks, t, t + w)).toBe(0);
});

it("keeps a crypto symbol's volume through a join (traded bars carry it)", () => {
  const cols = (t: number[], v: number[]) => ({ pair: "BTC_JPY", frame: "m1", pip_size: 1, t, bid: [t, t, t, t], ask: [t, t, t, t], minutes: t.map(() => 1), volume: v, total: t.length, truncated: false, elapsed_ms: 0 });
  const a = join(undefined, cols([0, 60_000], [1, 2]), 0, 120_000, 0);
  const b = join(a, cols([120_000, 180_000], [3, 4]), 120_000, 240_000, 0);
  expect(b.t).toEqual([0, 60_000, 120_000, 180_000]);
  expect(b.volume).toEqual([1, 2, 3, 4]);
  expect(join(undefined, { ...cols([0], [1]), volume: undefined }, 0, 60_000, 0).volume).toBeUndefined();
});

describe("bars of seconds (a crypto symbol's, made from the trades written down)", () => {
  it("are known to frameOf, and 自動 takes them before the minutes", () => {
    expect(frameOf("s5")).toMatchObject({ width: 5000, label: "5秒" });
    expect(isSecondFrame("s30") && !isSecondFrame("m1")).toBe(true);
    expect(secondsOf("s15")).toBe(15);
    expect(tradedFrameWithSeconds(10 * MINUTE)).toBe("s1");
    expect(tradedFrameWithSeconds(HOUR)).toBe("s15");
    // Over an hour, minutes as before (the chart opens on its latest three hours in 1-minute bars).
    expect(tradedFrameWithSeconds(3 * HOUR)).toBe("m1");
    // The currency pairs' frames never go below a minute.
    expect(tradedFrame(10 * MINUTE)).toBe("m1");
  });
  it("write their times to the second", () => {
    const t = Date.UTC(2026, 11, 15, 1, 2, 3);
    expect(jstText(t, true, true)).toBe("2026-12-15 10:02:03");
    expect(jstText(t)).toBe("2026-12-15 10:02");
  });
  it("are kept from where a cut read began, even with no bar in it", () => {
    const c = [[], [], [], []];
    const read = { pair: "BTC_JPY", frame: "s1", pip_size: 1, t: [], bid: c, ask: c, total: 0, truncated: true, elapsed_ms: 0, from: 9_000 };
    expect(join(undefined, read, 0, 10_000, 5_000)).toMatchObject({ from: 9_000, to: 10_000 });
  });
});

/**
 *: 1分・1週 said 「一度に5,000本まで…新しい側だけを出しています」 with all 10,080 bars of the week drawn (the reads ahead had
 * reached the left of the span after the first read was cut).
 */
it("says a read was cut only while the bars kept begin after the left of the span", () => {
  const week = 7 * DAY, to = Date.UTC(2026, 11, 1), from = to - week, first = to - 100 * DAY;
  expect(cutShown(true, { from: to - 3.5 * DAY }, from, first)).toBe(true);
  expect(cutShown(true, { from: from - week }, from, first)).toBe(false);
  expect(cutShown(true, { from }, from, first)).toBe(false);
  // Nothing before the pair's first bar can be read: all is shown from there.
  expect(cutShown(true, { from: first }, first - DAY, first)).toBe(false);
  expect(cutShown(true, undefined, from, first)).toBe(true);
  expect(cutShown(false, { from: to - DAY }, from, first)).toBe(false);
});

describe("closeBefore", () => {
  const k: Kept = { from: 0, to: 50, t: [10, 20, 30, 40], bid: [[1, 1, 1, 1], [2, 2, 2, 2], [0, 0, 0, 0], [101, 102, 103, 104]], ask: [[1, 1, 1, 1], [2, 2, 2, 2], [0, 0, 0, 0], [111, 112, 113, 114]] };
  it("is the close of the last bar that starts before the right end, not the last bar kept", () => {
    expect(closeBefore(k, "bid", 41)).toBe(104);
    expect(closeBefore(k, "bid", 40)).toBe(103);
    expect(closeBefore(k, "bid", 25)).toBe(102);
    expect(closeBefore(k, "bid", 11)).toBe(101);
    expect(closeBefore(k, "ask", 25)).toBe(112);
    expect(closeBefore(k, "mid", 25)).toBe(107);
    expect(closeBefore(k, "bid", 1000)).toBe(104);
  });
  it("is undefined when no bar starts before it, or nothing is kept", () => {
    expect(closeBefore(k, "bid", 10)).toBeUndefined();
    expect(closeBefore(undefined, "bid", 10)).toBeUndefined();
  });
});
