import { act, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FxLiveBar } from "./api";
import { Candles, type Quote } from "./FxView";
import { useLives } from "./fxStream";
import { overlayOf } from "./indicators";
import { useRecentTrades } from "./CryptoView";

/**
 * 受信から画面が変わるまで: a pushed trade (crypto) and a pushed live rate (currency) fed the same way (a FakeSource event every 200 ms,
 * 25 of them, 7 s of market time each so that minutes turn), to the same Candles on the same terminal. Two times each, apart: from the event
 * to the list (the price shown) and from the event to the next drawing of the candles. The numbers are printed (the page's own timer; jsdom).
 */
afterEach(() => vi.unstubAllGlobals());

const M = 60_000, T0 = Date.UTC(2026, 0, 1), N = 25, EVERY = 200, HELD = 20;

class FakeSource {
  static last: FakeSource | undefined;
  listeners: Record<string, (e: MessageEvent) => void> = {};
  onopen?: () => void; onerror?: () => void; closed = false; readyState = 1;
  constructor(public url: string) { FakeSource.last = this; }
  addEventListener(type: string, f: (e: MessageEvent) => void) { this.listeners[type] = f; }
  close() { this.closed = true; }
  send(type: string, data: unknown) { this.listeners[type]({ data: JSON.stringify(data) } as MessageEvent); }
}

const kept = (() => {
  const t = Array.from({ length: HELD }, (_, i) => T0 + i * M), col = t.map((_, i) => 100 + i);
  return { from: t[0], to: t[HELD - 1] + M, t, bid: [col, col, col, col], ask: [col, col, col, col] };
})();
const lastHeld = kept.t[HELD - 1];
const timeOf = (i: number) => lastHeld + M + i * 7_000;
const priceOf = (i: number) => 1000 + i;
const bar = (t: number, p: number): FxLiveBar => ({ t, bid: [p, p, p, p], ask: [p, p, p, p], ticks: 1, first: t, last: t, gap: false });

function Chart({ quote, madeFrom, draws }: { quote?: Quote; madeFrom?: "trades"; draws: number[] }) {
  const g = new Proxy({}, { get: (_, n) => n === "clearRect" ? () => { draws.push(performance.now()); } : n === "measureText" ? (s: string) => ({ width: s.length * 6 }) : () => ({}), set: () => true });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as unknown as typeof HTMLCanvasElement.prototype.getContext);
  return <Candles kept={kept} takenTo={lastHeld} madeFrom={madeFrom} version={1} side="mid" span={{ from: kept.t[0], to: lastHeld + 12 * M }} pip={1} frame="m1" first={kept.t[0]}
    end={lastHeld + 11 * M} overlay={overlayOf(undefined)} quote={quote} onDraw={() => {}} />;
}

function Crypto({ draws, shown }: { draws: number[]; shown: Map<string, number> }) {
  const r = useRecentTrades("BTC_JPY", true);
  const price = r.quote?.now.bid;
  if (price !== undefined && !shown.has(String(price))) shown.set(String(price), performance.now());
  return <><p>{price ?? "-"}</p><Chart quote={r.quote} madeFrom="trades" draws={draws} /></>;
}

function Fx({ draws, shown }: { draws: number[]; shown: Map<string, number> }) {
  const s = useLives("USD_JPY");
  const live = s.lives?.USD_JPY;
  const price = live?.last?.bid;
  if (price !== undefined && !shown.has(String(price))) shown.set(String(price), performance.now());
  const quote: Quote | undefined = live?.last ? { now: { pair: "USD_JPY", bid: live.last.bid, ask: live.last.ask, t: live.last.t }, seen: [], live } : undefined;
  return <><p>{price ?? "-"}</p><Chart quote={quote} draws={draws} /></>;
}

const median = (v: number[]) => [...v].sort((a, b) => a - b)[Math.floor(v.length / 2)];

async function run(feed: "crypto" | "fx") {
  FakeSource.last = undefined;
  vi.stubGlobal("EventSource", FakeSource);
  vi.stubGlobal("devicePixelRatio", 1);
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 200, headers: { "content-type": "application/json" } })));
  const draws: number[] = [], shown = new Map<string, number>(), sent: number[] = [];
  const { unmount } = render(feed === "crypto" ? <Crypto draws={draws} shown={shown} /> : <Fx draws={draws} shown={shown} />);
  const src = FakeSource.last!;
  act(() => { src.onopen?.(); });
  if (feed === "crypto") act(() => src.send("snapshot", { symbol: "BTC_JPY", writing: true, seq: 1, trades: [[timeOf(-1), "BUY", 999, 1]] }));
  else act(() => src.send("snapshot", { pair: "USD_JPY", provider: "gmo-fx", current: bar(timeOf(-1) - (timeOf(-1) % M), 999), bars: [], last: { bid: 999, ask: 999, t: timeOf(-1), received: timeOf(-1) } }));
  await new Promise(r => setTimeout(r, 100));
  for (let i = 0; i < N; i++) {
    sent.push(performance.now());
    const t = timeOf(i), p = priceOf(i);
    if (feed === "crypto") act(() => src.send("trades", { symbol: "BTC_JPY", seq: 2 + i, trades: [[t, "BUY", p, 1]] }));
    else act(() => src.send("live", { pair: "USD_JPY", current: bar(t - (t % M), p), last: { bid: p, ask: p, t, received: t }, as_of: t }));
    await new Promise(r => setTimeout(r, EVERY));
  }
  const list = sent.map((s, i) => (shown.get(String(priceOf(i))) ?? NaN) - s);
  const candles = sent.map((s, i) => { const at = shown.get(String(priceOf(i))) ?? NaN; return (draws.find(d => d >= at - 1) ?? NaN) - s; });
  unmount();
  return { list, candles };
}

it("shows a pushed crypto trade in the list and the candles as fast as a pushed currency rate, without waiting for a read", async () => {
  const fx = await run("fx"), crypto = await run("crypto");
  const row = (name: string, r: { list: number[]; candles: number[] }) => `${name}: list median ${median(r.list).toFixed(1)} ms (max ${Math.max(...r.list).toFixed(1)}), candles median ${median(r.candles).toFixed(1)} ms (max ${Math.max(...r.candles).toFixed(1)})`;
  console.info(`LATENCY ${row("fx", fx)}\nLATENCY ${row("crypto", crypto)}`);
  expect(screen.queryByText("-")).toBeNull();
  // Every event reached both, and within a second (no 1 s or 2 s read in the way): the frame (16 ms) plus the drawing.
  for (const r of [fx, crypto]) {
    expect(r.list.every(Number.isFinite) && r.candles.every(Number.isFinite)).toBe(true);
    expect(Math.max(...r.list)).toBeLessThan(500);
    expect(Math.max(...r.candles)).toBeLessThan(500);
  }
  // The same order as the currency's (a margin for the timer's noise): the crypto's median is not more than 3 frames behind it.
  expect(median(crypto.list)).toBeLessThan(median(fx.list) + 50);
  expect(median(crypto.candles)).toBeLessThan(median(fx.candles) + 50);
}, 30_000);
