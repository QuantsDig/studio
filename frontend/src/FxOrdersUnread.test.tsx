import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import FxOrderButtons, { FxOrderDesk, LEDGER_UNREAD_WORDS, useFxTrading } from "./FxOrderTicket";
import type { FxOrderPlan, FxOrders, FxPositions, FxQuote } from "./api";
import { setLang } from "./i18n";

const JAPANESE = /[\u3040-\u30ff\u3400-\u9fff]/;
beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });

const q: FxQuote = { pair: "USD_JPY", bid: 150.1, ask: 150.104, t: 0 };
function Desk() {
  const trade = useFxTrading();
  return <><FxOrderButtons trade={trade} quote={q} pair="USD_JPY" pip={0.01} /><FxOrderDesk trade={trade} pair="USD_JPY" pip={0.01} quote={q} /></>;
}
const planAnswer = (): FxOrderPlan => ({
  plan_id: "p1", expires_at: Date.now() + 30_000, quote: { bid: "150.100", ask: "150.104", t: 0 },
  steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", bound: "150.134", when: "NOW", text: "Market buy 100 units" }],
  checks: [{ name: "stage", ok: true }, { name: "stop_present", ok: true }], estimates: {}, dry_run_only: false,
});
const positionsAnswer = (): FxPositions => ({
  positions: [], balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" },
  limits: { size_unit: "100", daily_count: { used: 3, limit: 20 }, daily_loss_jpy: { used: "0", limit: "1000" }, new_orders_open: true }, as_of: Date.now(),
});
function serve(answers: { send?: () => [number, unknown]; orders?: () => [number, unknown] }) {
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/accounts") return json(200, { accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: 0 }] });
    if (url.startsWith("/api/fx/positions")) return json(200, positionsAnswer());
    if (url.startsWith("/api/fx/orders") && method === "GET") { const [s, v] = answers.orders?.() ?? [200, { plans: [], outside: [], fills: [], as_of: Date.now() } satisfies FxOrders]; return json(s, v); }
    if (url === "/api/fx/orders" && body?.dry_run) return json(200, planAnswer());
    if (url === "/api/fx/orders") { const [s, v] = answers.send?.() ?? [200, { plan_id: "p1", state: "RUNNING", steps: [] }]; return json(s, v); }
    return json(404, { error: { code: "NOT_FOUND", message: "x" } });
  }));
}

/** Press the buy button twice (arm, then send) on the screen in the language set. */
async function pressTwice(first: string, second: string) {
  fireEvent.click(await screen.findByRole("button", { name: first }));
  const go = await screen.findByRole("button", { name: second });
  await waitFor(() => expect(go).toBeEnabled());
  fireEvent.click(go);
}


const UNREAD = [503, { error: { code: "FX_LEDGER_UNREADABLE", message: "記録を読めません", words_code: "LEDGER_DAMAGED", words_values: { month: "2027-01.ndjson", line: 3 } } }] as [number, unknown];
const unread = () => document.querySelector("[data-orders-unread]");

it("says that the recent orders could not be read when they never were, so that no list is taken for 'no orders' (and nothing is said when they were read)", async () => {
  serve({ orders: () => UNREAD });
  render(<Desk />);
  await waitFor(() => expect(unread()).not.toBeNull());
  expect(unread()!.textContent).toBe("最近の注文を、まだ読めていません。");
  cleanup();
  serve({});
  render(<Desk />);
  await screen.findAllByText(/建玉はありません/);
  expect(unread()).toBeNull();
});

it("says when what is shown of the recent orders was read, once a later read fails, and takes the words away when a read comes through again", async () => {
  let reads = 0;
  const plan = { plan_id: "pS", at: Date.now(), pair: "USD_JPY", action: "close", state: "STOPPED", stopped: { code: "FX_LEDGER_UNREADABLE", message: LEDGER_UNREAD_WORDS }, words_code: "LEDGER_UNREAD", steps: [] };
  const asOf = Date.UTC(2027, 0, 1, 3, 0);
  let fail = false;
  serve({ orders: () => { reads++; return fail ? UNREAD : [200, { plans: [plan], outside: [], fills: [], as_of: asOf }]; } });
  setLang("en");
  render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(1));
  expect(unread()).toBeNull();
  fail = true;
  await pressTwice("Open Buy", "Confirm: Open Buy");
  await waitFor(() => expect(unread()).not.toBeNull());
  expect(unread()!.textContent).toBe("The recent orders could not be read. The orders and red boxes shown here are what was read at 2027-01-01 12:00.");
  expect(unread()!.textContent).not.toMatch(JAPANESE);
  // The red box that was read is still there, and is said to be that.
  expect(screen.getAllByRole("alert")).toHaveLength(1);
  fail = false;
  await pressTwice("Open Buy", "Confirm: Open Buy");
  await waitFor(() => expect(unread()).toBeNull());
  expect(reads).toBeGreaterThan(2);
});

it("says it in Japanese with the time of the last read", async () => {
  let fail = false;
  const asOf = Date.UTC(2027, 0, 1, 3, 0);
  serve({ orders: () => fail ? UNREAD : [200, { plans: [], outside: [], fills: [], as_of: asOf }] });
  render(<Desk />);
  await screen.findAllByText(/建玉はありません/);
  fail = true;
  await pressTwice("新規買い", "新規買いを実行");
  await waitFor(() => expect(unread()).not.toBeNull());
  expect(unread()!.textContent).toBe("最近の注文を読めていません。ここに出している注文と赤い枠は、2027-01-01 12:00 に読んだ内容です。");
});

