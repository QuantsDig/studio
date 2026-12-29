import { useEffect, useRef, useState } from "react";
import { ApiError, qqlApi, strategyApi, type InstrumentsLine, type Parameter, type StrategySource } from "./api";
import { metricName } from "./FxVaryTerrain";
import { InstrumentsSearch, PointsTable } from "./InstrumentsSearch";
import { isInstrumentsSearch, type InstrumentsSearchAnswer } from "./instrumentsSearchLogic";
import { ParameterName } from "./ParameterName";
import {
  AUTO_RUNS, MAX_NAMES, OPTIMIZE_BY, OWN_RUNS, holdMonthOf, holdWhy, mostPoints, movable, optimizeQuery, rangeOf, rangeWhy, topValues,
  type OptimizeConditions, type OptimizeTerms, type OptimizeWhat, type OwnRange,
} from "./stockOptimizeQuery";
import { t, useLang } from "./i18n";
import { localeOf, num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";
import { usePublicDemo } from "./publicDemo";
import { Term, TERM } from "./Term";

/** The time a run has taken, as m:ss. */
const clock = (ms: number) => { const s = Math.floor(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };
/** A time left, roughly: 約40秒, 約3分20秒. */
/** How long a run took as the person waited: from pressing the button to the answer (the Service's own time does not count the
 * first-day check before it, nor the way back), and never less than the Service says. */
export const finishedIn = (serviceMs: unknown, waitedMs: number) => Math.max(Number(serviceMs) || 0, waitedMs);
/** The time a run took, as the line says it: under a second is said so, not "0:00". */
export const finishedText = (ms: number) => ms < 1000 ? t("opt.finished.under") : t("opt.finished.at", { clock: clock(ms) });
export const about = (ms: number) => {
  const s = Math.max(0, Math.round(ms / 1000)), m = Math.floor(s / 60);
  return s < 60 ? t("opt.about.s", { s }) : s % 60 ? t("opt.about.ms", { m, s: s % 60 }) : t("opt.about.m", { m });
};
/** A large count in 万・億 (to 3 figures): 1.52億, 5,930万; in English 156M. */
export const large = (n: number) => {
  const three = (v: number) => num(Number(v.toPrecision(3)), { maximumFractionDigits: 2 });
  // English counts in thousands (K, M, B); Japanese in 万・億.
  if (localeOf() !== "ja-JP") return new Intl.NumberFormat(localeOf(), { notation: "compact", maximumSignificantDigits: 3 }).format(n);
  return n >= 1e8 ? t("opt.large.oku", { n: three(n / 1e8) }) : n >= 1e4 ? t("opt.large.man", { n: three(n / 1e4) }) : num(n);
};

/** What the stream has told of a run going (qql.md 2.8 途中経過). */
type Going = {
  job?: string | number;
  stages: { stage: number; points: number; instruments: number; sessions: number; evaluations: number }[];
  done: number; planned: number; running?: number; remaining?: number;
  /** When the last point line came (the time left counts down from it). */
  at?: number;
  points: Record<string, unknown>[];
};

/**
 * 値を振る（日本株）: the stock Strategy's numbers varied by one `instruments` query —
 * おまかせ (nothing chosen, the default), the numbers chosen (their ranges decided), or the ranges by hand — read against buying
 * at random on the same days (`expected`), with the places narrowed twice and the months kept back (`hold`, on by default). The
 * answer is read here and on its page. Nothing is saved to the Strategy.
 */
export function StockOptimize({ source, conditions, parameters, why: blocked, onApply }: {
  source: StrategySource | undefined;
  /** The trial's conditions now (undefined while one is missing). */
  conditions: OptimizeConditions | undefined;
  parameters: Parameter[];
  /** Why it cannot run now (the trial's conditions say), shown instead of running. */
  why?: string;
  /** 規則に戻す: a place's values by name, written into the script by the screen that has one. */
  onApply?: (values: Record<string, number>) => void;
}) {
  useLang();
  const numbers = movable(parameters);
  const publicDemo = usePublicDemo();
  const [what, setWhat] = useState<OptimizeWhat>("auto");
  const [names, setNames] = useState<string[]>([]);
  const [ranges, setRanges] = useState<Record<string, OwnRange>>({});
  const [runs, setRuns] = useState<number>(32);
  const [by, setBy] = useState<string>(OPTIMIZE_BY[0]);
  const [minTrades, setMinTrades] = useState("30");
  const [holding, setHolding] = useState(true);
  const [holdTyped, setHoldTyped] = useState<string>();
  const holdDefault = conditions ? holdMonthOf(conditions.from, conditions.to) : undefined;
  const hold = holdTyped ?? holdDefault ?? "";
  const [busy, setBusy] = useState<number>();
  const [now, setNow] = useState(Date.now());
  const [error, setError] = useState<string>();
  const [done, setDone] = useState<{ page: string; answer: unknown; query: unknown; ms: number }>();
  const [going, setGoing] = useState<Going>();
  const [stopping, setStopping] = useState(false);
  /** The start moved for the history the top of the ranges reads before it (the trial above does the same for its values). */
  const [moved, setMoved] = useState<{ was: string; now: string }>();
  const live = useRef(true);
  useEffect(() => () => { live.current = false; }, []);
  useEffect(() => {
    if (busy === undefined) return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [busy]);
  if (numbers.length === 0) return null;

  const valueOf = (n: string) => conditions?.parameters[n];
  const toggle = (p: Parameter, on: boolean) => {
    setNames(list => on ? [...list, p.name] : list.filter(x => x !== p.name));
    if (on && !ranges[p.name]) setRanges(r => ({ ...r, [p.name]: rangeOf(p, valueOf(p.name)) }));
  };
  const mins = Math.max(0, Math.floor(Number(minTrades)));
  const terms: OptimizeTerms = { what, names, ranges, runs, by, minTrades: mins, ...(holding && hold ? { hold } : {}) };
  const badRange = what === "own" ? names.map(n => ({ n, why: rangeWhy(numbers.find(p => p.name === n)!, ranges[n]) })).find(x => x.why) : undefined;
  const why = publicDemo ? t("vui.why.publicDemo") : blocked ?? (!source || !conditions ? t("opt.why.conditions")
    : what !== "auto" && names.length === 0 ? t("opt.why.tick")
    : badRange ? t("opt.why.range", { name: badRange.n, why: badRange.why ?? "" })
    : minTrades.trim() === "" || !Number.isFinite(Number(minTrades)) ? t("opt.why.minTrades")
    : holding ? (hold ? holdWhy(hold, conditions.from, conditions.to) : t("opt.why.hold")) : undefined);

  async function run() {
    if (why || !source || !conditions) return;
    const began = Date.now();
    setBusy(began);
    setNow(began);
    setError(undefined);
    setDone(undefined);
    setStopping(false);
    setMoved(undefined);
    setGoing({ stages: [], done: 0, planned: 0, points: [] });
    // The points as they end (qql.md 2.8 途中経過); the answer at the end is the same as without the stream.
    const told = (line: InstrumentsLine) => {
      if (!live.current) return;
      if (line.type === "start") setGoing(g => g && { ...g, job: line.job, planned: line.max_runs });
      else if (line.type === "stage") setGoing(g => g && { ...g, planned: line.planned_runs, stages: [...g.stages, line] });
      else if (line.type === "point") setGoing(g => g && { ...g, done: line.done, planned: line.planned_runs, running: line.running_ms, remaining: line.remaining_ms, at: Date.now(), points: [...g.points, line.point] });
    };
    try {
      // The top of a range can read further back than the start allows (a longer window): run from the first day the Service
      // accepts for those values, as the trial above moves its start, instead of stopping at the first point that cannot.
      const accepted = await strategyApi.earliest({ ...source, parameters: { ...conditions.parameters, ...topValues(terms, parameters, conditions.parameters) } })
        .then(r => r.from, () => null);
      const from = accepted && accepted > conditions.from && accepted <= conditions.to ? accepted : conditions.from;
      if (from !== conditions.from && live.current) setMoved({ was: conditions.from, now: from });
      const answer = await qqlApi.runInstrumentsStream(optimizeQuery(source, { ...conditions, from }, terms, parameters), told);
      if (live.current) { setDone({ page: answer.run_page, answer, query: answer.query, ms: finishedIn(answer.elapsed_ms, Date.now() - began) }); setGoing(undefined); }
    } catch (e) {
      if (live.current) setError(e instanceof ApiError && e.code === "QQL_CANCELLED" ? t("opt.cancelled")
        : e instanceof ApiError ? e.message : String(e));
    } finally { if (live.current) { setBusy(undefined); setStopping(false); } }
  }
  async function stop() {
    if (going?.job === undefined) return;
    setStopping(true);
    try { await qqlApi.cancelJob(going.job); } catch (e) { setStopping(false); setError(e instanceof ApiError ? e.message : String(e)); }
  }

  const most = mostPoints(terms);
  return <details className="fx-vary-runner stock-optimize" id="stock-optimize">
    <summary>{t("opt.title")}</summary>
    <p className="muted">{tn("opt.intro", { perInstrument: <Term name={TERM.perInstrument} />, difference: <Term name={TERM.difference} /> })}</p>
    {publicDemo && <p role="note" className="demo-notice fx-vary-demo">{t("vui.publicDemo")}</p>}

    <section className="fx-vary-step" aria-label={t("opt.step1")}>
      <h4><span className="fx-vary-no">1</span>{t("opt.what")}</h4>
      <div role="radiogroup" aria-label={t("opt.what")} className="fx-vary-modes">
        <label className={what === "auto" ? "on" : undefined}><input type="radio" name="stock-optimize-what" checked={what === "auto"} onChange={() => setWhat("auto")} /> {t("opt.auto")}
          <small>{numbers.some(p => p.range) ? t("opt.auto.ranged", { names: numbers.filter(p => p.range).map(p => p.comment ?? `$${p.name}`).join(t("opt.listSep")) })
            : t("opt.auto.plain")}</small></label>
        <label className={what === "chosen" ? "on" : undefined}><input type="radio" name="stock-optimize-what" checked={what === "chosen"} onChange={() => setWhat("chosen")} /> {t("opt.chosen")}
          <small>{t("opt.chosen.note", { max: MAX_NAMES })}</small></label>
        <label className={what === "own" ? "on" : undefined}><input type="radio" name="stock-optimize-what" checked={what === "own"} onChange={() => setWhat("own")} /> {t("opt.own")}</label>
      </div>
      {what !== "auto" && <table className="fx-vary-numbers">
        <thead><tr><th>{t("opt.col.move")}</th><th>{t("opt.col.meaning")}</th><th>{t("opt.col.current")}</th>{what === "own" && <th>{t("opt.col.range")}</th>}</tr></thead>
        <tbody>{numbers.map(p => {
          const on = names.includes(p.name), full = !on && names.length >= MAX_NAMES;
          return <tr key={p.name} className={full ? "muted" : undefined}>
            <td><input type="checkbox" aria-label={`$${p.name}`} checked={on} disabled={full} onChange={e => toggle(p, e.target.checked)} /></td>
            <td><ParameterName p={p} /></td>
            <td><code>{String(valueOf(p.name) ?? p.default)}</code></td>
            {what === "own" && <td>{on && ranges[p.name] && <span className="fx-vary-range">
              <input type="number" inputMode="decimal" aria-label={t("opt.min", { name: p.name })} value={ranges[p.name].from} onChange={e => { const v = e.target.value; setRanges(r => ({ ...r, [p.name]: { ...r[p.name], from: v } })); }} />〜
              <input type="number" inputMode="decimal" aria-label={t("opt.max", { name: p.name })} value={ranges[p.name].to} onChange={e => { const v = e.target.value; setRanges(r => ({ ...r, [p.name]: { ...r[p.name], to: v } })); }} /></span>}</td>}
          </tr>;
        })}</tbody>
      </table>}
    </section>

    <section className="fx-vary-step" aria-label={t("opt.step2")}>
      <h4><span className="fx-vary-no">2</span>{t("opt.how")}</h4>
      <div className="fx-vary-mode-terms">
        <label>{t("opt.by")}<select aria-label={t("opt.by")} value={by} onChange={e => setBy(e.target.value)}>{OPTIMIZE_BY.map(b => <option key={b} value={b}>{metricName(b)}</option>)}</select></label>
        <label>{tn("opt.minTrades", { input: <input type="number" inputMode="numeric" min={0} step={1} className="fx-vary-min" aria-label={t("opt.minTrades.aria")} value={minTrades} onChange={e => setMinTrades(e.target.value)} /> })}</label>
        {what === "own" && <label>{t("opt.firstPoints")}<select aria-label={t("opt.firstPoints")} value={runs} onChange={e => setRuns(Number(e.target.value))}>{OWN_RUNS.map(n => <option key={n} value={n}>{t("opt.points", { n })}</option>)}</select></label>}
        <label><input type="checkbox" checked={holding} onChange={e => setHolding(e.target.checked)} /> {t("opt.holding")}<Term name={TERM.holdPeriod} /></label>
        {holding && <label><input type="month" className="stock-optimize-hold" aria-label={t("opt.holdFrom.aria")} value={hold} onChange={e => setHoldTyped(e.target.value)} />{t("opt.holdFrom")}</label>}
      </div>
      <p className="muted">{tn("opt.spread", { n: what === "own" ? runs : AUTO_RUNS, most, overfit: <Term name={TERM.overfit} /> })}</p>
    </section>

    <section className="fx-vary-step" aria-label={t("opt.step3")}>
      <h4><span className="fx-vary-no">3</span>{t("opt.run")}</h4>
      <p className="fx-vary-run">
        <button type="button" disabled={Boolean(why) || busy !== undefined} onClick={() => void run()}>{busy !== undefined ? t("opt.busy") : what === "auto" ? t("opt.runAuto") : what === "chosen" ? t("opt.runChosen") : t("opt.runOwn", { most })}</button>
        {busy !== undefined && going?.job !== undefined && <>{" "}<button type="button" className="secondary" disabled={stopping} onClick={() => void stop()}>{stopping ? t("opt.stopping") : t("opt.stop")}</button></>}
        {" "}<small className="muted">{busy !== undefined ? t("opt.elapsed", { clock: clock(now - busy) }) : t("opt.takes")}</small>
      </p>
      {moved && <p role="status" className="muted">{t("opt.moved", { was: moved.was, now: moved.now })}</p>}
      {going && (busy !== undefined || going.points.length > 0) && <Progress going={going} now={now} running={busy !== undefined} stopping={stopping} />}
      {why && busy === undefined && <p role="status" className="strategy-blocked">{why}</p>}
      {error && <p role="alert">{error}</p>}
    </section>

    {going && going.points.length > 0 && <div className="fx-vary-live" aria-label={t("opt.finishedPoints")}>
      <PointsTable result={{ kind: "instruments", ...(terms.hold ? { hold: { from: terms.hold } } : {}), sample: { points: going.points } } as InstrumentsSearchAnswer} parameters={parameters} />
    </div>}
    {done && <div className="fx-vary-live">
      <p role="status">{tn("opt.done", { text: finishedText(done.ms), link: <a href={done.page}>{t("opt.openPage")}</a> })}</p>
      {isInstrumentsSearch(done.answer) && <InstrumentsSearch result={done.answer} query={done.query} parameters={parameters} onApply={onApply} />}
    </div>}
  </details>;
}

/**
 * How far a run has come: how much it computes (each stage's points × instruments × trading days), the points done of the most
 * it may run, and the time left as the run's own pace says (a guess; with narrow, for the most points the stages may add).
 */
function Progress({ going, now, running, stopping }: { going: Going; now: number; running: boolean; stopping: boolean }) {
  useLang();
  const left = going.remaining !== undefined && going.at !== undefined ? going.remaining - (now - going.at) : undefined;
  return <div className="stock-optimize-progress" role="status">
    {going.stages.map(st => <p key={st.stage} className="muted">
      {tn("opt.stage", { label: st.stage === 0 ? t("opt.stage0") : t("opt.stageN", { stage: st.stage }), amount: <b>{large(st.evaluations)}</b>, points: st.points, instruments: num(st.instruments), sessions: num(st.sessions) })}</p>)}
    {going.planned > 0 && <>
      <progress max={going.planned} value={going.done} aria-label={t("opt.pointsDone")} />
      <p>{tn("opt.progress", {
        count: <b>{going.done}/{going.planned}</b>,
        extra: `${running && going.done < going.planned
          ? left !== undefined ? t("opt.left", { left: about(left), note: going.planned > going.stages.reduce((n, st) => n + st.points, 0) ? t("opt.left.note") : "" }) : t("opt.first")
          : ""}${stopping ? t("opt.stopsAfter") : ""}`,
      })}</p>
    </>}
  </div>;
}
