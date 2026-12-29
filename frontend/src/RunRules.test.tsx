import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { RunRules } from "./StrategyPreview";
import { RULE_TYPES, ruleTypeOf } from "./ruleTypes";

it("names a rule type's script by the type, with its buy and sell in words", () => {
  const type = RULE_TYPES[3];
  render(<RunRules script={type.script} />);
  expect(screen.getByText(/売買の条件: 「底の切り上げ」の型（下げ止まりを見て入る（反転））。買う: 直近の底（谷）が、1つ前の底より高いとき。売る: 終値が直近の底を下回ったとき。型は書き方の例で、成績の良し悪しの見本ではありません。/)).toBeInTheDocument();
});

it("shows any other script whole, never cut", () => {
  const long = `entry(${"s.adj_close > 1 & ".repeat(12)}s.adj_close > 2)\nexit(s.adj_close < 1)\n`;
  expect(ruleTypeOf(long)).toBeUndefined();
  const { container } = render(<RunRules script={"import primary jquants.equity.daily as s\n" + long} />);
  const pre = container.querySelectorAll(".strategy-rule-text");
  expect(pre).toHaveLength(2);
  expect(pre[0].textContent).toBe(`${"s.adj_close > 1 & ".repeat(12)}s.adj_close > 2`);
  expect(pre[0].textContent).not.toContain("…");
});

it("is a type only when the script is the type's own", () => {
  expect(ruleTypeOf(RULE_TYPES[0].script)).toBe(RULE_TYPES[0]);
  expect(ruleTypeOf(RULE_TYPES[0].script.replace("25", "26"))).toBeUndefined();
});
