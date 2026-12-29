import { fxDataNote, type FxData } from "./fxData";
import { Fragment, useEffect, useState } from "react";
import { HighlightedCode } from "./HighlightedCode";
import { InstrumentsSearch } from "./InstrumentsSearch";
import { isInstrumentsSearch } from "./instrumentsSearchLogic";
import { jst, qqlApi, fxViewApi, ApiError, type FxSlippage, type ChartEntry, type PortfolioComparison, type PortfolioDeflated, type PortfolioResult, type PortfolioRun, type SavedResult, type SearchTable as Table } from "./api";
import { extent } from "./chartWindow";
import { useScreenHandle } from "./screenBridge";
import { FxDayView, tradeDays } from "./FxDay";
import { FxTrialKeep } from "./FxTrialKeep";
import { FxTrialPlaces } from "./FxTrialPlaces";
import { FxMonthlyBars } from "./FxMonthly";
import { FxVarySample, firstPlace } from "./FxVarySample";
import { FxVarySlice } from "./FxVarySlice";
import { FxVaryFindings, type SearchAnswer } from "./FxVaryFindings";
import { FxVaryTerrain, HEIGHT_NAMES } from "./FxVaryTerrain";
import { VaryChecks, type VaryChecksAnswer } from "./FxVaryChecks";
import { varyRuns } from "./fxVaryLogic";
import { bpsInPips, byEntryHour, halves } from "./fxTrialChecks";
import { MADE_UP_PAIR, isCryptoAsset, pairOfAsset, pairShown } from "./fxViewLogic";
import { hoursClock, hoursText, type FxHours, type FxZoneHours } from "./fxHours";
import { Link } from "./nav";
import { Chart } from "./QqlCharts";
import { instrumentCode, percent, yenText } from "./strategyLabels";
import { keyOf, plural, t, t as say, useLang, type MessageKey } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { Term, TERM } from "./Term";
import "./features.css";
import "./qql.css";

export { extent };

const pct = (v: number | null | undefined) => v === null || v === undefined ? "—" : percent(v);

/** A run's name: its labels on the axes of `vary`, or its cash without axes. */
export function runLabel(run: PortfolioRun, runs: PortfolioRun[]): string {
  const parts: string[] = [];
  if (run.labels) parts.push(Object.entries(run.labels).map(([k, v]) => `${k}=${v}`).join(" "));
  if (parts.length === 0) parts.push(yenText(Number(run.initial_cash)));
  // The run's index leads a name of runs that differ: a long name is cut at its tail where it is drawn.
  return runs.length > 1 ? `#${runs.indexOf(run)} ${parts.join(t("qql.nameSep"))}` : parts.join(t("qql.nameSep"));
}

/** The sells that are not the script's own exits, named (a margin run's, quantity-engine.md 4.1b). */
const SELL_REASON: Record<string, MessageKey> = { delisting: keyOf("qql.sell.delisting"), margin_call: keyOf("qql.sell.marginCall"), margin_term: keyOf("qql.sell.marginTerm") };

/** One run's sells by why they sold, and per window the trades of one reason against the window's return. */
export function SellReasons({ result, run, entries }: { result: PortfolioResult; run: number; entries?: ChartEntry[] }) {
  useLang();
  const reasons = result.runs[run].sell_reasons ?? [];
  const [pick, setPick] = useState(0);
  const k = Math.min(pick, Math.max(reasons.length - 1, 0));
  if (reasons.length === 0) return <p className="muted">{t("qql.sells.none")}</p>;
  return <>
    <div className="table-scroll"><table className="qql-table">
      <thead><tr><th>{t("qql.sells.reason")}</th><th>{t("qql.sells.sells")}</th><th>{t("qql.sells.trades")}</th><th>{t("qql.sells.winRate")}</th><th>{t("qql.sells.meanReturn")}</th><th>{t("qql.sells.perWindow")}</th><th /></tr></thead>
      <tbody>{reasons.map((r, i) => <tr key={r.reason}>
        <td><code>{r.reason}</code>{SELL_REASON[r.reason] && <small className="muted"> {t(SELL_REASON[r.reason])}</small>}</td><td>{r.sells}</td><td>{r.trades}</td><td>{pct(r.trade_win_rate)}</td>
        <td>{pct(r.mean_trade_return)}</td><td>{r.trades_per_window.median ?? "—"}</td>
        <td><button type="button" className="link-button" aria-pressed={i === k} onClick={() => setPick(i)}>{t("qql.sells.compare")}</button></td>
      </tr>)}</tbody>
    </table></div>
    <p className="muted">{t("qql.sells.note")}</p>
    <Chart entries={entries} id={`sell_reason_windows:${run}:${k}`} />
  </>;
}

function Summary({ saved }: { saved: SavedResult }) {
  useLang();
  const q = saved.query as Record<string, any>;
  const strategy = q.source?.id ? t("qql.sum.version", { id: q.source.id, version: q.source.version }) : t("qql.sum.direct");
  const caller = (c: string) => c === "ai" ? "AI" : c === "cli" ? "CLI" : t("qql.caller.screen");
  return <dl className="qql-summary">
    <dt>{t("qql.sum.kind")}</dt><dd>{String(q.kind)}</dd>
    {q.kind === "portfolio" && <><dt>Strategy</dt><dd>{strategy}</dd></>}
    {(q.kind === "fx_trial_pairs" || q.kind === "fx_trial_vary") && Array.isArray(q.assets) && <><dt>{t("qql.sum.pairs")}</dt><dd>{q.assets.map((a: string) => pairOfAsset(a)?.replace("_", "/") ?? a).join(t("qql.listSep"))}</dd></>}
    {(q.kind === "fx_trial" || q.kind === "fx_trial_pairs") && q.strategy?.id && <><dt>Strategy</dt><dd>{t("qql.sum.version", { id: q.strategy.id, version: q.strategy.version })}</dd></>}
    <dt>{t("qql.sum.period")}</dt><dd>{t("trace.span.range", { from: q.period?.from ?? q.from, to: q.period?.to ?? q.to })}</dd>
    {q.hours && <><dt>{t("qql.sum.hours")}</dt><dd>{t("qql.sum.hoursOf", { text: hoursText(q.hours), clock: hoursClock(q.hours) })}</dd></>}
    {q.hours_by_asset && Object.entries(q.hours_by_asset as Record<string, FxHours | FxZoneHours>).map(([a, h]) => <Fragment key={a}><dt>{t("qql.sum.hoursFor", { pair: pairOfAsset(a)?.replace("_", "/") ?? a })}</dt><dd>{hoursText(h)}{"zone" in h ? t("qql.paren", { text: hoursClock(h) }) : ""}</dd></Fragment>)}
    <dt>{t("qql.sum.ranAt")}</dt><dd>{t("qql.sum.ran", { at: jst(saved.at), caller: caller(saved.caller), sec: (saved.elapsed_ms / 1000).toFixed(1) })}</dd>
    <dt>{t("qql.sum.code")}</dt><dd><code className="qql-id">{saved.code ?? "—"}</code></dd>
    <dt>{t("qql.sum.lastDay")}</dt><dd>{saved.data_last_day ?? "—"}</dd>
    {saved.history && <><dt>{t("qql.sum.recordedRun")}</dt><dd>{t("qql.sum.recorded", { at: jst(saved.history.at), caller: caller(saved.history.caller), sec: (saved.history.elapsed_ms / 1000).toFixed(1) })}
      {saved.same_as_history === false && <strong role="note">{t("qql.sum.differs")}</strong>}</dd></>}
    <dt>{t("qql.sum.query")}</dt><dd><code className="qql-id">{saved.query_id.slice(0, 16)}</code> <a href={`/qql/${saved.query_id}`}>{t("qql.sum.latest")}</a></dd>
    {saved.run_id && <><dt>{t("qql.sum.thisRun")}</dt><dd><code className="qql-id">{saved.run_id.slice(0, 16)}</code> <a href={`/qql/run/${saved.run_id}`}>{t("qql.sum.permalink")}</a> <a href={`/api/qql/runs/${saved.run_id}`}>JSON</a></dd></>}
  </dl>;
}

