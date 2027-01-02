import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ExitRow, ExitUnsettledContext, UnsettledBand, UnsettledContext, UnsettledRow, exitText, exitUnsettledOf, exitsFor, notPutKnown, unsettledFor, unsettledOf, unsettledText, type Unsettled } from "./FxUnsettled";
import { setLang } from "./i18n";
import type { FxExitUnsettled, FxStanding } from "./api";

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

// The Service says "the positions cannot be read" in a field of its own (positions_unread / unread_since), apart from "not read yet" (design 2026-12-30-unsettled-screen, 22本目).
const unreadOf = (minutes: number, extra: Partial<FxStanding> = {}) => stand("USD_JPY", { held_unlisted: null, checked_at: null, positions_unread: true, unread_since: SENT + 60_000 - minutes * 60_000, ...extra });

it("says 'the positions cannot be read' instead of 'being checked' when the Service says so, with how long, in both languages", () => {
  const now = SENT + 60_000;
  const unread = unsettledOf("a1", [unreadOf(4)])[0];
  expect(unread).toMatchObject({ heldUnlisted: null, unread: true, unreadSince: now - 4 * 60_000 });
  expect(unsettledText(unread, now)).toBe("結果が分からない新規の注文があります。建玉を読めないので、この注文は結果が分からないまま残し、新しい新規を送らずに待っています（4分前から）。取引先の画面で建玉を確かめてください。送ってから1分。");
  expect(unsettledText(unsettledOf("a1", [unreadOf(4, { unread_since: null })])[0], now)).toContain("建玉を読めないので、この注文は結果が分からないまま残し、新しい新規を送らずに待っています。取引先の画面で");
  setLang("en");
  expect(unsettledText(unread, now)).toBe("There is an entry order whose result is not known. Positions cannot be read, so this order stays unresolved and no new entry is sent (since 4min ago). Check your positions on the broker's screen. Sent 1min ago.");
  expect(unsettledText(unread, now)).not.toMatch(JAPANESE);
  // Not read yet (the field says false, or an older Service has none): still 'being checked'.
  setLang("ja");
  expect(unsettledText(one({ held_unlisted: null, positions_unread: false, unread_since: null }), now)).toContain("確認中です");
  expect(unsettledText(one({ held_unlisted: null }), now)).toContain("確認中です");
});

it("puts the unreadable positions over the screen from 10 minutes on, and before that in the row only", () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    vi.setSystemTime(SENT + 60_000);
    const young = unsettledOf("a1", [unreadOf(9)]);
    const view = render(<UnsettledContext.Provider value={young}><UnsettledBand pairText={p => p.replace("_", "/")} /></UnsettledContext.Provider>);
    expect(screen.queryByRole("alert")).toBeNull();
    view.unmount();
    render(<UnsettledContext.Provider value={unsettledOf("a1", [unreadOf(10), stand("EUR_JPY", { held_unlisted: true, checked_at: SENT })])}><UnsettledBand pairText={p => p.replace("_", "/")} /></UnsettledContext.Provider>);
    const bands = screen.getAllByRole("alert");
    expect(bands).toHaveLength(2);
    expect(bands[0].textContent).toContain("EUR/JPY・s47 版4");
    expect(bands[1].textContent).toBe("結果が分からない新規の注文があり、建玉を10分以上読めていません: USD/JPY・s47 版4。この注文は結果が分からないまま残し、新しい新規を送らずに待っています。取引先の画面で建玉を確かめてください。");
    expect(within(bands[1]).queryByRole("button")).toBeNull();
  } finally { vi.useRealTimers(); }
});

it("says the unreadable positions before 'none found' for a binding, and marks the note", () => {
  const list = unsettledOf("a1", [stand("USD_JPY", { held_unlisted: false, checked_at: SENT }), unreadOf(2)]);
  expect(unsettledFor(list, "USD_JPY", "s47")?.unread).toBe(true);
  const { container } = render(<table><tbody><UnsettledRow unsettled={list[1]} columns={3} /></tbody></table>);
  const note = container.querySelector("p.fx-unsettled-note");
  expect(note?.getAttribute("data-positions-unread")).toBe("true");
  expect(note?.className).toContain("fx-unsettled-note-held");
});

