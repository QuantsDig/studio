import { SHORT_NAME } from "./brand";
import { getLang, keyOf, t } from "./i18n";
import { DEFAULT_SIZE, SPECS, fieldProblem, problemOf, settingsProblems, sizeRuleOf, textOf, type NumKey, type SizeRule } from "./fxOrderInput";
import { Term } from "./Term";
import { HeldChecked, LedgerChecked, guardWords, refusalText, warningText } from "./FxLedger";
import { Link } from "./nav";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import Modal from "./Modal";
import {
  ApiError, accountApi, fxOrdersApi, fxViewApi, isBound, madeUpAccount,
  type FxOrderAsk, type FxOrderCheck, type FxOrderPlan, type FxOrderRun, type FxOrderStep, type FxOrders, type FxPosition, type FxPositions, type FxQuote,
} from "./api";
import { FRAMES, FX_FRAMES, MADE_UP_PAIR, frameOf, jstText, type FrameId } from "./fxViewLogic";
import { STOP_DEFAULTS, STOP_WAYS, TAKE_WAYS, TRAIL_WAYS, resolveStop, floor1, type Resolved, type StopBars, type StopTerms, type StopWay, type TakeWay, type Trail, type TrailWay } from "./fxStopWays";

/**
 * 為替の手動の注文（core-design.md §9）: 「買い」「売り」と建玉の行のボタンから確認の窓を開き、
 * Service が作る注文の並び（予行）を見てから、本人が「送る」を押したときだけその並びを送る。画面は並びを作り直さない（plan_id だけ送る）。
 * Until the Service's entry exists (or while the real account's entry is closed), the window is a dry run: it shows what it can
 * and sends nothing.
 */
export type OrderSide = "BUY" | "SELL";
export type OrderDraft = { side: OrderSide; size: number; boundPips: number; stopPips?: number; takePips?: number };

/** GMO's margin for a retail FX position in Japan: 4% of the notional (leverage 25). */
const MARGIN_RATE = 0.04;
/** The provider whose accounts take these orders (the only one there is now). */
const PROVIDER = "gmo-fx";
/** How often the positions and the day's orders are read again while they are shown. */
const EVERY = 10_000;
/** After a press, the day's orders are read once more this long after (the fills and the stop placed after them). */
const ORDERS_AGAIN = 3_000;
/**
 * How long after its press a plan on its way keeps the list of the broker from being read: the Service holds every order back while the broker answers
 * it (some seconds), the stop-loss still to be put on too. A plan goes on for two minutes at most; one that is not over after this (its stop could
 * not be written) keeps nothing back.
 */
const LIST_WAITS = 150_000;

/** The screen's own estimate before the Service answers (or without it): the price near which it fills, its limit, stop, take, margin. */
export function ticketOf(d: OrderDraft, q: FxQuote, pip: number) {
  const buy = d.side === "BUY", at = buy ? q.ask : q.bid, sign = buy ? 1 : -1;
  return {
    at,
    bound: at + sign * d.boundPips * pip,
    stop: d.stopPips === undefined ? undefined : at - sign * d.stopPips * pip,
    take: d.takePips === undefined ? undefined : at + sign * d.takePips * pip,
    // In yen only for a pair quoted in yen; the others need the rate of their quote currency, which this screen does not read yet.
    margin: q.pair.endsWith("_JPY") ? Math.ceil(at * d.size * MARGIN_RATE) : undefined,
  };
}

/** Half of a position, cut down to the connection's unit (nothing when that leaves no order, and when no unit is read: it is not guessed). */
export const halfOf = (size: number, unit?: number) => unit === undefined ? 0 : Math.floor(size / 2 / unit) * unit;
/** The name of the button for that part: 半分決済 only when the part is exactly half of the position, else the size it closes (the size is not changed here). */
export const partLabel = (size: number, unit?: number) => {
  const part = halfOf(size, unit);
  return part * 2 === size ? t("fxo.pos.half") : t("fxo.pos.part", { size: part.toLocaleString() });
};

const CHECKS: Record<string, string> = {
  unit: "数量の単位", pip_step: "pips の刻み", price_step: "価格の刻み",
  stage: "口座の段階", busy: "途中の並び", hedge: "両建て", leverage: "実効レバレッジ", size_limit: "数量の上限", margin_limit: "証拠金の上限", daily_count: "1日の注文の回数",
  daily_loss: "1日の損失の上限", hours: "取引の時間", stop_present: "損切り", entry_stop: "IFD・IFDOCO の損切り", order_type: "注文の形",
};
const checkText = (c: FxOrderCheck) => c.message ?? `${CHECKS[c.name] ?? c.name}の検査を通りません`;
const STEP_STATES = {
  PLANNED: keyOf("fxw.st.planned"), SENT: keyOf("fxw.st.sent"), PENDING: keyOf("fxw.st.pending"), PARTIALLY_FILLED: keyOf("fxw.st.partial"), FILLED: keyOf("fxw.st.filled"),
  CANCELLED: keyOf("fxw.st.cancelled"), REJECTED: keyOf("fxw.st.rejected"), EXPIRED: keyOf("fxw.st.expired"), UNKNOWN: keyOf("fxw.st.unknown"), SKIPPED: keyOf("fxw.st.skipped"),
} as const;
const stepState = (st: string): string => st in STEP_STATES ? t(STEP_STATES[st as keyof typeof STEP_STATES]) : st;
/**
 * What a plan of the day's orders came to, said from the steps that were its aim (the entry of a new order or an add, the market close of a
 * close, the cancels of a cancel, the stop and take-profit orders of a protect), not from the plan's state alone: a plan is DONE when its
 * steps were all sent and answered, which a refused, expired, unknown or part-filled order also is. "済み" is said only when every step of
 * the aim is in the state it was to come to; any other state is said as it is, and what cannot be read (a state not known, no step for the
 * aim) is said as something to check, never as done. The other steps (a stop cancelled later by a close) say nothing of the aim. The state of
 * the plan and the Service's answer are not changed.
 */
/** What the Service says (in Japanese) when it could not read the ledger of orders and so cannot tell whether the other stop-loss and take-profit orders are still on the position; the plan carries `words_code` LEDGER_UNREAD then. */
export const LEDGER_UNREAD_WORDS = "台帳を読めないので、ほかの損切り・利確が建玉に残っているかは分かりません。外した損切り・利確は付け直していません。";
/**
 * The Service's words of a plan, the sentence marked LEDGER_UNREAD said in the language of the screen (the rest of the words, and any
 * plan without the mark, as the Service said them). Where the sentence is not in the words as expected, they are shown as they are.
 */
export function wordsOf(words: string, code?: string | null): string {
  return code === "LEDGER_UNREAD" && words.includes(LEDGER_UNREAD_WORDS) ? words.replace(LEDGER_UNREAD_WORDS, t("fxo.ledgerUnread")) : words;
}
/** The words of a stopped plan (or a cancel that was not sent): the Service's, with the sentence of a stop-loss or take-profit not put on said in the language of the screen. */
const stoppedWords = (p: FxOrderRun): string => p.stopped?.message != null ? guardWords(wordsOf(p.stopped.message, p.words_code), p.words_code, p.words_values) : p.stopped?.code ?? "";
/** The codes of a refusal that comes before anything is given to the broker (`post` of fx_orders.rs, before the plan is written). */
const BEFORE_SENDING = new Set(["FX_PLAN_BUSY", "FX_PLAN_STALE", "FX_PLAN_EXPIRED", "FX_STAGE_LOWERED", "FX_ORDER_REFUSED", "INVALID_FX_ORDER", "HUMAN_CONFIRMATION_REQUIRED",
  "AI_TRADING_OFF", "AI_BUDGET_REQUIRED", "FX_AI_LIMIT", "FX_AI_HELD", "FX_LEDGER_MISSING", "FX_LEDGER_UNREADABLE", "FX_GUARD_AT_BROKER", "FX_ORDERS_UNREAD", "ACCOUNT_NOT_FOUND", "ACCOUNT_NOT_BOUND"]);
/**
 * Whether an error of a press says that nothing was given to the broker: only one of those codes, or an error the Service marks so (`words_code`
 * ORDER_NOT_SENT: the ledger could not be written before the order). Any other (no answer, an error of the Service, a code not known) does not say it.
 */
export const refusedBeforeSending = (e: unknown): boolean => e instanceof ApiError && (BEFORE_SENDING.has(e.code ?? "")
  || (e.details as { error?: { words_code?: string } } | null | undefined)?.error?.words_code === "ORDER_NOT_SENT");
/** Whether no answer of the Service came (the connection broke, or an answer that is not the Service's): its general words tell to do it once more, which is not said of an order. */
export const noAnswer = (e: unknown): boolean => e instanceof ApiError && (!e.code || e.code === "SERVICE_UNREACHABLE");
/** An error after something was given to the broker (`FX_ORDER_SENT_UNRECORDED`): its result is not written (`SENT_NOT_WRITTEN`), or is and the steps after it could not go on (`SENT_THEN_STOPPED`); what was given is an order or a cancel (`what`). */
const SENT_ERRORS = { "SENT_NOT_WRITTEN:place": keyOf("fxw.sentError.place"), "SENT_NOT_WRITTEN:cancel": keyOf("fxw.sentError.cancel"),
  "SENT_THEN_STOPPED:place": keyOf("fxw.sentError.placeThen"), "SENT_THEN_STOPPED:cancel": keyOf("fxw.sentError.cancelThen") };
const sentError = (e: unknown): (typeof SENT_ERRORS)[keyof typeof SENT_ERRORS] | undefined => {
  const body = e instanceof ApiError && e.code === "FX_ORDER_SENT_UNRECORDED" ? (e.details as { error?: { words_code?: string; words_values?: { what?: string } } } | null | undefined)?.error : undefined;
  return body && SENT_ERRORS[`${body.words_code}:${body.words_values?.what}` as keyof typeof SENT_ERRORS];
};
/** What is said of a press whose answer is an error: not sent only when it is sure, else that it is not known (or what is known of what was given). */
const failedWords = (e: unknown): string => {
  const given = sentError(e);
  return given ? t(given) : refusedBeforeSending(e) ? t("fxw.failed", { why: refusalText(e) }) : t("fxw.failedUnknown", { why: noAnswer(e) ? t("fxw.noAnswer") : refusalText(e) });
};
/**
 * What a press came to, by what the steps of its plan came to and not by the code of its stop (a code the screen does not know is read as rightly as
 * one it knows). `order`: the order itself (the new one, or the close): `sent` and not stopped, `unknown` (no known result), `refused` (or ended with
 * nothing filled), `part` (it went out and the plan stopped after it), `notSent`; `none`: the plan has no order (a cancel, a stop-loss put on).
 * `orderOut`: the order itself was given to the broker. `guards`: what became of the orders taken off first; `after`: of the stop-loss and take-profit that were to follow.
 * (`oldRemains`: not sent for what a close left, as the broker seems to hold the one that was taken off; `remains`: not sent for another reason, its quantity, and that one seems to be there too; `notKnown`: the same, and whether the position has one could not be read.)
 * `waiting`: the order filled (or a part of it), the plan goes on, and the stop-loss and take-profit after it are not sent yet (`confirming`: the Service reads again,
 * for two minutes from the press, whether the position holds the quantity it is to, and sends nothing meanwhile).
 */
