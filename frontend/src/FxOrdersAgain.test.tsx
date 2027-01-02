import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import FxOrderButtons, { FxOrderDesk, useFxTrading } from "./FxOrderTicket";
import type { FxQuote } from "./api";

// A plan that stops with nobody pressing is said on a screen left open: the plans are read again with the positions, from the Service's record
// (`ledger_only=1`: the broker is not asked). The whole list asks the broker and holds the orders back meanwhile, so it waits while a plan goes on.
const LEDGER = "/api/fx/orders?account=a3&ledger_only=1", LIST = "/api/fx/orders?account=a3";
const STOP = "押してから2分たっても終わらなかったので止めました。損切り・利確は置いていません。";
const plan = (state: string, more: object = {}) => ({ plan_id: "p1", at: Date.now(), pair: "USD_JPY", action: "open", state, stopped: null,
  steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "FILLED", text: "成行で買う" }, { n: 2, kind: "STOP", position_effect: "CLOSE", side: "SELL", state: "PLANNED", text: "損切りを置く" }], ...more });
const stopped = (p: object) => ({ ...p, state: "STOPPED", stopped: { code: "PLAN_TIMED_OUT", message: STOP }, holds_ai: true });

type At = { plans: object[]; send?: () => [number, object]; ledger?: () => Promise<Response> | undefined; older?: boolean; asked: string[] };
function serve(at: At) {
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (method === "GET" && url.startsWith("/api/fx/orders")) at.asked.push(url);
    if (url === "/api/accounts") return json({ accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: 0 }] });
    if (url.startsWith("/api/fx/positions")) return json({ positions: [], balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" }, limits: { size_unit: "100", hedging: false, ai_trading: true, new_orders_open: true }, as_of: Date.now() });
    if (method === "GET" && url === LEDGER && !at.older) return await at.ledger?.() ?? json({ plans: at.plans, ledger_only: true, as_of: Date.now() });
    if (method === "GET" && url.startsWith("/api/fx/orders")) return json({ plans: at.plans, outside: [], fills: [], as_of: Date.now() });
    if (url === "/api/fx/orders" && body?.dry_run) return json({ plan_id: "p1", expires_at: Date.now() + 30_000, action: "open", quote: { bid: "150.100", ask: "150.104", t: 0 }, steps: [], checks: [], estimates: {}, dry_run_only: false });
    if (url === "/api/fx/orders") { const [status, v] = at.send!(); return json(v, status); }
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
}
const q: FxQuote = { pair: "USD_JPY", bid: 150.1, ask: 150.104, t: 0 };
function Screen() {
  const trade = useFxTrading();
  return <><FxOrderButtons trade={trade} quote={q} pair="USD_JPY" pip={0.01} /><FxOrderDesk trade={trade} pair="USD_JPY" pip={0.01} quote={q} /></>;
}
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const count = (at: At, url: string) => at.asked.filter(u => u === url).length;
async function buy() {
  fireEvent.click(screen.getByRole("button", { name: /^(新規)?買い/ }));
  await pass(600);
  fireEvent.click(screen.getByRole("button", { name: /を実行$/ }));
  await pass(50);
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); localStorage.clear(); });

it("says a plan stopped two minutes after its press on the screen left open, with the button to let go of it", async () => {
  const at: At = { plans: [], asked: [] };
  at.send = () => { at.plans = [plan("RUNNING")]; return [200, at.plans[0]]; };
  serve(at); render(<Screen />); await pass(100);
  await buy();
  expect(screen.getByText("送りました（買い）。損切り・利確はまだ付いていません。")).toBeTruthy();
  const before = count(at, LIST);
  await pass(120_000);
  expect(screen.queryByRole("button", { name: "確かめた" })).toBeNull();
  // While it goes on, the broker is not asked for the list (the stop-loss to be put on would wait for it).
  expect(count(at, LIST)).toBe(before);
  at.plans = [stopped(at.plans[0])];
  await pass(10_000);
  expect(screen.getByRole("button", { name: "確かめた" })).toBeTruthy();
  expect(screen.getAllByText(new RegExp(STOP)).length).toBeGreaterThan(0);
  expect(screen.queryByText(/^送りました（買い）。/)).toBeNull();
  // Once it is over the list is read, once.
  expect(count(at, LIST)).toBe(before + 1);
  await pass(60_000);
  expect(count(at, LIST)).toBe(before + 1);
});

