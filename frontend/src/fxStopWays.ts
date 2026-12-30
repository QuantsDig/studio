/**
 * The ways the manual order's stop is set beforehand (売買設定), worked out at the press from the bars on the chart and the quote
 * (2026-11-28, the user: 直近安値とかトレーリングとか。…多分押した瞬間に計算わかる). The Service takes a stop as pips from the fill
 * (`stop_pips`, docs/spec/live.md), so a stop at a level is sent as its distance from the price now (ASK for a buy, BID for a sell);
 * the stop is then placed that far from the fill, which can differ from the level by the fill's slip (within the bound).
 * Read as the trial's stop formula reads them: the finished bars only, the middle's highs and lows (see `finished`).
 * Nothing here judges: a level the price is already past is said so, and the press sends nothing.
 */
import type { FxQuote } from "./api";
import type { FrameId } from "./fxViewLogic";

export type StopWay = "none" | "pips" | "low" | "swing" | "atr";
export type TakeWay = "none" | "pips" | "r";
/** トレーリング（手動）: the distance kept from the best price since the fill, in pips or in ATRs. Never an order: a call to close. */
export type TrailWay = "none" | "pips" | "atr";
export type StopTerms = {
  stopWay: StopWay; stopPips?: number;
  /** 直近N本: the bars counted back from the newest (the frame on the chart). */
  stopBars: number;
  /** The room past a low, a high or a swing point (pips). */
  stopBuffer: number;
  /** 直近の谷・山: a bar whose low (high) is the lowest (highest) of the k bars on each side. */
  swingK: number;
  atrBars: number; atrMult: number;
  takeWay: TakeWay; takePips?: number; takeR: number;
  trailWay: TrailWay; trailPips?: number; trailAtrMult: number;
  /**
   * The frame the stop's low, swing and ATR are read in: the chart's, or one picked (2026-11-28: the 1-minute ATR(14)×1.5
   * came to about 0.5 pips on USD/JPY, near the spread, so a stop read on a longer frame whatever the chart shows).
   */
  barsFrame: "chart" | FrameId;
};
export const STOP_DEFAULTS = { stopBars: 20, stopBuffer: 2, swingK: 5, atrBars: 14, atrMult: 1.5, takeR: 2, trailWay: "none", trailAtrMult: 2, barsFrame: "chart" } as const;

/** The bars the chart holds (finished ones and maybe the one forming), BID and ASK as [open, high, low, close] columns, and the frame's width. */
export type StopBars = { t: number[]; bid: number[][]; ask: number[][]; frameLabel: string; width: number };

/**
 * The finished bars only (a bar whose end is at or before `now`), as the trial's rule reads them (2026-11-28: the stop's
 * formula reads up to the last finished bar), with the middle's high and low as the trial's `m.high`・`m.low` (the middle of the two
 * highs, of the two lows; not the chart's drawing, docs/spec/known-limits K21) and the middle's close.
 */
export function finished(bars: StopBars, now: number): { high: number[]; low: number[]; close: number[] } {
  let n = bars.t.length;
  while (n > 0 && bars.t[n - 1] + bars.width > now) n--;
  const mid = (c: number) => bars.bid[c].slice(0, n).map((v, i) => (v + bars.ask[c][i]) / 2);
  return { high: mid(1), low: mid(2), close: mid(3) };
}

export type Resolved = { stopPips?: number; takePips?: number; stopText?: string; takeText?: string; problem?: string;
  /** The stop's width against the spread now (a fact, no line drawn: the person sees how near it is). */
  spreadText?: string };

const round1 = (v: number) => Math.round(v * 10) / 10;
/** A stop's (and a take's) width goes down to the 0.1 pips step, never up, the side nearer the entry: the loss is never larger than the rule says (the epsilon is the float noise of a sum already on the step). */
export const floor1 = (v: number) => Math.floor(v * 10 + 1e-7) / 10;

/** The most recent swing low (a buy's, of the values given: the middle's lows) or high (a sell's, of the middle's highs) with k bars on each side, or undefined. */
export function lastSwing(values: number[], k: number, low: boolean): { i: number; v: number } | undefined {
  for (let i = values.length - 1 - k; i >= k; i--) {
    let edge = true;
    for (let j = i - k; j <= i + k && edge; j++) if (j !== i && (low ? values[j] < values[i] : values[j] > values[i])) edge = false;
    if (edge) return { i, v: values[i] };
  }
  return undefined;
}

