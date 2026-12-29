// The lines a chart can lay over its candles (moving averages, bands, Ichimoku, Parabolic SAR, pivots,
// Fibonacci, swings) and the panes under it (MACD, RSI, stochastics, ATR, CCI, Williams %R, ROC, ADX).
// They are worked out on the screen from the bars it holds: nothing is read or kept for them.
// A value is NaN until enough bars are held before it (the "warm-up").
import { t } from "./i18n";

// ---- Building blocks ----

/** Simple moving average of the last `n` values (NaN inside the window keeps the result NaN). */
export function sma(x: number[], n: number): number[] {
  const out = new Array<number>(x.length).fill(NaN);
  if (n < 1) return out;
  let sum = 0, bad = 0;
  for (let i = 0; i < x.length; i++) {
    if (Number.isFinite(x[i])) sum += x[i]; else bad++;
    if (i >= n) { if (Number.isFinite(x[i - n])) sum -= x[i - n]; else bad--; }
    if (i >= n - 1 && bad === 0) out[i] = sum / n;
  }
  return out;
}

/** Exponential moving average with weight `k` (2/(n+1) by default), started from the SMA of its first `n` finite values. */
export function ema(x: number[], n: number, k = 2 / (n + 1)): number[] {
  const out = new Array<number>(x.length).fill(NaN);
  if (n < 1) return out;
  const start = x.findIndex(v => Number.isFinite(v));
  if (start < 0 || x.length - start < n) return out;
  let v = 0;
  for (let i = start; i < start + n; i++) v += x[i];
  v /= n;
  out[start + n - 1] = v;
  for (let i = start + n; i < x.length; i++) { v = x[i] * k + v * (1 - k); out[i] = v; }
  return out;
}

/** Wilder's smoothing (an EMA with weight 1/n), used by RSI, ATR and ADX. */
export const rma = (x: number[], n: number) => ema(x, n, 1 / n);

/** Weighted moving average (weights 1..n, the newest heaviest). */
export function wma(x: number[], n: number): number[] {
  const out = new Array<number>(x.length).fill(NaN);
  const d = n * (n + 1) / 2;
  for (let i = n - 1; i < x.length; i++) {
    let s = 0;
    for (let j = 0; j < n; j++) s += x[i - j] * (n - j);
    out[i] = s / d;
  }
  return out;
}

/** Rolling population standard deviation of the last `n` values (from running sums of x and x²). */
export function stdev(x: number[], n: number): number[] {
  const m = sma(x, n), m2 = sma(x.map(v => v * v), n);
  return m.map((v, i) => Number.isFinite(v) ? Math.sqrt(Math.max(0, m2[i] - v * v)) : NaN);
}

/** The highest (or lowest) of the last `n` values, in one pass (a queue of the candidates). */
function extreme(x: number[], n: number, better: (a: number, b: number) => boolean): number[] {
  const out = new Array<number>(x.length).fill(NaN);
  const q = new Int32Array(x.length);
  let head = 0, tail = 0;
  for (let i = 0; i < x.length; i++) {
    while (tail > head && !better(x[q[tail - 1]], x[i])) tail--;
    q[tail++] = i;
    if (q[head] <= i - n) head++;
    if (i >= n - 1) out[i] = x[q[head]];
  }
  return out;
}
export const highest = (x: number[], n: number) => extreme(x, n, (a, b) => a > b);
export const lowest = (x: number[], n: number) => extreme(x, n, (a, b) => a < b);

/** The true range: the high−low, or the gap from the close before when it is wider. */
export function trueRange(h: number[], l: number[], c: number[]): number[] {
  return h.map((_, i) => i === 0 ? h[i] - l[i] : Math.max(h[i] - l[i], Math.abs(h[i] - c[i - 1]), Math.abs(l[i] - c[i - 1])));
}

/** The values moved `k` bars later (k > 0) or earlier (k < 0); what moves past either end is dropped. */
export function shift(x: number[], k: number): number[] {
  return x.map((_, i) => i - k >= 0 && i - k < x.length ? x[i - k] : NaN);
}

// ---- Indicators ----

/** MACD (fast EMA − slow EMA), its signal line (EMA of the MACD) and their difference (the histogram). */
export function macd(x: number[], fast = 12, slow = 26, signal = 9): { macd: number[]; signal: number[]; hist: number[] } {
  const f = ema(x, fast), s = ema(x, slow);
  const line = x.map((_, i) => f[i] - s[i]);
  const sig = ema(line, signal);
  return { macd: line, signal: sig, hist: line.map((v, i) => v - sig[i]) };
}

