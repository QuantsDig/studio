// The numbers written in an FX Strategy's rules, and the fx_trial_vary query (qql.md 2.11c) that tries some of them at other values.
// A number chosen is written over by a name everywhere it is written (the same number in both sides' stop loss moves together),
// and the name is varied. A stop loss or take profit is a field of its own: the name alone is written there (`"stop_loss": "w"`).
// The rules are written into the query: a saved Strategy's rules do not read the names.

import type { FxRules } from "./api";
import { readTime, type FxHours } from "./fxHours";
import { getLang, keyOf, t, type MessageKey } from "./i18n";
import { dotSep } from "./varyText";

/** A number of the rules (or a time of the hours: `time`, its text `HH:MM` and its value the minutes since 00:00 in Japan). */
export type RuleNumber = { text: string; value: number; places: string[]; name: string; time?: boolean;
  /** What the number is, in words from where it is first written (`fast の ema の期間`, `買いの入り: m.hour と比べる数`). */
  label: string;
  /** Written as a `$名前: 数` in the script (it has a name of its own). */
  named?: boolean;
  /** That `$名前`, as the script writes it (a write-back goes to it by this name, not by the number's text). */
  param?: string };
export type VaryPick = { text: string; name: string; values: number[]; /** With `sample`: the range itself (qql.md 2.11c). */ range?: VaryRange };
/** A name's range for `sample`: whole numbers (`whole`), or the values `step` apart from `from`; else any value in it. */
export type VaryRange = { from: number; to: number; whole?: boolean; step?: number };

/** A number written alone (not part of a name, `m.`'s field or a longer number). */
const NUMBER = /(?<![A-Za-z0-9_.$])\d+(?:\.\d+)?(?![A-Za-z0-9_.])/g;
/**
 * Whether the number at `at` is the `k` of a `prev(name, k)` (a `carry` row, dsl.md 3章): how many bars back, a digit of the
 * language and not a size. It stays as written: not offered to move, not named, not written over (as the Service's auto).
 */
