import { expect, it } from "vitest";
import { LINE, LabelRoom } from "./chartLabels";

it("puts words where they want to be, or the nearest line free, and none where all near are taken", () => {
  const room = new LabelRoom(0, 200);
  expect(room.place(100, 100, 50)).toBe(100);
  // The same place again: a line down first, then up.
  expect(room.place(100, 100, 50)).toBe(100 + LINE);
  expect(room.place(120, 100, 50)).toBe(100 - LINE);
  // Apart sideways, the place itself is free.
  expect(room.place(160, 100, 30)).toBe(100);
  // Within one line only: none left.
  expect(room.place(100, 100, 50, 1)).toBeUndefined();
});

it("keeps words inside the chart and off a band held", () => {
  const room = new LabelRoom(10, 200);
  room.hold(0, 188, 400, 200);
  // Wanted on the band at the foot: the line above it.
  expect(room.place(5, 196, 60, 3)).toBe(196 - LINE);
  // Wanted above the top: on the first line.
  expect(room.place(5, 0, 60)).toBe(10 + LINE - 2);
});

it("turns down a place that covers what `clear` says is there (a line's name over the candles)", () => {
  const room = new LabelRoom(0, 200);
  // Candles from 90 to 130 px: the name wanted at 100 goes a line up or down only when that is off them; else none.
  expect(room.place(100, 100, 40, 1, (t, b) => b <= 90 || t >= 130)).toBeUndefined();
  expect(room.place(100, 95, 40, 1, (t, b) => b <= 90 || t >= 130)).toBe(95 - LINE);
});
