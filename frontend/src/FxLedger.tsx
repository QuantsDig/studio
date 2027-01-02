import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { ApiError, accountApi, fxLedgerApi, fxOrdersApi, isBound, madeUpAccount, type FxBrokerHolds, type FxLedgers, type FxOrderRun, type FxUnexplained, type FxPosition, type FxPositions, type FxWatchRow } from "./api";
import { getLang, keyOf, t, useLang, type MessageKey } from "./i18n";
import { jstText } from "./fxViewLogic";
import Modal from "./Modal";

/**
 * The ledger of FX orders of an account (the record the Service keeps of the orders it sent, and by which it tells an order whose result is
 * not known from none): one that was made before and cannot be found (MISSING) or cannot be read now (UNREADABLE). While it is so, the Service
 * sends no new order and does no check of closes and sent orders, so the screen says it over everything, as it says an unsettled entry.
 */
export type LedgerKind = "manual" | "auto";
export type LedgerFact = { account: string; name: string; kind: LedgerKind; state: "MISSING" | "UNREADABLE" | /** It can be read, and the Service could not write to it. */ "NOT_WRITTEN"; since: number | null; checkedAt: number; months: string[]; damaged?: DamagedLine };
/** A line of a ledger file that is damaged: the file's name and the line (null: the Service could not tell which). */
export type DamagedLine = { month: string; line: number | null };
/** The damaged line an answer names (`damaged` of an UNREADABLE ledger, or `words_values` of a refusal with `words_code` LEDGER_DAMAGED); undefined when it does not name a file. */
export function damagedOf(v: unknown): DamagedLine | undefined {
  if (!v || typeof v !== "object") return undefined;
  const { month, line } = v as { month?: unknown; line?: unknown };
  if (typeof month !== "string" || month === "") return undefined;
  return { month, line: typeof line === "number" && Number.isInteger(line) && line >= 1 ? line : null };
}

const EVERY_MS = 20_000, PROVIDER = "gmo-fx";

/** What the screen knows of the ledgers: the ones that cannot be found or read, and whether an account's ledgers were read at all yet. Outside the FX screen everything is taken as read and fine. */
export type LedgerContextValue = { facts: LedgerFact[]; read: (account: string) => boolean };
export const LedgerContext = createContext<LedgerContextValue>({ facts: [], read: () => true });
/** Whether the automatic orders' ledger of these accounts cannot be found or read (`stopped`), was not read yet (`unknown`), or is fine (`ok`). */
export function autoLedgerOf(ctx: LedgerContextValue, accounts: string[]): "ok" | "stopped" | "unknown" {
  if (accounts.some(a => ctx.facts.some(f => f.account === a && f.kind === "auto" && f.state !== "NOT_WRITTEN"))) return "stopped";
  return accounts.every(a => ctx.read(a)) ? "ok" : "unknown";
}
export const useAutoLedger = (accounts: string[]) => autoLedgerOf(useContext(LedgerContext), accounts);

/** The facts of one answer: the ledgers that are MISSING or UNREADABLE, and those that can be read and not written (OK, NEW and states not known are not said). */
export function ledgerFactsOf(name: string, answer: FxLedgers, checkedAt: number): LedgerFact[] {
  const out: LedgerFact[] = [];
  for (const kind of ["manual", "auto"] as const) {
    const l = answer.ledgers?.[kind];
    if (l && (l.state === "MISSING" || l.state === "UNREADABLE")) out.push({ account: answer.account, name, kind, state: l.state, since: typeof l.since === "number" ? l.since : null, checkedAt, months: Array.isArray(l.missing_months) ? l.missing_months.filter(m => typeof m === "string") : [], ...(l.state === "UNREADABLE" && damagedOf(l.damaged) ? { damaged: damagedOf(l.damaged) } : {}) });
    else if (l && typeof l.not_written_since === "number") out.push({ account: answer.account, name, kind, state: "NOT_WRITTEN", since: l.not_written_since, checkedAt, months: [] });
  }
  return out;
}

