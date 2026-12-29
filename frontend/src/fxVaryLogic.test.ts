import { expect, it } from "vitest";
import { atRangeEdge, binnedEffect, contour, effectOf, equityOfTrades, fillGaps, frontier, gridOf, heightSpan, landsAt, largest, learnTest, levels, neighbourMedians, onAxes, project, rankCorrelation, runningLargest, trialOfRun, upsample, varyRuns, stageCounts, spreadOf } from "./fxVaryLogic";

const table = {
  columns: ["fast", "slow", "trades", "sum_pips", "profit_factor"],
  rows: [[5, 20, 10, 12.5, 1.4], [5, 40, 8, -3, 0.8], [8, 20, 0, 0, null], [8, 40, 9, 12.5, 2.1]],
};

it("reads the names varied (the columns before trades) and each run's numbers, numbered in the order run", () => {
  const v = varyRuns(table);
  expect(v.names).toEqual(["fast", "slow"]);
  expect(v.metrics).toEqual(["trades", "sum_pips", "profit_factor"]);
  expect(v.runs[2]).toEqual({ seq: 2, values: [8, 20], numbers: { trades: 0, sum_pips: 0, profit_factor: null } });
  expect(levels(v.runs, 1)).toEqual([20, 40]);
  expect(onAxes(v.runs, { 0: 8 }).map(r => r.seq)).toEqual([2, 3]);
});

it("takes the first of the runs tied for the largest, and none without the number", () => {
  const v = varyRuns(table);
  expect(largest(v.runs, "sum_pips")?.seq).toBe(0);
  expect(largest(v.runs, "profit_factor")?.seq).toBe(3);
  expect(largest(v.runs.slice(2, 3), "profit_factor")).toBeUndefined();
});

it("caps the height at 3 interquartile ranges past the quartiles, and counts what it cut", () => {
  const xs = [1, 1.1, 1.2, 1.3, 1.4, 1.5, 40];
  const capped = heightSpan(xs, true);
  expect(capped.over).toBe(1);
  expect(capped.hi).toBeLessThan(40);
  expect(heightSpan(xs, false)).toEqual({ lo: 1, hi: 40, over: 0, under: 0 });
  expect(heightSpan([], true)).toEqual({ lo: 0, hi: 1, over: 0, under: 0 });
});

it("lands every run within about two seconds, and puts a higher point higher on the screen", () => {
  expect(landsAt(0, 2000)).toBe(0);
  expect(landsAt(1999, 2000)).toBeLessThanOrEqual(2000);
  expect(landsAt(9, 10)).toBe(108);
  const low = project(.5, .5, 0, -.6, .9, 600, 380), high = project(.5, .5, 1, -.6, .9, 600, 380);
  expect(high.y).toBeLessThan(low.y);
  expect(high.x).toBeCloseTo(low.x);
});

it("takes each run's neighbours' median, one name one step away, without the run itself", () => {
  const grid = varyRuns({ columns: ["a", "b", "trades", "sum_pips"], rows: [
    [1, 1, 5, 1], [1, 2, 5, 2], [1, 3, 5, 3], [2, 1, 5, 4], [2, 2, 5, 100], [2, 3, 5, 6],
  ] });
  const near = neighbourMedians(grid, "sum_pips");
  // (2,2): a 1→(1,2)=2, b 1→(2,1)=4, b 3→(2,3)=6 → 4; the spike of 100 is not its own height.
  expect(near.get(4)).toBe(4);
  // (1,1): (2,1)=4 and (1,2)=2 → 3.
  expect(near.get(0)).toBe(3);
  const lone = varyRuns({ columns: ["a", "trades", "sum_pips"], rows: [[1, 1, 5], [2, 1, null]] });
  expect(neighbourMedians(lone, "sum_pips").get(0)).toBeNull();
});

it("gives each value of a name the median and the 25〜75% over the runs with it", () => {
  const v = varyRuns(table);
  expect(effectOf(v.runs, 0, "sum_pips")).toEqual([
    { value: 5, median: 4.75, low: 0.875, high: 8.625, n: 2 },
    { value: 8, median: 6.25, low: 3.125, high: 9.375, n: 2 },
  ]);
  expect(effectOf(v.runs, 1, "profit_factor").map(e => e.n)).toEqual([1, 2]);
});

