import { FEATURE_CHECK } from "./screenWords";
import { useMemo, useState, type MouseEvent } from "react";
import type { Point } from "./api";
import { formatValue, reasonLabel } from "./featureLabels";
import { chartLayout, tick, useMeasuredWidth } from "./StrategyChart";
import { ChartRanges, extent, useChartWindow } from "./chartWindow";
import { ChartBox } from "./ChartBox";

/** The drawing width before the figure is measured (and where nothing can be measured). */
const UNMEASURED = 800;
const PANEL = 150;
const GAP = 28;
const RIGHT = 12;

type Panel = { title: string; values: (number | null)[]; top: number };

function paddedExtent(values: (number | null)[]): [number, number] {
  const first = values.find((v): v is number => v !== null && Number.isFinite(v));
  if (first === undefined) return [0, 1];
  let [lo, hi] = extent(values, first);
  if (lo === hi) { lo -= 1; hi += 1; }
  const pad = (hi - lo) * 0.06;
  return [lo - pad, hi + pad];
}

/** A line per run of known values; unknown days break the line. */
function paths(values: (number | null)[], x: (i: number) => number, y: (v: number) => number): string {
  let d = "";
  let open = false;
  values.forEach((v, i) => {
    if (v === null) { open = false; return; }
    d += `${open ? "L" : "M"}${x(i).toFixed(1)},${y(v).toFixed(1)}`;
    open = true;
  });
  return d;
}

/**
 * The Preview graph: the Feature's daily values (unknown days marked below the line with
 * their reason in the tooltip) and, for an instrument, its close in a separate panel above
 * (display only; never a second axis on the same panel). Clicking a day selects it.
 */
