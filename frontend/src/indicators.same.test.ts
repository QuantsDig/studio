// The screen's own lines against the same lines as expressions (the Service's `qrp_dsl::chart_lines`,
// worked out by crates/qrp-dsl/tests/chart_lines.rs into indicators.same.json): the two calculations are
// held to the same numbers, bar by bar, over made-up bars.
import { describe, expect, it } from "vitest";
import { INDICATORS, linesOf, overlayOf } from "./indicators";
import same from "./indicators.same.json";

type Line = { id: string; p: number[]; key: string; expression: string; values: (number | null)[] };
const kept: { bars: { t: number[]; o: number[]; h: number[]; l: number[]; c: number[] }; lines: Line[] } = same;
const { t, o, h, l, c } = kept.bars;

/** What the screen draws for one indicator, its series in the order of the expressions' lines. */
function drawn(id: string, p: number[]): number[][] {
  // The ボリンジャーバンド is read back from what was kept before it had a look (as a device holding it would).
  const lines = linesOf(t, [o, h, l, c], id === "bb" ? overlayOf(JSON.stringify({ bb: { on: true, p } })) : { [id]: { on: true, p } }, false);
  expect(lines.length).toBe(1);
  const series = lines[0].drawn.series.map(s => s.values);
  if (id === "bb") {
    // The numbers are the ones kept before the lines had a look of their own (the σ, two more σ), so they are carried over: the three σ
    // become the rows of 1・2・3 (all on), and the series run centre, ±1σ, ±2σ, ±3σ; the expressions run centre, the first σ (2), then the others as given (3 and 1).
    expect(lines[0].p).toEqual([p[0], 1, 2, 3]);
    return [series[0], series[3], series[4], series[1], series[2], series[5], series[6]];
  }
  // The parameters are ones the screen takes as they are.
  expect(lines[0].p).toEqual(p);
  if (id !== "ichimoku") return series;
  // The screen draws the leading spans k − 1 bars later and the lagging span k − 1 bars earlier;
  // the expressions are where each is worked out.
  const d = p[1] - 1;
  return [series[0], series[1], series[2].slice(d), series[3].slice(d), [...new Array<number>(d).fill(NaN), ...series[4]]];
}

/**
 * From which bar a line is compared. The screen's ATR and Keltner count the first bar's own range as a
 * true range and the expression has none there (Wilder's start): a difference that fades at 1 − 1/n a bar.
 */
const from = (id: string) => id === "atr" || id === "kc" ? 150 : 0;
/**
 * How far apart two values may be. The screen's deviation is the root of a difference of running means,
 * which over bars of one price leaves about 1e-6 where the expression says exactly 0.
 */
const apart = (id: string, v: number) => id === "bb" ? 1e-5 : 1e-9 * Math.max(1, Math.abs(v));

describe("the screen's lines and the same lines as expressions", () => {
  const ids = [...new Set(kept.lines.map(x => x.id))];
  it("every indicator with expressions is one the screen offers", () => {
    for (const id of ids) expect(INDICATORS.some(d => d.id === id), id).toBe(true);
    expect(ids.length).toBe(17);
  });
  for (const id of ids) {
    it(`${id}: the same values at the same bars`, () => {
      const lines = kept.lines.filter(x => x.id === id);
      const series = drawn(id, lines[0].p);
      expect(series.length).toBe(lines.length);
      lines.forEach((line, k) => {
        let compared = 0;
        for (let i = from(id); i < t.length; i++) {
          const want = line.values[i], got = series[k][i];
          const where = `${id}.${line.key} at bar ${i}`;
          if (want === null) { expect(Number.isFinite(got), where).toBe(false); continue; }
          // The lagging span is drawn k − 1 bars earlier: its first k − 1 bars are drawn left of the first bar held.
          if (id === "ichimoku" && line.key === "chikou" && i < line.p[1] - 1) continue;
          expect(Number.isFinite(got), where).toBe(true);
          expect(Math.abs(got - want), where).toBeLessThanOrEqual(apart(id, want));
          compared++;
        }
        expect(compared, `${id}.${line.key}`).toBeGreaterThan(5);
      });
    });
  }
});