export const barsBack = (text: string, at: number) => /(?<![A-Za-z0-9_.])prev\s*\(\s*[A-Za-z_][A-Za-z0-9_]*\s*,\s*$/.test(text.slice(0, at));
/** `text` with each number matched by `pattern` that is not a `prev`'s k replaced. */
const replaceNumbers = (text: string, pattern: RegExp, by: (m: string) => string) =>
  text.replace(pattern, (m: string, ...rest: unknown[]) => { const at = rest.find(x => typeof x === "number") as number; return barsBack(text, at) ? m : by(m); });
const exact = (text: string) => new RegExp(`(?<![A-Za-z0-9_.$])${text.replace(".", "\\.")}(?![A-Za-z0-9_.])`, "g");
const SIDES: readonly (readonly [string, MessageKey])[] = [["long", keyOf("vrun.side.long")], ["short", keyOf("vrun.side.short")]];
const PARTS: readonly (readonly [string, MessageKey])[] = [["entry", keyOf("vrun.part.entry")], ["exit", keyOf("vrun.part.exit")]];
/** A label starts with a capital in English (its parts are written small to sit inside a place's name). */
const cap = (text: string) => getLang() === "en" ? text.charAt(0).toUpperCase() + text.slice(1) : text;
/** The fields written as a number of their own (the Service takes a name there: the widths since, the bars held since). */
const WIDTHS: readonly (readonly [string, MessageKey])[] = [["stop_loss", keyOf("vrun.width.stopLoss")], ["take_profit", keyOf("vrun.width.takeProfit")], ["max_bars", keyOf("vrun.width.maxBars")]];
/** The times of the hours (the Service takes a name there since, its value the minutes since 00:00 in Japan). */
const TIMES: readonly (readonly [string, MessageKey])[] = [["entry_start", keyOf("vrun.time.entryStart")], ["entry_end", keyOf("vrun.time.entryEnd")], ["flat", keyOf("vrun.time.flat")]];

type Spot = { text: string; place: string; key: string; label: string };

/** The functions whose argument at this place (from 0) is a length of bars: named `の期間`. */
const PERIOD_AT: Record<string, number> = {
  ema: 1, sma: 1, wma: 1, rma: 1, rsi: 1, rolling_mean: 1, rolling_std: 1, rolling_sum: 1, rolling_max: 1, rolling_min: 1, highest: 1, lowest: 1,
  stdev: 1, roc: 1, momentum: 1, change: 1, lag: 1, shift: 1, atr: 0, adx: 0, cci: 0, williams_r: 0,
};

/** What a number written at `at` in an expression is: a value compared with something, or an argument of a call (else plain). */
export function meaningOf(expr: string, at: number, length: number): string {
  const left = expr.slice(0, at), right = expr.slice(at + length);
  const before = /([A-Za-z_][\w.]*(?:\([^()]*\))?)\s*(==|!=|>=|<=|>|<)\s*$/.exec(left);
  if (before) return t("vrun.cmp", { x: before[1] });
  const after = /^\s*(==|!=|>=|<=|>|<)\s*([A-Za-z_][\w.]*(?:\([^()]*\))?)/.exec(right);
  if (after) return t("vrun.cmp", { x: after[2] });
  // The call around it: back to the "(" not closed, counting the commas at its own depth.
  let depth = 0, commas = 0;
  for (let i = left.length - 1; i >= 0; i--) {
    const c = left[i];
    if (c === ")") depth++;
    else if (c === "(") {
      if (depth === 0) {
        const fn = /([A-Za-z_][\w.]*)\s*$/.exec(left.slice(0, i))?.[1];
        if (!fn) break;
        const bare = fn.replace(/^.*\./, "");
        return PERIOD_AT[bare] === commas ? t("vrun.period", { fn: bare }) : t("vrun.argN", { fn: bare, n: commas + 1 });
      }
      depth--;
    } else if (c === "," && depth === 0) commas++;
  }
  return t("vrun.inExpr");
}

function spots(rules: FxRules, described: Described): Spot[] {
  const out: Spot[] = [];
  // A variable with an @comment is named by it.
  const said = (name: string) => described.variables?.find(v => v.name === name)?.comment ?? name;
  const read = (v: unknown, place: string, key: string, label: (meaning: string) => string) => {
    if (typeof v === "string") for (const m of v.matchAll(NUMBER)) if (!barsBack(v, m.index!)) out.push({ text: m[0], place, key, label: cap(label(meaningOf(v, m.index!, m[0].length))) });
  };
  for (const [name, text] of Object.entries(rules.let ?? {})) read(text, t("vrun.letPlace", { name }), name, meaning => t("vrun.letLabel", { name: said(name), meaning }));
  for (const [side, sideKey] of SIDES) {
    const s = rules[side as "long" | "short"] as Record<string, unknown> | null | undefined;
    if (!s) continue;
    const sideName = t(sideKey);
    for (const [part, partKey] of PARTS) read(s[part], t("vrun.place", { side: sideName, part: t(partKey) }), `${side}_${part}`, meaning => t("vrun.partLabel", { part: t(partKey), meaning }));
    for (const [part, partKey] of WIDTHS) {
      const v = s[part];
      if (typeof v === "number" && Number.isFinite(v)) out.push({ text: String(v), place: t("vrun.place", { side: sideName, part: t(partKey) }), key: part, label: cap(part === "max_bars" ? t(partKey) : t("vrun.widthLabel", { part: t(partKey) })) });
    }
  }
  return out;
}

/** Every word the rules read, so a new name does not take one. */
function words(rules: FxRules): Set<string> {
  const all = new Set(Object.keys(rules.let ?? {}));
  const add = (v: unknown) => { if (typeof v === "string") for (const m of v.matchAll(/[A-Za-z_][A-Za-z0-9_]*/g)) all.add(m[0]); };
  Object.values(rules.let ?? {}).forEach(add);
  for (const [side] of SIDES) { const s = rules[side as "long" | "short"] as Record<string, unknown> | null | undefined; if (s) Object.values(s).forEach(add); }
  return all;
}

/**
 * The numbers the rules write, each once with where it is written, in the order first written, and a name to vary it by (from
 * where it is: `fast_n` when only in `fast`'s expression, `stop_loss` when only in the stop losses, else `n1`, `n2`…).
 */
/** What the script says of its numbers and variables (strategy.md 2.2b, `$名前: 数` and `@comment`), from the analysis. */
export type Described = { parameters?: { name: string; value?: unknown; comment?: string | null }[]; variables?: { name: string; comment?: string | null }[] };

export function ruleNumbers(rules: FxRules, hours?: FxHours, described: Described = {}): RuleNumber[] {
  const byText = new Map<string, { places: string[]; keys: Set<string>; label: string }>();
  for (const s of spots(rules, described)) {
    const at = byText.get(s.text) ?? { places: [], keys: new Set<string>(), label: s.label };
    if (!at.places.includes(s.place)) at.places.push(s.place);
    at.keys.add(s.key);
    byText.set(s.text, at);
  }
  const taken = words(rules);
  let k = 0;
  // Each `$名前` names one number: as written first, else by value among those not taken (s46: `$rsi_period: 4` and `$calm_ratio: 4.0`
  // have the same value; both were named rsi_period, and a write-back by text put calm_ratio's value in rsi_period, 2026-12-17 本番).
  const params = (described.parameters ?? []).filter(p => typeof p.value === "number");
  const usedParams = new Set<string>();
  const texts = [...byText.keys()];
  const exact = new Map<string, (typeof params)[number]>();
  for (const p of params) { const t = texts.find(x => x === numberText(p.value as number) && !exact.has(x)); if (t) { exact.set(t, p); usedParams.add(p.name); } }
  const numbers = [...byText].map(([text, at]) => {
    const one = at.keys.size === 1 ? [...at.keys][0] : undefined;
    // A number the script names (`$名前: 数`): its name and its @comment. The rules have it written as the number (the analysis puts it in).
    // By value: `$band_width: 2.0` is written 2.0 in the rules and comes back from the analysis as 2.
    const named = exact.get(text) ?? params.find(p => !usedParams.has(p.name) && p.value === Number(text));
    if (named) usedParams.add(named.name);
    let base = named && /^[A-Za-z_]\w*$/.test(named.name) ? named.name
      : one && (rules.let ?? {})[one] !== undefined ? `${one}_n` : one && WIDTHS.some(([w]) => w === one) ? one : `n${++k}`;
    while (taken.has(base)) base = `${base}_`;
    taken.add(base);
    return { text, value: Number(text), places: at.places, name: base, label: named ? named.comment ?? `$${named.name}` : at.label, ...(named ? { named: true, param: named.name } : {}) };
  });
  return [...numbers, ...hourTimes(hours, taken)];
}

const minutesOf = (t: string) => Number(t.slice(0, 2)) * 60 + Number(t.slice(3, 5));
/** Minutes since 00:00 as `HH:MM`. */
export const timeText = (minutes: number) => `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;

/** The times the hours write, each once (the end and the time to close at the same time move together), named as the numbers are. */
function hourTimes(hours: FxHours | undefined, taken: Set<string>): RuleNumber[] {
  if (!hours) return [];
  const byText = new Map<string, { places: string[]; keys: Set<string> }>();
  const add = (t: string, key: string, place: string) => {
    const at = byText.get(t) ?? { places: [], keys: new Set<string>() };
    if (!at.places.includes(place)) at.places.push(place);
    at.keys.add(key);
    byText.set(t, at);
  };
  const [start, end, flat] = TIMES;
  for (const [s, e] of hours.entry_jst ?? []) { add(s, start[0], t(start[1])); add(e, end[0], t(end[1])); }
  if (hours.flat_jst) add(hours.flat_jst, flat[0], t(flat[1]));
  let k = 0;
  return [...byText].map(([text, at]) => {
    let base = at.keys.size === 1 ? `${[...at.keys][0]}_min` : `time${++k}_min`;
    while (taken.has(base)) base = `${base}_`;
    taken.add(base);
    return { text, value: minutesOf(text), places: at.places, name: base, time: true, label: cap(t("vrun.timeLabel", { places: at.places.join(dotSep()) })) };
  });
}

/** The hours with each time picked written over by its name. */
export function hoursWithNames(hours: FxHours, picks: { text: string; name: string }[]): Record<string, unknown> {
  const put = (t: string) => picks.find(p => p.text === t)?.name ?? t;
  return { ...(hours.entry_jst ? { entry_jst: hours.entry_jst.map(([s, e]) => [put(s), put(e)]) } : {}), ...(hours.flat_jst ? { flat_jst: put(hours.flat_jst) } : {}) };
}

/** The rules with each number picked written over by its name (in every place it is written). */
export function rulesWithNames(rules: FxRules, picks: { text: string; name: string }[]): Pick<FxRules, "let" | "long" | "short"> {
  const put = (v: unknown): unknown => {
    for (const p of picks) {
      if (typeof v === "string") v = replaceNumbers(v, exact(p.text), () => p.name);
    }
    return v;
  };
  const width = (v: unknown) => typeof v === "number" ? picks.find(p => p.text === String(v))?.name ?? v : v;
  const side = (s: unknown) => s && typeof s === "object" ? Object.fromEntries(Object.entries(s as Record<string, unknown>).map(([k, v]) =>
    [k, WIDTHS.some(([w]) => w === k) ? width(v) : put(v)])) : s;
  return { let: Object.fromEntries(Object.entries(rules.let ?? {}).map(([k, v]) => [k, put(v) as string])), long: side(rules.long), short: side(rules.short) };
}

/**
 * Refine (qql.md 2.11c `refine`): after the even grid, the Service picks the `around` points largest by the lesser of their own `by`
 * and the median of `by` with their neighbours (among the runs with `min_trades` trades or more), and tries the midpoints around them,
 * up to `stages` times.
 */
export type Refine = { by: string; stages: number; around: number; min_trades: number };
export const REFINE_DEFAULT: Refine = { by: "sum_pips", stages: 2, around: 3, min_trades: 20 };
/** What refine can choose by (the Service takes any column; these are the ones larger is better). */
export const REFINE_BY = ["sum_pips", "profit_factor", "mean_pips", "win_rate", "sum_return"];
/** With several pairs the rows count in returns (a pip is not the same size across pairs), and the pairs that gained can choose. */
export const REFINE_BY_PAIRS = ["sum_return", "profit_factor", "mean_return", "win_rate", "positive_pairs"];

/**
 * Roll (qql.md 2.11c `roll`): the run chosen on the `learn` trading days before each stretch of `apply` days, tried on that stretch
 * (`learn` "all": every day before it). Chance (`chance`): the same days drawn again at random, to set beside the runs' largest.
 */
export type Roll = { learn: number | "all"; apply: number; by: string; min_trades: number };
export type Chance = { by: string };
/** Sample (qql.md 2.11c `sample`): `runs` points scattered over the whole of each name's range instead of a grid. */
export type Sample = { runs: number; seed: number };
/**
 * おまかせで探す (qql.md 2.11c): the points scattered (`sample`), which names move the number (`effects`), the good places narrowed
 * (`narrow`), the period kept back to try them on (`hold`), all by `by` (`day_ratio` needs `daily`).
 */
export type Search = { by: string; hold?: { from: string; all: boolean } };
export type VaryExtra = { refine?: Refine; assets?: string[]; roll?: Roll; chance?: Chance; sample?: Sample; search?: Search };
/** What a search may choose by: the day's ratio first (2026-12-04: the one number with both how often and how much). */
export const SEARCH_BY = ["day_ratio", "mean_return", "sum_return"];
/** The most runs a search may try: the points, two stages of half as many, the places tried again, and the points again with `all`. */
export const searchMax = (points: number, s: Search) => points + 2 * Math.floor(points / 2) + (s.hold ? 3 + (s.hold.all ? points : 0) : 0);

/** The range a pick is scattered over: whole numbers and times kept to their steps inside what was typed, or why it cannot be. */
export function sampleRange(r: { min: number; max: number }, step: number): VaryRange | string {
  if (!step) return { from: r.min, to: r.max };
  const from = Math.ceil(r.min / step) * step, to = Math.floor(r.max / step) * step;
  if (from >= to) return t("vrun.err.noRoom");
  return step === 1 ? { from, to, whole: true } : { from, to, step };
}

/** The most runs a refine may try: the grid, and every stage at its most (each point's every name at its value or a midpoint either side). */
export const refineMax = (grid: number, names: number, r: Refine) => grid + r.stages * r.around * (3 ** names - 1);

/** A crypto asset's trial conditions (qql.md 2.9a): the BID・ASK assumed around the traded price, and the carry of a day; no defaults. */
export type CryptoCosts = { spread_bps?: number; carry_bps_per_day?: number };
/** The crypto conditions to write into a query: both or none (an FX pair's query may not carry them). */
export const cryptoCosts = (c: CryptoCosts): CryptoCosts =>
  c.spread_bps !== undefined && c.carry_bps_per_day !== undefined ? { spread_bps: c.spread_bps, carry_bps_per_day: c.carry_bps_per_day } : {};

/**
 * The fx_trial_vary of the rules with the picks varied, over the trial's own conditions: on several pairs together when `assets` holds
 * more than the trial's own, refined, rolled or set beside chance when those are given.
 */
export function varyQuery(rules: FxRules, picks: VaryPick[], conditions: { asset: string; from: string; to: string; slippage_bps: number; hours?: FxHours } & CryptoCosts, extra: VaryExtra = {}) {
  const several = extra.assets && extra.assets.length > 1;
  return {
    kind: "fx_trial_vary", ...(several ? { assets: extra.assets } : { asset: conditions.asset }), frame: rules.frame, ...rulesWithNames(rules, picks),
    from: conditions.from, to: conditions.to, slippage_bps: conditions.slippage_bps, ...cryptoCosts(conditions), ...(conditions.hours ? { hours: hoursWithNames(conditions.hours, picks) } : {}),
    vary: picks.map(p => extra.sample && p.range ? { name: p.name, ...p.range } : { name: p.name, values: p.values }),
    ...(extra.sample ? { sample: extra.sample } : {}),
    ...(extra.sample && extra.search ? {
      daily: true, effects: { by: extra.search.by }, narrow: { by: extra.search.by },
      ...(extra.search.hold ? { hold: extra.search.hold } : {}),
    } : {}),
    ...(extra.refine ? { refine: extra.refine } : {}),
    ...(extra.roll ? { roll: extra.roll } : {}),
    ...(extra.chance ? { chance: extra.chance } : {}),
  };
}

/** The runs a vary makes (every combination). */
export const runsOf = (picks: { values: number[] }[]) => picks.reduce((n, p) => n * p.values.length, 1);

const sig = (x: number) => Number(x.toPrecision(4));

/** The step a number's values keep: a time 5 minutes, a whole number 1, any other none (0). */
export const stepOf = (n: { text: string; value: number; time?: boolean }) => n.time ? 5 : Number.isInteger(n.value) && !n.text.includes(".") ? 1 : 0;

/** The range to start from around a time: two hours either side, within the day. */
export function timeRangeAround(minutes: number): { min: number; max: number } {
  return { min: Math.max(0, Math.round((minutes - 120) / 5) * 5), max: Math.min(1435, Math.round((minutes + 120) / 5) * 5) };
}

/** The time range typed (`HH:MM`), in minutes, or the reason it cannot be tried. */
export function readTimeRange(min: string, max: string): { min: number; max: number } | string {
  const a = readTime(min), b = readTime(max);
  if (!a || !b) return t("vrun.err.timeFormat");
  if (minutesOf(a) >= minutesOf(b)) return t("vrun.err.timeOrder");
  return { min: minutesOf(a), max: minutesOf(b) };
}

/** The range to start from around `v`: a quarter to four times (whole numbers stay whole, and at least 1), wide enough to fill. */
export function rangeAround(v: number): { min: number; max: number } {
  if (Number.isInteger(v)) { const min = Math.max(1, Math.round(v / 4)); return { min, max: Math.max(min + 1, Math.round(v * 4)) }; }
  return { min: sig(v / 4), max: sig(v * 4) };
}

/** The range typed, or the reason it cannot be tried. */
export function readRange(min: string, max: string): { min: number; max: number } | string {
  const a = Number(min), b = Number(max);
  if (min.trim() === "" || max.trim() === "" || !Number.isFinite(a) || !Number.isFinite(b)) return t("vrun.err.notNumbers");
  if (a >= b) return t("vrun.err.order");
  return { min: a, max: b };
}

/** How many values a range can hold: with a step (`stepOf`), only its multiples in it. */
export const roomOf = (r: { min: number; max: number }, step: number) => step ? Math.floor(r.max / step) - Math.ceil(r.min / step) + 1 : Infinity;

/** `count` values evenly from min to max (both ends in), with a step rounded to its multiples, and the same ones once. */
export function rangeValues(r: { min: number; max: number }, count: number, step: number): number[] {
  const n = Math.max(2, count);
  const xs = Array.from({ length: n }, (_, i) => r.min + (r.max - r.min) * i / (n - 1)).map(x => step ? Math.min(Math.floor(r.max / step), Math.max(Math.ceil(r.min / step), Math.round(x / step))) * step : sig(x));
  return [...new Set(xs)];
}

/**
 * How many values each name takes so that all the combinations come near `target` and no more: each starts at 2 and the one
 * with the fewest grows by one while the total stays within (a name with no room left stays).
 */
export function countsFor(target: number, rooms: number[]): number[] {
  const c = rooms.map(r => Math.min(2, r));
  for (;;) {
    const total = c.reduce((t, x) => t * x, 1);
    const k = c.map((x, i) => ({ x, i })).filter(({ x, i }) => x < rooms[i] && total / x * (x + 1) <= target).sort((a, b) => a.x - b.x)[0];
    if (!k) return c;
    c[k.i] += 1;
  }
}

/** The fineness slider (0 to 100) as a number of combinations to aim at, 10 to 10,000 on a log scale (the Service's limit), and back. */
export const targetOf = (p: number) => Math.round(10 * 1000 ** (p / 100));
export const positionOf = (target: number) => Math.round(100 * Math.log(target / 10) / Math.log(1000));


/** A value to write back into the script: the number as written, and its new value; `name`: a `$名前` it is written to by that name. */
export type Change = { text: string; value: number; name?: string };

/**
 * The script with the values written back: those of a `$名前` over its `$名前: 数` line by the name (a whole number where the script
 * writes one or the analysis says Int), the others over the numbers as written. `missed`: the names not found as `$名前: 数`.
 * By name, so two names of the same value (`$rsi_period: 4`, `$calm_ratio: 4.0`) or a name inside an expression
 * (`$stop_atr * atr`) are each written right (2026-12-17 本番 s46: calm_ratio's value went into rsi_period, DSL_INVALID_WINDOW).
 */
export function applyChanges(script: string, changes: Change[], kinds: Record<string, string | undefined> = {}): { script: string; missed: string[]; written: Record<string, string> } {
  const byName = new Map(changes.filter(c => c.name).map(c => [c.name!, c.value]));
  const done = new Set<string>();
  // What was written, by `$名前` or the number as written: a notice says these, not the value before it was written.
  const written: Record<string, string> = {};
  const lines = script.split("\n").map(line => {
    const m = /^(\s*\$([A-Za-z_][A-Za-z0-9_]*)\s*:\s*)(-?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?)/.exec(line);
    if (!m || !byName.has(m[2])) return line;
    const v = byName.get(m[2])!;
    if (!Number.isFinite(v)) return line;
    done.add(m[2]);
    const whole = kinds[m[2]] === "Int" || (kinds[m[2]] === undefined && /^-?\d+$/.test(m[3]));
    written[`$${m[2]}`] = whole ? String(Math.round(v)) : decimalText(v);
    return m[1] + written[`$${m[2]}`] + line.slice(m[0].length);
  });
  const missed = [...byName.keys()].filter(n => !done.has(n));
  for (const c of changes) if (!c.name) written[c.text] = valueText(c.text, c.value);
  return { script: applyValues(lines.join("\n"), changes.filter(c => !c.name)), missed, written };
}

/** A value as it is written over a number written alone (applyValues): with a decimal point where the number has one. */
const valueText = (written: string, v: number) => (written.includes(".") ? decimalText : numberText)(v);

/** The script with each number written over by its new value wherever it is written alone (as the vary wrote it over by a name). */
export function applyValues(script: string, changes: Change[]): string {
  // All at once, so a value written by one change is not read again by the next (12 → 26 while 26 → 40).
  const wanted = new Map(changes.map(c => [c.text, c.value]));
  // Not in a comment (`#` to the end of the line), nor in the market line (its pair and frame are not rule numbers).
  return script.split("\n").map(line => {
    if (/^\s*market\s*\(/.test(line)) return line;
    // The comment starts at the first `#` outside a string.
    let quoted = false, hash = -1;
    for (let i = 0; i < line.length && hash < 0; i++) { if (line[i] === '"') quoted = !quoted; else if (line[i] === "#" && !quoted) hash = i; }
    const code = hash < 0 ? line : line.slice(0, hash), rest = hash < 0 ? "" : line.slice(hash);
    // Not in a string either (an `@comment "RSI 14本"` says the number, it is not the number).
    return code.split(/("[^"]*")/).map((part, i) => i % 2 ? part : replaceNumbers(part, NUMBER, m => wanted.has(m) ? valueText(m, wanted.get(m)!) : m)).join("") + rest;
  }).join("\n");
}

/** A value as written in a script: whole numbers whole, others to 6 significant digits without a trailing zero. */
export const numberText = (v: number) => Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(6)));

