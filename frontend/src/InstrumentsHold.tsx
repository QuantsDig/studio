import { metricName, numberText } from "./FxVaryTerrain";
import { t, useLang } from "./i18n";
import { Term, TERM } from "./Term";
import { HOLD_FIGURES, monthsFigure, type Hold, type InstrumentsSearchAnswer } from "./instrumentsSearchLogic";

/** The month before `YYYY-MM`. */
export function monthBefore(month: string): string {
  const [y, m] = month.split("-").map(Number);
  return m === 1 ? `${y - 1}-12` : `${y}-${String(m - 1).padStart(2, "0")}`;
}

/**
 * The months held that the version could have been written looking at: those from `from` to the month it was saved in
 * (that month has days before the save), within the period. Null when none (it was saved before `from`).
 */
export function seenMonths(from: string, to: string | undefined, savedDay: string): { from: string; to: string } | null {
  const saved = savedDay.slice(0, 7);
  if (saved < from) return null;
  const last = to && to.slice(0, 7) < saved ? to.slice(0, 7) : saved;
  return { from, to: last };
}

/** The figure the stage-0 points are drawn by: the search's own when the months have it, else the mean return's difference. */
export const holdFigure = (by: string) =>
  (HOLD_FIGURES as readonly string[]).includes(by) ? by : by.startsWith("return_per_day") ? "return_per_day_difference" : "mean_return_difference";

/**
 * 探す月と確かめる月: the sample's own points read in the months searched beside
 * the months held (the places of `narrow` are beside them in まず読む), the counts above zero and the rank correlation of the two, and the points drawn
 * one against the other. Numbers only. `saved` is when the Strategy's version was saved (JST day), when it is known.
 */
export function InstrumentsHold({ result, hold, by, saved }: {
  result: InstrumentsSearchAnswer; hold: Hold; by: string;
  saved?: { day: string; label: string } | null;
}) {
  useLang();
  const first = result.period?.from?.slice(0, 7);
  const last = result.period?.to?.slice(0, 7);
  const before = monthBefore(hold.from);
  const seen = saved ? seenMonths(hold.from, result.period?.to, saved.day) : null;
  const figure = holdFigure(by);
  const spread = (result.sample?.points ?? []).filter(p => (p.stage ?? 0) === 0)
    .map(p => ({ name: p.name, x: monthsFigure(p.search, figure), y: monthsFigure(p.hold, figure) }))
    .filter((p): p is { name: string; x: number; y: number } => p.x !== null && p.y !== null);
  const tallies = HOLD_FIGURES.map(f => [f, hold.sample?.[f]] as const).filter(([, t]) => t);
  return <section className="instruments-hold" aria-label={t("ihold.title")}>
    <h3>{t("ihold.title")}<Term name={TERM.holdPeriod} /></h3>
    <p>{t("ihold.lead", { first: first ?? t("ihold.begin"), before, hold: hold.from, last: last ?? t("ihold.end") })}</p>
    {seen && <p className="notice" role="note">{t("ihold.seen", { range: seen.from === seen.to ? seen.from : t("ihold.range", { from: seen.from, to: seen.to }), label: saved?.label ?? "" })}</p>}
    {tallies.length > 0 && <div className="table-scroll"><table>
      <caption>{t("ihold.caption", { n: hold.sample?.points ?? spread.length })}</caption>
      <thead><tr><th>{t("ihold.col.figure")}</th><th>{t("ihold.col.both")}</th><th>{t("ihold.col.search")}</th><th>{t("ihold.col.hold")}</th><th>{t("ihold.col.bothAbove")}</th><th>{t("ihold.col.rank")}<Term name={TERM.rankCorr} /></th></tr></thead>
      <tbody>{tallies.map(([f, t]) => <tr key={f}><th scope="row">{metricName(f)}</th><td>{t!.with_both ?? "—"}</td><td>{t!.positive_search ?? "—"}</td>
        <td>{t!.positive_hold ?? "—"}</td><td>{t!.positive_both ?? "—"}</td>
        <td>{typeof t!.rank_correlation === "number" ? t!.rank_correlation.toFixed(2) : "—"}</td></tr>)}</tbody>
    </table></div>}
    {tallies.length > 0 && <p className="muted">{t("ihold.rankNote")}</p>}
    {spread.length > 1 && <HoldScatter points={spread} figure={figure} />}
  </section>;
}

/** The stage-0 points, the months searched across and the months held up: a cloud with no lean is ranks that do not carry over. */
function HoldScatter({ points, figure }: { points: { name: string; x: number; y: number }[]; figure: string }) {
  useLang();
  const W = 360, H = 260, L = 56, R = 12, T = 12, B = 40;
  const span = (vs: number[]) => {
    let lo = Math.min(0, ...vs), hi = Math.max(0, ...vs);
    if (hi === lo) { hi += 1; lo -= 1; }
    const pad = (hi - lo) * 0.06;
    return [lo - pad, hi + pad] as const;
  };
  const [x0, x1] = span(points.map(p => p.x));
  const [y0, y1] = span(points.map(p => p.y));
  const sx = (v: number) => L + (v - x0) / (x1 - x0) * (W - L - R);
  const sy = (v: number) => H - B - (v - y0) / (y1 - y0) * (H - T - B);
  return <figure className="instruments-hold-scatter">
    <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={t("ihold.chart.aria", { name: metricName(figure) })} style={{ width: "100%", maxWidth: 480, height: "auto" }}>
      <rect x={L} y={T} width={W - L - R} height={H - T - B} fill="none" stroke="var(--border)" />
      <line x1={sx(0)} x2={sx(0)} y1={T} y2={H - B} stroke="var(--muted)" strokeDasharray="3 3" />
      <line x1={L} x2={W - R} y1={sy(0)} y2={sy(0)} stroke="var(--muted)" strokeDasharray="3 3" />
      {[x0, x1].map((v, i) => <text key={`x${i}`} x={sx(v)} y={H - B + 14} fontSize="10" fill="var(--muted)" textAnchor={i ? "end" : "start"}>{numberText(figure, v)}</text>)}
      {[y0, y1].map((v, i) => <text key={`y${i}`} x={L - 4} y={sy(v) + (i ? 10 : -2)} fontSize="10" fill="var(--muted)" textAnchor="end">{numberText(figure, v)}</text>)}
      <text x={(L + W - R) / 2} y={H - 6} fontSize="11" fill="var(--muted)" textAnchor="middle">{t("ihold.chart.x")}</text>
      <text x={14} y={(T + H - B) / 2} fontSize="11" fill="var(--muted)" textAnchor="middle" transform={`rotate(-90 14 ${(T + H - B) / 2})`}>{t("ihold.chart.y")}</text>
      {points.map(p => <circle key={p.name} cx={sx(p.x)} cy={sy(p.y)} r={3.5} fill="currentColor" fillOpacity={0.5}><title>{t("ihold.chart.point", { name: p.name, x: numberText(figure, p.x), y: numberText(figure, p.y) })}</title></circle>)}
    </svg>
    <figcaption className="muted">{t("ihold.chart.caption", { name: metricName(figure) })}</figcaption>
  </figure>;
}
