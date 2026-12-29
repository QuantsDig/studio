import { expect, it } from "vitest";
import type { FxRules } from "./api";
import { applyChanges, applyValues, meaningOf, searchMax, countsFor, positionOf, rangeAround, rangeValues, readRange, readTimeRange, refineMax, roomOf, ruleNumbers, sampleRange, rulesWithNames, stepOf, targetOf, timeRangeAround, timeText, varyQuery } from "./fxVaryRun";

const rules: FxRules = {
  asset: "gmo.fx.usdjpy.m1", frame: "m5",
  let: { fast: "ema(m.close, 12, start=first)", slow: "ema(m.close, 26, start=first)" },
  long: { entry: "fast > slow & m.hour == 9", exit: "fast < slow", stop_loss: 0.002, take_profit: 0.004, max_bars: 48 },
  short: { entry: "fast < slow & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: 0.004, max_bars: null },
};

it("lists each number the rules write once, where it is written, and a name from where it is", () => {
  expect(ruleNumbers(rules)).toEqual([
    { text: "12", value: 12, places: ["fast の式"], name: "fast_n", label: "fast の ema の期間" },
    { text: "26", value: 26, places: ["slow の式"], name: "slow_n", label: "slow の ema の期間" },
    { text: "9", value: 9, places: ["買いの入り", "売りの入り"], name: "n1", label: "入り: m.hour と比べる数" },
    { text: "0.002", value: 0.002, places: ["買いの損切り", "売りの損切り"], name: "stop_loss", label: "損切りの幅（値に対する比）" },
    { text: "0.004", value: 0.004, places: ["買いの利確", "売りの利確"], name: "take_profit", label: "利確の幅（値に対する比）" },
    { text: "48", value: 48, places: ["買いの持つ足の数の上限"], name: "max_bars", label: "持つ足の数の上限" },
  ]);
  // A stop loss written as an expression is not offered as a width, nor written over.
  const atr = { ...rules, long: { ...(rules.long as object), stop_loss: "atr(9) / m.close * 2" }, short: null };
  expect(ruleNumbers(atr).map(n => n.text)).toEqual(["12", "26", "9", "0.004", "48"]);
  expect((rulesWithNames(atr, [{ text: "9", name: "n1" }]).long as { stop_loss: unknown }).stop_loss).toBe("atr(9) / m.close * 2");
  // A name the rules already read is not taken.
  expect(ruleNumbers({ ...rules, let: { ...rules.let, fast_n: "1" } })[0].name).toBe("fast_n_");
});

it("writes a number over by its name everywhere it is written, as a whole number only", () => {
  const r = { ...rules, let: { a: "ema(m.close, 12) + 120 + 1.12 + x12" } };
  expect(rulesWithNames(r, [{ text: "12", name: "n" }]).let).toEqual({ a: "ema(m.close, n) + 120 + 1.12 + x12" });
  const both = rulesWithNames(rules, [{ text: "9", name: "n1" }, { text: "12", name: "fast_n" }]);
  expect(both.long).toEqual({ entry: "fast > slow & m.hour == n1", exit: "fast < slow", stop_loss: 0.002, take_profit: 0.004, max_bars: 48 });
  // A width picked: the field holds its name alone, on both sides; so does the bars held.
  expect((rulesWithNames(rules, [{ text: "48", name: "max_bars" }]).long as { max_bars: unknown }).max_bars).toBe("max_bars");
  const stop = rulesWithNames(rules, [{ text: "0.002", name: "stop_loss" }]);
  expect(stop.long).toEqual({ entry: "fast > slow & m.hour == 9", exit: "fast < slow", stop_loss: "stop_loss", take_profit: 0.004, max_bars: 48 });
  expect((stop.short as { stop_loss: unknown }).stop_loss).toBe("stop_loss");
  expect((both.short as { entry: unknown }).entry).toBe("fast < slow & m.hour == n1");
  expect(both.let.fast).toBe("ema(m.close, fast_n, start=first)");
});

it("builds the fx_trial_vary over the trial's conditions", () => {
  const q = varyQuery(rules, [{ text: "12", name: "fast_n", values: [8, 12] }], { asset: "gmo.fx.eurusd.m1", from: "2026-01-01", to: "2026-06-01", slippage_bps: 1 });
  expect(q).toMatchObject({ kind: "fx_trial_vary", asset: "gmo.fx.eurusd.m1", frame: "m5", from: "2026-01-01", to: "2026-06-01", slippage_bps: 1, vary: [{ name: "fast_n", values: [8, 12] }] });
  expect(q.let.fast).toBe("ema(m.close, fast_n, start=first)");
});

it("offers the times of the hours, the end and the time to close together when the same, and writes them over by name", () => {
  const hours = { entry_jst: [["09:00", "05:30"]] as [string, string][], flat_jst: "05:30" };
  expect(ruleNumbers(rules, hours).slice(-2)).toEqual([
    { text: "09:00", value: 540, places: ["入りの始まり"], name: "entry_start_min", time: true, label: "入りの始まり（日本時間）" },
    { text: "05:30", value: 330, places: ["入りの終わり", "手じまいの時刻"], name: "time1_min", time: true, label: "入りの終わり・手じまいの時刻（日本時間）" },
  ]);
  const picks = [{ text: "05:30", name: "time1_min", values: [300, 330] }, { text: "09:00", name: "entry_start_min", values: [480, 540] }];
  const q = varyQuery(rules, picks, { asset: "gmo.fx.usdjpy.m1", from: "2026-01-01", to: "2026-06-01", slippage_bps: 0, hours });
  expect(q.hours).toEqual({ entry_jst: [["entry_start_min", "time1_min"]], flat_jst: "time1_min" });
  expect(q.vary).toEqual([{ name: "time1_min", values: [300, 330] }, { name: "entry_start_min", values: [480, 540] }]);
  expect(timeText(330)).toBe("05:30");
  expect(stepOf({ text: "09:00", value: 540, time: true })).toBe(5);
  expect(timeRangeAround(60)).toEqual({ min: 0, max: 180 });
  expect(readTimeRange("8:00", "10:30")).toEqual({ min: 480, max: 630 });
  expect(readTimeRange("22:00", "2:00")).toBe("最大は最小より後の時刻にします（日をまたぐ範囲は振れません）");
  // Five minutes apart, inside the range typed (never 24:00).
  expect(rangeValues({ min: 1380, max: 1439 }, 20, 5)).toEqual([1380, 1385, 1390, 1395, 1400, 1405, 1410, 1415, 1420, 1425, 1430, 1435]);
  expect(roomOf({ min: 1380, max: 1439 }, 5)).toBe(12);
});

it("scatters over the ranges when asked: the ranges themselves and sample, whole numbers and times kept to their steps", () => {
  expect(sampleRange({ min: 2.5, max: 40.2 }, 1)).toEqual({ from: 3, to: 40, whole: true });
  expect(sampleRange({ min: 541, max: 659 }, 5)).toEqual({ from: 545, to: 655, step: 5 });
  expect(sampleRange({ min: 0.001, max: 0.004 }, 0)).toEqual({ from: 0.001, to: 0.004 });
  expect(sampleRange({ min: 3.2, max: 3.8 }, 1)).toBe("範囲に入る値が2つありません");
  const picks = [{ text: "12", name: "fast_n", values: [3, 48], range: { from: 3, to: 48, whole: true } }];
  const q = varyQuery(rules, picks, { asset: "gmo.fx.usdjpy.m1", from: "2026-01-01", to: "2026-06-01", slippage_bps: 0 }, { sample: { runs: 300, seed: 1 } });
  expect(q.vary).toEqual([{ name: "fast_n", from: 3, to: 48, whole: true }]);
  expect(q.sample).toEqual({ runs: 300, seed: 1 });
  // Without sample the values as before.
  expect(varyQuery(rules, picks, { asset: "gmo.fx.usdjpy.m1", from: "2026-01-01", to: "2026-06-01", slippage_bps: 0 }).vary).toEqual([{ name: "fast_n", values: [3, 48] }]);
});

it("starts from a range around the number, and reads what is typed", () => {
  expect(rangeAround(12)).toEqual({ min: 3, max: 48 });
  expect(rangeAround(1)).toEqual({ min: 1, max: 4 });
  expect(rangeAround(0.002)).toEqual({ min: 0.0005, max: 0.008 });
  expect(readRange("5", "20")).toEqual({ min: 5, max: 20 });
  expect(readRange("5", "5")).toBe("最大は最小より大きくします");
  expect(readRange("", "5")).toBe("最小と最大を数で入れます");
});

it("spreads the values evenly in the range, whole numbers once each, and as many per name as keep all within the aim", () => {
  expect(rangeValues({ min: 6, max: 24 }, 4, 1)).toEqual([6, 12, 18, 24]);
  expect(rangeValues({ min: 1, max: 3 }, 10, 1)).toEqual([1, 2, 3]);
  expect(rangeValues({ min: 0.001, max: 0.004 }, 4, 0)).toEqual([0.001, 0.002, 0.003, 0.004]);
  expect(roomOf({ min: 1, max: 3 }, 1)).toBe(3);
  // Two names, about 400: 20 × 20.
  expect(countsFor(400, [Infinity, Infinity])).toEqual([20, 20]);
  // A name with room for only 3 stays at 3, and the other takes the rest.
  expect(countsFor(400, [3, Infinity])).toEqual([3, 133]);
  // Never past the aim.
  for (const t of [10, 99, 1000, 10000]) expect(countsFor(t, [Infinity, Infinity, Infinity]).reduce((a, b) => a * b, 1)).toBeLessThanOrEqual(t);
  expect(targetOf(0)).toBe(10);
  expect(targetOf(100)).toBe(10000);
  expect(targetOf(positionOf(400))).toBeGreaterThan(380);
});

it("counts the most a refine may try: the grid and every stage's points with each name at its value or a midpoint either side", () => {
  expect(refineMax(400, 2, { by: "sum_pips", stages: 2, around: 3, min_trades: 20 })).toBe(400 + 2 * 3 * 8);
  expect(refineMax(10, 3, { by: "sum_pips", stages: 3, around: 5, min_trades: 0 })).toBe(10 + 3 * 5 * 26);
});

it("names a number by what it is in its expression", () => {
  const at = (expr: string, text: string) => meaningOf(expr, expr.indexOf(text), text.length);
  expect(at("ema(m.close, 12, start=first)", "12")).toBe("ema の期間");
  expect(at("m.hour == 9", "9")).toBe("m.hour と比べる数");
  expect(at("bollinger(m.close, 20, 2)", "2)")).toMatch(/^bollinger の/);
  expect(at("fast * 1.5", "1.5")).toBe("式の中の数");
});

it("writes chosen values back into the script, all at once, not in comments nor in the market line", () => {
  const script = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\nfast = ema(m.close, 12) # 12 本\nslow = ema(m.close, 26)\nstop_loss(0.002)\nx = 120 + 1.12";
  expect(applyValues(script, [{ text: "12", value: 26 }, { text: "26", value: 40 }, { text: "0.002", value: 0.0031234567 }])).toBe(
    "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\nfast = ema(m.close, 26) # 12 本\nslow = ema(m.close, 40)\nstop_loss(0.00312346)\nx = 120 + 1.12");
});

it("asks a search as points, effects, narrow and hold, and counts its runs at their most", () => {
  const q = varyQuery(rules, [{ text: "12", name: "fast_n", values: [], range: { from: 3, to: 48, whole: true } }], { asset: "gmo.fx.usdjpy.m1", from: "2025-01-01", to: "2026-12-01", slippage_bps: 0 },
    { sample: { runs: 400, seed: 1 }, search: { by: "day_ratio", hold: { from: "2025-12-01", all: true } } });
  expect(q).toMatchObject({ daily: true, sample: { runs: 400 }, effects: { by: "day_ratio" }, narrow: { by: "day_ratio" }, hold: { from: "2025-12-01", all: true } });
  expect(searchMax(400, { by: "day_ratio" })).toBe(800);
  expect(searchMax(400, { by: "day_ratio", hold: { from: "2025-12-01", all: true } })).toBe(1203);
});

it("says a number by the script's own name and @comment, and a variable by its @comment", () => {
  const n = ruleNumbers(rules, undefined, { parameters: [{ name: "fast_len", value: 12, comment: "速い平均の足の数" }], variables: [{ name: "slow", comment: "遅い平均" }] });
  expect(n[0]).toMatchObject({ text: "12", name: "fast_len", label: "速い平均の足の数" });
  expect(n[1]).toMatchObject({ text: "26", name: "slow_n", label: "遅い平均 の ema の期間" });
  // A name without a comment: the name as written.
  expect(ruleNumbers(rules, undefined, { parameters: [{ name: "fast_len", value: 12, comment: null }] })[0].label).toBe("$fast_len");
});

it("writes a value back into the $name line and the numbers, not into a string", () => {
  const script = '@comment "RSI 14本で数える"\n$rsi_n: 14\nr = rsi(m.close, $rsi_n)\nentry(r < 30 & m.hour == 14) # 14時 "#"\n@comment "閾値 30"\nx = 1';
  expect(applyValues(script, [{ text: "14", value: 21 }, { text: "30", value: 25 }])).toBe(
    '@comment "RSI 14本で数える"\n$rsi_n: 21\nr = rsi(m.close, $rsi_n)\nentry(r < 25 & m.hour == 21) # 14時 "#"\n@comment "閾値 30"\nx = 1');
});

it("names a number written with a trailing 0 by its $name (the analysis says 2 for `$band_width: 2.0`)", () => {
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m15", let: { wide: "rolling_std(m.close, 24) * 2.0" }, long: { entry: "m.close > wide", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  const n = ruleNumbers(rules, undefined, { parameters: [{ name: "band_width", value: 2, comment: "バンドの幅" }] }).find(x => x.text === "2.0")!;
  expect(n).toMatchObject({ name: "band_width", label: "バンドの幅", named: true, value: 2 });
});

it("says the time left at the pace of the runs tried so far, once there is a pace to read", async () => {
  const { remainingMs } = await import("./fxVaryRun");
  // 2,500 of 10,000 in 60 s: 7,500 more at the same pace is 180 s.
  expect(remainingMs(2500, 10000, 0, 60_000)).toBe(180_000);
  // None tried yet, under 3 s, or all done: nothing to say.
  expect(remainingMs(0, 10000, 0, 60_000)).toBeUndefined();
  expect(remainingMs(100, 10000, 0, 2_000)).toBeUndefined();
  expect(remainingMs(10000, 10000, 0, 60_000)).toBeUndefined();
});

it("writes a crypto symbol's spread and carry into the vary, and neither when one is missing", () => {
  const rules = { asset: "gmo.crypto.btcjpy.m1", frame: "h1", let: {}, long: { entry: "m.close > 0" }, short: null };
  const c = { asset: "gmo.crypto.btcjpy.m1", from: "2026-01-01", to: "2026-06-01", slippage_bps: 0 };
  expect(varyQuery(rules, [], { ...c, spread_bps: 10, carry_bps_per_day: 4 })).toMatchObject({ spread_bps: 10, carry_bps_per_day: 4 });
  expect(varyQuery(rules, [], { ...c, spread_bps: 10 })).not.toHaveProperty("spread_bps");
});

// 2026-12-17 本番 s46 版6: `$rsi_period: 4` and `$calm_ratio: 4.0` have the same value; written back by the number's text, calm_ratio's
// 4.78607 went into rsi_period (DSL_INVALID_WINDOW on the edit page), and `$stop_atr * atr` (a name inside an expression) was not written.
const s46 = [
  "market(fx, frame = h4)",
  '@comment "RSI の期間(本数)。4本 = 16時間"',
  "@range 2..12",
  "$rsi_period: 4",
  "$entry_level: 30",
  "$trend_ema_bars: 200",
  "$stop_atr: 5.0",
  "$calm_ratio: 4.0",
  "$exit_level: 50",
  "avg_gain = wilder_mean(gain, $rsi_period, start=first)",
  "long(entry = rsi < $entry_level, exit = rsi > $exit_level, stop_loss = $stop_atr * atr / m.close)",
].join("\n");

it("names two numbers of the same value by their own $names: the one written the same first, the other by value", () => {
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "h4", let: { avg_gain: "wilder_mean(gain, 4, start=first)", calm: "atr > 4.0 * atr_long" },
    long: { entry: "rsi < 30", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  const params = [{ name: "rsi_period", value: 4 }, { name: "entry_level", value: 30 }, { name: "calm_ratio", value: 4 }];
  const n = ruleNumbers(rules, undefined, { parameters: params });
  expect(n.find(x => x.text === "4")).toMatchObject({ name: "rsi_period", param: "rsi_period" });
  expect(n.find(x => x.text === "4.0")).toMatchObject({ name: "calm_ratio", param: "calm_ratio" });
});

it("writes the values of $names back by their names: two of the same value apart, one inside an expression, whole numbers whole", () => {
  const out = applyChanges(s46, [
    { text: "4", value: 4, name: "rsi_period" }, { text: "30", value: 31, name: "entry_level" }, { text: "200", value: 632, name: "trend_ema_bars" },
    { text: "5", value: 9.91304, name: "stop_atr" }, { text: "4", value: 4.78607, name: "calm_ratio" }, { text: "50", value: 54, name: "exit_level" },
  ]);
  expect(out.missed).toEqual([]);
  const lines = out.script.split("\n");
  expect(lines).toContain("$rsi_period: 4");
  expect(lines).toContain("$entry_level: 31");
  expect(lines).toContain("$trend_ema_bars: 632");
  expect(lines).toContain("$stop_atr: 9.91304");
  expect(lines).toContain("$calm_ratio: 4.78607");
  expect(lines).toContain("$exit_level: 54");
  // Nothing else changes (the comment's 4本, the @range, the expressions).
  expect(out.script.replace(/^\$.*$/gm, "")).toBe(s46.replace(/^\$.*$/gm, ""));
  // An Int written whole even when the value comes with a fraction; a name not declared is said, not written.
  const odd = applyChanges(s46, [{ text: "4", value: 4.6, name: "rsi_period" }, { text: "9", value: 3, name: "nowhere" }], { rsi_period: "Int" });
  expect(odd.script.split("\n")).toContain("$rsi_period: 5");
  expect(odd.missed).toEqual(["nowhere"]);
  // The notice says what was written, not the value before it (旧番号 1423: 4.6 was said, 5 written).
  expect(odd.written).toEqual({ $rsi_period: "5" });
});

it("answers each value as it was written, for the notice to say the same (旧番号 1443)", () => {
  const out = applyChanges("market(fx, frame = h1)\n$tp: 9.0\n$n: 4\nentry(rsi > 30.5)", [
    { text: "9.0", value: 1079115.0912, name: "tp" }, { text: "4", value: 9, name: "n" }, { text: "30.5", value: 12345.678 },
  ]);
  expect(out.script).toBe("market(fx, frame = h1)\n$tp: 1079115.09\n$n: 9\nentry(rsi > 12345.68)");
  expect(out.written).toEqual({ $tp: "1079115.09", $n: "9", "30.5": "12345.68" });
});

it("keeps a number written with a decimal point a decimal, by name and in place (旧番号 1438)", () => {
  const script = "market(fx, frame = h1)\n$ratio: 4.0\n$period: 14\nentry(rsi > 30.5)\nstop_loss(0.002)";
  const out = applyChanges(script, [
    { text: "4.0", value: 5, name: "ratio" }, { text: "14", value: 21, name: "period" },
    { text: "30.5", value: 31 }, { text: "0.002", value: 0.0031234567 },
  ]);
  expect(out.script).toBe("market(fx, frame = h1)\n$ratio: 5.0\n$period: 21\nentry(rsi > 31.0)\nstop_loss(0.00312346)");
  expect(out.missed).toEqual([]);
  // The analysis says the kind: a Number is written as one whatever the value.
  expect(applyChanges("$ratio: 4.0", [{ text: "4.0", value: 150000, name: "ratio" }], { ratio: "Number" }).script).toBe("$ratio: 150000.0");
  // A number written whole stays whole.
  expect(applyValues("ema(m.close, 12)", [{ text: "12", value: 26 }])).toBe("ema(m.close, 26)");
});

it("leaves the k of a carry row's prev(name, k) as written: not offered, not named, not written over (旧番号 1524)", () => {
  const r: FxRules = { let: { n: "carry if(m.close > prev(n, 2), prev.n + 2, 0) from 0" }, long: { entry: "n > 2", exit: null, stop_loss: 0.002 }, short: null } as unknown as FxRules;
  // The 2 of prev(n, 2) is not a number to move; the other 2s are.
  const numbers = ruleNumbers(r);
  expect(numbers.find(n => n.text === "2")?.places).toEqual(["n の式", "買いの入り"]);
  expect(rulesWithNames(r, [{ text: "2", name: "k" }]).let).toEqual({ n: "carry if(m.close > prev(n, 2), prev.n + k, 0) from 0" });
  expect(applyValues("carry n = if(m.close > prev(n, 2), prev.n + 2, 0) from 0\nentry(n > 2)", [{ text: "2", value: 3 }]))
    .toBe("carry n = if(m.close > prev(n, 2), prev.n + 3, 0) from 0\nentry(n > 3)");
});
