import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import FxOrderButtons, { FxOrderDesk, OLD_REMAINS_WORDS, STOP_NOT_KNOWN_WORDS, pressedWords, refusedBeforeSending, useFxTrading } from "./FxOrderTicket";
import { setLang } from "./i18n";
import { ApiError } from "./api";
import type { FxOrderRun, FxOrderStep, FxQuote } from "./api";

// What the place of the buttons says of a press: "sent" only of a plan that is not stopped, whichever the code of the stop is.
afterEach(() => { cleanup(); vi.unstubAllGlobals(); localStorage.clear(); setLang("ja"); });
const JAPANESE = /[ぁ-んァ-ン一-龥]/;

const cancel = (state: string, more: object = {}) => ({ n: 1, kind: "CANCEL", state, ...more });
const close = (state: string, more: object = {}) => ({ n: 3, kind: "MARKET", position_effect: "CLOSE", side: "SELL", size: "100", state, ...more });
const open = (state: string, more: object = {}) => ({ n: 1, kind: "MARKET", position_effect: "OPEN", side: "BUY", size: "100", state, ...more });
const guard = (state: string, more: object = {}) => ({ n: 4, kind: "OCO", position_effect: "CLOSE", side: "SELL", state, ...more });
const run = (action: string, steps: object[], code?: string, state = code ? "STOPPED" : "DONE"): FxOrderRun =>
  ({ plan_id: "p1", at: Date.now(), pair: "USD_JPY", action, state, stopped: code ? { code, message: `止まりの文(${code})` } : null, steps: steps as FxOrderStep[] }) as FxOrderRun;
const said = (p: FxOrderRun) => { const x = pressedWords(p, "BUY"); return "note" in x ? x.note : x.head + x.words; };

