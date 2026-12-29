import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { FeatureChart } from "./FeatureChart";
import type { Point } from "./api";

/** Weekdays from 2025-01-06, `n` of them. */
function weekdays(n: number): string[] {
  const days: string[] = [];
  const date = new Date("2025-01-06T00:00:00Z");
  while (days.length < n) {
    if (date.getUTCDay() % 6 !== 0) days.push(date.toISOString().slice(0, 10));
    date.setUTCDate(date.getUTCDate() + 1);
  }
  return days;
}

const points = weekdays(300).map((day, i): Point => ({ day, available_time: `${day}T09:00:00Z`, value: i, reason: null, admitted: null, excluded: null }));

function figure() {
  return screen.getByRole("img", { name: /の分析指標/ });
}

it("narrows the chart to the last month, six months or a year and back to all days", () => {
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  const last = points.at(-1)!.day;
  expect(figure()).toHaveAccessibleName(`${points[0].day}〜${last}の分析指標`);

  fireEvent.click(screen.getByRole("button", { name: "1か月" }));
  const month = figure().getAttribute("aria-label")!;
  const first = month.split("〜")[0];
  expect(first > points[0].day).toBe(true);
  expect(month.endsWith(`${last}の分析指標`)).toBe(true);
  // About a month of weekdays: far fewer than the 300 days.
  expect(points.findIndex(p => p.day === first)).toBeGreaterThan(points.length - 30);
  expect(screen.getByRole("button", { name: "1か月" })).toHaveAttribute("aria-pressed", "true");

  // The data spans about 14 months, so one year still leaves out the first weeks.
  fireEvent.click(screen.getByRole("button", { name: "1年" }));
  expect(figure()).toHaveAccessibleName(`2025-02-27〜${last}の分析指標`);
  expect(screen.getByRole("button", { name: "全期間" })).toHaveAttribute("aria-pressed", "false");

  fireEvent.click(screen.getByRole("button", { name: "6か月" }));
  expect(points.findIndex(p => p.day === figure().getAttribute("aria-label")!.split("〜")[0])).toBeGreaterThan(points.length - 140);
  fireEvent.click(screen.getByRole("button", { name: "全期間" }));
  expect(figure()).toHaveAccessibleName(`${points[0].day}〜${last}の分析指標`);
});

it("zooms with a pinch and does not select a day when the click ends a drag", () => {
  const selected: string[] = [];
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} onSelectDay={d => selected.push(d)} />);
  const svg = figure();
  act(() => { svg.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, ctrlKey: true, clientX: 0, bubbles: true, cancelable: true })); });
  const zoomedLabel = svg.getAttribute("aria-label")!;
  expect(zoomedLabel).not.toBe(`${points[0].day}〜${points.at(-1)!.day}の分析指標`);

  fireEvent.mouseDown(svg, { clientX: 100, buttons: 1 });
  fireEvent.mouseMove(svg, { clientX: 40, buttons: 1 });
  fireEvent.mouseUp(svg);
  fireEvent.click(svg, { clientX: 40 });
  expect(selected).toEqual([]);
  fireEvent.click(svg, { clientX: 40 });
  expect(selected).toHaveLength(1);
});

it("moves the window with a sideways swipe and keeps its width", () => {
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  const svg = figure();
  fireEvent.click(screen.getByRole("button", { name: "1か月" }));
  const [from, to] = svg.getAttribute("aria-label")!.replace("の分析指標", "").split("〜");
  const width = points.findIndex(p => p.day === to) - points.findIndex(p => p.day === from);
  // A two-finger swipe to the right shows earlier days (a negative deltaX), not a zoom.
  act(() => { svg.dispatchEvent(new WheelEvent("wheel", { deltaX: -0.5, deltaY: 0.1, clientX: 0, bubbles: true, cancelable: true })); });
  const [movedFrom, movedTo] = svg.getAttribute("aria-label")!.replace("の分析指標", "").split("〜");
  expect(movedFrom < from).toBe(true);
  expect(points.findIndex(p => p.day === movedTo) - points.findIndex(p => p.day === movedFrom)).toBe(width);
});

