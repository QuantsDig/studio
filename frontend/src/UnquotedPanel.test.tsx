import { cleanup, render, screen, within } from "@testing-library/react";
import { expect, it } from "vitest";
import { groupUnquoted, UnquotedPanel } from "./UnquotedPanel";
import type { UnquotedHolding, UnquotedTotals, UnquotedTotalsRow } from "./api";

const held: UnquotedHolding[] = [
  { instrument_id: "JP_9919", first_observation: "2025-05-01T00:00:00Z", last_observation: "2026-11-05T00:00:00Z", days: 554, cause: "DELISTED", unresolved: true, quantity: 1000, last_price: 280, market_value: 280_000, equity_share: 0.2, committed_cost: 300_000, delisting_date: "2025-05-01", announced_on: null, settlement: "UNKNOWN" },
  { instrument_id: "JP_4380", first_observation: "2026-03-05T00:00:00Z", last_observation: "2026-03-05T00:00:00Z", days: 1, cause: "SOURCE_NULL_PRICE", unresolved: false },
  { instrument_id: "JP_1111", first_observation: "2026-04-01T00:00:00Z", last_observation: "2026-04-03T00:00:00Z", days: 3, cause: "PRICE_MISSING", unresolved: false },
];

it("counts the holdings, the days and the unresolved ones by cause, and lists the three causes even with none", () => {
  const rows = groupUnquoted(held.slice(0, 2));
  expect(rows.map(r => [r.cause, r.holdings, r.days, r.unresolved])).toEqual([["DELISTED", 1, 554, 1], ["SOURCE_NULL_PRICE", 1, 1, 0], ["PRICE_MISSING", 0, 0, 0]]);
  // A result written before the cause was recorded still has its row.
  expect(groupUnquoted([{ instrument_id: "JP_1", first_observation: "2025-01-06", last_observation: "2025-01-06", days: 2 }]).at(-1)).toMatchObject({ cause: "", holdings: 1, days: 2 });
});

it("gives the table, lists only the unresolved holdings in full, and folds the ones whose price came back", () => {
  render(<UnquotedPanel held={held} names={new Map([["JP_4380", "Mマート"], ["JP_9919", "テスト物産"]])} />);
  const panel = screen.getByRole("region", { name: "価格が途切れた保有" });
  const rows = within(panel).getAllByRole("row");
  expect(rows).toHaveLength(4);
  expect(rows[1]).toHaveTextContent("上場廃止");
  expect(rows[2]).toHaveTextContent("停止または取引なし");
  expect(rows[2]).toHaveTextContent("元データの価格がnull");
  expect(panel).toHaveTextContent("テスト物産9919 · 1,000株 · 最終価格 280円 · 参考評価額 280,000円（資産の20%）");
  expect(panel).toHaveTextContent("上場廃止日 2025-05-01（決定日不明）");
  expect(panel).toHaveTextContent("換金額・受取日の情報なし");
  const folded = panel.querySelector("details")!;
  expect(folded.open).toBe(false);
  expect(folded).toHaveTextContent("途切れたが期末までに価格が戻った保有 2銘柄");
  // Longest gap first inside the fold; the unresolved one is not in it.
  expect(within(folded).getAllByRole("listitem").map(li => li.textContent)).toEqual([
    expect.stringContaining("1111"), expect.stringContaining("Mマート"),
  ]);
});

it("shows nothing when no holding ran out of prices", () => {
  const { container } = render(<UnquotedPanel held={[]} names={new Map()} />);
  expect(container).toBeEmptyDOMElement();
});

