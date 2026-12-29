import { Fragment, memo, useId, useLayoutEffect, useRef, useState, type MouseEvent, type PointerEvent, type RefObject } from "react";
import { ChartRanges, extent, useChartWindow, type ChartWindow } from "./chartWindow";
import { ChartMenuPopup, LONG_PRESS_MS, LONG_PRESS_SLOP, type MenuAt, type MenuSection } from "./ChartMenu";
import { number } from "./strategyLabels";
import { keyOf, t, useT, type MessageKey } from "./i18n";
import { localeOf } from "./i18n/fmt";
import { ChartBox } from "./ChartBox";

/** The drawing width before the figure is measured (and where nothing can be measured). */
const UNMEASURED = 800;
/** Below this drawn width (px) the chart uses the phone layout. */
const NARROW = 560;
const RIGHT = 12;
/**
 * The room (px) left empty on the right of the plot when the window reaches the last day: the last value of each line is drawn on
 * into it, with its value at the edge, as a price chart shows its last close. A fixed width about a label's (user 2026-11-24:
 * first 「右端20〜25%くらいは余白」, then 「もっと狭くても良さそう…固定幅がいいのかな」), so a wide chart does not leave a wide gap.
 */
export const LAST_MARGIN_PX = 64;
/** The labels of the last values keep this far apart (px) when they would overlap. */
const LAST_LABEL_GAP = 13;

/** The last value of each drawn line (the close of the last candle for candles) and where its label sits, pushed apart so none overlaps. */
export function lastLabels(items: { key: string; day: string; value: number; y: number }[], top: number, bottom: number, gap = LAST_LABEL_GAP) {
  const sorted = [...items].sort((a, b) => a.y - b.y);
  const placed: (typeof items[number] & { at: number })[] = [];
  for (const item of sorted) {
    const prev = placed.at(-1);
    placed.push({ ...item, at: Math.max(item.y, prev ? prev.at + gap : -Infinity) });
  }
  // Pushed past the bottom: the whole stack moves up so its last label stays inside the plot.
  const over = (placed.at(-1)?.at ?? 0) - bottom;
  return over > 0 ? placed.map(p => ({ ...p, at: Math.max(top, p.at - over) })) : placed;
}
const TITLED_TOP = 22;
const BARE_TOP = 4;
/** The top of a chart under another that has a legend over its plot: room for the legend's row, so it does not run through the lines. */
const LEGEND_TOP = 16;
/** The least height (px) of the plot of a chart of a fixed height. */
const MIN_PLOT = 40;
const DATED_BOTTOM = 26;
const BARE_BOTTOM = 2;
const STRIP = 5;
/** How far (px) the sale price goes on after the step of a trade. */
const STEP_TREAD = 12;
/** The height (px) of one lane of a chart of lanes (the terms of a role). */
export const LANE_ROW = 16;
/** One term's run of days with one answer: `t` true, `f` false, `u` unknown (a day it was not decided has no cell). */
export type LaneCell = { from: string; to: string; state: "t" | "f" | "u"; label: string };
/** A lane of a chart of lanes: a row of cells along the days, told apart by `kind` (the role it is a term of). */
export type ChartLane = { label: string; kind: "condition" | "exit" | "buy" | "sell"; cells: LaneCell[]; /** The colour of the true cells (a script's `@color` or the automatic one); the role's colour when none. */ color?: string; /** What the variable of the lane says of itself (its `@comment`): the tooltip of the label. */ note?: string };
/** The bar lengths in observation market days a price chart can group its days into (1 = the daily bar). */
export const BAR_LENGTHS = [1, 2, 5, 10, 20] as const;
/** How a price chart starts: the bar length follows what is on the screen. */
export const BAR_AUTO = -1;
const AUTO = BAR_AUTO;
/** The narrowest a candle may be drawn (px) when the bar length is automatic: wide enough to tell a hollow body from a filled one. */
const MIN_CANDLE_PX = 8;
/** The widest a candle's body is drawn (px) per day of its bar. */
const CANDLE_MAX_WIDTH = 16;

/**
 * The drawing follows the figure's width in px (1 viewBox unit = 1 px), so labels and marks
 * keep their size on a phone instead of shrinking with a scaled-down 800-wide drawing. A
 * narrow figure gets a taller plot, a narrower axis column with compact numbers (万・億),
 * larger marks and a larger tap area around each mark.
 */
export function chartLayout(width: number) {
  const w = Math.max(280, Math.round(width));
  const narrow = w < NARROW;
  return {
    width: w,
    height: Math.round(Math.min(280, Math.max(narrow ? 240 : 190, w * 0.26))),
    left: narrow ? 52 : 76,
    narrow,
    markRadius: narrow ? 5 : 4,
    hitRadius: narrow ? 11 : 7,
    markRow: narrow ? 13 : 10,
  };
}

/**
 * The width in px of the element the returned ref is attached to, followed as it resizes;
 * undefined until measured (and where ResizeObserver is missing).
 */