it("keeps the runs no other beats on both the gain and the drop, in the order of the drop", () => {
  const v = varyRuns({ columns: ["a", "trades", "sum_pips", "max_drawdown_pips"], rows: [
    [1, 5, 10, 5], [2, 5, 20, 10], [3, 5, 15, 12], [4, 5, 20, 10], [5, 5, 30, 25], [6, 5, null, 1],
  ] });
  expect(frontier(v.runs, "sum_pips", "max_drawdown_pips").map(r => r.values[0])).toEqual([1, 2, 4, 5]);
  // The same runs as comparing every pair, on many runs with ties (it is sorted, not compared pair by pair, for thousands).
  let seed = 7;
  const next = () => (seed = (seed * 48271) % 2147483647) % 9;
  const many = varyRuns({ columns: ["a", "trades", "sum_pips", "max_drawdown_pips"], rows: Array.from({ length: 300 }, (_, i) => [i, 5, next(), next()]) });
  const g = (r: { numbers: Record<string, number | null> }) => r.numbers.sum_pips as number, d = (r: { numbers: Record<string, number | null> }) => r.numbers.max_drawdown_pips as number;
  const brute = many.runs.filter(a => !many.runs.some(b => g(b) >= g(a) && d(b) <= d(a) && (g(b) > g(a) || d(b) < d(a))));
  expect(new Set(frontier(many.runs, "sum_pips", "max_drawdown_pips").map(r => r.seq))).toEqual(new Set(brute.map(r => r.seq)));
});

it("ranks with average ranks on ties, and says nothing with fewer than 3", () => {
  expect(rankCorrelation([1, 2, 3, 4], [10, 20, 30, 40])).toBeCloseTo(1);
  expect(rankCorrelation([1, 2, 3, 4], [4, 3, 2, 1])).toBeCloseTo(-1);
  expect(rankCorrelation([1, 1, 2], [1, 2, 3])).toBeCloseTo(0.866, 3);
  expect(rankCorrelation([1, 2], [1, 2])).toBeNull();
  expect(rankCorrelation([1, 1, 1], [1, 2, 3])).toBeNull();
});

it("sets the learn part against the test part, with where the learn's largest came in the test", () => {
  const v = varyRuns({ columns: ["a", "trades", "learn_sum_pips", "test_sum_pips"], rows: [
    [1, 5, 30, -2], [2, 5, 10, 8], [3, 5, 20, 4], [4, 5, null, 50],
  ] });
  const lt = learnTest(v, "sum_pips")!;
  expect(lt.runs).toHaveLength(3);
  expect(lt.picked?.values).toEqual([1]);
  expect(lt.pickedRank).toBe(3);
  expect(lt.testMedian).toBe(4);
  expect(lt.testMax).toBe(8);
  expect(lt.rankCorr).toBeCloseTo(-1);
  expect(learnTest(varyRuns(table), "sum_pips")).toBeUndefined();
});

it("cuts a name's values into parts of about the same count of runs for scattered runs", () => {
  const runs = Array.from({ length: 9 }, (_, i) => ({ seq: i, values: [8 - i], numbers: { sum_pips: i } }));
  const e = binnedEffect(runs, 0, "sum_pips", 3);
  expect(e.map(p => [p.from, p.to, p.mid, p.median, p.n])).toEqual([[0, 2, 1, 7, 3], [3, 5, 4, 4, 3], [6, 8, 7, 1, 3]]);
  // Fewer runs, fewer parts (at least 3 runs each).
  expect(binnedEffect(runs.slice(0, 5), 0, "sum_pips", 8)).toHaveLength(1);
});

it("writes each name over by its value, as a whole word only, for the fx_trial of one run", () => {
  const q = { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", vary: [{ name: "fast", values: [5, 8] }], split: { at: "2026-06-01" },
    let: { f: "ema(close, fast)", g: "fast_line + x.fast + fast2" }, long: { entry: "cross_over(f, ema(close, fast * 2))" }, short: null };
  const t = trialOfRun(q, ["fast"], [8]);
  expect(t).toEqual({ kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", limit: 5000, order: "desc",
    let: { f: "ema(close, (8))", g: "fast_line + x.fast + fast2" }, long: { entry: "cross_over(f, ema(close, (8) * 2))" }, short: null });
});

it("sends none of an おまかせ's own keys in the fx_trial of one run (the Service refuses them)", () => {
  const q = { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "h1", from: "2025-12-05", to: "2026-12-05", day_start: "06:00", slippage_bps: 0,
    let: { f: "ema(close, fast)" }, long: { entry: "f > 0" }, short: null, auto: { runs: 400, hold: true }, narrow: { stages: 20, runs: 60, fresh: 30 },
    hold: { from: "2026-08-17" }, effects: { bins: 4 }, daily: true, sample: { runs: 400 }, vary: [{ name: "fast", from: 5, to: 20 }] };
  const t = trialOfRun(q, ["fast"], [8]);
  expect(Object.keys(t).sort()).toEqual(["asset", "day_start", "frame", "from", "kind", "let", "limit", "long", "order", "short", "slippage_bps", "to"]);
  expect(t.kind).toBe("fx_trial");
});

