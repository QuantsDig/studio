import { useFxHelp } from "./ScreenHelp";
import { ListDescription } from "./ListDescription";
import { useDataKinds } from "./unlocks";
import { accountTrial } from "./screenWords";
import { NotFoundPage } from "./NotFound";
import { useEffect, useMemo, useRef, useState } from "react";
import { HighlightedCode } from "./HighlightedCode";
import {
  ApiError, featureApi, isJpVariable, jst, operationApi, setupApi, strategyApi,
  type Help, type PreviewContext, type RunBasis, type StrategyAnalysis, type StrategyDefinition, type StrategyDiagnostic,
  type OperationRow, type ParamValue, type StrategyVersion,
} from "./api";
import { DslEditor, ExpandedCalls, FeatureHelp, functionAt } from "./DslEditor";
import StrategyFacts from "./StrategyFacts";
import { PartUses } from "./PartUses";
import { RuleTypePicker } from "./RuleTypePicker";
import { ruleTypeDescription, ruleTypeOf, type RuleType } from "./ruleTypes";
import { insertSnippet, snippetNote as noteOf, snippetOf, type SnippetId } from "./scriptSnippets";
import Modal from "./Modal";
import { SAMPLE_STRATEGY } from "./sampleStrategy";
import { isPublicDemo, usePublicDemo } from "./publicDemo";
import { DEFAULTS as DEMO_SETTINGS, MADE_UP_ASSET, exampleScript as demoScript } from "./demoScript";
import { guardLeaving, Link, navigate } from "./nav";
import { ScriptMarkets, ScriptPriceBand } from "./ScriptMarkets";
import { FxScriptStructure, ScriptStructure } from "./ScriptStructure";
import { CRYPTO_TEMPLATE, FX_TEMPLATE, FxBindings, FxTrialRunner, VARY_APPLY_KEY, isFxScript, type VaryApply } from "./FxStrategy";
import { applyChanges, numberText, type Change } from "./fxVaryRun";
import { applyParameters } from "./stockOptimizeQuery";
import type { FxHours } from "./fxHours";
import { useScreenHandle, type TrialAsk, type TrialConditions } from "./screenBridge";
import { PreviewPane, usePane } from "./PreviewPane";
import { EditSection, openFolds, SaveBar, SectionNav, sectionElementId, useActiveSection, useFolded, type SectionId } from "./EditSections";
import { commentsOf, InstrumentTrace, type TraceShape } from "./InstrumentTrace";
import { initialPeriod, jumpToResult, StrategyPreview, type ShownResult } from "./StrategyPreview";
import type { Period } from "./period";
import { percent, strategyGuidance } from "./strategyLabels";
import "./features.css";
import "./strategies.css";

const ANALYZE_MS = 150;
/** How long after a decision (see `useAnalysis`) the script's change counts as that decision's. */
const SETTLED_MS = 300;

/** A trial's result as the AI beside the screen reads it: the figures shown, and whether the conditions changed since. */
const resultView = (r: ShownResult) => ({ ran_at: r.at, from: r.from, to: r.to, stale: r.stale, figures: r.summary ?? { total_return: r.total_return, maximum_drawdown: r.maximum_drawdown, fills: r.fills }, conditions: r.conditions });
/** The widths where the saved definition starts folded (the phone layout of strategies.css). */
const NARROW_SCREEN = "(max-width: 640px)";
/** Whether the detail screen's 銘柄別の確認 was left open (per browser): the fold starts as it was left, except on a phone, where nothing is computed by opening the screen. */
const TRACE_OPEN_KEY = "qrp.strategyDetail.traceOpen";
function traceWasOpen(): boolean {
  if (window.matchMedia?.(NARROW_SCREEN).matches) return false;
  try { return window.localStorage.getItem(TRACE_OPEN_KEY) === "1"; } catch { return false; }
}
function rememberTrace(open: boolean) {
  try { window.localStorage.setItem(TRACE_OPEN_KEY, open ? "1" : "0"); } catch { /* storage blocked: the fold starts closed next time */ }
}
/** A new Strategy starts from its data: the rest (variables, `entry(…)`, `exit(…)`) is the user's. */
const NEW_SCRIPT = "import primary jquants.equity.daily as s\n\nentry()\nexit()\n";

function messageOf(error: unknown): string {
  if (error instanceof ApiError) return strategyGuidance(error.code) ?? error.message;
  return error instanceof Error ? error.message : String(error);
}

type Strategy = { strategy_id: string; versions: StrategyVersion[] };

/** How often the list is read again while the screen is in view (a Strategy saved by an AI app through MCP shows up without a reload). */
export const STRATEGIES_REFRESH_MS = 30_000;

/**
 * The saved Strategies. With `refresh` they are read again when the window comes back into view and every `STRATEGIES_REFRESH_MS` while it is in view (the
 * list and a Strategy's own screen); the answer replaces the list only when it differs. The edit screen reads once: what it was opened from does not move under a person typing.
 */
function useStrategies(refresh = false) {
  const [strategies, setStrategies] = useState<Strategy[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    let busy = false;
    let last = "";
    const load = () => {
      if (busy) return;
      busy = true;
      strategyApi.list()
        .then(v => { if (!active) return; const key = JSON.stringify(v.strategies); if (key !== last) { last = key; setStrategies(v.strategies); } })
        // A read made in the background that fails keeps the list in view; only the first read shows its error.
        .catch(e => { if (active && last === "") setError(messageOf(e)); })
        .finally(() => { busy = false; });
    };
    load();
    if (!refresh) return () => { active = false; };
    const again = () => { if (document.visibilityState === "visible") load(); };
    const timer = window.setInterval(again, STRATEGIES_REFRESH_MS);
    document.addEventListener("visibilitychange", again);
    window.addEventListener("focus", again);
    return () => { active = false; window.clearInterval(timer); document.removeEventListener("visibilitychange", again); window.removeEventListener("focus", again); };
  }, [refresh]);
  return { strategies, error };
}

