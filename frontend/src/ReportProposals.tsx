import { useEffect, useState } from "react";
import { envMark } from "./providerLabels";
import { accountApi, ApiError, isBound, type AccountProposals, type BoundAccount, type ProposalBundle, type ProposalChoice, type ProposalOrder, type SentProposals, type SettledProposals } from "./api";
import { InstrumentCandles } from "./LiveReport";
import { LEDGER_KIND, LEDGER_NOTE } from "./LedgerPanel";
import { Link } from "./nav";
import { messageOf } from "./previewSupport";
import { ScrollBox } from "./ScrollBox";
import { instrumentCode, yen } from "./strategyLabels";

/** The sell of a ledger holding the new computation does not hold, said for an operation whose past the run gave differently (旧番号 1165). */
export const RESTATED_SELL = "新しい計算では持っていない銘柄（台帳にあるので売る）";
/** A ledger note in words; a sell-all of an operation whose past changed says why the computation does not hold it. */
export const noteText = (note: string, restated: boolean) =>
  restated && note === "SELL_NOT_IN_COMPUTATION" ? RESTATED_SELL : LEDGER_NOTE[note] ?? note;

/**
 * The operations whose recorded past the latest night gives differently (a new build or data received again): their
 * proposals are the new computation with the ledger's holdings put on it. A fact with the first changed day and a link
 * to that day's record; nothing when no operation says so.
 */
export function RestatedProposals({ operations }: { operations: AccountProposals["operations"] }) {
  const restated = operations.filter(o => o.restated);
  if (restated.length === 0) return null;
  return <>{restated.map(o => <p key={o.operation_id} role="note" className="report-restated">
    {o.name ?? o.operation_id}: 版の更新かデータの変更で過去の計算が変わりました（変わった最初の日 <Link href={`/operations/${encodeURIComponent(o.operation_id)}#day-${o.restated!.day}`}>{o.restated!.day}</Link>）。この注文案は、新しい計算に保有を合わせた物です。
  </p>)}</>;
}

/**
 * The instruments an operation's ledger holds more of than its latest night computed: both numbers, and
 * whether a sell of it stands tonight. Shown every night, a night with no proposal of it too; nothing when none.
 */
export function LedgerOver({ proposals, names }: { proposals: AccountProposals; names: Map<string, string> }) {
  const over = proposals.operations.filter(o => o.ledger_over && o.ledger_over.length > 0);
  const unread = proposals.operations.filter(o => o.ledger_over === null);
  if (over.length === 0 && unread.length === 0) return null;
  const selling = (operationId: string, instrumentId: string) => proposals.instruments.some(b => b.side === "SELL" && b.instrument_id === instrumentId
    && b.orders.some(o => o.operation_id === operationId && o.quantity > 0));
  return <div role="note" className="report-ledger-over">
    {unread.map(o => <p key={o.operation_id}>{o.name ?? o.operation_id}: 分割・併合の換算に使うデータを読めなかったため、口座の台帳と夜の計算の保有を比べていません。</p>)}
    {over.map(o => <div key={o.operation_id}>
      <p>{o.name ?? o.operation_id}: 口座の台帳の保有が、夜の計算の保有より多い銘柄です。</p>
      <ul>{o.ledger_over!.map(h => <li key={h.instrument_id}>
        {instrumentCode(h.instrument_id)}{names.get(h.instrument_id) ? ` ${names.get(h.instrument_id)}` : ""}: 台帳 {yen(h.held_quantity)}株・計算 {yen(h.computed_quantity)}株（多い分 {yen(h.held_quantity - h.computed_quantity)}株）・
        {selling(o.operation_id, h.instrument_id) ? "この注文案に売りがあります" : "この注文案に売りはありません"}
      </li>)}</ul>
    </div>)}
  </div>;
}

/** A share of the day's volume in words: a fact, no threshold. */
const shareText = (quantity: number, volume: number) => {
  const p = quantity / volume * 100;
  return p < 0.01 ? "0.01%未満" : `${p >= 1 ? p.toFixed(1) : p.toFixed(2)}%`;
};
/** A BUY's shares beside the decision day's traded volume; said so when it could not be read. */
export function VolumeShare({ bundle }: { bundle: Pick<ProposalBundle, "quantity" | "session_volume"> }) {
  const v = bundle.session_volume;
  if (v === undefined) return null;
  if (v === null) return <small className="muted report-volume">判断日の出来高を読めませんでした</small>;
  return <small className="muted report-volume">判断日の出来高 {yen(v)}株{bundle.quantity > 0 && v > 0 ? `の${shareText(bundle.quantity, v)}` : ""}</small>;
}

