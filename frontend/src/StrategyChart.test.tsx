import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { useState } from "react";
import { openMenu, pickBar } from "./chartTestHelpers";
import { BAR_AUTO, LAST_MARGIN_PX, TimeChart, chartLayout, groupCandles, groupSums, lastLabels, tradeGlyph } from "./StrategyChart";

/** A ResizeObserver stand-in that reports the width the test gives it. */
let report: ((width: number) => void) | undefined;
class FakeResizeObserver {
  constructor(private callback: ResizeObserverCallback) {}
  observe() {
    report = width => this.callback([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
  }
  disconnect() { report = undefined; }
  unobserve() {}
}

afterEach(() => { vi.unstubAllGlobals(); report = undefined; });

const points = [
  { day: "2025-01-06", value: 3_000_000 },
  { day: "2025-02-03", value: 3_250_000 },
  { day: "2025-03-03", value: 2_900_000 },
];

function chart(onSelect = vi.fn()) {
  render(<TimeChart title="終値" from="2025-01-06" to="2025-03-03"
    series={[{ label: "終値", className: "strategy-line-price", points }]}
    bands={[{ from: "2025-01-06", to: "2025-02-03", label: "保有 2025-01-06〜2025-02-03" }]}
    marks={[{ day: "2025-01-06", kind: "buy", label: "2025-01-06 買い", onSelect }]} />);
  return document.querySelector("svg")!;
}

test("the drawing follows the measured width, so a phone gets full-size labels, a taller plot and larger marks", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const onSelect = vi.fn();
  const svg = chart(onSelect);
  expect(svg.getAttribute("viewBox")).toBe("0 0 800 208");
  act(() => report!(324));
  expect(svg.getAttribute("viewBox")).toBe("0 0 324 240");
  expect(svg.closest("figure")).toHaveClass("strategy-chart-narrow");
  // Compact axis numbers (万) fit the narrower axis column.
  expect([...svg.querySelectorAll("text.feature-chart-tick")].map(t => t.textContent)).toContain("307.5万");
  const mark = screen.getByRole("button", { name: "2025-01-06 買い" });
  const hit = mark.querySelector("circle")!;
  expect(hit).toHaveClass("strategy-mark-hit");
  expect(hit.getAttribute("r")).toBe("11");
  // The triangle is 12px wide on a phone (6px each side of its day).
  const tip = [...mark.querySelector("path")!.getAttribute("d")!.matchAll(/[ML]([\d.]+),([\d.]+)/g)].map(m => [Number(m[1]), Number(m[2])]);
  expect(tip[1][0] - tip[0][0]).toBeCloseTo(6, 5);
  // The marks have a lane of their own: the line's lowest point stays above them.
  const ys = svg.querySelector("path.strategy-line")!.getAttribute("d")!.match(/,[\d.]+/g)!.map(v => Number(v.slice(1)));
  expect(Math.max(...ys)).toBeLessThan(tip[0][1]);
  fireEvent.click(hit);
  expect(onSelect).toHaveBeenCalledTimes(1);
  // The holding band keeps spanning its days in the new drawing.
  const band = svg.querySelector(".strategy-chart-band")!;
  expect(Number(band.getAttribute("x"))).toBe(52);
  expect(Number(band.getAttribute("width"))).toBeCloseTo((324 - 52 - 12 - LAST_MARGIN_PX) * (28 / 56), 5);
  act(() => report!(1106));
  expect(svg.getAttribute("viewBox")).toBe("0 0 1106 280");
  expect(svg.closest("figure")).not.toHaveClass("strategy-chart-narrow");
});

test("without a ResizeObserver the chart keeps the 800-wide drawing", () => {
  vi.stubGlobal("ResizeObserver", undefined);
  expect(chart().getAttribute("viewBox")).toBe("0 0 800 208");
  expect(chartLayout(100).width).toBe(280);
});

test("puts the sells in a lane above the lines and the buys below, so colour need not tell them apart", () => {
  render(<TimeChart title="x" from="2025-01-06" to="2025-01-08" series={[{ label: "終値", className: "c", points: [
    { day: "2025-01-06", value: 1 }, { day: "2025-01-07", value: 2 }, { day: "2025-01-08", value: 3 },
  ] }]} marks={[{ day: "2025-01-06", label: "買い", kind: "buy" }, { day: "2025-01-08", label: "売り", kind: "sell" }]} />);
  const svg = screen.getByRole("img", { name: /^x/ });
  // The middle of the mark's triangle (its points' heights).
  const at = (kind: string) => {
    const d = svg.querySelector(`.strategy-mark-${kind} path`)!.getAttribute("d")!;
    const ys = [...d.matchAll(/[ML][\d.]+,([\d.]+)/g)].map(m => Number(m[1]));
    return (Math.min(...ys) + Math.max(...ys)) / 2;
  };
  const line = svg.querySelector(".strategy-line")!.getAttribute("d")!;
  const ys = [...line.matchAll(/,([\d.]+)/g)].map(m => Number(m[1]));
  expect(at("sell")).toBeLessThan(Math.min(...ys));
  expect(at("buy")).toBeGreaterThan(Math.max(...ys));
});

test("draws a buy as a triangle pointing up and a sale as one pointing down, with the key under the chart", () => {
  render(<TimeChart title="x" from="2025-01-06" to="2025-01-08" series={[{ label: "終値", className: "c", points: [
    { day: "2025-01-06", value: 1 }, { day: "2025-01-07", value: 2 }, { day: "2025-01-08", value: 3 },
  ] }]} marks={[{ day: "2025-01-06", label: "買い", kind: "buy" }, { day: "2025-01-08", label: "売り", kind: "sell" }]} />);
  expect(tradeGlyph("buy", 10, 10, 5)).toBe("M10.0,5.5L15.0,14.5h-10.0z");
  expect(tradeGlyph("sell", 10, 10, 5)).toBe("M5.0,5.5h10.0L10.0,14.5z");
  const key = screen.getByLabelText("印の見方");
  expect(key.textContent).toBe("買い（下の段）売り（上の段）");
});

test("has no key when the chart has no marks", () => {
  render(<TimeChart title="x" from="2025-01-06" to="2025-01-07" series={[{ label: "終値", className: "c", points: [
    { day: "2025-01-06", value: 1 }, { day: "2025-01-07", value: 2 },
  ] }]} />);
  expect(screen.queryByLabelText("印の見方")).toBeNull();
});

/** `count` days in a row, a rise then a fall by turns; one day has no candle. */
function bars(count: number) {
  const days = Array.from({ length: count }, (_, i) => new Date(Date.UTC(2024, 0, 1 + i)).toISOString().slice(0, 10));
  const candles = days.filter((_, i) => i !== 1).map((day, i) => i % 2 === 0
    ? { day, open: 100, high: 130, low: 90, close: 110 }
    : { day, open: 110, high: 120, low: 95, close: 100 });
  return { days, candles, series: [{ label: "終値", className: "strategy-line-price", points: days.map(day => ({ day, value: 100 })), candles, bridge: true }] };
}

test("the bar length follows the days on the screen until one is picked: the shortest that keeps a candle 8px wide", () => {
  const few = bars(30);
  const { unmount } = render(<TimeChart title="株価" from={few.days[0]} to={few.days[29]} series={few.series} />);
  openMenu();
  expect(screen.getByRole("radio", { name: "自動（日足）" })).toBeChecked();
  expect(document.querySelectorAll("g.strategy-candles > g")).toHaveLength(29);
  unmount();
  // 400 days over the 712px plot: 89 candles at most, so the 5-day bars (80).
  const many = bars(400);
  render(<TimeChart title="株価" from={many.days[0]} to={many.days[399]} series={many.series} />);
  openMenu();
  expect(screen.getByRole("radio", { name: "自動（5日足）" })).toBeChecked();
  expect(document.querySelectorAll("g.strategy-candles > g")).toHaveLength(80);
  // A bar picked by hand stays, and 自動 brings the automatic one back.
  pickBar("20日足");
  expect(document.querySelectorAll("g.strategy-candles > g")).toHaveLength(20);
  expect(screen.getByRole("radio", { name: "自動（5日足）" })).not.toBeChecked();
  pickBar("自動（5日足）");
  expect(document.querySelectorAll("g.strategy-candles > g")).toHaveLength(80);
});

test("candles are drawn from the start, whatever the number of days: a rise hollow, a fall filled, a day without prices empty", () => {
  const { days, series } = bars(400);
  render(<TimeChart title="株価" from={days[0]} to={days[399]} series={series} />);
  pickBar("日足");
  expect(document.querySelectorAll(".strategy-candle-up").length).toBe(200);
  expect(document.querySelectorAll(".strategy-candle-down").length).toBe(199);
  expect(document.querySelector("path.strategy-line-price")).toBeNull();
  expect(screen.getByRole("radio", { name: "日足" })).toBeChecked();
  const first = document.querySelector(".strategy-candle-up title")!;
  expect(first.textContent).toBe("2024-01-01 始100 高130 安90 終110");
});

test("the 線 button shows the closing line instead of the candles, and a bar button brings them back", () => {
  const { days, series } = bars(30);
  render(<TimeChart title="株価" from={days[0]} to={days[29]} series={series} />);
  pickBar("線");
  expect(document.querySelector("g.strategy-candles")).toBeNull();
  expect(document.querySelector("path.strategy-line-price")).not.toBeNull();
  expect(screen.getByRole("radio", { name: "線" })).toBeChecked();
  pickBar("5日足");
  expect(document.querySelector("g.strategy-candles")).not.toBeNull();
  expect(document.querySelector("path.strategy-line-price")).toBeNull();
});

test("groupCandles joins the days by their count back from the last day: first open, last close, highest high, lowest low", () => {
  const days = [0, 1, 2, 3, 4].map(i => `2024-01-0${i + 1}`);
  const candle = (day: string, open: number, high: number, low: number, close: number) => ({ day, open, high, low, close });
  const candles = [candle(days[0], 10, 12, 9, 11), candle(days[2], 11, 15, 10, 14), candle(days[3], 14, 16, 13, 12), candle(days[4], 12, 13, 8, 9)];
  expect(groupCandles(days, candles, 2)).toEqual([
    // The first group is the shorter one.
    { day: days[0], to: days[0], known: 1, total: 1, open: 10, high: 12, low: 9, close: 11 },
    // The 2nd day has no prices: the group is the 3rd day's alone, and says so.
    { day: days[1], to: days[2], known: 1, total: 2, open: 11, high: 15, low: 10, close: 14 },
    // The newest group is whole.
    { day: days[3], to: days[4], known: 2, total: 2, open: 14, high: 16, low: 8, close: 9 },
  ]);
  expect(groupCandles(days, candles, 1).map(b => b.day)).toEqual([days[0], days[2], days[3], days[4]]);
});

test("a 5-day bar spans its days, stands at their middle and tells its span; the same days are cut the same way when zoomed", () => {
  const { days, series } = bars(60);
  render(<TimeChart title="株価" from={days[0]} to={days[59]} series={series} />);
  pickBar("5日足");
  expect(document.querySelectorAll(".strategy-candles > g").length).toBe(12);
  const first = document.querySelector(".strategy-candles > g")!;
  expect(first.querySelector("title")!.textContent).toBe("2024-01-01〜2024-01-05（5日のうち値のある4日） 始100 高130 安90 終100");
  // The 5 days (and the window's half day on each side) span 5/60 of the plot, and the body is 70% of that.
  const plot = 800 - 76 - 12;
  expect(Number(first.querySelector("rect")!.getAttribute("width"))).toBeCloseTo((plot - LAST_MARGIN_PX) * (5 / 60) * 0.7, 3);
  fireEvent.mouseMove(document.querySelector("svg")!, { clientX: 76 + 5, clientY: 50 });
  // The legend keeps its one line: the values of the day under the pointer are not written there;
  // the candle's open, high, low and close are in a line of their own, which always has its place.
  expect(document.querySelector(".feature-chart-legend strong")).toBeNull();
  expect(document.querySelector(".feature-chart-cursor")).not.toBeNull();
  expect(document.querySelector(".strategy-chart-readout")).toHaveTextContent("2024-01-01(月)〜2024-01-05(金)（5日のうち値のある4日） 始100 高130 安90 終100");
});

test("a touch on the chart picks the day like the pointer does, and the readout keeps it after the finger lifts", () => {
  const { days, series } = bars(60);
  render(<TimeChart title="株価" from={days[0]} to={days[59]} series={series} />);
  pickBar("5日足");
  const readout = () => document.querySelector(".strategy-chart-readout")!;
  expect(readout()).toHaveTextContent("タップした日");
  const svg = document.querySelector("svg")!;
  fireEvent.pointerDown(svg, { clientX: 76 + 5, clientY: 50, pointerType: "touch" });
  expect(readout()).toHaveTextContent("始100 高130 安90 終100");
  fireEvent.pointerUp(svg, { pointerType: "touch" });
  expect(readout()).toHaveTextContent("始100 高130 安90 終100");
});

test("the axis covers the candles' highs and lows, not only the closes", () => {
  const { days, series } = bars(10);
  render(<TimeChart title="株価" from={days[0]} to={days[9]} series={series} />);
  const ticks = [...document.querySelectorAll(".feature-chart-tick")].map(t => t.textContent);
  expect(ticks).toContain("90");
  expect(ticks).toContain("130");
});

test("bars with negative values stand on a zero line inside the axis, and bars of positive values still start at the bottom", () => {
  const days = ["2025-01-06", "2025-01-07", "2025-01-08"];
  const { unmount } = render(<TimeChart title="ヒストグラム" from={days[0]} to={days[2]}
    series={[{ label: "ヒストグラム", className: "strategy-line-chart-bars", bars: true, points: days.map((day, i) => ({ day, value: [-2, 1, 3][i] })) }]} />);
  expect(document.querySelector(".strategy-chart-zero")).not.toBeNull();
  const ticks = [...document.querySelectorAll(".feature-chart-tick")].map(t => Number(t.textContent?.replace(/,/g, "")));
  expect(Math.min(...ticks.filter(Number.isFinite))).toBeLessThan(0);
  unmount();
  render(<TimeChart title="出来高" from={days[0]} to={days[2]}
    series={[{ label: "出来高", className: "strategy-line-volume", bars: true, points: days.map((day, i) => ({ day, value: [2, 1, 3][i] })) }]} />);
  expect(document.querySelector(".strategy-chart-zero")).toBeNull();
});

const dayList = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09", "2025-01-10", "2025-01-14", "2025-01-15"];

test("the sums of a series are cut at the same days as the candles, over the days that have a value", () => {
  const volume = [100, 200, null, 400, 500, 600, 700].map((value, k) => ({ day: dayList[k], value }));
  // By 5, counted back from the last day: the newest group is whole and the first one is the short one.
  const sums = groupSums(dayList, volume, 5);
  expect(sums.map(b => [b.day, b.to, b.value, b.known, b.total])).toEqual([
    ["2025-01-06", "2025-01-07", 300, 2, 2],
    ["2025-01-08", "2025-01-15", 2200, 4, 5],
  ]);
});

test("a group of days with no value has no bar, and an unknown day is not added as a 0", () => {
  const volume = [null, null, 300, 400, 500, null, null].map((value, k) => ({ day: dayList[k], value }));
  const sums = groupSums(dayList, volume, 2);
  expect(sums.map(b => [b.day, b.to, b.value, b.known])).toEqual([
    ["2025-01-07", "2025-01-08", 300, 1],
    ["2025-01-09", "2025-01-10", 900, 2],
  ]);
  // Every group is unknown: nothing is drawn at all.
  expect(groupSums(dayList, dayList.map(day => ({ day, value: null })), 5)).toEqual([]);
});

/** A price chart (with the bar buttons) and a volume chart under it that follows its bar length. */
function Stack() {
  const [bar, setBar] = useState(BAR_AUTO);
  const barState = { value: bar, set: setBar };
  const closes = dayList.map(day => ({ day, value: 100 }));
  const candles = dayList.map(day => ({ day, open: 100, high: 101, low: 99, close: 100 }));
  const volumes = [100, 200, null, 400, 500, 600, 700].map((value, k) => ({ day: dayList[k], value }));
  return <div>
    <TimeChart title="株価" from={dayList[0]} to={dayList[6]} series={[{ label: "株価", className: "strategy-line-price", points: closes, candles }]} attach="first" barState={barState} />
    <TimeChart title="出来高" from={dayList[0]} to={dayList[6]} height={90} attach="last" barState={barState}
      series={[{ label: "出来高（株）", className: "strategy-line-volume", points: volumes, bars: true, sums: true, showValue: true }]} />
  </div>;
}

test("the volume under the candles is added up over the days of the bar length picked for the candles", () => {
  const { container } = render(<Stack />);
  // Daily bars (the automatic length with few days): one path of bars, no sums drawn as groups.
  expect(container.querySelectorAll(".strategy-sum-bars rect")).toHaveLength(0);
  expect(container.querySelectorAll("path.strategy-bars")).toHaveLength(1);
  // Five days: two bars, the sums of the days with a value (100+200 and 400+500+600+700), titled with their span
  // (the third day of the second has no volume and is not a 0).
  pickBar("5日足");
  const bars = [...container.querySelectorAll(".strategy-sum-bars rect")];
  expect(bars).toHaveLength(2);
  expect(bars.map(b => b.querySelector("title")?.textContent)).toEqual([
    "2025-01-06〜2025-01-07（2日） 300",
    "2025-01-08〜2025-01-15（5日のうち値のある4日） 2,200",
  ]);
  // The longer sum stands higher; the bars stand on the axis.
  const height = (el: Element) => Number(el.getAttribute("height"));
  expect(height(bars[1])).toBeGreaterThan(height(bars[0]));
  // The line picks daily bars again.
  pickBar("線");
  expect(container.querySelectorAll(".strategy-sum-bars rect")).toHaveLength(0);
});

test("a chart of lanes draws a row per lane with a cell per run, the lane's name, and no value axis", () => {
  const days = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"];
  render(<TimeChart title="条件・売りの項" from={days[0]} to={days[3]} series={[{ label: "", className: "", points: days.map(day => ({ day, value: null })) }]}
    lanes={[
      { label: "条件 流動性", kind: "condition", cells: [{ from: days[0], to: days[2], state: "t", label: "流動性: 成立" }, { from: days[3], to: days[3], state: "f", label: "流動性: 不成立" }] },
      { label: "売り 最長6日", kind: "exit", cells: [{ from: days[1], to: days[1], state: "u", label: "最長6日: 不明" }] },
    ]} />);
  expect(document.querySelectorAll(".strategy-lane")).toHaveLength(2);
  expect(document.querySelectorAll(".strategy-lane-condition-t")).toHaveLength(1);
  expect(document.querySelectorAll(".strategy-lane-condition-f")).toHaveLength(1);
  expect(document.querySelectorAll(".strategy-lane-exit-u")).toHaveLength(1);
  expect([...document.querySelectorAll(".strategy-lane-label")].map(t => t.textContent)).toEqual(["条件 流動性", "売り 最長6日"]);
  expect(screen.getByText("流動性: 成立")).toBeInTheDocument();
  // The lanes are the plot: no grid lines or tick values of a value axis, and no legend entry for the empty series.
  expect(document.querySelector(".feature-chart-grid")).toBeNull();
  expect(document.querySelector(".feature-chart-legend span")).toBeNull();
});

test("a chart's menu opens with its 表示 button, a right click and a long press on that chart, and closes with Escape or a press outside", () => {
  vi.useFakeTimers();
  const { days, series } = bars(30);
  const lines = [{ heading: "重ねるもの", items: [{ label: "印", checked: true, onSelect: () => {} }] }];
  render(<TimeChart title="株価" from={days[0]} to={days[29]} series={series} menu={lines} />);
  const svg = screen.getByRole("img", { name: /株価/ });
  expect(screen.queryByRole("group", { name: "株価の表示" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /^表示（自動：日足）/ }));
  expect(screen.getByRole("group", { name: "株価の表示" })).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: "印" })).toBeChecked();
  fireEvent.keyDown(document, { key: "Escape" });
  expect(screen.queryByRole("group", { name: "株価の表示" })).toBeNull();
  // A right click on the chart (the browser's own menu does not show).
  expect(fireEvent.contextMenu(svg, { clientX: 50, clientY: 40 })).toBe(false);
  expect(screen.getByRole("group", { name: "株価の表示" })).toBeInTheDocument();
  fireEvent.click(document.querySelector(".strategy-chart-menu-backdrop")!);
  expect(screen.queryByRole("group", { name: "株価の表示" })).toBeNull();
  // A finger held still for half a second; one that moves is panning, not holding.
  fireEvent.touchStart(svg, { touches: [{ clientX: 50, clientY: 40 }] });
  fireEvent.touchMove(svg, { touches: [{ clientX: 90, clientY: 40 }] });
  act(() => { vi.advanceTimersByTime(600); });
  expect(screen.queryByRole("group", { name: "株価の表示" })).toBeNull();
  fireEvent.touchStart(svg, { touches: [{ clientX: 50, clientY: 40 }] });
  act(() => { vi.advanceTimersByTime(400); });
  expect(screen.queryByRole("group", { name: "株価の表示" })).toBeNull();
  act(() => { vi.advanceTimersByTime(200); });
  expect(screen.getByRole("group", { name: "株価の表示" })).toBeInTheDocument();
  vi.useRealTimers();
});