function Portfolio({ saved }: { saved: SavedResult }) {
  useLang();
  const result = saved.result as PortfolioResult;
  const labels = result.runs.map(r => runLabel(r, result.runs));
  const [run, setRun] = useState(0);
  const entries = saved.charts;
  return <>
    <p>{t("qql.pf.lead", { windows: result.windows, sessions: result.sessions, runs: result.runs.length })}</p>
    <section aria-labelledby="qql-dist"><h2 id="qql-dist">{t("qql.pf.dist")}</h2>
      <Chart entries={entries} id="distribution" />
      <div className="table-scroll"><table className="qql-table">
        <thead><tr><th>{t("qql.col.run")}</th><th>{t("trace.ov.colMedian")}</th><th>{t("qql.col.p05")}</th><th>{t("qql.col.p95")}</th><th>{t("qql.col.drawdown")}</th><th>{t("qql.col.beatMarket")}</th><th>{t("qql.col.beatBudget")}</th></tr></thead>
        <tbody>{result.runs.map((r, i) => <tr key={i}>
          <td>{labels[i]}{r.refused && <small role="note">{t("qql.pf.refused", { message: r.refused.message })}</small>}</td><td>{pct(r.total_return.median)}</td><td>{pct(r.total_return.p05)}</td><td>{pct(r.total_return.p95)}</td>
          <td>{pct(r.maximum_drawdown.median)}</td><td>{pct(r.beats.mkt_capw_return)}</td><td>{pct(r.beats.budget_capw_return)}</td>
        </tr>)}</tbody>
      </table></div>
    </section>
    {result.groups && result.groups.length < result.runs.length || result.groups?.some(g => g.diff) ? <section aria-labelledby="qql-groups"><h2 id="qql-groups">{t("qql.groups.title")}</h2>
      <div className="table-scroll"><table className="qql-table">
        <thead><tr><th>{t("qql.groups.group")}</th><th>{t("qql.groups.median")}</th><th>{t("qql.groups.range")}</th><th>{t("qql.groups.p05")}</th><th>{t("qql.groups.beat")}</th><th>{t("qql.groups.diff")}</th><th>{t("qql.groups.beatBase")}</th></tr></thead>
        <tbody>{result.groups!.map((g, i) => <tr key={i}>
          <td>{Object.entries(g.labels).map(([k, v]) => `${k}=${v}`).join(" ") || t("qql.groups.all")}{g.refused.length > 0 && <small role="note">{plural(g.refused.length, { one: t("qql.groups.refused.one", { n: g.refused.length }), other: t("qql.groups.refused.other", { n: g.refused.length }) })}</small>}</td>
          <td>{pct(g.metrics?.total_return.median)}</td>
          <td>{g.metrics?.total_return.median_range ? t("trace.span.range", { from: pct(g.metrics.total_return.median_range[0]), to: pct(g.metrics.total_return.median_range[1]) }) : "—"}</td>
          <td>{pct(g.metrics?.total_return.p05)}</td><td>{pct(g.metrics?.beats.mkt_capw_return)}</td>
          <td>{pct(g.diff?.median_of_differences)}</td><td>{pct(g.diff?.beats_baseline)}</td>
        </tr>)}</tbody>
      </table></div>
    </section> : null}
    <section aria-labelledby="qql-bundle"><h2 id="qql-bundle">{t("qql.bundle.title")}</h2>
      {result.runs.length > 1 && <label className="qql-pick">{t("qql.col.run")} <select value={run} onChange={e => setRun(Number(e.target.value))}>
        {labels.map((l, i) => <option key={i} value={i}>{l}</option>)}</select></label>}
      <Chart entries={entries} id={`equity:${run}`} absent={t("qql.bundle.absent")} />
    </section>
    {result.split && <section aria-labelledby="qql-split"><h2 id="qql-split">{t("qql.split.title")}</h2>
      <SplitSummary result={result} labels={labels} />
      <Chart entries={entries} id="split" /></section>}
    {result.compare && <section aria-labelledby="qql-compare"><h2 id="qql-compare">{t("qql.cmp.title")}</h2>
      <Comparisons result={result} labels={labels} /></section>}
    {result.deflated && <section aria-labelledby="qql-deflated"><h2 id="qql-deflated">{t("qql.dsr.title")}</h2>
      <DeflatedSummary deflated={result.deflated} labels={labels} /></section>}
    {result.runs[0].capital_use && <section aria-labelledby="qql-capital"><h2 id="qql-capital">{t("qql.capital.title")}</h2>
      <div className="table-scroll"><table className="qql-table">
        <thead><tr><th>{t("qql.col.run")}</th><th>{t("qql.capital.cash")}</th><th>{t("qql.capital.top")}</th><th>{t("qql.capital.short")}</th></tr></thead>
        <tbody>{result.runs.map((r, i) => <tr key={i}><td>{labels[i]}</td>
          <td>{pct(r.capital_use?.cash_ratio_mean.median)}</td><td>{pct(r.capital_use?.top_weight_max.median)}</td>
          <td>{pct(r.capital_use?.insufficient_cash_share.median)}</td></tr>)}</tbody>
      </table></div>
      <p className="muted">{t("qql.capital.note")}</p></section>}
    {result.runs.some(r => r.stale_windows) && <details className="strategy-field-note"><summary>{t("qql.stale.title")}</summary><p className="muted" role="note">{t("qql.stale.note", { list: result.runs.map((r, i) => r.stale_windows ? t("qql.stale.item", { label: labels[i], n: r.stale_windows }) : null).filter(Boolean).join(t("qql.listSep")) })}</p></details>}
    {result.runs[0].sell_reasons && <section aria-labelledby="qql-sells"><h2 id="qql-sells">{t("qql.sells.title", { label: labels[run] })}</h2>
      <SellReasons key={run} result={result} run={run} entries={entries} /></section>}
  </>;
}

/** The split's parts, the rank correlation of the runs' medians and where the learning part's best run places. */
function SplitSummary({ result, labels }: { result: PortfolioResult; labels: string[] }) {
  useLang();
  const split = result.split!;
  const best = split.best_in_learn;
  return <p>{t("qql.split.a", { learn: split.learn_windows, test: split.test_windows, at: split.at, across: split.across })} {t("qql.split.rank", { value: split.rank_corr_medians === null ? t("qql.split.fewRuns") : split.rank_corr_medians.toFixed(2) })}
    {best && (best.test_place === null
      ? t("qql.split.noTest", { label: labels[best.run] })
      : t("qql.split.placed", { label: labels[best.run], place: best.test_place, runs: best.runs }))}</p>;
}

/** How much the best run owes to the choice among the runs tried: the tries counted, and the Sharpe ratios with and without the correction. */
function DeflatedSummary({ deflated, labels }: { deflated: PortfolioDeflated; labels: string[] }) {
  useLang();
  const { trials, best } = deflated;
  const num = (v: number | null | undefined) => v === null || v === undefined ? "—" : String(Number(v.toPrecision(3)));
  return <>
    <p>{t("qql.dsr.tried", { total: trials.total, thisQuery: trials.this_query, prior: trials.prior, history: trials.lines_read !== undefined ? t("qql.dsr.history", { family: trials.family ? t("qql.dsr.family", { name: trials.family }) : "", read: trials.lines_read, unreadable: trials.lines_unreadable ?? 0 }) : "" })} {t("qql.dsr.windows", { used: deflated.windows_used, days: deflated.days, skipped: deflated.windows_skipped })}</p>
    {best ? (best.dsr === null
      ? <p>{t("qql.dsr.noDsr", { label: labels[best.run] ?? best.run, sharpe: num(best.sharpe_annual), psr: pct(best.psr), reason: best.dsr_unavailable ?? (deflated.sr_variance_source === "unavailable" ? t("qql.dsr.reasonFew") : t("qql.dsr.reasonOne")) })}</p>
      : <p>{t("qql.dsr.best", { label: labels[best.run] ?? best.run, sharpe: num(best.sharpe_annual), total: trials.total, sr0: num(best.sr0_daily), psr: pct(best.psr), dsr: pct(best.dsr) })}
        {deflated.sr_variance_n !== undefined && t("qql.dsr.varN", { n: deflated.sr_variance_n })}
        {deflated.sr_variance_source === "runs_and_history" && t("qql.dsr.varHistory", { n: trials.sharpes_from_history ?? 0 })}</p>)
      : <p>{t("qql.dsr.none")}</p>}
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.dsr.aria")}>
      <thead><tr><th>{t("qql.col.run")}</th><th>{t("qql.dsr.sharpe")}</th><th>{t("qql.dsr.skew")}</th><th>{t("qql.dsr.kurtosis")}</th></tr></thead>
      <tbody>{deflated.runs.map((r, i) => <tr key={i}><td>{Object.entries(r.labels).map(([k, v]) => `${k}=${v}`).join(" ") || `#${i}`}</td>
        <td>{num(r.sharpe_annual)}</td><td>{num(r.skew)}</td><td>{num(r.kurtosis)}</td></tr>)}</tbody>
    </table></div>
  </>;
}