/** The words of a bundle's choice: a fact of what will happen, not a verdict. */
const CHOICE_TEXT: Record<ProposalChoice | "MIXED", string> = {
  SEND: "何もしない＝買う", HOLD_OVER: "保留（明日も候補）", PASS: "見送り（買わない）", MIXED: "運用で違う",
};

/** Why the morning's sending left an order out or what the provider said: a fact, not a verdict. */
const SEND_REASON: Record<string, string> = {
  HELD_OVER: "保留", PASSED: "見送り",
  ACCOUNT_POWER_SHORT: "口座の買付余力が足りない", NOT_A_MULTIPLE_OF_UNIT: "株数が売買単位の倍数でない", INSTRUMENT_NOT_MAPPED: "プロバイダーの銘柄に写せない",
  NOT_AT_PROVIDER: "プロバイダーに記録がない", RECORD_GONE: "プロバイダーに記録が残っていない。口座で確かめてください",
  SELL_OVER_HOLDING: "口座の保有を超える売り。株数は変えず出さない", POSITIONS_UNREADABLE: "口座の保有を読めなかった", POSITIONS_NOT_SEEN: "口座の保有にこの銘柄が見えない",
  FILL_PRICE_UNAVAILABLE: "約定の価格が取れていない", CANCELLED: "一部だけ約定して取り消し", EXPIRED: "一部だけ約定して期限切れ",
};
/** An order's state in words, with its reason. */
export function stateText(o: Pick<ProposalOrder, "state" | "reason">): string {
  const reason = o.reason ? SEND_REASON[o.reason] ?? (o.state === "SENT" ? "" : o.reason) : "";
  return `${LEDGER_KIND[o.state] ?? o.state}${reason ? `（${reason}）` : ""}`;
}

function Bundle({ bundle, names, operationName, restated, busy, choose }: {
  bundle: ProposalBundle; names: Map<string, string>; operationName: (id: string) => string; restated: (id: string) => boolean;
  busy: boolean; choose: (instrumentId: string, choice: ProposalChoice) => void;
}) {
  const [open, setOpen] = useState(false);
  const buy = bundle.side === "BUY";
  const name = names.get(bundle.instrument_id);
  const wanted = bundle.orders.map(o => `${operationName(o.operation_id)}${o.rank ? ` ${o.rank}位` : ""}`).join("・");
  const price = bundle.orders.find(o => o.reference_price)?.reference_price ?? undefined;
  const press = (choice: ProposalChoice) => choose(bundle.instrument_id, bundle.choice === choice ? "SEND" : choice);
  return <>
    <tr className={bundle.choice === "HOLD_OVER" || bundle.choice === "PASS" ? "report-proposal-skipped" : undefined}>
      <td><button type="button" className="link" aria-expanded={open} onClick={() => setOpen(o => !o)}>{instrumentCode(bundle.instrument_id)}</button>{name && <small className="strategy-name">{name}</small>}</td>
      <td>{buy ? "買い" : "売り"}{!buy && bundle.orders.some(o => o.state !== "PROPOSED") && <small className="muted">（{[...new Set(bundle.orders.map(stateText))].join("・")}）</small>}
        {!buy && bundle.orders.some(o => o.note === "SELL_NOT_IN_COMPUTATION" && restated(o.operation_id)) && <small className="muted report-restated-sell">{RESTATED_SELL}</small>}</td>
      <td>{wanted}</td>
      <td className="num">{yen(bundle.quantity)}株{price ? <small className="muted">（約{yen(Math.round(bundle.quantity * price))}円）</small> : null}{buy && <VolumeShare bundle={bundle} />}</td>
      <td>{buy
        ? bundle.choice === null ? [...new Set(bundle.orders.map(stateText))].join("・")
          : <>
            {CHOICE_TEXT[bundle.choice]}{bundle.choice === "HOLD_OVER" ? <small className="muted">（保留{bundle.held_over_days + 1}日目）</small>
              : bundle.held_over_days > 0 && <small className="muted">（前の日まで{bundle.held_over_days}日保留）</small>}
          </>
        : <span className="muted">売りは選べません</span>}</td>
      <td>{buy && bundle.choice !== null && <span className="report-proposal-actions">
        <button type="button" className="secondary" aria-pressed={bundle.choice === "HOLD_OVER"} disabled={busy} onClick={() => press("HOLD_OVER")}>保留</button>
        <button type="button" className="secondary" aria-pressed={bundle.choice === "PASS"} disabled={busy} onClick={() => press("PASS")}>見送り</button>
      </span>}</td>
    </tr>
    {open && <tr className="report-proposal-detail"><td colSpan={6}>
      <ul className="report-order-lines">{bundle.orders.map(o => <li key={o.client_id}>
        {operationName(o.operation_id)}: {yen(o.quantity)}株{o.computed_quantity !== undefined && o.computed_quantity !== null && o.computed_quantity !== o.quantity ? `（計算は${yen(o.computed_quantity)}株）` : ""}
        ・{stateText(o)}
        {o.note && o.note !== "AS_COMPUTED" ? `・${noteText(o.note, restated(o.operation_id))}` : ""}
      </li>)}</ul>
      <InstrumentCandles operationId={bundle.orders[0].operation_id} instrumentId={bundle.instrument_id}
        estimates={bundle.orders.flatMap(o => o.reference_price ? [o.reference_price] : [])} />
      <p className="muted">銘柄の材料（AIが集めたまとめ）: 調べていない（集める仕組みはまだありません）。</p>
    </td></tr>}
  </>;
}