test("a legend entry with a switch is a button: off, the line is not drawn and the entry stays, struck through", () => {
  const { days, series } = bars(30);
  const extra = { label: "平均", className: "strategy-line-ema-fast", points: days.map(day => ({ day, value: 101 })) };
  function Harness() {
    const [hidden, setHidden] = useState(false);
    return <TimeChart title="株価" from={days[0]} to={days[29]} series={[...series, { ...extra, hidden, onToggle: () => setHidden(h => !h) }]} />;
  }
  render(<Harness />);
  expect(document.querySelector("path.strategy-line-ema-fast")).not.toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "平均" }));
  expect(document.querySelector("path.strategy-line-ema-fast")).toBeNull();
  expect(screen.getByRole("button", { name: "平均" })).toHaveAttribute("aria-pressed", "false");
  expect(screen.getByRole("button", { name: "平均" }).closest("span")).toHaveClass("strategy-legend-off");
  fireEvent.click(screen.getByRole("button", { name: "平均" }));
  expect(document.querySelector("path.strategy-line-ema-fast")).not.toBeNull();
});

test("the plot of a chart under another starts below its legend, and lower when the legend wraps to more rows", () => {
  const { days } = bars(30);
  const lineSeries = [{ label: "出来高", className: "strategy-line-volume", points: days.map(day => ({ day, value: 5 })), bars: true }];
  const legendHeight = (px: number) => vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { height: this.classList.contains("feature-chart-legend") ? px : 0, width: 0, top: 0, left: 0, right: 0, bottom: 0, x: 0, y: 0, toJSON: () => ({}) };
  });
  const topOfPlot = () => Number([...document.querySelectorAll("line.feature-chart-grid")].at(-1)!.getAttribute("y1"));
  const spy = legendHeight(18);
  const first = render(<TimeChart title="出来高" from={days[0]} to={days[29]} series={lineSeries} attach="middle" height={100} />);
  const oneRow = topOfPlot();
  first.unmount();
  spy.mockRestore();
  const tall = legendHeight(40);
  render(<TimeChart title="出来高" from={days[0]} to={days[29]} series={lineSeries} attach="middle" height={100} />);
  expect(topOfPlot()).toBeGreaterThan(oneRow);
  tall.mockRestore();
});

