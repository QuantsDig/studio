import { useEffect, useMemo, useRef, useState } from "react";
import { VaryEffects, VaryFrontier, VaryHistory, VaryLearnTest } from "./FxVaryCharts";
import { VaryPicked } from "./FxVaryPicked";
import { useMeasuredWidth } from "./StrategyChart";
import { t, useLang } from "./i18n";
import { tn } from "./i18n/nodes";
import { dotSep, runsText } from "./varyText";
import { useResolvedTheme } from "./theme";
import { HEIGHTS, atRangeEdge, fitName, keepInside, contour, fillGaps, gridOf, heightSpan, landsAt, levels, neighbourMedians, onAxes, outcomeOf, gainOf, project, spreadOf, stageCounts, upsample, type VaryRun, type VaryRuns } from "./fxVaryLogic";

/** The names of the numbers, as the result's other tables call them. */
// Getters: the name is read when it is asked for, so it follows the language of the screen.
export const HEIGHT_NAMES: Record<string, string> = {
  get sum_pips() { return t("vary.h.sumPips"); },
  get profit_factor() { return t("vary.h.profitFactor"); },
  get mean_pips() { return t("vary.h.meanPips"); },
  get win_rate() { return t("vary.h.winRate"); },
  get trades() { return t("vary.h.trades"); },
  get sum_return() { return t("vary.h.sumReturn"); },
  get wins() { return t("vary.h.wins"); },
  get losses() { return t("vary.h.losses"); },
  get mean_return() { return t("vary.h.meanReturn"); },
  get gross_profit() { return t("vary.h.grossProfit"); },
  get gross_loss() { return t("vary.h.grossLoss"); },
  get mean_bars() { return t("vary.h.meanBars"); },
  get max_drawdown_pips() { return t("vary.h.maxDrawdownPips"); },
  get recovery() { return t("vary.h.recovery"); },
  get week_t() { return t("vary.h.weekT"); },
  get sum_pips_ex_top() { return t("vary.h.sumPipsExTop"); },
  get top_removed() { return t("vary.h.topRemoved"); },
  get positive_weeks() { return t("vary.h.positiveWeeks"); },
  get underwater_days() { return t("vary.h.underwaterDays"); },
  get weeks() { return t("vary.h.weeks"); },
  get weeks_traded() { return t("vary.h.weeksTraded"); },
  get worst_trade_pips() { return t("vary.h.worstTradePips"); },
  get positive_pairs() { return t("vary.h.positivePairs"); },
  get day_ratio() { return t("vary.h.dayRatio"); },
  get neighbor_overlap() { return t("vary.h.neighborOverlap"); },
  get mean_return_difference() { return t("vary.h.meanReturnDifference"); },
  get return_per_day_difference() { return t("vary.h.returnPerDayDifference"); },
  get win_share_difference() { return t("vary.h.winShareDifference"); },
  get return_per_day() { return t("vary.h.returnPerDay"); },
  get win_share() { return t("vary.h.winShare"); },
};
const WIN = "#1f6fb5", LOSS = "#d9731a", FLAT = "#8a93a3";
const HEIGHT = 460;
/** How near the terrain starts (the fit leaves room for every turn, so it starts a little nearer than the fit). */
const ZOOM = 1.22;
/** The slow turn: one round in about 40 seconds (the angle follows the clock, so a slow screen shows fewer frames, not a slower turn). */
const SPIN_PER_SECOND = (2 * Math.PI) / 40;
/**
 * The time between one turn and the next, given what a turn costs (ms of drawing): at most about 30 turns a second, and never more than a
 * third of the time spent drawing, so on a slow screen (many points) the turn shows fewer frames and typing and the menus stay light.
 */
/** While it turns, the surface is cut into at most this many cells a side and the points' glows are left off above this many points (every point stays). */
export const TURNING_MESH = 32;
export const TURNING_GLOWS = 1500;
export const spinWait = (cost: number) => Math.max(33, cost * 3);

export function numberText(metric: string, v: number | null | undefined): string {
  if (v === null || v === undefined) return "—";
  const bare = metric.replace(/^(learn|test)_/, "");
  if (bare !== metric) return numberText(bare, v);
  if (metric === "win_rate" || metric === "positive_weeks" || metric === "neighbor_overlap" || metric === "win_share") return `${(v * 100).toFixed(1)}%`;
  // A stock search: returns in % (a day's to 3 places), a share's difference in points, each with its sign.
  if (metric === "win_share_difference") return t("vary.pp", { n: `${v > 0 ? "+" : ""}${(v * 100).toFixed(1)}` });
  if (metric === "return_per_day" || metric === "return_per_day_difference") return `${v > 0 ? "+" : ""}${(v * 100).toFixed(3)}%`;
  if (metric === "mean_return_difference") return `${v > 0 ? "+" : ""}${(v * 100).toFixed(2)}%`;
  if (metric === "recovery" || metric === "week_t") return v.toFixed(2);
  if (metric === "day_ratio") return `${v > 0 ? "+" : ""}${v.toFixed(3)}`;
  if (metric === "max_drawdown_pips") return v.toFixed(1);
  if (metric === "underwater_days" || metric === "weeks" || metric === "weeks_traded" || metric === "top_removed" || metric === "positive_pairs") return String(v);
  if (metric.endsWith("_return") || metric === "gross_profit" || metric === "gross_loss") return `${(v * 100).toFixed(2)}%`;
  if (metric === "trades" || metric === "wins" || metric === "losses") return String(v);
  if (metric === "profit_factor") return v.toFixed(2);
  if (metric === "mean_bars") return v.toFixed(1);
  return `${v > 0 ? "+" : ""}${v.toFixed(1)}`;
}

/** A number's name; the parts of a split say which part. */
export function metricName(m: string): string {
  const bare = m.replace(/^(learn|test)_/, "");
  return bare === m ? HEIGHT_NAMES[m] ?? m : m.startsWith("learn_") ? t("vary.part.learn", { name: HEIGHT_NAMES[bare] ?? bare }) : t("vary.part.test", { name: HEIGHT_NAMES[bare] ?? bare });
}