// @ts-expect-error node:fs has no types here
const fs: { readFileSync: (path: string, enc: string) => string } = await import("node:fs");

// A close of an automatic entry whose result is not known, or that was stopped (`exit_unsettled`; 全自動の決済まわり): the facts, flat, and what the person does.
const held = (id: string, pair: string, exit: unknown): FxStanding => ({ plan_id: id, pair, strategy: { id: "s47", version: 4 }, stands: "HELD", exit_unsettled: exit as FxExitUnsettled | null });
const exitOf = (e: Partial<FxExitUnsettled> & { kind: FxExitUnsettled["kind"] }) => exitUnsettledOf("a1", [held("p1", "USD_JPY", { stop: "RESTING", ...e, ...(e.kind === "OVER_SIZE" ? {} : { since: SENT }) })])[0];

it("reads a close only from a Service that gives the field, and leaves out null, an absent field and a kind it does not know", () => {
  expect(exitUnsettledOf("a1", [held("p1", "USD_JPY", null), stand("EUR_JPY", { held_unlisted: false })])).toEqual([]);
  // A kind it does not know is not guessed and not hidden: a close to check, nothing more claimed (no time, no size).
  expect(exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "SOMETHING_NEW", since: SENT, stop: "RESTING" })])).toMatchObject([{ kind: "OTHER", since: null, stop: "RESTING", wanted: null, held: null }]);
  expect(exitUnsettledOf("a1", undefined)).toEqual([]);
  expect(exitOf({ kind: "CLOSE_UNKNOWN", stop: "MISSING" })).toMatchObject({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING", wanted: null, held: null });
  // A stop state it does not know is not guessed: nothing is said of the stop.
  expect(exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "PART_UNKNOWN", since: SENT, stop: "FUTURE" })])[0].stop).toBeUndefined();
  expect(exitOf({ kind: "OVER_SIZE", wanted: "300", held: "200" })).toMatchObject({ kind: "OVER_SIZE", since: null, wanted: "300", held: "200" });
});

