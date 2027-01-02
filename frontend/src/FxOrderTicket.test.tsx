import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import FxOrderButtons, { LEDGER_UNREAD_WORDS, wordsOf, CLOSED_FOR, DEFAULT_SETTINGS, FxOrderDesk, askOf, closedLately, forLimit, pressText, pressOf, originText, halfOf, partLabel, ticketOf, useFxTrading } from "./FxOrderTicket";
import type { FxOrderPlan, FxOrders, FxPositions, FxQuote } from "./api";
import type { StopBars } from "./fxStopWays";
import { setLang } from "./i18n";
import { problemOf } from "./fxOrderInput";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });

const q: FxQuote = { pair: "USD_JPY", bid: 150.1, ask: 150.104, t: 0 };

function Desk({ quote = q, bars }: { quote?: FxQuote; bars?: StopBars }) {
  const trade = useFxTrading();
  return <><FxOrderButtons trade={trade} quote={quote} pair="USD_JPY" pip={0.01} bars={bars} /><FxOrderDesk trade={trade} pair="USD_JPY" pip={0.01} quote={quote} /></>;
}

const planAnswer = (over: Partial<FxOrderPlan> = {}): FxOrderPlan => ({
  plan_id: "p1", expires_at: Date.now() + 30_000, quote: { bid: "150.100", ask: "150.104", t: 0 },
  steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", bound: "150.134", when: "NOW", text: "成行で 100 通貨を買う(150.134 まで)" },
    { n: 2, kind: "STOP", position_effect: "CLOSE", side: "SELL", size: "100", when: "AFTER_FILL", of: 1, text: "約定したら、約定の値から 20 pips 下に損切りを置く" }],
  checks: [{ name: "stage", ok: true }, { name: "stop_present", ok: true }], estimates: { margin_jpy: "601", stop_loss_jpy: "200" }, dry_run_only: false, ...over,
});
const positionsAnswer = (over: Partial<FxPositions> = {}): FxPositions => ({
  positions: [
    { position: "8812", pair: "USD_JPY", side: "BUY", size: "300", avg_price: "150.000", opened_at: 0, unrealized_pnl: "-12", unrealized_pips: "-1.2",
      protect: { stop_price: "149.800", take_price: null, size: "300", client_ids: ["m3b"], covered: true, stop_distance_pips: "3.0" }, origin: "qrp",
      warning: "朝5:00〜5:45は直近10日でスプレッドが最大12pipsまで広がりました。損切りまで3.0pipsです" },
    { position: "8813", pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150.050", opened_at: 0, unrealized_pnl: "5", unrealized_pips: "0.5", protect: null, origin: "outside" },
  ],
  balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" },
  limits: { size_unit: "100", daily_count: { used: 3, limit: 20 }, daily_loss_jpy: { used: "0", limit: "1000" }, new_orders_open: true },
  as_of: Date.now(), ...over,
});
const ordersAnswer = (over: Partial<FxOrders> = {}): FxOrders => ({ plans: [], outside: [], fills: [], as_of: Date.now(), ...over });

type Call = { method: string; url: string; body?: Record<string, unknown> };
function serve(answers: { plan?: () => [number, unknown]; send?: () => [number, unknown]; positions?: FxPositions; positionsOf?: () => FxPositions; orders?: FxOrders; noEntry?: boolean; noAccount?: boolean; stage?: number; bars?: unknown } = {}) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? "GET", body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url, body });
    const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/accounts") return json(200, { accounts: answers.noAccount ? [] : [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: answers.stage ?? 2, consent_at: "", saved_at: "" }] });
    if (answers.noEntry) return json(404, { error: { code: "NOT_FOUND", message: "no such API" } });
    if (url.startsWith("/api/fx/bars/") && answers.bars) return json(200, answers.bars);
    if (url.startsWith("/api/fx/positions")) return json(200, answers.positionsOf?.() ?? answers.positions ?? positionsAnswer());
    if (url.startsWith("/api/fx/orders") && method === "GET") return json(200, answers.orders ?? ordersAnswer());
    if (url === "/api/fx/orders" && body?.dry_run) { const [s, v] = answers.plan?.() ?? [200, planAnswer()]; return json(s, v); }
    if (url === "/api/fx/orders") { const [s, v] = answers.send?.() ?? [200, { plan_id: "p1", state: "RUNNING", steps: [] }]; return json(s, v); }
    return json(404, { error: { code: "NOT_FOUND", message: "x" } });
  }));
  return calls;
}

it("prices a buy at the ASK and a sell at the BID, with the stop and take on the right sides, and halves to the unit", () => {
  const buy = ticketOf({ side: "BUY", size: 100, boundPips: 3, stopPips: 20, takePips: 30 }, q, 0.01);
  expect(buy.at).toBe(150.104);
  expect(buy.bound).toBeCloseTo(150.134, 6);
  expect(buy.stop).toBeCloseTo(149.904, 6);
  expect(buy.take).toBeCloseTo(150.404, 6);
  expect(buy.margin).toBe(Math.ceil(150.104 * 100 * 0.04));
  const sell = ticketOf({ side: "SELL", size: 100, boundPips: 3, stopPips: 20 }, q, 0.01);
  expect(sell.bound).toBeCloseTo(150.07, 6);
  expect(sell.stop).toBeCloseTo(150.3, 6);
  expect(ticketOf({ side: "BUY", size: 100, boundPips: 3 }, { ...q, pair: "EUR_USD" }, 0.0001).margin).toBeUndefined();
  expect([50, 100, 200, 300, 1000].map(n => halfOf(n, 100))).toEqual([0, 0, 100, 100, 500]);
  // No unit read: no half is made up (1 would give 150 of 300).
  expect([halfOf(300), halfOf(300, undefined)]).toEqual([0, 0]);
  // 半分決済 only when the part is exactly half; else the button says the size it closes (the size itself is not changed).
  expect([200, 300, 1000, 400, 500].map(n => partLabel(n, 100))).toEqual(["半分決済", "100通貨を決済", "半分決済", "半分決済", "200通貨を決済"]);
  expect([300, 301].map(n => partLabel(n, 1))).toEqual(["半分決済", "150通貨を決済"]);
});

const ready = async () => { await screen.findAllByText(/建玉はありません/); };

it("without the Service's entry, the first press sets the button with the screen's own estimate, and nothing is sent", async () => {
  const calls = serve({ noEntry: true });
  render(<Desk />);
  await waitFor(() => expect(calls.some(c => c.url.startsWith("/api/fx/positions"))).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "買い" }));
  expect(await screen.findByText(/送れません（予行）/)).toBeTruthy();
  expect(screen.getByText(/いまのASK 150.104/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "買いを実行" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  expect(screen.getByRole("button", { name: "買い" })).toBeEnabled();
  expect(screen.getByText("取り消しました。")).toBeTruthy();
  expect(calls.some(c => c.method === "POST" && !c.body?.dry_run)).toBe(false);
});

it("a refusal that is not a missing entry (a provider not up yet) is shown in its own words and read again, not taken for no entry", async () => {
  let down = true, refused = 0;
  serve({ positions: positionsAnswer({ positions: [] }) });
  const base = (globalThis.fetch as unknown as (u: string, i?: RequestInit) => Promise<Response>);
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (down && url.startsWith("/api/fx/positions")) { refused++; return new Response(JSON.stringify({ error: { code: "PROVIDER_NOT_FOUND", message: "no such provider" } }), { status: 404 }); }
    if (down && url === "/api/fx/orders" && init?.body && JSON.parse(init.body as string).dry_run) return new Response(JSON.stringify({ error: { code: "LAN_LOCAL_ONLY", message: "為替の注文と建玉は、QRPを動かしている機械の画面(http://127.0.0.1)からだけ扱えます" } }), { status: 403 });
    return base(url, init);
  }));
  render(<Desk />);
  await waitFor(() => expect(refused).toBeGreaterThan(0));
  fireEvent.click(screen.getByRole("button", { name: "買い" }));
  expect(await screen.findByText(/LAN_LOCAL_ONLY/)).toBeTruthy();
  expect(screen.queryByText(/注文の入口がまだ無い/)).toBeNull();
  down = false;
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  fireEvent.click(screen.getByRole("button", { name: "買い" }));
  expect(await screen.findByText(/約定したら、約定の値から 20 pips 下に損切りを置く/)).toBeTruthy();
});

it("asks the plan for the terms set beforehand on the first press, sends only its plan_id on the second, and a double click sends nothing", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2, stopPips: 20 }));
  const calls = serve({ positions: positionsAnswer({ positions: [] }) });
  render(<Desk />);
  await ready();
  const buy = screen.getByRole("button", { name: "新規買い" });
  fireEvent.click(buy); fireEvent.click(buy);
  expect(await screen.findByText(/約定したら、約定の値から 20 pips 下に損切りを置く/)).toBeTruthy();
  expect(calls.filter(c => c.body?.dry_run).at(-1)!.body).toMatchObject({ dry_run: true, account: "a3", pair: "USD_JPY", action: "open", side: "BUY", size: "100", bound_pips: "2", stop_pips: "20", take_pips: null });
  expect(calls.some(c => c.method === "POST" && !c.body?.dry_run)).toBe(false);
  const go = screen.getByRole("button", { name: "新規買いを実行" });
  await waitFor(() => expect(go).toBeEnabled());
  fireEvent.click(go);
  expect(await screen.findByText("送りました（買い）。")).toBeTruthy();
  const sent = calls.filter(c => c.method === "POST" && !c.body?.dry_run);
  expect(sent).toHaveLength(1);
  expect(Object.keys(sent[0].body!).sort()).toEqual(["human_confirmed", "plan_id", "pressed_at"]);
  expect(sent[0].body).toMatchObject({ plan_id: "p1", human_confirmed: true });
});

const GUARD_WARN = "取引先に、この建玉の決済の注文（損切り・利確）かもしれない注文が1件待っています（QuantsDig の記録にはありません）。決済しても、その注文は取り消しません。決済のあと、取引先の画面で確かめてください";
const GUARD_REFUSED = "取引先の注文を読めなかったので、損切り・利確は付けません。取引先に何も出していません。少し待ってからもう一度どうぞ";

