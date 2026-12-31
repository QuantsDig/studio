import { afterEach, expect, it, vi } from "vitest";
import { GATE_MAX, createGate, failedForService } from "./barsGate";

afterEach(() => { vi.useRealTimers(); });

/** A read that is answered when the test says so. */
function reads() {
  const out: { n: number; signal: AbortSignal; answer: (v: unknown) => void; fail: (e: unknown) => void }[] = [];
  const start = (n: number) => (signal: AbortSignal) => new Promise<unknown>((answer, fail) => { out.push({ n, signal, answer, fail }); });
  return { out, start };
}
const flush = () => new Promise(r => setTimeout(r, 0));

it("sends at most GATE_MAX reads at once and the next one when a place is free", async () => {
  const gate = createGate();
  const { out, start } = reads();
  const done = Array.from({ length: 7 }, (_, i) => gate.run(1, undefined, start(i)));
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3]);
  expect(gate.stats()).toMatchObject({ running: GATE_MAX, queued: 3 });
  out[0].answer("a");
  expect(await done[0]).toBe("a");
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3, 4]);
  expect(gate.stats().peak).toBe(GATE_MAX);
});

it("sends the large chart's reads before the small charts' and the reads ahead, and lets it use one place more", async () => {
  const gate = createGate();
  const { out, start } = reads();
  for (let i = 0; i < 4; i++) void gate.run(1, undefined, start(i));
  void gate.run(2, undefined, start(10));
  void gate.run(1, undefined, start(11));
  void gate.run(0, undefined, start(12));
  // The large chart's read takes the fifth place at once; the others wait.
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3, 12]);
  out[0].answer(0);
  await flush();
  // Five were out: the small charts wait until one place more is free (four are out then, the most they may use).
  expect(out.length).toBe(5);
  out[1].answer(0);
  await flush();
  // Then the small chart's before the read ahead, though the read ahead came first.
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3, 12, 11]);
  out[2].answer(0);
  await flush();
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3, 12, 11, 10]);
});

it("never sends a read that was called off while it waited, and gives the place of one that was out back at once", async () => {
  const gate = createGate();
  const { out, start } = reads();
  const calls = Array.from({ length: 4 }, () => new AbortController());
  const runs = calls.map((c, i) => gate.run(1, c.signal, start(i)));
  const waiting = new AbortController();
  const late = gate.run(1, waiting.signal, start(9));
  waiting.abort();
  await expect(late).rejects.toMatchObject({ name: "AbortError" });
  expect(out.some(o => o.n === 9)).toBe(false);
  expect(gate.stats().queued).toBe(0);
  const next = gate.run(1, undefined, start(5));
  expect(out.length).toBe(4);
  calls[0].abort();
  await expect(runs[0]).rejects.toMatchObject({ name: "AbortError" });
  expect(out[0].signal.aborted).toBe(true);
  expect(out.map(o => o.n)).toEqual([0, 1, 2, 3, 5]);
  out[4].answer("five");
  expect(await next).toBe("five");
  // Already aborted: not even queued.
  const dead = new AbortController(); dead.abort();
  await expect(gate.run(0, dead.signal, start(7))).rejects.toMatchObject({ name: "AbortError" });
  expect(out.length).toBe(5);
});

it("waits after a failure of the Service's side (longer each time, a little apart), tries the read once more and then fails it", async () => {
  vi.useFakeTimers();
  const gate = createGate(4, { random: () => 0 });
  const { out, start } = reads();
  const fault = Object.assign(new Error("down"), { status: 500 });
  const result = gate.run(1, undefined, start(1));
  const caught = result.catch(e => e);
  out[0].fail(fault);
  await vi.advanceTimersByTimeAsync(0);
  expect(gate.stats().paused).toBe(true);
  // Nothing goes out while it waits, whatever came in meanwhile.
  void gate.run(0, undefined, start(2));
  expect(out.length).toBe(1);
  await vi.advanceTimersByTimeAsync(999);
  expect(out.length).toBe(1);
  await vi.advanceTimersByTimeAsync(2);
  expect(out.map(o => o.n)).toEqual([1, 2, 1]);
  out[2].fail(fault);
  await vi.advanceTimersByTimeAsync(0);
  expect(await caught).toBe(fault);
  // A second failure in a row waits twice as long.
  expect(gate.stats().paused).toBe(true);
  await vi.advanceTimersByTimeAsync(1_999);
  expect(gate.stats().paused).toBe(true);
  await vi.advanceTimersByTimeAsync(2);
  expect(gate.stats().paused).toBe(false);
});

it("does not wait for, or try again, what failed for the question's sake or was called off", async () => {
  const gate = createGate();
  const { out, start } = reads();
  const bad = Object.assign(new Error("no"), { status: 400 });
  const run = gate.run(1, undefined, start(1));
  out[0].fail(bad);
  await expect(run).rejects.toBe(bad);
  expect(gate.stats().paused).toBe(false);
  expect(out.length).toBe(1);
  expect([failedForService(bad), failedForService(Object.assign(new Error(), { status: 0 })), failedForService(Object.assign(new Error(), { status: 429 })), failedForService(new DOMException("x", "AbortError"))]).toEqual([false, true, true, false]);
});
