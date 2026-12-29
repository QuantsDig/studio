import { useMemo, useState } from "react";
import { binnedEffect, gainOf, largest, outcomeOf, type VaryRun, type VaryRuns } from "./fxVaryLogic";
import { VaryFrontier, VaryHistory, spaced } from "./FxVaryCharts";
import { VaryPicked } from "./FxVaryPicked";
import { HEIGHT_NAMES, metricName, numberText } from "./FxVaryTerrain";
import { HEIGHTS } from "./fxVaryLogic";
import { t, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { dotSep, runsText } from "./varyText";

// The runs of a `sample` (qql.md 2.11c): points scattered over each name's whole range, not a grid, so no two runs share a value and
// the terrain (a surface over a grid, other names held) cannot draw them. Here: the runs on two names (a point each, its gain's sign
// by colour and shape, its number by size), each name's effect read by cutting its values into parts, and the runs in the order run.
// Facts only: no run is called a winner, and the count of runs stays beside the largest.

const WIN = "#1f6fb5", LOSS = "#d9731a", FLAT = "#8a93a3";
const W = 640, H = 380, PAD = { l: 60, r: 16, t: 14, b: 42 };
const EW = 240, EH = 130, EP = { l: 44, r: 8, t: 10, b: 26 };

const short = (v: number) => Number.isInteger(v) ? String(v) : Math.abs(v) >= 100 ? v.toFixed(0) : Math.abs(v) >= 10 ? v.toFixed(1) : Math.abs(v) >= 1 ? v.toFixed(2) : Number(v.toPrecision(2)).toString();
/** A scale from [lo, hi] to [a, b], by ratio when `log` (the range was asked `scale: "log"`). */
function scaleOf(lo: number, hi: number, a: number, b: number, log = false) {
  if (log && lo > 0) { const l = Math.log(lo), h = Math.log(hi); return (v: number) => a + (Math.log(v) - l) / (h - l || 1) * (b - a); }
  return (v: number) => a + (v - lo) / (hi - lo || 1) * (b - a);
}
function spanOf(vs: number[], log = false) {
  const lo = Math.min(...vs), hi = Math.max(...vs);
  if (lo === hi) return { lo: lo - 1, hi: hi + 1 };
  if (log && lo > 0) return { lo: lo / 1.05, hi: hi * 1.05 };
  const pad = (hi - lo) * .04;
  return { lo: lo - pad, hi: hi + pad };
}
/** Round values to label an axis: steps of 1, 2 or 5 times a power of ten inside [lo, hi] (by ratio: the ends and between). */
function ticksOf(lo: number, hi: number, log = false, n = 5): number[] {
  if (log && lo > 0) return Array.from({ length: n + 1 }, (_, i) => Number((lo * (hi / lo) ** (i / n)).toPrecision(2)));
  const raw = (hi - lo) / n, p = 10 ** Math.floor(Math.log10(raw)), step = [1, 2, 5, 10].map(m => m * p).find(s => s >= raw) ?? 10 * p;
  const out: number[] = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi + step * 1e-9; v += step) out.push(Number(v.toPrecision(12)));
  return out;
}
/** A run's mark: a circle when its gain is above 0, a square below, a small grey circle at 0 or without one. */
function Mark({ x, y, r, run, picked, onPick, title, few }: { x: number; y: number; r: number; run: VaryRun; picked: boolean; onPick: () => void; title: string; few?: boolean }) {
  const g = outcomeOf(run);
  // A run with fewer trades than places are chosen from: grey, whatever it gave (it cannot be chosen).
  const colour = few || g === null || g === undefined || g === 0 ? FLAT : g > 0 ? WIN : LOSS;
  return <g className={`fx-vary-pt${picked ? " picked" : ""}`} onClick={onPick}>
    {g !== null && g !== undefined && g < 0
      ? <rect x={x - r * .9} y={y - r * .9} width={r * 1.8} height={r * 1.8} fill={colour} fillOpacity={.6} />
      : <circle cx={x} cy={y} r={g ? r : 2} fill={colour} fillOpacity={.6} />}
    <title>{title}</title>
  </g>;
}

