import { useDataKinds } from "./unlocks";
import { NotFoundPage } from "./NotFound";
import { FieldHint, MoreConditions, SettingsHint } from "./RunFormParts";
import { SHORT_NAME } from "./brand";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  PROVIDERS, accountApi, isBound, jst, operationApi, strategyApi, type BoundAccount,
  type EffectiveBudget, type OperationDetail, type OperationNotice, type OperationRow, type OperationSettingsChange, type OperationSwitchCheck, type OperationVersionRow, type ParamValue,
  type OperationState, type Parameter, type PartUse, type Provider, type Restated, type SettingsHistoryRow, type StrategyVersion,
} from "./api";
import { DataCheckNote } from "./DataCheck";
import { FloatingPartsNote } from "./PartUses";
import Modal from "./Modal";
import { Link, navigate } from "./nav";
import { definitionOf } from "./strategyDefinition";
import { TimeChart } from "./StrategyChart";
import { TradeLine } from "./tradeTotals";
import { InstrumentPanel, StrategyDetails } from "./StrategyDetails";
import { ParameterName, ParameterValues } from "./ParameterName";
import { dayOf, number, percent, yen } from "./strategyLabels";
import { MaxPositionsField } from "./MaxPositionsField";
import { messageOf, names, parameterValues, useContext, runConditionsText, useRunBasis, useRunConditions, START_CONDITIONS } from "./previewSupport";
import "./features.css";
import { ScrollBox } from "./ScrollBox";
import { HoldingsTable, OrdersTable } from "./positionTables";
import { LedgerPanel } from "./LedgerPanel";
import { Term } from "./Term";
export { OrdersTable };
import "./strategies.css";

/** An amount the API sends as a decimal string (or a number, in the journal's rows). */
const amount = (v: string | number | null | undefined) => v === null || v === undefined ? "—" : `${yen(Number(v))}円`;
/** The JST date (YYYY-MM-DD) of a UTC timestamp. */
const jstDay = (timestamp: string) => new Date(Date.parse(timestamp) + 9 * 3_600_000).toISOString().slice(0, 10);

export const STATE_LABELS: Record<OperationState, string> = { RUNNING: "稼働中", WAITING: "次の記録待ち", STOPPED: "停止", PAUSED: "休止中" };
const SOURCE_LABELS = { declared: "申告", auto: "自動で読み取り", ledger: "運用の台帳から算出" } as const;

function RestatedNote({ restated, bound }: { restated: Restated | null; bound?: boolean }) {
  if (!restated) return null;
  return <p role="alert">{restated.day} の記録と、今回の流し直しの結果が違います（記録 資産 {yen(restated.recorded_equity)}円 → 今回 {restated.equity === null ? "評価なし" : `${yen(restated.equity)}円`}{restated.holdings_differ ? "・保有も違う" : ""}）。
    データの再受領か、版の更新で過去が変わりました。記録は書き換えず、その日に記録した値のまま残します。
    {bound && <> 口座の注文案は、新しい計算に保有を合わせた物です（新しい計算では持っていない台帳の銘柄は売ります）。<a href={`#day-${restated.day}`}>{restated.day} の記録へ</a></>}</p>;
}

/** Which side is smaller, as the API says it: a fact, not a verdict. */
const smallerText = (side: EffectiveBudget["smaller_side"]) => ({
  operation: "小さいのは運用の使える額です。",
  account: "小さいのは口座の買える額（から先の運用の分を引いた額）です。",
  equal: "運用の使える額と口座の買える額（から先の運用の分を引いた額）は同じです。",
  unknown: "口座の買える額が取れていないため、比べていません。",
})[side];

/** What the operation says of its stops: the stop of the latest advance, and the days that went on without buying. */
function NoticePanel({ notice }: { notice: OperationNotice | null | undefined }) {
  if (!notice || (!notice.stop && notice.degraded.length === 0)) return null;
  const { stop, degraded } = notice;
  return <section className="strategy-notice" aria-label="前進の注意" role="note">
    {stop && <div>
      <h2>前進が止まっています</h2>
      <p>{stop.day ? `${stop.day} の${stop.in_decision ? "判断" : "処理"}で止まりました` : "止まりました"}（{stop.code}）: {stop.message}</p>
      <p>記録の最後の日: {stop.last_success_day ?? "なし"}・止まった時刻: {jst(stop.at)}</p>
      <p>次に手で確かめること: {stop.next_check}</p>
    </div>}
    {degraded.length > 0 && <div>
      <h2>判断が止まり、買いを出さずに先へ進んだ日</h2>
      <p className="muted">{degraded.length}日。保有の売りは止めていません。</p>
      <ul>{degraded.slice(0, 5).map(d => <li key={d.day}>{d.day}（{d.code}）: {d.message}</li>)}{degraded.length > 5 && <li>ほか{degraded.length - 5}日</li>}</ul>
    </div>}
  </section>;
}