/** RSI with Wilder's smoothing (0–100). */
export function rsi(c: number[], n: number): number[] {
  const up = c.map((v, i) => i === 0 ? NaN : Math.max(0, v - c[i - 1]));
  const down = c.map((v, i) => i === 0 ? NaN : Math.max(0, c[i - 1] - v));
  const u = rma(up, n), d = rma(down, n);
  return c.map((_, i) => !Number.isFinite(u[i]) ? NaN : d[i] === 0 ? (u[i] === 0 ? 50 : 100) : 100 - 100 / (1 + u[i] / d[i]));
}

/** Slow stochastics: %K (the close's place in the `n`-bar range, smoothed over `k`) and %D (its SMA over `d`). */
export function stochastic(h: number[], l: number[], c: number[], n: number, k: number, d: number): { k: number[]; d: number[] } {
  const hi = highest(h, n), lo = lowest(l, n);
  const fast = c.map((v, i) => hi[i] === lo[i] ? 50 : 100 * (v - lo[i]) / (hi[i] - lo[i]));
  const slow = sma(fast, k);
  return { k: slow, d: sma(slow, d) };
}

/** Williams %R (−100–0). */
export function williams(h: number[], l: number[], c: number[], n: number): number[] {
  const hi = highest(h, n), lo = lowest(l, n);
  return c.map((v, i) => hi[i] === lo[i] ? -50 : -100 * (hi[i] - v) / (hi[i] - lo[i]));
}

/** CCI: the typical price's distance from its SMA over 0.015 × the mean deviation. */
export function cci(h: number[], l: number[], c: number[], n: number): number[] {
  const tp = c.map((v, i) => (h[i] + l[i] + v) / 3);
  const m = sma(tp, n);
  return tp.map((v, i) => {
    if (!Number.isFinite(m[i])) return NaN;
    // The window's mean taken again from its own values: the running mean drifts a hair from a run of equal prices, and that
    // hair over itself gave ±66.67 where the formula's CCI is 0.
    let sum = 0;
    for (let j = i - n + 1; j <= i; j++) sum += tp[j];
    const mean = sum / n;
    let dev = 0;
    for (let j = i - n + 1; j <= i; j++) dev += Math.abs(tp[j] - mean);
    dev /= n;
    return dev <= 1e-12 * Math.abs(mean) ? 0 : (v - mean) / (0.015 * dev);
  });
}

/** Rate of change over `n` bars (%). */
export const roc = (c: number[], n: number) => c.map((v, i) => i < n ? NaN : 100 * (v / c[i - n] - 1));

/** ADX with +DI and −DI (Wilder). */
export function adx(h: number[], l: number[], c: number[], n: number): { adx: number[]; plus: number[]; minus: number[] } {
  const upMove = h.map((v, i) => i === 0 ? NaN : v - h[i - 1]);
  const downMove = l.map((v, i) => i === 0 ? NaN : l[i - 1] - v);
  const pdm = upMove.map((u, i) => i === 0 ? NaN : u > downMove[i] && u > 0 ? u : 0);
  const mdm = downMove.map((d, i) => i === 0 ? NaN : d > upMove[i] && d > 0 ? d : 0);
  const tr = trueRange(h, l, c).map((v, i) => i === 0 ? NaN : v);
  const atr = rma(tr, n), p = rma(pdm, n), m = rma(mdm, n);
  const plus = atr.map((a, i) => a === 0 ? 0 : 100 * p[i] / a), minus = atr.map((a, i) => a === 0 ? 0 : 100 * m[i] / a);
  const dx = plus.map((v, i) => v + minus[i] === 0 ? 0 : 100 * Math.abs(v - minus[i]) / (v + minus[i]));
  return { adx: rma(dx, n), plus, minus };
}

/** Parabolic SAR (step, maximum). */
export function psar(h: number[], l: number[], step: number, max: number): number[] {
  const out = new Array<number>(h.length).fill(NaN);
  if (h.length < 2) return out;
  let up = h[1] >= h[0], af = step, ep = up ? h[1] : l[1], sar = up ? l[0] : h[0];
  out[1] = sar;
  for (let i = 2; i < h.length; i++) {
    sar = sar + af * (ep - sar);
    if (up) {
      sar = Math.min(sar, l[i - 1], l[i - 2]);
      if (l[i] < sar) { up = false; sar = ep; ep = l[i]; af = step; }
      else if (h[i] > ep) { ep = h[i]; af = Math.min(max, af + step); }
    } else {
      sar = Math.max(sar, h[i - 1], h[i - 2]);
      if (h[i] > sar) { up = true; sar = ep; ep = h[i]; af = step; }
      else if (l[i] < ep) { ep = l[i]; af = Math.min(max, af + step); }
    }
    out[i] = sar;
  }
  return out;
}

/**
 * Classic floor pivots from the day before: P = (H+L+C)/3, R1 = 2P−L, S1 = 2P−H, R2 = P+(H−L), S2 = P−(H−L).
 * The day is the FX day (日本時間 6:00 から翌 6:00); for day bars, the bar before.
 */
