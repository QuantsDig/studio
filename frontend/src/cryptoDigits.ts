import { useMemo } from "react";

/**
 * The decimals a crypto symbol's prices are written with on the screen. The Service gives every crypto symbol a pip of 1 yen
 * (`pip_size: 1`), and the chart drew every price in whole yen: a symbol that trades to three decimals (XRP/JPY) had its
 * prices rounded there (123.451 and 123.452 both read 123; the bars given to the AI, 123.5). The decimals are read from the
 * prices themselves (the most any price seen needs, at most MOST), and kept for the symbol while the page is open, so every
 * chart of the symbol (large, upper frame, small) and its list of trades write the same number of them and the labels do not
 * change as the view is moved. Only what is written changes: the values read are not rounded.
 */
const MOST = 8;
const seen = new Map<string, number>();

/**
 * The decimals `v` needs to be written as it is (its shortest form): 123.451 → 3, 15000100 → 0. The end of a float made by a sum
 * (123.45100000000001, 0.1 + 0.2) is cut first (12 significant digits: more than any price needs), so one such value does not
 * raise the decimals kept for the symbol until the page is closed.
 */
export function decimalsOf(v: number): number {
  if (!Number.isFinite(v)) return 0;
  v = Number(v.toPrecision(12));
  if (Number.isInteger(v)) return 0;
  const s = String(Math.abs(v)), at = s.indexOf("e");
  const mantissa = at < 0 ? s : s.slice(0, at), dot = mantissa.indexOf(".");
  const own = dot < 0 ? 0 : mantissa.length - dot - 1;
  return Math.min(MOST, Math.max(0, own - (at < 0 ? 0 : Number(s.slice(at + 1)))));
}

/** The decimals kept for a symbol (0 until a price with decimals was seen). */
export const digitsKept = (symbol: string): number => seen.get(symbol) ?? 0;

/** Takes the prices in (the most decimals among them is kept for the symbol, never lowered) and gives the decimals to write. */
export function priceDigits(symbol: string, prices: Iterable<number | undefined>): number {
  let most = seen.get(symbol) ?? 0;
  for (const v of prices) if (v !== undefined) most = Math.max(most, decimalsOf(v));
  seen.set(symbol, most);
  return most;
}

export const resetPriceDigits = () => seen.clear();

/** A price written with `digits` decimals (thousands separated, as a crypto price is). */
export const priceText = (v: number, digits: number): string => v.toLocaleString("en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits });

const TAIL = 120;
type Columns = { bid: number[][]; ask: number[][] } | undefined;

/** The decimals of a symbol for a chart: from the newest bars it holds and the other prices given (quotes, trades), joined with what was seen before. */
export function useSymbolDigits(symbol: string, kept: Columns, version: number, more: (number | undefined)[] = []): number {
  const own = useMemo(() => {
    const prices: number[] = [];
    if (kept) for (const side of [kept.bid, kept.ask]) for (const column of side) for (let i = Math.max(0, column.length - TAIL); i < column.length; i++) prices.push(column[i]);
    return priceDigits(symbol, prices);
    // `version` changes when the bars change in place.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [symbol, kept, version]);
  return Math.max(own, priceDigits(symbol, more), digitsKept(symbol));
}