test("draws a staircase that holds its value to the day of a step, flags the steps, and shades the space between two lines", () => {
  const days = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"];
  const { container } = render(<TimeChart title="資産" from={days[0]} to={days[3]}
    between={{ a: "含み込み", b: "含み除外" }}
    series={[
      { label: "含み込み", className: "strategy-line-equity", points: days.map((day, i) => ({ day, value: [100, 108, 90, 110][i] })) },
      { label: "含み除外", className: "strategy-line-equity-settled", step: true, dim: true, points: days.map((day, i) => ({ day, value: [100, 100, 100, 105][i] })),
        flags: [{ day: "2025-01-09", up: true, label: "2025-01-09 売って確定: +5円（勝ち）" }] },
    ]} />);
  const stair = container.querySelector("path.strategy-line-equity-settled");
  // 3つの値の変わらない日は水平のまま、変わる日に段（同じ日の x で縦に動く）。
  expect(stair?.getAttribute("d")?.match(/L/g)).toHaveLength(4);
  expect(stair?.getAttribute("class")).toContain("strategy-line-dim");
  expect(container.querySelector("path.strategy-line-equity")?.getAttribute("class")).not.toContain("strategy-line-dim");
  expect(container.querySelectorAll(".strategy-between-up").length).toBeGreaterThan(0);
  expect(container.querySelectorAll(".strategy-between-down").length).toBeGreaterThan(0);
  expect(container.querySelector(".strategy-step-flag-up title")?.textContent).toContain("+5円");
  expect(container.querySelector(".strategy-step-flag-up text")?.textContent).toBe("勝ち");
});