/** A cell of a result table: a whole number exactly (a count must not be rounded), any other number to 6 significant digits. */
export function cell(v: unknown): string {
  if (v === null || v === undefined) return "—";
  if (typeof v === "number") return Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(6)));
  return String(v);
}

function Rows({ table, label, format, headers }: {
  table: { columns: string[]; rows: unknown[][] }; label: string;
  /** How a column is written, by its name (others by `cell`). */ format?: (column: string, v: unknown) => string | undefined;
  /** The heading of a column, by its name (others by the name itself). */ headers?: Record<string, MessageKey>;
}) {
  return <div className="table-scroll"><table className="qql-table" aria-label={label}>
    <thead><tr>{table.columns.map(c => <th key={c} title={headers?.[c] ? c : undefined}>{headers?.[c] ? t(headers[c]) : c}</th>)}</tr></thead>
    <tbody>{table.rows.map((row, i) => <tr key={i}>{row.map((v, j) => <td key={j}>{format?.(table.columns[j], v) ?? cell(v)}</td>)}</tr>)}</tbody>
  </table></div>;
}

/** The charts of one table (their ids begin with the table's name). */
function TableCharts({ entries, table }: { entries?: ChartEntry[]; table: string }) {
  return <>{entries?.filter(e => e.id.startsWith(`${table}:`)).map(e => <Chart key={e.id} entries={entries} id={e.id} />)}</>;
}

/** One thing told of an exit by `exit_return` (qql.md): the exit, the part it is about, and the sentence. */
type ExitNote = { exit: string; kind: string; role?: string; message: string };

/** A sentence of the Service with its `…` parts (a condition, an operator) as code, not as backticks. */
const withCode = (text: string) => text.split("`").map((part, i) => i % 2 === 1 ? <code key={i}>{part}</code> : part);

function SearchTable({ saved }: { saved: SavedResult }) {
  useLang();
  const result = saved.result as { columns: string[]; rows: unknown[][]; total_rows: number; truncated: boolean; tables?: Table[]; expanded?: unknown; codes_not_stocks?: string[]; exit_notes?: ExitNote[] };
  const entries = saved.charts;
  const outside = result.codes_not_stocks ?? [];
  const exitNotes = result.exit_notes ?? [];
  return <>
    <p>{plural(result.total_rows, { one: t("qql.rows.one", { total: result.total_rows }), other: t("qql.rows.other", { total: result.total_rows }) })}{result.truncated ? t("qql.rows.shown", { n: result.rows.length }) : ""}</p>
    {/* A code written that is not a domestic common stock (an ETF, ETN, REIT…) gives no row: said, not left as a silent 0 (qql.md codes). */}
    {outside.length > 0 && <p className="notice" role="note">{tn("qql.outside", { codes: outside.map(c => c.replace(/^JP_/, "")).join(t("qql.codesSep")), term: <Term name={TERM.population} /> })}</p>}
    {/* What is told of an exit's branches that can never be taken, and of the positions whose snapshot was unknown (qql.md exit_return): facts, the values are not changed by them. */}
    {exitNotes.length > 0 && <div className="notice" role="note" aria-label={t("qql.exit.aria")}>
      <p>{t("qql.exit.lead")}</p>
      <ul className="qql-exit-notes">{exitNotes.map((n, i) => <li key={i}>{tn("qql.exit.item", { exit: <code>{n.exit}</code>, role: n.role ? t("qql.exit.role", { role: n.role }) : "" })}{withCode(n.message)}</li>)}</ul>
    </div>}
    <TableCharts entries={entries} table="main" />
    <Rows table={result} label={t("qql.table.all")} />
    {result.tables?.map((t, i) => <section key={i} aria-labelledby={`qql-table-${i}`}>
      <h2 id={`qql-table-${i}`}><code>{t.name}</code></h2>
      {t.truncated && <p className="muted">{say("qql.table.groups", { total: t.total_groups ?? "", n: t.rows.length })}</p>}
      <TableCharts entries={entries} table={t.name} />
      <Rows table={t} label={t.name} />
    </section>)}
    {result.expanded !== undefined && <details className="qql-expanded"><summary>{t("qql.expanded")}</summary>
      <HighlightedCode text={JSON.stringify(result.expanded, null, 2)} language="json" /></details>}
  </>;
}

const FX_SIDES: Record<string, MessageKey> = { all: keyOf("fx.side.all"), long: keyOf("fx.side.long"), short: keyOf("fx.side.short") };
const FX_REASONS: Record<string, MessageKey> = { STOP: keyOf("fx.reason.stop"), TAKE: keyOf("fx.reason.take"), EXIT: keyOf("fx.reason.exit"), MAX_BARS: keyOf("fx.reason.maxBars"), TIME: keyOf("fx.reason.time") };
const FX_FRAME_NAMES: Record<string, MessageKey> = {
  m1: keyOf("fx.frame.m1"), m5: keyOf("fx.frame.m5"), m15: keyOf("fx.frame.m15"), h1: keyOf("fx.frame.h1"), h4: keyOf("fx.frame.h4"), d1: keyOf("fx.frame.d1"),
};
/** A side, an exit reason or a bar size in words; the code itself when it is none of those. */
const sideName = (k: string) => FX_SIDES[k] ? t(FX_SIDES[k]) : k;
const reasonName = (k: string) => FX_REASONS[k] ? t(FX_REASONS[k]) : k;
const frameName = (k: string) => FX_FRAME_NAMES[k] ? t(FX_FRAME_NAMES[k]) : k;
/** A count of bars, and the range of the bars stored. */
const barCount = (n: number) => plural(n, { one: t("qql.fx.nBars.one", { n }), other: t("qql.fx.nBars.other", { n }) });
const heldText = (h: { first_day: string; last_day: string; minutes: number }) => t("qql.fx.held", { from: h.first_day.slice(0, 10), to: h.last_day.slice(0, 10), n: h.minutes });

type FxBarsResult = {
  pair: string; frame: string; columns: string[]; rows: unknown[][]; total_rows: number; bars_in_period: number; truncated: boolean;
  summary: {
    bars: number; minutes: number; crossed: number; spread_close: { mean: number | null; max: number | null }; range_mid_mean: number | null;
    open_to_close_mid: { mean: number | null; std: number | null; up: number; down: number; flat: number; mean_pips?: number | null; std_pips?: number | null };
  };
  /** The size of one pip of the pair in its price (0.01 for a pair quoted in JPY, else 0.0001); absent from a Service before it. */
  pip_size?: number;
  held: { first_day: string; last_day: string; minutes: number } | null;
  notes: string[];
};


/** A move in pips; a crypto symbol's (pip_size 1, qql.md 2.9a) in yen, as its "pips" columns are the yen difference. */
const pipText = (v: number, inYen?: boolean) => {
  if (!inYen) return `${v.toFixed(1)} pips`;
  const text = t("fmt.yen", { n: num(Math.abs(v), { maximumFractionDigits: Math.abs(v) >= 100 ? 0 : 2 }) });
  return v < 0 ? `-${text}` : text;
};
/** A difference of prices in pips first, the price difference after it; the price alone when the pip size is not known. */
const pricePips = (v: number | null, pip?: number) => v === null ? "—" : pip ? t("qql.fx.paren", { a: pipText(v / pip), b: cell(v) }) : cell(v);
/** A move given both ways (pips the Service counted, and the ratio): the pips first, the percentage after; the percentage alone without pips. */
const pipsRatio = (pips: number | null | undefined, v: number | null) => pips === undefined || pips === null ? ratio(v) : t("qql.fx.paren", { a: pipText(pips), b: ratio(v) });
/** A trade's return as a percentage to 2 decimals, as the stocks' results write theirs; the pips ahead of it carry the finer move. */
const tradePct = (v: number | null) => v === null ? "—" : `${(v * 100).toFixed(2)}%`;
/** A trade's move: the pips first, the percentage after; the percentage alone without pips. */
const pipsPct = (pips: number | null | undefined, v: number | null, inYen?: boolean) => pips === undefined || pips === null ? tradePct(v) : t("qql.fx.paren", { a: pipText(pips, inYen), b: tradePct(v) });

/** The columns of the FX trial's tables by their names: pips to one decimal, the returns (ratios) as percentages, the side and the reason in words. */
const fxColumn = (column: string, v: unknown) => typeof v === "string"
  ? column === "side" ? sideName(v) : column === "reason" ? reasonName(v) : undefined
  : typeof v !== "number" ? undefined
  : column === "win_rate" ? `${(v * 100).toFixed(1)}%`
  : column === "profit_factor" ? v.toFixed(2)
  : column === "mean_bars" ? v.toFixed(1)
  : column === "gross_profit" || column === "gross_loss" ? tradePct(v)
  : column === "pips" || column.endsWith("_pips") ? v.toFixed(1)
  : column === "return" || column.endsWith("_return") ? tradePct(v) : undefined;

