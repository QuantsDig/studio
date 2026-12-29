// The crypto screen's words in English (旧番号 1449): the first step by where the providers stand, the note over a chart whose last minute bar is
// old, the list of the latest trades, the trial's panel and the note under the chart. Japanese stays as it was (CryptoView.test.tsx).
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CryptoView, { secondBarsNote } from "./CryptoView";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

beforeEach(() => localStorage.clear());
afterEach(() => { cleanup(); setLang("ja"); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const DAY = 86_400_000, HOUR = 3_600_000, MINUTE = 60_000;
const noJapanese = (text: string) => expect(text).not.toMatch(/[ぁ-んァ-ヶ一-龥]/);

type Setup = { symbolFollow?: unknown; captureRefused?: boolean; followOn?: boolean; capturing?: boolean; ticks?: { first: number; last: number } | null; recent?: (place: string) => unknown };
function serve(now: number, lastBar: number, o: Setup = {}) {
  const asked: string[] = [];
  const ticks = o.ticks === undefined ? { first: now - 2 * HOUR, last: now } : o.ticks;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url); asked.push(u);
    if (u === "/api/crypto/symbols") return json({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: { first: now - 400 * DAY, last: lastBar, minutes: 1000, first_day: now - 400 * DAY, last_day: lastBar }, last: null, previous_close: null, live_to: null, ...(o.symbolFollow !== undefined ? { follow: o.symbolFollow } : {}) }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
    if (u === "/api/crypto/follow") return json({ on: o.followOn ?? false, every: 15, pairs: [], every_choices: [15], pair_choices: ["BTC_JPY"] });
    if (u === "/api/crypto/ticks/capture" && o.captureRefused) return json({ error: { code: "LAN_LOCAL_ONLY", message: "no" } }, 403);
    if (u === "/api/crypto/ticks/capture") return json({ capturing: o.capturing ?? true, pairs: null, started: now - DAY, stopped: null, stopped_at: null, bytes: 1, max_bytes: 10, max_days: 183, max_pairs: 3, pruned: null, since_start: { symbols: {}, unreadable: 0, epochs_changed: 0 } });
    if (u.startsWith("/api/crypto/ticks/held/")) return ticks ? json({ pair: "BTC_JPY", held: { ...ticks, days: 1 }, widths: [1, 5, 15, 30] }) : json({ error: { code: "LAN_LOCAL_ONLY", message: "no" } }, 403);
    if (u.startsWith("/api/crypto/ticks/recent/")) return o.recent ? json(o.recent(u.split("/").slice(5).join("/")))
      : json({ pair: "BTC_JPY", writing: true, trades: [[now - 1000, "BUY", 15_000_000, 0.01]], next: { day: "2026-12-27", at: 10 }, cut: false, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/ticks/bars/")) return json({ pair: "BTC_JPY", frame: "s30", pip_size: 1, t: [now - 30_000, now], bid: [[1, 2], [3, 4], [0, 1], [1, 2]], ask: [[1, 2], [3, 4], [0, 1], [1, 2]], volume: [1, 1], trades: [3, 4], untraded: [false, false], total: 2, truncated: false, from: 0, elapsed_ms: 1 });
    if (u.startsWith("/api/crypto/bars/")) {
      const [from, to] = u.split("/").slice(-2).map(Number);
      const t: number[] = []; for (let x = Math.max(from, lastBar - 120 * MINUTE); x <= Math.min(to, lastBar); x += MINUTE) t.push(x);
      const c = t.map(() => 100);
      return json({ pair: "BTC_JPY", frame: "m1", pip_size: 1, t, bid: [c, c, c, c], ask: [c, c, c, c], minutes: t.map(() => 1), volume: t.map(() => 1), untraded: t.map(() => false), total: t.length, truncated: false, elapsed_ms: 1 });
    }
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
  return asked;
}


it("tells the first step in English by where the providers stand", async () => {
  setLang("en");
  const symbols = { pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 };
  const withProviders = (providers: unknown[]) => vi.stubGlobal("fetch", vi.fn(async (u: RequestInfo | URL) => String(u) === "/api/crypto/symbols" ? json(symbols)
    : String(u) === "/api/providers" ? json({ providers }) : json({ error: { code: "NOT_FOUND", message: "no" } }, 404)));
  withProviders([{ name: "gmo-coin", approval: "PENDING", spec: null }]);
  const first = render(<CryptoView />);
  let empty = await screen.findByText(/First, open gmo-coin/);
  expect(empty).toHaveTextContent("First, open gmo-coin in “Providers” in Data settings, enter the API key and API secret of your GMO Coin account, and approve it (");
  expect(empty).toHaveTextContent("Only people with a GMO Coin account can use it.");
  expect(within(empty).getAllByRole("link").map(a => a.getAttribute("href"))).toEqual(["/setup#setup-providers"]);
  noJapanese(empty.textContent ?? "");
  first.unmount();
  // 旧番号 2171: with no settings at all there is no key to enter, only the approval.
  withProviders([{ name: "gmo-coin", approval: "PENDING", params: [], spec: null }]);
  const free = render(<CryptoView />);
  empty = await screen.findByText(/No key or account is needed/);
  expect(empty).toHaveTextContent("First, open gmo-coin in “Providers” in Data settings and approve it. No key or account is needed");
  expect(within(empty).getAllByRole("link").map(a => a.getAttribute("href"))).toEqual(["/setup#setup-providers"]);
  noJapanese(empty.textContent ?? "");
  free.unmount();
  withProviders([{ name: "gmo-coin", approval: "CHANGED", params: [], spec: null }]);
  const changed = render(<CryptoView />);
  empty = await screen.findByText(/gmo-coin has changed/);
  expect(empty).toHaveTextContent("Read it in “Providers” in Data settings and approve it again. No key or account is needed");
  noJapanese(empty.textContent ?? "");
  changed.unmount();
  const params = [{ name: "api_key", kind: "secret" }, { name: "api_secret", kind: "secret" }];
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params, secrets: { api_key: true, api_secret: true }, missing_params: [],
    connection: { state: "ATTENTION", reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }]);
  const refused = render(<CryptoView />);
  empty = await screen.findByText(/did not accept the API key/);
  expect(empty).toHaveTextContent("Enter the API key and API secret of gmo-coin again in “Providers” in Data settings (");
  noJapanese(empty.textContent ?? "");
  refused.unmount();
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params, secrets: { api_key: true, api_secret: true }, connection: { state: "READY" }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }]);
  render(<CryptoView />);
  empty = await screen.findByText(/Choose symbols in/);
  expect(within(empty).getByRole("link", { name: "“Crypto symbols followed” in Data settings" })).toHaveAttribute("href", "/setup#setup-crypto-follow");
  expect(rawKeysIn(document.body.textContent ?? "")).toEqual([]);
  noJapanese(document.body.textContent ?? "");
});

