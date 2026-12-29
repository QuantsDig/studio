import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { seenMonths } from "./InstrumentsHold";
import { InstrumentsSearch, PointsTable } from "./InstrumentsSearch";
import { figureOf, instrumentsSearch, isInstrumentsSearch, type InstrumentsSearchAnswer } from "./instrumentsSearchLogic";

// An `instruments` answer of a sample with effects and narrow, as qql.md has it (旧番号 1058・旧番号 1060); synthetic numbers.
const point = (name: string, w: number, d: number, trades: number, stage?: number) => ({
  name, values: { w, tp: 0.05 }, decision_days: 20, ...(stage === undefined ? {} : { stage }),
  summary: { trades: { strategy: trades, expected: trades, difference: 0 }, mean_return: { strategy: 0.01 + d, expected: 0.01, difference: d },
    return_per_day: { strategy: 0.001, expected: 0.0008, difference: 0.0002 }, win_share: { strategy: 0.55, expected: 0.5, difference: 0.05 } },
});
const result: InstrumentsSearchAnswer = {
  kind: "instruments",
  sample: { names: ["w", "tp"], query: { names: [{ name: "w", from: 2, to: 40, whole: true }, { name: "tp", from: 0.02, to: 0.1 }] },
    points: [point("p01", 5, -0.002, 12, 0), point("p02", 20, 0.004, 30, 0), point("s1-p01", 22, 0.006, 28, 1)] },
  effects: { by: "mean_return_difference", runs: 2, left_out: 0, min_trades: 10, all: { positive_share: 0.5, median: 0.001, ranges: { columns: [], rows: [] } },
    names: { columns: ["name", "width", "agree", "parts_read", "best_bin", "worst_bin"], rows: [["w", 0.006, 3, 4, 2, 0]] },
    bins: { columns: ["name", "bin", "from", "to"], rows: [["w", 2, 14, 26], ["w", 0, 2, 8]] }, pairs: { columns: [], rows: [] } },
  narrow: { by: "mean_return_difference", min_trades: 10, runs: 3,
    done: [{ stage: 1, around: ["p02"], runs: 1, half_width: 0.15, edges: [] }],
    places: [{ name: "s1-p01", stage: 1, values: { w: 22, tp: 0.05 }, trades: 28, mean_return_difference: 0.006, near_median: 0.004,
      alike: { points: 2, values: { w: [20, 22], tp: [0.05, 0.05] } } }],
    read: { runs: 3, min_trades: 10, with_min_trades: 3, most_trades: 30, counted: 3, positive: 2, median: 0.004, best: 0.006 } },
};

it("reads a point's figures from its summary: the strategy's, or the difference from the expectation", () => {
  const p = result.sample!.points![1];
  expect(figureOf(p, "mean_return_difference")).toBe(0.004);
  expect(figureOf(p, "mean_return")).toBeCloseTo(0.014);
  expect(isInstrumentsSearch(result)).toBe(true);
  expect(isInstrumentsSearch({ kind: "instruments", variants: [] })).toBe(false);
  const { data, answer } = instrumentsSearch(result);
  expect(data.names).toEqual(["w", "tp"]);
  expect(data.runs.map(r => [r.values, r.stage])).toEqual([[[5, 0.05], 0], [[20, 0.05], 0], [[22, 0.05], 1]]);
  // The place is laid out as an FX row: the run (the point's index), its stage, its own figure, the middle near it.
  expect(answer.narrow!.places.rows).toEqual([[2, 1, 0.006, 0.004]]);
});

it("shows the places first with their figure beside the expectation, then which numbers move it, then every point", () => {
  render(<InstrumentsSearch result={result} />);
  expect(screen.getByText(/w・tp で動かし、/).textContent).toContain("3点を1本ずつ試算しました（範囲に散らした点のあと、良かった所の周りへ1段足しています）");
  const first = screen.getByRole("region", { name: "まず読む" });
  const place = within(first).getByRole("row", { name: /所 1/ });
  expect(place.textContent).toContain("w 22");
  expect(place.textContent).toContain("+0.60%（取引 28）");
  expect(within(first).getByRole("columnheader", { name: "1回の平均リターンの差（期待値との）" })).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "どの数が効くか" }).textContent).toContain("14〜26");
  expect(screen.getByRole("region", { name: "良い所" }).textContent).toContain("w 22（20〜22）");
  const rows = screen.getAllByRole("row").filter(r => /^(p0|s1-)/.test(r.querySelector("th")?.textContent ?? ""));
  expect(rows.map(r => r.querySelector("th")!.textContent)).toEqual(["p01", "p02", "s1-p01"]);
  expect(rows[0].textContent).toContain("-0.20%");
});

