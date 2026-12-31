// The taking-in, live-bar and tick-writing sections of the data setup (旧番号 2305): they read in both languages, and no key shows through.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import FxFollowPanel, { refusedText, syncTicks } from "./FxFollow";
import FxKeepOverview from "./FxKeep";
import FxTicksPanel, { stateText } from "./FxTicks";
import CryptoTicksPanel, { cryptoStateText } from "./CryptoTicks";
import type { CryptoTickCapture, FxFollow, FxTickCapture, HistoryPlan } from "./api";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label]")).map(e => e.getAttribute("aria-label") ?? ""),
  ...Array.from(root.querySelectorAll("option")).map(e => e.textContent ?? "")].join("\n");
const clean = (text: string) => { expect(text).not.toMatch(written); expect(rawKeysIn(text)).toEqual([]); };

const dataset = { market: "FX", id: "fx.m1", symbols: ["USD_JPY", "EUR_JPY"], storable: { value: "CONDITIONAL", conditions: ["For your own use only"] }, relation: "fx_bar_m1", granularity: { MIN1: { from: "2023-10-27T00:00:00Z" } } };
const plan = (over: Partial<HistoryPlan>): HistoryPlan => ({ relation: "fx_bar_m1", from: "2023-10-27T00:00:00Z", to: "2026-12-06T04:00:00Z", calls: 10, seconds: 10, storable: dataset.storable, stored_through: null, terms_confirmed: true, ...over } as HistoryPlan);
const off: FxFollow = { on: false, every: 1, pairs: [], every_choices: [1, 5, 15, 30, 60], pair_choices: ["USD_JPY", "EUR_JPY"] };
const serveFollow = (get: FxFollow, plans: Record<string, HistoryPlan> = {}) => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
  const body = init?.body ? JSON.parse(init.body as string) : undefined;
  if (String(url).endsWith("/follow")) return json(200, get);
  if (!body?.symbol) return json(200, { datasets: [dataset] });
  return json(200, plans[body.symbol as string] ?? plan({}));
}));

it("keeps the Japanese words of the pairs section as they were", async () => {
  serveFollow(off);
  render(<FxFollowPanel />);
  expect(await screen.findByText("まだ選んでいません")).toBeTruthy();
  expect(screen.getByText(/選んだペアは、GMO の公式の1分足を決めた間隔で取り込みます/)).toBeTruthy();
});

it("reads the pairs section in English: the state, the choice, the review with the conditions and the refusals", async () => {
  setLang("en");
  const on: FxFollow = { ...off, on: true, every: 5, pairs: [{ provider: "gmo-fx", pair: "USD_JPY", last: { status: "ok", rows: 60 } }, { provider: "gmo-fx", pair: "EUR_JPY", last: { status: "error", code: "TERMS_CONFIRMATION_REQUIRED" } }] };
  serveFollow(on, { USD_JPY: plan({ stored_through: "2026-12-06T03:59:00Z", calls: 2 }) });
  const { container } = render(<FxFollowPanel />);
  expect(await screen.findByText("2 pairs, every 5 min")).toBeTruthy();
  await screen.findByText(/Last bar/);
  let text = texts(container);
  expect(text).toContain("Currency pairs taken in");
  expect(text).toContain("The selected pairs are taken in from GMO's official 1-minute bars at the interval you set.");
  expect(text).toContain("The storage conditions have not been confirmed yet, so it could not be taken in. Choose the pairs again with “Change” to confirm them.");
  clean(text);
  fireEvent.click(screen.getByRole("button", { name: "Change" }));
  fireEvent.click(screen.getByLabelText("USD/JPY"));
  text = texts(container);
  expect(text).toContain("Pairs (from GMO)");
  expect(text).toContain("Every 15 min");
  clean(text);
  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  expect(screen.getByText(/The official 1-minute bars of EUR\/JPY are taken in from GMO \(gmo-fx\) every 5 min\./)).toBeTruthy();
  clean(texts(container));
});

