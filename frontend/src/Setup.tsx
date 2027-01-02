import { LOCKED_SCREENS, useDataKinds } from "./unlocks";
import { FieldHint } from "./RunFormParts";
import { useEffect, useRef, useState } from "react";
import { shutFeatures } from "./shutFeatures";
import { UpdatesSection } from "./Updates";
import EarlierHomes from "./EarlierHomes";
import { LegalSection } from "./Legal";
import AcquisitionPanel from "./AcquisitionPanel";
import BojAcquisitionPanel from "./BojAcquisitionPanel";
import { notifyApi, providerApi, setupApi, jst, type BuiltinSourceState, type NotifyState, type ProviderList, type SavedSettings, type Snapshot, type Source } from "./api";
import { active, taskStatus, TaskProgress } from "./Tasks";
import Modal from "./Modal";
import FxFollowPanel from "./FxFollow";
import FxKeepOverview from "./FxKeep";
import CryptoTicksPanel from "./CryptoTicks";
import FxTicksPanel from "./FxTicks";
import FxSyntheticPanel from "./FxSyntheticPanel";
import McpPanel from "./McpPanel";
import LanguageChoice from "./LanguageChoice";
import NotifyPanel, { LatestReport, notifyStateLabel } from "./Notify";
import Providers, { providerCounts } from "./Providers";
import { num } from "./i18n/fmt";
import { keyOf, t as say, useT, type MessageKey } from "./i18n";
import "./setup.css";

/** How often the screen reads the state again (task progress, coverage). */
const POLL_MS = 2000;

function SettingsForm({ initial, saved, cancel }: {
  initial: SavedSettings | null;
  saved: (message: string) => Promise<void>;
  cancel: () => void;
}) {
  const t = useT();
  const [budget, setBudget] = useState(String(initial?.target_gross_budget_jpy ?? ""));
  const [lots, setLots] = useState(String(initial?.minimum_purchasable_lots ?? ""));
  const [tax, setTax] = useState(initial?.withholding_tax ?? true);
  // The first save follows the cash; Settings saved before the option keep the fixed budget.
  const [follows, setFollows] = useState(initial ? (initial.budget_follows_cash ?? false) : true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <form onSubmit={event => {
      event.preventDefault();
      setBusy(true);
      setError("");
      setupApi.saveSettings({ target_gross_budget_jpy: Number(budget), minimum_purchasable_lots: Number(lots), withholding_tax: tax, budget_follows_cash: follows })
        .then(() => saved(t("setup.form.saved")))
        .catch(e => setError(e instanceof Error ? e.message : String(e)))
        .finally(() => setBusy(false));
    }}>
      <fieldset disabled={busy}>
        <label>{t("setup.form.budget")}<input aria-label={t("setup.form.budget")} required type="number" min={1} step={1} placeholder={t("setup.form.budgetExample")} value={budget} onChange={e => setBudget(e.target.value)} /><FieldHint>{t("setup.form.budgetHint")}</FieldHint></label>
        <label>{t("setup.form.lots")}<input aria-label={t("setup.form.lots")} required type="number" min={1} step={1} placeholder={t("setup.form.lotsExample")} value={lots} onChange={e => setLots(e.target.value)} /><FieldHint>{t("setup.form.lotsHint")}</FieldHint></label>
        <label><input type="checkbox" checked={follows} onChange={e => setFollows(e.target.checked)} />{t("setup.form.follows")}</label>
        <FieldHint>{t("setup.form.followsHint")}</FieldHint>
        <details className="strategy-field-note"><summary>{t("setup.form.noteTitle")}</summary>
          <p className="muted">{t("setup.form.note1")}</p>
          <p className="muted">{t("setup.form.note2")}</p>
        </details>
        <label><input type="checkbox" checked={tax} onChange={e => setTax(e.target.checked)} />{t("setup.form.tax")}</label>
        <details className="strategy-field-note"><summary>{t("setup.note")}</summary><p className="muted">{t("setup.form.taxNote")}</p></details>
        <button type="submit">{t("setup.form.save")}</button>
        <button type="button" className="secondary" onClick={cancel}>{t("setup.form.cancel")}</button>
      </fieldset>
      {error && <p role="alert">{error}</p>}
    </form>
  );
}

