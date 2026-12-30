import { useEffect, useRef, useState } from "react";
import { ApiError, fxViewApi, qqlApi, type FxRules, type FxWatchRow, type SavedResult } from "./api";
import { MADE_UP_PAIR, PICK_KEY, assetOfPair, isCryptoAsset, pairOfAsset } from "./fxViewLogic";
import { FxTrial } from "./QqlResult";
import { FxVaryRunner } from "./FxVaryRunner";
import { cryptoCosts, timeText, type Change, type Described } from "./fxVaryRun";
import { HOURS_EXAMPLES, exampleFor, hoursText, readHours, type FxHours } from "./fxHours";
import type { TrialAsk, TrialConditions } from "./screenBridge";
import { Term } from "./Term";
import { t, useLang } from "./i18n";
import { tn } from "./i18n/nodes";
import { useSynthetic } from "./showcase";

/** An FX Strategy's script starts with `market(fx, …)` (strategy.md 2.2b); comments and blank lines may come before it. */
export function isFxScript(script: string): boolean {
  const first = script.split("\n").map(l => l.replace(/#.*$/, "").trim()).find(l => l !== "");
  return /^market\s*\(\s*fx\b/.test(first ?? "");
}

/** The FX script a new Strategy starts from: one pair and one frame, a buy and a sale with their exits (the design's example). */
export const FX_TEMPLATE = `market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)

fast = ema(m.close, 12, start=first)
slow = ema(m.close, 26, start=first)

entry(fast > slow & m.hour == 9)
exit(fast < slow)
stop_loss(0.002)
take_profit(0.004)
max_bars(48)

entry(fast < slow & m.hour == 9, side = short)
stop_loss(0.002, side = short)
take_profit(0.004, side = short)
`;

/** The crypto example (BTC/JPY 1-hour bars, qql.md 2.9a): a buy only, as a carried position pays its carry either way. */
export const CRYPTO_TEMPLATE = `market(fx, asset = gmo.crypto.btcjpy.m1, frame = h1)

fast = ema(m.close, 12, start=first)
slow = ema(m.close, 48, start=first)

entry(fast > slow)
exit(fast < slow)
stop_loss(0.02)
take_profit(0.04)
max_bars(72)
`;

const isoDay = (d: Date) => new Date(d.getTime() + 9 * 3_600_000).toISOString().slice(0, 10);
/** The period's default start: a year before today. */
const yearAgo = () => { const d = new Date(); d.setFullYear(d.getFullYear() - 1); return isoDay(d); };

/** The trial on the demo (合成データ) has no FX bars to read (the Service's words named QQL and a code). */
/** What a trial on the synthetic data says, when the Service gives no words of its own. */
const pairText = (pair: string) => pair === MADE_UP_PAIR ? t("fxt.pairMadeUp") : pair.replace("_", "/");

/** The crypto symbols' trial asks for its two costs (qql.md 2.9a): neither has a default, as the query has none. */
export function cryptoCostsWhy(spread: string, carry: string): string | undefined {
  const s = Number(spread), c = Number(carry);
  return spread.trim() === "" || !Number.isFinite(s) || s < 0 || s >= 10000 ? t("fxt.why.cryptoSpread")
    : carry.trim() === "" || !Number.isFinite(c) || c < 0 || c > 100 ? t("fxt.why.cryptoCarry")
    : undefined;
}

/** The typed hours of the trial (its first entry range only, as the screen types one). */
const ownOf = (h: FxHours) => ({ start: h.entry_jst?.[0]?.[0] ?? "09:00", end: h.entry_jst?.[0]?.[1] ?? "05:30", flat: h.flat_jst ?? "" });

/** The pairs this Strategy is bound to on the FX screen (any version), each with the version bound and whether its signal is on. */
export function FxBindings({ strategyId }: { strategyId: string }) {
  useLang();
  const [rows, setRows] = useState<[string, FxWatchRow][]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    fxViewApi.watch().then(r => { if (live) setRows(Object.entries(r.pairs).flatMap(([pair, of]) => of.bindings.filter(w => w.strategy.id === strategyId).map((w): [string, FxWatchRow] => [pair, w])).sort(([a], [b]) => a.localeCompare(b))); },
      e => { if (live) setError(e instanceof ApiError ? e.message : String(e)); });
    return () => { live = false; };
  }, [strategyId]);
  if (error) return <p role="alert">{t("fxt.bind.error", { error })}</p>;
  if (!rows) return null;
  return <p className="fx-bindings">{rows.length === 0 ? t("fxt.bind.none")
    : t("fxt.bind.list", { pairs: rows.map(([p, w]) => t("fxt.bind.row", { pair: pairText(p), version: w.strategy.version, signal: w.signal ? t("fxt.bind.on") : t("fxt.bind.off") })).join(t("fxt.bind.sep")) })}</p>;
}

/**
 * The trial of an FX Strategy (QQL fx_trial): the saved version by its id, or the rules the analysis read from the script being edited.
 * The period and the slippage are the query's own conditions (not saved with the Strategy); the result is drawn as on its page,
 * with the days' bars and trades, and a link to that page.
 */
/** The hours with each time written over by its new value (値を振る's 規則に戻す; the values are minutes since midnight, JST). */
export function hoursAfter(hours: FxHours, times: Change[]): FxHours {
  const put = (t: string) => { const c = times.find(x => x.text === t); return c ? timeText(Math.round(c.value)) : t; };
  return { ...(hours.entry_jst ? { entry_jst: hours.entry_jst.map(([a, b]) => [put(a), put(b)] as [string, string]) } : {}), ...(hours.flat_jst ? { flat_jst: put(hours.flat_jst) } : {}) };
}

/** The pending write-back of 値を振る from a Strategy's page to its edit page (sessionStorage, read once by the edit). */
export const VARY_APPLY_KEY = "qrp.varyApply/";
/** 規則に戻す from a Strategy's page to its edit screen: an FX rule's numbers (and times), or a stock Strategy's `$name` values. */
export type VaryApply = { from: number; numbers: Change[]; hours?: FxHours; parameters?: Record<string, number> };

export function FxTrialRunner({ strategy, pairless, rules, varyRules, blocked, runAsk, ask, onConditions, onApply, startHours, described, onShown, onBlocked, onGuide }: {
  strategy?: { id: string; version: number }; rules?: FxRules | null; blocked?: string; runAsk?: number;
  /** The saved version's rules as the analysis read them, for 値を振る (a vary writes the rules into the query). */
  varyRules?: FxRules | null;
  /** The saved version names no pair (its `market(fx, frame = …)`): the trial asks which pair to try it on. */
  pairless?: boolean;
  /** The AI's screen_trial: fills the conditions, then runs once they are on the screen. */
  ask?: TrialAsk;
  /** Told the conditions as they change (what the AI is told the screen holds). */
  onConditions?: (conditions: TrialConditions) => void;
  /** 値を振る's 規則に戻す: the numbers to write into the script, and the hours after the times were written over (already on this screen). */
  /** Answers what was written for each (by `$名前` or the number as written) where the caller writes it at once. */
  onApply?: (numbers: Change[], hours?: FxHours) => Record<string, string> | void;
  /** The hours to open with (a write-back carried from the Strategy's page). */
  startHours?: FxHours;
  /** The script's `$名前: 数` and `@comment` (the analysis), for 値を振る to say what each number is. */
  described?: Described;
  /** Told what the trial shows (its figures, or why the last run failed), for the AI's screen view: `stale` once the conditions moved. */
  onShown?: (view: Record<string, unknown> | undefined) => void;
  /** Told why the trial cannot run now (the line beside its button), for the AI's run_trial to answer at once. */
  onBlocked?: (why: string | undefined) => void;
  /** Told, after 試算する at the bottom bar was pressed while the trial cannot run, why (the line beside its button); undefined once it can. The bar says it beside the button. */
  onGuide?: (why: string | undefined) => void;
}) {
  const [from, setFrom] = useState(yearAgo);
  const [to, setTo] = useState(() => isoDay(new Date()));
  useLang();
  // The end of the period is not read (the first day after it): what the trial reads is the bars up to the day before it.
  const lastDay = /^\d{4}-\d{2}-\d{2}$/.test(to) ? new Date(Date.parse(`${to}T00:00:00Z`) - 86_400_000).toISOString().slice(0, 10) : undefined;
  const [slippage, setSlippage] = useState("0");
  // A crypto symbol's assumed spread and carry: empty until typed (the result depends on both; nothing is assumed for the person).
  const [spread, setSpread] = useState("");
  const [carry, setCarry] = useState("");
  // The hours it runs in: none (any hour), an example, or typed.
  const [hoursKey, setHoursKey] = useState(startHours?.entry_jst?.length ? "own" : "");
  const [own, setOwn] = useState(() => startHours?.entry_jst?.length ? ownOf(startHours) : { start: "09:00", end: "05:30", flat: "05:30" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [result, setResult] = useState<SavedResult & { run_page?: string }>();
  const synthetic = useSynthetic();
  const asked = useRef(runAsk);
  const bps = Number(slippage);
  // A Strategy without a pair is tried on a pair picked here: the pairs with bars, the one last opened on the FX screen first.
  const anyPair = strategy ? pairless === true : rules?.asset === null;
  const [pairs, setPairs] = useState<string[]>();
  const [pair, setPair] = useState("");
  useEffect(() => {
    if (!anyPair || pairs) return;
    let live = true;
    fxViewApi.pairs().then(r => {
      if (!live) return;
      // The made-up pair (DIG/JPY) is tried too, last (one trial, kept nowhere: runtime.md 1.6.2).
      const held = r.pairs.filter(p => p.held || p.synthetic).map(p => p.pair);
      let last: string | undefined;
      try { last = localStorage.getItem(PICK_KEY) ?? undefined; } catch { last = undefined; }
      setPairs(held);
      setPair(p => p || (last && held.includes(last) ? last : held[0] ?? ""));
    }, e => { if (live) setError(e instanceof ApiError ? e.message : String(e)); });
    return () => { live = false; };
  }, [anyPair]);
  // The asset tried: the pair picked, or the one the script names. A crypto symbol's trial carries its two costs.
  const trialAsset = anyPair ? (pair ? assetOfPair(pair) : undefined) : (varyRules ?? rules)?.asset ?? undefined;
  const crypto = isCryptoAsset(trialAsset);
  const madeUp = trialAsset === assetOfPair(MADE_UP_PAIR);
  // The days the pair tried has bars (検証 2026-12-23: the year opened by default over about 30 days of bars): said beside
  // the period, and the period starts there while it has not been written by hand (or by the AI) and the bars start later.
  const [heldDays, setHeldDays] = useState<{ pair: string; first: string; last: string }>();
  const periodWritten = useRef(false);
  const heldPair = !trialAsset || crypto ? undefined : madeUp ? MADE_UP_PAIR : pairOfAsset(trialAsset);
  useEffect(() => {
    // A pair changed while the period is not written: its start is decided again from the default (a year back), not kept from the last pair.
    if (!periodWritten.current) setFrom(yearAgo());
    if (!heldPair) return;
    let live = true;
    fxViewApi.pairs().then(r => {
      const held = r?.pairs?.find(p => p.pair === heldPair)?.held;
      if (!live || !held || !Number.isFinite(held.first_day) || !Number.isFinite(held.last_day)) return;
      const first = isoDay(new Date(held.first_day)), last = isoDay(new Date(held.last_day));
      setHeldDays({ pair: heldPair, first, last });
      if (!periodWritten.current) { const start = yearAgo(); setFrom(start < first ? first : start); }
    }, () => {});
    return () => { live = false; };
  }, [heldPair]);
  const costs = crypto ? cryptoCosts({ spread_bps: Number(spread), carry_bps_per_day: Number(carry) }) : {};
  const hoursRead: FxHours | string | undefined = hoursKey === "" ? undefined : hoursKey === "own" ? readHours(own.start, own.end, own.flat)
    : HOURS_EXAMPLES.find(x => x.key === hoursKey)?.hours;
  // The hours the script writes (`hours(…)`) are the trial's: shown, not picked here, and not written again into a query that
  // names the saved Strategy (the Service refuses other hours there). Rules sent as they are carry them in the query.
  const scriptHours = (varyRules ?? rules)?.hours ?? undefined;
  const hours = scriptHours ?? (typeof hoursRead === "object" ? hoursRead : undefined);
  const why = blocked ?? (!strategy && !rules ? t("strat.blocked.expr") : anyPair && pairs?.length === 0 ? t("fxt.why.pairs")
    : anyPair && !pair ? t("fxt.why.pick") : !from || !to ? t("fxt.why.period") : from >= to ? t("fxt.why.order")
    : slippage.trim() === "" || !Number.isFinite(bps) || bps < 0 || bps > 1000 ? t("fxt.why.slippage")
    // The synthetic data has no crypto bars (the Service would answer that it has none).
    : crypto && synthetic ? t("fxt.why.demoCrypto")
    : crypto && cryptoCostsWhy(spread, carry) ? cryptoCostsWhy(spread, carry)
    : !scriptHours && typeof hoursRead === "string" ? hoursRead : undefined);
  // The field that `why` is about (the first one it names), for the bottom bar's 試算する to take the focus to.
  const whyField = blocked || (!strategy && !rules) ? undefined : anyPair && pairs?.length === 0 ? undefined : anyPair && !pair ? "pair"
    : !from || !to || from >= to ? "period" : slippage.trim() === "" || !Number.isFinite(bps) || bps < 0 || bps > 1000 ? "slippage"
    : crypto && synthetic ? undefined : crypto && cryptoCostsWhy(spread, carry) ? "costs" : !scriptHours && typeof hoursRead === "string" ? "hours" : undefined;
  const queryNow = () => strategy
    ? { kind: "fx_trial", strategy, ...(anyPair ? { asset: assetOfPair(pair) } : {}), from, to, slippage_bps: bps, ...costs, ...(hours && !scriptHours ? { hours } : {}) }
    : { kind: "fx_trial", asset: rules?.asset ?? assetOfPair(pair), frame: rules?.frame, let: rules?.let, long: rules?.long, short: rules?.short, from, to, slippage_bps: bps, ...costs, ...(hours ? { hours } : {}) };
  // What the shown result (or failure) was run with: the AI is told it is stale once the conditions or the rules moved on.
  const [ran, setRan] = useState<{ key: string; from: string; to: string; failed?: string }>();
  async function run() {
    if (why) return;
    setBusy(true);
    setError(undefined);
    const query = queryNow();
    const key = JSON.stringify(query);
    try {
      const answer = await qqlApi.runQuery(query);
      const { run_id, query_id, query: written, code, elapsed_ms, result_digest, run_page, ...rest } = answer;
      setResult({ at: new Date().toISOString(), caller: "screen", run_id, query_id, query: written, code, elapsed_ms, result_digest, result: rest, series_runs: 0, run_page });
      setRan({ key, from, to });
    } catch (e) {
      const message = e instanceof ApiError && e.code === "DEMO_ACTIVE" ? (crypto ? t("fxt.why.demoCrypto") : t("fxt.why.demoFx")) : e instanceof ApiError ? e.message : String(e);
      setError(message);
      setRan({ key, from, to, failed: message });
    } finally { setBusy(false); }
  }
  const stale = ran !== undefined && ran.key !== JSON.stringify(queryNow());
  useEffect(() => {
    if (!onShown) return;
    if (!ran) { onShown(undefined); return; }
    if (ran.failed) { onShown({ from: ran.from, to: ran.to, error: ran.failed, stale }); return; }
    const r = result?.result as { pair?: string; frame?: string; total_rows?: number; bars_in_period?: number; summary?: unknown } | undefined;
    onShown({ ran_at: result?.at, from: ran.from, to: ran.to, stale, pair: r?.pair, frame: r?.frame, trades: r?.total_rows, bars_in_period: r?.bars_in_period,
      figures: r?.summary, ...(result?.run_page ? { page_url: result.run_page } : {}), ...(demoOf(result) ? { data_is: "synthetic", kept: false } : {}) });
  }, [ran, result, stale]);
  useEffect(() => { onBlocked?.(why); }, [why]);
  useEffect(() => { onConditions?.({ from, to, ...(Number.isFinite(bps) && slippage.trim() !== "" ? { slippage_bps: bps } : {}) }); }, [from, to, slippage]);
  // The AI's request: the conditions first, then a run on the next render (when `why` reads them).
  const [askRun, setAskRun] = useState(0);
  const lastAsk = useRef(ask?.n);
  useEffect(() => {
    if (!ask || ask.n === lastAsk.current) return;
    lastAsk.current = ask.n;
    periodWritten.current = true;
    setFrom(ask.from);
    setTo(ask.to);
    if (ask.slippage_bps !== undefined) setSlippage(String(ask.slippage_bps));
    setAskRun(n => n + 1);
  }, [ask]);
  useEffect(() => { if (askRun) void run(); }, [askRun]);
  // The save bar's 試算する asks for a run.
  // A press while the trial cannot run does not run it (and keeps nothing for later): the field it is about takes the focus, and the
  // bar says why beside the button (the line in this section can be out of sight, in the strip at the bottom of a narrow screen).
  const [guided, setGuided] = useState(false);
  useEffect(() => { if (!why) setGuided(false); }, [why]);
  useEffect(() => { onGuide?.(guided ? why : undefined); }, [guided, why]);
  useEffect(() => {
    if (runAsk === undefined || runAsk === asked.current) return;
    asked.current = runAsk;
    if (why && !blocked && (strategy || rules)) {
      setGuided(true);
      const field = whyField;
      // After the bar's own jump to this section (it scrolls the section to the top in the next frame).
      if (field) requestAnimationFrame(() => {
        const found = Array.from(document.querySelectorAll<HTMLElement>(`.fx-trial-runner [data-fx-trial-field="${field}"]`));
        const target = found.find(el => el instanceof HTMLInputElement && el.value.trim() === "") ?? found[0];
        if (!target) return;
        target.focus();
        target.scrollIntoView({ block: "center" });
      });
      return;
    }
    setGuided(false);
    void run();
  }, [runAsk]);
  // Hours carried from the Strategy's page arrive after the first render of the edit page.
  const startKey = JSON.stringify(startHours ?? null);
  useEffect(() => { if (startHours?.entry_jst?.length) { setHoursKey("own"); setOwn(ownOf(startHours)); } }, [startKey]);
  // The rules 値を振る reads: the last ones read, so a script being read again (after a write-back) keeps its runs on the screen.
  const lastRules = useRef<FxRules | undefined>(undefined);
  if (varyRules ?? rules) lastRules.current = (varyRules ?? rules)!;
  const varying = varyRules ?? rules ?? lastRules.current;
  // 規則に戻す: the times go into this trial's hours (typed), the numbers to the script (the caller's).
  function apply(numbers: Change[], times: Change[]) {
    const after = times.length && hours ? hoursAfter(hours, times) : undefined;
    if (after?.entry_jst?.length) { setHoursKey("own"); setOwn(ownOf(after)); }
    return onApply?.(numbers, after);
  }
  return <section className="fx-trial-runner" aria-label={t("fxt.aria")}>
    <div className="fx-trial-conditions">
      {anyPair && <label>{t("fxt.pair")}<select aria-label={t("fxt.pair")} data-fx-trial-field="pair" value={pair} onChange={e => setPair(e.target.value)}>
        {(pairs ?? []).map(p => <option key={p} value={p}>{pairText(p)}</option>)}
      </select></label>}
      <label>{t("fxt.from")}<input type="date" aria-label={t("fxt.from")} data-fx-trial-field="period" data-period-from="" value={from} onChange={e => { periodWritten.current = true; setFrom(e.target.value); }} /></label>
      <label>{t("fxt.toLabel")}<input type="date" aria-label={t("fxt.toAria")} data-fx-trial-field="period" value={to} onChange={e => { periodWritten.current = true; setTo(e.target.value); }} /></label>
      {lastDay && <p className="muted fx-trial-end">{t("fxt.periodEnd", { day: lastDay })}</p>}
      {heldDays && heldDays.pair === heldPair && <p className="muted fx-trial-held">{t("fxt.held", { pair: pairText(heldDays.pair), first: heldDays.first, last: heldDays.last })}</p>}
      <label>{tn("fxt.slippage", { term: <Term name="スリッページ" />, input: <input type="number" inputMode="decimal" min={0} max={1000} step="0.1" aria-label={t("fxt.slippageAria")} data-fx-trial-field="slippage" value={slippage} onChange={e => setSlippage(e.target.value)} /> })}</label>
      {crypto && <>
        <label>{t("fxt.spread")}<input type="number" inputMode="decimal" min={0} max={9999} step="0.1" aria-label={t("fxt.spreadAria")} data-fx-trial-field="costs" placeholder={t("fxt.eg10")} value={spread} onChange={e => setSpread(e.target.value)} /></label>
        <label>{t("fxt.carry")}<input type="number" inputMode="decimal" min={0} max={100} step="0.1" aria-label={t("fxt.carry")} placeholder={t("fxt.eg4")} value={carry} onChange={e => setCarry(e.target.value)} /></label>
      </>}
      {scriptHours ? <span className="fx-hours-script">{t("fxt.hours.script")}</span> : <label>{t("fxt.hours.label")}<select aria-label={t("fxt.hours.label")} data-fx-trial-field="hours" value={hoursKey} onChange={e => setHoursKey(e.target.value)}>
        <option value="">{t("fxt.hours.any")}</option>
        {HOURS_EXAMPLES.map(x => <option key={x.key} value={x.key}>{t(x.label)}</option>)}
        <option value="own">{t("fxt.hours.own")}</option>
      </select></label>}
      {!scriptHours && hoursKey === "own" && <span className="fx-hours-own">
        {tn("fxt.own.line", {
          start: <input type="text" inputMode="numeric" aria-label={t("fxt.own.startAria")} data-fx-trial-field="hours" value={own.start} onChange={e => { const value = e.target.value; setOwn(o => ({ ...o, start: value })); }} />,
          end: <input type="text" inputMode="numeric" aria-label={t("fxt.own.endAria")} value={own.end} onChange={e => { const value = e.target.value; setOwn(o => ({ ...o, end: value })); }} />,
          flat: <input type="text" inputMode="numeric" aria-label={t("fxt.own.flatAria")} placeholder={t("fxt.own.none")} value={own.flat} onChange={e => { const value = e.target.value; setOwn(o => ({ ...o, flat: value })); }} />,
        })}
      </span>}
      <button type="button" disabled={Boolean(why) || busy} onClick={() => void run()}>{busy ? t("trial.running") : t("trial.run")}</button>
    </div>
    {hours && <p className="muted">{t("fxt.hours.line", { text: hoursText(hours) })}{!scriptHours && hoursKey !== "own" && exampleFor((anyPair ? pair : (varyRules ?? rules)?.asset) ?? "").key !== hoursKey ? t("fxt.hours.example", { label: t(exampleFor((anyPair ? pair : (varyRules ?? rules)?.asset) ?? "").label) }) : ""}</p>}
    {crypto
      ? <p className="muted">{tn("fxt.note.crypto", { term: <Term name="BID・ASK" /> })}</p>
      : <p className="muted">{tn("fxt.note.fx", { term: <Term name="BID・ASK" /> })}</p>}
    {why && !busy && <p role="status" className="strategy-blocked">{why}</p>}
    {error && <p role="alert">{error}</p>}
    {varying && <FxVaryRunner rules={varying} blocked={why} onApply={apply} described={described} strategy={varyRules && strategy ? strategy : undefined}
      conditions={why ? undefined : { asset: varying.asset ?? assetOfPair(pair), from, to, slippage_bps: bps, ...costs, hours, ...(scriptHours ? { hoursFixed: true } : {}) }} />}
    {result && <div className="qql-page fx-trial-result">
      {demoOf(result) && <p role="note" className="fx-trial-demo">{demoOf(result)!.note || t("fxt.demoTrial")}</p>}
      {result.run_page && <p><a href={result.run_page}>{t("fxt.resultLink")}</a></p>}
      <FxTrial saved={result} />
    </div>}
  </section>;
}

/** A trial answered on the synthetic data (its `demo`, 2026-12-19): no run id, no page, kept nowhere. */
function demoOf(saved: SavedResult | undefined): { note?: string } | undefined {
  const demo = (saved?.result as { demo?: { synthetic?: boolean; note?: string } } | undefined)?.demo;
  return demo?.synthetic ? demo : undefined;
}
