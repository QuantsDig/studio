import { expect, it } from "vitest";
import { conditionsForAi } from "./previewForAi";
import type { StrategyConditions } from "./api";

const base: StrategyConditions = {
  from: "2025-01-01", to: "2025-12-30", initial_cash: "1000000", commission_rate: 0, slippage_bps: 10,
  minimum_purchasable_lots: 1, target_gross_budget_jpy: 1_000_000, budget_follows_cash: true, max_positions: 5, parameters: {},
};

// 12-13 ベータの確認 行17: with a number in target_gross_budget_jpy and budget_follows_cash true, the AI answered the budget was fixed.
it("says in words whether the budget follows the cash, and the holding limit", () => {
  expect(conditionsForAi(base)).toMatchObject({ budget_follows_cash: true, budget_rule: expect.stringMatching(/^現金に追従\(画面の語は「予算を現金に追従させる」.*1,000,000円は記録に残るだけで使わない/), max_positions_rule: "5銘柄まで" });
  // ベータ台帳 #13: the AI said 「現金に合わせる」; the rule carries the screen's own words, and none of the paraphrase.
  expect(String(conditionsForAi(base).budget_rule)).not.toContain("合わせる");
  expect(conditionsForAi({ ...base, budget_follows_cash: false, max_positions: null })).toMatchObject({ budget_rule: expect.stringMatching(/^固定 1,000,000円\(画面の語は「予算を現金に追従させる」の印なし/), max_positions_rule: "上限なし" });
});
