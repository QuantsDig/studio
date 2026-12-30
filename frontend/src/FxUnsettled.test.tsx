import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { UnsettledBand, UnsettledContext, UnsettledRow, unsettledFor, unsettledOf, unsettledText, type Unsettled } from "./FxUnsettled";
import { setLang } from "./i18n";
import type { FxStanding } from "./api";

afterEach(() => { vi.restoreAllMocks(); cleanup(); setLang("ja"); });

const JAPANESE = /[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/;
const SENT = 1_795_000_000_000;
const stand = (pair: string, extra: Partial<FxStanding>): FxStanding => ({ plan_id: pair, pair, strategy: { id: "s47", version: 4 }, stands: "UNSETTLED", step: { state: "UNKNOWN", sent_at: SENT }, ...extra });
const one = (extra: Partial<FxStanding>) => unsettledOf("a1", [stand("USD_JPY", extra)])[0];

it("takes an entry of an older Service (no held_unlisted) for nothing, not for false", () => {
  expect(unsettledOf("a1", [stand("USD_JPY", {})])).toEqual([]);
  expect(unsettledOf("a1", [stand("USD_JPY", { stands: "HELD", held_unlisted: true })])).toEqual([]);
  expect(one({ held_unlisted: null, checked_at: 5 })).toMatchObject({ heldUnlisted: null, checkedAt: null });
  expect(one({ held_unlisted: false, checked_at: 7 })).toMatchObject({ heldUnlisted: false, checkedAt: 7, sentAt: SENT });
});

it("picks the entry with a position unlisted first for a binding", () => {
  const list = unsettledOf("a1", [stand("USD_JPY", { held_unlisted: false }), stand("USD_JPY", { held_unlisted: true }), stand("EUR_JPY", { held_unlisted: null })]);
  expect(unsettledFor(list, "USD_JPY", "s47")?.heldUnlisted).toBe(true);
  expect(unsettledFor(list, "EUR_JPY", "s47")?.heldUnlisted).toBeNull();
  expect(unsettledFor(list, "GBP_JPY", "s47")).toBeUndefined();
});

it("says what is known and what to do, for the three values, in both languages, with the time of the check when there is one", () => {
  const now = SENT + 3 * 60_000;
  const checked = SENT + 150_000 + 9 * 3600_000 - 9 * 3600_000;
  const held = { ...one({ held_unlisted: true, checked_at: checked }) };
  expect(unsettledText(held, now)).toBe("新規の注文の結果が分からず、取引先に、その注文の約定かもしれない建玉があります。QuantsDig はその建玉を追えないため、規則の損切りと手じまいは出ません。新しい新規も送りません。取引先の画面で建玉を確かめてください。送ってから3分。" + `${new Date(checked + 9 * 3600_000).toISOString().slice(11, 16)}に確認。`);
  expect(unsettledText(one({ held_unlisted: null }), now)).toBe("結果が分からない新規の注文があります。確認中です。送ってから3分。");
  setLang("en");
  expect(unsettledText(held, now)).toContain("Check the position on the broker's own screen. Sent 3min ago. Checked at ");
  expect(unsettledText(one({ held_unlisted: false, checked_at: checked }), now)).toContain("No position that may be that order's fill was found at the broker. Until the result is known, no new entry is sent for this binding.");
  for (const v of [true, false, null]) expect(unsettledText(one({ held_unlisted: v, checked_at: checked }), now)).not.toMatch(JAPANESE);
});

it("puts the note in a row of its own, and the line over the screen only for a position unlisted, with no button to close it", () => {
  const list: Unsettled[] = unsettledOf("a1", [stand("USD_JPY", { held_unlisted: true, checked_at: SENT }), stand("EUR_JPY", { held_unlisted: false, checked_at: SENT })]);
  const { container } = render(<UnsettledContext.Provider value={list}>
    <table><tbody><UnsettledRow unsettled={list[1]} columns={5} /></tbody></table>
    <UnsettledBand pairText={p => p.replace("_", "/")} />
  </UnsettledContext.Provider>);
  expect(container.querySelector("tr.fx-unsettled-row td")?.getAttribute("colspan")).toBe("5");
  const band = screen.getByRole("alert");
  expect(band.textContent).toContain("USD/JPY・s47 版4");
  expect(band.textContent).not.toContain("EUR/JPY");
  expect(within(band).queryByRole("button")).toBeNull();
  expect(screen.getByRole("note").getAttribute("data-held-unlisted")).toBe("false");
});

it("says nothing over the screen without a position unlisted", () => {
  render(<UnsettledContext.Provider value={unsettledOf("a1", [stand("EUR_JPY", { held_unlisted: false }), stand("GBP_JPY", { held_unlisted: null })])}><UnsettledBand pairText={p => p} /></UnsettledContext.Provider>);
  expect(screen.queryByRole("alert")).toBeNull();
});
