import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { AutoCell, autoText, unmarkFacts } from "./FxAutoMark";
import { LedgerContext, type HeldOutside } from "./FxLedger";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { accountApi, fxViewApi, qqlApi, setupApi, type FxWatchRow } from "./api";

afterEach(() => { vi.restoreAllMocks(); cleanup(); setLang("ja"); });

const row = (auto: FxWatchRow["auto"]): FxWatchRow => ({
  strategy: { id: "s50", version: 2 }, signal: true, since: 1, changed: 1, checked: null, last_bar: null, error: null,
  calls: [], total_calls: 0, auto,
});
const mark = { account: "a1", size: "100", cross_pips: "0.3", marked_at: 1 };

// A mark is taken off and put on from any device that reaches the Service (the user 2026-12-19).
test("a mark is taken off, and offered to be put on, on any device", async () => {
  const sent = vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
  const done = vi.fn();
  const { unmount } = render(<AutoCell pair="USD_JPY" binding={row(mark)} name="EMAの交差" busy={false} done={done} failed={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 の自動の印を外す" }));
  await waitFor(() => expect(done).toHaveBeenCalled());
  expect(sent).toHaveBeenCalledWith("USD_JPY", "s50", null);
  unmount();

  // Once the mark is off, what that did and did not do is said beside the binding.
  const cell = (auto: FxWatchRow["auto"]) => <AutoCell pair="USD_JPY" binding={row(auto)} name="EMAの交差" busy={false} done={done} failed={() => {}} />;
  const shown = render(cell(mark));
  expect(screen.queryByRole("status")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 の自動の印を外す" }));
  await waitFor(() => expect(sent).toHaveBeenCalledTimes(2));
  shown.rerender(cell(null));
  expect((await screen.findByRole("status")).textContent).toContain("印を外しました。印を外すと新しい建ては止まりますが、持っている建玉と待っている指値はすぐには消えず");
  expect((await screen.findByRole("status")).textContent).toContain("結果が分からない新規の注文があるときは、印を外すと、QuantsDig はその注文の結果を追うのをやめます。付け直す前に、取引先の画面で建玉があるか確かめてください。");
  shown.unmount();

  render(<AutoCell pair="USD_JPY" binding={row(null)} name="EMAの交差" busy={false} done={done} failed={() => {}} />);
  expect(screen.getByText("合図だけ")).toBeTruthy();
  expect(screen.getByRole("button", { name: "EMAの交差 を自動にする" })).toBeTruthy();
});

// What the Service answers a device that is not the owner's is shown where the other failures are.
test("a refusal to take the mark off is told", async () => {
  vi.spyOn(fxViewApi, "mark").mockRejectedValue(new Error("自宅LANの端末からはできません"));
  const failed = vi.fn();
  render(<AutoCell pair="USD_JPY" binding={row(mark)} name="EMAの交差" busy={false} done={() => {}} failed={failed} />);
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 の自動の印を外す" }));
  await waitFor(() => expect(failed).toHaveBeenCalledWith("自宅LANの端末からはできません"));
});

// The made-up pair marks for its made-up account alone (runtime.md 1.6.2 にせの約定), said 合成; the real accounts are not offered.
test("the made-up pair's mark offers its made-up account alone and says its fills are made up", async () => {
  const listed = vi.spyOn(accountApi, "list");
  vi.spyOn(setupApi, "snapshot").mockResolvedValue({ fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: { account_id: "x1", name: "DIG の模擬の口座", provider: "synth-fx", env: "PAPER", stage: 2 } } } as unknown as Awaited<ReturnType<typeof setupApi.snapshot>>);
  const sent = vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
  render(<AutoCell pair="XTS_JPY" binding={row(null)} name="EMAの交差" busy={false} done={() => {}} failed={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 を自動にする" }));
  expect(await screen.findByRole("option", { name: "DIG の模擬の口座（x1）" })).toBeTruthy();
  expect(screen.getByText(/合成（作りものの約定）: 架空のペアの模擬の口座に送ります/)).toBeTruthy();
  expect(listed).not.toHaveBeenCalled();
  fireEvent.change(screen.getByPlaceholderText("例 1000"), { target: { value: "1000" } });
  fireEvent.click(screen.getByRole("button", { name: /^自動にする|印を付ける/ }));
  await waitFor(() => expect(sent).toHaveBeenCalled());
  expect(sent.mock.calls[0][0]).toBe("XTS_JPY");
  expect(sent.mock.calls[0][2]).toMatchObject({ account: "x1", size: "1000" });
});

// A field the person emptied is not filled in for them: the mark waits for a value (it used to send 0.3 without saying).
test("an emptied crossing width is not replaced by 0.3: the reason shows and the mark is not made until a value is typed", async () => {
  vi.spyOn(setupApi, "snapshot").mockResolvedValue({ fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: { account_id: "x1", name: "DIG の模擬の口座", provider: "synth-fx", env: "PAPER", stage: 2 } } } as unknown as Awaited<ReturnType<typeof setupApi.snapshot>>);
  const sent = vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
  render(<AutoCell pair="XTS_JPY" binding={row(null)} name="EMAの交差" busy={false} done={() => {}} failed={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 を自動にする" }));
  expect(await screen.findByRole("option", { name: "DIG の模擬の口座（x1）" })).toBeTruthy();
  fireEvent.change(screen.getByPlaceholderText("例 1000"), { target: { value: "1000" } });
  fireEvent.change(screen.getByLabelText(/^指値を今の値から越えて置く幅/), { target: { value: "" } });
  expect(screen.getByRole("alert").textContent).toBe("この欄が空です。値（0.3 など）を入れてください。空のままでは印を付けません。");
  expect(screen.getByRole("button", { name: /^自動にする|印を付ける/ })).toBeDisabled();
  expect(sent).not.toHaveBeenCalled();
  fireEvent.change(screen.getByLabelText(/^指値を今の値から越えて置く幅/), { target: { value: "0.5" } });
  fireEvent.click(screen.getByRole("button", { name: /^自動にする|印を付ける/ }));
  await waitFor(() => expect(sent).toHaveBeenCalled());
  expect(sent.mock.calls[0][2]).toMatchObject({ size: "1000", cross_pips: "0.5" });
  expect(rawKeysIn(document.body.textContent ?? "")).toEqual([]);
});

test("the saved width the limit crosses is shown as saved (not rounded, not replaced), and left out only when the Service gives none", () => {
  for (const cross of ["0.3", "0.30", "1", "2.5"]) expect(autoText({ ...mark, cross_pips: cross } as never, "口座A")).toBe(`自動（口座A・1回 100通貨・今の値を越えて指値を置く幅 ${cross}pips）`);
  expect(autoText({ ...mark, cross_pips: undefined } as never, "口座A")).toBe("自動（口座A・1回 100通貨）");
});

// The mark's cell and its dialog of terms, read in English (旧番号 2141): no Japanese is left and no key shows through.
test("the mark's cell, its status after taking it off and the dialog of terms read in English", async () => {
  const written = /[\u3040-\u30ff\u3400-\u9fff]/;
  expect(autoText({ ...mark, guard_stop_pips: "20" } as never, "口座A")).toBe("自動（口座A・1回 100通貨・今の値を越えて指値を置く幅 0.3pips・保険の損切り 20pips）");
  setLang("en");
  expect(autoText({ ...mark, size: "1000", guard_stop_pips: "20" } as never, "Account A")).toBe("Auto (Account A · 1,000 units per entry · limit placed 0.3 pips beyond the price · safety stop-loss 20 pips)");
  vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
  const done = vi.fn();
  const cell = (auto: FxWatchRow["auto"]) => <AutoCell pair="USD_JPY" binding={row(auto)} name="EMA cross" busy={false} done={done} failed={() => {}} />;
  const shown = render(cell(mark));
  expect(screen.getByRole("button", { name: "Take the automatic mark off EMA cross" })).toHaveTextContent("Take the mark off");
  fireEvent.click(screen.getByRole("button", { name: "Take the automatic mark off EMA cross" }));
  await waitFor(() => expect(done).toHaveBeenCalled());
  shown.rerender(cell(null));
  const status = (await screen.findByRole("status")).textContent ?? "";
  expect(status).toContain("The mark was taken off. Taking the mark off stops new entries");
  expect(status).toContain("“Close all”");
  expect(written.test(status)).toBe(false);
  expect(screen.getByText("Signal only")).toBeTruthy();
});

test("the dialog of a new mark reads in English: the terms, the fields, the stop-loss warning and the note on the safety stop", async () => {
  setLang("en");
  vi.spyOn(accountApi, "list").mockResolvedValue({ accounts: [] } as never);
  vi.spyOn(qqlApi, "runQuery").mockResolvedValue({ columns: ["worst_pips"], rows: [[-12], [-25], [-8], [-40]], total_rows: 4, truncated: false } as never);
  render(<AutoCell pair="USD_JPY" binding={{ ...row(null), has_stop_loss: false }} name="EMA cross" busy={false} done={() => {}} failed={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "Make EMA cross automatic" }));
  const dialog = await screen.findByRole("dialog", { name: "Make EMA cross automatic" });
  const text = () => dialog.textContent ?? "";
  expect(text()).toContain("From the signals of EMA cross (s50 version 2), orders are sent to the account you choose.");
  expect(text()).toContain("This rule has no stop-loss.");
  expect(await within(dialog).findByRole("option", { name: "There is no GMO Coin account at order stage 2 or higher" })).toBeTruthy();
  expect(within(dialog).getByPlaceholderText("e.g. 1000")).toBeTruthy();
  expect(within(dialog).getByText(/^Safety stop-loss \(pips, optional\)/)).toBeTruthy();
  expect(within(dialog).getByPlaceholderText("Left empty, none is attached")).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: "Make automatic" })).toBeDisabled();
  fireEvent.change(within(dialog).getByLabelText(/^How far beyond the current price/), { target: { value: "" } });
  expect(within(dialog).getByRole("alert").textContent).toBe("This field is empty. Enter a value (such as 0.3). The mark is not made while it is empty.");
  fireEvent.change(within(dialog).getByLabelText(/^How far beyond the current price/), { target: { value: "0.3" } });
  expect(text()).toContain("How the safety stop-loss differs from the trial");
  await waitFor(() => expect(text()).toContain("how far 4 trades moved against the entry before they were settled: the largest 40.0 pips; 1 in 10 went 35.5 pips or more; half went 18.5 pips or more."));
  expect(text()).toContain("In the trial of the last year (");
  expect(text().match(/[\u3040-\u30ff\u3400-\u9fff]+/g)).toBeNull();
  expect(rawKeysIn(text())).toEqual([]);
});

test("says in English too that taking the mark off stops following an entry order with no known result", () => {
  setLang("en");
  expect(unmarkFacts()).toContain("If an entry order has no known result, taking the mark off makes QuantsDig stop following it. Before putting the mark back, check at the broker whether a position was opened.");
});

describe("what taking a mark off says while the ledger of the automatic orders cannot be found or read", () => {
  const stoppedFact = { account: "a1", name: "GMO", kind: "auto" as const, state: "MISSING" as const, since: null, checkedAt: 1, months: [] };
  const done = vi.fn();
  const cell = (auto: FxWatchRow["auto"], ctx: { facts: typeof stoppedFact[]; read: (a: string) => boolean }) =>
    <LedgerContext.Provider value={ctx}><AutoCell pair="USD_JPY" binding={row(auto)} name="EMA cross" busy={false} done={done} failed={() => {}} /></LedgerContext.Provider>;
  const press = async (ctx: Parameters<typeof cell>[1]) => {
    vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
    const shown = render(cell(mark, ctx));
    fireEvent.click(screen.getByRole("button", { name: /EMA cross/ }));
    await waitFor(() => expect(done).toHaveBeenCalled());
    shown.rerender(cell(null, ctx));
    return (await screen.findByRole("status")).textContent ?? "";
  };
  test("says the mark stays off, that no close is sent, and to check the broker; and does not say the usual (a close by the signal, no longer following an entry)", async () => {
    const said = await press({ facts: [stoppedFact], read: () => true });
    expect(said).toContain("印を外しました。再開の後も、印は外れたままです。");
    expect(said).toContain("決済も出ません。取引先の画面で、建玉と注文を確かめてください。");
    expect(said).not.toContain("合図が手じまいを言ったときに決済します");
    expect(said).not.toContain("結果を追うのをやめます");
  });
  test("the same in English", async () => {
    setLang("en");
    const said = await press({ facts: [stoppedFact], read: () => true });
    expect(said).toContain("It stays off after the ledger is recreated");
    expect(said).toContain("no close is sent either");
    expect(said).not.toContain("they are settled when the signal says to close");
    expect(said).not.toContain("stop following it");
  });
  test("says the usual when the ledger is fine, and the usual with a word that it was not checked yet when it was not read", async () => {
    expect(await press({ facts: [], read: () => true })).toContain("合図が手じまいを言ったときに決済します");
    cleanup();
    const unread = await press({ facts: [], read: () => false });
    expect(unread).toContain("合図が手じまいを言ったときに決済します");
    expect(unread).toContain("全自動の記録の状態は、まだ確かめられていません。記録が見つからない・読めない間は、上の決済は出ません。");
  });
  test("the note said before the mark is taken off (unmarkFacts as the marked bindings say it) says the same for a stopped ledger", () => {
    expect(unmarkFacts("stopped", true)).toContain("印を外しても決済は出ません");
    setLang("en");
    expect(unmarkFacts("stopped", true)).toContain("no close is sent even with the mark off");
  });
});

test("the usual sentence of a mark taken off is as it was when the record has every position; a position the record does not have (left after the ledger was recreated, or opened outside) is said first, with or without the mark, and a signal does not close it", () => {
  const usual = unmarkFacts("ok");
  expect(usual).toBe(unmarkFacts("ok", false, 0));
  expect(usual).toContain("持っている建玉と待っている指値はすぐには消えず、合図が手じまいを言ったときに決済します");
  expect(usual).not.toContain("記録に無い建玉");
  for (const ledger of ["ok", "unknown"] as const) for (const before of [false, true]) {
    const said = unmarkFacts(ledger, before, 2);
    expect(said.startsWith("QuantsDig の記録に無い建玉が2件あります。合図が手じまいを言っても、これらは決済しません。取引先の画面で決済してください。")).toBe(true);
    expect(said).toContain(usual);
  }
  setLang("en");
  const en = unmarkFacts("ok", false, 2);
  expect(en).toMatch(/^There are 2 position\(s\) at the broker that are not in QuantsDig's record\. They are not closed even when a signal says to close; close them on the broker's screen\./);
  expect(en).toContain(unmarkFacts("ok"));
  expect(unmarkFacts("ok")).not.toContain("not in QuantsDig's record");
});

test("after a mark is taken off the words are about the account it was for: positions the record does not have there are said first, not read says so, and none says the usual words alone", async () => {
  vi.spyOn(fxViewApi, "mark").mockResolvedValue({ pairs: {} });
  const run = async (outsideOf: (a: string) => HeldOutside) => {
    cleanup();
    const done = vi.fn();
    const cell = (auto: FxWatchRow["auto"]) => <AutoCell pair="USD_JPY" binding={row(auto)} name="EMAの交差" busy={false} done={done} failed={() => {}} outsideOf={outsideOf} />;
    const shown = render(cell(mark));
    fireEvent.click(screen.getByRole("button", { name: /EMAの交差/ }));
    await waitFor(() => expect(done).toHaveBeenCalled());
    shown.rerender(cell(null));
    return (await screen.findByRole("status")).textContent ?? "";
  };
  const asked: string[] = [];
  const said = await run(a => { asked.push(a); return { state: "read", n: 2 }; });
  expect(said).toContain("QuantsDig の記録に無い建玉が2件あります。合図が手じまいを言っても、これらは決済しません。");
  expect(asked.at(-1)).toBe("a1");
  expect(await run(() => ({ state: "unread" }))).toContain("取引先の建玉をまだ読めていないので、記録に無い建玉があるかは分かりません。");
  expect(await run(() => ({ state: "pending" }))).toContain("取引先の建玉をまだ読めていないので、記録に無い建玉があるかは分かりません。");
  const none = await run(() => ({ state: "read", n: 0 }));
  expect(none).toBe(`印を外しました。${unmarkFacts("ok")}`);
  expect(none).not.toContain("記録に無い建玉");
  setLang("en");
  expect(await run(() => ({ state: "unread" }))).toContain("have not been read, so it is not known whether there are positions that are not in QuantsDig's record.");
});