it("says the three facts and the stop's state flat, with what the person does, in both languages", () => {
  const now = SENT + 5 * 60_000;
  expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop: "RESTING" }), now)).toBe("全自動の決済を送りましたが、結果を確かめられていません。決済が済んだとは限りません。新しい決済は送らず、確かめ続けます。送ってから5分。外した損切りは付け直しました。決済が済んでいた時は、その損切りの注文が取引先に残ることがあります。取引先の画面で、建玉と注文を確かめてください。");
  expect(exitText(exitOf({ kind: "PART_UNKNOWN", stop: "MISSING" }), now)).toBe("全自動の一部の決済を送りましたが、結果を確かめられていません。決済が済んだとは限りません。新しい決済は送らず、確かめ続けます。送ってから5分。外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。取引先の画面で、建玉と注文を確かめてください。");
  expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop: "NOT_PLACEABLE" }), now)).toContain("外した損切りは付け直していません（QuantsDig が最後に受け取ったレートが、元の損切りの値を越えていたため。このレートは古いことがあります）。建玉が残っていれば、損切りの無い状態です。");
  expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop: "UNVERIFIED" }), now)).toContain("外した損切りの付け直しを送りましたが、受け付けられたかを確かめられていません。損切りが付いているかは分かりません。");
  expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop: "NONE" }), now)).toContain("この取引の規則には、損切りがもともとありません。");
  // A state of the stop that is not known here (or not given) is said as not known, and no state is said as protected or done.
  const unknown = exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "UNKNOWN" })])[0];
  expect(exitText(unknown, now)).toContain("損切りが付いているかは分かりません。");
  for (const stop of ["RESTING", "MISSING", "NOT_PLACEABLE", "NONE", "UNVERIFIED"] as const) expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop }), now)).not.toMatch(/完了|保護|守られ/);
  // A stop that rests and was not put again (`stop_size` null) is not said to be.
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "RESTING", stop_size: null, position_size: "100" }), now)).toContain("QuantsDig の記録では、損切りの注文が取引先で待っています。");
  expect(exitText(exitOf({ kind: "OVER_SIZE", wanted: "300", held: "200", stop: "RESTING" }), now)).toBe("規則の決済の量（300通貨）が、QuantsDig の記録から数えた建玉（200通貨。取引先の数と違うことがあります）より多いので、決済を送らずに止めました。取引先の画面で、建玉と注文を確かめてください。");
  expect(exitText(exitOf({ kind: "OVER_SIZE", stop: "RESTING" }), now)).toBe("規則の決済の量が、QuantsDig の記録から数えた建玉より多いので、決済を送らずに止めました。取引先の画面で、建玉と注文を確かめてください。");
  const other = exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "SOMETHING_NEW", since: SENT, stop: "RESTING" })])[0];
  expect(exitText(other, now)).toBe("全自動の決済で確かめる事があります。取引先の画面で、建玉と注文を確かめてください。");
  setLang("en");
  expect(exitText(other, now)).toBe("There is something to check about an automatic close. Check the positions and orders on the broker's own screen.");
  expect(exitText(exitOf({ kind: "CLOSE_UNKNOWN", stop: "MISSING" }), now)).toBe("An automatic close was sent, but its result is not confirmed. It may not have gone through. No new close is sent; QuantsDig keeps checking. Sent 5min ago. The stop-loss taken off for it has not been put again. If the position is still open, it has no stop-loss. Check the positions and orders on the broker's own screen.");
  expect(exitText(exitOf({ kind: "OVER_SIZE", wanted: "300", held: "200" }), now)).toBe("The rule's close size (300 units) is larger than the position counted from QuantsDig's records (200 units; the broker's count can differ), so the close was not sent and is stopped. Check the positions and orders on the broker's own screen.");
  for (const kind of ["CLOSE_UNKNOWN", "PART_UNKNOWN", "OVER_SIZE"] as const) for (const stop of ["RESTING", "MISSING", "NOT_PLACEABLE", "NONE", "UNVERIFIED"] as const)
    expect(exitText(exitOf({ kind, stop, wanted: "3", held: "2" }), now)).not.toMatch(JAPANESE);
});

it("puts the note in a row under the binding and a line over the screen for each thing said of the stop while a close is not known, and one for a stopped close with no stop, with no button", () => {
  const exits = exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "RESTING" }), held("p2", "EUR_JPY", { kind: "PART_UNKNOWN", since: SENT, stop: "UNVERIFIED" }),
    held("p3", "GBP_JPY", { kind: "OVER_SIZE", stop: "MISSING", wanted: "3", held: "2" })]);
  expect(exitsFor(exits, "EUR_JPY", "s47")).toHaveLength(1);
  expect(exitsFor(exits, "AUD_JPY", "s47")).toEqual([]);
  const { container } = render(<ExitUnsettledContext.Provider value={exits}>
    <table><tbody><ExitRow exits={exitsFor(exits, "USD_JPY", "s47")} columns={5} /></tbody></table>
    <UnsettledBand pairText={p => p.replace("_", "/")} />
  </ExitUnsettledContext.Provider>);
  expect(container.querySelector("tr.fx-unsettled-row td")?.getAttribute("colspan")).toBe("5");
  const note = screen.getByRole("note");
  expect(note.getAttribute("data-exit-kind")).toBe("CLOSE_UNKNOWN");
  expect(note.className).not.toContain("fx-unsettled-note-held");
  const bands = screen.getAllByRole("alert");
  expect(bands.map(b => b.textContent)).toEqual([
    "全自動の決済の結果を確かめられていません: USD/JPY・s47 版4。外した損切りは付け直しました。決済が済んでいた時は、その損切りの注文が取引先に残ることがあります。取引先の画面で、建玉と注文を確かめてください。",
    "全自動の一部の決済の結果を確かめられていません: EUR/JPY・s47 版4。外した損切りの付け直しを送りましたが、受け付けられたかを確かめられていません。損切りが付いているかは分かりません。取引先の画面で、建玉と注文を確かめてください。",
    "損切りが付いていない、一部にしか付いていない、または付いているか確かめられない建玉があります: GBP/JPY・s47 版4。取引先の画面で、建玉と注文を確かめてください。",
  ]);
  for (const band of bands) expect(within(band).queryByRole("button")).toBeNull();
});