/** on a month of 60 days the losses' words overlapped; a flag with a neighbour too near keeps its triangle and loses its word. */
test("leaves out the word of a step flag whose neighbour is too near to read both", () => {
  const days = Array.from({ length: 60 }, (_, i) => new Date(Date.UTC(2025, 0, 1 + i)).toISOString().slice(0, 10));
  const value = (i: number) => (i >= 30 ? 90 : 100) - (i >= 31 ? 0.2 : 0) + (i >= 5 && i < 30 ? 1 : 0);
  const { container } = render(<TimeChart title="資産" from={days[0]} to={days[59]}
    series={[{ label: "含み除外", className: "strategy-line-equity-settled", step: true, points: days.map((day, i) => ({ day, value: value(i) })),
      flags: [{ day: days[30], up: false, label: "a" }, { day: days[31], up: false, label: "b" }, { day: days[5], up: true, label: "c" }] }]} />);
  expect(container.querySelectorAll("g.strategy-step-flag-down path")).toHaveLength(2);
  expect(container.querySelectorAll("g.strategy-step-flag-down text")).toHaveLength(0);
  expect(container.querySelector("g.strategy-step-flag-up text")?.textContent).toBe("勝ち");
  // The legend tells the two triangles.
  expect(container.querySelector(".strategy-step-legend")?.textContent).toBe("勝ち負け");
});