afterEach(() => { vi.unstubAllGlobals(); });

// With `hold` (旧番号 1061): each point has its months searched and its months held; synthetic numbers.
const months = (trades: number, d: number) => ({ periods: 6, trades: { strategy: trades, expected: trades * 3 },
  mean_return: { strategy: 0.01 + d, expected: 0.01, difference: d }, return_per_day: { strategy: 0.001, expected: 0.001, difference: 0 } });
const held = (name: string, w: number, s: [number, number], h: [number, number], stage?: number) =>
  ({ ...point(name, w, 0, s[0] + h[0], stage), search: months(...s), hold: months(...h) });
const withHold: InstrumentsSearchAnswer = {
  kind: "instruments", period: { from: "2024-01-04", to: "2025-12-30" },
  sample: { names: ["w"], query: { names: [{ name: "w", from: 2, to: 40, whole: true }] },
    points: [held("p01", 5, [12, -0.002], [8, 0.003], 0), held("p02", 20, [30, 0.004], [20, -0.001], 0), held("s1-p01", 22, [28, 0.006], [15, 0.002], 1)] },
  effects: result.effects,
  narrow: { by: "mean_return_difference", min_trades: 10, runs: 3, done: [{ stage: 1, around: ["p02"], runs: 1, half_width: 0.15, edges: [] }],
    places: [{ name: "s1-p01", stage: 1, values: { w: 22 }, trades: 28, mean_return_difference: 0.006, near_median: 0.004, alike: { points: 1, values: { w: [22, 22] } } }],
    read: { runs: 3, min_trades: 10, with_min_trades: 3, most_trades: 30, counted: 3, positive: 2, median: 0.004, best: 0.006 } },
  hold: { from: "2025-07", places: [{ name: "s1-p01", values: { w: 22 }, search: months(28, 0.006), hold: months(15, 0.002) }],
    sample: { points: 2, mean_return_difference: { with_both: 2, positive_search: 1, positive_hold: 1, positive_both: 0, rank_correlation: -1 },
      return_per_day_difference: { with_both: 2, positive_search: 0, positive_hold: 0, positive_both: 0, rank_correlation: null } } },
};

it("reads the points in the months searched (what chose the places) beside the months held", () => {
  const { data } = instrumentsSearch(withHold);
  expect(data.runs[1].numbers).toMatchObject({ trades: 30, mean_return_difference: 0.004, hold_trades: 20, hold_mean_return_difference: -0.001 });
  expect(data.metrics).not.toContain("win_share");
});

it("says which months held the version was written looking at, from the day it was saved", () => {
  expect(seenMonths("2025-07", "2025-12-30", "2025-06-30")).toBeNull();
  expect(seenMonths("2025-07", "2025-12-30", "2025-09-02")).toEqual({ from: "2025-07", to: "2025-09" });
  expect(seenMonths("2025-07", "2025-12-30", "2026-12-06")).toEqual({ from: "2025-07", to: "2025-12" });
});

it("lays the months searched beside the months held: the places, the counts, the rank correlation, and the notice of months seen", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ strategies: [{ strategy_id: "s9", versions: [{ strategy_id: "s9", version: 3, saved_at: "2025-09-02T03:00:00Z" }] }] }),
    { status: 200, headers: { "content-type": "application/json" } })));
  render(<InstrumentsSearch result={withHold} query={{ kind: "instruments", strategy: { definition: {} }, source: { id: "s9", version: 3 } }} />);
  const part = screen.getByRole("region", { name: "探す月と確かめる月" });
  expect(part.textContent).toContain("2024-01〜2025-06 が探す月、2025-07〜2025-12 が確かめる月です");
  // The places are read in both in まず読む (the form saved writes the version into `source`, the definition into `strategy`).
  const first = screen.getByRole("region", { name: "まず読む" });
  expect(first.textContent).toContain("良い所は探す月（2025-07 より前に買った取引）だけで選び");
  expect(first.textContent).not.toContain("確かめる期間を残していない");
  const place = within(first).getByRole("row", { name: /所 1/ });
  expect(place.textContent).toContain("+0.60%（取引 28）");
  expect(place.textContent).toContain("+0.20%（取引 15）");
  expect(within(first).getByRole("columnheader", { name: "1回の平均リターンの差（期待値との）（確かめる月）" })).toBeInTheDocument();
  expect(within(first).getByRole("row", { name: /範囲の点全体/ }).textContent).toContain("0より上 1点（両方に数字のある 2点のうち）");
  const tally = within(part).getByRole("row", { name: /^1回の平均リターンの差/ });
  expect([...tally.querySelectorAll("td")].map(c => c.textContent)).toEqual(["2", "1", "1", "0", "-1.00"]);
  expect(within(part).getByRole("img", { name: /横が探す月、縦が確かめる月/ }).querySelectorAll("circle")).toHaveLength(2);
  expect((await within(part).findByRole("note")).textContent).toContain("2025-07〜2025-09 は、この Strategy の版を作った s9 版3");
  // The points' table reads both sides, not the whole period's win share.
  expect(screen.getByRole("columnheader", { name: "取引（確かめる月）" })).toBeInTheDocument();
  expect(screen.queryByRole("columnheader", { name: "勝ちの割合" })).toBeNull();
});