it("says a close that is not known over the screen whatever its stop, the same words once for several, and nothing when the fact is gone; a stop that is missing marks the row", () => {
  const exits = exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "RESTING" }), held("p2", "EUR_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "NONE" }), held("p3", "GBP_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "NONE" })]);
  render(<ExitUnsettledContext.Provider value={exits}><UnsettledBand pairText={p => p} /></ExitUnsettledContext.Provider>);
  expect(screen.getAllByRole("alert")).toHaveLength(2);
  expect(screen.getAllByRole("alert")[1].textContent).toContain("EUR_JPY・s47 版4、GBP_JPY・s47 版4。この取引の規則には、損切りがもともとありません。");
  cleanup();
  render(<ExitUnsettledContext.Provider value={exitUnsettledOf("a1", [held("p1", "USD_JPY", null)])}><UnsettledBand pairText={p => p} /></ExitUnsettledContext.Provider>);
  expect(screen.queryByRole("alert")).toBeNull();
  cleanup();
  const missing = exitUnsettledOf("a1", [held("p1", "USD_JPY", { kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING" })]);
  const { container } = render(<table><tbody><ExitRow exits={missing} columns={3} /></tbody></table>);
  expect(container.querySelector("p.fx-unsettled-note")?.className).toContain("fx-unsettled-note-held");
});

// The shape the Service gives (part-close side): OVER_SIZE has `stop: null` and the sizes as the ledger counts them; a part's stop put again covers the size that should remain.
const raw = (e: Record<string, unknown>) => exitUnsettledOf("a1", [held("p1", "USD_JPY", e)])[0];

it("reads an OVER_SIZE row as the Service gives it (stop null, sizes as text, the ledger's count) and does not say the position size is the broker's", () => {
  const e = raw({ kind: "OVER_SIZE", since: SENT, stop: null, wanted: "150", held: "100" });
  expect(e).toMatchObject({ kind: "OVER_SIZE", since: null, stop: undefined, wanted: "150", held: "100" });
  expect(exitText(e, SENT)).toBe("規則の決済の量（150通貨）が、QuantsDig の記録から数えた建玉（100通貨。取引先の数と違うことがあります）より多いので、決済を送らずに止めました。取引先の画面で、建玉と注文を確かめてください。");
  expect(exitText(raw({ kind: "OVER_SIZE", since: SENT, stop: null, wanted: null, held: "100" }), SENT)).toBe("規則の決済の量が、QuantsDig の記録から数えた建玉より多いので、決済を送らずに止めました。取引先の画面で、建玉と注文を確かめてください。");
  expect(exitText(e, SENT)).not.toContain("送ってから");
});

it("says a stop put again covers only the size that should remain, even when it rests, and puts it in the band; nothing when the field is not given or it covers the position", () => {
  const now = SENT + 60_000;
  const short = raw({ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "50", position_size: "100" });
  expect(exitText(short, now)).toBe("全自動の一部の決済を送りましたが、結果を確かめられていません。決済が済んだとは限りません。新しい決済は送らず、確かめ続けます。送ってから1分。付け直した損切りは50通貨分だけです。決済が通っていなければ、残りの建玉には損切りがありません。取引先の画面で、建玉と注文を確かめてください。");
  // The position was not read yet (null): the same fact without a number. No stop put again (stop_size null): nothing is said of a size.
  expect(exitText(raw({ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "50", position_size: null }), now)).toContain("付け直した損切りは、残るはずの数量の分だけです。決済が通っていなければ、残りの建玉には損切りがありません。");
  expect(exitText(raw({ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: null, position_size: "100" }), now)).not.toContain("付け直した損切りは");
  // Not given by the Service (undefined), or covering the whole position: no size is said.
  for (const e of [{ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING" }, { kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "100", position_size: "100" }])
    expect(exitText(raw(e), now)).not.toContain("付け直した損切りは");
  // A part whose stop covers the position read: said to be for what should remain (the Service puts it for the lot less the part), not as the one taken off.
  for (const e of [{ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING" }, { kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "50", position_size: "50" }])
    expect(exitText(raw(e), now)).toContain("損切りは、この決済の後に残るはずの数量の分だけ付け直しました。");
  // A close of all of it whose stop covers less than the position read: said, and only when both sizes are known.
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "10", position_size: "100" }), now)).toContain("付け直した損切りは10通貨分だけです。");
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "10", position_size: null }), now)).toContain("外した損切りは付け直しました。");
  const exits = [short, raw({ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "100", position_size: "100" })];
  const { container } = render(<ExitUnsettledContext.Provider value={exits}><table><tbody><ExitRow exits={[short]} columns={3} /></tbody></table><UnsettledBand pairText={p => p.replace("_", "/")} /></ExitUnsettledContext.Provider>);
  expect(container.querySelector("p.fx-unsettled-note")?.className).toContain("fx-unsettled-note-held");
  expect(screen.getAllByRole("alert").map(b => b.textContent?.includes("付け直した損切りは50通貨分だけです。"))).toEqual([true, false]);
  setLang("en");
  expect(exitText(short, now)).toContain("The stop-loss put again covers only 50 units. If the close did not go through, the rest of the position has no stop-loss.");
  expect(exitText(raw({ kind: "PART_UNKNOWN", since: SENT, stop: "RESTING", stop_size: "50", position_size: null }), now)).toContain("covers only the size that should remain.");
  expect(exitText(short, now)).not.toMatch(JAPANESE);
});