/** A run's number in words: a profit factor without a loss is 「損失なし」 (not a number). */
export function runNumberText(metric: string, r: VaryRun): string {
  const v = r.numbers[metric];
  const bare = metric.replace(/^(learn|test)_/, ""), part = metric.slice(0, metric.length - bare.length);
  if (bare === "profit_factor" && (v === null || v === undefined) && r.numbers[`${part}trades`] && !r.numbers[`${part}losses`]) return t("vary.noLoss");
  return numberText(metric, v);
}

/** Without motion when the person asked for less (the runs are all there at once). */
/**
 * A point's glow, drawn once per colour and stamped for every point (a gradient made per point per frame was the cost at
 * thousands of runs). At twice the size for sharp screens; undefined where a canvas cannot be made (tests).
 */
const glows = new Map<string, HTMLCanvasElement | null>();
function glow(r: number, g: number, b: number): HTMLCanvasElement | undefined {
  const key = `${r},${g},${b}`;
  if (!glows.has(key)) {
    const c = typeof document !== "undefined" ? document.createElement("canvas") : null;
    const x = c?.getContext("2d");
    if (c && x) {
      c.width = c.height = 40;
      const halo = x.createRadialGradient(20, 20, 0, 20, 20, 20);
      halo.addColorStop(0, `rgba(${r},${g},${b},.55)`); halo.addColorStop(1, `rgba(${r},${g},${b},0)`);
      x.fillStyle = halo; x.fillRect(0, 0, 40, 40);
    }
    glows.set(key, c && x ? c : null);
  }
  return glows.get(key) ?? undefined;
}

const still = () => typeof window !== "undefined" && Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
/** The system's setting for less motion, followed while the page is open (it can be turned on or off at any time). */
function useStill() {
  const [quiet, setQuiet] = useState(still);
  useEffect(() => {
    const query = typeof window !== "undefined" ? window.matchMedia?.("(prefers-reduced-motion: reduce)") : undefined;
    if (!query) return;
    const read = () => setQuiet(query.matches);
    read();
    if (query.addEventListener) query.addEventListener("change", read); else query.addListener?.(read);
    return () => { if (query.removeEventListener) query.removeEventListener("change", read); else query.removeListener?.(read); };
  }, []);
  return quiet;
}

/**
 * The runs of one fx_trial_vary as points on a terrain (2026-12-01, the user's request: the test results should come falling down from above): two
 * names varied on the floor, the height a number chosen, each run falling in in the order it was run. Blue when its pips summed
 * are above 0, orange below. The largest is ringed and said with the count of runs; nothing is called good. Drag to turn it.
 */
/** The words each name is shown by, of the names' infos of 値を振る (FxVaryRunner, FxVarySlice), for the `labels` of FxVaryTerrain. */
export function labelsOf(infos: Record<string, { label?: string }>): Record<string, string> {
  return Object.fromEntries(Object.entries(infos).filter(([, i]) => i.label).map(([n, i]) => [n, i.label!]));
}

