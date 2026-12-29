import { memo, useEffect, useMemo, useRef, useState } from "react";
import { ApiError, fxViewApi, qqlApi, type FxBarColumns } from "./api";
import { equityOfTrades, levels, trialOfRun, type VaryRun, type VaryRuns } from "./fxVaryLogic";
import { metricName, runNumberText } from "./FxVaryTerrain";
import { dayText } from "./FxVaryFindings";
import { fxDataNote, type FxData } from "./fxData";
import { t, useLang } from "./i18n";

const WIN = "#1f6fb5", LOSS = "#d9731a";
const KEY_NUMBERS = ["trades", "sum_pips", "profit_factor", "win_rate", "mean_pips", "max_drawdown_pips", "week_t"];
const DAY = 86_400_000;

type Trial = { columns: string[]; rows: unknown[][]; run_page?: string; total_rows: number; fx_data?: FxData };

/**
 * The run picked (by a point on the terrain or by the sliders): a slider per name that stops only at the values tried, the run's
 * numbers, and its fx_trial run here (debounced, kept per run): the pair's price with where it entered and left, and its pips added
 * up. Nothing is saved; the page of that trial opens from the link.
 */
/** Among the runs with `values[k]` on name `k`, the one whose other values are fewest steps away (the first run on a tie). */
function nearestAt(data: VaryRuns, steps: number[][], k: number, values: number[]): VaryRun | undefined {
  let best: VaryRun | undefined, gap = Infinity;
  for (const r of data.runs) {
    if (r.values[k] !== values[k]) continue;
    const d = r.values.reduce((t, v, n) => t + Math.abs(steps[n].indexOf(v) - steps[n].indexOf(values[n])), 0);
    if (d < gap) { best = r; gap = d; }
  }
  return best;
}

export const VaryPicked = memo(function VaryPicked({ data, query, pair, picked, setPicked, title, held }: {
  data: VaryRuns; query?: Record<string, unknown>; pair?: string; picked?: number; setPicked: (seq: number) => void;
  /** Where the period kept back starts (the answer's `hold.from`): the numbers of the runs are of the days before it, the chart's are of all the days. */
  held?: string;
  /** What the run picked is, said above it (a place of the search). */
  title?: string;
}) {
  useLang();
  const steps = useMemo(() => data.names.map((_, k) => levels(data.runs, k)), [data]);
  const byKey = useMemo(() => new Map(data.runs.map(r => [r.values.join("|"), r])), [data]);
  const run = data.runs.find(r => r.seq === picked) ?? data.runs[0];
  const move = (k: number, i: number) => {
    const values = run.values.map((v, n) => n === k ? steps[k][i] : v);
    // With refine not every combination was tried: then the run at that value whose other values are nearest (in steps).
    const next = byKey.get(values.join("|")) ?? nearestAt(data, steps, k, values);
    if (next) setPicked(next.seq);
  };
  const [trial, setTrial] = useState<{ key: string; value?: Trial; error?: string }>();
  const cache = useRef(new Map<string, Trial>());
  const key = run.values.join("|");
  useEffect(() => {
    if (!query) return;
    const kept = cache.current.get(key);
    if (kept) { setTrial({ key, value: kept }); return; }
    setTrial({ key });
    let live = true;
    const wait = setTimeout(() => {
      qqlApi.runQuery(trialOfRun(query, data.names, run.values)).then(r => {
        const rows = Array.isArray(r.rows) ? r.rows as unknown[][] : [];
        const value: Trial = { columns: Array.isArray(r.columns) ? r.columns as string[] : [], rows, run_page: r.run_page,
          total_rows: typeof r.total_rows === "number" ? r.total_rows : rows.length, ...(r.fx_data ? { fx_data: r.fx_data as FxData } : {}) };
        cache.current.set(key, value);
        if (live) setTrial({ key, value });
      }, e => { if (live) setTrial({ key, error: e instanceof ApiError ? e.message : String(e) }); });
    }, 250);
    return () => { live = false; clearTimeout(wait); };
  }, [key, query]);
  const shown = KEY_NUMBERS.filter(m => data.metrics.includes(m));
  return <section className="fx-vary-run" aria-label={t("vpick.aria")}>
    {title && <h4>{title}</h4>}
    <div className="fx-vary-sliders">{data.names.map((n, k) => {
      const i = steps[k].indexOf(run.values[k]);
      return <label key={n} className="fx-vary-slider">
        <span><span className="muted">{n}</span> <strong>{shortValue(run.values[k])}</strong></span>
        <input type="range" min={0} max={steps[k].length - 1} step={1} value={i} aria-label={t("vpick.valueOf", { name: n })} aria-valuetext={shortValue(run.values[k])}
          onChange={e => move(k, Number(e.target.value))} />
        <span className="fx-vary-slider-ends muted"><span>{shortValue(steps[k][0])}</span><span>{t("vpick.valuesN", { n: steps[k].length })}</span><span>{shortValue(steps[k][steps[k].length - 1])}</span></span>
      </label>;
    })}</div>
    {held && query?.from !== undefined && <p className="muted fx-vary-run-period">{t("vpick.period", { from: dayText(String(query.from)), to: dayText(held) })}</p>}
    <dl className="fx-vary-run-numbers">{shown.map(m => <div key={m}><dt>{metricName(m)}</dt><dd>{runNumberText(m, run)}</dd></div>)}</dl>
    {query && pair && <RunChart pair={pair} query={query} held={held} trial={trial?.key === key ? trial : undefined} />}
    <p className="muted fx-vary-run-note">{t("vpick.order", { n: run.seq + 1 })}{trial?.value?.run_page && <a href={trial.value.run_page}>{t("vpick.open")}</a>}</p>
  </section>;
});