it("shows the warnings of a plan in full before it is sent (in English on an English screen), nothing when the Service gives none, and the words of a refusal to put a stop on in full", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2, stopPips: 20 }));
  const press = async () => { const buy = screen.getByRole("button", { name: /新規買い|Buy/ }); fireEvent.click(buy); fireEvent.click(buy); };
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [200, planAnswer({ warnings: [{ message: GUARD_WARN, words_code: "CLOSE_GUARD_AT_BROKER", words_values: { count: 1 } }] })] });
  const ja = render(<Desk />);
  await ready(); await press();
  expect((await screen.findByText(GUARD_WARN)).className).toContain("fx-down");
  ja.unmount();
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [200, planAnswer()] });
  const none = render(<Desk />);
  await ready(); await press();
  await screen.findByText(/約定したら、約定の値から 20 pips 下に損切りを置く/);
  expect(document.querySelector(".fx-order-strip")!.textContent).not.toContain("取引先に、この建玉");
  none.unmount();
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [503, { error: { code: "FX_ORDERS_UNREAD", message: GUARD_REFUSED, words_code: "GUARD_UNREAD", words_values: {} } }] });
  const refused = render(<Desk />);
  await ready(); await press();
  expect(await screen.findByText(`${GUARD_REFUSED}（FX_ORDERS_UNREAD）`)).toBeTruthy();
  refused.unmount();
  setLang("en");
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [200, planAnswer({ warnings: [{ message: GUARD_WARN, words_code: "CLOSE_GUARD_AT_BROKER", words_values: { count: 1 } }] })] });
  render(<Desk />);
  await ready(); await press();
  expect((await screen.findByText(/^The broker has 1 order\(s\) waiting that may be the stop-loss or take-profit of this position/)).textContent).not.toMatch(/[ぁ-んァ-ン]/);
});

it("says a plan stopped because the broker has a closing order the record does not know (or its orders could not be read) with the Service's words in full, in English on an English screen", async () => {
  const found = "取引先で、この建玉の決済の注文（損切り・利確）が1件待っています。QuantsDig の記録にはありません。今付けると同じ建玉に2つになるので、付けていません（取り消しもしていません）。取引先の画面で取り消してから、付け直してください";
  const plans = () => ordersAnswer({ plans: [unreadPlan({ plan_id: "g1", action: "protect", stopped: { code: "GUARD_AT_BROKER", message: found }, words_code: "GUARD_AT_BROKER_OF", words_values: { count: 1 } }), unreadPlan({ plan_id: "g2", action: "protect", stopped: { code: "GUARD_UNREAD", message: GUARD_REFUSED }, words_code: "GUARD_UNREAD", words_values: {} })] });
  serve({ orders: plans() });
  const ja = render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
  expect(screen.getAllByRole("alert").map(a => a.textContent).join("|")).toContain(found);
  expect(screen.getAllByRole("alert").map(a => a.textContent).join("|")).toContain(GUARD_REFUSED);
  ja.unmount();
  setLang("en");
  serve({ orders: plans() });
  render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
  const [a, b] = screen.getAllByRole("alert").map(x => x.textContent!);
  expect(a).toContain("The broker has 1 closing order(s) (stop-loss or take-profit) waiting for this position.");
  expect(b).toContain("The broker's orders could not be read, so no stop-loss or take-profit was put on.");
  // The words of the Service (after the colon) are English whole; the heading before it is the screen's own and not part of this.
  // (The names of the buttons of the providers screen, which has no English, are quoted as they are on it.)
  expect((a.split(": ")[1] + b.split(": ")[1]).replace(/“[^”]*”/g, "")).not.toMatch(/[ぁ-んァ-ン]/);
});

it("works out a stop below the recent low at the press, shows what it came from and asks for it in pips; refuses when the price is past it", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2, stopWay: "low", stopBars: 3, stopBuffer: 1, takeWay: "r", takeR: 2 }));
  const lows = [149.9, 150.0, 150.02, 150.03];
  const col = (d: number) => lows.map(l => l + d);
  const bars: StopBars = { t: [0, 1, 2, 3], bid: [col(0.05), col(0.1), col(0), col(0.05)], ask: [col(0.054), col(0.104), col(0.004), col(0.054)], frameLabel: "5分足", width: 300_000 };
  const calls = serve({ positions: positionsAnswer({ positions: [] }) });
  const { unmount } = render(<Desk bars={bars} />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  // The middle's low of the last 3 bars is 150.002, 1 pip under it 149.992, from the ASK 150.104: 11.2 pips; the take twice that.
  expect(await screen.findByText(/損切り: 確定した直近3本（5分足）の安値の1pips下 149\.992（今のASKから 11\.2pips）/)).toBeTruthy();
  expect(screen.getByText(/利確: 損切りの幅の2倍 = 22\.4pips/)).toBeTruthy();
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ stop_pips: "11.2", take_pips: "22.4" }));
  unmount();
  const before = calls.filter(c => c.body?.dry_run).length;
  render(<Desk bars={bars} quote={{ pair: "USD_JPY", bid: 149.95, ask: 149.954, t: 0 }} />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  expect((await screen.findByText(/今の値がもう下回っています/)).getAttribute("role")).toBe("alert");
  expect(calls.filter(c => c.body?.dry_run).length).toBe(before);
});

it("reads the stop's bars in the frame picked (not the chart's), and says the stop's width against the spread now", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2, stopWay: "low", stopBars: 3, stopBuffer: 0, barsFrame: "h1" }));
  const lows = [149.5, 149.6, 149.7];
  const col = (d: number) => lows.map(l => l + d);
  const hour = 3_600_000, t0 = Math.floor(Date.now() / hour) * hour - 3 * hour;
  const calls = serve({ positions: positionsAnswer({ positions: [] }), bars: { pair: "USD_JPY", frame: "h1", pip_size: 0.01, t: [t0, t0 + hour, t0 + 2 * hour], bid: [col(0.1), col(0.3), col(0), col(0.2)], ask: [col(0.1), col(0.3), col(0), col(0.2)], minutes: [60, 60, 60], total: 3, truncated: false, elapsed_ms: 1 } });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  // The 1-hour bars' lowest low 149.500, from the ASK 150.104: 60.4 pips; the spread now is 0.4 pips.
  expect(await screen.findByText(/損切り: 確定した直近3本（1時間足）の安値の0pips下 149\.500（今のASKから 60\.4pips）/)).toBeTruthy();
  expect(screen.getByText("損切りの幅 60.4pips は、今のスプレッド 0.4pips の 151倍")).toBeTruthy();
  expect(calls.some(c => c.url.startsWith("/api/fx/bars/USD_JPY/h1/"))).toBe(true);
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ stop_pips: "60.4" }));
});

it("says a call to close when a close went past the manual trailing line, and moves no order", async () => {
  const calls = serve({ positions: positionsAnswer({ positions: [] }) });
  function WithTrail() {
    const trade = useFxTrading();
    return <FxOrderButtons trade={trade} quote={q} pair="USD_JPY" pip={0.01} trails={[{ position: "8812", side: "BUY", line: [{ t: 0, v: 150.3 }], crossed: { t: Date.UTC(2026, 10, 28, 2, 25), close: 150.1, level: 150.3 } }]} />;
  }
  render(<WithTrail />);
  const call = await screen.findByText(/決済の合図（トレーリング）/);
  expect(call.closest("p")!.textContent).toContain("11:25 の足の終値 150.100 が、買いの建玉 8812 の線 150.300 を下回りました。注文は動かしていません。");
  await new Promise(r => setTimeout(r, 50));
  expect(calls.some(c => c.method === "POST")).toBe(false);
});

it("cannot send while the real account's entry is closed, or a check fails (the leverage line without a stop)", async () => {
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [200, planAnswer({ dry_run_only: true })] });
  const { unmount } = render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  expect(await screen.findByText(/実口座の入口がまだ開いていない/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "新規買いを実行" })).toBeDisabled();
  unmount();
  serve({ positions: positionsAnswer({ positions: [] }), plan: () => [409, { error: { code: "FX_ORDER_REFUSED", message: "断りました" },
    checks: [{ name: "leverage", ok: false, effective: "2.4", limit: "2", message: "損切りが無いまま実効レバレッジが2倍を超えます（2.40倍）" }] }] });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  expect((await screen.findByRole("alert")).textContent).toContain("2倍を超えます");
  expect(screen.getByText("送った後の実効レバレッジ 2.40倍")).toBeTruthy();
  expect(screen.getByRole("button", { name: "新規買いを実行" })).toBeDisabled();
});

it("does not send while the account's previous sequence runs, and says so", async () => {
  serve({ positions: positionsAnswer({ positions: [] }), send: () => [409, { error: { code: "FX_PLAN_BUSY", message: "前の並び(p0)がまだ途中です" } }] });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  const go = await screen.findByRole("button", { name: "新規買いを実行" });
  await waitFor(() => expect(go).toBeEnabled());
  fireEvent.click(go);
  expect(await screen.findByText(/前の注文の並びがまだ途中なので送っていません。/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "新規買い" })).toBeEnabled();
});

it("says a press that was not sent because the account's stage was lowered after the press was set, and drops the set press", async () => {
  serve({ positions: positionsAnswer({ positions: [] }), send: () => [409, { error: { code: "FX_STAGE_LOWERED", message: "この口座の注文の段階が2より下がったので送っていません。段階を戻してから、もう一度構えてください" } }] });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  const go = await screen.findByRole("button", { name: "新規買いを実行" });
  await waitFor(() => expect(go).toBeEnabled());
  fireEvent.click(go);
  expect(await screen.findByText(/口座の注文の段階が下がったので、送っていません。段階を戻して、もう一度構えてください。/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "新規買いを実行" })).toBeNull();
  expect(screen.getByRole("button", { name: "新規買い" })).toBeEnabled();
});

it("does not ask a reading-only (stage 1) account for its positions, and says how to send", async () => {
  const calls = serve({ stage: 1 });
  render(<Desk />);
  await waitFor(() => expect(calls.some(c => c.url === "/api/accounts")).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "買い" }));
  expect(await screen.findByText(/GMO の口座（GMO）が段階1なので（口座の画面で段階2にすると送れます）、送れません（予行）。/)).toBeTruthy();
  expect(calls.some(c => c.url.startsWith("/api/fx/"))).toBe(false);
});

