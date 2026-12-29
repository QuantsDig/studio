import { expect, it } from "vitest";
import { RULE_TYPES, ruleTypeDescription } from "./ruleTypes";

it("offers only scripts the handbook shows (and its test checks)", async () => {
  // The frontend has no Node typings (it is a browser build); the test itself runs in Node, from `frontend/`.
  // @ts-expect-error node:fs has no types here
  const { readFileSync } = await import("node:fs");
  const handbook = readFileSync("../docs/handbook/04-dsl.md", "utf8") as string;
  for (const type of RULE_TYPES) {
    expect(handbook, type.title).toContain("```qrp-script\n" + type.script + "```");
    expect(handbook, type.title).toContain(`### ${type.title}\n`);
    expect(type.name.startsWith("[サンプル]")).toBe(true);
  }
  expect(new Set(RULE_TYPES.map(t => t.id)).size).toBe(RULE_TYPES.length);
});

it("describes a type by what it buys and sells, without a verdict", () => {
  const text = ruleTypeDescription(RULE_TYPES[0]);
  expect(text).toContain("買い: 終値が25日平均を、下から上に抜けた日。");
  expect(text).toContain("成績の良し悪しの見本ではありません");
});