export type PressOutcome = { order: "sent" | "unknown" | "refused" | "part" | "notSent" | "none"; filled: boolean; orderOut: boolean; anySent: boolean; guards: "" | "off" | "offSome" | "offUnknown" | "remains"; after: "" | "unput" | "unputUnknown" | "oldRemains" | "remains" | "notKnown"; waiting: "" | "notYet" | "confirming" };
/** The step of a stop-loss that waits for the quantity to be confirmed (the fills of a new order, or what a close of a part left). */
const confirming = (s: FxOrderStep) => s.state === "PLANNED" && s.reason === "FILLS_UNCONFIRMED";
/** The stops of an order that filled and left a position with no stop-loss (or whose new one was not sent) because of its quantity (a new one split, not confirmed, or filled in part; a close of a part that left another quantity than planned) or because the old one seems to remain: pressing again makes a second order. */
const FILLED_UNGUARDED = ["PROTECT_PARTIAL", "PROTECT_PART_FILLED", "PROTECT_SIZE_CHANGED", "CLOSE_DONE_GUARD_REMAINS"];
/** The stops of a close the broker answered as refused, when what the broker holds says it went through, or a part of it did (`looked_at_broker` of fx_orders.rs): neither closed nor not closed is said. */
const MAYBE_CLOSED = ["CLOSE_REFUSED_POSITION_GONE", "CLOSE_REFUSED_CLOSED_SEEN", "CLOSE_REFUSED_PART_CLOSED"];
/** What the Service says (in Japanese) in the words of a stop when the stop-loss or take-profit that was taken off, its cancel answered as done, seems to be still at the broker (`part_closed_words` and `stop_after_size` of fx_orders.rs; the code is the same as when it is not): that it was cancelled is then not said. */
export const OLD_REMAINS_WORDS = "前の損切り・利確が残っている見込み";
/** What the Service says (in Japanese) in the words of a stop when the position or its quantity could not be read, so that whether a stop-loss is on it is not known (`size_changed_words` of fx_orders.rs). */
export const STOP_NOT_KNOWN_WORDS = "建玉に損切りが付いているかは分かりません";
export function pressOutcome(p: FxOrderRun): PressOutcome {
  const steps = p.steps ?? [], stopped = p.state === "STOPPED";
  // QuantsDig was started again after the press: its record has nothing sent (the steps are SKIPPED), and whether anything was given to the broker before is not known.
  const restarted = stopped && p.stopped?.code === "PLAN_RESTARTED";
  const isOrder = (s: FxOrderStep) => s.kind !== "CANCEL" && (s.position_effect === "OPEN" || s.kind === "MARKET");
  const cancels = steps.filter(s => s.kind === "CANCEL"), order = steps.find(isOrder), rest = steps.filter(s => s.kind !== "CANCEL" && !isOrder(s));
  const out = (s: FxOrderStep) => s.state !== "PLANNED" && s.state !== "SKIPPED" && s.reason !== "ALREADY_GONE";
  const is = (...states: FxOrderStep["state"][]) => (s: FxOrderStep) => states.includes(s.state);
  // (A close of a part puts them on what is left, also when the close itself was refused.)
  const again = rest.some(is("PENDING", "PARTIALLY_FILLED", "FILLED")), off = cancels.filter(is("CANCELLED")).length;
  const oldRests = stopped && !!p.stopped?.message?.includes(OLD_REMAINS_WORDS);
  return {
    order: !order ? "none" : restarted || stopped && MAYBE_CLOSED.includes(p.stopped?.code ?? "") || order.state === "UNKNOWN" || stopped && order.state === "SENT" ? "unknown"
      : is("REJECTED", "EXPIRED", "CANCELLED")(order) && !(Number(order.filled) > 0) ? "refused"
      : !stopped ? "sent" : out(order) ? "part" : "notSent",
    filled: order?.state === "FILLED", orderOut: !!order && out(order), anySent: steps.some(out),
    // Nothing to say when none was asked to be taken off.
    guards: restarted ? cancels.length > 0 ? "offUnknown" : "" : oldRests ? "remains" : again || cancels.every(is("PLANNED", "SKIPPED")) ? "" : off === cancels.length ? "off" : off > 0 ? "offSome" : "offUnknown",
    after: rest.some(s => s.state === "SKIPPED" && s.reason === "GUARD_REMAINS") ? "oldRemains" : oldRests ? "remains" : stopped && rest.some(s => s.state === "SKIPPED" && s.reason === "SIZE_CHANGED") && p.stopped?.message?.includes(STOP_NOT_KNOWN_WORDS) ? "notKnown" : rest.some(is("PLANNED", "REJECTED", "SKIPPED", "EXPIRED", "CANCELLED")) ? "unput" : rest.some(is("SENT", "UNKNOWN")) ? "unputUnknown" : "",
    waiting: p.state !== "RUNNING" || !order || !is("FILLED", "PARTIALLY_FILLED")(order) ? "" : rest.some(confirming) ? "confirming" : rest.some(is("PLANNED")) ? "notYet" : "",
  };
}
const GUARD_KEYS = { "": undefined, off: keyOf("fxw.pressed.off"), offSome: keyOf("fxw.pressed.offSome"), offUnknown: keyOf("fxw.pressed.offUnknown"), remains: keyOf("fxw.pressed.remains") };
const AFTER_KEYS = { "": undefined, unput: keyOf("fxw.pressed.unput"), unputUnknown: keyOf("fxw.pressed.unputUnknown"), oldRemains: keyOf("fxw.pressed.oldRemains"), remains: keyOf("fxw.pressed.remains"), notKnown: keyOf("fxw.pressed.stopNotKnown") };
/**
 * What the place of the buttons says of a press. "Sent" is said only of a plan that is not stopped and whose order is not refused or of no known
 * result. A stop says whether the order itself went out, and, for a close, that the position is not closed and what became of the stop-loss and
 * take-profit taken off for it; why is in the red box below.
 */
export function pressedWords(p: FxOrderRun, side: OrderSide): { note: string } | { head: string; words: string } {
  const CLOSE_HEAD = t("fxw.notice.closeHead"), SEE = t("fxw.pressed.see");
  if (p.notice) return { head: CLOSE_HEAD, words: wordsOf(p.notice, p.words_code) };
  // A new order stopped before anything went out because the ledgers and the broker were not compared (R67).
  if (p.state === "STOPPED" && (p.stopped?.code === "LEDGER_BEHIND" || p.stopped?.code === "LEDGER_CHECK_UNREAD")) return { note: t("fxl.behind.notSent") };
  const close = p.action === "close", stopped = p.state === "STOPPED", x = pressOutcome(p), g = GUARD_KEYS[x.guards], a = AFTER_KEYS[x.after];
  const guards = g ? t(g) : "";
  if (x.order === "unknown") return { head: t(close ? keyOf("fxw.pressed.unknownClose") : keyOf("fxw.pressed.unknown")), words: t("fxw.pressed.check") + guards };
  if (x.order === "refused") return { head: close ? CLOSE_HEAD : t("fxw.pressed.refused"), words: guards + (stopped ? SEE : "") };
  // (After a close of a part the one that was taken off may still be at the broker: the one for what is left is said as not sent, not that the position has none.)
  if (x.waiting === "confirming") return { head: t(close ? keyOf("fxw.pressed.notYetLeft") : keyOf("fxw.pressed.notYet")), words: t(close ? keyOf("fxw.confirming.wordsLeft") : keyOf("fxw.confirming.words")) };
  if (!stopped) return { note: t("fxw.sent", { side: sideText(side) }) + (!x.waiting ? "" : t(close ? keyOf("fxw.sent.notYetLeft") : keyOf("fxw.sent.notYet"))) };
  if (x.order === "part") return { head: t(close ? keyOf("fxw.pressed.partClose") : keyOf("fxw.pressed.part")), words: (a ? t(a) : "") + (FILLED_UNGUARDED.includes(p.stopped?.code ?? "") ? t("fxw.pressed.check") : "") + SEE };
  if (close) return { head: t("fxw.pressed.notClosed"), words: (x.anySent ? guards : t("fxw.pressed.nothing")) + SEE };
  return { head: t(x.order === "notSent" ? keyOf("fxw.pressed.notSent") : keyOf("fxw.pressed.stopped")), words: SEE };
}
/** The head and the words of the box of a plan that is over, holds an AI's new orders back (`holds_ai`) and has no words of the Service: what its steps say of the order and of the stop-loss taken off, and that the position has none as far as the record goes. */
const heldHead = (p: FxOrderRun) => ({ refused: keyOf("fxw.notice.head"), unknown: keyOf("fxw.held.unknownHead") } as const)[pressOutcome(p).order as "refused" | "unknown"] ?? keyOf("fxw.held.head");
function heldWords(p: FxOrderRun): string {
  const x = pressOutcome(p), g = GUARD_KEYS[x.guards], a = AFTER_KEYS[x.after];
  return (g ? t(g) : a ? t(a) : "") + t("fxw.held.words");
}
/**
 * What is said of the stop-loss of a position: QuantsDig knows only the stop-loss and take-profit orders of its own record. A position that is not in the
 * record (origin outside: opened at the broker, or left there after the ledger was made again) may have a stop-loss at the broker that QuantsDig cannot see,
 * so it is said "not known" of it, never "none"; one that is in the record with no stop-loss in it is said "none".
 */
export const stopUnknown = (x: FxPosition): boolean => x.protect?.covered !== true && (typeof x.stop_known === "boolean" ? !x.stop_known : x.origin === "outside");
export function stopsOf(positions: FxPosition[]): { none: boolean; unknown: boolean } {
  const bare = positions.filter(x => x.protect?.covered !== true);
  return { none: bare.some(x => !stopUnknown(x)), unknown: bare.some(stopUnknown) };
}
/** Under "not known whether it has a stop-loss": what the broker's waiting orders say, as a count of orders that may be closing orders of it (other positions' orders can be among them), or nothing of them when they were not read. */
function StopUnknownWhy({ n, recorded }: { n: number | null | undefined; recorded: boolean }) {
  // In the record, and the Service cannot write to it (stop_known false of a position that is not "outside"): whether its stop-loss was put on is not in the record.
  if (recorded) return <span className="muted">（{t("fxl.stop.notWritten")}）</span>;
  if (typeof n !== "number") return <span className="muted">（{t("fxl.stop.unknownWhy")}）</span>;
  return <span className="muted">（{t("fxl.stop.unknownBecause")}）{n >= 1 ? t("fxl.stop.closeSome", { n }) : t("fxl.stop.closeNone")}</span>;
}
function planWord(p: FxOrderRun): string {
  if (p.state === "RUNNING") return t("fxw.pw.running");
  if (p.state !== "DONE") return t("fxw.pw.stopped");
  const CHECK = t("fxw.pw.check");
  const aim = p.action === "open" || p.action === "add" ? p.steps.filter(s => s.n === 1)
    : p.action === "close" ? p.steps.filter(s => s.kind === "MARKET" && s.position_effect === "CLOSE")
    : p.action === "cancel" ? p.steps.filter(s => s.kind === "CANCEL")
    : p.action === "protect" ? p.steps.filter(s => s.kind !== "CANCEL" && s.position_effect === "CLOSE")
    : [];
  if (aim.length === 0) return CHECK;
  // The word of one step: undefined when it came to what the plan aimed at; else the whole word and the short one (for a mix).
  const of = (s: FxOrderStep): { word: string; short: string } | undefined => {
    const resting = s.kind === "MARKET" ? t("fxw.pw.restMarket") : t("fxw.pw.restOther");
    const checkIt = t("fxw.sh.checkIt"), partial = t("fxw.sh.partial"), cancelled = t("fxw.sh.cancelled");
    if (p.action === "cancel") {
      if (s.state === "CANCELLED") {
        // What was filled before is said first and whenever it is known to be more than nothing: a limit that was part filled and then gone says both.
        const part = typeof s.filled === "string" && Number(s.filled) > 0;
        if (s.reason === "ALREADY_GONE") return part ? { word: t("fxw.pw.goneParts"), short: partial } : { word: t("fxw.pw.gone"), short: t("fxw.sh.gone") };
        if (part) return { word: t("fxw.pw.partBefore"), short: partial };
        return s.reason ? { word: CHECK, short: checkIt } : undefined;
      }
    } else if (p.action === "protect") {
      if (s.state === "PENDING" || s.state === "FILLED") return undefined;
      if (s.state === "CANCELLED") return { word: t("fxw.pw.cancelledAlready"), short: cancelled };
    } else if (s.state === "FILLED") return undefined;
    switch (s.state) {
      case "REJECTED": return { word: t("fxw.pw.rejected"), short: t("fxw.sh.rejected") };
      case "EXPIRED": return { word: t("fxw.pw.expired"), short: t("fxw.sh.expired") };
      case "CANCELLED": return { word: t("fxw.pw.cancelled"), short: cancelled };
      case "UNKNOWN": return { word: t("fxw.pw.unknown"), short: t("fxw.sh.unknown") };
      case "PARTIALLY_FILLED": return { word: t("fxw.pw.partial"), short: partial };
      case "SKIPPED": return { word: t("fxw.pw.skipped"), short: t("fxw.sh.skipped") };
      case "PENDING": return { word: resting, short: t("fxw.sh.resting") };
      case "SENT": case "PLANNED": return { word: t("fxw.pw.waiting"), short: t("fxw.sh.waiting") };
      default: return { word: CHECK, short: checkIt };
    }
  };
  const said = aim.map(of);
  const bad = said.filter((x): x is { word: string; short: string } => x !== undefined);
  const join = (xs: string[]) => [...new Set(xs)].join(getLang() === "en" ? "; " : "・");
  if (bad.length === 0) return t("fxw.pw.done");
  if (bad.length < aim.length) return t("fxw.pw.some", { rest: join(bad.map(x => x.short)) });
  return join(bad.map(x => x.word));
}
const ACTIONS = { open: keyOf("fxw.act.open"), add: keyOf("fxw.act.add"), close: keyOf("fxw.act.close"), protect: keyOf("fxw.act.protect"), cancel: keyOf("fxw.act.cancel") } as const;
const actionText = (a: string): string => a in ACTIONS ? t(ACTIONS[a as keyof typeof ACTIONS]) : a;
const sideText = (s?: OrderSide) => s === "BUY" ? t("fxw.side.buy") : s === "SELL" ? t("fxw.side.sell") : "";
const pairText = (p: string) => p.replace("_", "/");
const signed = (v: string) => { const n = Number(v); return n > 0 ? "fx-up" : n < 0 ? "fx-down" : undefined; };

