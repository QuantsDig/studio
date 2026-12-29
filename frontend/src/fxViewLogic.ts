// The rules of the currency view (design 2026-11-25-minute-view §2b・§2b'): which frame a span is read in,
// how much is read around it, how the read pieces are kept, and how the table is sorted. No drawing here.
import type { FxBarColumns, FxCall, FxFill, FxLive, FxPairRow } from "./api";
import { plural, t } from "./i18n";
import { num } from "./i18n/fmt";

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** The frames, shortest first, with their width (ms) and their name on the screen. */
export const FRAMES = [
  { id: "m1", width: MINUTE, get label() { return t("fxl.frame.m1"); } },
  { id: "m5", width: 5 * MINUTE, get label() { return t("fxl.frame.m5"); } },
  { id: "m15", width: 15 * MINUTE, get label() { return t("fxl.frame.m15"); } },
  { id: "h1", width: HOUR, get label() { return t("fxl.frame.h1"); } },
  { id: "h4", width: 4 * HOUR, get label() { return t("fxl.frame.h4"); } },
  { id: "d1", width: DAY, get label() { return t("fxl.frame.d1"); } },
] as const;
export type FrameId = typeof FRAMES[number]["id"];
/**
 * The bars of a few seconds a crypto symbol's chart offers where this machine wrote its trades down (qql.md §2.9h): made here
 * from the trades received, not the venue's bars. Not offered for the currency pairs.
 */
export const SECOND_FRAMES = [
  { id: "s1", width: 1000, get label() { return t("fxl.frame.s1"); } },
  { id: "s5", width: 5000, get label() { return t("fxl.frame.s5"); } },
  { id: "s15", width: 15_000, get label() { return t("fxl.frame.s15"); } },
  { id: "s30", width: 30_000, get label() { return t("fxl.frame.s30"); } },
] as const;
export type SecondFrameId = typeof SECOND_FRAMES[number]["id"];
/** Any frame a chart draws: the minute ones and longer, or (a crypto symbol's) the seconds. */
export type ChartFrameId = FrameId | SecondFrameId;
const ALL_FRAMES = [...SECOND_FRAMES, ...FRAMES];
export const frameOf = (id: string) => ALL_FRAMES.find(f => f.id === id) ?? FRAMES[0];
export const isSecondFrame = (id: string): id is SecondFrameId => SECOND_FRAMES.some(f => f.id === id);
/** The second bars' width in seconds, as the Service's path names it (s5 → 5). */
export const secondsOf = (id: SecondFrameId) => frameOf(id).width / 1000;

/**
 * The frame "自動" reads a span of time in: the shortest whose bars in the span stay at about 600 or fewer
 * (a market week is five days of 24 hours, so a calendar span holds about 5/7 of its hours as bars).
 */
export function autoFrame(span: number): FrameId {
  return tradedFrame(span * 5 / 7);
}

/** The shortest frame whose bars over a traded time (the hours with bars) stay at about 600 or fewer. */
export function tradedFrame(traded: number): FrameId {
  for (const f of FRAMES) if (traded / f.width <= 600) return f.id;
  return "d1";
}

/**
 * As tradedFrame, the seconds first, for a span inside the ticks written down: only zoomed in under an hour (fewer than 60 minute bars;
 * the user 2026-12-15: 拡大して分足以下の足になったら), so the chart still opens on minutes.
 */
export function tradedFrameWithSeconds(traded: number): ChartFrameId {
  if (traded > HOUR) return tradedFrame(traded);
  for (const f of SECOND_FRAMES) if (traded / f.width <= 600) return f.id;
  return tradedFrame(traded);
}

/** The span read for a visible span: one screen more on each side (design §2b'). */
export function wanted(from: number, to: number): [number, number] {
  const d = to - from;
  return [from - d, to + d];
}

/** The bars kept of one frame: pieces read so far, joined into one ordered set. */
export type Kept = { from: number; to: number; t: number[]; bid: number[][]; ask: number[][]; /** Traded bars only (a crypto symbol's): the volume of each. */ volume?: number[] };

/**
 * The start of the last `n` bars kept before `upTo`: the left edge of an upper chart, counted in bars, not hours (a weekend or a night
 * holds no bars). Undefined while fewer are kept and more may still be read; all that is held when the pair has fewer.
 */
