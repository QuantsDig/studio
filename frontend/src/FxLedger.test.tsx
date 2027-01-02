import { cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { LedgerBand, autoLedgerOf, ledgerFactsOf, refusalText, useHeldOutside, warningText, type LedgerFact } from "./FxLedger";
import { setLang } from "./i18n";

afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); setLang("ja"); });

const T0 = Date.UTC(2026, 11, 31, 3, 0);
const fact = (over: Partial<LedgerFact> = {}): LedgerFact => ({ account: "a1", name: "GMO 本番", kind: "manual", state: "MISSING", since: T0, checkedAt: T0 + 60_000, months: [], ...over });

it("keeps only the ledgers that cannot be found or read, with the time the checks first found them so", () => {
  const facts = ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "MISSING", since: T0, missing_months: ["2026-12"] }, auto: { state: "UNREADABLE", since: null } } }, T0 + 5);
  expect(facts).toEqual([
    { account: "a1", name: "GMO", kind: "manual", state: "MISSING", since: T0, checkedAt: T0 + 5, months: ["2026-12"] },
    { account: "a1", name: "GMO", kind: "auto", state: "UNREADABLE", since: null, checkedAt: T0 + 5, months: [] },
  ]);
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "OK" }, auto: { state: "NEW" } } }, 1)).toEqual([]);
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: {} }, 1)).toEqual([]);
});

it("says of a ledger that can be read and not written since when, and that a position may have no stop-loss; it is not a ledger that stands still", () => {
  const facts = ledgerFactsOf("GMO 本番", { account: "a1", ledgers: { manual: { state: "OK", not_written_since: T0 }, auto: { state: "OK", not_written_since: null } } }, T0 + 5);
  expect(facts).toEqual([{ account: "a1", name: "GMO 本番", kind: "manual", state: "NOT_WRITTEN", since: T0, checkedAt: T0 + 5, months: [] }]);
  for (const [lang, words, since] of [
    ["ja", /^GMO 本番の手動の注文の記録に、いま書けません。.*損切りの無い建玉があるかもしれないので、取引先の画面で、建玉と注文を確かめてください。/, /から書けていません。$/],
    ["en", /^The ledger of manual orders of GMO 本番 cannot be written to now\. .*A position may have no stop-loss/, /^It has not been writable since /],
  ] as const) {
    setLang(lang);
    render(<LedgerBand facts={facts} refresh={() => {}} />);
    const said = [...screen.getByRole("alert").querySelectorAll("p")].map(p => p.textContent);
    expect(said[0]).toMatch(words);
    expect(said[1]).toMatch(since);
    // Nothing to make again: the ledger is there.
    expect(screen.queryByRole("button")).toBeNull();
    cleanup();
  }
  // One that cannot be read is said so, whichever else is said of it.
  expect(ledgerFactsOf("GMO", { account: "a1", ledgers: { manual: { state: "UNREADABLE", not_written_since: T0 } } }, 1).map(f => f.state)).toEqual(["UNREADABLE"]);
  expect(autoLedgerOf({ facts: [{ ...facts[0], kind: "auto" }], read: () => true }, ["a1"])).toBe("ok");
});

const serveRestart = (answer: () => Response) => {
  const calls: { url: string; body?: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => { calls.push({ url, body: init?.body ? JSON.parse(init.body as string) : undefined }); return answer(); }));
  return calls;
};
const ok = () => new Response(JSON.stringify({ account: "a1", kind: "manual", restarted: true }), { status: 200, headers: { "content-type": "application/json" } });

it("says a ledger that cannot be found over the screen, asks twice (with the two sentences that must be there) and sends the restart only after the second", async () => {
  const calls = serveRestart(ok);
  const refresh = vi.fn();
  render(<LedgerBand facts={[fact()]} refresh={refresh} />);
  const band = screen.getByRole("alert");
  expect(band.textContent).toContain("GMO 本番の手動の注文の記録が見つかりません");
  expect(band.textContent).toContain("取引先の画面で、建玉と注文を確かめてください");
  expect(band.textContent).toContain("から止まっています");
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  const dialog = await screen.findByRole("dialog", { hidden: true });
  expect(dialog.textContent).toContain("見つからない記録にあった建玉は、QuantsDig の管理から外れます");
  expect(dialog.textContent).toContain("全自動は新しく注文を出すことがあります");
  expect(dialog.textContent).toContain("結び付けの「自動」の印を外してください");
  // Nothing was sent by the first press.
  expect(calls).toEqual([]);
  fireEvent.click(Array.from(dialog.querySelectorAll("button")).find(b => b.textContent === "記録を作り直して再開する")!);
  await waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0]).toEqual({ url: "/api/fx/ledger/restart", body: { account: "a1", kind: "manual", human_confirmed: true } });
  await waitFor(() => expect(refresh).toHaveBeenCalled());
  expect(screen.getByText(/^再開しました。/)).toBeTruthy();
});