/** One account's proposals for the next open, by instrument, with 保留・見送り on the buys (live.md §3; design 2026-11-24-report-screen §5). */
function AccountProposalsView({ account, names }: { account: BoundAccount; names: Map<string, string> }) {
  const [shown, setShown] = useState<{ proposals?: AccountProposals; error?: string }>();
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    accountApi.proposals(account.account_id, controller.signal)
      .then(proposals => { if (!controller.signal.aborted) setShown({ proposals }); })
      .catch(e => { if (!controller.signal.aborted) setShown({ error: messageOf(e) }); });
    return () => controller.abort();
  }, [account.account_id]);
  const proposals = shown?.proposals;
  const operationName = (id: string) => proposals?.operations.find(o => o.operation_id === id)?.name ?? id;
  const restated = (id: string) => !!proposals?.operations.find(o => o.operation_id === id)?.restated;
  const choose = (instrumentId: string, choice: ProposalChoice) => {
    if (!proposals?.decision_day) return;
    setBusy(true);
    setNote("");
    accountApi.choose(account.account_id, { decision_day: proposals.decision_day, instrument_id: instrumentId, choice })
      .then(next => {
        setShown({ proposals: next });
        setNote(`${instrumentCode(instrumentId)}を${choice === "SEND" ? "何もしない（買う）に戻しました" : choice === "HOLD_OVER" ? "保留にしました" : "見送りにしました"}。`);
      })
      .catch(e => {
        // The day moved on or the order went out: read again so the screen shows what now stands.
        if (e instanceof ApiError && (e.code === "PROPOSALS_MOVED_ON" || e.code === "ORDER_ALREADY_SENT")) accountApi.proposals(account.account_id).then(p => setShown({ proposals: p }), () => {});
        setNote(`選べませんでした: ${messageOf(e)}`);
      })
      .finally(() => setBusy(false));
  };
  const late = proposals?.operations.filter(o => !o.current) ?? [];
  const sendable = account.env === "PAPER" && account.stage >= 3;
  const picked = proposals?.instruments.filter(b => b.choice === "HOLD_OVER" || b.choice === "PASS") ?? [];
  return <section className="report-operation" aria-labelledby={`report-account-${account.account_id}`}>
    <h2 id={`report-account-${account.account_id}`}><Link href="/accounts">{account.name}</Link><small className="muted report-account-id">（{[account.account_id, account.env && envMark[account.env]].filter(Boolean).join("・")}）</small>の注文案{proposals?.decision_day && <small className="muted">（{proposals.decision_day} の判断・翌営業日の寄付き）</small>}</h2>
    {!shown && <p role="status" className="muted">読み込んでいます…</p>}
    {shown?.error && <p role="alert">注文案を読めませんでした: {shown.error}</p>}
    {proposals && <>
      <p className="muted">銘柄ごとにまとめています。保留・見送りは、その銘柄を買う全部の運用に効きます。何も選ばなければ、そのまま買います。もう一度押すと戻ります。売りは選べません。{picked.length > 0 && ` いま選んでいるもの: 保留${picked.filter(b => b.choice === "HOLD_OVER").length}・見送り${picked.filter(b => b.choice === "PASS").length}。`}</p>
      {late.length > 0 && <p role="status">夜の計算がまだの運用があります（{late.map(o => o.name ?? o.operation_id).join("・")}）。その運用の注文案は、まだ入っていません。</p>}
      <RestatedProposals operations={proposals.operations} />
      <LedgerOver proposals={proposals} names={names} />
      {note && <p role="status">{note}</p>}
      {sendable && <SendBox account={account} proposals={proposals} onSent={next => setShown({ proposals: next })} />}
      {proposals.instruments.some(b => b.orders.some(o => o.state !== "PROPOSED" && !(o.state === "SKIPPED" && (o.reason === "HELD_OVER" || o.reason === "PASSED"))))
        && <SettleBox account={account} onSettled={next => setShown({ proposals: next })} />}
      {proposals.instruments.length === 0
        ? <p>この判断日の注文案はありません。</p>
        : <ScrollBox><table className="strategy-table report-proposals">
          <thead><tr><th>銘柄（押すとチャート）</th><th>売買</th><th>求めている運用</th><th className="num">株数</th><th>いまの選択</th><th>選ぶ</th></tr></thead>
          <tbody>{proposals.instruments.map(b => <Bundle key={`${b.instrument_id}/${b.side}`} bundle={b} names={names}
            operationName={operationName} restated={restated} busy={busy} choose={choose} />)}</tbody>
        </table></ScrollBox>}
    </>}
  </section>;
}

