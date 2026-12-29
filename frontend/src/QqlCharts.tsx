import { useEffect, useState } from "react";
import { ApiError, qqlApi, type ChartDefinition, type ChartEntry, type ChartUnit } from "./api";
import { extent } from "./chartWindow";
import { useMeasuredWidth } from "./StrategyChart";
import { percent } from "./strategyLabels";
import { ChartBox } from "./ChartBox";

/** The colours of the windows' parts with a split, and of a run or benchmark without one. */
export const PART_CLASS = { learn: "qql-learn", test: "qql-test", none: "qql-none" } as const;
export const PART_LABEL = { learn: "学びの部", test: "評価の部", none: "どちらにも入らない窓" } as const;
export type Part = keyof typeof PART_CLASS;
export const partOf = (p: string | null | undefined): Part => p === "learn" ? "learn" : p === "test" ? "test" : "none";

/** A value in the chart's unit: a percent, a count or 3 significant digits ("—" when unknown). */
export function formatValue(v: number | null | undefined, unit: ChartUnit): string {
  if (v === null || v === undefined) return "—";
  if (unit === "percent") return percent(v);
  if (unit === "count") return String(Math.round(v));
  return v === 0 ? "0" : String(Number(v.toPrecision(3)));
}

/** A few round ticks over [lo, hi]. */
export function ticks(lo: number, hi: number, count = 5): number[] {
  const step = (() => {
    const raw = (hi - lo) / count;
    const p = 10 ** Math.floor(Math.log10(raw || 1));
    return [1, 2, 2.5, 5, 10].map(m => m * p).find(s => s >= raw) ?? raw;
  })();
  const out: number[] = [];
  for (let t = Math.ceil(lo / step) * step; t <= hi + 1e-12; t += step) out.push(Math.abs(t) < 1e-12 ? 0 : t);
  return out;
}

/** [lo, hi] over the values and `include`, padded by `share` of the span. */
function padded(values: Iterable<number | null | undefined>, include: number, share: number): [number, number] {
  const [lo, hi] = extent(values, include);
  const pad = (hi - lo) * share || 0.01;
  return [lo - pad, hi + pad];
}

const LEFT_WIDE = 190;
const LEFT_NARROW = 110;
const RIGHT = 16;

/** A row's label cut to fit the left of a chart (`…` at the end; the whole label stays in its tooltip). */
function fit(label: string, left: number): string {
  const chars = Math.floor((left - 10) / 11);
  return label.length <= chars ? label : `${label.slice(0, chars - 1)}…`;
}

/** Whether a chart of the list is whole (all but a run's, which are read at its `run_charts`). */
const whole = (entry: ChartEntry): entry is ChartEntry & ChartDefinition => "unit" in entry;

/** Per list, the runs' charts read so far: the charts of one run are read once, whichever of them is shown. */
const readRuns = new WeakMap<ChartEntry[], Map<string, Promise<ChartDefinition[]>>>();

function runCharts(entries: ChartEntry[], url: string): Promise<ChartDefinition[]> {
  let read = readRuns.get(entries);
  if (!read) readRuns.set(entries, read = new Map());
  let charts = read.get(url);
  if (!charts) {
    charts = qqlApi.runCharts(url).then(v => v.charts);
    charts.catch(() => read.delete(url));
    read.set(url, charts);
  }
  return charts;
}

/** The chart `id` of the list: its definition, read with its run's when it is a run's. */
export function useChart(entries: ChartEntry[] | undefined, id: string): { chart?: ChartDefinition; error?: string; missing: boolean } {
  const entry = entries?.find(e => e.id === id);
  const read = entry && !whole(entry) ? entry.run_charts ?? "" : undefined;
  const [state, setState] = useState<{ key?: string; chart?: ChartDefinition; error?: string }>({});
  useEffect(() => {
    if (read === undefined || !entries) return;
    let live = true;
    runCharts(entries, read).then(
      charts => {
        if (!live) return;
        const chart = charts.find(c => c.id === id);
        setState(chart ? { key: read + id, chart } : { key: read + id, error: "その図はありません" });
      },
      e => { if (live) setState({ key: read + id, error: e instanceof ApiError ? e.message : String(e) }); });
    return () => { live = false; };
  }, [entries, read, id]);
  const missing = entries !== undefined && !entry;
  if (entry && whole(entry)) return { chart: entry, missing };
  const current = read !== undefined && state.key === read + id ? state : {};
  return { chart: current.chart, error: current.error, missing };
}