/** What a press asks for: a new order of a side, or an act on one position. */
export type Intent =
  | { action: "open"; side: OrderSide }
  | { action: "add"; side: OrderSide; position: string }
  | { action: "close"; position: FxPosition; size: number }
  | { action: "protect"; position: FxPosition };

/**
 * The pair's trading state, shared by the buttons over the chart and the desk under it: the account (gmo-fx), its positions and the
 * day's orders (read again while shown), and the window asked for. `unavailable` is set when the Service has no such entry yet.
 */
/** The Service has no such entry (an older build): its router's own 404, not a refusal made by the entry. */
const noEntry = (e: unknown) => e instanceof ApiError && e.status === 404 && e.code === "NOT_FOUND";

/** `madeUp`: the made-up pair's chart, trading on its made-up account alone (runtime.md 1.6.2 にせの約定), never a real one. */
/** `off`: nothing is read (the public demo, which refuses the accounts and the orders, 403). */
export function useFxTrading(madeUp = false, off = false) {
  const [accounts, setAccounts] = useState<{ id: string; name: string; ai: boolean }[]>([]);
  // The gmo-fx accounts below stage 2 (reading only): not asked for positions (the Service answers 409), named in the note instead.
  const [low, setLow] = useState<{ id: string; name: string }[]>([]);
  const [account, setAccount] = useState<string>();
  // Whether the accounts were read: before that, no gmo-fx account is not a fact.
  const [read, setRead] = useState(false);
  const [positions, setPositions] = useState<FxPositions>();
  // Which account the positions kept are of (a changed account keeps the table until its own answer comes), and whether the last read of them failed
  // (the table stays as it was; what is said of them by others is not taken from it then).
  const [positionsOf, setPositionsOf] = useState<string>();
  const [stale, setStale] = useState(false);
  const [orders, setOrders] = useState<FxOrders>();
  // Whether the last read of the plans failed (any way: the Service's refusal, a ledger it cannot read, no answer): the plans `orders` holds are then what was read before, or nothing.
  const [ordersUnread, setOrdersUnread] = useState(false);
  // Whether the last read of the fills and of the orders made outside failed. They come with the whole list only, not with the read of the plans on the interval: one can fail while the other does not.
  const [fillsUnread, setFillsUnread] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const [refusal, setRefusal] = useState("");
  const [intent, setIntent] = useState<Intent>();
  const [tick, setTick] = useState(0);
  // The positions of the last read: one gone since (a stop or a take filled, or an order outside QRP) reads the day's orders again,
  // so the order line can say it was closed.
  const held = useRef<Set<string> | undefined>(undefined);
  // Which account the orders kept are of: the fills read of one are not put beside the plans of another.
  const ordersOf = useRef<string | undefined>(undefined);
  useEffect(() => {
    let live = true;
    if (off) { setRead(true); return; }
    if (madeUp) {
      madeUpAccount().then(a => {
        if (!live) return;
        const mine = a ? [{ ...a, ai: false }] : [];
        setAccounts(mine); setAccount(x => x ?? mine[0]?.id); setRead(true);
      }, () => {});
      return () => { live = false; };
    }
    accountApi.list().then(r => {
      if (!live) return;
      const gmo = (Array.isArray(r?.accounts) ? r.accounts : []).filter(isBound).filter(a => a.provider === PROVIDER);
      const mine = gmo.filter(a => a.stage >= 2).map(a => ({ id: a.account_id, name: a.name, ai: a.ai_trading === true }));
      setLow(gmo.filter(a => a.stage < 2).map(a => ({ id: a.account_id, name: a.name })));
      setAccounts(mine); setAccount(a => a ?? mine[0]?.id); setRead(true);
    }, () => { /* no accounts read: the buttons still open the dry run */ });
    return () => { live = false; };
  }, [off]);
  useEffect(() => {
    if (!account || unavailable || off) return;
    const ask = new AbortController(), id: string = account;
    const read = () => fxOrdersApi.positions(account, ask.signal).then(r => {
      if (Array.isArray(r?.positions)) {
        setPositions(r); setPositionsOf(id); setStale(false);
        const now = new Set(r.positions.map(p => p.position)), was = held.current;
        held.current = now;
        if (was && [...was].some(id => !now.has(id))) void orders();
      }
      else setStale(true);
      setRefusal("");
    }, e => {
      if (ask.signal.aborted) return;
      setStale(true);
      // Only "no such API" means this Service has no entry; any other refusal (a provider not up yet after a swap, a page not
      // opened from the LAN) is shown in its own words and read again on the next round.
      if (noEntry(e)) setUnavailable(true);
      else if (e instanceof ApiError) setRefusal(e.message);
    });
    // The plans are read with the positions, from the Service's record alone: one that stops with nobody pressing (the two minutes over, a result never
    // known) is said on a screen left open, whoever pressed it. Never two of these at once.
    let looking = false, asking = false, due = false, looks = 0, older = false;
    async function look() {
      if (older) { if (due) void list(); return; }
      if (looking) return;
      looking = true;
      let waits = false;
      try {
        const r = await fxOrdersApi.plans(id, ask.signal);
        if (ask.signal.aborted) return;
        // A Service from before this read (put back while the page stays open) answers with the whole list, for which it asked the broker: not on the interval.
        if (Array.isArray(r?.plans) && !r.ledger_only) { older = true; due = false; ordersOf.current = id; setOrders(r as unknown as FxOrders); setFillsUnread(false); }
        else if (Array.isArray(r?.plans)) {
          looks++;
          waits = r.plans.some(p => p.state === "RUNNING" && r.as_of - p.at < LIST_WAITS);
          const same = ordersOf.current === id;
          ordersOf.current = id;
          setOrders(was => ({ outside: [], fills: [], ...(same ? was : undefined), plans: r.plans, as_of: r.as_of }));
        }
        setOrdersUnread(!Array.isArray(r?.plans));
      } catch { if (!ask.signal.aborted) setOrdersUnread(true); /* what was read stays, and it is read again on the next round */ }
      looking = false;
      if (due && !waits && !ask.signal.aborted) void list();
    }
    // The fills and the orders made outside ask the broker once per pair, so they are read on opening, after a press (now and once the fills are likely
    // in) and when a position is gone, not on the interval; while a plan goes on they wait until it is over.
    async function list() {
      if (asking) return;
      asking = true; due = false;
      const before = looks;
      try {
        const r = await fxOrdersApi.list(id, ask.signal);
        if (ask.signal.aborted) return;
        if (Array.isArray(r?.plans)) { ordersOf.current = id; setOrders(r); setOrdersUnread(false); setFillsUnread(false); } else unread();
      } catch { if (!ask.signal.aborted) unread(); }
      asking = false;
      // The plans were read while the broker answered: which of the two is the later is not known, so they are read once more.
      if ((looks > before || due) && !ask.signal.aborted) void look();
    }
    // (Of a Service from before the read of the plans alone, the whole list is the only read of them.) It is not asked for again on the interval: it asks the broker.
    function unread() { setFillsUnread(true); if (older) setOrdersUnread(true); }
    function orders() { due = true; return look(); }
    void read(); void orders();
    const again = tick > 0 ? setTimeout(() => { void read(); void orders(); }, ORDERS_AGAIN) : undefined;
    const every = setInterval(() => { void read(); void look(); }, EVERY);
    return () => { ask.abort(); clearInterval(every); if (again) clearTimeout(again); };
  }, [account, unavailable, tick, off]);
  // What was read of another account's orders is not this account's: dropped with the account.
  useEffect(() => { held.current = undefined; setOrders(undefined); setOrdersUnread(false); setFillsUnread(false); }, [account]);
  const refresh = useCallback(() => setTick(t => t + 1), []);
  return { read, accounts, low, account, setAccount, positions, positionsOf, stale, orders, ordersUnread, fillsUnread, unavailable, refusal, intent, setIntent, refresh };
}
export type FxTrading = ReturnType<typeof useFxTrading>;

/** The terms set beforehand (売買設定): what a press of 「買い」「売り」 orders. Kept in this browser only. */
/** How a press of 「買い」「売り」 enters: at the market (within the bound), or IFD・IFDOCO (a limit with its stop, and take, in one order). */
export type EntryWay = "MARKET" | "IFDOCO";
export type FxOrderSettings = { size: number; boundPips: number; entry: EntryWay; limitPips: number } & StopTerms;
const SETTINGS_KEY = "qrp.fx-order.settings";
export const DEFAULT_SETTINGS: FxOrderSettings = { size: DEFAULT_SIZE, boundPips: 3, entry: "MARKET", limitPips: 0, stopWay: "none", takeWay: "none", ...STOP_DEFAULTS };
export function readSettings(): FxOrderSettings {
  try {
    const v = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "null") as Partial<FxOrderSettings> | null;
    if (!v) return DEFAULT_SETTINGS;
    // A number kept is read as it was kept: out of its range or off its step, it is not moved to fit (the order settings say it is not accepted,
    // and nothing is sent until it is corrected). Only what is not a number at all (or is missing) is the default.
    const num = (x: unknown, d: number) => typeof x === "number" && Number.isFinite(x) ? x : d;
    const opt = (x: unknown) => typeof x === "number" && Number.isFinite(x) ? x : undefined;
    const stopPips = opt(v.stopPips), takePips = opt(v.takePips);
    // Settings kept before the ways (2026-11-28): a stop or take in pips is the fixed way.
    const stopWay: StopWay = STOP_WAYS.some(w => w.id === v.stopWay) ? v.stopWay! : stopPips !== undefined ? "pips" : "none";
    const takeWay: TakeWay = TAKE_WAYS.some(w => w.id === v.takeWay) ? v.takeWay! : takePips !== undefined ? "pips" : "none";
    return {
      size: num(v.size, DEFAULT_SIZE), boundPips: num(v.boundPips, DEFAULT_SETTINGS.boundPips),
      entry: v.entry === "IFDOCO" ? "IFDOCO" : "MARKET", limitPips: num(v.limitPips, 0),
      stopWay, stopPips, takeWay, takePips,
      stopBars: num(v.stopBars, STOP_DEFAULTS.stopBars), stopBuffer: num(v.stopBuffer, STOP_DEFAULTS.stopBuffer),
      swingK: num(v.swingK, STOP_DEFAULTS.swingK), atrBars: num(v.atrBars, STOP_DEFAULTS.atrBars),
      atrMult: num(v.atrMult, STOP_DEFAULTS.atrMult), takeR: num(v.takeR, STOP_DEFAULTS.takeR),
      trailWay: TRAIL_WAYS.some(w => w.id === v.trailWay) ? v.trailWay! : "none", trailPips: opt(v.trailPips), trailAtrMult: num(v.trailAtrMult, STOP_DEFAULTS.trailAtrMult),
      barsFrame: FRAMES.some(f => f.id === v.barsFrame) ? v.barsFrame as FrameId : "chart",
    };
  } catch { return DEFAULT_SETTINGS; }
}
const writeSettings = (v: FxOrderSettings) => { try { localStorage.setItem(SETTINGS_KEY, JSON.stringify(v)); } catch { /* this page only */ } };
/** The terms set beforehand, kept in this browser: shared by the buttons and the chart (the trailing line). */
export function useOrderSettings(): [FxOrderSettings, (v: FxOrderSettings) => void] {
  const [set, setSet] = useState<FxOrderSettings>(readSettings);
  return [set, useCallback((v: FxOrderSettings) => { setSet(v); writeSettings(v); }, [])];
}
/** The least time between the press that sets a button and the press that sends (a double click is not two decisions). */
export const ARM_GAP = 300;

