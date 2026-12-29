import { NotFoundPage } from "./NotFound";
import { FieldHint, MoreConditions, SettingsHint } from "./RunFormParts";
import { useEffect, useMemo, useRef, useState } from "react";
import { DataCheckNote } from "./DataCheck";
import {
  PROVIDERS, jst, practiceApi, strategyApi,
  type Parameter, type PracticeAnswers, type PracticeEstimate, type PracticeShadow, type PracticeComparison, type PracticeDetail, type PracticeQuestion, type PracticeResult, type PracticeRow,
  type PracticeState, type Provider, type StrategyVersion,
} from "./api";
import { Link, navigate } from "./nav";
import { definitionOf } from "./strategyDefinition";
import ShapeIcon, { ShapeHelp } from "./ShapeIcon";
import { BAR_AUTO, TimeChart } from "./StrategyChart";
import { useChartWindow } from "./chartWindow";
import { instrumentCode, number, outcomeShortLabel, percent, yen } from "./strategyLabels";
import { MaxPositionsField } from "./MaxPositionsField";
import { messageOf, names, parameterValues, runConditionsText, useContext, useRunBasis, useRunConditions } from "./previewSupport";
import { TradeLine, money, rate } from "./tradeTotals";
import "./features.css";
import { ParameterName, ParameterValues } from "./ParameterName";
import { ScrollBox } from "./ScrollBox";
import { Term } from "./Term";
import "./strategies.css";
import "./practices.css";

type Pick = "buy" | "pass";

/** The conditions a practice starts with when nothing else is asked (the same as the Strategy screen's Preview). */
const DEFAULT_CONDITIONS = { cash: "1000000", provider: "RATE" as Provider, commission: "0", slippage: "10", blind: false };
/** About a month of sessions: the period a practice starts with. */
const MONTH_SESSIONS = 21;
/** How long the buys must stand still before the server is asked what they become (one ask runs the Preview to the day). */
const ESTIMATE_SETTLE_MS = 250;
const LAST_CONDITIONS_KEY = "qrp.practice.last-conditions";

/** The conditions of the practice made last in this browser, or the defaults: nothing has to be typed again. */
function lastConditions(): typeof DEFAULT_CONDITIONS {
  try {
    const kept = JSON.parse(window.localStorage.getItem(LAST_CONDITIONS_KEY) ?? "null");
    if (kept && typeof kept.cash === "string" && typeof kept.commission === "string" && typeof kept.slippage === "string"
      && PROVIDERS.some(p => p.id === kept.provider) && typeof kept.blind === "boolean") return kept;
  } catch { /* storage may be unavailable */ }
  return DEFAULT_CONDITIONS;
}
function rememberConditions(conditions: typeof DEFAULT_CONDITIONS) {
  try { window.localStorage.setItem(LAST_CONDITIONS_KEY, JSON.stringify(conditions)); } catch { /* kept for this page only */ }
}

