import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { FxOrderDesk, useFxTrading } from "./FxOrderTicket";
import type { FxOrders } from "./api";
import { setLang } from "./i18n";

// The button of a stopped plan that holds an AI's new orders back (`holds_ai`), and its window.
beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });
const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const plan = (id: string, over: object = {}) => ({ plan_id: id, at: Date.parse("2026-11-26T18:00:00Z"), pair: "USD_JPY", action: "open", state: "STOPPED", stopped: { code: "ORDER_UNKNOWN", message: `止まりの文(${id})` },
  steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "UNKNOWN" }], ...over }) as unknown as FxOrders["plans"][number];
function serve(plans: FxOrders["plans"], checked: (body: Record<string, unknown>) => Response) {
  const posts: { url: string; body: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (url === "/api/accounts") return json({ accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: "" }] });
    if (url.startsWith("/api/fx/positions")) return json({ positions: [], balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" }, limits: { size_unit: "100", new_orders_open: true }, as_of: Date.now() });
    if (init?.method === "POST") { const body = JSON.parse(init.body as string); posts.push({ url, body }); return checked(body); }
    if (url.startsWith("/api/fx/orders")) return json({ plans: plans.map(p => ({ ...p })), outside: [], fills: [], as_of: Date.now() });
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
  return posts;
}
function Desk() { return <FxOrderDesk trade={useFxTrading()} pair="USD_JPY" pip={0.01} />; }
const boxes = async (n: number) => { await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(n)); return screen.getAllByRole("alert"); };

it("is in the box of a plan that holds only; nothing is asked before the press in the window, which lets go of that one plan", async () => {
  const plans = [plan("p1", { holds_ai: true }), plan("p2", { holds_ai: true, pair: "EUR_JPY" }), plan("p3")];
  const posts = serve(plans, body => { delete (plans.find(p => p.plan_id === body.plan_id) as { holds_ai?: boolean }).holds_ai; return json({ plan_id: body.plan_id, checked: true, kept: "UNTIL_STOPPED" }); });
  render(<Desk />);
  const [one, two, three] = await boxes(3);
  expect(one).toHaveTextContent("止まりの文(p1)");
  expect(one).toHaveTextContent("この注文を本人が確かめるまで、この通貨ペアの AI からの新規の注文は送りません。");
  expect(within(two).getByRole("button", { name: "確かめた" })).toBeTruthy();
  expect(within(three).queryByRole("button")).toBeNull();
  fireEvent.click(within(one).getByRole("button", { name: "確かめた" }));
  const window = await screen.findByRole("dialog", { name: "この注文を確かめた" });
  expect(window).toHaveTextContent("USD/JPY（2026-11-27 03:00・新規）");
  expect(window).toHaveTextContent("QuantsDig を起動し直すと、もう一度確かめる必要があります。");
  fireEvent.click(within(window).getByRole("button", { name: "やめる" }));
  expect(posts).toEqual([]);
  fireEvent.click(within(one).getByRole("button", { name: "確かめた" }));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "確かめた" }));
  await waitFor(() => expect(within(screen.getAllByRole("alert")[0]).queryByRole("button")).toBeNull());
  expect(posts).toEqual([{ url: "/api/fx/orders/checked", body: { account: "a3", plan_id: "p1", human_confirmed: true } }]);
  expect(within(screen.getAllByRole("alert")[1]).getByRole("button", { name: "確かめた" })).toBeTruthy();
});

const taken = { n: 1, kind: "CANCEL", state: "CANCELLED" }, closing = (state: string) => ({ n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state });
const over = (id: string, state: string, more: object = {}) => plan(id, { action: "close", state: "DONE", stopped: null, holds_ai: true, steps: [taken, closing(state)], ...more });
const OFF = "損切り・利確の注文は取り消されていて、付け直していません。QuantsDig の記録では、建玉が残っていれば、損切りのない状態です。";
it.each([
  ["REJECTED", { notice: "決済は取引先に断られました。" }, "USD/JPY の決済は通りませんでした", "決済は取引先に断られました。", 1],
  ["EXPIRED", {}, "USD/JPY の決済は通りませんでした", OFF, 0],
  ["UNKNOWN", {}, "USD/JPY の決済の結果が分かりません", OFF, 0],
] as const)("is in one box of a close that is over (%s) after its stop was taken off, which says the position may have none; once looked at, only the Service's own words stay", async (state, more, head, words, left) => {
  const plans = [over("p1", state, more)];
  const posts = serve(plans, () => { delete (plans[0] as { holds_ai?: boolean }).holds_ai; return json({ checked: true }); });
  render(<Desk />);
  const [box] = await boxes(1);
  expect(box).toHaveTextContent(head);
  expect(box).toHaveTextContent(words);
  expect(box).toHaveTextContent("AI からの新規の注文は送りません。");
  if (state === "UNKNOWN") expect(box).not.toHaveTextContent("通りませんでした");
  fireEvent.click(within(box).getByRole("button", { name: "確かめた" }));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "確かめた" }));
  await waitFor(() => expect(screen.queryAllByRole("button", { name: "確かめた" })).toHaveLength(0));
  expect(posts.map(p => p.body.plan_id)).toEqual(["p1"]);
  expect(screen.queryAllByRole("alert")).toHaveLength(left);
});

it("says a close that is over in English, and puts no box for one that holds nothing", async () => {
  setLang("en");
  serve([over("p1", "UNKNOWN"), over("p2", "EXPIRED"), over("p3", "EXPIRED", { holds_ai: undefined })], () => json({}));
  render(<Desk />);
  const [unknown, expired] = await boxes(2);
  expect(unknown).toHaveTextContent("The result of the close on USD/JPY is not known");
  expect(expired).toHaveTextContent("The close on USD/JPY did not go through");
  for (const b of [unknown, expired]) { expect(b).toHaveTextContent("has no stop-loss"); expect(b.textContent).not.toMatch(/[ぁ-んァ-ン一-龥]/); }
});

it("says why when it is refused, stays open, and is in English on an English screen", async () => {
  setLang("en");
  serve([plan("p1", { holds_ai: true, stopped: { code: "X", message: "Stopped." } })], () => json({ error: { code: "FX_LEDGER_UNREADABLE", message: "x" } }, 503));
  render(<Desk />);
  const [box] = await boxes(1);
  expect(box.textContent).not.toMatch(/[ぁ-んァ-ン一-龥]/);
  fireEvent.click(within(box).getByRole("button", { name: "Checked" }));
  const window = await screen.findByRole("dialog");
  expect(window.textContent).not.toMatch(/[ぁ-んァ-ン一-龥]/);
  fireEvent.click(within(window).getByRole("button", { name: "Checked" }));
  expect(await within(window).findByRole("alert")).not.toHaveTextContent(/^$/);
  expect(within(window).getByRole("button", { name: "Checked" })).toBeEnabled();
});
