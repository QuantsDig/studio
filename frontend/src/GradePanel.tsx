import type { GradeDistribution, GradeTrade, InstrumentGrade } from "./api";
import { plural, t, t as say, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { tn } from "./i18n/nodes";

/** A return as a signed percentage (to 0.1 point), "—" when it is not known. */
export const signed = (v: number | null | undefined): string =>
  v === null || v === undefined ? "—" : `${v > 0 ? "+" : ""}${(v * 100).toFixed(1)}%`;
const share = (v: number | null | undefined) => v === null || v === undefined ? "—" : `${(v * 100).toFixed(0)}%`;
const count = (d: GradeDistribution) => num(d.count);

/** The cells every row of the grade shows for a distribution: how many, the middle, the mean, the share above 0. */
function Cells({ d }: { d: GradeDistribution }) {
  return <>
    <td>{count(d)}</td><td>{signed(d.median)}</td><td>{signed(d.mean)}</td><td>{share(d.positive)}</td>
    <td>{signed(d.p05)}</td><td>{signed(d.p95)}</td>
  </>;
}

const head = () => <><th>{t("grade.col.count")}</th><th>{t("trace.ov.colMedian")}</th><th>{t("trace.ov.mean")}</th><th>{t("grade.col.positive")}</th><th>{t("trace.ov.p05")}</th><th>{t("trace.ov.p95")}</th></>;

/** Whether any distribution of the grade was counted in bins (its quantiles are then approximate). */
export function anyBinned(node: unknown): boolean {
  if (Array.isArray(node)) return node.some(anyBinned);
  if (node === null || typeof node !== "object") return false;
  const object = node as Record<string, unknown>;
  return object.binned === true || Object.values(object).some(anyBinned);
}

/**
 * The Entry and the Exit graded apart, only shown: the Entry is every day it held (whether or not the instrument
 * was held, whatever the Exit says) bought at the next open, against the same day's qualified instruments; the Exit
 * is the trades the run made, each also sold after a number of sessions or held to the end. No row is called good
 * or bad: the figures are read by the one who looks.
 */
export function GradePanel({ grade, nameOf, onPick }: { grade: InstrumentGrade; nameOf: (id: string) => string; onPick: (id: string) => void }) {
  useLang();
  const { entry, exit } = grade;
  const binned = anyBinned(grade);
  const days = (n: number) => plural(n, { one: t("grade.days.one", { n }), other: t("grade.days.other", { n }) });
  return <section className="strategy-grade" aria-label={t("grade.aria")}>
    <h4>{t("grade.entry.title")}</h4>
    <p className="muted">
      {tn("grade.entry.lead", { lit: <strong>{num(entry.lit_days)}</strong>, qualified: num(entry.qualified_days), share: share(entry.lit_share), instruments: num(entry.lit_instruments) })}
    </p>
    <div className="strategy-grade-scroll">
      <table className="strategy-table">
        <caption className="muted">{t("grade.entry.caption")}</caption>
        <thead><tr><th>{t("grade.entry.after")}</th>{head()}<th>{t("grade.entry.sameDay")}</th><th>{t("grade.entry.meanDiff")}</th><th>{t("grade.entry.medianDiff")}</th><th>{t("grade.entry.medianDrawdown")}</th><th>{t("grade.entry.medianRunup")}</th></tr></thead>
        <tbody>
          {entry.horizons.map(h => <tr key={h.h}>
            <th scope="row">{days(h.h)}</th><Cells d={h.return} />
            <td>{signed(h.same_day_mean)}</td><td>{signed(h.excess.mean)}</td><td>{signed(h.excess.median)}</td>
            <td>{signed(h.max_drawdown.median)}</td><td>{signed(h.max_runup.median)}</td>
          </tr>)}
          <tr><th scope="row">{t("grade.entry.gap")}</th><Cells d={entry.gap} /><td colSpan={5} /></tr>
        </tbody>
      </table>
    </div>

    <h4>{t("grade.exit.title")}</h4>
    <p className="muted">
      {tn("grade.exit.lead", { total: <strong>{num(exit.trades.total)}</strong>, closed: num(exit.trades.closed), open: num(exit.trades.open), first: num(exit.trades.first_stage) })}
    </p>
    <div className="strategy-grade-scroll">
      <table className="strategy-table">
        <caption className="muted">{t("grade.exit.caption")}</caption>
        <thead><tr><th>{t("grade.exit.col")}</th>{head()}<th>{t("grade.exit.meanDiff")}</th><th>{t("grade.exit.medianDiff")}</th></tr></thead>
        <tbody>
          <tr><th scope="row">{t("grade.exit.actual")}</th><Cells d={exit.closed.return} /><td>—</td><td>—</td></tr>
          {exit.fixed_days.map(f => <tr key={f.h}>
            <th scope="row">{t("grade.exit.fixed", { h: f.h })}</th><Cells d={f.return} />
            <td>{signed(f.actual_minus.mean)}</td><td>{signed(f.actual_minus.median)}</td>
          </tr>)}
          <tr><th scope="row">{t("grade.exit.hold")}</th><Cells d={exit.hold.return} />
            <td>{signed(exit.hold.actual_minus.mean)}</td><td>{signed(exit.hold.actual_minus.median)}</td></tr>
          <tr><th scope="row">{t("grade.exit.all")}</th><Cells d={exit.all_trades.return} /><td>—</td><td>—</td></tr>
        </tbody>
      </table>
    </div>
    <div className="strategy-grade-scroll">
      <table className="strategy-table">
        <caption className="muted">{t("grade.how.caption")}</caption>
        <thead><tr><th>{t("grade.how.item")}</th><th>{t("grade.col.count")}</th><th>{t("trace.ov.colMedian")}</th><th>{t("trace.ov.mean")}</th><th>{t("trace.ov.p05")}</th><th>{t("trace.ov.p95")}</th></tr></thead>
        <tbody>
          <tr><th scope="row">{t("grade.how.saleOverHigh")}</th><td>{count(exit.closed.sale_over_high)}</td>
            <td>{share(exit.closed.sale_over_high.median)}</td><td>{share(exit.closed.sale_over_high.mean)}</td>
            <td>{share(exit.closed.sale_over_high.p05)}</td><td>{share(exit.closed.sale_over_high.p95)}</td></tr>
          {exit.closed.after.map(a => <tr key={a.h}><th scope="row">{t("grade.how.after", { h: a.h })}</th>
            <td>{count(a.move)}</td><td>{signed(a.move.median)}</td><td>{signed(a.move.mean)}</td><td>{signed(a.move.p05)}</td><td>{signed(a.move.p95)}</td></tr>)}
          <tr><th scope="row">{t("grade.how.drawdown")}</th><td>{count(exit.all_trades.max_drawdown)}</td>
            <td>{signed(exit.all_trades.max_drawdown.median)}</td><td>{signed(exit.all_trades.max_drawdown.mean)}</td>
            <td>{signed(exit.all_trades.max_drawdown.p05)}</td><td>{signed(exit.all_trades.max_drawdown.p95)}</td></tr>
          <tr><th scope="row">{t("grade.how.runup")}</th><td>{count(exit.all_trades.max_runup)}</td>
            <td>{signed(exit.all_trades.max_runup.median)}</td><td>{signed(exit.all_trades.max_runup.mean)}</td>
            <td>{signed(exit.all_trades.max_runup.p05)}</td><td>{signed(exit.all_trades.max_runup.p95)}</td></tr>
          <tr><th scope="row">{t("grade.how.days")}</th><td>{count(exit.all_trades.days)}</td>
            <td>{exit.all_trades.days.median?.toFixed(0) ?? "—"}</td><td>{exit.all_trades.days.mean?.toFixed(1) ?? "—"}</td>
            <td>{exit.all_trades.days.p05?.toFixed(0) ?? "—"}</td><td>{exit.all_trades.days.p95?.toFixed(0) ?? "—"}</td></tr>
        </tbody>
      </table>
    </div>
    <div className="strategy-grade-trades">
      <Trades title={t("grade.trades.worst")} trades={exit.worst} nameOf={nameOf} onPick={onPick} />
      <Trades title={t("grade.trades.best")} trades={exit.best} nameOf={nameOf} onPick={onPick} />
    </div>
    {binned && <p className="muted">{t("grade.binned")}</p>}
  </section>;
}

const price = (v: number | null) => v === null ? "—" : num(v, { maximumFractionDigits: 1 });

/** Trades one by one: what was bought and sold when, how far the position went against and for it, and the Entry's score that day. */
function Trades({ title, trades, nameOf, onPick }: { title: string; trades: GradeTrade[]; nameOf: (id: string) => string; onPick: (id: string) => void }) {
  useLang();
  return <div className="strategy-grade-scroll">
    <table className="strategy-table">
      <caption className="muted">{t("grade.trades.caption", { title })}</caption>
      <thead><tr><th>{t("grade.trades.instrument")}</th><th>{t("det.buy")}</th><th>{t("det.sell")}</th><th>{t("grade.trades.buyPrice")}</th><th>{t("grade.trades.sellPrice")}</th><th>{t("grade.trades.return")}</th><th>{t("grade.trades.drawdown")}</th><th>{t("grade.trades.runup")}</th><th>{t("grade.trades.days")}</th><th>{t("grade.trades.entry")}</th></tr></thead>
      <tbody>
        {trades.map(t => <tr key={`${t.instrument_id}-${t.buy_date}`}>
          <th scope="row"><button type="button" className="link" onClick={() => onPick(t.instrument_id)}>{nameOf(t.instrument_id)}</button></th>
          <td>{t.buy_date}</td><td>{t.sale_date ?? say("grade.held")}{t.first_stage ? say("grade.partial") : ""}</td>
          <td>{price(t.buy_price)}</td><td>{price(t.sale_price)}</td><td>{signed(t.return)}</td>
          <td>{signed(t.max_drawdown)}</td><td>{signed(t.max_runup)}</td><td>{t.days}</td>
          <td>{t.entry_score === null ? "—" : t.entry_score.toFixed(3)}</td>
        </tr>)}
      </tbody>
    </table>
  </div>;
}
