import { memo, useState } from "react";
import { effectOf, frontier, gainOf, learnTest, outcomeOf, runningLargest, type VaryRun, type VaryRuns } from "./fxVaryLogic";
import { metricName, numberText } from "./FxVaryTerrain";
import { ChartBox } from "./ChartBox";
import { t, useLang } from "./i18n";
import { num } from "./i18n/fmt";
import { dotSep, runsText } from "./varyText";

// The other views of the same runs (2026-12-01 5章 B・C・D): what is given up for what, the learn part against the test
// part, and each name's effect. Facts only: no run is called a winner, and the count of runs stays beside every largest.

const WIN = "#1f6fb5", LOSS = "#d9731a", FLAT = "#8a93a3";
const W = 640, H = 300, PAD = { l: 56, r: 16, t: 14, b: 40 };

/** The values to label along an axis: the ends, and those between at least `gap` px from the last labelled (labels did not overlap). */
export function spaced(values: number[], x: (v: number) => number, gap = 24): number[] {
  const out: number[] = [];
  values.forEach((v, i) => {
    const last = out[out.length - 1], end = values[values.length - 1];
    if (i === values.length - 1) { if (out.length > 1 && x(v) - x(last) < gap) out.pop(); out.push(v); }
    else if (last === undefined || (x(v) - x(last) >= gap && x(end) - x(v) >= gap)) out.push(v);
  });
  return out;
}

const label = (data: VaryRuns, r: VaryRun) => data.names.map((n, k) => `${n} ${r.values[k]}`).join(dotSep());
const colourOf = (r: VaryRun) => { const s = outcomeOf(r); return s === null || s === undefined || s === 0 ? FLAT : s > 0 ? WIN : LOSS; };
const spanOf = (vs: number[], zero = false) => {
  let lo = Math.min(...vs, ...(zero ? [0] : [])), hi = Math.max(...vs, ...(zero ? [0] : []));
  if (hi === lo) { lo -= 1; hi += 1; }
  const pad = (hi - lo) * .05;
  return { lo: lo - pad, hi: hi + pad };
};
const scale = (lo: number, hi: number, a: number, b: number) => (v: number) => a + (v - lo) / (hi - lo) * (b - a);
const ticks = (lo: number, hi: number, n = 4) => Array.from({ length: n + 1 }, (_, i) => lo + (hi - lo) * i / n);
const short = (v: number) => Math.abs(v) >= 100 ? v.toFixed(0) : Math.abs(v) >= 10 ? v.toFixed(1) : v.toFixed(2);

/** A diamond at (x, y) of half-width `r`: the frontier's mark (told apart by shape, not only colour). */
const diamond = (x: number, y: number, r: number) => `M${x},${y - r}L${x + r},${y}L${x},${y + r}L${x - r},${y}Z`;

function Axes({ x, y, xs, ys, xName, yName }: { x: (v: number) => number; y: (v: number) => number; xs: number[]; ys: number[]; xName: string; yName: string }) {
  return <g className="fx-vary-axes">
    {xs.map((v, i) => <g key={`x${i}`}><line x1={x(v)} x2={x(v)} y1={PAD.t} y2={H - PAD.b} /><text x={x(v)} y={H - PAD.b + 14} textAnchor="middle">{short(v)}</text></g>)}
    {ys.map((v, i) => <g key={`y${i}`}><line x1={PAD.l} x2={W - PAD.r} y1={y(v)} y2={y(v)} /><text x={PAD.l - 6} y={y(v) + 4} textAnchor="end">{short(v)}</text></g>)}
    <text x={(PAD.l + W - PAD.r) / 2} y={H - 6} textAnchor="middle" className="fx-vary-axis-name">{xName}</text>
    <text x={12} y={(PAD.t + H - PAD.b) / 2} textAnchor="middle" className="fx-vary-axis-name" transform={`rotate(-90 12 ${(PAD.t + H - PAD.b) / 2})`}>{yName}</text>
  </g>;
}

const GAINS = ["sum_pips", "profit_factor", "mean_pips"] as const;

/**
 * B: each run by its largest drop (across) and a gain (up), the size by its trades. The runs no other run beats on both are diamonds
 * joined by a line; the rest are circles. Shown only when the result has the drop.
 */
