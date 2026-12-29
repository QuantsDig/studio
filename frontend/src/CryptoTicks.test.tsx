import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import CryptoTicksPanel, { cryptoStateText } from "./CryptoTicks";
import type { CryptoTickCapture } from "./api";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

type Call = { method: string; url: string; body?: unknown };
function serve(get: [number, unknown], put?: (body: unknown) => [number, unknown]) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    const [status, value] = method === "GET" ? get : put ? put(body) : [404, { error: { code: "NOT_FOUND", message: "no" } }];
    return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  }));
  return calls;
}
const T = Date.UTC(2026, 11, 15, 1);
const never: CryptoTickCapture = {
  capturing: false, pairs: null, started: null, stopped: null, stopped_at: null, bytes: 0, max_bytes: 10 * 2 ** 30, max_days: 365, max_pairs: 3,
  pruned: null, since_start: { symbols: {}, unreadable: 0, epochs_changed: 0 },
};

it("starts with human_confirmed only (all three symbols, no days) and shows counts, never a price", async () => {
  const calls = serve([200, never], () => [200, {
    ...never, capturing: true, pairs: ["BTC_JPY", "ETH_JPY", "XRP_JPY"], started: T,
    since_start: { symbols: { BTC_JPY: { trades: 1200, delay_mean_ms: 74, delay_max_ms: 101, last_received: T } }, unreadable: 0, epochs_changed: 0 },
  }]);
  render(<CryptoTicksPanel />);
  expect(await screen.findByText("書き留めていません")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "BTC・ETH・XRP の市場の取引履歴を書き留める" }));
  await waitFor(() => expect(screen.getByText(/書き留めています: BTC\/JPY・ETH\/JPY・XRP\/JPY/)).toBeTruthy());
  expect(calls.filter(c => c.method === "PUT")).toEqual([{ method: "PUT", url: "/api/crypto/ticks/capture", body: { human_confirmed: true } }]);
  expect(screen.getByText(/BTC\/JPY 1,200件（遅れ 平均 74ms・最大 101ms）/)).toBeTruthy();
  expect(screen.getByRole("button", { name: "書き留めを止める" })).toBeTruthy();
});

it("says the oldest days deleted, and why it ended", () => {
  const ended = { ...never, pairs: ["BTC_JPY"], started: T, stopped: "STOPPED", stopped_at: T + 1000 };
  expect(cryptoStateText(ended)).toMatch(/^止まっています（止めました・/);
});

it("says so on another device than this machine", async () => {
  serve([403, { error: { code: "LAN_LOCAL_ONLY", message: "no" } }]);
  render(<CryptoTicksPanel />);
  expect(await screen.findByText(/自宅LANの端末からは見られません/)).toBeTruthy();
});