it("reads the pairs being added: the conditions to tick, and the progress of a fetch", async () => {
  setLang("en");
  serveFollow(off, { USD_JPY: plan({ terms_confirmed: false, calls: 4800 }) });
  const { container } = render(<FxFollowPanel />);
  await screen.findByText("None selected yet");
  fireEvent.click(screen.getByRole("button", { name: "Change" }));
  await screen.findByText(/from the first bar GMO has \(10\/27\/2023\)/);
  fireEvent.click(screen.getByLabelText("USD/JPY"));
  fireEvent.click(screen.getByRole("button", { name: "Review" }));
  await screen.findByRole("group", { name: "Storage conditions" });
  const text = texts(container);
  expect(text).toContain("USD/JPY will be taken in for the first time.");
  expect(text).toContain("I will use it under these conditions");
  expect(text).toContain("The newly selected USD/JPY start being taken in as soon as you press the button");
  expect(screen.getByRole("button", { name: "Confirm the conditions and take in" })).toBeDisabled();
  clean(text);
});

it("reads the crypto symbols' section with its own words", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async () => json(200, { ...off, pair_choices: ["BTC_JPY"], every_choices: [15] })));
  const { container } = render(<FxFollowPanel kind="crypto" />);
  await screen.findByText("None selected yet");
  const text = texts(container);
  expect(text).toContain("Crypto symbols taken in");
  expect(text).toContain("The selected symbols are taken in from GMO Coin's official 1-minute bars");
  clean(text);
});

it("says what the tick writing did, and what a refusal was, in English", async () => {
  setLang("en");
  expect(refusedText({ status: "error", code: "PROVIDER_NOT_APPROVED" })).toBe("gmo-fx has not been approved yet, so it could not be taken in. Approve gmo-fx in Providers.");
  expect(refusedText({ status: "error", code: "SOMETHING_ELSE" })).toBe("The previous round was refused (SOMETHING_ELSE).");
  const capture = { capturing: false, pairs: null, started: null, stopped: null, stopped_at: null, bytes: 0, max_bytes: 1e9, max_days: 183, max_pairs: 3, pruned: null };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => json(200, String(url).includes("/ticks/") ? (init?.method === "PUT" ? { ...capture, capturing: true, pairs: ["USD_JPY"], started: 1 } : capture) : {})));
  const note = await syncTicks(["EUR_JPY"]);
  expect(note).toBe("Started writing down the rates of EUR/JPY too (for the bars of seconds). ");
  clean(note);
});

it("reads the live-bars, lag-measurement and crypto-trades sections in English", async () => {
  setLang("en");
  const keep = render(<FxKeepOverview />);
  expect(texts(keep.container)).toContain("Live bars (provisional bars)");
  expect(texts(keep.container)).toContain("taken in under “Currency pairs taken in” above");
  clean(texts(keep.container));
  keep.unmount();

  const T = Date.UTC(2026, 11, 5, 1);
  const fx: FxTickCapture = { capturing: true, pairs: ["USD_JPY"], started: T, stopped: null, stopped_at: null, bytes: 52_400_000, max_bytes: 10 * 2 ** 30, max_days: 183, max_pairs: 3, pruned: { at: T + 1000, files: 3, bytes: 2_100_000 } } as FxTickCapture;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => json(200, String(url).includes("crypto") ? { ...fx, pairs: ["BTC_JPY"], since_start: { symbols: { BTC_JPY: { trades: 1200, delay_mean_ms: 74, delay_max_ms: 101, last_received: T } }, unreadable: 0, epochs_changed: 0 } } : fx)));
  const ticks = render(<FxTicksPanel />);
  await screen.findByText(/Total of files: 52 MB/);
  let text = texts(ticks.container);
  expect(text).toContain("Lag measurement (writing down ticks, optional, up to 3 pairs)");
  expect(text).toContain("1 pair");
  expect(text).toContain("Deleted old days: 3 files");
  clean(text);
  ticks.unmount();
  const crypto = render(<CryptoTicksPanel />);
  await screen.findByText(/Market trades received since this launch: BTC\/JPY 1,200 trades \(delay avg 74 ms, max 101 ms\)/);
  text = texts(crypto.container);
  expect(text).toContain("Crypto market trade history");
  expect(text).toContain("They are not your own fills.");
  clean(text);

  const ended = { ...fx, capturing: false, stopped: "WRITE_FAILED", stopped_at: T + 1000 } as FxTickCapture;
  expect(stateText(ended)).toContain("Stopped because it could not write to the file");
  clean(stateText(ended));
  clean(stateText({ ...ended, started: null } as FxTickCapture));
  clean(cryptoStateText({ ...ended, pairs: ["BTC_JPY"] } as unknown as CryptoTickCapture));
});
