import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import FxOrderButtons, { FxOrderDesk, useFxTrading } from "./FxOrderTicket";
import { LedgerChecked, guardWords } from "./FxLedger";
import type { FxOrders, FxPositions, FxQuote } from "./api";
import { getLang, setLang } from "./i18n";
import { ja } from "./i18n/ja";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });

type Call = { method: string; url: string; body?: Record<string, unknown> };
const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const q: FxQuote = { pair: "USD_JPY", bid: 150.1, ask: 150.104, t: 0 };
const JA_BEHIND = (ja as Record<string, string>)["fxl.behind.words"]
  .replace("{positions}", "1").replace("{orders}", "0").replace("{executions}", "2");
const behindPlan = (over: object = {}): FxOrders["plans"][number] => ({ plan_id: "pB", at: Date.now(), pair: "USD_JPY", action: "open", state: "STOPPED",
  stopped: { code: "LEDGER_BEHIND", message: JA_BEHIND }, words_code: "LEDGER_BEHIND", words_values: { positions: 1, orders: 0, executions: 2 },
  steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "SKIPPED", reason: "NOT_SENT_LEDGER_BEHIND" } as never], ...over }) as FxOrders["plans"][number];
const positions = (): FxPositions => ({ positions: [], balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" },
  limits: { size_unit: "100", daily_count: { used: 0, limit: 20 }, daily_loss_jpy: { used: "0", limit: "1000" }, new_orders_open: true }, as_of: Date.now() });

/** The Service for the desk, and the answers of `POST /api/fx/ledger/checked` in turn. */
function serve(plans: FxOrders["plans"], checked: (body: Record<string, unknown>, n: number) => Response = () => json(200, { account: "a3", checked: true, found: { positions: 0, orders: 0, executions: 0 }, lasts_until: "SERVICE_STOPPED" })) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url, body });
    if (url === "/api/accounts") return json(200, { accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: "", saved_at: "" }] });
    if (url.startsWith("/api/fx/positions")) return json(200, positions());
    if (url.startsWith("/api/fx/orders") && method === "GET") return json(200, { plans, outside: [], fills: [], as_of: Date.now() } satisfies FxOrders);
    if (url === "/api/fx/ledger/checked") return checked(body ?? {}, calls.filter(c => c.url === "/api/fx/ledger/checked").length);
    return json(404, { error: { code: "NOT_FOUND", message: "x" } });
  }));
  return calls;
}
function Desk() {
  const trade = useFxTrading();
  return <><FxOrderButtons trade={trade} quote={q} pair="USD_JPY" pip={0.01} /><FxOrderDesk trade={trade} pair="USD_JPY" pip={0.01} quote={q} /></>;
}
const holds = (over: Record<string, unknown> = {}) => json(409, { error: { code: "FX_LEDGER_BROKER_HOLDS", message: "x" }, positions: 1, orders: 0, executions: 2,
  ids: { positions: ["8812"], orders: [], executions: ["q1a", "q2b"] }, complete: true, ...over });

it("puts the button of 「確かめた」 in the red box of a plan stopped with LEDGER_BEHIND only, with the Service's words as said", async () => {
  serve([behindPlan(), behindPlan({ plan_id: "pU", stopped: { code: "LEDGER_CHECK_UNREAD", message: "読めなかった" }, words_code: "LEDGER_CHECK_UNREAD", words_values: {} }), behindPlan({ plan_id: "pO", stopped: { code: "ENTRY_FILLED", message: "別の止まり" }, words_code: undefined })]);
  render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(3));
  const [behind, unread, other] = screen.getAllByRole("alert");
  expect(behind).toHaveTextContent(JA_BEHIND);
  expect(within(behind).getByRole("button", { name: "確かめた" })).toBeInTheDocument();
  expect(within(unread).queryByRole("button")).toBeNull();
  expect(within(other).queryByRole("button")).toBeNull();
});

it("says the stop in English, with the counts, on an English screen", async () => {
  setLang("en");
  serve([behindPlan()]);
  render(<Desk />);
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("1 position(s), 0 unfilled new order(s), 2 fill(s)");
  expect(alert).not.toHaveTextContent("取引先");
  expect(within(alert).getByRole("button", { name: "Checked" })).toBeInTheDocument();
  expect(guardWords("読めなかった", "LEDGER_CHECK_UNREAD", {})).toMatch(/^The ledger could not be checked against the broker/);
  // No counts in the values: said as "some", never a blank or an undefined.
  expect(guardWords(JA_BEHIND, "LEDGER_BEHIND", undefined)).toContain("some position(s)");
  expect(getLang()).toBe("en");
});

it("asks nothing of the Service before the press in the window, and sends 「確かめた」 once it is pressed; where nothing is unexplained it goes through", async () => {
  const calls = serve([behindPlan()]);
  render(<Desk />);
  fireEvent.click(within(await screen.findByRole("alert")).getByRole("button", { name: "確かめた" }));
  const window = await screen.findByRole("dialog", { name: "取引先の画面と見比べた" });
  expect(calls.some(c => c.url === "/api/fx/ledger/checked")).toBe(false);
  expect(window).toHaveTextContent("QuantsDig を止める・起動し直すまでです");
  fireEvent.click(within(window).getByRole("button", { name: "確かめた" }));
  await waitFor(() => expect(screen.getByText(/確かめたと記しました/)).toBeInTheDocument());
  const sent = calls.filter(c => c.url === "/api/fx/ledger/checked");
  expect(sent).toHaveLength(1);
  expect(sent[0].method).toBe("POST");
  expect(sent[0].body).toEqual({ account: "a3", human_confirmed: true });
  expect(screen.getByText(/止まった注文は送られていません/)).toBeInTheDocument();
});

