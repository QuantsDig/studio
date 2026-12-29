import { keyOf } from "./i18n";
import type { PointInstruments } from "./api";
import type { NameInfo, SearchAnswer } from "./FxVaryFindings";
import type { VaryRun, VaryRuns } from "./fxVaryLogic";

/**
 * 日本株の最適化: an `instruments` answer with `sample` (and `effects`・`narrow`,
 * qql.md) read into the shapes the FX search screen reads (FxVaryFindings), so both say the same things the same way. The
 * effects are the same tables (fx_trial_effects is shared); the points and the places come as objects here and are laid out
 * as the FX rows: a run per point (its index), its values in the order of the sample's names, and its figures by name.
 */

type Range = { name: string; from: number; to: number; whole?: boolean; scale?: string };
type Beside = { strategy?: number | null; expected?: number | null; difference?: number | null };
/** A side of `hold` (qql.md): the trades and two figures over the months searched, or the months held. */
export type Months = { periods?: number; trades?: { strategy?: number | null; expected?: number | null }; mean_return?: Beside; return_per_day?: Beside };
type Point = { name: string; stage?: number; values: Record<string, number>; decision_days?: number;
  summary?: Record<string, Beside>; search?: Months; hold?: Months; instruments?: PointInstruments };
type Tally = { with_both?: number; positive_search?: number; positive_hold?: number; positive_both?: number; rank_correlation?: number | null };
export type Hold = { from: string; places?: { name: string; values?: Record<string, number>; search?: Months; hold?: Months }[];
  sample?: { points?: number; mean_return_difference?: Tally; return_per_day_difference?: Tally } };
type Place = { name: string; stage?: number; values: Record<string, number>; trades?: number; near_median?: number | null;
  alike?: { points?: number; values?: Record<string, [number, number]> }; [by: string]: unknown };
type Done = { stage: number; around?: string[]; runs: number; half_width: number; edges?: { name: string; side: string; value?: number }[] };
export type InstrumentsSearchAnswer = {
  kind?: string;
  period?: { from?: string; to?: string };
  hold?: Hold;
  sample?: { names?: unknown; query?: { names?: Range[] }; points?: Point[] };
  auto?: { names?: { name: string }[] };
  effects?: SearchAnswer["effects"];
  narrow?: { by: string; min_trades?: number; runs?: number; done?: Done[]; places?: Place[]; read?: NonNullable<SearchAnswer["narrow"]>["read"] };
};

/** The figures a point is read by (qql.md `effects`): `_difference` is the strategy's minus the expectation's. */
export const STOCK_FIGURES = ["mean_return_difference", "return_per_day_difference", "win_share_difference", "mean_return", "return_per_day", "win_share"] as const;

const num = (v: unknown) => typeof v === "number" && Number.isFinite(v) ? v : null;

/** The figures a side of `hold` has (no win share: the months' table has no count of wins). */
export const HOLD_FIGURES = ["mean_return_difference", "return_per_day_difference"] as const;

/** A figure by its name: `x_difference` is x.difference, `x` is x.strategy (of the summary, or of a side of `hold`). */
export function figureOf(point: Point | { summary?: Record<string, Beside | undefined> }, said: string): number | null {
  const base = said.replace(/_difference$/, "");
  const of = base === said ? "strategy" : "difference";
  return num(point.summary?.[base]?.[of]);
}
/** The same of a side of `hold` (its figures sit at its top level). */
export const monthsFigure = (m: Months | undefined, said: string) =>
  m ? figureOf({ summary: { mean_return: m.mean_return, return_per_day: m.return_per_day } }, said) : null;

/**
 * How a point spread its trades over the instruments (qql.md 2.8 「sample の点の instruments」), as columns of the points'
 * table: the instruments traded, the share above 1, the two sides' sums (E − 1, 1 − E), their difference and ratio, and the
 * instruments at ×3 or more beside those at ⅓ or less. Over the whole period (also with `hold`).
 */
