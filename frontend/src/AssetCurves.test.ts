import { expect, it } from "vitest";
import { settledCurve } from "./AssetCurves";

const point = (as_of: string, cash: number, equity: number) => ({ as_of, cash, equity });
const fill = (day: string, quantity: number, price: number, cost: number, id = "JP_1") => ({ order_id: 1, instrument_id: id, fill_time: `${day}T00:00:00Z`, quantity, price, cost });

it("holds a position at its cost until the day it is sold, then settles the win after the costs", () => {
  const curve = [point("2025-01-06T00:00:00Z", 10_000, 10_000), point("2025-01-07T00:00:00Z", 8_999, 9_300), point("2025-01-08T00:00:00Z", 8_999, 10_150), point("2025-01-09T00:00:00Z", 10_197, 10_197)];
  const fills = [fill("2025-01-07", 100, 10, 1), fill("2025-01-09", -100, 12, 2)];
  const curveOf = settledCurve(curve, fills, 10_000, 10_197, 0)!;
  // 買いの日は手数料の分だけ下がり、保有中は買値のまま、売りの日に 1200-1000-2 = +198 だけ上がる。
  expect(curveOf.points.map(p => p.value)).toEqual([10_000, 9_999, 9_999, 10_197]);
  expect(curveOf.flags).toHaveLength(1);
  expect(curveOf.flags[0]).toMatchObject({ day: "2025-01-09", up: true });
  expect(curveOf.flags[0].label).toContain("+198円");
});

it("marks a loss as a step down and carries the average cost of several buys", () => {
  const curve = [point("2025-01-06T00:00:00Z", 7_000, 10_000), point("2025-01-07T00:00:00Z", 7_000, 10_000), point("2025-01-08T00:00:00Z", 8_598, 8_598)];
  const fills = [fill("2025-01-06", 100, 10, 0), fill("2025-01-06", 100, 20, 0), fill("2025-01-08", -200, 8, 2)];
  // The cash the fills explain: 10000 - 1000 - 2000 + 1600 - 2 = 8598.
  const curveOf = settledCurve(curve, fills, 10_000, 8_598, 0)!;
  expect(curveOf.points.map(p => p.value)).toEqual([10_000, 10_000, 8_598]);
  expect(curveOf.flags[0]).toMatchObject({ day: "2025-01-08", up: false });
  expect(curveOf.flags[0].label).toContain("-1,402円");
});

it("draws nothing when the fills do not explain the cash, instead of a line made up", () => {
  const curve = [point("2025-01-06T00:00:00Z", 10_000, 10_000), point("2025-01-07T00:00:00Z", 8_999, 9_300)];
  expect(settledCurve(curve, [], 10_000, 8_999, 0)).toBeUndefined();
  expect(settledCurve([], [], 10_000, 10_000, 0)).toBeUndefined();
});

it("lets the whole cost leave when a split made the shares sold more than the shares bought", () => {
  const curve = [point("2025-01-06T00:00:00Z", 10_000, 10_000), point("2025-01-07T00:00:00Z", 9_000, 10_000), point("2025-01-08T00:00:00Z", 10_100, 10_100)];
  const fills = [fill("2025-01-07", 100, 10, 0), fill("2025-01-08", -200, 5.5, 0)];
  const curveOf = settledCurve(curve, fills, 10_000, 10_100, 0)!;
  expect(curveOf.points.at(-1)!.value).toBe(10_100);
});

it("gives a sale that settled exactly nothing no win or loss mark", () => {
  const curve = [point("2025-01-06T00:00:00Z", 9_000, 10_000), point("2025-01-07T00:00:00Z", 10_000, 10_000)];
  const fills = [fill("2025-01-06", 100, 10, 0), fill("2025-01-07", -100, 10, 0)];
  const curveOf = settledCurve(curve, fills, 10_000, 10_000, 0)!;
  expect(curveOf.points.map(p => p.value)).toEqual([10_000, 10_000]);
  expect(curveOf.flags).toEqual([]);
});

it("draws nothing when a consolidation left shares in the book that the engine no longer holds", () => {
  // 300 shares bought, 5:1 consolidated to 60 (no fill), the 60 sold: the engine holds nothing, the book still has 240.
  const curve = [point("2025-01-06T00:00:00Z", 10_000, 10_000), point("2025-01-07T00:00:00Z", 7_000, 10_000), point("2025-01-08T00:00:00Z", 7_900, 7_900)];
  const fills = [fill("2025-01-07", 300, 10, 0), fill("2025-01-08", -60, 15, 0)];
  expect(settledCurve(curve, fills, 10_000, 7_900, 0)).toBeUndefined();
  // The same fills, when the engine does count a position still open, are not rejected for that reason.
  expect(settledCurve(curve, fills, 10_000, 7_900, 1)).toBeDefined();
});

it("draws the engine's book as the line and marks a sale by the step of the book, through a consolidation", () => {
  // 300 shares bought at 10 (cost 3,000), 5:1 consolidated to 60 on 01-08 (no fill, no change of the book), the 60 sold at 15 on 01-09:
  // the sale settled 900 - 3,000 = -2,100, and the book has nothing left to carry.
  const curve = [
    { ...point("2025-01-06T00:00:00Z", 10_000, 10_000), book: 10_000 },
    { ...point("2025-01-07T00:00:00Z", 7_000, 3_300), book: 10_000 },
    { ...point("2025-01-08T00:00:00Z", 7_000, 3_900), book: 10_000 },
    { ...point("2025-01-09T00:00:00Z", 7_900, 7_900), book: 7_900 },
  ];
  const fills = [fill("2025-01-07", 300, 10, 0), fill("2025-01-09", -60, 15, 0)];
  // The engine holds nothing, whatever the fills alone would say: the book is used as it is.
  const curveOf = settledCurve(curve, fills, 10_000, 7_900, 0)!;
  expect(curveOf.points.map(p => p.value)).toEqual([10_000, 10_000, 10_000, 7_900]);
  expect(curveOf.flags).toHaveLength(1);
  expect(curveOf.flags[0]).toMatchObject({ day: "2025-01-09", up: false });
  expect(curveOf.flags[0].label).toContain("-2,100円");
});

it("rebuilds from the fills when a point has no book", () => {
  const curve = [{ ...point("2025-01-06T00:00:00Z", 10_000, 10_000), book: 10_000 }, point("2025-01-07T00:00:00Z", 10_000, 10_000)];
  expect(settledCurve(curve, [], 10_000, 10_000, 0)!.points.map(p => p.value)).toEqual([10_000, 10_000]);
});
