import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import FxOrderButtons, { FxOrderDesk, LEDGER_UNREAD_WORDS, pressText, useFxTrading } from "./FxOrderTicket";
import type { FxOrderPlan, FxOrders, FxPositions, FxQuote } from "./api";
import { ja } from "./i18n/ja";
import { en } from "./i18n/en";
import { setLang } from "./i18n";

const JAPANESE = /[\u3040-\u30ff\u3400-\u9fff]/;
beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });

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
const ordersOf = (plans: object[]): FxOrders => ({ plans: plans as never, outside: [], fills: [], as_of: Date.now() });
function serve(answers: { send?: () => [number, unknown]; orders?: FxOrders }) {
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/accounts") return json(200, { accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: 0 }] });
    if (url.startsWith("/api/fx/positions")) return json(200, positionsAnswer());
    if (url.startsWith("/api/fx/orders") && method === "GET") return json(200, answers.orders ?? ({ plans: [], outside: [], fills: [], as_of: Date.now() } satisfies FxOrders));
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

const REFUSALS: [string, string, RegExp, RegExp][] = [
  ["FX_PLAN_BUSY", "前の並び(p0)がまだ途中です", /前の注文の並びがまだ途中なので送っていません。前の並び\(p0\)がまだ途中です/, /^Not sent, because the previous sequence of orders is still in progress\.$/],
  ["FX_PLAN_STALE", "x", /値が範囲を超えて動いたので送っていません。もう一度押してください。/, /^Not sent, because the price moved beyond the range\. Press again\.$/],
  ["FX_PLAN_EXPIRED", "x", /時間が経ったので送っていません。もう一度押してください。/, /^Not sent, because time passed\. Press again\.$/],
  ["FX_STAGE_LOWERED", "x", /口座の注文の段階が下がったので、送っていません。段階を戻して、もう一度構えてください。/, /^Not sent, because the account's order stage was lowered\. Put the stage back, then arm again\.$/],
];
for (const [code, message, jaText, enText] of REFUSALS) {
  it(`says a press refused with ${code} in the language of the screen, without the Service's Japanese on an English screen`, async () => {
    serve({ send: () => [409, { error: { code, message } }] });
    setLang("ja");
    const jaRender = render(<Desk />);
    await pressTwice("新規買い", "新規買いを実行");
    expect(await screen.findByText(jaText)).toBeTruthy();
    jaRender.unmount();
    setLang("en");
    serve({ send: () => [409, { error: { code, message } }] });
    render(<Desk />);
    await pressTwice("Open Buy", "Confirm: Open Buy");
    const said = await screen.findByText(enText);
    expect(said.textContent).not.toMatch(JAPANESE);
    expect(screen.getByRole("button", { name: "Open Buy" })).toBeEnabled();
  });
}

it("says a press that went out as sent, a refusal before sending as could-not-be-sent, and any other error as not known, in English", async () => {
  const seen = () => document.body.textContent;
  serve({});
  setLang("en");
  render(<Desk />);
  await pressTwice("Open Buy", "Confirm: Open Buy");
  expect(await screen.findByText("Sent (Buy).")).toBeTruthy();
  cleanup();
  serve({ send: () => [403, { error: { code: "AI_BUDGET_REQUIRED", message: "boom" } }] });
  render(<Desk />);
  await pressTwice("Open Buy", "Confirm: Open Buy");
  await waitFor(() => expect(seen()).toContain("Could not be sent: boom"));
  cleanup();
  serve({ send: () => [500, { error: { code: "INTERNAL", message: "boom" } }] });
  render(<Desk />);
  await pressTwice("Open Buy", "Confirm: Open Buy");
  await waitFor(() => expect(seen()).toContain("It is not known whether it was sent."));
  expect(seen()).not.toContain("Could not be sent");
});

const stoppedPlan = (over: object = {}) => ({ plan_id: "pS", at: Date.now(), pair: "USD_JPY", action: "close", state: "STOPPED", stopped: { code: "FX_LEDGER_UNREADABLE", message: LEDGER_UNREAD_WORDS }, words_code: "LEDGER_UNREAD", steps: [], ...over });
const noticePlan = () => ({ plan_id: "pN", at: Date.now(), pair: "USD_JPY", action: "protect", state: "DONE", stopped: null, notice: LEDGER_UNREAD_WORDS, words_code: "LEDGER_UNREAD", steps: [] });

it("says the heading of the red boxes (a stopped plan, a plan that did not go through) in the language of the screen", async () => {
  serve({ orders: ordersOf([stoppedPlan(), noticePlan()]) });
  const jaRender = render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
  const [a, b] = screen.getAllByRole("alert").map(x => x.textContent!);
  expect(a).toMatch(/^USD\/JPY の注文が止まりました（[\d-]+ \d{2}:\d{2}・決済）: /);
  expect(b).toMatch(/^USD\/JPY の損切り・利確は通りませんでした（[\d-]+ \d{2}:\d{2}）: /);
  jaRender.unmount();
  setLang("en");
  serve({ orders: ordersOf([stoppedPlan(), noticePlan()]) });
  render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
  const [c, d] = screen.getAllByRole("alert").map(x => x.textContent!);
  expect(c).toMatch(/^The order on USD\/JPY was stopped \([\d-]+ \d{2}:\d{2}, close\): The order ledger could not be read/);
  expect(d).toMatch(/^The stop-loss\/take-profit on USD\/JPY did not go through \([\d-]+ \d{2}:\d{2}\): The order ledger could not be read/);
  expect(c).not.toMatch(JAPANESE);
  expect(d).not.toMatch(JAPANESE);
});

it("says the day's orders (the heading of each, what it came to, each step's state and the numbers beside it) without Japanese on an English screen", async () => {
  const plan = {
    plan_id: "p1", at: Date.now(), pair: "USD_JPY", action: "open", state: "DONE", stopped: null, by: "webmcp:claude",
    steps: [
      { n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "FILLED", text: "Market buy 100 units", avg_price: "150.1", ms: { press_to_fill: 42 }, slip_pips: "0.3" },
      { n: 2, kind: "STOP", position_effect: "CLOSE", side: "SELL", size: "100", state: "PENDING", text: "Stop 20 pips below", stop_price: "149.9", left_resting: true, client_id: "c1" },
    ],
  };
  setLang("en");
  serve({ orders: ordersOf([plan, { ...plan, plan_id: "p2", by: undefined, steps: [{ ...plan.steps[0], state: "REJECTED", avg_price: undefined, ms: undefined, slip_pips: undefined, reason: "RISK" }] }]) });
  render(<Desk />);
  fireEvent.click(await screen.findByText(/^Orders and positions|注文と建玉/));
  const list = (await screen.findByText(/USD\/JPY open, Browser AI \(claude\) \(done\)/)).closest("li")!;
  expect(list.textContent).toContain("Market buy 100 units — filled · 150.1 · 42 ms from press to fill · slippage 0.3 pips");
  expect(list.textContent).toContain("Stop 20 pips below — accepted · stop 149.9 · not filled; still resting at the broker");
  expect(screen.getByText(/USD\/JPY open \(did not go through: rejected\)/).closest("li")!.textContent).toContain("rejected (RISK)");
  expect(list.textContent).not.toMatch(JAPANESE);
});

it("keeps the Japanese of the press words as it was (the button, the order line and the plan's result)", () => {
  const held = { ...positionsAnswer(), positions: [{ position: "8812", pair: "USD_JPY", side: "BUY", size: "300", avg_price: "150.000", opened_at: 0, unrealized_pnl: "-12", unrealized_pips: "-1.2", protect: null, origin: "qrp" }] } as FxPositions;
  expect(pressText("USD_JPY", "SELL", held)).toBe("決済(売り)");
  expect(pressText("USD_JPY", "BUY", held)).toBe("買い増し");
  expect(pressText("USD_JPY", "BUY", positionsAnswer())).toBe("新規買い");
  setLang("en");
  expect(pressText("USD_JPY", "SELL", held)).toBe("Close (Sell)");
  expect(pressText("USD_JPY", "BUY", held)).toBe("Buy more");
  expect(pressText("USD_JPY", "BUY", positionsAnswer())).toBe("Open Buy");
  expect(pressText("USD_JPY", "BUY")).toBe("Buy");
});

it("has every fxw sentence in both languages, with the same places", () => {
  const keys = Object.keys(ja).filter(k => k.startsWith("fxw."));
  expect(keys.length).toBeGreaterThan(60);
  expect(keys.filter(k => !(k in en))).toEqual([]);
  const places = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map(m => m[1]).sort().join();
  expect(keys.filter(k => places((ja as Record<string, string>)[k]) !== places((en as Record<string, string>)[k]))).toEqual([]);
  expect(keys.filter(k => JAPANESE.test((en as Record<string, string>)[k]))).toEqual([]);
});
