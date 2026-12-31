import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { barsGate } from "./barsGate";
import { MINI_BARS, useBars, type BarsRead } from "./FxView";

const MINUTE = 60_000, HOUR = 60 * MINUTE;
const T = Date.UTC(2026, 11, 1, 8, 10);
const later = (ms: number) => act(async () => { await new Promise(r => setTimeout(r, ms)); });

beforeEach(() => barsGate.reset());
afterEach(() => barsGate.reset());

/** Bars of the minutes asked for; answered when `release` is called, or at once. */
function serve(hold = false) {
  const asked: { from: number; to: number; signal: AbortSignal; release: () => void }[] = [];
  const read: BarsRead = (_p, _f, from, to, signal) => new Promise(resolve => {
    const answer = () => {
      const t: number[] = [];
      for (let x = Math.ceil(from / MINUTE) * MINUTE; x < to; x += MINUTE) t.push(x);
      const c = t.map(() => 1);
      resolve({ t, bid: [c, c, c, c], ask: [c, c, c, c], truncated: false, elapsed_ms: 1 } as never);
    };
    asked.push({ from, to, signal: signal!, release: answer });
    if (!hold) answer();
  });
  return { asked, read };
}

/**
 * 本番 2026-12-31 14:36 (並べる): with nothing kept yet, each step of a drag sent a whole new read at once and called off the one before
 * (75 reads of the same span in 5 seconds, the Service slow to answer). Now the steps after the first read wait for the span to stand still,
 * and a read that is out and takes in what is wanted is not sent again.
 */
it("sends one read for the first look and one more after a drag that went on while it was out, not one for each step", async () => {
  const { asked, read } = serve(true);
  let span = { from: T - 2 * HOUR, to: T };
  const { rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false, { maxWaitMs: 5000 }));
  await later(10);
  expect(asked.length).toBe(1);
  // Twenty steps to the left, 30 ms apart (each less than the 150 ms wait), the first read still not answered.
  for (let i = 1; i <= 20; i++) { span = { from: span.from - 5 * MINUTE, to: span.to - 5 * MINUTE }; rerender(); await later(30); }
  expect(asked.length).toBe(1);
  await later(200);
  // One read for where the drag stopped (it calls off the first, which no longer takes in what is wanted).
  expect(asked.length).toBe(2);
  expect(asked[0].signal.aborted).toBe(true);
  expect(asked[1].signal.aborted).toBe(false);
  expect(asked[1].from).toBeLessThanOrEqual(span.from - 2 * HOUR);
});

it("does not send a read for a span that the read out already takes in, and looks again when its answer comes", async () => {
  const { asked, read } = serve(true);
  let span = { from: T - 2 * HOUR, to: T };
  const { result, rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false));
  await later(10);
  expect(asked.length).toBe(1);
  // A smaller span inside the one asked for (the read takes a screen more on each side).
  span = { from: T - HOUR, to: T - 30 * MINUTE };
  rerender();
  await later(300);
  expect(asked.length).toBe(1);
  expect(result.current.pending.current).toBe(true);
  await act(async () => { asked[0].release(); });
  await later(300);
  expect(asked.length).toBe(1);
  expect(result.current.pending.current).toBe(false);
  expect(result.current.kept?.t.length).toBeGreaterThan(0);
});

it("looks at the span again when the read ended after the span had moved beyond what it took in", async () => {
  const { asked, read } = serve(true);
  let span = { from: T - 2 * HOUR, to: T };
  const { result, rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false));
  await later(10);
  span = { from: T - 20 * HOUR, to: T - 18 * HOUR };
  rerender();
  await later(10);
  // Answered before the move's own read is sent (150 ms): the first read's answer arrives, the span is not covered by it.
  await act(async () => { asked[0].release(); });
  await later(400);
  expect(asked.length).toBeGreaterThanOrEqual(2);
  await act(async () => { asked.at(-1)!.release(); });
  await later(100);
  const shown = result.current.kept!.t.filter(t => t >= span.from && t < span.to).length;
  expect(shown).toBe(120);
});

it("reads only the left of what is kept for a move to the left, a screen more, while the newest was read a moment ago", async () => {
  const { asked, read } = serve();
  let span = { from: T - 2 * HOUR, to: T };
  const { rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false, { ahead: false }));
  await later(300);
  const reads = asked.length;
  const keptFrom = asked[0].from;
  span = { from: T - 5 * HOUR, to: T - 3 * HOUR };
  rerender();
  await later(400);
  expect(asked.length).toBe(reads + 1);
  const last = asked.at(-1)!;
  // To the left of what was kept (not the whole span again up to the newest), and two screens further than the span's left (its own margin and the extra one).
  expect(last.to).toBe(keptFrom);
  expect(last.from).toBeLessThanOrEqual(span.from - 4 * HOUR);
});

