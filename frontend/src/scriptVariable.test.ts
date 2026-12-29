import { expect, it } from "vitest";
import { isJpVariable, type ScriptVariable } from "./api";

it("tells a Japanese-stock variable (with its place) from an FX one (a name and a comment only)", () => {
  const jp: ScriptVariable = { name: "a", span: { start: 0, end: 5 }, body: { start: 4, end: 5 }, kind: "market", used: true, comment: null };
  const fx: ScriptVariable = { name: "b", comment: "an explanation" };
  expect([jp, fx].filter(isJpVariable)).toEqual([jp]);
  // What the Service sends may carry the key with no value.
  expect(isJpVariable({ name: "c", span: null, comment: null } as unknown as ScriptVariable)).toBe(false);
});
