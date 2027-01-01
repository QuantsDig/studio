import type { LedgerBook, LedgerRow } from "./api";
import { ScrollBox } from "./ScrollBox";
import { instrumentCode, yen } from "./strategyLabels";

/** The state of an order, as its last line says it (live.md §3). */
export const LEDGER_KIND: Record<LedgerRow["kind"], string> = {
  PROPOSED: "注文案", SENT: "送信済み", FILLED: "約定", UNFILLED: "約定せず", REJECTED: "断られた", SKIPPED: "出さなかった", UNKNOWN: "送ったか確かめ中",
};
/** Why a proposal differs from the computation's order: a fact, not a verdict. */
export const LEDGER_NOTE: Record<string, string> = {
  AS_COMPUTED: "計算どおり",
  SELL_HELD_ONLY: "実際に持っている分だけ売る",
  SELL_NOT_IN_COMPUTATION: "計算は持っていないが、台帳にあるので売る",
  NOTHING_HELD: "実際には持っていない",
  OPERATION_CASH_SHORT: "この運用の現金が足りない",
  ACCOUNT_POWER_SHORT: "口座の買付余力が足りない",
  NO_ESTIMATE: "概算価格がない",
  HELD_OVER: "前の日に保留した分",
};
const REASON: Record<string, string> = { HELD_OVER: "保留", PASSED: "見送り", SELL_OVER_HOLDING: "口座の保有を超える売り" };

/** Each order's last line, the newest decision day first. */
export function ledgerOrders(rows: LedgerRow[]): LedgerRow[] {
  const last = new Map<string, LedgerRow>();
  for (const r of rows) last.set(r.client_id, r);
  return [...last.values()].sort((a, b) => b.decision_day.localeCompare(a.decision_day) || a.n - b.n);
}

function LedgerTable({ rows, names }: { rows: LedgerRow[]; names: Map<string, string> }) {
  return <ScrollBox><table className="strategy-table">
    <thead><tr><th>判断日</th><th>銘柄</th><th>売買</th><th className="num">株数</th><th className="num">計算の株数</th><th>状態</th><th>計算と違う理由</th><th className="num">参考価格</th><th className="num">約定価格</th></tr></thead>
    <tbody>{rows.map(r => <tr key={r.n}>
      <td>{r.decision_day}</td>
      <td><span title={r.instrument_id}>{instrumentCode(r.instrument_id)}</span>{names.get(r.instrument_id) && <small className="strategy-name">{names.get(r.instrument_id)}</small>}</td>
      <td>{r.side === "BUY" ? "買い" : "売り"}</td>
      <td className="num">{yen(r.quantity)}</td>
      <td className="num">{r.computed_quantity === undefined ? "—" : yen(r.computed_quantity)}</td>
      <td>{LEDGER_KIND[r.kind] ?? r.kind}{r.reason && `（${REASON[r.reason] ?? r.reason}）`}</td>
      <td>{r.note ? LEDGER_NOTE[r.note] ?? r.note : "—"}</td>
      <td className="num">{r.reference_price === undefined ? "—" : yen(r.reference_price)}</td>
      <td className="num">{r.price === undefined ? "—" : yen(Number(r.price))}</td>
    </tr>)}</tbody>
  </table></ScrollBox>;
}

/**
 * A bound operation's ledger (live.md §3): what is really held and the cash by the ledger alone, the orders each in its
 * last state, and every line on request. The computation above is the twin; the ledger is what goes to the account.
 */
export function LedgerPanel({ rows, book, names }: { rows: LedgerRow[]; book?: LedgerBook; names: Map<string, string> }) {
  const orders = ledgerOrders(rows);
  const held = Object.entries(book?.held ?? {}).filter(([, n]) => n > 0);
  return <section aria-labelledby="operation-ledger">
    <h2 id="operation-ledger">口座の台帳</h2>
    <p className="muted">口座へ出す注文案と、その後の状態です。上の注文と保有は計算（双子）で、口座の約定は計算に戻しません。</p>
    {book && <p>台帳の現金 <strong>{yen(Math.round(book.cash))}円</strong>・実際の保有 {held.length}銘柄{held.length > 0 && `（${held.map(([id, n]) => `${instrumentCode(id)} ${yen(n)}株`).join("・")}）`}・約定 {book.fills}件</p>}
    {orders.length === 0 ? <p>台帳にはまだ行がありません。最初の夜の計算のあとに注文案が入ります。</p> : <LedgerTable rows={orders} names={names} />}
    {rows.length > orders.length && <details className="strategy-field-note">
      <summary>台帳の全行（{rows.length}行、古い順）</summary>
      <LedgerTable rows={rows} names={names} />
    </details>}
  </section>;
}
