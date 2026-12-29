import { getLang } from "./index";

/**
 * How numbers and times are written, by the language of the screen (旧番号 1449): the one place the screen asks, instead of `toLocaleString()`
 * at each place (which followed the browser's own setting, not the screen's). Times of the markets are Japan time on both languages
 * (jstText in fxViewLogic.ts writes the same digits for both).
 */
export const localeOf = (): string => getLang() === "en" ? "en-US" : "ja-JP";

/** A number as the screen writes it (grouping and the point of the language). */
/** The formatters made so far, by language and options: making one costs more than using it, and a screen writes thousands of numbers (a table of an overview, the labels of a chart's axis) at each draw. */
const numberFormats = new Map<string, Intl.NumberFormat>();
export const num = (n: number, options?: Intl.NumberFormatOptions): string => {
  const locale = localeOf();
  const key = options ? `${locale}|${JSON.stringify(options)}` : locale;
  let format = numberFormats.get(key);
  if (!format) { format = new Intl.NumberFormat(locale, options); numberFormats.set(key, format); }
  return format.format(n);
};

/** A time (UTC ms) in Japan time, in the language's order: `2026/12/27 21:30` (ja) or `12/27/2026, 21:30` (en). */
export const dateTime = (ms: number, options: Intl.DateTimeFormatOptions = { year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false }): string =>
  new Date(ms).toLocaleString(localeOf(), { timeZone: "Asia/Tokyo", ...options });
