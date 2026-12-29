import type { Parameter, ParamValue, StrategySource } from "./api";
import { t } from "./i18n";
import { decimalText } from "./fxVaryRun";

/**
 * 日本株の最適化の入口: the one `instruments` query (qql.md 2.8) that varies a stock
 * Strategy's numbers — おまかせ (`auto: {}`), the numbers chosen (`auto.names`), or the ranges written by hand (`sample`) — with
 * `effects`・`narrow` read by one figure and `hold`, the months kept back. One query runs it all on the Service.
 */
export type OptimizeWhat = "auto" | "chosen" | "own";
export type OwnRange = { from: string; to: string };
export type OptimizeTerms = {
  what: OptimizeWhat;
  /** The numbers to move (`chosen`, `own`), by their `$name`. */
  names: string[];
  /** `own`: each name's range as typed. */
  ranges: Record<string, OwnRange>;
  /** `own`: the points spread over the ranges before the stages. */
  runs: number;
  by: string;
  minTrades: number;
  /** The first month kept back (YYYY-MM), or none. */
  hold?: string;
};
export type OptimizeConditions = { from: string; to: string; commission_rate: number; slippage_bps: number; parameters: Record<string, ParamValue> };

/** The figures a place can be read by with `hold` (no win share: the months' table has no count of wins). */
export const OPTIMIZE_BY = ["mean_return_difference", "return_per_day_difference"] as const;
/** The points the hand-written ranges can start from: the stages add half as many twice, up to 64 in all (qql.md `narrow`). */
export const OWN_RUNS = [16, 24, 32] as const;
/** Each name moved by おまかせ takes this many points (qql.md `auto`: 32 by default), and narrow adds 2 × 16. */
export const AUTO_RUNS = 32;
/** The most names one query moves (qql.md `sample`: 1〜6). */
export const MAX_NAMES = 6;

/** The numbers a search can move: the Int and Number parameters (a Bool is not a range). */
export const movable = (parameters: Parameter[]) => parameters.filter(p => p.kind !== "Bool");

/** A range to start from: the `@range` written, else half to twice the value (whole numbers for an Int, 1 at least). */
export function rangeOf(p: Parameter, value: ParamValue | undefined): OwnRange {
  if (p.range) return { from: String(p.range.from), to: String(p.range.to) };
  const v = typeof value === "number" ? value : typeof p.default === "number" ? p.default : 1;
  if (p.kind === "Int") return { from: String(Math.max(1, Math.floor(v / 2))), to: String(Math.max(2, Math.ceil(v * 2))) };
  const lo = v > 0 ? v / 2 : v * 2, hi = v > 0 ? v * 2 : v / 2;
  return { from: String(+lo.toPrecision(4)), to: String(+hi.toPrecision(4)) };
}

/**
 * The values the widest look back of a run is read at: each number the run moves at the top of its range (a longer window
 * reads further back). おまかせ moves the numbers with `@range` when one has it, else every number (half to twice its value).
 */
export function topValues(terms: Pick<OptimizeTerms, "what" | "names" | "ranges">, parameters: Parameter[], values: Record<string, ParamValue>): Record<string, ParamValue> {
  const numbers = movable(parameters);
  const moved = terms.what !== "auto" ? numbers.filter(p => terms.names.includes(p.name))
    : numbers.some(p => p.range) ? numbers.filter(p => p.range) : numbers;
  const out: Record<string, ParamValue> = {};
  for (const p of moved) {
    const r = terms.what === "own" && terms.ranges[p.name] ? terms.ranges[p.name] : rangeOf(p, values[p.name]);
    const top = Math.max(Number(r.from), Number(r.to));
    if (Number.isFinite(top)) out[p.name] = p.kind === "Int" ? Math.round(top) : top;
  }
  return out;
}

/** The first month kept back by default: the last 3 tenths of the period's months (at least the last month, never the first). */
export function holdMonthOf(from: string, to: string): string | undefined {
  const first = monthIndex(from), last = monthIndex(to);
  if (first === undefined || last === undefined || last - first < 1) return undefined;
  const at = Math.min(last, Math.max(first + 1, last - Math.floor((last - first + 1) * 0.3) + 1));
  return monthText(at);
}
const monthIndex = (day: string) => { const m = /^(\d{4})-(\d{2})/.exec(day); return m ? Number(m[1]) * 12 + Number(m[2]) - 1 : undefined; };
const monthText = (i: number) => `${Math.floor(i / 12)}-${String(i % 12 + 1).padStart(2, "0")}`;

