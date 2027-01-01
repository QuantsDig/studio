import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { LedgerBand, autoLedgerOf, ledgerFactsOf, refusalText, type LedgerFact } from "./FxLedger";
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
  expect(dialog.textContent).toContain("残っている建玉は QuantsDig の管理から外れます");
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
  expect(dialog.textContent).toContain("Positions that remain at the broker will no longer be managed by QuantsDig.");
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
  expect(document.querySelector("dialog")!.textContent).toContain("残っている建玉は QuantsDig の管理から外れます");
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
