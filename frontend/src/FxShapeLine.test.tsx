import { expect, it } from "vitest";
import { LabelRoom } from "./chartLabels";
import { shapeLine } from "./FxView";

type Op = [string, ...number[]] | ["fillText", string, number, number];

/** A context that writes down the words and the line a shape's line draws. */
function recording() {
  const ops: Op[] = [];
  const g = {
    canvas: document.createElement("canvas"), globalAlpha: 1, lineWidth: 1, strokeStyle: "", fillStyle: "",
    measureText: (text: string) => ({ width: text.length * 8 }),
    setLineDash: () => {}, fillRect: () => {},
    beginPath: () => {}, moveTo: (x: number, y: number) => { ops.push(["moveTo", x, y]); }, lineTo: (x: number, y: number) => { ops.push(["lineTo", x, y]); },
    stroke: () => {}, fillText: (text: string, x: number, y: number) => { ops.push(["fillText", text, x, y]); },
  };
  return { g: g as unknown as CanvasRenderingContext2D, ops };
}

// The Dow's line was drawn thick, and its "↓" was read through the line: the words stand on the side of the end the line leaves.
for (const [name, rise] of [["rises to the right edge", 5], ["falls to the right edge", -5], ["rises steeply", 20], ["falls moderately", -10], ["falls steeply", -20]] as const) {
  it(`keeps the words of a line that ${name} clear of the line itself`, () => {
    const { g, ops } = recording();
    const plot = 600;
    shapeLine(g, { price: 90 + rise, through: [{ t: 10, price: 90 }, { t: 20, price: 90 + rise }] as never, from: 10 }, true, "ダウ↓", t => t * 10, v => 400 - v, plot, 0, 500, 1.5, new LabelRoom(0, 500), true);
    const [, x0, y0] = ops.find(o => o[0] === "moveTo") as unknown as [string, number, number];
    const [, x1, y1] = ops.find(o => o[0] === "lineTo") as unknown as [string, number, number];
    const [, text, wx, wy] = ops.find(o => o[0] === "fillText") as unknown as ["fillText", string, number, number];
    const left = wx, right = wx + text.length * 8, ascent = 10, half = 1.25;
    for (let x = left; x <= right; x++) {
      const line = y0 + (y1 - y0) * (x - x0) / (x1 - x0);
      // The words occupy from their top (baseline - ascent) to their baseline: the stroke (half its width each side) stays off them.
      expect(line + half < wy - ascent || line - half > wy).toBe(true);
    }
  });
}