export function lastBarsFrom(kept: Kept | undefined, upTo: number, n: number, first: number): number | undefined {
  if (!kept || kept.t.length === 0) return undefined;
  let lo = 0, hi = kept.t.length;
  while (lo < hi) { const m = (lo + hi) >> 1; if (kept.t[m] < upTo) lo = m + 1; else hi = m; }
  if (lo >= n) return kept.t[lo - n];
  return kept.from <= first && lo > 0 ? kept.t[0] : undefined;
}

/** Keeps the bars most a frame holds (design §2b': about 2 MB). */
export const KEEP = 20_000;

/** Joins a newly read span to what is kept, when the two touch or overlap; otherwise the new one replaces it. Drops far bars over KEEP. */
export function join(kept: Kept | undefined, read: FxBarColumns, from: number, to: number, focus: number): Kept {
  const fresh: Kept = { from, to, t: read.t, bid: read.bid, ask: read.ask, ...(read.volume ? { volume: read.volume } : {}) };
  // A cut read (more than the Service gives at once) holds only its newest bars: its span begins at its first bar.
  // A cut read of seconds says where its span began (its newest bars may begin later, or be none: a second without trades has no bar).
  if (read.truncated && read.from !== undefined) fresh.from = Math.max(from, read.from);
  else if (read.truncated && read.t.length > 0) fresh.from = read.t[0];
  if (!kept || fresh.to < kept.from || fresh.from > kept.to) return trim(fresh, focus);
  const lo = Math.min(kept.from, fresh.from), hi = Math.max(kept.to, fresh.to);
  const rows = new Map<number, number[]>();
  const traded = Boolean(kept.volume && fresh.volume);
  const put = (k: Kept) => k.t.forEach((t, i) => rows.set(t, [...k.bid.map(c => c[i]), ...k.ask.map(c => c[i]), ...(traded ? [k.volume![i]] : [])]));
  put(kept); put(fresh);
  const t = [...rows.keys()].sort((a, b) => a - b);
  const col = (j: number) => t.map(x => rows.get(x)![j]);
  return trim({ from: lo, to: hi, t, bid: [0, 1, 2, 3].map(col), ask: [4, 5, 6, 7].map(col), ...(traded ? { volume: col(8) } : {}) }, focus);
}

function trim(k: Kept, focus: number): Kept {
  if (k.t.length <= KEEP) return k;
  // Keep the KEEP bars nearest the focus (the middle of what is shown).
  let at = k.t.findIndex(t => t >= focus);
  if (at < 0) at = k.t.length;
  const start = Math.max(0, Math.min(k.t.length - KEEP, at - KEEP / 2));
  const end = start + KEEP;
  const slice = (c: number[]) => c.slice(start, end);
  return { from: start === 0 ? k.from : k.t[start], to: end >= k.t.length ? k.to : k.t[end], t: slice(k.t), bid: k.bid.map(slice), ask: k.ask.map(slice), ...(k.volume ? { volume: slice(k.volume) } : {}) };
}

/**
 * Whether 「一度にN本まで…新しい側だけを出しています」 is said: the last read was cut to its newest bars, and what is kept still begins after
 * the left of the span (or the pair's first bar). The reads ahead follow a cut read, and once they reach the left of the span all of it is
 * shown (said under 1分・1週 with all 10,080 bars of the week drawn).
 */
export const cutShown = (cut: boolean, k: { from: number } | undefined, from: number, first: number) => cut && !(k && k.from <= Math.max(from, first));

/** Whether what is kept covers a span. */
export const covers = (k: Kept | undefined, from: number, to: number) => Boolean(k && k.from <= from && k.to >= to);

/** The price shown: BID, ASK or their middle, as [open, high, low, close] columns. */
export type Side = "bid" | "ask" | "mid";
const MIDS = new WeakMap<Kept, number[][]>();
export function sideOf(k: Kept, side: Side): number[][] {
  if (side === "bid") return k.bid;
  if (side === "ask") return k.ask;
  // Once per bars held: the chart asks for its side on every move of the span (each pan), and kept bars never change in place
  // (join and trim make new ones), so the middle of a Kept is worked out once (2026-11-29, スクロールでガクガク).
  let mid = MIDS.get(k);
  if (!mid) { mid = midOf(k.bid, k.ask); MIDS.set(k, mid); }
  return mid;
}

