import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import FxOrderButtons, { CLOSED_FOR, DEFAULT_SETTINGS, FxOrderDesk, askOf, closedLately, forLimit, pressText, pressOf, originText, halfOf, ticketOf, useFxTrading } from "./FxOrderTicket";
import type { FxOrderPlan, FxOrders, FxPositions, FxQuote } from "./api";
import type { StopBars } from "./fxStopWays";

beforeAll(() => {
  HTMLDialogElement.prototype.showModal ??= function (this: HTMLDialogElement) { this.open = true; };
  HTMLDialogElement.prototype.close ??= function (this: HTMLDialogElement) { this.open = false; };
});
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); });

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
  limits: { size_max: "100", daily_count: { used: 3, limit: 20 }, daily_loss_jpy: { used: "0", limit: "1000" }, new_orders_open: true },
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
  expect([halfOf(300), halfOf(100), halfOf(1000)]).toEqual([100, 0, 500]);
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
  localStorage.setItem("qrp.fx-order.settings", JSON.stringify({ size: 500, boundPips: 2, stopPips: 20 }));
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
  expect(askOf("a3", "USD_JPY", "SELL", set, positionsAnswer({ limits: { size_max: "100", hedging: true, new_orders_open: true } }))).toMatchObject({ action: "open", side: "SELL" });
  expect(askOf("a3", "EUR_USD", "SELL", set, held)).toMatchObject({ action: "open", side: "SELL", stop_pips: null });
});

it("keeps the terms set beforehand in this browser, up to 100 units", async () => {
  serve({ noEntry: true });
  render(<Desk />);
  fireEvent.click(screen.getByRole("button", { name: "売買設定" }));
  fireEvent.change(await screen.findByLabelText("数量（通貨）"), { target: { value: "300" } });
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

it("lists the positions with add, half and all, marks one without a stop, and shows a stopped sequence in large type", async () => {
  const calls = serve({ orders: ordersAnswer({ plans: [{ plan_id: "p0", at: Date.now(), pair: "USD_JPY", action: "open", state: "STOPPED",
    stopped: { code: "PROTECT_NOT_ATTACHED", message: "損切りを付けられませんでした" },
    steps: [{ n: 1, kind: "MARKET", side: "BUY", size: "100", state: "FILLED", text: "成行で 100 通貨を買う(150.134 まで)" }] }] }) });
  render(<Desk />);
  expect((await screen.findByRole("alert")).textContent).toContain("損切りを付けられませんでした");
  expect(screen.getByText(/成行で 100 通貨を買う\(150\.134 まで\) — 約定/)).toBeTruthy();
  const table = await screen.findByRole("table", { name: "建玉" });
  const rows = within(table).getAllByRole("row");
  expect(rows[2].textContent).toContain("損切りが掛かっていません");
  expect(rows[1].textContent).toContain("損切りまで 3.0 pips");
  expect(rows[1].textContent).toContain("スプレッドが最大12pipsまで広がりました");
  fireEvent.click(within(rows[1]).getByRole("button", { name: "半分決済" }));
  expect((await screen.findByLabelText("数量（通貨）") as HTMLInputElement).value).toBe("100");
  await waitFor(() => expect(calls.filter(c => c.body?.dry_run).at(-1)?.body).toMatchObject({ action: "close", position: "8812", size: "100", order_type: "MARKET" }));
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
  serve({ positions: positionsAnswer({ limits: { size_max: "100", daily_count: { used: 20, limit: 20 }, daily_loss_jpy: { used: "1000", limit: "1000" }, new_orders_open: false } }) });
  render(<Desk />);
  await screen.findByRole("table", { name: "建玉" });
  // The buy button says what it does with the buy held (an add), the sell button that it closes it.
  for (const b of screen.getAllByRole("button", { name: "買い増し" })) expect(b).toBeDisabled();
  expect(screen.getByRole("button", { name: "決済(売り)" })).toBeEnabled();
  expect(screen.getAllByRole("button", { name: "全部決済" })[0]).toBeEnabled();
});

it("says under the buttons why neither can be pressed, not in a title a phone does not show", async () => {
  serve({ positions: positionsAnswer({ positions: [], limits: { size_max: "100", new_orders_open: false } }) });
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
  expect(pressText("USD_JPY", "SELL", positionsAnswer({ limits: { size_max: "100", hedging: true, new_orders_open: true } }))).toBe("新規売り");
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
  const positions = positionsAnswer({ positions: [auto], limits: { size_max: "100", new_orders_open: true, hedging: false } });
  serve({ positions, orders: ordersAnswer({ fills: [{ fill_id: "f1", at: Date.now(), pair: "USD_JPY", side: "SELL", position_effect: "OPEN", size: "1000", price: "150.200", fee: "0", realized_pnl: null, origin: "auto", strategy: { id: "s47", version: 4 } }] }) });
  render(<Desk />);
  const table = await screen.findByRole("table", { name: "建玉" });
  const row = within(table).getAllByRole("row")[1];
  expect(row.textContent).toContain("USD/JPY（自動 s47 版4）");
  expect(within(row).getByRole("button", { name: "全部決済" })).toBeInTheDocument();
  expect(within(row).queryByRole("button", { name: "半分決済" })).toBeNull();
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
