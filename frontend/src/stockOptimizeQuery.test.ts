import { expect, it } from "vitest";
import type { Parameter } from "./api";
import { applyParameters, holdMonthOf, holdWhy, mostPoints, optimizeQuery, rangeOf, rangeWhy, topValues, type OptimizeTerms } from "./stockOptimizeQuery";

const params: Parameter[] = [
  { name: "hold_days", kind: "Int", default: 10 },
  { name: "tp", kind: "Number", default: 0.08, range: { from: 0.04, to: 0.2 } },
  { name: "avoid", kind: "Bool", default: true },
];
const c = { from: "2021-12-01", to: "2026-11-30", commission_rate: 0, slippage_bps: 10, parameters: { hold_days: 10, tp: 0.08, avoid: true } };
const base: OptimizeTerms = { what: "auto", names: [], ranges: {}, runs: 32, by: "mean_return_difference", minTrades: 30, hold: "2025-06" };

it("writes one instruments query: おまかせ, the numbers chosen, or the ranges by hand, with effects, narrow and hold", () => {
  const auto = optimizeQuery({ strategy_id: "s29", version: 8 }, c, base, params);
  expect(auto).toEqual({
    kind: "instruments", strategy: { id: "s29", version: 8 }, parameters: c.parameters, period: { from: c.from, to: c.to },
    commission_rate: 0, slippage_bps: 10, expected: true, auto: {},
    effects: { by: "mean_return_difference", min_trades: 30 }, narrow: { by: "mean_return_difference", min_trades: 30 }, hold: { from: "2025-06" },
  });
  expect(optimizeQuery({ strategy_id: "s29", version: 8 }, c, { ...base, what: "chosen", names: ["tp"] }, params).auto).toEqual({ names: ["tp"] });
  const own = optimizeQuery({ definition: { script: "x" } as never }, c, { ...base, what: "own", names: ["hold_days", "tp"], runs: 24, hold: undefined,
    ranges: { hold_days: { from: "5", to: "20" }, tp: { from: "0.04", to: "0.2" } } }, params);
  expect(own.strategy).toEqual({ definition: { script: "x" } });
  expect(own.sample).toEqual({ names: [{ name: "hold_days", from: 5, to: 20, whole: true }, { name: "tp", from: 0.04, to: 0.2 }], runs: 24 });
  expect(own).not.toHaveProperty("auto");
  expect(own).not.toHaveProperty("hold");
  // The first points and two stages of half as many: 64 at most (qql.md narrow).
  expect(mostPoints(base)).toBe(64);
  expect(mostPoints({ ...base, what: "own", runs: 24 })).toBe(48);
});

it("starts a range from @range, else half to twice the value (whole for an Int)", () => {
  expect(rangeOf(params[1], 0.08)).toEqual({ from: "0.04", to: "0.2" });
  expect(rangeOf(params[0], 10)).toEqual({ from: "5", to: "20" });
  expect(rangeOf(params[0], 1)).toEqual({ from: "1", to: "2" });
  expect(rangeWhy(params[0], { from: "5.5", to: "20" })).toContain("整数");
  expect(rangeWhy(params[1], { from: "0.2", to: "0.1" })).toContain("小さい数〜大きい数");
  expect(rangeWhy(params[1], { from: "0.04", to: "0.2" })).toBeUndefined();
});

it("keeps back the last 3 tenths of the period's months by default, inside the months the Service takes", () => {
  expect(holdMonthOf("2021-12-01", "2026-11-30")).toBe("2025-06");
  expect(holdMonthOf("2025-01-06", "2025-12-30")).toBe("2025-10");
  expect(holdMonthOf("2025-01-06", "2025-02-28")).toBe("2025-02");
  expect(holdMonthOf("2025-01-06", "2025-01-30")).toBeUndefined();
  expect(holdWhy("2021-12", "2021-12-01", "2026-11-30")).toContain("2か月目（2022-01）");
  expect(holdWhy("2026-12", "2021-12-01", "2026-11-30")).toContain("最後の月（2026-11）");
  expect(holdWhy("2025-06", "2021-12-01", "2026-11-30")).toBeUndefined();
});