// The plans are read every 10 s from the Service's record (`ledger_only=1`); the fills and the orders made outside come with the whole list, on opening and after a press only.
type Reads = { ledger: boolean; list: boolean; plans: object[]; fills_unread?: string | null; outside_unread?: string | null; lists: number };
function serveReads(at: Reads) {
  serve({});
  const other = fetch;
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if ((init?.method ?? "GET") !== "GET" || !url.startsWith("/api/fx/orders")) return other(url, init);
    const alone = url.includes("ledger_only=1");
    if (!alone) at.lists++;
    const [status, body] = (alone ? at.ledger : at.list) ? [200, alone ? { plans: at.plans, ledger_only: true, as_of: Date.now() } : { plans: at.plans, outside: [], fills: [], fills_unread: at.fills_unread, outside_unread: at.outside_unread, as_of: Date.now() }] : UNREAD;
    return new Response(JSON.stringify(body), { status: status as number, headers: { "content-type": "application/json" } });
  }));
}
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const fillsUnread = () => document.querySelector("[data-fills-unread]")?.textContent;
const NONE = "この24時間に出した注文はありません。";

it("says it on a screen left open, as soon as the read of the record fails with nobody pressing, with the time of the last one that came", async () => {
  vi.useFakeTimers({ now: Date.UTC(2027, 0, 1, 3, 0) });
  const at: Reads = { ledger: true, list: true, plans: [], lists: 0 };
  serveReads(at); render(<Desk />); await pass(100); await pass(10_000);
  expect(unread()).toBeNull();
  expect(screen.getByText(NONE)).toBeTruthy();
  at.ledger = at.list = false;
  await pass(120_000);
  expect(unread()!.textContent).toBe("最近の注文を読めていません。ここに出している注文と赤い枠は、2027-01-01 12:00 に読んだ内容です。");
  expect(screen.queryByText(NONE)).toBeNull();
  at.ledger = true;
  await pass(10_000);
  expect(unread()).toBeNull();
  // The broker was asked once, on opening.
  expect(at.lists).toBe(1);
});

it("does not say the orders are unread when only the whole list fails: it says the fills and the orders made outside are, until a list comes", async () => {
  vi.useFakeTimers();
  const at: Reads = { ledger: true, list: false, plans: [], lists: 0 };
  serveReads(at); render(<Desk />); await pass(100); await pass(30_000);
  expect(unread()).toBeNull();
  expect(screen.getByText(NONE)).toBeTruthy();
  expect(fillsUnread()).toBe("約定と、QuantsDig の外で出た注文を読めていません。ここに出ている物のほかにもあるかもしれません。");
  expect(at.lists).toBe(1);
  at.list = true;
  fireEvent.click(screen.getByRole("button", { name: "新規買い" })); await pass(600);
  fireEvent.click(screen.getByRole("button", { name: "新規買いを実行" })); await pass(5_000);
  expect(fillsUnread()).toBeUndefined();
});

it("says what the Service says of the broker's fills: not read, or maybe cut off", async () => {
  for (const [lang, said, words] of [
    ["ja", "NOT_READ", "取引先から約定を読めませんでした。ここに出ていない約定があるかもしれません。"],
    ["ja", "CUT_OFF", "取引先の約定の一覧が、途中で切れている可能性があります。ここに出ていない約定があるかもしれません。"],
    ["en", "NOT_READ", "The fills could not be read from the broker. Some fills may be missing here."],
    ["en", "CUT_OFF", "The broker's list of fills may have been cut off. Some fills may be missing here."],
    ["ja", null, undefined],
  ] as const) {
    setLang(lang);
    serveReads({ ledger: true, list: true, plans: [], fills_unread: said, lists: 0 });
    render(<Desk />);
    await waitFor(() => expect(document.querySelector(".fx-order-desk h4")).not.toBeNull());
    await waitFor(() => expect(fillsUnread()).toBe(words));
    expect(unread()).toBeNull();
    cleanup();
  }
});

it("says that the broker's list of orders was not read, in the language of the screen, and nothing when it was; once the whole list fails, one sentence says both", async () => {
  const outside = () => document.querySelector("[data-outside-unread]")?.textContent;
  for (const [lang, said, words] of [
    ["ja", "NOT_READ", "取引先から注文の一覧を読めませんでした。ここに出ていない、QuantsDig の外で出た注文や自動の注文があるかもしれません。"],
    ["en", "NOT_READ", "The list of orders could not be read from the broker. Orders made outside QuantsDig, or by automatic trading, may be missing here."],
    ["ja", null, undefined], ["ja", undefined, undefined],
  ] as const) {
    setLang(lang);
    serveReads({ ledger: true, list: true, plans: [], fills_unread: "CUT_OFF", outside_unread: said, lists: 0 });
    render(<Desk />);
    await waitFor(() => expect(fillsUnread()).toBeTruthy());
    expect(outside()).toBe(words);
    cleanup();
  }
  vi.useFakeTimers(); setLang("ja");
  const at: Reads = { ledger: true, list: true, plans: [], outside_unread: "NOT_READ", lists: 0 };
  serveReads(at); render(<Desk />); await pass(100);
  expect(outside()).toBeTruthy();
  at.list = false;
  fireEvent.click(screen.getByRole("button", { name: "新規買い" })); await pass(600);
  fireEvent.click(screen.getByRole("button", { name: "新規買いを実行" })); await pass(5_000);
  expect(outside()).toBeUndefined();
  expect(fillsUnread()).toMatch(/^約定と、QuantsDig の外で出た注文を読めていません。/);
});