/**
 * A value written where the script writes a number with a decimal point (`$tp: 9.0`): always as one, so the name stays a Number.
 * A whole value gets `.0` (`$tp: 9.0` came back as `$tp: 9`, an Int, and the script no longer compiled). Another value
 * keeps 6 significant digits, or two places after its whole part when that is more (1079120.37 is not cut to 1079120).
 */
export const decimalText = (v: number) => {
  const digits = Math.min(15, Math.max(6, Math.floor(Math.log10(Math.abs(v) || 1)) + 3));
  const text = Number.isInteger(v) ? String(v) : String(Number(v.toPrecision(digits)));
  return /[.e]/.test(text) ? text : `${text}.0`;
};

/**
 * おまかせ (qql.md 2.11c `auto`): the Service decides the names, their ranges and how to look, and writes the query out.
 * A saved Strategy is named by its id (its `$名前: 数` and `@range` are read there). Otherwise the rules go as they are,
 * or, with numbers chosen (or named in the script being edited), with those numbers written over by their names and
 * given as `auto.parameters` (their ranges half to twice the value).
 */
export type AutoAsk = { strategy?: { id: string; version: number }; picks?: { text: string; name: string; value: number }[]; hold: boolean; assets?: string[]; going?: boolean };
/**
 * 切り上げるまで続ける (qql.md 2.11c): up to 20 stages of 60 runs, half of them new points over the whole range and half
 * around the places, until finished early. 60 a stage keeps a stage near a second or two and finishing close to when asked;
 * at most the sample (250) + 1,200 + the hold's 3, well under the 5,000.
 */