export function FxVarySample({ data, total, query, pair, scales, live, first, minTrades, held }: {
  data: VaryRuns; total: number; query?: Record<string, unknown>; pair?: string;
  /** The run of the search's first place (narrow.places, by its value and its neighbours'): picked until another is pressed. */
  first?: number;
  /** The fewest trades a place is chosen from (narrow.min_trades): runs with fewer are drawn grey. */
  minTrades?: number;
  /** Where the period kept back starts (`hold.from`), for the picked run's words. */
  held?: string;
  /** The names asked by ratio (`scale: "log"`): their axes are by ratio too. */
  scales?: Record<string, string | undefined>;
  live?: boolean;
}) {
  useLang();
  const metrics = useMemo(() => HEIGHTS.filter(h => data.metrics.includes(h)), [data.metrics]);
  const [metric, setMetric] = useState<string>(() => gainOf(data.metrics));
  const [xk, setXk] = useState(0);
  const [yk, setYk] = useState(data.names.length > 1 ? 1 : -1);
  const [picked, setPicked] = useState<number>();
  const log = (k: number) => scales?.[data.names[k]] === "log";
  const runs = data.runs;
  const top = useMemo(() => largest(runs, metric), [runs, metric]);
  // Nothing pressed: the first place of the search, not the largest point (the largest alone is no answer; it is offered below).
  const shownPick = picked ?? (first !== undefined && runs.some(r => r.seq === first) ? first : undefined);
  // The size by the run's place among the runs in `metric` (its rank: the numbers differ in scale, a few large ones would hide the rest).
  const rank = useMemo(() => {
    const known = runs.filter(r => r.numbers[metric] !== null && r.numbers[metric] !== undefined).sort((a, b) => (a.numbers[metric] as number) - (b.numbers[metric] as number));
    return new Map(known.map((r, i) => [r.seq, known.length > 1 ? i / (known.length - 1) : .5]));
  }, [runs, metric]);
  if (data.names.length === 0) return null;
  // The values as the other places write them (4 significant digits), not as the axis ticks.
  const runText = (r: VaryRun) => data.names.map((n, k) => `${n} ${Number.isInteger(r.values[k]) ? r.values[k] : Number(r.values[k].toPrecision(4))}`).join(dotSep());
  const onY = yk >= 0;
  const xsv = runs.map(r => r.values[xk]);
  const ysv = onY ? runs.map(r => r.values[yk]) : runs.flatMap(r => { const v = r.numbers[metric]; return v === null || v === undefined ? [] : [v]; });
  const sx = spanOf(xsv, log(xk)), sy = ysv.length ? spanOf(ysv, onY && log(yk)) : { lo: -1, hi: 1 };
  const x = scaleOf(sx.lo, sx.hi, PAD.l, W - PAD.r, log(xk)), y = scaleOf(sy.lo, sy.hi, H - PAD.b, PAD.t, onY && log(yk));
  const xt = spaced(ticksOf(sx.lo, sx.hi, log(xk)), x, 40), yt = ticksOf(sy.lo, sy.hi, onY && log(yk));
  const yName = onY ? data.names[yk] : metricName(metric);
  return <div className="fx-vary fx-vary-sample">
    <div className="fx-vary-head">
      <div className="fx-vary-count" role="status" aria-live="off">
        <small>{t("vplot.tried")}</small><strong>{num(runs.length)}</strong><small> / {runsText(total)}</small>
        <span className="fx-vary-progress" aria-hidden="true"><span style={{ width: `${Math.min(100, runs.length / Math.max(1, total) * 100)}%` }} /></span>
      </div>
      <div className="fx-vary-controls">
        <label>{t("vplot.x")}<select value={xk} onChange={e => setXk(Number(e.target.value))}>{data.names.map((n, k) => <option key={n} value={k} disabled={k === yk}>{n}</option>)}</select></label>
        <label>{t("vplot.y")}<select value={yk} onChange={e => setYk(Number(e.target.value))}>
          {data.names.map((n, k) => <option key={n} value={k} disabled={k === xk}>{n}</option>)}<option value={-1}>{t("vplot.result")}</option></select></label>
        <label>{t("vplot.number")}<select value={metric} onChange={e => setMetric(e.target.value)}>{metrics.map(h => <option key={h} value={h}>{HEIGHT_NAMES[h] ?? h}</option>)}</select></label>
      </div>
    </div>
    <p className="muted">{t("vplot.note", { few: minTrades !== undefined ? t("vplot.few", { n: minTrades }) : "", size: onY ? t("vplot.size", { metric: metricName(metric) }) : "" })}</p>
    <div className="fx-vary-stage">
    <div>
    <svg viewBox={`0 0 ${W} ${H}`} className="fx-vary-svg" role="img" aria-label={t("vplot.svg", { x: data.names[xk], y: yName, runs: runsText(runs.length) })}>
      <g className="fx-vary-axes">
        {xt.map((v, i) => <g key={`x${i}`}><line x1={x(v)} x2={x(v)} y1={PAD.t} y2={H - PAD.b} /><text x={x(v)} y={H - PAD.b + 14} textAnchor="middle">{short(v)}</text></g>)}
        {yt.map((v, i) => <g key={`y${i}`}><line x1={PAD.l} x2={W - PAD.r} y1={y(v)} y2={y(v)} /><text x={PAD.l - 6} y={y(v) + 4} textAnchor="end">{onY ? short(v) : numberText(metric, v)}</text></g>)}
        <text x={(PAD.l + W - PAD.r) / 2} y={H - 6} textAnchor="middle" className="fx-vary-axis-name">{data.names[xk]}{log(xk) ? t("vplot.log") : ""}</text>
        <text x={12} y={(PAD.t + H - PAD.b) / 2} textAnchor="middle" className="fx-vary-axis-name" transform={`rotate(-90 12 ${(PAD.t + H - PAD.b) / 2})`}>{yName}</text>
      </g>
      {!onY && sy.lo < 0 && sy.hi > 0 && <line className="fx-vary-zero" x1={PAD.l} x2={W - PAD.r} y1={y(0)} y2={y(0)} />}
      {runs.map(r => {
        const v = r.numbers[metric];
        if (!onY && (v === null || v === undefined)) return null;
        const at = onY ? y(r.values[yk]) : y(v as number);
        const size = onY ? 2.5 + 4 * (rank.get(r.seq) ?? 0) : 3;
        return <Mark key={r.seq} x={x(r.values[xk])} y={at} r={size} run={r} picked={r.seq === shownPick} onPick={() => setPicked(r.seq)} few={minTrades !== undefined && (r.numbers.trades ?? 0) < minTrades}
          title={t("vplot.point", { run: runText(r), metric: metricName(metric), value: numberText(metric, v), trades: r.numbers.trades ?? "—" })} />;
      })}
    </svg>
    {top && !live && <p>{t("vplot.top", { runs: runsText(runs.length), metric: metricName(metric), run: runText(top), value: numberText(metric, top.numbers[metric]) })} <button type="button" className="link" onClick={() => setPicked(top.seq)}>{t("vplot.pick")}</button></p>}
    </div>
    {/* The run chosen (the search's first place until a point is pressed): its trades on the price beside the points (user 12-05: AI Edge の形). */}
    {!live && query && shownPick !== undefined && <VaryPicked data={data} query={query} pair={pair} held={held} picked={shownPick} setPicked={setPicked} title={shownPick === first ? t("vplot.first") : undefined} />}
    </div>
    {!live && <section className="fx-vary-chart" aria-label={t("vplot.eff.aria")}>
      <h4>{t("vplot.eff.title", { metric: metricName(metric) })}</h4>
      <p className="muted">{t("vplot.eff.note")}</p>
      <div className="fx-vary-effects">{data.names.map((n, k) => {
        const e = binnedEffect(runs, k, metric);
        if (e.length < 2) return null;
        const s = spanOf(e.flatMap(p => [p.low, p.high]));
        const ex = scaleOf(e[0].mid, e[e.length - 1].mid, EP.l, EW - EP.r, log(k)), ey = scaleOf(s.lo, s.hi, EH - EP.b, EP.t);
        const band = [...e.map(p => `${ex(p.mid)},${ey(p.high)}`), ...[...e].reverse().map(p => `${ex(p.mid)},${ey(p.low)}`)].join(" ");
        return <figure key={n} className="fx-vary-effect">
          <svg viewBox={`0 0 ${EW} ${EH}`} data-synthetic-mark="right" role="img" aria-label={t("vplot.eff.svg", { name: n, metric: metricName(metric) })}>
            <g className="fx-vary-axes">
              {[s.lo + (s.hi - s.lo) * .05, (s.lo + s.hi) / 2, s.hi - (s.hi - s.lo) * .05].map((v, i) => <g key={i}><line x1={EP.l} x2={EW - EP.r} y1={ey(v)} y2={ey(v)} /><text x={EP.l - 4} y={ey(v) + 4} textAnchor="end">{short(v)}</text></g>)}
              {spaced(e.map(p => p.mid), ex, 36).map((v, i, all) => <text key={v} x={ex(v)} y={EH - EP.b + 13} textAnchor={i === all.length - 1 && all.length > 1 ? "end" : "middle"}>{short(v)}</text>)}
            </g>
            {s.lo < 0 && s.hi > 0 && <line className="fx-vary-zero" x1={EP.l} x2={EW - EP.r} y1={ey(0)} y2={ey(0)} />}
            <polygon className="fx-vary-band" points={band} />
            <polyline className="fx-vary-median" points={e.map(p => `${ex(p.mid)},${ey(p.median)}`).join(" ")} />
            {e.map(p => <circle key={p.mid} cx={ex(p.mid)} cy={ey(p.median)} r={2.5} className="fx-vary-median-pt"><title>{t("vplot.eff.point", { name: n, from: short(p.from), to: short(p.to), median: numberText(metric, p.median), runs: runsText(p.n) })}</title></circle>)}
          </svg>
          <figcaption>{t("vplot.eff.cap", { name: n, parts: e.length, runs: runsText(Math.round(runs.length / e.length)) })}</figcaption>
        </figure>;
      })}</div>
    </section>}
    {!live && <VaryHistory data={data} metric={metric} picked={picked} setPicked={setPicked} />}
    {!live && <VaryFrontier data={data} picked={picked} setPicked={setPicked} />}
  </div>;
}

/** The run of a search's first place (narrow.places, row 1), if the search has places. */
export function firstPlace(answer?: { narrow?: { places?: { columns: string[]; rows: unknown[][] } } }): number | undefined {
  const places = answer?.narrow?.places;
  const row = places?.rows[0];
  if (!places || !row) return undefined;
  const run = Number(row[places.columns.indexOf("run")]);
  return Number.isFinite(run) ? run : undefined;
}