/** The Preview context (sessions) and Settings, read once per screen. Not asked on the public demo: its table refuses it (403), and the demo's Strategy is the DIG/JPY one, which needs neither. */
function useContext() {
  const [state, setState] = useState<{ context: PreviewContext; settings: RunBasis | null; demo: boolean }>();
  const [error, setError] = useState("");
  useEffect(() => {
    if (isPublicDemo()) return;
    let active = true;
    featureApi.context().then(v => { if (active) setState(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return { context: state?.context, settings: state?.settings, demo: state?.demo ?? false, error };
}

function useHelp() {
  const [help, setHelp] = useState<Help>();
  const [error, setError] = useState("");
  // The help is read in the language of the screen, and again when it changes (the one in view stays until the other comes).
  const lang = useLang();
  useEffect(() => {
    let active = true;
    featureApi.help(lang).then(v => { if (active) setHelp(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [lang]);
  return { help, error };
}

/**
 * An answer to the analysis is waited for this long; then the request is made again on a new connection.
 * A phone can hold a request on a connection that has gone dead (Wi-Fi asleep, a closed keep-alive connection
 * reused) without ever failing it, so that the screen stayed at 「確認しています」 with nothing sent to the Service.
 */
export const ANALYZE_TIMEOUT = { ms: 8000 };
const ANALYZE_ATTEMPTS = 3;

/** The backend's analysis of `definition`, debounced; an answer for older text is dropped. A request that does not come back (or breaks) is made again, then the failure is shown with `retry`. */
function useAnalysis(definition: StrategyDefinition | undefined, delay = ANALYZE_MS, settled?: { current: number }) {
  const key = definition && JSON.stringify(definition);
  const [state, setState] = useState<{ key: string; analysis?: StrategyAnalysis; error?: string }>();
  const [again, setAgain] = useState(0);
  useEffect(() => {
    if (!definition || !key) return;
    const controller = new AbortController();
    let timer: number | undefined;
    const attempt = (n: number) => {
      const one = new AbortController();
      const cancel = () => one.abort();
      controller.signal.addEventListener("abort", cancel);
      const timeout = window.setTimeout(cancel, ANALYZE_TIMEOUT.ms);
      strategyApi.analyze(definition, one.signal)
        .then(analysis => { if (!controller.signal.aborted) setState({ key, analysis }); })
        .catch(e => {
          if (controller.signal.aborted) return;
          // No answer in time, or the connection broke: nothing the Service said, so ask again.
          const lost = (e instanceof DOMException && e.name === "AbortError") || (e instanceof ApiError && e.status === 0);
          if (lost && n + 1 < ANALYZE_ATTEMPTS) { timer = window.setTimeout(() => attempt(n + 1), 400 * (n + 1)); return; }
          setState({ key, error: e instanceof DOMException && e.name === "AbortError" ? t("strat.analyzeTimeout") : messageOf(e) });
        })
        .finally(() => { window.clearTimeout(timeout); controller.signal.removeEventListener("abort", cancel); });
    };
    setState(s => s?.key === key && s.error ? undefined : s);
    // An edit that is one decision (a completion taken, a box ticked, a snippet inserted) has nothing more coming: it is asked at once, not after the pause for typing.
    const quick = settled !== undefined && performance.now() - settled.current < SETTLED_MS;
    if (settled) settled.current = -Infinity;
    timer = window.setTimeout(() => attempt(0), quick ? 0 : delay);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [key, again]);
  return state?.key === key ? { ...state, retry: () => setAgain(n => n + 1) } : undefined;
}

/**
 * The description without its first line (the stored text is the name, then the description). A version saved by
 * a caller whose description began with the name again (the API, the MCP) has the name on the second line too:
 * that line is left out, so the name is not shown twice and an edit of that version does not save it twice.
 */
export function descriptionRest(v: Pick<StrategyVersion, "description">): string {
  const lines = v.description.split("\n");
  const rest = lines.slice(1);
  if (rest.length > 0 && rest[0].trim() === lines[0].trim()) rest.shift();
  return rest.join("\n").trim();
}

/** A description keeps its line breaks. */
function Description({ text }: { text: string }) {
  if (!text) return <>—</>;
  return <div className="strategy-description">{text}</div>;
}

function StrategyList() {
  useT();
  const { strategies, error } = useStrategies(true);
  const publicDemo = usePublicDemo();
  const rows = (strategies ?? []).map(s => s.versions[s.versions.length - 1]);
  // Every description's lines after the first, opened at once to compare the Strategies (remembered only while the page is open).
  const [allOpen, setAllOpen] = useState(false);
  const longer = rows.some(v => descriptionRest(v).trim().includes("\n"));
  return <div className="feature-page">
    <div className="section-heading">
      <h1>Strategy</h1>
      <button type="button" onClick={() => navigate("/strategies/new")}>{t("shell.title.newStrategy")}</button>
    </div>
    <section aria-label={t("shell.home.strategies")}>
      {error && <p role="alert">{error}</p>}
      {!strategies && !error && <p role="status">{t("shell.loading")}</p>}
      {strategies && rows.length === 0 && publicDemo && <p>{t("strat.list.demoEmpty")}</p>}
      {strategies && rows.length === 0 && !publicDemo && <p>{tn("strat.list.empty", { link: <Link href="/strategies/new/sample">{t("strat.list.emptyLink")}</Link> })}</p>}
      {longer && <p><button type="button" className="secondary" aria-pressed={allOpen} onClick={() => setAllOpen(o => !o)}>{allOpen ? t("strat.list.fold") : t("strat.list.unfold")}</button></p>}
      {rows.length > 0 && <div className="asset-scroll"><table className="strategy-list">
        <thead><tr><th>{t("strat.name")}</th><th>{t("strat.description")}</th><th>{t("strat.updated")}</th><th>{t("strat.actions")}</th></tr></thead>
        <tbody>{rows.map(v => <tr key={v.strategy_id}>
          <td className="list-name"><Link href={`/strategies/${encodeURIComponent(v.strategy_id)}`}>{v.name}</Link>{v.market === "fx" && <small className="strategy-market">{v.fx?.asset === null ? t("strat.fxAll") : "FX"}</small>}<small className="strategy-name">{v.strategy_id}</small></td>
          <td className="list-desc"><ListDescription text={descriptionRest(v)} open={allOpen} /></td>
          <td className="list-saved">{jst(v.saved_at)}</td>
          <td><button type="button" className="link" aria-label={t("strat.duplicateOf", { name: v.name })} onClick={() => navigate(`/strategies/${encodeURIComponent(v.strategy_id)}/copy`)}>{t("strat.duplicate")}</button></td>
        </tr>)}</tbody>
      </table></div>}
    </section>
  </div>;
}

import { definitionOf } from "./strategyDefinition";
import { keyOf, plural, t, useLang, useT, type MessageKey } from "./i18n";
import { tn } from "./i18n/nodes";
export { definitionOf };

function SavedDefinition({ saved }: { saved: StrategyVersion }) {
  return <dl className="feature-definition">
    <dt>{t("strat.script")}</dt><dd><HighlightedCode className="feature-source" text={saved.script} /></dd>
  </dl>;
}

/** The save dialog's list of what differs from the content the edit started from. */
function StrategyDiff({ before, after }: { before: StrategyVersion; after: { definition: StrategyDefinition; name: string; description: string } }) {
  useT();
  const script = lineDiff(before.script, after.definition.script);
  const rows = [
    script.length > 0 && <div key="script"><dt>{t("strat.script")}</dt><dd><pre className="feature-source strategy-diff">{script.map((d, i) => <span key={i} className={d.sign === "+" ? "added" : "removed"}>{d.sign === "+" ? "+ " : "− "}{d.line}{"\n"}</span>)}</pre></dd></div>,
    before.name !== after.name && <div key="name"><dt>{t("strat.name")}</dt><dd>{before.name} → {after.name}</dd></div>,
    descriptionRest(before).trim() !== after.description && <div key="description"><dt>{t("strat.description")}</dt><dd>{t("strat.diff.changed")}</dd></div>,
  ].filter(Boolean);
  return <section aria-label={t("strat.diff.aria")} className="strategy-diff-list">
    <h3>{t("strat.diff.aria")}</h3>
    {rows.length > 0 ? <dl className="feature-definition">{rows}</dl> : <p className="muted">{t("strat.diff.none")}</p>}
  </section>;
}

/** The Strategy as it stands (`version` omitted: the latest content) or, from the history, one earlier content. */
function StrategyDetail({ strategyId, version: asked }: { strategyId: string; version?: number }) {
  useT();
  const kinds = useDataKinds();
  const { strategies, error } = useStrategies(true);
  const { context, settings, demo, error: contextError } = useContext();
  const strategy = strategies?.find(s => s.strategy_id === strategyId);
  const latest = strategy?.versions[strategy.versions.length - 1];
  const saved = asked === undefined ? latest : strategy?.versions.find(v => v.version === asked);
  const version = saved?.version ?? 0;
  const definition = useMemo(() => saved && definitionOf(saved), [saved]);
  const analysis = useAnalysis(definition, 0);
  useFxHelp(saved?.market === "fx");
  const [shown, setShown] = useState<ShownResult>();
  const [period, setPeriod] = useState<Period>(initialPeriod);
  // 銘柄別の確認 (read only here): opened on demand, so the evaluation of every instrument starts only when it is looked at.
  const [traceOpen, setTraceOpen] = useState(traceWasOpen);
  const [checkPeriod, setCheckPeriod] = useState<Period>({ from: "", to: "" });
  /** The parameter values of the 試算's conditions, which 銘柄別の確認 evaluates with too (null: one cannot be read). */
  const [runValues, setRunValues] = useState<Record<string, ParamValue> | null>();
  const toldValues = (values: Record<string, ParamValue> | undefined) => setRunValues(values ?? null);
  const comments = useMemo(() => commentsOf(analysis?.analysis?.variables), [analysis?.analysis?.variables]);
  // On a phone the saved definition starts folded, so the last result is closer (既定, strategy.md §1).
  const [definitionOpen] = useState(() => !window.matchMedia?.(NARROW_SCREEN).matches);
  // On a phone the Preview does not run by itself when the screen opens (opening alone started the computing); it starts from the button.
  const [autoRun] = useState(() => !window.matchMedia?.(NARROW_SCREEN).matches);
  const [deleting, setDeleting] = useState(false);
  const deleteOpener = useRef<HTMLElement | null>(null);
  // The AI beside the screen reads the saved script and the trial's period, and can run the trial (design 2026-11-24-ai-side-column).
  const [aiAsk, setAiAsk] = useState<TrialAsk>();
  const [jpConditions, setJpConditions] = useState<Record<string, unknown>>();
  const [jpBlocked, setJpBlocked] = useState<string>();
  const fxSaved = saved && (saved.market === "fx" || analysis?.analysis?.market === "fx" || (saved.market === undefined && isFxScript(saved.script)));
  useScreenHandle(saved && !fxSaved ? {
    kind: "strategy", script: saved.script, trial: { market: "jp", ...jpConditions, from: period.from, to: period.to },
    view: { strategy: { id: strategyId, name: saved.name, version: saved.version }, result: shown && resultView(shown) },
    runTrial: c => setAiAsk({ ...c, n: Date.now() }), trialInView: true, trialCash: true, trialBlocked: jpBlocked, ready: true,
  } : undefined);
  if (error) return <p role="alert">{error}</p>;
  if (!strategies) return <p role="status">{t("shell.loading")}</p>;
  if (!strategy || !saved || !definition) return <section className="state"><h1>{t("strat.notFound.title")}</h1><p>{t("strat.notFound.strategy")}</p><Link href="/strategies">{t("strat.backList")}</Link></section>;
  const invalid = analysis?.analysis?.diagnostics ?? [];
  // The change history leaves out the contents an overwrite replaced (the one on screen stays).
  const history = strategy.versions.filter(v => !v.hidden || v === saved);
  if (fxSaved) {
    return <FxStrategyDetail strategyId={strategyId} saved={saved} latest={latest} history={history} analysis={analysis?.analysis} analysisError={analysis?.error} retry={analysis?.retry} />;
  }
  return <div className="feature-page">
    <p><Link href="/strategies">{t("strat.backListArrow")}</Link></p>
    <div className="section-heading">
      <h1>{saved.name}</h1>
      <div className="feature-actions">
        <button type="button" onClick={() => navigate(saved === latest ? `/strategies/${encodeURIComponent(strategyId)}/edit` : `/strategies/${encodeURIComponent(strategyId)}/${version}/edit`)}>{t("strat.edit")}</button>
        {/* 運用 is a Japanese-stock screen: without Japanese daily bars it is not in the menu, and not offered here. The practice
            is taken out for now: no "practice" button here (2026-12-24, the user said to hide the practice). */}
        {kinds.jp && <button type="button" className="secondary" disabled={invalid.length > 0 || demo} title={demo ? t("strat.demoNoOperation") : undefined} onClick={() => navigate(`/operations/new/${encodeURIComponent(strategyId)}/${version}`)}>{t("strat.startOperation")}</button>}
        <button type="button" className="secondary" onClick={() => navigate(saved === latest ? `/strategies/${encodeURIComponent(strategyId)}/copy` : `/strategies/${encodeURIComponent(strategyId)}/${version}/copy`)}>{t("strat.duplicateNew")}</button>
        <button type="button" className="secondary" onClick={e => { deleteOpener.current = e.currentTarget; setDeleting(true); }}>{t("strat.delete")}</button>
      </div>
    </div>
    {!kinds.jp && <p className="muted strategy-actions-note" role="note">{tn("strat.note.noJp", { link: <Link href="/setup">{t("shell.nav.setup")}</Link> })}</p>}
    {kinds.jp && (demo || invalid.length > 0) && <p className="muted strategy-actions-note" role="note">
      {demo ? <>{tn("strat.note.demo", { link: <Link href="/setup">{t("shell.nav.setup")}</Link> })}</>
        : t("strat.note.diag")}</p>}
    {descriptionRest(saved) && <div className="strategy-detail-description"><Description text={descriptionRest(saved)} /></div>}
    {/* Always present, one line high: the line appearing when a result arrives moved everything under it. */}
    <p className="strategy-last-run" role="group" aria-label={t("strat.last.aria")}>
      {shown
        ? <span className="strategy-last-run-text">{shown.stale ? t("strat.last.stale") : t("strat.last.aria")}{demo && t("strat.last.synthetic")}{tn("strat.last.body", { at: shown.at, change: <strong>{percent(shown.total_return)}</strong>, drawdown: <strong>{percent(shown.maximum_drawdown)}</strong>, fills: shown.fills })}</span>
        : <span className="strategy-last-run-text muted">{t("strat.last.none", { trial: accountTrial() })}</span>}
      {shown && <button type="button" className="link" onClick={jumpToResult}>{t("strat.last.go")}</button>}
    </p>
    {(saved !== latest && latest || analysis?.error || invalid.length > 0) && <div className="strategy-detail-notices">
      {saved !== latest && latest && <p role="status" className="muted">{tn("strat.old", { at: jst(saved.saved_at), link: <Link href={`/strategies/${encodeURIComponent(strategyId)}`}>{t("strat.old.open")}</Link> })}</p>}
      {analysis?.error && <p role="alert">{analysis.error} <button type="button" className="link" onClick={analysis.retry}>{t("strat.analysis.retry")}</button></p>}
      {invalid.length > 0 && <p role="alert">{t("strat.invalid", { code: invalid[0].code, message: invalid[0].message })}</p>}
    </div>}
    {contextError && <p role="alert">{contextError}</p>}
    {deleting && <DeleteStrategy strategyId={strategyId} name={latest?.name ?? saved.name} close={() => setDeleting(false)} opener={deleteOpener.current} />}
    {!autoRun && !shown && <p className="muted" role="note">{t("strat.noAutoRun")}</p>}
    <StrategyPreview
      source={{ strategy_id: strategyId, version }}
      label={t("strat.savedLabel", { name: saved.name, at: jst(saved.saved_at) })}
      definition={definition}
      parameters={analysis?.analysis?.parameters ?? []}
      blocked={analysis?.error ? t("strat.blocked.unchecked") : !analysis?.analysis ? t("strat.blocked.checking") : invalid.length ? t("strat.blocked.trial") : undefined}
      context={context}
      settings={settings}
      autoRun={autoRun}
      ask={aiAsk}
      onShown={setShown}
      onConditions={setJpConditions} onBlocked={setJpBlocked}
      onParameters={toldValues}
      demo={demo}
      period={{ period, setPeriod }}
      formerLimit={saved.former_max_positions}
      onApply={parameters => {
        // The values go into the script on the edit page (nothing is saved until 保存 there), as for FX.
        try { sessionStorage.setItem(VARY_APPLY_KEY + strategyId, JSON.stringify({ from: saved.version, numbers: [], parameters } satisfies VaryApply)); } catch { /* without storage the edit opens as saved */ }
        navigate(saved === latest ? `/strategies/${encodeURIComponent(strategyId)}/edit` : `/strategies/${encodeURIComponent(strategyId)}/${version}/edit`);
      }}
    />
    <section aria-label={t("strat.byInstrument")}>
      <details className="strategy-trace-fold" open={traceOpen} onToggle={e => { setTraceOpen(e.currentTarget.open); rememberTrace(e.currentTarget.open); }}>
        <summary>{t("strat.byInstrument")}</summary>
        {traceOpen && analysis?.analysis && <details className="strategy-structure-fold"><summary>{t("strat.structure")}</summary>
          <ScriptStructure title={t("strat.structureTitle")} variables={(analysis.analysis.variables ?? []).filter(isJpVariable)} args={analysis.analysis.arguments ?? []} parameters={analysis.analysis.parameters} /></details>}
        {traceOpen && <InstrumentTrace definition={definition} shape={shapeOf(analysis?.analysis)} charts={analysis?.analysis?.charts?.length} chartStatements={analysis?.analysis?.charts} parameters={analysis?.analysis?.parameters ?? []} runValues={runValues}
          blocked={analysis?.error ? t("strat.blocked.unchecked") : !analysis?.analysis ? t("strat.blocked.checking") : invalid.length ? t("strat.blocked.check") : undefined}
          context={context} comments={comments} period={{ period: checkPeriod, setPeriod: setCheckPeriod }} other={period.from && period.to ? period : undefined} />}
      </details>
    </section>
    <section aria-label={t("strat.saved.aria")}>
      <details className="strategy-saved-definition" open={definitionOpen}>
        <summary>{t("strat.saved.summary")}</summary>
        {analysis?.analysis && <StrategyFacts script={definition.script} analysis={analysis.analysis} />}
        {analysis?.analysis && (analysis.analysis.market === "fx"
          ? analysis.analysis.fx && <FxScriptStructure fx={analysis.analysis.fx} variables={analysis.analysis.variables ?? []} />
          : <ScriptStructure variables={(analysis.analysis.variables ?? []).filter(isJpVariable)} args={analysis.analysis.arguments ?? []} parameters={analysis.analysis.parameters} />)}
        <SavedDefinition saved={saved} />
      </details>
      {history.length > 1 && <details className="strategy-history-list">
        <summary>{t("strat.history", { n: history.length })}</summary>
        <ul>{[...history].reverse().map(v => <li key={v.version}>{v === saved ? <strong>{jst(v.saved_at)}{t("strat.history.shown")}</strong> : <Link href={v === latest ? `/strategies/${encodeURIComponent(strategyId)}` : `/strategies/${encodeURIComponent(strategyId)}/${v.version}`}>{jst(v.saved_at)}</Link>}{v === latest && <small>{t("strat.history.current")}</small>}{v.hidden && <small>{t("strat.history.hidden")}</small>}</li>)}</ul>
      </details>}
    </section>
  </div>;
}

/**
 * An FX Strategy (a script that starts with `market(fx, …)`, strategy.md 2.2b): its trial is QQL fx_trial, so the page has the trial
 * of the version with its days' bars and trades, the definition and the history; the Japanese stocks' Preview, operations,
 * practice and 銘柄別の確認 are not offered (their doors refuse an FX Strategy).
 */
function FxStrategyDetail({ strategyId, saved, latest, history, analysis, analysisError, retry }: {
  strategyId: string; saved: StrategyVersion; latest?: StrategyVersion; history: StrategyVersion[];
  analysis?: StrategyAnalysis; analysisError?: string; retry?: () => void;
}) {
  useT();
  const [deleting, setDeleting] = useState(false);
  const deleteOpener = useRef<HTMLElement | null>(null);
  const invalid = analysis?.diagnostics ?? [];
  const [aiAsk, setAiAsk] = useState<TrialAsk>();
  const [conditions, setConditions] = useState<TrialConditions>();
  const [shown, setShown] = useState<Record<string, unknown>>();
  const [trialBlocked, setTrialBlocked] = useState<string>();
  useScreenHandle({ kind: "strategy", script: saved.script, trial: { market: "fx", ...conditions },
    view: { strategy: { id: strategyId, name: saved.name, version: saved.version }, diagnostics: invalid, result: shown },
    runTrial: c => setAiAsk({ ...c, n: Date.now() }), trialInView: true, trialBlocked, ready: true });
  const at = (v: StrategyVersion, tail = "") => v === latest ? `/strategies/${encodeURIComponent(strategyId)}${tail}` : `/strategies/${encodeURIComponent(strategyId)}/${v.version}${tail}`;
  return <div className="feature-page">
    <p><Link href="/strategies">{t("strat.backListArrow")}</Link></p>
    <div className="section-heading">
      <h1>{saved.name}<small className="strategy-market">{saved.fx?.asset === null ? t("strat.fxAll") : "FX"}</small></h1>
      <div className="feature-actions">
        <button type="button" onClick={() => navigate(at(saved, "/edit"))}>{t("strat.edit")}</button>
        <button type="button" className="secondary" onClick={() => navigate(at(saved, "/copy"))}>{t("strat.duplicateNew")}</button>
        <button type="button" className="secondary" onClick={e => { deleteOpener.current = e.currentTarget; setDeleting(true); }}>{t("strat.delete")}</button>
      </div>
    </div>
    {descriptionRest(saved) && <div className="strategy-detail-description"><Description text={descriptionRest(saved)} /></div>}
    {saved !== latest && latest && <p role="status" className="muted">{tn("strat.old", { at: jst(saved.saved_at), link: <Link href={`/strategies/${encodeURIComponent(strategyId)}`}>{t("strat.old.open")}</Link> })}</p>}
    {analysisError && <p role="alert">{analysisError} {retry && <button type="button" className="link" onClick={retry}>{t("strat.analysis.retry")}</button>}</p>}
    {invalid.length > 0 && <p role="alert">{t("strat.invalid", { code: invalid[0].code, message: invalid[0].message })}</p>}
    {deleting && <DeleteStrategy strategyId={strategyId} name={latest?.name ?? saved.name} close={() => setDeleting(false)} opener={deleteOpener.current} />}
    <FxBindings strategyId={strategyId} />
    <h2>{t("strat.trial")}</h2>
    <FxTrialRunner strategy={{ id: strategyId, version: saved.version }} pairless={saved.fx?.asset === null} varyRules={invalid.length ? undefined : analysis?.fx} ask={aiAsk} onConditions={setConditions} onShown={setShown} onBlocked={setTrialBlocked}
      described={{ parameters: analysis?.parameters, variables: analysis?.variables }}
      onApply={(numbers, hours) => {
        // The numbers go into the script on the edit page (nothing is saved until 保存 there); the times only into the trial's hours.
        if (numbers.length === 0) return;
        try { sessionStorage.setItem(VARY_APPLY_KEY + strategyId, JSON.stringify({ from: saved.version, numbers, hours } satisfies VaryApply)); } catch { /* without storage the edit opens as saved */ }
        navigate(at(saved, "/edit"));
      }}
      blocked={analysisError ? t("strat.blocked.unchecked") : !analysis ? t("strat.blocked.checking") : invalid.length ? t("strat.blocked.trial") : undefined} />
    <section aria-label={t("strat.saved.aria")}>
      <details className="strategy-saved-definition" open>
        <summary>{t("strat.saved.summary")}</summary>
        <SavedDefinition saved={saved} />
      </details>
      {history.length > 1 && <details className="strategy-history-list">
        <summary>{t("strat.history", { n: history.length })}</summary>
        <ul>{[...history].reverse().map(v => <li key={v.version}>{v === saved ? <strong>{jst(v.saved_at)}{t("strat.history.shown")}</strong> : <Link href={at(v)}>{jst(v.saved_at)}</Link>}{v === latest && <small>{t("strat.history.current")}</small>}{v.hidden && <small>{t("strat.history.hidden")}</small>}</li>)}</ul>
      </details>}
    </section>
  </div>;
}

/** The delete confirmation: the operations that use the Strategy are listed first. One on the daily batch blocks the delete (nothing cascades). */
function DeleteStrategy({ strategyId, name, close, opener }: { strategyId: string; name: string; close: () => void; opener: HTMLElement | null }) {
  useT();
  const [users, setUsers] = useState<OperationRow[]>();
  const [error, setError] = useState("");
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let active = true;
    operationApi.list().then(v => { if (active) setUsers(v.operations.filter(o => o.strategy_id === strategyId)); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [strategyId]);
  const active = users?.filter(o => o.batch_enabled) ?? [];
  async function remove() {
    setBusy(true);
    setError("");
    try {
      await strategyApi.remove(strategyId);
      close();
      navigate("/strategies");
    } catch (e) { setError(messageOf(e)); } finally { setBusy(false); }
  }
  return <Modal title={t("strat.del.title")} close={close} opener={opener}>
    <p>{t("strat.del.body", { name, id: strategyId })}</p>
    {!users && !error && <p role="status">{t("strat.del.checking")}</p>}
    {users && users.length === 0 && <p>{t("strat.del.noUsers")}</p>}
    {users && users.length > 0 && <>
      <p>{active.length > 0 ? t("strat.del.active") : t("strat.del.stopped")}</p>
      <ul aria-label={t("strat.del.users")}>{users.map(o => <li key={o.operation_id}>{tn("strat.del.row", { id: <Link href={`/operations/${encodeURIComponent(o.operation_id)}`}>{o.operation_id}</Link>, name: o.name ?? o.strategy_name, label: o.account.label, from: o.from, state: t(o.batch_enabled ? keyOf("strat.del.batch") : keyOf("strat.del.stoppedState")) })}</li>)}</ul>
    </>}
    <p className="muted">{t("strat.del.kept")}</p>
    <label><input type="checkbox" checked={confirmed} onChange={e => setConfirmed(e.target.checked)} /> {t("strat.del.confirm")}</label>
    {error && <p role="alert">{error}</p>}
    <div className="feature-actions">
      <button type="button" className="secondary" onClick={close}>{t("strat.cancel")}</button>
      <button type="button" disabled={!users || active.length > 0 || !confirmed || busy} onClick={() => void remove()}>{t("strat.del.do")}</button>
    </div>
  </Modal>;
}

type Naming = { name: string; description: string };
type Fields = { script: string };
/** `from`: the version the edit started from (an older draft has none). */
type Draft = { fields: Fields; naming: Naming; edited: (keyof Naming)[]; from?: number };

/** An edit not saved yet, one per version edited (and one for a new Strategy), so leaving the screen keeps it. */
const DRAFT_KEY = "qrp.strategy.draft.";
function readDraft(key: string): Draft | undefined {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem(key) ?? "null");
    const draft = value as Draft | null;
    // A draft from before scripts (the roles one by one) is not read.
    // A draft saved while the holding limit was part of the Strategy keeps only the script: the limit is the run's now.
    return draft && typeof draft.fields?.script === "string" && typeof draft.naming?.name === "string" && Array.isArray(draft.edited) ? { ...draft, fields: { script: draft.fields.script } } : undefined;
  } catch { return undefined; }
}
function writeDraft(key: string, draft: Draft | undefined) {
  try {
    if (draft) window.localStorage.setItem(key, JSON.stringify(draft));
    else window.localStorage.removeItem(key);
  } catch { /* a convenience: without storage the edit only stays until the screen is left */ }
}

/** Which parts the script has, from the analysis's outlines (one per expanded role): what the chart under the editor draws. */
function shapeOf(analysis: StrategyAnalysis | undefined): TraceShape {
  const o = analysis?.outlines ?? {};
  return { condition: Boolean(o.filter), signal: Boolean(o.entry), exitSignal: Boolean(o.exit_signal), selection: Boolean(o.selection) };
}

/** The lines that differ between two scripts, in order: `-` only in the old one, `+` only in the new one (a longest-common-subsequence diff). */
export function lineDiff(before: string, after: string): { sign: "-" | "+"; line: string }[] {
  // A difference only in the newlines at the end is not shown as an empty line.
  const a = before.replace(/\n+$/, "").split("\n"), b = after.replace(/\n+$/, "").split("\n");
  const common: number[][] = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) {
    common[i][j] = a[i] === b[j] ? common[i + 1][j + 1] + 1 : Math.max(common[i + 1][j], common[i][j + 1]);
  }
  const out: { sign: "-" | "+"; line: string }[] = [];
  let i = 0, j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) { i++; j++; }
    else if (i < a.length && (j === b.length || common[i + 1][j] >= common[i][j + 1])) out.push({ sign: "-", line: a[i++] });
    else out.push({ sign: "+", line: b[j++] });
  }
  return out;
}

/** What differs from the content the edit started from, by name of the part. */
function changedParts(start: { fields: Fields; name: string; description: string }, now: { fields: Fields; name: string; description: string }, edited: Set<keyof Naming>): string[] {
  return [
    start.fields.script !== now.fields.script ? t("strat.script") : "",
    edited.has("name") && start.name !== now.name ? t("strat.name") : "",
    edited.has("description") && start.description !== now.description ? t("strat.description") : "",
  ].filter(Boolean);
}

/** `base.version` omitted: edit from the Strategy's latest content. */
/** The public demo's new Strategy: the example of the made-up pair, as on 移動平均を試す (demoScript.ts). */
const demoName = () => t("strat.demo.name");
const demoDescription = () => t("strat.demo.description");
const demoLead = () => t("strat.demo.lead");

function StrategyEditor({ base, copyOf, sample }: { base?: { strategyId: string; version?: number }; copyOf?: { strategyId: string; version?: number }; sample?: boolean }) {
  useT();
  // The crypto example is offered where crypto bars are held (the crypto screen is shown).
  const cryptoShown = useDataKinds().crypto;
  // The public demo saves no Strategy and holds only the made-up pair: a new one starts from its example, and the
  // screen offers no save, no Japanese stocks' types and none of the calls it refuses.
  const publicDemo = usePublicDemo();
  // The made-up pair DIG/JPY, when it is shown (データ設定の「架空のペア」): its example is offered beside the FX one, so that a script on it
  // is begun without knowing its asset's name (B: it was nowhere on the screens).
  const [madeUpShown, setMadeUpShown] = useState(false);
  useEffect(() => { let live = true; setupApi.snapshot().then(s => { if (live) setMadeUpShown(s.fx_synthetic?.on === true); }, () => {}); return () => { live = false; }; }, []);
  const { strategies, error: listError } = useStrategies();
  // A copy opens with another Strategy's content but is a new Strategy: it has no `base`, so it cannot update or overwrite the original.
  const copyVersions = copyOf ? strategies?.find(s => s.strategy_id === copyOf.strategyId)?.versions : undefined;
  const copied = copyOf ? (copyOf.version === undefined ? copyVersions?.[copyVersions.length - 1] : copyVersions?.find(v => v.version === copyOf.version)) : undefined;
  const baseVersions = base ? strategies?.find(s => s.strategy_id === base.strategyId)?.versions : undefined;
  const saved = base ? (base.version === undefined ? baseVersions?.[baseVersions.length - 1] : baseVersions?.find(v => v.version === base.version)) : undefined;
  const latestVersion = baseVersions?.[baseVersions.length - 1]?.version;
  const { context, settings, demo, error: contextError } = useContext();
  const { help, error: helpError } = useHelp();
  const [fields, setFields] = useState<Fields>();
  const [naming, setNaming] = useState<Naming>({ name: "", description: "" });
  const edited = useRef(new Set<keyof Naming>());
  // Once the script was changed from the empty one or from a type taken, the types are not offered again when a later change brings it back to those words
  // (the third market ticked takes the `universe(…)` line away): the list opening there moved the screen down by its height. Only a discard opens them again.
  const typesClosed = useRef(false);
  /** The script and description a sample, a rule type or the FX example put in: its description stays as written, so the screen says when the script has moved away from it. */
  const template = useRef<{ what: MessageKey; script: string; description: string }>(undefined);
  const [caret, setCaret] = useState(0);
  // A span the structure panel (or a diagnostic) asks the editor to select; a new nonce asks again for the same span.
  const [reveal, setReveal] = useState<{ start: number; end: number; nonce: number }>();
  const [confirming, setConfirming] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  // How an edit is kept: as the next content of the same Strategy, or as a Strategy of its own.
  const [saveAs, setSaveAs] = useState<"update" | "overwrite" | "copy">("update");
  const [saveError, setSaveError] = useState("");
  const [busy, setBusy] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  // What the last snippet of chart lines did, in words.
  const [snippetNote, setSnippetNote] = useState("");
  const [typeNote, setTypeNote] = useState("");
  // Each pick of a type brings its note into view: on a phone the list of types is longer than the screen, and the note under it
  // was out of sight, so a press seemed to do nothing. Counted, so the same type picked again moves too.
  const [picks, setPicks] = useState(0);
  const typeNoteRef = useRef<HTMLParagraphElement>(null);
  useEffect(() => { if (picks > 0) typeNoteRef.current?.scrollIntoView?.({ block: "center", behavior: "smooth" }); }, [picks]);
  const opener = useRef<HTMLElement | null>(null);

  const [restored, setRestored] = useState(false);
  // Why a kept draft was not put on the screen (it started from another version).
  const [dropped, setDropped] = useState("");
  // The version the edit started from: what an overwrite replaces, and only while it is still the latest.
  const [from, setFrom] = useState<number>();
  const opened = useRef<string | undefined>(undefined);
  // Whether the screen holds an edit not saved: leaving it (a link, a reload, closing the tab) asks first.
  const dirty = useRef(false);
  // The same, for the bar at the bottom (a ref does not draw), the folds of the sections, and the line each shows folded.
  const [changed, setChanged] = useState(false);
  // Which parts differ from where the edit started (empty for a restored draft, whose start is not known); the bar and the leaving question say it.
  const [changedList, setChangedList] = useState<string[]>([]);
  const changedText = useRef("");
  const [folded, setFolded] = useFolded();
  const pane = usePane();
  const activeSection = useActiveSection(pane.open);
  const [checkSummary, setCheckSummary] = useState<string>();
  // The 試算's period, and the 確認's own (empty: from the first day the definition can start to the last day with bars).
  // They are two on purpose; each says when the other differs, with a button to take it.
  const [period, setPeriod] = useState<Period>(initialPeriod);
  const [checkPeriod, setCheckPeriod] = useState<Period>({ from: "", to: "" });
  /** The parameter values of the 試算's conditions, which 銘柄別の確認 evaluates with too (null: one cannot be read). */
  const [runValues, setRunValues] = useState<Record<string, ParamValue> | null>();
  const toldValues = (values: Record<string, ParamValue> | undefined) => setRunValues(values ?? null);
  const [checkEffective, setCheckEffective] = useState<Period>();
  const [trialShown, setTrialShown] = useState<ShownResult>();
  // Each press of 試算する (the bar at the bottom) asks the Preview to run once more.
  const [trialAsk, setTrialAsk] = useState(0);
  // What is unset in the 試算 after 試算する at the bottom bar was pressed (said beside the button).
  const [trialGuide, setTrialGuide] = useState<string>();
  const goTo = (id: SectionId) => {
    setFolded(id, false);
    // Below 1200px the 確認 and the 試算 are in the strip at the bottom: a jump to them opens it.
    if (id !== "make") pane.setOpen(true);
    // Side by side the script's column may be folded: a jump to it opens it.
    else if (pane.editorFolded) pane.setEditorFolded(false);
    requestAnimationFrame(() => document.getElementById(sectionElementId(id))?.scrollIntoView({ block: "start" }));
  };
  const draftKey = `${DRAFT_KEY}${base ? `${base.strategyId}${base.version === undefined ? "" : `/${base.version}`}` : copyOf ? `copy/${copyOf.strategyId}${copyOf.version === undefined ? "" : `/${copyOf.version}`}` : sample ? "sample" : "new"}`;
  useEffect(() => {
    if (fields) return;
    const draft = readDraft(draftKey);
    // A draft of an edit of a saved Strategy is read only against the version being edited: the list has to be here to tell.
    if (draft && base && !saved) return;
    if (!draft && copyOf && !copied) return;
    if (draft && base && saved && draft.from !== saved.version) {
      // Started from another version (saved since, or not known): its script is not this version's, so it is not put on the screen.
      writeDraft(draftKey, undefined);
      setDropped(draft.from === undefined
        ? t("strat.draft.unknown")
        : t("strat.draft.other"));
    } else if (draft) { setFields(draft.fields); setNaming(draft.naming); setFrom(draft.from); edited.current = new Set(draft.edited); setRestored(true); return; }
    if (copied) {
      setFields({ script: copied.script });
      setNaming({ name: t("strat.copySuffix", { name: copied.name }), description: descriptionRest(copied) });
      edited.current = new Set(["name", "description"]);
    } else if (publicDemo && !base) {
      const script = demoScript(DEMO_SETTINGS[0]);
      setFields({ script });
      setNaming({ name: demoName(), description: demoDescription() });
      template.current = { what: keyOf("strat.what.example"), script, description: demoDescription() };
      edited.current = new Set(["name", "description"]);
    } else if (sample) {
      setFields({ script: SAMPLE_STRATEGY.script });
      setNaming({ name: SAMPLE_STRATEGY.name, description: SAMPLE_STRATEGY.description });
      template.current = { what: keyOf("strat.what.sample"), script: SAMPLE_STRATEGY.script, description: SAMPLE_STRATEGY.description };
      edited.current = new Set(["name", "description"]);
    } else if (!base) setFields({ script: NEW_SCRIPT });
    else if (saved) {
      setFields({ script: saved.script });
      setNaming({ name: saved.name, description: descriptionRest(saved) });
      setFrom(saved.version);
      edited.current = new Set(["name", "description"]);
    }
  }, [saved, base, copied, copyOf, sample, fields, settings, contextError, publicDemo]);
  useEffect(() => {
    if (!fields) return;
    // What the edit started from. Name and description count only once the user has typed in them: an auto-filled name is not an edit.
    if (opened.current === undefined) { opened.current = restored ? "" : JSON.stringify([fields, naming.name, naming.description]); dirty.current = restored; setChanged(restored); return; }
    // "" (a restored draft) and "saved" are not snapshots: they always count as changed.
    const [f, n, d] = opened.current.startsWith("[") ? JSON.parse(opened.current) as [unknown, string, string] : [undefined, "", ""];
    const unchanged = opened.current.startsWith("[") && JSON.stringify(fields) === JSON.stringify(f)
      && (!edited.current.has("name") || naming.name === n) && (!edited.current.has("description") || naming.description === d);
    dirty.current = !unchanged;
    setChanged(!unchanged);
    const list = !unchanged && opened.current!.startsWith("[") ? changedParts({ fields: f as Fields, name: n, description: d }, { fields, name: naming.name, description: naming.description }, edited.current) : [];
    changedText.current = list.join(t("strat.changed.join"));
    setChangedList(list);
    writeDraft(draftKey, unchanged ? undefined : { fields, naming, edited: [...edited.current], from });
  }, [fields, naming]);
  useEffect(() => {
    const warn = (event: BeforeUnloadEvent) => { if (dirty.current) event.preventDefault(); };
    addEventListener("beforeunload", warn);
    // The public demo saves nothing, so 保存していない変更 has no way out there: it leaves (to 比べる, say) without asking; the edit stays as the draft.
    const release = guardLeaving(() => !dirty.current || isPublicDemo() || window.confirm(t("strat.leave.confirm", { changed: changedText.current ? t("strat.leave.changed", { list: changedText.current }) : "" })));
    return () => { removeEventListener("beforeunload", warn); release(); };
  }, []);
  const discardDraft = () => {
    dirty.current = false;
    setChanged(false);
    writeDraft(draftKey, undefined);
    opened.current = undefined;
    edited.current = new Set();
    typesClosed.current = false;
    setRestored(false);
    setNaming({ name: "", description: "" });
    setFields(undefined);
  };

  // 値を振る's 規則に戻す from the Strategy's page: written into the script once it is on the screen (not saved until 保存).
  // `written`: the text written for each (by `$名前` or the number as written), which the notice says.
  const [varyApplied, setVaryApplied] = useState<{ numbers: Change[]; hours?: FxHours; parameters?: Record<string, number>; missed?: string[]; written?: Record<string, string> }>();
  // A stock Strategy's values written over its `$name: value` declarations.
  const writeParameters = (script: string, parameters: Record<string, number>) => {
    const kinds = Object.fromEntries((current?.analysis?.parameters ?? []).map(p => [p.name, p.kind]));
    const out = applyParameters(script, parameters, kinds);
    set("script", out.script);
    setVaryApplied({ numbers: [], parameters, missed: out.missed, written: out.written });
  };
  // An FX Strategy's values: a `$名前` by its name, the other numbers as written (fxVaryRun.applyChanges).
  const applyFx = (script: string, numbers: Change[], hours?: FxHours) => {
    const kinds = Object.fromEntries((current?.analysis?.parameters ?? []).map(p => [p.name, p.kind]));
    const out = applyChanges(script, numbers, kinds);
    set("script", out.script);
    setVaryApplied({ numbers: numbers.filter(c => !c.name || !out.missed.includes(c.name)), hours, missed: out.missed, written: out.written });
    return out.written;
  };
  useEffect(() => {
    if (!fields || !base || !saved) return;
    let pending: VaryApply | undefined;
    try {
      const text = sessionStorage.getItem(VARY_APPLY_KEY + base.strategyId);
      sessionStorage.removeItem(VARY_APPLY_KEY + base.strategyId);
      pending = text ? JSON.parse(text) as VaryApply : undefined;
    } catch { pending = undefined; }
    if (!pending || pending.from !== saved.version || !Array.isArray(pending.numbers)) return;
    if (pending.parameters) { writeParameters(fields.script, pending.parameters); return; }
    applyFx(fields.script, pending.numbers, pending.hours);
  }, [Boolean(fields), saved]);
  const definition: StrategyDefinition | undefined = useMemo(() => fields && { script: fields.script }, [fields?.script]);
  // When the script last changed by one decision: asked at once (no pause for typing).
  const settled = useRef(-Infinity);
  const decided = () => { settled.current = performance.now(); };
  const current = useAnalysis(definition, ANALYZE_MS, settled);
  const analysis = current?.analysis;
  // The structure stays while the next answer is awaited (dimmed, its names not jumping: the places are the old text's), as a page that loses 400px and
  // gives them back moves the scroll with it. An answer that failed takes it away, as before.
  const lastAnalysis = useRef<StrategyAnalysis>(undefined);
  if (analysis) lastAnalysis.current = analysis;
  const structureOf = analysis ?? (current === undefined ? lastAnalysis.current : undefined);
  const structureStale = structureOf !== undefined && !analysis;
  const shape = useMemo(() => shapeOf(analysis), [analysis]);
  // The right column draws from the last answer too while the next one is awaited (`structureOf`): its parameter fields and chart rows were
  // dropped and drawn again at every edit (the column lost 100-300px for a moment, and scrolled to the bottom it slid back by that).
  // What cannot run on it is still held by `blocked`; the parameter fields are dimmed meanwhile.
  const paneShape = useMemo(() => shapeOf(structureOf), [structureOf]);
  const comments = useMemo(() => commentsOf(structureOf?.variables), [structureOf?.variables]);
  const completionScope = useMemo(() => ({ script: true, variables: analysis?.variables }), [analysis?.variables]);

  // Name and description follow the draft until the user edits them.
  const lastDraft = useRef<{ name: string; description: string }>(undefined);
  useEffect(() => {
    const draft = analysis?.draft;
    if (!draft) return;
    lastDraft.current = draft;
    setNaming(n => ({
      ...n,
      ...(edited.current.has("name") ? {} : { name: draft.name }),
      ...(edited.current.has("description") ? {} : { description: draft.description }),
    }));
  }, [analysis?.draft?.name, analysis?.draft?.description]);

  // The AI beside the editor reads the script and the trial's conditions, puts a script in (a draft) and runs the trial (design 2026-11-24-ai-side-column).
  const [aiAsk, setAiAsk] = useState<TrialAsk>();
  const [fxConditions, setFxConditions] = useState<TrialConditions>();
  const [jpConditions, setJpConditions] = useState<Record<string, unknown>>();
  const [jpBlocked, setJpBlocked] = useState<string>();
  const [fxShown, setFxShown] = useState<Record<string, unknown>>();
  const [fxBlocked, setFxBlocked] = useState<string>();
  // Whether the edit can be saved now and why not, as the save bar says it (set below, once the render has worked it out).
  const saving = useRef<{ can: boolean; why?: string; open: () => void }>({ can: false, open: () => {} });
  const fxNow = current?.analysis?.market === "fx" || (fields ? isFxScript(fields.script) : false);
  useScreenHandle({
    kind: "strategy_edit", script: fields?.script,
    trial: fxNow ? { market: "fx", ...fxConditions } : { market: "jp", ...jpConditions, from: period.from, to: period.to },
    view: () => ({
      editing: base ? { id: base.strategyId, version: saved?.version } : t("shell.title.newStrategy"),
      naming: { name: naming.name, description: naming.description },
      diagnostics: current?.analysis?.diagnostics,
      result: fxNow ? fxShown : trialShown && resultView(trialShown),
      save: saving.current.can ? t("strat.mcp.canSave") : saving.current.why ?? t("strat.mcp.cannotSave"),
    }),
    editScript: s => { setFolded("make", false); set("script", s); },
    editNaming: n => {
      if (n.name !== undefined) editName("name", n.name);
      if (n.description !== undefined) editName("description", n.description);
    },
    askSave: () => {
      if (!saving.current.can) return saving.current.why ?? t("strat.mcp.cannotSave");
      saving.current.open();
    },
    runTrial: c => { goTo("trial"); setAiAsk({ ...c, n: Date.now() }); },
    trialInView: true,
    trialCash: !fxNow,
    trialBlocked: fxNow ? fxBlocked : jpBlocked,
    ready: Boolean(fields),
  });

  if (base && listError) return <p role="alert">{listError}</p>;
  if (copyOf && strategies && !copied) return <section className="state"><h1>{t("strat.notFound.title")}</h1><p>{t("strat.notFound.copy")}</p><Link href="/strategies">{t("strat.backList")}</Link></section>;
  if (base && strategies && !saved) return <section className="state"><h1>{t("strat.notFound.title")}</h1><p>{t("strat.notFound.version")}</p><Link href="/strategies">{t("strat.backList")}</Link></section>;
  if (!fields || !definition) return <p role="status">{t("shell.loading")}</p>;

  // The empty template is not an error yet: nothing was typed, so no red frame and no code (a note says what to write).
  const untouched = !base && !copyOf && !sample && fields.script === NEW_SCRIPT;
  // A rule type taken and left as it came (script, name and description): the types stay offered, so another can be taken without losing anything.
  const taken = !base && !copyOf && !sample ? ruleTypeOf(fields.script) : undefined;
  const typeUntouched = Boolean(taken) && naming.name === taken!.name && naming.description === ruleTypeDescription(taken!);
  if (!untouched && !typeUntouched) typesClosed.current = true;
  const typesOffered = (untouched || typeUntouched) && !typesClosed.current;
  const diagnostics: StrategyDiagnostic[] = untouched ? [] : analysis?.diagnostics ?? [];
  const blocked =
    current?.error ? current.error
    : !analysis ? t("strat.blocked.expr")
    : analysis.diagnostics.length ? t(publicDemo ? (untouched ? keyOf("strat.blocked.enterTrial") : keyOf("strat.blocked.fixTrial")) : untouched ? keyOf("strat.blocked.enterSave") : keyOf("strat.blocked.fixSave"))
    : undefined;
  // An FX script (strategy.md 2.2b): its trial is fx_trial, and the Japanese stocks' helpers (types, markets, price band, 銘柄別の確認) are left out.
  const fx = analysis?.market === "fx" || isFxScript(fields.script);
  const nothingToSave = Boolean(base) && !changed;
  // The public demo saves nothing (the save bar says so): the AI is told the same, not that the person may save.
  const canSave = !publicDemo && !blocked && Boolean(naming.name.trim()) && !naming.name.includes("\n") && !nothingToSave;
  saving.current = {
    can: canSave,
    why: canSave ? undefined : publicDemo ? t("strat.demoNoSave") : !blocked && !naming.name.trim() ? t("strat.why.needName") : !blocked && nothingToSave ? t("strat.why.nothing") : blocked,
    // The AI's save opens the same confirmation as the save bar: saved only when the person ticks it and presses 保存 (2026-11-01).
    open: () => { opener.current = null; setConfirmed(false); setSaveError(""); goTo("trial"); setConfirming(true); },
  };
  const back = base ? `/strategies/${encodeURIComponent(base.strategyId)}${base.version === undefined ? "" : `/${base.version}`}` : copyOf ? `/strategies/${encodeURIComponent(copyOf.strategyId)}${copyOf.version === undefined ? "" : `/${copyOf.version}`}` : sample ? "/" : "/strategies";

  /** The FX (or crypto) example fills the script, the name and the description, as a rule type does. */
  function pickFx(kind: "fx" | "crypto" | "made-up" = "fx") {
    if (kind === "made-up") {
      const script = demoScript(DEMO_SETTINGS[0]);
      setFields(f => f && { ...f, script });
      setNaming({ name: demoName(), description: demoDescription() });
      template.current = { what: keyOf("strat.what.madeUp"), script, description: demoDescription() };
      edited.current = new Set(["name", "description"]);
      setTypeNote(t("strat.note.madeUp"));
      setPicks(n => n + 1);
      return;
    }
    const script = kind === "crypto" ? CRYPTO_TEMPLATE : FX_TEMPLATE;
    const what = kind === "crypto" ? keyOf("strat.what.crypto") : keyOf("strat.what.fx");
    setFields(f => f && { ...f, script });
    const description = kind === "crypto"
      ? t("strat.fx.cryptoDescription")
      : t("strat.fx.description");
    setNaming({ name: kind === "crypto" ? t("strat.fx.cryptoName") : t("strat.fx.name"), description });
    template.current = { what, script, description };
    edited.current = new Set(["name", "description"]);
    setTypeNote(kind === "crypto" ? t("strat.fx.cryptoNote") : t("strat.fx.note"));
    setPicks(n => n + 1);
  }

  /** A rule type fills the script and the name and description (kept as written, like the sample's). */
  function pickType(type: RuleType) {
    setFields(f => f && { ...f, script: type.script });
    setNaming({ name: type.name, description: ruleTypeDescription(type) });
    template.current = { what: keyOf("strat.what.type"), script: type.script, description: ruleTypeDescription(type) };
    edited.current = new Set(["name", "description"]);
    setTypeNote(t("strat.type.note", { title: type.title }));
    setPicks(n => n + 1);
  }

  function set(field: keyof Fields, value: string) {
    setFields(f => f && { ...f, [field]: value });
  }

  function insert(text: string) {
    const value = fields!.script;
    const at = Math.min(caret, value.length);
    decided();
    set("script", value.slice(0, at) + text + value.slice(at));
    setCaret(at + text.length);
  }

  // A snippet of chart lines: its variables above `entry`, its charts at the end (from the Help, the chart's menu or the completion).
  function insertChartSnippet(id: SnippetId) {
    const snippet = snippetOf(id);
    const inserted = insertSnippet(fields!.script, snippet);
    decided();
    set("script", inserted.script);
    setSnippetNote(noteOf(snippet, inserted));
  }

  function editName(field: keyof Naming, value: string) {
    edited.current.add(field);
    setNaming(n => ({ ...n, [field]: value }));
  }

  // While the request is out the dialog stays: the edit cannot move under it, so the answer clears the draft of exactly what was sent.
  async function save() {
    setBusy(true);
    setSaveError("");
    try {
      const created = await strategyApi.save({
        ...(base && saveAs !== "copy" ? { strategy_id: base.strategyId } : {}),
        ...(base && saveAs === "overwrite" && from !== undefined ? { overwrite: true, replaces: from } : {}),
        ...definition!,
        name: naming.name.trim(),
        description: naming.description.trim(),
        human_confirmed: true,
      });
      setConfirming(false);
      writeDraft(draftKey, undefined);
      opened.current = "saved";
      dirty.current = false;
      setChanged(false);
      navigate(`/strategies/${encodeURIComponent(created.strategy_id)}`);
    } catch (e) { setSaveError(messageOf(e)); } finally { setBusy(false); }
  }

  const jump = (span: { start: number; end: number }) => setReveal({ ...span, nonce: Date.now() });

  // Other Strategies whose latest name is the one being saved (a save that updates or overwrites this Strategy does not count itself).
  const sameNamed = (strategies ?? []).filter(x => (!base || saveAs === "copy" || x.strategy_id !== base.strategyId) && x.versions[x.versions.length - 1]?.name === naming.name.trim() && naming.name.trim() !== "");
  // The name the sample came with: kept as it is, the saved Strategy is listed as a sample.
  const sampleMark = SAMPLE_STRATEGY.name.slice(0, SAMPLE_STRATEGY.name.indexOf("]") + 1);
  const sampleNamed = naming.name.trim().startsWith(sampleMark);
  const staleDescription = template.current && fields && fields.script.trim() !== template.current.script.trim()
    && naming.description === template.current.description ? template.current.what : undefined;
  const redraftDescription = () => {
    edited.current.delete("description");
    // Until the analysis of the script now answers, the description stays; its draft then fills it (the field is no longer kept).
    setNaming(n => ({ ...n, description: (analysis?.draft ?? lastDraft.current)?.description ?? n.description }));
  };
  return <div className="feature-page strategy-edit">
    <p><Link href={back}>{base || copyOf ? t("strat.backDetail") : sample ? t("strat.backHome") : t("strat.backListArrow")}</Link></p>
    <h1>{base ? t("strat.edit.title", { name: saved?.name ?? "" }) : copyOf ? t("strat.copy.title", { name: copied?.name ?? "" }) : publicDemo ? t("strat.demo.title") : sample ? t("strat.sample.title") : t("strat.new.title")}</h1>
    <p className="muted">{base ? t("strat.edit.lead") : publicDemo && !copyOf ? demoLead() : copyOf ? t("strat.copy.lead", { id: copyOf.strategyId, named: copied ? t("strat.copy.named", { name: copied.name }) : "" }) : sample ? t("strat.sample.lead") : t("strat.new.lead", { trial: accountTrial() })}</p>
    {restored && <p role="status" className="strategy-draft-note">{t("strat.restored")}{base && from !== undefined ? t("strat.restored.differs") : ""}{!base && !copyOf && !sample ? t("strat.restored.noTypes") : ""} <button type="button" className="link" onClick={discardDraft}>{t("strat.restored.discard")}</button></p>}
    {dropped && <p role="status" className="strategy-draft-note">{dropped}</p>}
    <SectionNav active={activeSection} onGo={goTo} />
    <div className="strategy-split" data-editor={pane.editorFolded ? "folded" : "open"}>
    <div className="strategy-split-make">
    <EditSection id="make" title={t("strat.make")} summary={diagnostics.length ? plural(diagnostics.length, { one: t("strat.diag.one", { n: 1 }), other: t("strat.diag.other", { n: diagnostics.length }) }) : t("strat.diag.none")} folded={folded.has("make")} onFold={f => setFolded("make", f)}>
    <div className={helpOpen ? "feature-workbench" : "feature-workbench strategy-help-hidden"}>
      <section className="feature-editor" aria-label={t("strat.conditions")}>
        <div className="strategy-editor-head">
          <h3>{t("strat.scriptTitle")}</h3>
          <button type="button" className="secondary" aria-expanded={helpOpen} onClick={() => setHelpOpen(o => !o)}>{helpOpen ? t("strat.help.hide") : t("strat.help.show")}</button>
        </div>
        {!publicDemo && typesOffered && <RuleTypePicker onPick={pickType} />}
        {!publicDemo && typesOffered && <p className="muted">{tn("strat.start.fx", { button: <button type="button" className="link tap-link" onClick={() => pickFx()}>{t("strat.start.fxButton")}</button> })}{cryptoShown && tn("strat.start.crypto", { button: <button type="button" className="link tap-link" onClick={() => pickFx("crypto")}>{t("strat.start.cryptoButton")}</button> })}{madeUpShown && tn("strat.start.madeUp", { button: <button type="button" className="link tap-link" onClick={() => pickFx("made-up")}>{t("strat.start.madeUpButton")}</button>, asset: <code>{MADE_UP_ASSET}</code> })}{t("strat.start.end")}</p>}
        {typeNote && <p className="muted strategy-type-note" role="status" ref={typeNoteRef}>{typeNote}</p>}
        {!fx && <ScriptMarkets script={fields.script} onChange={v => { decided(); set("script", v); }} />}
        {!fx && <ScriptPriceBand script={fields.script} onChange={v => set("script", v)} />}
        <DslEditor label={t("strat.script")} rows={16}
          value={fields.script} onChange={v => set("script", v)} onDecided={decided} help={help} scope={completionScope}
          diagnostics={diagnostics} onCursor={setCaret} reveal={reveal} onSnippet={setSnippetNote} />
        {untouched && <p className="muted" role="note">{t("strat.empty")}</p>}
        {snippetNote && <p className="muted" role="status">{snippetNote}</p>}
        {analysis && analysis.imports.length > 0 && <p className="muted">{t("strat.imports", { list: analysis.imports.map(i => `${i.alias} = ${i.asset_id}${i.primary ? t("strat.primary") : ""}`).join(t("strat.list.join")) })}</p>}
        <PartUses uses={analysis?.parts ?? []} />
        <ExpandedCalls calls={analysis?.calls ?? []} />
        {structureOf && <div className={structureStale ? "strategy-structure-asking" : undefined} aria-busy={structureStale || undefined}>
          {structureOf.market === "fx"
            ? structureOf.fx && <FxScriptStructure fx={structureOf.fx} variables={structureOf.variables ?? []} script={structureStale ? undefined : fields.script} onJump={structureStale ? undefined : jump} />
            : <ScriptStructure variables={(structureOf.variables ?? []).filter(isJpVariable)} args={structureOf.arguments ?? []} onJump={structureStale ? undefined : jump} />}
        </div>}
        {shape.selection && <details className="strategy-field-note"><summary>{t("strat.selection.summary")}</summary>
          <p className="muted">{t("strat.selection.note")}</p>
        </details>}
        {blocked && <p role="status" className="strategy-blocked">{blocked}</p>}
        {!publicDemo && <section className="feature-save-fields" aria-label={t("strat.save.aria")}>
          <h3>{t("strat.save.aria")}</h3>
          <p className="muted">{t("strat.save.note")}</p>
          <label>{t("strat.name")}<input aria-label={t("strat.name")} value={naming.name} onChange={e => editName("name", e.target.value)} /></label>
          <label>{t("strat.description")}<textarea aria-label={t("strat.description")} value={naming.description} onChange={e => editName("description", e.target.value)} /></label>
          {!blocked && !naming.name.trim() && <p className="muted">{t("strat.save.needName")}</p>}
          {staleDescription && <p className="muted" role="note">{t("strat.stale", { what: t(staleDescription) })}{!isFxScript(fields.script)
            ? tn("strat.stale.fix", { button: <button type="button" className="link" onClick={redraftDescription}>{t("strat.stale.redraft")}</button> })
            : t("strat.stale.fxFix")}</p>}
          {sampleNamed && <p className="muted" role="note">{t("strat.sampleNamed.edit", { mark: sampleMark })}</p>}
        </section>}
        {helpOpen && <button type="button" className="link skip-link inline" onClick={() => { const preview = document.getElementById("strategy-preview"); openFolds(preview); preview?.focus(); preview?.scrollIntoView({ block: "start" }); }}>{t("strat.skipHelp", { trial: accountTrial() })}</button>}
      </section>
      {helpOpen && <FeatureHelp help={help} mode="strategy" focus={functionAt(fields.script, caret, help)} onInsert={insert} onSnippet={insertChartSnippet} />}
    </div>
    {/* The public demo answers the help and asks no context, so both read as on any other Service. */}
    {helpError && <p role="alert">{t("strat.helpError", { error: helpError })}</p>}
    {contextError && <p role="alert">{contextError}</p>}
    </EditSection>
    </div>
    <PreviewPane pane={pane} summary={checkSummary}>
    <EditSection id="check" title={t("strat.check")} summary={checkSummary} folded={folded.has("check")} onFold={f => setFolded("check", f)}>
      {fx ? <p className="muted" role="note">{t("strat.fxCheck")}</p> : <InstrumentTrace definition={definition} shape={paneShape} charts={structureOf?.charts?.length} chartStatements={structureOf?.charts} onSnippet={insertChartSnippet} snippetNote={snippetNote} parameters={structureOf?.parameters ?? []} runValues={runValues} blocked={blocked} asking={structureStale} context={context} onSummary={setCheckSummary} comments={comments} period={{ period: checkPeriod, setPeriod: setCheckPeriod }} other={period.from && period.to ? period : undefined} onEffective={setCheckEffective} />}
    </EditSection>
    <EditSection id="trial" title={t("strat.trial")} summary={trialShown ? t("strat.trial.summary", { from: trialShown.from, to: trialShown.to, change: percent(trialShown.total_return), at: trialShown.at, stale: trialShown.stale ? t("strat.trial.stale") : "" }) : t("strat.trial.none")} folded={folded.has("trial")} onFold={f => setFolded("trial", f)}>
    {!publicDemo && <p className="muted">{fx ? t("strat.notSaved.fx") : t("strat.notSaved.jp")}{t("strat.notSaved.what")}</p>}
    {!fx && varyApplied?.parameters && <p role="status" className="muted">{t("strat.varied", { list: Object.entries(varyApplied.parameters).filter(([n]) => !varyApplied.missed?.includes(n)).map(([n, v]) => `$${n} → ${varyApplied.written?.[n] ?? numberText(v)}`).join(t("strat.list.join")) })}
      {varyApplied.missed?.length ? t("strat.varied.missed", { names: varyApplied.missed.map(n => `$${n}`).join(t("strat.names.join")) }) : ""}</p>}
    {fx && varyApplied && <p role="status" className="muted">{t("strat.varied", { list: varyApplied.numbers.map(c => `${c.name ? `$${c.name}` : c.text} → ${varyApplied.written?.[c.name ? `$${c.name}` : c.text] ?? numberText(c.value)}`).join(t("strat.list.join")) })}
      {varyApplied.missed?.length ? t("strat.varied.missed", { names: varyApplied.missed.map(n => `$${n}`).join(t("strat.names.join")) }) : ""}</p>}
    {fx ? <FxTrialRunner rules={analysis?.fx} blocked={blocked} runAsk={trialAsk} ask={aiAsk} onConditions={setFxConditions} startHours={varyApplied?.hours} onShown={setFxShown} onBlocked={setFxBlocked} onGuide={setTrialGuide}
      described={{ parameters: analysis?.parameters, variables: analysis?.variables }}
      onApply={numbers => numbers.length ? applyFx(fields.script, numbers) : undefined} /> : <StrategyPreview
      source={blocked ? undefined : { definition }}
      label={base ? t("strat.editing", { name: saved?.name ?? "" }) : t("strat.unsaved")}
      definition={definition}
      parameters={structureOf?.parameters ?? []}
      asking={structureStale}
      blocked={blocked}
      context={context}
      settings={settings}
      onShown={setTrialShown}
      onConditions={setJpConditions} onBlocked={setJpBlocked} onGuide={setTrialGuide}
      onParameters={toldValues}
      runAsk={trialAsk}
      ask={aiAsk}
      demo={demo}
      period={{ period, setPeriod }}
      other={checkEffective}
      formerLimit={saved?.former_max_positions}
      onApply={parameters => writeParameters(fields.script, parameters)}
    />}
    </EditSection>
    </PreviewPane>
    </div>
    <SaveBar guide={trialGuide} noSave={publicDemo ? t("strat.demoNoSave") : undefined} onTrial={() => { goTo("trial"); setTrialAsk(n => n + 1); }} changed={changed || Boolean(copyOf)} detail={changedList.join(t("strat.changed.join"))} canSave={canSave} reason={!blocked && !naming.name.trim() ? t("strat.why.needName") : !blocked && nothingToSave ? t("strat.why.nothing") : blocked}
      onSave={el => { opener.current = el; setConfirmed(false); setSaveError(""); setConfirming(true); }} />
    {confirming && <Modal title={t("strat.confirm.title")} close={() => { if (!busy) setConfirming(false); }} opener={opener.current}>
      <dl className="feature-definition">
        <dt>{t("strat.name")}</dt><dd>{naming.name.trim()}</dd>
        <dt>{t("strat.description")}</dt><dd><Description text={naming.description.trim()} /></dd>
        <dt>{t("strat.script")}</dt><dd><pre className="feature-source">{definition.script}</pre></dd>
      </dl>
      {base && saved && <StrategyDiff before={saved} after={{ definition: definition!, name: naming.name.trim(), description: naming.description.trim() }} />}
      {base && <fieldset className="strategy-save-as">
        <legend>{t("strat.how")}</legend>
        <label><input type="radio" name="save-as" checked={saveAs === "update"} onChange={() => setSaveAs("update")} /> {t("strat.how.update", { name: saved?.name ?? base.strategyId })}</label>
        {from !== undefined && from === latestVersion && <label><input type="radio" name="save-as" checked={saveAs === "overwrite"} onChange={() => setSaveAs("overwrite")} /> {t("strat.how.overwrite")}</label>}
        {base && !(from !== undefined && from === latestVersion) && <small className="muted" role="note">{from === undefined || latestVersion === undefined
          ? t("strat.how.noBase")
          : t("strat.how.newer", { from, latest: latestVersion ?? "" })}</small>}
        <label><input type="radio" name="save-as" checked={saveAs === "copy"} onChange={() => setSaveAs("copy")} /> {t("strat.how.copy", { name: saved?.name ?? base.strategyId })}</label>
        <small className="muted">{t("strat.how.follow")}</small>
      </fieldset>}
      {sampleNamed && <p role="note">{t("strat.confirm.sampleNamed", { mark: sampleMark })}</p>}
      {sameNamed.length > 0 && <p role="note">{t("strat.confirm.sameNamed", { ids: sameNamed.map(x => x.strategy_id).join(t("strat.names.join")) })}</p>}
      <p className="muted">{base ? "" : t("strat.confirm.asNew")}{t("strat.confirm.notSaved")}</p>
      <label><input type="checkbox" checked={confirmed} onChange={e => setConfirmed(e.target.checked)} /> {t("strat.confirm.approve")}</label>
      {saveError && <p role="alert">{saveError}</p>}
      <div className="feature-actions">
        <button type="button" className="secondary" disabled={busy} onClick={() => setConfirming(false)}>{t("strat.cancel")}</button>
        <button type="button" disabled={!confirmed || busy} onClick={() => void save()}>{t("strat.confirm.save")}</button>
      </div>
    </Modal>}
  </div>;
}

/** The Strategy screen: `/strategies`, `/strategies/new`, `/strategies/{id}[/edit]` (the latest content) and, for an earlier content from the history or an operation, `/strategies/{id}/{version}[/edit]`. */
export default function Strategies({ path }: { path: string }) {
  const parts = path.split("/").filter(Boolean).slice(1).map(decodeURIComponent);
  if (parts.length === 0) return <StrategyList />;
  if (parts.length === 1 && parts[0] === "new") return <StrategyEditor />;
  if (parts.length === 2 && parts[0] === "new" && parts[1] === "sample") return <StrategyEditor key="sample" sample />;
  if (parts.length === 1) return <StrategyDetail key={`${parts[0]}/latest`} strategyId={parts[0]} />;
  if (parts.length === 2 && parts[1] === "copy") return <StrategyEditor key={`copy/${parts[0]}/latest`} copyOf={{ strategyId: parts[0] }} />;
  if (parts.length === 2 && parts[1] === "edit") return <StrategyEditor key={`${parts[0]}/latest`} base={{ strategyId: parts[0] }} />;
  const version = Number(parts[1]);
  if (parts.length >= 2 && Number.isInteger(version) && version > 0) {
    if (parts.length === 2) return <StrategyDetail key={`${parts[0]}/${version}`} strategyId={parts[0]} version={version} />;
    if (parts.length === 3 && parts[2] === "copy") return <StrategyEditor key={`copy/${parts[0]}/${version}`} copyOf={{ strategyId: parts[0], version }} />;
    if (parts.length === 3 && parts[2] === "edit") return <StrategyEditor key={`${parts[0]}/${version}`} base={{ strategyId: parts[0], version }} />;
  }
  return <NotFoundPage />;
}
