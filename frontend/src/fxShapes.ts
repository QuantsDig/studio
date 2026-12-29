/**
 * The swing points and the shapes they may be forming, as QQL `fx_shapes` returns them (docs/spec/qql.md 2.11b), made ready for the
 * FX chart: times in ms, the points a candidate uses, and the names in Japanese. Nothing is judged here: no threshold, no "formed".
 */
import { keyOf, t, type MessageKey } from "./i18n";
import type { FrameId } from "./fxViewLogic";

export type ShapePoint = { side: "peak" | "valley"; t: number; price: number; confirmed: number | null };
export type ShapeNext = { side: "peak" | "valley"; low: number; high: number; bars_from: number | null; bars_to: number | null };
/** A line the close may cross: the shape completes (`complete`) or the candidate goes (`fail`). `price` is its value at `at`; a sloped one runs `through` two points. */
export type ShapeLine = { role: "complete" | "fail"; cross: "above" | "below"; price: number; through: [{ t: number; price: number }, { t: number; price: number }] | null; crossed: boolean };
/**
 * Where a candidate stands (docs/spec/qql.md 2.11b): waiting for its next point, its points all there, past its completing line (with the
 * tip not yet a point counted as one: `crossed_provisional`), or past its failing line.
 */
export type ShapeStage = "forming" | "ready" | "completed" | "crossed_provisional" | "failed";
/** One way on from here, highest price first: the range of a next point, or a line not crossed yet, with the shapes left along it. */
export type ShapeBranch =
  | { kind: "next"; side: "peak" | "valley"; low: number; high: number; shapes: string[] }
  | { kind: "line"; role: "complete" | "fail"; cross: "above" | "below"; price: number; shapes: string[] };
export type ShapeCandidate = {
  shape: string; stage?: ShapeStage; evidence?: number; points_used: number; points_total: number; provisional: boolean; score_min: number; score_mean: number; next: ShapeNext | null; lines: ShapeLine[];
};
/**
 * A stretch of the wide swing points (`wide.segments`, docs/spec/qql.md 2.11b, `k_wide`): its run (peaks and valleys both higher,
 * both lower, or neither), its ends and what it measured. No name and no judgement: what to call it is the screen's, and it says only the run.
 */
export type ShapeSegment = {
  from: number; to: number; open: boolean; run: "up" | "down" | "neither"; start: number; end: number; bars: number; points: number;
  net: number; path: number; ratio: number | null; band: number; peaks: string | null; valleys: string | null;
};
export type Shapes = { at: number | null; points: ShapePoint[]; open: ShapePoint | null; candidates: ShapeCandidate[]; branches: ShapeBranch[]; truncated: boolean;
  /** The stretches, oldest first, when asked for (`k_wide`). */
  segments?: ShapeSegment[]; wideK?: number };

type RawLine = { role: "complete" | "fail"; cross: "above" | "below"; price: number; through: { time: string; price: number }[] | null; crossed: boolean };
type RawCandidate = Omit<ShapeCandidate, "lines"> & { lines?: RawLine[] };

type RawPoint = { side: "peak" | "valley"; time: string; price: number; confirmed_at: string | null };

const ms = (text: string | null | undefined) => text ? Date.parse(text) : NaN;
const point = (p: RawPoint): ShapePoint => ({ side: p.side, t: ms(p.time), price: Number(p.price), confirmed: p.confirmed_at ? ms(p.confirmed_at) : null });

const line = (l: RawLine): ShapeLine => ({
  role: l.role, cross: l.cross, price: Number(l.price), crossed: !!l.crossed,
  through: l.through && l.through.length === 2 ? [{ t: ms(l.through[0].time), price: Number(l.through[0].price) }, { t: ms(l.through[1].time), price: Number(l.through[1].price) }] : null,
});