it("puts the runs on the floor's grid (the mean where several ran), and fills an empty cell from its neighbours only for drawing", () => {
  const v = varyRuns(table);
  const grid = gridOf(v.runs, 0, 1, [5, 8], [20, 40], r => r.numbers.profit_factor);
  expect(grid).toEqual([[1.4, null], [0.8, 2.1]]);
  expect(fillGaps(grid)).toEqual([[1.4, 1.75], [0.8, 2.1]]);
  expect(fillGaps([[null, null]])).toBeUndefined();
  // One name: one row.
  expect(gridOf(v.runs, 0, undefined, [5, 8], [0], r => r.numbers.sum_pips)).toEqual([[4.75, 6.25]]);
});

it("samples the grid between its cells, keeping the corners, and draws the line where it crosses a level", () => {
  const fine = upsample([[0, 2], [2, 4]], 3, 3);
  expect(fine).toEqual([[0, 1, 2], [1, 2, 3], [2, 3, 4]]);
  // The level 1 crosses the corner cell once, from the top edge to the left edge.
  const lines = contour([[0, 2], [2, 4]], 1);
  expect(lines).toEqual([[0.5, 0, 0, 0.5]]);
  expect(contour([[0, 2], [2, 4]], 9)).toEqual([]);
});

it("keeps the largest so far in the order run, which only rises", () => {
  const v = varyRuns(table);
  expect(runningLargest(v.runs, "profit_factor").map(x => x.largest)).toEqual([1.4, 1.4, 1.4, 2.1]);
  expect(runningLargest(v.runs, "profit_factor")[2].value).toBeNull();
});

it("says a value at the end of those tried, only for a name tried at 3 values or more", () => {
  const v = varyRuns({ columns: ["fast", "slow", "trades"], rows: [[5, 20, 1], [8, 20, 1], [12, 40, 1]] });
  expect(atRangeEdge(v, v.runs[2])).toEqual([{ name: "fast", side: "high" }]);
  expect(atRangeEdge(v, v.runs[1])).toEqual([]);
});

it("adds up the trades' pips in the order they closed (the rows come newest first)", () => {
  const e = equityOfTrades(["side", "exit_time", "pips"], [["short", "2026-11-05T12:00+09:00", -4], ["long", "2026-11-03T11:00+09:00", 10], ["long", "bad", 3]]);
  expect(e.map(x => [x.side, x.total])).toEqual([["long", 10], ["short", 6]]);
  expect(equityOfTrades(["side"], [["long"]])).toEqual([]);
});

it("reads a refine's leading stage as each run's stage, not as a name, and counts each stage", () => {
  const v = varyRuns({ columns: ["stage", "fast", "trades", "sum_pips"], rows: [[0, 5, 3, 1], [0, 9, 3, 2], [1, 7, 3, 4], [2, 6, 3, 5], [2, 8, 3, 0]] });
  expect(v.staged).toBe(true);
  expect(v.names).toEqual(["fast"]);
  expect(v.runs[2]).toEqual({ seq: 2, values: [7], numbers: { trades: 3, sum_pips: 4 }, stage: 1 });
  expect(stageCounts(v.runs)).toEqual([2, 1, 2]);
  expect(varyRuns(table).staged).toBeUndefined();
});

