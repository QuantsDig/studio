import { expect, it } from "vitest";
import { fxDataNote } from "./fxData";

it("says the two times only when the bars end more than three days before the period does", () => {
  const end = "2026-12-25T15:00:00Z";
  expect(fxDataNote({ last_stored_bar: "2026-12-16T10:39:00Z", period_end: end })).toBe("保存されている足は 2026-12-16 19:39 までです（期間の終わりは 2026-12-26 00:00）。");
  // A weekend (a Friday's last bar and a Monday's start) is not said; exactly three days is not either.
  expect(fxDataNote({ last_stored_bar: "2026-12-25T14:59:00Z", period_end: end })).toBeUndefined();
  expect(fxDataNote({ last_stored_bar: "2026-12-22T15:00:00Z", period_end: end })).toBeUndefined();
  expect(fxDataNote({ last_stored_bar: "2026-12-22T14:59:00Z", period_end: end })).toMatch(/までです/);
  // No bar in the period, no answer of the Service with it, a time that cannot be read: nothing.
  expect(fxDataNote({ last_stored_bar: null, period_end: end })).toBeUndefined();
  expect(fxDataNote(undefined)).toBeUndefined();
  expect(fxDataNote({ last_stored_bar: "x", period_end: end })).toBeUndefined();
});
