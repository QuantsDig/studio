import { expect, it } from "vitest";
import type { FillRow } from "./api";
import { holdingBands, partialSellDays, tradeBandsOf } from "./StrategyDetails";

const fill = (order_id: number, day: string, quantity: number): FillRow =>
  ({ order_id, instrument_id: "JP_7203", fill_time: `${day}T00:00:00Z`, quantity, price: 10, cost: 1 });

it("spans each holding from the opening buy fill day to the sell fill day", () => {
  // Given out of order; a second buy while holding extends the same period.
  const fills = [fill(3, "2025-02-03", -300), fill(1, "2025-01-07", 100), fill(2, "2025-01-20", 200), fill(4, "2025-03-03", 100), fill(5, "2025-03-10", -100)];
  expect(holdingBands(fills, "2025-06-30")).toEqual([
    { from: "2025-01-07", to: "2025-02-03", held: false },
    { from: "2025-03-03", to: "2025-03-10", held: false },
  ]);
});

it("runs a position still held to the end of the period", () => {
  expect(holdingBands([fill(1, "2025-01-07", -100), fill(2, "2025-05-01", 100)], "2025-06-30"))
    .toEqual([{ from: "2025-05-01", to: "2025-06-30", held: true }]);
  expect(holdingBands([], "2025-06-30")).toEqual([]);
});

it("closes on the sell even when a split changed the share count", () => {
  // Bought 100, a 1:2 split made 200, the Exit sold all 200.
  expect(holdingBands([fill(1, "2025-01-07", 100), fill(2, "2025-02-03", -200)], "2025-06-30"))
    .toEqual([{ from: "2025-01-07", to: "2025-02-03", held: false }]);
  // A 2:1 reverse split made 50; the sell of 50 still closes the holding.
  expect(holdingBands([fill(1, "2025-01-07", 100), fill(2, "2025-02-03", -50)], "2025-06-30"))
    .toEqual([{ from: "2025-01-07", to: "2025-02-03", held: false }]);
});

it("keeps the holding open over the sell of an exit1's first stage", () => {
  // Bought 400; exit1 held on 2025-01-31 (half sold at the next open); the Exit sold the rest.
  const fills = [fill(1, "2025-01-07", 400), fill(2, "2025-02-03", -200), fill(3, "2025-02-20", -200)];
  expect(holdingBands(fills, "2025-06-30", ["2025-01-31"]))
    .toEqual([{ from: "2025-01-07", to: "2025-02-20", held: false }]);
  // Still held at the end after the first stage.
  expect(holdingBands(fills.slice(0, 2), "2025-06-30", ["2025-01-31"]))
    .toEqual([{ from: "2025-01-07", to: "2025-06-30", held: true }]);
});

const priced = (order_id: number, day: string, quantity: number, price: number): FillRow =>
  ({ order_id, instrument_id: "JP_7203", fill_time: `${day}T00:00:00Z`, quantity, price, cost: 1 });
const closes = (days: string[], close: number) => days.map(day => ({ day, close }));

it("makes a band of each sale: from the buy to the sale, with the buy price the mean of the buy fills so far", () => {
  const fills = [priced(1, "2025-01-07", 100, 10), priced(2, "2025-01-08", 100, 12), priced(3, "2025-01-20", -200, 13.1)];
  const [band] = tradeBandsOf(fills, "2025-06-30", [], [], []);
  expect(band).toMatchObject({ from: "2025-01-07", to: "2025-01-20", buy: 11, sell: 13.1, className: "strategy-trade-win-3" });
  expect(band.text).toBe("+19.1%");
});

it("draws a half sale and the rest as two bands on the same buy price, and a loss by its own class", () => {
  const fills = [priced(1, "2025-01-07", 200, 10), priced(2, "2025-01-20", -100, 12), priced(3, "2025-02-03", -100, 9)];
  const bands = tradeBandsOf(fills, "2025-06-30", ["2025-01-17"], [], []);
  expect(bands.map(b => [b.trade, b.to, b.buy, b.sell, b.row, b.text])).toEqual([[0, "2025-01-20", 10, 12, 0, "一部 +20.0%"], [0, "2025-02-03", 10, 9, 1, "-10.0%"]]);
  expect(bands[1].className).toMatch(/^strategy-trade-loss/);
});