test("splits the shading where the two lines cross between days, one colour on each side", () => {
  const days = ["2025-01-06", "2025-01-07"];
  const { container } = render(<TimeChart title="資産" from={days[0]} to={days[1]} between={{ a: "含み込み", b: "含み除外" }}
    series={[
      { label: "含み込み", className: "strategy-line-equity", points: [{ day: days[0], value: 110 }, { day: days[1], value: 90 }] },
      { label: "含み除外", className: "strategy-line-equity-settled", step: true, points: [{ day: days[0], value: 100 }, { day: days[1], value: 100 }] },
    ]} />);
  expect(container.querySelectorAll(".strategy-between-up")).toHaveLength(1);
  expect(container.querySelectorAll(".strategy-between-down")).toHaveLength(1);
});

test("leaves the right of the plot empty when the window reaches the last day, and draws each line's last value on into it with the value at the edge", () => {
  render(<TimeChart title="x" from="2025-01-06" to="2025-01-08" series={[
    { label: "資産", className: "a", points: [{ day: "2025-01-06", value: 100 }, { day: "2025-01-07", value: 110 }, { day: "2025-01-08", value: 120 }] },
    { label: "比べる", className: "b", points: [{ day: "2025-01-06", value: 100 }, { day: "2025-01-07", value: 101 }, { day: "2025-01-08", value: null }] },
  ]} />);
  const last = document.querySelectorAll(".strategy-last > g");
  expect(last).toHaveLength(2);
  expect([...last].map(g => g.querySelector("text")!.firstChild!.textContent)).toEqual(["120", "101"]);
  const line = last[0].querySelector("line")!;
  // The last day sits LAST_MARGIN_PX left of the plot's right edge; the line goes from it to the plot's right edge.
  const plot = 800 - 76 - 12;
  expect(Number(line.getAttribute("x1"))).toBeCloseTo(76 + (plot - LAST_MARGIN_PX), 3);
  expect(Number(line.getAttribute("x2"))).toBe(800 - 12);
  // The line whose last day has no value goes on from its last known day.
  expect(last[1].querySelector("title")!.textContent).toBe("最後の値（2025-01-07） 101");
});