/** The headings of the FX trial's tables (the Service's column names stay on each heading's tooltip, for a query that reads them). */
const FX_TRIAL_HEADERS: Record<string, MessageKey> = {
  month: keyOf("qql.fx.h.month"), stage: keyOf("qql.fx.h.stage"), trades: keyOf("qql.fx.h.trades"), sum_return: keyOf("qql.fx.h.sumReturn"), sum_pips: keyOf("qql.fx.h.sumPips"),
  long_trades: keyOf("qql.fx.h.longTrades"), long_sum_return: keyOf("qql.fx.h.longSumReturn"), long_sum_pips: keyOf("qql.fx.h.longSumPips"),
  short_trades: keyOf("qql.fx.h.shortTrades"), short_sum_return: keyOf("qql.fx.h.shortSumReturn"), short_sum_pips: keyOf("qql.fx.h.shortSumPips"),
  entry_time: keyOf("qql.fx.h.entryTime"), side: keyOf("qql.fx.h.side"), entry_price: keyOf("qql.fx.h.entryPrice"), exit_time: keyOf("qql.fx.h.exitTime"), exit_price: keyOf("qql.fx.h.exitPrice"),
  reason: keyOf("qql.fx.h.reason"), bars: keyOf("qql.fx.h.bars"), return: keyOf("qql.fx.h.return"), pips: keyOf("qql.fx.h.pips"),
  wins: keyOf("qql.fx.h.wins"), losses: keyOf("qql.fx.h.losses"), win_rate: keyOf("qql.fx.h.winRate"), mean_return: keyOf("qql.fx.h.meanReturn"), mean_pips: keyOf("qql.fx.h.meanPips"),
  gross_profit: keyOf("qql.fx.h.grossProfit"), gross_loss: keyOf("qql.fx.h.grossLoss"), profit_factor: keyOf("qql.fx.h.profitFactor"), mean_bars: keyOf("qql.fx.h.meanBars"),
};

/** A small ratio as a percentage to 6 significant digits (a minute's move is a few thousandths of a percent). */
const ratio = (v: number | null) => v === null ? "—" : `${cell(v * 100)}%`;

/** An `fx_bars` result: the numbers of every bar that passed the filters, then the bars shown. */
function FxBars({ saved }: { saved: SavedResult }) {
  useLang();
  const r = saved.result as FxBarsResult;
  const s = r.summary;
  const move = s.open_to_close_mid;
  return <>
    <p>{t("qql.fx.bars.lead", { pair: pairShown(r.pair), frame: frameName(r.frame), rows: r.total_rows, inPeriod: r.bars_in_period, shown: r.truncated ? t("qql.fx.bars.shown", { n: r.rows.length }) : "" })}</p>
    <dl className="qql-summary">
      <dt>{t("qql.fx.bars.spread")}</dt><dd>{t("qql.fx.bars.spreadValue", { mean: pricePips(s.spread_close.mean, r.pip_size), max: pricePips(s.spread_close.max, r.pip_size) })}</dd>
      <dt>{t("qql.fx.bars.range")}</dt><dd>{t("qql.fx.bars.rangeValue", { mean: pricePips(s.range_mid_mean, r.pip_size) })}</dd>
      <dt>{t("qql.fx.bars.move")}</dt><dd>{t("qql.fx.bars.moveValue", { mean: pipsRatio(move.mean_pips, move.mean), std: pipsRatio(move.std_pips, move.std), up: move.up, down: move.down, flat: move.flat })}</dd>
      <dt>{t("qql.fx.bars.crossed")}</dt><dd>{barCount(s.crossed)}</dd>
      <dt>{t("qql.fx.heldRange")}</dt><dd>{r.held ? heldText(r.held) : t("qql.fx.noBarsPair")}</dd>
    </dl>
    <Rows table={r} label={t("qql.fx.rows.bars")} />
    <details><summary>{t("qql.fx.colsHelp")}</summary><ul>{r.notes.map((n, i) => <li key={i}>{n}</li>)}</ul></details>
  </>;
}

type FxSearchResult = {
  pair: string; frame: string; columns: string[]; rows: unknown[][]; total_rows: number; total_groups: number | null; truncated: boolean;
  bars_in_period: number; unknown_rows: number; bars_evaluated: number; horizon: number;
  held: { first_day: string; last_day: string; minutes: number } | null;
  notes: string[];
};

/** An `fx_search` result: how many bars passed the condition, then the rows (bars, or groups with their aggregations). */
function FxSearch({ saved }: { saved: SavedResult }) {
  useLang();
  const r = saved.result as FxSearchResult;
  const shown = r.truncated ? r.total_groups === null ? t("qql.fx.search.shownBars", { n: r.rows.length }) : t("qql.fx.search.shownGroups", { n: r.rows.length }) : "";
  return <>
    <p>{t("qql.fx.search.lead", {
      pair: pairShown(r.pair), frame: frameName(r.frame), rows: r.total_rows, inPeriod: r.bars_in_period,
      unknown: r.unknown_rows > 0 ? t("qql.fx.search.unknown", { n: r.unknown_rows }) : "",
      groups: r.total_groups === null ? "" : t("qql.fx.search.groups", { n: r.total_groups }), shown,
    })}</p>
    <dl className="qql-summary">
      <dt>{t("qql.fx.heldRange")}</dt><dd>{r.held ? heldText(r.held) : t("qql.fx.noBarsPair")}</dd>
    </dl>
    <Rows table={r} label={r.total_groups === null ? t("qql.fx.rows.bars") : t("qql.fx.rows.groups")} />
    <details><summary>{t("qql.fx.colsHelp")}</summary><ul>{r.notes.map((n, i) => <li key={i}>{n}</li>)}</ul></details>
  </>;
}

type FxTrialSide = {
  trades: number; wins: number; losses: number; win_rate: number | null; sum_return: number; mean_return: number | null; median_return: number | null;
  mean_win: number | null; mean_loss: number | null; profit_factor: number | null; best: number | null; worst: number | null; max_drawdown: number;
  mean_bars: number | null; reasons: Record<string, number>;
  /** The same moves in pips (each trade's price difference over the pip size, with its side); absent from a Service before it. */
  sum_pips?: number; mean_pips?: number | null; median_pips?: number | null; mean_win_pips?: number | null; mean_loss_pips?: number | null;
  best_pips?: number | null; worst_pips?: number | null; max_drawdown_pips?: number;
};
type FxTrialResult = {
  pair: string; frame: string; columns: string[]; rows: unknown[][]; total_rows: number; truncated: boolean;
  summary: { all: FxTrialSide; long: FxTrialSide | null; short: FxTrialSide | null };
  monthly: { columns: string[]; rows: unknown[][] };
  /** What closed on each trading day (absent from a Service before it): the days the chart of a day can open. */
  trade_days?: { columns: string[]; rows: unknown[][] };
  open_position: { side: string; entry_time: string; entry_price: number; last_time: string; last_price: number; unrealised_return: number | null; unrealised_pips?: number | null } | null;
  pip_size?: number;
  /** Where the bars held end beside the period's end (a live answer only). */
  fx_data?: FxData;
  /** Entries not made outside the hours (only when the query writes `hours`). */
  outside_hours?: number;
  bars_in_period: number; flat_bars: number; unknown_entries: number; unknown_exits: number; unknown_levels: number; conflicts: number; unfilled: number;
  held: { first_day: string; last_day: string; minutes: number } | null;
  notes: string[];
};


/** An `fx_trial` result: the numbers by side, the trades by the month they closed in, then the trades. */
/**
 * How far the win rate of this many trades reaches, as a fact beside the count (4 trades and 75% read like a
 * finding): the 95% Wilson interval of wins in trades. No word on whether it is enough; the width says it.
 */
export function winInterval(wins: number, trades: number): [number, number] | undefined {
  if (trades <= 0) return undefined;
  const z = 1.959964, p = wins / trades, z2 = z * z / trades;
  const mid = (p + z2 / 2) / (1 + z2), half = z * Math.sqrt(p * (1 - p) / trades + z2 / (4 * trades)) / (1 + z2);
  return [Math.max(0, mid - half), Math.min(1, mid + half)];
}
function winSpread(all: FxTrialSide | undefined): string {
  const range = all && all.win_rate !== null ? winInterval(all.wins, all.trades) : undefined;
  if (!range) return "";
  const params = { rate: (all!.win_rate! * 100).toFixed(1), n: all!.trades, lo: (range[0] * 100).toFixed(0), hi: (range[1] * 100).toFixed(0) };
  return plural(all!.trades, { one: t("qql.fx.winSpread.one", params), other: t("qql.fx.winSpread.other", params) });
}