/** The answer of `fx_shapes`, with its times as ms; the points oldest first. */
export function readShapes(answer: Record<string, unknown>): Shapes {
  const points = ((answer.points as RawPoint[] | undefined) ?? []).map(point).sort((a, b) => a.t - b.t);
  const open = answer.open ? point(answer.open as RawPoint) : null;
  const candidates = ((answer.candidates as RawCandidate[] | undefined) ?? []).map(c => ({
    shape: c.shape, stage: c.stage, evidence: c.evidence === undefined ? undefined : Number(c.evidence), points_used: c.points_used, points_total: c.points_total, provisional: c.provisional, score_min: c.score_min, score_mean: c.score_mean,
    next: c.next ? { ...c.next, low: Number(c.next.low), high: Number(c.next.high) } : null,
    lines: (c.lines ?? []).map(line),
  }));
  const branches = ((answer.branches as ShapeBranch[] | undefined) ?? []).map((b): ShapeBranch => b.kind === "next"
    ? { kind: "next", side: b.side, low: Number(b.low), high: Number(b.high), shapes: [...b.shapes] }
    : { kind: "line", role: b.role, cross: b.cross, price: Number(b.price), shapes: [...b.shapes] });
  const wide = answer.wide as { k?: number; segments?: Record<string, unknown>[] } | undefined;
  const segments = wide?.segments?.map((g): ShapeSegment => ({
    from: ms(g.from as string), to: ms(g.to as string), open: !!g.open, run: g.run === "up" || g.run === "down" ? g.run : "neither",
    start: Number(g.start_price), end: Number(g.end_price), bars: Number(g.bars), points: Number(g.points), net: Number(g.net_pips), path: Number(g.path_pips),
    ratio: g.net_over_path === null || g.net_over_path === undefined ? null : Number(g.net_over_path), band: Number(g.band_pips),
    peaks: (g.peaks as string | null) ?? null, valleys: (g.valleys as string | null) ?? null,
  })).sort((x, y) => x.from - y.from);
  return { at: answer.at ? ms(answer.at as string) : null, points, open, candidates, branches, truncated: !!answer.points_truncated,
    ...(segments ? { segments, wideK: wide?.k } : {}) };
}

/** The asset name of a pair's 1-minute bars (`gmo.fx.usdjpy.m1`). */
export const assetOf = (pair: string) => `gmo.fx.${pair.replace("_", "").toLowerCase()}.m1`;

