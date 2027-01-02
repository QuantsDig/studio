import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { resetScreenBridge } from "./screenBridge";
import { offerFxTrading } from "./fxAiSeat";
import { WebMcpNotice } from "./WebMcpNotice";
import { OLD_REMAINS_WORDS, STOP_NOT_KNOWN_WORDS } from "./FxOrderTicket";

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

// What an AI is told of each shape a plan can stop in: never "not placed" of an order that went out or may have (it would send it again).
const opened = (state: string) => ({ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", state }), closed = (state: string) => ({ n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", state });
const taken = (state: string, more: object = {}) => ({ n: 1, kind: "CANCEL", state, ...more }), guard = (state: string) => ({ n: 3, kind: "OCO", position_effect: "CLOSE", side: "SELL", state });
const NOT_PLACED = /通っていません|送っていません/, AGAIN = "同じ注文を送り直さないこと";
const SHAPES: [string, "order" | "close" | "cancel", string, object[], RegExp, RegExp?][] = [
  ["filled, its stop-loss refused", "order", "STOPPED", [opened("FILLED"), guard("REJECTED")], /^新規の注文は約定しましたが、その後で止まりました\(止まりの文・REJECTED\)。損切り・利確は付いていません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["filled, no answer for its stop-loss", "order", "STOPPED", [opened("FILLED"), guard("SENT")], /^新規の注文は約定しましたが、.*損切り・利確が付いたかは分かりません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["partly filled, stopped", "order", "STOPPED", [opened("PARTIALLY_FILLED"), guard("PLANNED")], /^新規の注文は送りましたが、その後で止まりました.*損切り・利確は付いていません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["no known result, stopped", "order", "STOPPED", [opened("UNKNOWN"), guard("PLANNED")], /^通ったか分かりません。.*同じ注文を送り直さないこと/, NOT_PLACED],
  ["written sent and never found", "order", "STOPPED", [opened("SENT")], /^通ったか分かりません。.*同じ注文を送り直さないこと/, NOT_PLACED],
  ["no answer, still looked for", "order", "RUNNING", [opened("UNKNOWN")], /^通ったか分かりません。.*同じ注文を送り直さないこと/, NOT_PLACED],
  ["filled, the answer for its stop-loss not known, still looked for", "order", "RUNNING", [opened("FILLED"), guard("UNKNOWN")], /^新規の注文は約定しましたが、その後の注文が済んでいません。損切り・利確が付いたかは分かりません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["filled, its stop-loss refused, not stopped yet", "order", "RUNNING", [opened("FILLED"), guard("REJECTED")], /^新規の注文は約定しましたが、その後の注文が済んでいません\(REJECTED\)。損切り・利確は付いていません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["the cancel before the close refused, not stopped yet", "close", "RUNNING", [taken("REJECTED"), closed("PLANNED")], /^通ったか分かりません。損切り・利確の注文が残っているかは分かりません。.*同じ注文を送り直さないこと/, NOT_PLACED],
  ["nothing went out", "order", "STOPPED", [opened("SKIPPED"), guard("PLANNED")], /^送っていません\(止まりの文\)。/],
  ["refused by the company", "order", "DONE", [opened("REJECTED"), guard("SKIPPED")], /^通っていません\(/],
  ["closed, the stop-loss of what is left refused", "close", "STOPPED", [taken("CANCELLED"), closed("FILLED"), guard("REJECTED")], /^決済は約定しましたが、その後で止まりました.*損切り・利確は付いていません。同じ注文を送り直さないこと/, NOT_PLACED],
  ["closed, the stop-loss taken off seems to remain", "close", "STOPPED", [taken("CANCELLED"), closed("FILLED"), { ...guard("SKIPPED"), reason: "GUARD_REMAINS" }], /^決済は約定しましたが、その後で止まりました.*前の損切り・利確が取引先に残っている見込みなので、残りの建玉の損切り・利確は送っていません。同じ注文を送り直さないこと/, /通っていません|損切り・利確は付いていません/],
  ["the stop-loss taken off, the close not sent", "close", "STOPPED", [taken("CANCELLED"), closed("PLANNED")], /^決済は送っていません\(止まりの文\)。損切り・利確の注文は取り消されていて、付け直していません。/],
  ["one of two taken off, the close not sent", "close", "STOPPED", [taken("CANCELLED"), taken("REJECTED", { n: 4 }), closed("PLANNED")], /^決済は送っていません.*損切り・利確の注文の一部は取り消されていて、付け直していません。/],
  ["not known whether the stop-loss is off, the close not sent", "close", "STOPPED", [taken("UNKNOWN"), closed("PLANNED")], /^決済は送っていません.*損切り・利確の注文が残っているかは分かりません。/],
  ["the stop-loss taken off, the close refused", "close", "DONE", [taken("CANCELLED"), closed("EXPIRED")], /^通っていません.*損切り・利確の注文は取り消されていて、付け直していません。/],
  ["the stop-loss taken off, the close with no known result", "close", "STOPPED", [taken("CANCELLED"), closed("UNKNOWN")], /^通ったか分かりません。損切り・利確の注文は取り消されていて、付け直していません。.*同じ注文を送り直さないこと/, NOT_PLACED],
  ["cancelled, how much was filled not known", "cancel", "STOPPED", [taken("CANCELLED", { reason: "FILLED_QUANTITY_UNREADABLE" })], /^注文は取り消されましたが、途中で止まりました\(止まりの文\)。/, /通っていません|送っていません|損切り/],
  ["the cancel refused", "cancel", "DONE", [taken("REJECTED")], /^通っていません\(/, /損切り/],
  ["the cancel with no answer", "cancel", "RUNNING", [taken("UNKNOWN")], /^通ったか分かりません。/, NOT_PLACED],
];
it.each(SHAPES)("tells an AI of a plan: %s", async (_name, tool, state, steps, word, not) => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const answer = { plan_id: "p1", at: 1, pair: "USD_JPY", action: tool === "order" ? "open" : tool, state, stopped: state === "STOPPED" ? { code: "A_CODE", message: "止まりの文" } : null, steps };
  const calls = service((method, _path, body) => method === "GET" ? json(positions(tool === "close" ? [{ position: "x1", pair: "USD_JPY", side: "BUY", size: "1", origin: "qrp" }] : [])) : body?.dry_run ? json(plan()) : json(answer));
  const done = await ctx.tools.get(`quantsdig_fx_${tool}`)!.execute({ ...(tool === "order" ? { pair: "USD_JPY", side: "BUY", size: 1 } : tool === "close" ? { position: "x1" } : { pair: "USD_JPY", client_id: "c9" }), agent: "claude" });
  const said = done.content[0].text.split("{")[0];
  expect(done.isError).toBe(true);
  expect(said).toMatch(word);
  if (not) expect(said).not.toMatch(not);
  // Sent once by the tool itself.
  expect(calls.filter(c => c.method === "POST" && !c.body?.dry_run)).toHaveLength(1);
});

it.each([[OLD_REMAINS_WORDS, "前の損切り・利確が取引先に残っている見込みです。"], [STOP_NOT_KNOWN_WORDS, "建玉に損切りが付いているかは分かりません。"]])("does not tell an AI that a position has no stop-loss when a close of a part left another quantity and the Service says %s", async (words, told) => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const answer = { plan_id: "p1", at: 1, pair: "USD_JPY", action: "close", state: "STOPPED", stopped: { code: "PROTECT_SIZE_CHANGED", message: `損切り・利確は付けていません。${words}。` },
    steps: [taken("CANCELLED"), { ...closed("CANCELLED"), filled: "1" }, { ...guard("SKIPPED"), reason: "SIZE_CHANGED" }] };
  service((method, _path, body) => method === "GET" ? json(positions([{ position: "x1", pair: "USD_JPY", side: "BUY", size: "3", origin: "qrp" }])) : body?.dry_run ? json(plan()) : json(answer));
  const said = (await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x1", agent: "claude" })).content[0].text.split("{")[0];
  expect(said).toContain(`${told}同じ注文を送り直さないこと`);
  expect(said).not.toContain("損切り・利確は付いていません。");
});

it.each([["FILLS_UNCONFIRMED", "約定した数量を確かめています"], [undefined, "損切り・利確はまだ付いていません。"]])("tells an AI, and the person, that a filled order has no stop-loss yet (%s)", async (reason, word) => {
  const view = render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const run = (step: object) => ({ plan_id: "p1", at: 1, pair: "USD_JPY", action: "open", state: "RUNNING", stopped: null, steps: [opened("FILLED"), step] });
  const press = async (r: object) => { service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json(r)); return ctx.tools.get("quantsdig_fx_order")!.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" }); };
  const done = await press(run({ ...guard("PLANNED"), reason })), told = JSON.parse(done.content[0].text);
  expect(done.isError).toBeFalsy();
  expect(told.sent).toBe(true);
  expect(told.note).toContain("損切り・利確はまだ付いていません。");
  expect(told.note).toContain(word);
  expect(told.note).toContain(AGAIN);
  await vi.waitFor(() => expect(view.container.textContent).toContain("を送りました。損切り・利確はまだ付いていません。"));
  expect(JSON.parse((await press({ ...run(guard("PENDING")), state: "DONE" })).content[0].text).note).toBeUndefined();
});

it("never tells an AI that an order that went out or may have is not placed, whichever the states are", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  for (const state of ["STOPPED", "RUNNING", "DONE"]) for (const a of ["SENT", "PENDING", "PARTIALLY_FILLED", "FILLED", "UNKNOWN"]) for (const b of ["PLANNED", "SENT", "PENDING", "CANCELLED", "REJECTED", "EXPIRED", "UNKNOWN", "SKIPPED"]) {
    service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json({ plan_id: "p1", at: 1, pair: "USD_JPY", action: "open", state, stopped: state === "STOPPED" ? { code: "ANY", message: "x" } : null, steps: [opened(a), guard(b)] }));
    const done = await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" }), said = done.content[0].text.split("{")[0];
    expect(said, `${state} ${a} ${b}`).not.toMatch(NOT_PLACED);
    // (Not an error: it went, and nothing is refused or not known.)
    if (done.isError) expect(said, `${state} ${a} ${b}`).toContain(AGAIN);
    else expect(state === "STOPPED" || a === "UNKNOWN" || b === "UNKNOWN" || b === "REJECTED", `${state} ${a} ${b}`).toBe(false);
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

it.each(["the dry run", "the press"])("a new order held until the person has checked a stopped one is said as not sent at %s, to the AI and to the person, and both say they are an AI's", async at => {
  const view = render(<WebMcpNotice />);
  const refresh = vi.fn();
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh }));
  const order = ctx.tools.get("quantsdig_fx_order")!;
  expect(order.description).toContain("FX_AI_HELD");
  const refusal = { error: { code: "FX_AI_HELD", message: "止まった注文があります。送り直さないでください", words_code: "AI_HELD", words_values: { plan_id: "p0", pair: "USD_JPY", why: "UNKNOWN" } } };
  const calls = service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run && at !== "the dry run" ? json(plan()) : json(refusal, 409));
  let refused!: Awaited<ReturnType<typeof order.execute>>;
  await act(async () => { refused = await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" }); });
  expect(refused.isError).toBe(true);
  expect(refused.content[0].text).toMatch(/^送っていません/);
  expect(refused.content[0].text).toContain("FX_AI_HELD");
  expect(refused.content[0].text).toContain("送り直さないでください");
  const posts = calls.filter(c => c.method === "POST");
  expect(posts.map(c => c.body?.by)).toEqual(Array(at === "the dry run" ? 1 : 2).fill("webmcp:claude"));
  expect(posts.every(c => c.body?.human_confirmed === undefined)).toBe(true);
  expect(refresh).toHaveBeenCalled();
  expect(view.container).toHaveTextContent("は送っていません。止まったまま確かめていない注文があります");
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
  // No answer: the general words of the screen (do it once more) are not said.
  for (const lost of [() => json({}, 502), () => { throw new TypeError("Failed to fetch"); }]) {
    service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : lost());
    const said = (await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).content[0].text;
    expect(said).toMatch(/^送れたか分かりません。.*送り直さない/);
    expect(said).not.toContain("もう一度");
  }
  // A later step that could not read the positions (an earlier step may have gone), the ledger not written after the order, a code not known.
  for (const [code, status] of [["FX_ACCOUNT_UNAVAILABLE", 409], ["FX_LEDGER_NOT_WRITTEN", 500], ["A_CODE_NOT_KNOWN", 409], ["A_CODE_NOT_KNOWN", 503]] as const) {
    service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json({ error: { code, message: "x" } }, status));
    const said = (await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).content[0].text;
    expect(said, code).toMatch(/^送れたか分かりません。.*送り直さない/);
    expect(said, code).not.toContain("送っていません");
  }
  // Something was given to the company and its result is not written: the Service's own words, and not to be sent again.
  service((method, _path, body) => method === "GET" ? json(positions()) : body?.dry_run ? json(plan()) : json({ error: { code: "FX_ORDER_SENT_UNRECORDED", words_code: "SENT_NOT_WRITTEN", words_values: { what: "place" }, message: "注文を取引先へ渡しましたが、届いたか分かりません。" } }, 500));
  const given = (await order.execute({ pair: "USD_JPY", side: "BUY", size: 1, agent: "claude" })).content[0].text;
  expect(given).toMatch(/^注文を取引先へ渡しましたが、届いたか分かりません。.*同じ注文を送り直さないこと/);
  expect(given).not.toMatch(NOT_PLACED);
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

it("reads the latest orders with no day, so that one placed between midnight and nine in Japan is not left out", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const calls = service((_method, path) => path.startsWith("/api/fx/orders") ? json({ plans: [{ plan_id: "p1", state: "STOPPED" }], outside: [], fills: [], as_of: 1 }) : json(positions()));
  const tool = ctx.tools.get("quantsdig_fx_positions")!;
  expect(tool.description).toContain("直近24時間の注文");
  expect(JSON.parse((await tool.execute({})).content[0].text).accounts[0].orders.plans).toHaveLength(1);
  expect(calls.map(c => c.path).filter(p => p.startsWith("/api/fx/orders"))).toEqual(["/api/fx/orders?account=a1"]);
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

// What does not fit the tool's schema is refused before anything is read or asked; it was read as left out (a stop-loss "10" became an order with no stop-loss).
const ORDER = { pair: "USD_JPY", side: "BUY", size: 100 };
it.each([
  ["order", { ...ORDER, stop_pips: "10" }, "stop_pips は数で渡してください"],
  ["order", { ...ORDER, take_pips: "10" }, "take_pips は数で渡してください"],
  ["order", { ...ORDER, bound_pips: "1" }, "bound_pips は数で渡してください"],
  ["order", { ...ORDER, entry: "LIMIT", limit_pips: "10", stop_pips: 10 }, "limit_pips は数で渡してください"],
  ["order", { ...ORDER, stop_pips: 0 }, "stop_pips は 0 より大きい数です"],
  ["order", { ...ORDER, stop_pips: NaN }, "stop_pips は数で渡してください"],
  ["order", { ...ORDER, stop_pip: 10 }, "stop_pip という引数はありません"],
  ["order", { ...ORDER, toString: 1 }, "toString という引数はありません"],
  ["order", { ...ORDER, entry: "STOP" }, "entry は MARKET・LIMIT のどれか"],
  ["order", { ...ORDER, entry: "LIMITT", limit_pips: 10 }, "entry は MARKET・LIMIT のどれか"],
  ["order", { ...ORDER, limit_pips: 10 }, "limit_pips は entry が LIMIT の時だけ"],
  ["order", { ...ORDER, entry: "LIMIT", limit_pips: 10, stop_pips: 10, bound_pips: 1 }, "bound_pips は成行の時だけ"],
  ["order", { ...ORDER, entry: "LIMIT", stop_pips: 10 }, "LIMIT には limit_pips が要ります"],
  ["order", { ...ORDER, size: "100" }, "size は数で渡してください"],
  ["order", { ...ORDER, size: [100] }, "size は数で渡してください"],
  ["order", { ...ORDER, size: 100.5 }, "size は整数です"],
  ["order", { ...ORDER, size: 1e21 }, "size は整数です"],
  ["order", { ...ORDER, size: 0 }, "size は 1 以上です"],
  ["order", { ...ORDER, size: null }, "size が要ります"],
  ["order", { ...ORDER, side: "buy" }, "side は BUY・SELL のどれか"],
  ["order", { ...ORDER, pair: "USDJPY" }, "pair の形が違います"],
  ["order", { ...ORDER, account: 1 }, "account は文字列で渡してください"],
  ["close", { position: "x1", size: "100" }, "size は数で渡してください"],
  ["close", { position: "x1", sise: 100 }, "sise という引数はありません"],
  ["close", { position: 1 }, "position は文字列で渡してください"],
  ["cancel", { pair: "USD_JPY", client_id: ["c9"] }, "client_id は文字列で渡してください"],
  ["cancel", { client_id: "c9" }, "pair が要ります"],
])("refuses an order tool's input that does not fit, with nothing sent or planned: %s %j", async (tool, fields, why) => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const calls = service(method => method === "GET" ? json(positions([{ position: "x1", pair: "EUR_JPY", side: "BUY", size: "300", origin: "qrp" }], true)) : json(plan()));
  const done = await ctx.tools.get(`quantsdig_fx_${tool}`)!.execute({ ...fields, agent: "claude" });
  expect(done.isError).toBe(true);
  expect(done.content[0].text).toMatch(/^送っていません: /);
  expect(done.content[0].text).toContain(why);
  expect(calls).toEqual([]);
});

it("takes what is left out or null as before: a market order of 3 pips with no stop-loss, and a close of all", async () => {
  render(<WebMcpNotice />);
  act(() => offerFxTrading({ accounts: [{ id: "a1", name: "GMO" }], refresh: () => {} }));
  const calls = service((method, _path, body) => method === "GET" ? json(positions([{ position: "x1", pair: "EUR_JPY", side: "BUY", size: "300", origin: "qrp" }], true)) : body?.dry_run ? json(plan()) : json({ plan_id: "p1", at: 1, pair: "USD_JPY", action: "open", state: "DONE", stopped: null, steps: [] }));
  const empty = { account: null, entry: null, bound_pips: null, limit_pips: null, stop_pips: null, take_pips: null };
  await act(async () => { for (const more of [{}, empty]) await ctx.tools.get("quantsdig_fx_order")!.execute({ ...ORDER, ...more, agent: "claude" }); });
  await act(async () => { for (const more of [{}, { size: null }]) await ctx.tools.get("quantsdig_fx_close")!.execute({ position: "x1", ...more, agent: "claude" }); });
  const asked = calls.filter(c => c.body?.dry_run).map(c => c.body);
  expect(asked).toHaveLength(4);
  for (const a of asked.slice(0, 2)) expect(a).toMatchObject({ action: "open", size: "100", bound_pips: "3", stop_pips: null, take_pips: null });
  for (const a of asked.slice(2)) expect(a).toMatchObject({ action: "close", position: "x1", size: "300" });
});
