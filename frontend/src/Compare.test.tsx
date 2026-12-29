import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Compare } from "./Compare";
import { KEEP_MAX, dropAll, dropAllFx, keepFx, keepRun, keptRuns, type KeptFx, type KeptRun } from "./compareStore";

class FakeResizeObserver { observe() {} disconnect() {} unobserve() {} }
afterEach(() => { act(() => { dropAll(); dropAllFx(); }); vi.unstubAllGlobals(); });

const run = (id: string, initial_cash = 1_000_000, final_equity = 1_100_000): KeptRun => ({
  id, label: `s1 ${id}`, at: "10:00", href: "/strategies/s1",
  conditions: { from: "2024-01-04", to: "2024-12-30", initial_cash, cost: "手数料率0.1%", slippage_bps: 5, max_positions: 5, budget: "予算 50万円・最低1単元", parameters: { hold_days: 5 } },
  final_equity, total_return: final_equity / initial_cash - 1, maximum_drawdown: 0.08, fills: 40, open_positions: 1,
  trades: null, costs: 1234.5, taxes_paid: 0,
  curve: [{ day: "2024-01-04", equity: initial_cash }, { day: "2024-12-30", equity: final_equity }],
});

it("tells how to keep a trial when none is kept", () => {
  render(<Compare />);
  expect(screen.getByText(/比べる用に残す/)).toBeTruthy();
});

it("keeps at most four, pushing out the oldest, and a trial once", () => {
  for (let i = 0; i < KEEP_MAX + 1; i++) keepRun(run(`p${i}`));
  keepRun(run("p4"));
  expect(keptRuns().map(k => k.id)).toEqual(["p1", "p2", "p3", "p4"]);
});

it("sets the trials side by side, marks only the conditions that differ, and draws their assets as multiples", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  keepRun(run("a"));
  keepRun(run("b", 2_000_000, 1_900_000));
  const { container } = render(<Compare />);
  const conditions = screen.getByRole("table", { name: "条件" });
  const marked = [...conditions.querySelectorAll("tr.compare-differs th")].map(th => th.textContent);
  expect(marked).toEqual(["試算した内容（試算で違います）", "初期資金（試算で違います）"]);
  const results = screen.getByRole("table", { name: "結果" });
  expect(within(results).getByRole("row", { name: /^増減/ }).textContent).toContain("-5");
  expect(container.querySelectorAll("path.compare-line")).toHaveLength(2);
  fireEvent.click(screen.getByRole("button", { name: "試算1を外す" }));
  expect(keptRuns().map(k => k.id)).toEqual(["b"]);
  fireEvent.click(screen.getByRole("button", { name: "すべて外す" }));
  expect(screen.getByText(/まだ何も残していません/)).toBeTruthy();
});

const fx = (id: string, short: number, sum: number): KeptFx => ({
  id, label: "編集中の式", at: "10:00",
  conditions: { pair: "XTS_JPY", frame: "m15", from: "2026-11-01", to: "2026-11-30", slippage_bps: 0 },
  rules: [`short_bars = ${short}`, "買い: short_bars"],
  totals: { trades: 26, wins: 12, win_rate: 12 / 26, sum_pips: sum, mean_pips: sum / 26, profit_factor: 1.2, max_drawdown_pips: 30 },
  curve: [{ day: "2026-11-10", pips: 5 }, { day: "2026-11-20", pips: sum }], part: false,
});

it("sets currency trials side by side, marks the rules that differ, draws their pips summed and drops them", () => {
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  keepFx(fx("x", 20, 40));
  keepFx(fx("y", 10, -12));
  const { container } = render(<Compare />);
  const conditions = screen.getByRole("table", { name: "為替の条件" });
  expect([...conditions.querySelectorAll("tr.compare-differs th")].map(th => th.textContent)).toEqual(["式（試算で違います）"]);
  const results = screen.getByRole("table", { name: "為替の結果" });
  expect(within(results).getByRole("row", { name: /^合計 pips/ }).textContent).toContain("-12.0");
  expect(container.querySelectorAll("path.compare-line")).toHaveLength(2);
  // No stocks kept: their tables are not there.
  expect(screen.queryByRole("table", { name: "条件" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "為替の試算1を外す" }));
  expect(screen.getAllByRole("columnheader").map(c => c.textContent)).toContain("為替の試算1");
  fireEvent.click(screen.getByRole("button", { name: "為替の試算をすべて外す" }));
  expect(screen.getByText(/まだ何も残していません/)).toBeTruthy();
});
