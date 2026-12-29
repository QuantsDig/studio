// 移動平均を試す: the entrance of the demo. Two settings of the moving averages' bars, each tried once on the made-up pair
// DIG/JPY (XTS_JPY, invented prices) by a script that is never saved, its trades laid over the pair's chart, one chart above the other
// on the same span, so where the trades are can be compared. Nothing is saved: no Strategy, no result (the Service keeps no trial of the
// made-up pair, runtime.md 1.6.2). Facts only: the trades and their totals, no judgement.
import { useEffect, useMemo, useRef, useState } from "react";
import { ApiError, fxViewApi, qqlApi, setupApi, type FxPairRow } from "./api";
import { Candles, clampSpan, useBars } from "./FxView";
import { DAY, HOUR, MADE_UP_PAIR, jstText, summaryText, tradeMarks, trialTotals, type TradeMark } from "./fxViewLogic";
import type { Overlay } from "./indicators";
import { Link } from "./nav";
import { DEFAULTS, DEMO_FRAME, MADE_UP_ASSET, exampleScript, type Setting } from "./demoScript";
import { usePublicDemo } from "./publicDemo";
import "./qql.css";
import "./fx-view.css";

export { MADE_UP_ASSET } from "./demoScript";
const FRAME = DEMO_FRAME;
/** How often a page waiting for the made-up pair's bars asks again (the first 30 days take about 10 seconds to make). */
export const READY_EVERY = 3_000;
/** Said where a trial was refused because the made-up pair was switched off meanwhile. */
const OFF_NOTE = "架空のペア DIG/JPY が切ってあります。データ設定の「架空のペア」で「DIG/JPY を出す」を押すと試せます。";
/** The bars a moving average may be, as the chart's SMA allows. */
const MOST_BARS = 1000;

export type { Setting } from "./demoScript";
export { DEFAULTS, exampleScript } from "./demoScript";

/** Why a setting cannot be tried, or undefined. */
export function settingWhy({ short, long }: Setting): string | undefined {
  if (![short, long].every(n => Number.isInteger(n) && n >= 1 && n <= MOST_BARS)) return `本数は1から${MOST_BARS.toLocaleString()}の整数で入れます`;
  if (short >= long) return "短い方の本数は、長い方より小さくします";
  return undefined;
}

type Trial = { marks: TradeMark[]; total: number; truncated: boolean; summary?: unknown; setting: Setting };
type Waiting = "off" | "preparing" | undefined;

/** Reads the made-up pair's row until its bars are in (the place makes 30 days when switched on), or says it is off. */
function useMadeUpPair(): { row?: FxPairRow; waiting: Waiting; error: string } {
  const [row, setRow] = useState<FxPairRow>();
  const [waiting, setWaiting] = useState<Waiting>("preparing");
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true, timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      try {
        const on = (await setupApi.snapshot()).fx_synthetic?.on;
        if (!live) return;
        if (on === false) { setWaiting("off"); setRow(undefined); }
        else {
          const found = (await fxViewApi.pairs()).pairs.find(p => p.pair === MADE_UP_PAIR);
          if (!live) return;
          if (found?.held) { setRow(found); setWaiting(undefined); setError(""); return; }
          setWaiting("preparing");
        }
        setError("");
      } catch (e) { if (live) setError(e instanceof Error ? e.message : String(e)); }
      if (live) timer = setTimeout(look, READY_EVERY);
    };
    look();
    return () => { live = false; clearTimeout(timer); };
  }, []);
  return { row, waiting, error };
}

/** The end of what the chart may show: the newest bar's start, or the last day held. */
const endOf = (row: FxPairRow) => Math.max(row.last?.t ?? 0, row.live_to ?? 0, row.held!.last_day);