it("says in English where the minute bars end, what is behind it, and where each is set", async () => {
  setLang("en");
  const now = Date.now(), lastBar = now - 3 * DAY - 5 * MINUTE;
  serve(now, lastBar);
  render(<CryptoView />);
  const behind = await screen.findByText(/The exchange's minute bars end at .*, 3d ago\./);
  const box = behind.closest(".crypto-behind") as HTMLElement;
  await vi.waitFor(() => expect(box).toHaveTextContent("The regular taking in of minute bars is OFF. The recording of the market trade history is running. After that there are only second bars made from the market trade history this machine wrote down"));
  expect(within(box).getByRole("link", { name: "Minute-bar taking-in settings" })).toHaveAttribute("href", "/setup#setup-crypto-follow");
  expect(within(box).getByRole("link", { name: "Market trade history recording settings" })).toHaveAttribute("href", "/setup#setup-crypto-ticks");
  expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Crypto");
  expect(screen.getByRole("group", { name: "Bar length" })).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: /^Auto \(15s\)/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Higher frames" })).toBeInTheDocument();
  expect(await screen.findByText(/^Latest market trades \(1 received by this machine\) · .* Buy 15,000,000/, { selector: "summary" })).toBeInTheDocument();
  const note = await screen.findByText(/The dotted line is the regular maintenance/);
  expect(note).toHaveTextContent("The market trade history this machine wrote down runs from");
  expect(await screen.findByText(/No Strategy can be laid over the chart yet\./)).toHaveTextContent("one that does not write asset in market(fx, frame = …)");
  expect(screen.getByLabelText("Strategy trial")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "new Strategy" })).toHaveAttribute("href", "/strategies/new");
  fireEvent.click(within(box).getByRole("button", { name: "See the end of the minute bars" }));
  expect(screen.getByRole("button", { name: "See the end of the minute bars" })).toHaveAttribute("aria-pressed", "true");
  expect(secondBarsNote()).toMatch(/^These bars are made from the market trades this machine received/);
  expect(rawKeysIn(document.body.textContent ?? "")).toEqual([]);
  noJapanese(document.body.textContent ?? "");
}, 15_000);
