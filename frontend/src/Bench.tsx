import { useEffect, useRef, useState } from "react";
import { ApiError, benchApi, type BenchPower, type BenchReport, type BenchState, type BenchStep, type BenchStepTime, type BenchTickReport } from "./api";
import { accelBusy, accelPolls, useAccelPart } from "./benchAccel";
import { BenchSend, type BenchToSend } from "./BenchSend";
import { rateText } from "./benchText";
import "./bench.css";

/** The results of this browser's runs, newest kept: nothing leaves this machine (docs/spec/runtime.md §1). */
const KEY = "qrp.bench.results";
const KEPT = 50;
/** How often the run is asked after while it goes. */
const POLL_MS = 400;

export type BenchResult = BenchReport & { at: number };
/** A run of the rate-to-signal bench, kept apart (its number is a time, the smaller the faster). */
export type BenchTickResult = BenchTickReport & { at: number };
const TICK_KEY = "qrp.bench.tick";

/**
 * The bench a build runs when none is named, and the one an older kept result was: the one listed, compared and sent. There is no
 * choice of bench (2026-12-19: no choice of bench, so that the choices do not multiply what is totalled): one press measures the time
 * from a rate to its signal first, then this one (「同時に測って。そんくらい待てるはず」), this one last so that its run is the one sent.
 */
const SINGLE = "fx-sma-1";
/** The benches in words (2026-12-17; an unknown one keeps its own name). */
const BENCH_NAMES: Record<string, string> = { "fx-sma-1": "1通り", "fx-sma-mt-1": "多くの通りを同時に（マルチ）", "fx-tick-1": "ティックから合図まで" };
/** The bench of a time (2026-12-18: the time bench is shown, and kept to be improved). */
const TICK = "fx-tick-1";
/** The multi bench: bars × variants a second (the user 2026-12-19). */
const MULTI = "fx-sma-mt-1";
const isTick = (r: BenchReport | BenchTickReport | null | undefined): r is BenchTickReport => typeof (r as BenchTickReport | undefined)?.median_ms === "number";
const benchName = (b: string) => BENCH_NAMES[b] ?? b;
const benchOf = (r: { bench?: string }) => r.bench || SINGLE;
/** A rate as read: 万 or 億 bars a second; a multi run counts the bars of every variant (the user 2026-12-19). */
const unit = "本/秒";

export function readResults(): BenchResult[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((r): r is BenchResult => typeof r?.at === "number" && typeof r?.bars_per_second === "number") : [];
  } catch { return []; }
}