export function pivots(t: number[], h: number[], l: number[], c: number[], daily: boolean): { p: number[]; r1: number[]; s1: number[]; r2: number[]; s2: number[] } {
  const n = t.length, nan = () => new Array<number>(n).fill(NaN);
  const out = { p: nan(), r1: nan(), s1: nan(), r2: nan(), s2: nan() };
  const dayOf = (x: number) => daily ? x : Math.floor((x - 21 * 3_600_000) / 86_400_000);
  let prev: { h: number; l: number; c: number } | undefined, cur: { h: number; l: number; c: number } | undefined, curDay: number | undefined;
  for (let i = 0; i < n; i++) {
    const d = dayOf(t[i]);
    if (d !== curDay) { prev = cur; cur = { h: h[i], l: l[i], c: c[i] }; curDay = d; }
    else { cur!.h = Math.max(cur!.h, h[i]); cur!.l = Math.min(cur!.l, l[i]); cur!.c = c[i]; }
    if (prev) {
      const p = (prev.h + prev.l + prev.c) / 3, w = prev.h - prev.l;
      out.p[i] = p; out.r1[i] = 2 * p - prev.l; out.s1[i] = 2 * p - prev.h; out.r2[i] = p + w; out.s2[i] = p - w;
    }
  }
  return out;
}

/**
 * The swing highs and lows: a bar whose high is above the `k` bars before it and not below the `k` bars after it
 * (a flat top is marked once, at its first bar), and the same for the lows. A swing is known only `k` bars after
 * its own bar, so the last `k` bars are never marked.
 */
export function swings(high: number[], low: number[], k: number): { highs: number[]; lows: number[] } {
  const highs: number[] = [], lows: number[] = [];
  if (k < 1) return { highs, lows };
  for (let i = k; i + k < high.length; i++) {
    let isHigh = true, isLow = true;
    for (let j = 1; j <= k && (isHigh || isLow); j++) {
      if (!(high[i] > high[i - j] && high[i] >= high[i + j])) isHigh = false;
      if (!(low[i] < low[i - j] && low[i] <= low[i + j])) isLow = false;
    }
    if (isHigh) highs.push(i);
    if (isLow) lows.push(i);
  }
  return { highs, lows };
}

// ---- The catalog the screen offers ----

/** A line by bar. `values` may run past the last bar (the leading spans of 一目均衡表): the chart draws those in its room right of the last bar. */
export type Series = { label: string; values: number[]; colour: string; style?: "line" | "dash" | "dotted" | "dots" | "hist" };
/** What one indicator draws: lines, a band filled between two of them, swing marks, and for a pane its scale. */
export type Drawn = {
  series: Series[];
  fills?: { upper: number[]; lower: number[]; colour: string }[];
  marks?: { highs: number[]; lows: number[] };
  /** Levels of the highs and lows shown (Fibonacci): ratios from the high (0) to the low (1). */
  levels?: number[];
};
export type Param = { readonly label: string; value: number; min: number; max: number; step?: number };

// ---- How the lines look (colour, kind of line, the band) ----
// Display only: the values drawn are the same whatever the look is, and nothing here reaches a formula or a Strategy.

/** The kind of a line the screen lets one choose. */
export type Dash = "line" | "dash" | "dotted";
export const DASHES: { id: Dash; readonly label: string }[] = [{ id: "line", get label() { return t("ind.dash.line"); } }, { id: "dash", get label() { return t("ind.dash.dash"); } }, { id: "dotted", get label() { return t("ind.dash.dotted"); } }];
/** One line of an indicator that can be shown or hidden, coloured and set to a kind of line on its own (the upper and the lower of a pair go together). */
export type RowDef = {
  key: string; readonly label: string; colour: string; dash: Dash; on: boolean;
  /** The parameter holding its multiple: drawn at +x and −x of the centre. Without one, it is the centre line. */
  mult?: number;
  /** What follows the multiple in its name (σ). */
  unit?: string;
  /** The only line of an indicator (a moving average): always drawn while the indicator is on, so there is no box to switch it. */
  fixed?: boolean;
};
/** The band filled between a pair of rows; `range` is the row whose multiple bounds it, which stays as chosen whether that row's lines are shown or not. */
export type FillDef = {
  colour: string; opacity: number; on: boolean;
  /** The row bounding the band; none where the band is between two lines of its own (the cloud of 一目均衡表). */
  range?: string;
  /** What the screen says of it, whole (so that each is a literal of the source). */
  words: { readonly on: string; readonly range: string; readonly colour: string; readonly opacity: string };
};
/** The look an indicator's overlay holds (only what was changed from the catalog's). */
export type Look = { rows?: Record<string, { on?: boolean; colour?: string; dash?: Dash }>; fill?: { on?: boolean; colour?: string; opacity?: number; range?: string } };
/** The look with every blank filled from the catalog. */
export type RowLook = { on: boolean; colour: string; dash: Dash };
export type FillLook = { on: boolean; colour: string; opacity: number; range?: string };
export type LookOf = { rows: Record<string, RowLook>; fill?: FillLook };
export const HEX = /^#[0-9a-f]{6}$/i;
/** `#rrggbb` and a percent as the `rgba(…)` the canvas fills with. */
export function fillColour(colour: string, percent: number): string {
  const n = parseInt(colour.slice(1), 16);
  return `rgba(${n >> 16 & 255},${n >> 8 & 255},${n & 255},${Number((percent / 100).toFixed(4))})`;
}

