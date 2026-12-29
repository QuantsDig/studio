import { fxDataNote } from "./fxData";
import { useEffect, useMemo, useRef, useState } from "react";
import { plural, t, useLang } from "./i18n";
import { tn } from "./i18n/nodes";
import { num } from "./i18n/fmt";
import { dotSep } from "./varyText";
import { ApiError, cryptoApi, fxViewApi, qqlApi, type FxRules } from "./api";
import { VaryChecks, type VaryChecksAnswer } from "./FxVaryChecks";
import { assetOfPair, cryptoAssetOf, isCryptoAsset, MADE_UP_PAIR, pairOfAsset, symbolOfCryptoAsset } from "./fxViewLogic";
import { FxVarySample, firstPlace } from "./FxVarySample";
import { FxVarySlice } from "./FxVarySlice";
import { FxVaryTerrain, HEIGHT_NAMES, labelsOf } from "./FxVaryTerrain";
import { varyRuns } from "./fxVaryLogic";
import { useSynthetic } from "./showcase";
import { usePublicDemo } from "./publicDemo";
import { FxVaryFindings, valueText, type NameInfo, type SearchAnswer } from "./FxVaryFindings";
import { type FxHours } from "./fxHours";
import { countsFor, positionOf, remainingMs, rangeAround, rangeValues, readRange, readTimeRange, REFINE_BY, sampleRange, SEARCH_BY, searchMax, type Change, type Search, REFINE_BY_PAIRS, REFINE_DEFAULT, refineMax, roomOf, ruleNumbers, runsOf, stepOf, targetOf, timeRangeAround, timeText, varyQuery, numberText, autoQuery, GOING, type Described, type Refine, type RuleNumber } from "./fxVaryRun";

const MAX_RUNS = 10000, MAX_NAMES = 6;
/** What the limit means in time (2026-12-06: no fixed seconds; the example measured in production). */
/** Where the fineness starts: about 400 combinations. */
const START = positionOf(400);

/** The runs of each stage in words: `（最初 400 + 細かく 54 + 38）`, or nothing without refine. */
export function stagesText(stages: number[] | undefined): string {
  if (!stages || stages.length === 0) return "";
  const more = stages.slice(1);
  // Many stages (切り上げるまで続ける) are said by their count and sum, not one by one.
  const added = more.length > 4 ? t("vui.stages.many", { n: more.length, sum: num(more.reduce((a, b) => a + b, 0)) }) : more.map(n => num(n)).join(" + ");
  return t("vui.stages", { first: num(stages[0]), more: more.length ? t("vui.stages.more", { added }) : "" });
}

/** The points おまかせ starts from (each a run; the stages and the period kept back add to them). */
const POINTS = [100, 200, 400, 800, 1600];
const DAY = 86_400_000;
const iso = (t: number) => new Date(t).toISOString().slice(0, 10);
/** Where the period kept back starts by default: the last year when there are two or more, else the last third. */
const SPEED_KEY = "qrp.fx-vary.speed";
/** `auto` of the answer (qql.md 2.11c): the names decided with their ranges, and the numbers left as they are, with why. */
/** `auto` of the answer as the Service writes it: `names` and `left_out` are tables ({columns, rows}), read here into rows by name. */
export function autoOf(raw: unknown): AutoAnswer | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const r = raw as Record<string, unknown>;
  const rows = (t: unknown) => {
    const table = t as { columns?: unknown; rows?: unknown } | undefined;
    if (!table || !Array.isArray(table.columns) || !Array.isArray(table.rows)) return [];
    const columns = table.columns as string[];
    return (table.rows as unknown[]).filter(Array.isArray).map(row => Object.fromEntries(columns.map((c, i) => [c, (row as unknown[])[i]])));
  };
  const text = (v: unknown) => Array.isArray(v) ? v.map(String) : typeof v === "string" ? [v] : undefined;
  return {
    names: rows(r.names).flatMap(o => typeof o.name === "string" && typeof o.value === "number" && typeof o.from === "number" && typeof o.to === "number"
      ? [{ name: o.name, value: o.value, from: o.from, to: o.to, whole: o.whole === true, places: text(o.places) }] : []),
    left_out: rows(r.left_out).map(o => ({ name: typeof o.name === "string" ? o.name : null, value: Number(o.value), places: text(o.places), why: String(o.why ?? "") })),
    ...(typeof r.names_from === "string" ? { names_from: r.names_from } : {}),
    ...(typeof r.runs === "number" ? { runs: r.runs } : {}),
  };
}
type AutoAnswer = { names: { name: string; value: number; from: number; to: number; whole?: boolean; places?: string[] }[]; left_out?: { name: string | null; value: number; places?: string[]; why: string }[]; names_from?: string; runs?: number; hold_from?: string | null };
/** More numbers than this, and the ones without a meaning of their own fold away. */
const FOLD_OVER = 12;
const WIDTH_NAMES = ["stop_loss", "take_profit", "max_bars"];
/** A duration in words: seconds below two minutes, else minutes. */
/** The time left while runs arrive, at their pace so far (up to the most when the stages are not known yet); empty until it can be read. */
function leftText(a: { rows: unknown[]; total: number; max?: number; began?: number; at?: number; tried?: number; pairs?: number }): string {
  // Several pairs: the pace of the runs tried on any pair (their rows come when the last pair is done).
  const [done, of] = a.tried !== undefined && a.pairs ? [a.tried, (a.max ?? a.total) * a.pairs] : [a.rows.length, a.max ?? a.total];
  const left = a.began !== undefined && a.at !== undefined ? remainingMs(done, of, a.began, a.at) : undefined;
  return left === undefined ? "" : t("vui.left", { max: a.max ? t("vui.left.max") : "", time: durationText(left) });
}

/** Several pairs: how far the runs are on the pairs, while the rows of a stage wait for its last pair. */
function triedText(a: { rows: unknown[]; total: number; max?: number; tried?: number; pairs?: number }, unit = t("vui.unit.pair")): string {
  if (a.tried === undefined || !a.pairs) return "";
  const all = (a.max ?? a.total) * a.pairs;
  return t("vui.tried", { pairs: a.pairs, unit, tried: num(a.tried), all: num(all), max: a.max ? t("vui.tried.max") : "" });
}

