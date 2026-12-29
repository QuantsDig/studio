// The runs of an fx_trial_vary result (qql.md 2.11c) for the terrain: each run's values of the names varied and its numbers,
// which runs sit on the two axes shown, a cap for the height (display only), the largest, and where a run lands on the screen.
// No verdict: the largest is the largest of the runs counted, said with how many were run.

export type VaryTable = { columns: string[]; rows: unknown[][] };
/** `stage`: with refine, the stage the run was tried in (0 the first, even grid; 1〜 around the points chosen). */
export type VaryRun = { seq: number; values: number[]; numbers: Record<string, number | null>; stage?: number };
/** `staged`: the runs came from a refine (a leading `stage` column). */
export type VaryRuns = { names: string[]; metrics: string[]; runs: VaryRun[]; staged?: boolean };

/** The numbers the height can be (in this order on the screen). */
export const HEIGHTS = ["sum_pips", "profit_factor", "mean_pips", "win_rate", "trades", "sum_return", "mean_return", "positive_pairs",
  "max_drawdown_pips", "recovery", "week_t", "sum_pips_ex_top", "positive_weeks", "day_ratio"] as const;

/** What a run gained, for its colour: the pips, or the returns when the rows have none (several pairs together). */
export const outcomeOf = (r: VaryRun) => r.numbers.sum_pips ?? r.numbers.sum_return ?? null;
/** The number the screen starts on: the pips, or the returns for several pairs together. */
export const gainOf = (metrics: string[]) => metrics.includes("sum_pips") ? "sum_pips" : "sum_return";

const num = (v: unknown) => typeof v === "number" && Number.isFinite(v) ? v : v === null || v === undefined ? null : Number.isFinite(Number(v)) ? Number(v) : null;

/**
 * The runs of `runs` (the names varied are the columns before `trades`, after a leading `stage` with refine); the row's number is
 * its `seq` (the order run, the stages in order).
 */
export function varyRuns(table: VaryTable): VaryRuns {
  const staged = table.columns[0] === "stage", from = staged ? 1 : 0;
  const at = table.columns.indexOf("trades");
  const names = at < 0 ? [] : table.columns.slice(from, at);
  const metrics = at < 0 ? [] : table.columns.slice(at);
  return {
    names, metrics, ...(staged ? { staged } : {}),
    runs: table.rows.map((r, seq) => ({
      seq,
      values: names.map((_, k) => Number(r[from + k])),
      numbers: Object.fromEntries(metrics.map((m, k) => [m, num(r[at + k])])),
      ...(staged ? { stage: Number(r[0]) } : {}),
    })),
  };
}

/** How many runs each stage tried (index = stage), for a refine. */
export function stageCounts(runs: VaryRun[]): number[] {
  const out: number[] = [];
  for (const r of runs) { const s = r.stage ?? 0; while (out.length <= s) out.push(0); out[s] += 1; }
  return out;
}

/** The values a name took, smallest first. */
export function levels(runs: VaryRun[], k: number): number[] {
  return [...new Set(runs.map(r => r.values[k]))].sort((a, b) => a - b);
}

/** The runs on the axes `x`・`y` with the other names held at `held` (index → value). */
export function onAxes(runs: VaryRun[], held: Record<number, number>): VaryRun[] {
  return runs.filter(r => Object.entries(held).every(([k, v]) => r.values[Number(k)] === v));
}

/**
 * The span the height is drawn over: with `capped`, the values past 3 interquartile ranges beyond the quartiles are drawn at that
 * edge (marked apart and counted: a profit factor of a run with one small loss goes far up and flattens the rest); without, all.
 */
export function heightSpan(values: number[], capped: boolean): { lo: number; hi: number; over: number; under: number } {
  const xs = values.filter(Number.isFinite).sort((a, b) => a - b);
  if (xs.length === 0) return { lo: 0, hi: 1, over: 0, under: 0 };
  let lo = xs[0], hi = xs[xs.length - 1];
  if (capped && xs.length >= 4) {
    const q = (p: number) => { const i = (xs.length - 1) * p, a = Math.floor(i); return xs[a] + (xs[Math.min(a + 1, xs.length - 1)] - xs[a]) * (i - a); };
    const q1 = q(.25), q3 = q(.75), r = q3 - q1;
    if (r > 0) { lo = Math.max(lo, q1 - 3 * r); hi = Math.min(hi, q3 + 3 * r); }
  }
  if (hi === lo) { hi = lo + 1; }
  return { lo, hi, over: xs.filter(x => x > hi).length, under: xs.filter(x => x < lo).length };
}

