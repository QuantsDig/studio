import { createContext, useContext, useEffect, useMemo, useState } from "react";
import { fxViewApi, strategyApi, type FxExitUnsettled, type FxStanding, type FxWatchRow } from "./api";
import { t, useLang } from "./i18n";
import { ago, jstText } from "./fxViewLogic";
import { skipsOf, type SkipFact } from "./FxSkips";

/** An entry whose result is not known (stands UNSETTLED), as the screen says it. */
export type Unsettled = {
  account: string; pair: string; strategy: { id: string; version: number };
  /** true: a position that may be this entry's fill is at the broker and in no line of the ledger; false: none was found; null: not read yet or unreadable. */
  heldUnlisted: boolean | null; checkedAt: number | null; sentAt: number | null;
  /** The last look could not read the positions (a Service that says so: `positions_unread`); `unreadSince` is when the first such look was (UTC ms), when it says. */
  unread: boolean; unreadSince: number | null;
};

/**
 * A close of an automatic entry whose result is not known, or that was stopped, as the screen says it (the field `exit_unsettled` of a row of
 * `standing`). A Service without the field says nothing; a fact that is gone is `null` and is gone here too.
 */
export type ExitFact = {
  account: string; pair: string; strategy: { id: string; version: number };
  /** `OTHER`: a kind this screen does not know (a newer Service); it is said as a close to check, with nothing more claimed. */
  kind: "CLOSE_UNKNOWN" | "PART_UNKNOWN" | "OVER_SIZE" | "OTHER";
  /** When the close was sent (UTC ms), for the two that are not known; null otherwise or when not given. */
  since: number | null;
  /** The stop's state, as the Service says it; undefined for a value this screen does not know (nothing is said of the stop then). */
  stop: FxExitUnsettled["stop"] | undefined;
  /** The size the rule wanted and the size of the position as the ledger counts it (OVER_SIZE only; not the broker's own count). */
  wanted: string | null; held: string | null;
  /**
   * PART_UNKNOWN (and CLOSE_UNKNOWN): `stop_size`, the size the stop put again covers (null: none was put again), and `position_size`, the size of the
   * position as the last look read it (null: not read yet). undefined: the Service gives no such field. Sizes are said only when both are known.
   */
  stopSize: number | null | undefined; positionSize: number | null | undefined;
};
const EXIT_KINDS = ["CLOSE_UNKNOWN", "PART_UNKNOWN", "OVER_SIZE"];
const STOPS = ["RESTING", "MISSING", "NOT_PLACEABLE", "NONE", "UNVERIFIED"];
/** The stop states that say there is no stop on the position, or that it cannot be told: said strongly, and over the screen. */
export const stopMissing = (stop: ExitFact["stop"]) => stop === "MISSING" || stop === "NOT_PLACEABLE" || stop === "UNVERIFIED";
/**
 * A stop put again for the size a partial close should leave, while that close is not known: it rests (RESTING) but covers less than the
 * position unless the close went through. Said when the size it covers is smaller than the position last read; when the position was not read
 * the same fact is said without a size; when no stop was put again, or the stop covers the position, nothing is said.
 */
export const stopShort = (e: ExitFact) => e.kind === "PART_UNKNOWN" && e.stop === "RESTING" && typeof e.stopSize === "number"
  && (typeof e.positionSize !== "number" || e.stopSize < e.positionSize);
/** The closes that leave the position without a stop on all of it, or with none that can be told: said strongly, and over the screen. */
export const bareOf = (e: ExitFact) => stopMissing(e.stop) || stopShort(e);
/** A size the Service gives as a number or as the text of one; null when it is neither. */
const sizeOf = (x: unknown): number | null => { const n = typeof x === "number" ? x : typeof x === "string" && x.trim() !== "" ? Number(x) : NaN; return Number.isFinite(n) && n >= 0 ? n : null; };
// The two fields of a stop put again for less than the position (as the Service names them).
const STOP_SIZE = "stop_size", POSITION_SIZE = "position_size";

