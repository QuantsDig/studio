/**
 * The lines of a script's `chart(条件, …)` statement: conditions (true / false / unknown) drawn as a band over the
 * true days, a mark on each, or - in a pane - a row of three states. Nothing here decides anything; it only draws
 * what the answer says (strategy.md 2.2).
 */
import type { ChartDrawn, ChartDrawnLine } from "./api";
import { markRows, type ChartLane, type ChartMark, type LaneCell } from "./StrategyChart";

export type ConditionState = "t" | "f" | "u";

/** A line is a condition when the answer says so (`kind: "condition"`); an answer without `kind` is a number. */
export const isCondition = (line: ChartDrawnLine) => line.kind === "condition";

/** The answer's values on `days` (by date: a day the answer does not have is unknown, never false). */
export function conditionStates(line: ChartDrawnLine, answerDays: string[], days: string[]): ConditionState[] {
  const at = new Map(answerDays.map((day, i) => [day.slice(0, 10), i]));
  return days.map(day => {
    const i = at.get(day.slice(0, 10));
    const v = i === undefined ? null : line.values[i];
    return v === true ? "t" : v === false ? "f" : "u";
  });
}

/** How a line of conditions is drawn: a band unless it is written as a mark only (the server says `band` as written; none written is a band). */
export const drawsBand = (line: ChartDrawnLine) => line.band ?? !line.mark;
export const drawsMark = (line: ChartDrawnLine) => Boolean(line.mark);

const PART_STATE: Record<ConditionState, string> = { t: "成立", f: "不成立", u: "不明" };

/** The runs of days in one state: the cells of a lane, and the spans of a band. */
export function runs(days: string[], states: ConditionState[], wanted?: ConditionState): { from: string; to: string; state: ConditionState }[] {
  const out: { from: string; to: string; state: ConditionState }[] = [];
  for (let i = 0; i < days.length; i++) {
    const state = states[i];
    let end = i;
    while (end + 1 < days.length && states[end + 1] === state) end++;
    if (!wanted || state === wanted) out.push({ from: days[i], to: days[end], state });
    i = end;
  }
  return out;
}

const span = (from: string, to: string) => (from === to ? from : `${from}〜${to}`);

/** The band of a line: one span per run of true days. */
export function conditionBands(days: string[], states: ConditionState[], label: string, color: string | undefined) {
  return runs(days, states, "t").map(r => ({ from: r.from, to: r.to, label: `${label}: 成立（${span(r.from, r.to)}）`, className: "strategy-chart-band-script", color }));
}

/** A row of three states for a line in a pane. */
export function conditionLane(days: string[], states: ConditionState[], label: string, color: string | undefined, note?: string): ChartLane {
  const cells: LaneCell[] = runs(days, states).map(r => ({ from: r.from, to: r.to, state: r.state, label: `${label}: ${PART_STATE[r.state]}（${span(r.from, r.to)}）` }));
  return { label, kind: "condition", cells, ...(color ? { color } : {}), ...(note ? { note } : {}) };
}

/**
 * The marks of the lines that have one (in the order written), with the row each stands on: the marks of several
 * statements that fall on one day stack on each other.
 */
export function conditionMarks(lines: { days: string[]; states: ConditionState[]; label: string; color: string | undefined; mark: "filled" | "hollow" }[]): ChartMark[] {
  const trueDays = lines.map(l => l.days.filter((_, i) => l.states[i] === "t"));
  const rows = markRows(trueDays);
  return lines.flatMap((l, k) => trueDays[k].map((day, i): ChartMark => ({
    day, label: `${l.label}: 成立（${day}）`, kind: l.mark === "filled" ? "chart-filled" : "chart-hollow", color: l.color, row: rows[k][i],
  })));
}

/** The statements of a charts answer that draw conditions, with the index of the statement and of the line. */
export function conditionLines(charts: ChartDrawn[]) {
  return charts.flatMap((c, k) => c.lines.flatMap((line, n) => isCondition(line) ? [{ c, k, n, line }] : []));
}