export type IndicatorDef = {
  id: string; readonly name: string; where: "price" | "pane"; params: Param[];
  /** A pane's fixed scale and its guide lines; without them the scale follows the values shown. */
  range?: [number, number]; guides?: number[];
  /** A log scale over `range` (values outside it held at its ends), its guide lines labelled with their values. */
  log?: boolean;
  /** What it is, for the help fold. */
  readonly help: string;
  /** The lines one can switch on and off, colour and set a kind of line for, and the band between a pair of them (the settings screen is made from these). */
  rows?: RowDef[]; fill?: FillDef;
  /** The version of what its overlay entry keeps; an entry of an older one (none) is carried over by `fromOld`. */
  version?: number;
  fromOld?: (p: number[]) => { p: number[]; look: Look };
  draw: (b: { t: number[]; o: number[]; h: number[]; l: number[]; c: number[]; daily: boolean;
    /** Each bar's spread in pips (the close's ASK − BID, as the formula's m.spread), when the bars are a pair's. */
    spread?: number[] }, p: number[], look: LookOf) => Drawn;
};

/** The one line of an indicator that has no more than one: its colour and kind of line are the look's. */
const oneLine = (colour: string): RowDef[] => [{ key: "line", get label() { return t("ind.row.line"); }, colour, dash: "line", on: true, fixed: true }];
/** A series as the look says (none while its row is switched off). */
const rowSeries = (look: LookOf, key: string, label: string | (() => string), values: number[]): Series[] => {
  const r = look.rows[key];
  return r.on ? [{ label: typeof label === "function" ? label() : label, values, colour: r.colour, style: r.dash }] : [];
};

const C = { a: "#7c3aed", aLight: "#a78bfa", b: "#0f766e", c: "#b45309", d: "#be185d", e: "#4b5563", band: "rgba(124,58,237,.08)", blue: "#315c9b" };