/** The closes to say, from the rows read: a row with `exit_unsettled` null or absent (an older Service) says nothing; a kind not known here is said as a close to check (`OTHER`), never guessed. */
export function exitUnsettledOf(account: string, standing: FxStanding[] | undefined): ExitFact[] {
  return (standing ?? []).flatMap(s => {
    const e = s.exit_unsettled;
    if (!e || typeof e !== "object") return [];
    const known = EXIT_KINDS.includes(e.kind);
    return [{
      account, pair: s.pair, strategy: s.strategy, kind: known ? e.kind : "OTHER",
      since: known && e.kind !== "OVER_SIZE" && typeof e.since === "number" ? e.since : null,
      stop: STOPS.includes(e.stop) ? e.stop : undefined,
      wanted: e.kind === "OVER_SIZE" && typeof e.wanted === "string" ? e.wanted : null, held: e.kind === "OVER_SIZE" && typeof e.held === "string" ? e.held : null,
      stopSize: e.kind === "PART_UNKNOWN" && STOP_SIZE in e ? sizeOf((e as Record<string, unknown>)[STOP_SIZE]) : undefined,
      positionSize: e.kind === "PART_UNKNOWN" && POSITION_SIZE in e ? sizeOf((e as Record<string, unknown>)[POSITION_SIZE]) : undefined,
    }];
  });
}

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

/** What the rows of the accounts say: the entries whose result is not known, and the closes that are not known or were stopped. */
export type UnsettledFacts = { entries: Unsettled[]; exits: ExitFact[]; skips: SkipFact[] };

/**
 * The unsettled entries and closes of every account some binding is marked for, read again every 20 s while the page is in view. A read that fails keeps
 * what was read before (a warning is not taken away by a read that did not come).
 */
export function useUnsettledFacts(watch: Record<string, FxWatchRow[]>): UnsettledFacts {
  const key = useMemo(() => [...new Set(Object.values(watch).flat().flatMap(b => b.auto ? [b.auto.account] : []))].sort().join("\n"), [watch]);
  const [by, setBy] = useState<Record<string, UnsettledFacts>>({});
  useEffect(() => {
    const accounts = key === "" ? [] : key.split("\n");
    setBy(was => Object.fromEntries(Object.entries(was).filter(([a]) => accounts.includes(a))));
    if (accounts.length === 0) return;
    const ask = new AbortController();
    const read = () => {
      if (document.visibilityState === "hidden") return;
      for (const account of accounts) fxViewApi.auto(account, ask.signal).then(r => setBy(was => ({ ...was, [account]: { entries: unsettledOf(account, r.standing), exits: exitUnsettledOf(account, r.standing), skips: skipsOf(account, r) } })), () => {});
    };
    read();
    const every = setInterval(read, EVERY_MS);
    return () => { ask.abort(); clearInterval(every); };
  }, [key]);
  return useMemo(() => ({ entries: Object.values(by).flatMap(f => f.entries), exits: Object.values(by).flatMap(f => f.exits), skips: Object.values(by).flatMap(f => f.skips) }), [by]);
}
/** The entries alone (the older shape of the hook). */
export function useUnsettled(watch: Record<string, FxWatchRow[]>): Unsettled[] { return useUnsettledFacts(watch).entries; }

export const UnsettledContext = createContext<Unsettled[]>([]);
export const useUnsettledList = () => useContext(UnsettledContext);
export const ExitUnsettledContext = createContext<ExitFact[]>([]);
export const useExitUnsettledList = () => useContext(ExitUnsettledContext);

/** What is known of the entry, and what the person does: no word of judgement. */
export function unsettledText(u: Unsettled, now: number): string {
  const body = u.unread ? (u.unreadSince !== null ? t("fxu.unread.since", { ago: ago(now - u.unreadSince) }) : t("fxu.unread"))
    : u.heldUnlisted === true ? t("fxu.true") : u.heldUnlisted === false ? t("fxu.false") : t("fxu.null");
  const sent = u.sentAt !== null ? t("fxu.sent", { ago: ago(now - u.sentAt) }) : "";
  const checked = u.checkedAt !== null ? t("fxu.checked", { at: jstText(u.checkedAt, false) }) : "";
  return [body, sent, checked].filter(x => x !== "").join(t("fxu.join"));
}