test("pushes the labels of the last values apart so that none overlaps, inside the plot", () => {
  const placed = lastLabels([{ key: "a", day: "d", value: 1, y: 100 }, { key: "b", day: "d", value: 2, y: 104 }, { key: "c", day: "d", value: 3, y: 50 }], 10, 200);
  expect(placed.map(p => [p.key, p.at])).toEqual([["c", 50], ["a", 100], ["b", 113]]);
  const low = lastLabels([{ key: "a", day: "d", value: 1, y: 195 }, { key: "b", day: "d", value: 2, y: 196 }], 10, 200);
  expect(low.map(p => p.at)).toEqual([187, 200]);
});

/** Marks of one row closer than their width are drawn as one, which says how many it holds. */
test("joins the trade marks that would overlap in their row, and keeps the others", async () => {
  const { thinTradeMarks } = await import("./StrategyChart");
  const xOf = (day: string) => Number(day.slice(-2)) * 3;
  const marks = [
    { day: "2026-01-01", kind: "buy" as const, label: "買い A" },
    { day: "2026-01-02", kind: "buy" as const, label: "買い B" },
    { day: "2026-01-03", kind: "buy" as const, label: "買い C" },
    { day: "2026-01-02", kind: "sell" as const, label: "売り D" },
    { day: "2026-01-10", kind: "buy" as const, label: "買い E" },
    { day: "2026-01-02", kind: "entry" as const, label: "判断 F" },
  ];
  const { marks: kept, joined } = thinTradeMarks(marks, xOf, 12);
  expect(joined).toBe(true);
  expect(kept.map(m => m.label)).toEqual(["買い A（ほか2件。拡大すると分かれます）", "売り D", "判断 F", "買い E"]);
  expect(thinTradeMarks(marks.slice(3), xOf, 12).joined).toBe(false);
});
