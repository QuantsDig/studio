import { useEffect, useRef, useState, type MouseEvent, type RefObject } from "react";
import { keyOf, useT, type MessageKey } from "./i18n";

/** The visible span of a chart over its ordered days: indexes `a` (included) to `b` (excluded). */
export type ChartWindow = {
  a: number;
  b: number;
  /** Narrows or widens the span around a point of the plot (0 = left edge, 1 = right edge). */
  zoom: (at: number, factor: number) => void;
  /** Moves the span by a fraction of itself (positive = later). */
  pan: (fraction: number) => void;
  /** The last `months` before the final day (null = all days). */
  preset: (months: number | null) => void;
  /** Shows `from`..`to` (days of the series, both included) with a margin on each side. */
  show: (from: string, to: string) => void;
  zoomed: boolean;
  active: number | null | "custom";
  svg: RefObject<SVGSVGElement | null>;
  /** Mouse handlers that pan by dragging; a drag is not a click (see `dragged`). */
  drag: { onMouseDown: (event: MouseEvent<SVGSVGElement>) => void; onMouseMove: (event: MouseEvent<SVGSVGElement>) => void; onMouseUp: () => void };
  /** True once after a drag, so the click that ends it does not select a day. */
  dragged: () => boolean;
  /** Makes the wheel and the pinch act on `el` too (another chart that shares this window); returns the detach. */
  attachGestures: (el: SVGSVGElement) => () => void;
};

const MIN_DAYS = 5;
/** The margin `show` leaves on each side, as a part of the days shown (at least `MIN_MARGIN` days). */
const MARGIN = 0.25;
const MIN_MARGIN = 3;
/** A pinch's or Ctrl+wheel's zoom: the log of the factor per unit of delta, and its limit per event. */
const PINCH_RATE = 0.01;
const PINCH_MAX = 0.25;
export const RANGES: { label: MessageKey; months: number | null }[] = [
  { label: keyOf("chart.range.m1"), months: 1 }, { label: keyOf("chart.range.m6"), months: 6 }, { label: keyOf("chart.range.y1"), months: 12 }, { label: keyOf("chart.range.y2"), months: 24 }, { label: keyOf("chart.range.all"), months: null },
];

export function monthsBefore(day: string, months: number): string {
  const date = new Date(`${day.slice(0, 10)}T00:00:00Z`);
  date.setUTCMonth(date.getUTCMonth() - months);
  return date.toISOString().slice(0, 10);
}

/**
 * Whether a point is on the chart's time axis: the bottom `data-axis-band` units of its viewBox (set by a chart whose
 * dates are drawn there). An upright wheel or swipe there zooms instead of scrolling the page (as on the currency chart).
 */
function onAxis(el: SVGSVGElement, clientY: number): boolean {
  const band = Number(el.dataset.axisBand);
  if (!band) return false;
  const box = el.getBoundingClientRect();
  const height = el.viewBox?.baseVal?.height || box.height;
  return clientY >= box.bottom - band * (box.height / (height || 1)) - 4;
}

export const holdOverscroll = () => { document.documentElement.style.setProperty("overscroll-behavior-x", "none"); };
export const releaseOverscroll = () => { document.documentElement.style.removeProperty("overscroll-behavior-x"); };

/**
 * Zoom and pan state of a chart over `days` (ascending). It starts on all days and goes
 * back to them when the series (or its `key`) changes. A pinch (or Ctrl+wheel) zooms, a drag or a sideways
 * swipe pans, an upright wheel scrolls the page, and the buttons of `ChartRanges` pick the
 * last month, six months, year, two years or everything.
 */
