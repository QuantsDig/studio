// The words of the numbers the rules write and of the ranges' errors (旧番号 2033): the same in Japanese, in English when the screen is.
import { afterEach, expect, it } from "vitest";
import type { FxRules } from "./api";
import { setLang } from "./i18n";
import { meaningOf, readRange, readTimeRange, ruleNumbers, sampleRange } from "./fxVaryRun";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => setLang("ja"));
const rules: FxRules = {
  asset: "gmo.fx.usdjpy.m1", frame: "m5",
  let: { fast: "ema(m.close, 12, start=first)", slow: "ema(m.close, 26, start=first)" },
  long: { entry: "fast > slow & m.hour == 9", exit: "fast < slow", stop_loss: 0.002, take_profit: 0.004, max_bars: 48 },
  short: { entry: "fast < slow & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: 0.004, max_bars: null },
};

it("names each number's place and meaning in English", () => {
  setLang("en");
  const n = ruleNumbers(rules, { entry_jst: [["09:00", "17:30"]], flat_jst: "17:30" } as never);
  expect(n.map(x => ({ text: x.text, places: x.places, label: x.label }))).toEqual([
    { text: "12", places: ["Expression of fast"], label: "Period of ema in fast" },
    { text: "26", places: ["Expression of slow"], label: "Period of ema in slow" },
    { text: "9", places: ["Buy entry", "Sell entry"], label: "Entry: number compared with m.hour" },
    { text: "0.002", places: ["Buy stop loss", "Sell stop loss"], label: "Stop loss width (ratio to the price)" },
    { text: "0.004", places: ["Buy take profit", "Sell take profit"], label: "Take profit width (ratio to the price)" },
    { text: "48", places: ["Buy bars-held limit"], label: "Bars-held limit" },
    { text: "09:00", places: ["Entry start"], label: "Entry start (Japan time)" },
    { text: "17:30", places: ["Entry end", "Flat time"], label: "Entry end, Flat time (Japan time)" },
  ]);
  expect(JSON.stringify(n.map(x => x.label))).not.toMatch(written);
  expect(meaningOf("rsi(m.close, 14) > 70", 19, 2)).toBe("number compared with rsi(m.close, 14)");
  expect(meaningOf("foo(1, 2)", 7, 1)).toBe("argument 2 of foo");
  expect(meaningOf("1 + 2", 0, 1)).toBe("number inside the expression");
});

it("says why a range cannot be tried, in both languages", () => {
  expect(readRange("", "5")).toBe("最小と最大を数で入れます");
  expect(readRange("5", "2")).toBe("最大は最小より大きくします");
  expect(readTimeRange("x", "9:00")).toBe("最小と最大を 9:00 のように時:分で入れます");
  expect(sampleRange({ min: 3, max: 4 }, 5)).toBe("範囲に入る値が2つありません");
  setLang("en");
  expect(readRange("", "5")).toBe("Enter the minimum and maximum as numbers");
  expect(readRange("5", "2")).toBe("The maximum must be larger than the minimum");
  expect(readTimeRange("x", "9:00")).toBe("Enter the minimum and maximum as hour:minute, like 9:00");
  expect(readTimeRange("10:00", "09:00")).toBe("The maximum must be a later time than the minimum (a range across midnight cannot be varied)");
  expect(sampleRange({ min: 3, max: 4 }, 5)).toBe("The range holds fewer than two values");
});