/** The average true range of the last n bars (a plain average of max(high − low, |high − close before|, |low − close before|)). */
export function atrOf(m: { high: number[]; low: number[]; close: number[] }, n: number): number | undefined {
  const len = m.high.length;
  if (len < n + 1) return undefined;
  let sum = 0;
  for (let i = len - n; i < len; i++) {
    const h = m.high[i], l = m.low[i], pc = m.close[i - 1];
    sum += Math.max(h - l, Math.abs(h - pc), Math.abs(l - pc));
  }
  return sum / n;
}

/** The stop and take in pips from the fill for a press of a side, and the words for what they were worked out from. */
export function resolveStop(set: StopTerms, side: "BUY" | "SELL", quote: FxQuote | undefined, bars: StopBars | undefined, pip: number, digits: number, at = Date.now()): Resolved {
  const buy = side === "BUY";
  const now = quote ? (buy ? quote.ask : quote.bid) : undefined;
  const fromLevel = (level: number, what: string): Resolved => {
    if (now === undefined) return { problem: "現在値が読めないので、損切りの値を決められません。" };
    const raw = (buy ? now - level : level - now) / pip;
    const pips = floor1(raw);
    if (!(raw > 0)) return { problem: `${what} ${level.toFixed(digits)} を、今の値がもう${buy ? "下回って" : "上回って"}います。損切りを決められないので送れません。` };
    if (!(pips > 0)) return { problem: `${what} ${level.toFixed(digits)} までの幅が ${raw.toFixed(3)}pips で、0.1pips に満たないので、損切りを決められません（損切りの幅は0.1pipsごとに切り下げます）。送れません。` };
    return { stopPips: pips, stopText: `${what}の${set.stopBuffer}pips${buy ? "下" : "上"} ${level.toFixed(digits)}（今の${buy ? "ASK" : "BID"}から ${pips}pips）` };
  };
  let out: Resolved = {};
  if (set.stopWay === "pips" && set.stopPips) out = { stopPips: set.stopPips, stopText: `${set.stopPips}pips` };
  else if (set.stopWay === "low" || set.stopWay === "swing" || set.stopWay === "atr") {
    const m = bars ? finished(bars, at) : undefined;
    if (!bars || !m || m.high.length === 0) return { problem: "チャートに確定した足がまだ無いので、損切りの値を決められません。" };
    const col = buy ? m.low : m.high;
    if (set.stopWay === "low") {
      const n = Math.min(set.stopBars, col.length);
      const part = col.slice(col.length - n);
      const edge = buy ? Math.min(...part) : Math.max(...part);
      out = fromLevel(edge + (buy ? -1 : 1) * set.stopBuffer * pip, `確定した直近${n}本（${bars.frameLabel}）の${buy ? "安値" : "高値"}`);
    } else if (set.stopWay === "swing") {
      const s = lastSwing(col, set.swingK, buy);
      if (!s) return { problem: `${bars.frameLabel}に、左右${set.swingK}本の${buy ? "谷" : "山"}がまだありません。` };
      out = fromLevel(s.v + (buy ? -1 : 1) * set.stopBuffer * pip, `確定した直近の${buy ? "谷" : "山"}（${bars.frameLabel}、左右${set.swingK}本）`);
    } else {
      const atr = atrOf(m, set.atrBars);
      if (atr === undefined) return { problem: `${bars.frameLabel}の確定した足が ${set.atrBars + 1}本に足りないので、ATR を出せません。` };
      const raw = atr * set.atrMult / pip;
      const pips = floor1(raw);
      if (!(raw > 0)) return { problem: "ATR が0なので、損切りを決められません。" };
      if (!(pips > 0)) return { problem: `ATR の${set.atrMult}倍が ${raw.toFixed(3)}pips で、0.1pips に満たないので、損切りを決められません（損切りの幅は0.1pipsごとに切り下げます）。送れません。` };
      out = { stopPips: pips, stopText: `ATR(${set.atrBars}、${bars.frameLabel}) ${round1(atr / pip)}pips の${set.atrMult}倍 = ${pips}pips` };
    }
    if (out.problem) return out;
  }
  if (set.takeWay === "pips" && set.takePips) out = { ...out, takePips: set.takePips, takeText: `${set.takePips}pips` };
  else if (set.takeWay === "r") {
    if (out.stopPips === undefined) return { ...out, problem: "利確を損切りの幅の倍で決めるには、損切りが要ります。" };
    const take = floor1(out.stopPips * set.takeR);
    if (!(take > 0)) return { ...out, problem: `損切りの幅 ${out.stopPips}pips の${set.takeR}倍が 0.1pips に満たないので、利確を決められません（利確の幅は0.1pipsごとに切り下げます）。送れません。` };
    out = { ...out, takePips: take, takeText: `損切りの幅の${set.takeR}倍 = ${take}pips` };
  }
  if (out.stopPips !== undefined && quote) {
    const spread = round1((quote.ask - quote.bid) / pip);
    if (spread > 0) out = { ...out, spreadText: `損切りの幅 ${out.stopPips}pips は、今のスプレッド ${spread}pips の ${round1(out.stopPips / spread)}倍` };
  }
  return out;
}