/**
 * The accounts the bindings are marked for and the gmo-fx accounts that send orders (stage 2 and up), asked about every 20 s while the page is in
 * view. A read that fails keeps what was read before (a warning is not taken away by a read that did not come). `off`: the public demo has no such account.
 */
export function useLedgerFacts(watch: Record<string, FxWatchRow[]>, off = false): { facts: LedgerFact[]; refresh: () => void; context: LedgerContextValue; marked: string[] } {
  const marked = useMemo(() => [...new Set(Object.values(watch).flat().flatMap(b => b.auto ? [b.auto.account] : []))].sort().join("\n"), [watch]);
  const [names, setNames] = useState<Record<string, string>>({});
  const [orders, setOrders] = useState<string[]>([]);
  const [by, setBy] = useState<Record<string, LedgerFact[]>>({});
  const [bump, setBump] = useState(0);
  useEffect(() => {
    if (off) return;
    let live = true;
    // The made-up venue's account (synthetic data on) has a ledger as a real one has: it is asked about the same way.
    Promise.all([
      accountApi.list().then(r => (Array.isArray(r?.accounts) ? r.accounts : []).filter(isBound).filter(a => a.provider === PROVIDER && a.stage >= 2).map(a => ({ id: a.account_id, name: a.name })), () => []),
      madeUpAccount().then(a => a ? [a] : [], () => []),
    ]).then(([gmo, made]) => {
      if (!live) return;
      const all = [...gmo, ...made];
      setNames(Object.fromEntries(all.map(a => [a.id, a.name])));
      setOrders(all.map(a => a.id));
    });
    return () => { live = false; };
  }, [off]);
  const key = useMemo(() => [...new Set([...(marked === "" ? [] : marked.split("\n")), ...orders])].sort().join("\n"), [marked, orders]);
  useEffect(() => {
    if (off) return;
    const accounts = key === "" ? [] : key.split("\n");
    setBy(was => Object.fromEntries(Object.entries(was).filter(([a]) => accounts.includes(a))));
    if (accounts.length === 0) return;
    const ask = new AbortController();
    const read = () => {
      if (document.visibilityState === "hidden") return;
      for (const account of accounts) fxLedgerApi.get(account, ask.signal).then(r => setBy(was => ({ ...was, [account]: ledgerFactsOf(names[account] ?? account, r, Date.now()) })), () => { /* keeps what was read */ });
    };
    read();
    const every = setInterval(read, EVERY_MS);
    return () => { ask.abort(); clearInterval(every); };
  }, [key, names, off, bump]);
  const refresh = useCallback(() => setBump(n => n + 1), []);
  const facts = useMemo(() => Object.values(by).flat(), [by]);
  const context = useMemo<LedgerContextValue>(() => ({ facts, read: account => account in by }), [facts, by]);
  return { facts, refresh, context, marked: useMemo(() => marked === "" ? [] : marked.split("\n"), [marked]) };
}

/**
 * The positions of an account the record does not have (origin `outside`: in neither ledger, so no signal closes them), by pair.
 * `pending`: not asked yet, or the answer has not come (nothing is said then: the first moment of the screen does not flicker);
 * `unread`: the Service refused or could not give the positions (it does, for one, while the ledger cannot be found), so it is not known.
 */
export type HeldOutside = { state: "pending" } | { state: "unread" } | { state: "read"; n: number };
/** What the words about a mark taken off say of those positions: a count, `"unknown"` (not read), or 0 (none, or nothing to say yet). */
export type OutsideSaid = number | "unknown";
export function outsideSaid(states: HeldOutside[], pendingAs: OutsideSaid = 0): OutsideSaid {
  const n = states.reduce((sum, s) => sum + (s.state === "read" ? s.n : 0), 0);
  if (n > 0) return n;
  if (states.some(s => s.state === "unread")) return "unknown";
  return states.some(s => s.state === "pending") ? pendingAs : 0;
}
const HELD_EVERY_MS = 20_000;
/** How long an account's positions may be not answered yet before it is said that they are not read (the first moment of the screen says nothing). */
const HELD_PENDING_MS = 5_000;
/**
 * The positions of the accounts the marks are for (and of the ones whose mark was taken off since the screen opened: what is said after taking it
 * off is about that account). The account the order buttons use is the one the screen reads already (`trade`); any other is read every 20 s
 * while the page is in view, one read of an account at a time (a few a minute, far under the provider's limit), and a read that fails says
 * "not read" (the last positions are not kept: they would say none where it is not known).
 */