export const INDICATORS: IndicatorDef[] = [
  { id: "sma", name: "SMA", where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 1, max: 1000 }], get help() { return t("ind.sma.help"); }, rows: oneLine(C.a),
    draw: (b, [n], look) => ({ series: rowSeries(look, "line", `SMA${n}`, sma(b.c, n)) }) },
  { id: "sma2", get name() { return t("ind.sma2.name"); }, where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 75, min: 1, max: 1000 }], get help() { return t("ind.sma2.help"); }, rows: oneLine(C.c),
    draw: (b, [n], look) => ({ series: rowSeries(look, "line", `SMA${n}`, sma(b.c, n)) }) },
  { id: "ema", name: "EMA", where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 50, min: 1, max: 1000 }], get help() { return t("ind.ema.help"); }, rows: oneLine(C.b),
    draw: (b, [n], look) => ({ series: rowSeries(look, "line", `EMA${n}`, ema(b.c, n)) }) },
  { id: "wma", name: "WMA", where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 1, max: 500 }], get help() { return t("ind.wma.help"); }, rows: oneLine(C.d),
    draw: (b, [n], look) => ({ series: rowSeries(look, "line", `WMA${n}`, wma(b.c, n)) }) },
  // 2026-12-18 the user: ボリバンSIGMA2以上も表示したいなぁ (up to two more σ lines beside the band, 0 = none).
  // 2026-12-27 (chatgpt, from オーナー): the centre and each σ line on and off by itself (no 0 to type), a colour and a kind of line
  // for each, and the band on its own (its colour, its opacity, which σ bounds it). The three σ are now three multiples (1・2・3 at first) of
  // their own; an overlay kept as it was (a σ, and two more σ read as 0 = none) is carried over by `fromOld`.
  { id: "bb", get name() { return t("ind.bb.name"); }, where: "price", version: 2,
    params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 2, max: 500 }, { get label() { return t("ind.sigma1"); }, value: 1, min: 0.1, max: 5, step: 0.1 },
      { get label() { return t("ind.sigma2"); }, value: 2, min: 0.1, max: 5, step: 0.1 }, { get label() { return t("ind.sigma3"); }, value: 3, min: 0.1, max: 5, step: 0.1 }],
    rows: [{ key: "mid", get label() { return t("ind.row.mid"); }, colour: "#6b7280", dash: "dash", on: true },
      { key: "s1", get label() { return t("ind.sigma1"); }, colour: "#16a34a", dash: "line", on: false, mult: 1, unit: "σ" },
      { key: "s2", get label() { return t("ind.sigma2"); }, colour: "#2563eb", dash: "line", on: true, mult: 2, unit: "σ" },
      { key: "s3", get label() { return t("ind.sigma3"); }, colour: "#ea580c", dash: "line", on: false, mult: 3, unit: "σ" }],
    fill: { colour: "#2563eb", opacity: 10, on: true, range: "s2", words: { get on() { return t("ind.bbFill.on"); }, get range() { return t("ind.bbFill.range"); }, get colour() { return t("ind.bbFill.colour"); }, get opacity() { return t("ind.bbFill.opacity"); } } },
    get help() { return t("ind.bb.help"); },
    fromOld: p => {
      const num = (i: number, ok: (v: number) => boolean, d: number) => { const v = p[i]; return typeof v === "number" && Number.isFinite(v) && ok(v) ? v : d; };
      const k = num(1, v => v >= 0.5 && v <= 5, 2);
      const asked = [k, ...new Set([num(2, v => v >= 0 && v <= 5, 0), num(3, v => v >= 0 && v <= 5, 0)].filter(x => x > 0 && x !== k))];
      // Each multiple goes to the row of the same default (1・2・3), the rest to the rows left.
      const slot: (number | undefined)[] = [undefined, undefined, undefined];
      for (const x of asked) if ([1, 2, 3].includes(x) && slot[x - 1] === undefined) slot[x - 1] = x;
      for (const x of asked) if (!slot.includes(x)) slot[slot.indexOf(undefined)] = x;
      const key = (i: number) => `s${i + 1}`;
      return {
        p: [num(0, v => Number.isInteger(v) && v >= 2 && v <= 500, 20), ...slot.map((v, i) => v ?? i + 1)],
        look: { rows: Object.fromEntries(slot.map((v, i) => [key(i), { on: v !== undefined }])), fill: { range: key(slot.indexOf(k)) } },
      };
    },
    draw: (b, p, look) => {
      const m = sma(b.c, p[0]), s = stdev(b.c, p[0]), at = (x: number) => m.map((v, i) => v + x * s[i]);
      const series: Series[] = [];
      const mid = look.rows.mid;
      if (mid.on) series.push({ label: t("ind.s.bbMid", { n: p[0] }), values: m, colour: mid.colour, style: mid.dash });
      for (const [i, key] of ["s1", "s2", "s3"].entries()) {
        const r = look.rows[key], x = p[i + 1];
        if (r.on) series.push({ label: `BB+${x}σ`, values: at(x), colour: r.colour, style: r.dash }, { label: `BB−${x}σ`, values: at(-x), colour: r.colour, style: r.dash });
      }
      const f = look.fill, at2 = f && p[1 + ["s1", "s2", "s3"].indexOf(f.range!)];
      return { series, fills: f?.on && at2 ? [{ upper: at(at2), lower: at(-at2), colour: fillColour(f.colour, f.opacity) }] : [] };
    } },
  { id: "env", get name() { return t("ind.env.name"); }, where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 25, min: 1, max: 500 }, { label: "%", value: 1, min: 0.05, max: 20, step: 0.05 }],
    get help() { return t("ind.env.help"); },
    draw: (b, [n, pct]) => { const m = sma(b.c, n); return { series: [{ label: `ENV+${pct}%`, values: m.map(v => v * (1 + pct / 100)), colour: C.c, style: "dash" }, { label: `ENV−${pct}%`, values: m.map(v => v * (1 - pct / 100)), colour: C.c, style: "dash" }] }; } },
  { id: "kc", get name() { return t("ind.kc.name"); }, where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 2, max: 500 }, { get label() { return t("ind.p.atrMult"); }, value: 2, min: 0.5, max: 5, step: 0.5 }],
    get help() { return t("ind.kc.help"); },
    draw: (b, [n, k]) => { const m = ema(b.c, n), a = rma(trueRange(b.h, b.l, b.c), n), u = m.map((v, i) => v + k * a[i]), lo = m.map((v, i) => v - k * a[i]);
      return { series: [{ label: t("ind.s.kcMid", { n }), values: m, colour: C.b, style: "dash" }, { label: t("ind.s.kcUpper"), values: u, colour: C.b }, { label: t("ind.s.kcLower"), values: lo, colour: C.b }], fills: [{ upper: u, lower: lo, colour: "rgba(15,118,110,.07)" }] }; } },
  { id: "dc", get name() { return t("ind.dc.name"); }, where: "price", params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 2, max: 500 }],
    get help() { return t("ind.dc.help"); },
    draw: (b, [n]) => { const u = highest(b.h, n), lo = lowest(b.l, n); return { series: [{ label: t("ind.s.dcUpper", { n }), values: u, colour: C.d }, { label: t("ind.s.dcLower", { n }), values: lo, colour: C.d }] }; } },
  { id: "ichimoku", get name() { return t("ind.ichimoku.name"); }, where: "price", params: [{ get label() { return t("ind.p.tenkan"); }, value: 9, min: 1, max: 200 }, { get label() { return t("ind.p.kijun"); }, value: 26, min: 1, max: 200 }, { get label() { return t("ind.row.senkou2"); }, value: 52, min: 1, max: 400 }],
    get help() { return t("ind.ichimoku.help"); },
    rows: [{ key: "tenkan", get label() { return t("ind.row.tenkan"); }, colour: "#dc2626", dash: "line", on: true }, { key: "kijun", get label() { return t("ind.row.kijun"); }, colour: C.blue, dash: "line", on: true },
      { key: "senkou1", get label() { return t("ind.row.senkou1"); }, colour: "#16a34a", dash: "line", on: true }, { key: "senkou2", get label() { return t("ind.row.senkou2"); }, colour: C.c, dash: "line", on: true },
      { key: "chikou", get label() { return t("ind.row.chikou"); }, colour: C.e, dash: "dash", on: true }],
    fill: { colour: "#16a34a", opacity: 8, on: true, words: { get on() { return t("ind.cloudFill.on"); }, get range() { return t("ind.cloudFill.range"); }, get colour() { return t("ind.cloudFill.colour"); }, get opacity() { return t("ind.cloudFill.opacity"); } } },
    draw: (b, [conv, k, s], look) => {
      const mid = (n: number) => { const hi = highest(b.h, n), lo = lowest(b.l, n); return hi.map((v, i) => (v + lo[i]) / 2); };
      // 「当日を1本目と数えて基準の本数目」: led k−1 bars ahead (lagged k−1 back), as the QQL guide writes it with lag(…, 25).
      // The last k−1 values go past the last bar, into the chart's room on the right.
      const d = Math.max(0, k - 1), lead = (x: number[]) => [...shift(x, d), ...x.slice(x.length - Math.min(d, x.length))];
      const tenkan = mid(conv), kijun = mid(k), a = lead(tenkan.map((v, i) => (v + kijun[i]) / 2)), bb = lead(mid(s));
      const f = look.fill;
      return { series: [...rowSeries(look, "tenkan", () => t("ind.row.tenkan"), tenkan), ...rowSeries(look, "kijun", () => t("ind.row.kijun"), kijun), ...rowSeries(look, "senkou1", () => t("ind.row.senkou1"), a),
        ...rowSeries(look, "senkou2", () => t("ind.row.senkou2"), bb), ...rowSeries(look, "chikou", () => t("ind.row.chikou"), shift(b.c, -d))],
        fills: f?.on ? [{ upper: a, lower: bb, colour: fillColour(f.colour, f.opacity) }] : [] };
    } },
  { id: "psar", get name() { return t("ind.psar.name"); }, where: "price", params: [{ get label() { return t("ind.p.accel"); }, value: 0.02, min: 0.005, max: 0.2, step: 0.005 }, { get label() { return t("ind.p.max"); }, value: 0.2, min: 0.05, max: 1, step: 0.05 }],
    get help() { return t("ind.psar.help"); },
    draw: (b, [step, max]) => ({ series: [{ label: "SAR", values: psar(b.h, b.l, step, max), colour: C.d, style: "dots" }] }) },
  { id: "pivot", get name() { return t("ind.pivot.name"); }, where: "price", params: [], get help() { return t("ind.pivot.help"); },
    draw: b => { const p = pivots(b.t, b.h, b.l, b.c, b.daily);
      return { series: [{ label: "P", values: p.p, colour: C.e }, { label: "R1", values: p.r1, colour: C.blue, style: "dash" }, { label: "R2", values: p.r2, colour: C.blue, style: "dash" }, { label: "S1", values: p.s1, colour: C.c, style: "dash" }, { label: "S2", values: p.s2, colour: C.c, style: "dash" }] }; } },
  { id: "fib", get name() { return t("ind.fib.name"); }, where: "price", params: [], get help() { return t("ind.fib.help"); },
    draw: () => ({ series: [], levels: [0, 0.236, 0.382, 0.5, 0.618, 0.786, 1] }) },
  { id: "swing", get name() { return t("ind.swing.name"); }, where: "price", params: [{ get label() { return t("ind.p.swing"); }, value: 5, min: 1, max: 50 }],
    get help() { return t("ind.swing.help"); },
    draw: (b, [k]) => ({ series: [], marks: swings(b.h, b.l, k) }) },
  // Panes.
  { id: "macd", name: "MACD", where: "pane", params: [{ get label() { return t("ind.p.fast"); }, value: 12, min: 1, max: 200 }, { get label() { return t("ind.p.slow"); }, value: 26, min: 1, max: 400 }, { get label() { return t("ind.p.signal"); }, value: 9, min: 1, max: 200 }], guides: [0],
    get help() { return t("ind.macd.help"); },
    draw: (b, [f, s, g]) => { const m = macd(b.c, f, s, g); return { series: [{ label: t("ind.s.hist"), values: m.hist, colour: C.blue, style: "hist" }, { label: "MACD", values: m.macd, colour: C.blue }, { label: t("ind.p.signal"), values: m.signal, colour: C.c }] }; } },
  { id: "rsi", name: "RSI", where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 14, min: 2, max: 200 }], range: [0, 100], guides: [30, 50, 70],
    get help() { return t("ind.rsi.help"); },
    draw: (b, [n]) => ({ series: [{ label: `RSI${n}`, values: rsi(b.c, n), colour: C.a }] }) },
  { id: "stoch", get name() { return t("ind.stoch.name"); }, where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 14, min: 2, max: 200 }, { label: "%K", value: 3, min: 1, max: 50 }, { label: "%D", value: 3, min: 1, max: 50 }], range: [0, 100], guides: [20, 80],
    get help() { return t("ind.stoch.help"); },
    draw: (b, [n, k, d]) => { const s = stochastic(b.h, b.l, b.c, n, k, d); return { series: [{ label: "%K", values: s.k, colour: C.blue }, { label: "%D", values: s.d, colour: C.c }] }; } },
  { id: "wr", get name() { return t("ind.wr.name"); }, where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 14, min: 2, max: 200 }], range: [-100, 0], guides: [-80, -20],
    get help() { return t("ind.wr.help"); },
    draw: (b, [n]) => ({ series: [{ label: `%R${n}`, values: williams(b.h, b.l, b.c, n), colour: C.d }] }) },
  { id: "cci", name: "CCI", where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 20, min: 2, max: 200 }], guides: [-100, 0, 100],
    get help() { return t("ind.cci.help"); },
    draw: (b, [n]) => ({ series: [{ label: `CCI${n}`, values: cci(b.h, b.l, b.c, n), colour: C.b }] }) },
  { id: "roc", get name() { return t("ind.roc.name"); }, where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 12, min: 1, max: 500 }], guides: [0],
    get help() { return t("ind.roc.help"); },
    draw: (b, [n]) => ({ series: [{ label: `ROC${n}`, values: roc(b.c, n), colour: C.c }] }) },
  { id: "atr", name: "ATR", where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 14, min: 1, max: 200 }],
    get help() { return t("ind.atr.help"); },
    draw: (b, [n]) => ({ series: [{ label: `ATR${n}`, values: rma(trueRange(b.h, b.l, b.c), n), colour: C.e }] }) },
  { id: "adx", name: "ADX / DMI", where: "pane", params: [{ get label() { return t("ind.p.count"); }, value: 14, min: 2, max: 200 }], range: [0, 100], guides: [25],
    get help() { return t("ind.adx.help"); },
    draw: (b, [n]) => { const a = adx(b.h, b.l, b.c, n); return { series: [{ label: "ADX", values: a.adx, colour: C.e }, { label: "+DI", values: a.plus, colour: C.blue }, { label: "−DI", values: a.minus, colour: C.c }] }; } },
  // 2026-11-28, asked to show the spread as a graph. The close's ASK − BID, the same value as the formula's m.spread.
  // 2026-11-28 the user: 高さ自動は使いにくい、対数スケールにしたい (the early-morning 16 pips flattened the usual 0.2〜0.5).
  { id: "spread", get name() { return t("ind.spread.name"); }, where: "pane", params: [], range: [0.1, 50], guides: [0.3, 1, 3, 10], log: true,
    get help() { return t("ind.spread.help"); },
    draw: b => ({ series: b.spread ? [{ label: t("ind.s.spread"), values: b.spread, colour: C.e, style: "hist" }] : [] }) },
];
export const indicatorOf = (id: string) => INDICATORS.find(d => d.id === id);