it("says the same in English, and says a ledger already made again when the Service says it is not missing", async () => {
  setLang("en");
  const calls = serveRestart(() => new Response(JSON.stringify({ error: { code: "FX_LEDGER_NOT_MISSING", message: "x" } }), { status: 409, headers: { "content-type": "application/json" } }));
  render(<LedgerBand facts={[fact({ kind: "auto", since: null })]} refresh={() => {}} />);
  expect(screen.getByRole("alert").textContent).toContain("The ledger of automatic orders of GMO 本番 was created before but cannot be found");
  expect(screen.getByRole("alert").textContent).toContain("Checked at");
  fireEvent.click(screen.getByRole("button", { name: "Recreate ledger and resume" }));
  const dialog = await screen.findByRole("dialog", { hidden: true });
  expect(dialog.textContent).toContain("Positions that were in the ledger that cannot be found will no longer be managed by QuantsDig.");
  expect(dialog.textContent).toContain("Automatic trading may place new orders.");
  fireEvent.click(Array.from(dialog.querySelectorAll("button")).find(b => b.textContent === "Recreate ledger and resume")!);
  await waitFor(() => expect(screen.getByText("It has already been resumed.")).toBeTruthy());
  expect(calls[0].body).toEqual({ account: "a1", kind: "auto", human_confirmed: true });
});

it("says a ledger that cannot be read now with nothing to press", () => {
  render(<LedgerBand facts={[fact({ state: "UNREADABLE", since: null })]} refresh={() => {}} />);
  const band = screen.getByRole("status");
  expect(band.textContent).toContain("いま読めません");
  expect(band.textContent).toContain("読めるようになるまで待ちます");
  expect(screen.queryByRole("button")).toBeNull();
});

it("says the refusal of the ledger in the language of the screen and any other in the Service's words", () => {
  const missing = new ApiError(503, "為替の注文の記録が見つかりません。…（FX_LEDGER_MISSING）", "FX_LEDGER_MISSING");
  expect(refusalText(missing)).toContain("見つかりません");
  setLang("en");
  const said = refusalText(missing);
  expect(said).toContain("neither cancelled nor placed again");
  expect(said).toContain("There may be a position with no stop-loss");
  expect(said).toContain("you can recreate the ledger to resume");
  expect(refusalText(new ApiError(503, "x", "FX_LEDGER_UNREADABLE"))).toMatch(/^The order ledger cannot be read now/);
  expect(refusalText(new ApiError(400, "別の理由", "OTHER"))).toBe("別の理由");
  expect(refusalText("plain")).toBe("plain");
});

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const pressConfirm = (name: string) => fireEvent.click(Array.from(document.querySelectorAll("dialog button")).find(b => b.textContent === name)!);

it("says the months that are gone, and says what the broker showed after a restart (and that it is only what it holds now)", async () => {
  serveRestart(() => json(200, { account: "a1", kind: "manual", restarted: true, missing_months: ["2026-12"], broker: { positions: 0, orders: 0 }, checked: "NOW_AT_BROKER_ONLY" }));
  render(<LedgerBand facts={[fact({ months: ["2026-11", "2026-12"] })]} refresh={() => {}} />);
  expect(screen.getByRole("alert").textContent).toContain("見つからない月: 2026-11, 2026-12。");
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  const dialog = await screen.findByRole("dialog", { hidden: true });
  expect(dialog.textContent).toContain("取引先の読みは、いま取引先が持っている物だけです");
  pressConfirm("記録を作り直して再開する");
  await waitFor(() => expect(screen.getByText(/再開しました。/).textContent).toContain("建玉が0件、まだ約定していない注文が0件です。取引先の読みは、いま取引先が持っている物だけです"));
});