/** What is known of a close, and what the person does: the close itself, then the stop's state; no word of judgement. */
export function exitText(e: ExitFact, now: number): string {
  const what = e.kind === "CLOSE_UNKNOWN" ? t("fxu.exit.close") : e.kind === "PART_UNKNOWN" ? t("fxu.exit.part") : e.kind === "OTHER" ? t("fxu.exit.other")
    : e.wanted !== null && e.held !== null ? t("fxu.exit.over.n", { wanted: e.wanted, held: e.held }) : t("fxu.exit.over");
  const sent = e.since !== null ? t("fxu.exit.sent", { ago: ago(now - e.since) }) : "";
  const stop = e.stop === "MISSING" ? t("fxu.exit.stop.missing") : e.stop === "NOT_PLACEABLE" ? t("fxu.exit.stop.notPlaceable") : e.stop === "UNVERIFIED" ? t("fxu.exit.stop.unverified")
    : stopShort(e) ? (typeof e.positionSize === "number" ? t("fxu.exit.stop.short", { n: e.stopSize ?? 0 }) : t("fxu.exit.stop.shortNoN")) : "";
  return [what, sent, stop, t("fxu.exit.check")].filter(x => x !== "").join(t("fxu.join"));
}

/** The closes to say for a binding: of the rows of its pair and Strategy, those that leave no stop (or none that can be told) first. */
export function exitsFor(list: ExitFact[], pair: string, id: string): ExitFact[] {
  return list.filter(e => e.pair === pair && e.strategy.id === id).sort((a, b) => Number(bareOf(b)) - Number(bareOf(a)));
}

/** The note under a binding's row of a close (a row of its own, as the entry's note is). */
export function ExitRow({ exits, columns }: { exits: ExitFact[]; columns: number }) {
  useLang();
  if (exits.length === 0) return null;
  return <tr className="fx-unsettled-row"><td colSpan={columns}>
    {exits.map((e, i) => <p key={i} className={`fx-unsettled-note${bareOf(e) ? " fx-unsettled-note-held" : ""}`} role="note" data-exit-kind={e.kind} data-exit-stop={e.stop ?? ""}>{exitText(e, Date.now())}</p>)}
  </td></tr>;
}

/** The note under a binding's row of the table of bindings (a row of its own, so that the words wrap inside the screen's width). */
export function UnsettledRow({ unsettled, columns }: { unsettled: Unsettled; columns: number }) {
  useLang();
  return <tr className="fx-unsettled-row"><td colSpan={columns}>
    <p className={`fx-unsettled-note${unsettled.heldUnlisted === true || unsettled.unread ? " fx-unsettled-note-held" : ""}`} role="note" data-held-unlisted={String(unsettled.heldUnlisted)} data-positions-unread={String(unsettled.unread)}>{unsettledText(unsettled, Date.now())}</p>
  </td></tr>;
}

/**
 * Lines over the screen: one for the entries with a position the ledger does not hold (held_unlisted true), one for the entries whose positions
 * have been unreadable for 10 minutes or more (before that, the row says it alone), and one for the closes that leave no stop on the position (or none that can be told). They have no button to close them; they go when the fact goes.
 */
export function UnsettledBand({ pairText }: { pairText: (pair: string) => string }) {
  useLang();
  const all = useUnsettledList();
  const now = Date.now();
  const held = all.filter(u => u.heldUnlisted === true);
  const unread = all.filter(u => u.unread && u.unreadSince !== null && now - u.unreadSince >= UNREAD_BAND_MS);
  // A close with no stop on the position (or none that can be told): said over the screen at once, as the position is bare.
  const bare = useExitUnsettledList().filter(bareOf);
  const [names, setNames] = useState<Map<string, string>>(new Map());
  const need = held.length + unread.length + bare.length > 0;
  useEffect(() => {
    if (!need) return;
    let live = true;
    strategyApi.list().then(r => { if (live) setNames(new Map(r.strategies.flatMap(s => { const v = s.versions.at(-1); return v ? [[s.strategy_id, v.name] as const] : []; }))); }, () => {});
    return () => { live = false; };
  }, [need]);
  if (!need) return null;
  const itemsOf = (list: { pair: string; strategy: { id: string; version: number } }[]) => {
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
    {bare.length > 0 && <p className="fx-unsettled-band" role="alert" data-exit-stop="missing">{t("fxu.band.exit", { list: itemsOf(bare) })}</p>}
  </>;
}