export function useMeasuredWidth(): [RefObject<HTMLElement | null>, number | undefined] {
  const element = useRef<HTMLElement>(null);
  const [measured, setMeasured] = useState<number>();
  useLayoutEffect(() => {
    const el = element.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(entries => {
      const w = entries[0]?.contentRect.width;
      if (w) setMeasured(Math.round(w));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [element, measured];
}

export type ChartSeries = {
  label: string;
  className: string;
  points: { day: string; value: number | null }[];
  /** Joins the known values around unknown days with a faint dashed line (no value is made up). */
  bridge?: boolean;
  /** Draws bars up from 0 instead of a line. */
  bars?: boolean;
  /** The line's (or the bars') colour when the script chose one (`#rrggbb`); the class colours it otherwise. */
  color?: string;
  /**
   * With `bars`: the bars follow the bar length of the chart (a longer bar is the sum of its days, as a
   * volume's is) instead of staying one a day. A bar sums the days that have a value, and a bar with none
   * is not drawn: an unknown day is not a 0.
   */
  sums?: boolean;
  /** Writes the value of the day under the pointer after the label (a volume's: it has no candle to hold it). */
  showValue?: boolean;
  /** The days' bars (one per day), drawn as candlesticks of the length the chart's 足 menu picks; the line when "線" is picked. */
  candles?: Candle[];
  /** Kept in the legend but not drawn (struck through there): the series the reader switched off. */
  hidden?: boolean;
  /** Makes the legend entry a button that switches the series on and off. */
  onToggle?: () => void;
  /** A line that holds its value until the day it changes (a staircase: the step is on the day of the change, no slope between days). */
  step?: boolean;
  /** Drawn faint: the series the reader has chosen not to stress (still there, and still in the legend). */
  dim?: boolean;
  /** Marks on the steps of a `step` series: a triangle up (a win, blue) or down (a loss, orange) with its label, and the words 勝ち・負け beside it while few. */
  flags?: StepFlag[];
};
export type StepFlag = { day: string; up: boolean; label: string };
export type Candle = { day: string; open: number; high: number; low: number; close: number };
/**
 * `Candle`s of `total` consecutive days (`day` to `to`), of which `known` had all four prices:
 * the open of the first and the close of the last of them, the highest high and the lowest low.
 */
type Bar = Candle & { to: string; known: number; total: number };

/**
 * Groups the daily candles by `length` consecutive days of `days`, counted back from the last of
 * them: the newest bar is always whole, and a window of the series is cut at the same days wherever
 * it is zoomed or panned. The first group may be shorter. A day without all four prices stays out of
 * its group, and nothing stands in for it.
 */
export function groupCandles(days: string[], candles: Candle[], length: number): Bar[] {
  const byDay = new Map(candles.map(c => [c.day.slice(0, 10), c]));
  const bars: Bar[] = [];
  for (let end = days.length; end > 0; end -= length) {
    const group = days.slice(Math.max(0, end - length), end);
    const known = group.flatMap(d => byDay.get(d.slice(0, 10)) ?? []);
    if (!known.length) continue;
    bars.push({
      day: group[0], to: group.at(-1)!, known: known.length, total: group.length,
      open: known[0].open, close: known.at(-1)!.close,
      high: Math.max(...known.map(c => c.high)), low: Math.min(...known.map(c => c.low)),
    });
  }
  return bars.reverse();
}
/**
 * The bars that are a swing high or a swing low of `n` bars on each side: the high (low) of the bar is the
 * highest (lowest) of the `n` bars before it and the `n` after it. Of equal values the first one counts (the
 * ones after it are not marks). A bar without `n` bars on both sides is not decided and has no mark. It reads the
 * bars after the day, so it is for looking back at the chart, never for a rule that trades.
 */
export function swingPoints(bars: { high: number; low: number }[], n: number): { highs: number[]; lows: number[] } {
  const highs: number[] = [], lows: number[] = [];
  if (!Number.isInteger(n) || n < 1) return { highs, lows };
  for (let i = n; i + n < bars.length; i++) {
    let high = true, low = true;
    for (let k = i - n; k <= i + n && (high || low); k++) {
      if (k === i) continue;
      if (k < i ? bars[k].high >= bars[i].high : bars[k].high > bars[i].high) high = false;
      if (k < i ? bars[k].low <= bars[i].low : bars[k].low < bars[i].low) low = false;
    }
    if (high) highs.push(i);
    if (low) lows.push(i);
  }
  return { highs, lows };
}

/** `Bar`'s counterpart for a series of values to be added up: the sum of the known values of `total` consecutive days. */
type Sum = { day: string; to: string; known: number; total: number; value: number };

/**
 * The values of `points` added up by `length` consecutive days of `days`, cut at the same days as
 * `groupCandles` (counted back from the last day), so that a volume sits under the candle of the same days.
 * A day without a value stays out of its group, and nothing stands in for it; a group with no value is left out.
 */
export function groupSums(days: string[], points: ChartSeries["points"], length: number): Sum[] {
  const byDay = new Map(points.map(p => [p.day.slice(0, 10), p.value]));
  const sums: Sum[] = [];
  for (let end = days.length; end > 0; end -= length) {
    const group = days.slice(Math.max(0, end - length), end);
    const known = group.flatMap(d => byDay.get(d.slice(0, 10)) ?? []);
    if (!known.length) continue;
    sums.push({ day: group[0], to: group.at(-1)!, known: known.length, total: group.length, value: known.reduce((a, b) => a + b, 0) });
  }
  return sums.reverse();
}
export type ChartMark = {
  day: string; label: string;
  kind: "buy" | "sell" | "both" | "entry" | "exit" | "signal-filtered" | "signal-skipped" | "chart-filled" | "chart-hollow";
  onSelect?: () => void;
  /** A script's own mark (`chart(条件, mark = filled | hollow)`): its colour, and its row when marks of several statements fall on one day (row 0 is the lowest; the rows are stacked upward). */
  color?: string; row?: number;
};

/**
 * One sale of a trade, drawn as a band over the days held (coloured the whole height of the plot, with the buy
 * price and the sale price as lines), on the adjusted axis. A trade with a half sale has two bands on the same buy price (the second row of text is lower).
 */
export type TradeBand = {
  /** The trade the band belongs to: its bands share one buy line. */
  trade: number;
  from: string;
  to: string;
  buy: number;
  sell: number;
  /** The shade class: win or loss, darker for a bigger move. */
  className: string;
  /** Still held: filled lightly, dashed, valued at the last close. */
  open?: boolean;
  /** A sale after the end of the decisions the screen was given (they stop at a count): whether it sold part or all cannot be told, so the band stops at it (grey, no result of its own). */
  undetermined?: boolean;
  /** The line of text beside the band (0 for the first of a trade). */
  row: number;
  text: string;
  label: string;
};

/** The room between a trade's band (and its sale step) and its text (px). */
const TEXT_GAP = 7;
/** The width a line of the chart's small text takes (px): a Japanese character twice an ASCII one. */
const textPx = (text: string) => [...text].reduce((w, c) => w + (c.charCodeAt(0) > 255 ? 12 : 7), 0);

/** The one buy line of each trade: from its first day to the end of its last band. */
export function tradeLines(bands: TradeBand[]): { trade: number; from: string; to: string; buy: number }[] {
  const lines = new Map<number, { trade: number; from: string; to: string; buy: number }>();
  for (const b of bands) {
    const line = lines.get(b.trade);
    if (!line) lines.set(b.trade, { trade: b.trade, from: b.from, to: b.to, buy: b.buy });
    else if (b.to > line.to) line.to = b.to;
  }
  return [...lines.values()];
}

/** A judgement of the day rather than a trade: it sits in the row above the buys. */
/**
 * The shape of a trade's mark, told apart without colour (the user is red-green colour-blind, and blue and orange
 * already mean a win and a loss on the same chart): a buy is a filled triangle pointing up, a sale a hollow one
 * pointing down, both on one day a diamond.
 */
export function tradeGlyph(kind: ChartMark["kind"], cx: number, cy: number, r: number): string {
  const h = r * 0.9;
  return kind === "sell" ? `M${(cx - r).toFixed(1)},${(cy - h).toFixed(1)}h${(2 * r).toFixed(1)}L${cx.toFixed(1)},${(cy + h).toFixed(1)}z`
    : kind === "both" ? `M${cx.toFixed(1)},${(cy - r).toFixed(1)}L${(cx + r).toFixed(1)},${cy.toFixed(1)}L${cx.toFixed(1)},${(cy + r).toFixed(1)}L${(cx - r).toFixed(1)},${cy.toFixed(1)}z`
      : `M${cx.toFixed(1)},${(cy - h).toFixed(1)}L${(cx + r).toFixed(1)},${(cy + h).toFixed(1)}h${(-2 * r).toFixed(1)}z`;
}

/**
 * The trade marks of one row that would overlap, drawn as one (a year of 300 trades on an iPhone made the rows a
 * black band). Marks closer than `gap` px to the last one kept in their row (the sales above, the buys below) join it: it keeps its kind and its
 * day, and its label says how many more it holds. Other marks pass as they are. Zooming in spreads them again.
 */
export function thinTradeMarks(marks: ChartMark[], xOf: (day: string) => number, gap: number): { marks: ChartMark[]; joined: boolean } {
  const trade = (m: ChartMark) => m.kind === "buy" || m.kind === "sell" || m.kind === "both";
  const kept: ChartMark[] = [];
  const last: Record<"top" | "bottom", { at: number; index: number; more: number } | undefined> = { top: undefined, bottom: undefined };
  let joined = false;
  const order = marks.map((m, i) => ({ m, i, at: xOf(m.day) })).sort((a, b) => a.at - b.at || a.i - b.i);
  for (const { m, at } of order) {
    if (!trade(m)) { kept.push(m); continue; }
    const row = m.kind === "sell" ? "top" : "bottom";
    const prev = last[row];
    if (prev && at - prev.at < gap) {
      prev.more += 1;
      const first = kept[prev.index];
      const before = prev.more > 1 ? t("chart.more", { n: prev.more - 1 }) : "";
      kept[prev.index] = { ...first, label: `${before ? first.label.slice(0, -before.length) : first.label}${t("chart.more", { n: prev.more })}` };
      joined = true;
      continue;
    }
    last[row] = { at, index: kept.length, more: 0 };
    kept.push(m);
  }
  return { marks: kept, joined };
}

/** The room one word 勝ち・負け (two characters of 11px) takes beside its step flag, with a little air. */
const STEP_WORD_ROOM = 30;

const KEY: { kind: ChartMark["kind"]; text: MessageKey }[] = [
  { kind: "buy", text: keyOf("chart.key.buy") },
  { kind: "sell", text: keyOf("chart.key.sell") },
  { kind: "both", text: keyOf("chart.key.both") },
  { kind: "entry", text: keyOf("chart.key.entry") },
  { kind: "exit", text: keyOf("chart.key.exit") },
];

/** The key of the trade marks beside the chart, for the kinds the chart has (none when it has none). */
function MarkKey({ marks, joined = false }: { marks: ChartMark[]; joined?: boolean }) {
  const t = useT();
  const shown = KEY.filter(k => marks.some(m => m.kind === k.kind));
  if (!shown.length) return null;
  return <p className="strategy-mark-key" aria-label={t("chart.key.label")}>{shown.map(k => <span key={k.kind} className={`strategy-mark strategy-mark-${k.kind}`}>
    <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">{k.kind === "entry" || k.kind === "exit" ? <circle cx="6" cy="6" r="4" /> : <path d={tradeGlyph(k.kind, 6, 6, 5)} />}</svg>{t(k.text)}</span>)}
    {joined && <span className="muted strategy-mark-joined">{t("chart.key.joined")}</span>}</p>;
}

const isChartMark = (m: ChartMark) => m.kind === "chart-filled" || m.kind === "chart-hollow";
const isJudgement = (m: ChartMark) => m.kind !== "buy" && m.kind !== "sell" && m.kind !== "both" && !isChartMark(m);

/**
 * The rows of a script's marks: each statement's marks are on the row of the statements before it that also
 * have a mark on the same day (so the marks of one day stack on each other and none hides another).
 * `days` is the true days of each statement, in the order they are written.
 */
export function markRows(days: string[][]): number[][] {
  const taken = new Map<string, number>();
  return days.map(list => list.map(day => {
    const row = taken.get(day) ?? 0;
    taken.set(day, row + 1);
    return row;
  }));
}

const candleText = (c: Candle) => t("chart.candle", { open: number(c.open), high: number(c.high), low: number(c.low), close: number(c.close) });
/**
 * `groupCandles` kept for the candles and the days it was last asked for: the pointer moving over
 * the chart draws it again at each step, and the same bars let `Candles` skip the work.
 */
const grouped = new WeakMap<Candle[], { key: string; bars: Bar[] }>();
function groupedCandles(days: string[], candles: Candle[], length: number): Bar[] {
  const key = `${length}|${days[0]}|${days.at(-1)}|${days.length}`;
  const kept = grouped.get(candles);
  if (kept?.key === key) return kept.bars;
  const bars = groupCandles(days, candles, length);
  grouped.set(candles, { key, bars });
  return bars;
}

/** A bar's days: the day alone for a daily bar; the span and the days it has prices for otherwise. */
const barSpan = (b: Pick<Bar, "day" | "to" | "known" | "total">) => b.total === 1 ? b.day.slice(0, 10)
  : t(b.known < b.total ? keyOf("chart.spanKnown") : keyOf("chart.span"), { from: b.day.slice(0, 10), to: b.to.slice(0, 10), total: b.total, known: b.known });
/** A day with its weekday, as the readout writes it: 2026-11-02(月). */
const withWeekday = (day: string) => `${day.slice(0, 10)}(${new Date(Date.parse(`${day.slice(0, 10)}T00:00:00Z`)).toLocaleDateString(localeOf(), { weekday: "short", timeZone: "UTC" })})`;
/** A bar's days with their weekdays: the day alone for a daily bar; the first and last otherwise, and the days it has prices for. */
const barSpanWeekdays = (b: Pick<Bar, "day" | "to" | "known" | "total">) => b.total === 1 ? withWeekday(b.day)
  : t(b.known < b.total ? keyOf("chart.spanKnown") : keyOf("chart.span"), { from: withWeekday(b.day), to: withWeekday(b.to), total: b.total, known: b.known });
/** The days are parsed once: a chart asks the time of each of its days several times at each draw. */
const dayTimes = new Map<string, number>();
const time = (day: string) => {
  let ms = dayTimes.get(day);
  if (ms === undefined) { ms = Date.parse(`${day.slice(0, 10)}T00:00:00Z`); if (dayTimes.size > 50_000) dayTimes.clear(); dayTimes.set(day, ms); }
  return ms;
};
const axisFormats = new Map<string, Intl.NumberFormat>();
/** The formatter of an axis' numbers, by language and kind (made once). */
const axisFormat = (kind: string, options: Intl.NumberFormatOptions) => {
  const key = `${localeOf()}|${kind}`;
  let format = axisFormats.get(key);
  if (!format) { format = new Intl.NumberFormat(localeOf(), options); axisFormats.set(key, format); }
  return format;
};
/** A last value at the right edge: whole numbers from 1,000 (yen of assets, a stock's price), else 6 significant digits (150.123, 1.08523). */
export const lastText = (v: number) => (Math.abs(v) >= 1000 ? axisFormat("last-whole", { maximumFractionDigits: 0 }) : axisFormat("last-6", { maximumSignificantDigits: 6 })).format(v);
export const tick = (v: number, narrow: boolean) => (narrow && Math.abs(v) >= 10_000 ? axisFormat("tick-compact", { notation: "compact", maximumSignificantDigits: 4 }) : axisFormat("tick-5", { maximumSignificantDigits: 5 })).format(v);

/**
 * The candles of the bars inside the window, at the positions the chart's scales give. It is kept
 * apart and memoized: a chart of years of daily bars has over a thousand of them, which the pointer
 * moving over the chart must not draw again.
 */
const Candles = memo(function Candles({ bars, className, t0, t1, left, plotWidth, yTop, ySpan, lo, hi, logScale }: {
  bars: Bar[]; className: string; t0: number; t1: number; left: number; plotWidth: number; yTop: number; ySpan: number; lo: number; hi: number; logScale: boolean;
}) {
  const xAt = (ms: number) => left + ((ms - t0) / (t1 - t0)) * plotWidth;
  const y = (v: number) => yTop + (1 - ((logScale ? Math.log10(v) : v) - lo) / (hi - lo)) * ySpan;
  return <g className={`strategy-candles ${className}`}>{bars.filter(b => time(b.to) >= t0 && time(b.day) <= t1).map(c => {
    const [top, bottom] = [y(Math.max(c.open, c.close)), y(Math.min(c.open, c.close))];
    // A bar of several days stands at the middle of its span; its body is clear of the next bar's.
    const centre = xAt((time(c.day) + time(c.to)) / 2);
    const width = Math.min(CANDLE_MAX_WIDTH * c.total, Math.max(1, (plotWidth * (time(c.to) - time(c.day) + 86_400_000) / (t1 - t0)) * 0.7));
    // A rise is hollow and a fall filled: told by the shape, not by colour.
    return <g key={c.day} className={c.close >= c.open ? "strategy-candle-up" : "strategy-candle-down"}>
      <line x1={centre} x2={centre} y1={y(c.high)} y2={top} />
      <line x1={centre} x2={centre} y1={bottom} y2={y(c.low)} />
      <rect x={centre - width / 2} y={top} width={width} height={Math.max(bottom - top, 1)} />
      <title>{`${barSpan(c)} ${candleText(c)}`}</title>
    </g>;
  })}</g>;
});

/**
 * A line chart over calendar days with a fixed horizontal domain (the requested period
 * while a stream grows, so the axis does not move). Unknown values break the line; nothing
 * is filled in: a value alone between unknown days shows as a dot, and a series may ask for a
 * dashed bridge over the unknown days. Marks sit along the bottom (sells along the top) and can be selected.
 */
export function TimeChart({ title, from, to, series: allSeries, marks = [], guides = [], events = [], bands = [], trades = [], lanes, onSelectDay, yRange, yMin, yMax, hlines = [], linked, ranges, height, attach, sharedHover, logScale, barState, menu, between, swing }: {
  title: string;
  from: string;
  to: string;
  series: ChartSeries[];
  marks?: ChartMark[];
  /** Days drawn as dashed vertical lines (e.g. the period's ends). */
  guides?: string[];
  /** Days drawn as labelled vertical lines with a flag at the top (e.g. split days). */
  events?: { day: string; label: string }[];
  /** Spans shaded behind the lines (e.g. holding periods), both ends inclusive; a `strip` is a thin one along the bottom of the lines, told from the others by its shape. */
  bands?: { from: string; to: string; label: string; className?: string; strip?: boolean; /** A script's band (`chart(condition)`): its colour. */ color?: string }[];
  /** Trades drawn as bands over the days held, with the buy and sale prices as lines (price charts only: the values are on the chart's axis). */
  trades?: TradeBand[];
  /** A chart of lanes instead of lines: one row per lane inside the plot (the series only give the days), the height follows the lanes. */
  lanes?: ChartLane[];
  onSelectDay?: (day: string) => void;
  /** A fixed vertical axis (e.g. 0..1 for a score) instead of one fitted to the values. */
  yRange?: [number, number];
  /** One end of the vertical axis fixed (a script's `ymin` / `ymax`); the other end follows the values. */
  yMin?: number;
  yMax?: number;
  /** Values drawn as dashed horizontal lines across the plot (a script's `hline`); they are inside the axis. */
  hlines?: number[];
  /**
   * The window of another chart over the same days: this chart zooms and pans with it and
   * leaves the period buttons to that chart.
   */
  linked?: ChartWindow;
  /** Whether the period buttons show (default: only when the chart has its own window). */
  ranges?: boolean;
  /** The drawing's height in px instead of the one fitted to the width (a low chart under another). */
  height?: number;
  /** Where the chart sits in a stack with no gaps: only the first has the title, only the last the dates. */
  attach?: "first" | "middle" | "last";
  /** The day under the pointer, shared with the other charts of a stack: each draws its cursor and values there. */
  sharedHover?: { day: string | undefined; set: (day: string | undefined) => void };
  /** A logarithmic vertical axis, for values far apart (a volume's spikes): a value of 0 or less is not drawn. */
  logScale?: boolean;
  /**
   * The bar length held by the caller, so that a chart without candles (a volume under them) follows the price chart's
   * buttons: pass the same state to both. Without it the chart keeps its own.
   */
  barState?: { value: number; set: (length: number) => void };
  /**
   * The chart's own menu (switches and choices for what it shows), opened by the 表示 button, a right click or a long press on this chart.
   * A chart with candles has the 足 choice in it as well.
   */
  menu?: MenuSection[];
  /**
   * The space between two of the series (by label) shaded: blue where the first is above the second, orange where below
   * (the second is read as the line that holds, so a `step` series is the one that holds its value between days).
   */
  between?: { a: string; b: string };
  /**
   * Swing highs and lows of this many bars on each side (the bar length the chart shows): a mark above the bar of a swing high and
   * below the bar of a swing low, hollow and without colour (they are known only afterwards). Only with candles.
   */
  swing?: number;
}) {
  const t = useT();
  const series = allSeries.filter(s => !s.hidden);
  const [ownHover, setOwnHover] = useState<string>();
  const hover = sharedHover ? sharedHover.day : ownHover;
  const setHover = sharedHover ? sharedHover.set : setOwnHover;
  const titled = attach === undefined || attach === "first";
  const dated = attach === undefined || attach === "last";
  // A legend over the plot of an attached chart takes the rows it really needs: it wraps when the width is narrow.
  const legend = useRef<HTMLDivElement>(null);
  const [legendPx, setLegendPx] = useState(0);
  useLayoutEffect(() => {
    const el = legend.current;
    if (!el) return;
    const read = () => setLegendPx(Math.ceil(el.getBoundingClientRect().height));
    read();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(read);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const TOP = titled ? TITLED_TOP : !lanes && allSeries.some(s => s.label) ? Math.max(LEGEND_TOP, legendPx + 4) : BARE_TOP;
  const BOTTOM = dated ? DATED_BOTTOM : BARE_BOTTOM;
  const [figure, measured] = useMeasuredWidth();
  const { width: WIDTH, height: fitted, left: LEFT, narrow, markRadius, hitRadius, markRow } = chartLayout(measured ?? UNMEASURED);
  // A fixed height still leaves the plot MIN_PLOT px under a legend that wraps: the chart grows by the rows the legend took.
  const HEIGHT = lanes ? TOP + BOTTOM + lanes.length * LANE_ROW : Math.max(height ?? fitted, height === undefined ? 0 : TOP + BOTTOM + MIN_PLOT);
  const clip = useId();
  const days = [...new Set(series.flatMap(s => s.points.map(p => p.day.slice(0, 10))))].sort();
  // Zoom and pan act on the days the series has; the domain is the requested period while all show.
  const own = useChartWindow(days);
  const view = linked ?? own;
  const linkedSvg = useRef<SVGSVGElement | null>(null);
  useLayoutEffect(() => {
    const el = linkedSvg.current;
    return linked && el ? linked.attachGestures(el) : undefined;
  });
  const [vf, vt] = view.zoomed ? [days[view.a], days[view.b - 1]] : [from, to];
  const [ownBarChoice, setOwnBarChoice] = useState<number>(AUTO);
  const barChoice = barState ? barState.value : ownBarChoice;
  const setBarChoice = barState ? barState.set : setOwnBarChoice;
  const hasCandles = series.some(s => s.candles);
  const [menuAt, setMenuAt] = useState<MenuAt>();
  const hold = useRef<{ timer: number; x: number; y: number } | undefined>(undefined);
  const held = useRef(false);
  // Half a day on each side, so the first and last candles are not cut by the plot's edge.
  // Charts over the same days keep the same edge (whatever the price chart draws), so their days stay in line.
  const edge = linked || hasCandles ? 43_200_000 : 0;
  const t0 = time(vf) - edge;
  // The window that reaches the last day leaves LAST_MARGIN_PX on the right of the plot for the last values (at most a third of a
  // narrow plot); one zoomed into the past does not.
  const atEnd = !view.zoomed || vt === days.at(-1);
  const t1raw = Math.max(time(vt), time(vf) + 86_400_000) + edge;
  const plotWidth = WIDTH - LEFT - RIGHT;
  const margin = Math.min(LAST_MARGIN_PX, plotWidth / 3);
  const t1 = atEnd ? t1raw + (t1raw - t0) * (margin / (plotWidth - margin)) : t1raw;
  const x = (day: string) => LEFT + ((time(day) - t0) / (t1 - t0)) * (WIDTH - LEFT - RIGHT);
  // Automatic: the shortest bar that keeps a candle wide enough for the days on the screen.
  const onScreen = days.filter(d => time(d) >= t0 && time(d) <= t1).length;
  const fits = Math.max(1, Math.floor((WIDTH - LEFT - RIGHT) / MIN_CANDLE_PX));
  const autoLength = BAR_LENGTHS.find(n => onScreen / n <= fits) ?? BAR_LENGTHS.at(-1)!;
  const barLength = barChoice === AUTO ? autoLength : barChoice;
  // The bars that touch the window: one cut by its edge is drawn whole and clipped by the plot.
  const candlesOf = (s: ChartSeries) => barLength > 0 && s.candles
    ? groupedCandles(days, s.candles, barLength).filter(b => time(b.to) >= t0 && time(b.day) <= t1) : undefined;
  // A series of sums follows the bar length when it is longer than a day.
  const summed = (s: ChartSeries) => s.bars && s.sums && barLength > 1 ? groupSums(days, s.points, barLength) : undefined;
  const sumsOf = (s: ChartSeries) => summed(s)?.filter(b => time(b.to) >= t0 && time(b.day) <= t1);
  const known = series.flatMap(s => [
    ...(summed(s) ? (sumsOf(s) ?? []).map(b => b.value) : s.points.filter(p => time(p.day) >= t0 && time(p.day) <= t1).map(p => p.value)),
    ...(candlesOf(s) ?? []).flatMap(c => [c.low, c.high]),
    ...trades.filter(b => time(b.to) >= t0 && time(b.from) <= t1).flatMap(b => [b.buy, b.sell]),
    ...hlines,
  ]).filter((v): v is number => v !== null && Number.isFinite(v) && (!logScale || v > 0)).map(v => logScale ? Math.log10(v) : v);
  let [lo, hi] = yRange ?? (known.length ? extent(known, known[0]) : [0, 1]);
  const fixedLo = yMin !== undefined && (!logScale || yMin > 0), fixedHi = yMax !== undefined && (!logScale || yMax > 0);
  if (fixedLo) lo = logScale ? Math.log10(yMin!) : yMin!;
  if (fixedHi) hi = logScale ? Math.log10(yMax!) : yMax!;
  if (lo === hi) { lo -= Math.abs(lo) * 0.01 || 1; hi += Math.abs(hi) * 0.01 || 1; }
  const barred = series.some(s => s.bars) && !logScale;
  // Bars stand on 0: below it too when a value is negative (a histogram around its zero line).
  if (barred) { lo = Math.min(0, lo); hi = Math.max(0, hi); }
  const pad = yRange ? 0 : (hi - lo) * 0.06;
  const belowZero = barred && lo < 0;
  [lo, hi] = [fixedLo || (barred && !belowZero) ? lo : lo - pad, fixedHi ? hi : hi + pad];
  // Marks get their own lanes clear of the lines, so a line near its low or high does not run
  // through them. Sells sit above and the rest below: the position tells them apart without colour.
  const coreMarks = marks.filter(m => !isChartMark(m));
  const judged = coreMarks.some(m => isJudgement(m));
  const markBase = coreMarks.some(m => m.kind !== "sell") ? 2 * markRadius + 4 + (judged ? markRow : 0) : 0;
  // A script's marks stack above them, one row per statement that has a mark on the same day.
  const chartRows = marks.reduce((n, m) => isChartMark(m) ? Math.max(n, (m.row ?? 0) + 1) : n, 0);
  const chartRowPx = 2 * markRadius + 2;
  const lane = markBase + (chartRows ? 2 + chartRows * chartRowPx : 0);
  const upper = marks.some(m => m.kind === "sell") ? 2 * markRadius + 4 : 0;
  const yOnAxis = (t: number) => TOP + upper + (1 - (t - lo) / (hi - lo)) * (HEIGHT - TOP - BOTTOM - lane - upper);
  const y = (v: number) => yOnAxis(logScale ? Math.log10(v) : v);
  const path = (points: ChartSeries["points"], step = false) => {
    let d = "";
    let open = false;
    let held: number | undefined;
    points.forEach((p, i) => {
      if (p.value === null) { open = false; held = undefined; return; }
      // A step holds the last value up to the day of the change, then rises or falls on that day.
      if (step && open && held !== undefined && held !== p.value) d += `L${x(p.day).toFixed(1)},${y(held).toFixed(1)}`;
      held = p.value;
      d += `${open ? "L" : "M"}${x(p.day).toFixed(1)},${y(p.value).toFixed(1)}`;
      // A value alone between unknown days has no line to be on: a zero-length line with a round cap is its dot.
      if (!open && (points[i + 1]?.value ?? null) === null) d += "l0,0";
      open = true;
    });
    return d;
  };
  const bridges = (points: ChartSeries["points"]) => {
    let d = "";
    let last: ChartSeries["points"][number] | undefined;
    points.forEach((p, i) => {
      if (p.value === null) return;
      if (last && points[i - 1].value === null) d += `M${x(last.day).toFixed(1)},${y(last.value!).toFixed(1)}L${x(p.day).toFixed(1)},${y(p.value).toFixed(1)}`;
      last = p;
    });
    return d;
  };
  const bars = (points: ChartSeries["points"]) => points.filter(p => p.value !== null && (!logScale || p.value > 0))
    .map(p => `M${x(p.day).toFixed(1)},${(logScale ? yOnAxis(lo) : y(0)).toFixed(1)}V${y(p.value!).toFixed(1)}`).join("");
  const dayPx = ((WIDTH - LEFT - RIGHT) * 86_400_000) / (t1 - t0);
  // A trade's text goes above the prices under it for a win and below them for a loss, so it does not sit on the
  // candles (or the lines) the days after the sale: the highest high (lowest low) the text's width covers, a bar's width either side.
  const priced = series.filter(s => !s.dim && !s.bars && !sumsOf(s));
  const tradeTextY = (b: TradeBand, [from, to]: [number, number]) => {
    const up = b.sell >= b.buy;
    let far = b.sell;
    const reach = Math.max(dayPx * Math.max(barLength, 1), 2);
    const near = (day: string) => { const px = x(day); return px >= from - reach && px <= to + reach; };
    for (const s of priced) {
      if (barLength > 0 && s.candles) { for (const c of s.candles) if (near(c.day)) far = up ? Math.max(far, c.high) : Math.min(far, c.low); }
      else for (const q of s.points) if (q.value !== null && Number.isFinite(q.value) && (!logScale || q.value > 0) && near(q.day)) far = up ? Math.max(far, q.value) : Math.min(far, q.value);
    }
    const top = TOP + upper + 10, bottom = HEIGHT - BOTTOM - lane - 3;
    const at = up ? Math.min(y(b.sell), y(far)) - 7 - b.row * 13 : Math.max(y(b.sell), y(far)) + 14 + b.row * 13;
    return Math.min(Math.max(at, top), bottom);
  };
  const barWidth = Math.max(1, ((WIDTH - LEFT - RIGHT) / Math.max(1, view.b - view.a)) * 0.7);
  /** A finger has no hover: touching (or sliding along) the chart picks the day, and the readout keeps it after the finger lifts. */
  const touchHover = (event: PointerEvent<SVGSVGElement>) => { if (event.pointerType !== "mouse") setHover(dayAt(event)); };
  const dayAt = (event: MouseEvent<SVGSVGElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    const px = ((event.clientX - box.left) / (box.width || WIDTH)) * WIDTH;
    const at = t0 + ((px - LEFT) / (WIDTH - LEFT - RIGHT)) * (t1 - t0);
    let best: string | undefined;
    for (const d of days) if (best === undefined || Math.abs(time(d) - at) < Math.abs(time(best) - at)) best = d;
    return best;
  };
  const barWord = (n: number) => n === 0 ? t("chart.bar.line") : n === 1 ? t("chart.bar.day") : t("chart.bar.days", { n });
  const barName = barChoice === AUTO ? t("chart.bar.autoColon", { bar: barWord(autoLength) }) : barWord(barChoice);
  const sections: MenuSection[] = [
    ...(hasCandles ? [{ heading: t("chart.bar.heading"), items: [AUTO, 0, ...BAR_LENGTHS].map(n => ({
      label: n === AUTO ? t("chart.bar.auto", { bar: barWord(autoLength) }) : barWord(n),
      checked: barChoice === n, kind: "radio" as const, onSelect: () => setBarChoice(n),
    })) }] : []),
    ...(menu ?? []),
  ];
  const openAt = (element: Element, clientX: number, clientY: number) => {
    const box = element.closest("figure")?.getBoundingClientRect();
    setMenuAt({ x: clientX - (box?.left ?? 0), y: clientY - (box?.top ?? 0) });
  };
  const stopHold = () => { if (hold.current) window.clearTimeout(hold.current.timer); hold.current = undefined; };
  const menued = sections.length > 0;
  const showRanges = days.length > 1 && (ranges ?? !linked);
  const trigger = menued && <button type="button" className="secondary strategy-chart-menu-button" aria-haspopup="true" aria-expanded={menuAt !== undefined}
    onClick={event => { const box = event.currentTarget.getBoundingClientRect(); openAt(event.currentTarget, box.left, box.bottom + 2); }}>
    {t("chart.menu.button")}{hasCandles ? t("chart.menu.bar", { bar: barName }) : ""} ▾</button>;
  // One mark per mark's width in each row; the gap is the mark's width and a pixel.
  const thinned = thinTradeMarks(marks, x, 2 * (markRadius + 1) + 1);
  const markY = (m: ChartMark) => m.kind === "sell" ? TOP + markRadius + 2
    : isChartMark(m) ? HEIGHT - BOTTOM - markBase - markRadius - 2 - (m.row ?? 0) * chartRowPx
      : HEIGHT - BOTTOM - markRadius - 2 - (isJudgement(m) ? markRow : 0);
  return <figure className={`strategy-chart${narrow ? " strategy-chart-narrow" : ""}${attach ? " strategy-chart-attached" : ""}${menued ? " strategy-chart-menued" : ""}`} ref={figure}>
    {showRanges ? <div className="strategy-chart-toolbar"><ChartRanges view={view} />{trigger}</div> : trigger && <div className="strategy-chart-menu-corner">{trigger}</div>}
    {menuAt && <ChartMenuPopup title={t("chart.menu.title", { title })} sections={sections} at={menuAt} onClose={() => setMenuAt(undefined)} />}
    <div className="feature-chart-legend" ref={legend} aria-live="polite" style={attach && !titled ? { left: LEFT + 4 } : undefined}>
      {/* The legend's lines do not follow the pointer: values under it made it wrap to two lines and back (user 2026-11-04: OHLV is needed: only a volume's value and the candle's, which has a line of its own below). */}
      {!lanes && allSeries.map((s, k) => <Fragment key={`${k}:${s.label}`}><span className={s.hidden ? "strategy-legend-off" : s.dim ? "strategy-legend-dim" : undefined}>
        {s.onToggle
          ? <button type="button" className="strategy-legend-toggle" aria-pressed={!s.hidden} title={s.hidden ? t("chart.legend.show") : t("chart.legend.hide")} onClick={s.onToggle}><i className={`strategy-swatch ${s.className}`} style={s.color ? { color: s.color } : undefined} /> {s.label}</button>
          : <><i className={`strategy-swatch ${s.className}`} style={s.color ? { color: s.color } : undefined} /> {s.label}</>}
        {s.showValue && hover && <strong> {(() => {
          const grouped = summed(s)?.find(b => b.day.slice(0, 10) <= hover && hover <= b.to.slice(0, 10));
          if (grouped) return t("chart.sum", { value: number(grouped.value), span: barSpan(grouped) });
          const p = s.points.find(q => q.day.slice(0, 10) === hover);
          return p ? number(p.value) : "—";
        })()}</strong>}</span>
        {/* Beside the entry, not in it: a faint series' entry is drawn faint, and the marks' colours went off on the dark page. */}
          {s.step && !s.hidden && s.flags?.length ? <span className="strategy-step-legend">
          {/* The step flags as drawn on the plot: a filled triangle up for a win, a hollow one down for a loss. */}
          <svg className="strategy-step-flag-up" viewBox="0 0 10 8" width="10" height="8" aria-hidden="true"><path d="M5,0 l-4,7 h8 z" /></svg>{t("chart.win.legend")}
          <svg className="strategy-step-flag-down" viewBox="0 0 10 8" width="10" height="8" aria-hidden="true"><path d="M5,8 l-4,-7 h8 z" /></svg>{t("chart.loss.legend")}
        </span> : null}
      </Fragment>)}
    </div>
    {hasCandles && <div className="strategy-chart-readout">{(() => {
      const withCandles = series.find(s => s.candles);
      const bar = hover === undefined || !withCandles?.candles ? undefined
        : groupedCandles(days, withCandles.candles, barLength > 0 ? barLength : 1).find(c => c.day.slice(0, 10) <= hover && hover <= c.to.slice(0, 10));
      return bar ? `${barSpanWeekdays(bar)} ${candleText(bar)}` : t("chart.readout.hint");
    })()}</div>}
    <ChartBox>
    <svg ref={linked ? linkedSvg : view.svg} viewBox={`0 0 ${WIDTH} ${HEIGHT}`} role="img" aria-label={t("chart.aria", { title, from, to })}
      data-axis-band={dated ? DATED_BOTTOM : undefined} data-narrow={narrow ? "" : undefined}
      onPointerDown={touchHover} onPointerMove={touchHover}
      onMouseDown={view.drag.onMouseDown} onMouseUp={view.drag.onMouseUp}
      onMouseMove={event => { view.drag.onMouseMove(event); setHover(dayAt(event)); }} onMouseLeave={() => { view.drag.onMouseUp(); setHover(undefined); }}
      onContextMenu={menued ? event => { event.preventDefault(); stopHold(); openAt(event.currentTarget, event.clientX, event.clientY); } : undefined}
      onTouchStart={menued ? event => {
        stopHold();
        if (event.touches.length !== 1) return;
        const { clientX, clientY } = event.touches[0];
        const target = event.currentTarget;
        // A finger held still opens this chart's menu: a touch screen has no right click.
        hold.current = { x: clientX, y: clientY, timer: window.setTimeout(() => {
          hold.current = undefined;
          held.current = true;
          window.setTimeout(() => { held.current = false; }, 800);
          openAt(target, clientX, clientY);
        }, LONG_PRESS_MS) };
      } : undefined}
      onTouchMove={menued ? event => {
        const p = hold.current;
        const t = event.touches[0];
        if (p && (event.touches.length !== 1 || Math.hypot(t.clientX - p.x, t.clientY - p.y) > LONG_PRESS_SLOP)) stopHold();
      } : undefined}
      onTouchEnd={menued ? stopHold : undefined} onTouchCancel={menued ? stopHold : undefined}
      onClick={event => { if (held.current) { held.current = false; return; } if (view.dragged()) return; const d = dayAt(event); if (d) onSelectDay?.(d); }}>
      <defs><clipPath id={clip}><rect x={LEFT} y={0} width={WIDTH - LEFT - RIGHT} height={HEIGHT} /></clipPath></defs>
      {titled && <text x={LEFT} y={12} className="feature-chart-title">{title}</text>}
      {!lanes && [barred && !belowZero ? lo : lo + pad, (lo + hi) / 2, hi - pad].map(t => <g key={t}>
        <line x1={LEFT} x2={WIDTH - RIGHT} y1={yOnAxis(t)} y2={yOnAxis(t)} className="feature-chart-grid" />
        <text x={LEFT - 6} y={yOnAxis(t) + 4} textAnchor="end" className="feature-chart-tick">{tick(logScale ? 10 ** t : t, narrow)}</text>
      </g>)}
      {belowZero && hi > 0 && <line x1={LEFT} x2={WIDTH - RIGHT} y1={yOnAxis(0)} y2={yOnAxis(0)} className="strategy-chart-zero"><title>0</title></line>}
      <g clipPath={`url(#${clip})`}>
      {bands.map(b => <rect key={`${b.className ?? ""}${b.from}-${b.to}`} className={`strategy-chart-band ${b.strip ? "strategy-chart-band-strip" : ""} ${b.className ?? ""}`.trim()} style={b.color ? { fill: b.color } : undefined} x={x(b.from)} y={b.strip ? HEIGHT - BOTTOM - lane - STRIP : TOP}
        width={Math.max(x(b.to) - x(b.from), 2)} height={b.strip ? STRIP : HEIGHT - TOP - BOTTOM}><title>{b.label}</title></rect>)}
      {lanes?.map((lane, k) => <g key={`${lane.kind}-${k}`} className="strategy-lane">
        <rect className="strategy-lane-ground" x={LEFT} y={TOP + k * LANE_ROW + 1} width={WIDTH - LEFT - RIGHT} height={LANE_ROW - 2} />
        {lane.cells.map(c => <rect key={`${c.state}${c.from}`} className={`strategy-lane-cell strategy-lane-${lane.kind}-${c.state}`} style={lane.color && c.state === "t" ? { fill: lane.color } : undefined} x={x(c.from) - dayPx / 2} y={TOP + k * LANE_ROW + 1}
          width={Math.max(x(c.to) - x(c.from) + dayPx, 2)} height={LANE_ROW - 2}><title>{c.label}</title></rect>)}
        <text className="strategy-lane-label" x={LEFT + 4} y={TOP + k * LANE_ROW + LANE_ROW - 4}>{lane.label}{lane.note && <title>{lane.note}</title>}</text>
      </g>)}
      {/* The colour runs the whole height of the plot over the days held; the buy and sell lines say the prices. */}
      {trades.map((b, i) => <rect key={`fill-${i}`} className={`strategy-trade-fill ${b.className}${b.open ? " strategy-trade-open" : ""}`} x={x(b.from)} y={TOP}
        width={Math.max(x(b.to) - x(b.from), 2)} height={HEIGHT - TOP - BOTTOM}><title>{b.label}</title></rect>)}
      {hlines.filter(v => Number.isFinite(v) && (!logScale || v > 0)).map(v => <line key={`hline-${v}`} x1={LEFT} x2={WIDTH - RIGHT} y1={y(v)} y2={y(v)} className="strategy-chart-hline"><title>{v}</title></line>)}
      {guides.map(g => <line key={g} x1={x(g)} x2={x(g)} y1={TOP} y2={HEIGHT - BOTTOM} className="strategy-chart-guide" />)}
      {events.map(e => <g key={e.day} className="strategy-chart-event" role="img" aria-label={e.label}>
        <line x1={x(e.day)} x2={x(e.day)} y1={TOP} y2={HEIGHT - BOTTOM} />
        <path d={`M${x(e.day).toFixed(1)},${TOP} l6,-4 l-6,-4 z`} /><title>{e.label}</title>
      </g>)}
      {between && (() => {
        const a = series.find(s => s.label === between.a), b = series.find(s => s.label === between.b);
        if (!a || !b) return null;
        const at = new Map(b.points.map(q => [q.day, q.value]));
        const both = a.points.filter(p => p.value !== null && at.get(p.day) !== null && at.get(p.day) !== undefined);
        const faint = a.dim || b.dim;
        const fmt = (pts: number[][]) => pts.map(([px, py]) => `${px.toFixed(1)},${py.toFixed(1)}`).join(" ");
        return <g className={`strategy-between${faint ? " strategy-between-dim" : ""}`}>{both.slice(0, -1).flatMap((p, i) => {
          const q = both[i + 1];
          const held = at.get(p.day)!, next = at.get(q.day)!;
          // The second line holds its value to the day of the change when it is a step.
          const bEnd = b.step ? held : next;
          const d0 = p.value! - held, d1 = q.value! - bEnd;
          const [xp, xq] = [x(p.day), x(q.day)];
          const shape = (key: string, up: boolean, pts: number[][]) => <polygon key={key} points={fmt(pts)} className={up ? "strategy-between-up" : "strategy-between-down"} />;
          // The lines cross inside the days: each side of the crossing has its own colour, not one for the whole span.
          if ((d0 > 0 && d1 < 0) || (d0 < 0 && d1 > 0)) {
            const t = d0 / (d0 - d1);
            const cross = [xp + (xq - xp) * t, y(held + (bEnd - held) * t)];
            return [shape(`${p.day}a`, d0 > 0, [[xp, y(p.value!)], cross, [xp, y(held)]]), shape(`${p.day}b`, d1 > 0, [cross, [xq, y(q.value!)], [xq, y(bEnd)]])];
          }
          return [shape(p.day, d0 + d1 >= 0, [[xp, y(p.value!)], [xq, y(q.value!)], [xq, y(bEnd)], [xp, y(held)]])];
        })}</g>;
      })()}
      {series.filter(s => s.bridge && !(barLength > 0 && s.candles)).map((s, k) => <path key={`${k}:${s.label}`} d={bridges(s.points)} className={`strategy-line ${s.className} strategy-line-bridge`} />)}
      {series.map((s, k) => {
        if (barLength > 0 && s.candles) return <Candles key={`${k}:${s.label}`} className={s.className} bars={groupedCandles(days, s.candles, barLength)}
          t0={t0} t1={t1} left={LEFT} plotWidth={WIDTH - LEFT - RIGHT} yTop={TOP + upper} ySpan={HEIGHT - TOP - BOTTOM - lane - upper} lo={lo} hi={hi} logScale={Boolean(logScale)} />;
        const sums = sumsOf(s);
        if (sums) return <g key={`${k}:${s.label}`} className={`strategy-sum-bars ${s.className}`}>{sums.map(b => {
          // A bar of several days stands at the middle of its span, as a candle does.
          const centre = LEFT + (((time(b.day) + time(b.to)) / 2 - t0) / (t1 - t0)) * (WIDTH - LEFT - RIGHT);
          const width = Math.min(CANDLE_MAX_WIDTH * b.total, Math.max(1, ((WIDTH - LEFT - RIGHT) * (time(b.to) - time(b.day) + 86_400_000) / (t1 - t0)) * 0.7));
          const top = logScale ? yOnAxis(lo) : y(0);
          const bottom = y(b.value);
          return <rect key={b.day} x={centre - width / 2} y={Math.min(top, bottom)} width={width} height={Math.max(Math.abs(top - bottom), 0)}>
            <title>{`${barSpan(b)} ${number(b.value)}`}</title></rect>;
        })}</g>;
        return s.bars
          ? <path key={`${k}:${s.label}`} d={bars(s.points)} className={`strategy-bars ${s.className}`} style={{ strokeWidth: barWidth, ...(s.color ? { stroke: s.color } : {}) }} />
          : <path key={`${k}:${s.label}`} d={path(s.points, s.step)} className={`strategy-line ${s.className}${s.dim ? " strategy-line-dim" : ""}`} style={s.color ? { stroke: s.color } : undefined} />;
      })}
      {series.filter(s => s.step && s.flags?.length).map(s => {
        const shown = s.flags!.filter(f => time(f.day) >= t0 && time(f.day) <= t1);
        const placed = shown.flatMap(f => {
          const at = s.points.find(q => q.day === f.day)?.value;
          return at === undefined || at === null ? [] : [{ f, cx: x(f.day), cy: y(at) }];
        });
        // The words go only while few, and only on a flag with room beside it: a word that would touch another's is left out.
        const crowded = (p: typeof placed[number]) => placed.some(o => o !== p && o.f.up === p.f.up && Math.abs(o.cx - p.cx) < STEP_WORD_ROOM && Math.abs(o.cy - p.cy) < 14);
        const words = placed.length <= 12;
        return <g key={`flags:${s.label}`} className={`strategy-step-flags${s.dim ? " strategy-step-flags-dim" : ""}`}>{placed.map(p => {
          const { f, cx, cy } = p;
          const edgeNear = cx + 34 > WIDTH - RIGHT;
          return <g key={f.day} className={f.up ? "strategy-step-flag-up" : "strategy-step-flag-down"}>
            {/* The point of the triangle is the way the step went: up for a win, down for a loss. */}
            <path d={f.up ? `M${cx.toFixed(1)},${(cy - 11).toFixed(1)} l-4,7 h8 z` : `M${cx.toFixed(1)},${(cy + 11).toFixed(1)} l-4,-7 h8 z`} />
            {words && !crowded(p) && <text x={edgeNear ? cx - 6 : cx + 6} y={f.up ? cy - 5 : cy + 15} textAnchor={edgeNear ? "end" : "start"}>{f.up ? t("chart.win.word") : t("chart.loss.word")}</text>}
            <title>{f.label}</title>
          </g>;
        })}</g>;
      })}
      {tradeLines(trades).map(t => <line key={`buy-${t.trade}`} className="strategy-trade-buy-line" x1={x(t.from)} x2={x(t.to)} y1={y(t.buy)} y2={y(t.buy)} />)}
      {trades.map((b, i) => {
        // The text sits right of the band's end, or inside it when that would pass the plot's edge; the second row of a trade is lower.
        const edge = WIDTH - RIGHT;
        const beyond = x(b.to) + TEXT_GAP + textPx(b.text) > edge;
        const textY = tradeTextY(b, beyond ? [x(b.to) - TEXT_GAP - textPx(b.text), x(b.to) - TEXT_GAP] : [x(b.to) + TEXT_GAP, x(b.to) + TEXT_GAP + textPx(b.text)]);
        return <g key={`sell-${i}`} className={`strategy-trade-sell ${b.className}${b.open ? " strategy-trade-open" : ""}`}>
          {/* The buy price runs along to the day of the sale (the buy line); there it steps to the sale price (a rise for a win, a fall for a loss) and the sale price goes on a short way. */}
          <path className="strategy-trade-step" d={`M${x(b.to).toFixed(1)},${y(b.buy).toFixed(1)}V${y(b.sell).toFixed(1)}h${Math.max(0, Math.min(STEP_TREAD, WIDTH - RIGHT - x(b.to))).toFixed(1)}`} />
          <text x={beyond ? x(b.to) - TEXT_GAP : x(b.to) + TEXT_GAP} y={textY} textAnchor={beyond ? "end" : "start"}>{b.text}<title>{b.label}</title></text>
        </g>;
      })}
      {swing && barLength > 0 && (() => {
        const withBars = series.find(c => c.candles);
        if (!withBars) return null;
        const all = groupedCandles(days, withBars.candles!, barLength);
        const { highs, lows } = swingPoints(all, swing);
        const r = Math.max(3, markRadius - 1), gap = 3;
        const inside = (b: Bar) => time(b.to) >= t0 && time(b.day) <= t1;
        const at = (b: Bar) => LEFT + (((time(b.day) + time(b.to)) / 2 - t0) / (t1 - t0)) * (WIDTH - LEFT - RIGHT);
        const span = swing * barLength;
        return <g className="strategy-swing">
          {highs.map(i => all[i]).filter(inside).map(b => <path key={`h${b.day}`} className="strategy-swing-high"
            d={`M${(at(b) - r).toFixed(1)},${(y(b.high) - gap - 1.6 * r).toFixed(1)}h${2 * r}l${-r},${(1.6 * r).toFixed(1)}z`}><title>{t("chart.swing.high", { swing, span, range: barSpan(b), value: b.high })}</title></path>)}
          {lows.map(i => all[i]).filter(inside).map(b => <path key={`l${b.day}`} className="strategy-swing-low"
            d={`M${(at(b) - r).toFixed(1)},${(y(b.low) + gap + 1.6 * r).toFixed(1)}h${2 * r}l${-r},${(-1.6 * r).toFixed(1)}z`}><title>{t("chart.swing.low", { swing, span, range: barSpan(b), value: b.low })}</title></path>)}
        </g>;
      })()}
      {thinned.marks.map((m, i) => <g key={`${m.day}-${m.kind}-${i}`} className={`strategy-mark strategy-mark-${m.kind}`}
        role={m.onSelect ? "button" : undefined} tabIndex={m.onSelect ? 0 : undefined} aria-label={m.onSelect ? m.label : undefined}
        onClick={event => { event.stopPropagation(); if (!view.dragged()) m.onSelect?.(); }}
        onKeyDown={event => { if (m.onSelect && (event.key === "Enter" || event.key === " ")) { event.preventDefault(); m.onSelect(); } }}>
        {m.onSelect && <circle className="strategy-mark-hit" cx={x(m.day)} cy={markY(m)} r={hitRadius} />}
        {m.kind === "signal-filtered"
          ? <path d={`M${x(m.day) - markRadius + 1},${markY(m) - markRadius + 1}l${2 * markRadius - 2},${2 * markRadius - 2}m0,${2 - 2 * markRadius}l${2 - 2 * markRadius},${2 * markRadius - 2}`}><title>{m.label}</title></path>
          : m.kind === "signal-skipped"
            ? <rect x={x(m.day) - markRadius + 1} y={markY(m) - markRadius + 1} width={2 * markRadius - 2} height={2 * markRadius - 2}><title>{m.label}</title></rect>
            : isChartMark(m)
              ? <circle cx={x(m.day)} cy={markY(m)} r={markRadius - 1} style={m.kind === "chart-filled" ? { fill: m.color, stroke: m.color } : { stroke: m.color }}><title>{m.label}</title></circle>
              : isJudgement(m)
                ? <circle cx={x(m.day)} cy={markY(m)} r={markRadius - 1}><title>{m.label}</title></circle>
                : <path d={tradeGlyph(m.kind, x(m.day), markY(m), markRadius + 1)}><title>{m.label}</title></path>}
      </g>)}
      </g>
      {atEnd && !lanes && (() => {
        // Each line's last value goes on to the right edge, with the value at the edge; bars and switched-off lines have none.
        const items = series.flatMap((s, k) => {
          if (s.bars || s.dim) return [];
          const candle = barLength > 0 && s.candles ? s.candles.at(-1) : undefined;
          const last = candle ? { day: candle.day.slice(0, 10), value: candle.close } : [...s.points].reverse().find(p => p.value !== null);
          if (!last || last.value === null || !Number.isFinite(last.value) || (logScale && last.value <= 0)) return [];
          return [{ key: `${k}:${s.label}`, day: last.day.slice(0, 10), value: last.value, y: y(last.value), s }];
        });
        const placed = lastLabels(items, TOP + 6, HEIGHT - BOTTOM - lane - 2);
        return <g className="strategy-last">{placed.map(p => {
          const item = items.find(i => i.key === p.key)!;
          return <g key={p.key} className={item.s.className}>
            <line className="strategy-last-line" x1={x(p.day)} x2={WIDTH - RIGHT} y1={p.y} y2={p.y} style={item.s.color ? { stroke: item.s.color } : undefined} />
            <text className="strategy-last-value" x={WIDTH - RIGHT - 2} y={p.at - 3} textAnchor="end">{lastText(p.value)}<title>{t("chart.last", { day: p.day, value: number(p.value) })}</title></text>
          </g>;
        })}</g>;
      })()}
      {hover && <line x1={x(hover)} x2={x(hover)} y1={TOP} y2={HEIGHT - BOTTOM} className="feature-chart-cursor" />}
      {dated && <>
        <text x={LEFT} y={HEIGHT - 6} className="feature-chart-tick">{vf}</text>
        <text x={Math.min(WIDTH - RIGHT, x(vt) + 40)} y={HEIGHT - 6} textAnchor="end" className="feature-chart-tick">{vt}</text>
      </>}
    </svg>
    </ChartBox>
    <MarkKey marks={marks} joined={thinned.joined} />
  </figure>;
}
