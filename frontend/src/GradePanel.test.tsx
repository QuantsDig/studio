import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { GradeDistribution, InstrumentGrade } from "./api";
import { GradePanel, signed } from "./GradePanel";

const dist = (over: Partial<GradeDistribution> = {}): GradeDistribution => ({ count: 120, mean: 0.021, median: 0.014, p05: -0.08, p95: 0.12, positive: 0.55, ...over });
const grade: InstrumentGrade = {
  entry: {
    qualified_days: 100000, lit_days: 2500, lit_share: 0.025, lit_instruments: 400, gap: dist({ mean: 0.004, median: 0.002 }),
    horizons: [3, 5, 10, 20].map(h => ({
      h, return: dist({ count: 2000 - h, mean: 0.01 * h / 3 }), excess: dist({ mean: 0.004, median: 0.003 }), same_day_mean: 0.006,
      max_drawdown: dist({ median: -0.03 }), max_runup: dist({ median: 0.05 }),
    })),
  },
  exit: {
    trades: { total: 300, closed: 280, open: 20, first_stage: 40 },
    all_trades: { return: dist({ count: 300 }), days: dist({ median: 12, mean: 14.2, p05: 3, p95: 38 }), max_drawdown: dist({ median: -0.06 }), max_runup: dist({ median: 0.11 }) },
    closed: {
      return: dist({ count: 280, mean: 0.03 }), sale_over_high: dist({ median: 0.93, mean: 0.92, p05: 0.8, p95: 1 }),
      after: [3, 5, 10, 20].map(h => ({ h, move: dist({ mean: 0.001 * h, binned: h === 20 }) })),
    },
    fixed_days: [3, 5, 10, 20].map(h => ({ h, return: dist({ count: 290 }), actual_minus: dist({ mean: -0.01 * h / 5, median: 0.002 }) })),
    hold: { return: dist({ count: 300, mean: 0.12 }), actual_minus: dist({ mean: -0.09, median: -0.02 }) },
    worst: [{ instrument_id: "JP_1301", buy_date: "2025-03-03", sale_date: "2025-03-10", buy_price: 1000, sale_price: 850, return: -0.152, max_drawdown: -0.2, max_runup: 0.01, days: 5, first_stage: false, entry_score: 0.91 }],
    best: [{ instrument_id: "JP_7203", buy_date: "2025-04-01", sale_date: null, buy_price: 2500, sale_price: null, return: 0.8, max_drawdown: -0.03, max_runup: 0.9, days: 40, first_stage: true, entry_score: 0.77 }],
  },
};
const nameOf = (id: string) => `名前:${id}`;

it("writes a return as a signed percentage and an unknown one as a dash", () => {
  expect(signed(0.0123)).toBe("+1.2%");
  expect(signed(-0.05)).toBe("-5.0%");
  expect(signed(0)).toBe("0.0%");
  expect(signed(null)).toBe("—");
  expect(signed(undefined)).toBe("—");
});

it("shows the Entry's horizons and the Exit's alternatives, naming none good or bad", () => {
  render(<GradePanel grade={grade} nameOf={nameOf} onPick={() => undefined} />);
  const panel = screen.getByRole("region", { name: "EntryとExitの成績" });
  expect(within(panel).getByText("Entryの成績（Exitの影響を外す）")).toBeTruthy();
  expect(within(panel).getByText("Exitの成績（Entryを固定）")).toBeTruthy();
  // The Entry: a row per horizon, the same day's average beside the return.
  const entry = within(panel).getByRole("table", { name: /Entryの成績/ });
  for (const h of [3, 5, 10, 20]) expect(within(entry).getByRole("row", { name: new RegExp(`^${h}日`) })).toBeTruthy();
  const row = within(entry).getByRole("row", { name: /^10日/ });
  expect(within(row).getByText("+3.3%")).toBeTruthy(); // the mean
  expect(within(row).getByText("+0.6%")).toBeTruthy(); // the same day's mean
  expect(within(row).getByText("-3.0%")).toBeTruthy(); // the median worst drawdown
  // The Exit: the real exit, each fixed number of sessions, and holding, with the difference.
  const exit = within(panel).getByRole("table", { name: /出口だけを替えた比較/ });
  expect(within(exit).getByRole("row", { name: /^実際の出口/ })).toBeTruthy();
  expect(within(exit).getByRole("row", { name: /^買った日から20営業日目/ })).toBeTruthy();
  const hold = within(exit).getByRole("row", { name: /^期間の最後の終値まで持つ/ });
  expect(within(hold).getByText("-9.0%")).toBeTruthy();
  // The counts of the trades, and the note about binned quantiles when a distribution has them.
  expect(panel.textContent).toContain("売り切り 280");
  expect(panel.textContent).toContain("近似");
  // Nothing is called good or bad.
  expect(panel.textContent).not.toMatch(/良い|悪い|優れ|劣/);
});

it("does not mention bins when every quantile is exact", () => {
  const exact: InstrumentGrade = { ...grade, exit: { ...grade.exit, closed: { ...grade.exit.closed, after: grade.exit.closed.after.map(a => ({ ...a, move: dist() })) } } };
  render(<GradePanel grade={exact} nameOf={nameOf} onPick={() => undefined} />);
  expect(screen.queryByText(/近似/)).toBeNull();
});

it("mentions bins when only a distribution on the trades' side is binned", () => {
  const exact: InstrumentGrade = { ...grade, exit: { ...grade.exit, closed: { ...grade.exit.closed, after: grade.exit.closed.after.map(a => ({ ...a, move: dist() })) } } };
  const trades: InstrumentGrade = { ...exact, exit: { ...exact.exit, hold: { ...exact.exit.hold, return: dist({ count: 9000, binned: true }) } } };
  render(<GradePanel grade={trades} nameOf={nameOf} onPick={() => undefined} />);
  expect(screen.getByText(/近似/)).toBeTruthy();
});

it("lists the worst and best trades and opens an instrument from its row", () => {
  const picked = vi.fn();
  render(<GradePanel grade={grade} nameOf={nameOf} onPick={picked} />);
  const worst = screen.getByRole("table", { name: /リターンの低い取引/ });
  const row = within(worst).getByRole("row", { name: /名前:JP_1301/ });
  expect(within(row).getByText("-15.2%")).toBeTruthy();
  expect(within(row).getByText("2025-03-10")).toBeTruthy();
  expect(within(row).getByText("0.910")).toBeTruthy();
  const best = screen.getByRole("table", { name: /リターンの高い取引/ });
  const held = within(best).getByRole("row", { name: /名前:JP_7203/ });
  expect(held.textContent).toContain("保有中（一部売りあり）");
  fireEvent.click(within(row).getByRole("button", { name: "名前:JP_1301" }));
  expect(picked).toHaveBeenCalledWith("JP_1301");
});