it("shows what the broker holds (counts and ids), sends the same counts and ids when the person goes on, and says so when they changed meanwhile", async () => {
  const calls = serve([behindPlan()], (_body, n) => n === 1 ? holds({ complete: false })
    : n === 2 ? holds({ positions: 2, ids: { positions: ["8812", "8813"], orders: [], executions: ["q1a", "q2b"] } })
    : json(200, { account: "a3", checked: true, found: { positions: 2, orders: 0, executions: 2 }, lasts_until: "SERVICE_STOPPED" }));
  render(<Desk />);
  fireEvent.click(within(await screen.findByRole("alert")).getByRole("button", { name: "確かめた" }));
  const window = await screen.findByRole("dialog", { name: "取引先の画面と見比べた" });
  fireEvent.click(within(window).getByRole("button", { name: "確かめた" }));
  await within(window).findByText(/建玉 1 件、新規の未約定の注文 0 件、QuantsDig が出した形の id の直近1日の約定 2 件/);
  expect(window).toHaveTextContent("建玉の id: 8812");
  expect(window).toHaveTextContent("約定の id: q1a、q2b");
  expect(window).not.toHaveTextContent("未約定の注文の id");
  expect(window).toHaveTextContent("全部は読めていません");
  // Going on sends the counts and all the ids that were shown.
  fireEvent.click(within(window).getByRole("button", { name: "これらを承知で、確かめた" }));
  await within(window).findByText("見せたあとで、取引先の物が変わりました。もう一度、見比べてください。");
  expect(calls.filter(c => c.url === "/api/fx/ledger/checked")[1].body).toEqual({ account: "a3", human_confirmed: true, accept_open: { positions: 1, orders: 0, executions: 2, ids: { positions: ["8812"], orders: [], executions: ["q1a", "q2b"] } } });
  expect(window).toHaveTextContent("建玉の id: 8812、8813");
  fireEvent.click(within(window).getByRole("button", { name: "これらを承知で、確かめた" }));
  await waitFor(() => expect(screen.getByText(/確かめたと記しました/)).toBeInTheDocument());
  expect(calls.filter(c => c.url === "/api/fx/ledger/checked")[2].body).toEqual({ account: "a3", human_confirmed: true, accept_open: { positions: 2, orders: 0, executions: 2, ids: { positions: ["8812", "8813"], orders: [], executions: ["q1a", "q2b"] } } });
});

it("keeps the window open and says why when the Service refuses, and cuts a long list of ids", async () => {
  const many = Array.from({ length: 25 }, (_, i) => `q${i}`);
  const refused = render(<LedgerChecked account="a3" refresh={() => {}} />);
  vi.stubGlobal("fetch", vi.fn(async () => json(400, { error: { code: "INVALID", message: "この記録は照らす物ではありません" } })));
  fireEvent.click(screen.getByRole("button", { name: "確かめた" }));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "確かめた" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("この記録は照らす物ではありません");
  refused.unmount();
  const sentBodies: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => { sentBodies.push(JSON.parse(init!.body as string)); return holds({ executions: 25, ids: { positions: [], orders: [], executions: many } }); }));
  render(<LedgerChecked account="a3" refresh={() => {}} />);
  fireEvent.click(screen.getByRole("button", { name: "確かめた" }));
  fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "確かめた" }));
  const text = (await screen.findByText(/約定の id:/)).textContent!;
  expect(text).toContain("q19");
  expect(text).not.toContain("q20、");
  expect(text).toContain("ほか 5 件");
  // What is cut on the screen is not cut in what is sent: the Service compares all the ids.
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "これらを承知で、確かめた" }));
  await waitFor(() => expect(sentBodies).toHaveLength(2));
  expect((sentBodies[1].accept_open as { ids: { executions: string[] } }).ids.executions).toEqual(many);
});

it("does not say a new order stopped for the check of the ledgers as sent, when it was pressed", async () => {
  const plan = { plan_id: "p1", expires_at: Date.now() + 30_000, quote: { bid: "150.100", ask: "150.104", t: 0 },
    steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", bound: "150.134", when: "NOW", text: "成行で 100 通貨を買う(150.134 まで)" },
      { n: 2, kind: "STOP", position_effect: "CLOSE", side: "SELL", size: "100", when: "AFTER_FILL", of: 1, text: "損切り" }],
    checks: [{ name: "stage", ok: true }, { name: "stop_present", ok: true }], estimates: { margin_jpy: "601", stop_loss_jpy: "200" }, dry_run_only: false };
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url, body });
    if (url === "/api/accounts") return json(200, { accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: "", saved_at: "" }] });
    if (url.startsWith("/api/fx/positions")) return json(200, positions());
    if (url.startsWith("/api/fx/orders") && method === "GET") return json(200, { plans: [], outside: [], fills: [], as_of: Date.now() });
    if (url === "/api/fx/orders" && body?.dry_run) return json(200, plan);
    if (url === "/api/fx/orders") return json(200, { plan_id: "p1", state: "STOPPED", stopped: { code: "LEDGER_BEHIND", message: JA_BEHIND }, words_code: "LEDGER_BEHIND", steps: [] });
    return json(404, { error: { code: "NOT_FOUND", message: "x" } });
  }));
  render(<Desk />);
  fireEvent.click(await screen.findByRole("button", { name: "新規買い" }));
  await screen.findByText(/「新規買いを実行」で送ります/);
  await new Promise(r => setTimeout(r, 400));
  fireEvent.click(screen.getByRole("button", { name: "新規買いを実行" }));
  expect(await screen.findByText(/送っていません。記録と取引先を照らせていない/)).toBeInTheDocument();
  expect(screen.queryByText(/送りました/)).toBeNull();
}, 15_000);