it("says the same of a plan pressed by an AI or on another screen, on its way when this one was opened or pressed after it", async () => {
  for (const already of [true, false]) {
    const at: At = { plans: already ? [plan("RUNNING", { by: "webmcp:fx_order" })] : [], asked: [] };
    serve(at); render(<Screen />); await pass(100); await pass(30_000);
    expect(count(at, LIST)).toBe(already ? 0 : 1);
    if (!already) { at.plans = [plan("RUNNING", { by: "webmcp:fx_order" })]; await pass(20_000); }
    expect(screen.queryByRole("button", { name: "確かめた" })).toBeNull();
    at.plans = [stopped(at.plans[0])];
    await pass(10_000);
    expect(screen.getByRole("button", { name: "確かめた" })).toBeTruthy();
    // Looked at on another screen: gone here too.
    at.plans = [{ ...at.plans[0], holds_ai: undefined }];
    await pass(10_000);
    expect(screen.queryByRole("button", { name: "確かめた" })).toBeNull();
    cleanup();
  }
});

it("does not read on once the screen is closed, nor again before the read before it is answered", async () => {
  const at: At = { plans: [plan("RUNNING")], asked: [] };
  serve(at); const shown = render(<Screen />); await pass(100); await pass(25_000);
  expect(count(at, LEDGER)).toBe(3);
  let answer = (_: Response) => {};
  at.ledger = () => new Promise<Response>(done => { answer = done; });
  await pass(60_000);
  expect(count(at, LEDGER)).toBe(4);
  at.ledger = undefined;
  await act(async () => { answer(new Response(JSON.stringify({ plans: at.plans, ledger_only: true, as_of: Date.now() }), { status: 200, headers: { "content-type": "application/json" } })); });
  await pass(10_000);
  expect(count(at, LEDGER)).toBe(5);
  shown.unmount();
  const asked = at.asked.length;
  await pass(300_000);
  expect(at.asked.length).toBe(asked);
});

it("asks for the list again when a plan is never over (its stop could not be written)", async () => {
  const at: At = { plans: [plan("RUNNING")], asked: [] };
  serve(at); render(<Screen />); await pass(100); await pass(140_000);
  expect(count(at, LIST)).toBe(0);
  await pass(20_000);
  expect(count(at, LIST)).toBe(1);
});

it("reads the plans again after a press whose answer is an error, and not when nothing was sent", async () => {
  const error = (code: string, more: object = {}) => ({ error: { code, message: "x", ...more } });
  const at: At = { plans: [], asked: [] };
  serve(at); render(<Screen />); await pass(100);
  expect(screen.getByText("この24時間に出した注文はありません。")).toBeTruthy();
  const before = at.asked.length;
  at.send = () => [409, error("FX_AI_LIMIT")];
  await buy(); await pass(4_000);
  expect(at.asked.length).toBe(before);
  at.send = () => { at.plans = [plan("RUNNING")]; return [500, error("FX_ORDER_SENT_UNRECORDED", { words_code: "SENT_THEN_STOPPED", words_values: { what: "place" } })]; };
  await buy();
  expect(screen.queryByText("この24時間に出した注文はありません。")).toBeNull();
  expect(screen.getByText(/新規（進行中）/)).toBeTruthy();
  expect(screen.getByText(/^注文は取引先へ渡しましたが/)).toBeTruthy();
});

it("does not ask a Service from before this read for the whole list on the interval", async () => {
  const at: At = { plans: [], older: true, asked: [] };
  serve(at); render(<Screen />); await pass(100); await pass(60_000);
  expect(at.asked).toEqual([LEDGER]);
});

it("does not say a press as not sent when QuantsDig was started again after it: what came of it is not known, beside the buttons and in the list", async () => {
  const at: At = { plans: [], asked: [] };
  at.send = () => { at.plans = [plan("RUNNING", { steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "PLANNED", text: "成行で買う" }] })]; return [200, at.plans[0]]; };
  serve(at); render(<Screen />); await pass(100);
  await buy();
  const message = "押した後に QuantsDig が起動し直されたので、この注文はここから送りません。";
  at.plans = [plan("STOPPED", { stopped: { code: "PLAN_RESTARTED", message }, steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "SKIPPED", reason: "NOT_SENT_RESTARTED", text: "成行で買う" }] })];
  await pass(10_000);
  expect(screen.getByText(new RegExp(message))).toBeTruthy();
  expect(screen.getByText("注文の結果が分かりません。")).toBeTruthy();
  expect(screen.queryByText(/送りました|^送っていません/)).toBeNull();
  expect(screen.getByText(/^成行で買う — 不明/)).toBeTruthy();
});

