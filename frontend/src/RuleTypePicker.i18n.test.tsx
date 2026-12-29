// The rule types and their picker (旧番号 2033): the words read in both languages; the scripts do not change with the language.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { RuleTypePicker } from "./RuleTypePicker";
import { RULE_TYPES, ruleTypeDescription, ruleTypeOf } from "./ruleTypes";

afterEach(() => { cleanup(); setLang("ja"); });
const written = /[\u3040-\u30ff\u3400-\u9fff]/;

it("keeps the Japanese picker as it was", () => {
  const { container } = render(<RuleTypePicker onPick={() => undefined} />);
  expect(screen.getByRole("button", { name: "平均の上抜け" })).toBeInTheDocument();
  expect(container.textContent).toContain("買う 終値が25日平均を、下から上に抜けた日。売る 終値が25日平均を下回った日。");
  expect(RULE_TYPES.every(type => type.name.startsWith("[サンプル]"))).toBe(true);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("reads the picker, names and descriptions in English", () => {
  setLang("en");
  const onPick = vi.fn();
  const { container } = render(<RuleTypePicker onPick={onPick} />);
  expect(screen.getByRole("heading", { name: "Start from a type" })).toBeInTheDocument();
  expect(container.textContent).toContain("Buy the day the close crosses above the 25-day average from below. Sell the day the close falls below the 25-day average.");
  expect(written.test(container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Moving-average cross-up" }));
  expect(onPick).toHaveBeenCalledWith(RULE_TYPES[0]);
  expect(RULE_TYPES[0].name).toBe("[Sample] Moving-average cross-up");
  const description = ruleTypeDescription(RULE_TYPES[0]);
  expect(description).toBe("An example of an approach, not a sample of good results.\nBuy: the day the close crosses above the 25-day average from below. Sell: the day the close falls below the 25-day average.\nThe numbers in the conditions can be rewritten and tried.");
  for (const type of RULE_TYPES) expect(written.test([type.title, type.purpose, type.buy, type.sell, type.name].join(" ")), type.id).toBe(false);
});

it("knows a type by its script in either language", () => {
  setLang("en");
  expect(ruleTypeOf(RULE_TYPES[2].script)?.title).toBe("Momentum near the high");
  setLang("ja");
  expect(ruleTypeOf(RULE_TYPES[2].script)?.title).toBe("高値圏の勢い");
});