/** The run with the largest `metric` (the first in run order on a tie), or undefined when none has it. */
export function largest(runs: VaryRun[], metric: string): VaryRun | undefined {
  let best: VaryRun | undefined;
  for (const r of runs) {
    const v = r.numbers[metric];
    if (v !== null && v !== undefined && (best === undefined || v > (best.numbers[metric] as number))) best = r;
  }
  return best;
}

/** How tall the highest point stands over the floor, in floor widths. */
const RISE = .7;

/**
 * Where a point of the floor (`u`, `v` in 0..1) at height `h` (0..1) lands: the floor turned by `yaw` and seen from `pitch` above,
 * fitted in `width`×`height` for every turn (the floor's diagonal and the full height fit whichever way it is turned, so the
 * terrain does not grow or shrink while it is dragged). `depth` is larger nearer the viewer (drawn last).
 */
export function project(u: number, v: number, h: number, yaw: number, pitch: number, width: number, height: number, zoom = 1) {
  const x = u - .5, z = v - .5;
  const rx = x * Math.cos(yaw) - z * Math.sin(yaw), rz = x * Math.sin(yaw) + z * Math.cos(yaw);
  const half = Math.SQRT1_2, sin = Math.sin(pitch), cos = Math.cos(pitch), pad = 28;
  const tall = 2 * half * sin + RISE * cos;
  const size = Math.min((width - 2 * pad) / (2 * half), (height - 2 * pad) / tall) * zoom;
  // The top of the drawing is the highest point over the far corner; the floor's near corner is at the bottom.
  const top = (height - size * tall) / 2 + size * (half * sin + RISE * cos);
  return { x: width / 2 + rx * size, y: top + rz * size * sin - h * size * RISE * cos, depth: rz };
}

/** When the `i`-th of `n` runs lands (ms from the start), so that all land in about two seconds however many there are. */
export function landsAt(i: number, n: number): number {
  return n <= 1 ? 0 : i * Math.min(12, 2000 / n);
}

const median = (xs: number[]) => {
  if (xs.length === 0) return null;
  const s = [...xs].sort((a, b) => a - b), m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
};
const quantile = (xs: number[], p: number) => {
  const s = [...xs].sort((a, b) => a - b), i = (s.length - 1) * p, a = Math.floor(i);
  return s[a] + (s[Math.min(a + 1, s.length - 1)] - s[a]) * (i - a);
};
const known = (v: number | null | undefined): v is number => v !== null && v !== undefined && Number.isFinite(v);

/**
 * Each run's neighbours' median of `metric` (2026-12-01 4.2): the runs where one name only is one step away in its
 * values (at most 2 per name), the run itself not counted; null when fewer than 2 of them have the number. A lone spike sinks.
 */
export function neighbourMedians(data: VaryRuns, metric: string): Map<number, number | null> {
  const steps = data.names.map((_, k) => levels(data.runs, k));
  const key = (values: number[]) => values.join("|");
  const byKey = new Map(data.runs.map(r => [key(r.values), r]));
  const out = new Map<number, number | null>();
  for (const r of data.runs) {
    const near: number[] = [];
    data.names.forEach((_, k) => {
      const i = steps[k].indexOf(r.values[k]);
      for (const j of [i - 1, i + 1]) {
        if (j < 0 || j >= steps[k].length) continue;
        const v = byKey.get(key(r.values.map((x, n) => n === k ? steps[k][j] : x)))?.numbers[metric];
        if (known(v)) near.push(v);
      }
    });
    out.set(r.seq, near.length >= 2 ? median(near) : null);
  }
  return out;
}

/** For name `k`: at each of its values, the median and the 25〜75% of `metric` over every run with that value (the others at all theirs). */
export function effectOf(runs: VaryRun[], k: number, metric: string): { value: number; median: number; low: number; high: number; n: number }[] {
  return levels(runs, k).flatMap(value => {
    const xs = runs.filter(r => r.values[k] === value).map(r => r.numbers[metric]).filter(known);
    return xs.length ? [{ value, median: median(xs)!, low: quantile(xs, .25), high: quantile(xs, .75), n: xs.length }] : [];
  });
}

/**
 * The runs no other run beats on both `gain` (larger) and `drop` (smaller): for each, no run has a gain as large or larger and a drop
 * as small or smaller with one of them strictly. In the order of the drop, to be joined by a line. Runs without both numbers are left out.
 */
