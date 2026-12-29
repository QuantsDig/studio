import { expect, it } from "vitest";
import { conditionSummary } from "./scriptSummary";

it("takes the arguments of entry and exit as written, across lines and without comments", () => {
  const script = "$w: 25\nimport primary jquants.equity.daily as s\nm = rolling_mean(s.close, $w)\nentry(\n  s.close > m,  # 上抜け\n  score = linear_score(s.close, 0, 1)\n)\nexit(pct_change(s.close, 1) < -0.02)\n";
  const summary = conditionSummary(script);
  expect(summary.full.buy).toBe("s.close > m, score = linear_score(s.close, 0, 1)");
  expect(summary.sell).toBe("pct_change(s.close, 1) < -0.02");
});

it("cuts a long condition and says nothing about a call that is not there", () => {
  const summary = conditionSummary(`entry(${"a > 0 & ".repeat(20)}b > 0)`, 20);
  expect(summary.buy).toHaveLength(21);
  expect(summary.buy!.endsWith("…")).toBe(true);
  expect(summary.sell).toBeUndefined();
  expect(conditionSummary("exit(a").sell).toBeUndefined();
});
