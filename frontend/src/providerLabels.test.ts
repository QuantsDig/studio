import { expect, it } from "vitest";
import { subtractDecimal } from "./providerLabels";

it("subtracts decimal strings exactly, without floating point", () => {
  expect(subtractDecimal("1250000", "1000000")).toBe("250000");
  expect(subtractDecimal("1000000", "1250000")).toBe("-250000");
  expect(subtractDecimal("0.3", "0.1")).toBe("0.2");
  expect(subtractDecimal("100.50", "0.5")).toBe("100");
  expect(subtractDecimal("0.05", "0.5")).toBe("-0.45");
  expect(subtractDecimal("5", "5")).toBe("0");
  expect(subtractDecimal("abc", "1")).toBeUndefined();
});