export default function DemoTry() {
  const { row, waiting, error } = useMadeUpPair();
  const [settings, setSettings] = useState<[Setting, Setting]>(DEFAULTS);
  const [typed, setTyped] = useState<string[][]>(DEFAULTS.map(s => [String(s.short), String(s.long)]));
  const [trials, setTrials] = useState<(Trial | undefined)[]>([undefined, undefined]);
  const [notes, setNotes] = useState<string[]>(["", ""]);
  const [busy, setBusy] = useState(false);
  const [waitingFor, setWaitingFor] = useState<"preparing" | "busy">();
  const run = useRef(0);
  const publicDemo = usePublicDemo();

  const read = (k: number): Setting => ({ short: Number(typed[k][0]), long: Number(typed[k][1]) });
  const whys = [0, 1].map(k => settingWhy(read(k)));

  async function tryOne(k: number, setting: Setting, from: string, to: string, ticket: number): Promise<"ready" | "preparing" | "busy" | "off"> {
    try {
      // The asset is written in the query too: the Service runs a trial on the made-up place by the query's asset (a script naming it is not enough).
      const r = await qqlApi.runQuery({ kind: "fx_trial", asset: MADE_UP_ASSET, strategy: { definition: { script: exampleScript(setting) } }, from, to, slippage_bps: 0, limit: 5000, order: "desc" });
      if (run.current !== ticket) return "ready";
      const result = r as unknown as { columns: string[]; rows: unknown[][]; total_rows: number; truncated: boolean; summary?: unknown };
      setTrials(t => t.map((x, i) => i === k ? { marks: tradeMarks(result.columns, result.rows), total: result.total_rows, truncated: result.truncated, summary: result.summary, setting } : x));
      setNotes(n => n.map((x, i) => i === k ? "" : x));
      return "ready";
    } catch (e) {
      if (e instanceof ApiError && e.code === "FX_SYNTHETIC_NOT_READY") return "preparing";
      // The public demo holds a few trials at once and refuses one more at once (429 PUBLIC_DEMO_BUSY, runtime.md 1.6.3): ask again shortly.
      if (e instanceof ApiError && e.code === "PUBLIC_DEMO_BUSY") return "busy";
      if (e instanceof ApiError && e.code === "FX_SYNTHETIC_OFF") {
        if (run.current === ticket) setNotes(n => n.map((x, i) => i === k ? OFF_NOTE : x));
        return "off";
      }
      if (run.current === ticket) setNotes(n => n.map((x, i) => i === k ? (e instanceof Error ? e.message : String(e)) : x));
      return "ready";
    }
  }

  async function tryBoth() {
    if (!row || whys.some(Boolean)) return;
    const ticket = ++run.current;
    const next: [Setting, Setting] = [read(0), read(1)];
    setSettings(next);
    // The script shown is the new one at once: the last results, of the scripts before, go with them. A setting
    // whose trial fails says why and shows no marks of an earlier setting; one waiting (409・429) shows none until its answer.
    setTrials([undefined, undefined]);
    setNotes(["", ""]);
    setBusy(true);
    const from = jstText(row.held!.first_day).slice(0, 10), to = jstText(endOf(row) + DAY).slice(0, 10);
    // The place answers 409 FX_SYNTHETIC_NOT_READY while it makes its bars: wait and ask again, as long as this is the latest press.
    // Only the settings still waiting are sent again (a setting answered stays as it is).
    let pending = [0, 1];
    for (;;) {
      const answers = await Promise.all(pending.map(k => tryOne(k, next[k], from, to, ticket)));
      if (run.current !== ticket) return;
      pending = pending.filter((_, i) => answers[i] === "preparing" || answers[i] === "busy");
      const wait = answers.includes("preparing") ? "preparing" : answers.includes("busy") ? "busy" : undefined;
      setWaitingFor(wait);
      if (!wait) break;
      await new Promise(done => setTimeout(done, READY_EVERY));
      if (run.current !== ticket) return;
    }
    setBusy(false);
  }

  // The first try once the pair is there.
  const tried = useRef(false);
  useEffect(() => { if (row && !tried.current) { tried.current = true; tryBoth(); } }, [row]);
  useEffect(() => () => { run.current++; }, []);

  return <div className="demo-try synthetic-data">
    <h1>移動平均を試す</h1>
    <p>移動平均の本数を変えると、売買する場所はどう変わるか。2つの設定で同じ期間を試して、売買の位置を上下のチャートに並べます。</p>
    <p className="muted" role="note">架空のペア DIG/JPY の合成データ（作った値）で試します。実在の相場・成績ではありません。試した結果も Strategy も保存しません。</p>
    {waiting === "off" ? <p role="status">架空のペア DIG/JPY が切ってあります。<Link href="/setup#setup-fx-synthetic">データ設定</Link>の「架空のペア」で「DIG/JPY を出す」を押すと試せます。</p>
      : (waiting === "preparing" || waitingFor === "preparing") ? <p role="status" className="demo-try-wait">合成データを用意しています（初回は10〜20秒ほどかかります）…</p>
      : waitingFor === "busy" ? <p role="status" className="demo-try-wait">ほかの試算が混んでいます。{(READY_EVERY / 1000).toLocaleString()}秒ごとに送り直しています…</p>
      : null}
    {error && <p role="alert">Service に接続できません: {error}（{(READY_EVERY / 1000).toLocaleString()}秒ごとに確かめ直しています）</p>}
    <form className="demo-try-settings" onSubmit={e => { e.preventDefault(); tryBoth(); }}>
      {[0, 1].map(k => <fieldset key={k}>
        <legend>設定{k === 0 ? "A" : "B"}</legend>
        <label>短い移動平均 <input type="number" inputMode="numeric" min={1} max={MOST_BARS} value={typed[k][0]} onChange={e => { const v = e.target.value; setTyped(t => t.map((x, i) => i === k ? [v, x[1]] : x)); }} /> 本</label>
        <label>長い移動平均 <input type="number" inputMode="numeric" min={1} max={MOST_BARS} value={typed[k][1]} onChange={e => { const v = e.target.value; setTyped(t => t.map((x, i) => i === k ? [x[0], v] : x)); }} /> 本</label>
        {whys[k] && <small role="alert">{whys[k]}</small>}
      </fieldset>)}
      <button type="submit" disabled={!row || busy || whys.some(Boolean)}>{busy ? "試しています…" : "2つの設定で試す"}</button>
      <small className="muted">どちらも15分足。短い線が長い線を上に抜けた足のあとで買い、下に抜けた足のあとで手じまいます（買いだけ、1単位、費用0）。</small>
    </form>
    {row && <Charts row={row} trials={trials} notes={notes} settings={settings} />}
    <details className="demo-try-script">
      <summary>試している Strategy の式（保存しません）</summary>
      {settings.map((s, k) => <section key={k} aria-label={`設定${k === 0 ? "A" : "B"}の式`}>
        <h3>設定{k === 0 ? "A" : "B"}</h3>
        <pre><code>{exampleScript(s)}</code></pre>
      </section>)}
      <p className="muted">{publicDemo ? "同じ式は「新しいStrategy」でも試算できます（公開デモでは保存しません）。" : "同じ式を「新しいStrategy」に書くと、編集画面で試算・保存できます。"}</p>
    </details>
    {!publicDemo && <p className="muted">Web デモで Strategy を保存して合図を結び付けた時、合図の判断は画面を見ている間だけ動きます。閉じていた間の分は、後から出ません。</p>}
  </div>;
}

