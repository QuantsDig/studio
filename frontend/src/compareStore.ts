import { useSyncExternalStore } from "react";
import type { ParamValue, TradeTotals } from "./api";

/**
 * A trial kept to be set beside others on the 比べる screen. Only the summary and the
 * asset curve: the detail tables stay in the trial's temporary area. Kept in memory while the page lives,
 * like the trial history (ユーザー指示 2026-11-15: results are not kept in the browser), so a reload forgets them.
 */
export type KeptRun = {
  /** The trial's preview id: one trial is kept once. */
  id: string;
  /** Which definition ran (a saved version's name, or the editor). */
  label: string;
  at: string;
  /** The Strategy's screen, when the trial was of a saved Strategy. */
  href?: string;
  conditions: {
    from: string; to: string; initial_cash: number; cost: string; slippage_bps: number;
    max_positions?: number | null; position_budget?: number; budget: string; parameters: Record<string, ParamValue>;
  };
  final_equity: number;
  total_return: number;
  maximum_drawdown: number;
  fills: number;
  open_positions: number;
  trades?: TradeTotals | null;
  /** Commission and slippage, yen. */
  costs?: number;
  taxes_paid?: number;
  /** The asset (holdings valued) by day, yen. */
  curve: { day: string; equity: number }[];
};

/** At most this many: a fifth pushes out the oldest. */
export const KEEP_MAX = 4;

let kept: KeptRun[] = [];
const listeners = new Set<() => void>();
const tell = () => listeners.forEach(l => l());

export function keepRun(run: KeptRun) {
  kept = [...kept.filter(k => k.id !== run.id), run].slice(-KEEP_MAX);
  tell();
}
export function dropRun(id: string) {
  kept = kept.filter(k => k.id !== id);
  tell();
}
export function dropAll() {
  kept = [];
  tell();
}
export function keptRuns(): KeptRun[] { return kept; }

export function useKeptRuns(): KeptRun[] {
  return useSyncExternalStore(listener => { listeners.add(listener); return () => listeners.delete(listener); }, () => kept);
}

/**
 * A currency trial kept for the 比べる screen (オーナー 2026-12-22: 数字を1つ変えて試算し、前の結果と並べる, on the usual screens): its
 * conditions, its rules as written, the totals of every trade, and its pips summed by the day the trades closed. In memory, as above.
 */
export type KeptFx = {
  id: string;
  label: string;
  at: string;
  conditions: { pair: string; frame: string; from: string; to: string; slippage_bps: number; hours?: string };
  /** The rules as tried: each `let` as `name = formula`, then the entry and exit conditions. */
  rules: string[];
  totals: { trades: number; wins: number; win_rate: number | null; sum_pips: number | null; mean_pips: number | null; profit_factor: number | null; max_drawdown_pips: number | null };
  /** The pips summed by the day (JST) the trades closed, from the trades sent. */
  curve: { day: string; pips: number }[];
  /** The trades sent were a part of them (the curve then starts at the oldest sent). */
  part: boolean;
};

let keptFx: KeptFx[] = [];
const fxListeners = new Set<() => void>();
const tellFx = () => fxListeners.forEach(l => l());
let fxSerial = 0;
/** An id for a trial that has none of its own (one not kept by the Service). */
export const nextFxId = () => `fx-${Date.now()}-${++fxSerial}`;
export function keepFx(run: KeptFx) {
  keptFx = [...keptFx.filter(k => k.id !== run.id), run].slice(-KEEP_MAX);
  tellFx();
}
export function dropFx(id: string) {
  keptFx = keptFx.filter(k => k.id !== id);
  tellFx();
}
export function dropAllFx() {
  keptFx = [];
  tellFx();
}
export function useKeptFx(): KeptFx[] {
  return useSyncExternalStore(listener => { fxListeners.add(listener); return () => fxListeners.delete(listener); }, () => keptFx);
}
