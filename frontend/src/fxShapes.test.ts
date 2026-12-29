import { expect, it } from "vitest";
import { assetOf, bundleOf, candidatePoints, shapeLinesOf, nextOf, splitCandidates, stageName, queryTime, readShapes, shapeName, shapesPath, dowOf, levelsOf, familyOf, bookWay, familyFirsts } from "./fxShapes";

const answer = {
  at: "2026-11-25T14:30:00+09:00",
  points: [
    { side: "peak", time: "2026-11-25T13:00:00+09:00", price: "172.2", confirmed_at: "2026-11-25T13:05:00+09:00" },
    { side: "valley", time: "2026-11-25T12:00:00+09:00", price: "171.9", confirmed_at: "2026-11-25T12:05:00+09:00" },
    { side: "valley", time: "2026-11-25T14:00:00+09:00", price: "172.0", confirmed_at: "2026-11-25T14:05:00+09:00" },
  ],
  open: { side: "peak", time: "2026-11-25T14:25:00+09:00", price: "172.3", confirmed_at: null },
  candidates: [{ shape: "double_bottom", points_used: 3, points_total: 4, provisional: true, score_min: 0.7, score_mean: 0.8, next: { side: "valley", low: "171.95", high: "172.05", bars_from: null, bars_to: null },
    lines: [
      { role: "complete", cross: "above", price: 172.2, through: null, crossed: false },
      { role: "fail", cross: "below", price: 171.8, through: [{ time: "2026-11-25T12:00+09:00", price: 171.9 }, { time: "2026-11-25T14:00+09:00", price: 172.0 }], crossed: true },
    ] }],
  points_truncated: true,
};

it("reads the answer with its times in ms, the points oldest first and the prices as numbers", () => {
  const s = readShapes(answer);
  expect(s.at).toBe(Date.parse("2026-11-25T14:30:00+09:00"));
  expect(s.points.map(p => p.side)).toEqual(["valley", "peak", "valley"]);
  expect(s.points[0]).toEqual({ side: "valley", t: Date.parse("2026-11-25T12:00:00+09:00"), price: 171.9, confirmed: Date.parse("2026-11-25T12:05:00+09:00") });
  expect(s.open?.confirmed).toBeNull();
  expect(s.candidates[0].next).toMatchObject({ low: 171.95, high: 172.05 });
  expect(s.candidates[0].lines[0]).toEqual({ role: "complete", cross: "above", price: 172.2, through: null, crossed: false });
  expect(s.candidates[0].lines[1].through).toEqual([{ t: Date.parse("2026-11-25T03:00:00Z"), price: 171.9 }, { t: Date.parse("2026-11-25T05:00:00Z"), price: 172 }]);
  expect(s.candidates[0].lines[1].crossed).toBe(true);
  expect(s.truncated).toBe(true);
  expect(readShapes({})).toEqual({ at: null, points: [], open: null, candidates: [], branches: [], truncated: false });
  expect(readShapes({ branches: [{ kind: "next", side: "peak", low: "1.5", high: "1.6", shapes: ["box_up"] }, { kind: "line", role: "fail", cross: "below", price: "1.2", shapes: ["box_up"] }] }).branches)
    .toEqual([{ kind: "next", side: "peak", low: 1.5, high: 1.6, shapes: ["box_up"] }, { kind: "line", role: "fail", cross: "below", price: 1.2, shapes: ["box_up"] }]);
});

it("lays a provisional candidate over its last confirmed points and the open tip, a confirmed one over its points alone", () => {
  const s = readShapes(answer);
  const c = s.candidates[0];
  expect(candidatePoints(s, c)).toEqual({ solid: s.points.slice(1), tip: s.open });
  expect(candidatePoints(s, { ...c, provisional: false })).toEqual({ solid: s.points, tip: null });
  expect(candidatePoints(s, { ...c, provisional: false, points_used: 9 }).solid).toEqual(s.points);
});

it("asks in Japan time on the minute, rounding up, for the pair's 1-minute bars", () => {
  expect(queryTime(Date.parse("2026-11-25T05:29:30Z"))).toBe("2026-11-25T14:30+09:00");
  expect(queryTime(Date.parse("2026-11-25T15:00:00Z"))).toBe("2026-11-26T00:00+09:00");
  expect(assetOf("EUR_USD")).toBe("gmo.fx.eurusd.m1");
  expect(shapesPath("USD_JPY", "m5", Date.parse("2026-11-25T00:00:00Z"), Date.parse("2026-11-25T01:00:00Z"), 5))
    .toBe("/api/fx/shapes/USD_JPY/m5?from=2026-11-25T09%3A00%2B09%3A00&to=2026-11-25T10%3A00%2B09%3A00&k=5");
});

it("names the shapes in Japanese and leaves an unknown code as it is", () => {
  expect(shapeName("head_and_shoulders")).toBe("三尊");
  expect(shapeName("new_shape")).toBe("new_shape");
});

it("lists first the candidates of enough points and least score, keeping the answer's order, and the rest apart", () => {
  const c = (points_used: number, score_min: number) => ({ shape: "box_up", points_used, points_total: 6, provisional: false, score_min, score_mean: score_min, next: null, lines: [] });
  expect(splitCandidates([c(5, 0.5), c(3, 0.9), c(4, 0.1), c(4, 0.2)], 4, 0.2)).toEqual({ shown: [0, 3], rest: [1, 2] });
  expect(splitCandidates([c(5, 0.5), c(3, 0.9)], 3, 0)).toEqual({ shown: [0, 1], rest: [] });
});