export function useHeldOutside(trade: { read: boolean; account?: string; positions?: FxPositions; /** The account the positions are of. */ positionsOf?: string; /** The last read of them failed: they are the ones before. */ stale?: boolean; refusal: string; unavailable: boolean }, accounts: string[], off = false): (account: string, pair: string) => HeldOutside {
  const seen = useRef(new Map<string, number>());
  const [late, tickLate] = useState(0);
  for (const a of accounts) if (!seen.current.has(a)) seen.current.set(a, Date.now());
  // Once the time is up an account whose positions are still not answered is "not read": the screen is told to look again then.
  useEffect(() => {
    const waits = [...seen.current.values()].map(at => at + HELD_PENDING_MS - Date.now()).filter(ms => ms > 0);
    if (waits.length === 0) return;
    const id = setTimeout(() => tickLate(n => n + 1), Math.min(...waits) + 20);
    return () => clearTimeout(id);
  });
  const others = [...seen.current.keys()].filter(a => a !== trade.account).sort().join("\n");
  const [by, setBy] = useState<Record<string, FxPosition[] | null>>({});
  useEffect(() => {
    if (off || !trade.read || others === "") return;
    const ask = new AbortController();
    const read = () => {
      if (document.visibilityState === "hidden") return;
      for (const account of others.split("\n")) fxOrdersApi.positions(account, ask.signal).then(
        r => setBy(was => ({ ...was, [account]: Array.isArray(r?.positions) ? r.positions : null })),
        () => { if (!ask.signal.aborted) setBy(was => ({ ...was, [account]: null })); });
    };
    read();
    const every = setInterval(read, HELD_EVERY_MS);
    return () => { ask.abort(); clearInterval(every); };
  }, [others, off, trade.read]);
  return useCallback((account, pair) => {
    const list: FxPosition[] | null | undefined = account === trade.account
      // The positions kept are of another account (it was changed a moment ago) or were not renewed (the last read failed): not this account's now.
      ? (trade.refusal !== "" || trade.unavailable || trade.stale ? null : trade.positionsOf === account ? trade.positions?.positions : undefined)
      : by[account];
    if (list === undefined) return Date.now() - (seen.current.get(account) ?? Date.now()) < HELD_PENDING_MS ? { state: "pending" } : { state: "unread" };
    if (list === null) return { state: "unread" };
    return { state: "read", n: list.filter(p => p.pair === pair && p.origin === "outside").length };
  }, [trade.account, trade.positions, trade.positionsOf, trade.stale, trade.refusal, trade.unavailable, by, late]);
}

/** What is said of a damaged line: where it is, that waiting does not mend it, and what to do (the band names the account and the kind of ledger; a refusal of a press does not). */
export const damagedText = (d: DamagedLine, of?: { account: string; kind: string; ledger: LedgerKind }): string => {
  const head = of ? (d.line === null ? t("fxl.damaged.bandUnknown", { ...of, month: d.month }) : t("fxl.damaged.band", { ...of, month: d.month, line: String(d.line) }))
    : d.line === null ? t("fxl.damaged.refusedUnknown", { month: d.month }) : t("fxl.damaged.refused", { month: d.month, line: String(d.line) });
  // Where the file is: under the data location, in the folder of the account (the kind of ledger is said when it is known).
  const where = of ? t("fxl.damaged.where", { folder: of.ledger }) : t("fxl.damaged.whereEither");
  return head + where + t("fxl.damaged.tail");
};
/** The refusal of an order press, in the language of the screen when it is the ledger's (503 FX_LEDGER_MISSING, FX_LEDGER_UNREADABLE); else the Service's words. */
export function refusalText(e: unknown): string {
  if (e instanceof ApiError && e.code === "FX_LEDGER_MISSING") return t("fxl.refused.missing");
  if (e instanceof ApiError && e.code === "FX_LEDGER_UNREADABLE") {
    // A line of a month's file that is damaged (waiting does not mend it): said with the file and the line. A code not known, or no file named, is the waiting sentence as before.
    const body = (e.details as { error?: { words_code?: string; words_values?: unknown } } | undefined)?.error;
    const damaged = body?.words_code === "LEDGER_DAMAGED" ? damagedOf(body.words_values) : undefined;
    return damaged ? damagedText(damaged) : t("fxl.refused.unreadable");
  }
  // A stop-loss or take-profit not put on (the broker has a closing order the record does not know, or its orders could not be read): the Service's words in full, in English where the screen has them; the code beside them stays in Japanese only.
  if (e instanceof ApiError && (e.code === "FX_GUARD_AT_BROKER" || e.code === "FX_ORDERS_UNREAD")) {
    const body = (e.details as { error?: { message?: string; words_code?: string; words_values?: unknown } } | undefined)?.error;
    const code = body?.words_code;
    return getLang() === "en" && code && GUARD_WORDS[code] ? guardWords(body?.message ?? e.message, code, body?.words_values) : e.message;
  }
  return e instanceof Error ? e.message : String(e);
}