it("closes the other side's position on an account that does not hedge, and opens on one that does", () => {
  const set = { ...DEFAULT_SETTINGS, size: 100, boundPips: 3 };
  const held = positionsAnswer();
  expect(askOf("a3", "USD_JPY", "SELL", set, held)).toEqual({ account: "a3", pair: "USD_JPY", action: "close", position: "8812", size: "100", order_type: "MARKET", price: null });
  expect(askOf("a3", "USD_JPY", "BUY", set, held)).toMatchObject({ action: "add", side: "BUY", size: "100" });
  expect(askOf("a3", "USD_JPY", "SELL", set, positionsAnswer({ limits: { size_unit: "100", hedging: true, new_orders_open: true } }))).toMatchObject({ action: "open", side: "SELL" });
  expect(askOf("a3", "EUR_USD", "SELL", set, held)).toMatchObject({ action: "open", side: "SELL", stop_pips: null });
});

it("keeps the terms set beforehand in this browser, with no size limit of its own: only the connection's unit is checked, and only where it is said", async () => {
  serve({ noEntry: true });
  render(<Desk />);
  fireEvent.click(screen.getByRole("button", { name: "売買設定" }));
  // The connection says nothing (no positions read): a size of 300 is kept as typed and accepted; only a non-whole number is not.
  fireEvent.change(await screen.findByLabelText("数量（通貨）"), { target: { value: "300" } });
  expect((screen.getByLabelText(/^数量（通貨）/) as HTMLInputElement).value).toBe("300");
  expect(screen.queryByRole("alert")).toBeNull();
  fireEvent.change(screen.getByLabelText(/^数量（通貨）/), { target: { value: "150.5" } });
  expect(screen.getByRole("alert").textContent).toBe("150.5 は受け付けられません。数量は1以上の整数（通貨）です。");
  expect(screen.getByRole("button", { name: "決める" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText(/^数量（通貨）/), { target: { value: "100" } });
  expect(screen.queryByRole("alert")).toBeNull();
  // With no stop and no trailing, nothing reads the bars: no fold of how they are read.
  expect(screen.queryByText("損切りの決め方の中身")).toBeNull();
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "pips" } });
  expect(screen.getByText("損切りの決め方の中身")).toBeInTheDocument();
  // With pips only, the bars are not explained.
  expect(screen.queryByText(/^直近N本・直近の谷山・ATR は/)).toBeNull();
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "atr" } });
  expect(screen.getByText(/^直近N本・直近の谷山・ATR は/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "pips" } });
  fireEvent.change(screen.getByLabelText("損切り（pips）"), { target: { value: "15" } });
  fireEvent.click(screen.getByRole("button", { name: "決める" }));
  expect(JSON.parse(localStorage.getItem("qrp.fx-order.settings")!)).toMatchObject({ size: 100, boundPips: 3, stopPips: 15 });
  expect(screen.getByRole("button", { name: "売買設定" }).title).toContain("損切り15pips");
});

