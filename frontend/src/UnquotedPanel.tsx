import type { UnquotedHolding, UnquotedTotals, UnquotedTotalsRow } from "./api";
import { keyOf, t, useT, type MessageKey } from "./i18n";
import { dayOf, instrumentCode, percent, unquotedCauseLabel, yen, yenText } from "./strategyLabels";

/** The three causes the engine tells apart, in the order the table lists them (strategy.md §4.3a). */
const CAUSES: { code: string; name: MessageKey }[] = [
  { code: "DELISTED", name: keyOf("unq.cause.delisted") },
  { code: "SOURCE_NULL_PRICE", name: keyOf("unq.cause.halted") },
  { code: "PRICE_MISSING", name: keyOf("unq.cause.missing") },
];

export type UnquotedRow = { cause: string; name: string; holdings: number; days: number; unresolved: number };

/** The holdings carried without a price row, grouped by the cause of their last price-less day: how many, how many days, how many still unresolved at the end. */
export function groupUnquoted(held: UnquotedHolding[]): UnquotedRow[] {
  const codes = [...CAUSES.map(c => c.code), ...[...new Set(held.map(h => h.cause ?? ""))].filter(c => !CAUSES.some(k => k.code === c))];
  return codes.map(code => {
    const mine = held.filter(h => (h.cause ?? "") === code);
    return {
      cause: code, name: t(CAUSES.find(c => c.code === code)?.name ?? keyOf("unq.cause.none")),
      holdings: mine.length, days: mine.reduce((sum, h) => sum + h.days, 0), unresolved: mine.filter(h => h.unresolved).length,
    };
  }).filter(row => CAUSES.some(c => c.code === row.cause) || row.holdings > 0);
}

/**
 * The holdings whose price rows ran out (strategy.md §3.2, 2026-11-10): the three causes in a table, the holdings still unresolved at the end
 * (neither sold nor settled) listed as before, and the ones whose price came back folded away. No verdict is given: the counts and the amounts are the facts.
 */
const money = yenText;

/** The totals by cause and in all, as the result gives them: the shares are of the final equity (a holding's own share, below, is of the equity on its last price-less day). */
function TotalsTable({ totals }: { totals: UnquotedTotals }) {
  const t = useT();
  const rows: { row: UnquotedTotalsRow; name: string }[] = [
    ...totals.by_cause.map(row => { const cause = CAUSES.find(c => c.code === row.cause); return { row, name: cause ? t(cause.name) : row.cause ?? "" }; }),
    { row: totals.all, name: t("unq.all") },
  ];
  // A result written before the cause was recorded has holdings with no cause: they are in the whole only.
  const uncaused = totals.all.instruments - totals.by_cause.reduce((sum, r) => sum + r.instruments, 0);
  return <><div className="asset-scroll"><table className="strategy-table" aria-label={t("unq.totals.aria")}>
    <thead><tr>
      <th>{t("unq.col.category")}</th><th className="num">{t("unq.col.instruments")}</th><th className="num">{t("unq.col.days")}</th><th className="num">{t("unq.col.unresolved")}</th><th className="num">{t("unq.col.shares")}</th>
      <th className="num">{t("unq.col.value")}</th><th className="num">{t("unq.col.cost")}</th><th className="num">{t("unq.col.share")}</th>
    </tr></thead>
    <tbody>{rows.map(({ row, name }) => <tr key={row.cause ?? "all"} className={row.cause === null ? "strategy-unquoted-all" : undefined}>
      <td>{name}{row.cause && <small className="muted"> {unquotedCauseLabel(row.cause)}</small>}{row.cause === "DELISTED" && row.delisting_decision_unknown > 0 && <small className="muted"> {t("unq.decisionUnknown", { n: row.delisting_decision_unknown })}</small>}</td>
      <td className="num">{row.instruments}</td><td className="num">{row.days}</td><td className="num">{row.unresolved_instruments}</td>
      <td className="num">{yen(row.unresolved_quantity)}</td><td className="num">{money(row.unresolved_market_value)}</td><td className="num">{money(row.unresolved_committed_cost)}</td>
      <td className="num">{percent(row.unresolved_share_of_final_equity)}</td>
    </tr>)}</tbody>
  </table></div>
  {uncaused > 0 && <p className="muted">{t("unq.uncaused", { n: uncaused })}</p>}
  </>;
}