it("when the broker still holds something, shows the count and the pairs and sends again with accept_open only after the person presses the second button", async () => {
  let n = 0;
  const calls = serveRestart(() => ++n === 1
    ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x", details: { positions: 2, orders: 1, pairs: ["USD_JPY", "EUR_JPY"], ready_in_ms: 0 } } })
    : json(200, { account: "a1", kind: "manual", restarted: true, missing_months: ["2026-12"], broker: { positions: 2, orders: 1 }, checked: "NOW_AT_BROKER_ONLY" }));
  render(<LedgerBand facts={[fact()]} refresh={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  await screen.findByRole("dialog", { hidden: true });
  pressConfirm("記録を作り直して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("取引先に、建玉が2件、まだ約定していない注文が1件残っています。銘柄: USD_JPY, EUR_JPY。"));
  expect(calls).toHaveLength(1);
  expect(calls[0].body).toEqual({ account: "a1", kind: "manual", human_confirmed: true });
  expect(document.querySelector("dialog")!.textContent).toContain("見つからない記録にあった建玉は、QuantsDig の管理から外れます");
  pressConfirm("了承して再開する");
  await waitFor(() => expect(calls).toHaveLength(2));
  expect(calls[1].body).toEqual({ account: "a1", kind: "manual", human_confirmed: true, accept_open: { positions: 2, orders: 1, pairs: ["USD_JPY", "EUR_JPY"] } });
  await waitFor(() => expect(screen.getByText(/再開しました。/)).toBeTruthy());
});

it("says how long to wait when a just-sent order is waited for, and sends again only by the next press; and says the broker was not read", async () => {
  let n = 0;
  const calls = serveRestart(() => ++n === 1
    ? json(409, { error: { code: "FX_LEDGER_RESTART_WAIT", message: "x" }, positions: 0, orders: 0, pairs: [], ready_in_ms: 12_300 })
    : n === 2 ? json(503, { error: { code: "FX_LEDGER_BROKER_UNREAD", message: "x" } }) : ok());
  render(<LedgerBand facts={[fact()]} refresh={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  await screen.findByRole("dialog", { hidden: true });
  pressConfirm("記録を作り直して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("あと約13秒たってから、もう一度押してください。"));
  expect(document.querySelector("dialog")!.textContent).toContain("取引先に、建玉も、まだ約定していない注文も見えません。");
  await new Promise(r => setTimeout(r, 30));
  expect(calls).toHaveLength(1);
  pressConfirm("もう一度押す");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("取引先を読めなかったので、再開しませんでした。"));
  expect(calls).toHaveLength(2);
});

it("keeps the person's saying that what the broker holds is known when it is pressed again after the wait", async () => {
  let n = 0;
  const calls = serveRestart(() => ++n === 1
    ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 30_000 })
    : n === 2 ? json(409, { error: { code: "FX_LEDGER_RESTART_WAIT", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 26_000 }) : ok());
  render(<LedgerBand facts={[fact()]} refresh={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  await screen.findByRole("dialog", { hidden: true });
  pressConfirm("記録を作り直して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("建玉が1件"));
  pressConfirm("了承して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("あと約26秒"));
  pressConfirm("もう一度押す");
  await waitFor(() => expect(calls).toHaveLength(3));
  expect(calls.map(c => (c.body as { accept_open?: unknown }).accept_open)).toEqual([undefined, { positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"] }, { positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"] }]);
});

it("shows again what the broker holds now when it grew while the person waited, and sends what was shown last (not what was said before)", async () => {
  let n = 0;
  const calls = serveRestart(() => ++n === 1
    ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 30_000 })
    : n === 2 ? json(409, { error: { code: "FX_LEDGER_RESTART_WAIT", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 5_000 })
    : n === 3 ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 2, orders: 0, pairs: ["XTS_JPY"], ids: ["p1", "p2"], ready_in_ms: 0 }) : ok());
  render(<LedgerBand facts={[fact()]} refresh={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "記録を作り直して再開する" }));
  await screen.findByRole("dialog", { hidden: true });
  pressConfirm("記録を作り直して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("建玉が1件"));
  pressConfirm("了承して再開する");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("あと約5秒"));
  pressConfirm("もう一度押す");
  await waitFor(() => expect(document.querySelector("dialog")!.textContent).toContain("建玉が2件"));
  expect(document.querySelector("dialog")!.textContent).toContain("さっき見せた物から変わりました");
  // Nothing more was sent by itself: the person presses the second button again, and what is sent is what is shown now.
  await new Promise(r => setTimeout(r, 30));
  expect(calls).toHaveLength(3);
  pressConfirm("了承して再開する");
  await waitFor(() => expect(calls).toHaveLength(4));
  expect((calls[3].body as { accept_open: unknown }).accept_open).toEqual({ positions: 2, orders: 0, pairs: ["XTS_JPY"], ids: ["p1", "p2"] });
});

it("tells whether the automatic orders' ledger of the accounts a mark is for is fine, cannot be found or read, or was not read yet", () => {
  const f = (over: Partial<LedgerFact>) => fact({ kind: "auto", ...over });
  expect(autoLedgerOf({ facts: [], read: () => true }, ["a1"])).toBe("ok");
  expect(autoLedgerOf({ facts: [f({})], read: () => true }, ["a1"])).toBe("stopped");
  expect(autoLedgerOf({ facts: [f({ state: "UNREADABLE" })], read: () => true }, ["a1", "a2"])).toBe("stopped");
  // The ledger of manual orders is not the mark's.
  expect(autoLedgerOf({ facts: [fact({ kind: "manual" })], read: () => true }, ["a1"])).toBe("ok");
  // Another account's ledger is not this mark's.
  expect(autoLedgerOf({ facts: [f({ account: "a2" })], read: () => true }, ["a1"])).toBe("ok");
  expect(autoLedgerOf({ facts: [], read: a => a === "a1" }, ["a1", "a2"])).toBe("unknown");
});

it("for the automatic orders' ledger says what happens to what is left at the broker (only what is there) and where to go first; for the manual one only where to go", async () => {
  const holds = (positions: number, orders: number) => json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions, orders, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 0 });
  const ask = async (kind: "auto" | "manual", positions: number, orders: number) => {
    cleanup(); serveRestart(() => holds(positions, orders));
    render(<LedgerBand facts={[fact({ kind })]} refresh={() => {}} />);
    fireEvent.click(document.querySelector<HTMLElement>("[data-ledger] button")!);
    await screen.findByRole("dialog", { hidden: true });
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(document.querySelector("dialog .actions button:last-child")!.textContent).toMatch(/了承して再開する|I understand/));
    return document.querySelector("dialog")!.textContent!;
  };
  const posOnly = await ask("auto", 1, 0);
  expect(posOnly).toContain("この件数は口座全体の物で、どれが見つからない記録にあった物かは、この画面では分かりません。もう一方の記録(手動の注文)と、見つかっている月の物は、今までどおり管理されます。");
  expect(posOnly).toContain("合図が決済を言っても決済されません。次の新規の合図で、建玉が2つになることがあります。");
  expect(posOnly).not.toContain("生きている注文が2つになる");
  expect(posOnly).toContain("見つからない記録にあった物は、先に取引先の画面で決済・取消をするか、為替のチャートで結び付けの「自動」の印を外してから、再開してください。");
  const ordOnly = await ask("auto", 0, 1);
  expect(ordOnly).toContain("見つからない記録にあった待っている指値は、取り消されません。次の新規の合図で、生きている注文が2つになることがあります。");
  expect(ordOnly).not.toContain("建玉が2つになることがあります");
  const both = await ask("auto", 1, 1);
  expect(both).toContain("建玉が2つになることがあります");
  expect(both).toContain("生きている注文が2つになることがあります");
  const manual = await ask("manual", 1, 1);
  expect(manual).toContain("見つからない記録にあった建玉の決済と、待っている注文の取消は、取引先の画面でしてください。");
  expect(manual).not.toContain("2つになる");
  expect(manual).toContain("もう一方の記録(全自動の注文)と");
  setLang("en");
  const en = await ask("auto", 1, 1);
  expect(en).toContain("will not be closed after the restart, even when a signal says to close. A new entry signal can then make two positions.");
  expect(en).toContain("will not be cancelled. A new entry signal can then leave two live orders.");
  expect(en).toContain("take the “自動” (Auto) mark of the binding off on the FX chart, and then resume.");
});