it("says of a position that is not in the record that it is not known whether it has a stop-loss, of one that is in the record with none that it has none, and both in the heading when both are there", async () => {
  const held = (position: string, origin: string, protect: unknown = null) => ({ position, pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150.050", opened_at: 0, unrealized_pnl: "5", unrealized_pips: "0.5", protect, origin });
  const covered = { stop_price: "149.800", take_price: null, size: "100", client_ids: ["m3b"], covered: true };
  const run = async (...positions: unknown[]) => {
    cleanup();
    serve({ positions: positionsAnswer({ positions: positions as never }) });
    render(<Desk />);
    const table = await screen.findByRole("table", { name: "建玉" });
    return { rows: within(table).getAllByRole("row").slice(1).map(r => r.textContent!), head: document.querySelector("details.fx-order-desk summary")!.textContent! };
  };
  const out = await run(held("o1", "outside"));
  expect(out.rows[0]).toContain("損切りがあるか分かりません（QuantsDig の記録にありません。取引先に損切りが無いこともあります。取引先の画面で確かめてください。）");
  expect(out.head).toContain("損切りがあるか分からない建玉あり");
  expect(out.head).not.toContain("損切りの無い建玉あり");
  const mine = await run(held("q1", "qrp"));
  expect(mine.rows[0]).toContain("損切りが掛かっていません");
  expect(mine.head).toContain("損切りの無い建玉あり");
  expect(mine.head).not.toContain("分からない");
  const both = await run(held("q1", "qrp"), held("o1", "outside"), held("c1", "qrp", covered));
  expect(both.head).toContain("損切りの無い建玉あり");
  expect(both.head).toContain("損切りがあるか分からない建玉あり");
  // An outside position whose stop-loss QuantsDig put on (it is in the record) is shown as it was; one with every position covered says neither.
  const fine = await run(held("o2", "outside", covered), held("c1", "qrp", covered));
  expect(fine.rows[0]).toContain("149.800 / —");
  expect(fine.head).not.toContain("損切りの無い");
  expect(fine.head).not.toContain("分からない");
  setLang("en");
  const en = await run(held("o1", "outside"), held("q1", "qrp"));
  expect(en.head).toContain("a position with no stop-loss");
  expect(en.head).toContain("a position whose stop-loss is not known");
  expect(en.rows[0]).toContain("It is not known whether there is a stop-loss（It is not in QuantsDig's record. There may be no stop-loss at the broker. Check on the broker's screen.）");
  expect(en.rows[1]).toContain("No stop-loss is on it");
});

it("reads the Service's stop_known and closing_orders_at_broker: a count of orders that may be closing orders of the position (other positions' orders can be among them), none seen, or nothing said when it was not read", async () => {
  const held = (position: string, extra: Record<string, unknown>) => ({ position, pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150.050", opened_at: 0, unrealized_pnl: "5", unrealized_pips: "0.5", protect: null, origin: "outside", ...extra });
  const run = async (...positions: unknown[]) => {
    cleanup();
    serve({ positions: positionsAnswer({ positions: positions as never }) });
    render(<Desk />);
    const table = await screen.findByRole("table", { name: "建玉" });
    return { rows: within(table).getAllByRole("row").slice(1).map(r => r.textContent!), head: document.querySelector("details.fx-order-desk summary")!.textContent! };
  };
  const some = await run(held("o1", { stop_known: false, closing_orders_at_broker: 2 }));
  expect(some.rows[0]).toContain("損切りがあるか分かりません（QuantsDig の記録にありません。取引先に損切りが無いこともあります。）取引先に、この建玉の決済の注文かもしれない注文が2件待っています（QuantsDig の記録にありません。別の建玉の注文が入っていることもあります）。取引先の画面で確かめてください。");
  const none = await run(held("o1", { stop_known: false, closing_orders_at_broker: 0 }));
  expect(none.rows[0]).toContain("損切りがあるか分かりません（QuantsDig の記録にありません。取引先に損切りが無いこともあります。）取引先の待っている注文には、この建玉の決済の注文は見当たりません。取引先の画面で確かめてください。");
  expect(none.head).toContain("損切りがあるか分からない建玉あり");
  // Not read (null) or an older Service (no field): the one sentence as before, no count.
  for (const extra of [{ stop_known: false, closing_orders_at_broker: null }, { stop_known: false }, {}]) {
    const r = await run(held("o1", extra));
    expect(r.rows[0]).toContain("損切りがあるか分かりません（QuantsDig の記録にありません。取引先に損切りが無いこともあります。取引先の画面で確かめてください。）");
    expect(r.rows[0]).not.toContain("件待っています");
    expect(r.rows[0]).not.toContain("見当たりません");
  }
  // The Service's stop_known wins: true says "none" for a position that has no stop in the record, even if it is marked outside.
  const known = await run(held("o1", { stop_known: true, closing_orders_at_broker: null }));
  expect(known.rows[0]).toContain("損切りが掛かっていません");
  expect(known.head).toContain("損切りの無い建玉あり");
  expect(known.head).not.toContain("分からない");
  setLang("en");
  const en = await run(held("o1", { stop_known: false, closing_orders_at_broker: 1 }), held("o2", { stop_known: false, closing_orders_at_broker: 0 }));
  expect(en.rows[0]).toContain("（It is not in QuantsDig's record. There may be no stop-loss at the broker.）1 order(s) waiting at the broker may be closing orders of this position (they are not in QuantsDig's record; orders of other positions can be among them). Check on the broker's screen.");
  expect(en.rows[1]).toContain("Among the orders waiting at the broker, none looks like a closing order of this position. Check on the broker's screen.");
});

it("says of a position in the record whose stop_known is false that the record cannot be written, not that the position is not in it; covered false and no protect at all are both said as none", async () => {
  const held = (position: string, extra: Record<string, unknown>) => ({ position, pair: "USD_JPY", side: "BUY", size: "100", avg_price: "150.050", opened_at: 0, unrealized_pnl: "5", unrealized_pips: "0.5", protect: null, origin: "qrp", stop_known: true, ...extra });
  const bare = { stop_price: null, take_price: null, size: "0", client_ids: [], covered: false };
  for (const [lang, unknown, none] of [["ja", "損切りがあるか分かりません（QuantsDig の記録に書けないので、損切りを付けられたか分かりません。取引先の画面で確かめてください。）", "損切りが掛かっていません"],
    ["en", "It is not known whether there is a stop-loss（QuantsDig cannot write to its ledger, so it is not known whether a stop-loss was put on. Check on the broker's screen.）", "No stop-loss is on it"]] as const) {
    setLang(lang);
    serve({ positions: positionsAnswer({ positions: [held("q1", { stop_known: false }), held("q2", { stop_known: false, protect: bare }), held("q3", {}), held("q4", { protect: bare })] as never }) });
    render(<Desk />);
    const rows = within(await screen.findByRole("table", { name: "建玉" })).getAllByRole("row").slice(1).map(r => r.textContent!);
    expect(rows[0]).toContain(unknown);
    expect(rows[1]).toContain(unknown);
    for (const row of rows.slice(2)) { expect(row).toContain(none); expect(row).not.toContain(unknown.slice(0, 12)); }
    cleanup();
  }
});

it("lists the positions with add, half and all, marks one without a stop, and shows a stopped sequence in large type", async () => {
  const calls = serve({ orders: ordersAnswer({ plans: [{ plan_id: "p0", at: Date.now(), pair: "USD_JPY", action: "open", state: "STOPPED",
    stopped: { code: "PROTECT_NOT_ATTACHED", message: "損切りを付けられませんでした" },
    steps: [{ n: 1, kind: "MARKET", side: "BUY", size: "100", state: "FILLED", text: "成行で 100 通貨を買う(150.134 まで)" }] }] }) });
  render(<Desk />);
  expect((await screen.findByRole("alert")).textContent).toContain("損切りを付けられませんでした");
  expect(screen.getByText(/成行で 100 通貨を買う\(150\.134 まで\) — 約定/)).toBeTruthy();
  const table = await screen.findByRole("table", { name: "建玉" });
  const rows = within(table).getAllByRole("row");
  // A position opened outside QuantsDig has no stop-loss in its record: whether the broker has one is not known, which is not said as none.
  expect(rows[2].textContent).toContain("損切りがあるか分かりません");
  expect(rows[2].textContent).not.toContain("損切りが掛かっていません");
  expect(rows[1].textContent).toContain("損切りまで 3.0 pips");
  expect(rows[1].textContent).toContain("スプレッドが最大12pipsまで広がりました");
  fireEvent.click(within(rows[1]).getByRole("button", { name: "100通貨を決済" }));
  expect((await screen.findByLabelText("数量（通貨）") as HTMLInputElement).value).toBe("100");
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "close", position: "8812", size: "100", order_type: "MARKET" }));
});

const closeRefused = (notice?: string | null): FxOrders["plans"][number] => ({ plan_id: "p9", at: Date.now(), pair: "USD_JPY", action: "close", state: "DONE", stopped: null, ...(notice === undefined ? {} : { notice }),
  steps: [{ n: 1, kind: "CANCEL", state: "CANCELLED", text: "損切り・利確を取り消す" }, { n: 2, kind: "MARKET", side: "SELL", size: "100", state: "REJECTED", text: "成行で 100 通貨を売って閉じる" }] });
const NOTICE = "外した損切り・利確は付け直していません。建玉が残っていれば、損切りのない状態です。";

it("says a close that was refused after its stop was taken off as loudly as a stopped plan, though the plan is DONE; nothing is said when there are no words", async () => {
  serve({ orders: ordersAnswer({ plans: [closeRefused(NOTICE)] }) });
  const first = render(<Desk />);
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveClass("fx-order-stopped");
  expect(alert).toHaveTextContent("USD/JPY の決済は通りませんでした");
  expect(alert).toHaveTextContent(NOTICE);
  first.unmount();
  for (const none of [undefined, null, ""]) {
    serve({ orders: ordersAnswer({ plans: [closeRefused(none)] }) });
    const view = render(<Desk />);
    await screen.findByRole("table", { name: "建玉" });
    expect(screen.queryByRole("alert")).toBeNull();
    view.unmount();
  }
});

it("shows the words after the press of a close in the window: the day's orders read again carry them while the plan stays DONE", async () => {
  const answers: NonNullable<Parameters<typeof serve>[0]> = {
    plan: () => [200, planAnswer({ steps: [{ n: 1, kind: "CANCEL", when: "NOW", text: "損切り・利確を取り消す" }, { n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", when: "NOW", text: "成行で 100 通貨を売って閉じる" }] })],
    send: () => { answers.orders = ordersAnswer({ plans: [closeRefused(NOTICE)] }); return [200, { ...closeRefused(NOTICE), plan_id: "p1" }]; },
  };
  serve(answers);
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(within(table).getAllByRole("row")[1]).getByRole("button", { name: "100通貨を決済" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "送る" })).toBeEnabled());
  expect(screen.queryByText(NOTICE, { exact: false })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "送る" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("USD/JPY の決済は通りませんでした");
  expect(alert).toHaveTextContent(NOTICE);
});

const planOf = (action: string, steps: object[], state = "DONE"): FxOrders["plans"][number] => ({ plan_id: `p-${action}-${Math.random()}`, at: Date.now(), pair: "USD_JPY", action: action as never, state: state as never, stopped: null, steps: steps as never });

it("heads a plan of the day's orders by what its main step came to, not by the plan's state alone (DONE is not 'done')", async () => {
  const entry = (state: string, extra: object = {}) => ({ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state, text: "成行で 100 通貨を買う", ...extra });
  const closing = (state: string) => [{ n: 1, kind: "CANCEL", state: "CANCELLED", text: "損切り・利確を取り消す" }, { n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state, text: "成行で 100 通貨を決済する" }];
  const cases: [string, object[], string][] = [
    ["決済", closing("REJECTED"), "通りませんでした・拒否"],
    ["決済", closing("EXPIRED"), "通りませんでした・失効"],
    ["決済", closing("UNKNOWN"), "結果が分かりません"],
    ["決済", closing("PARTIALLY_FILLED"), "一部だけ約定"],
    ["決済", closing("SKIPPED"), "送っていません"],
    ["決済", closing("FILLED"), "済み"],
    ["新規", [entry("REJECTED")], "通りませんでした・拒否"],
    ["新規", [entry("CANCELLED")], "通りませんでした・取消"],
    ["新規", [entry("UNKNOWN")], "結果が分かりません"],
    ["新規", [entry("PARTIALLY_FILLED")], "一部だけ約定"],
    ["新規", [entry("PENDING")], "受付済み・約定はまだ"],
    // The stop put on after the entry was cancelled later by a close: the entry came to its end, "済み".
    ["新規", [entry("FILLED"), { n: 2, kind: "STOP", position_effect: "CLOSE", state: "CANCELLED", text: "損切りを置く" }], "済み"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", text: "注文を取り消す" }], "済み"],
    ["損切り・利確", [{ n: 1, kind: "STOP", position_effect: "CLOSE", state: "PENDING", text: "損切りを置く" }], "済み"],
    ["損切り・利確", [{ n: 1, kind: "STOP", position_effect: "CLOSE", state: "REJECTED", text: "損切りを置く" }], "通りませんでした・拒否"],
    // A limit or stop entry that rests is not filled: not "done".
    ["新規", [entry("PENDING", { kind: "LIMIT" })], "注文中・約定はまだ"],
    ["新規", [entry("PENDING", { kind: "STOP" })], "注文中・約定はまだ"],
    ["買い増し", [entry("PENDING", { kind: "LIMIT" })], "注文中・約定はまだ"],
    ["買い増し", [entry("FILLED")], "済み"],
    // A state not known, a plan with no step for its aim, and an aim that is not known are not "done" either.
    ["新規", [entry("WEIRD")], "結果を確かめてください"],
    ["新規", [], "結果を確かめてください"],
    ["決済", [{ n: 1, kind: "CANCEL", state: "CANCELLED", text: "損切り・利確を取り消す" }], "結果を確かめてください"],
    // A cancel: done only when it cancelled; an order that was gone before, or filled before, is said as that.
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "ALREADY_GONE", text: "注文を取り消す" }], "取り消す前に注文はもうありませんでした"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", filled: "50", text: "注文を取り消す" }], "取り消す前に一部約定"],
    // Part filled and then gone (an expired limit): both are said. No quantity, or a zero, says nothing of a fill.
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "ALREADY_GONE", filled: "30", text: "注文を取り消す" }], "取り消す前に一部約定・注文はもうありませんでした"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "ALREADY_GONE", filled: "0", text: "注文を取り消す" }], "取り消す前に注文はもうありませんでした"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "ALREADY_GONE", filled: null, text: "注文を取り消す" }], "取り消す前に注文はもうありませんでした"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "FILLED_QUANTITY_UNREADABLE", text: "注文を取り消す" }], "結果を確かめてください"],
    ["取消", [{ n: 1, kind: "CANCEL", state: "REJECTED", text: "注文を取り消す" }], "通りませんでした・拒否"],
    // A stop or take-profit that is resting, or that came to its end, is in place; one that was cancelled is said as cancelled.
    ["損切り・利確", [{ n: 1, kind: "STOP", position_effect: "CLOSE", state: "FILLED", text: "損切りを置く" }], "済み"],
    ["損切り・利確", [{ n: 1, kind: "STOP", position_effect: "CLOSE", state: "CANCELLED", text: "損切りを置く" }], "取り消されています"],
    // More than one step for the aim: all must have come to their end; a mix says so.
    ["決済", [...closing("FILLED"), { n: 3, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state: "REJECTED", text: "成行で 100 通貨を決済する" }], "一部だけ通りました・残りは拒否"],
    ["決済", [...closing("REJECTED"), { n: 3, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state: "UNKNOWN", text: "成行で 100 通貨を決済する" }], "通りませんでした・拒否・結果が分かりません"],
    ["決済", [...closing("FILLED"), { n: 3, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state: "FILLED", text: "成行で 100 通貨を決済する" }], "済み"],
  ];
  for (const [action, steps, want] of cases) {
    const kind = action === "決済" ? "close" : action === "新規" ? "open" : action === "買い増し" ? "add" : action === "取消" ? "cancel" : "protect";
    serve({ orders: ordersAnswer({ plans: [planOf(kind, steps)] }) });
    const view = render(<Desk />);
    await screen.findByRole("table", { name: "建玉" });
    fireEvent.click(screen.getByText(/注文と建玉/));
    const line = await screen.findByText(new RegExp(`USD/JPY ${action}（`));
    expect(line.textContent, `${action} ${JSON.stringify(steps.map(x => (x as { state: string }).state))}`).toContain(`（${want}）`);
    view.unmount();
  }
  // The heading is said in the language of the screen too.
  setLang("en");
  try {
    serve({ orders: ordersAnswer({ plans: [planOf("cancel", [{ n: 1, kind: "CANCEL", state: "CANCELLED", reason: "ALREADY_GONE", filled: "30", text: "注文を取り消す" }])] }) });
    const en = render(<Desk />);
    fireEvent.click(await screen.findByText(/注文と建玉/));
    expect((await screen.findByText(/USD\/JPY cancel \(/)).textContent).toContain("(part filled before the cancel; the order was already gone)");
    en.unmount();
  } finally { setLang("ja"); }
  // The plan's own state still speaks for a stopped or a running one.
  serve({ orders: ordersAnswer({ plans: [planOf("close", closing("REJECTED"), "STOPPED"), planOf("open", [entry("SENT")], "RUNNING")] }) });
  render(<Desk />);
  fireEvent.click(await screen.findByText(/注文と建玉/));
  expect((await screen.findByText(/USD\/JPY 決済（/)).textContent).toContain("（止まった）");
  expect(screen.getByText(/USD\/JPY 新規（/).textContent).toContain("（進行中）");
});