/** What a press of a side does with the positions held now (the rule of {@link askOf}). */
export function pressOf(pair: string, side: OrderSide, positions?: FxPositions): { action: "close"; other: FxPosition } | { action: "add" | "open" } {
  // The positions a Strategy marked 自動 entered are its own (live.md §6): a press never adds to one or closes one; it opens beside it.
  const mine = (positions?.positions ?? []).filter(p => p.pair === pair && p.origin !== "auto").sort((a, b) => a.opened_at - b.opened_at);
  const other = mine.find(p => p.side !== side);
  if (other && !positions?.limits.hedging) return { action: "close", other };
  return { action: mine.some(p => p.side === side) ? "add" : "open" };
}
/** Who sent an order when not the person: 「ブラウザの AI（名前）」 for `webmcp:<name>` (the name is the AI's own word for itself). */
export const byText = (by: string): string => by.startsWith("webmcp:") ? t("fxw.by.webmcp", { by: by.slice("webmcp:".length) }) : by;
/** Who made a position or a fill, after the pair: （自動 s47 版4） for a Strategy marked 自動, （QuantsDigの外） for one made outside, nothing for a press here. */
export function originText(x: { origin: string; strategy?: { id: string; version: number } | null }): string {
  return x.origin === "auto" ? (x.strategy ? t("fxw.origin.autoOf", { id: x.strategy.id, version: x.strategy.version }) : t("fxw.origin.auto")) : x.origin === "outside" ? t("fxw.origin.outside", { name: SHORT_NAME }) : "";
}

/**
 * The words of a side's button before it is pressed, from the positions held now (user 2026-12-05: a 「売り」 pressed 49 seconds
 * after a stop had closed the buy opened a new sell): 「決済(売り)」 with a position of the other side to close, 「売り増し」 with
 * one of its own, 「新規売り」 with none; plain 「売り」 while the positions are not read.
 */
export function pressText(pair: string, side: OrderSide, positions?: FxPositions): string {
  if (!positions) return sideText(side);
  const does = pressOf(pair, side, positions).action;
  return does === "close" ? t("fxw.press.close", { side: sideText(side) }) : does === "add" ? t("fxw.press.add", { side: sideText(side) }) : t("fxw.press.open", { side: sideText(side) });
}

/** How long a position closed without a press here (a stop, a take, an order outside QRP) is said in the order line. */
export const CLOSED_FOR = 5 * 60_000;
/**
 * The latest position of the pair closed in the last {@link CLOSED_FOR} by something other than a close pressed here: by the stop
 * or the take placed with it (the step that filled says which), or by an order outside QRP. `side` is the side that closed it.
 */
export function closedLately(orders: FxOrders | undefined, pair: string, now: number): { at: number; side: OrderSide; size: string; how: string } | undefined {
  const steps = (orders?.plans ?? []).flatMap(p => p.steps);
  const fill = (orders?.fills ?? []).filter(f => f.pair === pair && f.position_effect === "CLOSE" && now - f.at <= CLOSED_FOR && f.at <= now + 60_000)
    .map(f => ({ f, step: f.client_id ? steps.find(s => s.client_id === f.client_id) : undefined }))
    .filter(({ step }) => step?.kind !== "MARKET")
    .sort((a, b) => b.f.at - a.f.at)[0];
  if (!fill) return undefined;
  const { f, step } = fill;
  const near = (p?: string) => p === undefined ? Infinity : Math.abs(Number(p) - Number(f.price));
  const how = !step ? (f.origin === "outside" ? `${SHORT_NAME} の外の注文で決済済み` : "損切り・利確などで決済済み")
    : step.kind === "STOP" ? "損切りで決済済み" : step.kind === "LIMIT" ? "利確で決済済み"
    : step.kind === "OCO" ? (near(step.stop_price) <= near(step.take_price) ? "損切りで決済済み" : "利確で決済済み") : "決済済み";
  return { at: f.at, side: f.side, size: f.size, how };
}

/**
 * What a press of a side asks for, from the terms set beforehand: on an account that does not hedge, a side with a position of the
 * other side open on the pair closes it (the oldest, up to the set size); a side with one of its own adds; otherwise it opens.
 */
export function askOf(account: string, pair: string, side: OrderSide, set: FxOrderSettings, positions?: FxPositions, got: Resolved = { stopPips: set.stopWay === "pips" ? set.stopPips : undefined, takePips: set.takeWay === "pips" ? set.takePips : undefined }): FxOrderAsk | undefined {
  const does = pressOf(pair, side, positions);
  // The size set is sent as it is: a close larger than the position is not shortened to it (nothing is asked; the press says why).
  if (does.action === "close") return set.size > Number(does.other.size) ? undefined : { account, pair, action: "close", position: does.other.position, size: String(set.size), order_type: "MARKET", price: null };
  return {
    account, pair, action: does.action, side, size: String(set.size),
    ...(set.entry === "IFDOCO" ? { entry: "IFDOCO" as const, limit_pips: String(set.limitPips) } : { bound_pips: String(set.boundPips) }),
    stop_pips: got.stopPips === undefined ? null : String(got.stopPips), take_pips: got.takePips === undefined ? null : String(got.takePips),
  };
}

/**
 * The stop (and take) for IFD・IFDOCO, whose stop and take the Service places in pips from the limit, not from the fill: a stop
 * worked out as a level (直近N本・直近の谷山) is that much nearer the limit, and a take as a multiple of the stop follows it. A fixed
 * width (pips, ATR) is a width from the entry, as at the market. A stop is needed (the Service refuses IFD・IFDOCO without one).
 */
export function forLimit(set: FxOrderSettings, got: Resolved): Resolved {
  if (set.entry !== "IFDOCO" || got.problem) return got;
  if (got.stopPips === undefined) return { ...got, problem: "IFD・IFDOCO は損切りが要ります。売買設定で損切りの決め方を選んでください。" };
  if (set.stopWay !== "low" && set.stopWay !== "swing") return got;
  const stopPips = floor1(got.stopPips - set.limitPips);
  if (!(stopPips > 0)) return { ...got, problem: `指値（今の値から${set.limitPips}pips）が、もう損切りの値を越えています。指値の幅を小さくしてください。` };
  const take = set.takeWay === "r" ? floor1(stopPips * set.takeR) : got.takePips;
  if (set.takeWay === "r" && !(take! > 0)) return { ...got, problem: `損切りの幅 ${stopPips}pips の${set.takeR}倍が 0.1pips に満たないので、利確を決められません（利確の幅は0.1pipsごとに切り下げます）。送れません。` };
  return { ...got, stopPips, stopText: `${got.stopText}、指値から ${stopPips}pips`, takePips: take, takeText: set.takeWay === "r" ? `損切りの幅の${set.takeR}倍 = ${take}pips` : got.takeText };
}
/** The way a stop (take) is set, in a few words. */
const stopWayText = (s: FxOrderSettings) => s.stopWay === "pips" && s.stopPips ? `損切り${s.stopPips}pips`
  : s.stopWay === "low" ? `損切りは直近${s.stopBars}本の安値・高値の${s.stopBuffer}pips外` : s.stopWay === "swing" ? `損切りは直近の谷・山の${s.stopBuffer}pips外`
  : s.stopWay === "atr" ? `損切りはATR(${s.atrBars})の${s.atrMult}倍` : "損切りなし";
const takeWayText = (s: FxOrderSettings) => s.takeWay === "pips" && s.takePips ? `・利確${s.takePips}pips` : s.takeWay === "r" ? `・利確は損切りの幅の${s.takeR}倍` : "";
const setText = (s: FxOrderSettings) => `${s.size}通貨・${s.entry === "IFDOCO" ? `IFDOCO（指値は今の値から${s.limitPips}pips）` : `成行（範囲${s.boundPips}pips）`}・${stopWayText(s)}${takeWayText(s)}`;

type Armed = { side: OrderSide; at: number; ask?: FxOrderAsk; plan?: FxOrderPlan; refused?: FxOrderCheck[]; note?: string; got?: Resolved;
  /** Why nothing is asked of the Service: a value of the settings that is not accepted, or a size larger than the position to close (said, never changed). */
  problem?: string };

/**
 * 「買い」「売り」 over the chart. The first press of a side sets it (the Service's plan for the terms set beforehand is read and shown
 * on one line); a second press of the same side sends that plan; a press of the other side (or Esc, or the plan running out) cancels.
 */
