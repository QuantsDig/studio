import { render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CryptoView from "./CryptoView";
import { resetScreenBridge, screenState } from "./screenBridge";

beforeEach(() => { localStorage.clear(); localStorage.setItem("qrp.crypto-view.layout", "grid"); resetScreenBridge(); });
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const T = Date.UTC(2026, 11, 12, 0, 0);
const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };

/** A symbol that trades to three decimals (as a synthetic XRP/JPY) and one that trades in whole yen. */
const BARS: Record<string, number[][]> = {
  XRP_JPY: [[123.45, 123.451, 123.452], [123.46, 123.46, 123.46], [123.44, 123.44, 123.44], [123.451, 123.452, 123.4]],
  BTC_JPY: [[15_000_100, 15_000_200, 15_000_300], [15_000_400, 15_000_400, 15_000_400], [15_000_000, 15_000_000, 15_000_000], [15_000_200, 15_000_300, 15_000_100]],
};
const LAST: Record<string, number> = { XRP_JPY: 123.4, BTC_JPY: 15_000_100 };

function serve(pairs: string[]) {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/crypto/symbols") return json({ pairs: pairs.map(pair => ({ pair, pip_size: 1, held, last: { t: T, bid: LAST[pair], ask: LAST[pair] }, previous_close: null, live_to: null })), max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/ticks/")) return json({ error: { code: "LAN_LOCAL_ONLY", message: "no" } }, 403);
    if (u.startsWith("/api/crypto/bars/")) {
      const pair = u.split("/")[4];
      return json({ pair, frame: "m1", pip_size: 1, t: [T - 120_000, T - 60_000, T], bid: BARS[pair], ask: BARS[pair], minutes: [1, 1, 1], volume: [1, 1, 1], untraded: [false, false, false], total: 3, truncated: false, elapsed_ms: 1 });
    }
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
}

it("gives the bars to the AI with the decimals of the symbol (two closes 0.001 apart stay apart), and the small chart's price with them", async () => {
  serve(["XRP_JPY", "BTC_JPY"]);
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "XRP/JPY" })).toBeInTheDocument();
  await vi.waitFor(() => {
    const view = screenState("/crypto").view as { bars_in_view?: { bars: { c: number }[] } };
    expect(view.bars_in_view?.bars.length).toBe(3);
  });
  const view = screenState("/crypto").view as { bars_in_view: { bars: { t: string; o: number; h: number; l: number; c: number }[] } };
  // Newest first.
  expect(view.bars_in_view.bars.map(b => b.c)).toEqual([123.4, 123.452, 123.451]);
  expect(view.bars_in_view.bars.map(b => b.o)).toEqual([123.452, 123.451, 123.45]);
  // The whole-yen symbol stays whole.
  const small = within(await screen.findByLabelText("ほかの銘柄"));
  expect(small.getByLabelText("BTC/JPY の小さいチャート")).toHaveTextContent("15,000,100");
});

it("writes the small chart's last price with the decimals of its symbol", async () => {
  LAST.XRP_JPY = 123.456;
  serve(["BTC_JPY", "XRP_JPY"]);
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
  const mini = await screen.findByLabelText("XRP/JPY の小さいチャート");
  await vi.waitFor(() => expect(mini).toHaveTextContent("123.456"));
  LAST.XRP_JPY = 123.4;
});

it("writes the trades of the tape and the price of its summary with the decimals of the symbol", async () => {
  const ticks = { pair: "XRP_JPY", held: { first: T - 3_600_000, last: T, days: 1 }, widths: [1, 5, 15, 30] };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    if (u === "/api/crypto/symbols") return json({ pairs: [{ pair: "XRP_JPY", pip_size: 1, held, last: { t: T, bid: 123.4, ask: 123.4 }, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/ticks/held/")) return json(ticks);
    if (u.startsWith("/api/crypto/ticks/recent/")) return json({ pair: "XRP_JPY", writing: true, trades: [[T + 1_000, "BUY", 123.45, 10], [T + 2_000, "SELL", 123.4, 20]], next: { day: "2026-12-12", at: 100 }, cut: false, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/ticks/bars/")) return json({ pair: "XRP_JPY", frame: "s30", pip_size: 1, t: [T], bid: [[123.4], [123.4], [123.4], [123.4]], ask: [[123.4], [123.4], [123.4], [123.4]], volume: [1], trades: [1], untraded: [false], total: 1, truncated: false, from: T - 3_600_000, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/bars/")) return json({ pair: "XRP_JPY", frame: "m1", pip_size: 1, t: [T], bid: BARS.XRP_JPY.map(c => [c[0]]), ask: BARS.XRP_JPY.map(c => [c[0]]), minutes: [1], volume: [1], untraded: [false], total: 1, truncated: false, elapsed_ms: 1 });
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
  render(<CryptoView />);
  const tape = await screen.findByText(/市場の最新の取引/, { selector: "summary" });
  await vi.waitFor(() => expect(tape).toHaveTextContent("2 件"), { timeout: 3000 });
  // Newest first; the price 123.4 is written 123.400 beside 123.450 (the same decimals in every row and in the summary).
  const rows = [...tape.closest("details")!.querySelectorAll("tbody tr")].map(r => r.textContent);
  expect(rows).toEqual([expect.stringMatching(/売り123\.40020$/), expect.stringMatching(/買い123\.45010$/)]);
  expect(tape).toHaveTextContent("123.400");
}, 10_000);
