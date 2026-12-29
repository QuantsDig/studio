// The trades of a crypto symbol on screen, pushed by the Service (`GET /api/crypto/stream`, SSE: crypto_push.rs), as the
// currency rates are (fxStream.ts). What is held is the trades themselves (the source states the prices of the trades and no
// BID or ASK), from which the page makes its price now, its list of trades and its bars after the last one read.
import type { CryptoTrade, FxQuote } from "./api";

/** The trades kept on this page for the forming bars (the newest). */
export const RECENT_KEPT = 5000;
/** The trades listed (the newest). */
export const TAPE = 30;

/** How the trades come: pushed, read every second, or not yet. */
export type TradeWay = "push" | "poll" | "none";

/** What is held of one symbol's trades. `seq` is the number of the newest trade applied (the Service's count, from 1: never applied twice). */
export type Held = { seen: FxQuote[]; tape: CryptoTrade[]; writing?: boolean; seq: number };
export const emptyHeld: Held = { seen: [], tape: [], seq: 0 };

const quotesOf = (symbol: string, trades: CryptoTrade[]): FxQuote[] => trades.map(([t, , price]) => ({ pair: symbol, bid: price, ask: price, t }));
// In the order of their own time (a trade may come a little after a later one); the order received is kept among equals (a stable sort).
const byTime = (seen: FxQuote[]) => seen.sort((a, b) => a.t - b.t);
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
    const trades = asTrades(d.trades);
    return { seen: byTime(quotesOf(symbol, trades)).slice(-RECENT_KEPT), tape: trades.slice(-TAPE).reverse(), writing: true, seq: Number(d.seq) || 0 };
  }
  if (type === "trades") {
    if (typeof d.seq !== "number" || d.seq <= held.seq) return held;
    const trades = asTrades(d.trades);
    if (trades.length === 0) return { ...held, seq: d.seq };
    const seen = byTime([...held.seen, ...quotesOf(symbol, trades)]);
    return { seen: seen.length > RECENT_KEPT ? seen.slice(-RECENT_KEPT) : seen, tape: [...trades].reverse().concat(held.tape).slice(0, TAPE), writing: true, seq: d.seq };
  }
  return held;
}