it("says that the stop-loss is not on yet while the fills are confirmed, at the press and to one who did not press, until it is on or the plan stops", async () => {
  const waits = (p: { steps: object[] }, more: object) => ({ ...p, steps: [p.steps[0], { ...p.steps[1], ...more }] });
  const YET = /損切り・利確がまだ付いていません/, AT_PRESS = /^損切り・利確はまだ付いていません。/, steps = () => screen.getByText(/損切りを置く/).textContent;
  for (const pressedHere of [true, false]) for (const ends of ["on", "split"]) {
    const waiting = waits(plan("RUNNING"), { reason: "FILLS_UNCONFIRMED" }), at: At = { plans: pressedHere ? [] : [waiting], asked: [] };
    at.send = () => { at.plans = [waiting]; return [200, waiting]; };
    serve(at); render(<Screen />); await pass(100);
    if (pressedHere) { await buy(); expect(screen.getByText(AT_PRESS)).toBeTruthy(); await pass(10_000); }
    const asked = count(at, LIST);
    expect(screen.getByText(YET).closest("[role=alert]")).toHaveTextContent("もう一度押さないでください。");
    expect(steps()).toContain("約定の数量を確かめています");
    expect(steps()).not.toContain("FILLS_UNCONFIRMED");
    await pass(60_000);
    expect(screen.getByText(YET)).toBeTruthy();
    // The broker is not asked for more meanwhile.
    expect(count(at, LIST)).toBe(asked);
    at.plans = [ends === "on" ? { ...waits(waiting, { state: "PENDING" }), state: "DONE" }
      : { ...waits(waiting, { state: "SKIPPED", reason: "SPLIT_FILLS_NO_STOP" }), state: "STOPPED", stopped: { code: "PROTECT_PARTIAL", message: "建玉 p0（50）・p1（50）には損切りが付いていません。" }, words_code: "PROTECT_SPLIT", words_values: { positions: "p0（50）・p1（50）" }, holds_ai: true }];
    await pass(10_000);
    expect(screen.queryByText(YET)).toBeNull();
    expect(screen.queryByText(AT_PRESS)).toBeNull();
    if (ends === "on") {
      expect(steps()).toContain("受付済み");
      expect(steps()).not.toContain("FILLS_UNCONFIRMED");
      if (pressedHere) expect(screen.getByText("送りました（買い）。")).toBeTruthy();
    } else {
      expect(screen.getByText(/建玉 p0（50）・p1（50）には損切りが付いていません。/)).toBeTruthy();
      expect(screen.getByRole("button", { name: "確かめた" })).toBeTruthy();
      if (pressedHere) expect(screen.getByText(/もう一度押す前に、取引先の画面で注文と建玉を確かめてください。/)).toBeTruthy();
    }
    cleanup();
  }
});

it("follows the words of a close that did not go through at the press too: the stop-loss waited for, put again, and then nothing said of it", async () => {
  const WAITS = "決済が断られました。取引先に前の損切り・利確が残っている見込みなので、消えるのを待っています。付け直しの注文はまだ送っていません。", AGAIN = "決済が断られたので、外した損切り・利確を付け直しました。";
  const refused = (notice?: string) => plan("DONE", { action: "close", notice, steps: [{ n: 1, kind: "CANCEL", state: "CANCELLED" }, { n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state: "REJECTED" }] });
  const at: At = { plans: [], asked: [] }, strip = () => document.querySelector(".fx-order-strip")!.textContent;
  at.send = () => { at.plans = [refused(WAITS)]; return [200, at.plans[0]]; };
  serve(at); render(<Screen />); await pass(100);
  await buy();
  expect(strip()).toBe(`決済は通りませんでした。${WAITS}`);
  at.plans = [refused(AGAIN)];
  await pass(10_000);
  expect(strip()).toBe(`決済は通りませんでした。${AGAIN}`);
  at.plans = [refused()];
  await pass(10_000);
  expect(strip()).toBe("決済は通りませんでした。");
});