/** A chart of the list by its id, drawn when its definition has come. */
export function Chart({ entries, id, absent }: { entries?: ChartEntry[]; id: string; absent?: string }) {
  const { chart, error, missing } = useChart(entries, id);
  if (missing) return absent ? <p className="muted">{absent}</p> : null;
  if (error) return <p role="alert">{error}</p>;
  if (!chart) return <p className="muted">読み込み中…</p>;
  return <ChartView chart={chart} />;
}

export function ChartView({ chart }: { chart: ChartDefinition }) {
  switch (chart.kind) {
    case "bars": return <BarsChart chart={chart} />;
    case "dist": return <DistChart chart={chart} />;
    case "band": return <BandChart chart={chart} />;
    case "scatter": return <ScatterChart chart={chart} />;
  }
}

const SERIES_CLASS = ["qql-series-0", "qql-series-1", "qql-series-2", "qql-series-3"];

/** Per category (a row), one bar per series from 0. */
export function BarsChart({ chart }: { chart: Extract<ChartDefinition, { kind: "bars" }> }) {
  const [figure, measured] = useMeasuredWidth();
  const width = Math.max(320, measured ?? 800);
  const narrow = width < 560;
  const left = narrow ? LEFT_NARROW : LEFT_WIDE;
  const bar = 10;
  const row = Math.max(20, chart.series.length * (bar + 2) + 8);
  const TOP = 24;
  const height = TOP + chart.categories.length * row + 22;
  const [lo, hi] = padded(chart.series.flatMap(s => s.values), 0, 0.06);
  const x = (v: number) => left + ((v - lo) / (hi - lo)) * (width - left - RIGHT);
  return <figure className="qql-chart" ref={figure}>
    {chart.series.length > 1 && <div className="feature-chart-legend">{chart.series.map((s, k) =>
      <span key={s.name}><i className={`qql-key ${SERIES_CLASS[k % 4]}`} /> {s.name}</span>)}</div>}
    <ChartBox>
    <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={chart.title}>
      {!narrow && <text x={left} y={12} className="feature-chart-title">{chart.title}</text>}
      {ticks(lo, hi).map(t => <g key={t}>
        <line x1={x(t)} x2={x(t)} y1={TOP - 4} y2={height - 20} className={t === 0 ? "qql-zero" : "feature-chart-grid"} />
        <text x={x(t)} y={height - 6} textAnchor="middle" className="feature-chart-tick">{formatValue(t, chart.unit)}</text>
      </g>)}
      {chart.categories.map((c, i) => {
        const top = TOP + i * row + 4;
        return <g key={i}>
          <text x={left - 8} y={TOP + i * row + row / 2 + 4} textAnchor="end" className="qql-row-label">{fit(c, left)}<title>{c}</title></text>
          {chart.series.map((s, k) => {
            const v = s.values[i];
            if (v === null || v === undefined) return null;
            const [a, b] = [x(Math.min(v, 0)), x(Math.max(v, 0))];
            return <rect key={k} x={a} y={top + k * (bar + 2)} width={Math.max(b - a, 1)} height={bar} className={`qql-bar ${SERIES_CLASS[k % 4]}`}>
              <title>{`${c} ${s.name} ${formatValue(v, chart.unit)}`}</title>
            </rect>;
          })}
        </g>;
      })}
    </svg>
    </ChartBox>
  </figure>;
}

/**
 * Per run (and per benchmark), the windows' returns: each window a dot (coloured by its part
 * with a split), the box from p25 to p75, the whiskers from p05 to p95 and the median.
 */