/**
 * The words the Service says (in Japanese) of a stop-loss or take-profit that was not put on because the broker has an order that closes the
 * position (or its orders could not be read), and the warnings of a close, come with a `words_code` and the `words_values` in the sentence.
 * On an English screen the sentence of a code the screen knows is said in English (the count is the Service's); any other, and the Japanese
 * screen, show the Service's words as they were said. The Japanese copy of each sentence in ja.ledger.ts is read against fx_orders.rs by
 * ledgerWords.source.test.ts, so that a change of the Service's sentence alone does not go unseen.
 */
export const GUARD_WORDS: Record<string, MessageKey> = {
  GUARD_AT_BROKER_OF: keyOf("fxl.guard.atBroker"),
  GUARD_AT_BROKER_MAYBE: keyOf("fxl.guard.maybe"),
  GUARD_UNREAD: keyOf("fxl.guard.unread"),
  CLOSE_GUARD_AT_BROKER: keyOf("fxl.guard.warnFound"),
  CLOSE_ORDERS_UNREAD: keyOf("fxl.guard.warnUnread"),
};
/**
 * The words of a new order that was not sent because the ledgers and the broker were not compared (R67): LEDGER_BEHIND (the broker holds what
 * the ledgers do not explain; the counts are in the words) and LEDGER_CHECK_UNREAD (the broker could not be read). Read against
 * fx_orders_behind.rs by ledgerWords.source.test.ts, as the codes above.
 */
export const BEHIND_WORDS: Record<string, MessageKey> = {
  LEDGER_BEHIND: keyOf("fxl.behind.words"),
  LEDGER_CHECK_UNREAD: keyOf("fxl.behind.unread"),
};
export function guardWords(message: string, code?: string | null, values?: unknown): string {
  const key = code ? GUARD_WORDS[code] ?? BEHIND_WORDS[code] : undefined;
  if (getLang() !== "en" || !key) return message;
  const v = (values ?? {}) as { count?: unknown; positions?: unknown; orders?: unknown; executions?: unknown };
  const said = (n: unknown) => typeof n === "number" ? String(n) : "some";
  return t(key, { count: said(v.count), positions: said(v.positions), orders: said(v.orders), executions: said(v.executions) });
}
/** A warning of a plan: a sentence with its code (a newer Service), or the sentence alone. */
export type PlanWarning = string | { message: string; words_code?: string | null; words_values?: unknown };
export const warningText = (w: PlanWarning): string => typeof w === "string" ? w : guardWords(w.message, w.words_code, w.words_values);

const kindText = (k: LedgerKind) => k === "manual" ? t("fxl.kind.manual") : t("fxl.kind.auto");

/** Where the confirmation is: asking, the broker holds something (the person says it is known), a just-sent order is waited for, or the broker was not read. */
type Step = { kind: "ask" } | { kind: "holds"; broker: FxBrokerHolds; changed?: boolean } | { kind: "wait"; broker: FxBrokerHolds; accepted: FxBrokerHolds | null } | { kind: "unread" };