/** The indicators switched on, each with its parameters (kept on the device). */
export type Overlay = Record<string, { on: boolean; p: number[]; /** The version of what it keeps (an indicator with a look). */ v?: number; look?: Look }>;
export const OVERLAY: Overlay = {};

/** Parameters of an indicator as the overlay holds them, or its defaults. */
export function paramsOf(o: Overlay, d: IndicatorDef): number[] {
  const kept = o[d.id]?.p;
  return d.params.map((q, i) => {
    const v = kept?.[i];
    return typeof v === "number" && Number.isFinite(v) && v >= q.min && v <= q.max && (q.step !== undefined || Number.isInteger(v)) ? v : q.value;
  });
}

/** The look of an indicator as the overlay holds it, every blank filled from the catalog (a colour that is not `#rrggbb`, an unknown kind of line or row fall back). */
export function lookOf(o: Overlay, d: IndicatorDef): LookOf {
  const kept = o[d.id]?.look;
  const rows: Record<string, RowLook> = {};
  for (const r of d.rows ?? []) {
    const x = kept?.rows?.[r.key];
    rows[r.key] = {
      on: r.fixed ? true : typeof x?.on === "boolean" ? x.on : r.on,
      colour: typeof x?.colour === "string" && HEX.test(x.colour) ? x.colour.toLowerCase() : r.colour,
      dash: DASHES.some(q => q.id === x?.dash) ? x!.dash! : r.dash,
    };
  }
  const f = d.fill, x = kept?.fill;
  if (!f) return { rows };
  const op = x?.opacity;
  return { rows, fill: {
    on: typeof x?.on === "boolean" ? x.on : f.on,
    colour: typeof x?.colour === "string" && HEX.test(x.colour) ? x.colour.toLowerCase() : f.colour,
    opacity: typeof op === "number" && Number.isFinite(op) && op >= 0 && op <= 100 ? Math.round(op) : f.opacity,
    range: f.range === undefined ? undefined : typeof x?.range === "string" && d.rows?.some(r => r.key === x.range && r.mult !== undefined) ? x.range : f.range,
  } };
}