export function FxTrial({ saved }: { saved: SavedResult }) {
  useLang();
  const r = saved.result as FxTrialResult;
  const sides = (["all", "long", "short"] as const).flatMap(k => r.summary[k] ? [{ k, s: r.summary[k] as FxTrialSide }] : []);
  const skipped = [
    r.conflicts > 0 ? t("qql.fx.skip.conflicts", { n: r.conflicts }) : "",
    r.unknown_entries > 0 ? t("qql.fx.skip.unknownEntries", { n: r.unknown_entries }) : "",
    r.unknown_levels > 0 ? t("qql.fx.skip.unknownLevels", { n: r.unknown_levels }) : "",
    r.unknown_exits > 0 ? t("qql.fx.skip.unknownExits", { n: r.unknown_exits }) : "",
    r.unfilled > 0 ? t("qql.fx.skip.unfilled", { n: r.unfilled }) : "",
    (r.outside_hours ?? 0) > 0 ? t("qql.fx.skip.outsideHours", { n: r.outside_hours ?? 0 }) : "",
  ].filter(Boolean);
  // The trial's slippage first, when it is none (user 2026-12-06: the default stays 0, said on top).
  const noSlip = Number((saved.query as { slippage_bps?: number } | undefined)?.slippage_bps ?? 0) === 0;
  // A crypto symbol's trial (qql.md 2.9a): its assumed spread and carry said on top, its "pips" in yen.
  const asked = saved.query as { asset?: string; spread_bps?: number; carry_bps_per_day?: number } | undefined;
  const crypto = isCryptoAsset(asked?.asset) || asked?.spread_bps !== undefined;
  const pp = (pips: number | null | undefined, v: number | null) => pipsPct(pips, v, crypto);
  const providers = <Link href="/setup#setup-providers">{t("qql.fx.providers")}</Link>;
  const orderDesc = (saved.query as { order?: string } | undefined)?.order === "desc";
  const tradeWhat = r.truncated
    ? orderDesc ? t("qql.fx.tradeTable.latest", { total: r.total_rows, n: r.rows.length }) : t("qql.fx.tradeTable.first", { total: r.total_rows, n: r.rows.length })
    : plural(r.rows.length, { one: t("qql.fx.tradeTable.allOne", { n: r.rows.length }), other: t("qql.fx.tradeTable.allOther", { n: r.rows.length }) });
  return <>
    {crypto && <p className="notice fx-trial-crypto" role="note">{t("qql.fx.crypto.note", { spread: asked?.spread_bps ?? "—", carry: asked?.carry_bps_per_day ?? "—" })}</p>}
    {noSlip && <p className="notice fx-trial-no-slip" role="note">{tn("qql.fx.noSlip", { term: <Term name={TERM.slippage} /> })}{r.rows.length > 0 && t("qql.fx.noSlip.measured", { title: t("qql.fx.costs.title") })}</p>}
    <p>{t("qql.fx.trial.lead", { pair: pairShown(r.pair), frame: frameName(r.frame), trades: r.total_rows, inPeriod: r.bars_in_period, spread: winSpread(r.summary.all as FxTrialSide | undefined) })}</p>
    {fxDataNote(r.fx_data) && <p className="muted fx-data-note">{fxDataNote(r.fx_data)}</p>}
    {!crypto && r.held && <FxTrialKeep saved={saved} r={r} />}
    {!r.held && <p role="status">{crypto ? tn("qql.fx.noBars.crypto", { link: providers }) : tn("qql.fx.noBars.fx", { link: providers })}</p>}
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.fx.sides.aria")}>
      <thead><tr><th>{t("qql.fx.col.side")}</th><th>{t("qql.fx.col.trades")}</th><th>{t("qql.fx.col.wins")}</th><th>{t("qql.fx.col.losses")}</th><th>{t("qql.fx.col.winRate")}</th><th>{t("qql.fx.col.sum")}</th><th>{t("qql.fx.col.mean")}</th><th>{t("qql.fx.col.median")}</th><th>{t("qql.fx.col.meanWin")}</th><th>{t("qql.fx.col.meanLoss")}</th><th>{t("qql.fx.col.profitFactor")}</th><th>{t("qql.fx.col.best")}</th><th>{t("qql.fx.col.worst")}</th><th>{t("qql.fx.col.maxDrawdown")}</th><th>{t("qql.fx.col.meanBars")}</th><th>{t("qql.fx.col.exits")}</th></tr></thead>
      <tbody>{sides.map(({ k, s }) => <tr key={k}>
        <td>{sideName(k)}</td><td>{s.trades}</td><td>{s.wins}</td><td>{s.losses}</td><td>{s.win_rate === null ? "—" : `${(s.win_rate * 100).toFixed(1)}%`}</td><td>{pp(s.sum_pips, s.sum_return)}</td><td>{pp(s.mean_pips, s.mean_return)}</td><td>{pp(s.median_pips, s.median_return)}</td>
        <td>{pp(s.mean_win_pips, s.mean_win)}</td><td>{pp(s.mean_loss_pips, s.mean_loss)}</td><td>{s.profit_factor === null ? "—" : s.profit_factor.toFixed(2)}</td><td>{pp(s.best_pips, s.best)}</td><td>{pp(s.worst_pips, s.worst)}</td><td>{pp(s.max_drawdown_pips, s.max_drawdown)}</td><td>{s.mean_bars === null ? "—" : t("qql.fx.nBars.other", { n: s.mean_bars.toFixed(1) })}</td>
        <td>{Object.entries(s.reasons).filter(([, n]) => n > 0).map(([code, n]) => `${reasonName(code)} ${n}`).join(t("qql.listSep")) || "—"}</td>
      </tr>)}</tbody>
    </table></div>
    {/* Where it bought and sold, right under its numbers (検証 2026-12-23: two screens below the result, missed at first sight). */}
    {saved.run_id ? <FxDayView runId={saved.run_id} days={tradeDays(r.trade_days)} trialFrame={r.frame} pair={r.pair} />
      : !crypto && r.held && r.pip_size !== undefined && <FxTrialPlaces pair={r.pair} frame={r.frame} pip={r.pip_size} columns={r.columns} rows={r.rows} held={r.held} truncated={r.truncated} />}
    {r.open_position && <p>{t("qql.fx.open", { side: sideName(r.open_position.side), time: r.open_position.entry_time, entry: cell(r.open_position.entry_price), last: cell(r.open_position.last_price), pnl: pp(r.open_position.unrealised_pips, r.open_position.unrealised_return) })}</p>}
    {skipped.length > 0 && <p className="muted">{t("qql.fx.skip.text", { list: skipped.join(t("qql.listSep")) })}</p>}
    <dl className="qql-summary">
      <dt>{t("qql.fx.heldRange")}</dt><dd>{r.held ? heldText(r.held) : crypto ? t("qql.fx.noBarsInstrument") : t("qql.fx.noBarsPair")}</dd>
    </dl>
    <FxTrialReading />
    <FxTrialHalves r={r} query={saved.query} inYen={crypto} />
    {!crypto && <FxTrialCosts r={r} query={saved.query} />}
    <h2>{t("qql.fx.monthly")}</h2>
    <FxMonthlyBars table={r.monthly} />
    <details className="fx-trial-table"><summary>{t("qql.fx.monthTable", { n: r.monthly.rows.length })}</summary>
      <Rows table={r.monthly} label={t("qql.fx.monthly")} format={fxColumn} headers={FX_TRIAL_HEADERS} />
    </details>
    <h2>{t("qql.fx.trades")}</h2>
    <details className="fx-trial-table"><summary>{t("qql.fx.tradeTable", { what: tradeWhat })}</summary>
      <Rows table={r} label={t("qql.fx.trades")} format={fxColumn} headers={FX_TRIAL_HEADERS} />
    </details>
    <details><summary>{t("qql.fx.assumptions")}</summary><ul>{r.notes.map((n, i) => <li key={i}>{n}</li>)}</ul></details>
  </>;
}