export default function FxOrderButtons({ trade, quote, pair, pip, bars, settings, trails }: {
  trade: FxTrading; quote?: FxQuote; pair: string; pip: number; bars?: StopBars;
  /** The terms set beforehand, when the chart shares them (else kept here). */
  settings?: [FxOrderSettings, (v: FxOrderSettings) => void];
  /** The manual trailing lines of the pair's positions (a call to close when a close went past one). */
  trails?: Trail[];
}) {
  const own = useOrderSettings();
  const [set, saveSet] = settings ?? own;
  const [editing, setEditing] = useState(false);
  const [armed, setArmed] = useState<Armed>();
  const [sending, setSending] = useState(false);
  const [done, setDone] = useState("");
  // The last press: said by what its plan has come to, read again with the day's orders while it was not over (it may stop after the answer came).
  const [pressed, setPressed] = useState<{ run: FxOrderRun; side: OrderSide } | undefined>();
  // So is a close that did not go through: what its words say of the stop-loss goes on after the answer (waited for, put again, or not put). Once they say nothing of it any more, only that the close did not go through is left.
  const later = pressed && (pressed.run.state === "RUNNING" || pressed.run.notice) ? trade.orders?.plans.find(p => p.plan_id === pressed.run.plan_id) : undefined;
  const told = pressed && (pressed.run.notice && later && !later.notice ? { head: t("fxw.notice.closeHead"), words: "" } : pressedWords(later ?? pressed.run, pressed.side));
  const [now, setNow] = useState(0);
  const seq = useRef(0);
  const closed = trade.positions?.limits.new_orders_open === false;
  const rule = sizeRuleOf(trade.positions?.limits);
  const disarm = useCallback((note?: string, run?: { run: FxOrderRun; side: OrderSide }) => { seq.current++; setArmed(undefined); setDone(note ?? ""); setPressed(run); }, []);
  useEffect(() => { disarm(); }, [pair, trade.account, disarm]);
  useEffect(() => {
    if (!armed) return;
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") disarm(t("fxw.cancelled")); };
    window.addEventListener("keydown", esc);
    const gap = setTimeout(() => setNow(Date.now()), ARM_GAP);
    const left = armed.plan ? armed.plan.expires_at - Date.now() : undefined;
    const out = left === undefined ? undefined : setTimeout(() => disarm(t("fxw.timeout")), Math.max(0, left));
    return () => { window.removeEventListener("keydown", esc); clearTimeout(gap); if (out) clearTimeout(out); };
  }, [armed, disarm]);
  const arm = (side: OrderSide) => {
    const n = ++seq.current;
    setDone(""); setPressed(undefined); setNow(0);
    const at = Date.now();
    // The stop and take worked out now, from the bars and the quote (a close takes neither): the chart's bars, or those of the frame
    // picked in the settings, read now (the last ones, enough for the ways set).
    const bad = settingsProblems(set, rule);
    if (bad.length > 0) { setArmed({ side, at, problem: t("fxo.set.bad", { list: bad.map(b => `${b.label}: ${b.text}`).join(" / ") }) }); return; }
    const needs = set.stopWay === "low" || set.stopWay === "swing" || set.stopWay === "atr";
    const picked = needs && set.barsFrame !== "chart" ? set.barsFrame : undefined;
    const go = (from: StopBars | undefined) => {
      if (seq.current !== n) return;
      const held = pressOf(pair, side, trade.positions);
      if (held.action === "close" && set.size > Number(held.other.size)) { const heldSize = Number(held.other.size);
        setArmed({ side, at, problem: halfOf(heldSize, rule.unit) > 0 ? t("fxo.close.bigPart", { size: set.size, held: heldSize, button: partLabel(heldSize, rule.unit) }) : t("fxo.close.big", { size: set.size, held: heldSize }) }); return; }
      // The positions are read but give no unit: only the whole position is closed by a press; a new order or a part is not sent (nothing is guessed).
      // (Positions not read at all say why in their own words below, and the plan is asked of the Service, which holds the unit.)
      const noUnit = trade.positions && rule.unit === undefined ? problemOf("size", String(set.size), { held: held.action === "close" ? Number(held.other.size) : undefined, rule, needUnit: true }) : undefined;
      if (noUnit) { setArmed({ side, at, problem: noUnit }); return; }
      const got = forLimit(set, resolveStop(set, side, quote, from, pip, pip >= 0.01 ? 3 : 5));
      const plain = trade.account && !trade.unavailable ? askOf(trade.account, pair, side, set, trade.positions, got) : undefined;
      const ask = plain && (plain.action === "close" || !got.problem) ? plain : undefined;
      setArmed({ side, at, ask, got: plain?.action === "close" ? undefined : got, note: ask ? t("fxw.checking") : undefined });
      if (ask) planFor(ask);
    };
    if (!picked) { go(bars); return; }
    setArmed({ side, at, note: "損切りを計算する足を読んでいます…" });
    const w = frameOf(picked).width, count = Math.max(set.stopBars, 2 * set.swingK + 1, set.atrBars + 1) + 2;
    // Nights and weekends hold no bars: ask for three times the span (the Service sends at most its newest 5,000).
    fxViewApi.bars(pair, picked, at - 3 * count * w - 3 * 86_400_000, at + w).then(
      r => go({ t: r.t, bid: r.bid, ask: r.ask, frameLabel: FX_FRAMES[picked] ?? frameOf(picked).label, width: w }),
      () => go(undefined));
  };
  const planFor = (ask: FxOrderAsk) => {
    const n = seq.current;
    fxOrdersApi.plan(ask).then(plan => { if (seq.current === n) setArmed(a => a && { ...a, plan, note: undefined }); }, e => {
      if (seq.current !== n) return;
      if (e instanceof ApiError && e.code === "FX_ORDER_REFUSED") setArmed(a => a && { ...a, refused: (e.details as { checks?: FxOrderCheck[] })?.checks ?? [], note: undefined });
      else if (noEntry(e)) setArmed(a => a && { ...a, ask: undefined, note: undefined });
      else setArmed(a => a && { ...a, note: refusalText(e) });
    });
  };
  const failed = armed ? (armed.refused ?? armed.plan?.checks ?? []).filter(c => !c.ok) : [];
  const ready = !!armed?.plan && !armed.plan.dry_run_only && failed.length === 0 && !sending && now - armed.at >= ARM_GAP;
  const send = async () => {
    if (!armed?.plan || !ready) return;
    const pressedAt = Date.now(), plan = armed.plan;
    setSending(true);
    try {
      disarm("", { run: await fxOrdersApi.send(plan.plan_id, pressedAt), side: armed.side });
      trade.refresh();
    } catch (e) {
      const code = e instanceof ApiError ? e.code : undefined;
      if (code === "FX_PLAN_BUSY") disarm(t("fxw.refused.busy", { detail: getLang() === "ja" && e instanceof ApiError && e.message ? e.message : "" }));
      else if (code === "FX_PLAN_STALE") disarm(t("fxw.refused.stale"));
      else if (code === "FX_PLAN_EXPIRED") disarm(t("fxw.refused.expired"));
      else if (code === "FX_STAGE_LOWERED") disarm(t("fxw.refused.lowered"));
      else if (code === "FX_ORDER_REFUSED") setArmed(a => a && { ...a, plan: undefined, refused: ((e as ApiError).details as { checks?: FxOrderCheck[] })?.checks ?? [] });
      else { disarm(failedWords(e)); if (!refusedBeforeSending(e)) trade.refresh(); }
    } finally { setSending(false); }
  };
  const press = (side: OrderSide) => {
    if (!armed) arm(side);
    else if (armed.side !== side) disarm(t("fxw.cancelled"));
    else void send();
  };
  const label = (side: OrderSide) => {
    if (!armed) return pressText(pair, side, trade.positions);
    if (armed.side !== side) return t("fxw.label.cancel");
    if (sending) return t("fxw.label.sending");
    const a = armed.ask?.action;
    return t("fxw.label.run", { what: a === "close" ? t("fxw.press.close", { side: sideText(side) }) : a === "add" ? t("fxw.press.add", { side: sideText(side) }) : a === "open" ? t("fxw.press.open", { side: sideText(side) }) : sideText(side) });
  };
  // A position closed lately without a press here, said for a few minutes; a press that opens on the side that closed it is told so.
  const lately = closedLately(trade.orders, pair, Date.now());
  const [, setClock] = useState(0);
  useEffect(() => {
    if (!lately) return;
    const t = setTimeout(() => setClock(c => c + 1), Math.max(0, lately.at + CLOSED_FOR - Date.now()) + 50);
    return () => clearTimeout(t);
  }, [lately?.at]); // eslint-disable-line react-hooks/exhaustive-deps
  const fresh = armed && lately && armed.ask?.action === "open" && armed.side === lately.side && armed.at - lately.at <= CLOSED_FOR;
  const disabled = (side: OrderSide) => {
    if (armed && armed.side !== side) return false;
    if (!quote) return true;
    if (!armed) return closed && !(trade.positions?.positions ?? []).some(p => p.pair === pair && p.side !== side && !trade.positions?.limits.hedging);
    return !ready;
  };
  const warnings = (armed?.plan?.checks ?? []).filter(c => c.ok && c.warning);
  const local = armed && !armed.plan && !armed.problem && quote ? ticketOf({ side: armed.side, size: set.size, boundPips: set.boundPips, stopPips: armed.got?.stopPips, takePips: armed.got?.takePips }, quote, pip) : undefined;
  const digits = pip >= 0.01 ? 3 : 5;
  const lev = armed?.plan?.estimates.leverage_after ?? (armed?.refused ?? armed?.plan?.checks ?? []).find(c => c.name === "leverage")?.effective;
  return <>
    <div role="group" aria-label="注文" className="fx-order-buttons">
      {(["BUY", "SELL"] as const).map(side => <button key={side} type="button"
        className={`fx-order-side ${armed?.side === side ? "fx-order-armed" : "secondary"}`} aria-pressed={armed?.side === side}
        title={armed ? undefined : `${sideText(side)}: 1回目で中身を出し、もう一度押すと注文します`}
        disabled={disabled(side)} onClick={() => press(side)}>{label(side)}</button>)}
      <button type="button" className="secondary" title={`数量・損切り・利確を前もって決めます（今: ${setText(set)}）`} disabled={!!armed} onClick={() => setEditing(true)}>売買設定</button>
    </div>
    {/* Why the buttons cannot be pressed, in words on the screen (a title is not read on a phone). */}
    {!armed && disabled("BUY") && disabled("SELL") && <p role="note" className="muted fx-order-why">{!quote && trade.read && trade.accounts.length === 0 && trade.low.length === 0
      ? <>注文を出す GMO の口座がまだ無いので押せません。口座は、gmo-fx を承認し、API キーを入れてから登録します（<Link href="/setup#setup-providers">データ設定のプロバイダー</Link>）。</>
      : !quote ? "いまの値段（リアルタイムの気配）が届いていないので押せません。市場が閉まっている間（週末など）や、gmo-fx のつながりが切れているときはこうなります。"
      : "この口座は段階1なので、新規の注文は出せません（口座の画面で段階2にすると押せます。持っている建玉の決済は下の表から押せます）。"}</p>}
    {lately && !armed && <p role="status" className="fx-order-closed">{jstText(lately.at, false)} {lately.how}（{lately.side === "SELL" ? "買い" : "売り"}の建玉 {lately.size}通貨）</p>}
    {(armed || done || told) && <div className="fx-order-strip" role="status">
      {fresh && <strong role="alert" className="fx-order-fresh">建玉はもうありません（{jstText(lately!.at, false)} {lately!.how}）。これは新規の{sideText(armed!.side)}です</strong>}
      {armed && <span>{armed.plan ? armed.plan.steps.map(s => s.text).join(" → ") : setText(set)}</span>}
      {armed?.got?.stopText && <span className="num">損切り: {armed.got.stopText}</span>}
      {armed?.got?.takeText && <span className="num">利確: {armed.got.takeText}</span>}
      {armed?.got?.spreadText && <span className="num">{armed.got.spreadText}</span>}
      {armed?.got?.problem && <strong role="alert" className="fx-order-refused-line">{armed.got.problem}</strong>}
      {armed?.problem && <strong role="alert" className="fx-order-refused-line">{armed.problem}</strong>}
      {armed && lev != null && <span className="num">送った後の実効レバレッジ {Number(lev).toFixed(2)}倍</span>}
      {local && <span className="num">いまの{armed!.side === "BUY" ? "ASK" : "BID"} {local.at.toFixed(digits)}</span>}
      {local && set.entry === "IFDOCO" && armed?.ask?.action !== "close" && <span className="num">指値 {(local.at + (armed!.side === "BUY" ? -1 : 1) * set.limitPips * pip).toFixed(digits)}</span>}
      {failed.map(c => <strong key={c.name} role="alert" className="fx-order-refused-line">{checkText(c)}</strong>)}
      {warnings.map(c => <span key={c.name} className="fx-down">{c.warning}</span>)}
      {(armed?.plan?.warnings ?? []).map((w, i) => <span key={`w${i}`} className="fx-down">{warningText(w)}</span>)}
      {armed?.note && <span className="muted">{armed.note}</span>}
      {armed?.plan?.dry_run_only && <span className="muted">{t("fxw.dryOnly")}</span>}
      {armed && !armed.ask && !armed.got?.problem && !armed.problem && <span className="muted">{trade.accounts.length > 0 ? (trade.refusal ? `Service が断ったので（${trade.refusal}）` : "Service 側の注文の入口がまだ無いので") : trade.low.length > 0 ? `GMO の口座（${trade.low[0].name}）が段階1なので（口座の画面で段階2にすると送れます）` : "GMO の口座がまだ登録されていないので"}、送れません（予行）。</span>}
      {armed && ready && <span className="muted">もう一度「{label(armed.side)}」で送ります。反対のボタンか Esc で取り消します。</span>}
      {!armed && done && <span>{done}</span>}
      {!armed && told && ("note" in told ? <span>{told.note}</span> : <div role="alert" className="fx-order-stopped"><strong>{told.head}</strong>{told.words}</div>)}
    </div>}
    {(trails ?? []).filter(t => t.crossed).map(t => <p key={t.position} role="status" className="fx-trail-call">
      <strong>決済の合図（トレーリング）</strong>: {jstText(t.crossed!.t, false)} の足の終値 {t.crossed!.close.toFixed(pip >= 0.01 ? 3 : 5)} が、{t.side === "BUY" ? "買い" : "売り"}の建玉 {t.position} の線 {t.crossed!.level.toFixed(pip >= 0.01 ? 3 : 5)} を{t.side === "BUY" ? "下回りました" : "上回りました"}。注文は動かしていません。決済するときは、自分で押してください。
    </p>)}
    {!armed && !done && !told && <p className="muted fx-order-hint">1回目で中身を出し、同じボタンでもう一度押すと注文（反対で取消）。中身は売買設定で決めます。</p>}
    {editing && <FxOrderSettingsEditor value={set} rule={rule} close={() => setEditing(false)} save={v => { saveSet(v); setEditing(false); }} />}
  </>;
}

