import { act, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { FeatureChart } from "./FeatureChart";
import type { Point } from "./api";

let report: ((width: number) => void) | undefined;
class FakeResizeObserver {
  constructor(private callback: ResizeObserverCallback) {}
  observe() { report = width => this.callback([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver); }
  disconnect() { report = undefined; }
  unobserve() {}
}

afterEach(() => { vi.unstubAllGlobals(); report = undefined; });

const point = (day: string, value: number | null, reason: string | null = null): Point =>
  ({ day, available_time: `${day}T09:00:00Z`, value, reason, admitted: null, excluded: null });

test("says so when no day has a value, instead of an empty plot with ticks", () => {
  render(<FeatureChart kind="number" unit="Ratio" sourceClose={[100, 101]}
    points={[point("2025-01-06", null, "DOMAIN_ERROR"), point("2025-01-07", null, "DOMAIN_ERROR")]} />);
  const svg = screen.getByRole("img");
  expect(svg).toHaveTextContent("値が出た日はありません");
  // Only the close panel has ticks (3), the empty Feature panel none.
  expect(svg.querySelectorAll(".feature-chart-grid")).toHaveLength(3);
  expect(screen.getByText(/表示した2日のすべてで値が分かりません/)).toHaveTextContent("log・sqrtは0より大きい値");
});

test("keeps the usual caption when some days have values", () => {
  render(<FeatureChart kind="number" unit={null} sourceClose={null}
    points={[point("2025-01-06", null, "INCOMPLETE_WINDOW"), point("2025-01-07", 1.5)]} />);
  expect(screen.queryByText("値が出た日はありません")).toBeNull();
  expect(screen.getByText(/値が分からない日 1件/)).toBeInTheDocument();
});

test("draws at the measured width, so a phone keeps readable labels", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  render(<FeatureChart kind="number" unit={null} sourceClose={null} points={[point("2025-01-06", 1), point("2025-01-07", 2)]} />);
  const svg = screen.getByRole("img");
  expect(svg.getAttribute("viewBox")).toBe("0 0 800 174");
  act(() => report!(324));
  expect(svg.getAttribute("viewBox")).toBe("0 0 324 174");
  expect(svg.closest("figure")).toHaveClass("strategy-chart-narrow");
});