it("says the warnings of a close (an order at the broker the record does not know, or its orders not read) before it is sent, from the button and from the table's close, in English on an English screen", async () => {
  const warnings = [{ message: GUARD_WARN, words_code: "CLOSE_GUARD_AT_BROKER", words_values: { count: 2 } }, { message: "取引先の注文を読めなかったので、この建玉に付いた損切り・利確があるか分かりません。決済のあと、取引先の画面で注文を確かめてください", words_code: "CLOSE_ORDERS_UNREAD", words_values: {} }];
  const closePlan = () => [200, planAnswer({ steps: [{ n: 1, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", when: "NOW", text: "成行で 100 通貨を売って閉じる" }], warnings })] as [number, unknown];
  serve({ plan: closePlan });
  const ja = render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByRole("button", { name: "決済(売り)" }));
  expect(await screen.findByText(GUARD_WARN)).toBeTruthy();
  expect(screen.getByText(/取引先の注文を読めなかったので、この建玉に付いた損切り・利確があるか分かりません/)).toBeTruthy();
  ja.unmount();
  setLang("en");
  serve({ plan: closePlan });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByRole("button", { name: "Close (Sell)" }));
  expect(await screen.findByText(/^The broker has 2 order\(s\) waiting that may be the stop-loss or take-profit of this position/)).toBeTruthy();
  expect(screen.getByText(/^The broker's orders could not be read, so it is not known whether this position has a stop-loss or take-profit/)).toBeTruthy();
  expect(screen.getByText(/^The broker has 2 order/).className).toContain("fx-down");
  cleanup(); setLang("ja");
  // From the table's close (a window): the same words, in the window.
  serve({ plan: closePlan });
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(table).getAllByRole("button", { name: "全部決済" })[0]);
  const dialog = await screen.findByRole("dialog", { hidden: true });
  await waitFor(() => expect(within(dialog).getByText(GUARD_WARN).tagName).toBe("P"));
});

it("says on the press of a close by the button that the close did not go through, with the words, not only that it was sent", async () => {
  serve({ plan: () => [200, planAnswer({ steps: [{ n: 1, kind: "CANCEL", when: "NOW", text: "損切り・利確を取り消す" }, { n: 2, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", when: "NOW", text: "成行で 100 通貨を売って閉じる" }] })],
    send: () => [200, closeRefused(NOTICE)] });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByRole("button", { name: "決済(売り)" }));
  await screen.findByText(/損切り・利確を取り消す → 成行で 100 通貨を売って閉じる/);
  await new Promise(r => setTimeout(r, 320));
  fireEvent.click(screen.getByRole("button", { name: /を実行$/ }));
  // As strong as the red box of the day's orders: the same box, in the strip under the buttons, with the first sentence in bold.
  await waitFor(() => expect(document.querySelector(".fx-order-strip .fx-order-stopped")).not.toBeNull());
  const box = document.querySelector(".fx-order-strip .fx-order-stopped")!;
  expect(box.getAttribute("role")).toBe("alert");
  expect(box.querySelector("strong")?.textContent).toBe("決済は通りませんでした。");
  expect(box.textContent).toBe(`決済は通りませんでした。${NOTICE}`);
  // A plain send says only that it was sent, in no box.
  expect(document.querySelectorAll(".fx-order-strip .fx-order-stopped")).toHaveLength(1);
});

it("says the margin ratio only while some margin is held (none is sent with no position)", async () => {
  serve({ positions: positionsAnswer() });
  const { unmount } = render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  expect(document.querySelector(".fx-order-balance")!.textContent).toMatch(/証拠金\?? 618円（維持率 16.1%）/);
  unmount();
  serve({ positions: positionsAnswer({ positions: [], balance: { cash: "10000", available: "10000", margin: "0", margin_ratio: null } }) });
  render(<Desk />);
  await screen.findByText("建玉はありません。");
  const said = document.querySelector(".fx-order-balance")!.textContent!;
  expect(said).toMatch(/証拠金\?? 0円/);
  expect(said).not.toContain("維持率");
});

it("closes new orders and adds when the day's limits say so (closing still open)", async () => {
  serve({ positions: positionsAnswer({ limits: { size_unit: "100", daily_count: { used: 20, limit: 20 }, daily_loss_jpy: { used: "1000", limit: "1000" }, new_orders_open: false } }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  // The buy button says what it does with the buy held (an add), the sell button that it closes it.
  for (const b of screen.getAllByRole("button", { name: "買い増し" })) expect(b).toBeDisabled();
  expect(screen.getByRole("button", { name: "決済(売り)" })).toBeEnabled();
  expect(screen.getAllByRole("button", { name: "全部決済" })[0]).toBeEnabled();
});

it("says under the buttons why neither can be pressed, not in a title a phone does not show", async () => {
  serve({ positions: positionsAnswer({ positions: [], limits: { size_unit: "100", new_orders_open: false } }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" }).catch(() => undefined);
  const note = await screen.findByText(/新規の注文は出せません/);
  expect(note.textContent).toContain("口座の画面で段階2にすると押せます");
});

it("asks for IFDOCO with the limit's width instead of the market's bound, and moves a stop worked out as a level to the limit", () => {
  const set = { ...DEFAULT_SETTINGS, size: 100, entry: "IFDOCO" as const, limitPips: 2 };
  const ask = askOf("a3", "EUR_USD", "BUY", set, positionsAnswer(), { stopPips: 10, takePips: 20 });
  expect(ask).toMatchObject({ action: "open", entry: "IFDOCO", limit_pips: "2", stop_pips: "10", take_pips: "20" });
  expect(ask).not.toHaveProperty("bound_pips");
  expect(askOf("a3", "EUR_USD", "BUY", { ...set, entry: "MARKET" }, positionsAnswer())).toMatchObject({ bound_pips: "3" });
  // A stop needed; a fixed width stays a width from the entry; a level 11.2 pips under the ASK is 9.2 under a limit 2 pips under it.
  expect(forLimit(set, {}).problem).toContain("損切りが要ります");
  expect(forLimit({ ...set, stopWay: "pips", stopPips: 10 }, { stopPips: 10 }).stopPips).toBe(10);
  const low = forLimit({ ...set, stopWay: "low", takeWay: "r", takeR: 2 }, { stopPips: 11.2, stopText: "直近", takePips: 22.4 });
  expect([low.stopPips, low.takePips, low.problem]).toEqual([9.2, 18.4, undefined]);
  expect(forLimit({ ...set, stopWay: "low", limitPips: 12 }, { stopPips: 11.2 }).problem).toContain("越えています");
  expect(forLimit({ ...set, entry: "MARKET" }, {})).toEqual({});
});

it("offers to cancel a limit left resting: the first press shows the Service's plan, the second sends only its plan_id", async () => {
  const calls = serve({
    orders: ordersAnswer({ plans: [{ plan_id: "p0", at: Date.now(), pair: "USD_JPY", action: "open", state: "DONE", stopped: null,
      steps: [{ n: 1, kind: "LIMIT", side: "BUY", size: "100", state: "PENDING", client_id: "c-1", left_resting: true, text: "指値 150.100 で 100 通貨を買う（IFDOCO）" }] }] }),
    plan: () => [200, { ...planAnswer(), steps: [{ n: 1, kind: "CANCEL", when: "NOW", text: "注文 c-1 を取り消す" }] }],
  });
  render(<Desk />);
  expect(await screen.findByText(/約定せず、会社にかかったままです/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "取り消す" }));
  expect(await screen.findByText(/注文 c-1 を取り消す。もう一度押すと送ります/)).toBeTruthy();
  expect(calls.filter(c => c.body?.dry_run).at(-1)!.body).toMatchObject({ action: "cancel", client_ids: ["c-1"], pair: "USD_JPY" });
  await new Promise(r => setTimeout(r, 320));
  fireEvent.click(screen.getByRole("button", { name: "取消を実行" }));
  expect(await screen.findByText("取り消しを送りました。")).toBeTruthy();
  const sent = calls.filter(c => c.method === "POST" && !c.body?.dry_run);
  expect(sent).toHaveLength(1);
  expect(Object.keys(sent[0].body!).sort()).toEqual(["human_confirmed", "plan_id", "pressed_at"]);
});

it("says why a cancel was not done when the limit filled before the press", async () => {
  serve({
    orders: ordersAnswer({ plans: [{ plan_id: "p0", at: Date.now(), pair: "USD_JPY", action: "open", state: "DONE", stopped: null,
      steps: [{ n: 1, kind: "LIMIT", side: "BUY", size: "100", state: "PENDING", client_id: "c-1", left_resting: true, text: "指値で買う" }] }] }),
    plan: () => [200, { ...planAnswer(), steps: [{ n: 1, kind: "CANCEL", when: "NOW", text: "指値 c-1 を取り消す" }] }],
    send: () => [200, { plan_id: "p2", state: "STOPPED", stopped: { code: "ENTRY_FILLED", message: "押す前に約定していたので取り消していません" }, steps: [] }],
  });
  render(<Desk />);
  fireEvent.click(await screen.findByRole("button", { name: "取り消す" }));
  await screen.findByText(/もう一度押すと送ります/);
  await new Promise(r => setTimeout(r, 320));
  fireEvent.click(screen.getByRole("button", { name: "取消を実行" }));
  expect(await screen.findByText("取り消していません: 押す前に約定していたので取り消していません")).toBeTruthy();
});

it("says before the press what a side does with the positions held: close the other side, add to its own, or open", () => {
  const held = positionsAnswer();
  expect(pressText("USD_JPY", "SELL", held)).toBe("決済(売り)");
  expect(pressText("USD_JPY", "BUY", held)).toBe("買い増し");
  expect(pressText("EUR_USD", "SELL", held)).toBe("新規売り");
  expect(pressText("USD_JPY", "SELL", positionsAnswer({ limits: { size_unit: "100", hedging: true, new_orders_open: true } }))).toBe("新規売り");
  expect(pressText("USD_JPY", "SELL", undefined)).toBe("売り");
});

// A buy of 2026-12-05 closed by the stop placed with it (the user pressed 「売り」 49 seconds after and opened a new sell).
const stopped = (at: number): FxOrders => ordersAnswer({
  plans: [{ plan_id: "p0", at: at - 600_000, pair: "USD_JPY", action: "open", state: "DONE", stopped: null, steps: [
    { n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "FILLED", client_id: "c1" },
    { n: 2, kind: "STOP", position_effect: "CLOSE", side: "SELL", size: "100", state: "FILLED", client_id: "c2", stop_price: "149.900" }] }],
  fills: [
    { fill_id: "f1", at: at - 600_000, pair: "USD_JPY", side: "BUY", position_effect: "OPEN", size: "100", price: "150.100", fee: "0", realized_pnl: null, plan_id: "p0", origin: "qrp", client_id: "c1" },
    { fill_id: "f2", at, pair: "USD_JPY", side: "SELL", position_effect: "CLOSE", size: "100", price: "149.900", fee: "0", realized_pnl: "-20", plan_id: "p0", origin: "qrp", client_id: "c2" }],
});

it("finds a position closed lately by its stop or take or outside QRP, not by a close pressed here, for a few minutes", () => {
  const at = Date.UTC(2026, 11, 5, 1, 2);
  expect(closedLately(stopped(at), "USD_JPY", at + 49_000)).toEqual({ at, side: "SELL", size: "100", how: "損切りで決済済み" });
  expect(closedLately(stopped(at), "USD_JPY", at + CLOSED_FOR + 1)).toBeUndefined();
  expect(closedLately(stopped(at), "EUR_USD", at + 1)).toBeUndefined();
  const oco = stopped(at); oco.plans[0].steps[1] = { ...oco.plans[0].steps[1], kind: "OCO", take_price: "150.300" };
  oco.fills[1] = { ...oco.fills[1], price: "150.300" };
  expect(closedLately(oco, "USD_JPY", at + 1)?.how).toBe("利確で決済済み");
  const pressed = stopped(at); pressed.plans[0].steps[1] = { ...pressed.plans[0].steps[1], kind: "MARKET" };
  expect(closedLately(pressed, "USD_JPY", at + 1)).toBeUndefined();
  const outside = stopped(at); outside.fills[1] = { ...outside.fills[1], plan_id: null, origin: "outside", client_id: null };
  expect(closedLately(outside, "USD_JPY", at + 1)?.how).toContain("の外の注文で決済済み");
});

it("says the stop closed the position, and a sell pressed after it is a new sell, at the head of the line", async () => {
  const at = Date.now() - 49_000;
  serve({ positions: positionsAnswer({ positions: [] }), orders: stopped(at), plan: () => [200, planAnswer({ steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "SELL", size: "100", when: "NOW", text: "成行で 100 通貨を売る" }] })] });
  render(<Desk />);
  await ready();
  expect(await screen.findByText(/損切りで決済済み（買いの建玉 100通貨）/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "新規売り" }));
  const alert = await screen.findByText(/建玉はもうありません/);
  expect(alert.getAttribute("role")).toBe("alert");
  expect(alert.textContent).toMatch(/損切りで決済済み）。これは新規の売りです$/);
  expect(await screen.findByRole("button", { name: "新規売りを実行" })).toBeTruthy();
  // A buy is not the side that closed it: nothing more is said.
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  await screen.findByRole("button", { name: "取消" });
  expect(screen.queryByText(/建玉はもうありません/)).toBeNull();
});

it("reads the day's orders again when a position is gone since the last read", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let left = positionsAnswer();
    const calls = serve({ positionsOf: () => left });
    render(<Desk />);
    await screen.findByRole("table", { name: "建玉" });
    const before = calls.filter(c => c.url.startsWith("/api/fx/orders")).length;
    await vi.advanceTimersByTimeAsync(10_500);
    expect(calls.filter(c => c.url.startsWith("/api/fx/orders")).length).toBe(before);
    left = positionsAnswer({ positions: [] });
    await vi.advanceTimersByTimeAsync(10_500);
    await waitFor(() => expect(calls.filter(c => c.url.startsWith("/api/fx/orders")).length).toBe(before + 1));
  } finally { vi.useRealTimers(); }
});

it("tells a position of a Strategy marked 自動 apart, offers closing it all only, and never adds to it or closes it from a side's press", async () => {
  const auto = { position: "9001", pair: "USD_JPY", side: "SELL" as const, size: "1000", avg_price: "150.200", opened_at: 1, unrealized_pnl: "30", unrealized_pips: "0.3",
    protect: { stop_price: "150.400", take_price: null, size: "1000", client_ids: ["a1"], covered: true }, origin: "auto" as const, strategy: { id: "s47", version: 4 } };
  const positions = positionsAnswer({ positions: [auto], limits: { size_unit: "100", new_orders_open: true, hedging: false } });
  serve({ positions, orders: ordersAnswer({ fills: [{ fill_id: "f1", at: Date.now(), pair: "USD_JPY", side: "SELL", position_effect: "OPEN", size: "1000", price: "150.200", fee: "0", realized_pnl: null, origin: "auto", strategy: { id: "s47", version: 4 } }] }) });
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  const row = within(table).getAllByRole("row")[1];
  expect(row.textContent).toContain("USD/JPY（自動 s47 版4）");
  expect(within(row).getByRole("button", { name: "全部決済" })).toBeInTheDocument();
  expect(within(row).queryByRole("button", { name: /半分決済|通貨を決済/ })).toBeNull();
  expect(within(row).queryByRole("button", { name: /増し/ })).toBeNull();
  expect(within(row).queryByRole("button", { name: /損切り/ })).toBeNull();
  expect(row.textContent).toContain("自動の建玉です。手で出せるのは全部決済だけです");
  expect(within(screen.getByRole("table", { name: "約定" })).getAllByRole("row")[1].textContent).toContain("（自動 s47 版4）");
  // A side's press on an account that does not hedge opens beside it, not a close of the Strategy's position.
  expect(pressOf("USD_JPY", "BUY", positions)).toEqual({ action: "open" });
  expect(originText({ origin: "outside" })).toBe("（QuantsDigの外）");
  expect(originText({ origin: "qrp" })).toBe("");
});

it("says that no GMO account is the reason the buttons cannot be pressed, and where to add one", async () => {
  serve({ noAccount: true });
  function NoQuote() {
    const trade = useFxTrading();
    return <FxOrderButtons trade={trade} quote={undefined} pair="USD_JPY" pip={0.01} />;
  }
  render(<NoQuote />);
  expect(await screen.findByText(/注文を出す GMO の口座がまだ無いので押せません/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "データ設定のプロバイダー" })).toHaveAttribute("href", "/setup#setup-providers");
  expect(screen.queryByText(/市場が閉まっている間/)).toBeNull();
});

it("keeps the market-closed reason while an account is there and no price comes", async () => {
  serve();
  function NoQuote() {
    const trade = useFxTrading();
    return <FxOrderButtons trade={trade} quote={undefined} pair="USD_JPY" pip={0.01} />;
  }
  render(<NoQuote />);
  await waitFor(() => expect(screen.getByText(/市場が閉まっている間/)).toBeInTheDocument());
});

// 2026-12-30: a value typed is never moved to fit (a size to 100, pips to 0.1, a count to a whole number); it stays as typed, says why it is not
// accepted and what is, and nothing is sent or saved while it stands.
const openSettings = async () => { fireEvent.click(await screen.findByRole("button", { name: "売買設定" })); return await screen.findByRole("heading", { name: "売買設定" }).catch(() => undefined); };

it("keeps a size or pips typed as it was typed, says what is accepted, and does not keep the settings while it stands", async () => {
  serve({});
  render(<Desk />);
  await openSettings();
  const size = screen.getByLabelText(/^数量（通貨）/) as HTMLInputElement;
  fireEvent.change(size, { target: { value: "433" } });
  expect(size.value).toBe("433");
  await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("433 は受け付けられません。数量は100通貨の倍数です（接続先の単位）。"));
  expect(screen.getByRole("button", { name: "決める" })).toBeDisabled();
  fireEvent.change(size, { target: { value: "100" } });
  const bound = screen.getByLabelText("成行の範囲（pips）") as HTMLInputElement;
  fireEvent.change(bound, { target: { value: "2.35" } });
  expect(bound.value).toBe("2.35");
  expect(screen.getByRole("alert").textContent).toBe("2.35 は受け付けられません。pips は0.1ごとの数で、0より大きい値です。");
  expect(screen.getByRole("button", { name: "決める" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("新規の出し方"), { target: { value: "IFDOCO" } });
  // The market range is not in use now: its text is not looked at.
  expect(screen.getByRole("button", { name: "決める" })).toBeEnabled();
  fireEvent.change(screen.getByLabelText(/^指値の幅/), { target: { value: "0.05" } });
  expect(screen.getByRole("alert").textContent).toBe("0.05 は受け付けられません。pips は0.1ごとの数で、0以上の値です。");
  fireEvent.change(screen.getByLabelText(/^指値の幅/), { target: { value: "0.3" } });
  fireEvent.click(screen.getByRole("button", { name: "決める" }));
  expect(JSON.parse(localStorage.getItem("qrp.fx-order.settings")!)).toMatchObject({ size: 100, entry: "IFDOCO", limitPips: 0.3 });
});

it("takes a count of bars only as a whole number in its range, and an empty field that is in use is not accepted", async () => {
  serve({ noEntry: true });
  render(<Desk />);
  await openSettings();
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "low" } });
  const bars = screen.getByLabelText(/^直近の本数/) as HTMLInputElement;
  fireEvent.change(bars, { target: { value: "4.5" } });
  expect(bars.value).toBe("4.5");
  expect(screen.getByRole("alert").textContent).toBe("4.5 は受け付けられません。1〜500の整数です。");
  fireEvent.change(bars, { target: { value: "501" } });
  expect(screen.getByRole("alert").textContent).toContain("501 は受け付けられません");
  fireEvent.change(bars, { target: { value: "20" } });
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "pips" } });
  expect(screen.getByRole("alert").textContent).toBe("値を入れてください。");
  expect(screen.getByRole("button", { name: "決める" })).toBeDisabled();
});

it("shows a saved value that is not accepted as it was saved, and sends nothing until it is corrected", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 250, boundPips: 2.35, stopWay: "pips", stopPips: 20.07 }));
  const calls = serve({ positions: positionsAnswer({ positions: [] }) });
  render(<Desk />);
  await waitFor(() => expect(calls.some(c => c.url.startsWith("/api/fx/positions"))).toBe(true));
  fireEvent.click(await screen.findByRole("button", { name: "新規買い" }));
  const said = (await screen.findAllByRole("alert")).map(a => a.textContent).join("\n");
  expect(said).toContain("数量: 250 は受け付けられません");
  expect(said).toContain("成行の範囲: 2.35 は受け付けられません");
  expect(said).toContain("損切り（pips）: 20.07 は受け付けられません");
  expect(calls.some(c => c.body?.dry_run)).toBe(false);
  expect(screen.getByRole("button", { name: "買いを実行" })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  await openSettings();
  expect((screen.getByLabelText(/^数量（通貨）/) as HTMLInputElement).value).toBe("250");
  expect((screen.getByLabelText("成行の範囲（pips）") as HTMLInputElement).value).toBe("2.35");
  expect(screen.getByRole("button", { name: "決める" })).toBeDisabled();
});