/** `/practices`: every practice. */
function PracticeList() {
  const [rows, setRows] = useState<PracticeRow[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    practiceApi.list().then(v => { if (active) setRows(v.practices); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return <div className="feature-page">
    <h1>練習</h1>
    <p className="muted">過去の期間を1営業日ずつ進め、買い候補のうち、どれを買うかを自分で選びます。{PAUSED}</p>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">買い候補はStrategyが選んだものです。約定・予算・手数料・税・保有枠はStrategyの試算と同じ計算です。判断は記録され、終了するまで先の結果は見えません。</p></details>
    {error && <p role="alert">{error}</p>}
    {!rows && !error && <p role="status">読み込んでいます…</p>}
    {rows && rows.length === 0 && <p>練習はありません。</p>}
    {rows && rows.length > 0 && <ScrollBox><table className="strategy-table list-table">
      <thead><tr><th>練習</th><th>期間</th><th className="num narrow-hide">決めた日数</th><th>状態</th></tr></thead>
      <tbody>{rows.map(r => <tr key={r.practice_id}>
        <td className="fold"><Link href={`/practices/${encodeURIComponent(r.practice_id)}`}>{r.name}</Link><small>{r.practice_id}・{r.strategy_id}{r.blind ? "・ブラインド" : ""}</small></td>
        <td className="fold">{r.from} 〜 {r.to}</td>
        <td className="num narrow-hide">{r.decided_days}</td>
        <td>{r.finished ? `終了（${r.finished.end_day}）` : "途中"}</td>
      </tr>)}</tbody>
    </table></ScrollBox>}
  </div>;
}

/**
 * The practice is taken out for now (2026-12-24, user: hide the practice;: it comes back only as something to play
 * again and again, redesigned in). No new one starts from the screen: the menu, the home and the Strategy have no door to it.
 * A practice made before, and its result, still open by their address (`/practices`, `/practices/{id}`); nothing saved is changed or removed.
 */
const PAUSED = "新しい練習は、いまは始められません（作り直しています）。前に始めた練習は、ここから開いて続けたり結果を見たりできます。";

/** `/practices/new/{strategyId}`: the conditions of a new practice, confirmed before it is made. Not routed while the practice is taken
 * out (`PAUSED`); kept, with its test, for the redesign. */
export function PracticeCreator({ strategyId }: { strategyId: string }) {
  const [saved, setSaved] = useState<StrategyVersion | null>();
  const [parameters, setParameters] = useState<Parameter[]>();
  const context = useContext();
  const [kept] = useState(lastConditions);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [cash, setCash] = useState(kept.cash);
  const [provider, setProvider] = useState<Provider>(kept.provider);
  const [commission, setCommission] = useState(kept.commission);
  const [slippage, setSlippage] = useState(kept.slippage);
  const [blind, setBlind] = useState(kept.blind);
  // The candidate conditions are always named: the Settings' values only start the fields.
  const runBasis = useRunBasis();
  const basis = useRunConditions(runBasis, undefined, saved?.former_max_positions);
  // The period starts as the last month of the stored days; a day typed stays.
  // Whether the period's defaults have had their turn: the "未入力" line waits for it, not for the dates themselves (a date the reader
  // clears afterwards is said missing again).
  const [periodSet, setPeriodSet] = useState(false);
  useEffect(() => {
    if (context === undefined) return;
    const sessions = context.sessions ?? [];
    if (sessions.length) {
      setTo(t => t || sessions.at(-1)!);
      setFrom(f => f || sessions[Math.max(0, sessions.length - MONTH_SESSIONS)]);
    }
    setPeriodSet(true);
  }, [context]);
  const [values, setValues] = useState<Record<string, string>>({});
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    strategyApi.list().then(v => {
      if (!active) return;
      // The latest version of the Strategy is the one practised (the practice keeps a copy).
      const found = v.strategies.find(s => s.strategy_id === strategyId)?.versions.at(-1) ?? null;
      setSaved(found);
      if (found) strategyApi.analyze(definitionOf(found)).then(a => { if (active) setParameters(a.parameters); }, e => { if (active) setError(messageOf(e)); });
    }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [strategyId]);
  if (saved === null) return <section className="state"><h1>見つかりません</h1><p>指定したStrategyはありません。</p><Link href="/strategies">一覧へ戻る</Link></section>;
  // An FX Strategy is tried with fx_trial on its own page; this door is the Japanese stocks' (the Service answers STRATEGY_MARKET_FX).
  if (saved?.market === "fx") return <section className="state"><h1>FXのStrategy</h1><p>FXのStrategyは、Strategyの画面の試算で確かめます。</p><Link href={`/strategies/${encodeURIComponent(strategyId)}`}>Strategyを開く</Link></section>;
  if (!saved || !parameters) return <>{error && <p role="alert">{error}</p>}<p role="status">読み込んでいます…</p></>;
  const params = parameterValues(parameters, values);
  const missing: string[] = [];
  if (!from) missing.push("開始日");
  if (!to) missing.push("終了日");
  if (from && to && to < from) missing.push("終了日は開始日以降");
  if (cash.trim() === "" || !(Number(cash) > 0)) missing.push("初期資金");
  if (provider === "RATE" && (commission.trim() === "" || !Number.isFinite(Number(commission)))) missing.push("手数料率");
  if (slippage.trim() === "" || !Number.isFinite(Number(slippage))) missing.push("slippage");
  missing.push(...basis.missing);
  if (!params) missing.push("parameterの値");
  const create = async () => {
    if (!params) return;
    setSending(true);
    setError("");
    try {
      const made = await practiceApi.create({ strategy_id: strategyId, parameters: params, from, to, initial_cash: cash.trim(), blind, minimum_purchasable_lots: basis.lotsValue!, target_gross_budget_jpy: basis.budgetValue!, budget_follows_cash: basis.follows, max_positions: basis.maxPositionsValue ?? null,
        ...(provider !== "RATE" && { provider }), commission_rate: provider === "RATE" ? Number(commission) : 0, slippage_bps: Number(slippage) });
      rememberConditions({ cash: cash.trim(), provider, commission, slippage, blind });
      navigate(`/practices/${encodeURIComponent(made.practice_id)}`);
    } catch (e) {
      setError(messageOf(e));
    } finally {
      setSending(false);
    }
  };
  return <div className="feature-page">
    <p><Link href={`/strategies/${encodeURIComponent(strategyId)}/${saved.version}`}>← {saved.name} へ戻る</Link></p>
    <h1>練習する: {saved.name}</h1>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">初めは直近約1か月（{MONTH_SESSIONS}営業日）で、資金・手数料・slippage・ブラインドは前に作った練習の値から始まります（初めてなら試算の既定: 100万円・手数料率0・slippage 10bps）。開始日から終了日までを1営業日ずつ進めます。Strategyの買い候補が出る日に止まるので、買うか見送るかを選びます。練習の間、Strategyの定義は開始時のまま固定されます。</p></details>
    <p className="muted">決めるのは期間・初期資金・保有上限です。ほかは既定のままで始められます。</p>
    <div className="strategy-filters">
      <label>開始日<input type="date" aria-label="開始日" min={context?.first ?? undefined} max={context?.last ?? undefined} value={from} onChange={e => setFrom(e.target.value)} /><FieldHint>既定は直近約1か月の始め</FieldHint></label>
      <label>終了日<input type="date" aria-label="終了日" min={from || context?.first || undefined} max={context?.last ?? undefined} value={to} onChange={e => setTo(e.target.value)} /><FieldHint>既定は日足の最後の日</FieldHint></label>
      <label>初期資金（円）<input aria-label="初期資金" inputMode="numeric" placeholder="例 1000000" value={cash} onChange={e => setCash(e.target.value)} /><FieldHint>例 1000000（100万円）</FieldHint></label>
      <MaxPositionsField basis={basis} hint />
      <label className="check"><input type="checkbox" checked={blind} onChange={e => setBlind(e.target.checked)} />ブラインド表示（練習中は銘柄名とコードを伏せる）</label>
    </div>
    <MoreConditions summary="費用と買い方の条件" known={runBasis !== undefined} now={`${provider === "RATE" ? `手数料率 ${commission}` : PROVIDERS.find(p => p.id === provider)!.label}・slippage ${slippage}bps・${runConditionsText(basis.lots, basis.budget, basis.follows, basis.maxPositions, basis.maxAnswered)}`}
      needed={(provider === "RATE" && (commission.trim() === "" || !Number.isFinite(Number(commission)))) || slippage.trim() === "" || basis.foldMissing}>
      <label>手数料<Term name="手数料" /><select aria-label="手数料の決め方" value={provider} onChange={e => setProvider(e.target.value as Provider)}>
        {PROVIDERS.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
      </select><FieldHint>試算と同じ既定は手数料率 0。証券会社の手数料表を選ぶこともできます。</FieldHint></label>
      {provider === "RATE" && <label>手数料率<input aria-label="手数料率" inputMode="decimal" placeholder="例 0" value={commission} onChange={e => setCommission(e.target.value)} /><FieldHint>売買代金に掛ける率。例 0.001（0.1%）</FieldHint></label>}
      <label>slippage<Term name="スリッページ" />（bps）<input aria-label="slippage" inputMode="decimal" placeholder="例 10" value={slippage} onChange={e => setSlippage(e.target.value)} /><FieldHint>寄付きの値から不利にずれる分。例 10（0.1%）</FieldHint></label>
      <label>最低単元数<input aria-label="最低単元数" inputMode="numeric" placeholder="例 1" value={basis.lots} onChange={e => basis.setLots(e.target.value)} /><SettingsHint from={Boolean(runBasis)} example="例 1（100株）" /></label>
      <label>買付対象の予算（円）<input aria-label="買付対象の予算" inputMode="numeric" placeholder="例 1000000" value={basis.budget} onChange={e => basis.setBudget(e.target.value)} /><SettingsHint from={Boolean(runBasis)} example="例 1000000。候補に入れる銘柄を絞る基準です（終値×100株×最低単元数 ≤ 予算）" /></label>
      <label className="check"><input type="checkbox" checked={basis.follows} onChange={e => basis.setFollows(e.target.checked)} />予算を現金に追従させる</label>
    </MoreConditions>
    {parameters.length > 0 && <MoreConditions summary="Strategyの数" now="保存した値" needed={!params}>
      {parameters.map(p => <label key={p.name}><ParameterName p={p} /> <input aria-label={`$${p.name}`} value={values[p.name] ?? String(p.default)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }} /></label>)}
    </MoreConditions>}
    <DataCheckNote source={{ strategy_id: strategyId, version: saved.version }} parameters={params ?? undefined} from={from} to={to} />
    {/* Said once the data settings are read: before, every value they bring looked missing for a moment. */}
    {/* And once the period's defaults are in: the dates come one step after the days are read, and the line was long, then short. */}
    {runBasis !== undefined && periodSet && missing.length > 0 && <p className="muted">未入力: {missing.join("・")}</p>}
    {error && <p role="alert">{error}</p>}
    {params && missing.length === 0 && <ul className="muted">
      <li>Strategy: {saved.name}（{strategyId}）の今の内容を写して使います。</li>
      <li>期間: {from} 〜 {to}</li>
      <li>初期資金: {yen(Number(cash))}円・{provider === "RATE" ? `手数料率 ${commission}` : PROVIDERS.find(p => p.id === provider)!.label}・slippage {slippage}bps・{runConditionsText(basis.lots, basis.budget, basis.follows, basis.maxPositions, basis.maxAnswered)}</li>
      {parameters.length > 0 && <li>parameter: <ParameterValues values={params} parameters={parameters} /></li>}
      <li>{blind ? "銘柄名とコードは伏せます。" : "銘柄名とコードを出します。"}</li>
      <li>買付対象の条件（予算は今のデータ設定の値）を写して使います。</li>
    </ul>}
    <div className="feature-actions"><button type="button" disabled={missing.length > 0 || sending} onClick={create}>{sending ? "作成しています…" : "この条件で練習を始める"}</button></div>
  </div>;
}

/** The closes of a candidate over the days drawn, as a chart series. */
const closeSeries = (days: string[], closes: (number | null)[]) =>
  ({ label: "終値", className: "strategy-line-equity", points: days.map((day, k) => ({ day, value: closes[k] ?? null })) });

/** The market index over the days drawn, as a percentage change from the first day. */
function marketSeries(question: PracticeQuestion) {
  const base = question.market?.find(v => v !== null && v !== undefined);
  if (!question.market || !base) return undefined;
  return { label: "市場（等加重）", className: "strategy-line-equity", points: question.days.map((day, k) => ({ day, value: question.market![k] === null ? null : Math.round((question.market![k]! / base - 1) * 1000) / 10 })) };
}

/** The candidates passed over so far, followed as if bought at the next open (docs/spec/practice.md §5). */
function ShadowList({ shadow, blind, nameMap, day }: { shadow: PracticeShadow; blind: boolean; nameMap: Map<string, string>; day: string }) {
  const label = (h: PracticeShadow["holdings"][number]) =>
    blind ? `${h.passed_day} の候補${h.rank}` : `${instrumentCode(h.instrument_id)}${nameMap.get(h.instrument_id) ? `　${nameMap.get(h.instrument_id)}` : ""}`;
  return <details className="practice-shadow" open>
    <summary>見送った候補のその後（{day} まで）</summary>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">見送った候補を、翌営業日の始値で買っていた場合の様子です（資金や保有枠は考えない近似で、口座の結果とは別です）。売りはStrategyの売り条件です。</p></details>
    <ScrollBox><table className="strategy-table">
      <thead><tr><th>候補</th><th>見送った日</th><th>買った場合</th><th className="num">リターン</th></tr></thead>
      <tbody>{shadow.holdings.map((h, k) => <tr key={k}>
        <td>{label(h)}</td><td>{h.passed_day}</td>
        <td>{h.state === "closed" ? `${h.sell_day} に売り` : `${h.buy_day} に買い、保有中`}</td>
        <td className="num">{h.return === null ? "—" : percent(h.return)}</td>
      </tr>)}</tbody>
    </table></ScrollBox>
    {shadow.truncated > 0 && <p className="muted">ほかに見送った {shadow.truncated}件は、10件の上限で表示しません（新しい順に出しています）。</p>}
  </details>;
}

/** The candles of a candidate over the days drawn (split-adjusted), or only its closes when the question has no bars. */
function candleSeries(question: PracticeQuestion, c: PracticeQuestion["candidates"][number]) {
  if (!c.bars) return closeSeries(question.days, c.closes ?? []);
  const candles = question.days.flatMap((day, k) => {
    const bar = c.bars![k];
    return bar ? [{ day, open: bar[0], high: bar[1], low: bar[2], close: bar[3] }] : [];
  });
  return { label: "株価（分割調整済み）", className: "strategy-line-price", points: question.days.map((day, k) => ({ day, value: c.bars![k]?.[3] ?? null })), candles, bridge: true };
}

/**
 * A candidate's candles with its volume under them, on the same days, cursor and window: the bar length picked for the
 * candles (day, 5 days, …) also cuts the volume, which is added up over the same days. Nothing after the day asked about.
 */
function CandidateChart({ question, candidate }: { question: PracticeQuestion; candidate: PracticeQuestion["candidates"][number] }) {
  const chartWindow = useChartWindow(question.days);
  const [hoverDay, setHoverDay] = useState<string>();
  const sharedHover = useMemo(() => ({ day: hoverDay, set: setHoverDay }), [hoverDay]);
  const [bar, setBar] = useState(BAR_AUTO);
  const barState = useMemo(() => ({ value: bar, set: setBar }), [bar]);
  const volumes = candidate.volumes;
  return <div className="strategy-chart-stack">
    <TimeChart title={`株価（${question.decision}まで）`} from={question.days[0]} to={question.decision} series={[candleSeries(question, candidate)]}
      linked={chartWindow} ranges={false} height={volumes ? 200 : 220} attach={volumes ? "first" : undefined} sharedHover={sharedHover} barState={barState} />
    {volumes && <TimeChart title="出来高（株、分割調整済み。足を変えると同じ区切りの合計）" from={question.days[0]} to={question.decision} height={90}
      series={[{ label: "出来高（株）", className: "strategy-line-volume", points: question.days.map((day, k) => ({ day, value: volumes[k] ?? null })), bars: true, sums: true, showValue: true }]}
      linked={chartWindow} attach="last" sharedHover={sharedHover} barState={barState} />}
    {volumes && <p className="muted">出来高は株数（分割調整済み）。足を替えると、出来高も同じ区切りの合計になります。値のない日は棒を出しません（0とはしません）。</p>}
  </div>;
}

/**
 * What the person is asked on one day, one card at a time: the day (the market, the candidates
 * passed over, standing aside), then each candidate with the two buttons that answer it and
 * move on, then a review of the answers before the day is confirmed.
 */
function QuestionPanel({ practiceId, question, shadow, passedBefore, blind, nameMap, advancedFrom, onState, onError }: {
  practiceId: string;
  question: PracticeQuestion;
  /** The passed candidates followed to the day: none until it is read. */
  shadow: PracticeShadow | undefined;
  /** Whether the person has passed over any candidate on an earlier day (so there is a shadow to wait for). */
  passedBefore: boolean;
  blind: boolean;
  nameMap: Map<string, string>;
  /** The day the previous question was on, when this one is a later day. */
  advancedFrom: string | undefined;
  onState: (state: PracticeState) => void;
  onError: (message: string) => void;
}) {
  const [picks, setPicks] = useState<Record<string, Pick>>({});
  const [reasons, setReasons] = useState<Record<string, string>>({});
  const [sending, setSending] = useState(false);
  /** 0: the day; 1..N: the candidate of that number; N + 1: the review. */
  const [step, setStep] = useState(0);
  const [asideDays, setAsideDays] = useState("1");
  const [asideReason, setAsideReason] = useState("");
  const market = marketSeries(question);
  const top = useRef<HTMLElement>(null);
  // After a decision the next day's screen starts at its top, not where the button was.
  useEffect(() => { if (advancedFrom) top.current?.scrollIntoView?.({ block: "start" }); }, [advancedFrom]);
  const total = question.candidates.length;
  const bought = question.candidates.filter(c => picks[c.instrument_id] === "buy").length;
  const passed = question.candidates.filter(c => picks[c.instrument_id] === "pass").length;
  // The candidates are answered from the top of the purchase order: the answered ones are a prefix, and the rest are not asked
  // (未提示) when the person goes to the confirmation early.
  const answered = question.candidates.findIndex(c => picks[c.instrument_id] === undefined);
  const answeredCount = answered === -1 ? total : answered;
  const unasked = total - answeredCount;
  // What the buys become in the engine's allocation (asked of the server after each change of the buys; the screen has no rule of its own).
  const buyIds = question.candidates.filter(c => picks[c.instrument_id] === "buy").map(c => c.instrument_id);
  const buyKey = buyIds.join(",");
  const [estimate, setEstimate] = useState<{ key: string; value: PracticeEstimate } | undefined>();
  const [estimateError, setEstimateError] = useState("");
  useEffect(() => {
    if (buyIds.length === 0) { setEstimate(undefined); setEstimateError(""); return; }
    let active = true;
    // Asked once the buys have settled: each ask runs the Preview to the day (seconds), and the asks go one after another on the
    // server, so a run of clicks would otherwise wait for every step of it.
    const timer = setTimeout(() => {
      practiceApi.estimate(practiceId, question.decision, buyIds)
        .then(value => { if (active) { setEstimate({ key: buyKey, value }); setEstimateError(""); } },
          e => { if (active) setEstimateError(messageOf(e)); });
    }, ESTIMATE_SETTLE_MS);
    return () => { active = false; clearTimeout(timer); };
  }, [practiceId, question.decision, buyKey]);
  // The estimate of the buys as they are now; while a new one is awaited the last one is shown as out of date.
  const current = buyIds.length === 0 ? undefined : estimate?.key === buyKey ? estimate.value : undefined;
  const waiting = buyIds.length > 0 && current === undefined && !estimateError;
  const ordered = buyIds.length === 0 ? 0 : (current ?? estimate?.value)?.ordered ?? 0;
  const filled = current?.filled === true;
  const canConfirm = answeredCount > 0 && (unasked === 0 || filled);
  const selling = question.selling ?? [];
  const slots = question.free_slots === null ? "保有枠の上限なし" : `空き枠 ${question.free_slots}`;
  const slotLine = <>購入予定 <strong>{ordered}</strong>件 / {slots}{waiting && "（計算中…）"}</>;
  const label = (id: string, rank: number) => blind ? `候補${rank}` : `${instrumentCode(id)}${nameMap.get(id) ? `　${nameMap.get(id)}` : ""}`;
  const review = total + 1;
  const card = step >= 1 && step <= total ? question.candidates[step - 1] : undefined;
  const answer = (choice: Pick) => {
    if (!card) return;
    setPicks(p => ({ ...p, [card.instrument_id]: choice }));
    setStep(step + 1);
  };
  // From the confirmation, back is the last candidate answered (the ones after it are not asked: no gap is left between answers).
  const back = () => setStep(s => s === review ? Math.max(1, answeredCount) : Math.max(0, s - 1));
  // Keys answer without the mouse: B buys, P passes, ← goes back; nothing while a field is being typed in.
  const keyed = useRef({ answer, back });
  keyed.current = { answer, back };
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target;
      if (event.ctrlKey || event.metaKey || event.altKey || (target instanceof Element && target.closest("input, textarea, select, [contenteditable]"))) return;
      if (event.key === "b" || event.key === "B") keyed.current.answer("buy");
      else if (event.key === "p" || event.key === "P") keyed.current.answer("pass");
      else if (event.key === "ArrowLeft") keyed.current.back();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const decide = async () => {
    setSending(true);
    try {
      // Only the answered candidates are sent; the ones left are not asked (the server checks that the buys fill the slots).
      const first = question.candidates.slice(0, answeredCount);
      const reasonsGiven = Object.fromEntries(first.flatMap(c => reasons[c.instrument_id]?.trim() ? [[c.instrument_id, reasons[c.instrument_id].trim()]] : []));
      onState(await practiceApi.decide(practiceId, question.decision, {
        answered: answeredCount, buys: first.filter(c => picks[c.instrument_id] === "buy").map(c => c.instrument_id),
        ...(Object.keys(reasonsGiven).length > 0 && { reasons: reasonsGiven }),
      }));
    } catch (e) { onError(messageOf(e)); } finally { setSending(false); }
  };
  const days = Number(asideDays);
  const asideValid = Number.isInteger(days) && days >= 1;
  const standAside = async () => {
    setSending(true);
    try { onState(await practiceApi.standAside(practiceId, question.decision, days, asideReason.trim() || undefined)); }
    catch (e) { onError(messageOf(e)); } finally { setSending(false); }
  };
  return <section aria-labelledby="practice-question" className="practice-question" ref={top}>
    {advancedFrom && <p className="muted" role="status">{advancedFrom} の次の判断日まで進みました。</p>}
    <h2 id="practice-question">{question.decision} の判断</h2>
    <p>現金 <strong>{yen(Number(question.cash))}円</strong>・保有 {question.holdings}銘柄・{question.free_slots === null ? "保有枠の上限なし" : `空き枠 ${question.free_slots}`}・候補 {total}件（購入順）</p>
    {selling.length > 0 && <p className="practice-selling">翌営業日の寄付きで売る保有: {blind ? `${selling.length}銘柄` : selling.map(id => instrumentCode(id)).join("、")}{question.free_slots !== null && "（この分は空き枠に数えています）"}</p>}
    {step === 0 && <div className="practice-card">
      {market && <TimeChart title={`市場の動き（等加重指数の変化率%、${question.decision}まで）`} from={question.days[0]} to={question.decision} series={[market]} ranges={false} height={150} />}
      {shadow && shadow.holdings.length > 0 && <ShadowList shadow={shadow} blind={blind} nameMap={nameMap} day={question.decision} />}
      {!shadow && passedBefore && <p className="muted" role="status">見送った候補のその後を計算しています…</p>}
      <ShapeHelp />
      <div className="feature-actions"><button type="button" className="practice-go" onClick={() => setStep(1)}>候補を見る（{total}件）</button></div>
      <details className="practice-aside">
        <summary>しばらく入らない（相場全体が悪いと判断するとき）</summary>
        <details className="strategy-field-note"><summary>説明</summary><p className="muted">この日から指定の営業日数は、候補を尋ねず、買いません（保有のExitなどは試算と同じに動きます）。下のボタンを押すとすぐ進みます。見送りの影の保有にはなりません。</p></details>
        <label>営業日数<input aria-label="入らない営業日数" inputMode="numeric" value={asideDays} onChange={e => setAsideDays(e.target.value)} /></label>
        <label>理由（任意）<input aria-label="入らない理由" value={asideReason} onChange={e => setAsideReason(e.target.value)} /></label>
        <button type="button" className="secondary" disabled={sending || !asideValid} onClick={standAside}>しばらく入らない</button>
      </details>
    </div>}
    {card && <div className="practice-card" role="group" aria-label={`候補 ${step}/${total}`}>
      <p className="practice-progress" aria-live="polite">候補 {step} / {total}</p>
      <h3>{card.rank}位　{label(card.instrument_id, card.rank)}</h3>
      <p className="muted">1単元 {card.lot_cost === null ? "—" : `${yen(Number(card.lot_cost))}円`}</p>
      <p className="practice-slots" aria-live="polite">{slotLine}</p>
      <ShapeIcon shape={card.shape} />
      {(card.bars || card.closes) && <CandidateChart key={card.instrument_id} question={question} candidate={card} />}
      <label className="practice-reason">理由（任意）<input aria-label={`理由（${label(card.instrument_id, card.rank)}）`} value={reasons[card.instrument_id] ?? ""} onChange={e => { const value = e.target.value; setReasons(r => ({ ...r, [card.instrument_id]: value })); }} /></label>
      <div className="practice-buttons">
        <button type="button" className="secondary" onClick={back}>← 戻る</button>
        <button type="button" className="practice-pass" onClick={() => answer("pass")}>見送る<span className="sr-only">（{label(card.instrument_id, card.rank)}）</span></button>
        <button type="button" className="practice-buy" onClick={() => answer("buy")}>買う<span className="sr-only">（{label(card.instrument_id, card.rank)}）</span></button>
      </div>
      <p className="muted">キー: B 買う・P 見送る・← 戻る。答えると次の候補に進みます（確定は最後の確認で1回だけ）。</p>
      {/* Under the buttons, so that it does not move them when the estimate arrives. */}
      {filled && <div className="practice-filled" role="status">
        <p>買う予定の候補で空き枠が埋まります。{unasked > 0 ? `答えていない${unasked}件は尋ねずに` : ""}確認へ進めます。</p>
        <button type="button" className="practice-go" onClick={() => setStep(review)}>確認へ進む</button>
      </div>}
      {picks[card.instrument_id] && <p className="muted">この候補は「{picks[card.instrument_id] === "buy" ? "買う" : "見送る"}」と答えています（答え直せます）。</p>}
    </div>}
    {step === review && <div className="practice-card">
      <h3>確認</h3>
      <p aria-live="polite">買う {bought}・見送る {passed}・未提示 {unasked}　――　{slotLine}</p>
      {unasked > 0 && <p className="muted">未提示の候補は、尋ねなかった候補として記録します（見送りには数えません）。確認へ進んだ時点で答えていない候補が対象です。</p>}
      {estimateError && <p role="alert">購入見込みを計算できません: {estimateError}</p>}
      <ol className="practice-review">{question.candidates.map((c, k) => {
        const pick = picks[c.instrument_id];
        const expected = current?.buys.find(b => b.instrument_id === c.instrument_id);
        const status = pick !== "buy" ? "" : waiting ? "　（購入見込みを計算中…）"
          : expected === undefined ? "" : expected.ordered ? `　→ 購入予定（${number(expected.quantity ?? 0)}株）` : `　→ 外れる（${expected.outcome ? outcomeShortLabel(expected.outcome) : "枠や資金の都合"}）`;
        return <li key={c.instrument_id}>
          {pick === undefined
            ? <>{c.rank}位　{label(c.instrument_id, c.rank)} ― 未提示</>
            : <><button type="button" className="link" onClick={() => setStep(k + 1)}>{c.rank}位　{label(c.instrument_id, c.rank)}</button>
              {" "}― {pick === "buy" ? "買う" : "見送る"}{reasons[c.instrument_id]?.trim() ? `「${reasons[c.instrument_id].trim()}」` : ""}{status}</>}
        </li>;
      })}</ol>
      {!canConfirm && <p className="muted" role="status">{waiting ? "購入見込みを計算しています…" : unasked > 0 ? "買う予定の件数が空き枠に届いていません。残りの候補にも答えてください。" : "候補に答えてください。"}</p>}
      <div className="practice-buttons">
        <button type="button" className="secondary" onClick={() => setStep(Math.max(1, answeredCount))}>← 戻る</button>
        {unasked > 0 && <button type="button" className="secondary" onClick={() => setStep(answeredCount + 1)}>残りの候補も見る（{unasked}件）</button>}
        <button type="button" className="practice-go" disabled={sending || !canConfirm} onClick={decide}>{sending ? "確定しています…（実データでは数秒かかります）" : "この日を確定"}</button>
      </div>
    </div>}
  </section>;
}

/** The practice beside the same period run fully automatically (docs/spec/practice.md §6, level 1). */
function Comparison({ practiceId, nameMap }: { practiceId: string; nameMap: Map<string, string> }) {
  const [compared, setCompared] = useState<PracticeComparison>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    practiceApi.comparison(practiceId).then(v => { if (active) setCompared(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [practiceId]);
  if (error) return <p role="alert">全自動との比較を読めません: {error}</p>;
  if (!compared) return <p role="status">全自動で同じ期間を動かして比べています…</p>;
  const day = (asOf: string) => asOf.slice(0, 10);
  const curve = (label: string, className: string, points: PracticeComparison["human_curve"]) =>
    ({ label, className, points: points.map(p => ({ day: day(p.as_of), value: p.equity })) });
  const days = compared.human_curve.map(p => day(p.as_of));
  const first = days[0];
  const last = days[days.length - 1];
  const rows: [string, PracticeComparison["human"]][] = [["あなた", compared.human], ["全自動", compared.auto]];
  const who = (id: string) => nameMap.get(id) ? `${instrumentCode(id)}（${nameMap.get(id)}）` : instrumentCode(id);
  // The columns of the closed trades appear when the service sent them (a result written before it did has none).
  const withTrades = Boolean(compared.human.trades || compared.auto.trades);
  return <section aria-labelledby="practice-comparison">
    <h3 id="practice-comparison">全自動との比較</h3>
    <p className="muted">全自動は、同じStrategy・期間・資金・費用・データ設定で、候補をすべて買った場合です。{compared.first_divergence
      ? `${compared.first_divergence} から判断が分かれ、以降は現金・保有・枠が違うので、同じ日の同じ候補での1対1の比較ではありません。`
      : "判断が分かれた日はなく、全自動と同じ結果です。"}</p>
    <ScrollBox><table className="strategy-table">
      <thead><tr><th></th><th className="num">最終資産</th><th className="num">増減</th><th className="num">最大下落</th><th className="num">約定</th>{withTrades && <><th className="num">閉じた取引</th><th className="num">勝率</th><th className="num" title="手数料・slippage・税を引いた後の円">平均損益</th></>}</tr></thead>
      <tbody>{rows.map(([name, c]) => <tr key={name}>
        <th scope="row">{name}</th><td className="num">{yen(c.result.final_equity)}円</td><td className="num">{percent(c.result.total_return)}</td>
        <td className="num">{percent(c.result.maximum_drawdown)}</td><td className="num">{c.fills}件</td>
        {withTrades && <><td className="num">{c.trades ? `${c.trades.closed}件` : "—"}</td><td className="num">{c.trades ? rate(c.trades) : "—"}</td><td className="num">{c.trades ? money(c.trades.average_pnl) : "—"}</td></>}
      </tr>)}
      <tr><th scope="row">差（あなた − 全自動）</th><td className="num">{yen(compared.human.result.final_equity - compared.auto.result.final_equity)}円</td>
        <td className="num">{percent(compared.human.result.total_return - compared.auto.result.total_return)}</td><td className="num"></td><td className="num"></td>{withTrades && <><td className="num"></td><td className="num"></td><td className="num"></td></>}</tr>
      </tbody>
    </table></ScrollBox>
    {withTrades && !compared.human.trades && compared.auto.trades && <p className="muted">「あなた」の取引の集計（閉じた取引・勝率・平均損益）は、この練習を終えたときの記録にありません（その記録が取引の集計を持つ前に終了したため）。全自動は今回計算し直しているので出ています。</p>}
    {first && last && <TimeChart title="資産の推移（あなたと全自動）" from={first} to={last}
      series={[curve("あなた", "strategy-line-level-0", compared.human_curve), curve("全自動", "strategy-line-level-1", compared.auto_curve)]}
      events={compared.first_divergence ? [{ day: compared.first_divergence, label: "分岐" }] : []} />}
    {compared.divergences.length > 0 && <>
      <h4>判断が分かれた日</h4>
      <ScrollBox><table className="strategy-table">
        <thead><tr><th>日</th><th>内容</th></tr></thead>
        <tbody>{compared.divergences.map((d, k) => <tr key={k}>
          <td>{d.day}</td>
          <td>{d.kind === "decision"
            ? `候補${d.shown}件のうち ${d.bought}件を買い、見送り: ${d.passed.map(x => `${who(x.instrument_id)}${x.rank ? `（${x.rank}位）` : ""}${x.reason ? `「${x.reason}」` : ""}`).join("・")}${d.unshown ? `、未提示 ${d.unshown}件` : ""}`
            : d.kind === "stand_aside" ? `しばらく入らない（${d.days ?? "解除まで"}営業日）${d.reason ? `「${d.reason}」` : ""}` : "再開"}</td>
        </tr>)}</tbody>
      </table></ScrollBox>
    </>}
  </section>;
}

/** What each candidate shown became had it been bought at the next open and held to the Exit (level 2). */
function Answers({ practiceId, nameMap }: { practiceId: string; nameMap: Map<string, string> }) {
  const [answers, setAnswers] = useState<PracticeAnswers>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    practiceApi.answers(practiceId).then(v => { if (active) setAnswers(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [practiceId]);
  if (error) return <p role="alert">答え合わせを読めません: {error}</p>;
  if (!answers) return <p role="status">提示した候補を買っていた場合を計算しています…</p>;
  if (answers.answers.length === 0) return null;
  const who = (id: string) => nameMap.get(id) ? `${instrumentCode(id)}（${nameMap.get(id)}）` : instrumentCode(id);
  const side = (name: string, s: PracticeAnswers["bought"]) => <tr key={name}>
    <th scope="row">{name}</th><td className="num">{s.candidates}件</td><td className="num">{s.sold}件</td>
    <td className="num">{s.mean_return === null ? "—" : percent(s.mean_return)}</td><td className="num">{s.sold > 0 ? `${s.wins}/${s.sold}` : "—"}</td>
  </tr>;
  const status = (a: PracticeAnswers["answers"][number]) =>
    a.status === "closed" ? `${percent(a.return!)}（${a.buy_day} 買い → ${a.sell_day} 売り）`
      : a.status === "open" ? `${a.buy_day} に買い、データの最後まで売れていません`
        : a.status === "held_before" ? "前の候補で保有中のため、新しくは買えません" : "買えませんでした";
  const rows = (choice: "buy" | "pass") => answers.answers.filter(a => a.choice === choice);
  const table = (list: PracticeAnswers["answers"]) => <ScrollBox><table className="strategy-table">
    <thead><tr><th>判断日</th><th>候補</th><th>買っていた場合</th><th>理由</th></tr></thead>
    <tbody>{list.map((a, k) => <tr key={k}><td>{a.day}</td><td>{a.rank}位　{who(a.instrument_id)}</td><td>{status(a)}</td><td>{a.reason ?? ""}</td></tr>)}</tbody>
  </table></ScrollBox>;
  return <section aria-labelledby="practice-answers">
    <h3 id="practice-answers">判断の答え合わせ</h3>
    <details className="strategy-field-note"><summary>答え合わせの見方</summary><p className="muted">提示された各候補を、翌営業日の始値で買って、Strategyの売り条件（Exit）で売り切るまで持った場合の、手数料・slippage後のリターンです。資金や保有枠は考えず、候補ごとに独立に見ます（口座の結果とは一致しません）。練習の終了日より後の価格を使い、データの最後まで売れなければ「売れていません」と出します。</p></details>
    <ScrollBox><table className="strategy-table">
      <thead><tr><th></th><th className="num">候補</th><th className="num">売り切れた</th><th className="num">平均リターン</th><th className="num">プラス</th></tr></thead>
      <tbody>{side("買った候補", answers.bought)}{side("見送った候補", answers.passed)}</tbody>
    </table></ScrollBox>
    {answers.unshown ? <p className="muted">ほかに、枠が埋まって確認へ進んだため尋ねなかった候補（未提示）が {answers.unshown}件あります。見送りではないので、この表には入れていません。</p> : null}
    {rows("pass").length > 0 && <><h4>見送った候補</h4>{table(rows("pass"))}</>}
    {rows("buy").length > 0 && <details><summary>買った候補（{rows("buy").length}件）</summary>{table(rows("buy"))}</details>}
  </section>;
}

function ResultView({ result, nameMap, practice }: { result: PracticeResult; nameMap: Map<string, string>; practice: PracticeDetail | undefined }) {
  const r = result.summary.result;
  const outcomes = result.summary.decisions.outcomes;
  const humanKeys = Object.keys(outcomes).filter(k => k.startsWith("HUMAN_"));
  return <section aria-labelledby="practice-result">
    <h2 id="practice-result">結果（{result.summary.decision_start.slice(0, 10)} 〜 {result.summary.decision_end.slice(0, 10)}）</h2>
    <p>最終資産 <strong>{yen(r.final_equity)}円</strong>（初期 {yen(r.initial_equity)}円）・増減 <strong>{percent(r.total_return)}</strong>・最大下落 {percent(r.maximum_drawdown)}・約定 {result.summary.counts.fills}件</p>
    <p className="muted">最後の日（{result.summary.decision_end.slice(0, 10)}）の判断は、翌営業日の寄付きで約定するので、この結果の約定に入りません。下の答え合わせは、その日の候補も含めて数えます。</p>
    {result.summary.trades && <TradeLine trades={result.summary.trades} />}
    {humanKeys.length > 0 && <p>あなたの判断: {humanKeys.map(k => `${outcomeShortLabel(k)} ${outcomes[k]}`).join("・")}</p>}
    <Comparison practiceId={result.practice_id} nameMap={nameMap} />
    <Answers practiceId={result.practice_id} nameMap={nameMap} />
    {practice && practice.records.length > 0 && <>
      <h3>判断の記録</h3>
      <ScrollBox><table className="strategy-table">
        <thead><tr><th>日</th><th>内容</th></tr></thead>
        <tbody>{practice.records.map((rec, k) => <tr key={k}>
          <td>{rec.day}</td>
          <td className="wrap">{rec.kind === "decision"
            ? rec.choices.map(c => `${c.choice === "buy" ? "買う" : "見送る"} ${instrumentCode(c.instrument_id)}${nameMap.get(c.instrument_id) ? `（${nameMap.get(c.instrument_id)}）` : ""}${c.reason ? `「${c.reason}」` : ""}`).join("・")
              + (rec.shown && rec.shown.length > rec.choices.length ? `・未提示 ${rec.shown.length - rec.choices.length}件` : "")
            : rec.kind === "stand_aside" ? `しばらく入らない（${rec.days ?? "解除まで"}営業日）${rec.reason ? `「${rec.reason}」` : ""}` : "再開"}</td>
        </tr>)}</tbody>
      </table></ScrollBox>
    </>}
  </section>;
}

/** An ended run that never asked: why no candidate came up (docs/spec/practice.md §1). */
function NoCandidates({ outcomes }: { outcomes: Record<string, number> }) {
  const shown = Object.entries(outcomes).filter(([code, n]) => !code.startsWith("HUMAN_") && code !== "NOT_QUALIFIED" && n > 0).sort((a, b) => b[1] - a[1]).slice(0, 6);
  const cash = outcomes.INSUFFICIENT_CURRENT_CASH ?? 0;
  return <>
    <h2 id="practice-complete">期間中、買い候補が1件も出ませんでした</h2>
    <p>判断する日がなかったので、このまま終了しても全自動と同じ結果（約定なし）になります。{cash > 0 && "初期資金が小さいと、1単元も買えない候補は外れます。初期資金を増やして作り直してみてください。"}</p>
    {shown.length > 0 && <>
      <p className="muted">期間中のStrategyの判断の内訳:</p>
      <ul>{shown.map(([code, n]) => <li key={code}>{outcomeShortLabel(code)}: {n}件</li>)}</ul>
    </>}
  </>;
}

/** `/practices/{id}`: the day to decide, or the result of a finished practice. */
function PracticeView({ practiceId }: { practiceId: string }) {
  const [practice, setPractice] = useState<PracticeDetail>();
  const [state, setState] = useState<PracticeState>();
  const [result, setResult] = useState<PracticeResult>();
  const [error, setError] = useState("");
  const [lastDay, setLastDay] = useState<string>();
  const [advancedFrom, setAdvancedFrom] = useState<string>();
  const [shadow, setShadow] = useState<PracticeShadow>();
  const [stopping, setStopping] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const context = useContext();
  const nameMap = useMemo(() => names(context), [context]);
  const take = (next: PracticeState) => {
    if (next.state === "question" && next.question) {
      setAdvancedFrom(lastDay && lastDay !== next.question.decision ? lastDay : undefined);
      setLastDay(next.question.decision);
    }
    setError("");
    setState(next);
    practiceApi.get(practiceId).then(setPractice, () => {});
  };
  useEffect(() => {
    let active = true;
    practiceApi.get(practiceId).then(async p => {
      if (!active) return;
      setPractice(p);
      if (p.finished) {
        const done = await practiceApi.result(practiceId);
        if (active) setResult(done);
        return;
      }
      const next = p.next ?? await practiceApi.question(practiceId);
      if (active) { setState(next); if (next.question) setLastDay(next.question.decision); }
    }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [practiceId]);
  // The passed candidates are read after the question (they take as long to follow as the question did).
  const asked = state?.state === "question" ? state.question?.decision : undefined;
  const passedBefore = Boolean(asked && practice?.records.some(r => r.kind === "decision" && r.day < asked && r.choices.some(c => c.choice === "pass")));
  useEffect(() => {
    setShadow(undefined);
    if (!asked || !passedBefore) return;
    let active = true;
    practiceApi.shadow(practiceId).then(v => { if (active && v.day === asked) setShadow(v); }, () => {});
    return () => { active = false; };
  }, [practiceId, asked, passedBefore]);
  if (error && !practice) return <section className="state"><h1>見つかりません</h1><p role="alert">{error}</p><Link href="/practices">一覧へ戻る</Link></section>;
  if (!practice) return <p role="status">読み込んでいます…</p>;
  const finish = async (endDay?: string) => {
    try {
      setResult(await practiceApi.finish(practiceId, endDay));
      setStopping(false);
      setState(undefined);
      practiceApi.get(practiceId).then(setPractice, () => {});
    } catch (e) { setError(messageOf(e)); setStopping(false); }
  };
  const remove = async () => {
    try { await practiceApi.delete(practiceId); navigate("/practices"); } catch (e) { setError(messageOf(e)); setDeleting(false); }
  };
  const question = state?.state === "question" ? state.question : undefined;
  const params = Object.entries(practice.parameters).map(([n, v]) => `$${n}=${String(v)}`).join(" ");
  const ended = practice.finished !== null || result !== undefined;
  return <div className="feature-page">
    <p><Link href="/practices">← 一覧へ戻る</Link></p>
    <div className="section-heading">
      <h1>{practice.name}</h1>
      <div className="feature-actions">
        {!ended && <button type="button" className="secondary" onClick={() => { setDeleting(false); setStopping(true); }}>練習を終了する</button>}
        <button type="button" className="secondary" onClick={() => { setStopping(false); setDeleting(true); }}>削除する</button>
      </div>
    </div>
    <p className="muted">{practice.practice_id}・{practice.strategy_id}・期間 {practice.from} 〜 {practice.to}・初期資金 {yen(Number(practice.initial_cash))}円・{practice.provider && practice.provider !== "RATE" ? (PROVIDERS.find(p => p.id === practice.provider)?.label ?? practice.provider) : `手数料率 ${number(practice.commission_rate)}`}・slippage {number(practice.slippage_bps)}bps{params ? `・${params}` : ""}・{practice.blind ? "ブラインド表示" : "銘柄を表示"}・作成 {jst(practice.created_at)}</p>
    {practice.repeat && <p role="note">同じStrategyで、期間が重なる練習が前にあります。前の答えを覚えていると、判断が先読みになります。</p>}
    {error && <p role="alert">{error}</p>}
    {state && state.unmatched.length > 0 && <p role="note">記録にある選択のうち、その日の候補になかった銘柄は無視しました（{state.unmatched.map(u => `${u.day} ${instrumentCode(u.instrument_id)}`).join("・")}）。</p>}
    {!state && !ended && !error && <p role="status">質問を計算しています…（実データでは数秒かかります）</p>}
    {question && !ended && <QuestionPanel key={question.decision} practiceId={practiceId} question={question} shadow={shadow} passedBefore={passedBefore} blind={practice.blind} nameMap={nameMap}
      advancedFrom={advancedFrom} onState={take} onError={setError} />}
    {state?.state === "complete" && !ended && <section aria-labelledby="practice-complete">
      {practice.records.some(r => r.kind === "decision")
        ? <><h2 id="practice-complete">最後の日まで決まりました</h2><p>終了すると結果を見られます。</p></>
        : <NoCandidates outcomes={state.outcomes ?? {}} />}
      <div className="feature-actions"><button type="button" onClick={() => void finish()}>終了して結果を見る</button></div>
    </section>}
    {result && <ResultView result={result} nameMap={nameMap} practice={practice} />}
    {deleting && <div className="practice-confirm" role="group" aria-label="練習を削除する">
      <p>{practice.practice_id}（{practice.name}）を削除します。一覧に出なくなります。記録のファイルはディスクに残りますが、画面からは戻せません。</p>
      <div className="feature-actions"><button type="button" onClick={remove}>削除する</button><button type="button" className="secondary" onClick={() => setDeleting(false)}>やめる</button></div>
    </div>}
    {stopping && <div className="practice-confirm" role="group" aria-label="練習を終了する">
      {question?.previous_day
        ? <p>{question.previous_day} までの判断で終了します（{question.decision} の判断はしません）。終了すると結果を見られ、続きはできません。</p>
        : question ? <p>まだ1日も決めていないので、終了できません。</p> : <p>最後の日まで決まっています。終了すると結果を見られ、続きはできません。</p>}
      <div className="feature-actions"><button type="button" disabled={Boolean(question && !question.previous_day)} onClick={() => void finish(question?.previous_day ?? undefined)}>終了する</button><button type="button" className="secondary" onClick={() => setStopping(false)}>やめる</button></div>
    </div>}
  </div>;
}

/** The practice screen: `/practices`, `/practices/new/{strategyId}`, `/practices/{id}`. */
export default function Practices({ path }: { path: string }) {
  const parts = path.split("/").slice(2).filter(Boolean).map(decodeURIComponent);
  if (parts.length === 0) return <PracticeList />;
  if (parts[0] === "new" && parts.length === 2) return <section className="state"><h1>練習</h1><p>{PAUSED}</p><Link href="/practices">練習の一覧へ</Link></section>;
  if (parts.length === 1) return <PracticeView key={parts[0]} practiceId={parts[0]} />;
  return <NotFoundPage />;
}
