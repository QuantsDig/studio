// The trades of a crypto symbol on screen, pushed by the Service (`GET /api/crypto/stream`, SSE: crypto_push.rs), as the
// currency rates are (fxStream.ts). What is held is the trades themselves (the source states the prices of the trades and no
// BID or ASK), from which the page makes its price now, its list of trades and its bars after the last one read.
import type { CryptoTrade, FxLive, FxLiveBar, FxQuote } from "./api";

/** The trades kept on this page for the forming bars (the newest). */
export const RECENT_KEPT = 5000;
/** The trades listed (the newest). */
export const TAPE = 30;

/** How the trades come: pushed, read every second, or not yet. */
export type TradeWay = "push" | "poll" | "none";

/** The minutes kept that are made of the trades seen (a day). */
export const MINUTES_KEPT = 1440;
const MINUTE = 60_000;

/**
 * What is held of one symbol's trades. `seq` is the number of the newest trade applied (the Service's count, from 1: never applied twice).
 * `minutes`: the minutes made of the trades applied, kept past `seen` (each minute's prices and its trade count, a minute with no trade has
 * none), from `origin` (the time of the earliest trade of the run that began them: what comes before it is read once, `mergeBefore`).
 */
export type Held = { seen: FxQuote[]; tape: CryptoTrade[]; writing?: boolean; seq: number; minutes?: FxLiveBar[]; origin?: number };
export const emptyHeld: Held = { seen: [], tape: [], seq: 0 };

const quotesOf = (symbol: string, trades: CryptoTrade[]): FxQuote[] => trades.map(([t, , price]) => ({ pair: symbol, bid: price, ask: price, t }));
// In the order of their own time (a trade may come a little after a later one); the order received is kept among equals (a stable sort).
const byTime = (seen: FxQuote[]) => seen.sort((a, b) => a.t - b.t);

/**
 * `trades` added to `minutes` (a new array; the minute each belongs to is made new where a trade joins it, so a drawn one is not changed
 * under the chart). The open of a minute is its earliest trade by time and the close its latest, the one received later among equals
 * (as the Service makes them from its files, tick_bars.rs); a trade of a minute already past (one received late) joins that minute. A minute
 * holds a trade seen by this page only; `gap` is whether it may lack trades (the trades before it were read from the files).
 */
export function addTrades(minutes: FxLiveBar[], trades: CryptoTrade[], gap = false): FxLiveBar[] {
  if (trades.length === 0) return minutes;
  const out = minutes.slice();
  for (const [t, , price] of trades) {
    const at = Math.floor(t / MINUTE) * MINUTE;
    let i = out.length;
    while (i > 0 && out[i - 1].t > at) i--;
    const was = i > 0 && out[i - 1].t === at ? out[i - 1] : undefined;
    if (!was) { out.splice(i, 0, { t: at, bid: [price, price, price, price], ask: [price, price, price, price], ticks: 1, first: t, last: t, gap }); continue; }
    const p = was.bid;
    out[i - 1] = {
      ...was, ticks: was.ticks + 1,
      bid: [t < was.first ? price : p[0], Math.max(p[1], price), Math.min(p[2], price), t >= was.last ? price : p[3]],
      ask: [t < was.first ? price : p[0], Math.max(p[1], price), Math.min(p[2], price), t >= was.last ? price : p[3]],
      first: Math.min(was.first, t), last: Math.max(was.last, t),
    };
  }
  return out.length > MINUTES_KEPT ? out.slice(out.length - MINUTES_KEPT) : out;
}

/**
 * The minutes the Service made of the trades before `origin` (`GET /api/crypto/live/<symbol>/<origin>`) put under the minutes of this
 * page, which are made of the trades from it on: no trade is in both, so a minute `origin` cuts is the two joined (the open of the first, the close
 * of the second) and every minute made of the files' trades may lack one (`gap`).
 */
export function mergeBefore(minutes: FxLiveBar[], before: FxLiveBar[]): FxLiveBar[] {
  const out = new Map<number, FxLiveBar>();
  for (const m of before) out.set(m.t, { ...m, gap: true });
  for (const m of minutes) {
    const b = out.get(m.t);
    if (!b) { out.set(m.t, m); continue; }
    const pick = (a: number[], c: number[]) => [a[0], Math.max(a[1], c[1]), Math.min(a[2], c[2]), m.last >= b.last ? c[3] : a[3]];
    out.set(m.t, { ...m, bid: pick(b.bid, m.bid) as FxLiveBar["bid"], ask: pick(b.ask, m.ask) as FxLiveBar["ask"], ticks: b.ticks + m.ticks, first: Math.min(b.first, m.first), last: Math.max(b.last, m.last), gap: true });
  }
  const all = [...out.values()].sort((a, b) => a.t - b.t);
  return all.length > MINUTES_KEPT ? all.slice(all.length - MINUTES_KEPT) : all;
}

