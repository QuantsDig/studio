// The live minutes of the currency pairs on screen, pushed by the Service (`GET /api/fx/stream`, SSE),
// with the reads every 2 s (`GET /api/fx/live/<pair>`) when the push cannot be had.
import { useEffect, useRef, useState } from "react";
import { fxViewApi, type FxLive, type FxLiveBar } from "./api";

/** The finished minutes kept per pair (as the Service keeps). */
export const RECENT = 240;
/** A pushed stream that has sent nothing (its ping every 15 s too) for this long (ms) is taken as lost: the reads take over, and the screen says the updates have stopped. */
export const STREAM_QUIET_MS = 40_000;
/** How often that is looked at (ms). */
const STREAM_LOOK_MS = 5000;
/** The failed reads in a row after which the updates are told as stopped. */
const READS_LOST = 2;

export type Lives = Record<string, FxLive>;
/** How the live minutes come: pushed, read every 2 s, or not yet. */
export type LiveWay = "push" | "poll" | "none";

/** One pushed event applied to what is held: `snapshot` replaces a pair, `live` its minute being made and last rate, `bar` adds a finished minute. */
export function applyEvent(lives: Lives, type: string, data: unknown): Lives {
  const d = data as { pair?: string };
  if (!d || typeof d.pair !== "string") return lives;
  const was = lives[d.pair] ?? { pair: d.pair, provider: null, current: null, bars: [], last: null };
  if (type === "snapshot") return { ...lives, [d.pair]: data as FxLive };
  if (type === "live") {
    const x = data as { current?: FxLiveBar | null; last?: FxLive["last"]; as_of?: number };
    return { ...lives, [d.pair]: { ...was, current: x.current ?? was.current, last: x.last ?? was.last, as_of: x.as_of ?? x.last?.received ?? was.as_of } };
  }
  if (type === "bar") {
    const bar = (data as { bar?: FxLiveBar }).bar;
    if (!bar || was.bars.at(-1)?.t === bar.t) return lives;
    const bars = [...was.bars, bar].slice(-RECENT);
    return { ...lives, [d.pair]: { ...was, bars, current: was.current?.t === bar.t ? null : was.current } };
  }
  return lives;
}

/**
 * The live minutes of `pairs` (comma-separated). Pushed through EventSource when the Service has the stream;
 * read every 2 s otherwise (every 10 s while nothing is live yet). Redrawing follows the screen's frames, not each event.
 * `lost` says the updates have stopped coming: a stream that was open and then sent nothing (not even its ping) for
 * STREAM_QUIET_MS is closed and the reads take over; reads that fail twice in a row (the Service is down) say it too. A read or an event
 * that comes clears it. What is held stays (the last values), so the screen can show them with that note.
 */
export function useLives(pairs: string): { lives?: Lives; ms?: number; way: LiveWay; events: number; lost?: boolean } {
  const [state, setState] = useState<{ lives?: Lives; ms?: number; way: LiveWay; events: number; lost?: boolean }>({ way: "none", events: 0 });
  const held = useRef<Lives>({});
  useEffect(() => {
    held.current = {};
    setState({ way: "none", events: 0 });
    if (!pairs) return;
    let stop = false, idle = 0, events = 0, frame = 0, failed = 0, lost = false, polling: ReturnType<typeof setInterval> | undefined, quiet: ReturnType<typeof setInterval> | undefined;
    const ask = new AbortController();
    const show = (way: LiveWay, ms?: number) => {
      if (frame) return;
      const draw = () => { frame = 0; if (!stop) setState({ lives: held.current, ms, way, events, lost }); };
      frame = typeof requestAnimationFrame === "function" ? requestAnimationFrame(draw) : (setTimeout(draw, 16) as unknown as number);
    };
    const poll = () => {
      if (stop || document.visibilityState === "hidden" || (idle > 0 && idle++ % 5 !== 0)) return;
      const started = performance.now();
      Promise.all(pairs.split(",").map(p => fxViewApi.live(p, ask.signal))).then(all => {
        failed = 0;
        if (lost) { lost = false; setState(was => was.lost ? { ...was, lost: false } : was); }
        if (all.every(l => !l.current && l.bars.length === 0 && !l.last)) { idle = Math.max(idle, 1); return; }
        idle = 0;
        held.current = Object.fromEntries(all.map(l => [l.pair, l]));
        show("poll", Math.round(performance.now() - started));
      }, () => {
        // An answer that does not come is not "nothing is live": after two in a row the screen says the updates have stopped.
        if (!ask.signal.aborted && ++failed >= READS_LOST && !lost) { lost = true; setState(was => was.lost ? was : { ...was, lost: true }); }
      });
    };
    const fallBack = () => { if (!polling && !stop) { poll(); polling = setInterval(poll, 2000); } };
    let source: EventSource | undefined;
    if (typeof EventSource === "function") {
      let opened = false;
      // The pairs are table names (A–Z and _), sent as they are: the Service reads the query undecoded.
      source = new EventSource(`/api/fx/stream?pairs=${pairs}`);
      let heard = performance.now();
      const on = (type: string) => (e: MessageEvent) => {
        heard = performance.now();
        try { held.current = applyEvent(held.current, type, JSON.parse(e.data)); } catch { return; }
        events++;
        failed = 0;
        lost = false;
        if (polling) { clearInterval(polling); polling = undefined; }
        show("push");
      };
      for (const type of ["snapshot", "live", "bar"]) source.addEventListener(type, on(type) as EventListener);
      // The Service's ping (every 15 s): the stream is alive when few rates come (a closed market), which is not the same as lost.
      source.addEventListener("ping", () => { heard = performance.now(); if (lost) { lost = false; failed = 0; show("push"); } });
      source.onopen = () => { opened = true; heard = performance.now(); };
      // Opened once and then nothing, not even the ping (a relay cut, the Service gone quiet): the browser does not say so, and the last rates
      // would stay on the screen as if they were the latest. Read instead, and say the updates have stopped until a read answers.
      quiet = setInterval(() => {
        if (stop || !source || performance.now() - heard < STREAM_QUIET_MS) return;
        source.close(); source = undefined;
        lost = true;
        if (frame) { if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(frame); else clearTimeout(frame); frame = 0; }
        setState(was => ({ ...was, way: "poll", lost: true }));
        fallBack();
      }, STREAM_LOOK_MS);
      // Never opened (an older Service without the stream, or refused): read instead. A stream that drops
      // reconnects by itself; the reads fill in meanwhile.
      source.onerror = () => {
        if (!opened) { source?.close(); source = undefined; }
        fallBack();
      };
    } else fallBack();
    return () => { stop = true; ask.abort(); source?.close(); clearInterval(quiet); if (polling) clearInterval(polling); if (frame) (typeof cancelAnimationFrame === "function" ? cancelAnimationFrame(frame) : clearTimeout(frame)); };
  }, [pairs]);
  return state;
}
