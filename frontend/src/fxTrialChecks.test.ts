import { expect, it } from "vitest";
import { bpsInPips, byEntryHour, halves } from "./fxTrialChecks";

const columns = ["entry_time", "side", "entry_price", "pips", "entry_spread_pips"];
const rows = [
  ["2026-01-05T09:15+09:00", "long", 150, 10, 0.2],
  ["2026-01-20T09:45+09:00", "long", 150, -4, 0.4],
  ["2026-02-10T06:00+09:00", "short", 150, -6, 3],
  ["2026-02-20T22:00+09:00", "short", 150, 2, 0.2],
];

it("cuts the period in two by the time each trade was entered", () => {
  const h = halves("2026-01-01", "2026-03-01", { columns, rows, truncated: false }, { columns: [], rows: [] })!;
  expect(h.byMonth).toBe(false);
  expect(h.rows[0]).toMatchObject({ part: "first", from: "2026-01-01", trades: 2, wins: 1, sumPips: 6, meanPips: 3, profitFactor: 2.5 });
  expect(h.rows[1]).toMatchObject({ part: "second", to: "2026-02-28", trades: 2, wins: 1, sumPips: -4, profitFactor: 2 / 6 });
  expect(halves("2026-03-01", "2026-01-01", { columns, rows }, { columns: [], rows: [] })).toBeUndefined();
});

it("counts the trades by the hour they were entered in, with the spread of that bar", () => {
  expect(byEntryHour({ columns, rows })).toEqual([
    { hour: 6, trades: 1, sumPips: -6, meanSpread: 3, maxSpread: 3 },
    { hour: 9, trades: 2, sumPips: 6, meanSpread: 0.30000000000000004, maxSpread: 0.4 },
    { hour: 22, trades: 1, sumPips: 2, meanSpread: 0.2, maxSpread: 0.2 },
  ]);
  expect(byEntryHour({ columns: ["entry_time", "pips"], rows })).toBeUndefined();
  expect(bpsInPips(1, 150, 0.01)).toBeCloseTo(1.5);
});
