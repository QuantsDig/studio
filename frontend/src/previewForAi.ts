// What the AI beside the screen is told of a trial's conditions (screenBridge.ts): words for the AI, not for the screen, so they stay in Japanese in every language.
import type { StrategyConditions } from "./api";
import { marginText } from "./marginAccount";
import { yen } from "./strategyLabels";

/**
 * A run's conditions as the AI beside the screen reads them: the stored fields, and the budget said in words (12-13 ベータの確認 行17:
 * with `target_gross_budget_jpy` a number and `budget_follows_cash` true, the AI answered the budget was fixed).
 */
export function conditionsForAi(c: StrategyConditions): Record<string, unknown> {
  return { ...c, budget_rule: budgetRule(c.target_gross_budget_jpy, c.budget_follows_cash, c.minimum_purchasable_lots), max_positions_rule: maxPositionsRule(c.max_positions), account_rule: marginText(c) ?? "現物" };
}

function budgetRule(budget: number, follows: boolean, minimumLots: number): string {
  const lots = `最低${minimumLots}単元`;
  return budget >= 1e18 || follows
    ? `現金に追従(画面の語は「予算を現金に追従させる」。買付対象の予算は、その日の試算の現金の額。${budget >= 1e18 ? "" : `欄の ${yen(budget)}円は記録に残るだけで使わない。`}${lots})`
    : `固定 ${yen(budget)}円(画面の語は「予算を現金に追従させる」の印なし。現金が増減しても予算は変わらない。100株×${lots}の値段がこれを超える銘柄は候補にしない)`;
}

const maxPositionsRule = (max: number | null) => max === null ? "上限なし" : `${max}銘柄まで`;

/**
 * The fields a run cannot start without yet, with those already filled in (旧番号 1407): the AI beside the screen reads the budget's rule and
 * the rest even while one field is unset, and the names of what is unset (`missing`). Whether the run can start is the screen's `trialBlocked`.
 */
export function unfinishedForAi(fields: { from?: string; to?: string; initial_cash?: string; minimum_purchasable_lots?: number; target_gross_budget_jpy?: number;
  budget_follows_cash: boolean; max_positions?: number | null; position_budget?: number | null }, missing: string[]): Record<string, unknown> {
  const { minimum_purchasable_lots: lots, target_gross_budget_jpy: budget, max_positions: max, position_budget: perOne, ...rest } = fields;
  const known = Object.fromEntries(Object.entries(rest).filter(([, v]) => v !== undefined && v !== ""));
  return {
    ...known,
    ...(lots !== undefined && { minimum_purchasable_lots: lots }),
    ...(budget !== undefined && { target_gross_budget_jpy: budget }),
    ...(lots !== undefined && budget !== undefined && { budget_rule: budgetRule(budget, fields.budget_follows_cash, lots) }),
    ...(max !== undefined && { max_positions: max, max_positions_rule: maxPositionsRule(max) }),
    ...(typeof perOne === "number" && { position_budget: perOne }),
    missing,
  };
}