it("turns the browser's sideways overscroll off only while the pointer is over the chart", () => {
  const root = document.documentElement.style;
  const { unmount } = render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  const svg = figure();
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("");
  fireEvent.mouseEnter(svg);
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("none");
  fireEvent.mouseLeave(svg);
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("");
  // A chart taken away under the pointer gives it back too.
  fireEvent.mouseEnter(svg);
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("none");
  unmount();
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("");
});

it("leaves an upright wheel to the page, and a small pinch adds up to a zoom", () => {
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  const svg = figure();
  const before = svg.getAttribute("aria-label");
  const upright = new WheelEvent("wheel", { deltaY: 100, clientX: 0, bubbles: true, cancelable: true });
  act(() => { svg.dispatchEvent(upright); });
  expect(upright.defaultPrevented).toBe(false);
  expect(svg.getAttribute("aria-label")).toBe(before);

  fireEvent.click(screen.getByRole("button", { name: "1か月" }));
  const month = svg.getAttribute("aria-label");
  const pinch = () => new WheelEvent("wheel", { deltaY: -1, ctrlKey: true, clientX: 0, bubbles: true, cancelable: true });
  const first = pinch();
  act(() => { svg.dispatchEvent(first); });
  expect(first.defaultPrevented).toBe(true);
  expect(svg.getAttribute("aria-label")).toBe(month);
  for (let i = 0; i < 10; i++) act(() => { svg.dispatchEvent(pinch()); });
  expect(svg.getAttribute("aria-label")).not.toBe(month);
});

it("zooms with an upright wheel or swipe on the time axis (a chart that marks its axis band)", () => {
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  const svg = figure();
  svg.dataset.axisBand = "26";
  const before = svg.getAttribute("aria-label");
  const down = new WheelEvent("wheel", { deltaY: -100, clientX: 0, clientY: 0, bubbles: true, cancelable: true });
  act(() => { svg.dispatchEvent(down); });
  expect(down.defaultPrevented).toBe(true);
  const zoomed = svg.getAttribute("aria-label");
  expect(zoomed).not.toBe(before);

  // A finger moved up on the axis narrows further; the page does not scroll.
  const at = (y: number) => ({ touches: [{ clientX: 0, clientY: y }] });
  fireEvent.touchStart(svg, at(0));
  const move = fireEvent.touchMove(svg, at(-80));
  expect(move).toBe(false);
  expect(svg.getAttribute("aria-label")).not.toBe(zoomed);
});

it("moves the window with one finger and zooms with two on a touch screen", () => {
  render(<FeatureChart points={points} sourceClose={null} kind="number" unit={null} />);
  fireEvent.click(screen.getByRole("button", { name: "1か月" }));
  const svg = figure();
  svg.getBoundingClientRect = () => ({ left: 0, top: 0, width: 400, height: 200, right: 400, bottom: 200, x: 0, y: 0, toJSON: () => ({}) });
  const month = svg.getAttribute("aria-label");
  const at = (...xs: number[]) => ({ touches: xs.map(clientX => ({ clientX, clientY: 10 })) });

  // Toward earlier days, over two moves: the render after the first must not end the gesture.
  fireEvent.touchStart(svg, at(100));
  fireEvent.touchMove(svg, at(200));
  const once = figure().getAttribute("aria-label")!;
  fireEvent.touchMove(svg, at(300));
  fireEvent.touchEnd(svg, { touches: [] });
  const twice = figure().getAttribute("aria-label")!;
  expect(once < month!).toBe(true);
  expect(twice < once).toBe(true);

  fireEvent.click(screen.getByRole("button", { name: "全期間" }));
  const whole = figure().getAttribute("aria-label");
  fireEvent.touchStart(svg, at(150, 250));
  const spread = fireEvent.touchMove(svg, at(50, 350));
  fireEvent.touchEnd(svg, { touches: [] });
  expect(figure().getAttribute("aria-label")).not.toBe(whole);
  // false: the page must not zoom along with the chart.
  expect(spread).toBe(false);
});

it("has a two-year button", () => {
  render(<FeatureChart points={weekdays(800).map((day, i): Point => ({ day, available_time: `${day}T09:00:00Z`, value: i, reason: null, admitted: null, excluded: null }))} sourceClose={null} kind="number" unit={null} />);
  fireEvent.click(screen.getByRole("button", { name: "2年" }));
  expect(screen.getByRole("button", { name: "2年" })).toHaveAttribute("aria-pressed", "true");
});
