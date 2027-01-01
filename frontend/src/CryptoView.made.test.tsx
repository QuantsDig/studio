import { render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FxLiveBar } from "./api";
import { Candles, type Quote } from "./FxView";
import { overlayOf } from "./indicators";

afterEach(() => vi.restoreAllMocks());

const M = 60_000, T0 = Date.UTC(2026, 0, 1), n = 20;

/** A canvas that records the text laid and each line begun (`moveTo`) with the stroke colour then. */
function recorder() {
  const texts: string[] = [], moves: { colour: string; x: number }[] = [];
  let stroke = "";
  const g: Record<string | symbol, unknown> = new Proxy({} as Record<string | symbol, unknown>, {
    get: (_, name) => name === "fillText" ? (s: string) => { texts.push(s); }
      : name === "moveTo" ? (x: number) => { moves.push({ colour: stroke, x }); }
      : name === "measureText" ? (s: string) => ({ width: s.length * 6 })
      : name === "strokeStyle" ? stroke : () => ({}),
    set: (_, name, v) => { if (name === "strokeStyle") stroke = String(v); return true; },
  });
  return { g, texts, moves };
}

const minute = (at: number): FxLiveBar => {
  const p = 100 + at;
  return { t: T0 + (n - 1 + at) * M, bid: [p, p + 1, p - 1, p], ask: [p, p + 1, p - 1, p], ticks: 3, first: 0, last: 0, gap: false };
};

function chart(madeFrom: "trades" | undefined, ats: number[]) {
  const { g, texts, moves } = recorder();
  vi.stubGlobal("devicePixelRatio", 1);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as unknown as typeof HTMLCanvasElement.prototype.getContext);
  const t = Array.from({ length: n }, (_, i) => T0 + i * M);
  const col = t.map((_, i) => 100 + i);
  const kept = { from: t[0], to: t[n - 1] + M, t, bid: [col, col.map(v => v + 1), col.map(v => v - 1), col], ask: [col, col.map(v => v + 1), col.map(v => v - 1), col] };
  const lastHeld = t[n - 1], now = lastHeld + (Math.max(...ats) + 1) * M;
  const live = { pair: "BTC_JPY", provider: null, current: null, bars: ats.map(minute), last: null, as_of: now };
  const quote: Quote = { now: { pair: "BTC_JPY", bid: 130, ask: 130, t: now - 1 }, seen: [], live };
  const view = render(<Candles kept={kept} takenTo={lastHeld} madeFrom={madeFrom} version={1} side="mid" span={{ from: t[0], to: now + 2 * M }} pip={1} frame="m1" first={t[0]} end={now}
    overlay={overlayOf(undefined)} quote={quote} onDraw={() => {}} />);
  return { view, texts, moves };
}

it("draws the minutes made of trades at their own time (an untraded minute is an empty slot), told as made of trades, not live", () => {
  // Minutes 1, 2, 4 and 5 after the last taken in: 3 had no trade.
  const { texts, moves, view } = chart("trades", [1, 2, 4, 5]);
  const fresh = [...new Set(moves.filter(m => m.colour.includes("49,92,155") || m.colour.includes("315c9b")).map(m => Math.round(m.x)))];
  expect(texts).toContain("取引から作った足");
  expect(texts).not.toContain("リアルタイム");
  const xs = fresh.sort((a, b) => a - b).slice(-4);
  const step = xs[1] - xs[0];
  expect(step).toBeGreaterThan(2);
  // Slots 1, 2, 4, 5: the third bar is two steps from the second, as its time is.
  expect(xs[2] - xs[1]).toBeGreaterThanOrEqual(2 * step - 1);
  expect(xs[3] - xs[2]).toBeLessThanOrEqual(step + 1);
  view.unmount();
});

it("closes the live minutes up as before for the currency chart (no madeFrom)", () => {
  const { texts, moves, view } = chart(undefined, [1, 2, 4, 5]);
  const fresh = [...new Set(moves.filter(m => m.colour.includes("49,92,155") || m.colour.includes("315c9b")).map(m => Math.round(m.x)))].sort((a, b) => a - b).slice(-4);
  const step = fresh[1] - fresh[0];
  expect(texts).toContain("リアルタイム");
  expect(fresh[2] - fresh[1]).toBeLessThanOrEqual(step + 1);
  view.unmount();
});