it("says why the stop was not put again, and does not say that none rests before the Service has looked", () => {
  const now = SENT + 60_000;
  const e = raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "UNKNOWN", stop_not_put: "PROTECTION_UNKNOWN", stop_size: null, position_size: "100" });
  expect(exitText(e, now)).toContain("損切りが付いているかは分かりません。付け直さなかった理由: この建玉を閉じる注文が、取引先にもう無いと確かめられないため。取引先の画面で");
  expect(exitText(raw({ kind: "PART_UNKNOWN", since: SENT, stop: "MISSING", stop_not_put: "SIZE_DIFFERS", stop_size: null, position_size: "90" }), now)).toContain("外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。付け直さなかった理由: 取引先の建玉の数量が、見込みの数量と合わないため。");
  // A value already passed is said once; a reason that is not known here is left out.
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "NOT_PLACEABLE", stop_not_put: "NOT_PLACEABLE" }), now)).not.toContain("付け直さなかった理由");
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING", stop_not_put: "SOMETHING_NEW" }), now)).not.toContain("付け直さなかった理由");
  // Just started: no reason, no stop put, not looked at yet. One that was put and refused (a size, no reason) is missing.
  const started = raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING", stop_not_put: null, stop_size: null, position_size: null });
  expect(exitText(started, now)).toContain("損切りが付いているかは分かりません。");
  expect(exitText(started, now)).not.toContain("付け直せていません");
  expect(exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING", stop_not_put: null, stop_size: "100", position_size: "100" }), now)).toContain("外した損切りは付け直せていません。");
  setLang("en");
  for (const why of ["NO_POSITION_NUMBER", "POSITION_DIFFERS", "SIZE_DIFFERS", "SIZE_UNKNOWN", "PROTECTION_UNKNOWN", "CLOSE_KNOWN"]) {
    const text = exitText(raw({ kind: "CLOSE_UNKNOWN", since: SENT, stop: "MISSING", stop_not_put: why }), now);
    expect(text).toContain("It was not put again because");
    expect(text).not.toMatch(JAPANESE);
  }
});

