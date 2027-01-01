// The 「自動」 mark of a binding (docs/spec/live.md §6): the calls of a Strategy bound with it are ordered for. Put on and changed
// at this machine's own screen only, by the person's press; taken off there or at the owner's other devices (the Service refuses
// the others, and says so when the button is pressed elsewhere).
import { useEffect, useRef, useState } from "react";
import Modal from "./Modal";
import { accountApi, fxViewApi, isBound, madeUpAccount, qqlApi, type FxAuto, type FxWatched, type FxWatchRow } from "./api";
import { MADE_UP_PAIR, assetOfPair } from "./fxViewLogic";
import { outsideSaid, useAutoLedger, type HeldOutside, type OutsideSaid } from "./FxLedger";
import { t, useLang, plural } from "./i18n";
import { num } from "./i18n/fmt";

/** The screen opened at the machine QuantsDig runs on (the Service takes a new or changed mark from there only). */
export function onThisMachine(host = typeof location === "undefined" ? "" : location.hostname): boolean {
  return host === "127.0.0.1" || host === "localhost" || host === "[::1]" || host === "tauri.localhost";
}

/** What taking a mark off does and does not do: said while a binding is marked and again once its mark is off. */
export const unmarkFacts = (ledger: "ok" | "stopped" | "unknown" = "ok", before = false, outside: OutsideSaid = 0): string =>
  ledger === "stopped" ? (before ? t("fxam.unmarkStoppedBefore") : t("fxam.unmarkStopped"))
  // Positions the record does not have (left at the broker after the ledger was made again, or opened outside) are said first: a signal does not close them.
  : `${outside === "unknown" ? t("fxam.unmarkOutsideUnknown") : outside > 0 ? t("fxam.unmarkOutside", { n: outside }) : ""}${t("fxam.unmarkFacts")}${ledger === "unknown" ? t("fxam.unmarkUnknown") : ""}`;

/** The mark in a few words for the table: the account, the size of each entry and how far the limit crosses (as saved, not changed), and the guard stop when set. */
export function autoText(a: FxAuto, accountName?: string): string {
  return t("fxam.auto", { account: accountName ?? a.account, size: num(Number(a.size)), cross: a.cross_pips ? t("fxam.autoCross", { pips: a.cross_pips }) : "", guard: a.guard_stop_pips ? t("fxam.autoGuard", { pips: a.guard_stop_pips }) : "" });
}

/** How far the trial's trades went against them from their entry before they closed (fx_trial `worst_pips`, as a positive width). */
export interface Adverse { n: number; most: number; tenth: number; half: number; reached?: { count: number; share: number } }

/** The linear quantile of sorted values (numpy's default, as QQL's). */
function quantileOf(sorted: number[], p: number): number {
  const at = (sorted.length - 1) * p, lo = Math.floor(at), hi = Math.ceil(at);
  return sorted[lo] + (sorted[hi] - sorted[lo]) * (at - lo);
}

/**
 * The widths the trial's trades went against them, as facts beside the guard stop (no value is recommended): the largest, the one a
 * tenth of the trades reached, the median, and with a width typed, how many of the trades reached it. Undefined without trades.
 */
export function adverseOf(worst: (number | null)[], guard?: number): Adverse | undefined {
  const widths = worst.filter((w): w is number => typeof w === "number" && Number.isFinite(w)).map(w => Math.max(0, -w)).sort((a, b) => a - b);
  if (!widths.length) return undefined;
  const facts: Adverse = { n: widths.length, most: widths[widths.length - 1], tenth: quantileOf(widths, 0.9), half: quantileOf(widths, 0.5) };
  if (guard !== undefined && Number.isFinite(guard) && guard > 0) {
    const count = widths.filter(w => w >= guard).length;
    facts.reached = { count, share: count / widths.length };
  }
  return facts;
}

const pipsText = (x: number) => x.toFixed(1);