it("writes the values chosen over the $name declarations, whole for an Int, and says the ones it did not find", () => {
  const script = "$n:20\n  $k: 1.5 # 幅\nentry(x > $n)\n$flag: true";
  const out = applyParameters(script, { n: 31.6, k: 2.25, flag: 1, m: 4 }, { n: "Int", k: "Number", flag: "Bool" });
  // The notice says these, as they were written (旧番号 1443).
  expect(out.written).toEqual({ n: "32", k: "2.25" });
  expect(out.script).toBe("$n:32\n  $k: 2.25 # 幅\nentry(x > $n)\n$flag: true");
  expect(out.missed).toEqual(["flag", "m"]);
});

it("writes a whole number in full whatever its size, also before the kinds are known (旧番号 1426)", () => {
  const script = "$turnover_min: 250000000\n$ratio: 1.5\n$big: 1000000.0\nentry(x > $turnover_min)";
  const values = { turnover_min: 301910595, ratio: 2.123456789, big: 301910595 };
  const full = "$turnover_min: 301910595\n$ratio: 2.12346\n$big: 301910595.0\nentry(x > $turnover_min)";
  // The kinds of the analysis.
  expect(applyParameters(script, values, { turnover_min: "Int", ratio: "Number", big: "Number" }).script).toBe(full);
  // No kinds yet (the script has just been handed to the editing screen): the line written as a whole number is one.
  expect(applyParameters(script, values, {}).script).toBe(full);
  // An Int is rounded to a whole number, not to 6 digits; a value with a fraction keeps 6 digits.
  expect(applyParameters("$n: 20\n$k: 1.5", { n: 12345678.6, k: 1234567.891 }, {}).script).toBe("$n: 12345679\n$k: 1234567.89");
});

it("keeps a Number a Number: a whole or a large value is written with a decimal point (旧番号 1438)", () => {
  const script = "$tp: 9.0\n$cap: 1500000.0\n$w: 2e-3\n$n: 20";
  const values = { tp: 9, cap: 1079120, w: 1, n: 21 };
  const kept = "$tp: 9.0\n$cap: 1079120.0\n$w: 1.0\n$n: 21";
  // With the kinds of the analysis, and before they are known (the script's own writing decides).
  expect(applyParameters(script, values, { tp: "Number", cap: "Number", w: "Number", n: "Int" }).script).toBe(kept);
  expect(applyParameters(script, values, {}).script).toBe(kept);
  // A large value with a fraction keeps its whole part and two places; a small one 6 digits.
  expect(applyParameters("$cap: 1.5\n$tp: 9.0", { cap: 1079120.376, tp: 8.99994 }, {}).script).toBe("$cap: 1079120.38\n$tp: 8.99994");
  // A value that rounds to a whole number at 6 digits is still written as a Number.
  expect(applyParameters("$tp: 9.0", { tp: 8.9999999 }, {}).script).toBe("$tp: 9.0");
});

it("reads the widest look back at the top of each range the run moves", () => {
  const ps: Parameter[] = [{ name: "slow", kind: "Int", default: 100, range: { from: 50, to: 200 } }, { name: "fast", kind: "Int", default: 5 },
    { name: "ratio", kind: "Number", default: 0.96 }, { name: "on", kind: "Bool", default: true }];
  const values = { slow: 100, fast: 5, ratio: 0.96, on: true };
  // おまかせ with an @range: only the numbers that have one.
  expect(topValues({ what: "auto", names: [], ranges: {} }, ps, values)).toEqual({ slow: 200 });
  // おまかせ without: every number, at twice its value.
  expect(topValues({ what: "auto", names: [], ranges: {} }, ps.slice(1), values)).toEqual({ fast: 10, ratio: 1.92 });
  expect(topValues({ what: "chosen", names: ["fast"], ranges: {} }, ps, values)).toEqual({ fast: 10 });
  expect(topValues({ what: "own", names: ["slow"], ranges: { slow: { from: "300", to: "120" } } }, ps, values)).toEqual({ slow: 300 });
});