/** The asked period `from`..`to` (`to` not included) cut to the stored bars, and whether it was cut. */
export function heldSpan(from: string, to: string, held: { first_day: string; last_day: string } | null | undefined): { from: string; to: string; clipped: boolean } {
  if (!held) return { from, to, clipped: false };
  const first = held.first_day.slice(0, 10);
  const after = new Date(Date.parse(`${held.last_day.slice(0, 10)}T00:00:00Z`) + 86_400_000).toISOString().slice(0, 10);
  const lo = first > from ? first : from, hi = after < to ? after : to;
  return hi > lo ? { from: lo, to: hi, clipped: lo !== from || hi !== to } : { from, to, clipped: false };
}

/** The period cut in two: the same numbers for the first and the second half, side by side. */
function FxTrialHalves({ r, query, inYen }: { r: FxTrialResult; query: unknown; inYen?: boolean }) {
  useLang();
  const q = query as { from?: string; to?: string } | undefined;
  // The halves are cut inside the stored bars: a period that starts before the first stored bar would
  // otherwise show a first half of 0 trades for want of data.
  const span = q?.from && q.to ? heldSpan(q.from.slice(0, 10), q.to.slice(0, 10), r.held) : undefined;
  const h = span ? halves(span.from, span.to, r, r.monthly) : undefined;
  if (!h || !span || r.total_rows === 0) return null;
  const pf = (v: number | null | undefined) => v === null || v === undefined ? "—" : v.toFixed(2);
  return <details className="fx-trial-halves" open>
    <summary>{t("qql.fx.half.title")}</summary>
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.fx.half.aria")}>
      <thead><tr><th>{t("qql.fx.col.period")}</th><th>{t("qql.fx.col.trades")}</th>{!h.byMonth && <><th>{t("qql.fx.col.wins")}</th><th>{t("qql.fx.col.profitFactor")}</th></>}<th>{t("qql.fx.col.sum")}</th><th>{t("qql.fx.col.mean")}</th></tr></thead>
      <tbody>{h.rows.map(x => <tr key={x.part}>
        <td>{t("qql.fx.half.cell", { label: x.part === "first" ? t("qql.fx.half.first") : t("qql.fx.half.second"), from: x.from, to: x.to })}</td><td>{x.trades}</td>
        {!h.byMonth && <><td>{x.wins}</td><td>{pf(x.profitFactor)}</td></>}
        <td>{x.sumPips === undefined ? "—" : pipText(x.sumPips, inYen)}</td><td>{x.meanPips === null || x.meanPips === undefined ? "—" : pipText(x.meanPips, inYen)}</td>
      </tr>)}</tbody>
    </table></div>
    <p className="muted">{h.byMonth ? t("qql.fx.half.byMonth") : t("qql.fx.half.byEntry")}{span.clipped && t("qql.fx.half.clipped")}</p>
  </details>;
}

const jstDay = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(0, 10);

/** The slips measured on the pair over the trial's period (its last 92 days at most); undefined while not read or on a Service without the entry. */
function useMeasuredSlips(pair: string, query: unknown): FxSlippage | undefined {
  const q = query as { to?: string; from?: string } | undefined;
  const [slip, setSlip] = useState<FxSlippage>();
  useEffect(() => {
    const to = q?.to ? Date.parse(q.to.length <= 10 ? `${q.to}T00:00:00+09:00` : q.to) : NaN;
    const from = q?.from ? Date.parse(q.from.length <= 10 ? `${q.from}T00:00:00+09:00` : q.from) : NaN;
    // The made-up pair has no slips measured (no order is sent on it): not asked (a 404 in the console of the demo, 2026-12-22).
    if (!pair || pair === MADE_UP_PAIR || !Number.isFinite(to)) return;
    const end = Math.min(to, Date.now()), start = Math.max(Number.isFinite(from) ? from : -Infinity, end - 92 * 86_400_000);
    if (!(start < end)) return;
    const ask = new AbortController();
    fxViewApi.slippage(pair, start, end, ask.signal).then(setSlip, () => setSlip(undefined));
    return () => ask.abort();
  }, [pair, q?.from, q?.to]);
  return slip;
}

/**
 * The trial's costs beside what was measured: the slippage asked in pips at the trades' price, and the
 * trades by the hour they were entered in with the spread of that bar (the spread is in the trial's fills already).
 */
function FxTrialCosts({ r, query }: { r: FxTrialResult; query: unknown }) {
  useLang();
  const bps = Number((query as { slippage_bps?: number } | undefined)?.slippage_bps ?? 0);
  const hours = byEntryHour(r);
  const ep = r.columns.indexOf("entry_price");
  const prices = ep < 0 ? [] : r.rows.map(x => Number(x[ep])).filter(Number.isFinite);
  const price = prices.length ? prices.reduce((a, b) => a + b, 0) / prices.length : undefined;
  const slip = useMeasuredSlips(r.pair, query);
  if (!hours?.length || !r.pip_size) return null;
  const pip = r.pip_size;
  const at = (k: "signals" | "orders", h: number) => slip?.[k].hours.find(x => x.hour === h);
  const both = [...new Set([...hours.map(x => x.hour), ...(slip ? [...slip.signals.hours, ...slip.orders.hours].map(x => x.hour) : [])])].sort((a, b) => a - b);
  const measured = (x: { count: number; mean_pips: number | null; max_pips: number | null } | undefined) =>
    !x || x.count === 0 || x.mean_pips === null ? "—" : t("qql.fx.costs.measured", { mean: x.mean_pips.toFixed(2), max: x.max_pips?.toFixed(2) ?? "—", n: x.count });
  return <details className="fx-trial-costs">
    <summary>{t("qql.fx.costs.title")}</summary>
    <p>{tn("qql.fx.costs.lead", {
      term: <Term name={TERM.slippage} />, bps,
      detail: price !== undefined ? t("qql.fx.costs.detail", { price: cell(price), pips: bpsInPips(bps, price, pip).toFixed(2), bpsPerPip: (pip / price * 10_000).toFixed(2) }) : "",
    })}</p>
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.fx.costs.aria")}>
      <thead><tr><th>{t("qql.fx.costs.hour")}</th><th>{t("qql.fx.col.trades")}</th><th>{t("qql.fx.costs.spreadMean")}</th><th>{t("qql.fx.costs.spreadMax")}</th><th>{t("qql.fx.col.sum")}</th>{slip && <><th>{t("qql.fx.costs.signalDiff")}</th><th>{t("qql.fx.costs.orderSlip")}</th></>}</tr></thead>
      <tbody>{both.map(h => { const x = hours.find(y => y.hour === h); return <tr key={h}>
        <td>{t("qql.fx.costs.hourCell", { h })}</td><td>{x?.trades ?? 0}</td><td>{!x || x.meanSpread === null ? "—" : pipText(x.meanSpread)}</td><td>{!x || x.maxSpread === null ? "—" : pipText(x.maxSpread)}</td><td>{x ? pipText(x.sumPips) : "—"}</td>
        {slip && <><td>{measured(at("signals", h))}</td><td>{measured(at("orders", h))}</td></>}
      </tr>; })}</tbody>
    </table></div>
    <p className="muted">{r.truncated ? t("qql.fx.costs.cut", { n: r.rows.length, total: r.total_rows }) : ""}{slip
      ? t("qql.fx.costs.slip", { from: jstDay(slip.from), to: jstDay(slip.to - 1), signals: measured(slip.signals), orders: measured(slip.orders) })
      : t("qql.fx.costs.noSlip")}</p>
  </details>;
}

type FxPairsSide = {
  trades: number; wins: number; losses: number; win_rate: number | null; sum_return: number; mean_return: number | null;
  sum_pips: number; mean_pips: number | null; gross_profit: number; gross_loss: number; profit_factor: number | null; mean_bars: number | null;
};
type FxTrialPairsResult = {
  frame: string | null;
  summary: { all: FxPairsSide; long: FxPairsSide | null; short: FxPairsSide | null };
  monthly: { columns: string[]; rows: unknown[][] };
  pairs: {
    asset: string; pair: string; pip_size: number; trades: number;
    summary: { all: FxTrialSide; long: FxTrialSide | null; short: FxTrialSide | null };
    open_position: FxTrialResult["open_position"]; unknown_entries: number; unknown_exits: number;
    held: { first_day: string; last_day: string; minutes: number } | null;
  }[];
  notes: string[];
};

/**
 * An `fx_trial_pairs` result (qql.md 2.11a): one rule tried on several pairs. The pairs together (only what adds up across them),
 * each pair's numbers, and the trades by the month they closed in; each pair's trades are in its own fx_trial. No verdict.
 */