export function frontier(runs: VaryRun[], gain: string, drop: string): VaryRun[] {
  // By the drop (then the gain, larger first): a run is on the edge when no run before it has a larger gain, or it ties the
  // last on both (neither is better). O(n log n), for thousands of runs.
  const pts = runs.filter(r => known(r.numbers[gain]) && known(r.numbers[drop]))
    .sort((a, b) => (a.numbers[drop] as number) - (b.numbers[drop] as number) || (b.numbers[gain] as number) - (a.numbers[gain] as number));
  const out: VaryRun[] = [];
  let best = -Infinity;
  for (const r of pts) {
    const g = r.numbers[gain] as number, d = r.numbers[drop] as number, last = out[out.length - 1];
    if (g > best) { out.push(r); best = g; }
    else if (last && g === last.numbers[gain] && d === last.numbers[drop]) out.push(r);
  }
  return out;
}

/** Spearman's rank correlation of two lists of the same runs (average ranks on ties), or null with fewer than 3. */
export function rankCorrelation(xs: number[], ys: number[]): number | null {
  if (xs.length < 3 || xs.length !== ys.length) return null;
  const ranks = (v: number[]) => {
    const order = v.map((x, i) => [x, i] as const).sort((a, b) => a[0] - b[0]);
    const r = new Array<number>(v.length);
    for (let i = 0; i < order.length;) {
      let j = i;
      while (j + 1 < order.length && order[j + 1][0] === order[i][0]) j++;
      for (let k = i; k <= j; k++) r[order[k][1]] = (i + j) / 2 + 1;
      i = j + 1;
    }
    return r;
  };
  const a = ranks(xs), b = ranks(ys), n = a.length, ma = (n + 1) / 2;
  let num = 0, da = 0, db = 0;
  for (let i = 0; i < n; i++) { num += (a[i] - ma) * (b[i] - ma); da += (a[i] - ma) ** 2; db += (b[i] - ma) ** 2; }
  return da && db ? num / Math.sqrt(da * db) : null;
}

/**
 * The learn part against the test part of `metric` (the screen's own count until the Service sends `split`): the
 * runs with both, their rank correlation, the run largest in learning (the first on a tie) with its test value and rank (1 = largest),
 * and the test's median and largest. Undefined when the result has no `learn_`・`test_` columns of it.
 */
export function learnTest(data: VaryRuns, metric: string) {
  const l = `learn_${metric}`, t = `test_${metric}`;
  if (!data.metrics.includes(l) || !data.metrics.includes(t)) return undefined;
  const runs = data.runs.filter(r => known(r.numbers[l]) && known(r.numbers[t]));
  const tests = runs.map(r => r.numbers[t] as number);
  const picked = largest(runs, l);
  const rank = picked ? 1 + tests.filter(v => v > (picked.numbers[t] as number)).length : undefined;
  return {
    runs, learn: l, test: t,
    rankCorr: rankCorrelation(runs.map(r => r.numbers[l] as number), tests),
    picked, pickedRank: rank,
    testMedian: median(tests), testMax: tests.length ? Math.max(...tests) : null,
  };
}

/** The `fx_trial` query of one run: the vary query with each name written over by its value (in brackets, as the Service does). */
export function trialOfRun(query: Record<string, unknown>, names: string[], values: number[]): Record<string, unknown> {
  const put = (text: string) => names.reduce((t, n, k) => t.replace(new RegExp(`(?<![A-Za-z0-9_.$])${n}(?![A-Za-z0-9_])`, "g"), `(${values[k]})`), text);
  const alone = (text: string) => names.indexOf(text.trim());
  const deep = (v: unknown): unknown => typeof v === "string" ? put(v) : Array.isArray(v) ? v.map(deep)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, deep(x)])) : v;
  // A width or the bars held written as a name alone (`"max_bars": "held"`) takes the number itself: max_bars takes a whole number only.
  const side = (v: unknown): unknown => v && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).map(([k, x]) =>
    [k, FIELDS.includes(k) && typeof x === "string" && alone(x) >= 0 ? values[alone(x)] : deep(x)])) : deep(v);
  // A time of the hours holding a name is its value in minutes since 00:00 in Japan, written `HH:MM` (qql.md 2.11c).
  const time = (v: unknown): unknown => typeof v === "string" && alone(v) >= 0 ? clock(values[alone(v)]) : Array.isArray(v) ? v.map(time)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, time(x)])) : v;
  // Only the keys fx_trial takes (it refuses any other): the keys of fx_trial_vary alone (vary, narrow, hold, effects, daily, auto…) are
  // left out whatever they are, so a key added to fx_trial_vary later is never sent. A run of several pairs is no one pair's fx_trial.
  const rest = Object.fromEntries(Object.entries(query).filter(([k]) => TRIAL_KEYS.includes(k)));
  return { ...rest, kind: "fx_trial", let: deep(rest.let), long: side(rest.long), short: side(rest.short), ...(rest.hours ? { hours: time(rest.hours) } : {}), limit: 5000, order: "desc" };
}