export const VaryFrontier = memo(function VaryFrontier({ data, picked, setPicked }: { data: VaryRuns; picked?: number; setPicked: (seq: number) => void }) {
  useLang();
  const [gain, setGain] = useState<string>("sum_pips");
  if (!data.metrics.includes("max_drawdown_pips")) return null;
  const drop = "max_drawdown_pips";
  const pts = data.runs.filter(r => r.numbers[gain] !== null && r.numbers[gain] !== undefined && r.numbers[drop] !== null && r.numbers[drop] !== undefined);
  if (pts.length === 0) return null;
  const edge = frontier(pts, gain, drop);
  const on = new Set(edge.map(r => r.seq));
  const sx = spanOf(pts.map(r => r.numbers[drop] as number), true), sy = spanOf(pts.map(r => r.numbers[gain] as number));
  const x = scale(sx.lo, sx.hi, PAD.l, W - PAD.r), y = scale(sy.lo, sy.hi, H - PAD.b, PAD.t);
  const most = Math.max(1, ...pts.map(r => r.numbers.trades ?? 0));
  const radius = (r: VaryRun) => 2.5 + 5.5 * Math.sqrt((r.numbers.trades ?? 0) / most);
  return <section className="fx-vary-chart" aria-label={t("vchart.frontier.aria")}>
    <h4>{t("vchart.frontier.title", { metric: metricName(gain) })}</h4>
    <div className="fx-vary-controls"><label>{t("vchart.y")}<select value={gain} onChange={e => setGain(e.target.value)}>{GAINS.filter(g => data.metrics.includes(g)).map(g => <option key={g} value={g}>{metricName(g)}</option>)}</select></label></div>
    <p className="muted">{t("vchart.frontier.note", { n: num(pts.length), k: num(edge.length), metric: metricName(gain) })}</p>
    <ChartBox>
    <svg viewBox={`0 0 ${W} ${H}`} className="fx-vary-svg" role="img" aria-label={t("vchart.frontier.svg", { metric: metricName(gain), runs: runsText(pts.length) })}>
      <Axes x={x} y={y} xs={ticks(sx.lo, sx.hi)} ys={ticks(sy.lo, sy.hi)} xName={metricName(drop)} yName={metricName(gain)} />
      <polyline className="fx-vary-edge" points={edge.map(r => `${x(r.numbers[drop] as number)},${y(r.numbers[gain] as number)}`).join(" ")} />
      {pts.map(r => {
        const cx = x(r.numbers[drop] as number), cy = y(r.numbers[gain] as number), rad = radius(r), c = colourOf(r);
        const title = t("vchart.frontier.point", { run: label(data, r), metric: metricName(gain), gain: numberText(gain, r.numbers[gain]), drop: numberText(drop, r.numbers[drop]), trades: r.numbers.trades ?? "—" });
        return <g key={r.seq} className={`fx-vary-pt${r.seq === picked ? " picked" : ""}`} onClick={() => setPicked(r.seq)} data-seq={r.seq}>
          <title>{title}</title>
          {on.has(r.seq) ? <path d={diamond(cx, cy, rad + 1.5)} fill={c} /> : <circle cx={cx} cy={cy} r={rad} fill={c} fillOpacity={.45} />}
        </g>;
      })}
    </svg>
    </ChartBox>
  </section>;
});

/**
 * C: each run's learn part (across) against its test part (up), with the 0 lines and the diagonal, and the numbers that say how
 * well the order held: the rank correlation, where the run largest in learning came in the test, the test's median and largest.
 */
