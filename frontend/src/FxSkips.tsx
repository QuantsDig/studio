import { type FxAutoBook } from "./api";
import { keyOf, t, useLang, type MessageKey } from "./i18n";
import { jstText } from "./fxViewLogic";

/** A signal the automatic orders passed over, with what the Service wrote down as the reason (`GET /api/fx/auto`, `skips` joined to `signals`). */
export type SkipFact = { account: string; at: number; pair: string; strategy: { id: string; version: number }; side: "BUY" | "SELL"; reason: string; day: string };

/** The skips of the day the answer is for, latest first; a skip whose signal is not in the answer is left out (its pair and Strategy are not known). */
export function skipsOf(account: string, book: FxAutoBook): SkipFact[] {
  const signals = new Map((book.signals ?? []).map(s => [s.id, s]));
  return (book.skips ?? []).flatMap(k => {
    const s = signals.get(k.id);
    return s ? [{ account, at: k.at, pair: s.pair, strategy: s.strategy, side: s.side, reason: k.reason, day: book.day ?? "" }] : [];
  }).sort((a, b) => b.at - a.at);
}

/** What each reason of a skip says happened. A reason that is not here is shown with its word. */
export const WHY: Record<string, MessageKey> = {
  MARKET_CLOSED: keyOf("fxsk.r.marketClosed"), SEEN_LATE: keyOf("fxsk.r.seenLate"), BEFORE_START_LONG_AGO: keyOf("fxsk.r.beforeStartLongAgo"), BEFORE_START_FILLS_PARTIAL: keyOf("fxsk.r.beforeStartFillsPartial"),
  LEDGER_BEHIND: keyOf("fxsk.r.ledgerBehind"), LEDGER_CHECK_UNREAD: keyOf("fxsk.r.ledgerCheckUnread"),
  HELD: keyOf("fxsk.r.held"), STAGE: keyOf("fxsk.r.stage"), LATE: keyOf("fxsk.r.late"), NO_RATE: keyOf("fxsk.r.noRate"),
  RATE_OLD: keyOf("fxsk.r.rateOld"), SPREAD_WIDE: keyOf("fxsk.r.spreadWide"), UNMARKED: keyOf("fxsk.r.unmarked"),
  SERIES_NOT_HELD: keyOf("fxsk.r.seriesNotHeld"), ORDER_UNSETTLED: keyOf("fxsk.r.orderUnsettled"), HEDGE: keyOf("fxsk.r.hedge"),
  STOP_TOO_CLOSE: keyOf("fxsk.r.stopTooClose"), TAKE_TOO_CLOSE: keyOf("fxsk.r.takeTooClose"), TAKE_WITHOUT_STOP: keyOf("fxsk.r.takeWithoutStop"),
  INVALID_MARK: keyOf("fxsk.r.invalidMark"), UNIT: keyOf("fxsk.r.unit"), PRICE_STEP: keyOf("fxsk.r.priceStep"), BROKER_LEVEL: keyOf("fxsk.r.brokerLevel"),
  CLOSE_UNSETTLED: keyOf("fxsk.r.closeUnsettled"), NO_LOT: keyOf("fxsk.r.noLot"), OVER_SIZE: keyOf("fxsk.r.overSize"),
};
const SIDE: Record<"BUY" | "SELL", MessageKey> = { BUY: keyOf("fxsk.side.buy"), SELL: keyOf("fxsk.side.sell") };
export const SKIPS_SHOWN = 3;

/** The sentence of a reason: what happened, in the words above; a reason the screen has no sentence for is shown by its word. */
export function skipWhy(reason: string): string {
  const key = WHY[reason];
  return key ? t(key) : t("fxsk.other", { code: reason });
}

/** The signals the automatic orders passed over today (the latest 3), each with the reason said in a sentence. Nothing is shown when there is none. */
export function SkipsList({ skips, pairText }: { skips: SkipFact[]; pairText: (pair: string) => string }) {
  useLang();
  if (skips.length === 0) return null;
  const sorted = [...skips].sort((a, b) => b.at - a.at);
  return <section className="fx-skips" aria-label={t("fxsk.head", { day: sorted[0]?.day ?? "", n: skips.length })}>
    <p className="muted">{t("fxsk.head", { day: sorted[0]?.day ?? "", n: skips.length })}</p>
    <ul>
      {sorted.slice(0, SKIPS_SHOWN).map((k, i) => <li key={`${k.account}-${k.at}-${i}`}>{t("fxsk.row", {
        time: jstText(k.at, true, false), pair: pairText(k.pair), strategy: t("fxu.band.id", { id: k.strategy.id, version: k.strategy.version }), side: t(SIDE[k.side]), why: skipWhy(k.reason),
      })}</li>)}
    </ul>
    {skips.length > SKIPS_SHOWN && <p className="muted">{t("fxsk.more", { n: skips.length - SKIPS_SHOWN })}</p>}
  </section>;
}