it("does not read the bars beside the span ahead for a small chart, and reads them for the chart looked at, after its own reads", async () => {
  const mini = serve();
  const span = { from: T - 2 * HOUR, to: T - HOUR };
  let seen = span;
  const small = renderHook(() => useBars("USD_JPY", "m1", seen, T - 100 * HOUR, T, mini.read, false, MINI_BARS));
  await later(100);
  expect(mini.asked.length).toBe(1);
  seen = { from: span.from - 40 * MINUTE, to: span.to - 40 * MINUTE };
  small.rerender();
  // It waits 250 ms for the view to stand still, then reads what it needs and nothing beside it.
  await later(150);
  expect(mini.asked.length).toBe(1);
  await later(300);
  expect(mini.asked.length).toBe(2);
  const large = serve();
  let view = span;
  const { rerender } = renderHook(() => useBars("EUR_JPY", "m1", view, T - 100 * HOUR, T, large.read, false));
  await later(300);
  expect(large.asked.length).toBe(1);
  // A move to the left by 40 minutes: the read for what it needs (priority 0) and, besides, the read ahead (priority 1) on its left.
  view = { from: span.from - 40 * MINUTE, to: span.to - 40 * MINUTE };
  rerender();
  await later(400);
  expect(large.asked.length).toBe(3);
});

it("sends the read of a span that keeps moving after maxWaitMs, not only when it stands still", async () => {
  const { asked, read } = serve();
  let span = { from: T - 2 * HOUR, to: T };
  const { rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 300 * HOUR, T, read, false, { settleMs: 150, maxWaitMs: 400, ahead: false }));
  await later(100);
  const first = asked.length;
  // A long move to the left (a screen every 100 ms) with a pause shorter than the wait between the steps.
  for (let i = 1; i <= 12; i++) { span = { from: span.from - 3 * HOUR, to: span.to - 3 * HOUR }; rerender(); await later(100); }
  // 1.2 s of moving: more than one read went out meanwhile (each a screen further), though the span never stood still for 150 ms.
  expect(asked.length).toBeGreaterThanOrEqual(first + 2);
});

it("says it is waiting for a read from the moment the span moves out of what is kept until the read is out, and not when nothing is to be read", async () => {
  const { read } = serve();
  let span = { from: T - 2 * HOUR, to: T - HOUR };
  const { result, rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false, MINI_BARS));
  await later(100);
  await later(400);
  expect(result.current.waiting).toBe(false);
  span = { from: span.from - 3 * HOUR, to: span.to - 3 * HOUR };
  rerender();
  await later(50);
  expect(result.current.waiting).toBe(true);
  await later(400);
  expect(result.current.waiting).toBe(false);
  // Back to what is kept: nothing to read, nothing to wait for.
  span = { from: span.from + 3 * HOUR, to: span.to + 3 * HOUR };
  rerender();
  await later(50);
  expect(result.current.waiting).toBe(false);
});

it("does not go on saying it waits when the span comes back into what a read out takes in before its own read was sent", async () => {
  const { asked, read } = serve(true);
  let span = { from: T - 2 * HOUR, to: T };
  const { result, rerender } = renderHook(() => useBars("USD_JPY", "m1", span, T - 100 * HOUR, T, read, false, MINI_BARS));
  await later(10);
  expect(asked.length).toBe(1);
  // A move far to the left: a read of it is wanted and waits for the view to stand still.
  span = { from: T - 60 * HOUR, to: T - 58 * HOUR };
  rerender();
  await later(50);
  expect(result.current.waiting).toBe(true);
  // Back inside the span the read out takes in, before that wait is over: no read of its own is sent, the one out is waited for.
  span = { from: T - HOUR, to: T - 30 * MINUTE };
  rerender();
  await later(400);
  expect(asked.length).toBe(1);
  expect(result.current.waiting).toBe(false);
  expect(result.current.loading).toBe(true);
  // The answer has no bar in it (the pair has none there): nothing is said to be coming.
  await act(async () => { asked[0].release(); });
  await later(100);
  expect(result.current.waiting).toBe(false);
  expect(result.current.loading).toBe(false);
});
