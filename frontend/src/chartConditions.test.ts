import { expect, it } from "vitest";
import type { ChartDrawnLine } from "./api";
import { conditionBands, conditionLane, conditionMarks, conditionStates, drawsBand, drawsMark, runs } from "./chartConditions";

const days = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"];
const line = (values: (boolean | null)[], rest: Partial<ChartDrawnLine> = {}): ChartDrawnLine => ({ name: "x", label: null, color: null, kind: "condition", values, ...rest });

it("reads true, false and null as three states, and a day the answer does not have as unknown", () => {
  expect(conditionStates(line([true, false, null]), days.slice(0, 3), days)).toEqual(["t", "f", "u", "u"]);
});

it("groups the days in a state into runs", () => {
  expect(runs(days, ["t", "t", "u", "t"], "t")).toEqual([{ from: days[0], to: days[1], state: "t" }, { from: days[3], to: days[3], state: "t" }]);
  expect(runs(days, ["t", "f", "f", "u"]).map(r => `${r.state}${r.from}${r.to}`)).toEqual(["t2025-01-062025-01-06", "f2025-01-072025-01-08", "u2025-01-092025-01-09"]);
});

it("draws a band unless the line is written as a mark only", () => {
  expect(drawsBand(line([]))).toBe(true);
  expect(drawsBand(line([], { mark: "filled", band: false }))).toBe(false);
  expect(drawsBand(line([], { mark: "hollow", band: true }))).toBe(true);
  expect(drawsMark(line([], { mark: "hollow" }))).toBe(true);
  expect(drawsMark(line([]))).toBe(false);
});

it("makes bands, a lane and stacked marks from the states", () => {
  const states = ["t", "t", "u", "f"] as const;
  expect(conditionBands(days, [...states], "上", undefined).map(b => [b.from, b.to])).toEqual([[days[0], days[1]]]);
  expect(conditionLane(days, [...states], "上", "#123456").cells.map(c => c.state)).toEqual(["t", "u", "f"]);
  const marks = conditionMarks([
    { days, states: ["t", "t", "f", "f"], label: "a", color: undefined, mark: "filled" },
    { days, states: ["f", "t", "t", "f"], label: "b", color: "#111111", mark: "hollow" },
  ]);
  expect(marks.map(m => `${m.label.slice(0, 1)}${m.day.slice(5)}:${m.row}`)).toEqual(["a01-06:0", "a01-07:0", "b01-07:1", "b01-08:0"]);
  expect(marks.map(m => m.kind)).toEqual(["chart-filled", "chart-filled", "chart-hollow", "chart-hollow"]);
});