it("does not shorten a close to the position: a size set larger than the position is not sent, and the press says why", async () => {
  const small = positionsAnswer().positions[1];
  const set = { ...DEFAULT_SETTINGS, size: 100 };
  const half = { ...small, position: "9001", side: "BUY" as const, size: "50" };
  expect(askOf("a3", "USD_JPY", "SELL", set, positionsAnswer({ positions: [half] }))).toBeUndefined();
  expect(askOf("a3", "USD_JPY", "SELL", set, positionsAnswer({ positions: [{ ...half, size: "100" }] }))).toMatchObject({ action: "close", size: "100" });
  const calls = serve({ positions: positionsAnswer({ positions: [half] }) });
  render(<Desk />);
  fireEvent.click(await screen.findByRole("button", { name: "決済(売り)" }));
  expect((await screen.findByRole("alert")).textContent).toBe("売買設定の数量（100通貨）が、決済する建玉（50通貨）より大きいので、送りません。建玉の行の「全部決済」で決済してください。");
  expect(calls.some(c => c.body?.dry_run)).toBe(false);
  expect(screen.getByRole("button", { name: "売りを実行" })).toBeDisabled();
});

it("names the part button by what it closes: 半分決済 only for an exact half, else the size (50, 100, 200, 300, 1000 units)", async () => {
  const base = positionsAnswer().positions[1];
  const rows = ["50", "100", "200", "300", "1000"].map((size, i) => ({ ...base, position: `95${i}`, size, protect: null }));
  serve({ positions: positionsAnswer({ positions: rows }) });
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  const named = within(table).getAllByRole("row").slice(1).map(r => within(r).queryAllByRole("button").map(b => b.textContent).filter(x => /決済/.test(x ?? "")));
  expect(named).toEqual([["全部決済"], ["全部決済"], ["半分決済", "全部決済"], ["100通貨を決済", "全部決済"], ["半分決済", "全部決済"]]);
});

