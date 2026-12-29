import type { StrategyResult } from "./api";
import { useT } from "./i18n";
import { dayOf, percent, yenText } from "./strategyLabels";
import "./strategyRisk.css";

/**
 * The drawdown periods and the calendar-year table of a result, as the Preview computed
 * them (quantity-engine.md §5). The screen only formats them; it computes nothing.
 */
export function RiskPeriods({ result }: { result: StrategyResult["result"] }) {
  const t = useT();
  const { drawdowns, years } = result;
  return <div className="strategy-risk">
    <section aria-label={t("risk.aria")}>
      <h4>{t("risk.title")}</h4>
      {drawdowns.length === 0
        ? <p className="muted">{t("risk.none")}</p>
        : <table className="strategy-risk-table strategy-risk-drawdowns">
          <thead><tr><th>{t("risk.col.drop")}</th><th>{t("risk.col.peak")}</th><th>{t("risk.col.trough")}</th><th>{t("risk.col.recovery")}</th><th>{t("risk.col.days")}</th></tr></thead>
          <tbody>{drawdowns.map(d => <tr key={d.peak}>
            <td data-label={t("risk.col.drop")}>{percent(d.depth)}</td>
            <td data-label={t("risk.col.peak")}>{dayOf(d.peak)}</td>
            <td data-label={t("risk.col.trough")}>{dayOf(d.trough)}</td>
            <td data-label={t("risk.col.recovery")}>{d.recovery ? dayOf(d.recovery) : <strong>{t("risk.notRecovered")}</strong>}</td>
            <td data-label={t("risk.col.days")}>{d.recovery ? t("risk.days", { n: d.days }) : t("risk.daysOngoing", { n: d.days })}</td>
          </tr>)}</tbody>
        </table>}
      <details className="strategy-field-note"><summary>{t("risk.countTitle")}</summary><p className="muted">{t("risk.count")}</p></details>
    </section>
    <section aria-label={t("risk.years")}>
      <h4>{t("risk.years")}</h4>
      <table className="strategy-risk-table strategy-risk-years">
        <thead><tr><th>{t("risk.col.year")}</th><th>{t("risk.col.change")}</th><th>{t("risk.col.drawdown")}</th><th>{t("risk.col.fills")}</th></tr></thead>
        <tbody>{years.map(y => <tr key={y.year}>
          <td>{y.year}<small>{t("risk.span", { a: dayOf(y.first).slice(5), b: dayOf(y.last).slice(5) })}</small></td>
          <td title={`${yenText(y.start_equity)} → ${yenText(y.end_equity)}`}>{percent(y.total_return)}</td>
          <td>{percent(y.maximum_drawdown)}</td>
          <td>{t("risk.fills", { n: y.fills })}</td>
        </tr>)}</tbody>
      </table>
      <details className="strategy-field-note"><summary>{t("risk.yearsCountTitle")}</summary><p className="muted">{t("risk.yearsCount")}</p></details>
    </section>
  </div>;
}