function keep(results: BenchResult[]) {
  try { localStorage.setItem(KEY, JSON.stringify(results.slice(-KEPT))); } catch { /* this page only */ }
}
export function readTicks(): BenchTickResult[] {
  try {
    const v = JSON.parse(localStorage.getItem(TICK_KEY) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((r): r is BenchTickResult => typeof r?.at === "number" && typeof r?.median_ms === "number") : [];
  } catch { return []; }
}
function keepTicks(results: BenchTickResult[]) {
  try { localStorage.setItem(TICK_KEY, JSON.stringify(results.slice(-KEPT))); } catch { /* this page only */ }
}
/** A time as read: one decimal below 100 ms. */
const msText = (ms: number) => ms < 100 ? ms.toFixed(1) : Math.round(ms).toLocaleString();

const when = (ms: number) => new Date(ms).toLocaleString("ja-JP", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
/** The build as people read it: a commit hash in its first 8 characters; a release name stays as it is. */
const shortBuild = (build: string) => /^[0-9a-f]{40}$/.test(build) ? build.slice(0, 8) : build;
const machineText = (m: { cpu: string | null; threads: number; os: string; arch: string }) =>
  `${m.cpu ?? "CPU の名前は取れませんでした"}・論理 CPU ${m.threads}・${m.os} ${m.arch}`;

/** The power a run began on, in words (2026-12-20: a Mac on battery in Low Power Mode measured some 50 million where it measured 80 million). */
export function powerText(p: BenchPower): string {
  const source = p.source === "ac" ? "電源につないだ状態" : p.source === "battery" ? "電池で動いている状態" : "電源の状態は取れませんでした";
  const saving = p.low_power === true ? "低電力モード オン" : p.low_power === false ? "低電力モード オフ" : "低電力モードは取れませんでした";
  return `${source}・${saving}`;
}
/** A kept run's machine and power, as listed: the machine when it is another one, the power when the run has it. */
function RunNote({ r, same }: { r: { cpu: string | null; threads: number; os: string; arch: string; power?: BenchPower }; same: boolean | undefined }) {
  const parts = [...(same ? [] : [machineText(r)]), ...(r.power ? [powerText(r.power)] : [])];
  return parts.length > 0 ? <small className="muted">{parts.join("・")}</small> : null;
}

function stepText(step: BenchStep): string {
  if (!step) return "合成の為替の足を作っています…";
  if (step.step === "bars") return `足 ${step.bars.toLocaleString()} 本を作りました。1回目を測っています…`;
  return step.n < step.of ? `${step.n}回目 ${Math.round(step.ms).toLocaleString()} ms。${step.n + 1}回目を測っています…` : "まとめています…";
}

/** 0〜1: where the run is, from its steps (the bars, then the runs). */
function stepShare(step: BenchStep): number {
  if (!step) return 0.05;
  if (step.step === "bars") return 0.25;
  return 0.25 + 0.75 * step.n / step.of;
}

/** `/bench`: measures how fast this machine runs a trial, on synthetic bars made for it, and lists the runs kept in this browser. */
export default function Bench() {
  const [state, setState] = useState<BenchState>();
  const [results, setResults] = useState<BenchResult[]>(readResults);
  const [ticks, setTicks] = useState<BenchTickResult[]>(readTicks);
  const [years, setYears] = useState(3);
  // The benches still to run after the one running, in order (one press runs them all).
  const queue = useRef<string[]>([]);
  // When the run before the next of the queue ended (a run is chained once).
  const chainedAfter = useRef<number | null>(null);
  const [error, setError] = useState("");
  const [now, setNow] = useState(() => Date.now());
  const timer = useRef<number | undefined>(undefined);

  // A run that ended is kept once, by when it ended (also one that ended while the page was closed).
  const take = (s: BenchState) => {
    setState(s);
    // The run before has ended: the next of the press starts (a failed run stops the rest).
    if (!s.running && queue.current.length > 0 && s.ended !== null && s.ended !== chainedAfter.current) {
      chainedAfter.current = s.ended;
      const next = queue.current.shift()!;
      if (s.error) queue.current = [];
      else window.setTimeout(() => run(next, s), 0);
    }
    if (s.last && s.ended !== null) {
      const ended = s.ended, last = s.last;
      if (isTick(last)) {
        setTicks(list => {
          if (list.some(r => r.at === ended)) return list;
          const next = [...list, { ...last, at: ended }];
          keepTicks(next);
          return next;
        });
        return;
      }
      setResults(list => {
        if (list.some(r => r.at === ended)) return list;
        const next = [...list, { ...last, at: ended }];
        keep(next);
        return next;
      });
    }
  };

  const look = () => {
    benchApi.state().then(s => {
      take(s);
      setNow(Date.now());
      window.clearTimeout(timer.current);
      if (s.running || accelPolls(s)) timer.current = window.setTimeout(look, POLL_MS);
    }, e => setError(e instanceof Error ? e.message : String(e)));
  };
  useEffect(() => { look(); return () => window.clearTimeout(timer.current); }, []);

  const yearsOf = (b: string, s?: BenchState) => b === SINGLE ? years : s?.bench_years?.[b]?.default ?? years;
  function run(b: string, s?: BenchState) {
    benchApi.start(yearsOf(b, s), s?.benches ? b : undefined).then(r => { take(r); look(); }, e => {
      queue.current = [];
      setError(e instanceof ApiError && e.code === "BENCH_RUNNING" ? "いま測っています。終わるまでお待ちください。" : e instanceof Error ? e.message : String(e));
      look();
    });
  }
  const start = () => {
    setError("");
    const all = state?.benches ?? [SINGLE];
    // Every bench this build runs, one after another (the user 2026-12-19); fx-sma-1 last.
    const order = [...[TICK, MULTI].filter(b => all.includes(b)), SINGLE];
    chainedAfter.current = state?.ended ?? null;
    queue.current = order.slice(1);
    run(order[0], state);
  };

  const running = state?.running ?? null;
  const part = useAccelPart({ state, busy: !!running || queue.current.length > 0, now, look });
  const clear = () => { keep([]); setResults([]); keepTicks([]); setTicks([]); part.clear(); };

  // Between two runs of a press nothing runs for a moment: the press is still going.
  const going = !!running || queue.current.length > 0 || accelBusy(state);
  const newest = (list: BenchResult[]) => list.reduce<BenchResult | undefined>((a, r) => !a || r.at > a.at ? r : a, undefined);
  const latest = newest(results.filter(r => benchOf(r) === SINGLE));
  const latestTick = ticks.reduce<BenchTickResult | undefined>((a, r) => !a || r.at > a.at ? r : a, undefined);
  const hasTick = state?.benches?.includes(TICK) ?? false;
  const hasMulti = state?.benches?.includes(MULTI) ?? false;
  const multiYears = state?.bench_years?.[MULTI]?.default ?? 1;
  const multis = results.filter(r => benchOf(r) === MULTI && r.years === multiYears).sort((a, b) => b.bars_per_second - a.bars_per_second);
  const latestMulti = newest(results.filter(r => benchOf(r) === MULTI));
  // Only runs of the same years are set side by side: a shorter period reads fewer bars per run.
  const span = state?.bench_years?.[SINGLE];
  const maxYears = span?.max ?? state?.max_years ?? 3;
  const minYears = Math.min(span?.min ?? 1, maxYears);
  // A bench whose period is fixed (min = max, 2026-12-17) shows its period without a choice.
  const fixed = minYears === maxYears;
  // The kept years follow the Service: a fixed period, or a choice out of its range, runs the default.
  useEffect(() => {
    if (span && (years > span.max || years < (span.min ?? 1))) setYears(span.default);
  }, [span?.min, span?.max, span?.default]);
  const what = `${years}年分`;
  const sorted = results.filter(r => r.years === years && benchOf(r) === SINGLE).sort((a, b) => b.bars_per_second - a.bars_per_second);
  // The times, the shortest first; the bar is the time itself (the longer, the slower).
  const times = [...ticks].sort((a, b) => a.median_ms - b.median_ms);
  const longest = times.reduce((m, r) => Math.max(m, r.median_ms), 0) || 1;
  const here = state?.machine;
  const sameMachine = (r: { cpu: string | null; threads: number; os: string; arch: string }) => here && r.cpu === here.cpu && r.threads === here.threads && r.os === here.os && r.arch === here.arch;
  const top = sorted[0]?.bars_per_second ?? 1;
  // Runs of another period or bench (kept from an earlier build) are not set beside these.
  const others = results.length - sorted.length - multis.length;
  // The runs offered to send: the last that ended well of each bench that is sent (2026-12-19 `last_by_bench`, each sent
  // apart); a build before it has only its last run, offered when its bench is sent (`sendable`; before that, every run).
  const toSend: BenchToSend[] = !state ? [] : state.last_by_bench
    ? (state.sendable ?? [SINGLE]).flatMap(b => { const r = state.last_by_bench?.[b]?.report; return r ? [{ bench: b, name: benchName(b), digest: r.digest }] : []; })
    : state.last && (state.sendable ?? [benchOf(state.last)]).includes(benchOf(state.last)) ? [{ bench: benchOf(state.last), name: benchName(benchOf(state.last)), digest: state.last.digest }] : [];

  return <div className="bench">
    <h1>この PC の速さ</h1>
    <p className="muted">合成の為替の1分足（作った値）を一時の場所に作り、移動平均の交差の試算を何回か流して（合計およそ2秒ぶん、3〜20回）、最も速い回を出します{hasTick ? "。その前に、レートを受けてから合図を書き終わるまでの時間も測ります" : ""}。データの契約もキーも要りません。作った足は終わると消し、結果はこのブラウザに残します。外へ送るのは、測った後の「順位のページに送る」を押した時だけです。</p>
    {part.intro}
    <div className="bench-panes">
      <section className="bench-list" aria-labelledby="bench-list-heading">
        <h2 id="bench-list-heading">このブラウザの結果</h2>
        <p className="muted bench-note">{what}で測った回を、1秒あたりの本数の多い順に並べます{fixed ? "" : "（期間を替えると、その回に替わります）"}。</p>
        {sorted.length === 0 ? <p className="muted">{what}の回はまだありません。右の「測る」で測ると、ここに並びます。</p>
          : <RateList label="1秒あたりの本数" runs={sorted} latest={latest} top={top} sameMachine={sameMachine} />}
        {(hasMulti || multis.length > 0) && <>
          <h3>{benchName(MULTI)}</h3>
          <p className="muted bench-note">{multiYears}年分の足に多くの通りを同時に流した回を、「足の本数×通りの数」の1秒あたりの多い順に並べます。上の「1通り」とは数字の意味が違うので並べません。</p>
          {multis.length === 0 ? <p className="muted">{benchName(MULTI)}の回はまだありません。</p>
            : <RateList label={benchName(MULTI)} runs={multis} latest={latestMulti} top={multis[0].bars_per_second} sameMachine={sameMachine} />}
        </>}
        {others > 0 && <p className="muted bench-note">ほかの期間や種目で測った回が {others} 件あります。数字の意味が違うので並べていません（「一覧を消す」で一緒に消えます）。</p>}
        {(hasTick || times.length > 0) && <>
          <h3>{benchName(TICK)}</h3>
          <p className="muted bench-note">時間の短い順に並べます。棒は時間の長さです。順位のページには送りません。</p>
          {times.length === 0 ? <p className="muted">{benchName(TICK)}の回はまだありません。</p>
            : <ol aria-label={benchName(TICK)}>{times.map(r => <li key={r.at} className={r === latestTick ? "bench-latest" : undefined}>
              <div className="bench-row-head">
                <span>{when(r.at)}{r.build ? `・版 ${shortBuild(r.build)}` : ""}{r === latestTick && <small className="bench-mark">最新</small>}</span>
                <strong>{msText(r.median_ms)}<small> ms</small></strong>
              </div>
              <div className="bench-bar" aria-hidden="true"><span style={{ width: `${Math.max(2, 100 * r.median_ms / longest)}%` }} /></div>
              <RunNote r={r} same={sameMachine(r)} />
            </li>)}</ol>}
        </>}
        {(results.length > 0 || ticks.length > 0 || part.hasEarlier) && <button type="button" className="secondary" onClick={clear}>一覧を消す</button>}
      </section>
      <section className="bench-run" aria-labelledby="bench-run-heading">
        <h2 id="bench-run-heading">測る</h2>
        {state && <p className="muted">{machineText(state.machine)}{state.machine.power ? `・今は${powerText(state.machine.power)}` : ""}</p>}
        <div className="bench-controls">
          {fixed ? <span className="muted">期間 {maxYears}年分</span>
            : <label>期間 <select value={years} onChange={e => setYears(Number(e.target.value))} disabled={going}>
              {Array.from({ length: maxYears - minYears + 1 }, (_, i) => minYears + i).map(y => <option key={y} value={y}>{y}年分</option>)}
            </select></label>}
          <button type="button" onClick={start} disabled={!state || going}>{going ? "測っています…" : "測る"}</button>
        </div>
        {(hasTick || hasMulti) && <p className="muted bench-note">「測る」を押すと、{[...(hasTick ? [`${benchName(TICK)}（レートを受けてから、1分足を確定し、結び付けた Strategy の合図を書き終わるまでの時間。120回測って中央値）`] : []), ...(hasMulti ? [`${benchName(MULTI)}（値を振る時と同じ道で、同じ足に多くの通りを同時に流す）`] : [])].join("、")}を測り、最後に1秒あたりの本数（1通り）を測ります。1つずつ続けて測ります。この PC の中だけで測り、取引先・プロバイダーは使いません。</p>}
        <p className="muted bench-note">夜の計算・データの取得・ほかの試算と重なると、数字が下がります。電池で動いている時や低電力モード（Windows は節電機能）の時も下がります（Mac で約8,000万本/秒が約5,000万本/秒になった例があります）。測った時の電源の状態は、結果に添えます。測る間、この PC の処理がふさがります。</p>
        {error && <p role="alert">{error}</p>}
        {running && <div role="status" className="bench-progress">
          <progress value={stepShare(running.step)} max={1} aria-label="進み具合" />
          <span>{stepText(running.step)}（{running.bench && running.bench !== SINGLE ? `${benchName(running.bench)}・` : ""}{running.years}年分、{Math.max(0, Math.round((now - running.since) / 1000))}秒）</span>
        </div>}
        {!going && state?.error && <p role="alert">測れませんでした: {state.error}</p>}
        {!going && latest && <BenchResultView result={latest} />}
        {!going && toSend.length > 0 && <BenchSend key={toSend.map(r => r.digest).join("-") + state?.ended} runs={toSend} />}
        {!going && latestMulti && <BenchResultView result={latestMulti} label={`${benchName(MULTI)}の最新の結果`} />}
        {!going && latestTick && <BenchTickView result={latestTick} />}
      </section>
    </div>
    {part.box}
  </div>;
}

/** The steps of a run in words (an unknown step keeps its own name). */
const STEP_NAMES: Record<string, string> = {
  read: "足を読む", eval: "式の計算", trade: "売買の追いかけ", result: "結果づくり",
  // A multi run's two steps.
  make: "通りの用意", runs: "通りを流す",
  // The rate-to-signal bench's.
  bar: "足の確定と引き渡し", query: "規則の用意", view: "データを開く", tail: "リアルタイムの足をつなぐ", bars: "足の列を読む",
  columns: "式の計算", rules: "規則をたどって合図を決める", other: "その他（スレッドの起動・書き出し）",
};

/** The fastest run's time by step, folded under the one score. */
function StepTimes({ steps, best, title = "最も速い回の内訳", note = "合計が最も速い回の時間です。どの段が重いかの目安で、段ごとの順位はありません。" }: { steps: BenchStepTime[]; best: number; title?: string; note?: string }) {
  const total = steps.reduce((a, s) => a + s.ms, 0) || best || 1;
  return <details className="bench-steps">
    <summary>{title}</summary>
    <table aria-label={title}>
      <tbody>{steps.map(s => <tr key={s.name}>
        <th scope="row">{STEP_NAMES[s.name] ?? s.name}</th>
        <td className="num">{s.ms < 1 ? s.ms.toFixed(2) : s.ms < 10 ? s.ms.toFixed(1) : Math.round(s.ms).toLocaleString()} ms</td>
        <td className="num">{Math.round(100 * s.ms / total)}%</td>
        <td className="bench-steps-bar" aria-hidden="true"><span style={{ width: `${Math.max(1, 100 * s.ms / total)}%` }} /></td>
      </tr>)}</tbody>
    </table>
    <small className="muted">{note}</small>
  </details>;
}

/** The runs of one bench counted a second, the most first; the bar is the share of the most. */
function RateList({ label, runs, latest, top, sameMachine }: {
  label: string; runs: BenchResult[]; latest?: BenchResult; top: number; sameMachine: (r: BenchResult) => boolean | undefined;
}) {
  return <ol aria-label={label}>{runs.map(r => <li key={r.at} className={r === latest ? "bench-latest" : undefined}>
    <div className="bench-row-head">
      <span>{when(r.at)}・{r.years}年分{r === latest && <small className="bench-mark">最新</small>}</span>
      <strong>{rateText(r.bars_per_second)}<small> {unit}</small></strong>
    </div>
    <div className="bench-bar" aria-hidden="true"><span style={{ width: `${Math.max(2, 100 * r.bars_per_second / (top || 1))}%` }} /></div>
    <RunNote r={r} same={sameMachine(r)} />
  </li>)}</ol>;
}

function BenchResultView({ result: r, label = "最新の結果" }: { result: BenchResult; label?: string }) {
  return <div className="bench-result" aria-label={label}>
    <p className="bench-score"><strong>{rateText(r.bars_per_second)}</strong> {unit}</p>
    {r.points ? <p className="muted">全部の通りの足を合わせた本数です（{r.points.toLocaleString()} 通り × {r.bars.toLocaleString()} 本を1回で）。</p> : null}
    <dl>
      <dt>最も速い回</dt><dd>{Math.round(r.best_ms).toLocaleString()} ms（{r.runs_ms.length}回: {r.runs_ms.map(ms => Math.round(ms).toLocaleString()).join("・")} ms）</dd>
      <dt>足の本数</dt><dd>{r.bars.toLocaleString()} 本{r.points ? "（1通りあたり）" : ""}（{r.years}年分、作るのに {(r.generate_ms / 1000).toFixed(1)} 秒）</dd>
      {r.points ? <><dt>通りの数</dt><dd>{r.points.toLocaleString()} 通り</dd></> : null}
      <dt>取引の数</dt><dd>{r.trades.toLocaleString()}{r.points ? " （全部の通りの合計）" : ""}</dd>
      <dt>照合値</dt><dd><code>{r.digest}</code> <small className="muted">同じ期間なら、どの PC でも同じ値になります（同じ問題を解いた印）</small></dd>
      <dt>メモリの下限</dt><dd>{r.floor_ms.toFixed(1)} ms の {Math.round(r.over_floor)} 倍 <small className="muted">読む列をメモリから写すだけの時間との比</small></dd>
      {r.power && <><dt>電源</dt><dd>{powerText(r.power)} <small className="muted">測り始めた時</small></dd></>}
      <dt>測り</dt><dd>{benchName(benchOf(r))}（{benchOf(r)}）{r.build ? `・版 ${shortBuild(r.build)}` : ""}・{when(r.at)}</dd>
    </dl>
    {r.steps && r.steps.length > 0 && <StepTimes steps={r.steps} best={r.best_ms} />}
  </div>;
}

/** The latest run of the rate-to-signal bench: the median time, and how it was measured. */
function BenchTickView({ result: r }: { result: BenchTickResult }) {
  const left = r.runs_ms && r.samples !== undefined ? r.runs_ms.length - r.samples : undefined;
  return <div className="bench-result" aria-label="ティックから合図までの最新の結果">
    <p className="bench-score"><strong>{msText(r.median_ms)}</strong> ms <small className="muted">中央値・小さいほど速い</small></p>
    <dl>
      {r.p95_ms !== undefined && <><dt>95%</dt><dd>{msText(r.p95_ms)} ms <small className="muted">測った回の95%がこの時間以内</small></dd></>}
      {r.best_ms !== undefined && <><dt>最も速い回</dt><dd>{msText(r.best_ms)} ms</dd></>}
      {r.samples !== undefined && <><dt>測った回数</dt><dd>{r.samples.toLocaleString()} 回{left !== undefined && left > 0 ? `（最初の ${left} 回を除く）` : ""}</dd></>}
      <dt>足</dt><dd>{r.frame_bars !== undefined ? `${r.frame === "m5" ? "5分足" : r.frame ?? ""} ${r.frame_bars.toLocaleString()} 本` : ""}{r.frame_bars !== undefined ? "（" : ""}1分足 {r.bars.toLocaleString()} 本、{r.years}年分{r.frame_bars !== undefined ? "）" : ""}</dd>
      {r.signals !== undefined && <><dt>確定した足</dt><dd>{r.signals.toLocaleString()} 本{r.calls !== undefined ? `・書いた合図 ${r.calls.toLocaleString()}` : ""}</dd></>}
      <dt>照合値</dt><dd><code>{r.digest}</code> <small className="muted">どの PC でも同じ値になります（同じ問題を解いた印）</small></dd>
      {r.power && <><dt>電源</dt><dd>{powerText(r.power)} <small className="muted">測り始めた時</small></dd></>}
      <dt>測り</dt><dd>{benchName(TICK)}（{TICK}）{r.build ? `・版 ${shortBuild(r.build)}` : ""}・{when(r.at)}</dd>
    </dl>
    {r.steps && r.steps.length > 0 && <StepTimes steps={r.steps} best={r.median_ms} title="段ごとの時間" note="どの段が重いかの目安です。足の列を読む段は、足の本数に比例します。" />}
  </div>;
}