it("keeps the ways on to the shapes listed first, named by their places, and leaves out a way none of them takes", () => {
  const next = (shapes: string[]) => ({ kind: "next" as const, side: "peak" as const, low: 1, high: 2, shapes });
  const ways = bundleOf([next(["wedge_up", "box_up"]), next(["channel_up"]), next(["box_up"])], ["box_up", "wedge_up"]);
  expect(ways.map(w => w.places)).toEqual([[1, 2], [1]]);
  expect(stageName("ready")).toBe("点が揃った");
  expect(stageName(undefined)).toBe("");
});

it("draws each line of the shapes listed first once, from the first point that has it, named by every shape that has it", () => {
  const p = (t: number, price: number, side: "peak" | "valley") => ({ side, t, price, confirmed: t + 1 });
  const s = { at: 9, points: [p(1, 10, "peak"), p(2, 5, "valley"), p(3, 9, "peak"), p(4, 5, "valley")], open: p(5, 8, "peak"), candidates: [], branches: [], truncated: false };
  const slope = { role: "fail" as const, cross: "above" as const, price: 8.5, through: [{ t: 1, price: 10 }, { t: 3, price: 9 }] as [{ t: number; price: number }, { t: number; price: number }], crossed: false };
  const floor = { role: "complete" as const, cross: "below" as const, price: 5, through: null, crossed: false };
  const c = (shape: string, points_used: number, lines: typeof floor[] | typeof slope[], side: "peak" | "valley" = "valley") =>
    ({ shape, points_used, points_total: 5, provisional: true, score_min: 1, score_mean: 1, next: { side, low: 4.8, high: 5.2, bars_from: null, bars_to: null }, lines });
  const triangle = c("descending_triangle", 5, [floor, slope] as never), wedge = c("wedge_down", 3, [{ ...slope, role: "complete" }] as never);
  const lines = shapeLinesOf(s, [triangle, wedge]);
  expect(lines).toHaveLength(2);
  // The level starts at the triangle's first point (5 points with the tip: points 1–4); the slope at its own first point.
  expect(lines[0]).toMatchObject({ price: 5, through: null, from: 1, places: [1], complete: true });
  // The slope fails the triangle and completes the wedge: one line, darker.
  expect(lines[1]).toMatchObject({ from: 1, places: [1, 2], complete: true });
  expect(nextOf([triangle, wedge, c("box_down", 4, [], "peak")])).toEqual([
    { next: triangle.next, places: [1, 2] }, { next: { side: "peak", low: 4.8, high: 5.2, bars_from: null, bars_to: null }, places: [3] },
  ]);
  expect(stageName("crossed_provisional")).toBe("先端を点に数えると完成の線を越えた");
});

it("reads Dow's trend from the last two peaks and valleys, and the levels that end it", () => {
  const p = (side: "peak" | "valley", t: number, price: number) => ({ side, t, price, confirmed: t + 1 });
  const up = [p("valley", 1, 100), p("peak", 2, 110), p("valley", 3, 104), p("peak", 4, 115)];
  expect(dowOf(up)).toMatchObject({ trend: "up", ends: [{ side: "valley", price: 104 }], line: [{ t: 1, price: 100 }, { t: 3, price: 104 }] });
  const down = [p("peak", 1, 115), p("valley", 2, 104), p("peak", 3, 110), p("valley", 4, 100)];
  expect(dowOf(down)).toMatchObject({ trend: "down", ends: [{ side: "peak", price: 110 }], line: [{ t: 1, price: 115 }, { t: 3, price: 110 }] });
  const mixed = [p("valley", 1, 100), p("peak", 2, 110), p("valley", 3, 104), p("peak", 4, 108)];
  expect(dowOf(mixed)).toMatchObject({ trend: "neither", ends: [{ side: "peak", price: 108 }, { side: "valley", price: 104 }], line: null });
  expect(dowOf(up.slice(0, 3))).toBeUndefined();
  // Support and resistance: the nearest confirmed peak above the close and valley below it.
  expect(levelsOf(up, 106)).toEqual({ resistance: { side: "peak", price: 110, t: 2 }, support: { side: "valley", price: 104, t: 3 } });
  expect(levelsOf(up, 120).resistance).toBeUndefined();
});

it("groups the shapes by family and gives the textbook way out", () => {
  expect([familyOf("head_and_shoulders"), familyOf("descending_triangle"), familyOf("channel_up"), familyOf("stairs_up")]).toEqual(["reversal", "continuation", "line", undefined]);
  expect([bookWay("head_and_shoulders"), bookWay("ascending_triangle"), bookWay("descending_triangle"), bookWay("wedge_up"), bookWay("box_up")]).toEqual(["down", "up", "down", "down", undefined]);
  const c = (shape: string) => ({ shape, points_used: 4, points_total: 5, provisional: false, score_min: 1, score_mean: 1, next: null, lines: [] });
  const cands = [c("stairs_up"), c("double_top"), c("box_up"), c("triple_top")];
  expect(familyFirsts(cands, [0, 1, 2, 3]).map(f => [f.family.id, f.index])).toEqual([["reversal", 1], ["continuation", 2]]);
  expect(familyFirsts(cands, [0, 3]).map(f => [f.family.id, f.index])).toEqual([["reversal", 3]]);
});