/** The way out of the demo when the fetch will not complete (runtime.md §1.6). */
function DemoSwitch({ snapshot, changed }: { snapshot: Snapshot; changed: () => Promise<void> }) {
  const t = useT();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const opener = useRef<HTMLButtonElement>(null);
  const fetching = snapshot.tasks.some(t => t.source === "jquants" && active(t));
  const jp = snapshot.jquants.coverage;
  // Currency bars alone are real data too (runtime.md 1.6): a person who uses only currencies switches on them.
  const fx = snapshot.data_kinds?.fx === true;
  const state = fetching ? t("setup.demo.fetching")
    : jp ? t("setup.demo.stopped")
    : fx ? t("setup.demo.fxHeld")
    : t("setup.demo.start");
  return <section className="setup-basics" aria-label={t("setup.demo.label")}>
    <div>
      <span>{t("setup.demo.now")}</span>
      <small className="muted">{t("setup.demo.how")}{state}</small>
      {error && <p role="alert">{error}</p>}
    </div>
    {(jp || fx) && !fetching && <button ref={opener} className="secondary" onClick={() => setConfirming(true)}>{t("setup.demo.switchNow")}</button>}
    {!jp && !fx && !fetching && <button ref={opener} className="secondary" onClick={() => setConfirming(true)}>{t("setup.demo.remove")}</button>}
    {confirming && !jp && !fx && <Modal title={t("setup.demo.remove")} opener={opener.current} close={() => setConfirming(false)}>
      <p>{t("setup.demo.removeBody1")}</p>
      <p>{t("setup.demo.removeBody2")}</p>
      <button disabled={busy} onClick={() => {
        setBusy(true);
        setError("");
        setupApi.finishDemo().then(changed, e => setError(e instanceof Error ? e.message : String(e))).finally(() => { setBusy(false); setConfirming(false); });
      }}>{t("setup.demo.removeDo")}</button>
    </Modal>}
    {confirming && (jp || fx) && <Modal title={t("setup.demo.switchTitle")} opener={opener.current} close={() => setConfirming(false)}>
      <p>{jp ? t("setup.demo.heldJp", { first: jp.first, last: jp.last }) : t("setup.demo.heldFx")}{jp && fx ? t("setup.demo.andFx") : ""}{t("setup.demo.switchBody")}</p>
      {!jp && <p>{t("setup.demo.noJpBars")}</p>}
      <button disabled={busy} onClick={() => {
        setBusy(true);
        setError("");
        setupApi.finishDemo().then(changed, e => setError(e instanceof Error ? e.message : String(e))).finally(() => { setBusy(false); setConfirming(false); });
      }}>{t("setup.demo.switchDo")}</button>
    </Modal>}
  </section>;
}

const targets: { id: Exclude<Source, "fred">; title: MessageKey; provider: string | null }[] = [
  { id: "jquants", title: keyOf("setup.target.jp"), provider: "J-Quants" },
  { id: "boj", title: keyOf("setup.target.fxUsdJpy"), provider: null },
];

/** The screens not in the menu yet and what brings their data (unlocks.ts): the one place a hidden screen is told of, one line per kind of data. */
function LockedScreens() {
  const t = useT();
  const kinds = useDataKinds();
  // A screen of a feature this build keeps shut is not told of; one opened again is (暗号資産, 2026-12-22, the owner's decision).
  const [shut, setShut] = useState<string[]>();
  useEffect(() => { let live = true; void shutFeatures().then(s => { if (live) setShut(s); }); return () => { live = false; }; }, []);
  const waiting = LOCKED_SCREENS.filter(s => !kinds[s.kind] && !(s.kind === "crypto" && (shut === undefined || shut.includes("crypto"))));
  if (waiting.length === 0) return null;
  const groups = [...new Set(waiting.map(s => s.kind))].map(kind => waiting.filter(s => s.kind === kind));
  return <ul className="provider-next" aria-label={t("setup.locked.label")}>{groups.map(g => <li key={g[0].kind}>
    <span>{t("setup.locked.line", { names: g.map(s => t("setup.quote", { name: t(s.name) })).join(t("setup.join")), brings: t(g[0].brings) })}</span>
  </li>)}</ul>;
}

const MARKET_WORD: Record<string, MessageKey> = { JP: keyOf("setup.target.jp"), FX: keyOf("setup.market.fx") };

/** The period a built-in source holds: the earliest first and latest last over its relations (dates are ISO strings, so they order as text). */
function heldPeriod(source: BuiltinSourceState): string {
  const firsts = source.relations.map(r => r.first).filter((d): d is string => !!d).sort();
  const lasts = source.relations.map(r => r.last).filter((d): d is string => !!d).sort();
  if (firsts.length > 0 && lasts.length > 0) return say("setup.held.range", { first: firsts[0], last: lasts[lasts.length - 1] });
  const kept = source.series.filter(x => x.kept).length;
  if (kept > 0) return say("setup.held.files", { kept, total: source.series.length });
  return source.holds ? say("setup.held.yes") : say("setup.held.no");
}