it("values a trade still held at the last close of the period, and gives a trade across a split no result", () => {
  const held = tradeBandsOf([priced(1, "2025-01-07", 100, 10)], "2025-01-10", [], [], closes(["2025-01-07", "2025-01-08", "2025-01-10", "2025-01-14"], 11));
  expect(held).toHaveLength(1);
  expect(held[0]).toMatchObject({ to: "2025-01-10", sell: 11, open: true });
  const split = tradeBandsOf([priced(1, "2025-01-07", 100, 10), priced(2, "2025-01-20", -200, 6)], "2025-06-30", [], [{ day: "2025-01-14" }], []);
  expect(split[0].className).toBe("strategy-trade-split");
  expect(split[0].text).toBe("分割をはさむ");
});

it("ends the holding and the trade at a sale after the decisions it was given, and says it cannot tell a part from the whole", () => {
  // The decisions run to 2025-03-31 (cut at a count); the first stage was decided on 2025-01-31 and sold on 02-03; the sale on 04-10 is past the cut.
  const fills = [priced(1, "2025-01-07", 400, 10), priced(2, "2025-02-03", -200, 12), priced(3, "2025-04-10", -200, 9), priced(4, "2025-05-06", 100, 8), priced(5, "2025-05-20", -100, 9)];
  expect(holdingBands(fills, "2025-06-30", ["2025-01-31"], "2025-03-31")).toEqual([{ from: "2025-01-07", to: "2025-04-10", held: false, undetermined: true }]);
  const bands = tradeBandsOf(fills, "2025-06-30", ["2025-01-31"], [], [], "2025-03-31");
  expect(bands.map(b => [b.to, b.undetermined ?? false, b.text])).toEqual([["2025-02-03", false, "一部 +20.0%"], ["2025-04-10", true, "一部か全部か判定不能"]]);
  expect(bands[1].className).toBe("strategy-trade-undetermined");
  expect(bands[1].label).toContain("判定できません");
  // A sale on or before the last decision is told as before; without a cut nothing changes.
  expect(holdingBands(fills.slice(0, 3), "2025-06-30", ["2025-01-31"], "2025-04-10")).toEqual([{ from: "2025-01-07", to: "2025-04-10", held: false }]);
  expect(holdingBands(fills.slice(0, 3), "2025-06-30", ["2025-01-31"])).toEqual([{ from: "2025-01-07", to: "2025-04-10", held: false }]);
});

it("ends a band of a trade still held at the last day of the period, valued at the last close the prices have", () => {
  // The prices stop at 01-10 (nothing after it); the period runs to 01-14.
  const held = tradeBandsOf([priced(1, "2025-01-07", 100, 10)], "2025-01-14", [], [], closes(["2025-01-07", "2025-01-08", "2025-01-10"], 11));
  expect(held[0]).toMatchObject({ to: "2025-01-14", sell: 11, open: true });
  expect(held[0].label).toContain("2025-01-10 の終値（期末に値段がないため");
  const same = tradeBandsOf([priced(1, "2025-01-07", 100, 10)], "2025-01-10", [], [], closes(["2025-01-07", "2025-01-10"], 11));
  expect(same[0].label).toContain("期末の終値");
});

it("keeps the holding open over the sells of the later stages (exit2〜exit4) as over the first", () => {
  // Bought 400; exit1, exit2 and exit3 each sold 100; the Exit sold the last 100.
  const decisions = [
    { outcome: "EXIT_STAGE1", observation_day: "2025-01-31" }, { outcome: "NO_ENTRY", observation_day: "2025-02-05" },
    { outcome: "EXIT_STAGE2", observation_day: "2025-02-10" }, { outcome: "EXIT_STAGE3", observation_day: "2025-02-14" },
    { outcome: "EXIT_SELL", observation_day: "2025-02-19" },
  ];
  const days = partialSellDays(decisions);
  expect(days).toEqual(["2025-01-31", "2025-02-10", "2025-02-14"]);
  const fills = [fill(1, "2025-01-07", 400), fill(2, "2025-02-03", -100), fill(3, "2025-02-12", -100), fill(4, "2025-02-17", -100), fill(5, "2025-02-20", -100)];
  expect(holdingBands(fills, "2025-06-30", days)).toEqual([{ from: "2025-01-07", to: "2025-02-20", held: false }]);
});
