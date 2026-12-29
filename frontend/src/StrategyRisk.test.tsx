import { render, screen, within } from "@testing-library/react";
import { expect, it } from "vitest";
import type { StrategyResult } from "./api";
import { RiskPeriods } from "./StrategyRisk";

/** The values the Preview computed for the hand-checked year-boundary case (periods.rs). */
function result(fields: Partial<StrategyResult["result"]> = {}): StrategyResult["result"] {
  return {
    initial_cash: 1000, final_cash: 1210, initial_equity: 1000, final_equity: 1210, total_return: 0.21,
    maximum_drawdown: 0.25, maximum_drawdown_peak: "2025-01-16T09:00:00Z", maximum_drawdown_trough: "2025-01-17T09:00:00Z",
    drawdowns: [
      { peak: "2025-01-16T09:00:00Z", trough: "2025-01-17T09:00:00Z", recovery: null, depth: 0.25, days: 4 },
      { peak: "2024-12-26T09:00:00Z", trough: "2024-12-27T09:00:00Z", recovery: "2025-01-07T09:00:00Z", depth: 0.1, days: 12 },
    ],
    years: [
      { year: 2024, first: "2024-12-25T09:00:00Z", last: "2024-12-30T09:00:00Z", start_equity: 1000, end_equity: 1100, total_return: 0.1, maximum_drawdown: 0.25, fills: 2 },
      { year: 2025, first: "2025-01-06T09:00:00Z", last: "2025-01-20T09:00:00Z", start_equity: 1100, end_equity: 1210, total_return: 0.1, maximum_drawdown: 0.05, fills: 3 },
    ],
    equity_curve: [],
    ...fields,
  };
}

const cells = (row: HTMLElement) => within(row).getAllByRole("cell").map(c => c.textContent);

it("lists drawdowns deepest first, an unrecovered one as such", () => {
  render(<RiskPeriods result={result()} />);
  const table = within(screen.getByRole("region", { name: "下落の期間" })).getByRole("table");
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map(cells)).toEqual([
    ["25%", "2025-01-16", "2025-01-17", "未回復", "4日（期末まで）"],
    ["10%", "2024-12-26", "2024-12-27", "2025-01-07", "12日"],
  ]);
});

it("shows one row per calendar year across the boundary", () => {
  render(<RiskPeriods result={result()} />);
  const table = within(screen.getByRole("region", { name: "年別" })).getByRole("table");
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map(cells)).toEqual([
    ["202412-25〜12-30", "10%", "25%", "2件"],
    ["202501-06〜01-20", "10%", "5%", "3件"],
  ]);
  expect(within(rows[1]).getByTitle("1,100円 → 1,210円")).toHaveTextContent("10%");
});

it("says so when the equity never fell", () => {
  render(<RiskPeriods result={result({ drawdowns: [] })} />);
  expect(screen.getByRole("region", { name: "下落の期間" })).toHaveTextContent("下回った日はありません");
  expect(within(screen.getByRole("region", { name: "下落の期間" })).queryByRole("table")).toBeNull();
});

it("says how the year rows add up to the summary (compounded, not summed)", () => {
  render(<RiskPeriods result={result({ years: [
    { year: 2025, first: "2025-01-06T09:00:00Z", last: "2025-01-20T09:00:00Z", start_equity: 1000, end_equity: 999.99999, total_return: -0.00000001, maximum_drawdown: 0, fills: 0 },
  ] })} />);
  const years = screen.getByRole("region", { name: "年別" });
  // A loss too small for two decimals reads 0%, not -0%.
  expect(within(within(years).getByRole("table")).getAllByRole("row")[1]).toHaveTextContent("202501-06〜01-200%0%0件");
  expect(years).toHaveTextContent("（1＋各年の増減）を掛け合わせて1を引くと要約の増減");
  expect(years).toHaveTextContent("約定の合計は要約の約定件数");
});