const OFF = "損切り・利確の注文は取り消されていて、付け直していません。", SEE = "くわしくは下の赤い枠を見てください。", CHECK = "もう一度押す前に、取引先の画面で注文と建玉を確かめてください。";
const OFF_EN = "The stop-loss and take-profit orders have been cancelled and have not been put back. ", SEE_EN = "See the red box below.", CHECK_EN = "Before you press again, check the orders and positions on the broker's screen. ";
// The steps are as `advance` of fx_orders.rs leaves them at each stop; "at the press": the stop can be in the answer of the press itself, "later": it comes with a later look.
const CASES: [string, FxOrderRun, string, string][] = [
  // Nothing went out.
  ["a new order, no mark of the ledger (at the press)", run("open", [open("SKIPPED", { reason: "NOT_SENT_MARK_NOT_WRITTEN", sent_at: 1 }), guard("PLANNED")], "LEDGER_MARK_NOT_WRITTEN"), `送っていません。${SEE}`, `Not sent. ${SEE_EN}`],
  ["a close, no mark of the ledger (at the press)", run("close", [cancel("SKIPPED", { reason: "NOT_SENT_MARK_NOT_WRITTEN" }), close("PLANNED")], "LEDGER_MARK_NOT_WRITTEN"), `決済していません。何も送っていません。${SEE}`, `Not closed. Nothing was sent. ${SEE_EN}`],
  ["a code not known, nothing sent", run("open", [open("SKIPPED")], "A_CODE_NOT_KNOWN"), `送っていません。${SEE}`, `Not sent. ${SEE_EN}`],
  ["a close, a code not known, nothing sent", run("close", [close("PLANNED")], "A_CODE_NOT_KNOWN"), `決済していません。何も送っていません。${SEE}`, `Not closed. Nothing was sent. ${SEE_EN}`],
  // A close whose stop-loss was taken off and that did not go out.
  ["a part filled order taken off (at the press)", run("close", [cancel("CANCELLED", { sent_at: 1, filled: "40" }), close("PLANNED")], "CANCEL_PART_FILLED"), `決済していません。${OFF}${SEE}`, `Not closed. ${OFF_EN}${SEE_EN}`],
  ["an order taken off, its filled size not known (at the press)", run("close", [cancel("CANCELLED", { sent_at: 1, reason: "FILLED_QUANTITY_UNREADABLE" }), close("PLANNED")], "CANCEL_FILLED_UNKNOWN"), `決済していません。${OFF}${SEE}`, `Not closed. ${OFF_EN}${SEE_EN}`],
  ["one of two taken off, the other not (at the press)", run("close", [cancel("CANCELLED"), cancel("REJECTED", { n: 2 }), close("PLANNED")], "CANCEL_NOT_DONE"), `決済していません。損切り・利確の注文の一部は取り消されていて、付け直していません。${SEE}`, `Not closed. Some of the stop-loss and take-profit orders have been cancelled and have not been put back. ${SEE_EN}`],
  ["the order could not be taken off (at the press)", run("close", [cancel("REJECTED", { sent_at: 1 }), close("PLANNED")], "CANCEL_NOT_DONE"), `決済していません。損切り・利確の注文が残っているかは分かりません。${SEE}`, `Not closed. It is not known whether the stop-loss and take-profit orders are still on. ${SEE_EN}`],
  ["not known whether it was taken off (later)", run("close", [cancel("REJECTED", { sent_at: 1 }), close("PLANNED")], "CANCEL_UNCONFIRMED"), `決済していません。損切り・利確の注文が残っているかは分かりません。${SEE}`, `Not closed. It is not known whether the stop-loss and take-profit orders are still on. ${SEE_EN}`],
  ["two minutes passed before the close went out (later)", run("close", [cancel("CANCELLED"), close("PLANNED")], "PLAN_TIMED_OUT"), `決済していません。${OFF}${SEE}`, `Not closed. ${OFF_EN}${SEE_EN}`],
  // Not known what became of the order: neither sent nor not sent.
  ["an order with no known result (later)", run("open", [open("UNKNOWN"), guard("PLANNED")], "ORDER_UNKNOWN"), `注文の結果が分かりません。${CHECK}`, `The result of the order is not known. ${CHECK_EN}`.trim()],
  ["an order written sent, never found (later)", run("open", [open("SENT")], "ORDER_UNKNOWN"), `注文の結果が分かりません。${CHECK}`, `The result of the order is not known. ${CHECK_EN}`.trim()],
  ["a close with no known result (later)", run("close", [cancel("CANCELLED"), close("UNKNOWN")], "ORDER_UNKNOWN"), `決済の結果が分かりません。${CHECK}${OFF}`, `The result of the close is not known. ${CHECK_EN}${OFF_EN}`.trim()],
  ["an order with no answer, still looked for (at the press)", run("open", [open("UNKNOWN", { reason: "TIMEOUT" })], undefined, "RUNNING"), `注文の結果が分かりません。${CHECK}`, `The result of the order is not known. ${CHECK_EN}`.trim()],
  // QuantsDig was started again after the press: nothing sent in its record, and not known whether anything was given before.
  ["a new order found after a restart (later)", run("open", [open("SKIPPED", { reason: "NOT_SENT_RESTARTED" }), guard("SKIPPED", { reason: "NOT_SENT_RESTARTED" })], "PLAN_RESTARTED"), `注文の結果が分かりません。${CHECK}`, `The result of the order is not known. ${CHECK_EN}`.trim()],
  ["a close found after a restart (later)", run("close", [cancel("SKIPPED", { reason: "NOT_SENT_RESTARTED" }), close("SKIPPED", { reason: "NOT_SENT_RESTARTED" })], "PLAN_RESTARTED"), `決済の結果が分かりません。${CHECK}損切り・利確の注文が残っているかは分かりません。`, `The result of the close is not known. ${CHECK_EN}It is not known whether the stop-loss and take-profit orders are still on.`],
  // A close answered as refused, and the broker shows it (or a part of it) as done.
  ...["CLOSE_REFUSED_POSITION_GONE", "CLOSE_REFUSED_CLOSED_SEEN", "CLOSE_REFUSED_PART_CLOSED"].map((code): [string, FxOrderRun, string, string] =>
    [code, run("close", [cancel("CANCELLED"), close("REJECTED")], code), `決済の結果が分かりません。${CHECK}${OFF}`, `The result of the close is not known. ${CHECK_EN}${OFF_EN}`.trim()]),
  ...["CLOSE_REFUSED_SIZE_UNKNOWN", "CLOSE_REFUSED_POSITION_UNREAD", "CLOSE_REFUSED_POSITION_DIFFERS", "CLOSE_REFUSED_ORDERS_UNREAD", "CLOSE_REFUSED_GUARD_AT_BROKER"].map((code): [string, FxOrderRun, string, string] =>
    [code, run("close", [cancel("CANCELLED"), close("REJECTED")], code), `決済は通りませんでした。${OFF}${SEE}`, `The close did not go through. ${OFF_EN}${SEE_EN}`]),
  ["refused and a part closed, the stop-loss taken off seems to be still at the broker", { ...run("close", [cancel("CANCELLED"), close("REJECTED")], "CLOSE_REFUSED_PART_CLOSED"), stopped: { code: "CLOSE_REFUSED_PART_CLOSED", message: `付け直していません。取引先に、${OLD_REMAINS_WORDS}です。` } } as FxOrderRun, `決済の結果が分かりません。${CHECK}前の損切り・利確が取引先に残っている見込みです。`, `The result of the close is not known. ${CHECK_EN}The earlier stop-loss or take-profit seems to be still at the broker.`],
  // The order went out, and the stop-loss after it did not.
  ["a stop-loss not taken after the fill (at the press)", run("open", [open("FILLED"), guard("REJECTED")], "PROTECT_NOT_ATTACHED"), `注文は送りましたが、途中で止まりました。損切り・利確は付いていません。${SEE}`, `The order was sent, but it stopped partway. The stop-loss and take-profit are not on. ${SEE_EN}`],
  ["a stop-loss for what is left not taken after a close of a part (at the press)", run("close", [cancel("CANCELLED"), close("FILLED"), guard("REJECTED")], "PROTECT_NOT_ATTACHED"), `決済は送りましたが、途中で止まりました。損切り・利確は付いていません。${SEE}`, `The close was sent, but it stopped partway. The stop-loss and take-profit are not on. ${SEE_EN}`],
  ["two minutes passed with no answer for the stop-loss (later)", run("open", [open("FILLED"), guard("SENT")], "PLAN_TIMED_OUT"), `注文は送りましたが、途中で止まりました。損切り・利確が付いたかは分かりません。${SEE}`, `The order was sent, but it stopped partway. It is not known whether the stop-loss and take-profit are on. ${SEE_EN}`],
  ["a code not known after the order went out", run("open", [open("FILLED")], "A_CODE_NOT_KNOWN"), `注文は送りましたが、途中で止まりました。${SEE}`, `The order was sent, but it stopped partway. ${SEE_EN}`],
  ["a stop with no steps in the answer", run("open", [], "A_CODE_NOT_KNOWN"), `途中で止まりました。${SEE}`, `Stopped partway. ${SEE_EN}`],
  // The order filled over more than one position, in a quantity that could not be confirmed, or only in part: no stop-loss, and not to be pressed again.
  ["filled over two positions (at the press)", run("open", [open("FILLED"), guard("SKIPPED", { reason: "SPLIT_FILLS_NO_STOP" })], "PROTECT_PARTIAL"), `注文は送りましたが、途中で止まりました。損切り・利確は付いていません。${CHECK}${SEE}`, `The order was sent, but it stopped partway. The stop-loss and take-profit are not on. ${CHECK_EN}${SEE_EN}`],
  ["two minutes passed and the fills were not confirmed (later)", run("open", [open("FILLED"), guard("SKIPPED", { reason: "FILLS_UNCONFIRMED" })], "PROTECT_PARTIAL"), `注文は送りましたが、途中で止まりました。損切り・利確は付いていません。${CHECK}${SEE}`, `The order was sent, but it stopped partway. The stop-loss and take-profit are not on. ${CHECK_EN}${SEE_EN}`],
  ...["CANCELLED", "EXPIRED"].map((state): [string, FxOrderRun, string, string] =>
    [`a part filled and the rest ${state}`, run("open", [open(state, { filled: "40" }), guard("SKIPPED", { reason: "NEW_ORDER_PART_FILLED" })], "PROTECT_PART_FILLED"), `注文は送りましたが、途中で止まりました。損切り・利確は付いていません。${CHECK}${SEE}`, `The order was sent, but it stopped partway. The stop-loss and take-profit are not on. ${CHECK_EN}${SEE_EN}`]),
  ...["CANCELLED", "EXPIRED"].map((state): [string, FxOrderRun, string, string] =>
    [`the stop-loss recorded as ${state} as it was placed`, run("open", [open("FILLED"), guard(state)], "PROTECT_NOT_ATTACHED"), `注文は送りましたが、途中で止まりました。損切り・利確は付いていません。${SEE}`, `The order was sent, but it stopped partway. The stop-loss and take-profit are not on. ${SEE_EN}`]),
  ["a part closed, another quantity left than planned", run("close", [cancel("CANCELLED"), close("FILLED"), guard("SKIPPED", { reason: "SIZE_CHANGED" })], "PROTECT_SIZE_CHANGED"), `決済は送りましたが、途中で止まりました。損切り・利確は付いていません。${CHECK}${SEE}`, `The close was sent, but it stopped partway. The stop-loss and take-profit are not on. ${CHECK_EN}${SEE_EN}`],
  ["a part of a part closed, another quantity left than planned, and the stop-loss taken off seems to be still at the broker", { ...run("close", [cancel("CANCELLED"), close("CANCELLED", { filled: "10" }), guard("SKIPPED", { reason: "SIZE_CHANGED" })], "PROTECT_SIZE_CHANGED"), stopped: { code: "PROTECT_SIZE_CHANGED", message: `損切り・利確は付けていません。取引先に、${OLD_REMAINS_WORDS}です。` } } as FxOrderRun, `決済は送りましたが、途中で止まりました。前の損切り・利確が取引先に残っている見込みです。${CHECK}${SEE}`, `The close was sent, but it stopped partway. The earlier stop-loss or take-profit seems to be still at the broker. ${CHECK_EN}${SEE_EN}`],
  ["a part closed, and the position could not be read", { ...run("close", [cancel("CANCELLED"), close("FILLED"), guard("SKIPPED", { reason: "SIZE_CHANGED" })], "PROTECT_SIZE_CHANGED"), stopped: { code: "PROTECT_SIZE_CHANGED", message: `損切り・利確は付けていません。${STOP_NOT_KNOWN_WORDS}。` } } as FxOrderRun, `決済は送りましたが、途中で止まりました。損切り・利確は送っていません。建玉に損切りが付いているかは分かりません。${CHECK}${SEE}`, `The close was sent, but it stopped partway. No stop-loss or take-profit was sent, and whether the position has a stop-loss is not known. ${CHECK_EN}${SEE_EN}`],
  ["a part closed, and the stop-loss taken off seems to be still at the broker", run("close", [cancel("CANCELLED"), close("FILLED"), guard("SKIPPED", { reason: "GUARD_REMAINS" })], "CLOSE_DONE_GUARD_REMAINS"), `決済は送りましたが、途中で止まりました。前の損切り・利確が取引先に残っている見込みなので、残りの建玉の損切り・利確は送っていません。${CHECK}${SEE}`, `The close was sent, but it stopped partway. The earlier stop-loss or take-profit seems to be still at the broker, so none was sent for what is left. ${CHECK_EN}${SEE_EN}`],
  ["a part closed, what is left being confirmed (at the press)", run("close", [cancel("CANCELLED"), close("FILLED"), guard("PLANNED", { reason: "FILLS_UNCONFIRMED" })], undefined, "RUNNING"), "残りの建玉の損切り・利確は、まだ送っていません。決済は約定していて、残りの建玉の数量を確かめています。押してから2分までに確かめられなければ、損切り・利確を送らずに止めて知らせます。もう一度押さないでください。", "The stop-loss and take-profit for what is left have not been sent yet. The close was filled, and the quantity that is left is being checked. If it cannot be confirmed within 2 minutes of the press, this stops without sending them and says so. Do not press again."],
  ["a part closed, the one for what is left not sent yet (at the press)", run("close", [cancel("CANCELLED"), close("FILLED"), guard("PLANNED")], undefined, "RUNNING"), "送りました（買い）。残りの建玉の損切り・利確は、まだ送っていません。", "Sent (Buy). The stop-loss and take-profit for what is left have not been sent yet."],
  // Filled, and the stop-loss is not on yet.
  ["the fills are being confirmed (at the press)", run("open", [open("FILLED"), guard("PLANNED", { reason: "FILLS_UNCONFIRMED" })], undefined, "RUNNING"), "損切り・利確はまだ付いていません。注文は約定していて、約定した数量を確かめています。押してから2分までに確かめられなければ、損切り・利確を付けずに止めて知らせます。もう一度押さないでください。", "The stop-loss and take-profit are not on yet. The order was filled, and the filled quantity is being checked. If it cannot be confirmed within 2 minutes of the press, this stops without putting them on and says so. Do not press again."],
  ["filled, its fills not read yet (at the press)", run("open", [open("FILLED"), guard("PLANNED")], undefined, "RUNNING"), "送りました（買い）。損切り・利確はまだ付いていません。", "Sent (Buy). The stop-loss and take-profit are not on yet."],
  ["confirmed, the stop-loss on (the reason stays on its step)", run("open", [open("FILLED"), guard("PENDING", { reason: "FILLS_UNCONFIRMED" })]), "送りました（買い）。", "Sent (Buy)."],
  // Refused: no stop, and not said as sent.
  ["a new order refused", run("open", [open("REJECTED"), guard("SKIPPED")]), "注文は通りませんでした。", "The order did not go through."],
  ["a close not filled within its bound, its stop-loss taken off", run("close", [cancel("CANCELLED"), close("EXPIRED")]), `決済は通りませんでした。${OFF}`, `The close did not go through. ${OFF_EN}`.trim()],
  ["a close of a part refused, its stop-loss put on again", run("close", [cancel("CANCELLED"), close("REJECTED"), guard("PENDING")]), "決済は通りませんでした。", "The close did not go through."],
  // Sent.
  ["an order filled", run("open", [open("FILLED"), guard("PENDING")]), "送りました（買い）。", "Sent (Buy)."],
  ["an order on its way", run("open", [open("PENDING"), guard("PLANNED")], undefined, "RUNNING"), "送りました（買い）。", "Sent (Buy)."],
  ["a close filled", run("close", [cancel("CANCELLED"), close("FILLED")]), "送りました（買い）。", "Sent (Buy)."],
];
it.each(CASES)("says of a press: %s", (_name, p, inJapanese, inEnglish) => {
  expect(said(p)).toBe(inJapanese);
  setLang("en");
  expect(said(p).trim()).toBe(inEnglish);
  expect(said(p)).not.toMatch(JAPANESE);
});

