import { beforeEach, expect, it } from "vitest";
import { decimalsOf, digitsKept, priceDigits, priceText, resetPriceDigits } from "./cryptoDigits";

beforeEach(resetPriceDigits);

it("counts the decimals a price is written with (its shortest form)", () => {
  expect([0, 15_000_100, -3, 123.4, 123.451, 0.001, 1e-7, 1.5e-7, 1e21, NaN, Infinity].map(decimalsOf)).toEqual([0, 0, 0, 1, 3, 3, 7, 8, 0, 0, 0]);
  // The end of a float made by a sum is not a decimal of the price: 123.45100000000001 is 123.451, 0.1 + 0.2 is 0.3.
  expect(decimalsOf(123.45100000000001)).toBe(3);
  expect(decimalsOf(0.1 + 0.2)).toBe(1);
  expect(decimalsOf(15_000_100.000000001)).toBe(0);
});

it("keeps the most decimals seen for a symbol, and never lowers them (the labels do not change as the view moves)", () => {
  expect(priceDigits("XRP_JPY", [123, undefined])).toBe(0);
  expect(priceDigits("XRP_JPY", [123.451])).toBe(3);
  expect(priceDigits("XRP_JPY", [123.4, 124])).toBe(3);
  expect(digitsKept("XRP_JPY")).toBe(3);
  // Another symbol has its own.
  expect(priceDigits("BTC_JPY", [15_000_100, 15_000_200])).toBe(0);
  expect(digitsKept("ETH_JPY")).toBe(0);
});

it("does not let one float with a cut-off end raise the decimals kept for the symbol", () => {
  expect(priceDigits("XRP_JPY", [123.451, 123.45100000000001, 123.4 * 1.0000000000001])).toBe(3);
  expect(digitsKept("XRP_JPY")).toBe(3);
});

it("writes a price with the decimals of its symbol, thousands separated", () => {
  expect(priceText(123.4, 3)).toBe("123.400");
  expect(priceText(123.456, 3)).toBe("123.456");
  expect(priceText(15_000_100, 0)).toBe("15,000,100");
  expect(priceText(1234.5, 3)).toBe("1,234.500");
});