/**
 * The close of the last bar in a span (the bars that start before its right end `to`): what "the price now" is for the support and
 * resistance drawn over that span. Not the last bar held: after a move into the past the bars kept run on past the right end of
 * the window (up to months later), and a level picked against that close sat above the price on the screen. Undefined when no bar
 * held starts before `to`.
 */
export function closeBefore(k: Kept | undefined, side: Side, to: number): number | undefined {
  if (!k) return undefined;
  let lo = 0, hi = k.t.length;
  while (lo < hi) { const mid = (lo + hi) >> 1; if (k.t[mid] < to) lo = mid + 1; else hi = mid; }
  return lo === 0 ? undefined : sideOf(k, side)[3][lo - 1];
}

/**
 * The middle price's bars from the BID's and the ASK's. The open and close are the middle of the two at the same moment. The high
 * and low are not: the BID's low and the ASK's high may come at another moment than the other side's, and when the spread widens
 * (New York's close) the BID falls and the ASK rises while the middle stays, so the plain middle of the two highs (lows) draws a
 * wick of half the widening that the middle never had (a bar's wick the chart's whole height). So the high is
 * at most the BID's high plus half the narrower of the open's and the close's spread (the middle when the BID was highest, at that
 * spread), and the low at least the ASK's low less it, and neither beyond the open and close.
 */
export function midOf(bid: number[][], ask: number[][]): number[][] {
  const o = bid[0].map((b, i) => (b + ask[0][i]) / 2), c = bid[3].map((b, i) => (b + ask[3][i]) / 2);
  const half = bid[0].map((_, i) => Math.max(0, Math.min(ask[0][i] - bid[0][i], ask[3][i] - bid[3][i])) / 2);
  const h = bid[1].map((b, i) => Math.max(o[i], c[i], Math.min((b + ask[1][i]) / 2, b + half[i])));
  const l = bid[2].map((b, i) => Math.min(o[i], c[i], Math.max((b + ask[2][i]) / 2, ask[2][i] - half[i])));
  return [o, h, l, c];
}

/** The middle price of a pair's last minute, its move since the day before (pips) and its spread (pips). */
/**
 * A row's numbers for the list. With the live minutes of the pair, the last bar is the newest finished one of either
 * (the bars taken in, or the minutes made of the live rates), and the rate is the last live one.
 */
export function pairNumbers(row: FxPairRow, live?: FxLive) {
  const bar = live?.bars.at(-1);
  const newer = bar && (!row.last || bar.t > row.last.t) ? bar : undefined;
  const lastT = newer ? newer.t : row.last?.t ?? null;
  const rate = live?.last ?? (newer ? { bid: newer.bid[3], ask: newer.ask[3] } : row.last ?? null);
  const mid = rate ? (rate.bid + rate.ask) / 2 : null;
  const prev = row.previous_close ? (row.previous_close.bid + row.previous_close.ask) / 2 : null;
  return {
    mid,
    change: mid !== null && prev !== null ? (mid - prev) / row.pip_size : null,
    spread: rate ? (rate.ask - rate.bid) / row.pip_size : null,
    lastT,
  };
}

export type SortKey = "pair" | "mid" | "change" | "spread" | "last";
/** The rows sorted by a column; a pair without bars stays at the end either way. */
export function sortRows(rows: FxPairRow[], key: SortKey, ascending: boolean, lives?: Record<string, FxLive>): FxPairRow[] {
  const value = (r: FxPairRow): string | number | null => {
    const n = pairNumbers(r, lives?.[r.pair]);
    return key === "pair" ? r.pair : key === "mid" ? n.mid : key === "change" ? n.change : key === "spread" ? n.spread : n.lastT;
  };
  return [...rows].sort((a, b) => {
    const [x, y] = [value(a), value(b)];
    if (x === null || y === null) return x === null && y === null ? 0 : x === null ? 1 : -1;
    const c = typeof x === "string" ? x.localeCompare(String(y)) : x - (y as number);
    return ascending ? c : -c;
  });
}