/** The sources the app reads by itself (data only, no account): listed beside the providers, which are the other way data arrives. */
function BuiltinSources({ sources }: { sources?: BuiltinSourceState[] }) {
  const t = useT();
  if (!sources || sources.length === 0) return null;
  return <details className="builtin-sources">
    <summary>{t("setup.src.title")} <strong>{sources.length}</strong>{t("setup.src.count", { n: sources.filter(s => s.holds).length })}</summary>
    <ul aria-label={t("setup.src.title")}>{sources.map(s => <li key={s.id}>
      <span>{s.name}</span>
      <small className="muted">{[s.markets.map(m => MARKET_WORD[m] ? t(MARKET_WORD[m]) : m).join(t("setup.sep")), s.needs_key ? t("setup.src.needsKey") : t("setup.src.noKey"), s.arrival === "FETCHED" ? t("setup.src.fetched") : t("setup.src.file"), heldPeriod(s)].join(t("setup.sep"))}</small>
    </li>)}</ul>
  </details>;
}

export default function Setup({ demoEnded }: { demoEnded?: () => void }) {
  const t = useT();
  const [snapshot, setSnapshot] = useState<Snapshot>();
  // The crypto part shows under the same condition as the /crypto menu (unlocks.ts): shut where nothing brings crypto data (the 12/20 build).
  const { crypto } = useDataKinds();
  const [loadError, setLoadError] = useState("");
  const [message, setMessage] = useState("");
  const [providerFocus, setProviderFocus] = useState<string>();
  const [modal, setModal] = useState<"settings" | "notify" | "report" | "mcp" | "providers" | Exclude<Source, "fred">>();
  const [notify, setNotify] = useState<NotifyState>();
  const loadNotify = () => notifyApi.state().then(setNotify, () => {});
  useEffect(() => { void loadNotify(); }, []);
  const [providers, setProviders] = useState<ProviderList>();
  const [providerError, setProviderError] = useState("");
  const loadProviders = () => providerApi.list().then(list => { setProviders(list); setProviderError(""); }, e => setProviderError(e instanceof Error ? e.message : String(e)));
  useEffect(() => { void loadProviders(); }, []);
  const opener = useRef<HTMLElement | null>(null);
  async function load() {
    try {
      setSnapshot(await setupApi.snapshot());
      setLoadError("");
    } catch (error) {
      setLoadError(error instanceof Error ? error.message : String(error));
    }
  }
  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      await load();
      if (alive) timer = setTimeout(() => void poll(), POLL_MS);
    }
    void poll();
    return () => { alive = false; clearTimeout(timer); };
  }, []);
  // `/setup#setup-providers` (a link from another screen) shows that part once the page has loaded.
  const jumped = useRef(false);
  useEffect(() => {
    if (!snapshot || jumped.current) return;
    jumped.current = true;
    const id = decodeURIComponent(location.hash.slice(1));
    if (id) document.getElementById(id)?.scrollIntoView();
  }, [snapshot]);
  function open(id: "settings" | "notify" | "report" | "mcp" | "providers" | Exclude<Source, "fred">) {
    opener.current = document.activeElement as HTMLElement | null;
    setMessage("");
    setModal(id);
  }
  if (!snapshot)
    return <section className="setup-page"><h1>{t("setup.title")}</h1>{loadError ? <p role="alert">{loadError}</p> : <p role="status">{t("setup.loading")}</p>}</section>;
  const tasksOf = (source: Source) => snapshot.tasks.filter(t => t.source === source);
  const settings = snapshot.settings;
  return (
    <div className="setup-page">
      <div>
        <h1>{t("setup.title")}</h1>
      </div>
      <nav className="setup-toc" aria-label={t("setup.toc.label")}>
        <a href="#setup-basics">{t("setup.toc.basics")}</a><a href="#setup-data">{t("setup.toc.data")}</a><a href="#setup-fx-follow">{t("setup.toc.fxFollow")}</a><a href="#setup-fx-ticks">{t("setup.toc.fxTicks")}</a>{snapshot.fx_synthetic && <a href="#setup-fx-synthetic">{t("setup.toc.fxSynthetic")}</a>}{crypto && <><a href="#setup-crypto-follow">{t("setup.toc.cryptoFollow")}</a><a href="#setup-crypto-ticks">{t("setup.toc.cryptoTicks")}</a></>}<a href="#setup-notify">{t("setup.toc.notify")}</a><a href="#setup-providers">{t("setup.toc.providers")}</a><a href="#setup-ai">{t("setup.toc.ai")}</a><a href="#setup-update">{t("setup.toc.update")}</a><a href="#setup-legal">{t("setup.toc.legal")}</a>
      </nav>
      <LanguageChoice />
      {snapshot.demo && <DemoSwitch snapshot={snapshot} changed={async () => { await load(); demoEnded?.(); }} />}
      <section className="setup-basics" id="setup-basics" aria-label={t("setup.toc.basics")}>
        <div>
          <span>{t("setup.basic.budget")} <strong>{settings ? `¥${num(settings.target_gross_budget_jpy)}` : t("setup.unset")}</strong></span>
          <span>{t("setup.basic.lots")} <strong>{settings ? settings.minimum_purchasable_lots : t("setup.unset")}</strong></span>
          <span>{t("setup.basic.follow")} <strong>{settings?.budget_follows_cash ? t("setup.basic.followCash") : t("setup.basic.fixed")}</strong></span>
          <span>{t("setup.basic.tax")} <strong>{settings?.withholding_tax ?? true ? t("setup.basic.taxOn") : t("setup.basic.taxOff")}</strong></span>
          <details className="strategy-field-note"><summary>{t("setup.note")}</summary><small className="muted">{t("setup.basic.note")}</small></details>
        </div>
        <button className="secondary" onClick={() => open("settings")}>{t("setup.change")}</button>
      </section>
      {loadError && <p role="alert">{t("setup.stale")}{loadError}</p>}
      <section id="setup-data" aria-label={t("setup.data.label")}>
        <h2>{t("setup.toc.data")}</h2>
        <div className="asset-scroll" role="region" aria-label={t("setup.data.list")} tabIndex={0}>
          <table className="asset-table">
            <thead><tr><th>{t("setup.data.label")}</th><th>{t("setup.data.source")}</th><th>{t("setup.data.period")}</th><th>{t("setup.data.fetch")}</th><th>{t("setup.data.action")}</th></tr></thead>
            <tbody>
              {targets.map(target => {
                const tasks = tasksOf(target.id);
                const latest = tasks.find(active) ?? tasks[0];
                const coverage = target.id === "jquants" ? snapshot.jquants.coverage : snapshot.boj.coverage;
                return (
                  <tr key={target.id}>
                    <th scope="row" data-label={t("setup.data.label")}>{t(target.title)}</th>
                    <td data-label={t("setup.data.source")}>{snapshot.showcase ? <>{t("setup.data.synthetic")}<small>{t("setup.data.forFilming")}</small></> : <>{target.provider ?? t("setup.provider.boj")}<small>{target.id === "boj" ? t("setup.data.noKey") : snapshot.jquants.credential === "CONFIGURED" ? t("setup.data.configured") : snapshot.jquants.credential === "NOT_PRIVATE" ? t("setup.data.notPrivate") : t("setup.data.needsKey")}</small></>}</td>
                    <td data-label={t("setup.data.period")}>
                      {coverage ? <>{coverage.first}<br />{t("setup.range.to")} {coverage.last}</> : snapshot.data_plane_format_outdated ? t("setup.data.outdated") : snapshot.data_key_missing && target.id === "jquants" ? t("setup.data.keyMissing") : t("setup.data.notFetched")}
                      {snapshot.jquants.coverage && target.id === "jquants" && <small>{t("setup.data.instruments", { n: num(snapshot.jquants.coverage.instruments) })}</small>}
                    </td>
                    <td data-label={t("setup.data.fetch")}>
                      {taskStatus(latest)}
                      <small>{t("setup.data.lastFetched", { at: coverage?.fetched_at ? jst(coverage.fetched_at) : t("setup.none") })}</small>
                      {target.id === "jquants" && <small>{t("setup.data.daily", { state: snapshot.jquants.daily.enabled ? t("setup.data.dailyOn", { hour: snapshot.jquants.daily_hour_jst }) : t("setup.data.dailyOff") })}</small>}
                      {target.id === "boj" && <small>{t("setup.data.daily", { state: snapshot.jquants.daily.enabled ? t("setup.data.dailyWithJp") : t("setup.data.dailyOffWithJp") })}</small>}
                      {latest?.state === "RUNNING" && <TaskProgress task={latest} label={t("setup.data.progress", { title: t(target.title) })} />}
                    </td>
                    <td data-label={t("setup.data.action")}><button className="secondary" aria-label={t("setup.data.settingsOf", { title: t(target.title) })} onClick={() => open(target.id)}>{t("setup.settings")}</button></td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </section>
      <FxFollowPanel />
      <FxKeepOverview />
      <FxTicksPanel />
      <FxSyntheticPanel snapshot={snapshot} changed={load} />
      {crypto && <FxFollowPanel kind="crypto" />}
      {crypto && <CryptoTicksPanel />}
      <section className="setup-basics" id="setup-notify" aria-label={t("setup.toc.notify")}>
        <div>
          <span>{t("setup.notify.title")} <strong>{t("setup.notify.states", { line: notifyStateLabel(notify?.line), mail: notifyStateLabel(notify?.mail) })}</strong></span>
          <small className="muted">{t("setup.notify.hint")}</small>
        </div>
        <div className="setup-actions">
          <button className="secondary" onClick={() => open("report")}>{t("setup.notify.report")}</button>
          <button className="secondary" onClick={() => open("notify")}>{t("setup.settings")}</button>
        </div>
      </section>
      <section className="setup-basics" id="setup-providers" aria-label={t("setup.toc.providers")}>
        <div>
          {providers ? (() => {
            const n = providerCounts(providers.providers);
            return <>
              <span>{t("setup.prov.placed")} <strong>{n.total}</strong></span>
              {n.total > 0 && <span>{t("setup.prov.counts", { approved: n.approved, unapproved: n.unapproved, up: n.up })}{n.attention > 0 && <strong> {t("setup.prov.attention", { n: n.attention })}</strong>}</span>}
              {n.total === 0 && <small className="muted">{t("setup.prov.none")}</small>}
              {n.next.length > 0 && <ul className="provider-next" aria-label={t("setup.prov.next")}>{n.next.map(x => <li key={x.name}>
                <span>{x.name}: {x.line}</span> <button type="button" className="link" onClick={() => { setProviderFocus(x.name); open("providers"); }}>{t("setup.prov.open", { name: x.name })}</button>
              </li>)}</ul>}
            </>;
          })() : !providerError && <span>{t("setup.toc.providers")} <strong>{t("setup.loading")}</strong></span>}
          <small className="muted">{t("setup.prov.hint")}</small>
          <BuiltinSources sources={snapshot?.sources} />
          <LockedScreens />
          {providerError && <p role="alert">{t("setup.prov.error")}{providerError}</p>}
        </div>
        <button className="secondary" onClick={() => { setProviderFocus(undefined); open("providers"); }}>{t("setup.prov.see")}</button>
      </section>
      <section className="setup-basics" id="setup-ai" aria-label={t("setup.ai.label")}>
        <div>
          <span>{t("setup.ai.title")}</span>
          <small className="muted">{t("setup.ai.hint")}</small>
        </div>
        <button className="secondary" onClick={() => open("mcp")}>{t("setup.ai.see")}</button>
      </section>
      <EarlierHomes />
      <UpdatesSection />
      <LegalSection />
      <p role="status">{message}</p>
      {modal && (
        <Modal
          title={modal === "settings" ? t("setup.modal.settings") : modal === "notify" ? t("setup.modal.notify") : modal === "report" ? t("setup.modal.report") : modal === "mcp" ? t("setup.ai.title") : modal === "providers" ? t("setup.toc.providers") : t("setup.modal.target", { title: t(targets.find(x => x.id === modal)!.title) })}
          opener={opener.current}
          close={() => { setModal(undefined); if (modal === "providers") void loadProviders(); }}
        >
          {modal === "settings" && (
            <SettingsForm
              initial={settings}
              cancel={() => setModal(undefined)}
              saved={async text => { await load(); setModal(undefined); setMessage(text); }}
            />
          )}
          {modal === "mcp" && <McpPanel />}
          {modal === "providers" && <Providers changed={setProviders} initial={providerFocus} />}
          {modal === "report" && <LatestReport />}
          {modal === "notify" && <NotifyPanel changed={() => void loadNotify()} />}
          {modal === "jquants" && <AcquisitionPanel jquants={snapshot.jquants} tasks={tasksOf("jquants")} changed={load} keyMissing={snapshot.data_key_missing === true} />}
          {modal === "boj" && <BojAcquisitionPanel boj={snapshot.boj} daily={snapshot.jquants.daily} tasks={tasksOf("boj")} changed={load} keyMissing={snapshot.data_key_missing === true} />}
        </Modal>
      )}
    </div>
  );
}