/** The pair's price over the trial's period (its own bars, mid close) with the trades on it, and the pips added up below. */
function RunChart({ pair, query, trial, held }: { pair: string; query: Record<string, unknown>; trial?: { value?: Trial; error?: string }; held?: string }) {
  useLang();
  const from = jstDay(query.from), to = jstDay(query.to);
  const frame = to - from > 200 * DAY ? "h4" : to - from > 40 * DAY ? "h1" : "m15";
  const [bars, setBars] = useState<FxBarColumns>();
  useEffect(() => {
    if (!Number.isFinite(from) || !Number.isFinite(to)) return;
    const ask = new AbortController();
    fxViewApi.bars(pair, frame, from, to, ask.signal).then(setBars, () => {});
    return () => ask.abort();
  }, [pair, frame, from, to]);
  const W = 520, H = 170, E = 70, L = 4, R = 46;
  const x = (t: number) => L + (t - from) / (to - from) * (W - L - R);
  const mid = bars ? bars.t.map((_, i) => (bars.bid[3][i] + bars.ask[3][i]) / 2) : [];
  const lo = mid.length ? Math.min(...mid) : 0, hi = mid.length ? Math.max(...mid) : 1;
  const y = (p: number) => 8 + (hi - p) / (hi - lo || 1) * (H - 16);
  const line = bars ? bars.t.map((t, i) => `${x(t).toFixed(1)},${y(mid[i]).toFixed(1)}`).join(" ") : "";
  const trades = trial?.value ? tradesOf(trial.value) : [];
  const equity = trial?.value ? equityOfTrades(trial.value.columns, trial.value.rows) : [];
  const eLo = Math.min(0, ...equity.map(e => e.total)), eHi = Math.max(0, ...equity.map(e => e.total));
  const ey = (v: number) => H + 10 + (eHi - v) / (eHi - eLo || 1) * (E - 14);
  const eLine = [`${x(from)},${ey(0)}`, ...equity.map(e => `${x(e.t).toFixed(1)},${ey(e.total).toFixed(1)}`)].join(" ");
  const last = equity[equity.length - 1]?.total ?? 0;
  // The period kept back (`held`): the chart and its count are of all the days, the numbers beside it of the days before it. Said in the caption, with a line at its start.
  const heldAt = held ? jstDay(held) : NaN;
  const kept = Number.isFinite(heldAt) && heldAt > from && heldAt < to;
  const before = trades.filter(t => t.entry < heldAt).length;
  const split = trial?.value && trades.length === trial.value.total_rows ? t("vpick.split", { before, after: trades.length - before }) : "";
  return <figure className="fx-vary-run-chart">
    <svg viewBox={`0 0 ${W} ${H + E + 6}`} role="img" aria-label={t("vpick.chart.aria", { pair: pair.replace("_", "/"), n: trades.length })}>
      <rect className="fx-vary-run-bg" x={0} y={0} width={W} height={H + E + 6} rx={8} />
      {line && <polyline className="fx-vary-run-price" points={line} />}
      {mid.length > 0 && <><text className="fx-vary-run-axis" x={W - R + 4} y={y(hi) + 4}>{hi.toFixed(2)}</text><text className="fx-vary-run-axis" x={W - R + 4} y={y(lo)}>{lo.toFixed(2)}</text></>}
      {bars && trades.map((t, i) => {
        const at = x(t.entry), py = priceAt(bars, mid, t.entry), c = t.pips > 0 ? WIN : t.pips < 0 ? LOSS : "#8a93a3";
        if (py === undefined) return null;
        const yy = y(py), s = 4;
        return <path key={i} d={t.side === "short" ? `M${at - s},${yy - s - 2}L${at + s},${yy - s - 2}L${at},${yy + s - 2}Z` : `M${at - s},${yy + s + 2}L${at + s},${yy + s + 2}L${at},${yy - s + 2}Z`} fill={c} opacity={.85} />;
      })}
      <line className="fx-vary-run-zero" x1={L} x2={W - R} y1={ey(0)} y2={ey(0)} />
      {kept && <><line className="fx-vary-run-held" x1={x(heldAt)} x2={x(heldAt)} y1={0} y2={H + E + 6} /><text className="fx-vary-run-axis" x={x(heldAt) + 4} y={H + E}>{t("vpick.heldAxis")}</text></>}
      {equity.length > 0 && <polyline className="fx-vary-run-equity" points={eLine} style={{ stroke: last >= 0 ? WIN : LOSS }} />}
      <text className="fx-vary-run-axis" x={W - R + 4} y={ey(last) + 4}>{last > 0 ? "+" : ""}{last.toFixed(0)}</text>
      <text className="fx-vary-run-axis" x={L + 4} y={H + 20}>{t("vpick.totalPips")}</text>
    </svg>
    <figcaption className="muted">{trial?.error ? <span role="alert">{trial.error}</span> : !trial?.value ? t("vpick.running") : `${t("vpick.legend")}${kept ? t("vpick.whole", { from: dayText(String(query.from)), to: dayText(String(query.to)), n: trial.value.total_rows, split, last: `${last > 0 ? "+" : ""}${last.toFixed(0)}` }) : t("vpick.tradesN", { n: trial.value.total_rows })}${fxDataNote(trial.value.fx_data) ? ` ${fxDataNote(trial.value.fx_data)}` : ""}`}</figcaption>
  </figure>;
}

