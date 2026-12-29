import { t, useLang } from "./i18n";
import { useMeasuredWidth } from "./StrategyChart";

/** One month of an FX trial: the trades that closed in it and what they made (pips when the Service counts them, else the summed return). */
export type MonthBar = { month: string; trades: number; value: number };

/** The months of an fx_trial `monthly` table as bars: pips when the column is there (a Service from 旧番号 633 on), else the sum of the returns in %. */
export function monthBars(table: { columns: string[]; rows: unknown[][] }): { unit: "pips" | "%"; bars: MonthBar[] } {
  const col = (name: string) => table.columns.indexOf(name);
  const pips = col("sum_pips"), ret = col("sum_return"), month = col("month"), trades = col("trades");
  const unit = pips >= 0 && table.rows.every(r => typeof r[pips] === "number") ? "pips" : "%";
  const bars = table.rows.flatMap(r => {
    const v = unit === "pips" ? r[pips] : typeof r[ret] === "number" ? (r[ret] as number) * 100 : null;
    return typeof v === "number" && Number.isFinite(v) ? [{ month: String(r[month]), trades: Number(r[trades] ?? 0), value: v }] : [];
  });
  return { unit, bars };
}

const HEIGHT = 190, TOP = 22, BOTTOM = 22, LEFT = 56, RIGHT = 8;
const valueText = (v: number, unit: string) => `${v > 0 ? "+" : ""}${unit === "pips" ? v.toFixed(1) : v.toFixed(3)}${unit === "pips" ? " pips" : "%"}`;

/**
 * The profit or loss of each month as a bar from 0 (user 2026-11-24): up and blue for a month that made money, down and orange
 * for one that lost (the direction says it without the colour). The table under it has the same months in numbers.
 */
export function FxMonthlyBars({ table }: { table: { columns: string[]; rows: unknown[][] } }) {
  useLang();
  const [ref, measured] = useMeasuredWidth();
  const { unit, bars } = monthBars(table);
  if (bars.length === 0) return null;
  const width = Math.max(280, measured ?? 640);
  const hi = Math.max(0, ...bars.map(b => b.value)), lo = Math.min(0, ...bars.map(b => b.value));
  const span = hi - lo || 1;
  const y = (v: number) => TOP + ((hi - v) / span) * (HEIGHT - TOP - BOTTOM);
  const slot = (width - LEFT - RIGHT) / bars.length;
  const barWidth = Math.max(1, Math.min(28, slot * 0.7));
  const x = (i: number) => LEFT + slot * (i + 0.5);
  // The month under the axis: the first and the last, and each January between them when there is room for its label.
  const labelled = new Set([0, bars.length - 1, ...(slot * 12 >= 60 ? bars.flatMap((b, i) => b.month.endsWith("-01") && slot * Math.min(i, bars.length - 1 - i) >= 60 ? [i] : []) : [])]);
  const ticks = [...new Set([hi, 0, lo])];
  const total = bars.reduce((s, b) => s + b.value, 0);
  return <div ref={ref as React.RefObject<HTMLDivElement>} className="fx-monthly">
    <svg width={width} height={HEIGHT} role="img" aria-label={t("qql.fx.monthBars.aria", { n: bars.length, total: valueText(total, unit) })}>
      {ticks.map(t => <g key={t}>
        <line x1={LEFT} x2={width - RIGHT} y1={y(t)} y2={y(t)} className={t === 0 ? "fx-monthly-zero" : "fx-monthly-grid"} />
        <text x={LEFT - 4} y={y(t) + 4} textAnchor="end" className="fx-monthly-tick">{t === 0 ? "0" : unit === "pips" ? t.toFixed(0) : t.toFixed(2)}</text>
      </g>)}
      <text x={LEFT - 4} y={10} textAnchor="end" className="fx-monthly-tick">{unit === "pips" ? "pips" : "%"}</text>
      {bars.map((b, i) => <rect key={b.month} className={b.value >= 0 ? "fx-monthly-win" : "fx-monthly-loss"}
        x={x(i) - barWidth / 2} width={barWidth} y={Math.min(y(b.value), y(0))} height={Math.max(1, Math.abs(y(b.value) - y(0)))}>
        <title>{t("qql.fx.monthBars.bar", { month: b.month, value: valueText(b.value, unit), n: b.trades })}</title>
      </rect>)}
      {[...labelled].map(i => <text key={i} x={Math.min(Math.max(x(i), LEFT + 20), width - RIGHT - 20)} y={HEIGHT - 6} textAnchor="middle" className="fx-monthly-tick">{bars[i].month}</text>)}
    </svg>
  </div>;
}