/** The effective budget with every material of its formula. */
function EffectiveBudgetPanel({ operation, stopped }: { operation: OperationRow; stopped: boolean }) {
  const e = operation.effective;
  const source = e.account_available_source;
  return <section aria-labelledby="operation-effective">
    <h2 id="operation-effective">実効予算（{e.as_of_day} 時点{stopped ? "・停止中" : ""}）</h2>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">実効予算 = min(運用の使える額, 口座の買える額 − 並びが先の運用の実効予算の合計)。口座の買える額が取れていないときは、運用の使える額になります。 予算は口座の動き（出金など）では自動で変わりません。</p></details>
    <p>実効予算 <strong>{amount(e.effective)}</strong>・{smallerText(e.smaller_side)}</p>
    <details className="strategy-field-note"><summary>計算の内訳</summary>
    <ScrollBox><table className="strategy-table" aria-label="実効予算の式">
      <thead><tr><th>項目</th><th className="num">金額</th><th>内訳・出どころ</th></tr></thead>
      <tbody>
        <tr><td>運用の台帳の現金</td><td className="num">{amount(e.operation_cash)}</td><td>この運用の売買だけで動く現金</td></tr>
        <tr><td>保有の簿価</td><td className="num">{amount(e.held_cost)}</td><td>いま持っている株の取得額</td></tr>
        <tr><td>予算</td><td className="num">{amount(operation.budget_jpy)}</td><td>再投資 {operation.reinvest ? "オン" : "オフ"}</td></tr>
        <tr><th scope="row">運用の使える額</th><td className="num"><strong>{amount(e.usable)}</strong></td>
          <td>{operation.reinvest ? "再投資オン: 予算 + 累計損益 − 保有の簿価（= 運用の台帳の現金）" : "再投資オフ: min(運用の台帳の現金, 予算 − 保有の簿価)"}</td></tr>
        <tr><th scope="row">口座の買える額</th><td className="num"><strong>{e.account_available === null ? "未取得" : amount(e.account_available)}</strong></td>
          <td>{source.method ? `${SOURCE_LABELS[source.method]}${source.read_at ? `（${jst(source.read_at)}）` : ""}` : "読み取りも申告もありません"}</td></tr>
        <tr><td>並びが先の運用の実効予算の合計</td><td className="num">{amount(e.earlier_in_order)}</td><td>同じ口座で優先順位が先の運用（小さい順に積みます）</td></tr>
        <tr><th scope="row">実効予算</th><td className="num"><strong>{amount(e.effective)}</strong></td><td>{smallerText(e.smaller_side)}</td></tr>
      </tbody>
    </table></ScrollBox></details>
  </section>;
}

const changeText = (value: unknown) => typeof value === "boolean" ? (value ? "オン" : "オフ") : value === null || value === undefined || value === "" ? "—" : String(value);
const FIELD_LABELS: Record<string, string> = { budget_jpy: "予算（円）", reinvest: "再投資", batch_enabled: "日バッチ対象", priority: "優先順位", follow: "Strategyの最新に追従" };

const isPair = (v: unknown): v is [unknown, unknown] => Array.isArray(v) && v.length === 2;
/** The lines of one change: a field's `[before, after]`, or for `parameters` one line per name (`$name: before → after`). A shape not known is shown as it is, never thrown on. */
export function changeLines(changes: Record<string, unknown>): { key: string; text: string }[] {
  return Object.entries(changes).flatMap(([k, v]) => {
    if (isPair(v)) return [{ key: k, text: `${FIELD_LABELS[k] ?? k}: ${changeText(v[0])} → ${changeText(v[1])}` }];
    if (v && typeof v === "object") return Object.entries(v as Record<string, unknown>).map(([name, pair]) => ({
      key: `${k}.${name}`,
      text: isPair(pair) ? `$${name}: ${changeText(pair[0])} → ${changeText(pair[1])}` : `$${name}: ${changeText(pair)}`,
    }));
    return [{ key: k, text: `${FIELD_LABELS[k] ?? k}: ${changeText(v)}` }];
  });
}
/** A reason the server wrote, without the version numbers (a reason recorded before the server stopped writing them reads the same). */
export const reasonText = (message: string) => message
  .replace(/第\d+版は第\d+版と/g, "新しく保存した内容は、いま動いている内容と")
  .replace(/第\d+版は/g, "いま動いている内容は");

function SettingsHistory({ rows }: { rows: SettingsHistoryRow[] }) {
  return <section aria-labelledby="operation-settings-history">
    <h2 id="operation-settings-history">設定の変更履歴</h2>
    <p className="muted">変更は追記だけで、効力日は変更の次の判断日です（過去へは遡りません）。</p>
    {rows.length === 0 ? <p>変更はありません。</p> : <ScrollBox><table className="strategy-table">
      <thead><tr><th className="num">番号</th><th>記録</th><th>効力日</th><th>変更</th><th>由来</th><th>メモ</th></tr></thead>
      <tbody>{[...rows].reverse().map(r => <tr key={r.n}>
        <td className="num">{r.n}</td>
        <td>{jst(r.at)}</td>
        <td>{r.effective_from}</td>
        <td>{changeLines(r.changes).map(l => <div key={l.key}>{l.text}</div>)}</td>
        <td>{r.source === "rule" ? `ルール${r.rule ? `（${r.rule.name} v${r.rule.version}）` : ""}` : r.source === "created" ? "作成時" : "手動"}</td>
        <td>{r.memo ?? "—"}</td>
      </tr>)}</tbody>
    </table></ScrollBox>}
  </section>;
}

const VERSION_SOURCES: Record<OperationVersionRow["source"], string> = { created: "作成時", follow: "最新に追従", manual: "確かめて切り替え", fallback: "切り替えられず", migration: "移行" };

const paramText = (items: { name: string; value: ParamValue }[]) => items.map(i => `$${i.name}=${String(i.value)}`).join("、");
/** A value typed for a parameter: a boolean for one, else a number (undefined when it is neither). */
const typedValue = (text: string, like: ParamValue): ParamValue | undefined =>
  typeof like === "boolean" ? (text === "true" ? true : text === "false" ? false : undefined)
    : text.trim() !== "" && Number.isFinite(Number(text)) ? Number(text) : undefined;