/** The period's result with the unresolved holdings at their last close and at zero, side by side: the range the amount that cannot be known leaves. */
function RangeTable({ totals }: { totals: UnquotedTotals }) {
  const t = useT();
  const range = totals.unresolved_range;
  if (!range) return null;
  return <section aria-label={t("unq.range.title")}>
    <h5>{t("unq.range.title")}</h5>
    <div className="asset-scroll"><table className="strategy-table">
      <thead><tr><th>{t("unq.range.valuation")}</th><th className="num">{t("unq.range.equity")}</th><th className="num">{t("unq.range.change")}</th></tr></thead>
      <tbody>
        <tr><td>{t("unq.range.atLast")}</td><td className="num">{money(range.at_last_price.final_equity)}</td><td className="num">{percent(range.at_last_price.total_return)}</td></tr>
        <tr><td>{t("unq.range.atZero")}</td><td className="num">{money(range.at_zero.final_equity)}</td><td className="num">{percent(range.at_zero.total_return)}</td></tr>
      </tbody>
    </table></div>
    <details className="strategy-field-note"><summary>{t("unq.range.countTitle")}</summary><p className="muted">{t("unq.range.count", { reduced: money(range.reduced_by), cash: money(totals.initial_cash), tax: money(range.tax_change) })}</p></details>
  </section>;
}

export function UnquotedPanel({ held, totals, names }: { held: UnquotedHolding[]; totals?: UnquotedTotals | null; names: Map<string, string> }) {
  const t = useT();
  if (held.length === 0) return null;
  const unresolved = held.filter(h => h.unresolved);
  const back = held.filter(h => !h.unresolved).sort((a, b) => b.days - a.days);
  const nameOf = (id: string) => `${names.get(id) ?? ""}${instrumentCode(id)}`;
  return <section className="strategy-unquoted" aria-label={t("unq.title")}>
    <h4>{t("unq.title")}</h4>
    <p className="muted">{t("unq.lead")}</p>
    {totals ? <>
      <details className="strategy-field-note"><summary>{t("unq.totalsCountTitle")}</summary><p className="muted">{t("unq.totalsCount", { asof: totals.as_of, equity: money(totals.final_equity) })}</p></details>
      <TotalsTable totals={totals} />
      <RangeTable totals={totals} />
    </> : <div className="asset-scroll"><table className="strategy-table">
      <thead><tr><th>{t("unq.col.category")}</th><th className="num">{t("unq.col.instruments")}</th><th className="num">{t("unq.col.days")}</th><th className="num">{t("unq.col.unresolved")}</th></tr></thead>
      <tbody>{groupUnquoted(held).map(row => <tr key={row.cause}>
        <td>{row.name}{row.cause && <small className="muted"> {unquotedCauseLabel(row.cause)}</small>}</td>
        <td className="num">{row.holdings}</td><td className="num">{row.days}</td><td className="num">{row.unresolved}</td>
      </tr>)}</tbody>
    </table></div>}
    {unresolved.length > 0 && <div role="note">
      <p>{t("unq.unresolved")}</p>
      <ul>
        {unresolved.map(h => <li key={h.instrument_id}>
          {t("unq.row", { who: nameOf(h.instrument_id), qty: t("pos.sharesN", { n: yen(h.quantity ?? 0) }), price: money(h.last_price ?? 0), value: money(h.market_value ?? 0), share: percent(h.equity_share ?? 0), cost: money(h.committed_cost ?? 0), cause: unquotedCauseLabel(h.cause ?? "") })}
          {h.delisting_date && ` · ${t("unq.delisting", { date: h.delisting_date, decided: h.announced_on ? t("unq.decidedOn", { d: h.announced_on }) : t("unq.decidedUnknown") })}`}
          {h.sell_pending ? ` · ${t("unq.sellPending")}` : ""}
          {h.settlement === "UNKNOWN" ? ` · ${t("unq.settlementUnknown")}` : ""}
        </li>)}
      </ul>
    </div>}
    {back.length > 0 && <details className="strategy-unquoted-back">
      <summary>{t("unq.back", { n: back.length })}</summary>
      <ul>{back.map(h => <li key={h.instrument_id}>{t("unq.backRow", { who: nameOf(h.instrument_id), from: dayOf(h.first_observation), to: dayOf(h.last_observation), days: h.days })}{h.cause ? ` · ${unquotedCauseLabel(h.cause)}` : ""}</li>)}</ul>
    </details>}
  </section>;
}
