import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { resetScreenBridge } from "./screenBridge";
import { offerFxTrading } from "./fxAiSeat";
import { WebMcpNotice } from "./WebMcpNotice";

type Registered = { name: string; description?: string; execute: (i: Record<string, unknown>) => Promise<{ content: { text: string }[]; isError?: boolean }> };
function fakeContext() {
  const tools = new Map<string, Registered>();
  return { tools, registerTool: vi.fn((t: Registered, o?: { signal?: AbortSignal }) => {
    tools.set(t.name, t);
    o?.signal?.addEventListener("abort", () => { if (tools.get(t.name) === t) tools.delete(t.name); });
  }) };
}
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const positions = (held: unknown[] = [], hedging = false) => ({ positions: held, balance: { cash: "10000", available: "10000", margin: null, margin_ratio: null }, limits: { size_unit: "100", hedging, ai_trading: true }, as_of: 1 });
const plan = (ok = true) => ({ plan_id: "p1", expires_at: Date.now() + 30_000, quote: { bid: "150", ask: "150.01", t: 1 }, steps: [{ n: 1, kind: "MARKET", when: "NOW", text: "成行で買い 1" }],
  checks: [{ name: "size", ok }], estimates: {}, dry_run_only: false });
const FX = ["quantsdig_fx_cancel", "quantsdig_fx_close", "quantsdig_fx_order", "quantsdig_fx_positions"];

let ctx: ReturnType<typeof fakeContext>;
beforeEach(() => { resetScreenBridge(); ctx = fakeContext(); (document as unknown as { modelContext: unknown }).modelContext = ctx; });
afterEach(() => { offerFxTrading(undefined); delete (document as unknown as { modelContext?: unknown }).modelContext; vi.unstubAllGlobals(); vi.restoreAllMocks(); });

/** The calls the tools made, as method, path and body. */
function service(answers: (method: string, path: string, body: Record<string, unknown> | undefined) => Response) {
  const calls: { method: string; path: string; body?: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (path: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(String(init.body)) as Record<string, unknown> : undefined;
    calls.push({ method, path, body });
    return answers(method, path, body);
  }));
  return calls;
}

it("offers the order tools only while the chart offers an account the person let AIs send for", () => {
  const view = render(<WebMcpNotice />);
  expect(FX.some(n => ctx.tools.has(n))).toBe(false);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  expect(FX.every(n => ctx.tools.has(n))).toBe(true);
  act(() => offerFxTrading({ accounts: [], refresh: () => {} }));
  expect(FX.some(n => ctx.tools.has(n))).toBe(false);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  view.unmount();
  expect(ctx.tools.size).toBe(0);
});

it("an order is planned as a press is and sent with by in the press's place, never with the person's confirmation", async () => {
  render(<WebMcpNotice />);
  const refresh = vi.fn();
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh }));
  const calls = service((method, _path, body) => method === "GET" ? json(positions())
    : body?.dry_run ? json(plan()) : json({ plan_id: "p1", at: 1, pair: "USD_JPY", action: "open", state: "DONE", stopped: null, steps: [], by: body?.by }));
  const done = await ctx.tools.get("quantsdig_fx_order")!.execute({ pair: "USD_JPY", side: "BUY", size: 1, stop_pips: 10, agent: "claude" });
  expect(done.isError).toBeFalsy();
  const posts = calls.filter(c => c.method === "POST");
  expect(posts[0].body).toMatchObject({ dry_run: true, account: "a1", pair: "USD_JPY", action: "open", side: "BUY", size: "1", bound_pips: "3", stop_pips: "10", take_pips: null });
  expect(posts[1].body).toMatchObject({ plan_id: "p1", by: "webmcp:claude" });
  expect(posts[1].body).not.toHaveProperty("human_confirmed");
  expect(JSON.parse(done.content[0].text)).toMatchObject({ sent: true, steps: ["成行で買い 1"] });
  expect(refresh).toHaveBeenCalled();
});

