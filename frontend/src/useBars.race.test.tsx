import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import { useBars, type BarsRead } from "./FxView";

const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;
const T = Date.UTC(2026, 11, 1, 8, 10);

/**
 * (QDS /fx): changing the frame and the span one after the other sometimes left 「この範囲に足はありません」 until the page was
 * read again. A read ahead of the earlier span answered after the span had moved far away, and the bars it brought (of the old place)
 * took the place of those read for the new span.
 */
it("keeps the bars of the span shown when a read ahead of an earlier span answers after the span moved far away", async () => {
  let first = true;
  const late: AbortSignal[] = [];
  const read: BarsRead = async (_p, _f, from, to, signal) => {
    // The first read and those of the far past answer at once; the others near the end (the read ahead) answer late.
    const slow = !first && from > T - 30 * DAY;
    first = false;
    if (slow) { late.push(signal!); await new Promise(r => setTimeout(r, 1500)); }
    const t: number[] = [];
    for (let x = Math.ceil(from / MINUTE) * MINUTE; x < to && t.length < 5000; x += MINUTE) t.push(x);
    const c = t.map(() => 1);
    return { t, bid: [c, c, c, c], ask: [c, c, c, c], truncated: false, elapsed_ms: 1 } as never;
  };
  let span = { from: T - 2 * HOUR, to: T };
  const { result, rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 120 * DAY, T, read, false));
  // The first read.
  await act(async () => { await new Promise(r => setTimeout(r, 50)); });
  // The span is moved to a day two months before. While its read waits (150 ms), the bars kept are still those of the end, and a read
  // ahead to their left is asked (late); the read of the new span answers first.
  span = { from: T - 60 * DAY, to: T - 60 * DAY + 2 * HOUR };
  rerender();
  // In steps: what the answers set is drawn (and the effects run) at the end of each.
  for (let i = 0; i < 40; i++) await act(async () => { await new Promise(r => setTimeout(r, 50)); });
  const kept = result.current.kept!;
  const shown = kept.t.filter(t => t >= span.from && t < span.to).length;
  expect(shown).toBe(120);
  // And the read ahead of the old place is called off, not left to hold the Service.
  expect(late.length).toBeGreaterThan(0);
  expect(late.every(s => s.aborted)).toBe(true);
});