export const durationText = (ms: number) => ms < 120_000 ? t("vui.sec", { n: Math.max(1, Math.round(ms / 1000)) }) : t("vui.min", { n: Math.round(ms / 60_000) });

export function holdFromOf(from: string, to: string): string | undefined {
  const a = Date.parse(from), b = Date.parse(to);
  if (!(b > a)) return undefined;
  return iso(b - a >= 730 * DAY ? b - 365 * DAY : a + Math.round((b - a) * 2 / 3 / DAY) * DAY);
}

/**
 * 値を振る: in the order a person goes — 1 the numbers to move and their ranges
 * (named by what they are), 2 how to look (おまかせ: points over the ranges, which numbers move the result, the good places
 * narrowed, the period kept back to try them on; or every combination on a grid), 3 run (and stop), then the findings in the
 * order they are read, and 規則に戻す writes a place's values into the script being edited. Nothing is saved to the Strategy here.
 */
export function FxVaryRunner({ rules, conditions, blocked, onApply, described, strategy }: {
  rules: FxRules;
  /** `hoursFixed`: the hours are the script's (`hours(…)`): sent as they are, their times not offered to move (they go back to the script, not to the trial). */
  conditions: { asset: string; from: string; to: string; slippage_bps: number; hours?: FxHours; hoursFixed?: boolean; spread_bps?: number; carry_bps_per_day?: number } | undefined;
  /** Why the trial cannot run now (the conditions say), shown instead of running. */
  blocked?: string;
  /** 規則に戻す: the numbers to write into the script, and the times to put in the trial's hours. Without it no place is offered back. */
  /** Answers what was written for each number (by `$名前` or as written), where it is written at once. */
  onApply?: (numbers: Change[], times: Change[]) => Record<string, string> | void;
  /** The names and @comments the script gives its numbers and variables (the analysis), to say what each number is. */
  described?: Described;
  /** The saved version the trial is of: おまかせ names it, so the Service reads its `$名前` and `@range`. */
  strategy?: { id: string; version: number };
}) {
  // The numbers of the rules, and the times of the hours the trial runs in (when it has hours).
  const hoursKey = JSON.stringify(conditions?.hours ?? null);
  const describedKey = JSON.stringify(described ?? null);
  // The words of a number's place and meaning follow the language (a language change builds them again).
  const lang = useLang();
  // The public demo runs no sweep (it answers `fx_trial` only, 403 for the rest): said before anything is pressed, and nothing to press.
  const publicDemo = usePublicDemo();
  const numbers = useMemo(() => ruleNumbers(rules, conditions?.hoursFixed ? undefined : conditions?.hours, described), [rules, hoursKey, conditions?.hoursFixed, describedKey, lang]);
  const [finding, setFinding] = useState("");
  // 何を動かすか (user 12-04: an optimisation that needs nothing specified, or one of chosen parameters only): おまかせ (nothing chosen),
  // 選んだ数だけ (the ranges decided), or the ranges and the way to look chosen by hand (詳しい人向け).
  const [what, setWhat] = useState<"auto" | "chosen" | "own">("auto");
  const byHand = what === "own";
  const [autoHold, setAutoHold] = useState(true);
  // 切り上げるまで続ける (user 12-04: the longer it waits, the better it gets): stages go on (new points and around the places) until finished.
  const [going, setGoing] = useState(false);
  const [picked, setPicked] = useState<Record<string, { min: string; max: string }>>({});
  // 探し方: おまかせ (sample, effects, narrow, hold) or 格子 (every combination; refine, roll and chance there).
  const [mode, setMode] = useState<"search" | "grid">("search");
  const [points, setPoints] = useState(400);
  const [searchBy, setSearchBy] = useState("day_ratio");
  const [holding, setHolding] = useState(true);
  const [holdFrom, setHoldFrom] = useState<string>();
  const [holdAll, setHoldAll] = useState(true);
  const holdDefault = conditions ? holdFromOf(conditions.from, conditions.to) : undefined;
  const holdAt = holdFrom ?? holdDefault;
  const [fineness, setFineness] = useState(START);
  // 格子 only: one of 格子のまま・自動で細かく・選び直して確かめる, and 偶然と比べる beside the first and the last.
  const [gridExtra, setGridExtra] = useState<"none" | "refine" | "roll">("none");
  const refining = mode === "grid" && gridExtra === "refine", rolling = mode === "grid" && gridExtra === "roll";
  const [refine, setRefine] = useState<Refine>(REFINE_DEFAULT);
  // ほかのペアも: the same runs on these pairs too, a row the pairs together (assets); the trial's own pair is always one of them.
  const [pairs, setPairs] = useState<string[]>();
  const [others, setOthers] = useState<string[]>([]);
  const pairsBox = useRef<HTMLDetailsElement>(null);
  // A crypto symbol goes with the other crypto symbols only: the engine refuses FX pairs and crypto symbols together
  // (their spread and carry are not the same), and a symbol's bars are traded prices (no BID・ASK).
  const crypto = isCryptoAsset(conditions?.asset);
  const unit = crypto ? t("vui.unit.symbol") : t("vui.unit.pair");
  const own = conditions ? (crypto ? symbolOfCryptoAsset(conditions.asset) : pairOfAsset(conditions.asset)) : undefined;
  // The made-up pair DIG/JPY is varied alone, and kept nowhere: its values are invented, so it goes with no real pair.
  const madeUp = conditions?.asset === assetOfPair(MADE_UP_PAIR);
  // On the synthetic data (お試し) a sweep is kept nowhere too (S2): said once, as on the made-up pair.
  const synthetic = useSynthetic();
  const unkeptNote = madeUp ? t("vui.unkept.madeUp")
    : synthetic ? t("vui.unkept.synthetic") : undefined;
  const assets = conditions ? [conditions.asset, ...(madeUp ? [] : others.filter(p => p !== own).map(crypto ? cryptoAssetOf : assetOfPair))] : [];
  const several = assets.length > 1;
  // The rows of several pairs count in returns (a pip is not the same size across pairs).
  const by = several ? "sum_return" : "sum_pips";
  const refineBys = several ? REFINE_BY_PAIRS : REFINE_BY;
  const refineAs: Refine = { ...refine, by: refineBys.includes(refine.by) ? refine.by : by };
  const [learn, setLearn] = useState<number | "all">(20);
  const [apply, setApply] = useState(5);
  // The fewest trades a run needs on the learning days to be chosen (a rule that trades rarely has none at 20 on short learning).
  const [rollTrades, setRollTrades] = useState("20");
  const [chancing, setChancing] = useState(false);
  const chance = mode === "grid" && chancing && !refining;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  // The run as it arrives: the columns, the rows done so far, how many there will be, and its page once done.
  // With refine or narrow, `total` grows as each stage starts (the runs known so far), and `max` is the most all the stages may try.
  const [arriving, setArriving] = useState<{ columns: string[]; rows: unknown[][]; total: number; axes: number[][]; max?: number; stages?: number[]; page?: string; unkept?: boolean; answer?: VaryChecksAnswer & SearchAnswer; pips?: boolean; job?: string | number; began?: number; at?: number; cancelled?: boolean; tried?: number; pairs?: number; finishing?: boolean; finished?: number; narrows?: boolean; asked?: boolean; searched?: boolean; picks?: typeof picks; infos?: Record<string, NameInfo & { text: string; param?: string }>; decided?: AutoAnswer; trial?: { query: Record<string, unknown>; pair: string } }>();
  // How long the last run here took (the Service's own time), to say about how long the next may take.
  // Kept in this browser (a convenience: without storage the estimate only starts after a run here), per run and pair.
  const [last, setLast] = useState<{ runs: number; ms: number; pairs?: number; max?: number } | undefined>(() => {
    try { const v = JSON.parse(localStorage.getItem(SPEED_KEY) ?? "null"); return v && v.runs > 0 && v.ms > 0 ? v : undefined; } catch { return undefined; }
  });
  const [applied, setApplied] = useState<string>();
  // 止める: asked of the Service (it stops between runs and answers with the runs done so far).
  const [stopping, setStopping] = useState(false);
  // Whether a run goes now, for a stop's refusal that comes back after the run has ended.
  const busyRef = useRef(false);
  busyRef.current = busy;
  const stop = useRef<AbortController | undefined>(undefined);
  useEffect(() => () => stop.current?.abort(), []);
  const data = useMemo(() => arriving && arriving.rows.length ? varyRuns({ columns: arriving.columns, rows: arriving.rows }) : undefined, [arriving]);
  const chosen = numbers.filter(n => picked[n.text] !== undefined);
  const read = chosen.map(n => ({ n, range: (n.time ? readTimeRange : readRange)(picked[n.text].min, picked[n.text].max) }));
  const bad = read.find(r => typeof r.range === "string");
  const ranges = read.flatMap(r => typeof r.range === "string" ? [] : [{ n: r.n, range: r.range }]);
  const searching = mode === "search";
  const target = targetOf(fineness);
  const counts = countsFor(target, ranges.map(r => roomOf(r.range, stepOf(r.n))));
  const spans = ranges.map(r => ({ n: r.n, span: sampleRange(r.range, stepOf(r.n)) }));
  const narrowed = searching ? spans.find(s => typeof s.span === "string") : undefined;
  const picks = ranges.map((r, i) => {
    const span = spans[i].span;
    return { text: r.n.text, name: r.n.name, values: rangeValues(r.range, counts[i], stepOf(r.n)), ...(searching && typeof span !== "string" ? { range: span } : {}) };
  });
  const search: Search = { by: searchBy, ...(holding && holdAt ? { hold: { from: holdAt, all: holdAll } } : {}) };
  const runs = searching ? points : runsOf(picks);
  // With refine or a search the Service counts every stage at its most against the limit, and refuses before running.
  // The numbers おまかせ moves without a saved version to name: the ones the script names (`$名前: 数`), else the Service picks.
  const declared = numbers.filter(n => n.named && !n.time);
  const autoPicks = what === "chosen" ? chosen.filter(n => !n.time) : what === "auto" && !strategy ? declared : [];
  // おまかせ: the Service puts 40 points a name (80 to 250), narrows twice and checks the places; known for sure once it starts.
  const autoNames = what === "chosen" ? autoPicks.length : declared.length || Math.min(MAX_NAMES, numbers.filter(n => !n.time).length);
  const autoRuns = Math.min(250, Math.max(80, autoNames * 40));
  const most = !byHand ? autoRuns + (going ? GOING.stages * GOING.runs : 2 * Math.floor(autoRuns / 2)) + (autoHold ? 3 : 0)
    : searching ? searchMax(points, search) : refining ? refineMax(runs, picks.length, refineAs) : runs;
  const holdWhy = searching && holding ? (!holdAt ? t("vui.why.holdStart") : conditions && (holdAt <= conditions.from || holdAt >= conditions.to) ? t("vui.why.holdInside") : undefined) : undefined;
  const why = publicDemo ? t("vui.why.publicDemo") : blocked ?? (!byHand ? (what === "chosen" && autoPicks.length === 0 ? t("vui.why.pick") : !conditions ? t("vui.why.conditions") : undefined)
    : chosen.length === 0 ? t("vui.why.pick") : bad ? `${bad.n.label}: ${bad.range}` : narrowed ? `${narrowed.n.label}: ${narrowed.span}`
    : !searching && runs > MAX_RUNS ? t("vui.why.tooMany", { runs: num(runs), max: num(MAX_RUNS) })
    : most > MAX_RUNS ? t("vui.why.most", { most: num(most), max: num(MAX_RUNS), hint: searching ? t("vui.why.hint.search") : t("vui.why.hint.grid") })
    : holdWhy ?? (!conditions ? t("vui.why.conditions") : undefined));
  async function run() {
    if (why || !conditions) return;
    setBusy(true);
    setError(undefined);
    setArriving(undefined);
    setApplied(undefined);
    setStopping(false);
    stop.current?.abort();
    const ask = new AbortController();
    stop.current = ask;
    const axes = picks.map(p => p.values);
    const sent = picks;
    // The names as they were when sent: a write-back changes the numbers of the rules, not what this run tried.
    const named: Record<string, NameInfo & { text: string; param?: string }> = Object.fromEntries(picks.map(p => {
      const n = numbers.find(x => x.text === p.text);
      return [p.name, { label: n?.label, time: n?.time, from: p.range?.from, to: p.range?.to, whole: p.range?.whole || Boolean(p.range?.step), text: p.text, ...(n?.param ? { param: n.param } : {}) }];
    }));
    try {
      const extra = {
        assets, ...(refining ? { refine: refineAs } : {}),
        ...(rolling ? { roll: { learn, apply, by, min_trades: Math.max(0, Math.floor(Number(rollTrades) || 0)) } } : {}),
        ...(chance ? { chance: { by } } : {}),
        ...(searching ? { sample: { runs: points, seed: 1 }, search } : {}),
      };
      const staged = refining || searching || !byHand;
      const query = byHand ? varyQuery(rules, picks, conditions, extra)
        : autoQuery(rules, conditions, { strategy, picks: autoPicks.map(n => ({ text: n.text, name: n.name, value: n.value })), hold: autoHold, assets, going });
      // The most the run could try (a staged run tries fewer when nothing is left to refine), for the estimate's line.
      let maxRuns: number | undefined;
      const done = await qqlApi.runVaryStream(query, line => {
        if (line.type === "start" && staged && typeof line.max_runs === "number") maxRuns = line.max_runs;
        if (line.type === "start") setArriving({ columns: line.columns, rows: [], total: line.total_runs, axes, began: Date.now(), searched: searching || !byHand, narrows: searching || !byHand, picks: byHand ? sent : [], infos: byHand ? named : {}, ...(line.job !== undefined ? { job: line.job } : {}), ...(staged ? { max: line.max_runs, stages: [line.total_runs] } : {}) });
        else if (line.type === "stage" && line.stage > 0) setArriving(a => a && { ...a, total: a.total + line.runs, stages: [...(a.stages ?? []), line.runs] });
        else if (line.type === "rows") setArriving(a => a && { ...a, rows: [...a.rows, ...line.rows], at: Date.now() });
        else if (line.type === "tried") setArriving(a => a && { ...a, tried: line.tried, pairs: line.pairs, at: Date.now() });
        else if (line.type === "finished") setArriving(a => a && { ...a, finished: line.stages });
      }, ask.signal);
      const total = typeof done.total_runs === "number" ? done.total_runs : undefined;
      if (typeof done.elapsed_ms === "number" && total) {
        const speed = { runs: total, ms: done.elapsed_ms, pairs: assets.length, ...(maxRuns !== undefined && maxRuns > total ? { max: maxRuns } : {}) };
        setLast(speed);
        try { localStorage.setItem(SPEED_KEY, JSON.stringify(speed)); } catch { /* the estimate stays for this screen only */ }
      }
      // おまかせ: the names the Service decided, said by what they are where the rules write them.
      const decided = autoOf((done as { auto?: unknown }).auto);
      const autoInfos = decided ? Object.fromEntries(decided.names.map(d => {
        const n = numberOf(d.name, d.value);
        // A name of the script's own (`$名前`, the saved Strategy's names): written back by it, whatever number it is written as.
        const param = (described?.parameters ?? []).some(p => p.name === d.name) ? d.name : n?.param;
        return [d.name, { label: n?.label ?? d.name, from: d.from, to: d.to, whole: d.whole, text: n?.text ?? numberText(d.value), ...(param ? { param } : {}) }];
      })) : undefined;
      // The run written down (for おまかせ, with the names the Service put in the rules), for one run's fx_trial beside the points.
      const written = (done as { query?: unknown }).query, onPair = (done as { pair?: unknown }).pair;
      const trial = !several && written && typeof written === "object" && typeof onPair === "string" ? { query: written as Record<string, unknown>, pair: onPair } : undefined;
      setArriving(a => a && { ...a, ...(trial ? { trial } : {}), page: done.run_page, unkept: (done as { demo?: { kept?: boolean } }).demo?.kept === false, answer: done as VaryChecksAnswer & SearchAnswer, pips: !several, ...(total !== undefined ? { total } : {}), ...(autoInfos ? { infos: autoInfos, decided } : {}) });
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      // Stopped when asked: the rows so far stay on the screen; the Service keeps no result of a run stopped (qql.md 2.11c).
      if (e instanceof ApiError && e.code === "QQL_CANCELLED") { setArriving(a => a && { ...a, cancelled: true }); return; }
      setError(e instanceof ApiError ? e.message : String(e));
    } finally { if (stop.current === ask) { setBusy(false); setStopping(false); } }
  }
  async function cancel() {
    const job = arriving?.job;
    if (job === undefined || stopping) return;
    setStopping(true);
    setArriving(a => a && a.job === job ? { ...a, asked: true } : a);
    const going = stop.current;
    try { await qqlApi.cancelJob(job); } catch (e) {
      setStopping(false);
      // A run that ended as 止める was pressed: the Service no longer has the job, and the run's own end says
      // how it ended (its result or its error). Only a refusal while the run still goes is said, as a refusal of the stop.
      if (e instanceof ApiError && e.code === "QQL_JOB_NOT_FOUND") return;
      if (stop.current === going && going && !going.signal.aborted && busyRef.current) setError(t("vui.err.stop", { message: e instanceof ApiError ? e.message : String(e) }));
    }
  }
  const staging = Boolean(arriving?.narrows);
  // ここまでで切り上げる: no more stages; the stage going ends, the places are read (and checked when kept back), the answer stays.
  async function finish() {
    const job = arriving?.job;
    if (job === undefined || stopping || arriving?.finishing) return;
    setArriving(a => a && a.job === job ? { ...a, finishing: true } : a);
    try { await qqlApi.finishJob(job); } catch (e) {
      setArriving(a => a && a.job === job ? { ...a, finishing: false } : a);
      // Ended as it was pressed: the run's own end says how it ended.
      if (e instanceof ApiError && e.code === "QQL_JOB_NOT_FOUND") return;
      if (busyRef.current) setError(t("vui.err.finish", { message: e instanceof ApiError ? e.message : String(e) }));
    }
  }
  // A number the Service named back, found in the rules: by its name (`$band_width`), else as written, else by its value (a number
  // written `2.0` comes back as 2; RC v2026.12.06.1 の撮影で、`$band_width: 2.0` が意味の名前なしで出ていた).
  function numberOf(name: string | undefined, value: number) {
    return numbers.find(x => name !== undefined && x.named && (x.param === name || x.name === name)) ?? numbers.find(x => x.text === numberText(value)) ?? numbers.find(x => !x.time && x.value === value);
  }
  // The names of the last run, for its findings and for writing a place back.
  const infos = arriving?.infos ?? {};
  function writeBack(values: Record<string, number>) {
    if (!onApply || !arriving?.infos) return;
    const changes = Object.entries(arriving.infos).flatMap(([name, n]) => values[name] === undefined ? [] : [{ text: n.text, value: values[name], time: n.time, label: n.label, param: n.param }]);
    const written = onApply(changes.filter(c => !c.time).map(({ text, value, param }) => ({ text, value, ...(param ? { name: param } : {}) })), changes.filter(c => c.time).map(({ text, value }) => ({ text, value }))) || {};
    // The same numbers stay chosen, under the text they are now written as, with their ranges.
    const now = (c: typeof changes[number]) => c.time ? timeText(Math.round(c.value)) : numberText(c.value);
    setPicked(p => Object.fromEntries(Object.entries(p).map(([text, range]) => { const c = changes.find(x => x.text === text); return [c ? now(c) : text, range]; })));
    // The value as it was written into the script where it was (the notice said 1079120, the script 1079115.09).
    setApplied(changes.map(c => `${c.label ?? c.text} → ${c.time ? timeText(Math.round(c.value)) : written[c.param ? `$${c.param}` : c.text] ?? numberText(c.value)}`).join(t("varyf.sep")));
  }
  if (numbers.length === 0) return null;
  // The numbers with a meaning of their own first (named by the script, the widths, the times, the ones chosen); a long
  // rest of the numbers inside the expressions folds, with a search (41 rows on s47).
  const primary = (n: RuleNumber) => n.named || n.time || WIDTH_NAMES.some(w => n.name.startsWith(w)) || picked[n.text] !== undefined;
  const folding = numbers.length > FOLD_OVER && numbers.some(primary);
  const main = folding ? numbers.filter(primary) : numbers, rest = folding ? numbers.filter(n => !primary(n)) : [];
  const numberTable = (list: RuleNumber[]) => <table className="fx-vary-numbers">
    <thead><tr><th>{t("vui.th.vary")}</th><th>{t("vui.th.meaning")}</th><th>{t("vui.th.current")}</th><th>{t("vui.th.range")}</th>{byHand && <th>{searching ? t("vui.th.place") : t("vui.th.values")}</th>}</tr></thead>
    <tbody>{list.map(n => {
          const on = picked[n.text] !== undefined, full = !on && chosen.length >= MAX_NAMES;
          return <tr key={n.text} className={full ? "muted" : undefined}>
            <td><input type="checkbox" aria-label={t("vui.row.aria", { label: n.label, text: n.text })} checked={on} disabled={full} title={full ? t("vui.row.full", { max: MAX_NAMES }) : undefined}
              onChange={e => { const checked = e.target.checked; setPicked(p => { const q = { ...p }; if (checked) { const r = n.time ? timeRangeAround(n.value) : rangeAround(n.value); const text = n.time ? timeText : String; q[n.text] = { min: text(r.min), max: text(r.max) }; } else delete q[n.text]; return q; }); }} /></td>
            <td>{n.label}<small className="muted fx-vary-where">{t("vui.row.where", { places: n.places.join(dotSep()), name: n.name })}</small></td>
            <td><code>{n.text}</code></td>
            {!byHand && <td>{on && <small className="muted">{t("vui.row.auto")}</small>}</td>}
            {byHand && <><td>{on && <span className="fx-vary-range">
              <input type={n.time ? "text" : "number"} inputMode={n.time ? "numeric" : "decimal"} className={n.time ? "fx-vary-time" : undefined} aria-label={t("vui.row.min", { label: n.label })} value={picked[n.text].min} onChange={e => { const value = e.target.value; setPicked(p => ({ ...p, [n.text]: { ...p[n.text], min: value } })); }} />{t("vui.to")}
              <input type={n.time ? "text" : "number"} inputMode={n.time ? "numeric" : "decimal"} className={n.time ? "fx-vary-time" : undefined} aria-label={t("vui.row.max", { label: n.label })} value={picked[n.text].max} onChange={e => { const value = e.target.value; setPicked(p => ({ ...p, [n.text]: { ...p[n.text], max: value } })); }} /></span>}</td>
            <td>{on && searching && (() => { const g = picks.find(x => x.text === n.text)?.range; const show = (v: number) => n.time ? timeText(v) : String(v);
              return g ? <small>{t("vui.whole", { from: show(g.from), to: show(g.to), tail: g.whole ? t("vui.whole.int") : g.step ? t("vui.whole.step", { n: g.step }) : "" })}</small> : null; })()}
              {on && !searching && (() => { const got = picks.find(x => x.text === n.text)?.values; const v = got && n.time ? got.map(timeText) : got; return v ? <small title={v.join(", ")}>{t("vui.row.values", { n: v.length, list: v.length > 6 ? `${v.slice(0, 3).join(", ")} … ${v.slice(-2).join(", ")}` : v.join(", ") })}</small> : null; })()}</td></>}
          </tr>;
    })}</tbody>
  </table>;
  const step = (n: number, done: boolean, now: boolean) => <li className={done ? "done" : now ? "now" : undefined}>{n}</li>;
  // Ended: kept (its result page), or kept nowhere (the made-up pair's), or stopped.
  const ended = Boolean(arriving?.page || arriving?.unkept);
  const ran = ended || Boolean(arriving?.cancelled);
  const picking = what === "auto" || (byHand ? chosen.length > 0 : autoPicks.length > 0);
  return <details className="fx-vary-runner">
    <summary>{t("vui.summary")}</summary>
    {publicDemo && <p role="note" className="demo-notice fx-vary-demo">{t("vui.publicDemo")}</p>}
    {/* The steps folded (一続きの作り直し ④, 12-05): the screen reads from the top without them. */}
    <details className="fx-vary-howto"><summary>{t("vui.howto")}</summary>
    <ol className="fx-vary-steps" aria-label={t("vui.steps.aria")}>
      {step(1, picking, !picking)}{step(2, picking && !why, picking && Boolean(why))}{step(3, ran, busy)}{step(4, Boolean(arriving?.answer), false)}{step(5, Boolean(applied), false)}
    </ol>
    <p className="muted">{t("vui.steps.note")}</p>
    </details>

    <section className="fx-vary-step" aria-label={t("vui.what.aria")}>
      <h4><span className="fx-vary-no">1</span>{t("vui.what.title")}</h4>
      <div role="radiogroup" aria-label={t("vui.what.title")} className="fx-vary-modes">
        <label className={what === "auto" ? "on" : undefined}><input type="radio" name="fx-vary-what" checked={what === "auto"} onChange={() => setWhat("auto")} /> {t("vui.what.auto")}
          <small>{strategy ? t("vui.what.auto.saved") : declared.length
            ? t("vui.what.auto.declared", { names: declared.map(n => n.label).join(dotSep()) })
            : t("vui.what.auto.rules")}</small></label>
        <label className={what === "chosen" ? "on" : undefined}><input type="radio" name="fx-vary-what" checked={what === "chosen"} onChange={() => setWhat("chosen")} /> {t("vui.what.chosen")}
          <small>{t("vui.what.chosen.note", { max: MAX_NAMES })}</small></label>
        <label className={byHand ? "on" : undefined}><input type="radio" name="fx-vary-what" checked={byHand} onChange={() => setWhat("own")} /> {t("vui.what.own")}</label>
      </div>
      {!byHand && <p className="fx-vary-mode-terms"><label><input type="checkbox" checked={autoHold} onChange={e => setAutoHold(e.target.checked)} /> {t("vui.autoHold")}</label>
        <br /><label><input type="checkbox" checked={going} onChange={e => setGoing(e.target.checked)} /> {t("vui.going", { runs: GOING.runs, stages: GOING.stages })}</label></p>}
      {what !== "auto" && <>
      {numberTable(main)}
      {rest.length > 0 && <details className="fx-vary-rest" open={rest.some(n => picked[n.text] !== undefined) || undefined}>
        <summary>{t("vui.rest", { n: rest.length })}</summary>
        <label className="fx-vary-find">{t("vui.find")}<input type="search" aria-label={t("vui.find.aria")} placeholder={t("vui.find.placeholder")} value={finding} onChange={e => setFinding(e.target.value)} /></label>
        {numberTable(rest.filter(n => !finding.trim() || [n.label, n.text, n.name, ...n.places].some(word => word.toLowerCase().includes(finding.trim().toLowerCase()))))}
      </details>}
      <p className="muted">{chosen.length === 0 ? (byHand ? t("vui.chosen.none.hand") : t("vui.chosen.none.auto")) : chosen.length >= MAX_NAMES ? t("vui.chosen.full", { max: MAX_NAMES }) : t("vui.chosen.some", { n: chosen.length, left: MAX_NAMES - chosen.length })}{t("vui.chosen.note")}</p>
      </>}
    </section>

    {byHand && <section className="fx-vary-step" aria-label={t("vui.how.aria")}>
      <h4><span className="fx-vary-no">2</span>{t("vui.how.title")}</h4>
      <div role="radiogroup" aria-label={t("vui.how.title")} className="fx-vary-modes">
        <label className={searching ? "on" : undefined}><input type="radio" name="fx-vary-mode" checked={searching} onChange={() => setMode("search")} /> {t("vui.how.search")}
          <small>{t("vui.how.search.note")}</small></label>
        {searching && <div className="fx-vary-mode-terms">
          <label>{t("vui.points")}<select aria-label={t("vui.points")} value={points} onChange={e => setPoints(Number(e.target.value))}>{POINTS.map(n => <option key={n} value={n}>{t("vui.pointsN", { n: num(n) })}</option>)}</select></label>
          <label>{t("vui.by")}<select aria-label={t("vui.by")} value={searchBy} onChange={e => setSearchBy(e.target.value)}>{SEARCH_BY.map(b => <option key={b} value={b}>{HEIGHT_NAMES[b] ?? b}</option>)}</select></label>
          <label><input type="checkbox" checked={holding} onChange={e => setHolding(e.target.checked)} /> {t("vui.holding")}</label>
          {holding && <><label><input type="date" aria-label={t("vui.holdFrom.aria")} value={holdAt ?? ""} onChange={e => setHoldFrom(e.target.value)} />{t("vui.holdFrom.tail")}</label>
            <label><input type="checkbox" checked={holdAll} onChange={e => setHoldAll(e.target.checked)} /> {t("vui.holdAll")}</label></>}
          <small className="muted">{t("vui.most", { most: num(most), points: num(points), refine: num(2 * Math.floor(points / 2)), held: search.hold ? t("vui.most.held", { n: num(3 + (search.hold.all ? points : 0)) }) : "" })}</small>
        </div>}
        <label className={!searching ? "on" : undefined}><input type="radio" name="fx-vary-mode" checked={!searching} onChange={() => setMode("grid")} /> {t("vui.grid")}
          <small>{t("vui.grid.note")}</small></label>
        {!searching && <div className="fx-vary-mode-terms">
          <label className="fx-vary-fineness">{t("vui.fineness")}
            <input type="range" min={0} max={100} step={1} value={fineness} aria-label={t("vui.fineness.aria")} aria-valuetext={t("vui.fineness.about", { runs: num(target) })} onChange={e => setFineness(Number(e.target.value))} />
            <span><strong>{num(runs)}</strong>{plural(runs, { one: t("vui.runsUnit.one"), other: t("vui.runsUnit") })}{refining && <>{t("vui.refinePlus", { n: num(most - runs) })}</>} <small className="muted">{runs > target
              // Every name takes 2 values at least, so the fewest runs can be over the aim.
              ? t("vui.coarsest", { n: ranges.length, runs: num(runs) })
              : t("vui.aim", { runs: num(target) })}</small></span></label>
          <div role="radiogroup" aria-label={t("vui.gridExtra.aria")} className="fx-vary-grid-extra">
            <label><input type="radio" name="fx-vary-grid" checked={gridExtra === "none"} onChange={() => setGridExtra("none")} /> {t("vui.gridExtra.none")}</label>
            <label><input type="radio" name="fx-vary-grid" checked={gridExtra === "refine"} onChange={() => setGridExtra("refine")} /> {t("vui.gridExtra.refine")}</label>
            <label><input type="radio" name="fx-vary-grid" checked={gridExtra === "roll"} onChange={() => setGridExtra("roll")} /> {t("vui.gridExtra.roll")}</label>
          </div>
          {refining && <span className="fx-vary-refine-terms">
            <label>{t("vui.refine.by")}<select value={refineAs.by} onChange={e => { const value = e.target.value; setRefine(r => ({ ...r, by: value })); }}>{refineBys.map(b => <option key={b} value={b}>{HEIGHT_NAMES[b] ?? b}</option>)}</select></label>
            <label>{t("vui.refine.stages")}<select value={refine.stages} onChange={e => { const value = e.target.value; setRefine(r => ({ ...r, stages: Number(value) })); }}>{[1, 2, 3].map(n => <option key={n} value={n}>{t("vui.times", { n })}</option>)}</select></label>
            <label>{t("vui.refine.around")}<select value={refine.around} onChange={e => { const value = e.target.value; setRefine(r => ({ ...r, around: Number(value) })); }}>{[1, 2, 3, 4, 5].map(n => <option key={n} value={n}>{t("vui.count", { n })}</option>)}</select></label>
            <label>{t("vui.minTrades.pre")}<input type="number" inputMode="numeric" min={0} step={1} className="fx-vary-min" aria-label={t("vui.minTrades.aria")} value={refine.min_trades} onChange={e => { const value = e.target.value; setRefine(r => ({ ...r, min_trades: Math.max(0, Math.floor(Number(value) || 0)) })); }} />{t("vui.minTrades.post")}</label>
          </span>}
          {rolling && <span className="fx-vary-refine-terms">
            <label>{t("vui.learn")}<select aria-label={t("vui.learn")} value={String(learn)} onChange={e => { const value = e.target.value; setLearn(value === "all" ? "all" : Number(value)); }}>
              {[5, 10, 20, 60, 120].map(n => <option key={n} value={n}>{t("vui.learn.days", { n })}</option>)}<option value="all">{t("vui.learn.all")}</option></select></label>
            <label>{t("vui.apply")}<select aria-label={t("vui.apply")} value={apply} onChange={e => setApply(Number(e.target.value))}>{[1, 5, 20].map(n => <option key={n} value={n}>{t("vui.apply.days", { n })}</option>)}</select></label>
            <label>{t("vui.roll.pre")}<input type="number" inputMode="numeric" min={0} step={1} className="fx-vary-min" aria-label={t("vui.roll.aria")} value={rollTrades} onChange={e => setRollTrades(e.target.value)} />{t("vui.minTrades.post")}</label>
          </span>}
          <label><input type="checkbox" checked={chancing && !refining} disabled={refining} onChange={e => setChancing(e.target.checked)} /> {t("vui.chance")}{refining ? <small className="muted">{t("vui.chance.refining")}</small>
            : chance && <small className="muted">{t("vui.chance.note")}</small>}</label>
        </div>}
      </div>
      {/* A crypto symbol goes with the other crypto symbols only (their pairs are the symbols with minutes taken in). */}
      {!madeUp && <details className="fx-vary-pairs" ref={pairsBox} onToggle={e => {
        if (!e.currentTarget.open || pairs) return;
        const onError = (err: unknown) => setError(err instanceof ApiError ? err.message : String(err));
        if (crypto) cryptoApi.symbols().then(r => setPairs(r.pairs.filter(p => p.held).map(p => p.pair)), onError);
        else fxViewApi.pairs().then(r => setPairs(r.pairs.filter(p => p.held && !p.synthetic).map(p => p.pair)), onError);
      }}>
        <summary>{crypto ? t("vui.others.symbols") : t("vui.others.pairs")}{several ? t("vui.others.count", { n: assets.length, unit }) : ""}</summary>
        {crypto ? <p className="muted">{own ? t("vui.others.symbols.own", { own: own.replace("_", "/") }) : ""}{t("vui.others.symbols.note")}</p>
          : <p className="muted">{own ? t("vui.others.pairs.own", { own: own.replace("_", "/") }) : ""}{t("vui.others.pairs.note")}</p>}
        {pairs === undefined ? <p role="status">{t("vui.others.loading", { unit })}</p> : <div className="fx-vary-pair-list">{pairs.map(p => <label key={p}>
          <input type="checkbox" checked={p === own || others.includes(p)} disabled={p === own}
            onChange={e => { const checked = e.target.checked; setOthers(o => checked ? [...o, p] : o.filter(x => x !== p)); }} /> {p.replace("_", "/")}</label>)}</div>}
      </details>}
    </section>

    }
    <section className="fx-vary-step" aria-label={t("vui.run.aria")}>
      <h4><span className="fx-vary-no">3</span>{t("vui.run.title")}</h4>
      <p className="fx-vary-run">
        <button type="button" disabled={Boolean(why) || busy} onClick={() => void run()}>{busy ? t("vui.run.busy") : what === "auto" ? t("vui.run.auto") : what === "chosen" ? t("vui.run.chosen") : chosen.length && !bad ? t("vui.run.n", { most: `${searching || refining ? t("vui.run.n.max") : ""}${num(most)}` }) : t("vui.run.own")}</button>
        {" "}<button type="button" className="secondary" disabled={!busy || arriving?.job === undefined || stopping} onClick={() => void cancel()}>{stopping ? t("vui.stopping") : t("vui.stop")}</button>
        {stopping && <small className="muted">{t("vui.stopping.note", { more: assets.length > 1 ? t("vui.stopping.more", { unit }) : "" })}</small>}
        {busy && staging && <>{" "}<button type="button" className="secondary" disabled={arriving?.job === undefined || stopping || Boolean(arriving?.finishing)} onClick={() => void finish()}>{arriving?.finishing ? t("vui.finishing") : t("vui.finish")}</button></>}
        {" "}<small className="muted">{busy ? (arriving?.job === undefined ? t("vui.wait.queue") : arriving?.finishing ? t("vui.wait.finishing") : t("vui.wait.stop", { more: staging ? t("vui.wait.stop.more") : "" })) : t("vui.wait.idle")}
          {busy ? "" : ` ${t("vui.limit")}`}
          {busy ? "" : last ? t("vui.estimate", { time: durationText(last.ms / (last.runs * (last.pairs ?? 1)) * most * assets.length), runs: num(last.runs), pairs: (last.pairs ?? 1) > 1 ? t("vui.estimate.pairs", { n: last.pairs ?? 1, unit }) : "", took: durationText(last.ms), max: last.max ? t("vui.estimate.max", { max: num(last.max), runs: num(last.runs) }) : "" }) : t("vui.estimate.none")}</small>
      </p>
      {unkeptNote && <p className="muted">{unkeptNote}</p>}
      {why && !busy && <p role="status" className="strategy-blocked">{why}</p>}
      {error && <p role="alert">{error}</p>}
    </section>

    {arriving && <div className="fx-vary-live">
      <p>{arriving.cancelled ? (arriving.rows.length > 0 ? t("vui.cancelled.some", { done: num(arriving.rows.length), total: num(arriving.total) })
        : t("vui.cancelled.none", { more: arriving.tried ? t("vui.cancelled.tried", { tried: num(arriving.tried), pairs: arriving.pairs ?? 0, unit }) : "" }))
        : ended ? <>{tn("vui.done", { asked: arriving.asked ? t("vui.done.asked") : "", total: num(arriving.total), stages: stagesText(arriving.stages), finished: arriving.finished !== undefined ? t("vui.done.finished", { n: arriving.finished }) : "", max: arriving.max && arriving.total < arriving.max && arriving.finished === undefined ? t("vui.done.max", { max: num(arriving.max) }) : "", page: arriving.page ? tn("vui.done.page", { link: <a href={arriving.page}>{t("vui.done.open")}</a> }) : "" })}</>
        : t("vui.drawing", { done: num(arriving.rows.length), total: num(arriving.total), stages: stagesText(arriving.stages), max: arriving.max ? t("vui.drawing.max", { max: num(arriving.max) }) : "", tried: triedText(arriving, unit), left: leftText(arriving) })}</p>
      {ended && !arriving.cancelled && fxDataNote(arriving.answer?.fx_data) && <p className="muted fx-data-note">{fxDataNote(arriving.answer?.fx_data)}</p>}
      {arriving.pairs && !ended && !arriving.cancelled && <progress className="fx-vary-tried" aria-label={t("vui.progress.aria", { unit })} max={(arriving.max ?? arriving.total) * arriving.pairs} value={arriving.tried ?? 0} />}
      {arriving.decided && <div className="fx-vary-decided">
        <p>{t("vui.decided.lead")}{arriving.decided.names.map(d => { const i = arriving.infos?.[d.name]; const fmt = (v: number) => valueText(i, v); return t("vui.decided.one", { label: i?.label ?? d.name, from: fmt(d.from), to: fmt(d.to) }); }).join(t("varyf.sep"))}{t("vui.decided.note")}</p>
        {(arriving.decided.left_out ?? []).length > 0 && <details><summary>{t("vui.leftOut", { n: arriving.decided.left_out!.length })}</summary>
          <ul>{arriving.decided.left_out!.map((l, i) => { const n = numberOf(l.name ?? undefined, l.value); return <li key={i}>{n?.label ?? l.name ?? l.places?.join(dotSep()) ?? t("vui.number")}{t("vui.leftOut.item", { text: n?.text ?? numberText(l.value), why: l.why })}</li>; })}</ul></details>}
      </div>}
      {data && (arriving.searched
        ? <details className="fx-vary-points" open><summary>{t("vui.points.summary")}</summary>
          <FxVarySample data={data} total={arriving.total} live={!ended && !arriving.cancelled} query={arriving.trial?.query} pair={arriving.trial?.pair} first={firstPlace(arriving.answer)} minTrades={arriving.answer?.narrow?.min_trades} held={arriving.answer?.hold?.from} /></details>
        : <FxVaryTerrain data={data} total={arriving.total} live={!ended && !arriving.cancelled} axes={arriving.axes} query={arriving.trial?.query} pair={arriving.trial?.pair} labels={labelsOf(infos)} />)}
      {arriving.searched && data && arriving.answer && arriving.trial && <FxVarySlice written={arriving.trial.query} answer={arriving.answer} data={data} pair={arriving.trial.pair} infos={infos} auto={false} kept={!unkeptNote} />}
      {arriving.searched && data && arriving.answer && <FxVaryFindings answer={arriving.answer} data={data} names={infos} onApply={onApply ? writeBack : undefined} next={{
        pairs: () => { const d = pairsBox.current; if (d) { d.open = true; d.scrollIntoView({ block: "center" }); } },
        longer: () => { const i = document.querySelector<HTMLInputElement>("input[data-period-from]"); i?.scrollIntoView({ block: "center" }); i?.focus(); },
      }} />}
      {applied && <p role="status" className="fx-vary-applied">{t("vui.applied", { applied })}</p>}
      {!arriving.searched && arriving.answer && <VaryChecks answer={arriving.answer} pips={arriving.pips ?? true} />}
    </div>}
  </details>;
}
