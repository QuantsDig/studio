// The hours a trial runs in (qql.md 2.11 `hours`): when it may enter (Japan time, the end not included, an end before the start
// crosses midnight) and when it closes what it holds. Written into the query only when chosen; without it a trial runs at any hour.

import { keyOf, t, type MessageKey } from "./i18n";

export type FxHours = { entry_jst?: [string, string][]; flat_jst?: string };

/** Hours on the clock of another land (`zone`), as a query written by hand or by an AI may carry; the screens here write Japan's. */
export type FxZoneHours = { zone: string; entry?: [string, string][]; flat?: string };

const ZONES: Record<string, MessageKey> = { "Europe/London": keyOf("fx.clock.london"), "America/New_York": keyOf("fx.clock.newYork") };

/** Whose clock the hours are on, in words: `日本時間`, `ロンドンの時計（夏時間あり）`. */
export const hoursClock = (h: FxHours | FxZoneHours) => "zone" in h ? t("fx.clock.dst", { name: ZONES[h.zone] ? t(ZONES[h.zone]) : h.zone }) : t("fx.clock.jst");

/** The examples on the screen (2026-12-01: the hours the spread is as usual). NZD pairs close earlier. */
export const HOURS_EXAMPLES: { key: string; label: string; hours: FxHours }[] = [
  { key: "0900-0530", label: "9:00〜翌5:30（5:30に手じまい）", hours: { entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" } },
  { key: "0900-0230", label: "9:00〜翌2:30（2:30に手じまい）", hours: { entry_jst: [["09:00", "02:30"]], flat_jst: "02:30" } },
];

/** The example for a pair (`NZD_JPY`, or an asset `gmo.fx.nzdjpy.m1`): 2:30 for NZD, else 5:30. */
export const exampleFor = (pair: string) => /nzd/i.test(pair) ? HOURS_EXAMPLES[1] : HOURS_EXAMPLES[0];

const HHMM = /^([01]?\d|2[0-3]):([0-5]\d)$/;

/** A time typed (`9:00`, `09:00`, `930`, `0930`) as `HH:MM`, or undefined. */
export function readTime(text: string): string | undefined {
  const t = text.trim().replace(/^(\d{1,2})(\d{2})$/, "$1:$2");
  const m = HHMM.exec(t);
  return m ? `${m[1].padStart(2, "0")}:${m[2]}` : undefined;
}

/** The hours typed (start, end and the time to close; the time to close may be empty), or the reason they cannot be used. */
export function readHours(start: string, end: string, flat: string): FxHours | string {
  const s = readTime(start), e = readTime(end), f = flat.trim() === "" ? undefined : readTime(flat);
  if (!s || !e) return "入りの時間帯は 9:00 のように時:分で入れます";
  if (s === e) return "入りの時間帯の始まりと終わりが同じです";
  if (flat.trim() !== "" && !f) return "手じまいの時刻は 5:30 のように時:分で入れます";
  return { entry_jst: [[s, e]], ...(f ? { flat_jst: f } : {}) };
}

const short = (t: string) => t.replace(/^0(\d)/, "$1");

/** The hours in words: `9:00〜翌5:30に建て、5:30に手じまい`. */
export function hoursText(given: FxHours | FxZoneHours): string {
  const h: FxHours = "zone" in given ? { entry_jst: given.entry, flat_jst: given.flat } : given;
  const spans = (h.entry_jst ?? []).map(([s, e]) => e <= s ? t("fx.hours.spanNext", { from: short(s), to: short(e) }) : t("fx.hours.span", { from: short(s), to: short(e) }));
  const enter = spans.length ? t("fx.hours.enter", { spans: spans.join(t("fx.hours.spanSep")) }) : t("fx.hours.enterAny");
  return h.flat_jst ? t("fx.hours.flat", { enter, time: short(h.flat_jst) }) : enter;
}
