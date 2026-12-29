import type { ReactNode } from "react";
import { dropAllFx, dropFx, type KeptFx } from "./compareStore";
import { FX_FRAMES, pairShown } from "./fxViewLogic";
import { TimeChart } from "./StrategyChart";

/** The lines' colours, as on the stocks' 比べる (not blue or orange: they mean a win and a loss, ui-design.md §2). */
const COLORS = ["var(--c-3b4453)", "var(--c-6b4c9a)", "var(--c-177457)", "var(--c-c89514)"];

type Row = { label: string; value: (k: KeptFx) => ReactNode; same?: (k: KeptFx) => string };

const num = (v: number | null, digits = 1) => v === null || !Number.isFinite(v) ? "—" : v.toFixed(digits);
/** A day written as midnight in JST is shown as the day alone. */
const day = (t: string) => t.replace(/T00:00(:00)?\+09:00$/, "");
const rules = (k: KeptFx) => k.rules.join("\n") || "—";

const CONDITIONS: Row[] = [
  { label: "試算した内容", value: k => k.label, same: k => k.label },
  { label: "通貨ペア", value: k => pairShown(k.conditions.pair), same: k => k.conditions.pair },
  { label: "足", value: k => FX_FRAMES[k.conditions.frame] ?? k.conditions.frame, same: k => k.conditions.frame },
  { label: "期間", value: k => <span className="nowrap">{day(k.conditions.from)} 〜 {day(k.conditions.to)}</span>, same: k => `${k.conditions.from}/${k.conditions.to}` },
  { label: "slippage", value: k => `${k.conditions.slippage_bps} bps`, same: k => String(k.conditions.slippage_bps) },
  { label: "時間帯", value: k => k.conditions.hours ?? "指定なし", same: k => k.conditions.hours ?? "" },
  { label: "式", value: k => <span className="compare-rules">{rules(k)}</span>, same: rules },
];

const RESULTS: Row[] = [
  { label: "取引回数", value: k => `${k.totals.trades}回${k.part ? "（送られた分）" : ""}` },
  { label: "勝ち", value: k => `${k.totals.wins}回` },
  { label: "勝率", value: k => k.totals.win_rate === null ? "—" : `${(k.totals.win_rate * 100).toFixed(1)}%` },
  { label: "合計 pips", value: k => num(k.totals.sum_pips) },
  { label: "平均 pips", value: k => num(k.totals.mean_pips, 2) },
  { label: "損益比", value: k => num(k.totals.profit_factor, 2) },
  { label: "最大下落 pips", value: k => num(k.totals.max_drawdown_pips) },
];

/** 比べる for currency trials kept with 比べる用に残す: conditions and totals side by side, and pips summed by day on one chart. Nothing is judged. */
export function CompareFx({ kept }: { kept: KeptFx[] }) {
  const name = (i: number) => `為替の試算${i + 1}`;
  const differs = (row: Row) => row.same !== undefined && new Set(kept.map(row.same)).size > 1;
  const days = kept.flatMap(k => k.curve.map(p => p.day)).sort();
  const table = (caption: string, rows: Row[]) => <table className="strategy-table compare-table">
    <caption>{caption}</caption>
    <thead><tr><th scope="col">項目</th>{kept.map((k, i) => <th key={k.id} scope="col"><i className="compare-swatch" style={{ background: COLORS[i] }} />{name(i)}</th>)}</tr></thead>
    <tbody>{rows.map(r => {
      const diff = differs(r);
      return <tr key={r.label} className={diff ? "compare-differs" : undefined}>
        <th scope="row">{r.label}{diff && <small className="compare-differs-note">（試算で違います）</small>}</th>
        {kept.map(k => <td key={k.id}>{r.value(k)}</td>)}
      </tr>;
    })}</tbody>
  </table>;
  return <section className="compare-fx" aria-label="為替の試算">
    <h2>為替の試算</h2>
    <div className="asset-scroll">{table("為替の条件", CONDITIONS)}</div>
    <div className="asset-scroll">{table("為替の結果", RESULTS)}</div>
    {days.length > 0 && <>
      <TimeChart title="pips の累計（取引を閉じた日ごと）" from={days[0]} to={days[days.length - 1]}
        series={kept.map((k, i) => ({ label: name(i), className: "compare-line", color: COLORS[i], points: k.curve.map(p => ({ day: p.day, value: p.pips })) }))} />
      <p className="muted">取引を閉じた日（日本時間）ごとに pips を足し上げた線です。</p>
    </>}
    <div className="feature-actions">
      {kept.map((k, i) => <button key={k.id} type="button" className="secondary" onClick={() => dropFx(k.id)}>{name(i)}を外す</button>)}
      <button type="button" className="secondary" onClick={dropAllFx}>為替の試算をすべて外す</button>
    </div>
  </section>;
}