it("in the window of one order, keeps what was typed, says what is accepted and does not send while it stands", async () => {
  const calls = serve({});
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(within(table).getAllByRole("row")[1]).getByRole("button", { name: "100通貨を決済" }));
  const size = await screen.findByLabelText(/^数量（通貨）/) as HTMLInputElement;
  await waitFor(() => expect(calls.some(c => c.body?.dry_run && c.body.action === "close")).toBe(true));
  const asked = calls.filter(c => c.body?.dry_run).length;
  fireEvent.change(size, { target: { value: "150" } });
  expect(size.value).toBe("150");
  expect(screen.getByRole("alert").textContent).toBe("150 は受け付けられません。数量は100通貨の倍数です（接続先の単位）。");
  fireEvent.change(size, { target: { value: "400" } });
  expect(screen.getByRole("alert").textContent).toBe("400 は受け付けられません。決済できる数量は、建玉の300通貨までです。");
  expect(screen.getByRole("button", { name: "送る" })).toBeDisabled();
  await new Promise(r => setTimeout(r, 600));
  expect(calls.filter(c => c.body?.dry_run).length).toBe(asked);
  fireEvent.change(size, { target: { value: "200" } });
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "close", size: "200" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "送る" })).toBeEnabled());
});

it("says what is not accepted in English too, in the same form, with no Japanese in the sentences", async () => {
  setLang("en");
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2.35 }));
  const calls = serve({ positions: positionsAnswer({ positions: [{ ...positionsAnswer().positions[1], size: "50" }] }) });
  render(<Desk />);
  await waitFor(() => expect(calls.some(c => c.url.startsWith("/api/fx/positions"))).toBe(true));
  fireEvent.click(await screen.findByRole("button", { name: /Close \(Sell\)|Sell/ }));
  expect((await screen.findByRole("alert")).textContent).toBe("The order settings hold values that are not accepted (Market range: 2.35 is not accepted. Pips go in steps of 0.1, and must be above 0.). Nothing is sent until they are corrected in the order settings.");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(screen.getByRole("button", { name: "売買設定" }));
  fireEvent.change(screen.getByLabelText(/^数量（通貨）/), { target: { value: "433" } });
  const texts = ["433 is not accepted. The size is a multiple of 100 units (the connection's unit)."];
  expect(screen.getAllByRole("alert").map(a => a.textContent)).toEqual(expect.arrayContaining(texts));
  for (const a of screen.getAllByRole("alert")) expect(a.textContent).not.toMatch(/[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/);
});

it("says beside the fields that a width worked out by a rule is rounded to 0.1 pips, in both languages, and not for a plain pips stop", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 100, boundPips: 2, stopWay: "low", stopBars: 3, stopBuffer: 1 }));
  serve({});
  render(<Desk />);
  fireEvent.click(await screen.findByRole("button", { name: "売買設定" }));
  expect(screen.getAllByRole("note").map(n => n.textContent).join("|")).toContain("損切りの幅（直近の安値・高値、ATR、IFDOCO の指値から測り直した損切り）は、損が規則より大きくならない側です");
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "pips" } });
  expect(screen.queryAllByRole("note").map(n => n.textContent).join("|")).not.toContain("切り下げ");
  fireEvent.change(screen.getByLabelText("損切りの決め方"), { target: { value: "low" } });
  cleanup();
  setLang("en");
  render(<Desk />);
  fireEvent.click(await screen.findByRole("button", { name: "売買設定" }));
  const en = screen.getAllByRole("note").map(n => n.textContent).join("|");
  expect(en).toContain("is rounded down so that the loss is never larger than the rule says");
});

// No size limit of its own: a size the connection's unit allows goes as typed, in the strip, the window and the order (not 100).
it("sends the size as typed with no limit of the screen's own (250 units from the buttons, 1,000 from the window), and the window shows the size that is sent", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 250, boundPips: 3 }));
  const calls = serve({ positions: positionsAnswer({ positions: [], limits: { size_unit: "10", new_orders_open: true } }), plan: () => [200, planAnswer({ steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "250", bound: "150.134", when: "NOW", text: "成行で 250 通貨を買う(150.134 まで)" }] })] });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "open", side: "BUY", size: "250" }));
  expect(await screen.findByText(/成行で 250 通貨を買う/)).toBeTruthy();
  await new Promise(r => setTimeout(r, 350));
  fireEvent.click(screen.getByRole("button", { name: "新規買いを実行" }));
  await waitFor(() => expect(calls.some(c => c.method === "POST" && !c.body?.dry_run)).toBe(true));
  // What is sent is the plan that was asked for and shown (plan_id of the dry run whose body held size 250): one plan, no other size.
  expect(calls.filter(c => c.method === "POST" && !c.body?.dry_run)[0].body).toMatchObject({ plan_id: "p1" });
  expect(new Set(calls.filter(c => c.body?.dry_run).map(c => c.body!.size))).toEqual(new Set(["250"]));
});

it("a connection that says a unit of 100 refuses 250 on the screen before anything is asked; a refusal of the connection is shown as it comes and not sent again", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 250, boundPips: 3 }));
  const calls = serve({ positions: positionsAnswer({ positions: [], limits: { size_unit: "100", new_orders_open: true } }) });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  expect((await screen.findByRole("alert")).textContent).toContain("250 は受け付けられません。数量は100通貨の倍数です（接続先の単位）。");
  expect(calls.some(c => c.body?.dry_run)).toBe(false);
  cleanup();
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 200, boundPips: 3 }));
  const refused = serve({ positions: positionsAnswer({ positions: [], limits: { size_unit: "10", new_orders_open: true } }), plan: () => [409, { error: { code: "FX_ORDER_REFUSED", message: "数量は100通貨の倍数です" }, checks: [{ name: "unit", ok: false, message: "数量は100通貨の倍数です" }] }] });
  render(<Desk />);
  await ready();
  fireEvent.click(screen.getByRole("button", { name: "新規買い" }));
  expect(await screen.findByText(/数量は100通貨の倍数です/)).toBeTruthy();
  await new Promise(r => setTimeout(r, 400));
  expect(refused.filter(c => c.body?.dry_run).length).toBe(1);
  expect(refused.some(c => c.method === "POST" && !c.body?.dry_run)).toBe(false);
});

it("in the window of an add, a size of 1,000 is kept as typed, asked as 1000, shown as 1000 and sent as 1000", async () => {
  const calls = serve({ plan: () => [200, planAnswer({ steps: [{ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "1000", bound: "150.134", when: "NOW", text: "成行で 1000 通貨を買う(150.134 まで)" }] })] });
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(within(table).getAllByRole("row")[1]).getByRole("button", { name: "買い増し" }));
  const size = await screen.findByLabelText(/^数量（通貨）/) as HTMLInputElement;
  fireEvent.change(size, { target: { value: "1000" } });
  expect(size.value).toBe("1000");
  expect(screen.queryByRole("alert")).toBeNull();
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "add", size: "1000" }));
  expect(await screen.findByText(/成行で 1000 通貨を買う/)).toBeTruthy();
  await waitFor(() => expect(screen.getByRole("button", { name: "送る" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "送る" }));
  await waitFor(() => expect(calls.some(c => c.method === "POST" && !c.body?.dry_run)).toBe(true));
  expect(calls.filter(c => c.method === "POST" && !c.body?.dry_run)[0].body).toMatchObject({ plan_id: "p1" });
  expect(calls.filter(c => c.body?.dry_run).at(-1)!.body!.size).toBe("1000");
});