/** The terms set beforehand: size (in the connection's unit where it says one), the market order's bound, the stop and the take in pips (empty: none). */
function FxOrderSettingsEditor({ value, rule, close, save }: { value: FxOrderSettings; rule: SizeRule; close: () => void; save: (v: FxOrderSettings) => void }) {
  const [v, setV] = useState(value);
  // What was typed in each number field, as it was typed: shown as it is, and taken into the settings only when it is accepted.
  const [drafts, setDrafts] = useState<Partial<Record<NumKey, string>>>({});
  const opener = useRef<HTMLElement | null>(document.activeElement as HTMLElement | null);
  const text = (k: NumKey) => drafts[k] ?? textOf(v, k);
  const edit = (k: NumKey, raw: string) => {
    setDrafts(d => ({ ...d, [k]: raw }));
    const spec = SPECS[k];
    if (!problemOf(spec.kind, raw, { ...spec, rule })) setV(x => ({ ...x, [k]: Number(raw) }));
  };
  const bad = (Object.keys(SPECS) as NumKey[]).some(k => fieldProblem(v, k, text(k), rule));
  /** A number field: its text as typed, and beside it why it is not accepted and what is (never a value moved to fit). */
  const num = (k: NumKey, label: ReactNode, attrs: { min?: number; max?: number; step?: number; aria?: string }) => {
    const why = fieldProblem(v, k, text(k), rule);
    return <label>{label}<input aria-label={attrs.aria} aria-invalid={why ? true : undefined} type="number" min={attrs.min} max={attrs.max} step={attrs.step} value={text(k)} onChange={e => edit(k, e.target.value)} />
      {why && <span role="alert" className="fx-order-problem">{why}</span>}</label>;
  };
  return <Modal title="売買設定" opener={opener.current} close={close}>
    <p className="muted">「買い」「売り」を押したときの中身です。この画面（このブラウザ）にだけ残ります。</p>
    <div className="fx-order-form">
      {num("size", "数量（通貨）", { min: 1, step: rule.unit ?? 1 })}
      <label>新規の出し方<select value={v.entry} onChange={e => setV({ ...v, entry: e.target.value as EntryWay })}>
        <option value="MARKET">成行</option><option value="IFDOCO">IFDOCO（指値と損切り・利確を1つの注文で）</option></select></label>
      {v.entry === "MARKET" && num("boundPips", <>成行の範囲（pips<Term name="pips" />）</>, { min: 0.1, step: 0.1, aria: "成行の範囲（pips）" })}
      {v.entry === "IFDOCO" && num("limitPips", "指値の幅（pips）", { min: 0, step: 0.1 })}
      <label>損切りの決め方<select value={v.stopWay} onChange={e => setV({ ...v, stopWay: e.target.value as StopWay })}>
        {STOP_WAYS.map(w => <option key={w.id} value={w.id}>{w.label}</option>)}</select></label>
      {(v.stopWay === "low" || v.stopWay === "swing" || v.stopWay === "atr") && <label>計算に使う足<select value={v.barsFrame} onChange={e => setV({ ...v, barsFrame: e.target.value as FxOrderSettings["barsFrame"] })}>
        <option value="chart">チャートに出ている足</option>
        {FRAMES.map(f => <option key={f.id} value={f.id}>{FX_FRAMES[f.id] ?? f.label}</option>)}</select></label>}
      {v.stopWay === "pips" && num("stopPips", <>損切り<Term name="損切り・利確" />（pips<Term name="pips" />）</>, { min: 0.1, step: 0.1, aria: "損切り（pips）" })}
      {v.stopWay === "low" && num("stopBars", "直近の本数", { min: 1, max: 500, step: 1 })}
      {v.stopWay === "swing" && num("swingK", "谷・山の左右の本数", { min: 1, max: 50, step: 1 })}
      {(v.stopWay === "low" || v.stopWay === "swing") && num("stopBuffer", "そこから離す（pips）", { min: 0, step: 0.1 })}
      {v.stopWay === "atr" && num("atrBars", "ATR の本数", { min: 1, max: 200, step: 1 })}
      {v.stopWay === "atr" && num("atrMult", "ATR の何倍", { min: 0.1, step: 0.1 })}
      <label>利確の決め方<select value={v.takeWay} onChange={e => setV({ ...v, takeWay: e.target.value as TakeWay })}>
        {TAKE_WAYS.map(w => <option key={w.id} value={w.id}>{w.label}</option>)}</select></label>
      {v.takeWay === "pips" && num("takePips", "利確（pips）", { min: 0.1, step: 0.1 })}
      {v.takeWay === "r" && num("takeR", "損切りの幅の何倍", { min: 0.1, step: 0.1 })}
      <label>トレーリング（合図だけ）<select value={v.trailWay} onChange={e => setV({ ...v, trailWay: e.target.value as TrailWay })}>
        {TRAIL_WAYS.map(w => <option key={w.id} value={w.id}>{w.label}</option>)}</select></label>
      {v.trailWay === "pips" && num("trailPips", "トレーリングの幅（pips）", { min: 0.1, step: 0.1 })}
      {v.trailWay === "atr" && v.stopWay !== "atr" && num("atrBars", "ATR の本数", { min: 1, max: 200, step: 1 })}
      {v.trailWay === "atr" && num("trailAtrMult", "トレーリングの ATR の何倍", { min: 0.1, step: 0.1 })}
    </div>
    {(v.stopWay === "low" || v.stopWay === "swing" || v.stopWay === "atr" || v.takeWay === "r" || v.entry === "IFDOCO") && <p className="muted" role="note">{t("fxo.round")}</p>}
    <p className="muted">トレーリングは注文を動かしません。建ててからの最良の値（買いは高値、売りは安値）から決めた幅の線をチャートに引き、足の終値が越えたら決済の合図を出します。決済はご自分で押してください。</p>
    {v.entry === "IFDOCO" && <p className="muted">IFDOCO は、新規の指値と損切り（と利確）を1つの注文で出します。約定した瞬間から損切りがかかっています。指値は、今の値（買いは ASK、売りは BID）から決めた幅だけ有利な値です（0 なら今の値）。損切りが要ります。利確が無ければ IFD になります。送ってから5秒で約定しなければ、注文は会社にかかったまま残ります。下の「注文と建玉」の最近の注文から取り消せます。</p>}
    <p className="muted">数量の単位と上限は、接続先が示す値に従います（この画面は決めません）。打った数量は変えず、接続先の単位に合わない時は理由を出して送りません。接続先が断った注文は、値を変えて送り直しません。損切りが無いときは警告が出ます。</p>
    {/* Only with a way that reads the bars (with 損切り なし, a fold of nothing to read). */}
    {(v.stopWay !== "none" || v.trailWay !== "none") && <details className="fx-order-ways"><summary>損切りの決め方の中身</summary>
      {/* with pips only, the bars were explained for nothing. */}
      {(v.stopWay === "low" || v.stopWay === "swing" || v.stopWay === "atr" || v.trailWay === "atr") && <p className="muted">直近N本・直近の谷山・ATR は、押した瞬間にチャートに出ている足（その足の長さ）のうち、確定した足で計算します。高値・安値は BID と ASK の高値どうし・安値どうしの中値で、Strategy の試算の式と同じです。直近の谷（山）は、左右に決めた本数のどれよりも安い（高い）足で、右側の本数がそろって確定したものです。ATR は中値で、直近の本数の真の値幅の平均です。</p>}
      <p className="muted">損切りは、約定した値からの pips で置かれます。計算した値から今の値（買いは ASK、売りは BID）までの幅を送るので、約定が動いたぶん（成行の範囲の中）だけ、置かれる値がずれます。今の値がもう計算した値を越えているときは、送れません。</p>
    </details>}
    <div className="setup-actions">
      <button className="secondary" onClick={close}>やめる</button>
      <button disabled={bad} onClick={() => save(v)}>決める</button>
    </div>
  </Modal>;
}

/**
 * Under the chart: a stopped order sequence in large type (always), and the fold of the account's positions (add, half, all, a
 * stop for one not covered), the balance and the day's limits, the day's orders step by step and the fills. Hidden while the Service
 * has no such entry or there is no gmo-fx account.
 */
