import type { TradeTotals } from "./api";
import { t, useT } from "./i18n";
import { tn } from "./i18n/nodes";
import { yenText } from "./strategyLabels";

/** A closed trade is a lot from its first BUY to the sale of the rest (docs/spec/strategy.md §3.2 `trades`): yen after costs and tax. Facts only, no verdict. */
export const rate = (t: TradeTotals) => t.closed > 0 ? `${+((t.wins / t.closed) * 100).toFixed(1)}%` : "—";
export const money = (v: number | null | undefined) => v == null ? "—" : yenText(Math.round(v));
const days = (v: number | null | undefined) => v == null ? "—" : t("trades.days", { n: +v.toFixed(1) });
const ratio = (v: number | null | undefined) => v == null ? "—" : `${+v.toFixed(2)}`;

/** The cards of the result's summary: win rate, average profit and loss, payoff ratio, average days held. */
export function tradeCards(totals: TradeTotals): { label: string; value: string; note?: string }[] {
  if (totals.closed === 0) return [{ label: t("trades.total"), value: t("trades.noClosed"), note: totals.open > 0 ? t("trades.holding", { n: totals.open }) : undefined }];
  const flat = totals.closed - totals.wins - totals.losses;
  return [
    { label: t("trades.winRate"), value: rate(totals), note: t("trades.winRateNote", { wins: totals.wins, losses: totals.losses, flat: flat > 0 ? t("trades.flat", { n: flat }) : "", closed: totals.closed }) },
    { label: t("trades.avgPnl"), value: money(totals.average_pnl), note: t("trades.avgPnlNote", { win: money(totals.average_win), loss: money(totals.average_loss) }) },
    { label: t("trades.payoff"), value: ratio(totals.payoff_ratio), note: t("trades.payoffNote") },
    { label: t("trades.avgDays"), value: days(totals.average_days), note: totals.open > 0 ? t("trades.avgDaysNote", { n: totals.open }) : t("trades.calendarDays") },
  ];
}

/** The same in one line (the operation's screen). */
export function TradeLine({ trades: totals }: { trades: TradeTotals }) {
  const t = useT();
  if (totals.closed === 0) return <p>{t("trades.line.none")}{totals.open > 0 ? t("trades.line.noneHolding", { n: totals.open }) : ""}</p>;
  return <p>{tn("trades.line.some", { closed: totals.closed, wins: totals.wins, losses: totals.losses, rate: <strong>{rate(totals)}</strong>, pnl: money(totals.average_pnl), ratio: ratio(totals.payoff_ratio), days: days(totals.average_days) })}{totals.open > 0 ? t("trades.line.someHolding", { n: totals.open }) : ""}</p>;
}