/**
 * 朝の送信 (live.md §3): the orders still to go, sent at a press as market orders at the open, after a second press that
 * says how many; what the provider answered, order by order. Sent only between 8:00 and the provider's cutoff (the
 * Service says so otherwise). Nothing is sent without the press.
 */
function SendBox({ account, proposals, onSent }: { account: BoundAccount; proposals: AccountProposals; onSent: (p: AccountProposals) => void }) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ sent?: SentProposals; error?: string }>();
  const waiting = proposals.instruments.flatMap(b => b.orders.filter(o => o.state === "PROPOSED" && o.quantity > 0).map(o => ({ ...o, side: b.side })));
  const sells = waiting.filter(o => o.side === "SELL").length;
  const send = () => {
    setBusy(true);
    setResult(undefined);
    accountApi.send(account.account_id)
      .then(sent => { setResult({ sent }); setAsking(false); return accountApi.proposals(account.account_id).then(onSent); })
      .catch(e => { setResult({ error: messageOf(e) }); setAsking(false); })
      .finally(() => setBusy(false));
  };
  const counted = (state: string) => result?.sent?.orders.filter(o => o.state === state).length ?? 0;
  // A SELL left proposed because the account's holdings could not be read, or did not show its instrument, is told apart from an
  // order the provider was too busy for.
  const heldBack = (o: { state: string; reason?: string | null }) => o.state === "PROPOSED" && (o.reason === "POSITIONS_UNREADABLE" || o.reason === "POSITIONS_NOT_SEEN");
  const unread = result?.sent?.orders.filter(heldBack).length ?? 0;
  const busyLeft = counted("PROPOSED") - unread;
  const buysSent = result?.sent?.orders.filter(o => o.side === "BUY" && o.state === "SENT").length ?? 0;
  return <div className="report-send">
    {waiting.length > 0 && !asking && <p>
      <button type="button" disabled={busy} onClick={() => setAsking(true)}>寄付きの成行で送る（{waiting.length}件）</button>
      <small className="muted"> 日本時間8:00〜8:59に送れます。売りを先に、買いは運用の優先順で、口座の買付余力に収まる分だけ出します。</small>
    </p>}
    {asking && <p role="group" aria-label="送る確認">
      {account.name}へ、{waiting.length}件（売り{sells}・買い{waiting.length - sells}）を寄付きの成行で送ります。{" "}
      <button type="button" disabled={busy} onClick={send}>{busy ? "送っています…" : "送る"}</button>{" "}
      <button type="button" className="secondary" disabled={busy} onClick={() => setAsking(false)}>やめる</button>
    </p>}
    {waiting.length === 0 && !result && proposals.instruments.length > 0 && <p className="muted">送る注文案は残っていません。</p>}
    {result?.error && <p role="alert">送れませんでした: {result.error}</p>}
    {result?.sent && <div role="status">
      <p>{result.sent.orders.length === 0 ? "送る注文案はありませんでした。"
        : `送信済み${counted("SENT")}・断られた${counted("REJECTED")}・確かめ中${counted("UNKNOWN")}・出さなかった${counted("SKIPPED")}${busyLeft ? `・混んでいて出せなかった${busyLeft}（もう一度押すと出します）` : ""}${unread ? `・口座の保有が確かめられず出せなかった売り${unread}` : ""}。`}</p>
      {unread > 0 && <p role="alert">売りは出していません。{buysSent > 0 ? "買いは出ています。" : ""}口座の保有が確かめられた時だけ売りを出します。寄付きの締め切り（日本時間8:59）までにもう一度押して売りが出なければ、その日の売りは出せません。</p>}
      {result.sent.orders.length > 0 && <ul className="report-order-lines">{result.sent.orders.map(o => <li key={o.client_id}>
        {instrumentCode(o.instrument_id)} {o.side === "BUY" ? "買い" : "売り"} {yen(o.quantity)}株: {o.state === "PROPOSED" ? (heldBack(o) ? `出せなかった（${SEND_REASON[o.reason ?? ""] ?? o.reason}）` : "混んでいて出せなかった") : stateText(o)}
      </li>)}</ul>}
      {counted("UNKNOWN") > 0 && <p className="muted">確かめ中の注文は、もう一度は送りません。プロバイダーの注文一覧で確かめてください。</p>}
    </div>}
  </div>;
}