/** The ways in words, for the settings and the line over the buttons. */
export const STOP_WAYS: { id: StopWay; label: string }[] = [
  { id: "none", label: "なし" }, { id: "pips", label: "固定（pips）" }, { id: "low", label: "直近N本の安値・高値" },
  { id: "swing", label: "直近の谷・山" }, { id: "atr", label: "ATR の倍" },
];
export const TAKE_WAYS: { id: TakeWay; label: string }[] = [
  { id: "none", label: "なし" }, { id: "pips", label: "固定（pips）" }, { id: "r", label: "損切りの幅の倍" },
];

export const TRAIL_WAYS: { id: TrailWay; label: string }[] = [
  { id: "none", label: "なし" }, { id: "pips", label: "最良の値から pips" }, { id: "atr", label: "最良の値から ATR の倍" },
];

/** The trailing line of a position and where a finished bar's close first went past it. */
export type Trail = {
  position: string; side: "BUY" | "SELL";
  /** The line's value from each finished bar after the fill's bar on (it moves only the way that cuts the loss). */
  line: { t: number; v: number }[];
  crossed?: { t: number; close: number; level: number };
};

/**
 * The manual trailing line (2026-11-28, the decision: in the manual case, the sell signal; design B means judging at a bar's close). For each
 * finished bar after the bar the position was filled in: the best price since the fill (the fill itself, and the bars before this one;
 * a buy's highest middle high, a sell's lowest middle low), less (plus) the distance (pips, or the ATR up to the bar before times the
 * multiple), kept from going back. The first bar whose close is past the line is the call. Nothing is sent: the person closes.
 */
export function trailOf(set: StopTerms, pos: { position: string; side: "BUY" | "SELL"; opened_at: number; avg_price: string }, bars: StopBars | undefined, pip: number, at = Date.now()): Trail | undefined {
  if (set.trailWay === "none" || !bars) return undefined;
  if (set.trailWay === "pips" && !set.trailPips) return undefined;
  const m = finished(bars, at), buy = pos.side === "BUY", fill = Number(pos.avg_price);
  let e = -1;
  for (let i = 0; i < bars.t.length && bars.t[i] <= pos.opened_at; i++) e = i;
  if (e < 0 || !Number.isFinite(fill)) return undefined;
  const out: Trail = { position: pos.position, side: pos.side, line: [] };
  let best = fill, level: number | undefined;
  for (let i = e + 1; i < m.close.length; i++) {
    // The fill's own bar holds prices from before the fill: the best price starts at the fill, and counts the bars after it.
    if (i - 1 > e) best = buy ? Math.max(best, m.high[i - 1]) : Math.min(best, m.low[i - 1]);
    let dist: number | undefined;
    if (set.trailWay === "pips") dist = set.trailPips! * pip;
    else { const atr = atrOf({ high: m.high.slice(0, i), low: m.low.slice(0, i), close: m.close.slice(0, i) }, set.atrBars); dist = atr === undefined ? undefined : atr * set.trailAtrMult; }
    if (dist === undefined) continue;
    const v = buy ? best - dist : best + dist;
    level = level === undefined ? v : buy ? Math.max(level, v) : Math.min(level, v);
    out.line.push({ t: bars.t[i], v: level });
    if (!out.crossed && (buy ? m.close[i] < level : m.close[i] > level)) out.crossed = { t: bars.t[i], close: m.close[i], level };
  }
  return out;
}