/** The trial of the last year the facts are read from: its trades' worst widths, or why there are none. */
function useAdverse(pair: string, binding: FxWatchRow, wanted: boolean) {
  const [state, setState] = useState<{ worst?: (number | null)[]; total?: number; truncated?: boolean; from: string; to: string; error?: string }>();
  useEffect(() => {
    if (!wanted) return;
    let live = true;
    const day = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(0, 10);
    const now = Date.now(), from = day(now - 365 * 86_400_000), to = day(now + 86_400_000);
    // The pair's asset is told every time: a Strategy that names its pair is bound to that pair only, and one without is tried on it.
    qqlApi.runQuery({ kind: "fx_trial", strategy: { id: binding.strategy.id, version: binding.strategy.version }, asset: assetOfPair(pair), from, to, slippage_bps: 0, limit: 5000, order: "desc" })
      .then(r => {
        if (!live) return;
        const result = r as unknown as { columns?: string[]; rows?: unknown[][]; total_rows?: number; truncated?: boolean };
        const at = result.columns?.indexOf("worst_pips") ?? -1;
        setState({ from, to, total: result.total_rows, truncated: result.truncated, worst: at < 0 ? undefined : (result.rows ?? []).map(row => typeof row[at] === "number" ? row[at] as number : null) });
      }, e => { if (live) setState({ from, to, error: e instanceof Error ? e.message : String(e) }); });
    return () => { live = false; };
  }, [pair, binding.strategy.id, binding.strategy.version, wanted]);
  return state;
}

/** The facts under the guard stop: what the trial's trades went through, and how many of them reached the width typed. */
function AdverseNote({ pair, binding, guard }: { pair: string; binding: FxWatchRow; guard: string }) {
  useLang();
  const read = useAdverse(pair, binding, true);
  if (!read) return <p className="muted">{t("fxam.adverse.reading")}</p>;
  if (read.error) return <p className="muted">{t("fxam.adverse.error", { error: read.error })}</p>;
  if (!read.worst) return null;
  const typed = guard.trim() ? Number(guard.trim()) : undefined;
  const facts = adverseOf(read.worst, typed);
  const period = t("fxam.adverse.period", { from: read.from, to: read.to });
  if (!facts) return <p className="muted">{t("fxam.adverse.none", { period })}</p>;
  const count = read.truncated ? t("fxam.adverse.countCut", { n: num(facts.n), total: num(Number(read.total)) })
    : plural(facts.n, { one: t("fxam.adverse.count.one", { n: num(facts.n) }), other: t("fxam.adverse.count.other", { n: num(facts.n) }) });
  return <div className="fx-auto-adverse" aria-label={t("fxam.adverse.aria")}>
    <p className="muted">{t("fxam.adverse.facts", { period, count, most: pipsText(facts.most), tenth: pipsText(facts.tenth), half: pipsText(facts.half) })}</p>
    {facts.reached && <p className="muted">{t("fxam.adverse.reached", { pips: guard.trim(), count: num(facts.reached.count), share: (facts.reached.share * 100).toFixed(1) })}</p>}
  </div>;
}

/**
 * The cell of a binding's mark: 自動 with its terms and a button to take it off, or a button to put it on (a dialog of the terms).
 * Elsewhere than this machine, the mark is shown and nothing can be pressed.
 */