export function DistChart({ chart }: { chart: Extract<ChartDefinition, { kind: "dist" }> }) {
  const [figure, measured] = useMeasuredWidth();
  const width = Math.max(320, measured ?? 800);
  const narrow = width < 560;
  const left = narrow ? LEFT_NARROW : LEFT_WIDE;
  const [lo, hi] = padded(chart.rows.flatMap(r => r.values), 0, 0.04);
  const ROW = 26;
  const TOP = 24;
  const height = TOP + chart.rows.length * ROW + 22;
  const x = (v: number) => left + ((v - lo) / (hi - lo)) * (width - left - RIGHT);
  const jitter = (i: number) => ((i * 7919) % 13) / 13 - 0.5;
  return <figure className="qql-chart" ref={figure}>
    <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={chart.title}>
      {!narrow && <text x={left} y={12} className="feature-chart-title">{chart.title}</text>}
      {ticks(lo, hi).map(t => <g key={t}>
        <line x1={x(t)} x2={x(t)} y1={TOP - 4} y2={height - 20} className={t === 0 ? "qql-zero" : "feature-chart-grid"} />
        <text x={x(t)} y={height - 6} textAnchor="middle" className="feature-chart-tick">{formatValue(t, chart.unit)}</text>
      </g>)}
      {chart.rows.map((row, i) => {
        const cy = TOP + i * ROW + ROW / 2;
        return <g key={row.label} className={row.bench ? "qql-bench" : undefined}>
          <text x={left - 8} y={cy + 4} textAnchor="end" className="qql-row-label">{fit(row.label, left)}<title>{row.label}</title></text>
          {row.p05 != null && row.p95 != null && <line x1={x(row.p05)} x2={x(row.p95)} y1={cy} y2={cy} className="qql-whisker" />}
          {row.p25 != null && row.p75 != null && <rect x={x(row.p25)} y={cy - 7} width={Math.max(x(row.p75) - x(row.p25), 1)} height={14} className="qql-box" />}
          {row.values.map((v, k) => v === null ? null : <circle key={k} cx={x(v)} cy={cy + jitter(k) * 10} r={2.2} className={`qql-dot ${PART_CLASS[partOf(chart.windows[k]?.part)]}`}>
            <title>{`${chart.windows[k]?.at ?? ""} ${formatValue(v, chart.unit)}`}</title>
          </circle>)}
          {row.median != null && <line x1={x(row.median)} x2={x(row.median)} y1={cy - 9} y2={cy + 9} className="qql-median"><title>{`中央値 ${formatValue(row.median, chart.unit)}`}</title></line>}
        </g>;
      })}
    </svg>
    <figcaption className="muted">点が窓1本、箱が25〜75%点、線が5〜95%点、縦の太線が中央値。窓が重なるときは、点どうしは独立ではありません。</figcaption>
  </figure>;
}

/**
 * One run's windows as a bundle of curves from the same start (0 = the initial cash), with the
 * median and the 5–95% band per session over every window.
 */
export function BandChart({ chart }: { chart: Extract<ChartDefinition, { kind: "band" }> }) {
  const [figure, measured] = useMeasuredWidth();
  const [hover, setHover] = useState<number>();
  const width = Math.max(320, measured ?? 800);
  const narrow = width < 560;
  const height = narrow ? 260 : 300;
  const left = narrow ? 48 : 60;
  const TOP = 24;
  const BOTTOM = 24;
  const { at, band, curves } = chart;
  const last = Math.max(chart.sessions - 1, 1);
  const [lo, hi] = padded(function* () {
    yield* band.p05; yield* band.p95;
    for (const c of curves) yield* c.values;
  }(), 0, 0.05);
  const x = (t: number) => left + (t / last) * (width - left - RIGHT);
  const y = (v: number) => TOP + (1 - (v - lo) / (hi - lo)) * (height - TOP - BOTTOM);
  const line = (vs: (number | null)[]) => {
    let d = "";
    let open = false;
    vs.forEach((v, i) => {
      if (v === null || v === undefined) { open = false; return; }
      d += `${open ? "L" : "M"}${x(at[i]).toFixed(1)},${y(v).toFixed(1)}`;
      open = true;
    });
    return d;
  };
  // The band in runs of known days: a day without both percentiles breaks it, as it breaks the median's line.
  const areas = (() => {
    const runs: [number, number, number][][] = [[]];
    at.forEach((t, i) => {
      const [a, b] = [band.p05[i], band.p95[i]];
      if (a !== null && b !== null) runs[runs.length - 1].push([t, a, b]);
      else if (runs[runs.length - 1].length > 0) runs.push([]);
    });
    return runs.filter(r => r.length > 0).map(known =>
      `M${known.map(([t, , b]) => `${x(t).toFixed(1)},${y(b).toFixed(1)}`).join("L")}L${[...known].reverse().map(([t, a]) => `${x(t).toFixed(1)},${y(a).toFixed(1)}`).join("L")}Z`);
  })();
  // The drawn session nearest the pointer (an index into `at`).
  const nearest = (event: React.MouseEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const px = ((event.clientX - box.left) / (box.width || width)) * width;
    const t = ((px - left) / (width - left - RIGHT)) * last;
    let best = 0;
    for (let i = 1; i < at.length; i++) if (Math.abs(at[i] - t) < Math.abs(at[best] - t)) best = i;
    return best;
  };
  const f = (v: number | null) => formatValue(v, chart.unit);
  const parts = (["learn", "test"] as const).filter(p => curves.some(c => c.part === p));
  return <figure className="qql-chart" ref={figure}>
    <div className="feature-chart-legend" aria-live="polite">
      <span><i className="strategy-swatch qql-swatch-median" /> 中央値</span>
      <span><i className="strategy-swatch qql-swatch-band" /> 5〜95%点</span>
      {parts.map(p => <span key={p}><i className={`strategy-swatch ${PART_CLASS[p]}`} /> {PART_LABEL[p]}</span>)}
      {hover !== undefined && <span><strong>{at[hover] + 1}日目</strong> 中央値 {f(band.median[hover])}・5%点 {f(band.p05[hover])}・95%点 {f(band.p95[hover])}</span>}
    </div>
    <ChartBox>
    <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={chart.title}
      onMouseMove={event => setHover(nearest(event))} onMouseLeave={() => setHover(undefined)}>
      <text x={left} y={12} className="feature-chart-title">{narrow ? "初期資金からの増減" : chart.title}</text>
      {ticks(lo, hi).map(t => <g key={t}>
        <line x1={left} x2={width - RIGHT} y1={y(t)} y2={y(t)} className={t === 0 ? "qql-zero" : "feature-chart-grid"} />
        <text x={left - 6} y={y(t) + 4} textAnchor="end" className="feature-chart-tick">{f(t)}</text>
      </g>)}
      {areas.map((d, k) => <path key={k} d={d} className="qql-band" />)}
      {curves.map((c, k) => <path key={k} d={line(c.values)} className={`qql-curve ${PART_CLASS[partOf(c.part)]}`}>
        <title>{`${c.at ?? ""} ${f(c.total_return)}`}</title>
      </path>)}
      <path d={line(band.median)} className="qql-curve-median" />
      {hover !== undefined && <line x1={x(at[hover])} x2={x(at[hover])} y1={TOP} y2={height - BOTTOM} className="feature-chart-cursor" />}
      <text x={left} y={height - 6} className="feature-chart-tick">1日目</text>
      <text x={width - RIGHT} y={height - 6} textAnchor="end" className="feature-chart-tick">{chart.sessions}日目</text>
    </svg>
    </ChartBox>
    <figcaption className="muted">{curves.length < chart.windows
      ? `曲線は窓${chart.windows}本から等間隔に${curves.length}本を描き、帯と中央値は全部の窓から計算しています。`
      : `窓${curves.length}本。帯と中央値は日ごとに全部の窓から計算しています。`}</figcaption>
  </figure>;
}