export const VaryLearnTest = memo(function VaryLearnTest({ data, metric, picked, setPicked }: { data: VaryRuns; metric: string; picked?: number; setPicked: (seq: number) => void }) {
  useLang();
  const lt = learnTest(data, metric) ?? learnTest(data, gainOf(data.metrics));
  if (!lt || lt.runs.length === 0) return null;
  const bare = lt.learn.slice("learn_".length);
  const lx = lt.runs.map(r => r.numbers[lt.learn] as number), ty = lt.runs.map(r => r.numbers[lt.test] as number);
  const s = spanOf([...lx, ...ty], true);
  const x = scale(s.lo, s.hi, PAD.l, W - PAD.r), y = scale(s.lo, s.hi, H - PAD.b, PAD.t);
  return <section className="fx-vary-chart" aria-label={t("vchart.lt.aria")}>
    <h4>{t("vchart.lt.title", { metric: metricName(bare) })}</h4>
    <dl className="qql-summary fx-vary-lt">
      <div className="fx-vary-number"><dt>{t("vchart.lt.rank")}</dt><dd>{lt.rankCorr === null ? "—" : lt.rankCorr.toFixed(2)}</dd></div>
      {lt.picked && <div className="fx-vary-number"><dt>{t("vchart.lt.picked")}</dt><dd>{t("vchart.lt.pickedAt", { value: numberText(lt.test, lt.picked.numbers[lt.test]), n: num(lt.runs.length), rank: lt.pickedRank ?? "—" })}</dd></div>}
      <div className="fx-vary-number"><dt>{t("vchart.lt.median")}</dt><dd>{lt.testMedian === null ? "—" : numberText(lt.test, lt.testMedian)}</dd></div>
      <div className="fx-vary-number"><dt>{t("vchart.lt.max")}</dt><dd>{lt.testMax === null ? "—" : numberText(lt.test, lt.testMax)}</dd></div>
    </dl>
    <ChartBox>
    <svg viewBox={`0 0 ${W} ${H}`} className="fx-vary-svg" role="img" aria-label={t("vchart.lt.svg", { metric: metricName(bare), runs: runsText(lt.runs.length) })}>
      <Axes x={x} y={y} xs={ticks(s.lo, s.hi)} ys={ticks(s.lo, s.hi)} xName={metricName(lt.learn)} yName={metricName(lt.test)} />
      <line className="fx-vary-zero" x1={x(0)} x2={x(0)} y1={PAD.t} y2={H - PAD.b} />
      <line className="fx-vary-zero" x1={PAD.l} x2={W - PAD.r} y1={y(0)} y2={y(0)} />
      <line className="fx-vary-diag" x1={x(s.lo)} y1={y(s.lo)} x2={x(s.hi)} y2={y(s.hi)} />
      {lt.runs.map(r => {
        const v = r.numbers[lt.test] as number, c = v > 0 ? WIN : v < 0 ? LOSS : FLAT;
        const cx = x(r.numbers[lt.learn] as number), cy = y(v);
        return <g key={r.seq} className={`fx-vary-pt${r.seq === picked ? " picked" : ""}`} onClick={() => setPicked(r.seq)} data-seq={r.seq}>
          <title>{t("vchart.lt.point", { run: label(data, r), learn: numberText(lt.learn, r.numbers[lt.learn]), test: numberText(lt.test, v) })}</title>
          {r === lt.picked ? <path d={diamond(cx, cy, 6)} fill={c} /> : <circle cx={cx} cy={cy} r={3.5} fill={c} fillOpacity={.55} />}
        </g>;
      })}
    </svg>
    </ChartBox>
    <p className="muted">{t("vchart.lt.note")}</p>
  </section>;
});

const EW = 240, EH = 130, EP = { l: 44, r: 8, t: 10, b: 26 };