export function FeatureChart({ points: allPoints, sourceClose: allClose, kind, unit, selectedDay, onSelectDay }: {
  points: Point[];
  sourceClose: (number | null)[] | null;
  kind: "number" | "condition";
  unit: string | null;
  selectedDay?: string;
  onSelectDay?: (day: string) => void;
}) {
  const [hover, setHover] = useState<number>();
  // The visible span (period buttons, wheel zoom, drag); everything below draws only that span.
  const view = useChartWindow(allPoints.map(p => p.day));
  const points = allPoints.slice(view.a, view.b);
  const sourceClose = allClose ? allClose.slice(view.a, view.b) : null;
  // Drawn at the figure's width in px, as the Strategy charts are, so a phone keeps readable labels.
  const [figure, measured] = useMeasuredWidth();
  const { width: WIDTH, left: LEFT, narrow } = chartLayout(measured ?? UNMEASURED);
  const panels: Panel[] = useMemo(() => {
    const feature = points.map(p => p.value);
    return sourceClose
      ? [{ title: "終値（元系列・表示専用）", values: sourceClose, top: 0 }, { title: `分析指標${unit ? `（${unit}）` : ""}`, values: feature, top: PANEL + GAP }]
      : [{ title: `分析指標${unit ? `（${unit}）` : ""}`, values: feature, top: 0 }];
  }, [points, sourceClose, unit]);
  const height = panels.length * PANEL + (panels.length - 1) * GAP + 24;
  const n = points.length;
  const x = (i: number) => LEFT + (n <= 1 ? 0 : (i * (WIDTH - LEFT - RIGHT)) / (n - 1));
  const index = (event: MouseEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const px = ((event.clientX - box.left) / (box.width || WIDTH)) * WIDTH;
    return Math.max(0, Math.min(n - 1, Math.round(((px - LEFT) / (WIDTH - LEFT - RIGHT)) * (n - 1))));
  };
  const shown = hover ?? (selectedDay ? points.findIndex(p => p.day === selectedDay) : n - 1);
  const point = shown >= 0 ? points[shown] : undefined;
  const missing = points.filter(p => p.reason);
  const reasons = [...new Set(missing.map(p => p.reason!))];
  const selectedIndex = selectedDay ? points.findIndex(p => p.day === selectedDay) : -1;
  // No day has a value: the panel says so instead of an empty plot with made-up ticks.
  const empty = n > 0 && missing.length === n;

  return <figure className={`feature-chart${narrow ? " strategy-chart-narrow" : ""}`} aria-label={`${FEATURE_CHECK}のグラフ`} ref={figure}>
    <ChartRanges view={view} />
    <div className="feature-chart-legend" aria-live="polite">
      {point && <>
        <span>観測日 <strong>{point.day}</strong></span>
        {sourceClose && <span>終値 <strong>{formatValue(sourceClose[shown] ?? null, "number")}</strong></span>}
        <span>値 <strong>{point.reason ? reasonLabel(point.reason) : formatValue(point.value, kind)}</strong></span>
        {point.admitted !== null && <span>採用 <strong>{point.admitted}件</strong> · 除外 <strong>{point.excluded}件</strong></span>}
        <span className="muted">利用可能時点 {point.available_time}</span>
      </>}
    </div>
    <ChartBox>
    <svg
      ref={view.svg}
      viewBox={`0 0 ${WIDTH} ${height}`}
      role="img"
      aria-label={`${points[0]?.day ?? ""}〜${points.at(-1)?.day ?? ""}の分析指標${sourceClose ? "と終値" : ""}`}
      onMouseDown={view.drag.onMouseDown}
      onMouseUp={view.drag.onMouseUp}
      onMouseMove={event => { view.drag.onMouseMove(event); if (n) setHover(index(event)); }}
      onMouseLeave={() => { view.drag.onMouseUp(); setHover(undefined); }}
      onClick={event => { if (n && !view.dragged()) onSelectDay?.(points[index(event)].day); }}
    >
      {panels.map(panel => {
        const [lo, hi] = kind === "condition" && panel.values === panels.at(-1)!.values ? [-0.1, 1.1] : paddedExtent(panel.values);
        const y = (v: number) => panel.top + 22 + (1 - (v - lo) / (hi - lo)) * (PANEL - 30);
        const ticks = [lo + (hi - lo) * 0.06, (lo + hi) / 2, hi - (hi - lo) * 0.06];
        const isFeature = panel === panels.at(-1);
        const blank = isFeature && empty;
        return <g key={panel.title}>
          <text x={LEFT} y={panel.top + 12} className="feature-chart-title">{panel.title}</text>
          {blank && <text x={(LEFT + WIDTH - RIGHT) / 2} y={panel.top + PANEL / 2 + 6} textAnchor="middle" className="feature-chart-empty">値が出た日はありません</text>}
          {!blank && ticks.map(t => <g key={t}>
            <line x1={LEFT} x2={WIDTH - RIGHT} y1={y(t)} y2={y(t)} className="feature-chart-grid" />
            <text x={LEFT - 6} y={y(t) + 4} textAnchor="end" className="feature-chart-tick">{tick(t, narrow)}</text>
          </g>)}
          <path d={paths(panel.values, x, y)} className={isFeature ? "feature-chart-line" : "feature-chart-source"} />
          {isFeature && points.map((p, i) => p.reason && <rect key={p.day} x={x(i) - 1.5} y={panel.top + PANEL - 6} width={3} height={6} className="feature-chart-missing" />)}
        </g>;
      })}
      {selectedIndex >= 0 && <line x1={x(selectedIndex)} x2={x(selectedIndex)} y1={8} y2={height - 20} className="feature-chart-selected" />}
      {hover !== undefined && <line x1={x(hover)} x2={x(hover)} y1={8} y2={height - 20} className="feature-chart-cursor" />}
      <text x={LEFT} y={height - 4} className="feature-chart-tick">{points[0]?.day}</text>
      <text x={WIDTH - RIGHT} y={height - 4} textAnchor="end" className="feature-chart-tick">{points.at(-1)?.day}</text>
    </svg>
    </ChartBox>
    <figcaption className="muted">
      {empty
        ? `表示した${n}日のすべてで値が分かりません（${reasons.map(reasonLabel).join("、")}）。このため線を描けません。理由を手がかりに、関数に渡す値の範囲（log・sqrtは0より大きい値）、割る数が0になる日、必要な過去の観測の長さ、銘柄・期間を見直してください。`
        : missing.length > 0
        ? `値が分からない日 ${missing.length}件（${reasons.map(reasonLabel).join("、")}）。グラフ下端の印の日です。`
        : "全日の値が分かります。"}
      {onSelectDay && " グラフをクリックすると、その日を選択日にします。"}
    </figcaption>
  </figure>;
}