/** How long ago a time was, in the largest unit that fits (秒・分・時間・日). */
export function ago(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return t("time.seconds", { n: s });
  if (s < 3600) return t("time.minutes", { n: Math.floor(s / 60) });
  if (s < 86400) return t("time.hours", { n: Math.floor(s / 3600) });
  return t("time.days", { n: Math.floor(s / 86400) });
}

/** A time as the screen writes it (日本時間): the day when it is not today's frame of reference, then the clock. */
export function jstText(t: number, withDay = true, seconds = false): string {
  const d = new Date(t + 9 * HOUR);
  const p = (n: number) => String(n).padStart(2, "0");
  const clock = `${p(d.getUTCHours())}:${p(d.getUTCMinutes())}${seconds ? `:${p(d.getUTCSeconds())}` : ""}`;
  return withDay ? `${d.getUTCFullYear()}-${p(d.getUTCMonth() + 1)}-${p(d.getUTCDate())} ${clock}` : clock;
}

/** The ranges of the range buttons (ms; null = all that is held). */
/**
 * The room left on the right of a chart that shows the latest bar, counted in bars of the frame shown (user 2026-11-27: lines drawn
 * ahead, as the 一目均衡表's leading spans 25 bars on, and the band of the next point of a forming shape need bars, not pixels).
 */
export const RIGHT_BARS = 26;
export const rightPad = (frame: ChartFrameId) => RIGHT_BARS * frameOf(frame).width;
/** What a pair's chart opens on: the latest three hours, which the automatic frame shows in 1-minute bars (user 2026-11-27). */
export const FIRST_SPAN = 3 * HOUR;
/** The empty slots right of the last bar: the time after `end` in bars of width `width` (none when the span stops before it). */
export const blankBars = (to: number, end: number, width: number) => Math.max(0, (to - end) / width);

export const RANGES: { label: string; span: number | null }[] = [
  { get label() { return t("fxl.range.1d"); }, span: DAY }, { get label() { return t("fxl.range.1w"); }, span: 7 * DAY }, { get label() { return t("fxl.range.1m"); }, span: 30 * DAY },
  { get label() { return t("fxl.range.3m"); }, span: 91 * DAY }, { get label() { return t("fxl.range.1y"); }, span: 365 * DAY }, { get label() { return t("fxl.range.all"); }, span: null },
];
/** The ranges by a name the AI gives (screen action set_range), the same as RANGES. */
export const RANGE_NAMES = (["1d", "1w", "1m", "3m", "1y", "all"] as const).map((name, i) => ({ name, span: RANGES[i].span }));

/** Where the FX screen keeps the pair last opened on this device (a trial of a Strategy without a pair starts on it). */
export const PICK_KEY = "qrp.fx-view.pair";

/** The pair an FX asset trades (`gmo.fx.usdjpy.m1` → USD_JPY), or undefined for another name. */
/** A crypto symbol's 1-minute bars (`gmo.crypto.btcjpy.m1`, qql.md 2.9a): traded prices, tried with an assumed spread and a carry. */
export const isCryptoAsset = (asset: string | null | undefined): asset is string => Boolean(asset && /^gmo\.crypto\.[a-z0-9]+\.m1$/.test(asset));
/** gmo.crypto.btcjpy.m1 → BTC/JPY. */
export const cryptoAssetText = (asset: string) => asset.replace(/^gmo\.crypto\.([a-z0-9]+?)(jpy)\.m1$/, (_, a: string, b: string) => `${a.toUpperCase()}/${b.toUpperCase()}`);

export function pairOfAsset(asset: string): string | undefined {
  const m = /^gmo\.fx\.([a-z]{3})([a-z]{3})\.m1$/.exec(asset);
  return m ? `${m[1].toUpperCase()}_${m[2].toUpperCase()}` : undefined;
}

