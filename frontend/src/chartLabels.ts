// Where the words on a chart go, so none is written over another (zoomed in, 「リアルタイム」 sat on
// 「↘ 山谷とも切り下げ」; zoomed out, a level's name on a shape's tag; with every line on, the right edge was one heap of words).

/** A box on the chart, in px: left, top, right, bottom. */
type Box = { l: number; t: number; r: number; b: number };

/** The height of one line of the 10–11px words drawn, and how far a baseline sits above the box's bottom. */
export const LINE = 11;
const BELOW = 2;

/**
 * The boxes taken in one drawing of a chart. A label asks for a place near where it wants to be: the place itself when it is free,
 * else a line further down or up by turns (only up at the bottom, only down at the top), up to `reach` lines away; none when all are taken.
 */
export class LabelRoom {
  private boxes: Box[] = [];
  constructor(private top: number, private bottom: number) {}

  /** A box held as it is (drawn where it must be, as the band of the runs at the foot). */
  hold(l: number, t: number, r: number, b: number) { this.boxes.push({ l, t, r, b }); }

  /** Whether words of width `w` at `x` on the baseline `y` touch a box already held. */
  free(x: number, y: number, w: number): boolean {
    const t = y - LINE + BELOW, b = y + BELOW;
    return !this.boxes.some(o => x < o.r && x + w > o.l && t < o.b && b > o.t);
  }

  /**
   * The baseline for words of width `w` at `x`, nearest to `want` (kept inside the chart), and holds it; undefined when no place is free.
   * `clear`, when given, also turns down a place (its top and bottom in px) that covers something not held here (the candles).
   */
  place(x: number, want: number, w: number, reach = 8, clear?: (t: number, b: number) => boolean): number | undefined {
    const fit = (v: number) => Math.max(this.top + LINE - BELOW, Math.min(this.bottom - BELOW, v));
    const tried = new Set<number>();
    for (let n = 0; n <= reach * 2; n++) {
      const k = Math.ceil(n / 2) * (n % 2 ? 1 : -1);
      const y = fit(want + k * LINE);
      if (tried.has(y)) continue;
      tried.add(y);
      if (this.free(x, y, w) && (!clear || clear(y - LINE + BELOW, y + BELOW))) { this.hold(x, y - LINE + BELOW, x + w, y + BELOW); return y; }
    }
    return undefined;
  }
}