const brokerLines = (b: FxBrokerHolds, kind: LedgerKind, marked: boolean) => <>
  {b.positions + b.orders === 0
  ? <p>{t("fxl.holds.none")}</p>
  : <>
    <p>{t("fxl.holds.lead", { positions: String(b.positions), orders: String(b.orders) })}{b.pairs.length > 0 ? t("fxl.holds.pairs", { pairs: b.pairs.join(", ") }) : ""}</p>
    {/* The broker's count is of the whole account: what the other ledger and the months that were found still manage is in it too. */}
    <p>{t("fxl.holds.scope", { other: kindText(kind === "auto" ? "manual" : "auto") })}</p>
    {/* What happens to what is left, said for what is there (and for the kind of the ledger): the first of the places to go before resuming. */}
    {kind === "auto"
      ? <>{b.positions > 0 && <p>{t("fxl.left.auto.positions")}</p>}{b.orders > 0 && <p>{t("fxl.left.auto.orders")}</p>}<p>{t(marked ? keyOf("fxl.left.auto.go") : keyOf("fxl.left.auto.goOff"))}</p></>
      : <p>{t("fxl.left.manual")}</p>}
  </>}
  {/* The legs of a filled IFD / IFDOCO that wait at the broker: counted by the Service apart from the orders (and not part of what was accepted). */}
  {(b.guards ?? 0) > 0 && <p>{t("fxl.holds.guards", { guards: String(b.guards) })}</p>}
</>;

