// The stock search's result table and its months searched / months held (旧番号 2033): their words read in both languages, and no key shows through as text.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { InstrumentsSearch, PointsTable } from "./InstrumentsSearch";
import { metricName, numberText, runNumberText } from "./FxVaryTerrain";
import type { InstrumentsSearchAnswer } from "./instrumentsSearchLogic";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const months = (trades: number, d: number) => ({ periods: 6, trades: { strategy: trades, expected: trades * 3 },
  mean_return: { strategy: 0.01 + d, expected: 0.01, difference: d }, return_per_day: { strategy: 0.001, expected: 0.001, difference: 0 } });
const spread = (gains: number, losses: number) => ({ traded: 100, above_1: 0.4,
  gains: { instruments: 40, sum: gains, top_1_sum: 1, top_5_sum: 2, top_10_sum: 3, effective: 9 }, losses: { instruments: 60, sum: losses, top_1_sum: 0.5, top_5_sum: 1, top_10_sum: 2, effective: 30 },
  net: gains - losses, gain_to_loss: gains / losses, tails: [{ times: 3, gains: { instruments: 2, sum: 5 }, losses: { instruments: 4, sum: 3 }, net_instruments: -2, net: 2 }] });
const point = (name: string, w: number, s: [number, number], h: [number, number], stage: number, i?: unknown) => ({
  name, values: { w }, decision_days: 20, stage, instruments: i,
  summary: { trades: { strategy: s[0] + h[0], expected: s[0] + h[0], difference: 0 }, mean_return: { strategy: 0.01, expected: 0.01, difference: 0 } },
  search: months(...s), hold: months(...h),
});
const answer = {
  kind: "instruments", period: { from: "2024-01-04", to: "2025-12-30" },
  sample: { names: ["w"], query: { names: [{ name: "w", from: 2, to: 40, whole: true }] },
    points: [point("p01", 5, [12, -0.002], [8, 0.003], 0, spread(3, 6)), point("p02", 20, [30, 0.004], [20, -0.001], 0, spread(9, 4))] },
  auto: { names: ["w"] },
  hold: { from: "2025-07", sample: { points: 2, mean_return_difference: { with_both: 2, positive_search: 1, positive_hold: 1, positive_both: 0, rank_correlation: -1 },
    return_per_day_difference: { with_both: 2, positive_search: 0, positive_hold: 0, positive_both: 0, rank_correlation: null } } },
} as unknown as InstrumentsSearchAnswer;
const strategies = { strategies: [{ strategy_id: "s9", versions: [{ strategy_id: "s9", version: 3, saved_at: "2025-09-02T03:00:00Z" }] }] };
const query = { kind: "instruments", strategy: { definition: {} }, source: { id: "s9", version: 3 } };
const stub = () => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(strategies), { status: 200, headers: { "content-type": "application/json" } })));

it("keeps the Japanese names and units as they were", () => {
  expect(metricName("mean_return_difference")).toBe("1回の平均リターンの差（期待値との）");
  expect(metricName("learn_sum_pips")).toBe("学びの損益の合計（pips）");
  expect(metricName("test_win_rate")).toBe("評価の勝率");
  expect(numberText("win_share_difference", 0.05)).toBe("+5.0ポイント");
  expect(runNumberText("profit_factor", { seq: 0, values: [], numbers: { profit_factor: null, trades: 3, losses: 0 } } as never)).toBe("損失なし");
});

it("reads the points' table and the months searched and held in English, with no Japanese and no key showing through", async () => {
  setLang("en");
  stub();
  const { container } = render(<InstrumentsSearch result={answer} query={query} />);
  const part = screen.getByRole("region", { name: "Months searched and months held" });
  const text = container.textContent ?? "";
  expect(text).toContain("Varied the Strategy's numbers (w) (the numbers to move and their ranges were chosen for you) and ran 2 points one by one.");
  expect(text).toContain("The more you try, the better the best point looks even by chance.");
  expect(text).toContain("Points tried (2)");
  expect(part.textContent).toContain("2024-01 to 2025-06 are the months searched, and 2025-07 to 2025-12 are the months held.");
  expect(screen.getByRole("columnheader", { name: "Trades (months held)" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Difference in mean return per trade (from the expectation) (months searched)" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Sum of the rises" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Rises ÷ falls" })).toBeInTheDocument();
  expect(text).toContain("Values over the whole period (not split by the months held).");
  expect(text).toContain("Press a column heading to sort by it");
  const tally = within(part).getByRole("row", { name: /^Difference in mean return per trade/ });
  expect([...tally.querySelectorAll("td")].map(c => c.textContent)).toEqual(["2", "1", "1", "0", "-1.00"]);
  expect(within(part).getByRole("img", { name: /Months searched across, months held up/ }).querySelectorAll("circle")).toHaveLength(2);
  expect((await within(part).findByRole("note")).textContent).toContain("2025-07 to 2025-09: months that include days before s9 version 3 (2025-09-02)");
  expect(container.textContent).toContain("Rises ÷ falls");
  // The 「?」 chrome of a Term and the Terms' names stay Japanese for now.
  const copy = container.cloneNode(true) as HTMLElement;
  copy.querySelectorAll(".term").forEach(e => e.remove());
  expect(copy.textContent ?? "").not.toMatch(written);
  expect(rawKeysIn(copy.textContent ?? "")).toEqual([]);
});

it("says no trades, the wide table and the ratio in English", () => {
  setLang("en");
  const bare = { kind: "instruments", sample: { points: [{ name: "p01", values: { w: 5 }, decision_days: 20, instruments: spread(3, 6),
    summary: { trades: { strategy: 0, expected: 0, difference: 0 } } }] } } as unknown as InstrumentsSearchAnswer;
  const { container } = render(<PointsTable result={bare} />);
  expect(container.textContent).toContain("0.50×");
  expect(container.textContent).toContain("Point");
});