export function FxVaryTerrain({ data, total, query, pair, live, axes, labels }: {
  data: VaryRuns; total: number; query?: Record<string, unknown>; pair?: string;
  /**
   * The words a name is shown by on the screen that ran it (値を振る: 「利確の幅（値に対する比）」 for take_profit), so the axes say what its
   * fields and headings say (D: the axes said take_profit under a heading of 利確の幅). Absent (a QQL result): the names as written.
   */
  labels?: Record<string, string>;
  /** The runs arrive as they are done (a vary run streamed): each lands as it arrives. */
  live?: boolean;
  /** The values each name is tried at (from the query), so the floor does not move while the runs arrive. */
  axes?: number[][];
}) {
  // On the canvas the words alone; in the fields the words with the name in the query after them, so the two can be told apart and found.
  const shortName = (n: string) => labels?.[n] ?? n;
  const longName = (n: string) => labels?.[n] && labels[n] !== n ? t("vter.long", { label: labels[n], name: n }) : n;
  useLang();
  const theme = useResolvedTheme();
  const [ref, measured] = useMeasuredWidth();
  const width = Math.max(300, measured ?? 720);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [xAxis, setXAxis] = useState(0);
  const [yAxis, setYAxis] = useState(Math.min(1, data.names.length - 1));
  const [held, setHeld] = useState<Record<number, number>>(() => Object.fromEntries(data.names.map((_, k) => [k, levels(data.runs, k)[0]]).filter(([k]) => k !== 0 && k !== Math.min(1, data.names.length - 1))));
  const [metric, setMetric] = useState<string>(() => gainOf(data.metrics));
  // The height as the run's own number, or as its neighbours' median (a lone spike sinks; 2026-12-01 A).
  const [smooth, setSmooth] = useState(false);
  // Only the runs with at least this many trades (empty: all); the others are drawn faint and not counted (F).
  const [minTrades, setMinTrades] = useState("");
  const [capped, setCapped] = useState(true);
  const [view, setView] = useState<"3d" | "2d">("3d");
  const [surface, setSurface] = useState(true);
  const [zoom, setZoom] = useState(ZOOM);
  const [brush, setBrush] = useState<{ u1: number; v1: number; u2: number; v2: number }>();
  const [turn, setTurn] = useState({ yaw: -.65, pitch: .95 });
  // Turning by itself from the start (not where the system asks for less motion), until the figure is touched or the button is pressed.
  const quiet = useStill();
  const [spin, setSpin] = useState(true);
  // A mouse over the figure holds the turn (a point to read does not move away); the turn goes on when it leaves.
  const over = useRef(false);
  const [pointed, setPointed] = useState(false);
  // What the last drawing took (ms), for the turn to leave the page room on a slow screen.
  const drawMs = useRef(0);
  const [picked, setPicked] = useState<number>();
  const [hover, setHover] = useState<{ seq: number; x: number; y: number }>();
  const [landed, setLanded] = useState(() => still() ? data.runs.length : 0);
  const started = useRef(0);

  // Turning by itself right now: drawn lighter (a coarser surface, no glows round many points) and in full when it stops or a mouse holds it.
  const light = spin && !pointed && view === "3d" && !quiet;
  const flat = data.names.length === 1;
  const shown = useMemo(() => onAxes(data.runs, flat ? {} : Object.fromEntries(Object.entries(held).filter(([k]) => Number(k) !== xAxis && Number(k) !== yAxis))), [data.runs, held, xAxis, yAxis, flat]);
  // The floor's grid: the values the first stage tried (with refine the later stages sit between them, placed by their value).
  const base = useMemo(() => data.staged ? data.runs.filter(r => (r.stage ?? 0) === 0) : data.runs, [data]);
  const xs = useMemo(() => axes?.[xAxis] ? [...axes[xAxis]].sort((a, b) => a - b) : levels(base, xAxis), [base, xAxis, axes]);
  const ys = useMemo(() => flat ? [0] : axes?.[yAxis] ? [...axes[yAxis]].sort((a, b) => a - b) : levels(base, yAxis), [base, yAxis, flat, axes]);
  const stages = useMemo(() => data.staged ? stageCounts(data.runs) : undefined, [data]);
  const near = useMemo(() => smooth ? neighbourMedians(data, metric) : undefined, [data, metric, smooth]);
  const heightOf = (r: VaryRun) => near ? near.get(r.seq) ?? null : r.numbers[metric];
  const least = Number(minTrades);
  const passes = (r: VaryRun) => !minTrades.trim() || !Number.isFinite(least) || (r.numbers.trades ?? 0) >= least;
  const kept = useMemo(() => shown.filter(passes), [shown, minTrades]);
  // The other views count the runs the filter keeps, on every value of every name (not only those on the floor).
  const counting = useMemo(() => minTrades.trim() ? { ...data, runs: data.runs.filter(passes) } : data, [data, minTrades]);
  const span = useMemo(() => heightSpan(shown.map(heightOf).filter((v): v is number => v !== null && v !== undefined), capped), [shown, metric, capped, near]);
  const top = useMemo(() => {
    let best: VaryRun | undefined;
    for (const r of kept) { const v = heightOf(r); if (v !== null && v !== undefined && (best === undefined || v > (heightOf(best) as number))) best = r; }
    return best;
  }, [kept, metric, near]);
  const heights = HEIGHTS.filter(h => data.metrics.includes(h));
  // Every run counted (all values of every name, the trades filter kept), not only those on the floor. With refine the spread is
  // of the even grid (the later stages are crowded round the points chosen, and would lift it); the largest is of every run.
  const spread = useMemo(() => {
    const all = spreadOf(counting.runs.map(heightOf));
    const grid = data.staged ? spreadOf(counting.runs.filter(r => !r.stage).map(heightOf)) : all;
    return all && grid && { ...grid, largest: all.largest, all: all.n };
  }, [counting, metric, near]);
  // How much a run's trades are its neighbours' too, beside the neighbours' median.
  const overlap = useMemo(() => {
    const xs = kept.map(r => r.numbers.neighbor_overlap).filter((v): v is number => v !== null && v !== undefined).sort((a, b) => a - b);
    return xs.length ? (xs.length % 2 ? xs[(xs.length - 1) / 2] : (xs[xs.length / 2 - 1] + xs[xs.length / 2]) / 2) : null;
  }, [kept]);

  // Live: a run lands once it has arrived, and not before its turn at the pace of the replay (all the runs in about two seconds),
  // so a fast run still reads as falling and a slow one lands as it is done. The time each lands is kept for its fall.
  const arrived = useRef(new Map<number, number>());
  const liveStart = useRef<number | undefined>(undefined);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!live) return;
    const now = performance.now();
    liveStart.current ??= now;
    if (still() || typeof requestAnimationFrame !== "function") { setLanded(data.runs.length); return; }
    for (const r of data.runs) if (!arrived.current.has(r.seq)) arrived.current.set(r.seq, Math.max(now, liveStart.current + landsAt(r.seq, total)));
    let frame = 0;
    const step = () => {
      const t = performance.now();
      let k = 0;
      while (k < data.runs.length && (arrived.current.get(data.runs[k].seq) ?? Infinity) <= t) k++;
      setLanded(k);
      setTick(x => x + 1);
      if (k < data.runs.length || t - (arrived.current.get(data.runs[data.runs.length - 1].seq) ?? 0) < 400) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [data.runs, live]);

  // Falling in: once per result, in the order run.
  useEffect(() => {
    if (live) return;
    if (still() || typeof requestAnimationFrame !== "function") { setLanded(data.runs.length); return; }
    started.current = performance.now();
    let frame = 0;
    const step = () => {
      const t = performance.now() - started.current;
      const n = data.runs.length;
      let k = 0;
      while (k < n && landsAt(k, n) <= t) k++;
      setLanded(k);
      if (k < n || t < landsAt(n - 1, n) + 400) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [data.runs, live]);

  // 2D: the floor seen from above (横 across, 奥 up), for reading the contours and drawing a box round some runs.
  const PAD2 = { l: 52, r: 18, t: 18, b: 40 };
  const flatAt = (u: number, v: number) => ({ x: PAD2.l + u * (width - PAD2.l - PAD2.r), y: HEIGHT - PAD2.b - v * (HEIGHT - PAD2.t - PAD2.b), depth: 0 });
  // Without refine a run sits at its value's place in the grid; with refine, at its value between the grid's ends.
  const along = (vals: number[], v: number) => vals.length < 2 ? .5 : data.staged ? (v - vals[0]) / (vals[vals.length - 1] - vals[0]) : vals.indexOf(v) / (vals.length - 1);
  const uvOf = (r: VaryRun) => ({ u: along(xs, r.values[xAxis]), v: flat ? .5 : along(ys, r.values[yAxis]) });
  const norm = (value: number | null | undefined) => value === null || value === undefined ? 0 : (Math.min(span.hi, Math.max(span.lo, value)) - span.lo) / (span.hi - span.lo);
  const at3 = (u: number, v: number, h: number) => project(u, v, h, turn.yaw, turn.pitch, width, HEIGHT, zoom);
  const place = (r: VaryRun, fall = 0) => {
    const { u, v } = uvOf(r);
    const value = heightOf(r);
    const h = norm(value);
    return { ...(view === "2d" ? flatAt(u, v) : at3(u, v, h + fall)), h, value };
  };
  // The surface between the runs (an estimate for the eye: the runs on the floor's grid, the gaps filled from their neighbours,
  // sampled finer); never a run of its own.
  const fine = useMemo(() => {
    if (flat || xs.length < 2 || ys.length < 2) return undefined;
    const filled = fillGaps(gridOf(shown.filter(passes), xAxis, yAxis, xs, ys, heightOf));
    if (!filled) return undefined;
    // Fine enough that the cells and the contours read as a smooth surface (2D cells a few pixels across; 3D quads kept fewer).
    const most = view === "2d" ? 120 : light ? TURNING_MESH : 64;
    const n = Math.min(most, Math.max(xs.length * 8, 32)), m = Math.min(most, Math.max(ys.length * 8, 32));
    return upsample(filled, n, m);
  }, [shown, xs, ys, xAxis, yAxis, metric, near, minTrades, flat, view, light]);

  useEffect(() => {
    const c = canvas.current;
    const g = c?.getContext?.("2d");
    if (!c || !g) return;
    const drawStart = performance.now();
    const ratio = window.devicePixelRatio || 1;
    c.width = width * ratio; c.height = HEIGHT * ratio;
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    // The stage: dark whatever the theme, so the points can glow.
    const bg = g.createRadialGradient(width * .55, HEIGHT * .35, 20, width * .5, HEIGHT * .5, Math.max(width, HEIGHT) * .75);
    bg.addColorStop(0, "#12223d"); bg.addColorStop(1, "#060b16");
    g.fillStyle = bg; g.fillRect(0, 0, width, HEIGHT);
    const pt = (u: number, v: number, h: number) => view === "2d" ? flatAt(u, v) : at3(u, v, h);
    const zeroH = span.lo < 0 && span.hi > 0 ? norm(0) : undefined;
    const tint = (value: number, alpha: number, light: number) => {
      const [r, gg, b] = value > 0 ? [46, 124, 214] : value < 0 ? [222, 120, 32] : [138, 147, 163];
      const k = .55 + .45 * light;
      return `rgba(${Math.round(r * k + 255 * (1 - k) * .15)},${Math.round(gg * k + 255 * (1 - k) * .15)},${Math.round(b * k + 255 * (1 - k) * .15)},${alpha})`;
    };
    // The floor's grid.
    g.lineWidth = 1; g.strokeStyle = "rgba(140,175,230,.16)";
    const lines = (n: number, across: boolean) => {
      for (let i = 0; i < n; i++) {
        const t = n > 1 ? i / (n - 1) : .5;
        const a = across ? pt(t, 0, 0) : pt(0, t, 0), b = across ? pt(t, 1, 0) : pt(1, t, 0);
        g.beginPath(); g.moveTo(a.x, a.y); g.lineTo(b.x, b.y); g.stroke();
      }
    };
    lines(Math.min(xs.length, 16), true);
    if (!flat) lines(Math.min(ys.length, 16), false);
    if (fine && surface) {
      const m = fine.length, n = fine[0].length;
      const value = (i: number, j: number) => fine[j][i];
      if (view === "2d") {
        // Cells coloured by the height, the contours over them.
        const cw = (width - PAD2.l - PAD2.r) / (n - 1), ch = (HEIGHT - PAD2.t - PAD2.b) / (m - 1);
        for (let j = 0; j < m; j++) for (let i = 0; i < n; i++) {
          const p = flatAt(i / (n - 1), j / (m - 1)), v = value(i, j);
          g.fillStyle = tint(v, .12 + .5 * Math.abs(norm(v) - (zeroH ?? 0)), norm(v));
          g.fillRect(p.x - cw / 2, p.y - ch / 2, cw + .5, ch + .5);
        }
      } else {
        // The quads, the far ones first, shaded by how they face a light from the upper left.
        const quads: { d: number; pts: { x: number; y: number }[]; v: number; light: number }[] = [];
        for (let j = 0; j < m - 1; j++) for (let i = 0; i < n - 1; i++) {
          const corners = [[i, j], [i + 1, j], [i + 1, j + 1], [i, j + 1]].map(([a, b]) => ({ ...at3(a / (n - 1), b / (m - 1), norm(value(a, b))), v: value(a, b) }));
          const dzdx = norm(value(i + 1, j)) - norm(value(i, j)), dzdy = norm(value(i, j + 1)) - norm(value(i, j));
          const light = Math.max(0, Math.min(1, .6 - dzdx * 2.2 + dzdy * 1.4));
          quads.push({ d: corners.reduce((t, c) => t + c.depth, 0) / 4, pts: corners, v: corners.reduce((t, c) => t + c.v, 0) / 4, light });
        }
        quads.sort((a, b) => a.d - b.d);
        for (const q of quads) {
          g.beginPath(); g.moveTo(q.pts[0].x, q.pts[0].y);
          for (const p of q.pts.slice(1)) g.lineTo(p.x, p.y);
          g.closePath();
          g.fillStyle = tint(q.v, .32 + .25 * q.light, q.light); g.fill();
          g.strokeStyle = "rgba(200,225,255,.07)"; g.stroke();
        }
      }
      // Contours: on the floor in 3D, over the cells in 2D; the line of 0 brighter.
      const step = (span.hi - span.lo) / 8;
      for (let k = 1; k < 8; k++) {
        const level = span.lo + step * k;
        g.strokeStyle = "rgba(160,200,255,.28)"; g.lineWidth = 1;
        g.beginPath();
        for (const [u1, v1, u2, v2] of contour(fine, level)) { const a = pt(u1, v1, 0), b = pt(u2, v2, 0); g.moveTo(a.x, a.y); g.lineTo(b.x, b.y); }
        g.stroke();
      }
      if (zeroH !== undefined) {
        g.strokeStyle = "rgba(235,242,255,.6)"; g.lineWidth = 1.3; g.setLineDash([4, 3]);
        g.beginPath();
        for (const [u1, v1, u2, v2] of contour(fine, 0)) { const a = pt(u1, v1, 0), b = pt(u2, v2, 0); g.moveTo(a.x, a.y); g.lineTo(b.x, b.y); }
        g.stroke();
        g.setLineDash([]); g.lineWidth = 1;
      }
    }
    // The axes: each name along its edge, with its values.
    g.fillStyle = "rgba(220,232,250,.85)"; g.font = "600 12px system-ui, sans-serif"; g.textAlign = "center";
    // An axis name stays inside the picture: a long one (an `@comment` is the name) is cut short with an ellipsis, and a centred one is moved off the edge it would pass.
    const measure = (text: string) => g.measureText(text).width;
    const label = (text: string, p: { x: number; y: number }) => {
      const shown = fitName(text, width - 8, measure);
      g.fillText(shown, keepInside(p.x, measure(shown), width), p.y);
    };
    const ticks = (vals: number[], at: (t: number) => { x: number; y: number }) => {
      g.font = "11px system-ui, sans-serif"; g.fillStyle = "rgba(180,200,230,.75)";
      const every = Math.max(1, Math.ceil(vals.length / 6));
      vals.forEach((v, i) => { if (i % every === 0 || i === vals.length - 1) { const p = at(vals.length > 1 ? i / (vals.length - 1) : .5); g.fillText(String(v), p.x, p.y); } });
    };
    if (view === "2d") {
      ticks(xs, t => { const p = flatAt(t, 0); return { x: p.x, y: p.y + 16 }; });
      if (!flat) { g.textAlign = "right"; ticks(ys, t => { const p = flatAt(0, t); return { x: p.x - 8, y: p.y + 4 }; }); g.textAlign = "center"; }
      g.font = "600 12px system-ui, sans-serif"; g.fillStyle = "rgba(220,232,250,.85)";
      label(shortName(data.names[xAxis]), { x: width / 2, y: HEIGHT - 8 });
      if (!flat) { g.save(); g.translate(14, HEIGHT / 2); g.rotate(-Math.PI / 2); g.fillText(fitName(shortName(data.names[yAxis]), HEIGHT - 24, measure), 0, 0); g.restore(); }
    } else {
      const off = -.09;
      ticks(xs, t => pt(t, off, 0));
      if (!flat) ticks(ys, t => pt(off, t, 0));
      g.font = "600 13px system-ui, sans-serif"; g.fillStyle = "rgba(220,232,250,.9)";
      label(shortName(data.names[xAxis]), pt(.5, -.2, 0));
      if (!flat) label(shortName(data.names[yAxis]), pt(-.2, .5, 0));
    }
    // The points, the far ones first, glowing (overlaps grow brighter); a run lands from above in the order it was run.
    const now = performance.now() - started.current, n = data.runs.length, quiet = still();
    const drawn = shown.filter(r => r.seq < landed).map(r => {
      const age = quiet ? 1e9 : live ? performance.now() - (arrived.current.get(r.seq) ?? 0) : now - landsAt(r.seq, n);
      const fall = view === "2d" || age >= 350 ? 0 : (1 - age / 350) ** 2 * .8;
      return { r, p: place(r, fall) };
    }).sort((a, b) => a.p.depth - b.p.depth);
    // Smaller glows when there are many points (they would only pile into one light).
    const dense = Math.min(1, Math.sqrt(600 / Math.max(1, drawn.length)));
    const glowR = Math.max(4, 10 * dense), coreR = Math.max(1.1, 2.4 * dense);
    const glows = !light || drawn.length <= TURNING_GLOWS;
    g.globalCompositeOperation = "lighter";
    for (const { r, p } of drawn) {
      const pips = outcomeOf(r);
      const [cr, cg, cb] = pips === null || pips === undefined || pips === 0 ? [150, 160, 175] : pips > 0 ? [78, 161, 255] : [255, 154, 74];
      const dim = passes(r) ? 1 : .2;
      const halo = glow(cr, cg, cb);
      g.globalAlpha = dim;
      if (halo && glows) g.drawImage(halo, p.x - glowR, p.y - glowR, 2 * glowR, 2 * glowR);
      g.globalAlpha = 1;
      if (view !== "2d" && !surface) {
        const base = at3(uvOf(r).u, uvOf(r).v, 0);
        g.strokeStyle = `rgba(${cr},${cg},${cb},${.22 * dim})`; g.beginPath(); g.moveTo(p.x, p.y); g.lineTo(base.x, base.y); g.stroke();
      }
    }
    g.globalCompositeOperation = "source-over";
    for (const { r, p } of drawn) {
      const pips = outcomeOf(r);
      const core = pips === null || pips === undefined || pips === 0 ? "#c9d1dc" : pips > 0 ? "#cfe6ff" : "#ffe0c4";
      const out = p.value !== null && p.value !== undefined && (p.value > span.hi || p.value < span.lo);
      g.globalAlpha = passes(r) ? 1 : .25;
      g.beginPath();
      // A later stage of refine: a diamond (told apart by shape, the colour stays the win or loss).
      if (r.stage) { const d = (out ? 1.5 : 1) * coreR * 1.5; g.moveTo(p.x, p.y - d); g.lineTo(p.x + d, p.y); g.lineTo(p.x, p.y + d); g.lineTo(p.x - d, p.y); g.closePath(); }
      else g.arc(p.x, p.y, out ? coreR * 1.5 : coreR, 0, Math.PI * 2);
      if (out) { g.strokeStyle = core; g.lineWidth = 1.4; g.stroke(); g.lineWidth = 1; } else { g.fillStyle = core; g.fill(); }
      g.globalAlpha = 1;
    }
    const ring = (r: VaryRun | undefined, radius: number, dash: number[]) => {
      if (!r || r.seq >= landed || !shown.includes(r)) return;
      const p = place(r);
      g.strokeStyle = "#ffffff"; g.lineWidth = 1.6; g.setLineDash(dash); g.beginPath(); g.arc(p.x, p.y, radius, 0, Math.PI * 2); g.stroke(); g.setLineDash([]); g.lineWidth = 1;
    };
    ring(top, 9, []);
    ring(data.runs.find(r => r.seq === picked), 6, [3, 2]);
    if (brush) {
      const a = flatAt(Math.min(brush.u1, brush.u2), Math.min(brush.v1, brush.v2)), b = flatAt(Math.max(brush.u1, brush.u2), Math.max(brush.v1, brush.v2));
      g.strokeStyle = "rgba(255,255,255,.8)"; g.setLineDash([5, 3]); g.strokeRect(a.x, b.y, b.x - a.x, a.y - b.y); g.setLineDash([]);
      g.fillStyle = "rgba(255,255,255,.06)"; g.fillRect(a.x, b.y, b.x - a.x, a.y - b.y);
    }
    drawMs.current = performance.now() - drawStart;
  }, [width, shown, landed, light, tick, metric, span, turn, zoom, view, surface, fine, brush, xAxis, yAxis, picked, top, theme, near, minTrades]);

  const nearest = (x: number, y: number) => {
    let best: { seq: number; d: number } | undefined;
    for (const r of shown) {
      if (r.seq >= landed) continue;
      const p = place(r);
      const d = Math.hypot(p.x - x, p.y - y);
      if (d <= 10 && (!best || d < best.d)) best = { seq: r.seq, d };
    }
    return best?.seq;
  };
  const drag = useRef<{ x: number; y: number; moved: boolean } | undefined>(undefined);
  const at = (e: React.PointerEvent) => { const b = canvas.current!.getBoundingClientRect(); return { x: e.clientX - b.left, y: e.clientY - b.top }; };
  const uvAt = (x: number, y: number) => ({ u: Math.min(1, Math.max(0, (x - PAD2.l) / (width - PAD2.l - PAD2.r))), v: Math.min(1, Math.max(0, (HEIGHT - PAD2.b - y) / (HEIGHT - PAD2.t - PAD2.b))) });
  // The slow turn: the angle follows the clock. It waits while the figure is out of the screen or a mouse is over it (the page hidden: no
  // frames). On a slow screen (many points) it turns less often (spinWait), so typing and the menus stay light.
  useEffect(() => {
    if (!spin || view === "2d" || quiet || typeof requestAnimationFrame !== "function") return;
    const c = canvas.current;
    let seen = true;
    const watch = c && typeof IntersectionObserver === "function" ? new IntersectionObserver(es => { seen = es[es.length - 1]?.isIntersecting ?? true; }) : undefined;
    if (c) watch?.observe(c);
    let last = performance.now(), frame = 0;
    const step = (now: number) => {
      frame = requestAnimationFrame(step);
      if (!seen || over.current) { last = now; return; }
      if (now - last < spinWait(drawMs.current)) return;
      // A long gap (the page was hidden) is not turned in one jump.
      const dt = Math.min(.25, (now - last) / 1000);
      last = now;
      if (dt > 0) setTurn(t => ({ ...t, yaw: t.yaw + dt * SPIN_PER_SECOND }));
    };
    frame = requestAnimationFrame(step);
    return () => { cancelAnimationFrame(frame); watch?.disconnect(); };
  }, [spin, view, quiet]);
  // Ctrl + the wheel (a trackpad's pinch comes as the same) brings the terrain nearer; a plain wheel scrolls the page, as anywhere else on it
  // (it was taken by the figure, and a page could not be scrolled past it). A listener that may stop the page's own zoom for the pinch.
  useEffect(() => {
    const c = canvas.current;
    if (!c || view === "2d") return;
    const wheel = (e: WheelEvent) => { if (!e.ctrlKey) return; e.preventDefault(); setZoom(z => Math.min(3, Math.max(.6, z * (e.deltaY < 0 ? 1.1 : 1 / 1.1)))); };
    c.addEventListener("wheel", wheel, { passive: false });
    return () => c.removeEventListener("wheel", wheel);
  }, [view]);
  const boxed = useMemo(() => {
    if (!brush) return undefined;
    const [u1, u2] = [Math.min(brush.u1, brush.u2), Math.max(brush.u1, brush.u2)], [v1, v2] = [Math.min(brush.v1, brush.v2), Math.max(brush.v1, brush.v2)];
    return shown.filter(r => { const { u, v } = uvOf(r); return u >= u1 - 1e-9 && u <= u2 + 1e-9 && v >= v1 - 1e-9 && v <= v2 + 1e-9; });
  }, [brush, shown, xs, ys]);

  const hovered = hover && data.runs.find(r => r.seq === hover.seq);
  const runText = (r: VaryRun) => data.names.map((n, k) => `${n} ${r.values[k]}`).join(dotSep());
  const counted = shown.filter(r => r.seq < landed).length;
  const edge = top ? atRangeEdge(data, top) : [];
  const boxedTop = boxed && boxed.length ? boxed.reduce((a, b) => (heightOf(b) ?? -Infinity) > (heightOf(a) ?? -Infinity) ? b : a) : undefined;
  return <div className="fx-vary">
    <div className="fx-vary-head">
      <div className="fx-vary-count" role="status" aria-live="off">
        <small>{t("vter.count")}</small>
        <strong>{Math.min(landed, data.runs.length).toLocaleString()}</strong>
        <small> / {runsText(total)}</small>
        {stages && stages.length > 1 && <small className="fx-vary-stages">{t("vter.stages", { first: stages[0].toLocaleString(), more: stages.slice(1).map(n => n.toLocaleString()).join(" + ") })}</small>}
        <span className="fx-vary-progress" aria-hidden="true"><span style={{ width: `${Math.min(100, landed / Math.max(1, live ? total : data.runs.length) * 100)}%` }} /></span>
      </div>
      <div className="fx-vary-controls">
        <span className="fx-vary-views" role="group" aria-label={t("vter.views.aria")}>
          <button type="button" aria-pressed={view === "3d"} onClick={() => { setView("3d"); setBrush(undefined); }}>3D</button>
          <button type="button" aria-pressed={view === "2d"} disabled={flat} onClick={() => setView("2d")}>{t("vter.top")}</button>
        </span>
        <label>{t("vter.x")}<select value={xAxis} onChange={e => setXAxis(Number(e.target.value))}>{data.names.map((n, k) => <option key={n} value={k} disabled={!flat && k === yAxis}>{longName(n)}</option>)}</select></label>
        {!flat && <label>{t("vter.y")}<select value={yAxis} onChange={e => setYAxis(Number(e.target.value))}>{data.names.map((n, k) => <option key={n} value={k} disabled={k === xAxis}>{longName(n)}</option>)}</select></label>}
        <label>{t("vter.height")}<select value={metric} onChange={e => setMetric(e.target.value)}>{heights.map(h => <option key={h} value={h}>{HEIGHT_NAMES[h] ?? h}</option>)}</select></label>
        {data.names.map((n, k) => k === xAxis || k === yAxis || flat ? null : <label key={n}>{tn("vter.hold", { name: longName(n), value: <select value={held[k]} onChange={e => { const value = e.target.value; setHeld(h => ({ ...h, [k]: Number(value) })); }}>{levels(data.runs, k).map(v => <option key={v} value={v}>{v}</option>)}</select> })}</label>)}
        <label>{t("vter.way")}<select value={smooth ? "near" : "own"} onChange={e => setSmooth(e.target.value === "near")}><option value="own">{t("vter.way.own")}</option><option value="near">{t("vter.way.near")}</option></select></label>
        <label>{tn("vter.min", { input: <input type="number" inputMode="numeric" min={0} step={1} className="fx-vary-min" aria-label={t("vter.min.aria")} value={minTrades} placeholder="—" onChange={e => setMinTrades(e.target.value)} /> })}</label>
        {!flat && <label className="fx-vary-cap"><input type="checkbox" checked={surface} onChange={e => setSurface(e.target.checked)} />{t("vter.surface")}</label>}
        <label className="fx-vary-cap"><input type="checkbox" checked={capped} onChange={e => setCapped(e.target.checked)} />{t("vter.capped")}</label>
        {view === "3d" && !quiet && <button type="button" className="fx-vary-spin" aria-pressed={spin} onClick={() => setSpin(v => !v)}>{spin ? t("vter.spin.stop") : t("vter.spin.start")}</button>}
        {view === "3d" && (zoom !== ZOOM || turn.yaw !== -.65 || turn.pitch !== .95) && <button type="button" className="link" onClick={() => { setSpin(false); setZoom(ZOOM); setTurn({ yaw: -.65, pitch: .95 }); }}>{t("vter.reset")}</button>}
      </div>
    </div>
    {spread && <section className="fx-vary-spread" aria-label={t("vter.spread.aria")}>
      <p className="muted">{data.staged
        ? t("vter.spread.staged", { metric: HEIGHT_NAMES[metric] ?? metric, near: smooth ? t("vter.near") : "", tried: live && data.runs.length < total ? t("vter.tried.some") : t("vter.tried"), runs: runsText(spread.n) })
        : t("vter.spread.all", { metric: HEIGHT_NAMES[metric] ?? metric, near: smooth ? t("vter.near") : "", tried: live && data.runs.length < total ? t("vter.tried.some") : t("vter.tried"), runs: runsText(spread.n) })}</p>
      <dl>
        <div><dt>{t("vter.median")}</dt><dd>{numberText(metric, spread.median)}</dd></div>
        <div><dt>{t("vter.low")}</dt><dd>{numberText(metric, spread.low)}</dd></div>
        <div><dt>{t("vter.high")}</dt><dd>{numberText(metric, spread.high)}</dd></div>
        <div><dt>{t("vter.largest")}</dt><dd>{numberText(metric, spread.largest)}</dd><dd className="muted">{t("vter.of", { runs: runsText(spread.all) })}</dd></div>
      </dl>
    </section>}
    <div className="fx-vary-stage">
      <div className="fx-vary-left" ref={ref as React.RefObject<HTMLDivElement>}>
        <canvas ref={canvas} className="fx-vary-canvas" style={{ width, height: HEIGHT }}
          role="img" aria-label={data.names.length === 1
            ? t("vter.chart.one", { x: shortName(data.names[0]), metric: HEIGHT_NAMES[metric] ?? metric, runs: runsText(counted) })
            : t("vter.chart.two", { x: shortName(data.names[xAxis]), y: shortName(data.names[yAxis]), metric: HEIGHT_NAMES[metric] ?? metric, runs: runsText(counted) })}
          onPointerDown={e => {
            const p = at(e);
            setSpin(false);
            drag.current = { ...p, moved: false };
            (e.target as Element).setPointerCapture?.(e.pointerId);
          }}
          onPointerMove={e => {
            const p = at(e);
            if (drag.current) {
              const dx = p.x - drag.current.x, dy = p.y - drag.current.y;
              if (Math.abs(dx) + Math.abs(dy) > 3) drag.current.moved = true;
              if (drag.current.moved) {
                if (view === "2d") {
                  const a = uvAt(drag.current.x, drag.current.y), b = uvAt(p.x, p.y);
                  setBrush({ u1: a.u, v1: a.v, u2: b.u, v2: b.v });
                } else {
                  setTurn(t => ({ yaw: t.yaw + dx * .01, pitch: Math.min(1.45, Math.max(.25, t.pitch + dy * .006)) }));
                  drag.current = { ...p, moved: true };
                }
                setHover(undefined);
                return;
              }
            }
            const seq = nearest(p.x, p.y);
            setHover(seq === undefined ? undefined : { seq, ...p });
          }}
          onPointerUp={e => {
            const d = drag.current; drag.current = undefined;
            if (d && !d.moved) { const p = at(e); const seq = nearest(p.x, p.y); if (seq !== undefined) setPicked(seq); else if (view === "2d") setBrush(undefined); }
          }}
          onPointerEnter={e => { over.current = e.pointerType !== "touch"; setPointed(over.current); }}
          onPointerLeave={() => { over.current = false; setPointed(false); setHover(undefined); }} />
        {hovered && hover && <div className="fx-vary-tip" style={{ left: Math.min(hover.x + 12, width - 220), top: hover.y + 12 }}>{runText(hovered)}<br />{HEIGHT_NAMES[metric] ?? metric}{smooth ? t("vter.near") : ""} {smooth ? numberText(metric, heightOf(hovered)) : runNumberText(metric, hovered)}{dotSep()}{t("vter.tip.trades", { n: hovered.numbers.trades ?? "—" })}</div>}
        <ul className="fx-vary-key muted">
          <li><span className="fx-key-glyph" style={{ color: WIN }}>●</span> {t("vter.key.win")}</li>
          <li><span className="fx-key-glyph" style={{ color: LOSS }}>●</span> {t("vter.key.loss")}</li>
          <li><span className="fx-key-glyph" style={{ color: FLAT }}>●</span> {t("vter.key.flat")}</li>
          {capped && <li><span className="fx-key-glyph">○</span> {t("vter.key.capped", { runs: runsText(span.over + span.under) })}</li>}
          {stages && stages.length > 1 && <li><span className="fx-key-glyph">◆</span> {t("vter.key.refined")}</li>}
          <li><span className="fx-key-glyph">◎</span> {t("vter.key.largest")}</li>
          {fine && surface && <li><span className="fx-key-glyph">┄</span> {t("vter.key.contour")}</li>}
        </ul>
        {fine && surface && <p className="muted fx-vary-note">{t("vter.surface.note")}</p>}
      </div>
      {/* Nothing is picked until a point (or the button to pick this run) is pressed: the largest alone is not shown as the answer. */}
      {picked !== undefined ? <VaryPicked data={data} query={query} pair={pair} picked={picked} setPicked={setPicked} />
        : query && <p className="muted fx-vary-run">{t("vter.press")}</p>}
    </div>
    {smooth && <p className="muted">{t("vter.smooth")}{overlap !== null ? t("vter.smooth.overlap", { n: numberText("neighbor_overlap", overlap) }) : ""}</p>}
    {minTrades.trim() !== "" && <p role="status">{t("vter.min.note", { shown: shown.length.toLocaleString(), kept: kept.length.toLocaleString(), min: minTrades })}</p>}
    {top && <p>{t("vter.top.run", {
      scope: shown.length < data.runs.length
        // A slice of more names: the runs on this floor only, said against all tried (「11通り」「25通り」が何か不明).
        ? t("vter.scope.slice", { what: minTrades.trim() !== "" ? t("vter.what.shown") : t("vter.what.drawn"), kept: kept.length.toLocaleString(), sofar: live && data.runs.length < total ? t("vter.sofar") : "", all: data.runs.length.toLocaleString() })
        : t("vter.scope.all", { what: live && data.runs.length < total ? t("vter.tried.some") : minTrades.trim() !== "" ? t("vter.what.shown") : t("vter.what.drawn"), kept: kept.length.toLocaleString() }),
      metric: HEIGHT_NAMES[metric] ?? metric, near: smooth ? t("vter.near2") : "", run: runText(top), value: numberText(metric, heightOf(top)),
    })}{edge.length > 0 && <> {edge.map(e => t("vter.edge", { name: e.name, side: e.side === "low" ? t("vter.edge.low") : t("vter.edge.high") })).join(t("varyf.sep"))}{t("vter.edge.tail")}</>} {live && data.runs.length < total
      // While runs arrive the largest moves on: chosen once every run is in.
      ? <small className="muted">{t("vter.pick.wait")}</small>
      : <button type="button" className="link" onClick={() => setPicked(top.seq)}>{t("vter.pick")}</button>}</p>}
    {view === "2d" && !brush && <p className="muted">{t("vter.brush")}</p>}
    {boxed && <section className="fx-vary-boxed" aria-label={t("vter.boxed.aria")}>
      <p>{t("vter.boxed", { n: boxed.length.toLocaleString() })}{boxedTop && <>{t("vter.boxed.top", { metric: HEIGHT_NAMES[metric] ?? metric, run: runText(boxedTop), value: numberText(metric, heightOf(boxedTop)) })}</>} <button type="button" className="link" onClick={() => setBrush(undefined)}>{t("vter.boxed.clear")}</button></p>
      <div className="fx-vary-boxed-table"><table><thead><tr>{data.names.map(n => <th key={n}>{n}</th>)}<th>{metricName(metric)}</th><th>{t("vter.th.trades")}</th></tr></thead>
        <tbody>{[...boxed].sort((a, b) => (heightOf(b) ?? -Infinity) - (heightOf(a) ?? -Infinity)).slice(0, 50).map(r => <tr key={r.seq} className={r.seq === picked ? "picked" : undefined} onClick={() => setPicked(r.seq)}>
          {r.values.map((v, k) => <td key={k}>{v}</td>)}<td>{smooth ? numberText(metric, heightOf(r)) : runNumberText(metric, r)}</td><td>{r.numbers.trades ?? "—"}</td></tr>)}</tbody></table>
        {boxed.length > 50 && <p className="muted">{t("vter.boxed.limit")}</p>}</div>
    </section>}
    {/* While the runs arrive, the other views wait for all of them (redrawing thousands of points at every line held the screen). */}
    {!live || data.runs.length >= total ? <>
      <VaryHistory data={counting} metric={metric} picked={picked} setPicked={setPicked} />
      <VaryFrontier data={counting} picked={picked} setPicked={setPicked} />
      <VaryLearnTest data={counting} metric={metric} picked={picked} setPicked={setPicked} />
      <VaryEffects data={counting} metric={metric} />
    </> : <p className="muted">{t("vter.wait")}</p>}
    <p className="muted">{t("vter.help", { auto: quiet ? "" : t("vter.help.auto") })}{capped && span.over + span.under > 0 ? t("vter.help.out") : ""}</p>
  </div>;
}