function tradesOf(t: Trial) {
  const e = t.columns.indexOf("entry_time"), s = t.columns.indexOf("side"), p = t.columns.indexOf("pips");
  return t.rows.map(r => ({ entry: Date.parse(String(r[e])), side: String(r[s]), pips: Number(r[p]) })).filter(x => Number.isFinite(x.entry));
}

function priceAt(bars: FxBarColumns, mid: number[], t: number): number | undefined {
  let lo = 0, hi = bars.t.length - 1;
  if (hi < 0) return undefined;
  while (lo < hi) { const m = (lo + hi + 1) >> 1; if (bars.t[m] <= t) lo = m; else hi = m - 1; }
  return mid[lo];
}

/**
 * A value of a name as read: whole numbers as they are, others to 4 significant figures (a scattered point is any real number in
 * its range, 2.9194618292013486; the run's own page keeps every digit).
 */
export function shortValue(v: number): string {
  return Number.isInteger(v) || !Number.isFinite(v) ? String(v) : String(Number(v.toPrecision(4)));
}

/** A day of the query (`2026-06-01`, or as the Service writes it back, `2026-06-01T00:00+09:00`) as UTC ms. */
export function jstDay(v: unknown): number {
  const text = String(v);
  return Date.parse(/T/.test(text) ? text : `${text}T00:00:00+09:00`);
}