/** D: for each name, at each of its values, the median of `metric` over every run with it (a line) and the 25〜75% (a band). */
export const VaryEffects = memo(function VaryEffects({ data, metric }: { data: VaryRuns; metric: string }) {
  useLang();
  if (data.names.length === 0) return null;
  return <section className="fx-vary-chart" aria-label={t("vchart.eff.aria")}>
    <h4>{t("vchart.eff.title", { metric: metricName(metric) })}</h4>
    <p className="muted">{t("vchart.eff.note")}</p>
    <div className="fx-vary-effects">{data.names.map((n, k) => {
      const e = effectOf(data.runs, k, metric);
      if (e.length === 0) return null;
      const s = spanOf(e.flatMap(p => [p.low, p.high]));
      const x = e.length > 1 ? scale(e[0].value, e[e.length - 1].value, EP.l, EW - EP.r) : () => (EP.l + EW - EP.r) / 2;
      const y = scale(s.lo, s.hi, EH - EP.b, EP.t);
      const band = [...e.map(p => `${x(p.value)},${y(p.high)}`), ...[...e].reverse().map(p => `${x(p.value)},${y(p.low)}`)].join(" ");
      return <figure key={n} className="fx-vary-effect">
        <svg viewBox={`0 0 ${EW} ${EH}`} data-synthetic-mark="right" role="img" aria-label={t("vchart.eff.svg", { name: n, metric: metricName(metric) })}>
          <g className="fx-vary-axes">
            {[s.lo + (s.hi - s.lo) * .05, (s.lo + s.hi) / 2, s.hi - (s.hi - s.lo) * .05].map((v, i) => <g key={i}><line x1={EP.l} x2={EW - EP.r} y1={y(v)} y2={y(v)} /><text x={EP.l - 4} y={y(v) + 4} textAnchor="end">{short(v)}</text></g>)}
            {spaced(e.map(p => p.value), x).map(v => <text key={v} x={x(v)} y={EH - EP.b + 13} textAnchor="middle">{v}</text>)}
          </g>
          {s.lo < 0 && s.hi > 0 && <line className="fx-vary-zero" x1={EP.l} x2={EW - EP.r} y1={y(0)} y2={y(0)} />}
          <polygon className="fx-vary-band" points={band} />
          <polyline className="fx-vary-median" points={e.map(p => `${x(p.value)},${y(p.median)}`).join(" ")} />
          {e.map(p => <circle key={p.value} cx={x(p.value)} cy={y(p.median)} r={2.5} className="fx-vary-median-pt"><title>{t("vchart.eff.point", { name: n, value: p.value, median: numberText(metric, p.median), runs: runsText(p.n) })}</title></circle>)}
        </svg>
        <figcaption>{n}</figcaption>
      </figure>;
    })}</div>
  </section>;
});

/**
 * The runs in the order they were run, each at its `metric`, and the largest so far as a line: the line only rises the more runs
 * are tried, whatever the rule (Optuna's history, AI Edge's Trial History; here to say that the largest grows with the trying).
 */
export const VaryHistory = memo(function VaryHistory({ data, metric, picked, setPicked }: { data: VaryRuns; metric: string; picked?: number; setPicked: (seq: number) => void }) {
  useLang();
  const pts = runningLargest(data.runs, metric);
  const vals = pts.flatMap(p => p.value === null ? [] : [p.value]);
  if (vals.length < 3) return null;
  const s = spanOf(vals, true);
  const x = scale(0, Math.max(1, pts.length - 1), PAD.l, W - PAD.r), y = scale(s.lo, s.hi, H - PAD.b, PAD.t);
  const step = pts.flatMap((p, i) => p.largest === null ? [] : [`${x(i)},${y(p.largest)}`]);
  const half = pts[Math.floor((pts.length - 1) / 2)]?.largest, end = pts[pts.length - 1]?.largest;
  return <section className="fx-vary-chart" aria-label={t("vchart.hist.aria")}>
    <h4>{t("vchart.hist.title", { metric: metricName(metric) })}</h4>
    <p className="muted">{t("vchart.hist.note", { half: half !== null && half !== undefined && end !== null && end !== undefined ? t("vchart.hist.half", { half: numberText(metric, half), end: numberText(metric, end) }) : "" })}</p>
    <ChartBox>
    <svg viewBox={`0 0 ${W} ${H}`} className="fx-vary-svg" data-synthetic-mark="right" role="img" aria-label={t("vchart.hist.svg", { metric: metricName(metric), runs: runsText(pts.length) })}>
      <Axes x={x} y={y} xs={ticks(0, pts.length - 1).map(Math.round)} ys={ticks(s.lo, s.hi)} xName={t("vchart.hist.x")} yName={metricName(metric)} />
      {s.lo < 0 && s.hi > 0 && <line className="fx-vary-zero" x1={PAD.l} x2={W - PAD.r} y1={y(0)} y2={y(0)} />}
      {pts.map((p, i) => p.value === null ? null : <circle key={p.seq} cx={x(i)} cy={y(p.value)} r={p.seq === picked ? 4 : 2.2}
        fill={p.value > 0 ? WIN : p.value < 0 ? LOSS : FLAT} fillOpacity={.55} className={`fx-vary-pt${p.seq === picked ? " picked" : ""}`} onClick={() => setPicked(p.seq)} />)}
      <polyline className="fx-vary-largest" points={step.join(" ")} />
    </svg>
    </ChartBox>
  </section>;
});
