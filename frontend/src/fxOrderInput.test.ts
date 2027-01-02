import { afterEach, expect, it } from "vitest";
import { problemOf } from "./fxOrderInput";
import { setLang } from "./i18n";

// A number is judged by the text typed: one that is another number once read (200.00000000000001 is read as 200) is refused, not sent as the other.
afterEach(() => setLang("ja"));
const rule = { unit: 100 };
it.each([
  ["size", "200.00000000000001", "数量は1以上の整数"], ["size", "199.99999999999999999", "数量は1以上の整数"], ["size", "200.5", "数量は1以上の整数"],
  ["size", "100000000000000000001", "けた数が多く"], ["size", "9007199254740993", "けた数が多く"], ["size", "100000000000001", "100通貨の倍数"], ["size", "1e2", "数として読めません"],
  ["pips", "10.00000000000000001", "0.1ごと"], ["pips", "10.10000000001", "0.1ごと"], ["pips", "0.05", "0.1ごと"], ["pips", "0.0", "0より大きい"], ["pips0", "0.00000000000000001", "0.1ごと"], ["pips0", "-0.1", "0以上"],
  ["whole", "3.00000000000000001", "整数"], ["mult", "1.00000000000000001", "けた数が多く"],
] as const)("refuses a %s typed as %s", (kind, text, why) => {
  const said = problemOf(kind, text, { rule, min: 1, max: 500 });
  expect(said).toContain(why);
  expect(said).toContain(text);
  setLang("en");
  expect(problemOf(kind, text, { rule, min: 1, max: 500 })).not.toMatch(/[ぁ-んァ-ン一-龥]/);
});
it.each([["size", "200"], ["size", "200.0"], ["size", "0200"], ["size", "+300"], ["size", "99999999999900"], ["pips", "10"], ["pips", "0.1"], ["pips", "12.30"], ["pips", ".5"], ["pips0", "0"], ["whole", "14"], ["mult", "1.25"]] as const)("accepts a %s typed as %s", (kind, text) => {
  expect(problemOf(kind, text, { rule, min: 1, max: 500 })).toBeUndefined();
});
it("judges a close by the position's own size as before", () => {
  expect(problemOf("size", "250", { rule, held: 250 })).toBeUndefined();
  expect(problemOf("size", "250.00000000000001", { rule, held: 250 })).toContain("整数");
  expect(problemOf("size", "300", { rule, held: 250 })).toContain("250通貨まで");
});