export function FxOrderDesk({ trade, pair, pip, quote }: { trade: FxTrading; pair: string; pip: number; quote?: FxQuote }) {
  const { positions, orders } = trade;
  const stopped = orders?.plans.filter(p => p.state === "STOPPED") ?? [];
  // A plan that is DONE can still carry words (a close refused after its stop was taken off): said as loudly as a stopped one, never as done only.
  const noticed = orders?.plans.filter(p => p.state !== "STOPPED" && (typeof p.notice === "string" && p.notice !== "" || p.holds_ai === true)) ?? [];
  // An order that filled and whose stop-loss waits for the quantity to be confirmed (up to two minutes, nothing is sent meanwhile): said whoever pressed it.
  const unconfirmed = orders?.plans.filter(p => pressOutcome(p).waiting === "confirming") ?? [];
  // A plan nobody has looked at holds an AI's new orders back, stopped or over (a close refused after its stop was taken off): its box has the button that says it was looked at.
  const held = (p: FxOrderRun) => p.holds_ai === true && trade.account && <HeldChecked account={trade.account} plan={p} head={`${pairText(p.pair)}${t("fxw.stopped.when", { at: jstText(p.at), action: actionText(p.action) }).replace(/: $/, "")}`} refresh={trade.refresh} />;
  const stale = positions && Date.now() - positions.as_of > 60_000;
  return <>
    {/* The orders could not be read: said as a fact, with when what is shown was read (or that nothing was), so that an empty list or an old red box is not taken for "no orders". */}
    {trade.ordersUnread && !trade.unavailable && <p role="status" className="fx-unsettled-band" data-orders-unread="true">{orders ? t("fxw.unread.orders", { at: jstText(orders.as_of) }) : t("fxw.unread.ordersNone")}</p>}
    {stopped.map(p => <div key={p.plan_id} role="alert" className="fx-order-stopped">
      <strong>{t("fxw.stopped.head", { pair: pairText(p.pair) })}</strong>{t("fxw.stopped.when", { at: jstText(p.at), action: actionText(p.action) })}{stoppedWords(p)}
      {/* The ledgers and the broker were not compared, and the broker holds what the ledgers do not explain: the person compares and says so (nothing is sent by the button). */}
      {p.stopped?.code === "LEDGER_BEHIND" && trade.account && <> <LedgerChecked account={trade.account} refresh={trade.refresh} /></>}
      {held(p)}
    </div>)}
    {noticed.map(p => <div key={`notice-${p.plan_id}`} role="alert" className="fx-order-stopped">
      <strong>{t(p.notice ? keyOf("fxw.notice.head") : heldHead(p), { pair: pairText(p.pair), action: actionText(p.action) })}</strong>{t("fxw.notice.when", { at: jstText(p.at) })}{p.notice ? wordsOf(p.notice, p.words_code) : heldWords(p)}
      {held(p)}
    </div>)}
    {unconfirmed.map(p => <div key={`confirming-${p.plan_id}`} role="alert" className="fx-order-stopped">
      <strong>{t(p.action === "close" ? keyOf("fxw.confirming.headLeft") : keyOf("fxw.confirming.head"), { pair: pairText(p.pair), action: actionText(p.action) })}</strong>{t("fxw.notice.when", { at: jstText(p.at) })}{t(p.action === "close" ? keyOf("fxw.confirming.wordsLeft") : keyOf("fxw.confirming.words"))}
    </div>)}
    {/* Its line is there before the positions are read (about 3 s): coming in then, it pushed the Strategy box down. */}
    {!trade.unavailable && trade.account && !positions && !trade.refusal && <details className="fx-order-desk" aria-busy="true">
      <summary>注文と建玉<Term name="建玉" />（読んでいます…）</summary>
    </details>}
    {!trade.unavailable && trade.account && positions && <details className="fx-order-desk">
      <summary>注文と建玉<Term name="建玉" />（{positions.positions.length}件{stopsOf(positions.positions).none ? `・${t("fxl.stop.none")}` : ""}{stopsOf(positions.positions).unknown ? `・${t("fxl.stop.unknown")}` : ""}）{pair === MADE_UP_PAIR && <small className="fx-made-up">合成（作りものの約定）</small>}</summary>
      {pair === MADE_UP_PAIR && <p className="muted" role="note">架空のペアの模擬の口座（{trade.accounts.find(a => a.id === trade.account)?.name ?? trade.account}）の建玉と注文です。作りものの値で約定し、本物の取引先・残高とは関係ありません。QuantsDig を起動し直すと建玉は消えます（注文の記録は残ります）。</p>}
      {trade.accounts.length > 1 && <label className="fx-order-account">口座<select value={trade.account} onChange={e => trade.setAccount(e.target.value)}>
        {trade.accounts.map(a => <option key={a.id} value={a.id}>{a.name}</option>)}
      </select></label>}
      <p className="num fx-order-balance">
        {positions.balance.net_liquidation && `時価 ${Number(positions.balance.net_liquidation).toLocaleString()}円・`}現金 {Number(positions.balance.cash).toLocaleString()}円・使える額 {Number(positions.balance.available).toLocaleString()}円・証拠金<Term name="証拠金" /> {Number(positions.balance.margin ?? 0).toLocaleString()}円{positions.balance.margin_ratio != null && `（維持率 ${positions.balance.margin_ratio}%）`}
        {positions.limits.daily_count && `・今日の注文 ${positions.limits.daily_count.used}/${positions.limits.daily_count.limit}回`}
        {positions.limits.daily_loss_jpy && `・今日の確定損失 ${Number(positions.limits.daily_loss_jpy.used).toLocaleString()}/${Number(positions.limits.daily_loss_jpy.limit).toLocaleString()}円`}
        {stale && <span className="fx-down">（{jstText(positions.as_of)} に読んだ値です）</span>}
      </p>
      {positions.limits.new_orders_open === false && <p role="status">今日は新規と買い増しを出せません（上限）。決済は出せます。</p>}
      {positions.positions.length === 0 ? <p className="muted">建玉はありません。</p> : <table className="fx-order-table num" aria-label="建玉">
        <thead><tr><th>ペア</th><th>向き</th><th>数量</th><th>平均の値</th><th>評価損益</th><th>損切り・利確</th><th></th></tr></thead>
        <tbody>{positions.positions.map(x => {
          const covered = x.protect?.covered === true, size = Number(x.size), half = halfOf(size, sizeRuleOf(positions.limits).unit), auto = x.origin === "auto";
          return <tr key={x.position} className={covered ? undefined : "fx-order-uncovered"}>
            <td>{pairText(x.pair)}{originText(x)}</td><td>{sideText(x.side)}</td><td>{size.toLocaleString()}</td><td>{x.avg_price}</td>
            <td className={signed(x.unrealized_pnl)}>{Number(x.unrealized_pnl).toLocaleString()}円（{x.unrealized_pips} pips）</td>
            <td>{covered ? `${x.protect?.stop_price ?? "—"} / ${x.protect?.take_price ?? "—"}` : stopUnknown(x) ? <><strong>{t("fxl.stop.unknownCell")}</strong><StopUnknownWhy n={x.closing_orders_at_broker} recorded={x.origin !== "outside"} /></> : <strong>{t("fxl.stop.noneCell")}</strong>}
              {x.protect?.stop_distance_pips && <span className="muted">（損切りまで {x.protect.stop_distance_pips} pips）</span>}
              {x.warning && <p className="fx-down fx-order-row-warning">{x.warning}</p>}
              {auto && x.pair === pair && <p className="muted fx-order-row-warning">自動の建玉です。手で出せるのは全部決済だけです（決済すると、そのStrategyは次の合図で建玉が無いと知り、次の建ての合図からまた建てます）。</p>}</td>
            <td className="fx-order-row-actions">
              {/* A position of a Strategy marked 自動: closing it all only (the Service refuses a half and a new stop, 409 FX_AUTO_POSITION). */}
              {x.pair === pair && !auto && <button type="button" className="secondary" disabled={!quote || positions.limits.new_orders_open === false} onClick={() => trade.setIntent({ action: "add", side: x.side, position: x.position })}>{x.side === "BUY" ? "買い増し" : "売り増し"}</button>}
              {x.pair === pair && !auto && half > 0 && <button type="button" className="secondary" disabled={!quote} onClick={() => trade.setIntent({ action: "close", position: x, size: half })}>{partLabel(size, sizeRuleOf(positions.limits).unit)}</button>}
              {x.pair === pair && <button type="button" className="secondary" disabled={!quote} onClick={() => trade.setIntent({ action: "close", position: x, size })}>{t("fxo.pos.all")}</button>}
              {x.pair === pair && !auto && <button type="button" className="secondary" disabled={!quote} onClick={() => trade.setIntent({ action: "protect", position: x })}>{covered ? "損切り・利確を変える" : "損切りを付ける"}</button>}
            </td>
          </tr>;
        })}</tbody>
      </table>}
      {orders && <Orders orders={orders} trade={trade} />}
    </details>}
    {trade.intent && quote && <FxOrderTicket trade={trade} intent={trade.intent} pair={pair} pip={pip} quote={quote} />}
  </>;
}

/** The orders of the last 24 hours and those not over, step by step (state, fill, the ms and the slip measured), the fills, and the orders made outside QRP. */
function Orders({ orders, trade }: { orders: FxOrders; trade: FxTrading }) {
  const fillsNote = trade.fillsUnread ? keyOf("fxw.unread.fills") : orders.fills_unread === "CUT_OFF" ? keyOf("fxw.unread.fillsCut") : orders.fills_unread ? keyOf("fxw.unread.fillsBroker") : undefined;
  return <>
    <h4>最近の注文（24時間）と、片付いていない注文</h4>
    {orders.plans.length === 0 ? !trade.ordersUnread && <p className="muted">{t("fxw.plan.none")}</p> : <ul className="fx-order-plans">
      {orders.plans.map(p => <li key={p.plan_id}>
        <span>{t("fxw.plan.head", { at: jstText(p.at), pair: pairText(p.pair), action: actionText(p.action), by: p.by ? t("fxw.plan.by", { by: byText(p.by) }) : "", word: planWord(p) })}</span>
        <ol>{p.steps.map(s => <li key={s.n} className="num">
          {s.text ?? `${s.kind} ${sideText(s.side)} ${s.size ?? ""}`} — {confirming(s) ? t(p.action === "close" ? keyOf("fxw.st.confirmingLeft") : keyOf("fxw.st.confirming")) : stepState(s.reason === "NOT_SENT_RESTARTED" ? "UNKNOWN" : s.state)}
          {s.avg_price ? t("fxw.step.avg", { price: s.avg_price }) : s.stop_price ? t("fxw.step.stop", { price: s.stop_price }) : ""}
          {s.ms?.press_to_fill !== undefined ? t("fxw.step.ms", { ms: s.ms.press_to_fill }) : ""}{s.slip_pips ? t("fxw.step.slip", { pips: s.slip_pips }) : ""}
          {/* The reason of the wait stays on the step in the record after the stop-loss is on: shown only of one that was not sent. */}
          {s.reason && (s.reason !== "FILLS_UNCONFIRMED" || s.state === "SKIPPED") ? t("fxw.step.reason", { reason: s.reason }) : ""}
          {s.left_resting && s.client_id && (s.state === "PENDING" || s.state === "PARTIALLY_FILLED") && <>
            <span className="muted">{t("fxw.step.resting")}</span>
            <CancelResting trade={trade} pair={p.pair} clientId={s.client_id} />
          </>}
        </li>)}</ol>
      </li>)}
    </ul>}
    {/* A list of fills not read, or cut off, is not "no fills": said before the fills that are known. */}
    {fillsNote && <p role="status" className="muted" data-fills-unread="true">{t(fillsNote)}</p>}
    {orders.fills.length > 0 && <table className="fx-order-table num" aria-label="約定">
      <thead><tr><th>時刻</th><th>ペア</th><th>売買</th><th>数量</th><th>値</th><th>確定損益</th><th>手数料</th></tr></thead>
      <tbody>{orders.fills.map(f => <tr key={f.fill_id}>
        <td>{jstText(f.at)}</td><td>{pairText(f.pair)}{originText(f)}</td><td>{f.position_effect === "OPEN" ? "新規" : "決済"}{sideText(f.side)}</td>
        <td>{Number(f.size).toLocaleString()}</td><td>{f.price}</td>
        <td className={f.realized_pnl ? signed(f.realized_pnl) : undefined}>{f.realized_pnl === null ? "—" : `${Number(f.realized_pnl).toLocaleString()}円`}</td><td>{f.fee}</td>
      </tr>)}</tbody>
    </table>}
    {/* An empty list of the orders made outside that was not read is not "none". (When the whole list failed, the sentence above says both.) */}
    {!trade.fillsUnread && orders.outside_unread && <p role="status" className="muted" data-outside-unread="true">{t("fxw.unread.outside")}</p>}
    {orders.outside.some(o => o.origin === "auto") && <p className="muted">自動の注文: {orders.outside.filter(o => o.origin === "auto").map(o => `${o.strategy ? `${o.strategy.id} ` : ""}${o.kind} ${sideText(o.side)} ${o.size}（${o.state}）`).join("・")}</p>}
    {orders.outside.some(o => o.origin !== "auto") && <p className="muted">{SHORT_NAME} の外で出た注文: {orders.outside.filter(o => o.origin !== "auto").map(o => `${o.kind} ${sideText(o.side)} ${o.size}（${o.state}）`).join("・")}</p>}
  </>;
}

/**
 * 「取り消す」 for a limit left resting: the first press reads the Service's plan for the cancel and shows it, the second sends it
 * (the person's own press, as every order); Esc or a while without the second press drops it.
 */
function CancelResting({ trade, pair, clientId }: { trade: FxTrading; pair: string; clientId: string }) {
  const [plan, setPlan] = useState<FxOrderPlan>();
  const [at, setAt] = useState(0);
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);
  useEffect(() => {
    if (!plan) return;
    const out = setTimeout(() => { setPlan(undefined); setNote(t("fxw.cr.timeout")); }, Math.max(0, plan.expires_at - Date.now()));
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") setPlan(undefined); };
    window.addEventListener("keydown", esc);
    return () => { clearTimeout(out); window.removeEventListener("keydown", esc); };
  }, [plan]);
  if (!trade.account) return null;
  const first = () => {
    setNote(t("fxw.checking")); setAt(Date.now());
    fxOrdersApi.plan({ account: trade.account!, pair, action: "cancel", client_ids: [clientId] }).then(p => {
      const failed = p.checks.filter(c => !c.ok);
      if (failed.length > 0 || p.dry_run_only) { setNote(failed.length > 0 ? failed.map(checkText).join("・") : t("fxw.dryOnly")); return; }
      setPlan(p); setNote("");
    }, e => setNote(refusalText(e)));
  };
  const second = async () => {
    if (!plan || Date.now() - at < ARM_GAP) return;
    setSending(true);
    try {
      // The Service stops instead of cancelling when the limit filled before the press (its stop would go with it): say why.
      const run = await fxOrdersApi.send(plan.plan_id, Date.now());
      setPlan(undefined); setNote(run.state === "STOPPED" ? t(run.steps?.some(s => s.state === "CANCELLED") ? keyOf("fxw.cr.stopped") : keyOf("fxw.cr.notCancelled"), { why: stoppedWords(run) }) : t("fxw.cr.sent")); trade.refresh();
    }
    catch (e) { setPlan(undefined); setNote(failedWords(e)); if (!refusedBeforeSending(e)) trade.refresh(); }
    finally { setSending(false); }
  };
  return <span className="fx-order-cancel">
    <button type="button" className={plan ? "fx-order-armed" : "secondary"} disabled={sending} onClick={() => plan ? void second() : first()}>
      {sending ? t("fxw.label.sending") : plan ? t("fxw.cr.run") : t("fxw.cr.start")}</button>
    {plan && <span className="muted">{t("fxw.cr.hint", { steps: plan.steps.map(x => x.text).join(" → ") })}</span>}
    {note && <span className="muted">{note}</span>}
  </span>;
}