/** What a switch to the latest saved content does to the operation's parameter values, and the switch once it was read. */
function SwitchDialog({ operation, close, opener, done }: { operation: OperationRow; close: () => void; opener: HTMLElement | null; done: (v: OperationDetail) => void }) {
  const [check, setCheck] = useState<OperationSwitchCheck>();
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    operationApi.switchCheck(operation.operation_id).then(v => { if (active) setCheck(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [operation.operation_id]);
  const given: Record<string, ParamValue> = {};
  const invalid: string[] = [];
  for (const item of check?.filled ?? []) {
    const text = values[item.name];
    if (text === undefined || text === String(item.value)) continue;
    const value = typedValue(text, item.value);
    if (value === undefined) invalid.push(`$${item.name}`); else given[item.name] = value;
  }
  const save = async () => {
    setBusy(true);
    setError("");
    try {
      done(await operationApi.switch(operation.operation_id, given));
      close();
    } catch (e) { setError(messageOf(e)); } finally { setBusy(false); }
  };
  return <Modal title="新しい内容に切り替える" close={close} opener={opener}>
    {!check && !error && <p className="muted">確かめています…</p>}
    {check && !check.newer && <p>いま動いている内容より新しい保存はありません。</p>}
    {check?.newer && check.runnable === false && <p role="note">切り替えられません: {check.message ? reasonText(check.message) : check.code}</p>}
    {check?.newer && check.runnable && <>
      <p>{check.saved_at ? `${jst(check.saved_at)} に保存した内容` : "最新の内容"}に、次の判断日から切り替えます。記録済みの日は変わりません。</p>
      <ul aria-label="parameterの対応">
        <li>引き継ぐ値: {check.carried.length ? paramText(check.carried) : "なし"}</li>
        <li>使われなくなる値（新しい内容が宣言していません）: {check.dropped.length ? paramText(check.dropped) : "なし"}</li>
        <li>新しく宣言された名前（初めは宣言の既定値）: {check.filled.length ? paramText(check.filled) : "なし"}</li>
      </ul>
      {check.filled.length > 0 && <div className="strategy-filters">
        {check.filled.map(item => <label key={item.name}>${item.name}<input aria-label={`$${item.name}`} value={values[item.name] ?? String(item.value)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [item.name]: value })); }} /></label>)}
      </div>}
      <details className="strategy-field-note"><summary>説明</summary><p className="muted">名前を変えた parameter は、古い名前の値が使われなくなり、新しい名前に既定値が入ります。古い値を続けたいときは、新しい名前の欄にその値を入れます。取引の違いを先に見たいときは、試算で同じ期間・資金を両方の内容で流して比べます。</p></details>
      {invalid.length > 0 && <p className="muted">入力を確かめてください: {invalid.join("・")}</p>}
    </>}
    {error && <p role="alert">{error}</p>}
    {check?.newer && check.runnable && <div className="feature-actions"><button type="button" disabled={busy || invalid.length > 0} onClick={() => void save()}>この対応で切り替える</button></div>}
  </Modal>;
}

/** The Strategy content of each judgment day, when the operation switched or waits for a switch. */
function VersionHistory({ strategyId, rows }: { strategyId: string; rows: OperationVersionRow[] }) {
  if (rows.length < 2) return null;
  return <section aria-labelledby="operation-versions">
    <h2 id="operation-versions">Strategyの内容の切り替え</h2>
    <p className="muted">判断日ごとに、どの保存の内容で動いたかの記録です。記録済みの日は変わりません。</p>
    <ScrollBox><table className="strategy-table">
      <thead><tr><th>判断日から</th><th>内容</th><th>由来</th><th>理由</th></tr></thead>
      <tbody>{[...rows].reverse().map(r => <tr key={r.n}>
        <td>{r.from}</td>
        <td><Link href={`/strategies/${encodeURIComponent(strategyId)}/${r.version}`}>{r.saved_at ? `${jst(r.saved_at)} の保存` : "内容を開く"}</Link></td>
        <td>{VERSION_SOURCES[r.source] ?? r.source}</td>
        <td className="wrap">{r.source === "fallback" && r.message ? reasonText(r.message) : "—"}</td>
      </tr>)}</tbody>
    </table></ScrollBox>
  </section>;
}

