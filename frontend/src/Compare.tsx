import type { ReactNode } from "react";
import { CompareFx } from "./CompareFx";
import { dropAll, dropRun, useKeptFx, useKeptRuns, type KeptRun } from "./compareStore";
import { Link } from "./nav";
import { TimeChart } from "./StrategyChart";
import { percent, yen } from "./strategyLabels";
import { tradeCards } from "./tradeTotals";

/**
 * The lines' colours, one per kept trial, in the order kept. Not blue or orange: they mean a win and a loss
 * (ui-design.md §2). Told apart in the legend by the trial's number as well as by colour.
 */
const COLORS = ["var(--c-3b4453)", "var(--c-6b4c9a)", "var(--c-177457)", "var(--c-c89514)"];

type Row = { label: string; value: (k: KeptRun) => ReactNode; /** The text compared between the trials: a condition that differs is marked. */ same?: (k: KeptRun) => string };

const params = (k: KeptRun) => Object.entries(k.conditions.parameters).map(([n, v]) => `$${n}=${String(v)}`).join("、") || "なし";

const CONDITIONS: Row[] = [
  { label: "試算した内容", value: k => k.href ? <Link href={k.href}>{k.label}</Link> : k.label, same: k => k.label },
  { label: "期間（観測日）", value: k => <span className="nowrap">{k.conditions.from} 〜 {k.conditions.to}</span>, same: k => `${k.conditions.from}/${k.conditions.to}` },
  { label: "初期資金", value: k => `${yen(k.conditions.initial_cash)}円`, same: k => String(k.conditions.initial_cash) },
  { label: "手数料", value: k => k.conditions.cost, same: k => k.conditions.cost },
  { label: "slippage", value: k => `${k.conditions.slippage_bps} bps`, same: k => String(k.conditions.slippage_bps) },
  { label: "保有上限", value: k => k.conditions.max_positions === undefined ? "—" : k.conditions.max_positions === null ? "なし" : `${k.conditions.max_positions}銘柄まで`, same: k => String(k.conditions.max_positions) },
  { label: "1銘柄の予算", value: k => k.conditions.position_budget === undefined ? "指定なし" : `${yen(k.conditions.position_budget)}円まで`, same: k => String(k.conditions.position_budget) },
  { label: "買付対象の条件", value: k => k.conditions.budget, same: k => k.conditions.budget },
  { label: "parameter", value: params, same: params },
];

/** The trade cards (勝率・平均損益・…) of one trial, by label; the labels are the same for every trial with closed trades. */
const card = (k: KeptRun, label: string) => k.trades ? tradeCards(k.trades).find(c => c.label === label)?.value ?? "—" : "—";

const RESULTS: Row[] = [
  { label: "期末資産", value: k => `${yen(Math.round(k.final_equity))}円` },
  { label: "増減", value: k => percent(k.total_return) },
  { label: "最大下落", value: k => percent(k.maximum_drawdown) },
  { label: "約定回数", value: k => `${k.fills}回` },
  { label: "期末の保有銘柄", value: k => k.open_positions },
  { label: "勝率", value: k => card(k, "勝率") },
  { label: "平均損益", value: k => card(k, "平均損益") },
  { label: "損益比", value: k => card(k, "損益比") },
  { label: "平均保有日数", value: k => card(k, "平均保有日数") },
  { label: "費用（手数料＋slippage）", value: k => k.costs === undefined ? "—" : `${yen(Math.round(k.costs))}円` },
  { label: "引かれた税", value: k => k.taxes_paid === undefined ? "—" : `${yen(Math.round(k.taxes_paid))}円` },
];

/**
 * 比べる: the trials kept with 比べる用に残す, side by side. Their summaries in one table, the
 * conditions that differ marked, and their assets as multiples of the initial cash on one chart. Nothing is judged.
 */
export function Compare() {
  const kept = useKeptRuns();
  const fx = useKeptFx();
  if (!kept.length && !fx.length) return <section className="compare-page">
    <h1>試算を比べる</h1>
    <p>まだ何も残していません。Strategy の画面で試算し、結果の上の「比べる用に残す」を押すと、ここに並びます（日本株と為替それぞれ最大4本）。残した試算は、この画面を開いている間だけ持ち、再読み込みで消えます。</p>
    <p><Link href="/strategies">Strategy の一覧へ</Link></p>
  </section>;
  if (!kept.length) return <section className="compare-page">
    <h1>試算を比べる</h1>
    <p className="muted">「比べる用に残す」で残した試算です（最大4本。再読み込みで消えます）。条件が試算どうしで違う行には「試算で違います」と出ます。</p>
    <CompareFx kept={fx} />
  </section>;
  const name = (i: number) => `試算${i + 1}`;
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
  return <section className="compare-page">
    <h1>試算を比べる</h1>
    <p className="muted">「比べる用に残す」で残した試算です（最大4本。再読み込みで消えます）。条件が試算どうしで違う行には「試算で違います」と出ます。</p>
    <div className="asset-scroll">{table("条件", CONDITIONS)}</div>
    <div className="asset-scroll">{table("結果", RESULTS)}</div>
    <TimeChart title="資産の倍率（初期資金を1とした保有込みの資産）" from={days[0]} to={days[days.length - 1]}
      series={kept.map((k, i) => ({ label: name(i), className: "compare-line", color: COLORS[i], points: k.curve.map(p => ({ day: p.day, value: p.equity / k.conditions.initial_cash })) }))} />
    <p className="muted">期間や初期資金が違う試算も、初期資金を1とした倍率で同じ図に描きます。始まりの日が違う線は、その日から始まります。</p>
    <div className="feature-actions">
      {kept.map((k, i) => <button key={k.id} type="button" className="secondary" onClick={() => dropRun(k.id)}>{name(i)}を外す</button>)}
      <button type="button" className="secondary" onClick={dropAll}>すべて外す</button>
    </div>
    {fx.length > 0 && <CompareFx kept={fx} />}
  </section>;
}