/** `refine`: with 自動で細かく, its terms (the omitted filled) and each stage begun after the grid, with the points it tried around. */
/** `pair` for one pair; `assets` instead for several pairs together (the rows count in returns). `roll`・`chance` when asked. */
type FxTrialVaryResult = VaryChecksAnswer & { pair?: string; assets?: string[]; frame: string; pip_size?: number; total_runs: number; runs: Table; notes: string[];
  refine?: { by: string; stages: number; around: number; min_trades: number; done: { stage: number; around: number[][]; runs: number }[] } };

/**
 * An `fx_trial_vary` result (qql.md 2.11c): the same rules run with the names varied, one row per run. The runs on a terrain
 * (two names on the floor, a number as the height), how many were run, and the runs as a table. No verdict.
 */
function FxTrialVary({ saved }: { saved: SavedResult }) {
  useLang();
  const r = saved.result as FxTrialVaryResult;
  const data = varyRuns(r.runs);
  const query = saved.query as { vary?: { name: string; values?: number[]; from?: number; to?: number; whole?: boolean; step?: number; scale?: string }[]; sample?: { runs: number; seed: number } } | undefined;
  const vary = query?.vary ?? [];
  const sample = query?.sample;
  const later = (r.refine?.done ?? []).filter(s => s.stage > 0);
  const head = r.assets
    ? t("qql.fx.vary.headAssets", { pairs: r.assets.map(a => (pairOfAsset(a) ?? a).replace("_", "/")).join(t("qql.nameSep")), n: r.assets.length, frame: frameName(r.frame) })
    : t("qql.fx.vary.head", { pair: (r.pair ?? "").replace("_", "/"), frame: frameName(r.frame) });
  const grid = vary.reduce((n, v) => n * (v.values?.length ?? 1), 1);
  const rangeText = (v: (typeof vary)[number]) => t("qql.fx.vary.range", {
    name: v.name, from: v.from ?? "", to: v.to ?? "",
    kind: v.whole ? t("qql.fx.vary.whole") : v.step ? t("qql.fx.vary.step", { step: v.step }) : "", scale: v.scale === "log" ? t("qql.fx.vary.log") : "",
  });
  const axes = vary.map(v => t("qql.fx.vary.axis", { name: v.name, n: v.values?.length ?? 0 })).join(t("qql.fx.vary.axisSep"));
  return <>
    <p>{head}{sample
      ? t("qql.fx.vary.sample", { ranges: vary.map(rangeText).join(t("qql.nameSep")), runs: num(r.total_runs), seed: sample.seed })
      : later.length > 0
      ? t("qql.fx.vary.refined", { axes, grid: num(grid), n: later.length, parts: later.map(s => num(s.runs)).join(t("qql.fx.vary.stageSep")), total: num(r.total_runs) })
      : t("qql.fx.vary.plain", { axes, total: num(r.total_runs) })}</p>
    {later.length > 0 && <details className="fx-vary-refined"><summary>{t("qql.fx.vary.refinedTitle", { n: later.length })}</summary>
      <p className="muted">{t("qql.fx.vary.refinedNote", { name: HEIGHT_NAMES[r.refine?.by ?? "sum_pips"] ?? r.refine?.by ?? "", min: r.refine?.min_trades ?? 20, total: num(r.total_runs) })}</p>
      <ol>{later.map(s => <li key={s.stage}>{t("qql.fx.vary.stage", { stage: s.stage, around: s.around.map(p => data.names.map((n, k) => `${n} ${p[k]}`).join(t("qql.nameSep"))).join(t("qql.fx.vary.pointSep")), runs: num(s.runs) })}</li>)}</ol>
    </details>}
    {sample && r.pair && saved.query && (r as SearchAnswer).narrow && data.runs.length > 0 && <FxVarySlice written={saved.query as Record<string, unknown>} answer={r as SearchAnswer} data={data} pair={r.pair}
      infos={Object.fromEntries(vary.map(v => [v.name, { from: v.from, to: v.to, whole: v.whole || Boolean(v.step), log: v.scale === "log" }]))} auto={false} />}
    {sample && (r as SearchAnswer).effects && data.runs.length > 0 && <FxVaryFindings answer={r as SearchAnswer} data={data}
      names={Object.fromEntries(vary.map(v => [v.name, { from: v.from, to: v.to, whole: v.whole || Boolean(v.step), log: v.scale === "log" }]))} />}
    {data.runs.length > 0 && data.names.length > 0 && (sample
      ? <FxVarySample data={data} total={r.total_runs} query={r.pair ? saved.query as Record<string, unknown> | undefined : undefined} pair={r.pair} scales={Object.fromEntries(vary.map(v => [v.name, v.scale]))} first={firstPlace(r as SearchAnswer)} minTrades={(r as SearchAnswer).narrow?.min_trades} held={(r as SearchAnswer).hold?.from} />
      : <FxVaryTerrain data={data} total={r.total_runs} query={r.pair ? saved.query as Record<string, unknown> | undefined : undefined} pair={r.pair} />)}
    <VaryChecks answer={r} pips={!r.assets} />
    <details className="fx-trial-table"><summary>{t("qql.fx.vary.table", { n: r.runs.rows.length })}</summary>
      <Rows table={r.runs} label={t("qql.fx.vary.byRun")} format={fxColumn} headers={FX_TRIAL_HEADERS} />
    </details>
    <details><summary>{t("qql.fx.vary.notes")}</summary><ul>{r.notes.map((n, i) => <li key={i}>{n}</li>)}</ul></details>
  </>;
}

function FxTrialPairs({ saved }: { saved: SavedResult }) {
  useLang();
  const r = saved.result as FxTrialPairsResult;
  const sides = (["all", "long", "short"] as const).flatMap(k => r.summary[k] ? [{ k, s: r.summary[k] as FxPairsSide }] : []);
  const rate = (v: number | null) => v === null ? "—" : `${(v * 100).toFixed(1)}%`;
  const factor = (v: number | null) => v === null ? "—" : v.toFixed(2);
  const meanBars = (v: number | null) => v === null ? "—" : t("qql.fx.nBars.other", { n: v.toFixed(1) });
  const open = r.pairs.filter(p => p.open_position);
  return <>
    <p>{t("qql.fx.pairs.lead", { n: r.pairs.length, frame: r.frame ? frameName(r.frame) : t("fx.frame.bars"), trades: r.summary.all.trades })}</p>
    <h2>{t("qql.fx.pairs.all")}</h2>
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.fx.pairs.all")}>
      <thead><tr><th>{t("qql.fx.col.side")}</th><th>{t("qql.fx.col.trades")}</th><th>{t("qql.fx.col.wins")}</th><th>{t("qql.fx.col.losses")}</th><th>{t("qql.fx.col.winRate")}</th><th>{t("qql.fx.col.sum")}</th><th>{t("qql.fx.col.mean")}</th><th>{t("qql.fx.col.profitFactor")}</th><th>{t("qql.fx.col.meanBars")}</th></tr></thead>
      <tbody>{sides.map(({ k, s }) => <tr key={k}>
        <td>{sideName(k)}</td><td>{s.trades}</td><td>{s.wins}</td><td>{s.losses}</td><td>{rate(s.win_rate)}</td>
        <td>{pipsPct(s.sum_pips, s.sum_return)}</td><td>{pipsPct(s.mean_pips, s.mean_return)}</td><td>{factor(s.profit_factor)}</td><td>{meanBars(s.mean_bars)}</td>
      </tr>)}</tbody>
    </table></div>
    <p className="muted">{t("qql.fx.pairs.sumNote")}</p>
    <h2>{t("qql.fx.pairs.each")}</h2>
    <div className="table-scroll"><table className="qql-table" aria-label={t("qql.fx.pairs.eachAria")}>
      <thead><tr><th>{t("qql.fx.col.pair")}</th><th>{t("qql.fx.col.trades")}</th><th>{t("qql.fx.col.winRate")}</th><th>{t("qql.fx.col.sum")}</th><th>{t("qql.fx.col.mean")}</th><th>{t("qql.fx.col.median")}</th><th>{t("qql.fx.col.profitFactor")}</th><th>{t("qql.fx.col.maxDrawdown")}</th><th>{t("qql.fx.col.meanBars")}</th><th>{t("qql.fx.heldRange")}</th></tr></thead>
      <tbody>{r.pairs.map(p => { const s = p.summary.all; return <tr key={p.pair}>
        <td>{p.pair.replace("_", "/")}</td><td>{p.trades}</td><td>{rate(s.win_rate)}</td><td>{pipsPct(s.sum_pips, s.sum_return)}</td><td>{pipsPct(s.mean_pips, s.mean_return)}</td>
        <td>{pipsPct(s.median_pips, s.median_return)}</td><td>{factor(s.profit_factor)}</td><td>{pipsPct(s.max_drawdown_pips, s.max_drawdown)}</td><td>{meanBars(s.mean_bars)}</td>
        <td>{p.held ? t("qql.fx.range", { from: p.held.first_day.slice(0, 10), to: p.held.last_day.slice(0, 10) }) : t("qql.fx.pairs.noBars")}</td>
      </tr>; })}</tbody>
    </table></div>
    {open.length > 0 && <p>{t("qql.fx.pairs.open", { list: open.map(p => t("qql.fx.pairs.openItem", { pair: p.pair.replace("_", "/"), side: sideName(p.open_position!.side), pnl: pipsPct(p.open_position!.unrealised_pips, p.open_position!.unrealised_return) })).join(t("qql.listSep")) })}</p>}
    <FxTrialReading />
    <h2>{t("qql.fx.pairs.monthly")}</h2>
    <FxMonthlyBars table={r.monthly} />
    <details className="fx-trial-table"><summary>{t("qql.fx.monthTable", { n: r.monthly.rows.length })}</summary>
      <Rows table={r.monthly} label={t("qql.fx.monthly")} format={fxColumn} headers={FX_TRIAL_HEADERS} />
    </details>
    <details><summary>{t("qql.fx.assumptions")}</summary><ul>{r.notes.map((n, i) => <li key={i}>{n}</li>)}</ul></details>
  </>;
}

