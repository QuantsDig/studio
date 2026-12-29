import { expect, it } from "vitest";
import { fitView, fxBarsView, jstMinute, VIEW_BYTES } from "./screenView";

it("keeps a small view as it is, and cuts long lists until it fits the Service's limit", () => {
  expect(fitView({ pair: "USD_JPY", last: [1, 2] })).toEqual({ pair: "USD_JPY", last: [1, 2] });
  const rows = Array.from({ length: 5_000 }, (_, i) => ({ code: `${1000 + i}`, name: "銘柄の名前".repeat(4), value: i / 3 }));
  const fitted = fitView({ rows })!;
  expect(JSON.stringify(fitted).length).toBeLessThanOrEqual(VIEW_BYTES);
  const kept = fitted.rows as unknown[];
  expect(kept.at(-1)).toMatch(/^…ほか\d+件$/);
  expect(kept[0]).toEqual({ code: "1000", name: "銘柄の名前".repeat(4), value: 0 });
  expect(fitView(undefined)).toBeUndefined();
});

it("gives the bars in view as mid prices at JST minutes, the newest ones", () => {
  const t0 = Date.UTC(2026, 11, 9, 0, 0);
  const t = [t0, t0 + 60_000, t0 + 120_000];
  const bid = [[1, 2, 3], [1.5, 2.5, 3.5], [0.5, 1.5, 2.5], [1.2, 2.2, 3.2]];
  const ask = bid.map(c => c.map(v => v + 0.02));
  const one = fxBarsView({ t, bid, ask }, t0 + 60_000, t0 + 180_000, 3, 1);
  expect(one).toMatchObject({ on_screen: 2, given: 1, bars: [{ t: "2026-12-09 09:02 JST", o: 3.01, h: 3.51, l: 2.51, c: 3.21 }] });
  expect(one.note).toContain("2本のうち新しい1本");
  const all = fxBarsView({ t, bid, ask }, t0, t0 + 180_000, 3);
  expect(all.bars.map(b => b.t)).toEqual(["2026-12-09 09:02 JST", "2026-12-09 09:01 JST", "2026-12-09 09:00 JST"]);
  expect(all.note).toContain("3本すべて(2026-12-09 09:00 JST〜2026-12-09 09:02 JST)");
  expect(fxBarsView(undefined, t0, t0, 3)).toMatchObject({ on_screen: 0, given: 0, bars: [] });
  expect(jstMinute(t0)).toBe("2026-12-09 09:00 JST");
});