/**
 * The window: the person's terms, the Service's plan for them (steps in its own words, checks, estimates) read again as they change,
 * and 「送る」 only for a plan the Service would send now (no failed check, the real account's entry open). Without the Service's entry
 * it shows the screen's own estimate and sends nothing.
 */
function FxOrderTicket({ trade, intent, pair, pip, quote }: { trade: FxTrading; intent: Intent; pair: string; pip: number; quote: FxQuote }) {
  const side: OrderSide = intent.action === "close" || intent.action === "protect" ? intent.position.side : intent.side;
  // What was typed, as it was typed: shown as it is, never moved to a size or a step that fits; a value not accepted says why and stops the sending.
  const [sizeText, setSizeText] = useState(String(intent.action === "close" ? intent.size : DEFAULT_SIZE));
  const [boundText, setBoundText] = useState("3");
  const [stopText, setStopText] = useState("");
  const [takeText, setTakeText] = useState("");
  const [plan, setPlan] = useState<FxOrderPlan>();
  const [refused, setRefused] = useState<FxOrderCheck[]>();
  const [planNote, setPlanNote] = useState("");
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);
  const [again, setAgain] = useState(0);
  const opener = useRef<HTMLElement | null>(document.activeElement as HTMLElement | null);
  const close = () => trade.setIntent(undefined);
  const digits = pip >= 0.01 ? 3 : 5;
  const withSize = intent.action === "open" || intent.action === "add" || intent.action === "close";
  const withBound = intent.action === "open" || intent.action === "add";
  const optionalPips = (x: string) => x.trim() === "" ? undefined : problemOf("pips", x);
  const sizeWhy = withSize ? problemOf("size", sizeText, { held: intent.action === "close" ? Number(intent.position.size) : undefined, rule: sizeRuleOf(trade.positions?.limits), needUnit: Boolean(trade.positions) }) : undefined;
  const boundWhy = withBound ? problemOf("pips", boundText) : undefined;
  const stopWhy = intent.action !== "close" ? optionalPips(stopText) : undefined;
  const takeWhy = intent.action !== "close" ? optionalPips(takeText) : undefined;
  const inputBad = !!(sizeWhy || boundWhy || stopWhy || takeWhy);
  const size = Number(sizeText), boundPips = Number(boundText);
  const stopPips = stopText.trim() === "" ? undefined : Number(stopText), takePips = takeText.trim() === "" ? undefined : Number(takeText);
  const ask: FxOrderAsk | undefined = trade.account && !trade.unavailable && !inputBad ? {
    account: trade.account, pair, action: intent.action,
    ...(intent.action === "open" || intent.action === "add" ? { side, size: String(size), bound_pips: String(boundPips), stop_pips: stopPips === undefined ? null : String(stopPips), take_pips: takePips === undefined ? null : String(takePips) } : {}),
    ...(intent.action === "close" ? { position: intent.position.position, size: String(size), order_type: "MARKET", price: null } : {}),
    ...(intent.action === "protect" ? { position: intent.position.position, stop_pips: stopPips === undefined ? null : String(stopPips), take_pips: takePips === undefined ? null : String(takePips) } : {}),
  } : undefined;
  const askKey = JSON.stringify(ask);
  // The plan for the terms as they stand, asked 0.4 s after the last change, and again when it runs out.
  useEffect(() => {
    if (!ask) return;
    const stop = new AbortController();
    const wait = setTimeout(() => {
      setPlanNote(t("fxw.win.checking"));
      fxOrdersApi.plan(ask, stop.signal).then(p => { setPlan(p); setRefused(undefined); setPlanNote(""); }, e => {
        if (stop.signal.aborted) return;
        setPlan(undefined);
        if (e instanceof ApiError && e.code === "FX_ORDER_REFUSED") { setRefused((e.details as { checks?: FxOrderCheck[] })?.checks ?? []); setPlanNote(""); }
        else if (noEntry(e)) setPlanNote(t("fxw.win.noEntry"));
        else setPlanNote(refusalText(e));
      });
    }, 400);
    return () => { stop.abort(); clearTimeout(wait); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [askKey, again]);
  useEffect(() => {
    if (!plan) return;
    const left = plan.expires_at - Date.now();
    const wait = setTimeout(() => setAgain(n => n + 1), Math.max(0, left));
    return () => clearTimeout(wait);
  }, [plan]);
  // A plan made for values that are no longer in the fields is not kept.
  useEffect(() => { if (inputBad) { setPlan(undefined); setRefused(undefined); } }, [inputBad]);
  const failed = (refused ?? plan?.checks ?? []).filter(c => !c.ok);
  const warnings = (plan?.checks ?? []).filter(c => c.ok && c.warning);
  const canSend = plan && !plan.dry_run_only && failed.length === 0 && !sending && !inputBad;
  const send = async () => {
    if (!plan) return;
    const pressedAt = Date.now();
    setSending(true); setNote("");
    try {
      await fxOrdersApi.send(plan.plan_id, pressedAt);
      trade.refresh(); close();
    } catch (e) {
      const code = e instanceof ApiError ? e.code : undefined;
      if (code === "FX_PLAN_BUSY") setNote(t("fxw.win.busy"));
      else if (code === "FX_PLAN_EXPIRED" || code === "FX_PLAN_STALE") { setNote(code === "FX_PLAN_STALE" ? t("fxw.win.stale") : t("fxw.win.expired")); setAgain(n => n + 1); }
      else if (code === "FX_STAGE_LOWERED") { setNote(t("fxw.win.lowered")); setPlan(undefined); }
      else if (code === "FX_ORDER_REFUSED") { setRefused(((e as ApiError).details as { checks?: FxOrderCheck[] })?.checks ?? []); setPlan(undefined); }
      else { setNote(failedWords(e)); if (!refusedBeforeSending(e)) trade.refresh(); }
    } finally { setSending(false); }
  };
  const local = (intent.action === "open" || intent.action === "add") && !inputBad ? ticketOf({ side, size, boundPips, stopPips, takePips }, quote, pip) : undefined;
  const title = intent.action === "open" ? `${pairText(pair)} を${side === "BUY" ? "買う" : "売る"}（成行）`
    : intent.action === "add" ? `${pairText(pair)} を${side === "BUY" ? "買い増す" : "売り増す"}（成行）`
    : intent.action === "close" ? `${pairText(pair)} の${sideText(side)}の建玉を決済する`
    : `${pairText(pair)} の${sideText(side)}の建玉に損切り・利確を付ける`;
  return <Modal title={title} opener={opener.current} close={close}>
    <div className="fx-order-form">
      {withSize && <label>数量（通貨）<input type="number" min={1} step={sizeRuleOf(trade.positions?.limits).unit ?? 1} aria-invalid={sizeWhy ? true : undefined} value={sizeText} onChange={e => setSizeText(e.target.value)} />
        {sizeWhy && <span role="alert" className="fx-order-problem">{sizeWhy}</span>}</label>}
      {withBound && <label>成行の範囲（pips）<input type="number" min={0.1} step={0.1} aria-invalid={boundWhy ? true : undefined} value={boundText} onChange={e => setBoundText(e.target.value)} />
        {boundWhy && <span role="alert" className="fx-order-problem">{boundWhy}</span>}</label>}
      {intent.action !== "close" && <label>損切り（pips）<input type="number" min={0.1} step={0.1} placeholder="なし" aria-invalid={stopWhy ? true : undefined} value={stopText} onChange={e => setStopText(e.target.value)} />
        {stopWhy && <span role="alert" className="fx-order-problem">{stopWhy}</span>}</label>}
      {intent.action !== "close" && <label>利確（pips）<input type="number" min={0.1} step={0.1} placeholder="なし" aria-invalid={takeWhy ? true : undefined} value={takeText} onChange={e => setTakeText(e.target.value)} />
        {takeWhy && <span role="alert" className="fx-order-problem">{takeWhy}</span>}</label>}
    </div>
    <p className="num muted">いまの BID {quote.bid.toFixed(digits)}・ASK {quote.ask.toFixed(digits)}</p>
    {plan ? <>
      <ol className="fx-order-steps" aria-label="注文の並び">{plan.steps.map(s => <li key={s.n}>{s.text}</li>)}</ol>
      <dl className="fx-order-check num" aria-label="見込み">
        {plan.estimates.leverage_after && <><dt>送った後の実効レバレッジ</dt><dd>{Number(plan.estimates.leverage_after).toFixed(2)} 倍</dd></>}
        {plan.estimates.worth_after_jpy && <><dt>送った後の口座の時価</dt><dd>約 {Number(plan.estimates.worth_after_jpy).toLocaleString()} 円</dd></>}
        {plan.estimates.margin_jpy && <><dt>必要な証拠金</dt><dd>約 {Number(plan.estimates.margin_jpy).toLocaleString()} 円</dd></>}
        {plan.estimates.stop_loss_jpy && <><dt>損切りで失う額</dt><dd>約 {Number(plan.estimates.stop_loss_jpy).toLocaleString()} 円</dd></>}
        {plan.estimates.margin_after_ratio && <><dt>送った後の証拠金の割合</dt><dd>{(Number(plan.estimates.margin_after_ratio) * 100).toFixed(0)}%</dd></>}
      </dl>
    </> : local && <dl className="fx-order-check num" aria-label="注文の中身">
      <dt>いまの{side === "BUY" ? "ASK" : "BID"}</dt><dd>{local.at.toFixed(digits)}</dd>
      <dt>成立する範囲</dt><dd>{side === "BUY" ? `${local.bound.toFixed(digits)} まで` : `${local.bound.toFixed(digits)} から`}（外れたら成立しません）</dd>
      <dt>損切り</dt><dd>{local.stop === undefined ? "付けません" : `${local.stop.toFixed(digits)}（約定してから逆指値で付けます）`}</dd>
      <dt>利確</dt><dd>{local.take === undefined ? "付けません" : `${local.take.toFixed(digits)}${local.stop !== undefined ? "（損切りと合わせて OCO）" : "（指値）"}`}</dd>
      <dt>必要な証拠金の見込み</dt><dd>{local.margin === undefined ? "円での見込みはまだ出せません" : `約 ${local.margin.toLocaleString()} 円（4%）`}</dd>
    </dl>}
    {failed.length > 0 && <ul role="alert" className="fx-order-refused">{failed.map(c => <li key={c.name}>{checkText(c)}</li>)}</ul>}
    {warnings.map(c => <p key={c.name} className="fx-down">{c.warning}</p>)}
    {(plan?.warnings ?? []).map((w, i) => <p key={`w${i}`} className="fx-down">{warningText(w)}</p>)}
    {planNote && <p className="muted">{planNote}</p>}
    {plan?.dry_run_only && <p className="muted">{t("fxw.dryOnly")}</p>}
    {!ask && !inputBad && <p className="muted">{t("fxw.win.dry", { noAccount: trade.accounts.length === 0 ? t("fxw.win.noAccount") : "" })}</p>}
    {note && <p role="status">{note}</p>}
    <div className="setup-actions">
      <button className="secondary" onClick={close}>{t("fxw.win.quit")}</button>
      <button disabled={!canSend} onClick={() => void send()}>{sending ? t("fxw.label.sending") : t("fxw.win.send")}</button>
    </div>
  </Modal>;
}