export const GOING = { stages: 20, runs: 60, fresh: 30 } as const;
export function autoQuery(rules: FxRules, conditions: { asset: string; from: string; to: string; slippage_bps: number; hours?: FxHours; hoursFixed?: boolean } & CryptoCosts, ask: AutoAsk) {
  const several = ask.assets && ask.assets.length > 1, named = Boolean(ask.strategy && !ask.picks?.length);
  const auto = { ...(ask.picks?.length ? { parameters: ask.picks.map(p => ({ name: p.name, value: p.value })) } : {}), ...(ask.hold ? {} : { hold: false }) };
  return {
    kind: "fx_trial_vary", ...(several ? { assets: ask.assets } : { asset: conditions.asset }),
    ...(named ? { strategy: ask.strategy } : { frame: rules.frame, ...(ask.picks?.length ? rulesWithNames(rules, ask.picks) : { let: rules.let ?? {}, long: rules.long, short: rules.short }) }),
    // A saved Strategy named by its id brings its own `hours(…)`; other hours are written only over rules sent as they are.
    from: conditions.from, to: conditions.to, slippage_bps: conditions.slippage_bps, ...cryptoCosts(conditions), ...(conditions.hours && !(named && conditions.hoursFixed) ? { hours: conditions.hours } : {}),
    auto, ...(ask.going ? { narrow: { ...GOING } } : {}),
  };
}

/**
 * The time left for the runs not tried yet, at the pace of those tried since the runs began (2026-12-06: a fixed number
 * of seconds says nothing of a rule's weight; 10,000 runs over a year of minutes took about 4 minutes there). Undefined until the pace
 * is worth reading: some runs done and at least 3 seconds past.
 */
export function remainingMs(done: number, total: number, began: number, at: number): number | undefined {
  const spent = at - began;
  if (done <= 0 || spent < 3000 || done >= total) return undefined;
  return (total - done) * spent / done;
}