/** What of a look read back from text is usable (the rest is left out, so the catalog's shows). */
function cleanLook(v: unknown, d: IndicatorDef): Look | undefined {
  if (!v || typeof v !== "object") return undefined;
  const kept: Overlay = { [d.id]: { on: false, p: [], look: v as Look } }, got = lookOf(kept, d), raw = v as Look;
  const out: Look = {};
  for (const r of d.rows ?? []) {
    const x = raw.rows?.[r.key], y = got.rows[r.key];
    if (!x || typeof x !== "object") continue;
    const part = { ...(typeof x.on === "boolean" && !r.fixed ? { on: y.on } : {}), ...(x.colour !== undefined && HEX.test(String(x.colour)) ? { colour: y.colour } : {}), ...(DASHES.some(q => q.id === x.dash) ? { dash: y.dash } : {}) };
    if (Object.keys(part).length) (out.rows ??= {})[r.key] = part;
  }
  const f = raw.fill;
  if (got.fill && f && typeof f === "object") {
    const part = { ...(typeof f.on === "boolean" ? { on: got.fill.on } : {}), ...(f.colour !== undefined && HEX.test(String(f.colour)) ? { colour: got.fill.colour } : {}),
      ...(typeof f.opacity === "number" && got.fill.opacity === Math.round(f.opacity) ? { opacity: got.fill.opacity } : {}), ...(got.fill.range !== undefined && f.range === got.fill.range ? { range: got.fill.range } : {}) };
    if (Object.keys(part).length) out.fill = part;
  }
  return out.rows || out.fill ? out : undefined;
}

