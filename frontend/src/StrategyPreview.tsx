import { accountTrial } from "./screenWords";
import { keyOf, t, useT, type MessageKey } from "./i18n";
import { localeOf, num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { usePublicDemo } from "./publicDemo";
import { historyScopeSwitches } from "./previewHistory";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { StockOptimize } from "./StockOptimize";
import { movable } from "./stockOptimizeQuery";
import {
  ApiError, PreviewStopped, PROVIDERS, strategyApi,
  type DayEvent, type DecisionCounts, type FillRow, type OrderCounts, type Parameter, type ParamValue, type PreviewContext, type Provider, type RunBasis, type Settings, type StrategyConditions,
  type StrategyDefinition, type StrategyResult, type StrategySource, type TradeTotals,
} from "./api";
import { Link } from "./nav";
import { TimeChart, type ChartMark } from "./StrategyChart";
import { InstrumentPanel, StrategyDetails } from "./StrategyDetails";
import { ParameterName, ParameterValues } from "./ParameterName";
import { RiskPeriods } from "./StrategyRisk";
import { settledCurve } from "./AssetCurves";
import { UnquotedPanel } from "./UnquotedPanel";
import { HoldingsTable, OrdersTable } from "./positionTables";
import { DataCheckNote } from "./DataCheck";
import type { MenuSection } from "./ChartMenu";
import { reasonPlain } from "./featureLabels";
import { budgetText, dayOf, instrumentCode, outcomeLabel, outcomeShortLabel, percent, providerLabel, providerShortLabel, qualificationLabel, strategyGuidance, yenText } from "./strategyLabels";
import { openFolds } from "./EditSections";
import { MaxPositionsField } from "./MaxPositionsField";
import { messageOf, ratePercent, runConditionsText, useRunConditions } from "./previewSupport";
import { conditionsForAi, unfinishedForAi } from "./previewForAi";
import { readPriceBand } from "./ScriptMarkets";
import { conditionSummary } from "./scriptSummary";
import { ruleTypeOf } from "./ruleTypes";
import { tradeCards } from "./tradeTotals";
import { KEEP_MAX, keepRun, useKeptRuns, type KeptRun } from "./compareStore";
import type { Period, PeriodControl } from "./period";
import type { TrialAsk } from "./screenBridge";
import { Term, TERM } from "./Term";
import { NamedUnits } from "./NamedUnits";
import { MarginAccountFields, marginFieldsOf, marginRefusal, marginSpec, marginText, type ResolvedSpec } from "./marginAccount";

/** How many past results the screen keeps for comparison. */
const KEPT_RUNS = 20;
const REPLAY_MS = 40;
/** The browser storage keys the history used before it was dropped (ユーザー指示 2026-11-15): cleared once, never read. */
const OLD_HISTORY_KEYS = ["qrp.strategy.history", "qrp.strategy.history.demo"];

/** What a result keeps after a reload: its summary, not the curve or the detail tables. */
type RunSummary = {
  preview_id: string;
  final_equity: number;
  /** The tax withheld (negative: refunded); absent in a summary kept from before the option. */
  taxes_paid?: number;
  final_cash: number;
  total_return: number;
  maximum_drawdown: number;
  maximum_drawdown_peak: string | null;
  maximum_drawdown_trough: string | null;
  fills: number;
  orders: OrderCounts;
  open_positions: number;
  /** The closed trades added up (absent in older history). */
  trades?: TradeTotals | null;
  settings: Settings;
  /** From the streamed fills: Σ|quantity|×price, Σ commission (without the tax), Σ slippage (absent in older history). */
  costs?: Costs;
  /** The Preview's decision counts (absent in older history). */
  decisions?: DecisionCounts;
};
type Costs = { traded: number; commission: number; slippage: number; /** A margin run's interest (absent when none was paid). */ interest?: number };
type Run = {
  /** The definition and conditions the result came from ({@link runKey}). */
  key: string;
  at: string;
  /** Which definition ran (a saved version's name, or the editor). */
  label: string;
  definition: StrategyDefinition;
  conditions: StrategyConditions;
  /** The period button the period came from (absent when typed, and in older history). */
  period?: PeriodPreset;
  summary: RunSummary;
  /** The full result; only while this page has not been reloaded. */
  result?: StrategyResult;
  /** The fills that came with it (the asset chart's staircase is made from them); only while this page has not been reloaded. */
  fills?: FillRow[];
};
type Progress = { days: DayEvent[]; total: number; fills: number };
type Failure = { message: string; code?: string; stopped?: PreviewStopped };

function failureOf(error: unknown): Failure {
  if (error instanceof PreviewStopped) return { message: strategyGuidance(error.code) ?? marginRefusal(error.code, error.message), code: error.code, stopped: error };
  if (error instanceof ApiError) return { message: strategyGuidance(error.code) ?? marginRefusal(error.code, error.message), code: error.code };
  return { message: error instanceof Error ? error.message : String(error) };
}

/** The same definition gives the same key whether it was entered or saved (the comments of the script count: they are part of what was run). */
const definitionKey = (d: StrategyDefinition) =>
  JSON.stringify([d.script.trim()]);
const runKey = (d: StrategyDefinition, c: StrategyConditions | undefined) => JSON.stringify([definitionKey(d), c ?? null]);

/**
 * The traded value and the costs of the fills: commission is each fill's `cost` less its
 * `tax` (a fill's cost holds the tax withheld too; the tax has its own tile); slippage
 * is the difference between the fill price and the open it was applied to (a BUY paid
 * open×(1+s), a SELL received open×(1−s), s = bps/10,000).
 */
function costsOf(fills: FillRow[], slippageBps: number): Costs {
  const s = slippageBps / 10_000;
  let traded = 0, commission = 0, slippage = 0, interest = 0;
  for (const f of fills) {
    const value = Math.abs(f.quantity) * f.price;
    traded += value;
    commission += f.cost - (f.tax ?? 0);
    slippage += f.quantity > 0 ? value * s / (1 + s) : value * s / (1 - s);
    interest += f.interest ?? 0;
  }
  return { traded, commission, slippage, ...(interest ? { interest } : {}) };
}

function summaryOf(result: StrategyResult, costs: Costs): RunSummary {
  const r = result.result;
  return {
    costs,
    preview_id: result.preview_id,
    final_equity: r.final_equity,
    taxes_paid: r.taxes_paid,
    final_cash: r.final_cash,
    total_return: r.total_return,
    maximum_drawdown: r.maximum_drawdown,
    maximum_drawdown_peak: r.maximum_drawdown_peak,
    maximum_drawdown_trough: r.maximum_drawdown_trough,
    fills: result.counts.fills,
    orders: result.counts.orders,
    open_positions: result.open_positions,
    trades: result.trades,
    settings: result.request.settings,
    decisions: result.decisions,
  };
}

const count = (n: number) => num(n);

/**
 * The decisions of a result in two short lines (strategy.md §1): rows by outcome, most
 * first, with the reasons of the NOT_QUALIFIED rows; then what became of the BUY and SELL
 * signals. Says why a run bought little or nothing without opening the decisions table.
 */
function DecisionLine({ decisions: d }: { decisions: DecisionCounts }) {
  const t = useT();
  const sep = t("trial.sep");
  const outcomes = Object.entries(d.outcomes).sort((a, b) => b[1] - a[1]);
  const reasons = Object.entries(d.not_qualified).sort((a, b) => b[1] - a[1]);
  // The three largest outcomes are always shown; the rest is folded so the line stays short.
  const shownOutcomes = outcomes.slice(0, 3), hiddenOutcomes = outcomes.slice(3);
  const outcomeSpan = (code: string, n: number, k: number) => <span key={code} title={t("label.reasonWithCode", { text: outcomeLabel(code), code })}>{k > 0 && sep}{outcomeShortLabel(code)} {count(n)}
    {code === "NOT_QUALIFIED" && reasons.length > 0 && t("trial.paren", { v: reasons.map(([r, m]) => `${qualificationLabel(r)} ${count(m)}`).join(sep) })}</span>;
  const b = d.buys;
  const buyParts = [
    t("trial.dec.filled", { n: count(b.filled) }),
    b.insufficient_cash_at_open && t("trial.dec.insufficientCash", { n: count(b.insufficient_cash_at_open) }),
    b.no_open_price && t("trial.dec.noOpen", { n: count(b.no_open_price) }),
    b.limit_day_unfilled && t("trial.dec.limitDay", { n: count(b.limit_day_unfilled) }),
    b.insufficient_volume && t("trial.dec.volume", { n: count(b.insufficient_volume) }),
    d.volume_capped && t("trial.dec.volumeCapped", { n: count(d.volume_capped) }),
    b.cancelled && t("trial.dec.cancelled", { n: count(b.cancelled) }),
    b.pending && t("trial.dec.pending", { n: count(b.pending) }),
  ].filter(Boolean);
  const s = d.sells;
  const sellParts = [t("trial.dec.filled", { n: count(s.filled) }), s.cancelled && t("trial.dec.cancelled", { n: count(s.cancelled) }), s.pending && t("trial.dec.pending", { n: count(s.pending) })].filter(Boolean);
  return <div className="strategy-decision-counts" role="group" aria-label={t("trial.dec.aria")}>
    <p>{t("trial.dec.head", { n: count(d.total) })}{outcomes.length === 0 ? t("trial.none") : shownOutcomes.map(([code, n], k) => outcomeSpan(code, n, k))}{hiddenOutcomes.length > 0 && t("trial.dec.more", { n: hiddenOutcomes.length })}</p>
    {hiddenOutcomes.length > 0 && <details className="strategy-description-fold"><summary>{t("trial.dec.all", { n: outcomes.length })}</summary>
      <p>{outcomes.map(([code, n], k) => outcomeSpan(code, n, k))}</p></details>}
    <p>{t("trial.dec.buys", { n: count(b.signals) })} → {buyParts.join(sep)}{t("trial.dec.gap")}<span title={t("trial.dec.sellsTitle")}>{t("trial.dec.sells", { n: count(s.signals) })}</span> → {sellParts.join(sep)}{d.limit_day_waits ? <span title={t("trial.dec.carryTitle")}>{t("trial.dec.carry", { n: count(d.limit_day_waits) })}</span> : null}</p>
  </div>;
}

/**
 * The results this page has run, newest first, in memory only (ユーザー指示 2026-11-15: the history is not kept in the
 * browser, and the conditions are not restored after a reload). Saving, which opens the saved version, keeps the last
 * result and its conditions while the page lives; a reload starts from the defaults.
 */
let remembered: Run[] | undefined;
/** The switch of the data the remembered results belong to (previewHistory.ts): the synthetic demo's are not mixed with the real ones. */
let rememberedAt = 0;
let cleared = false;

function loadRuns(): Run[] {
  if (!cleared) {
    cleared = true;
    try { for (const key of OLD_HISTORY_KEYS) window.localStorage.removeItem(key); } catch { /* storage blocked: nothing to clear */ }
  }
  if (rememberedAt !== historyScopeSwitches()) remembered = undefined;
  return remembered ?? [];
}

function storeRuns(runs: Run[]) {
  remembered = runs;
  rememberedAt = historyScopeSwitches();
}

/** The period a screen starts with: the latest result's of this page, none yet after a reload (the Preview then fills in 直近1年). */
export function initialPeriod(): Period {
  const last = loadRuns()[0]?.conditions;
  return { from: last?.from ?? "", to: last?.to ?? "" };
}

/** Test hook: forget the in-memory history (storage is cleared by the test). */
export function forgetRuns() { remembered = undefined; cleared = false; }

/**
 * What the per-instrument budget is, and what it is not (user 2026-11-21: fine as long as the two are clearly told apart): money, not a price band.
 * One closed line under the fields; the three facts are inside. The price the budget allows is an upper bound from the figure given (the
 * real one is lower by the next day's limit-up width and the commission), said as such.
 */
function PositionBudgetNote({ basis }: { basis: ReturnType<typeof useRunConditions> }) {
  const t = useT();
  const budget = basis.positionBudgetValue;
  // The budget stops a name when the cost of one unit (100 shares) is above it; the minimum lots belong to the other budget (the candidate filter).
  const bound = typeof budget === "number" ? Math.floor(budget / 100) : undefined;
  return <details className="strategy-field-note">
    <summary>{t("trial.pb.summary")}</summary>
    <ul className="muted">
      <li>{t("trial.pb.money")}</li>
      <li>{tn("trial.pb.filter", { max: <code>price_max(…)</code>, close: <code>{"s.close <= $hi"}</code> })}</li>
      <li>{bound === undefined ? t("trial.pb.boundNone") : t("trial.pb.bound", { n: num(bound) })}</li>
    </ul>
  </details>;
}

/** The conditions a result came from (strategy.md §1: the result shows them). */
function ResultConditions({ run, parameters }: { run: Run; parameters: Parameter[] }) {
  const t = useT();
  const c = run.conditions;
  const params = Object.entries(c.parameters);
  return <details className="strategy-result-conditions">
    <summary>{t("trial.cond.summary")}</summary>
    <dl className="feature-definition">
      <dt>{t("trial.cond.period")}</dt><dd><span className="nowrap">{t("trial.cond.range", { from: c.from, to: c.to })}</span></dd>
      <dt>{t("trial.cond.cash")}</dt><dd>{yenText(Number(c.initial_cash))}</dd>
      <dt>{t("trial.cond.commission")}<Term name={TERM.fee} /></dt><dd>{costLabel(c)}</dd>
      <dt>slippage<Term name={TERM.slippage} /></dt><dd>{c.slippage_bps} bps</dd>
      {readPriceBand(run.definition.script) !== null && <><dt>{t("trial.cond.band")}</dt><dd>{t("trial.cond.bandValue", { band: readPriceBand(run.definition.script)!.replace("..", t("trial.cond.bandSep")) })}</dd></>}
      <dt>parameter</dt><dd>{params.length ? <ParameterValues values={c.parameters} parameters={parameters} separator={t("trial.listSep")} /> : t("trial.none")}</dd>
      <dt>{t("trial.cond.target")}</dt><dd>{t("trial.cond.targetValue", { budget: budgetText(run.summary.settings.target_gross_budget_jpy), n: run.summary.settings.minimum_purchasable_lots })}</dd>
      {c.max_positions !== undefined && <><dt>{t("maxpos.label")}</dt><dd>{c.max_positions === null ? t("trial.none") : t("trial.cond.upToN", { n: c.max_positions })}</dd></>}
      {c.position_budget !== undefined && <><dt>{t("trial.cond.perInstrument")}</dt><dd>{t("trial.cond.upTo", { amount: yenText(c.position_budget) })}</dd></>}
      {run.result?.request.named_units && run.result.request.named_units.length > 0 && <><dt>{t("trial.cond.units")}</dt><dd>{run.result.request.named_units.map(u => `${u.code} ${t("pos.sharesN", { n: num(u.shares) })}`).join(t("trial.listSep"))}</dd></>}
      <dt>{t("margin.account")}</dt><dd>{marginText(c, (run.result?.request as { account_spec?: ResolvedSpec } | undefined)?.account_spec) ?? t("margin.cash")}</dd>
      <dt>{t("trial.cond.script")}</dt><dd><pre className="feature-source">{run.definition.script}</pre></dd>
    </dl>
  </details>;
}

/**
 * What the numbers of a result are, once, in words (点検 2026-11-13: a first-time user cannot tell 「注文 10・0・0・0」 or 「最大下落」). Each is the
 * definition the screen and strategy.md already use; nothing is said of whether a number is good.
 */
function ResultReading() {
  const t = useT();
  return <details className="strategy-result-reading">
    <summary>{t("trial.read.summary")}</summary>
    <dl className="feature-definition">
      <dt>{t("trial.read.equity.t")}</dt><dd>{t("trial.read.equity.d")}</dd>
      <dt>{t("trial.read.change.t")}</dt><dd>{t("trial.read.change.d")}</dd>
      <dt>{t("trial.read.drawdown.t")}<Term name={TERM.maxDrawdown} /></dt><dd>{t("trial.read.drawdown.d")}</dd>
      <dt>{t("trial.read.fills.t")}</dt><dd>{t("trial.read.fills.d")}</dd>
      <dt>{t("trial.read.trades.t")}</dt><dd>{t("trial.read.trades.d")}</dd>
      <dt>{t("trial.read.costs.t")}</dt><dd>{tn("trial.read.costs.d", { term: <Term name={TERM.slippage} /> })}</dd>
      <dt>{t("trial.read.decisions.t")}</dt><dd>{t("trial.read.decisions.d")}</dd>
    </dl>
  </details>;
}

function tradeMarks(dates: StrategyResult["trade_dates"]): ChartMark[] {
  return dates.map(d => ({
    day: d.date,
    kind: d.sells === 0 ? "buy" : d.buys === 0 ? "sell" : "both",
    label: t("trial.mark", { date: d.date, buys: d.buys, sells: d.sells }),
  }));
}

/** The result of one finished Preview: summary, equity, details. */
const providerOf = (c: StrategyConditions): Provider => c.provider ?? "RATE";
/** What the commission of a run was: the rate, or the broker's table. */
const costLabel = (c: StrategyConditions) => providerOf(c) === "RATE" ? t("trial.costRate", { v: ratePercent(c.commission_rate) }) : providerShortLabel(providerOf(c));

const ROLE_NAMES: Record<string, MessageKey> = { filter: keyOf("trial.role.filter"), entry: keyOf("trial.role.entry"), selection: keyOf("trial.role.selection"), exit: keyOf("trial.role.exit"), exit_held: keyOf("trial.role.exitHeld"), exit1: keyOf("trial.role.exit1"), exit_signal: keyOf("trial.role.exitSignal") };

function roleName(role: string): string {
  return ROLE_NAMES[role] ? t(ROLE_NAMES[role]) : role;
}

/** "Condition n・Signal n・Exit n", the roles that occur, in that order. */
function roleCounts(cells: { role: string }[]): string {
  return Object.keys(ROLE_NAMES)
    .map(role => [role, cells.filter(c => c.role === role).length] as const)
    .filter(([, n]) => n > 0)
    .map(([role, n]) => t("trial.roleCount", { name: roleName(role), n }))
    .join(t("trial.sep"));
}

/** What the 比べる screen keeps of a run: the summary and the asset curve (compareStore.ts). */
function keptOf(run: Run): KeptRun | undefined {
  const { summary: m, conditions: c, result } = run;
  if (!result) return undefined;
  return {
    id: m.preview_id, label: run.label, at: run.at, href: window.location.pathname,
    conditions: {
      from: c.from, to: c.to, initial_cash: Number(c.initial_cash), cost: costLabel(c), slippage_bps: c.slippage_bps,
      max_positions: c.max_positions, position_budget: c.position_budget,
      budget: t("trial.cond.buyTarget", { budget: budgetText(m.settings.target_gross_budget_jpy), n: m.settings.minimum_purchasable_lots }), parameters: c.parameters,
    },
    final_equity: m.final_equity, total_return: m.total_return, maximum_drawdown: m.maximum_drawdown, fills: m.fills, open_positions: m.open_positions,
    trades: m.trades, costs: m.costs ? m.costs.commission + m.costs.slippage : undefined, taxes_paid: m.taxes_paid,
    curve: result.result.equity_curve.map(p => ({ day: dayOf(p.as_of), equity: p.equity })),
  };
}

/** 比べる用に残す: keeps this run for the 比べる screen, with the way there once something is kept. */
function KeepForCompare({ run }: { run: Run }) {
  const t = useT();
  const kept = useKeptRuns();
  const keep = keptOf(run);
  const here = kept.some(k => k.id === run.summary.preview_id);
  if (!keep && !kept.length) return null;
  return <p className="strategy-keep" role="group" aria-label={t("trial.keep.aria")}>
    {keep && (here
      ? <span className="muted">{t("trial.keep.kept")}</span>
      : <button type="button" className="secondary" onClick={() => keepRun(keep)}>{t("trial.keep.keep")}</button>)}
    {kept.length > 0 && <Link href="/compare">{t("trial.keep.compare", { n: kept.length })}</Link>}
    <span className="muted">{t("trial.keep.max", { max: KEEP_MAX })}</span>
  </p>;
}

function Result({ run, stale, onExpired, expired, names, demo, parameters, lastDay }: {
  run: Run;
  /** The last day with bars: a trial to it shows the orders for the next open. */
  lastDay?: string;
  /** The Strategy's parameters now: their comments name the values in the conditions. */
  parameters: Parameter[];
  /** The data is the synthetic demo: the result says so beside its heading (the banner at the top of the page is far away). */
  demo?: boolean;
  stale: boolean;
  expired?: string;
  onExpired: (message: string) => void;
  names: Map<string, string>;
}) {
  const t = useT();
  const { summary, result } = run;
  const [replay, setReplay] = useState<number>();
  const [instrument, setInstrument] = useState<string>();
  // The detail tables are several screens long: closed until opened, and only then read from the temporary area.
  const [detailsOpen, setDetailsOpen] = useState(false);
  useEffect(() => { setReplay(undefined); setInstrument(undefined); }, [summary.preview_id]);
  const curveLength = result?.result.equity_curve.length ?? 0;
  useEffect(() => {
    if (replay === undefined) return;
    if (replay >= curveLength) { setReplay(undefined); return; }
    const timer = window.setTimeout(() => setReplay(n => n === undefined ? undefined : n + 1), REPLAY_MS);
    return () => window.clearTimeout(timer);
  }, [replay, curveLength]);
  const period = { from: run.conditions.from, to: run.conditions.to };
  const traded = summary.fills > 0;
  return <section className="strategy-result" aria-label={t("trial.result.aria")} id="strategy-result" tabIndex={-1}>
    <h3>{t("trial.result.aria")}</h3>
    <p className="strategy-result-headline" role="group" aria-label={t("trial.result.summaryAria")}>
      {tn("trial.result.headline", { from: run.conditions.from, to: run.conditions.to, cash: yenText(Number(run.conditions.initial_cash)), equity: <strong>{yenText(summary.final_equity)}</strong>,
        change: <strong>{percent(summary.total_return)}</strong>, drawdown: <strong>{percent(summary.maximum_drawdown)}</strong>, fills: summary.fills })}
    </p>
    <KeepForCompare run={run} />
    {demo && <p className="demo-notice demo-result-notice" role="note">{tn("trial.result.demo", { head: <strong>{t("trial.result.demoHead")}</strong> })}</p>}
    {stale && <p className="strategy-stale" role="note">{t("trial.result.stale")}</p>}
    <p className="muted">{t("trial.result.ran", { label: run.label, at: run.at })}</p>
    <RunRules script={run.definition.script} />
    <ResultConditions run={run} parameters={parameters} />
    {run.result?.request.named_units && <NamedUnits units={run.result.request.named_units} demo={demo} />}
    <ResultReading />
    <dl className="strategy-metrics">
      <div><dt>{t("trial.metric.equity")}</dt><dd>{yenText(summary.final_equity)}</dd></div>
      <div><dt>{t("trial.metric.cash")}</dt><dd>{yenText(summary.final_cash)}</dd>{summary.final_cash < 0 && <dd className="muted">{t("trial.metric.cashBorrowed")}</dd>}</div>
      {summary.taxes_paid !== undefined && summary.taxes_paid !== 0 && <div><dt>{t("trial.metric.tax")}</dt><dd>{yenText(Math.round(summary.taxes_paid))}</dd><dd className="muted">{t("trial.metric.taxNote")}</dd></div>}
      <div><dt>{t("trial.metric.change")}</dt><dd>{percent(summary.total_return)}</dd></div>
      <div><dt>{t("trial.read.drawdown.title")}</dt><dd>{percent(summary.maximum_drawdown)}</dd></div>
      <div><dt>{t("trial.read.fills.t")}</dt><dd>{t("trial.times", { n: summary.fills })}</dd></div>
      <div><dt>{t("trial.metric.held")}</dt><dd>{summary.open_positions}</dd></div>
      {summary.trades && tradeCards(summary.trades).map(c => <div key={c.label}><dt>{c.label}</dt><dd>{c.value}</dd>{c.note && <dd className="muted">{c.note}</dd>}</div>)}
      {summary.costs && <>
        <div><dt>{t("trial.read.costs.t")}</dt><dd>{yenText(Math.round(summary.costs.commission + summary.costs.slippage))}</dd><dd className="muted">{t("trial.metric.costShare", { pct: percent((summary.costs.commission + summary.costs.slippage) / Number(run.conditions.initial_cash)) })}</dd><dd className="muted">{t("trial.metric.costParts")}</dd></div>
        {summary.costs.interest ? <div><dt>{t("trial.metric.interest")}</dt><dd>{yenText(Math.round(summary.costs.interest))}</dd><dd className="muted">{t("trial.metric.interestNote")}</dd></div> : null}
      </>}
    </dl>
    {summary.decisions && <DecisionLine decisions={summary.decisions} />}
    {traded && result ? <RiskPeriods result={result.result} />
      : summary.maximum_drawdown_peak && summary.maximum_drawdown_trough && <p>{t("trial.metric.ddPeriod", { peak: dayOf(summary.maximum_drawdown_peak), trough: dayOf(summary.maximum_drawdown_trough), pct: percent(summary.maximum_drawdown) })}</p>}
    {result && result.unknown_cells.length > 0 && <div role="note">
      <p>{t("trial.unknown.head", { n: result.unknown_cells.length, roles: roleCounts(result.unknown_cells) })}</p>
      <ul>
        {result.unknown_cells.slice(0, 3).map(w => <li key={`${w.instrument_id} ${w.decision_time} ${w.role}`}>{tn("trial.unknown.row", { who: `${names.get(w.instrument_id) ?? ""}${instrumentCode(w.instrument_id)}`, date: dayOf(w.decision_time), role: roleName(w.role), reason: <span title={reasonPlain(w.reason).title}>{reasonPlain(w.reason).text}</span> })}</li>)}
        {result.unknown_cells.length > 3 && <li>{t("trial.more", { n: result.unknown_cells.length - 3 })}</li>}
      </ul>
    </div>}
    {result?.fractional_adjustments && result.fractional_adjustments.length > 0 && <div role="note">
      <p>{t("trial.frac.head", { n: result.fractional_adjustments.length })}</p>
      <ul>
        {result.fractional_adjustments.slice(0, 3).map(a => <li key={`${a.instrument_id} ${a.effective_time}`}>{t("trial.frac.row", { who: `${names.get(a.instrument_id) ?? ""}${instrumentCode(a.instrument_id)}`, date: dayOf(a.effective_time), fraction: a.fraction.toFixed(3), cash: yenText(a.cash_in_lieu), closed: a.quantity_after === 0 ? t("trial.frac.closed") : "" })}</li>)}
        {result.fractional_adjustments.length > 3 && <li>{t("trial.more", { n: result.fractional_adjustments.length - 3 })}</li>}
      </ul>
    </div>}
    {result && <UnquotedPanel held={result.unquoted_holdings} totals={result.unquoted_totals} names={names} />}
    {!expired && <NextDayPanel previewId={summary.preview_id} to={run.conditions.to} lastDay={lastDay} names={names} onExpired={onExpired} />}
    {!traded
      ? <p role="status" className="strategy-empty">{t("trial.result.noTrades")}</p>
      : result ? <Charts result={result} fills={run.fills} period={period} replay={replay} setReplay={setReplay} />
      : <p className="muted">{t("trial.result.reloaded")}</p>}
    {expired ? <p role="alert">{expired}</p> : <>
      <details className="strategy-details-fold" open={detailsOpen} onToggle={e => setDetailsOpen(e.currentTarget.open)}>
        <summary>{t("trial.result.details")}</summary>
        {detailsOpen && <StrategyDetails result={{ preview_id: summary.preview_id, definition: run.definition }} period={period} names={names} onSelectInstrument={setInstrument} onExpired={onExpired} />}
      </details>
      {instrument && <InstrumentPanel result={{ preview_id: summary.preview_id, definition: run.definition }} instrumentId={instrument} onExpired={onExpired} onClose={() => setInstrument(undefined)} />}
    </>}
  </section>;
}

/**
 * A trial that runs to the last day with bars ends where an operation started on its first day would stand now:
 * the orders of the last day's decision for the next open, and the holdings at that close (design 2026-11-24-paper-on-demand 段1).
 * Read from the trial's temporary area on demand; nothing is saved.
 */
export function NextDayPanel({ previewId, to, lastDay, names, onExpired }: { previewId: string; to: string; lastDay?: string; names: Map<string, string>; onExpired: (message: string) => void }) {
  const t = useT();
  const [shown, setShown] = useState<{ latest?: Awaited<ReturnType<typeof strategyApi.latest>>; error?: string }>();
  const atEnd = Boolean(lastDay) && to === lastDay;
  useEffect(() => {
    setShown(undefined);
    if (!atEnd) return;
    const controller = new AbortController();
    strategyApi.latest(previewId, controller.signal)
      .then(latest => { if (!controller.signal.aborted) setShown({ latest }); })
      .catch(e => {
        if (controller.signal.aborted) return;
        if (e instanceof ApiError && e.code === "PREVIEW_EXPIRED") onExpired(e.message);
        setShown({ error: messageOf(e) });
      });
    return () => controller.abort();
  }, [previewId, atEnd]);
  if (!lastDay) return null;
  if (!atEnd) return <p className="muted strategy-next-day-note">{t("trial.next.note", { day: lastDay })}</p>;
  return <section className="strategy-next-day" aria-labelledby="strategy-next-day-heading">
    <h4 id="strategy-next-day-heading">{t("trial.next.heading", { day: lastDay })}</h4>
    {!shown && <p role="status" className="muted">{t("trial.next.reading")}</p>}
    {shown?.error && <p role="alert">{t("trial.next.failed", { error: shown.error })}</p>}
    {shown?.latest && <>
      <OrdersTable orders={shown.latest.open_orders} names={names} />
      <details className="strategy-next-day-holdings">
        <summary>{t("trial.next.holdings", { day: lastDay, n: shown.latest.open_holdings.length })}</summary>
        <HoldingsTable holdings={shown.latest.open_holdings} names={names} />
      </details>
    </>}
  </section>;
}

/** Which of the asset chart's two lines is drawn faint (the user's choice, 2026-11-09). */
type Faint = "marked" | "settled";

/**
 * The asset chart (strategy.md §1) and its replay: the line with the open positions valued every day (含み込み), and the
 * staircase that holds each position at its cost until it is sold (含み除外): a sale is the day it steps. The space between is shaded.
 * The equity alone sets the axis.
 */
export function Charts({ result, fills, period, replay, setReplay }: {
  result: StrategyResult;
  fills?: FillRow[];
  period: { from: string; to: string };
  replay: number | undefined;
  setReplay: (n: number | undefined) => void;
}) {
  const t = useT();
  const MARKED = t("trial.chart.marked"), SETTLED = t("trial.chart.settled");
  const r = result.result;
  const [faint, setFaint] = useState<Faint>("settled");
  const curve = replay === undefined ? r.equity_curve : r.equity_curve.slice(0, replay);
  const until = curve.at(-1)?.as_of ?? "";
  const marks = tradeMarks(replay === undefined ? result.trade_dates : result.trade_dates.filter(t => t.date <= dayOf(until)));
  const drawdown = r.maximum_drawdown_peak && r.maximum_drawdown_trough ? [dayOf(r.maximum_drawdown_peak), dayOf(r.maximum_drawdown_trough)] : [];
  const settled = useMemo(() => settledCurve(r.equity_curve, fills ?? [], r.initial_cash, r.final_cash, result.open_positions), [r, result.open_positions, fills]);
  const lastDay = curve.length ? dayOf(curve[curve.length - 1].as_of) : "";
  const menu: MenuSection[] = settled ? [{ heading: t("trial.chart.fadeHeading"), items: [
    { label: t("trial.chart.fadeSettled"), checked: faint === "settled", kind: "radio", onSelect: () => setFaint("settled") },
    { label: t("trial.chart.fadeMarked"), checked: faint === "marked", kind: "radio", onSelect: () => setFaint("marked") },
  ] }] : [];
  return <>
    <TimeChart title={t("trial.chart.title")} from={period.from} to={period.to} marks={marks} guides={drawdown} menu={menu.length ? menu : undefined}
      between={settled ? { a: MARKED, b: SETTLED } : undefined}
      series={[
        { label: MARKED, className: "strategy-line-equity", dim: settled !== undefined && faint === "marked", points: curve.map(p => ({ day: dayOf(p.as_of), value: p.equity })) },
        ...(settled ? [{ label: SETTLED, className: "strategy-line-equity-settled", step: true, dim: faint === "settled",
          flags: settled.flags.filter(f => f.day <= lastDay), points: settled.points.slice(0, curve.length) }] : []),
      ]} />
    <div className="feature-actions">
      {replay === undefined
        ? <button type="button" className="secondary" onClick={() => setReplay(1)}>{t("trial.chart.replay")}</button>
        : <button type="button" className="secondary" onClick={() => setReplay(undefined)}>{t("trial.chart.stopReplay", { a: replay, b: r.equity_curve.length })}</button>}
    </div>
    {fills && fills.length > 0 && !settled && <details className="strategy-field-note"><summary>{t("trial.chart.noSettledTitle")}</summary><p className="muted">{t("trial.chart.noSettled")}</p></details>}
    <details className="strategy-chart-note"><summary>{t("trial.chart.readTitle")}</summary><p className="muted">{t("trial.chart.read", { settled: settled ? t("trial.chart.readSettled") : "" })}</p></details>
  </>;
}

function Allocation({ settings }: { settings: Settings | null | undefined }) {
  const t = useT();
  return <details className="strategy-allocation">
    <summary>{t("trial.alloc.summary")}</summary>
    <p>{t("trial.alloc.rank")}</p>
    <p>{t("trial.alloc.quantity")}</p>
    <p>{tn("trial.alloc.target", { cond: settings ? t("trial.alloc.cond", { budget: budgetText(settings.target_gross_budget_jpy), n: settings.minimum_purchasable_lots }) : t("trial.alloc.condUnset"), link: <Link href="/setup">{t("trial.alloc.link")}</Link> })}</p>
  </details>;
}

const parseNumber = (text: string) => text.trim() === "" ? undefined : Number(text);

/**
 * The quantity Preview of one definition (strategy.md §1): conditions with no defaults,
 * the stream's progress, the result with the conditions it came from, the detail tables
 * and instrument view, and the results of this screen session for comparison. A change
 * of conditions never removes the last result; it is marked as needing a new Preview.
 */
/** What the page around the Preview shows of the shown result: a headline and whether it is stale. */
export type ShownResult = { at: string; from: string; to: string; total_return: number; maximum_drawdown: number; fills: number; stale: boolean;
  /** The result's figures as the Service gave them (for the AI beside the screen, screenView.ts). */
  summary?: Record<string, unknown>; conditions?: Record<string, unknown> };

/** Opens 値を振る and moves the view and focus to it (the entry beside 試算する). */
export function jumpToOptimize() {
  const fold = document.getElementById("stock-optimize") as HTMLDetailsElement | null;
  if (!fold) return;
  fold.open = true;
  fold.querySelector("summary")?.focus({ preventScroll: true });
  fold.scrollIntoView?.({ block: "start" });
}

/** Moves the view and focus to the shown result (strategy.md §1: reaching the result on a phone). */
export function jumpToResult() {
  const result = document.getElementById("strategy-result");
  if (!result) return;
  openFolds(result);
  result.focus({ preventScroll: true });
  result.scrollIntoView?.({ block: "start" });
}

/**
 * The period buttons (strategy.md §1): the last 245 or 490 observation days up to the last
 * day with bars (QQL's one-year window, so a Preview and a QQL window of a year are the
 * same days), or every stored day.
 */
/**
 * The conditions a screen with no history starts from (ユーザー指示 2026-10-27): the
 * amount results are compared at, and the costs the operations run with. Providers
 * (the broker the account is with) are to choose the costs later.
 */
const DEFAULT_CONDITIONS = { initial_cash: "1000000", commission_rate: 0, slippage_bps: 10 };

type PeriodPreset = "1y" | "2y" | "all";
const PERIOD_PRESETS: { key: PeriodPreset; label: MessageKey; sessions: number | null }[] = [
  { key: "1y", label: keyOf("trial.period.1y"), sessions: 245 }, { key: "2y", label: keyOf("trial.period.2y"), sessions: 490 }, { key: "all", label: keyOf("trial.period.all"), sessions: null },
];

/**
 * The first of the last `n` observation days up to `last` (the first day with bars when
 * fewer are stored). Counted back from `last` itself, not from the end of `sessions`: the
 * context's sessions end on its `last` today (`qrp_feature::context`), and a calendar
 * running past the last day with bars would otherwise shift the period.
 */
function lastSessions(sessions: string[], first: string, last: string, n: number): string {
  let end = sessions.length;
  while (end > 0 && sessions[end - 1] > last) end--;
  const day = sessions[Math.max(0, end - n)];
  return day !== undefined && day > first ? day : first;
}

export function StrategyPreview({ source, label, definition, parameters, asking, blocked, context, settings, autoRun, runAsk, ask, onShown, onConditions, onBlocked, onGuide, onParameters, demo, period: { period, setPeriod }, other, formerLimit, onApply }: {
  source: StrategySource | undefined;
  /** Which definition this is, for the history (a saved version's name, or the editor). */
  label: string;
  definition: StrategyDefinition;
  parameters: Parameter[];
  /** `blocked` is only that the analysis of the script is awaited: the parameters are the previous answer's (dimmed), and what the notes below showed stays (nothing more can run). */
  asking?: boolean;
  /** Why a Preview cannot run now (in Japanese), if it cannot. */
  blocked?: string;
  context: PreviewContext | undefined;
  settings: RunBasis | null | undefined;
  /** Runs the Preview once the screen opens (a saved version's screen). */
  autoRun?: boolean;
  /** Runs the Preview each time this number goes up (the edit screen's 試算する at the bottom bar): once the conditions are complete, and not when the shown result is already of these conditions. */
  runAsk?: number;
  /** The AI's screen_trial: the period (and the slippage when written) are put in, then the Preview runs once. */
  ask?: TrialAsk;
  /** Told the shown result's headline whenever it changes (undefined when none is shown). */
  onShown?: (shown: ShownResult | undefined) => void;
  /** Told the trial's conditions as the fields hold them now, in the words the AI beside the screen reads (`undefined` while one is missing). */
  onConditions?: (conditions: Record<string, unknown> | undefined) => void;
  /** Told why the trial cannot run now (the line beside its button), or undefined when it can: the AI's run_trial answers it at once. */
  onBlocked?: (why: string | undefined) => void;
  /** Told, after 試算する at the bottom bar was pressed with fields unset, which ones ("未設定: 保有上限"); undefined once none is. The bar shows it beside the button. */
  onGuide?: (unset: string | undefined) => void;
  /** Told the parameter values of these conditions whenever they change (`undefined`: one cannot be read): 銘柄別の確認 evaluates with the same values. */
  onParameters?: (values: Record<string, ParamValue> | undefined) => void;
  /** The data is the synthetic demo (runtime.md §1.6). */
  demo?: boolean;
  /** The 試算's own period, held by the screen (`initialPeriod()` starts it). */
  period: PeriodControl;
  /** The period 銘柄別の確認 evaluates (the edit screen only): told when it differs, with a button to take it. */
  other?: Period;
  /** The holding limit the shown version carried before the limit became a run condition (it starts the field when no earlier run set one). */
  formerLimit?: number;
  /** 値を振る's 規則に戻す: a place's values by name (the page writes them into the script on the edit screen). */
  onApply?: (values: Record<string, number>) => void;
}) {
  const t = useT();
  // The conditions start from the latest result's (the history), and its parameter values
  // when that result is of this definition; with no history they start from DEFAULT_CONDITIONS
  // and the period as 直近1年 (ユーザー指示 2026-10-26, 2026-10-27). A period from a button
  // follows the stored days: the same days while the last day with bars is the same, the
  // button's days up to the new last day after the next daily fetch.
  const [initial] = useState(() => {
    const runs = loadRuns();
    const same = runs.find(r => r.key === runKey(definition, r.conditions));
    return { runs, last: runs[0]?.conditions, same };
  });
  const { from, to } = period;
  // The button the period came from, with the days it gave: a period changed afterwards (here or in
  // 銘柄別の確認) is no button's period any more, so the button is not shown as pressed.
  const [presetAt, setPresetAt] = useState<{ key: PeriodPreset; from: string; to: string } | undefined>(
    initial.runs[0]?.period && initial.last ? { key: initial.runs[0].period, from: initial.last.from, to: initial.last.to } : undefined);
  const preset = presetAt && presetAt.from === from && presetAt.to === to ? presetAt.key : undefined;
  const [cash, setCash] = useState(initial.last?.initial_cash ?? DEFAULT_CONDITIONS.initial_cash);
  const [provider, setProvider] = useState<Provider>(initial.last?.provider ?? "RATE");
  const [commission, setCommission] = useState(String(initial.last?.commission_rate ?? DEFAULT_CONDITIONS.commission_rate));
  const [slippage, setSlippage] = useState(String(initial.last?.slippage_bps ?? DEFAULT_CONDITIONS.slippage_bps));
  const [margin, setMargin] = useState(() => marginFieldsOf(initial.last?.account_spec));
  const account = marginSpec(margin);
  // The candidate conditions are always named in the request; the Settings' values only start the fields.
  const basis = useRunConditions(settings, { lots: initial.last?.minimum_purchasable_lots, budget: initial.last?.target_gross_budget_jpy, follows: initial.last?.budget_follows_cash, maxPositions: initial.last?.max_positions, positionBudget: initial.last?.position_budget }, formerLimit);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(Object.entries(initial.same?.conditions.parameters ?? {}).map(([n, v]) => [n, String(v)])));
  const [progress, setProgress] = useState<Progress>();
  const [failure, setFailure] = useState<Failure>();
  const [runs, setRunsState] = useState<Run[]>(initial.runs);
  const [shownId, setShownId] = useState<string | undefined>(initial.same?.summary.preview_id);
  const setRuns = (update: (runs: Run[]) => Run[]) => setRunsState(r => { const next = update(r); storeRuns(next); return next; });
  const names = useMemo(() => new Map((context?.instruments ?? []).filter(i => i.name).map(i => [i.instrument_id, i.name!])), [context]);
  const [expired, setExpired] = useState<Record<string, string>>({});
  const controller = useRef<AbortController>(undefined);
  useEffect(() => () => controller.current?.abort(), []);

  // A parameter's field starts at its declared value; a value the user typed stays.
  const parameterText = (p: Parameter) => values[p.name] ?? String(p.default);
  const parameterValues = useMemo(() => {
    const out: Record<string, ParamValue> = {};
    for (const p of parameters) {
      const text = parameterText(p).trim();
      if (p.kind === "Bool") {
        if (text !== "true" && text !== "false") return undefined;
        out[p.name] = text === "true";
        continue;
      }
      const n = Number(text);
      if (text === "" || !Number.isFinite(n) || (p.kind === "Int" && !Number.isInteger(n))) return undefined;
      out[p.name] = n;
    }
    return out;
  }, [parameters, values]);

  // Told when the values change, not at every render (`parameters` is a new empty list on each render until the analysis is in).
  // While they are the declared ones nothing is told (the screen then uses the declared values too), so a screen whose
  // parameters are untouched does not render again for it.
  const valuesSignature = JSON.stringify(parameterValues ?? null);
  const declaredSignature = JSON.stringify(Object.fromEntries(parameters.map(p => [p.name, p.default])));
  const told = useRef<string>(undefined);
  useLayoutEffect(() => {
    if (valuesSignature === (told.current ?? declaredSignature)) return;
    told.current = valuesSignature;
    onParameters?.(parameterValues);
  }, [valuesSignature]);

  const sessions = context?.sessions ?? [];
  // The calendar can start before the first day with prices; a Preview period must not.
  const firstDay = context?.first ?? sessions[0];
  const lastDay = context?.last ?? sessions.at(-1);
  // Nothing can run without daily bars; say so instead of a period error from the Service.
  const noData = context !== undefined && sessions.length === 0;
  const missing: string[] = [];
  if (!from || !to) missing.push(t("trial.missing.period"));
  if (cash.trim() === "") missing.push(t("trial.cond.cash"));
  if (provider === "RATE" && commission.trim() === "") missing.push(t("trial.commissionRate"));
  if (slippage.trim() === "") missing.push("slippage");
  missing.push(...basis.missing);
  if (!parameterValues) missing.push(t("trial.missing.parameters"));
  const periodError = from && to && from > to ? t("trial.periodError") : account.error;
  const conditions: StrategyConditions | undefined = missing.length === 0 && parameterValues && !periodError && !noData ? {
    from, to, initial_cash: cash.trim(), ...(provider !== "RATE" && { provider }),
    commission_rate: provider === "RATE" ? parseNumber(commission)! : 0, slippage_bps: parseNumber(slippage)!,
    minimum_purchasable_lots: basis.lotsValue!, target_gross_budget_jpy: basis.budgetValue!, budget_follows_cash: basis.follows, max_positions: basis.maxPositionsValue ?? null,
    ...(typeof basis.positionBudgetValue === "number" && { position_budget: basis.positionBudgetValue }),
    ...(account.spec && { account_spec: account.spec }), parameters: parameterValues,
  } : undefined;
  // 値を振る reads the period, the commission rate, the slippage and the numbers only (no cash, budget or holding limit: each
  // instrument buys every signal there).
  const optimizing = from && to && !periodError && !noData && parameterValues && commission.trim() !== "" && slippage.trim() !== ""
    && Number.isFinite(parseNumber(commission)) && Number.isFinite(parseNumber(slippage))
    ? { from, to, commission_rate: parseNumber(commission)!, slippage_bps: parseNumber(slippage)!, parameters: parameterValues } : undefined;
  const key = runKey(definition, conditions);
  // The parameter values are left out (the script and the result carry them): the screen's `trial` is kept short (screenBridge.ts).
  // Unset fields leave the others told, with what is unset.
  const unfinished = conditions ? undefined : unfinishedForAi({ from, to, initial_cash: cash.trim(), minimum_purchasable_lots: basis.lotsValue, target_gross_budget_jpy: basis.budgetValue,
    budget_follows_cash: basis.follows, max_positions: basis.maxPositionsValue, position_budget: basis.positionBudgetValue }, missing);
  const unfinishedKey = unfinished && JSON.stringify(unfinished);
  useEffect(() => { if (!onConditions) return; if (!conditions) { onConditions(unfinished); return; } const { parameters: _, ...rest } = conditionsForAi(conditions); onConditions(rest); }, [key, unfinishedKey]);
  // The data check keeps its last note while the script's analysis is awaited (a note that goes and comes back moves what is below it); a script that failed takes it away.
  const lastSource = useRef(source);
  if (!blocked) lastSource.current = source;
  const noteSource = !blocked ? source : asking ? lastSource.current : undefined;
  // The public demo runs only the made-up currency trials: a Japanese stock trial would be refused (403), so the button says so before it is pressed.
  const publicDemo = usePublicDemo();
  const whyNot = blocked ?? (!source ? t("trial.why.noSource") : noData ? t("trial.why.noData")
    : missing.length > 0 ? t("trial.unset", { list: missing.join(t("trial.listSep")) }) : periodError ?? undefined);
  useEffect(() => { onBlocked?.(whyNot); }, [whyNot]);
  const shown = runs.find(r => r.summary.preview_id === shownId);
  const running = progress !== undefined;
  const stale = shown !== undefined && shown.key !== key;
  useEffect(() => {
    onShown?.(shown && { at: shown.at, from: shown.conditions.from, to: shown.conditions.to, total_return: shown.summary.total_return, maximum_drawdown: shown.summary.maximum_drawdown, fills: shown.summary.fills, stale,
      summary: shown.summary as unknown as Record<string, unknown>, conditions: conditionsForAi(shown.conditions) });
  }, [shown?.summary.preview_id, stale]);
  // A Preview the user ran moves the view to its result once it is complete (既定, strategy.md §1).
  const [arrived, setArrived] = useState(0);
  useEffect(() => { if (arrived) jumpToResult(); }, [arrived]);

  /**
   * One Preview of `conds`, added to the history (in place of the run `replaces`, when given);
   * resolves with its run, or undefined when it failed or was stopped.
   */
  async function execute(conds: StrategyConditions, mine: AbortController, moved?: { preset?: PeriodPreset }): Promise<Run | undefined> {
    const buttonPeriod = moved ? moved.preset : conds.from === from && conds.to === to ? preset : undefined;
    const snapshot = { definition: structuredClone(definition), conditions: conds, period: buttonPeriod, key: runKey(definition, conds) };
    const fills: FillRow[] = [];
    setProgress({ days: [], total: 0, fills: 0 });
    try {
      const result = await strategyApi.preview({ ...source!, ...conds }, event => {
        if (mine.signal.aborted) return;
        fills.push(...event.fills);
        setProgress(p => ({ days: [...(p?.days ?? []), event], total: event.total_days, fills: (p?.fills ?? 0) + event.fills.length }));
      }, mine.signal);
      if (mine.signal.aborted) return undefined;
      const at = new Date().toLocaleString(localeOf(), { timeZone: "Asia/Tokyo" });
      const done: Run = { ...snapshot, at, label, summary: summaryOf(result, costsOf(fills, conds.slippage_bps)), result, fills };
      setRuns(r => [done, ...r].slice(0, KEPT_RUNS));
      setShownId(result.preview_id);
      return done;
    } catch (e) {
      if (mine.signal.aborted) return undefined;
      // The start is too early for the history the expressions read: move it to the first day
      // the Service accepts and run again, once, instead of leaving the day to be fixed by hand
      // from the error (ユーザー指示 2026-11-04).
      if (!moved && conds.from === from && failureOf(e).code === "DSL_INSUFFICIENT_HISTORY" && source && parameterValues) {
        const accepted = await strategyApi.earliest({ ...source, parameters: parameterValues }, mine.signal).then(r => r.from, () => null);
        if (mine.signal.aborted) return undefined;
        if (accepted && accepted > conds.from && accepted <= conds.to) {
          setEarliest(accepted);
          setPeriod(p => ({ ...p, from: accepted }));
          setShifted({ was: conds.from, now: accepted });
          return execute({ ...conds, from: accepted }, mine, { preset: conds.from === from && conds.to === to ? preset : undefined });
        }
      }
      setFailure(failureOf(e));
      return undefined;
    }
  }

  /** Runs `list` one after another (the Service runs one Preview at a time); stops at the first failure. */
  async function runAll(list: StrategyConditions[]) {
    if (!source || list.length === 0 || publicDemo) return;
    controller.current?.abort();
    const mine = new AbortController();
    controller.current = mine;
    setFailure(undefined);
    try {
      for (const conds of list) {
        if (!(await execute(conds, mine))) return;
      }
      setArrived(n => n + 1);
    } finally {
      if (controller.current === mine) { setProgress(undefined); controller.current = undefined; }
    }
  }

  const run = () => conditions && runAll([conditions]);

  // A period button: its days up to the last day with bars, starting no earlier than the
  // first start the Service's evaluation accepts for this definition (the stored days and
  // the history the expressions read before the start); the first day with bars when the
  // definition or the values cannot be checked. Without `check` (the period the screen
  // opens with) the start is not checked: the Preview says when it is too early.
  const [filling, setFilling] = useState(false);
  const [earliest, setEarliest] = useState<string>();
  /** The start the Preview moved by itself, and where it was. */
  const [shifted, setShifted] = useState<{ was: string; now: string }>();
  const choice = useRef(0);
  /** Resolves true when this choice is still the latest (no later button or typed day). */
  async function choosePeriod(key: PeriodPreset, check = true): Promise<boolean> {
    const mine = ++choice.current;
    const n = PERIOD_PRESETS.find(p => p.key === key)!.sessions;
    let start = n === null ? firstDay! : lastSessions(sessions, firstDay!, lastDay!, n);
    setPresetAt({ key, from: start, to: lastDay! });
    setPeriod({ from: start, to: lastDay! });
    setEarliest(undefined);
    setShifted(undefined);
    if (!check || !source || !parameterValues) return true;
    setFilling(true);
    let accepted = firstDay!;
    try {
      accepted = (await strategyApi.earliest({ ...source, parameters: parameterValues })).from ?? firstDay!;
    } catch {
      // Not checkable (a diagnostic, a binding): the Preview itself says why.
    } finally {
      if (choice.current === mine) setFilling(false);
    }
    if (choice.current !== mine) return false;
    if (accepted > start) start = accepted;
    setEarliest(accepted);
    setPresetAt({ key, from: start, to: lastDay! });
    setPeriod({ from: start, to: lastDay! });
    return true;
  }
  // Set in the same render as the period the screen opens with, so a run waiting for it
  // never takes the history's period from before the stored days were known.
  const [periodReady, setPeriodReady] = useState(false);
  useEffect(() => {
    if (!lastDay || !firstDay || choice.current !== 0) return;
    choice.current++;
    if (!initial.last) void choosePeriod("1y", false);
    else if (presetAt && initial.last.to !== lastDay) void choosePeriod(presetAt.key, false);
    setPeriodReady(true);
  }, [lastDay, firstDay]);
  const typePeriod = (change: Partial<Period>) => { choice.current++; setFilling(false); setShifted(undefined); setPending(false); setPeriod(p => ({ ...p, ...change })); };

  // The Preview runs by itself when the screen opens (with `autoRun`) and when a period
  // button is pressed (ユーザー決定 2026-10-27), as soon as the conditions are complete and
  // nothing blocks it; not when the shown result is already of these conditions. A typed
  // condition or a changed definition drops a run that is still waiting.
  const [pending, setPending] = useState(Boolean(autoRun));
  const typed = JSON.stringify([cash, provider, commission, slippage, margin, values, definitionKey(definition)]);
  const lastTyped = useRef(typed);
  // A run the AI asked for is not dropped by the slippage it put in itself.
  const askedRun = useRef(false);
  useEffect(() => {
    if (lastTyped.current !== typed && !askedRun.current) setPending(false);
    lastTyped.current = typed;
  }, [typed]);
  useEffect(() => {
    if (!pending || !periodReady || running || !source || !conditions || blocked) return;
    setPending(false);
    askedRun.current = false;
    if (shown?.key !== key) void runAll([conditions]);
  }, [pending, periodReady, running, source, key, blocked]);
  // The fields that are unset, in the order the screen shows them: [their short name, the field's `data-trial-field`].
  // The period counts only once the screen has filled it (until then a run that is waiting for it still waits).
  const unsetFields: Array<[string, string]> = [
    ...(periodReady && (!from || !to) ? [[t("trial.missing.period"), "period"] as [string, string]] : []),
    ...(cash.trim() === "" ? [[t("trial.cond.cash"), "cash"] as [string, string]] : []),
    ...(!parameterValues ? [[t("trial.missing.parameters"), "parameters"] as [string, string]] : []),
    ...(basis.maxPositionsValue === undefined ? [[t("trial.short.max"), "max"] as [string, string]] : []),
    ...(basis.positionBudgetValue === undefined ? [[t("trial.short.positionBudget"), "positionBudget"] as [string, string]] : []),
    ...(provider === "RATE" && commission.trim() === "" ? [[t("trial.commissionRate"), "commission"] as [string, string]] : []),
    ...(slippage.trim() === "" ? [[t("trial.short.slippage"), "slippage"] as [string, string]] : []),
    ...(basis.lotsValue === undefined ? [[t("trial.short.lots"), "lots"] as [string, string]] : []),
    ...(basis.budgetValue === undefined ? [[t("trial.short.budget"), "budget"] as [string, string]] : []),
  ];
  const unsetText = unsetFields.length > 0 ? t("trial.unset", { list: unsetFields.map(([name]) => name).join(t("trial.listSep")) }) : undefined;
  // 試算する at the bottom bar, pressed while a field is unset: nothing runs (and nothing waits to run later by itself). The first
  // unset field takes the focus (a folded part around it opens), and the bar says what is unset beside the button.
  const [guided, setGuided] = useState(false);
  useEffect(() => { if (!unsetText) setGuided(false); }, [unsetText]);
  useEffect(() => { onGuide?.(guided ? unsetText : undefined); }, [guided, unsetText]);
  const asked = useRef(runAsk ?? 0);
  useEffect(() => {
    if ((runAsk ?? 0) === asked.current) return;
    asked.current = runAsk ?? 0;
    if (!blocked && source && !running && unsetFields.length > 0) {
      setPending(false);
      setGuided(true);
      const field = unsetFields[0][1];
      // After the bar's own jump to this section (it scrolls the section to the top in the next frame).
      requestAnimationFrame(() => {
        const found = Array.from(document.querySelectorAll<HTMLElement>(`#strategy-preview [data-trial-field="${field}"]`));
        const target = found.find(el => el instanceof HTMLInputElement && el.value.trim() === "") ?? found[0];
        if (!target) return;
        openFolds(target);
        target.focus();
        target.scrollIntoView({ block: "center" });
      });
      return;
    }
    setGuided(false);
    setPending(true);
  }, [runAsk]);
  const lastAsk = useRef(ask?.n);
  useEffect(() => {
    if (!ask || ask.n === lastAsk.current) return;
    lastAsk.current = ask.n;
    choice.current++;
    setFilling(false);
    setShifted(undefined);
    setPeriod(p => ({ ...p, from: ask.from, to: ask.to }));
    if (ask.slippage_bps !== undefined) setSlippage(String(ask.slippage_bps));
    if (ask.initial_cash !== undefined) setCash(String(ask.initial_cash));
    if (ask.max_positions !== undefined) basis.setMaxPositions(ask.max_positions === null ? "" : String(ask.max_positions));
    askedRun.current = true;
    setPending(true);
  }, [ask]);
  const periodDays = from && to ? sessions.filter(day => day >= from && day <= to).length : 0;

  function stop() {
    controller.current?.abort();
    controller.current = undefined;
    setProgress(undefined);
    setFailure({ message: t("trial.stopped") });
  }

  // One line (cut with an ellipsis when narrow, the whole in the title): a summary that wrapped to a second line moved the screen.
  const costLine = t("trial.costLine", {
    cost: provider === "RATE" ? t("trial.costRateLine", { v: commission.trim() ? ratePercent(commission) : t("trial.unsetShort") }) : providerShortLabel(provider),
    slippage: slippage.trim() || t("trial.unsetShort"),
    rest: runConditionsText(basis.lots, basis.budget, basis.follows, basis.maxPositions, basis.maxAnswered, typeof basis.positionBudgetValue === "number" ? basis.positionBudget : ""),
  });

  const partial = progress?.days.filter(d => d.equity !== null).map(d => d.equity!) ?? [];
  const stopped = failure?.stopped?.failure;

  return <section className="feature-preview strategy-preview" aria-label={accountTrial()} id="strategy-preview" tabIndex={-1}>
    <h2>{accountTrial()}</h2>
    {/* What the heading means and where its outcome goes (初見の感想 2026-12-10: 「直前の結果」 above and this heading were not tied together). */}
    <p className="muted strategy-preview-lead">{t("trial.lead")}</p>
    <fieldset disabled={running} className="strategy-conditions">
      <legend className="muted">{t("trial.legend")}</legend>
      <div className="feature-preview-controls">
        <div className="strategy-period-presets" role="group" aria-label={t("trial.period.aria")}>
          <strong>{t("trial.period.title")}</strong>
          {PERIOD_PRESETS.map(p => <button key={p.key} type="button" className={`secondary${preset === p.key ? " active" : ""}`} aria-pressed={preset === p.key}
            disabled={!firstDay || (filling && preset === p.key)} onClick={() => void choosePeriod(p.key).then(latest => latest && setPending(true))}>{t(p.label)}</button>)}
          {from && to && <span className="muted">{t("trial.period.days", { n: num(periodDays), last: lastDay ?? "" })}</span>}
        </div>
        <label>{t("trial.start")}<input type="date" data-trial-field="period" aria-label={t("trial.startAria")} value={from} min={firstDay} max={lastDay} onChange={e => typePeriod({ from: e.target.value })} /></label>
        <label>{t("trial.end")}<input type="date" data-trial-field="period" aria-label={t("trial.endAria")} value={to} min={firstDay} max={lastDay} onChange={e => typePeriod({ to: e.target.value })} /></label>
        <label>{t("trial.cashLabel")}<input inputMode="numeric" data-trial-field="cash" aria-label={t("trial.cond.cash")} value={cash} placeholder={t("trial.unsetShort")} onChange={e => setCash(e.target.value)} /></label>
        {parameters.map(p => <label key={p.name} className={asking ? "strategy-structure-asking" : undefined} aria-busy={asking || undefined}><ParameterName p={p} />
          {p.kind === "Bool"
            ? <select aria-label={`$${p.name}`} value={parameterText(p)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }}><option value="true">{t("trial.yes")}</option><option value="false">{t("trial.no")}</option></select>
            : <input aria-label={`$${p.name}`} data-trial-field="parameters" inputMode="decimal" value={parameterText(p)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }} />}
        </label>)}
        <MaxPositionsField basis={basis} />
        <label>{t("trial.perInstrumentLabel")}<input aria-label={t("trial.cond.perInstrument")} data-trial-field="positionBudget" inputMode="numeric" value={basis.positionBudget} placeholder={t("trial.perInstrumentHint")} onChange={e => basis.setPositionBudget(e.target.value)} /></label>
      </div>
      <MarginAccountFields fields={margin} set={setMargin} />
      <PositionBudgetNote basis={basis} />
      <details className="strategy-costs">
        <summary title={costLine}>{costLine}</summary>
        <div className="feature-preview-controls">
          <label>{t("trial.cond.commission")}<Term name={TERM.fee} /><select aria-label={t("trial.feeAria")} value={provider} onChange={e => setProvider(e.target.value as Provider)}>
            {PROVIDERS.map(p => <option key={p.id} value={p.id}>{providerLabel(p.id)}</option>)}
          </select></label>
          {provider === "RATE" && <label>{t("trial.commissionRate")}<input inputMode="decimal" data-trial-field="commission" aria-label={t("trial.commissionRate")} value={commission} placeholder={t("trial.commissionHint")} onChange={e => setCommission(e.target.value)} /></label>}
          <label>{tn("trial.slippageLabel", { slip: <Term name={TERM.slippage} />, bps: <Term name={TERM.bps} /> })}<input inputMode="decimal" data-trial-field="slippage" aria-label={t("trial.slippageAria")} value={slippage} placeholder={t("trial.slippageHint")} onChange={e => setSlippage(e.target.value)} /></label>
          <label>{t("trial.lotsLabel")}<Term name={TERM.lot} /><input inputMode="numeric" data-trial-field="lots" aria-label={t("trial.lotsLabel")} value={basis.lots} placeholder={t("trial.lotsHint")} onChange={e => basis.setLots(e.target.value)} /></label>
          <label>{t("trial.budgetLabel")}<input inputMode="numeric" data-trial-field="budget" aria-label={t("trial.budgetAria")} value={basis.budget} placeholder={t("trial.budgetHint")} onChange={e => basis.setBudget(e.target.value)} /></label>
          <label className="check"><input type="checkbox" checked={basis.follows} onChange={e => basis.setFollows(e.target.checked)} />{t("trial.follows")}</label>
        </div>
        <p className="muted">{t("trial.costsNote")}</p>
      </details>
      <Allocation settings={settings} />
    </fieldset>
    <div className="feature-actions strategy-run">
      {/* The run button stays where it is (its text changes while running) and the interrupt button comes beside it: */}
      {/* a second press on the same place must not stop the run it just started (a double press cancelled it in 16ms, 2026-12-06). */}
      <button type="button" disabled={running || !source || !conditions || Boolean(blocked) || publicDemo} onClick={() => void run()}>{running ? t("trial.running") : t("trial.run")}</button>
      {running && <button type="button" className="secondary" onClick={stop}>{t("trial.interrupt")}</button>}
      {!running && shown && <button type="button" className="link" onClick={jumpToResult}>{t("trial.toResult")}</button>}
      {!running && movable(parameters).length > 0 && <button type="button" className="secondary" onClick={jumpToOptimize}>{t("trial.toSweep")}</button>}
      {!running && blocked && <span role="status" className="muted">{blocked}</span>}
      {!running && !blocked && publicDemo && <span role="note" className="muted demo-notice">{t("trial.publicDemo")}</span>}
      {!running && !blocked && noData && <span role="status" className="muted">{tn("trial.noData", { link: <Link href="/setup">{t("setup.title")}</Link> })}</span>}
      {!running && (!blocked || asking) && !noData && missing.length > 0 && <span role="status" className={guided ? "trial-unset-asked" : "muted"}>{t("trial.unset", { list: missing.join(t("trial.listSep")) })}</span>}
      {!running && (!blocked || asking) && !noData && missing.length === 0 && periodError && <span role="status" className="muted">{periodError}</span>}
      {settings === null && <span role="status" className="muted">{tn("trial.noSettings", { link: <Link href="/setup">{t("setup.title")}</Link> })}</span>}
    </div>
    {/* The notes that come and go (the moved start, the other period, the data read) are below the run button: they appear after a press or after the Service answers, so nothing above them moves. */}
    <fieldset disabled={running} className="strategy-conditions strategy-conditions-notes">
      <div className="feature-preview-controls">
        {other && from && to && (other.from !== from || other.to !== to) && <p className="muted strategy-period-note strategy-period-other" role="note">{t("trial.other.note", { from: other.from, to: other.to })}
          <button type="button" className="link" onClick={() => typePeriod({ from: other.from, to: other.to })}>{t("trial.other.take")}</button></p>}
        {shifted && from === shifted.now && <p className="muted strategy-period-note" role="status">{t("trial.shifted", { was: shifted.was, now: shifted.now })}</p>}
        {!(shifted && from === shifted.now) && earliest && earliest !== firstDay && from === earliest && <p className="muted strategy-period-note">{t("trial.earliest", { day: earliest })}</p>}
      </div>
      <DataCheckNote source={noteSource} parameters={parameterValues} from={from} to={to} hold={asking} />
    </fieldset>
    {!running && <StockOptimize source={blocked ? undefined : source} parameters={parameters} onApply={onApply}
      conditions={optimizing}
      why={blocked ?? (demo ? t("trial.sweepDemo") : provider !== "RATE" ? t("trial.sweepProvider") : undefined)} />}
    {running && <section aria-label={t("trial.progress.aria")} className="strategy-progress">
      <p role="status">{t("trial.progress.line", { a: progress.days.length, b: progress.total || "—", c: progress.fills })}</p>
      {partial.length > 0 && <TimeChart title={t("trial.progress.chart")} from={from} to={to}
        series={[{ label: t("trial.progress.series"), className: "strategy-line-equity", points: partial.map(p => ({ day: dayOf(p.as_of), value: p.equity })) }]} />}
    </section>}
    {failure && <div role="alert">
      <p>{failure.message}</p>
      {stopped && stopped.diagnostics.length > 0 && <ul>{stopped.diagnostics.map((d, i) => <li key={i}>{d.message} <small>{d.code}</small></li>)}</ul>}
      {failure.code === "SETTINGS_REQUIRED" && <p><Link href="/setup">{t("trial.openSetup")}</Link></p>}
      {failure.code && ["PRIMARY_POPULATION_PERIOD_EMPTY", "PRIMARY_POPULATION_DAY_MISSING", "DSL_INSUFFICIENT_HISTORY", "DSL_UNRESOLVED_CALENDAR"].includes(failure.code) && context?.first && context.last &&
        <p>{t("trial.fetched", { from: context.first, to: context.last })}</p>}
      {failure.code && <details><summary>{t("trial.errorDetails")}</summary>{failure.stopped?.failure.message ?? failure.code}</details>}
      {shown && <p className="muted">{t("trial.previousKept")}</p>}
    </div>}
    {shown && <Result run={shown} stale={stale} expired={expired[shown.summary.preview_id]} names={names} demo={demo} parameters={parameters} lastDay={lastDay}
      onExpired={message => setExpired(e => ({ ...e, [shown.summary.preview_id]: message }))} />}
  </section>;
}

/**
 * What the result traded on. A script that is one of the rule types (ruleTypes.ts) is named by it, with its buy and sell in words;
 * any other script is shown as written (the whole of entry(…) and exit(…), folded, never cut): a fact of the script, no reading of it.
 */
export function RunRules({ script }: { script: string }) {
  const t = useT();
  const type = ruleTypeOf(script);
  if (type) return <p className="muted strategy-result-rules">{t("trial.rules.type", { title: type.title, purpose: type.purpose, buy: type.buy, sell: type.sell })}</p>;
  const c = conditionSummary(script).full;
  if (!c.buy && !c.sell) return null;
  return <details className="strategy-field-note strategy-result-rules"><summary>{t("trial.rules.script")}</summary>
    {c.buy && <><p className="muted">{t("trial.rules.buy")}</p><pre className="strategy-rule-text">{c.buy}</pre></>}
    {c.sell && <><p className="muted">{t("trial.rules.sell")}</p><pre className="strategy-rule-text">{c.sell}</pre></>}
  </details>;
}