export function AutoCell({ pair, binding, name, busy, done, failed, outsideOf }: {
  pair: string; binding: FxWatchRow; name: string; busy: boolean; /** The positions of the pair the record does not have, by account (what is said after a mark is taken off is about the account it was for). */ outsideOf?: (account: string) => HeldOutside;
  done: (w: FxWatched) => void; failed: (message: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const [sending, setSending] = useState(false);
  const [taken, setTaken] = useState(false);
  useLang();
  const auto = binding.auto ?? undefined;
  // The account the mark was for, kept after it is off: what is said of the ledger is about that account.
  const [wasFor, setWasFor] = useState<string>();
  const account = auto?.account ?? wasFor;
  const ledger = useAutoLedger(account ? [account] : []);
  const off = async () => {
    setSending(true);
    try { setWasFor(auto?.account); done(await fxViewApi.mark(pair, binding.strategy.id, null)); setTaken(true); } catch (e) { failed(e instanceof Error ? e.message : String(e)); }
    setSending(false);
  };
  return <>
    {auto ? <span>{autoText(auto)}</span> : <span className="muted">{t("fxam.signalOnly")}</span>}
    {auto
      ? <button type="button" className="link-button" disabled={busy || sending} aria-label={t("fxam.takeOffAria", { name })} onClick={off}>{t("fxam.takeOff")}</button>
      : <button ref={opener} type="button" className="link-button" disabled={busy || sending} aria-label={t("fxam.makeAutoAria", { name })} onClick={() => setOpen(true)}>{t("fxam.makeAuto")}</button>}
    {taken && !auto && <small className="muted" role="status">{t("fxam.taken")}{unmarkFacts(ledger, false, outsideSaid(outsideOf && account ? [outsideOf(account)] : [], "unknown"))}</small>}
    {open && <MarkDialog pair={pair} binding={binding} name={name} opener={opener.current} close={() => setOpen(false)}
      done={w => { setOpen(false); setTaken(false); done(w); }} />}
  </>;
}

/** The terms of a new mark, with the facts of a rule without a stop said where they cannot be missed. */
function MarkDialog({ pair, binding, name, opener, close, done }: {
  pair: string; binding: FxWatchRow; name: string; opener: HTMLElement | null; close: () => void; done: (w: FxWatched) => void;
}) {
  const [accounts, setAccounts] = useState<{ id: string; name: string }[]>();
  const [account, setAccount] = useState("");
  const [size, setSize] = useState("");
  const [cross, setCross] = useState("0.3");
  const [guard, setGuard] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  useLang();
  useEffect(() => {
    let live = true;
    // The made-up pair marks for its made-up account alone; a real pair for the real gmo-fx accounts alone (runtime.md 1.6.2).
    (pair === MADE_UP_PAIR ? madeUpAccount().then(a => a ? [a] : [])
      : accountApi.list().then(r => (Array.isArray(r?.accounts) ? r.accounts : []).filter(isBound).filter(a => a.provider === "gmo-fx" && a.stage >= 2)
        .map(a => ({ id: a.account_id, name: a.name })))).then(mine => {
      if (!live) return;
      setAccounts(mine); setAccount(a => a || mine[0]?.id || "");
    }, () => { if (live) setAccounts([]); });
    return () => { live = false; };
  }, []);
  const noStop = binding.has_stop_loss === false;
  const crossEmpty = cross.trim() === "";
  const send = async () => {
    setSending(true);
    try {
      done(await fxViewApi.mark(pair, binding.strategy.id, {
        account, size: size.trim(), cross_pips: cross.trim(),
        ...(guard.trim() ? { guard_stop_pips: guard.trim() } : { guard_stop_pips: null }),
      }));
    } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    setSending(false);
  };
  return <Modal title={t("fxam.title", { name })} close={close} opener={opener}>
    <p>{t("fxam.intro", { name, id: binding.strategy.id, version: binding.strategy.version })}</p>
    {pair === MADE_UP_PAIR && <p className="fx-made-up-fill" role="note">{t("fxam.madeUp")}</p>}
    {noStop && <div className="fx-auto-nostop" role="note">
      <strong>{t("fxam.noStop.title")}</strong>
      <p>{t("fxam.noStop.body")}</p>
    </div>}
    {binding.has_stop_loss === null && <p className="muted">{t("fxam.stopUnknown")}</p>}
    <div className="setup-form">
      <label>{t("fxam.account")}<select value={account} onChange={e => setAccount(e.target.value)} disabled={!accounts?.length}>
        {accounts?.length ? accounts.map(a => <option key={a.id} value={a.id}>{a.name}（{a.id}）</option>) : <option value="">{accounts ? t("fxam.noAccount") : t("fxam.reading")}</option>}
      </select></label>
      <label>{t("fxam.size")}<input inputMode="numeric" value={size} placeholder={t("fxam.sizeExample")} onChange={e => setSize(e.target.value)} /></label>
      <label>{t("fxam.cross")}<input inputMode="decimal" value={cross} aria-invalid={crossEmpty || undefined} onChange={e => setCross(e.target.value)} />{crossEmpty && <span className="fx-order-problem" role="alert">{t("fxam.crossEmpty")}</span>}</label>
      <label>{t("fxam.guard")}<input inputMode="decimal" value={guard} placeholder={binding.has_stop_loss ? t("fxam.guardUnused") : t("fxam.guardEmpty")} onChange={e => setGuard(e.target.value)} /></label>
    </div>
    {binding.has_stop_loss !== true && <AdverseNote pair={pair} binding={binding} guard={guard} />}
    <details className="fx-view-note"><summary>{t("fxam.diff.title")}</summary>
      <p className="muted">{t("fxam.diff.body")}</p>
    </details>
    {error && <p role="alert">{error}</p>}
    <div className="setup-actions">
      <button className="secondary" onClick={close}>{t("fxam.cancel")}</button>
      <button disabled={sending || !account || !size.trim() || crossEmpty} onClick={send}>{t("fxam.makeAuto")}</button>
    </div>
  </Modal>;
}