/** The FX asset of a pair (USD_JPY → `gmo.fx.usdjpy.m1`): what a trial of a Strategy without a pair is told to trade. */
/** The made-up pair (shown as DIG/JPY): its bars are not a venue's, so its asset has no `gmo.fx.` (runtime.md 1.6.2). */
export const MADE_UP_PAIR = "XTS_JPY";
/** A pair as people read it: the made-up one under its shown name (the Service's `shown_as`), the others with a slash. */
export const pairShown = (pair: string) => pair === MADE_UP_PAIR ? "DIG/JPY" : pair.replace("_", "/");
export const assetOfPair = (pair: string) => pair === MADE_UP_PAIR ? "synth.fx.xtsjpy.m1" : `gmo.fx.${pair.replace("_", "").toLowerCase()}.m1`;

/**
 * An FX Strategy version's market as the Service read it (its `fx`): the pair it names (null: none, it trades any pair it is bound to
 * or tried on) and its frame; undefined for a version that is not FX.
 */
export function fxMarket(v: { fx?: { asset: string | null; frame: string } }): { pair: string | null; frame: FrameId } | undefined {
  if (!v.fx) return undefined;
  // The made-up pair's asset is not a `gmo.fx.` one: a Strategy that names it trades DIG/JPY (`XTS_JPY`), and the pair's chart offers it.
  const pair = v.fx.asset === null ? null : v.fx.asset === assetOfPair(MADE_UP_PAIR) ? MADE_UP_PAIR : pairOfAsset(v.fx.asset);
  return pair === undefined ? undefined : { pair, frame: (FRAMES.some(f => f.id === v.fx!.frame) ? v.fx.frame : "m1") as FrameId };
}

/** One trade of a trial as the chart marks it: the decision (the end of the judged bar = the entry bar's start), the fill and the exit. */
export type TradeMark = { entry: number; exit: number; side: "long" | "short"; entryPrice: number; exitPrice: number; won: boolean; reason: string;
  /** The trial's own pips (its `pips` column), when it has one. */
  pips?: number };

/** The trades of an fx_trial result (its `columns` and `rows`). */
export function tradeMarks(columns: string[], rows: unknown[][]): TradeMark[] {
  const at = (name: string) => columns.indexOf(name);
  const [e, s, ep, x, xp, r, ret, pp] = ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "return", "pips"].map(at);
  return rows.map(row => ({
    entry: Date.parse(String(row[e])), exit: Date.parse(String(row[x])), side: row[s] === "short" ? "short" as const : "long" as const,
    entryPrice: Number(row[ep]), exitPrice: Number(row[xp]), won: Number(row[ret]) > 0, reason: String(row[r]),
    ...(pp >= 0 && row[pp] !== null && Number.isFinite(Number(row[pp])) ? { pips: Number(row[pp]) } : {}),
  })).filter(m => Number.isFinite(m.entry)).sort((a, b) => a.entry - b.entry);
}

/**
 * The trades' totals, numbers only (2026-11-28, the user: 勝ってるそうに見えたが負けてる？ the marks alone read as winning):
 * the trades closed, the share won, and the pips summed and per trade (short: entry − exit). A trade still held is not counted.
 */
export function tradeSummary(marks: TradeMark[], pip: number): { n: number; winRate: number; pips: number; avg: number } | undefined {
  const done = marks.filter(m => Number.isFinite(m.exitPrice) && Number.isFinite(m.entryPrice));
  if (done.length === 0) return undefined;
  // The trial's own pips when it gives them (the Service's count), else the prices' difference.
  const pips = done.reduce((s, m) => s + (m.pips ?? (m.side === "long" ? m.exitPrice - m.entryPrice : m.entryPrice - m.exitPrice) / pip), 0);
  return { n: done.length, winRate: done.filter(m => m.won).length / done.length, pips: Math.round(pips * 10) / 10, avg: Math.round(pips / done.length * 10) / 10 };
}
const signed = (v: number) => `${v > 0 ? "+" : v < 0 ? "−" : "±"}${Math.abs(v).toLocaleString(undefined, { maximumFractionDigits: 3 })}`;
/** The whole trial's totals as the Service counts them (`summary.all`): every trade of the year, not only the rows sent. */
export function trialTotals(summary: unknown): { n: number; winRate: number; pips: number; avg: number } | undefined {
  const all = (summary as { all?: Record<string, unknown> } | undefined)?.all;
  const n = Number(all?.trades), w = Number(all?.win_rate), sum = Number(all?.sum_pips), mean = Number(all?.mean_pips);
  if (!all || !Number.isFinite(n) || n === 0 || ![w, sum, mean].every(Number.isFinite)) return undefined;
  // Rounded half away from zero; the mean to 3 decimals (−0.565), as small means read as one pip or less.
  const r = (v: number, k: number) => Math.sign(v) * Math.round(Math.abs(v) * k) / k;
  return { n, winRate: w, pips: r(sum, 10), avg: r(mean, 1000) };
}

