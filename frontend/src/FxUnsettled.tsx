import { createContext, useContext, useEffect, useMemo, useState } from "react";
import { fxViewApi, strategyApi, type FxStanding, type FxWatchRow } from "./api";
import { t, useLang } from "./i18n";
import { ago, jstText } from "./fxViewLogic";

/** An entry whose result is not known (stands UNSETTLED), as the screen says it. */
export type Unsettled = {
  account: string; pair: string; strategy: { id: string; version: number };
  /** true: a position that may be this entry's fill is at the broker and in no line of the ledger; false: none was found; null: not read yet or unreadable. */
  heldUnlisted: boolean | null; checkedAt: number | null; sentAt: number | null;
  /** The last look could not read the positions (a Service that says so: `positions_unread`); `unreadSince` is when the first such look was (UTC ms), when it says. */
  unread: boolean; unreadSince: number | null;
};

/** How long the positions may stay unread before the band over the screen says so too (the Service sends its notice at the same age). */
export const UNREAD_BAND_MS = 10 * 60_000;

/**
 * The unsettled entries of the rows read. A Service that gives no `held_unlisted` (an older one) says nothing about them: the row is left out,
 * and never taken for "false".
 */
export function unsettledOf(account: string, standing: FxStanding[] | undefined): Unsettled[] {
  return (standing ?? []).flatMap(s => s.stands === "UNSETTLED" && s.held_unlisted !== undefined ? [{
    account, pair: s.pair, strategy: s.strategy, heldUnlisted: s.held_unlisted,
    checkedAt: s.held_unlisted === null ? null : s.checked_at ?? null, sentAt: s.step?.sent_at ?? null,
    unread: s.positions_unread === true, unreadSince: s.positions_unread === true ? s.unread_since ?? null : null,
  }] : []);
}

/** The entry to say for a binding: of the entries of its pair and Strategy, the one with a position unlisted first, then the positions unreadable, then none found, then not read. */
export function unsettledFor(list: Unsettled[], pair: string, id: string): Unsettled | undefined {
  const mine = list.filter(u => u.pair === pair && u.strategy.id === id);
  return mine.find(u => u.heldUnlisted === true) ?? mine.find(u => u.unread) ?? mine.find(u => u.heldUnlisted === false) ?? mine[0];
}

const EVERY_MS = 20_000;

/**
 * The unsettled entries of every account some binding is marked for, read again every 20 s while the page is in view. A read that fails keeps
 * what was read before (a warning is not taken away by a read that did not come).
 */
export function useUnsettled(watch: Record<string, FxWatchRow[]>): Unsettled[] {
  const key = useMemo(() => [...new Set(Object.values(watch).flat().flatMap(b => b.auto ? [b.auto.account] : []))].sort().join("\n"), [watch]);
  const [by, setBy] = useState<Record<string, Unsettled[]>>({});
  useEffect(() => {
    const accounts = key === "" ? [] : key.split("\n");
    setBy(was => Object.fromEntries(Object.entries(was).filter(([a]) => accounts.includes(a))));
    if (accounts.length === 0) return;
    const ask = new AbortController();
    const read = () => {
      if (document.visibilityState === "hidden") return;
      for (const account of accounts) fxViewApi.auto(account, ask.signal).then(r => setBy(was => ({ ...was, [account]: unsettledOf(account, r.standing) })), () => {});
    };
    read();
    const every = setInterval(read, EVERY_MS);
    return () => { ask.abort(); clearInterval(every); };
  }, [key]);
  return useMemo(() => Object.values(by).flat(), [by]);
}

export const UnsettledContext = createContext<Unsettled[]>([]);
export const useUnsettledList = () => useContext(UnsettledContext);

/** What is known of the entry, and what the person does: no word of judgement. */
export function unsettledText(u: Unsettled, now: number): string {
  const body = u.unread ? (u.unreadSince !== null ? t("fxu.unread.since", { ago: ago(now - u.unreadSince) }) : t("fxu.unread"))
    : u.heldUnlisted === true ? t("fxu.true") : u.heldUnlisted === false ? t("fxu.false") : t("fxu.null");
  const sent = u.sentAt !== null ? t("fxu.sent", { ago: ago(now - u.sentAt) }) : "";
  const checked = u.checkedAt !== null ? t("fxu.checked", { at: jstText(u.checkedAt, false) }) : "";
  return [body, sent, checked].filter(x => x !== "").join(t("fxu.join"));
}

/** The note under a binding's row of the table of bindings (a row of its own, so that the words wrap inside the screen's width). */
export function UnsettledRow({ unsettled, columns }: { unsettled: Unsettled; columns: number }) {
  useLang();
  return <tr className="fx-unsettled-row"><td colSpan={columns}>
    <p className={`fx-unsettled-note${unsettled.heldUnlisted === true || unsettled.unread ? " fx-unsettled-note-held" : ""}`} role="note" data-held-unlisted={String(unsettled.heldUnlisted)} data-positions-unread={String(unsettled.unread)}>{unsettledText(unsettled, Date.now())}</p>
  </td></tr>;
}

/**
 * Lines over the screen: one for the entries with a position the ledger does not hold (held_unlisted true), and one for the entries whose positions
 * have been unreadable for 10 minutes or more (before that, the row says it alone). They have no button to close them; they go when the fact goes.
 */
export function UnsettledBand({ pairText }: { pairText: (pair: string) => string }) {
  useLang();
  const all = useUnsettledList();
  const now = Date.now();
  const held = all.filter(u => u.heldUnlisted === true);
  const unread = all.filter(u => u.unread && u.unreadSince !== null && now - u.unreadSince >= UNREAD_BAND_MS);
  const [names, setNames] = useState<Map<string, string>>(new Map());
  const need = held.length + unread.length > 0;
  useEffect(() => {
    if (!need) return;
    let live = true;
    strategyApi.list().then(r => { if (live) setNames(new Map(r.strategies.flatMap(s => { const v = s.versions.at(-1); return v ? [[s.strategy_id, v.name] as const] : []; }))); }, () => {});
    return () => { live = false; };
  }, [need]);
  if (!need) return null;
  const itemsOf = (list: Unsettled[]) => {
    const seen = new Set<string>();
    return list.flatMap(u => {
      const id = `${u.pair}\n${u.strategy.id}`;
      if (seen.has(id)) return [];
      seen.add(id);
      const name = names.get(u.strategy.id);
      return [t("fxu.band.item", { pair: pairText(u.pair), strategy: name ? t("fxs.nameVersion", { name, id: u.strategy.id, version: u.strategy.version }) : t("fxu.band.id", { id: u.strategy.id, version: u.strategy.version }) })];
    }).join(t("fxu.band.sep"));
  };
  return <>
    {held.length > 0 && <p className="fx-unsettled-band" role="alert">{t("fxu.band", { list: itemsOf(held) })}</p>}
    {unread.length > 0 && <p className="fx-unsettled-band" role="alert" data-positions-unread="true">{t("fxu.band.unread", { list: itemsOf(unread) })}</p>}
  </>;
}