it("never says a stopped plan as sent, whatever its code and its steps are", () => {
  const states = ["PLANNED", "SENT", "PENDING", "PARTIALLY_FILLED", "FILLED", "CANCELLED", "REJECTED", "EXPIRED", "UNKNOWN", "SKIPPED"];
  for (const lang of ["ja", "en"] as const) {
    setLang(lang);
    for (const a of states) for (const b of states) for (const p of [run("open", [open(a), guard(b)], "ANY"), run("close", [cancel(a), close(b)], "ANY"), run("close", [close(a), guard(b)], "ANY")])
      expect(said(p), `${lang} ${p.action} ${a} ${b}`).not.toMatch(/^送りました|^Sent \(/);
    // An order of no known result is said neither as sent nor as not sent.
    for (const p of [run("open", [open("UNKNOWN")], "ANY"), run("close", [cancel("CANCELLED"), close("SENT")], "ANY"), run("open", [open("UNKNOWN")], undefined, "RUNNING")])
      expect(said(p)).not.toMatch(/送りました|送っていません|していません。何も|[Ss]ent\b|Not closed/);
  }
});

const q: FxQuote = { pair: "USD_JPY", bid: 150.1, ask: 150.104, t: 0 };
function Desk() {
  const trade = useFxTrading();
  return <><FxOrderButtons trade={trade} quote={q} pair="USD_JPY" pip={0.01} /><button onClick={trade.refresh}>again</button><FxOrderDesk trade={trade} pair="USD_JPY" pip={0.01} quote={q} /></>;
}
function serve(at: { sent: object; status?: number; plans: object[] }) {
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(init.body as string) : undefined, json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/accounts") return json({ accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: 0 }] });
    if (url.startsWith("/api/fx/positions")) return json({ positions: [{ position: "9", pair: "USD_JPY", side: "SELL", size: "100", avg_price: "150.0", unrealized_pnl: "0", unrealized_pips: "0", protect: null, origin: "manual" }], balance: { cash: "10000", available: "9382", margin: "618", margin_ratio: "16.1" }, limits: { size_unit: "100", daily_count: { used: 3, limit: 20 }, daily_loss_jpy: { used: "0", limit: "1000" }, new_orders_open: true }, as_of: Date.now() });
    if (url.startsWith("/api/fx/orders") && (init?.method ?? "GET") === "GET") return json({ plans: at.plans, outside: [], fills: [], as_of: Date.now() });
    if (url === "/api/fx/orders" && body?.dry_run) return json({ plan_id: "p1", expires_at: Date.now() + 30_000, quote: { bid: "150.100", ask: "150.104", t: 0 }, steps: [{ n: 1, kind: "MARKET", position_effect: "CLOSE", side: "BUY", size: "100", when: "NOW", text: "x" }], checks: [], estimates: {}, dry_run_only: false });
    if (url === "/api/fx/orders") return json(at.sent, at.status);
    return json({ error: { code: "NOT_FOUND", message: "x" } }, 404);
  }));
}
async function pressTwice(name: RegExp, go: RegExp) {
  await waitFor(() => expect(screen.getAllByRole("button", { name })[0]).toBeEnabled());
  fireEvent.click(screen.getAllByRole("button", { name })[0]);
  const run = await screen.findByRole("button", { name: go });
  await waitFor(() => expect(run).toBeEnabled());
  fireEvent.click(run);
}