it("says after the restart that what the broker holds changed since it was shown, only when it did", async () => {
  const run = async (restarted: { positions: number; orders: number }) => {
    cleanup(); let n = 0;
    serveRestart(() => ++n === 1
      ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["p1"], ready_in_ms: 0 })
      : json(200, { account: "a1", kind: "auto", restarted: true, missing_months: ["2026-12"], broker: restarted, checked: "NOW_AT_BROKER_ONLY" }));
    render(<LedgerBand facts={[fact({ kind: "auto" })]} refresh={() => {}} />);
    fireEvent.click(document.querySelector<HTMLElement>("[data-ledger] button")!);
    await screen.findByRole("dialog", { hidden: true });
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(document.querySelector("dialog .actions button:last-child")!.textContent).toMatch(/了承して再開する|I understand/));
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(document.querySelector("[data-ledger-note]")).toBeTruthy());
    return document.querySelector("[data-ledger-note]")!.textContent!;
  };
  expect(await run({ positions: 0, orders: 0 })).toContain("取引先に残っている物は、見せた時から変わりました。");
  expect(await run({ positions: 1, orders: 0 })).not.toContain("見せた時から変わりました");
  setLang("en");
  expect(await run({ positions: 0, orders: 0 })).toContain("What the broker holds has changed since it was shown.");
});