const row = (cause: UnquotedTotalsRow["cause"], fields: Partial<UnquotedTotalsRow> = {}): UnquotedTotalsRow => ({
  cause, instruments: 0, days: 0, delisting_decision_unknown: 0, unresolved_instruments: 0, unresolved_quantity: 0, unresolved_market_value: 0, unresolved_committed_cost: 0,
  unresolved_share_of_final_equity: 0, ...fields,
});
const totals: UnquotedTotals = {
  as_of: "2026-11-05", final_equity: 1_400_000, initial_cash: 1_000_000,
  by_cause: [
    row("DELISTED", { instruments: 1, days: 554, delisting_decision_unknown: 1, unresolved_instruments: 1, unresolved_quantity: 1000, unresolved_market_value: 280_000, unresolved_committed_cost: 300_000, unresolved_share_of_final_equity: 0.2 }),
    row("SOURCE_NULL_PRICE", { instruments: 1, days: 1 }),
    row("PRICE_MISSING", { instruments: 1, days: 3 }),
  ],
  all: row(null, { instruments: 3, days: 558, delisting_decision_unknown: 1, unresolved_instruments: 1, unresolved_quantity: 1000, unresolved_market_value: 280_000, unresolved_committed_cost: 300_000, unresolved_share_of_final_equity: 0.2 }),
  unresolved_range: { reduced_by: 280_000, at_last_price: { final_equity: 1_400_000, total_return: 0.4 }, at_zero: { final_equity: 1_120_000, total_return: 0.12 }, tax_change: 0 },
};

it("gives the totals by cause and in all with the share of the final equity, and says its denominator is not a row's", () => {
  render(<UnquotedPanel held={held} totals={totals} names={new Map([["JP_9919", "テスト物産"]])} />);
  const panel = screen.getByRole("region", { name: "価格が途切れた保有" });
  const table = within(panel).getByRole("table", { name: "価格が途切れた保有の合計" });
  const rows = within(table).getAllByRole("row");
  // The header, the three causes (even with none unresolved) and the whole.
  expect(rows).toHaveLength(5);
  expect(rows[1]).toHaveTextContent("上場廃止");
  expect(rows[1]).toHaveTextContent("決定日不明 1銘柄");
  expect(rows[1]).toHaveTextContent("280,000円");
  expect(rows[1]).toHaveTextContent("300,000円");
  expect(rows[1]).toHaveTextContent("20%");
  expect(rows[3]).not.toHaveTextContent("決定日不明");
  expect(rows[4]).toHaveTextContent("全体");
  expect(rows[4]).toHaveTextContent("558");
  expect(panel).toHaveTextContent("期末の資産（1,400,000円）に対する割合で、下の各保有の「資産の○%」");
  expect(panel).toHaveTextContent("合計は 2026-11-05 の判断までです");
});

it("gives the valuation at the last close and at zero side by side, with the tax left as it was, and none without an unresolved holding", () => {
  const { rerender } = render(<UnquotedPanel held={held} totals={totals} names={new Map()} />);
  const range = screen.getByRole("region", { name: "未解消の保有の評価の幅" });
  const rows = within(range).getAllByRole("row");
  expect(rows[1]).toHaveTextContent("最後の終値で評価（この結果の値）1,400,000円40%");
  expect(rows[2]).toHaveTextContent("ゼロで評価1,120,000円12%");
  expect(range).toHaveTextContent("参考評価額の合計（280,000円）を期末の資産から引いた値");
  expect(range).toHaveTextContent("税の変化は0円");
  rerender(<UnquotedPanel held={held.slice(1)} totals={{ ...totals, unresolved_range: null }} names={new Map()} />);
  expect(screen.queryByRole("region", { name: "未解消の保有の評価の幅" })).toBeNull();
});

it("says the holdings of an old result with no cause are in the whole only", () => {
  const old: UnquotedTotals = { ...totals, all: { ...totals.all, instruments: 4 } };
  render(<UnquotedPanel held={held} totals={old} names={new Map()} />);
  expect(screen.getByText(/区分の記録がない古い結果の保有 1銘柄は、全体にだけ入っています/)).toBeInTheDocument();
  cleanup();
  render(<UnquotedPanel held={held} totals={totals} names={new Map()} />);
  expect(screen.queryByText(/区分の記録がない古い結果/)).toBeNull();
});