it("has words for every reason the Service gives for a stop not put again", () => {
  const rust = fs.readFileSync("../crates/qrp-cli/src/fx_auto.rs", "utf8");
  const codes = [...rust.matchAll(/NotPut\("([A-Z_]+)"\)|Err\("(SIZE_[A-Z_]+)"\)|Some\("(NO_POSITION_NUMBER|POSITION_DIFFERS|PROTECTION_UNKNOWN)"\)/g)].map(m => m[1] ?? m[2] ?? m[3]);
  expect(new Set(codes).size).toBeGreaterThanOrEqual(7);
  expect(codes.filter(c => !notPutKnown(c))).toEqual([]);
});

it("says a stop left with its position gone, and one that covers less than the position once the close is known, in the row and over the screen", () => {
  const left = raw({ kind: "STOP_LEFT", since: SENT, stop: "RESTING", stop_size: "100", position: "77", stop_client_id: "c" });
  const short = raw({ kind: "STOP_SHORT", since: SENT, stop: "RESTING", stop_size: "70", position_size: "100", position: "78" });
  expect(exitText(left, SENT)).toBe("全自動の決済は結果が分からないままでしたが、建玉はもう無くなった見込みです。その間に送った損切りが、建玉の無いまま取引先に残っているかもしれません。建玉の番号は77、送った損切りは100通貨分です。QuantsDig はこの損切りを取り消しません。取引先の画面で、建玉が無い事を確かめてから、この損切りが残っていれば取り消してください。建玉がある間は、取り消さないでください。");
  expect(exitText(short, SENT)).toBe("全自動の一部の決済は、済んでいなかった事が分かりました。その間に送った損切りは、残るはずだった数量の分だけで、建玉の全量には付いていません。建玉の番号は78、送った損切りは70通貨分です。QuantsDig は損切りを重ねて付けません。取引先の画面で、建玉と注文を確かめてください。");
  // Sent and not known to be taken: said so, and the position is never said to be covered.
  expect(exitText(raw({ kind: "STOP_SHORT", since: SENT, stop: "UNVERIFIED", stop_size: "70", position_size: "100", position: "78" }), SENT)).toContain("受け付けられたかを確かめられていません。");
  // A short stop does not say to cancel: it guards what it covers.
  expect(exitText(short, SENT)).not.toContain("取り消して");
  const { container } = render(<ExitUnsettledContext.Provider value={[left, short]}><table><tbody><ExitRow exits={[left]} columns={3} /></tbody></table><UnsettledBand pairText={p => p.replace("_", "/")} /></ExitUnsettledContext.Provider>);
  expect(container.querySelector("p.fx-unsettled-note")?.className).toContain("fx-unsettled-note-held");
  expect(screen.getAllByRole("alert").map(b => b.textContent)).toEqual([
    "全自動の一部の決済が済んでいなかったので、その間に送った損切りは、建玉の全量には付いていません: USD/JPY・s47 版4。QuantsDig は損切りを重ねて付けません。取引先の画面で、建玉と注文を確かめてください。",
    "建玉が無くなった見込みで、全自動で付け直した損切りだけが取引先に残っているかもしれません: USD/JPY・s47 版4。QuantsDig はこの損切りを取り消しません。取引先の画面で、建玉が無い事を確かめてから、この損切りが残っていれば取り消してください。建玉がある間は、取り消さないでください。",
  ]);
  setLang("en");
  for (const e of [left, short]) expect(exitText(e, SENT)).not.toMatch(JAPANESE);
  // The list of positions can be behind: the stop is to be cancelled only once the position is seen to be gone.
  expect(exitText(left, SENT)).toMatch(/first make sure the position is gone; only then cancel this stop-loss/);
});

it("does not say of a stop's value that the rate is past it now: the last rate received can be old", () => {
  for (const lang of ["ja", "en"] as const) {
    setLang(lang);
    for (const kind of ["CLOSE_UNKNOWN", "PART_UNKNOWN", "OVER_SIZE"]) {
      const text = exitText(raw({ kind, since: SENT, stop: "NOT_PLACEABLE", stop_not_put: "NOT_PLACEABLE" }), SENT);
      expect(text).toMatch(lang === "ja" ? /最後に受け取ったレート.*古いことがあります/ : /the last rate QuantsDig received was past.*that rate can be old/);
      expect(text).not.toMatch(/今のレート|already passed/);
    }
  }
});