it("says the stop-loss and take-profit legs that wait at the broker apart from the unfilled orders, only when there are some, and always says the record does not keep them; the accepted counts do not carry them", async () => {
  const run = async (guards: number | undefined) => {
    cleanup(); let n = 0;
    const calls = serveRestart(() => ++n === 1
      ? json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["position:p1"], ...(guards === undefined ? {} : { guards }), ready_in_ms: 0 })
      : ok());
    render(<LedgerBand facts={[fact({ kind: "auto" })]} refresh={() => {}} />);
    fireEvent.click(document.querySelector<HTMLElement>("[data-ledger] button")!);
    await screen.findByRole("dialog", { hidden: true });
    expect(document.querySelector("dialog")!.textContent).toMatch(/損切り・利確を付け直す前に、取引先の画面で確かめてください。|check them on the broker's screen before you put any on again\./);
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(document.querySelector("dialog .actions button:last-child")!.textContent).toMatch(/了承して再開する|I understand/));
    const text = document.querySelector("dialog")!.textContent!;
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ account: "a1", kind: "auto", human_confirmed: true, accept_open: { positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["position:p1"] } });
    return text;
  };
  expect(await run(2)).toContain("建玉に付いた損切り・利確（IFD・IFDOCO の脚）が2件、取引先で待っています。「未約定の注文」の数には入っていません。");
  expect(await run(0)).not.toContain("IFD・IFDOCO の脚");
  expect(await run(undefined)).not.toContain("IFD・IFDOCO の脚");
  setLang("en");
  const en = await run(1);
  expect(en).toContain("1 stop-loss or take-profit order(s) attached to positions (the legs of IFD and IFDOCO orders) are waiting at the broker. They are not counted in the number of unfilled orders.");
  expect(en).toContain("so check them on the broker's screen before you put any on again.");
});

