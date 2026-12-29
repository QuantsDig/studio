import { expect, it } from "vitest";
import { unfinishedForAi } from "./previewForAi";

it("tells the AI the budget's rule and what is filled in while the holding limit is unset (旧番号 1407)", () => {
  const told = unfinishedForAi({ from: "2024-01-04", to: "2024-12-30", initial_cash: "1000000", minimum_purchasable_lots: 1, target_gross_budget_jpy: 500000,
    budget_follows_cash: false, max_positions: undefined, position_budget: null }, ["保有上限"]);
  expect(told).toMatchObject({ from: "2024-01-04", to: "2024-12-30", initial_cash: "1000000", minimum_purchasable_lots: 1, target_gross_budget_jpy: 500000,
    budget_follows_cash: false, missing: ["保有上限"] });
  expect(told.budget_rule).toMatch(/^固定 500,000円/);
  expect(told).not.toHaveProperty("max_positions");
  expect(told).not.toHaveProperty("max_positions_rule");
  expect(told).not.toHaveProperty("position_budget");
});

it("leaves out what is not filled in, and the budget's rule without its lots (旧番号 1407)", () => {
  const told = unfinishedForAi({ from: "", to: undefined, initial_cash: "", minimum_purchasable_lots: undefined, target_gross_budget_jpy: 500000,
    budget_follows_cash: true, max_positions: null }, ["期間", "初期資金", "最低単元数"]);
  expect(told).toEqual({ budget_follows_cash: true, target_gross_budget_jpy: 500000, max_positions: null, max_positions_rule: "上限なし", missing: ["期間", "初期資金", "最低単元数"] });
});