it("writes a place's values back by name when the screen has a script to write them into (この値を規則に戻す)", () => {
  const told: Record<string, number>[] = [];
  render(<InstrumentsSearch result={result} onApply={v => told.push(v)} />);
  fireEvent.click(screen.getByRole("button", { name: "この値を規則に戻す" }));
  fireEvent.click(screen.getByRole("button", { name: "書き換える" }));
  expect(told).toEqual([{ w: 22, tp: 0.05 }]);
});

it("offers no write-back where there is no script (the result's page)", () => {
  render(<InstrumentsSearch result={result} />);
  expect(screen.queryByRole("button", { name: "この値を規則に戻す" })).toBeNull();
});

it("lines up how each point spread over the instruments, and sorts the points by a column", () => {
  const spread = (gains: number, losses: number) => ({ traded: 100, above_1: 0.4,
    gains: { instruments: 40, sum: gains, top_1_sum: 1, top_5_sum: 2, top_10_sum: 3, effective: 9 },
    losses: { instruments: 60, sum: losses, top_1_sum: 0.5, top_5_sum: 1, top_10_sum: 2, effective: 30 },
    net: gains - losses, gain_to_loss: gains / losses,
    tails: [{ times: 3, gains: { instruments: 2, sum: 5 }, losses: { instruments: 4, sum: 3 }, net_instruments: -2, net: 2 }] });
  const points = [{ ...point("p01", 5, -0.002, 12, 0), instruments: spread(3, 6) }, { ...point("p02", 20, 0.004, 30, 0), instruments: spread(9, 4) }];
  render(<PointsTable result={{ kind: "instruments", sample: { points } }} />);
  const table = screen.getByRole("table");
  const heads = within(table).getAllByRole("columnheader").map(th => th.textContent);
  expect(heads).toEqual(expect.arrayContaining(["増えた分の和", "減った分の和", "差（増えた−減った）", "増えた÷減った", "×3以上の銘柄", "⅓以下の銘柄"]));
  const firsts = () => within(table).getAllByRole("row").slice(1).map(r => within(r).getAllByRole("rowheader")[0].textContent);
  expect(firsts()).toEqual(["p01", "p02"]);
  fireEvent.click(within(table).getByRole("button", { name: "差（増えた−減った）" }));
  expect(firsts()).toEqual(["p02", "p01"]);
  expect(within(table).getAllByRole("row")[1].textContent).toContain("+500%");
  fireEvent.click(within(table).getByRole("button", { name: /差（増えた−減った） ▼/ }));
  expect(firsts()).toEqual(["p01", "p02"]);
  fireEvent.click(screen.getByRole("checkbox", { name: /銘柄の散り方/ }));
  expect(within(table).queryByText("増えた分の和")).toBeNull();
});

it("says a point bought nothing in the months searched, rather than a bare dash", () => {
  const months = (t: number, d: number | null) => ({ periods: 6, trades: { strategy: t, expected: t }, mean_return: { strategy: null, expected: 0.01, difference: d }, return_per_day: { strategy: null, expected: 0.001, difference: d } });
  const points = [{ ...point("p01", 5, 0, 0, 0), search: months(0, null), hold: months(4, 0.002) }];
  render(<PointsTable result={{ kind: "instruments", hold: { from: "2026-05" }, sample: { points } }} />);
  const row = within(screen.getByRole("table")).getAllByRole("row")[1];
  expect(within(row).getAllByText("取引なし")).toHaveLength(2);
  expect(row.textContent).toContain("+0.20%");
});
