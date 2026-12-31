/**
 * The window every read of bars goes through (本番 2026-12-31 14:36, 並べる: 13 pairs laid out, 468 reads in 5 seconds, "Too many open files"):
 * at most `max` reads are out at once, the large chart's first, then its upper frames and reads ahead, then the small charts; a read that is called off
 * (its signal aborted) while it waits is never sent, and one that is out frees its place at once; after a failure the window waits a
 * little (and longer after each one in a row, a little apart from the others) before it sends the next, and a read that failed for the
 * Service's sake is tried once more.
 *
 * Not through it: the latest ticks and the quotes (their streams), the bars still forming (made from the rates seen) and the calls
 * that are not reads of bars.
 */

/** 0: the large chart and the screens with one chart; 1: its upper frames and its reads ahead of the view; 2: the small charts of the grid (they follow the large chart, so they never take a place from it). */
export type GatePriority = 0 | 1 | 2;

/** Reads out at once. The large chart's own may take one place more, so that it is not kept waiting by the small ones. */
export const GATE_MAX = 4;
/** The waits after a failure in a row (ms): 1 s, then twice as long each time, at most 8 s (a part of up to half of it is added). */
export const GATE_BACK_OFF = { first: 1_000, most: 8_000 } as const;

type Job = {
  priority: GatePriority; seq: number; ctl: AbortController; outer: AbortSignal | undefined; tries: number;
  start: (signal: AbortSignal) => Promise<unknown>; resolve: (v: unknown) => void; reject: (e: unknown) => void;
  running: boolean; done: boolean; onAbort: () => void;
};

const abortError = () => new DOMException("The read was called off", "AbortError");
const isAbort = (e: unknown) => e instanceof DOMException && e.name === "AbortError";

/** A failure of the Service's side (it could not be reached, was busy or broke), not of the question: the read is worth sending again. */
export function failedForService(e: unknown): boolean {
  if (isAbort(e)) return false;
  const status = (e as { status?: unknown } | null)?.status;
  return typeof status === "number" && (status === 0 || status === 429 || status >= 500);
}

export type Gate = {
  /** Sends `start` when a place is free; the answer is what `start` answers. Rejects at once with an AbortError when `signal` is aborted. */
  run<T>(priority: GatePriority, signal: AbortSignal | undefined, start: (signal: AbortSignal) => Promise<T>): Promise<T>;
  /** What is out and what waits now, and the most that were out at once since the last `reset` (for tests and measuring). */
  stats(): { running: number; queued: number; peak: number; paused: boolean };
  reset(): void;
};

export function createGate(max = GATE_MAX, opts: { random?: () => number; setTimer?: typeof setTimeout; clearTimer?: typeof clearTimeout; now?: () => number } = {}): Gate {
  const random = opts.random ?? Math.random, setTimer = opts.setTimer ?? setTimeout, clearTimer = opts.clearTimer ?? clearTimeout, now = opts.now ?? (() => Date.now());
  const queue: Job[] = [];
  let running = 0, seq = 0, peak = 0, failures = 0, pausedUntil = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function pump() {
    if (timer !== undefined) { clearTimer(timer); timer = undefined; }
    const wait = pausedUntil - now();
    if (wait > 0) { if (queue.length > 0) timer = setTimer(() => { timer = undefined; pump(); }, wait); return; }
    for (;;) {
      queue.sort((a, b) => a.priority - b.priority || a.seq - b.seq);
      const next = queue[0];
      if (!next) return;
      // The large chart's own reads may use one place more than the rest.
      if (running >= (next.priority === 0 ? max + 1 : max)) return;
      queue.shift();
      launch(next);
    }
  }

  function finish(job: Job) {
    if (!job.running) return;
    job.running = false;
    running--;
  }

  function launch(job: Job) {
    job.running = true;
    running++;
    peak = Math.max(peak, running);
    let answer: Promise<unknown>;
    try { answer = job.start(job.ctl.signal); } catch (e) { answer = Promise.reject(e); }
    answer.then(v => {
      finish(job);
      failures = 0;
      settle(job, () => job.resolve(v));
      pump();
    }, e => {
      finish(job);
      if (job.done) { pump(); return; }
      if (failedForService(e)) {
        failures++;
        const delay = Math.min(GATE_BACK_OFF.most, GATE_BACK_OFF.first * 2 ** (failures - 1));
        pausedUntil = Math.max(pausedUntil, now() + delay + Math.round(random() * delay / 2));
        if (job.tries > 0 && !job.ctl.signal.aborted) { job.tries--; job.seq = ++seq; queue.push(job); pump(); return; }
      }
      settle(job, () => job.reject(e));
      pump();
    });
  }

  function settle(job: Job, then: () => void) {
    if (job.done) return;
    job.done = true;
    job.outer?.removeEventListener("abort", job.onAbort);
    then();
  }

  return {
    run<T>(priority: GatePriority, signal: AbortSignal | undefined, start: (signal: AbortSignal) => Promise<T>): Promise<T> {
      if (signal?.aborted) return Promise.reject(abortError());
      return new Promise<T>((resolve, reject) => {
        const job: Job = {
          priority, seq: ++seq, ctl: new AbortController(), outer: signal, tries: 1, start, resolve: resolve as (v: unknown) => void, reject,
          running: false, done: false,
          onAbort: () => {
            // Called off: one that waits is never sent; one that is out is aborted and gives its place back at once (its answer is not wanted).
            job.ctl.abort();
            const at = queue.indexOf(job);
            if (at >= 0) queue.splice(at, 1);
            finish(job);
            settle(job, () => reject(abortError()));
            pump();
          },
        };
        signal?.addEventListener("abort", job.onAbort, { once: true });
        queue.push(job);
        pump();
      });
    },
    stats: () => ({ running, queued: queue.length, peak, paused: pausedUntil > now() }),
    reset() { queue.length = 0; running = 0; peak = 0; failures = 0; pausedUntil = 0; if (timer !== undefined) { clearTimer(timer); timer = undefined; } },
  };
}

/** The one window of the screen. */
export const barsGate = createGate();