/** The totals in words: 回数・勝率・合計 pips・1回の平均. */
export const summaryText = (s: { n: number; winRate: number; pips: number; avg: number }, unit = "pips") =>
  t("fxl.summary", { trades: plural(s.n, { one: t("fxl.trades.one"), other: t("fxl.trades") }, { n: num(s.n) }), rate: (s.winRate * 100).toFixed(1), sum: signed(s.pips), avg: signed(s.avg), unit });
/** A crypto symbol's asset: BTC_JPY → gmo.crypto.btcjpy.m1 (qql.md 2.9a). */
export const cryptoAssetOf = (symbol: string) => `gmo.crypto.${symbol.replace("_", "").toLowerCase()}.m1`;
/** Its symbol back: gmo.crypto.btcjpy.m1 → BTC_JPY (the symbols are all against JPY). */
export const symbolOfCryptoAsset = (asset: string) => asset.replace(/^gmo\.crypto\.([a-z0-9]+?)jpy\.m1$/, (_, a: string) => `${a.toUpperCase()}_JPY`);

/** The most marks drawn: one per 12 px of the plot (design §2c'); over it the marks are hidden and counted. */
export const markRoom = (plotWidth: number) => Math.floor(plotWidth / 12);

/** Whether the Strategy's lines and bands may be drawn: only on its own frame or a shorter one (design §2c'). */
export const linesFit = (shown: FrameId, strategy: FrameId) => frameOf(shown).width <= frameOf(strategy).width;

/** Each bar's spread at its close in pips (ASK close − BID close, the formula's m.spread over the pip), rounded to 0.1. */
export function closeSpread(k: Kept, pip: number): number[] {
  return k.t.map((_, i) => Math.round((k.ask[3][i] - k.bid[3][i]) / pip * 10) / 10);
}

/** The spread (pips) from which a bar is drawn fainter, and at which it is the faintest (about the widest at New York's close). */
export const SPREAD_FAINT_FROM = 1;
export const SPREAD_FULL = 20;
/** The faintest a bar is drawn for its spread (its opacity). */
export const SPREAD_FAINTEST = 0.25;
/** How faint a bar of this spread (pips) is drawn: 1 up to SPREAD_FAINT_FROM, down to SPREAD_FAINTEST at SPREAD_FULL, on a log scale. */
export const faintOf = (pips: number) =>
  1 - (1 - SPREAD_FAINTEST) * Math.min(1, Math.max(0, Math.log(pips / SPREAD_FAINT_FROM) / Math.log(SPREAD_FULL / SPREAD_FAINT_FROM)));

/**
 * The opacity each bar is drawn with for its spread (2026-11-28, the user: 塗りは他でも使っててややこしい、線を薄くする): the widest
 * of the spread at its open, close, low and high, in pips (faintOf). A scale, not a line: the wider, the fainter. Only for bars
 * shorter than a day (a day's bar always holds New York's close, so its close is always wide).
 */
export function spreadFaint(k: Kept, a: number, b: number, pip: number, width: number): number[] {
  if (width >= DAY) return [];
  const out: number[] = [];
  for (let i = a; i < b; i++) {
    let s = 0;
    for (let j = 0; j < 4; j++) s = Math.max(s, k.ask[j][i] - k.bid[j][i]);
    out.push(faintOf(s / pip));
  }
  return out;
}

/**
 * One call written down beside the trial redone on the bars held now and beside the fills of the day:
 * `trial` is the trial's price at the same bar (an entry's fill, an exit's price) or `missing` when the trial has no such trade,
 * `waiting` when the bars of that time are not held yet; `fill` the fill of this account in the bar it was to fill in.
 * `trialPips`・`fillPips`: how far the price written down was from the trial's, and the fill from the price written down, in pips,
 * the side the position pays for counted plus (a buy higher, a sell lower; an exit the other way).
 */