/**
 * 約定の取り込み (live.md §3): the sent orders checked against the provider's records at a press, each one's outcome
 * with its price, and the instruments the ledger and the account hold differently (only those; no verdict).
 */
function SettleBox({ account, onSettled }: { account: BoundAccount; onSettled: (p: AccountProposals) => void }) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ settled?: SettledProposals; error?: string }>();
  const settle = () => {
    setBusy(true);
    setResult(undefined);
    accountApi.settle(account.account_id)
      .then(settled => { setResult({ settled }); return accountApi.proposals(account.account_id).then(onSettled); })
      .catch(e => setResult({ error: messageOf(e) }))
      .finally(() => setBusy(false));
  };
  const settled = result?.settled;
  const holdings = settled?.holdings;
  return <div className="report-send">
    <p>
      <button type="button" className="secondary" disabled={busy} onClick={settle}>{busy ? "取り込んでいます…" : "約定を取り込む"}</button>
      <small className="muted"> 送った注文の結果をプロバイダーの記録で確かめ、台帳に書きます。寄付きの日の15:30からその日のうちに押します。何度押しても同じ行は増えません。</small>
    </p>
    {result?.error && <p role="alert">取り込めませんでした: {result.error}</p>}
    {settled && <div role="status">
      <p>{settled.orders.length === 0 ? "確かめる注文はありませんでした。" : `確かめた注文 ${settled.orders.length}件。`}</p>
      {settled.orders.length > 0 && <ul className="report-order-lines">{settled.orders.map(o => <li key={o.client_id}>
        {instrumentCode(o.instrument_id)} {o.side === "BUY" ? "買い" : "売り"} {yen(o.quantity)}株: {stateText(o)}
        {o.filled && `・${yen(o.filled.quantity)}株を${o.filled.price}円${o.filled.fee !== undefined ? `（手数料${o.filled.fee}円）` : ""}`}
      </li>)}</ul>}
      {settled.holdings_unavailable && <p>台帳と口座の保有: 分割・併合の換算に使うデータを読めなかったため、比べていません（{settled.holdings_unavailable.code}）。約定は台帳に書きました。</p>}
      {holdings && <>
        <p>台帳と口座の保有{holdings.as_of ? `（口座は${holdings.as_of}の時点）` : ""}: {holdings.differences.length === 0 ? "すべての銘柄で株数が同じです。" : `株数が違う銘柄 ${holdings.differences.length}。`}
          {holdings.unreadable_positions > 0 && ` 口座の保有のうち${holdings.unreadable_positions}件は銘柄を読めませんでした。`}</p>
        {holdings.differences.length > 0 && <ScrollBox><table className="strategy-table" aria-label="台帳と口座で株数が違う銘柄">
          <thead><tr><th>銘柄</th><th className="num">台帳（この口座の運用の合計）</th><th className="num">口座</th></tr></thead>
          <tbody>{holdings.differences.map(d => <tr key={d.instrument_id}>
            <td>{instrumentCode(d.instrument_id)}</td><td className="num">{yen(d.ledger)}株</td><td className="num">{d.account < 0 ? <>−{yen(-d.account)}株<small className="muted">（空売り）</small></> : `${yen(d.account)}株`}</td>
          </tr>)}</tbody>
        </table></ScrollBox>}
      </>}
    </div>}
  </div>;
}

/** The accounts at stage 3 or more: each one's proposals for the next open. Nothing shows while there is none. */
export function ReportProposals({ names }: { names: Map<string, string> }) {
  const [accounts, setAccounts] = useState<BoundAccount[]>();
  useEffect(() => { accountApi.list().then(r => setAccounts(r.accounts.filter(isBound).filter(a => a.stage >= 3)), () => setAccounts([])); }, []);
  if (!accounts || accounts.length === 0) return null;
  return <>{accounts.map(a => <AccountProposalsView key={a.account_id} account={a} names={names} />)}</>;
}
