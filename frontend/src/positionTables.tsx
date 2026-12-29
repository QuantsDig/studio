import type { OpenHolding, OpenOrder } from "./api";
import { ScrollBox } from "./ScrollBox";
import { useT } from "./i18n";
import { instrumentCode, orderReasonLabel, percent, yen } from "./strategyLabels";

/** The orders for the next open and the holdings at the last close: the operation's page, the report and a trial to the last day show them alike. */
export function OrdersTable({ orders, names }: { orders: OpenOrder[]; names: Map<string, string> }) {
  const t = useT();
  if (orders.length === 0) return <p>{t("pos.orders.none")}</p>;
  return <ScrollBox><table className="strategy-table">
    <thead><tr><th>{t("pos.col.instrument")}</th><th>{t("pos.col.side")}</th><th>{t("pos.col.reason")}</th><th className="num">{t("pos.col.rank")}</th><th className="num">{t("pos.col.shares")}</th><th className="num">{t("pos.col.estPrice")}</th></tr></thead>
    <tbody>{orders.map(o => <tr key={o.order_id}>
      <td><span title={o.instrument_id}>{instrumentCode(o.instrument_id)}</span>{names.get(o.instrument_id) && <small className="strategy-name">{names.get(o.instrument_id)}</small>}</td>
      <td>{o.direction === "BUY" ? t("pos.buy") : t("pos.sell")}</td>
      <td>{orderReasonLabel(o.reason)}</td>
      <td className="num">{o.rank ?? "—"}</td>
      <td className="num">{o.estimated_quantity === null ? "—" : t("pos.sharesN", { n: yen(o.estimated_quantity) })}</td>
      <td className="num">{o.estimated_price === null ? "—" : yen(o.estimated_price)}</td>
    </tr>)}</tbody>
  </table></ScrollBox>;
}

export function HoldingsTable({ holdings, names }: { holdings: OpenHolding[]; names: Map<string, string> }) {
  const t = useT();
  if (holdings.length === 0) return <p>{t("pos.holdings.none")}</p>;
  return <ScrollBox><table className="strategy-table">
    <thead><tr><th>{t("pos.col.instrument")}</th><th className="num">{t("pos.col.shares")}</th><th className="num">{t("pos.col.close")}</th><th className="num">{t("pos.col.value")}</th><th className="num">{t("pos.col.avgPrice")}</th><th className="num">{t("pos.col.pnlRate")}</th><th className="num">{t("pos.col.days")}</th><th>{t("pos.col.half")}</th></tr></thead>
    <tbody>{holdings.map(h => <tr key={h.instrument_id}>
      <td><span title={h.instrument_id}>{instrumentCode(h.instrument_id)}</span>{names.get(h.instrument_id) && <small className="strategy-name">{names.get(h.instrument_id)}</small>}</td>
      <td className="num">{yen(h.quantity)}</td>
      <td className="num">{yen(h.price)}</td>
      <td className="num">{yen(h.market_value)}</td>
      <td className="num">{yen(h.entry_price)}</td>
      <td className="num">{percent(h.price / h.entry_price - 1)}</td>
      <td className="num">{h.bars_held}</td>
      <td>{h.stage > 0 ? t("pos.done") : "—"}</td>
    </tr>)}</tbody>
  </table></ScrollBox>;
}