/** A time as the query takes it (Japan time, on a minute). */
export function queryTime(t: number): string {
  const d = new Date(Math.ceil(t / 60_000) * 60_000 + 9 * 3_600_000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}-${p(d.getUTCMonth() + 1)}-${p(d.getUTCDate())}T${p(d.getUTCHours())}:${p(d.getUTCMinutes())}+09:00`;
}

/**
 * The screen's read of the shapes (`GET /api/fx/shapes/<pair>/<frame>`, docs/spec/qql.md 2.9a): the same answer as `fx_shapes`, with the
 * live minutes after the bars taken in joined, kept out of the QQL history (the chart reads it again as the bars go on).
 */
export function shapesPath(pair: string, frame: FrameId, from: number, to: number, k: number, kWide?: number): string {
  return `/api/fx/shapes/${pair}/${frame}?from=${encodeURIComponent(queryTime(from))}&to=${encodeURIComponent(queryTime(to))}&k=${k}${kWide !== undefined ? `&k_wide=${kWide}` : ""}`;
}

/** The same read of a crypto symbol's bars (on its trade prices: `GET /api/crypto/shapes`, 2026-12-22). */
export const cryptoShapesPath = (symbol: string, frame: FrameId, from: number, to: number, k: number, kWide?: number) =>
  `/api/crypto/${shapesPath(symbol, frame, from, to, k, kWide).slice("/api/fx/".length)}`;

/** The wide k for the stretches: about the bars in view ÷ 12 (3 to 5 times k), never under k, at most 500. */
export const wideKOf = (bars: number, k: number) => Math.min(500, Math.max(k, Math.round(bars / 12)));

/** What a stretch's run is, in words (the run of the peaks and valleys only, not a name for the stretch). */
export const runName = (run: ShapeSegment["run"]) => t(run === "up" ? keyOf("fxshp.run.up") : run === "down" ? keyOf("fxshp.run.down") : keyOf("fxshp.run.mixed"));
export const runGlyph = (run: ShapeSegment["run"]) => run === "up" ? "↗" : run === "down" ? "↘" : "↔";

/** The points a candidate lays over the type: its last confirmed points, and the open tip as the last one when it is provisional. */
export function candidatePoints(s: Shapes, c: ShapeCandidate): { solid: ShapePoint[]; tip: ShapePoint | null } {
  const confirmed = c.provisional ? c.points_used - 1 : c.points_used;
  return { solid: s.points.slice(Math.max(0, s.points.length - confirmed)), tip: c.provisional ? s.open : null };
}

const NAMES: Record<string, MessageKey> = {
  double_top: keyOf("fxshp.name.doubleTop"),
  double_bottom: keyOf("fxshp.name.doubleBottom"),
  triple_top: keyOf("fxshp.name.tripleTop"),
  triple_bottom: keyOf("fxshp.name.tripleBottom"),
  head_and_shoulders: keyOf("fxshp.name.headShoulders"),
  inverse_head_and_shoulders: keyOf("fxshp.name.invHeadShoulders"),
  stairs_up: keyOf("fxshp.name.stairsUp"),
  stairs_down: keyOf("fxshp.name.stairsDown"),
  channel_up: keyOf("fxshp.name.channelUp"),
  channel_down: keyOf("fxshp.name.channelDown"),
  ascending_triangle: keyOf("fxshp.name.ascTriangle"),
  descending_triangle: keyOf("fxshp.name.descTriangle"),
  symmetric_triangle_up: keyOf("fxshp.name.symTriangleUp"),
  symmetric_triangle_down: keyOf("fxshp.name.symTriangleDown"),
  wedge_up: keyOf("fxshp.name.wedgeUp"),
  wedge_down: keyOf("fxshp.name.wedgeDown"),
  box_up: keyOf("fxshp.name.boxUp"),
  box_down: keyOf("fxshp.name.boxDown"),
  broadening_up: keyOf("fxshp.name.broadUp"),
  broadening_down: keyOf("fxshp.name.broadDown"),
};
/** The shape's name in the language of the screen (the code as it is for one this screen does not know). */
export const shapeName = (shape: string) => shape in NAMES ? t(NAMES[shape]) : shape;

/**
 * The candidates the list shows first, by the screen's own conditions (points used and the least score; the answer has them all), and
 * the rest, which the list folds away and only counts until opened. Both keep the answer's order; the numbers are places in `candidates`.
 */
export function splitCandidates(candidates: ShapeCandidate[], minPoints: number, minScore: number): { shown: number[]; rest: number[] } {
  const shown: number[] = [], rest: number[] = [];
  candidates.forEach((c, i) => (c.points_used >= minPoints && c.score_min >= minScore ? shown : rest).push(i));
  return { shown, rest };
}

/**
 * The bundle drawn while no candidate is picked: the answer's branches kept to the shapes given (the first listed), each shape named by
 * its place in the list (1 first), and a branch left out when none of its shapes is given.
 */
export function bundleOf(branches: ShapeBranch[], names: string[]): { branch: ShapeBranch; places: number[] }[] {
  return branches.map(branch => ({ branch, places: [...new Set(branch.shapes.map(n => names.indexOf(n) + 1).filter(n => n > 0))].sort((a, b) => a - b) }))
    .filter(b => b.places.length > 0);
}

const STAGES: Record<ShapeStage, MessageKey> = { forming: keyOf("fxshp.stage.forming"), ready: keyOf("fxshp.stage.ready"), completed: keyOf("fxshp.stage.completed"), crossed_provisional: keyOf("fxshp.stage.crossedProvisional"), failed: keyOf("fxshp.stage.failed") };
/** A stage in words (nothing for an answer without one). */
export const stageName = (stage: ShapeStage | undefined) => stage ? (stage in STAGES ? t(STAGES[stage]) : stage) : "";

/** A line of the first listed shapes drawn across the chart: where it starts (the first point of a shape that has it), and the shapes that have it. */
export type DrawnLine = { price: number; through: ShapeLine["through"]; from: number; places: number[]; complete: boolean; crossed: boolean };

/**
 * The lines of the shapes given (the first listed, 1 first), each once: a line two shapes share (the same level, or a slope through the
 * same two points) is one, named by both places, and darker when it completes any of them. A level starts at the first point of the
 * earliest shape that has it; a slope at its first point.
 */
export function shapeLinesOf(s: Shapes, cands: ShapeCandidate[]): DrawnLine[] {
  const out = new Map<string, DrawnLine>();
  cands.forEach((c, n) => {
    const first = candidatePoints(s, c).solid[0]?.t ?? s.open?.t ?? 0;
    for (const l of c.lines) {
      const key = l.through ? `s${l.through[0].t}:${l.through[0].price}:${l.through[1].t}:${l.through[1].price}` : `h${l.price}`;
      const from = l.through ? l.through[0].t : first;
      const had = out.get(key);
      if (!had) { out.set(key, { price: l.price, through: l.through, from, places: [n + 1], complete: l.role === "complete", crossed: l.crossed }); continue; }
      if (!had.places.includes(n + 1)) had.places.push(n + 1);
      had.from = Math.min(had.from, from); had.complete ||= l.role === "complete";
    }
  });
  return [...out.values()];
}

/** Where the first listed shapes go next, each range once with the places that wait for it (the path to it is drawn from the tip). */
export function nextOf(cands: ShapeCandidate[]): { next: ShapeNext; places: number[] }[] {
  const out = new Map<string, { next: ShapeNext; places: number[] }>();
  cands.forEach((c, n) => {
    if (!c.next) return;
    const key = `${c.next.side}:${c.next.low}:${c.next.high}`;
    const had = out.get(key);
    if (had) had.places.push(n + 1); else out.set(key, { next: c.next, places: [n + 1] });
  });
  return [...out.values()];
}

/**
 * The families the shapes are told in (2026-11-27, the user): the trend of
 * Dow (read from the points themselves, `dowOf`), support and resistance (`levelsOf`), and the shapes of the answer in three:
 * trend lines and channels, reversals, continuations. The stairs are Dow's trend itself, so they stay in the list only.
 */
export type ShapeFamily = "line" | "reversal" | "continuation";
export const FAMILIES: { id: ShapeFamily; readonly name: string; readonly short: string }[] = [
  { id: "line", get name() { return t("fxshp.family.line"); }, get short() { return t("fxshp.family.lineShort"); } },
  { id: "reversal", get name() { return t("fxshp.family.reversal"); }, get short() { return t("fxshp.family.reversalShort"); } },
  { id: "continuation", get name() { return t("fxshp.family.continuation"); }, get short() { return t("fxshp.family.continuationShort"); } },
];
const FAMILY_OF: Record<string, ShapeFamily> = {
  channel_up: "line", channel_down: "line",
  double_top: "reversal", double_bottom: "reversal", triple_top: "reversal", triple_bottom: "reversal",
  head_and_shoulders: "reversal", inverse_head_and_shoulders: "reversal",
  ascending_triangle: "continuation", descending_triangle: "continuation",
  symmetric_triangle_up: "continuation", symmetric_triangle_down: "continuation",
  wedge_up: "continuation", wedge_down: "continuation", box_up: "continuation", box_down: "continuation",
  broadening_up: "continuation", broadening_down: "continuation",
};
export const familyOf = (shape: string): ShapeFamily | undefined => FAMILY_OF[shape];

/**
 * The way the textbooks say the price goes out of the shape (「他のトレーダーはそう見ている」: how it is commonly read, not a forecast
 * of this screen): up, down, or none where they say either way (symmetric triangle, box, broadening).
 */
const WAY: Record<string, "up" | "down"> = {
  double_top: "down", triple_top: "down", head_and_shoulders: "down",
  double_bottom: "up", triple_bottom: "up", inverse_head_and_shoulders: "up",
  stairs_up: "up", stairs_down: "down", channel_up: "up", channel_down: "down",
  ascending_triangle: "up", descending_triangle: "down", wedge_up: "down", wedge_down: "up",
};
export const bookWay = (shape: string): "up" | "down" | undefined => WAY[shape];
export const wayGlyph = (way: "up" | "down" | undefined) => way === "up" ? "↑" : way === "down" ? "↓" : "";

/**
 * The first of each family among the candidates listed (the answer's order, kept to the screen's own conditions), in the order of FAMILIES.
 */
export function familyFirsts(candidates: ShapeCandidate[], listed: number[]): { family: (typeof FAMILIES)[number]; index: number }[] {
  return FAMILIES.flatMap(family => {
    const index = listed.find(i => familyOf(candidates[i].shape) === family.id);
    return index === undefined ? [] : [{ family, index }];
  });
}

/**
 * Dow's trend, read from the last two confirmed peaks and the last two confirmed valleys (higher both: up; lower both: down; else
 * neither), and the levels that would end it: in an up trend the last valley (a close under it breaks the higher lows), in a down
 * trend the last peak, in neither both. `line` is the trend line through the two valleys (up) or the two peaks (down).
 */
export type Dow = {
  trend: "up" | "down" | "neither";
  peaks: [ShapePoint, ShapePoint]; valleys: [ShapePoint, ShapePoint];
  ends: { side: "peak" | "valley"; price: number; t: number }[];
  line: [{ t: number; price: number }, { t: number; price: number }] | null;
};
export function dowOf(points: ShapePoint[]): Dow | undefined {
  const last2 = (side: "peak" | "valley") => points.filter(p => p.side === side).slice(-2);
  const peaks = last2("peak"), valleys = last2("valley");
  if (peaks.length < 2 || valleys.length < 2) return undefined;
  const hh = peaks[1].price > peaks[0].price, hl = valleys[1].price > valleys[0].price;
  const lh = peaks[1].price < peaks[0].price, ll = valleys[1].price < valleys[0].price;
  const trend = hh && hl ? "up" : lh && ll ? "down" : "neither";
  const end = (p: ShapePoint) => ({ side: p.side, price: p.price, t: p.t });
  const ends = trend === "up" ? [end(valleys[1])] : trend === "down" ? [end(peaks[1])] : [end(peaks[1]), end(valleys[1])];
  const through = trend === "up" ? valleys : trend === "down" ? peaks : undefined;
  return {
    trend, peaks: [peaks[0], peaks[1]], valleys: [valleys[0], valleys[1]], ends,
    line: through ? [{ t: through[0].t, price: through[0].price }, { t: through[1].t, price: through[1].price }] : null,
  };
}
export const trendName = (trend: Dow["trend"]) => t(trend === "up" ? keyOf("fxshp.trend.up") : trend === "down" ? keyOf("fxshp.trend.down") : keyOf("fxshp.trend.neither"));

/**
 * Support and resistance near the price now: the nearest confirmed peak above it (resistance) and the nearest confirmed valley below
 * it (support), among the last `recent` points (the recent ones only: 「昔はあんまりいらない」).
 */
export type Level = { side: "peak" | "valley"; price: number; t: number };
export function levelsOf(points: ShapePoint[], now: number, recent = 12): { resistance?: Level; support?: Level } {
  const seen = points.slice(-recent);
  const nearest = (side: "peak" | "valley") => {
    const ok = seen.filter(p => p.side === side && (side === "peak" ? p.price > now : p.price < now));
    if (!ok.length) return undefined;
    const p = ok.reduce((a, b) => Math.abs(b.price - now) < Math.abs(a.price - now) ? b : a);
    return { side, price: p.price, t: p.t };
  };
  return { resistance: nearest("peak"), support: nearest("valley") };
}