// The connection gives no unit (the positions are read, `size_unit` is missing): nothing is guessed. A new order and a part are not sent, no part button is shown,
// and the whole position closes as before (its size is the position's own).
const noUnitLimits = { new_orders_open: true, hedging: false };

it("with no unit read, shows no part-close button, refuses a new order and a part with a reason and asks nothing, and still closes the whole position", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 150, boundPips: 3 }));
  const base = positionsAnswer().positions[1];
  const calls = serve({ positions: positionsAnswer({ positions: [{ ...base, position: "7001", side: "BUY", size: "300", protect: null }], limits: noUnitLimits }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  const table = await screen.findByRole("table", { name: "建玉" });
  const row = within(table).getAllByRole("row")[1];
  expect(within(row).queryAllByRole("button").map(b => b.textContent).filter(x => /決済/.test(x ?? ""))).toEqual(["全部決済"]);
  expect(calls.some(c => c.body?.dry_run)).toBe(false);
  // The window of the whole close keeps 300 with no alert; a smaller size typed is refused with the reason.
  fireEvent.click(within(row).getByRole("button", { name: "全部決済" }));
  const size = await screen.findByLabelText(/^数量（通貨）/) as HTMLInputElement;
  expect(size.value).toBe("300");
  expect(screen.queryByRole("alert")).toBeNull();
  fireEvent.change(size, { target: { value: "150" } });
  expect(screen.getByRole("alert").textContent).toBe("取引単位を読めないので、送れません。");
  expect(screen.getByRole("button", { name: "送る" })).toBeDisabled();
});

it("with no unit read, a new order from the add window is refused with the reason in both languages, and a press that closes the whole position is asked", async () => {
  const base = positionsAnswer().positions[1];
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 300, boundPips: 3 }));
  const calls = serve({ positions: positionsAnswer({ positions: [{ ...base, position: "7001", side: "BUY", size: "300", protect: null }], limits: noUnitLimits }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByRole("button", { name: "決済(売り)" }));
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "close", size: "300" }));
  cleanup();
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(within(table).getAllByRole("row")[1]).getByRole("button", { name: "買い増し" }));
  const size = await screen.findByLabelText(/^数量（通貨）/) as HTMLInputElement;
  fireEvent.change(size, { target: { value: "100" } });
  expect(screen.getByRole("alert").textContent).toBe("取引単位を読めないので、送れません。");
  setLang("en");
  expect(problemOf("size", "100", { rule: {}, needUnit: true })).toBe("The trading unit could not be read, so this cannot be sent.");
  expect(problemOf("size", "100", { rule: {}, needUnit: true, held: 100 })).toBeUndefined();
  expect(problemOf("size", "50", { rule: {}, needUnit: true, held: 100 })).toBe("The trading unit could not be read, so this cannot be sent.");
});

it("with no unit read, a press that would close a part (150 of 300) is refused with the reason and asks nothing", async () => {
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 150, boundPips: 3 }));
  const base = positionsAnswer().positions[1];
  const calls = serve({ positions: positionsAnswer({ positions: [{ ...base, position: "7001", side: "BUY", size: "300", protect: null }], limits: noUnitLimits }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByRole("button", { name: "決済(売り)" }));
  expect((await screen.findByRole("alert")).textContent).toBe("取引単位を読めないので、送れません。");
  await new Promise(r => setTimeout(r, 400));
  expect(calls.some(c => c.body?.dry_run)).toBe(false);
});

const unreadPlan = (over: object): FxOrders["plans"][number] => ({ plan_id: "pL", at: Date.now(), pair: "USD_JPY", action: "close", state: "STOPPED", stopped: { code: "FX_LEDGER_UNREADABLE", message: `決済を送りませんでした。${LEDGER_UNREAD_WORDS}` }, steps: [], ...over }) as never;

it("says the sentence marked LEDGER_UNREAD in the language of the screen, and leaves any words without the mark as they are", () => {
  const words = `決済を送りませんでした。${LEDGER_UNREAD_WORDS}`;
  // Japanese: as the Service said it.
  expect(wordsOf(words, "LEDGER_UNREAD")).toBe(words);
  setLang("en");
  // English: the marked sentence is replaced, the rest of the words stay.
  expect(wordsOf(words, "LEDGER_UNREAD")).toBe("決済を送りませんでした。The order ledger could not be read, so it is not known whether the other stop-loss and take-profit orders are still on the position. The stop-loss and take-profit orders that were taken off have not been put back.");
  expect(wordsOf(LEDGER_UNREAD_WORDS, "LEDGER_UNREAD")).toMatch(/^The order ledger could not be read/);
  // No mark, another mark, or the sentence not found: as said.
  expect(wordsOf(words, undefined)).toBe(words);
  expect(wordsOf(words, null)).toBe(words);
  expect(wordsOf(words, "OTHER")).toBe(words);
  expect(wordsOf("台帳を読めません。", "LEDGER_UNREAD")).toBe("台帳を読めません。");
});

it("shows the marked sentence in English in the red boxes of a stopped plan and of a plan with words, and in Japanese as said", async () => {
  serve({ orders: ordersAnswer({ plans: [unreadPlan({ words_code: "LEDGER_UNREAD" }), unreadPlan({ plan_id: "pN", state: "DONE", stopped: null, notice: LEDGER_UNREAD_WORDS, words_code: "LEDGER_UNREAD" }), unreadPlan({ plan_id: "pU" })] }) });
  const ja = render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(3));
  expect(screen.getAllByRole("alert").map(a => a.textContent).every(x => x!.includes(LEDGER_UNREAD_WORDS))).toBe(true);
  ja.unmount();
  setLang("en");
  serve({ orders: ordersAnswer({ plans: [unreadPlan({ words_code: "LEDGER_UNREAD" }), unreadPlan({ plan_id: "pN", state: "DONE", stopped: null, notice: LEDGER_UNREAD_WORDS, words_code: "LEDGER_UNREAD" }), unreadPlan({ plan_id: "pU" })] }) });
  render(<Desk />);
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(3));
  const [stopped, unmarked, notice] = screen.getAllByRole("alert").map(a => a.textContent!);
  expect(stopped).toContain("The order ledger could not be read");
  expect(stopped).not.toContain(LEDGER_UNREAD_WORDS);
  expect(notice).toContain("The order ledger could not be read");
  // A plan without the mark is shown as the Service said it.
  expect(unmarked).toContain(LEDGER_UNREAD_WORDS);
});

it("never reads a plan that stopped because the ledger's mark could not be written as sent: its steps that were not sent say 送らず, and the heading says it stopped", async () => {
  const stopped = { ...planOf("open", [
    { n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state: "SKIPPED", text: "成行で 100 通貨を買う" },
    { n: 2, kind: "STOP", position_effect: "CLOSE", state: "SKIPPED", when: "AFTER_FILL", text: "損切りを置く" },
  ], "STOPPED"), stopped: { code: "LEDGER_MARK_NOT_WRITTEN", message: "注文の記録の印を書けないので、送りませんでした。" } };
  serve({ orders: ordersAnswer({ plans: [stopped as never] }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(screen.getByText(/注文と建玉/));
  const line = await screen.findByText(/USD\/JPY 新規（/);
  expect(line.textContent).toContain("（止まった）");
  expect(line.textContent).not.toMatch(/送信済み|済み/);
  const box = line.closest("li, tr, div")!.parentElement!;
  expect(box.textContent).toContain("送らず");
  expect(box.textContent).not.toContain("送信中");
});

it("keeps which account the positions are of, and says the last read of them failed (the table stays, what is said of them by others does not rely on it)", async () => {
  let fail = false;
  const accounts = ["a3", "a4"].map(id => ({ account_id: id, version: 1, name: id, provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: "", saved_at: "" }));
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/accounts") return json(200, { accounts });
    if (url.startsWith("/api/fx/positions")) {
      if (fail) throw new TypeError("network down");
      if (url.includes("account=a4")) await new Promise(r => setTimeout(r, 80));
      return json(200, positionsAnswer());
    }
    return json(404, { error: { code: "NOT_FOUND", message: "x" } });
  }));
  function Probe() {
    const trade = useFxTrading();
    return <><output data-testid="of">{`${trade.account}|${trade.positionsOf}|${trade.stale}|${trade.positions?.positions.length ?? "-"}`}</output><button onClick={() => trade.setAccount("a4")}>switch</button></>;
  }
  render(<Probe />);
  await waitFor(() => expect(screen.getByTestId("of").textContent).toMatch(/^a3\|a3\|false\|\d+$/));
  // Switched: the positions are still the old account's, said so until the new account's answer comes.
  fireEvent.click(screen.getByRole("button", { name: "switch" }));
  expect(screen.getByTestId("of").textContent).toMatch(/^a4\|a3\|false\|\d+$/);
  await waitFor(() => expect(screen.getByTestId("of").textContent).toMatch(/^a4\|a4\|false\|\d+$/));
  // A read that did not reach the Service: the table stays as it was, and it is said so.
  fail = true;
  cleanup();
  render(<Probe />);
  await waitFor(() => expect(screen.getByTestId("of").textContent).toMatch(/^a3\|undefined\|true\|-$/));
});

it("does not ask for another size than the one typed: 200.00000000000001 is refused as typed, not asked as 200", async () => {
  const calls = serve({});
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  fireEvent.click(within(within(table).getAllByRole("row")[1]).getByRole("button", { name: "買い増し" }));
  const input = await screen.findByLabelText(/^数量（通貨）/) as HTMLInputElement;
  fireEvent.change(input, { target: { value: "200.00000000000001" } });
  expect(input.value).toBe("200.00000000000001");
  expect(await screen.findByText(/200\.00000000000001 は受け付けられません/)).toBeInTheDocument();
  // (A plan is asked 0.4 s after the last change.)
  await new Promise(r => setTimeout(r, 700));
  expect(calls.some(c => c.body?.dry_run && c.body?.size === "200")).toBe(false);
  fireEvent.change(input, { target: { value: "200" } });
  await waitFor(() => expect(calls.some(c => c.body?.dry_run && c.body?.size === "200")).toBe(true), { timeout: 2500 });
});