/** Points of two values per window (e.g. a reason's trades against the window's return). */
export function ScatterChart({ chart }: { chart: Extract<ChartDefinition, { kind: "scatter" }> }) {
  const [figure, measured] = useMeasuredWidth();
  const width = Math.max(300, Math.min(measured ?? 640, 640));
  const height = 240;
  const [left, TOP, BOTTOM] = [56, 16, 30];
  const [xLo, xHi] = extent(chart.points.map(p => p.x), 0);
  const xMax = Math.max(xHi, xLo + 1);
  const [lo, hi] = padded(chart.points.map(p => p.y), 0, 0.06);
  const x = (v: number) => left + ((v - xLo) / (xMax - xLo)) * (width - left - RIGHT);
  const y = (v: number) => TOP + (1 - (v - lo) / (hi - lo)) * (height - TOP - BOTTOM);
  return <figure className="qql-chart qql-scatter" ref={figure}>
    <svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={chart.title}>
      <text x={left} y={11} className="feature-chart-title">{chart.title}</text>
      {ticks(lo, hi, 4).map(t => <g key={t}>
        <line x1={left} x2={width - RIGHT} y1={y(t)} y2={y(t)} className={t === 0 ? "qql-zero" : "feature-chart-grid"} />
        <text x={left - 6} y={y(t) + 4} textAnchor="end" className="feature-chart-tick">{formatValue(t, chart.unit)}</text>
      </g>)}
      {ticks(xLo, xMax, 4).filter(t => chart.x_unit !== "count" || Number.isInteger(t)).map(t =>
        <text key={t} x={x(t)} y={height - 8} textAnchor="middle" className="feature-chart-tick">{formatValue(t, chart.x_unit)}</text>)}
      {chart.points.map((p, i) => <circle key={i} cx={x(p.x)} cy={y(p.y)} r={3} className={`qql-dot ${PART_CLASS[partOf(p.part)]}`}>
        <title>{`${p.at} ${formatValue(p.x, chart.x_unit)}・${formatValue(p.y, chart.unit)}`}</title>
      </circle>)}
    </svg>
    <figcaption className="muted">横は{chart.x}、縦は{chart.y}。点が窓1本。</figcaption>
  </figure>;
}
