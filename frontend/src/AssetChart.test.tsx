import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { openMenu } from "./chartTestHelpers";
import { Charts } from "./StrategyPreview";
import type { FillRow, StrategyResult } from "./api";

class FakeResizeObserver { observe() {} disconnect() {} unobserve() {} }
afterEach(() => vi.unstubAllGlobals());

const days = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"];
const fills: FillRow[] = [
  { order_id: 1, instrument_id: "JP_1", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 },
  { order_id: 2, instrument_id: "JP_1", fill_time: "2025-01-09T00:00:00Z", quantity: -100, price: 12, cost: 2 },
];
const cash = [10_000, 8_999, 8_999, 10_197];
const result = {
  event: "complete", preview_id: "x", total_days: 4, decision_start: days[0], decision_end: days[3],
  result: {
    initial_cash: 10_000, final_cash: 10_197, initial_equity: 10_000, final_equity: 10_197, total_return: 0.0197, maximum_drawdown: 0, maximum_drawdown_peak: null, maximum_drawdown_trough: null, drawdowns: [], years: [],
    equity_curve: days.map((d, i) => ({ as_of: `${d}T06:00:00Z`, cash: cash[i], equity: [10_000, 9_900, 10_150, 10_197][i] })),
  },
  open_positions: 0,
  trade_dates: [{ date: days[1], time: "", buys: 1, sells: 0 }, { date: days[3], time: "", buys: 0, sells: 1 }],
} as unknown as StrategyResult;
const props = { result, period: { from: days[0], to: days[3] }, replay: undefined, setReplay: () => {} };

it("draws the line with the open positions and the staircase without them, and switches which of the two is faint", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const { container } = render(<Charts {...props} fills={fills} />);
  expect(screen.getByText(/含み込み（保有の評価額）/)).toBeTruthy();
  expect(screen.getByText(/含み除外（約定ベース）/)).toBeTruthy();
  // 既定は含み除外を薄く（含み込みを見る）。
  expect(container.querySelector("path.strategy-line-equity-settled")?.getAttribute("class")).toContain("strategy-line-dim");
  expect(container.querySelector("path.strategy-line-equity")?.getAttribute("class")).not.toContain("strategy-line-dim");
  expect(container.querySelector(".strategy-step-flag-up title")?.textContent).toContain("+198円");
  openMenu();
  fireEvent.click(screen.getByLabelText("含み込みを薄く（含み除外を見る）"));
  expect(container.querySelector("path.strategy-line-equity")?.getAttribute("class")).toContain("strategy-line-dim");
  expect(container.querySelector("path.strategy-line-equity-settled")?.getAttribute("class")).not.toContain("strategy-line-dim");
});

it("keeps the one line and says why when the fills do not explain the cash", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const { container } = render(<Charts {...props} fills={fills.slice(0, 1)} />);
  expect(container.querySelector("path.strategy-line-equity-settled")).toBeNull();
  expect(screen.getByText(/約定から現金や保有を説明できなかった/)).toBeTruthy();
});

it("keeps the one line when the engine holds a position the fills do not show (a consolidation left shares in the book)", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const { container } = render(<Charts {...props} result={{ ...result, open_positions: 1 }} fills={fills} />);
  expect(container.querySelector("path.strategy-line-equity-settled")).toBeNull();
  expect(screen.getByText(/併合・分割をまたぐ保有/)).toBeTruthy();
});

it("puts the long explanation under the chart in a closed 「グラフの見方」 fold, and keeps the reason a line is missing outside it", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const { container } = render(<Charts {...props} fills={fills} />);
  const fold = container.querySelector("details.strategy-chart-note") as HTMLDetailsElement;
  expect(fold.open).toBe(false);
  expect(fold.querySelector("summary")).toHaveTextContent("グラフの見方");
  expect(fold).toHaveTextContent("含み除外の階段");
  // Without the staircase, the reason stays in view (not in the fold).
  const missing = render(<Charts {...props} fills={fills.slice(0, 1)} />);
  expect(missing.container.querySelector("details.strategy-chart-note")).not.toHaveTextContent("出していません");
  expect(missing.container.querySelector("p.muted")).toHaveTextContent("出していません");
});
