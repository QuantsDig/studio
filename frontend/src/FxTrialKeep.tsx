import { useMemo } from "react";
import type { SavedResult } from "./api";
import { KEEP_MAX, keepFx, nextFxId, useKeptFx, type KeptFx } from "./compareStore";
import { Link } from "./nav";
import { pairShown } from "./fxViewLogic";

type Side = { trades: number; wins: number; win_rate: number | null; sum_pips?: number; mean_pips?: number | null; profit_factor: number | null; max_drawdown_pips?: number };
type Trial = { pair: string; frame: string; columns: string[]; rows: unknown[][]; truncated: boolean; summary: { all: Side } };

const jstDay = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(0, 10);
/** One side's rules as words: 建てる・決済 and whatever else it sets (the fields left empty are not written). */
const side = (v: unknown) => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return brief(v);
  const { entry, exit, ...rest } = v as Record<string, unknown>;
  const more = Object.entries(rest).filter(([, x]) => x !== null && x !== undefined).map(([n, x]) => `${n}=${typeof x === "string" ? x : JSON.stringify(x)}`);
  return [entry !== undefined ? `建てる ${brief(entry)}` : "", exit !== undefined && exit !== null ? `決済 ${brief(exit)}` : "", ...more].filter(Boolean).join("、");
};
const brief = (v: unknown) => { const s = typeof v === "string" ? v : JSON.stringify(v); return s.length > 160 ? `${s.slice(0, 160)}…` : s; };

/** The trial as kept for 比べる: its conditions, its rules as written, its totals and its pips by the day the trades closed. */
export function keptOfFx(saved: SavedResult, r: Trial, id: string): KeptFx {
  const q = (saved.query ?? {}) as { from?: string; to?: string; slippage_bps?: number; hours?: unknown; let?: Record<string, string>; long?: unknown; short?: unknown; strategy?: { id: string; version: number } };
  const at = (n: string) => r.columns.indexOf(n);
  const [x, p] = [at("exit_time"), at("pips")];
  const byDay = new Map<string, number>();
  for (const row of r.rows) {
    const t = Date.parse(String(row[x])), v = Number(row[p]);
    if (Number.isFinite(t) && Number.isFinite(v)) byDay.set(jstDay(t), (byDay.get(jstDay(t)) ?? 0) + v);
  }
  let sum = 0;
  const curve = [...byDay.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([day, v]) => ({ day, pips: (sum += v) }));
  const rules = q.strategy ? [`Strategy ${q.strategy.id} 版${q.strategy.version}`]
    : [...Object.entries(q.let ?? {}).map(([n, f]) => `${n} = ${f}`), ...(q.long ? [`買い: ${side(q.long)}`] : []), ...(q.short ? [`売り: ${side(q.short)}`] : [])];
  const s = r.summary.all;
  return {
    id, label: q.strategy ? `Strategy ${q.strategy.id} 版${q.strategy.version}` : "編集中の式", at: saved.at,
    conditions: { pair: r.pair, frame: r.frame, from: q.from ?? "", to: q.to ?? "", slippage_bps: Number(q.slippage_bps ?? 0), ...(q.hours ? { hours: brief(q.hours) } : {}) },
    rules,
    totals: { trades: s.trades, wins: s.wins, win_rate: s.win_rate, sum_pips: s.sum_pips ?? null, mean_pips: s.mean_pips ?? null, profit_factor: s.profit_factor, max_drawdown_pips: s.max_drawdown_pips ?? null },
    curve, part: r.truncated,
  };
}

/**
 * 比べる用に残す for a currency trial (オーナー 2026-12-22: 数字を1つ変えて試算し、前の結果と並べる, on the usual screens), as the trials of
 * Japanese stocks have it: kept in memory for the 比べる screen, with the way there once something is kept.
 */
export function FxTrialKeep({ saved, r }: { saved: SavedResult; r: Trial }) {
  const kept = useKeptFx();
  // One id per trial shown: the Service's run id, or one made for this answer (a trial not kept by the Service has none).
  const id = useMemo(() => saved.run_id ?? nextFxId(), [saved]);
  const here = kept.some(k => k.id === id);
  return <p className="strategy-keep" role="group" aria-label="比べる">
    {here ? <span className="muted">比べる用に残しています。</span>
      : <button type="button" className="secondary" onClick={() => keepFx(keptOfFx(saved, r, id))}>比べる用に残す</button>}
    {kept.length > 0 && <Link href="/compare">残した試算を比べる（{kept.length}本）</Link>}
    <span className="muted">{pairShown(r.pair)} の試算を最大{KEEP_MAX}本。再読み込みで消えます。</span>
  </p>;
}