export type CallBeside = {
  call: FxCall;
  trial: { price: number; pips: number } | "missing" | "waiting" | undefined;
  fill?: { price: number; at: number; pips: number | undefined };
};

/** Plus when `price` is worse than `than` for the side that pays it (a buy pays more, a sell gets less). */
function worse(price: number, than: number, buying: boolean, pip: number): number {
  return Math.round((buying ? price - than : than - price) / pip * 10) / 10;
}

/**
 * The calls beside the trial's trades and the day's fills. `width`: the trial's frame (ms); `heldTo`: the start of the last minute
 * held (calls filled after it are not in the trial yet). An entry is the trade entered at the bar the call was filled in; an exit
 * the trade of that side that left at the bar judged (a stop or a take: the bar it was reached in) or the next one. With `strategy`,
 * only the calls of that Strategy and version are set beside the trial (the others' `trial` is undefined).
 */
export function callsBeside(calls: FxCall[], marks: TradeMark[] | undefined, fills: FxFill[], pair: string,
  width: number, pip: number, heldTo: number | undefined, strategy?: { id: string; version: number }): CallBeside[] {
  return calls.map(call => {
    // A call of another Strategy or version (bound before) is not set beside this trial: its cell stays empty.
    const mine = !strategy || (call.strategy.id === strategy.id && call.strategy.version === strategy.version);
    const buying = call.entry ? call.side === "long" : call.side === "short";
    const at = call.filled ?? call.decided;
    let trial: CallBeside["trial"];
    if (marks && mine) {
      const m = call.entry
        ? marks.find(x => x.side === call.side && x.entry === call.decided)
        : marks.find(x => x.side === call.side && (x.exit === call.decided || x.exit === call.decided - width) && x.reason === (call.reason ?? x.reason))
          ?? marks.find(x => x.side === call.side && (x.exit === call.decided || x.exit === call.decided - width));
      const price = m ? (call.entry ? m.entryPrice : m.exitPrice) : undefined;
      trial = price !== undefined ? { price, pips: call.price === null ? NaN : worse(call.price, price, buying, pip) }
        : heldTo !== undefined && at + width > heldTo + 60_000 ? "waiting" : "missing";
    }
    const side = buying ? "BUY" : "SELL", effect = call.entry ? "OPEN" : "CLOSE";
    const lo = call.entry ? call.decided : call.decided - width;
    const f = fills.find(x => x.pair === pair && x.side === side && x.position_effect === effect && x.at >= lo && x.at < call.decided + width);
    const fill = f && { price: Number(f.price), at: f.at, pips: call.price === null ? undefined : worse(Number(f.price), call.price, buying, pip) };
    return { call, trial, ...(fill ? { fill } : {}) };
  });
}

/** The trial's entries from `from` up to `to` that no call written down has (the trial entered, nothing was written). */
export function trialWithoutCall(calls: FxCall[], marks: TradeMark[], from: number, to: number): number {
  const called = new Set(calls.filter(c => c.entry).map(c => `${c.side}.${c.decided}`));
  return marks.filter(m => m.entry >= from && m.entry <= to && !called.has(`${m.side}.${m.entry}`)).length;
}

/** The frames of a trial, in words (the trial pages and 比べる). */
export const FX_FRAMES: Record<string, string> = {
  get m1() { return t("fx.frame.m1"); }, get m5() { return t("fx.frame.m5"); }, get m15() { return t("fx.frame.m15"); },
  get h1() { return t("fx.frame.h1"); }, get h4() { return t("fx.frame.h4"); }, get d1() { return t("fx.frame.d1"); },
};

/** The least a small chart of 並べる shows while the large one draws bars of seconds: 60 bars of a minute (the large chart's own span is minutes, which made 2 or 3 bars;). */
export const MINI_LEAST = 60 * MINUTE;

/** The span the small charts of 並べる read: the large chart's (the same right end), widened to the left to at least `MINI_LEAST` where it draws bars of seconds. */
export const miniSpan = (secondsDrawn: boolean, from: number, to: number): { from: number; to: number } =>
  secondsDrawn ? { from: Math.min(from, to - MINI_LEAST), to } : { from, to };