for (const [lang, first, go, words, sent] of [
  ["ja", /^決済/, /を実行$/, `決済していません。${OFF}${SEE}`, /^送りました/],
  ["en", /^Close/, /^Confirm: /, `Not closed. ${OFF_EN}${SEE_EN}`, /^Sent \(/],
] as const) {
  it(`says beside the buttons that the position is not closed and its stop-loss is off when a press to close is stopped after the cancel (${lang})`, async () => {
    setLang(lang);
    const stopped = run("close", [cancel("CANCELLED", { sent_at: 1, filled: "40" }), close("PLANNED")], "CANCEL_PART_FILLED");
    serve({ sent: stopped, plans: [stopped] });
    render(<Desk />);
    await pressTwice(first, go);
    await waitFor(() => expect(screen.getAllByRole("alert").some(x => x.textContent === words)).toBe(true));
    expect(screen.queryByText(sent)).toBeNull();
  });
}

it("takes back 'sent' when the plan stops after the answer of the press came", async () => {
  const at = { sent: run("close", [cancel("SENT", { sent_at: 1 }), close("PLANNED")], undefined, "RUNNING") as object, plans: [] as object[] };
  serve(at);
  render(<Desk />);
  await pressTwice(/^決済/, /を実行$/);
  expect(await screen.findByText("送りました（買い）。")).toBeTruthy();
  at.plans = [run("close", [cancel("REJECTED", { sent_at: 1 }), close("PLANNED")], "CANCEL_UNCONFIRMED")];
  fireEvent.click(screen.getByRole("button", { name: "again" }));
  await waitFor(() => expect(screen.getAllByRole("alert")[0]).toHaveTextContent(/^決済していません。損切り・利確の注文が残っているかは分かりません。/));
  expect(screen.queryByText(/^送りました/)).toBeNull();
});

it("does not say an order that was cancelled as not cancelled when the cancel is stopped after it", async () => {
  // A cancel of one order: cancelled, and how much of it was filled is not known (`CANCEL_FILLED_UNKNOWN`); or not cancelled, already filled (`ENTRY_FILLED`).
  const resting = { plan_id: "p0", at: Date.now(), pair: "USD_JPY", action: "open", state: "DONE", stopped: null, steps: [{ n: 1, kind: "LIMIT", side: "BUY", size: "100", state: "PENDING", client_id: "c-1", left_resting: true, text: "x" }] };
  for (const [stopped, words] of [
    [run("cancel", [cancel("CANCELLED", { sent_at: 1, reason: "FILLED_QUANTITY_UNREADABLE" })], "CANCEL_FILLED_UNKNOWN"), "途中で止まりました: 止まりの文(CANCEL_FILLED_UNKNOWN)"],
    [run("cancel", [cancel("SKIPPED")], "ENTRY_FILLED"), "取り消していません: 止まりの文(ENTRY_FILLED)"],
  ] as const) {
    serve({ sent: stopped, plans: [resting] });
    const shown = render(<Desk />);
    fireEvent.click(await screen.findByRole("button", { name: "取り消す" }));
    const go = await screen.findByRole("button", { name: "取消を実行" });
    await new Promise(r => setTimeout(r, 320));
    fireEvent.click(go);
    expect(await screen.findByText(words)).toBeTruthy();
    shown.unmount();
  }
});

it("says an error of a press as not sent only when the Service refused it before the order", () => {
  for (const [status, code, before] of [
    [409, "FX_PLAN_BUSY", true], [400, "INVALID_FX_ORDER", true], [503, "FX_LEDGER_MISSING", true], [503, "FX_LEDGER_UNREADABLE", true],
    // The order may have gone: its step was not written, the positions were not read for the step after it, an error with no code, no answer.
    [500, "FX_LEDGER_NOT_WRITTEN", false], [409, "FX_ACCOUNT_UNAVAILABLE", false], [500, undefined, false], [502, undefined, false], [0, "SERVICE_UNREACHABLE", false],
  ] as const) expect(refusedBeforeSending(new ApiError(status, "x", code)), `${status} ${code}`).toBe(before);
  // A code not known is not taken as not sent, whatever its status is; what the Service marks as not sent is.
  for (const status of [400, 403, 409, 500, 503]) expect(refusedBeforeSending(new ApiError(status, "x", "A_CODE_NOT_KNOWN"))).toBe(false);
  expect(refusedBeforeSending(new ApiError(500, "x", "FX_LEDGER_NOT_WRITTEN", { error: { code: "FX_LEDGER_NOT_WRITTEN", words_code: "ORDER_NOT_SENT" } }))).toBe(true);
  expect(refusedBeforeSending(new Error("x"))).toBe(false);
});

for (const [lang, first, go, unknown, not] of [
  ["ja", /^決済/, /を実行$/, /^送れたか分かりません。押し直さずに、取引先の画面で注文と建玉を確かめてください: /, /送れませんでした|送っていません/],
  ["en", /^Close/, /^Confirm: /, /^It is not known whether it was sent\. Do not press again: check the orders and positions on the broker's screen: /, /Could not be sent|Not sent/],
] as const) {
  it(`says that it is not known whether the order went when the Service fails after it (${lang})`, async () => {
    setLang(lang);
    serve({ sent: { error: { code: "FX_LEDGER_NOT_WRITTEN", message: "為替の注文の記録に書けません: x" } }, status: 500, plans: [] });
    render(<Desk />);
    await pressTwice(first, go);
    expect(await screen.findByText(unknown)).toBeTruthy();
    expect(screen.queryByText(not)).toBeNull();
    cleanup();
    // No answer the Service gave: the general words (do it once more) are not said.
    serve({ sent: {}, status: 502, plans: [] });
    render(<Desk />);
    await pressTwice(first, go);
    expect((await screen.findByText(unknown)).textContent).not.toMatch(/もう一度|again\)|Try again|try again/);
  });
}

it.each([
  ["SENT_NOT_WRITTEN", "place", /^注文を取引先へ渡しましたが、届いたか分かりません/, /^The order was given to the broker, but it is not known whether it arrived/],
  ["SENT_NOT_WRITTEN", "cancel", /^取り消しを取引先へ渡しましたが、取り消されたか分かりません/, /^The cancel was given to the broker, but it is not known whether the order was cancelled/],
  ["SENT_THEN_STOPPED", "place", /^注文は取引先へ渡しましたが、その後の損切り・利確などを進められませんでした/, /^The order was given to the broker, but what comes after it/],
  ["SENT_THEN_STOPPED", "cancel", /^取り消しは取引先へ渡しましたが、その後の注文を進められませんでした/, /^The cancel was given to the broker, but the order after it could not go on/],
  ["A_CODE_NOT_KNOWN", "place", /^送れたか分かりません。押し直さずに/, /^It is not known whether it was sent\. Do not press again/],
] as const)("says an error after something was given to the broker by what is known of it: %s %s", async (words_code, what, inJapanese, inEnglish) => {
  for (const [lang, first, go, words] of [["ja", /^決済/, /を実行$/, inJapanese], ["en", /^Close/, /^Confirm: /, inEnglish]] as const) {
    setLang(lang);
    serve({ sent: { error: { code: "FX_ORDER_SENT_UNRECORDED", words_code, words_values: { what, cause: "FX_LEDGER_NOT_WRITTEN" }, message: "x" } }, status: 500, plans: [] });
    render(<Desk />);
    await pressTwice(first, go);
    const said = (await screen.findByText(words)).textContent!;
    expect(said).not.toMatch(/送れませんでした|送っていません|送りました|もう一度|Could not be sent|Not sent/);
    if (lang === "en") expect(said).not.toMatch(JAPANESE);
    cleanup();
  }
});

it("reads the latest orders with no day, whatever the hour is, and shows one that is stopped", async () => {
  // 3:00 in Japan: the day before in UTC.
  vi.useFakeTimers({ toFake: ["Date"], now: Date.parse("2026-11-26T18:00:00Z") });
  try {
    serve({ sent: {}, plans: [run("open", [open("FILLED"), guard("REJECTED")], "PROTECT_NOT_ATTACHED")] });
    render(<Desk />);
    expect(await screen.findByRole("alert")).toHaveTextContent("止まりの文(PROTECT_NOT_ATTACHED)");
    const asked = (fetch as unknown as { mock: { calls: [string][] } }).mock.calls.map(c => c[0]).filter(u => u.startsWith("/api/fx/orders"));
    expect(asked.length).toBeGreaterThan(0);
    for (const u of asked) expect(u).not.toContain("day=");
    expect(screen.getByText("最近の注文（24時間）と、片付いていない注文")).toBeTruthy();
  } finally { vi.useRealTimers(); }
});