/**
 * The minutes as the chart's live minutes (`GET /api/fx/live/<pair>`'s shape): the one holding the newest trade seen is the one being
 * made, the rest finished. None when no minute is held.
 */
export function liveOf(symbol: string, minutes: FxLiveBar[] | undefined, seen: FxQuote[]): FxLive | undefined {
  if (!minutes || minutes.length === 0) return undefined;
  const newest = minutes[minutes.length - 1], last = seen.at(-1);
  const asOf = Math.max(newest.last, last?.t ?? -Infinity);
  const making = Math.floor(asOf / MINUTE) * MINUTE === newest.t;
  return {
    pair: symbol, provider: null, current: making ? newest : null, bars: making ? minutes.slice(0, -1) : minutes,
    last: { bid: newest.bid[3], ask: newest.ask[3], t: newest.last, received: newest.last }, as_of: asOf,
  };
}

const originOf = (trades: CryptoTrade[]) => trades.reduce((a, [t]) => Math.min(a, t), Infinity);
const asTrades = (v: unknown): CryptoTrade[] => Array.isArray(v) ? v.filter((r): r is CryptoTrade => Array.isArray(r) && r.length >= 4 && Number.isFinite(r[0]) && Number.isFinite(r[2])) : [];

/**
 * One pushed event applied to what is held of `symbol`: `snapshot` replaces everything (what is held is the Service's newest trades:
 * so a stream that came back repeats nothing and, within its memory, misses nothing), `trades` adds the trades after those held, `writing`
 * (false) is the writing down stopped (nothing is shown). An event of another symbol, one with no number past `seq`, and odd data change nothing.
 */
export function applyPush(held: Held, symbol: string, type: string, data: unknown): Held {
  const d = data as { symbol?: string; seq?: number; writing?: boolean; trades?: unknown };
  if (!d || d.symbol !== symbol) return held;
  if (type === "writing") return d.writing === false ? { seen: [], tape: [], writing: false, seq: held.seq } : held;
  if (type === "snapshot") {
    if (d.writing === false) return { seen: [], tape: [], writing: false, seq: Number(d.seq) || 0 };
    const trades = asTrades(d.trades), seq = Number(d.seq) || 0;
    const base = { seen: byTime(quotesOf(symbol, trades)).slice(-RECENT_KEPT), tape: trades.slice(-TAPE).reverse(), writing: true, seq };
    // The same Service and no trade missed between (the snapshot reaches back to a number the page has applied): the minutes go on, and only the
    // trades past the last applied join them. Otherwise (the first snapshot, the Service started again, or trades lost past what it keeps) the minutes
    // begin again from this snapshot, and what is before it is read once (the first minute of it may lack trades until then: `gap`).
    const first = seq - trades.length;
    if (held.minutes && held.minutes.length > 0 && held.origin !== undefined && seq >= held.seq && first <= held.seq) {
      return { ...base, minutes: addTrades(held.minutes, trades.slice(Math.max(0, held.seq - first))), origin: held.origin };
    }
    const origin = originOf(trades);
    const minutes = addTrades([], trades);
    if (minutes.length > 0) minutes[0] = { ...minutes[0], gap: true };
    return { ...base, minutes, origin: Number.isFinite(origin) ? origin : undefined };
  }
  if (type === "trades") {
    if (typeof d.seq !== "number" || d.seq <= held.seq) return held;
    const trades = asTrades(d.trades);
    if (trades.length === 0) return { ...held, seq: d.seq };
    const seen = byTime([...held.seen, ...quotesOf(symbol, trades)]);
    const origin = held.origin ?? originOf(trades);
    return {
      seen: seen.length > RECENT_KEPT ? seen.slice(-RECENT_KEPT) : seen, tape: [...trades].reverse().concat(held.tape).slice(0, TAPE), writing: true, seq: d.seq,
      minutes: addTrades(held.minutes ?? [], trades, held.minutes === undefined), origin: Number.isFinite(origin) ? origin : undefined,
    };
  }
  return held;
}