const FIELDS = ["stop_loss", "take_profit", "max_bars"];

/** The keys an `fx_trial` takes (qql.md 2.11; the Service refuses any other with QQL_INVALID_QUERY). */
const TRIAL_KEYS = ["kind", "asset", "frame", "from", "to", "day_start", "let", "long", "short", "slippage_bps", "commission_rate", "limit", "order",
  "spread_bps", "carry_bps_per_day", "strategy", "trade_stats", "horizons", "expected", "stop_first", "hours", "until"];
const clock = (minutes: number) => `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;

/**
 * The height on the floor's grid (`xs` across, `ys` deep): each cell the mean of the runs there (the other names held, as `runs`
 * already are), null where none ran or none has the number.
 */
export function gridOf(runs: VaryRun[], xk: number, yk: number | undefined, xs: number[], ys: number[], heightOf: (r: VaryRun) => number | null | undefined): (number | null)[][] {
  const sum = ys.map(() => xs.map(() => 0)), count = ys.map(() => xs.map(() => 0));
  for (const r of runs) {
    const v = heightOf(r);
    if (!known(v)) continue;
    const i = xs.indexOf(r.values[xk]), j = yk === undefined ? 0 : ys.indexOf(r.values[yk]);
    if (i < 0 || j < 0) continue;
    sum[j][i] += v; count[j][i] += 1;
  }
  return sum.map((row, j) => row.map((t, i) => count[j][i] ? t / count[j][i] : null));
}

/** The grid with its empty cells filled from their filled neighbours (for drawing a surface only; a run's number is never changed). */
export function fillGaps(grid: (number | null)[][]): number[][] | undefined {
  const g = grid.map(r => [...r]);
  if (!g.some(r => r.some(known))) return undefined;
  for (let pass = 0; pass < g.length + (g[0]?.length ?? 0) && g.some(r => r.some(v => v === null)); pass++) {
    const next = g.map(r => [...r]);
    g.forEach((row, j) => row.forEach((v, i) => {
      if (v !== null) return;
      const near = [g[j - 1]?.[i], g[j + 1]?.[i], row[i - 1], row[i + 1]].filter(known);
      if (near.length) next[j][i] = near.reduce((a, b) => a + b, 0) / near.length;
    }));
    g.splice(0, g.length, ...next);
  }
  return g as number[][];
}

/**
 * The grid sampled finer (n across, m down), for drawing a surface between the runs: a cubic curve through the neighbouring runs
 * (Catmull-Rom; beyond an edge the line through the last two runs goes on, so a plane stays a plane), held inside the four runs
 * round each cell so it never rises above or sinks below the runs it is drawn between (no peak that was not tried).
 */
export function upsample(grid: number[][], n: number, m: number): number[][] {
  const rows = grid.length, cols = grid[0].length;
  // A value of the grid, the lines past each edge carried on straight.
  const cell = (i: number, j: number): number => {
    if (cols > 1 && i < 0) return 2 * cell(0, j) - cell(1, j);
    if (cols > 1 && i > cols - 1) return 2 * cell(cols - 1, j) - cell(cols - 2, j);
    if (rows > 1 && j < 0) return 2 * cell(i, 0) - cell(i, 1);
    if (rows > 1 && j > rows - 1) return 2 * cell(i, rows - 1) - cell(i, rows - 2);
    return grid[Math.min(rows - 1, Math.max(0, j))][Math.min(cols - 1, Math.max(0, i))];
  };
  const cubic = (p0: number, p1: number, p2: number, p3: number, t: number) =>
    p1 + .5 * t * (p2 - p0 + t * (2 * p0 - 5 * p1 + 4 * p2 - p3 + t * (3 * (p1 - p2) + p3 - p0)));
  const at = (u: number, v: number) => {
    const x = u * (cols - 1), y = v * (rows - 1);
    const i = cols > 1 ? Math.min(Math.floor(x), cols - 2) : 0, j = rows > 1 ? Math.min(Math.floor(y), rows - 2) : 0;
    const fx = x - i, fy = y - j;
    const row = (jj: number) => cols > 1 ? cubic(cell(i - 1, jj), cell(i, jj), cell(i + 1, jj), cell(i + 2, jj), fx) : cell(0, jj);
    const value = rows > 1 ? cubic(row(j - 1), row(j), row(j + 1), row(j + 2), fy) : row(0);
    const corners = [cell(i, j), cell(Math.min(i + 1, cols - 1), j), cell(i, Math.min(j + 1, rows - 1)), cell(Math.min(i + 1, cols - 1), Math.min(j + 1, rows - 1))];
    return Math.min(Math.max(...corners), Math.max(Math.min(...corners), value));
  };
  return Array.from({ length: m }, (_, j) => Array.from({ length: n }, (_, i) => at(n > 1 ? i / (n - 1) : .5, m > 1 ? j / (m - 1) : .5)));
}

/** The lines where the sampled surface crosses `level` (marching squares), as segments in floor coordinates (u, v in 0..1). */
export function contour(fine: number[][], level: number): [number, number, number, number][] {
  const m = fine.length, n = fine[0]?.length ?? 0, out: [number, number, number, number][] = [];
  if (m < 2 || n < 2) return out;
  const u = (i: number) => i / (n - 1), v = (j: number) => j / (m - 1);
  for (let j = 0; j < m - 1; j++) for (let i = 0; i < n - 1; i++) {
    const a = fine[j][i], b = fine[j][i + 1], c = fine[j + 1][i + 1], d = fine[j + 1][i];
    const pts: [number, number][] = [];
    const edge = (p: number, q: number, x1: number, y1: number, x2: number, y2: number) => {
      if ((p < level) !== (q < level)) { const t = (level - p) / (q - p); pts.push([x1 + (x2 - x1) * t, y1 + (y2 - y1) * t]); }
    };
    edge(a, b, u(i), v(j), u(i + 1), v(j));
    edge(b, c, u(i + 1), v(j), u(i + 1), v(j + 1));
    edge(c, d, u(i + 1), v(j + 1), u(i), v(j + 1));
    edge(d, a, u(i), v(j + 1), u(i), v(j));
    if (pts.length >= 2) out.push([pts[0][0], pts[0][1], pts[1][0], pts[1][1]]);
    if (pts.length === 4) out.push([pts[2][0], pts[2][1], pts[3][0], pts[3][1]]);
  }
  return out;
}

/** In the order run: each run's `metric` and the largest so far (the line that only rises the more runs are tried). */
export function runningLargest(runs: VaryRun[], metric: string): { seq: number; value: number | null; largest: number | null }[] {
  let top: number | null = null;
  return [...runs].sort((a, b) => a.seq - b.seq).map(r => {
    const v = r.numbers[metric];
    if (known(v) && (top === null || v > top)) top = v;
    return { seq: r.seq, value: known(v) ? v : null, largest: top };
  });
}

/** The names whose value in `run` is the smallest or largest tried (nothing was tried past it on that side). */
export function atRangeEdge(data: VaryRuns, run: VaryRun): { name: string; side: "low" | "high" }[] {
  return data.names.flatMap((name, k): { name: string; side: "low" | "high" }[] => {
    const ls = levels(data.runs, k);
    if (ls.length < 3) return [];
    return run.values[k] === ls[0] ? [{ name, side: "low" as const }] : run.values[k] === ls[ls.length - 1] ? [{ name, side: "high" as const }] : [];
  });
}

/** The equity of an fx_trial's trades in pips, in the order they closed (the trades come newest first). */
export function equityOfTrades(columns: string[], rows: unknown[][]): { t: number; pips: number; total: number; side: string }[] {
  const exit = columns.indexOf("exit_time"), pips = columns.indexOf("pips"), side = columns.indexOf("side");
  if (exit < 0 || pips < 0) return [];
  let total = 0;
  return rows.map(r => ({ t: Date.parse(String(r[exit])), pips: Number(r[pips]), side: String(r[side]) }))
    .filter(x => Number.isFinite(x.t) && Number.isFinite(x.pips)).sort((a, b) => a.t - b.t)
    .map(x => { total += x.pips; return { ...x, total }; });
}

/**
 * The spread of `metric` over every run counted (System Parameter Permutation: all the runs tried read as what the rule may give,
 * not the largest alone): the median, the 5% and 95% points, and the largest, with how many runs had the number. Undefined with none.
 */
export function spreadOf(values: (number | null | undefined)[]): { n: number; low: number; median: number; high: number; largest: number } | undefined {
  const xs = values.filter(known);
  if (xs.length === 0) return undefined;
  return { n: xs.length, low: quantile(xs, .05), median: quantile(xs, .5), high: quantile(xs, .95), largest: Math.max(...xs) };
}

/**
 * Scattered runs (`sample`): no two runs share a value, so a name's effect is read by cutting its values into `bins` parts of about
 * the same count of runs, each with the range of the name's values in it and the median and 25〜75% of `metric` there.
 */
export function binnedEffect(runs: VaryRun[], k: number, metric: string, bins = 8): { from: number; to: number; mid: number; median: number; low: number; high: number; n: number }[] {
  const pts = runs.filter(r => known(r.numbers[metric])).sort((a, b) => a.values[k] - b.values[k]);
  const parts = Math.max(1, Math.min(bins, Math.floor(pts.length / 3)));
  return Array.from({ length: parts }, (_, i) => pts.slice(Math.floor(i * pts.length / parts), Math.floor((i + 1) * pts.length / parts))).flatMap(part => {
    if (!part.length) return [];
    const xs = part.map(r => r.numbers[metric] as number), vs = part.map(r => r.values[k]);
    return [{ from: vs[0], to: vs[vs.length - 1], mid: median(vs)!, median: median(xs)!, low: quantile(xs, .25), high: quantile(xs, .75), n: part.length }];
  });
}

/** `n` values over a range of a scattered run (`vary` with `from`/`to`): whole numbers kept whole and unique, by ratio when `log`. */
export function axisValues(v: { from: number; to: number; whole?: boolean; step?: number; scale?: string }, n = 12): number[] {
  const { from, to } = v;
  const raw = Array.from({ length: n }, (_, i) => v.scale === "log" && from > 0 ? from * Math.pow(to / from, i / (n - 1)) : from + (to - from) * i / (n - 1));
  const shaped = raw.map(x => v.whole ? Math.round(x) : v.step ? from + Math.round((x - from) / v.step) * v.step : Number(x.toPrecision(4)));
  return [...new Set(shaped)].filter(x => x >= from - 1e-12 && x <= to + 1e-12);
}

/**
 * The slice of a search (user 12-05, the terrain of AI Edge): its two names that tell most (effects, widest first) on a grid, the
 * other names held at `held` (the first place's values), on the period searched only (to `hold.from`), as one fx_trial_vary.
 * Undefined when the search did not range names or has fewer than two.
 */
export function sliceQuery(written: Record<string, unknown>, axes: [string, string], held: Record<string, number>, n = 12): Record<string, unknown> | undefined {
  const vary = Array.isArray(written.vary) ? written.vary as { name: string; from?: number; to?: number; whole?: boolean; step?: number; scale?: string }[] : [];
  const ranged = axes.map(a => vary.find(v => v.name === a));
  if (ranged.some(v => !v || typeof v.from !== "number" || typeof v.to !== "number")) return undefined;
  const others = vary.map(v => v.name).filter(nm => !axes.includes(nm));
  if (others.some(nm => typeof held[nm] !== "number")) return undefined;
  const fixed = trialOfRun(written, others, others.map(nm => held[nm]));
  const { limit: _limit, order: _order, effects: _effects, narrow: _narrow, hold: _hold, search: _search, ...rest } = fixed;
  void _limit; void _order; void _effects; void _narrow; void _hold; void _search;
  const holdFrom = (written.hold as { from?: unknown } | undefined)?.from;
  return { ...rest, kind: "fx_trial_vary", ...(typeof holdFrom === "string" ? { to: holdFrom } : {}),
    vary: ranged.map(v => ({ name: v!.name, values: axisValues(v as { from: number; to: number }, n) })) };
}

/**
 * An axis name that fits `room` (px): the name as it is, else its start and an ellipsis (a long `@comment` is the name; the screen's
 * line under the chart and its label keep the whole). `measure` is the canvas' own `measureText(...).width`.
 */
export function fitName(name: string, room: number, measure: (text: string) => number): string {
  if (measure(name) <= room) return name;
  const chars = [...name];
  let n = chars.length;
  while (n > 1 && measure(chars.slice(0, n).join("") + "…") > room) n--;
  return chars.slice(0, n).join("") + "…";
}

/** The x a centred text of width `w` is drawn at so that it stays inside a canvas `width` wide, `margin` from both sides. */
export const keepInside = (x: number, w: number, width: number, margin = 4): number =>
  Math.min(Math.max(x, w / 2 + margin), width - w / 2 - margin);