/** Over the screen: one band for each ledger that cannot be found (with the button that makes it again, after a confirmation) or cannot be read (nothing to press: it is waited for). */
export function LedgerBand({ facts, refresh, marked }: { facts: LedgerFact[]; refresh: () => void; /** The accounts a binding is marked 自動 for. Not given: not known, and the words about the mark are said. */ marked?: string[] }) {
  useLang();
  const [asking, setAsking] = useState<LedgerFact>();
  const [step, setStep] = useState<Step>({ kind: "ask" });
  const opener = useRef<HTMLElement | null>(null);
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  if (facts.length === 0 && note === "") return null;
  // Where there is no mark left for the account, what is said of taking it off is not said.
  const hasMark = (account: string) => marked === undefined || marked.includes(account);
  const open = (f: LedgerFact, e: HTMLElement) => { opener.current = e; setStep({ kind: "ask" }); setAsking(f); };
  const close = () => { setAsking(undefined); setStep({ kind: "ask" }); };
  /** One press of the button of the confirmation: nothing is sent before it, and the Service reads the broker first. */
  const go = async (f: LedgerFact, accept: FxBrokerHolds | null) => {
    setBusy(true);
    try {
      const answer = await fxLedgerApi.restart(f.account, f.kind, accept);
      if (answer.kind === "restarted") {
        // What was shown when the person said it is known, and what the broker held when the press came: said when they differ.
        const changed = accept !== null && answer.broker !== null && (accept.positions !== answer.broker.positions || accept.orders !== answer.broker.orders);
        setNote([t("fxl.done"), ...(changed ? [t("fxl.done.changed")] : []), ...(answer.broker ? [t("fxl.done.seen", { positions: String(answer.broker.positions), orders: String(answer.broker.orders) })] : []), t("fxl.confirm.brokerOnly")].join(""));
        close(); refresh();
      } else if (answer.kind === "wait") setStep({ kind: "wait", broker: answer.broker, accepted: accept });
      else setStep({ kind: "holds", broker: answer.broker, ...(accept ? { changed: true } : {}) });
    } catch (e) {
      if (e instanceof ApiError && e.code === "FX_LEDGER_BROKER_UNREAD") setStep({ kind: "unread" });
      else { setNote(e instanceof ApiError && e.code === "FX_LEDGER_NOT_MISSING" ? t("fxl.already") : refusalText(e)); close(); refresh(); }
    }
    setBusy(false);
  };
  return <>
    {facts.map(f => <div key={`${f.account}\n${f.kind}`} className="fx-unsettled-band" role={f.state === "MISSING" || f.state === "NOT_WRITTEN" || f.damaged ? "alert" : "status"} data-ledger={f.state} data-kind={f.kind} data-damaged={f.damaged ? "true" : undefined}>
      <p>{f.state === "MISSING" ? t("fxl.band.missing", { account: f.name, kind: kindText(f.kind) }) : f.state === "NOT_WRITTEN" ? t("fxl.band.notWritten", { account: f.name, kind: kindText(f.kind) }) : f.damaged ? damagedText(f.damaged, { account: f.name, kind: kindText(f.kind), ledger: f.kind }) : t("fxl.band.unreadable", { account: f.name, kind: kindText(f.kind) })}</p>
      {f.state === "MISSING" && f.months.length > 0 && <p>{t("fxl.months", { months: f.months.join(", ") })}</p>}
      <p>{f.since !== null ? t(f.state === "NOT_WRITTEN" ? keyOf("fxl.since.notWritten") : keyOf("fxl.since"), { time: jstText(f.since) }) : t("fxl.checked", { time: jstText(f.checkedAt) })}</p>
      {f.state === "MISSING" && <button type="button" className="secondary" onClick={e => open(f, e.currentTarget)}>{t("fxl.restart")}</button>}
    </div>)}
    {note !== "" && <p className="fx-unsettled-band" role="status" data-ledger-note="true">{note}</p>}
    {asking && <Modal title={t("fxl.confirm.title")} close={close} opener={opener.current}>
      <p>{t("fxl.confirm.lead", { account: asking.name, kind: kindText(asking.kind) })}</p>
      {step.kind === "holds" && step.changed && <p role="status"><strong>{t("fxl.holds.changed")}</strong></p>}
      {(step.kind === "holds" || step.kind === "wait") && brokerLines(step.broker, asking.kind, hasMark(asking.account))}
      {step.kind === "wait" && <p role="status">{t("fxl.wait", { seconds: String(Math.max(1, Math.ceil((step.broker.readyInMs ?? 30_000) / 1000))) })}</p>}
      {step.kind === "unread" && <p role="status">{t("fxl.unread")}</p>}
      <ul>
        <li>{t("fxl.confirm.leave")}</li>
        <li>{t("fxl.confirm.auto")}</li>
      </ul>
      <p>{t("fxl.confirm.brokerOnly")}</p>
      {hasMark(asking.account) && <p>{t("fxl.confirm.stopAuto")}</p>}
      <div className="actions">
        <button type="button" className="secondary" onClick={close}>{t("fxl.confirm.cancel")}</button>
        <button type="button" disabled={busy} onClick={() => void go(asking, step.kind === "holds" ? step.broker : step.kind === "wait" ? step.accepted : null)}>{step.kind === "holds" ? t("fxl.holds.go") : step.kind === "wait" ? t("fxl.wait.go") : t("fxl.confirm.go")}</button>
      </div>
    </Modal>}
  </>;
}

const IDS_SHOWN = 20;
const idsLine = (key: MessageKey, ids: string[]) => {
  if (ids.length === 0) return null;
  const shown = ids.slice(0, IDS_SHOWN).join(t("fxl.checked.ids.sep")) + (ids.length > IDS_SHOWN ? t("fxl.checked.ids.sep") + t("fxl.checked.ids.more", { n: String(ids.length - IDS_SHOWN) }) : "");
  return <p key={key} className="fx-ledger-ids">{t(key, { ids: shown })}</p>;
};

/**
 * The button of a plan stopped with LEDGER_BEHIND, and the window it opens: the person compares the broker's screen with the ledgers and says so
 * (`POST /api/fx/ledger/checked`). Nothing is sent before the press in the window. Where the broker holds what the ledgers do not explain, the
 * Service answers with the counts and ids first; the person presses again with them in view (the counts are sent back) and it goes through until
 * the Service is stopped or started again (nothing is saved, and the window says so).
 */