export const SPREAD_COLUMNS = [
  { key: "i_traded", head: keyOf("isearch.spread.traded") },
  { key: "i_above_1", head: keyOf("isearch.spread.above1") },
  { key: "i_gains_sum", head: keyOf("isearch.spread.gains") },
  { key: "i_losses_sum", head: keyOf("isearch.spread.losses") },
  { key: "i_net", head: keyOf("isearch.spread.net") },
  { key: "i_gain_to_loss", head: keyOf("isearch.spread.ratio") },
  { key: "i_far_gains", head: keyOf("isearch.spread.farGains") },
  { key: "i_far_losses", head: keyOf("isearch.spread.farLosses") },
] as const;
/** The size whose tails the table shows (×3 and ⅓). */
const FAR = 3;
export function spreadNumbers(i: PointInstruments | undefined): Record<string, number | null> {
  const far = i?.tails?.find(t => t.times === FAR);
  return {
    i_traded: num(i?.traded), i_above_1: num(i?.above_1), i_gains_sum: num(i?.gains?.sum), i_losses_sum: num(i?.losses?.sum),
    i_net: num(i?.net), i_gain_to_loss: num(i?.gain_to_loss), i_far_gains: num(far?.gains.instruments), i_far_losses: num(far?.losses.instruments),
  };
}

/** Whether an answer is a search of a stock Strategy's numbers (an `instruments` answer with sample points). */
export const isInstrumentsSearch = (r: unknown): r is InstrumentsSearchAnswer =>
  Boolean(r && typeof r === "object" && (r as InstrumentsSearchAnswer).kind === "instruments" && Array.isArray((r as InstrumentsSearchAnswer).sample?.points));

export function instrumentsSearch(r: InstrumentsSearchAnswer): { answer: SearchAnswer; data: VaryRuns; names: Record<string, NameInfo> } {
  const points = r.sample?.points ?? [];
  const ranges = r.sample?.query?.names ?? [];
  // The names in the sample's order (its ranges), else as the first point lists them.
  const order = ranges.length ? ranges.map(x => x.name) : Object.keys(points[0]?.values ?? {});
  // With `hold`, effects and narrow read the months searched (qql.md): so do the runs, beside the months held.
  const held = Boolean(r.hold);
  const runs: VaryRun[] = points.map((p, seq) => ({
    seq, values: order.map(n => Number(p.values?.[n])), stage: p.stage,
    numbers: held
      ? { trades: num(p.search?.trades?.strategy), ...Object.fromEntries(STOCK_FIGURES.map(f => [f, monthsFigure(p.search, f)])),
        hold_trades: num(p.hold?.trades?.strategy), ...Object.fromEntries(STOCK_FIGURES.map(f => [`hold_${f}`, monthsFigure(p.hold, f)])) }
      : { trades: num(p.summary?.trades?.strategy), ...Object.fromEntries(STOCK_FIGURES.map(f => [f, figureOf(p, f)])) },
  })).map((run, seq) => ({ ...run, numbers: { ...run.numbers, ...spreadNumbers(points[seq].instruments) } }));
  const seqOf = (name: string) => points.findIndex(p => p.name === name);
  const names: Record<string, NameInfo> = Object.fromEntries(ranges.map(x => [x.name, { from: x.from, to: x.to, whole: x.whole, log: x.scale === "log" }]));
  const nw = r.narrow;
  const by = nw?.by ?? r.effects?.by ?? STOCK_FIGURES[0];
  const answer: SearchAnswer = {
    total_runs: points.length,
    ...(r.effects ? { effects: r.effects } : {}),
    ...(nw ? { narrow: {
      by: nw.by, min_trades: nw.min_trades,
      done: (nw.done ?? []).map(d => ({ stage: d.stage, runs: d.runs, half_width: d.half_width })),
      // As the FX rows: the run, its stage, its own figure (third), the middle near it.
      places: { columns: ["run", "stage", by, "near_median"], rows: (nw.places ?? []).map(p => [seqOf(p.name), p.stage ?? 0, num(p[by]), num(p.near_median)]) },
      edges: { columns: ["stage", "name", "side", "value"], rows: (nw.done ?? []).flatMap(d => (d.edges ?? []).map(e => [d.stage, e.name, e.side, e.value ?? null])) },
      alike: { columns: ["run", "runs", ...order], rows: (nw.places ?? []).map(p => [seqOf(p.name), p.alike?.points ?? null, ...order.map(n => p.alike?.values?.[n] ?? null)]) },
      ...(nw.read ? { read: { ...nw.read, min_trades: nw.min_trades ?? nw.read.min_trades ?? 0 } } : {}),
    } } : {}),
  };
  return { answer, data: { names: order, metrics: held ? ["trades", ...HOLD_FIGURES, "hold_trades", ...HOLD_FIGURES.map(f => `hold_${f}`)] : ["trades", ...STOCK_FIGURES], runs, staged: runs.some(x => (x.stage ?? 0) > 0) }, names };
}