it("sends nothing on a failed check, a position the other way, a bad name or an account not let", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }, { id: "a2", name: "GMO2" }], refresh: () => {} }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  let calls = service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan(false)) : json({}));
  // Two accounts let: the account is to be named.
  expect((await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).isError).toBe(true);
  expect((await order.execute({ account: "a9", pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).isError).toBe(true);
  expect(calls).toEqual([]);
  expect((await order.execute({ account: "a1", pair: "USD_JPY", side: "BUY", size: 1, agent: "bad name!" })).isError).toBe(true);
  const failed = await order.execute({ account: "a1", pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" });
  expect(failed.isError).toBe(true);
  expect(failed.content[0].text).toContain("検査で止まった");
  expect(calls.filter(c => c.method === "POST" && !c.body?.dry_run)).toEqual([]);

  calls = service(method => method === "GET" ? json(positions([{ position: "x1", pair: "USD_JPY", side: "SELL", size: "1", origin: "qrp" }])) : json(plan()));
  const other = await order.execute({ account: "a1", pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" });
  expect(other.content[0].text).toContain("quantsdig_fx_close");
  expect(calls.filter(c => c.method === "POST")).toEqual([]);
});

it("a step the company refused, a stopped run or a step not known is not said as placed", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  const run = (state: string, step: string, reason?: string) => ({ plan_id: "p1", at: 1, pair: "USD_JPY", action: "open", state, stopped: null, steps: [{ n: 1, kind: "MARKET", state: step, reason }] });
  for (const [r, word] of [[run("DONE", "REJECTED", "READ_ONLY_STAGE"), "READ_ONLY_STAGE"], [{ ...run("STOPPED", "SKIPPED"), stopped: { code: "X", message: "止めました" } }, "止めました"], [run("RUNNING", "UNKNOWN"), "送り直さない"]] as const) {
    service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json(r));
    const done = await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" });
    expect(done.isError).toBe(true);
    expect(done.content[0].text).toContain(word);
  }
});

it("the two limits an AI keeps are told in the tool's words, and a refusal for them is said as the Service says it, not sent again changed", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  expect(order.description).toContain("100通貨まで");
  expect(order.description).toContain("2倍まで");
  expect(order.description).toContain("FX_AI_LIMIT");
  const refusal = { error: { code: "FX_AI_LIMIT", message: "AI が1回に送れる数量は 100 通貨までです" } };
  const calls = service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json(refusal, 403));
  const refused = await order.execute({ pair: "USD_JPY", side: "BUY", size: 200, agent: "claude" });
  expect(refused.isError).toBe(true);
  expect(refused.content[0].text).toContain("送っていません(FX_AI_LIMIT)");
  expect(refused.content[0].text).toContain("AI が1回に送れる数量は 100 通貨までです");
  expect(calls.filter(c => c.method === "POST" && !c.body?.dry_run)).toHaveLength(1);
});

it("a refusal of the Service on sending (no budget, AIs not let) is said in its words as not sent; no answer is said as not known", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  const refusal = { error: { code: "AI_BUDGET_REQUIRED", message: "予算を割り付けた口座だけ AI が送れます" } };
  service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json(refusal, 403));
  const refused = await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" });
  expect(refused.isError).toBe(true);
  expect(refused.content[0].text).toContain("送っていません(AI_BUDGET_REQUIRED)");
  expect(refused.content[0].text).toContain("予算を割り付けた口座だけ");
  service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json({}, 502));
  expect((await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).content[0].text).toContain("送り直さない");
  // A later step that could not read the positions: an earlier step may have gone.
  service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json({ error: { code: "FX_ACCOUNT_UNAVAILABLE", message: "建玉を読めません" } }, 409));
  expect((await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).content[0].text).toContain("送り直さない");
});