/** An overlay read back from text (what was kept on the device); unknown indicators and odd values fall back. */
export function overlayOf(text: string | undefined): Overlay {
  let v: unknown;
  try { v = JSON.parse(text ?? ""); } catch { return OVERLAY; }
  if (!v || typeof v !== "object" || Array.isArray(v)) return OVERLAY;
  const out: Overlay = {};
  for (const d of INDICATORS) {
    const x = (v as Record<string, { on?: unknown; p?: unknown; v?: unknown; look?: unknown }>)[d.id];
    if (!x || typeof x !== "object") continue;
    const raw = Array.isArray(x.p) ? x.p as number[] : [];
    // Kept by an older version of what it keeps: carried over (the lines and band as they were), not read as the new numbers.
    const old = d.version !== undefined && d.fromOld && x.v !== d.version ? d.fromOld(raw) : undefined;
    const p = paramsOf({ [d.id]: { on: false, p: old ? old.p : raw } }, d);
    const look = cleanLook(old ? old.look : x.look, d);
    out[d.id] = { on: x.on === true, p, ...(d.version !== undefined ? { v: d.version } : {}), ...(look ? { look } : {}) };
  }
  return out;
}

/** The drawings of the indicators switched on, over one set of bars, in the catalog's order. */
export type Lines = { def: IndicatorDef; p: number[]; drawn: Drawn }[];
export function linesOf(t: number[], ohlc: number[][], o: Overlay, daily: boolean, spread?: number[]): Lines {
  const b = { t, o: ohlc[0], h: ohlc[1], l: ohlc[2], c: ohlc[3], daily, spread };
  return INDICATORS.filter(d => o[d.id]?.on).map(d => { const p = paramsOf(o, d); return { def: d, p, drawn: d.draw(b, p, lookOf(o, d)) }; });
}