export function LedgerChecked({ account, refresh }: { account: string; refresh: () => void }) {
  useLang();
  const [open, setOpen] = useState(false);
  const [found, setFound] = useState<FxUnexplained>();
  const [changed, setChanged] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const [done, setDone] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const close = () => { setOpen(false); setFound(undefined); setChanged(false); setProblem(""); };
  const go = async () => {
    setBusy(true); setProblem("");
    try {
      const answer = await fxLedgerApi.checked(account, found ? { positions: found.positions, orders: found.orders, executions: found.executions, ids: found.ids } : null);
      if (answer.kind === "checked") { setDone(true); close(); refresh(); }
      else { setChanged(found !== undefined); setFound(answer.found); }
    } catch (e) { setProblem(refusalText(e)); }
    setBusy(false);
  };
  if (done) return <p role="status" className="fx-ledger-checked-done">{t("fxl.checked.done")}</p>;
  return <>
    <button type="button" className="secondary" onClick={e => { opener.current = e.currentTarget; setOpen(true); }}>{t("fxl.checked.open")}</button>
    {open && <Modal title={t("fxl.checked.title")} close={close} opener={opener.current}>
      <p>{t("fxl.checked.lead")}</p>
      {found && <>
        {changed && <p role="status"><strong>{t("fxl.checked.changed")}</strong></p>}
        <p>{t("fxl.checked.holds", { positions: String(found.positions), orders: String(found.orders), executions: String(found.executions) })}</p>
        {idsLine(keyOf("fxl.checked.ids.positions"), found.ids.positions)}
        {idsLine(keyOf("fxl.checked.ids.orders"), found.ids.orders)}
        {idsLine(keyOf("fxl.checked.ids.executions"), found.ids.executions)}
        {found.complete === false && <p>{t("fxl.checked.incomplete")}</p>}
      </>}
      <ul>
        <li>{t("fxl.checked.effect")}</li>
        <li>{t("fxl.checked.lasts")}</li>
      </ul>
      {problem !== "" && <p role="alert">{problem}</p>}
      <div className="actions">
        <button type="button" className="secondary" onClick={close}>{t("fxl.checked.cancel")}</button>
        <button type="button" disabled={busy} onClick={() => void go()}>{found ? t("fxl.checked.holds.go") : t("fxl.checked.go")}</button>
      </div>
    </Modal>}
  </>;
}

/**
 * In the red box of a stopped plan that holds an AI's new orders back (`holds_ai`: no known result, or filled with no stop-loss put on): the line that says
 * so, the button, and the window it opens. The person has looked at the broker's screen for that one plan (`POST /api/fx/orders/checked`); nothing is sent
 * to the broker, and nothing is saved (it holds again once the Service is started again). The orders are read again after, and the line goes with the mark.
 */
export function HeldChecked({ account, plan, head, refresh }: { account: string; plan: Pick<FxOrderRun, "plan_id">; head: string; refresh: () => void }) {
  useLang();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const opener = useRef<HTMLElement | null>(null);
  const close = () => { setOpen(false); setProblem(""); };
  const go = async () => {
    setBusy(true); setProblem("");
    try { await fxOrdersApi.checked(account, plan.plan_id); close(); refresh(); }
    // No longer a plan that holds (its position was closed meanwhile): said, and the list is read again.
    catch (e) { setProblem(refusalText(e)); if (e instanceof ApiError && e.code === "FX_HELD_PLAN_NOT_FOUND") refresh(); }
    setBusy(false);
  };
  return <div className="fx-held">
    {t("fxl.held.line")}{" "}
    <button type="button" className="secondary" onClick={e => { opener.current = e.currentTarget; setOpen(true); }}>{t("fxl.checked.open")}</button>
    {open && <Modal title={t("fxl.held.title")} close={close} opener={opener.current}>
      <p><strong>{head}</strong></p>
      <p>{t("fxl.held.lead")}</p>
      <ul>
        <li>{t("fxl.held.effect")}</li>
        <li>{t("fxl.held.nothing")}</li>
        <li>{t("fxl.held.lasts")}</li>
      </ul>
      {problem !== "" && <p role="alert">{problem}</p>}
      <div className="actions">
        <button type="button" className="secondary" onClick={close}>{t("fxl.checked.cancel")}</button>
        <button type="button" disabled={busy} onClick={() => void go()}>{t("fxl.checked.go")}</button>
      </div>
    </Modal>}
  </div>;
}