it("says the Service's words of a stop-loss or take-profit not put on in English on an English screen by their code (the count is the Service's), and as said in Japanese; words with a code the screen does not know, or none, as said", () => {
  const found = "取引先で、この建玉の決済の注文（損切り・利確）が1件待っています。QuantsDig の記録にはありません。今付けると同じ建玉に2つになるので、付けていません（取り消しもしていません）。取引先の画面で取り消してから、付け直してください";
  const unread = "取引先の注文を読めなかったので、損切り・利確は付けません。取引先に何も出していません。少し待ってからもう一度どうぞ";
  const refused = (status: number, code: string, say: string, words?: { words_code: string; words_values: unknown }) => new ApiError(status, `${say}（${code}）`, code, { error: { code, message: say, ...words } });
  const a = refused(409, "FX_GUARD_AT_BROKER", found, { words_code: "GUARD_AT_BROKER_OF", words_values: { count: 1 } });
  const b = refused(503, "FX_ORDERS_UNREAD", unread, { words_code: "GUARD_UNREAD", words_values: {} });
  // Japanese: the whole of the words as said (the code beside them is the Service's).
  expect(refusalText(a)).toBe(`${found}（FX_GUARD_AT_BROKER）`);
  setLang("en");
  expect(refusalText(a)).toMatch(/^The broker has 1 closing order\(s\) \(stop-loss or take-profit\) waiting for this position\./);
  expect(refusalText(b)).toMatch(/^The broker's orders could not be read, so no stop-loss or take-profit was put on\./);
  expect((refusalText(a) + refusalText(b)).replace(/“[^”]*”/g, "")).not.toMatch(/[ぁ-んァ-ン]/);
  // An older Service (no code), or a code not known: as said.
  expect(refusalText(refused(409, "FX_GUARD_AT_BROKER", found))).toBe(`${found}（FX_GUARD_AT_BROKER）`);
  expect(refusalText(refused(409, "FX_GUARD_AT_BROKER", found, { words_code: "NEW_CODE", words_values: {} }))).toBe(`${found}（FX_GUARD_AT_BROKER）`);
  // The warnings of a close: a sentence with its code, or the sentence alone.
  expect(warningText({ message: "文", words_code: "CLOSE_GUARD_AT_BROKER", words_values: { count: 3 } })).toMatch(/^The broker has 3 order\(s\) waiting that may be the stop-loss or take-profit/);
  expect(warningText({ message: "文", words_code: "CLOSE_ORDERS_UNREAD", words_values: {} })).toMatch(/^The broker's orders could not be read, so it is not known/);
  expect(warningText("文だけ")).toBe("文だけ");
  setLang("ja");
  expect(warningText({ message: "文", words_code: "CLOSE_GUARD_AT_BROKER", words_values: { count: 3 } })).toBe("文");
});

it("does not say to take the 自動 mark off where no binding is marked for the account any more, and says it where one is (or where it is not known)", async () => {
  const text = async (marked: string[] | undefined) => {
    cleanup();
    serveRestart(() => json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, pairs: ["XTS_JPY"], ids: ["position:p1"], ready_in_ms: 0 }));
    render(<LedgerBand facts={[fact({ kind: "auto" })]} refresh={() => {}} marked={marked} />);
    fireEvent.click(document.querySelector<HTMLElement>("[data-ledger] button")!);
    await screen.findByRole("dialog", { hidden: true });
    fireEvent.click(document.querySelector<HTMLElement>("dialog .actions button:last-child")!);
    await waitFor(() => expect(document.querySelector("dialog .actions button:last-child")!.textContent).toMatch(/了承して再開する|I understand/));
    return document.querySelector("dialog")!.textContent!;
  };
  for (const marked of [["a1"], undefined]) {
    const said = await text(marked);
    expect(said).toContain("全自動を止めたい方は、再開の前に、為替のチャートで結び付けの「自動」の印を外してください。");
    expect(said).toContain("結び付けの「自動」の印を外してから、再開してください。");
  }
  const none = await text([]);
  expect(none).not.toContain("全自動を止めたい方は");
  expect(none).not.toContain("「自動」の印を外して");
  expect(none).toContain("見つからない記録にあった物は、先に取引先の画面で決済・取消をしてから、再開してください。");
  // A mark for another account is not this account's.
  expect(await text(["a2"])).not.toContain("全自動を止めたい方は");
  setLang("en");
  const en = await text([]);
  expect(en).not.toContain("stay off");
  expect(en).not.toContain("mark of the binding");
  expect(en).toContain("Close or cancel those on the broker's screen first, and then resume.");
});

it("does not count the positions of another account as this account's (the account was just changed, or the last read of them failed)", () => {
  const pos = (origin: string) => ({ positions: [{ position: "p1", pair: "USD_JPY", side: "BUY", size: "1", avg_price: "1", opened_at: 0, unrealized_pnl: "0", unrealized_pips: "0", protect: null, origin }] }) as never;
  const state = (trade: Parameters<typeof useHeldOutside>[0]) => renderHook(() => useHeldOutside(trade, ["a4"], false)).result.current("a4", "USD_JPY");
  const base = { read: true, account: "a4", refusal: "", unavailable: false };
  // The answer is a4's own: counted.
  expect(state({ ...base, positions: pos("outside"), positionsOf: "a4" })).toEqual({ state: "read", n: 1 });
  // The answer is a3's (a4 was picked a moment ago): not a4's, so nothing is said yet.
  expect(state({ ...base, positions: pos("outside"), positionsOf: "a3" })).toEqual({ state: "pending" });
  // The last read did not reach the Service: what was kept is not said as a4's now.
  expect(state({ ...base, positions: pos("outside"), positionsOf: "a4", stale: true })).toEqual({ state: "unread" });
  expect(state({ ...base, positions: pos("qrp"), positionsOf: "a4", refusal: "x" })).toEqual({ state: "unread" });
});