export function useChartWindow(days: string[], key = ""): ChartWindow {
  const n = days.length;
  // `key` names what the days are of (an instrument): another one has its own window even over the same days (the same calendar).
  const identity = `${key}|${days[0] ?? ""}|${days.at(-1) ?? ""}|${n}`;
  const [state, setState] = useState<{ identity: string; a: number; b: number; preset: number | null | "custom" }>({ identity, a: 0, b: n, preset: null });
  const current = state.identity === identity ? state : { identity, a: 0, b: n, preset: null as number | null | "custom" };
  const a = Math.max(0, Math.min(current.a, n));
  const b = Math.max(a, Math.min(current.b, n));
  const svg = useRef<SVGSVGElement>(null);
  const latest = useRef({ a, b, n, identity });
  latest.current = { a, b, n, identity };
  const moved = useRef(false);
  const start = useRef<{ x: number; a: number; b: number } | undefined>(undefined);

  const set = (na: number, nb: number, preset: number | null | "custom") => {
    const { n: total, identity: id } = latest.current;
    const span = nb - na;
    if (span >= total) setState({ identity: id, a: 0, b: total, preset: preset === "custom" ? null : preset });
    else setState({ identity: id, a: na, b: nb, preset });
  };
  const zoom = (at: number, factor: number) => {
    const { a: ca, b: cb, n: total } = latest.current;
    const span = cb - ca;
    const next = Math.max(Math.min(MIN_DAYS, total), Math.min(total, Math.round(span * factor)));
    const centre = ca + at * span;
    const na = Math.max(0, Math.min(total - next, Math.round(centre - at * next)));
    set(na, na + next, "custom");
  };
  const pan = (fraction: number) => {
    const { a: ca, b: cb, n: total } = latest.current;
    const span = cb - ca;
    const na = Math.max(0, Math.min(total - span, ca + Math.round(fraction * span)));
    set(na, na + span, "custom");
  };
  const preset = (months: number | null) => {
    const { n: total } = latest.current;
    if (months === null || !total) { set(0, total, null); return; }
    const from = monthsBefore(days[total - 1], months);
    const na = Math.max(0, days.findIndex(d => d.slice(0, 10) >= from));
    set(na, total, months);
  };
  const show = (from: string, to: string) => {
    const { n: total } = latest.current;
    const first = days.findIndex(d => d.slice(0, 10) >= from.slice(0, 10));
    if (first < 0) return;
    let last = first;
    while (last + 1 < total && days[last + 1].slice(0, 10) <= to.slice(0, 10)) last++;
    const margin = Math.max(MIN_MARGIN, Math.round((last - first + 1) * MARGIN));
    const na = Math.max(0, first - margin);
    set(na, Math.max(Math.min(total, last + 1 + margin), Math.min(total, na + MIN_DAYS)), "custom");
  };
  const zoomRef = useRef(zoom);
  zoomRef.current = zoom;

  const panRef = useRef(pan);
  panRef.current = pan;
  // A sideways swipe's px not yet a whole day: a trackpad sends many small deltas.
  const swiped = useRef(0);
  // A pinch's log factor not yet a whole day, for the same reason.
  const pinched = useRef(0);

  // The wheel needs a non-passive listener to keep the page from moving while the chart does.
  // A pinch arrives as a wheel with ctrlKey (as does Ctrl+wheel) and zooms; a mostly sideways
  // wheel (a trackpad's two-finger left/right swipe, a horizontal wheel) moves the window; an
  // upright one is left to scroll the page.
  // The listeners are attached again at each render, which a gesture itself causes.
  const touch = useRef<{ x: number } | { distance: number } | { y: number; at: number } | undefined>(undefined);
  // A touch screen sends neither: one finger moves the window sideways (an upright move stays
  // the page's, `touch-action: pan-y`), and two fingers pinch.
  const attachGestures = (el: SVGSVGElement) => {
    const onWheel = (event: WheelEvent) => {
      if (latest.current.n < 2) return;
      const box = el.getBoundingClientRect();
      if (event.ctrlKey) {
        event.preventDefault();
        pinched.current += Math.max(-PINCH_MAX, Math.min(PINCH_MAX, event.deltaY * PINCH_RATE));
        const factor = Math.exp(pinched.current);
        if (Math.abs((latest.current.b - latest.current.a) * (factor - 1)) < 1) return;
        pinched.current = 0;
        zoomRef.current(Math.max(0, Math.min(1, (event.clientX - box.left) / (box.width || 1))), factor);
        return;
      }
      if (Math.abs(event.deltaY) >= Math.abs(event.deltaX) && onAxis(el, event.clientY)) {
        event.preventDefault();
        pinched.current += Math.max(-PINCH_MAX, Math.min(PINCH_MAX, event.deltaY * PINCH_RATE * 0.2));
        const factor = Math.exp(pinched.current);
        if (Math.abs((latest.current.b - latest.current.a) * (factor - 1)) < 1) return;
        pinched.current = 0;
        zoomRef.current(Math.max(0, Math.min(1, (event.clientX - box.left) / (box.width || 1))), factor);
        return;
      }
      if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
        event.preventDefault();
        const span = latest.current.b - latest.current.a;
        swiped.current += event.deltaX / (box.width || 1) * span;
        const days = Math.trunc(swiped.current);
        if (days !== 0 && span > 0) {
          swiped.current -= days;
          panRef.current(days / span);
        }
      }
    };
    const distance = (touches: TouchList) => Math.hypot(touches[0].clientX - touches[1].clientX, touches[0].clientY - touches[1].clientY);
    const onTouchStart = (event: TouchEvent) => {
      if (latest.current.n < 2) return;
      swiped.current = 0;
      pinched.current = 0;
      const box = el.getBoundingClientRect();
      touch.current = event.touches.length === 1 && onAxis(el, event.touches[0].clientY)
        ? { y: event.touches[0].clientY, at: Math.max(0, Math.min(1, (event.touches[0].clientX - box.left) / (box.width || 1))) }
        : event.touches.length === 1 ? { x: event.touches[0].clientX }
        : event.touches.length === 2 ? { distance: distance(event.touches) }
        : undefined;
    };
    const onTouchMove = (event: TouchEvent) => {
      const last = touch.current;
      if (!last) return;
      const box = el.getBoundingClientRect();
      if ("y" in last && event.touches.length === 1) {
        // On the time axis an upright swipe zooms: up narrows the span, down widens it.
        event.preventDefault();
        moved.current = true;
        const y = event.touches[0].clientY;
        pinched.current += (y - last.y) * 0.01;
        touch.current = { ...last, y };
        const factor = Math.exp(pinched.current);
        if (Math.abs((latest.current.b - latest.current.a) * (factor - 1)) < 1) return;
        pinched.current = 0;
        zoomRef.current(last.at, factor);
      } else if ("distance" in last && event.touches.length === 2) {
        event.preventDefault();
        moved.current = true;
        const now = distance(event.touches);
        pinched.current += Math.log(last.distance / (now || 1));
        touch.current = { distance: now };
        const factor = Math.exp(pinched.current);
        if (Math.abs((latest.current.b - latest.current.a) * (factor - 1)) < 1) return;
        pinched.current = 0;
        const centre = (event.touches[0].clientX + event.touches[1].clientX) / 2;
        zoomRef.current(Math.max(0, Math.min(1, (centre - box.left) / (box.width || 1))), factor);
      } else if ("x" in last && event.touches.length === 1) {
        const x = event.touches[0].clientX;
        const span = latest.current.b - latest.current.a;
        if (Math.abs(x - last.x) > 3) moved.current = true;
        swiped.current += (last.x - x) / (box.width || 1) * span;
        touch.current = { x };
        const days = Math.trunc(swiped.current);
        if (days !== 0 && span > 0) {
          swiped.current -= days;
          panRef.current(days / span);
        }
      }
    };
    const onTouchEnd = (event: TouchEvent) => {
      touch.current = event.touches.length === 1 ? { x: event.touches[0].clientX } : undefined;
    };
    // While the pointer is over the chart, the browser's own sideways overscroll (a trackpad's
    // two-finger swipe going back in the history when the page cannot move further) is off:
    // the swipe that moves the chart does not leave the page. It is restored on leaving, so
    // the rest of the app keeps it.
    el.addEventListener("mouseenter", holdOverscroll);
    el.addEventListener("mouseleave", releaseOverscroll);
    el.addEventListener("wheel", onWheel, { passive: false });
    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchmove", onTouchMove, { passive: false });
    el.addEventListener("touchend", onTouchEnd);
    el.addEventListener("touchcancel", onTouchEnd);
    return () => {
      el.removeEventListener("mouseenter", holdOverscroll);
      el.removeEventListener("mouseleave", releaseOverscroll);
      el.removeEventListener("wheel", onWheel);
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchmove", onTouchMove);
      el.removeEventListener("touchend", onTouchEnd);
      el.removeEventListener("touchcancel", onTouchEnd);
    };
  };
  useEffect(() => {
    const el = svg.current;
    return el ? attachGestures(el) : undefined;
  });
  // A chart removed under the pointer sends no mouseleave.
  useEffect(() => releaseOverscroll, []);

  return {
    a, b, zoom, pan, preset, show, svg, attachGestures,
    zoomed: b - a < n,
    active: current.preset,
    drag: {
      onMouseDown: event => { start.current = { x: event.clientX, a: latest.current.a, b: latest.current.b }; moved.current = false; },
      onMouseMove: event => {
        const origin = start.current;
        if (!origin || event.buttons !== 1) return;
        const box = event.currentTarget.getBoundingClientRect();
        const dx = event.clientX - origin.x;
        if (Math.abs(dx) > 3) moved.current = true;
        const span = origin.b - origin.a;
        if (span >= latest.current.n) return;
        const shift = Math.round((-dx / (box.width || 1)) * span);
        const na = Math.max(0, Math.min(latest.current.n - span, origin.a + shift));
        set(na, na + span, "custom");
      },
      onMouseUp: () => { start.current = undefined; },
    },
    dragged: () => { const was = moved.current; moved.current = false; return was; },
  };
}

/** The period buttons of a chart (the screen of the old version had the same). */
export function ChartRanges({ view }: { view: ChartWindow }) {
  const t = useT();
  return <div className="feature-chart-ranges" role="group" aria-label={t("chart.range.label")}>
    {RANGES.map(r => <button key={r.label} type="button"
      className={`secondary${(r.months === null ? !view.zoomed : view.active === r.months) ? " active" : ""}`}
      aria-pressed={r.months === null ? !view.zoomed : view.active === r.months}
      onClick={() => view.preset(r.months)}>{t(r.label)}</button>)}
    <span className="muted feature-chart-zoom-hint">{t("chart.range.hint")}</span>
  </div>;
}

/**
 * The least and the greatest finite value and `include`, with a loop: spreading a long array
 * into Math.min overflows the call stack (1,000 windows × 250 days).
 */
export function extent(values: Iterable<number | null | undefined>, include: number): [number, number] {
  let [lo, hi] = [include, include];
  for (const v of values) {
    if (v === null || v === undefined || !Number.isFinite(v)) continue;
    if (v < lo) lo = v;
    if (v > hi) hi = v;
  }
  return [lo, hi];
}
