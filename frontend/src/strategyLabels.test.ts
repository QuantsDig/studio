import { expect, it } from "vitest";
import { instrumentCode, instrumentIdOf, orderReasonLabel, outcomeLabel, outcomeShortLabel } from "./strategyLabels";

it("shows an instrument by its security code and reads a typed code back as the id", () => {
  expect(instrumentCode("JP_7203")).toBe("7203");
  expect(instrumentCode("JP_130A")).toBe("130A");
  expect(instrumentIdOf("7203")).toBe("JP_7203");
  expect(instrumentIdOf("130a")).toBe("JP_130A");
  // An id, or a part of a code, stays as typed.
  expect(instrumentIdOf("JP_7203")).toBe("JP_7203");
  expect(instrumentIdOf("72")).toBe("72");
  expect(instrumentIdOf("")).toBe("");
});

it("names the later stages' decisions and sells (EXIT_STAGE2〜EXIT_STAGE4), not by their code", () => {
  for (const k of [2, 3, 4]) {
    expect(outcomeLabel(`EXIT_STAGE${k}`)).toContain(`exit${k}`);
    expect(outcomeShortLabel(`EXIT_STAGE${k}`)).toBe(`${k}段目の一部売り`);
    expect(orderReasonLabel(`EXIT_STAGE${k}`)).toBe(`${k}段目の一部売却`);
  }
});