/** Why the hold month cannot be used with this period (the Service refuses the same), or undefined. */
export function holdWhy(hold: string, from: string, to: string): string | undefined {
  if (!/^\d{4}-\d{2}$/.test(hold)) return t("opt.hold.format");
  const first = monthIndex(from)!, last = monthIndex(to)!, at = monthIndex(hold)!;
  if (at <= first || at > last) return t("opt.hold.span", { second: monthText(first + 1), last: monthText(last) });
  return undefined;
}

/** Why a hand-written range cannot be sent, or undefined. */
export function rangeWhy(p: Parameter, r: OwnRange): string | undefined {
  const from = Number(r.from), to = Number(r.to);
  if (r.from.trim() === "" || r.to.trim() === "" || !Number.isFinite(from) || !Number.isFinite(to)) return t("opt.range.numbers");
  if (!(to > from)) return t("opt.range.order");
  if (p.kind === "Int" && (!Number.isInteger(from) || !Number.isInteger(to))) return t("opt.range.int");
  return undefined;
}

/** The query: the Strategy as the screen has it, its conditions, and the way to vary it. */
export function optimizeQuery(source: StrategySource, c: OptimizeConditions, t: OptimizeTerms, parameters: Parameter[]): Record<string, unknown> {
  const strategy = "strategy_id" in source ? { id: source.strategy_id, version: source.version } : { definition: source.definition };
  const kinds = Object.fromEntries(parameters.map(p => [p.name, p.kind]));
  const vary = t.what === "own"
    ? { sample: { names: t.names.map(n => ({ name: n, from: Number(t.ranges[n].from), to: Number(t.ranges[n].to), ...(kinds[n] === "Int" ? { whole: true } : {}) })), runs: t.runs } }
    : { auto: t.what === "chosen" ? { names: t.names } : {} };
  return {
    kind: "instruments", strategy, parameters: c.parameters, period: { from: c.from, to: c.to },
    commission_rate: c.commission_rate, slippage_bps: c.slippage_bps, expected: true, ...vary,
    effects: { by: t.by, min_trades: t.minTrades },
    narrow: { by: t.by, min_trades: t.minTrades },
    ...(t.hold ? { hold: { from: t.hold } } : {}),
  };
}

/** The most points the query runs: the first ones and two stages of half as many (qql.md `narrow`). */
export const mostPoints = (t: OptimizeTerms) => { const first = t.what === "own" ? t.runs : AUTO_RUNS; return first + 2 * Math.floor(first / 2); };

/**
 * 規則に戻す: the script with each `$name: value` declaration written over by the value chosen, the rest of the line kept. A whole
 * number where the analysis says Int, or, while the kinds are not known yet (the script has just come to the editing screen), where
 * the script writes one (as fxVaryRun.applyChanges); a whole number is written in full, whatever its size (旧番号 1426: an Int of 9
 * digits was written as 301911000 for 301910595). Another name is a Number and is written with a decimal point whatever the
 * value (fxVaryRun.decimalText, 旧番号 1438: `$tp: 9.0` came back as `$tp: 9`, an Int). A name not declared at the start of a
 * line is left as it is, and said in `missed`.
 */
export function applyParameters(script: string, values: Record<string, number>, kinds: Record<string, string | undefined>): { script: string; missed: string[]; written: Record<string, string> } {
  const done = new Set<string>();
  // What was written by each name: the notice says these (旧番号 1443).
  const written: Record<string, string> = {};
  const lines = script.split("\n").map(line => {
    const m = /^(\s*\$([A-Za-z_][A-Za-z0-9_]*)\s*:\s*)(-?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?)/.exec(line);
    if (!m || !(m[2] in values) || !Number.isFinite(values[m[2]])) return line;
    done.add(m[2]);
    const v = values[m[2]];
    const whole = kinds[m[2]] === "Int" || (kinds[m[2]] === undefined && /^-?\d+$/.test(m[3]));
    // A Number stays a Number: with a decimal point, whatever the value (旧番号 1438).
    const text = whole ? String(Math.round(v)) : decimalText(v);
    written[m[2]] = text;
    return m[1] + text + line.slice(m[0].length);
  });
  return { script: lines.join("\n"), missed: Object.keys(values).filter(n => !done.has(n)), written };
}