it("writes a width, the bars held and a time of the hours named alone as the value itself in the fx_trial of one run", () => {
  const q = trialOfRun({ kind: "fx_trial_vary", let: { f: "ema(close, fast)" }, long: { entry: "f > 0", stop_loss: "w", max_bars: "held" }, short: null,
    hours: { entry_jst: [["open", "05:30"]], flat_jst: "open" }, vary: [], sample: { runs: 10 } }, ["fast", "w", "held", "open"], [7, 0.002, 48, 570]);
  expect(q.long).toEqual({ entry: "f > 0", stop_loss: 0.002, max_bars: 48 });
  expect(q.hours).toEqual({ entry_jst: [["09:30", "05:30"]], flat_jst: "09:30" });
  expect(q.sample).toBeUndefined();
  // The keys only fx_trial_vary takes are left out too.
  const keys = trialOfRun({ kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", let: {}, long: null, short: null, days: true, roll: { learn: 5, apply: 1 }, chance: { by: "sum_pips" } }, [], []);
  expect(Object.keys(keys).sort()).toEqual(["asset", "kind", "let", "limit", "long", "order", "short"]);
});

it("leaves refine out of the fx_trial of one run", () => {
  const q = trialOfRun({ kind: "fx_trial_vary", let: { f: "ema(close, fast)" }, vary: [{ name: "fast", values: [5] }], refine: { by: "sum_pips" } }, ["fast"], [7]);
  expect(q.refine).toBeUndefined();
  expect(q.let).toEqual({ f: "ema(close, (7))" });
});

it("labels an axis's values only where they do not overlap, the ends always", async () => {
  const { spaced } = await import("./FxVaryCharts");
  expect(spaced([0, 1, 2, 10, 11, 20], v => v * 10)).toEqual([0, 10, 20]);
  expect(spaced([0, 5], v => v)).toEqual([0, 5]);
  expect(spaced([3], v => v)).toEqual([3]);
});

it("spreads a number over every run: median, the 5% and 95% points and the largest, the runs without it left out", () => {
  const xs = Array.from({ length: 21 }, (_, i) => i * 10);
  expect(spreadOf([...xs, null, undefined])).toEqual({ n: 21, low: 10, median: 100, high: 190, largest: 200 });
  expect(spreadOf([null])).toBeUndefined();
});

it("puts a search's two names that tell most on a grid, the others held, on the period searched", async () => {
  const { axisValues, sliceQuery } = await import("./fxVaryLogic");
  expect(axisValues({ from: 5, to: 8, whole: true }, 12)).toEqual([5, 6, 7, 8]);
  expect(axisValues({ from: 1, to: 100, scale: "log" }, 3)).toEqual([1, 10, 100]);
  const written = { kind: "fx_trial_vary", asset: "a", frame: "m5", from: "2024-01-01", to: "2025-01-01", slippage_bps: 0,
    let: { fast: "ema(m.close, fast_n)", slow: "ema(m.close, slow_n)" }, long: { entry: "fast > slow & m.close > band", exit: null, stop_loss: "stop", take_profit: null, max_bars: null }, short: null,
    vary: [{ name: "fast_n", from: 5, to: 8, whole: true }, { name: "slow_n", from: 20, to: 40, whole: true }, { name: "band", from: 0.5, to: 1.5 }, { name: "stop", from: 0.001, to: 0.004 }],
    sample: { runs: 400, seed: 1 }, effects: {}, narrow: {}, hold: { from: "2024-10-01" } };
  const q = sliceQuery(written, ["slow_n", "band"], { fast_n: 6, stop: 0.002 }, 3)!;
  expect(q.kind).toBe("fx_trial_vary");
  expect(q.to).toBe("2024-10-01");
  expect(q.vary).toEqual([{ name: "slow_n", values: [20, 30, 40] }, { name: "band", values: [0.5, 1, 1.5] }]);
  expect(q.let).toEqual({ fast: "ema(m.close, (6))", slow: "ema(m.close, slow_n)" });
  expect((q.long as { stop_loss: unknown }).stop_loss).toBe(0.002);
  for (const k of ["sample", "effects", "narrow", "hold", "limit", "order"]) expect(q[k]).toBeUndefined();
  expect(sliceQuery(written, ["slow_n", "band"], { fast_n: 6 })).toBeUndefined();
});

it("draws a smooth surface between the runs that never rises above or sinks below the runs round each cell", () => {
  const grid = [[0, 0, 0, 0], [0, 10, 0, 0], [0, 0, 0, 0], [0, 0, 0, -5]];
  const fine = upsample(grid, 31, 31);
  // The runs themselves are kept where they fall.
  expect(fine[10][10]).toBeCloseTo(10);
  expect(fine[30][30]).toBeCloseTo(-5);
  // Nothing higher than the highest run, nor lower than the lowest.
  expect(Math.max(...fine.flat())).toBeLessThanOrEqual(10);
  expect(Math.min(...fine.flat())).toBeGreaterThanOrEqual(-5);
  // Between two runs of 0 next to the peak the surface stays at 0 or above (held by the cell's own runs), not a dip below.
  expect(Math.min(...fine[0])).toBeGreaterThanOrEqual(0);
  // Rounder than straight lines: halfway from the peak along a row it is above the straight line's 5.
  expect(fine[10][15]).toBeGreaterThan(5);
});

it("fits an axis name into the picture: cut short with an ellipsis when too long, and moved off the edge it would pass", async () => {
  const { fitName, keepInside } = await import("./fxVaryLogic");
  const measure = (s: string) => [...s].length * 10;
  expect(fitName("短い平均", 100, measure)).toBe("短い平均");
  expect(fitName("長い平均(この文は長い説明のコメントです)", 100, measure)).toBe("長い平均(この文は…");
  expect([...fitName("長い平均(この文は長い説明のコメントです)", 100, measure)].length).toBe(10);
  expect(fitName("ab", 5, measure)).toBe("a…");
  // A centred text of 120px wide at x = 20 would pass the left edge; at the right it would pass the right one.
  expect(keepInside(20, 120, 720)).toBe(64);
  expect(keepInside(700, 120, 720)).toBe(656);
  expect(keepInside(360, 120, 720)).toBe(360);
});