/** `/operations`: every operation with its latest recorded day and its effective budget. */
function OperationList() {
  const [rows, setRows] = useState<OperationRow[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    operationApi.list().then(v => { if (active) setRows(v.operations); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, []);
  return <div className="feature-page">
    <h1>運用</h1>
    <p className="muted">保存したStrategyの版を毎日流し直して記録します。作るときは、Strategyの保存した版の画面の「運用を始める」から。</p>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">開始日から最新の日足まで毎日流し直し、その日の資産・保有と翌営業日の寄付きの注文を記録します。</p></details>
    {error && <p role="alert">{error}</p>}
    {!rows && !error && <p role="status">読み込んでいます…</p>}
    {rows && rows.length === 0 && <p>まだ運用はありません。<Link href="/strategies">Strategyの一覧</Link>から保存した版を開いて作ります。</p>}
    {rows && rows.length > 0 && <ScrollBox><table className="strategy-table list-table">
      <thead><tr><th>運用</th><th className="narrow-hide">口座</th><th className="narrow-hide">開始日</th><th className="narrow-hide">最後の記録</th><th className="num">資産（円）</th><th className="num">増減</th><th className="num narrow-hide">保有</th><th className="num"><span className="narrow-hide">翌営業日の</span>注文</th><th className="num narrow-hide">実効予算（円）</th><th>状態</th></tr></thead>
      <tbody>{rows.map(r => {
        const initial = r.account.initial_cash === undefined ? null : Number(r.account.initial_cash);
        return <tr key={r.operation_id}>
          <td className="fold"><Link href={`/operations/${encodeURIComponent(r.operation_id)}`}>{r.name ?? r.strategy_name}</Link><small>{r.operation_id}・{r.strategy_id}（{r.follow ? "最新に追従" : "作成時の内容"}{r.wanted_version != null ? "・切り替え待ち" : ""}）</small></td>
          <td className="narrow-hide">{r.account.label}</td>
          <td className="narrow-hide">{r.from}</td>
          <td className="narrow-hide">{r.last?.day ?? "—"}{r.last?.restated && <small>過去の記録と違う日あり</small>}</td>
          <td className="num">{r.last ? yen(Number(r.last.equity)) : "—"}</td>
          <td className="num">{r.last && initial ? percent(Number(r.last.equity) / initial - 1) : "—"}</td>
          <td className="num narrow-hide">{r.last?.holdings ?? "—"}</td>
          <td className="num">{!r.batch_enabled || r.stopped_at !== null ? <>—<small>停止中</small></> : (r.last?.next_orders ?? "—")}</td>
          <td className="num narrow-hide">{yen(Number(r.effective.effective))}</td>
          <td className="fold">{STATE_LABELS[r.state]}{r.stopped_at && <small>{jst(r.stopped_at)}</small>}{r.notice?.stop && <small>前進が止まっています（{r.notice.stop.code}）</small>}</td>
        </tr>;
      })}</tbody>
    </table></ScrollBox>}
  </div>;
}

/** The settings dialog: only the fields that differ are sent. */
function SettingsDialog({ operation, close, opener, done }: { operation: OperationRow; close: () => void; opener: HTMLElement | null; done: (v: OperationDetail) => void }) {
  const [priority, setPriority] = useState(String(operation.priority));
  const [memo, setMemo] = useState("");
  const following = operation.follow === true;
  const [follow, setFollow] = useState(following);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const change: OperationSettingsChange = {};
  if (priority.trim() !== String(operation.priority)) change.priority = Number(priority);
  if (follow !== following) change.follow = follow;
  const invalid = [
    priority.trim() === "" || !Number.isInteger(Number(priority)) ? "優先順位" : "",
  ].filter(Boolean);
  const changed = Object.keys(change).length > 0;
  const save = async () => {
    setBusy(true);
    setError("");
    try {
      done(await operationApi.settings(operation.operation_id, { ...change, ...(memo.trim() && { memo: memo.trim() }) }));
      close();
    } catch (e) { setError(messageOf(e)); } finally { setBusy(false); }
  };
  return <Modal title="運用の設定を変える" close={close} opener={opener}>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">変更は履歴に追記され、効力日は次の判断日です（過去へは遡りません）。変えられるのは、Strategyの最新に追従するかどうか・優先順位・メモです。口座・手数料は変えられません（変えるときは新しい運用を作ります）。予算（{amount(operation.budget_jpy)}）と再投資（{operation.reinvest ? "オン" : "オフ"}）は、いまの段階では変えられません（毎日の計算がまだ読まないため）。運用を止めるときは「停止する」を使います。</p></details>
    <div className="strategy-filters">
      <label className="check"><input type="checkbox" checked={follow} onChange={e => setFollow(e.target.checked)} />Strategyの最新に追従する</label>
      <label>優先順位（同じ口座で小さい順に積む）<input aria-label="優先順位" inputMode="numeric" value={priority} onChange={e => setPriority(e.target.value)} /></label>
      <label>メモ（任意）<input aria-label="メモ" value={memo} onChange={e => setMemo(e.target.value)} /></label>
    </div>
    <details className="strategy-field-note"><summary>Strategyの最新に追従</summary><p className="muted">オンにすると、次の判断日から、その日の18:00より前に保存したStrategyの最新の内容で動きます（18:00以後の保存は翌判断日から）。記録済みの日は変わりません。列や配分の形が違う内容には切り替わらず、いまの内容のまま続けて、待っていることを上に出します。オフにすると、いま動いている内容のまま続けます。</p></details>
    {changed && <ul aria-label="変更する内容">
      {change.follow !== undefined && <li>Strategyの最新に追従: {changeText(following)} → {changeText(change.follow)}</li>}
      {change.priority !== undefined && <li>優先順位: {operation.priority} → {change.priority}</li>}
    </ul>}
    {invalid.length > 0 && <p className="muted">入力を確かめてください: {invalid.join("・")}</p>}
    {error && <p role="alert">{error}</p>}
    <div className="feature-actions"><button type="button" disabled={!changed || invalid.length > 0 || busy} onClick={() => void save()}>変更を記録する</button></div>
  </Modal>;
}

/** `/operations/{id}`: the effective budget, the next open's orders, the holdings, the journal and the settings history. */
function OperationView({ operationId }: { operationId: string }) {
  const [operation, setOperation] = useState<OperationDetail>();
  const [error, setError] = useState("");
  const [instrument, setInstrument] = useState<string>();
  const [dialog, setDialog] = useState<"settings" | "switch" | "stop" | "delete">();
  const opener = useRef<HTMLElement | null>(null);
  const context = useContext();
  const nameMap = useMemo(() => names(context), [context]);
  useEffect(() => {
    let active = true;
    operationApi.get(operationId).then(v => { if (active) setOperation(v); }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [operationId]);
  // A link to one day's record (`#day-<day>`, from the proposals' notice) lands on that row once the journal is shown.
  const loaded = !!operation;
  useEffect(() => {
    if (loaded && location.hash.startsWith("#day-")) document.getElementById(location.hash.slice(1))?.scrollIntoView?.({ block: "center" });
  }, [loaded]);
  if (error && !operation) return <section className="state"><h1>見つかりません</h1><p role="alert">{error}</p><Link href="/operations">一覧へ戻る</Link></section>;
  if (!operation) return <p role="status">読み込んでいます…</p>;
  const open = (which: "settings" | "switch" | "stop" | "delete") => (e: React.MouseEvent<HTMLElement>) => { opener.current = e.currentTarget; setDialog(which); };
  const stop = async () => {
    try { setOperation(await operationApi.stop(operationId)); setDialog(undefined); } catch (e) { setError(messageOf(e)); setDialog(undefined); }
  };
  const remove = async () => {
    try { await operationApi.delete(operationId); navigate("/operations"); } catch (e) { setError(messageOf(e)); setDialog(undefined); }
  };
  const stopped = !operation.batch_enabled || operation.stopped_at !== null;
  const last = operation.journal.at(-1);
  const latest = operation.latest;
  const curve = latest?.result.equity_curve ?? [];
  const initial = operation.account.initial_cash === undefined ? null : Number(operation.account.initial_cash);
  const created = operation.created_at ? jstDay(operation.created_at) : null;
  // The forward part: the valuations recorded on or after the day the operation was created.
  const before = created ? [...curve].reverse().find(p => dayOf(p.as_of) < created) : undefined;
  const forwardBase = before?.equity ?? initial;
  // The newer content the operation waits for: the latest row says it could not run.
  const lastVersion = operation.versions?.at(-1);
  const waiting = operation.follow && lastVersion?.source === "fallback" ? lastVersion : undefined;
  const params = Object.entries(operation.parameters).map(([n, v]) => `$${n}=${String(v)}`).join(" ");
  return <div className="feature-page">
    <p><Link href="/operations">← 一覧へ戻る</Link></p>
    <div className="section-heading">
      <h1>{operation.name ?? operation.strategy_name}</h1>
      <div className="feature-actions">
        {!stopped && <button type="button" className="secondary" onClick={open("settings")}>設定を変える</button>}
        {!stopped && !operation.follow && <button type="button" className="secondary" onClick={open("switch")}>新しい内容に切り替える</button>}
        {!stopped && <button type="button" className="secondary" onClick={open("stop")}>停止する</button>}
        {stopped && <button type="button" className="secondary" onClick={open("delete")}>削除する</button>}
      </div>
    </div>
    <p className="muted">{operation.operation_id}・<Link href={`/strategies/${encodeURIComponent(operation.strategy_id)}/${operation.version}`}>{operation.strategy_id}（{operation.follow ? "いま動いている内容・最新に追従" : "作成時の内容"}）</Link>・開始日 {operation.from}{created && created > operation.from ? `（作成 ${created}。作成前は過去を流した分）` : ""}・{operation.account.label}{initial !== null ? `（初期資金 ${yen(initial)}円）` : ""}・{STATE_LABELS[operation.state]}{operation.stopped_at ? `（${jst(operation.stopped_at)}）` : ""}</p>
    <details className="strategy-field-note"><summary>作成時の条件</summary><p className="muted">予算 {amount(operation.budget_jpy)}・再投資 {operation.reinvest ? "オン" : "オフ"}・優先順位 {operation.priority}・{operation.provider && operation.provider !== "RATE" ? `手数料の計算は ${PROVIDERS.find(p => p.id === operation.provider)?.label ?? operation.provider}` : `手数料率 ${number(operation.commission_rate)}`}・slippage {number(operation.slippage_bps)}bps{params ? `・${params}` : ""}・買付対象の条件 {operation.settings.budget_follows_cash ? "予算は資金に追従" : `予算 ${yen(operation.settings.target_gross_budget_jpy)}円`}・最低{operation.settings.minimum_purchasable_lots}単元（作成時）{operation.settings.max_positions !== undefined && `・保有上限 ${operation.settings.max_positions === null ? "なし" : `${operation.settings.max_positions}銘柄`}`}{typeof operation.settings.position_budget === "number" && `・1銘柄の予算 ${yen(operation.settings.position_budget)}円まで`}</p></details>
    {stopped && !operation.stopped_at && <p className="muted">日バッチの対象ではありません。</p>}
    {!stopped && <p className="muted">日バッチの対象です（日次取得の後に流し直します）。</p>}
    {error && <p role="alert">{error}</p>}
    <NoticePanel notice={operation.notice} />
    {waiting && <div role="note" className="operation-waiting">
      <p>新しく保存した内容に切り替えられず、いまの内容のまま動いています。{!stopped && waiting.code === "OPERATION_PARAMETER_DROPPED" && <> <button type="button" className="secondary" onClick={open("switch")}>対応を確かめて切り替える</button></>}</p>
      <details className="strategy-field-note"><summary>理由</summary><p className="muted">{waiting.message ? reasonText(waiting.message) : waiting.code}</p></details>
    </div>}
    <EffectiveBudgetPanel operation={operation} stopped={stopped} />
    {!last && <p>まだ記録はありません。開始日の日足が取得された後の日次取得で、最初の記録を作ります。</p>}
    {last && <>
      <RestatedNote restated={operation.restated} bound={operation.account.kind === "bound"} />
      <section aria-labelledby="operation-orders">
        <h2 id="operation-orders">{stopped ? "停止時点の注文案" : "翌営業日の寄付きの注文"}（{last.day} の判断）</h2>
        {stopped && <p className="muted">この運用は停止しているため、更新されません。</p>}
        <details className="strategy-field-note"><summary>説明</summary><p className="muted">買いの株数は {last.day} に決めた数です（その日の現金で、終値のストップ高の値段で買っても収まる数。立花の成行の拘束額に合わせています）。価格は翌日の始値を {last.day} の終値と仮定した概算です。</p></details>
        <OrdersTable orders={last.next_orders} names={nameMap} />
      </section>
      <section aria-labelledby="operation-holdings">
        <h2 id="operation-holdings">保有（{last.day} の終値）</h2>
        <p>資産 <strong>{yen(last.equity)}円</strong>（うち現金 {yen(last.cash)}円）{initial ? <>・開始からの増減 <strong>{percent(last.equity / initial - 1)}</strong></> : null}{forwardBase && created ? <>・作成日（{created}）以降の増減 <strong>{percent(last.equity / forwardBase - 1)}</strong></> : null}</p>
        {latest?.trades && <TradeLine trades={latest.trades} />}
        {latest && !latest.trades && <p className="muted">取引の要約（勝率・平均損益・損益比）はありません。この結果は、取引の要約を持たない版で作られた記録です。</p>}
        <HoldingsTable holdings={last.holdings} names={nameMap} />
      </section>
    </>}
    {operation.ledger && <LedgerPanel rows={operation.ledger} book={operation.ledger_book} names={nameMap} />}
    {latest && curve.length > 1 && <TimeChart title={created ? "資産（破線=作成日。それより前は作成時に過去を流した部分）" : "資産"} from={dayOf(latest.decision_start)} to={dayOf(latest.decision_end)}
      series={[{ label: "資産", className: "strategy-line-equity", points: curve.map(p => ({ day: dayOf(p.as_of), value: p.equity })) }]}
      guides={created && created > dayOf(latest.decision_start) ? [created] : []} />}
    {operation.journal.length > 0 && <section aria-labelledby="operation-journal">
      <h2 id="operation-journal">日ごとの記録（新しい順）</h2>
      <p className="muted">その日に記録した値で、後から書き換えません。</p>
      <ScrollBox><table className="strategy-table">
        <thead><tr><th>日</th><th className="num">資産（円）</th><th className="num">現金（円）</th><th className="num">保有</th><th className="num">約定（寄付き）</th><th className="num">翌営業日の注文</th><th>記録</th><th>過去の記録との違い</th></tr></thead>
        <tbody>{[...operation.journal].reverse().map(e => <tr key={e.day} id={`day-${e.day}`}>
          <td>{e.day}</td>
          <td className="num">{yen(e.equity)}</td>
          <td className="num">{yen(e.cash)}</td>
          <td className="num">{e.holdings.length}</td>
          <td className="num">{e.fills.length}</td>
          <td className="num">{e.next_orders.length}</td>
          <td title={`記録したアプリの版 ${e.build_id}`}>{jst(e.recorded_at)}</td>
          <td>{e.restated ? `${e.restated.day} が違う` : "—"}</td>
        </tr>)}</tbody>
      </table></ScrollBox>
    </section>}
    <VersionHistory strategyId={operation.strategy_id} rows={operation.versions ?? []} />
    <SettingsHistory rows={operation.settings_history} />
    {latest && <>
      <StrategyDetails result={{ operation_id: operationId }} period={{ from: dayOf(latest.decision_start), to: dayOf(latest.decision_end) }} names={nameMap}
        onSelectInstrument={setInstrument} onExpired={setError} />
      {instrument && <InstrumentPanel result={{ operation_id: operationId }} instrumentId={instrument} onExpired={setError} onClose={() => setInstrument(undefined)} />}
    </>}
    {dialog === "switch" && <SwitchDialog operation={operation} close={() => setDialog(undefined)} opener={opener.current} done={setOperation} />}
    {dialog === "settings" && <SettingsDialog operation={operation} close={() => setDialog(undefined)} opener={opener.current} done={setOperation} />}
    {dialog === "delete" && <Modal title="運用を削除する" close={() => setDialog(undefined)} opener={opener.current}>
      <p>{operation.operation_id}（{operation.name ?? operation.strategy_name}）を削除します。一覧に出なくなります。記録のファイルはディスクに残りますが、画面からは戻せません。</p>
      <div className="feature-actions"><button type="button" onClick={() => void remove()}>削除する</button></div>
    </Modal>}
    {dialog === "stop" && <Modal title="運用を停止する" close={() => setDialog(undefined)} opener={opener.current}>
      <p>停止すると、日バッチの対象から外れ、日次取得の後に流し直さなくなります。これまでの記録と最新の結果は残ります。
        {operation.can_resume ? "休止期間として記録され、あとで再開できます。" : "仮想口座の運用の停止は取り消せません（続けるときは新しい運用を作ります）。"}</p>
      <div className="feature-actions"><button type="button" onClick={() => void stop()}>停止する</button></div>
    </Modal>}
  </div>;
}

/** `/operations/new/{strategyId}/{version}`: the conditions of a new operation on a virtual account, confirmed before it is made. */
function OperationCreator({ strategyId, version }: { strategyId: string; version: number }) {
  const accountsShown = useDataKinds().accounts;
  const [saved, setSaved] = useState<StrategyVersion | null>();
  const [parameters, setParameters] = useState<Parameter[]>();
  const [partUses, setPartUses] = useState<PartUse[]>([]);
  const context = useContext();
  const [name, setName] = useState("");
  const [from, setFrom] = useState("");
  const [cash, setCash] = useState(START_CONDITIONS.cash);
  const [provider, setProvider] = useState<Provider>("RATE");
  const [commission, setCommission] = useState(START_CONDITIONS.commission);
  const [slippage, setSlippage] = useState(START_CONDITIONS.slippage);
  // The default: an operation follows its Strategy's latest version (the user adjusts a Strategy on purpose).
  const [follow, setFollow] = useState(true);
  // The account: "" is a virtual account of its own; otherwise a QRP account bound to a provider's (live.md §3: stage 3 or more, JPY).
  const [accountId, setAccountId] = useState("");
  const [accounts, setAccounts] = useState<BoundAccount[]>([]);
  const [allotted, setAllotted] = useState<Record<string, number>>({});
  useEffect(() => {
    accountApi.list().then(r => setAccounts(r.accounts.filter(isBound).filter(a => a.stage >= 3 && a.currency === "JPY")), () => setAccounts([]));
    operationApi.list().then(r => {
      const sums: Record<string, number> = {};
      for (const o of r.operations) if (o.account.kind === "bound" && o.account.account_id && o.stopped_at === null) sums[o.account.account_id] = (sums[o.account.account_id] ?? 0) + Number(o.account.initial_cash ?? 0);
      setAllotted(sums);
    }, () => {});
  }, []);
  const account = accounts.find(a => a.account_id === accountId);
  const pickAccount = (id: string) => {
    setAccountId(id);
    // Bound: what the account traded cannot be made up afterwards, so it starts at the last day; a save alone does not change its trading.
    if (id) { setFollow(false); if (context?.last) setFrom(context.last); } else setFollow(true);
  };
  // The candidate conditions are always named: the Settings' values only start the fields.
  const runBasis = useRunBasis();
  const basis = useRunConditions(runBasis, undefined, saved?.former_max_positions);
  const [values, setValues] = useState<Record<string, string>>({});
  const [confirming, setConfirming] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const opener = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    let active = true;
    strategyApi.list().then(v => {
      if (!active) return;
      const found = v.strategies.find(s => s.strategy_id === strategyId)?.versions.find(x => x.version === version) ?? null;
      setSaved(found);
      if (found) strategyApi.analyze(definitionOf(found)).then(a => { if (active) { setPartUses(a.parts ?? []); setParameters(a.parameters); } }, e => { if (active) setError(messageOf(e)); });
    }).catch(e => { if (active) setError(messageOf(e)); });
    return () => { active = false; };
  }, [strategyId, version]);
  // The start defaults to the last day with daily bars: its decision makes the first orders.
  useEffect(() => { if (context?.last && !from) setFrom(context.last); }, [context]);
  if (saved === null) return <section className="state"><h1>見つかりません</h1><p>指定したStrategyの版はありません。</p><Link href="/strategies">一覧へ戻る</Link></section>;
  // An FX Strategy is tried with fx_trial on its own page; this door is the Japanese stocks' (the Service answers STRATEGY_MARKET_FX).
  if (saved?.market === "fx") return <section className="state"><h1>FXのStrategy</h1><p>FXのStrategyは、Strategyの画面の試算で確かめます。</p><Link href={`/strategies/${encodeURIComponent(strategyId)}`}>Strategyを開く</Link></section>;
  if (!saved || !parameters) return <>{error && <p role="alert">{error}</p>}<p role="status">読み込んでいます…</p></>;
  const params = parameterValues(parameters, values);
  const missing: string[] = [];
  if (!from) missing.push("開始日");
  if (cash.trim() === "" || !(Number(cash) > 0)) missing.push("予算・初期資金");
  if (provider === "RATE" && (commission.trim() === "" || !Number.isFinite(Number(commission)))) missing.push("手数料率");
  if (slippage.trim() === "" || !Number.isFinite(Number(slippage))) missing.push("slippage");
  missing.push(...basis.missing);
  if (!params) missing.push("parameterの値");
  const create = async () => {
    if (!params) return;
    setSending(true);
    setError("");
    try {
      const made = await operationApi.create({
        minimum_purchasable_lots: basis.lotsValue!, target_gross_budget_jpy: basis.budgetValue!, budget_follows_cash: basis.follows, max_positions: basis.maxPositionsValue ?? null, position_budget: basis.positionBudgetValue ?? null,
        strategy_id: strategyId, version, follow, parameters: params, from, ...(name.trim() && { name: name.trim() }),
        account: account ? { kind: "bound", account_id: account.account_id } : { kind: "virtual", initial_cash: cash.trim() }, budget_jpy: cash.trim(), reinvest: true, batch_enabled: true,
        ...(provider !== "RATE" && { provider }), commission_rate: provider === "RATE" ? Number(commission) : 0, slippage_bps: Number(slippage),
      });
      navigate(`/operations/${encodeURIComponent(made.operation_id)}`);
    } catch (e) {
      setError(messageOf(e));
      setConfirming(false);
    } finally {
      setSending(false);
    }
  };
  return <div className="feature-page">
    <p><Link href={`/strategies/${encodeURIComponent(strategyId)}/${version}`}>← {saved.name}（{jst(saved.saved_at)} の内容）へ戻る</Link></p>
    <h1>運用を始める: {saved.name}（{jst(saved.saved_at)} の内容）</h1>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">開始日から最新の日足までを試算と同じ計算で流し、以後は日バッチ（日次取得の後）で毎日流し直して、その日の資産・保有と翌営業日の寄付きの注文を記録します。 口座・手数料は作った後に変えられません（変えるときは新しい運用を作ります）。「Strategyの最新に追従する」がオンなら、Strategyを保存し直した後の判断日から最新の内容で動きます（18:00より前の保存はその日の判断から）。オフなら、この内容のまま動きます。作った後も設定で切り替えられます。</p></details>
    <p className="muted">決めるのは次の4つです。ほかは既定のままで始められます。</p>
    <div className="strategy-filters">
      <label>口座<select aria-label="口座" value={accountId} onChange={e => pickAccount(e.target.value)}>
        <option value="">仮想口座（この運用専用）</option>
        {accounts.map(a => <option key={a.account_id} value={a.account_id}>{a.name}（{a.provider}・{a.env === "PAPER" ? "ペーパー" : a.env ?? "環境 不明"}）</option>)}
      </select><FieldHint>仮想口座は、この運用だけのお金の記録です。実際の注文は出しません。</FieldHint></label>
      <label>開始日<input type="date" aria-label="開始日" min={(account ? context?.last : context?.first) ?? undefined} max={context?.last ?? undefined} value={from} disabled={Boolean(account)} onChange={e => setFrom(e.target.value)} /><FieldHint>既定は日足の最後の日。その日の判断（翌営業日の注文）から始まります。</FieldHint></label>
      <label>{account ? "この運用への割り付け（円）" : "予算・初期資金（円）"}<input aria-label={account ? "この運用への割り付け" : "予算・初期資金"} inputMode="numeric" placeholder="例 1000000" value={cash} onChange={e => setCash(e.target.value)} /><FieldHint>例 1000000（100万円）</FieldHint></label>
      <MaxPositionsField basis={basis} hint />
    </div>
    <MoreConditions summary="費用と買い方の条件" known={runBasis !== undefined} now={`${provider === "RATE" ? `手数料率 ${commission}` : PROVIDERS.find(p => p.id === provider)!.label}・slippage ${slippage}bps・${runConditionsText(basis.lots, basis.budget, basis.follows, basis.maxPositions, basis.maxAnswered, basis.positionBudget)}`}
      needed={(provider === "RATE" && (commission.trim() === "" || !Number.isFinite(Number(commission)))) || slippage.trim() === "" || basis.foldMissing}>
      <label>手数料<Term name="手数料" /><select aria-label="手数料の決め方" value={provider} onChange={e => setProvider(e.target.value as Provider)}>
        {PROVIDERS.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
      </select><FieldHint>試算と同じ既定は手数料率 0。証券会社の手数料表を選ぶこともできます。</FieldHint></label>
      {provider === "RATE" && <label>手数料率<input aria-label="手数料率" inputMode="decimal" placeholder="例 0" value={commission} onChange={e => setCommission(e.target.value)} /><FieldHint>売買代金に掛ける率。例 0.001（0.1%）</FieldHint></label>}
      <label>slippage<Term name="スリッページ" />（bps）<input aria-label="slippage" inputMode="decimal" placeholder="例 10" value={slippage} onChange={e => setSlippage(e.target.value)} /><FieldHint>寄付きの値から不利にずれる分。例 10（0.1%）</FieldHint></label>
      <label>最低単元数<input aria-label="最低単元数" inputMode="numeric" placeholder="例 1" value={basis.lots} onChange={e => basis.setLots(e.target.value)} /><SettingsHint from={Boolean(runBasis)} example="例 1（100株）" /></label>
      <label>1銘柄の予算（円）<input aria-label="1銘柄の予算" inputMode="numeric" value={basis.positionBudget} placeholder="空欄は使わない" onChange={e => basis.setPositionBudget(e.target.value)} /><FieldHint>空欄なら使いません。例 300000（1銘柄に30万円まで）</FieldHint></label>
      <label>買付対象の予算（円）<input aria-label="買付対象の予算" inputMode="numeric" placeholder="例 1000000" value={basis.budget} onChange={e => basis.setBudget(e.target.value)} /><SettingsHint from={Boolean(runBasis)} example="例 1000000。候補に入れる銘柄を絞る基準です（終値×100株×最低単元数 ≤ 予算）" /></label>
      <label className="check"><input type="checkbox" checked={basis.follows} onChange={e => basis.setFollows(e.target.checked)} />予算を現金に追従させる</label>
    </MoreConditions>
    <MoreConditions summary="名前・Strategyの数・最新への追従" now={`${name.trim() || saved.name}・${follow ? "最新に追従する" : "この内容のまま"}${parameters.length > 0 ? "・数は保存した値" : ""}`} needed={!params}>
      <label>名前（任意）<input aria-label="名前" placeholder={saved.name} value={name} onChange={e => setName(e.target.value)} /><FieldHint>空欄ならStrategyの名前です。</FieldHint></label>
      <label className="check"><input type="checkbox" checked={follow} onChange={e => setFollow(e.target.checked)} />Strategyの最新に追従する</label>
      {parameters.map(p => <label key={p.name}><ParameterName p={p} /> <input aria-label={`$${p.name}`} value={values[p.name] ?? String(p.default)} onChange={e => { const value = e.target.value; setValues(v => ({ ...v, [p.name]: value })); }} /></label>)}
    </MoreConditions>
    <details className="strategy-field-note"><summary>説明</summary><p className="muted">いまの段階の取り決め: 予算は初期資金と同じ額で、損益は再投資し、日バッチの対象として作ります。作るときは変えられません（毎日の計算がまだ読まないため）。</p></details>
    {account ? <p className="muted">口座: {account.name}。この口座で動いている運用への割り付けの合計 {yen(allotted[account.account_id] ?? 0)}円。口座の{SHORT_NAME}の予算は割り付けの上限にしません（この運用の現金は、割り付けに運用の損益を足した額です）。開始日は最後の日足で、口座の売買は後から作れないため変えられません。毎晩の注文案は、この運用の台帳に残ります。</p>
      : <p className="muted">口座: 仮想口座（この運用専用）。{accountsShown ? "口座に結び付けるには、口座の画面で段階3以上・円の口座にします（いまはペーパーの口座だけ）。" : "口座に結び付けるには、口座を読めるプロバイダー（証券会社・FX 会社）をデータ設定で承認すると出る口座の画面で、段階3以上・円の口座にします（いまはペーパーの口座だけ）。"}</p>}
    {context?.last && <details className="strategy-field-note"><summary>開始日の決め方</summary><p className="muted">取得済みの日足の最後の日は {context.last} です。開始日をその日にすると、その日の判断（翌営業日の寄付きの注文）から始まります。より前の日にすると、作成時にその日から流した結果を持って始まります（作成日より前の部分は後知恵です）。</p></details>}
    <FloatingPartsNote uses={partUses} />
    <DataCheckNote source={{ strategy_id: strategyId, version }} parameters={params ?? undefined} from={from} />
    {/* Said once the data settings are read: before, every value they bring looked missing for a moment. */}
    {runBasis !== undefined && missing.length > 0 && <p className="muted">未入力: {missing.join("・")}</p>}
    {error && <p role="alert">{error}</p>}
    <div className="feature-actions"><button type="button" ref={opener} disabled={missing.length > 0} onClick={() => setConfirming(true)}>作成内容を確認</button></div>
    {confirming && params && <Modal title="運用の作成" close={() => setConfirming(false)} opener={opener.current}>
      <ul>
        <li>Strategy: {saved.name}（{strategyId}・{jst(saved.saved_at)} の内容）・{follow ? "保存し直すと、その後の判断日から最新の内容で動きます（最新に追従）" : "この内容のまま動きます（最新に追従しない）"}</li>
        {name.trim() && <li>名前: {name.trim()}</li>}
        <li>開始日: {from}</li>
        <li>{account ? `口座: ${account.name}（${account.provider}）・この運用への割り付け ${yen(Number(cash))}円・再投資 オン・日バッチ 対象` : `口座: 仮想口座（この運用専用）・初期資金と予算 ${yen(Number(cash))}円・再投資 オン・日バッチ 対象`}</li>
        <li>{provider === "RATE" ? `手数料率 ${commission}` : PROVIDERS.find(p => p.id === provider)!.label}・slippage {slippage}bps・{runConditionsText(basis.lots, basis.budget, basis.follows, basis.maxPositions, basis.maxAnswered, basis.positionBudget)}</li>
        {parameters.length > 0 && <li>parameter: <ParameterValues values={params} parameters={parameters} /></li>}
        <li>買付対象の条件（予算・最低単元数）を作成時の値で写して使い、後でデータ設定を変えてもこの運用は変わりません。</li>
      </ul>
      <div className="feature-actions"><button type="button" disabled={sending} onClick={() => void create()}>{sending ? "作成して流しています…" : "作成する"}</button></div>
    </Modal>}
  </div>;
}

/** The operations screen: `/operations`, `/operations/new/{strategyId}/{version}`, `/operations/{id}`. */
export default function Operations({ path }: { path: string }) {
  const parts = path.split("/").slice(2).filter(Boolean).map(decodeURIComponent);
  if (parts.length === 0) return <OperationList />;
  if (parts[0] === "new" && parts.length === 3 && Number.isInteger(Number(parts[2])) && Number(parts[2]) > 0) {
    return <OperationCreator key={`${parts[1]}/${parts[2]}`} strategyId={parts[1]} version={Number(parts[2])} />;
  }
  if (parts.length === 1) return <OperationView key={parts[0]} operationId={parts[0]} />;
  return <NotFoundPage />;
}