/** The two charts on one span: each setting's trades over the pair's bars, with its two averages drawn. */
function Charts({ row, trials, notes, settings }: { row: FxPairRow; trials: (Trial | undefined)[]; notes: string[]; settings: [Setting, Setting] }) {
  const first = row.held!.first_day, end = endOf(row);
  const bounds = useMemo(() => ({ end, first, widest: end - first + DAY, minSpan: 6 * HOUR, pad: HOUR }), [end, first]);
  const [span, setSpanNow] = useState(() => clampSpan(end - 5 * DAY, end + 2 * HOUR, bounds));
  const setSpan = (s: { from: number; to: number }) => setSpanNow(clampSpan(s.from, s.to, bounds));
  return <>
    {[0, 1].map(k => <OneChart key={k} name={`設定${k === 0 ? "A" : "B"}`} row={row} span={span} setSpan={setSpan} trial={trials[k]} note={notes[k]} setting={trials[k]?.setting ?? settings[k]} />)}
    <p className="muted">チャートはどちらも同じ範囲を見ます（片方を動かすと、もう片方も動きます）。線は短い移動平均（紫）と長い移動平均（茶）、印は試算の売買です。</p>
  </>;
}

function OneChart({ name, row, span, setSpan, trial, note, setting }: {
  name: string; row: FxPairRow; span: { from: number; to: number }; setSpan: (s: { from: number; to: number }) => void;
  trial?: Trial; note: string; setting: Setting;
}) {
  const first = row.held!.first_day, end = endOf(row);
  const { kept, keptFrame, version, error } = useBars(row.pair, FRAME, span, first, end);
  const overlay: Overlay = useMemo(() => ({ sma: { on: true, p: [setting.short] }, sma2: { on: true, p: [setting.long] } }), [setting.short, setting.long]);
  const totals = trial ? trialTotals(trial.summary) : undefined;
  return <section className="demo-try-chart" aria-label={`${name}のチャート`}>
    <h2>{name}: 短い {setting.short}本・長い {setting.long}本</h2>
    {trial && <p className="fx-trial-sums" aria-label={`${name}の試算の合計`}>{totals ? summaryText(totals) : "決済した取引なし"}{trial.truncated && `（印は新しい${trial.marks.length.toLocaleString()}回）`}</p>}
    {note && <p role="alert" className="fx-view-note">{note}</p>}
    {error ? <p role="alert" className="fx-view-note">{error}</p>
      : <Candles kept={kept} version={version} side="mid" span={span} setSpan={setSpan} pip={row.pip_size} frame={keptFrame} first={first} end={end}
        overlay={overlay} trial={trial ? { marks: trial.marks, frame: FRAME } : undefined} label={`DIG/JPY ${name}`} onDraw={() => {}} />}
  </section>;
}