/** What the numbers of an FX trial are, once, in words, as the stocks' results have theirs. Nothing is said of whether a number is good. */
function FxTrialReading() {
  useLang();
  return <details className="fx-trial-reading">
    <summary>{t("qql.fx.read.title")}</summary>
    <dl className="feature-definition">
      <dt>{t("qql.fx.read.pips")}<Term name={TERM.pips} /></dt><dd>{t("qql.fx.read.pipsText")}</dd>
      <dt>{t("qql.fx.read.trade")}</dt><dd>{t("qql.fx.read.tradeText")}</dd>
      <dt>{t("qql.fx.read.winLoss")}</dt><dd>{t("qql.fx.read.winLossText")}</dd>
      <dt>{t("qql.fx.read.profitFactor")}<Term name={TERM.profitFactor} /></dt><dd>{t("qql.fx.read.profitFactorText")}</dd>
      <dt>{t("qql.fx.read.maxDrawdown")}<Term name={TERM.maxDrawdown} /></dt><dd>{t("qql.fx.read.maxDrawdownText")}</dd>
      <dt>{t("qql.fx.read.meanBars")}</dt><dd>{t("qql.fx.read.meanBarsText")}</dd>
      <dt>{t("qql.fx.read.exits")}</dt><dd>{t("qql.fx.read.exitsText")}</dd>
      <dt>{t("qql.fx.read.notIn")}</dt><dd>{tn("qql.fx.read.notInText", { margin: <Term name={TERM.margin} />, swap: <Term name={TERM.swap} />, losscut: <Term name={TERM.lossCut} />, bidask: <Term name={TERM.bidAsk} /> })}</dd>
    </dl>
  </details>;
}

/** Per later run, the windows where it first filled differently from the first run: the days, the kind and the instruments. */
export function Comparisons({ result, labels }: { result: PortfolioResult; labels: string[] }) {
  useLang();
  const qty = (q: number | null) => q === null ? "—" : String(q);
  return <>{(result.compare ?? []).map((pair: PortfolioComparison, p) => {
    const parted = pair.first.map((f, w) => ({ f, w })).filter(x => x.f !== null);
    // A comparison without a run of its own (the result's runs and comparisons do not line up) is named by its place.
    const [la, lb] = [labels[0] ?? t("qql.run.n", { n: 1 }), labels[p + 1] ?? t("qql.run.n", { n: p + 2 })];
    return <div key={p}>
      <p>{t("qql.cmp.lead", { a: la, b: lb, windows: result.windows, parted: pair.parted, kinds: Object.keys(pair.kinds).length > 0 ? t("qql.cmp.kinds", { list: Object.entries(pair.kinds).map(([k, n]) => t("qql.cmp.kind", { kind: k, n })).join(t("qql.listSep")) }) : "" })}</p>
      {parted.length > 0 && <div className="table-scroll"><table className="qql-table" aria-label={t("qql.cmp.aria", { a: la, b: lb })}>
        <thead><tr><th>{t("qql.cmp.window")}</th><th>{t("qql.cmp.decision")}</th><th>{t("qql.cmp.fill")}</th><th>{t("qql.sum.kind")}</th><th>{t("qql.cmp.col", { label: la })}</th><th>{t("qql.cmp.col", { label: lb })}</th><th>{t("qql.cmp.instruments")}</th></tr></thead>
        <tbody>{parted.map(({ f, w }) => f && <tr key={w}>
          <td>{result.rows[w] ? t("trace.span.range", { from: result.rows[w].from, to: result.rows[w].to }) : w + 1}</td>
          <td>{f.decision_day ?? "—"}</td><td>{f.fill_day}</td><td>{f.kind}</td>
          <td>{t("qql.cmp.cell", { buys: f.a.buys, sells: f.a.sells, cash: f.a.cash === null ? "—" : yenText(Number(f.a.cash)) })}</td>
          <td>{t("qql.cmp.cell", { buys: f.b.buys, sells: f.b.sells, cash: f.b.cash === null ? "—" : yenText(Number(f.b.cash)) })}</td>
          <td><ul className="qql-differences">{f.differences.map(d => <li key={d.instrument_id}>
            {tn("qql.cmp.diff", { code: <code title={d.instrument_id}>{instrumentCode(d.instrument_id)}</code>, a: qty(d.a.quantity), ao: d.a.outcome ?? "—", b: qty(d.b.quantity), bo: d.b.outcome ?? "—" })}
          </li>)}</ul></td>
        </tr>)}</tbody>
      </table></div>}
    </div>;
  })}</>;
}

/** `/qql/<query id>` (the latest recorded run of a query) and `/qql/run/<run id>` (one run), drawn from the recorded query run again by the Service. */
export default function QqlResult({ path }: { path: string }) {
  useLang();
  // `/qql/run/<run id>`: one run; `/qql/<query id>`: the query's latest run.
  const byRun = path.startsWith("/qql/run/");
  const id = path.slice(byRun ? "/qql/run/".length : "/qql/".length);
  const [saved, setSaved] = useState<SavedResult>();
  const [error, setError] = useState<string>();
  useEffect(() => {
    let live = true;
    setSaved(undefined);
    setError(undefined);
    (byRun ? qqlApi.run(id) : qqlApi.result(id)).then(v => { if (live) setSaved(v); },
      e => { if (live) setError(e instanceof ApiError ? e.message : String(e)); });
    return () => { live = false; };
  }, [id, byRun]);
  // The result shown, for the AI beside the screen (design 2026-12-09-ai-page-aware): the query and the answer, cut to fit (screenView.ts).
  useScreenHandle(saved ? { kind: "qql_result", view: { query: saved.query, result: saved.result } } : undefined);
  if (error) return <section className="state"><h1>{t("qql.title")}</h1><p role="alert">{error}</p></section>;
  if (!saved) return <section className="state"><p role="status">{t("qql.running")}</p></section>;
  return <div className="qql-page">
    <h1>{t("qql.title")}</h1>
    <Summary saved={saved} />
    {saved.result && (saved.result as { kind?: string }).kind === "portfolio" ? <Portfolio saved={saved} />
      : isInstrumentsSearch(saved.result) ? <><InstrumentsSearch result={saved.result} query={saved.query} />
        <details><summary>{t("qql.whole")}</summary><HighlightedCode text={JSON.stringify(saved.result, null, 2)} language="json" /></details></>
      : saved.result && (saved.result as { kind?: string }).kind === "instruments" ? <HighlightedCode text={JSON.stringify(saved.result, null, 2)} language="json" />
      : saved.result && (saved.result as { kind?: string }).kind === "fx_bars" ? <FxBars saved={saved} />
      : saved.result && (saved.result as { kind?: string }).kind === "fx_search" ? <FxSearch saved={saved} />
      : saved.result && (saved.result as { kind?: string }).kind === "fx_trial" ? <FxTrial saved={saved} />
      : saved.result && (saved.result as { kind?: string }).kind === "fx_trial_pairs" ? <FxTrialPairs saved={saved} />
      : saved.result && (saved.result as { kind?: string }).kind === "fx_trial_vary" ? <FxTrialVary saved={saved} />
      : <SearchTable saved={saved} />}
  </div>;
}