it("closes a position at the market and cancels a resting order, each through the plan", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const calls = service((method, _path, body) => method === "GET" ? json(positions([{ position: "x1", pair: "EUR_JPY", side: "BUY", size: "3", origin: "qrp" }, { position: "x2", pair: "EUR_JPY", side: "BUY", size: "1", origin: "auto" }], true))
    : body?.dry_run ? json(plan()) : json({ plan_id: "p1", at: 1, pair: "EUR_JPY", action: "close", state: "DONE", stopped: null, steps: [] }));
  // A size larger than the position is not shortened to it: nothing is sent, and the answer holds the position's size.
  const big = await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x1", size: 9, agent: "gemini" });
  expect(big.isError).toBe(true);
  expect(big.content[0].text).toContain("送っていません: 渡された数量 9 が、建玉 x1 の数量 3 より大きいです");
  expect(calls.some(c => c.method === "POST")).toBe(false);
  expect((await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x1", size: 2, agent: "gemini" })).isError).toBeFalsy();
  expect(calls.find(c => c.body?.dry_run)!.body).toMatchObject({ account: "a1", pair: "EUR_JPY", action: "close", position: "x1", size: "2", order_type: "MARKET" });
  calls.length = 0;
  expect((await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x1", agent: "gemini" })).isError).toBeFalsy();
  expect(calls.find(c => c.body?.dry_run)!.body).toMatchObject({ position: "x1", size: "3" });
  // A position a Strategy marked 自動 entered is its own, as on the person's screen.
  expect((await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x2", agent: "gemini" })).isError).toBe(true);
  calls.length = 0;
  expect((await ctx.tools.get("quantsdig_fx_cancel")!.execute({ pair: "EUR_JPY", client_id: "c9", agent: "gemini" })).isError).toBeFalsy();
  expect(calls.find(c => c.body?.dry_run)!.body).toMatchObject({ account: "a1", pair: "EUR_JPY", action: "cancel", client_ids: ["c9"] });
  expect(calls.find(c => c.method === "POST" && !c.body?.dry_run)!.body).toMatchObject({ by: "webmcp:gemini" });
});

it("the day's orders say an order the browser's AI sent, by its name", async () => {
  const { byText } = await import("./FxOrderTicket");
  expect(byText("webmcp:claude")).toBe("ブラウザの AI（claude）");
});

it("tells an AI that a position that is not in QuantsDig's record has no known stop-loss (not none), and leaves the others' answer as it was", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const held = (position: string, origin: string, covered: boolean | null) => ({ position, pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150", opened_at: 0, unrealized_pnl: "0", unrealized_pips: "0", origin,
    protect: covered === null ? null : { stop_price: "149", take_price: null, size: "100", client_ids: ["c"], covered } });
  service(() => json(positions([held("o1", "outside", null), held("o2", "outside", true), held("q1", "qrp", null)])));
  const tool = ctx.tools.get("quantsdig_fx_positions")!;
  expect(tool.description).toContain("取引先に損切りがあるかは分かりません(stop_known: false)");
  const out = JSON.parse((await tool.execute({})).content[0].text) as { accounts: { positions: { positions: { position: string; stop_known?: boolean }[] } }[] };
  const byId = Object.fromEntries(out.accounts[0].positions.positions.map(p => [p.position, p]));
  expect(byId.o1.stop_known).toBe(false);
  expect(byId.o2).not.toHaveProperty("stop_known");
  expect(byId.q1).not.toHaveProperty("stop_known");
});

it("keeps the Service's own stop_known and closing_orders_at_broker of a position as they came", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const held = (position: string, extra: Record<string, unknown>) => ({ position, pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150", opened_at: 0, unrealized_pnl: "0", unrealized_pips: "0", origin: "outside", protect: null, ...extra });
  service(() => json(positions([held("s1", { stop_known: false, closing_orders_at_broker: 3 }), held("s2", { stop_known: true, closing_orders_at_broker: null })])));
  const tool = ctx.tools.get("quantsdig_fx_positions")!;
  expect(tool.description).toContain("closing_orders_at_broker");
  expect(tool.description).toContain("別の建玉の注文も入り得ます");
  const out = JSON.parse((await tool.execute({})).content[0].text) as { accounts: { positions: { positions: Record<string, unknown>[] } }[] };
  const [s1, s2] = out.accounts[0].positions.positions;
  expect(s1).toMatchObject({ stop_known: false, closing_orders_at_broker: 3 });
  expect(s2).toMatchObject({ stop_known: true, closing_orders_at_broker: null });
});
