import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import CryptoView, { READ_AGAIN_MS, closedWindows, cryptoStart, secondBarsNote } from "./CryptoView";
import { resetScreenBridge, runScreenAction } from "./screenBridge";
import { jstText } from "./fxViewLogic";

beforeEach(() => localStorage.clear());
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const T = Date.UTC(2026, 11, 12, 0, 0);
let recentAnswer: ((place: string) => unknown) | undefined;
/** `GET /api/crypto/follow` while a test sets it; otherwise 404 (a Service that does not take symbols in). */
let followAnswer: unknown;
afterEach(() => { recentAnswer = undefined; followAnswer = undefined; });
function serve(symbols: unknown, ticks?: unknown) {
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const u = String(url);
    asked.push(u);
    if (u === "/api/crypto/symbols") return json(symbols);
    if (u === "/api/crypto/follow" && followAnswer) return json(followAnswer);
    if (u.startsWith("/api/crypto/ticks/held/")) return ticks ? json(ticks)
      : json({ error: { code: "LAN_LOCAL_ONLY", message: "自宅LANの端末からはできません" } }, 403);
    if (u.startsWith("/api/crypto/ticks/recent/")) return recentAnswer ? json(recentAnswer(u.split("/").slice(5).join("/")))
      : json({ error: { code: "LAN_LOCAL_ONLY", message: "自宅LANの端末からはできません" } }, 403);
    if (u.startsWith("/api/crypto/ticks/bars/")) {
      const t = [T - 30_000, T];
      const c = [[100, 101], [103, 104], [99, 100], [101, 102]];
      return json({ pair: "BTC_JPY", frame: "s30", pip_size: 1, t, bid: c, ask: c, volume: [0.1, 0.2], trades: [3, 4], untraded: [false, false], total: 2, truncated: false, from: T - 3_600_000, elapsed_ms: 1 });
    }
    if (u.startsWith("/api/crypto/shapes/")) return json({ kind: "fx_shapes", at: "2026-12-12T09:00+09:00", points: [], candidates: [], branches: [],
      wide: { k: 3, segments: [{ from: "2026-12-12T08:00+09:00", to: "2026-12-12T09:00+09:00", open: true, run: "up", start_price: 100, end_price: 104, bars: 3, points: 2, net_pips: 4, path_pips: 6, net_over_path: 0.67, band_pips: 5 }] },
      prices: "約定の値で見ています（BID・ASK の幅の仮定を入れていません）" });
    if (u.startsWith("/api/crypto/bars/")) {
      const t = [T - 120_000, T - 60_000, T];
      const c = [[100, 101, 102], [103, 104, 105], [99, 100, 101], [101, 102, 104]];
      return json({ pair: "BTC_JPY", frame: "m1", pip_size: 1, t, bid: c, ask: c, minutes: [1, 1, 1], volume: [1.5, 0.2, 3], untraded: [false, false, false], total: 3, truncated: false, elapsed_ms: 1 });
    }
    return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
  }));
  return asked;
}

it("says no crypto bars are held yet, and that this screen has no order button", async () => {
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  // /api/providers answers 404 here (unread): both steps, without a provider's name.
  const empty = await screen.findByText(/で承認し（/);
  expect(empty).toHaveTextContent("暗号資産の足はまだ取り込まれていません。");
  expect(within(empty).getByRole("link", { name: "データ設定の「プロバイダー」" })).toHaveAttribute("href", "/setup#setup-providers");
  expect(screen.getByText(/注文のボタンはありません/)).toBeInTheDocument();
});

/** 2026-12-22, a first taking in on a handed-out build: it goes from GMOコイン's first bar, oldest first, so the last bar is years back for a while. */
it("says a followed symbol is still catching up, with its last bar, and where its progress is", async () => {
  const old = Date.UTC(2021, 5, 1, 0, 0);
  const held = { first: Date.UTC(2021, 3, 15), last: old, minutes: 69_000, first_day: Date.UTC(2021, 3, 15), last_day: old };
  followAnswer = { on: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: { status: "OK", going: true } }, { provider: "gmo-coin", pair: "ETH_JPY", last: null }], every_choices: [15], pair_choices: ["BTC_JPY", "ETH_JPY", "XRP_JPY"] };
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }, { pair: "ETH_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  const note = await screen.findByText(/取り込みの途中です/);
  expect(note).toHaveTextContent("BTC/JPY は取り込みの途中です（取り込み済みの最後の足 2021-06-01 09:00）。ETH/JPY は取り込みの途中です（まだ足はありません）。GMOコインにある最初の足から古い順に取り込むので");
  expect(within(note).getByRole("link")).toHaveAttribute("href", "/setup#setup-crypto-follow");
});

it("says nothing of the taking in when the followed symbols are up to date", async () => {
  const held = { first: T - 86_400_000, last: Date.now() - 60_000, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  followAnswer = { on: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: { status: "OK", going: false } }], every_choices: [15], pair_choices: ["BTC_JPY"] };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
  await vi.waitFor(() => expect(asked).toContain("/api/crypto/follow"));
  expect(screen.queryByText(/取り込みの途中です/)).toBeNull();
});

it("lists the symbols held, opens the first, and reads its bars from the crypto API (not the currency one)", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [
    { pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null },
    { pair: "ETH_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null },
  ], max_bars: 20000, closed_windows: [{ first: T - 3_600_000, every_ms: 604_800_000, length_ms: 600_000, expected: true }], elapsed_ms: 1 });
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "BTC/JPY" })).toHaveAttribute("aria-pressed", "true");
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/"))).toBe(true), { timeout: 2000 });
  expect(asked.some(u => u.startsWith("/api/fx/"))).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "ETH/JPY" }));
  expect(await screen.findByRole("heading", { name: "ETH/JPY" })).toBeInTheDocument();
  expect(localStorage.getItem("qrp.crypto-view.symbol")).toBe("ETH_JPY");
  // No trades written down here (another device is refused): no bars of seconds offered.
  expect(screen.queryByRole("button", { name: /^1秒足/ })).toBeNull();
  expect(screen.queryByText(secondBarsNote())).toBeNull();
});

it("goes to bars of seconds over the trades written down, reads them from the ticks API and says they are not the venue's", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 },
    { pair: "BTC_JPY", held: { first: T - 4 * 3_600_000, last: T + 20_500, days: 1 }, widths: [1, 5, 15, 30] });
  render(<CryptoView />);
  expect(await screen.findByRole("button", { name: /^1秒足/ })).toBeInTheDocument();
  // The first span (3 hours) lies inside the trades written down, but 自動 goes to seconds only zoomed in under an hour.
  expect(screen.getByRole("button", { name: /自動（1分）/ })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /^30秒足/ }));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/30/"))).toBe(true), { timeout: 2000 });
  expect(await screen.findByText(secondBarsNote())).toBeInTheDocument();
  expect(screen.getByText(/この機械が記録した市場の取引履歴は/)).toBeInTheDocument();
  // A minute frame picked by hand reads the minute bars, and the note goes.
  fireEvent.click(screen.getByRole("button", { name: "1分" }));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/m1/"))).toBe(true), { timeout: 2000 });
  await vi.waitFor(() => expect(screen.queryByText(secondBarsNote())).toBeNull(), { timeout: 2000 });
});

it("moves a span before the trades written down to the newest of them when a second frame is picked", async () => {
  // The minute bars end hours before the trades being written down (they are taken in once a day).
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 },
    { pair: "BTC_JPY", held: { first: T + 4 * 3_600_000, last: T + 5 * 3_600_000, days: 1 }, widths: [1, 5, 15, 30] });
  render(<CryptoView />);
  const five = await screen.findByRole("button", { name: /^5秒足/ });
  expect(screen.getAllByRole("button", { name: /秒足（受け取った市場の取引から作る）/ }).map(b => b.getAttribute("aria-label"))).toEqual(
    ["1秒足（受け取った市場の取引から作る）", "5秒足（受け取った市場の取引から作る）", "15秒足（受け取った市場の取引から作る）", "30秒足（受け取った市場の取引から作る）"]);
  fireEvent.click(five);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/5/"))).toBe(true), { timeout: 2000 });
  const u = asked.find(x => x.startsWith("/api/crypto/ticks/bars/BTC_JPY/5/"))!;
  const [from, to] = u.split("/").slice(-2).map(Number);
  expect(from).toBeGreaterThanOrEqual(T + 4 * 3_600_000);
  expect(to).toBeGreaterThan(T + 5 * 3_600_000 - 600_000);
});

/** The user 2026-12-16: with bars of seconds the trades written down are looked at every 2 s, and the bars after the last one read are read as they grow. */
it("follows the trades being written down every 2 s while bars of seconds are shown", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const ticks = { pair: "BTC_JPY", held: { first: T - 3_600_000, last: T, days: 1 }, widths: [1, 5, 15, 30] };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 }, ticks);
  render(<CryptoView />);
  fireEvent.click(await screen.findByRole("button", { name: /^5秒足/ }));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/5/"))).toBe(true), { timeout: 2000 });
  const looked = asked.filter(u => u.startsWith("/api/crypto/ticks/held/")).length;
  // Trades written down past the minute bars: the next look moves the end, and only the bars after the newest read are asked for.
  ticks.held.last = T + 120_000;
  await vi.waitFor(() => expect(asked.filter(u => u.startsWith("/api/crypto/ticks/held/")).length).toBeGreaterThan(looked), { timeout: 3000 });
  await vi.waitFor(() => {
    const last = asked.filter(u => u.startsWith("/api/crypto/ticks/bars/BTC_JPY/5/")).at(-1)!;
    const [from, to] = last.split("/").slice(-2).map(Number);
    expect(from).toBeGreaterThanOrEqual(T - 30_000);
    expect(to).toBeGreaterThanOrEqual(T + 121_000);
  }, { timeout: 2000 });
}, 10_000);

/** The user 2026-12-16: the trades being written down, read every second, listed newest first. */
it("lists the latest trades written down, reading on from where the read before ended", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const ticks = { pair: "BTC_JPY", held: { first: T - 3_600_000, last: T, days: 1 }, widths: [1, 5, 15, 30] };
  const places: string[] = [];
  recentAnswer = place => {
    places.push(place);
    // The second read is from where the first ended; a trade of the same millisecond as one read before comes too.
    const trades = place === "BTC_JPY" ? [[T + 1_000, "BUY", 15_000_000, 0.01], [T + 2_000, "SELL", 14_999_000, 0.02]] : places.length === 2 ? [[T + 2_000, "BUY", 15_001_000, 0.5]] : [];
    return { pair: "BTC_JPY", writing: true, trades, next: { day: "2026-12-12", at: 100 * places.length }, cut: false, elapsed_ms: 1 };
  };
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 }, ticks);
  render(<CryptoView />);
  const tape = await screen.findByText(/市場の最新の取引/, { selector: "summary" });
  await vi.waitFor(() => expect(tape).toHaveTextContent("3 件"), { timeout: 3000 });
  const rows = tape.closest("details")!.querySelectorAll("tbody tr");
  expect([...rows].map(r => r.textContent)).toEqual([
    expect.stringMatching(/買い15,001,0000\.5$/), expect.stringMatching(/売り14,999,0000\.02$/), expect.stringMatching(/買い15,000,0000\.01$/),
  ]);
  expect(places.slice(0, 2)).toEqual(["BTC_JPY", "BTC_JPY/2026-12-12/100"]);
}, 10_000);

it("shows no trades where they are not written down or cannot be read here", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const ticks = { pair: "BTC_JPY", held: { first: T - 3_600_000, last: T, days: 1 }, widths: [1, 5, 15, 30] };
  recentAnswer = () => ({ pair: "BTC_JPY", writing: false, trades: [], next: null, cut: false, elapsed_ms: 1 });
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 }, ticks);
  render(<CryptoView />);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/ticks/recent/"))).toBe(true));
  await new Promise(r => setTimeout(r, 1_500));
  // Read once: not written down, so it is looked at again only slowly (every 10 s), not every second.
  expect(asked.filter(u => u.startsWith("/api/crypto/ticks/recent/"))).toHaveLength(1);
  expect(screen.queryByText(/市場の最新の取引/)).toBeNull();
}, 10_000);

/** The user 2026-12-16: the lines over the bars, as on the currency chart, remembered apart from its own. */
it("draws the lines picked under 重ねる線 and remembers them apart from the currency chart's", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  const fold = await screen.findByText("重ねる線", { selector: "summary" });
  fireEvent.click(fold);
  fold.closest("details")!.open = true;
  fireEvent(fold.closest("details")!, new Event("toggle"));
  const first = await screen.findAllByRole("checkbox");
  fireEvent.click(first[0]);
  const kept = JSON.parse(localStorage.getItem("qrp.crypto-view.overlay")!);
  expect(Object.values(kept).some(x => (x as { on: boolean }).on)).toBe(true);
  expect(localStorage.getItem("qrp.fx-view.overlay")).toBeNull();
  expect(screen.getByText(/出来高を使う線（VWAP・OBV など）は、まだありません。/)).toBeInTheDocument();
});

it("lays the weekly closed window out over the span held", () => {
  const week = 604_800_000, first = Date.UTC(2026, 11, 12, 0, 0), length = 7_800_000;
  const w = [{ first, every_ms: week, length_ms: length, expected: true }];
  expect(closedWindows(w, first - 2 * week - 1, first + week + 1)).toEqual(
    [-2, -1, 0, 1].map(k => ({ from: first + k * week, to: first + k * week + length })));
  // A window that began before the span and is still shut at its start is kept.
  expect(closedWindows(w, first + 60_000, first + 120_000)).toEqual([{ from: first, to: first + length }]);
  expect(closedWindows([{ ...w[0], every_ms: 0 }], first, first + week)).toEqual([]);
});

it("shows the longer frames of the symbol above its chart (上位足, as the currency chart's), read from the crypto API, and turns them off", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  localStorage.setItem("qrp.crypto-view.upper", "on");
  render(<CryptoView />);
  fireEvent.click(await screen.findByRole("button", { name: "1分" }));
  const upper = await screen.findByLabelText("上位足");
  expect([...upper.querySelectorAll("section")].map(s => s.getAttribute("aria-label"))).toEqual(["BTC/JPY の日足", "BTC/JPY の4時間", "BTC/JPY の1時間", "BTC/JPY の15分"]);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/d1/"))).toBe(true), { timeout: 2000 });
  expect(asked.some(u => u.startsWith("/api/fx/"))).toBe(false);
  // A click on one shows that frame large.
  fireEvent.click(within(upper).getByRole("button", { name: "1時間" }));
  expect(screen.getByRole("group", { name: "足の長さ" }).querySelector("[aria-pressed=true]")?.textContent).toBe("1時間");
  fireEvent.click(screen.getByRole("button", { name: "上位足" }));
  expect(screen.queryByLabelText("上位足")).toBeNull();
  expect(localStorage.getItem("qrp.crypto-view.upper")).toBe("off");
});

it("lays a Strategy of no pair over the chart, tried on the symbol with the spread and carry typed (no defaults), its totals in yen; nothing saved", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const symbols = { pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 };
  const strategies = { strategies: [
    { strategy_id: "s52", versions: [{ strategy_id: "s52", version: 2, name: "形の売買", description: "", saved_at: "t", market: "fx", fx: { asset: null, frame: "h1" }, script: "market(fx, frame = h1)" }] },
    { strategy_id: "s50", versions: [{ strategy_id: "s50", version: 1, name: "ドル円だけ", description: "", saved_at: "t", market: "fx", fx: { asset: "gmo.fx.usdjpy.m1", frame: "m15" }, script: "" }] },
  ] };
  const queries: Record<string, unknown>[] = [];
  const posts: string[] = [];
  const base = serve(symbols);
  const inner = (globalThis.fetch as unknown as (u: RequestInfo | URL, i?: RequestInit) => Promise<Response>);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (init?.method && init.method !== "GET") posts.push(`${init.method} ${u}`);
    if (u === "/api/strategies") return json(strategies);
    if (u === "/api/qql/run") {
      queries.push(JSON.parse(String(init!.body)).query);
      return json({ run_id: "r1", query_id: "q1", query: {}, run_page: "", code: "OK", elapsed_ms: 1, result_digest: "",
        columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "return", "pips"],
        rows: [["2026-12-11T22:00:00Z", "long", 100, "2026-12-11T23:00:00Z", 103, "exit", 0.03, 3]], total_rows: 1, truncated: false,
        summary: { all: { trades: 1, win_rate: 1, sum_pips: 3, mean_pips: 3 } } });
    }
    return inner(url, init);
  }));
  render(<CryptoView />);
  const select = await screen.findByRole("combobox", { name: "チャートに重ねる Strategy" });
  // Only the Strategy that decides no pair is offered.
  await vi.waitFor(() => expect([...select.querySelectorAll("option")].map(o => o.textContent)).toEqual(["なし", "形の売買（1時間）"]));
  fireEvent.change(select, { target: { value: "s52" } });
  expect(await screen.findByText(/スプレッドと持ち越しの費用を入れてください/)).toBeInTheDocument();
  expect(queries).toEqual([]);
  fireEvent.change(screen.getByLabelText("スプレッド（bps、仮定）"), { target: { value: "10" } });
  fireEvent.change(screen.getByLabelText("持ち越しの費用（bps/日、仮定）"), { target: { value: "4" } });
  await vi.waitFor(() => expect(queries.length).toBe(1), { timeout: 2000 });
  expect(queries[0]).toMatchObject({ kind: "fx_trial", strategy: { id: "s52", version: 2 }, asset: "gmo.crypto.btcjpy.m1", spread_bps: 10, carry_bps_per_day: 4, slippage_bps: 0 });
  expect(await screen.findByLabelText("試算の合計")).toHaveTextContent("直近1年: 1回・勝率 100.0%・合計 +3 円（1単位あたり）");
  // Only the trial is asked: no Strategy saved, no binding made.
  expect(posts).toEqual(["POST /api/qql/run"]);
  expect(base.some(u => u.startsWith("/api/fx/"))).toBe(false);
  expect(JSON.parse(localStorage.getItem("qrp.crypto-view.trial.BTC_JPY")!)).toEqual({ id: "s52", spread: "10", carry: "4" });
});

it("lays the other symbols small under the large one (並べる), on its frame and span, from the crypto API; pressing one makes it large", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const lastOf = { BTC_JPY: 15_000_000, ETH_JPY: 520_000, XRP_JPY: 330 } as Record<string, number>;
  const asked = serve({ pairs: ["BTC_JPY", "ETH_JPY", "XRP_JPY"].map(pair => ({ pair, pip_size: 1, held, last: { t: T, bid: lastOf[pair], ask: lastOf[pair] }, previous_close: null, live_to: null })),
    max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
  const small = await screen.findByLabelText("ほかの銘柄");
  expect([...small.querySelectorAll("section")].map(s => s.getAttribute("aria-label"))).toEqual(["ETH/JPY の小さいチャート", "XRP/JPY の小さいチャート"]);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/XRP_JPY/"))).toBe(true), { timeout: 2000 });
  expect(asked.some(u => u.startsWith("/api/fx/"))).toBe(false);
  expect(localStorage.getItem("qrp.crypto-view.layout")).toBe("grid");
  // Each card's number is its symbol's last minute (the list's), not the close of the bars in view.
  expect(within(small).getByRole("button", { name: /ETH\/JPY/ }).textContent).toContain("520,000");
  fireEvent.click(within(small).getByRole("button", { name: /ETH\/JPY/ }));
  expect(await screen.findByRole("heading", { name: "ETH/JPY" })).toBeInTheDocument();
  expect([...screen.getByLabelText("ほかの銘柄").querySelectorAll("section")].map(s => s.getAttribute("aria-label"))).toEqual(["BTC/JPY の小さいチャート", "XRP/JPY の小さいチャート"]);
  fireEvent.click(screen.getByRole("button", { name: "1枚" }));
  expect(screen.queryByLabelText("ほかの銘柄")).toBeNull();
});

it("reads 形の候補 of the symbol from the crypto API on its trade prices (no spread sent), the widths in yen, kept apart from the currency chart's", async () => {
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  const fold = (await screen.findByText("形の候補")).closest("details")!;
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/"))).toBe(true), { timeout: 2000 });
  expect(asked.some(u => u.startsWith("/api/crypto/shapes/"))).toBe(false);
  fold.open = true; fireEvent(fold, new Event("toggle"));
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/shapes/BTC_JPY/"))).toBe(true), { timeout: 2000 });
  const path = asked.find(u => u.startsWith("/api/crypto/shapes/"))!;
  expect(path).toMatch(/[?&]k=\d+/);
  expect(path).not.toMatch(/spread/);
  expect(asked.some(u => u.startsWith("/api/fx/") || u.startsWith("/api/qql/"))).toBe(false);
  expect(await screen.findByText("+4 円")).toBeInTheDocument();
  expect(localStorage.getItem("qrp.crypto-view.shapes")).toBe("on");
  expect(localStorage.getItem("qrp.fx-view.shapes")).toBeNull();
});

it("lets the AI change the frame and lay a Strategy over with both costs (as on the currency chart), answering once the trial is back", async () => {
  resetScreenBridge();
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  const strategies = { strategies: [{ strategy_id: "s52", versions: [{ strategy_id: "s52", version: 2, name: "形の売買", description: "", saved_at: "t", market: "fx", fx: { asset: null, frame: "h1" }, script: "market(fx, frame = h1)" }] }] };
  const queries: Record<string, unknown>[] = [];
  const inner = (globalThis.fetch as unknown as (u: RequestInfo | URL, i?: RequestInit) => Promise<Response>);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const u = String(url);
    if (u === "/api/strategies") return json(strategies);
    if (u === "/api/qql/run") {
      queries.push(JSON.parse(String(init!.body)).query);
      return json({ run_id: "r1", query_id: "q1", query: {}, run_page: "", code: "OK", elapsed_ms: 1, result_digest: "",
        columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "return", "pips"],
        rows: [["2026-12-11T22:00:00Z", "long", 100, "2026-12-11T23:00:00Z", 103, "exit", 0.03, 3]], total_rows: 1, truncated: false,
        summary: { all: { trades: 1, win_rate: 1, sum_pips: 3, mean_pips: 3 } } });
    }
    asked.push(u);
    return inner(url, init);
  }));
  render(<CryptoView />);
  await screen.findByRole("heading", { name: "BTC/JPY" });
  const framed = await runScreenAction({ ticket: "t", action: "set_frame", args: { frame: "h1" } }, () => "/crypto") as { screen: { view: Record<string, unknown> } };
  expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/h1/"))).toBe(true);
  expect(framed.screen.view).toMatchObject({ symbol: "BTC_JPY", frame: "h1", bars_frame: "h1" });
  await vi.waitFor(() => expect(screen.getByRole("combobox", { name: "チャートに重ねる Strategy" }).querySelectorAll("option").length).toBe(2));
  // Without the costs the Strategy is not laid over (no defaults).
  expect(await runScreenAction({ ticket: "t", action: "overlay_trial", args: { strategy: "s52" } }, () => "/crypto")).toMatchObject({ error: expect.stringMatching(/spread_bps/) });
  expect(queries).toEqual([]);
  const laid = await runScreenAction({ ticket: "t", action: "overlay_trial", args: { strategy: "s52", spread_bps: 10, carry_bps_per_day: 4 } }, () => "/crypto") as { screen: { view: Record<string, unknown> } };
  expect(queries[0]).toMatchObject({ kind: "fx_trial", asset: "gmo.crypto.btcjpy.m1", spread_bps: 10, carry_bps_per_day: 4 });
  expect(laid.screen.view).toMatchObject({ strategy: { id: "s52", spread_bps: 10, carry_bps_per_day: 4 }, trial: { label: "直近1年", unit: "円(1単位あたり)" } });
});

/**
 * 2026-12-22 本番 /crypto: opened with 形の候補 left on, the 1分 shapes were read twice at once (about 1 s and 160 MB
 * each): once on the minute bars' end, and again when the trades written down (hours later) moved the end. Read once, after them.
 */
it("reads the shapes once on opening with 形の候補 left on, after the trades written down have moved the end", async () => {
  localStorage.setItem("qrp.crypto-view.shapes", "on");
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 },
    { pair: "BTC_JPY", held: { first: T - 4 * 3_600_000, last: T + 3 * 3_600_000, days: 1 }, widths: [1, 5, 15, 30] });
  render(<CryptoView />);
  expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/shapes/"))).toBe(true), { timeout: 2000 });
  await new Promise(r => setTimeout(r, 1000));
  const shapes = asked.filter(u => u.startsWith("/api/crypto/shapes/"));
  expect(shapes).toHaveLength(1);
  // The span the trades moved to: its right end at the last trade (09:01 + 3 h), not the minute bars' end.
  expect(decodeURIComponent(shapes[0])).toContain("to=2026-12-12T12:01+09:00");
});

it("reads the shapes on opening when no trades are written down (another device is refused), once", async () => {
  localStorage.setItem("qrp.crypto-view.shapes", "on");
  const held = { first: T - 86_400_000, last: T, minutes: 1440, first_day: T - 86_400_000, last_day: T };
  const asked = serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held, last: null, previous_close: null, live_to: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  await vi.waitFor(() => expect(asked.some(u => u.startsWith("/api/crypto/shapes/"))).toBe(true), { timeout: 2000 });
  await new Promise(r => setTimeout(r, 1000));
  expect(asked.filter(u => u.startsWith("/api/crypto/shapes/"))).toHaveLength(1);
});

/**
 * dot 2026-12-22: the symbols were read once on opening, so a screen left open through a first taking in stayed empty, or its
 * last bar stayed old. Read again with the taking in while waiting: no symbol with bars, then bars, then caught up, without a reload.
 */
it("shows the bars that come in while the screen is open, their last bar and the progress, without a reload", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    const now = Date.now();
    const symbols = (last: number | null) => ({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: last === null ? null : { first: Date.UTC(2021, 3, 15), last, minutes: 1000, first_day: Date.UTC(2021, 3, 15), last_day: last }, last: null, previous_close: null, live_to: null }],
      max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
    const follow = (going: boolean) => ({ on: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: { status: "OK", going } }], every_choices: [15], pair_choices: ["BTC_JPY"] });
    // The Service as the taking in goes on: none yet, then up to 2021-06-01, then up to the minute before now.
    let stage = 0;
    const answers = [[symbols(null), follow(true)], [symbols(Date.UTC(2021, 5, 1)), follow(true)], [symbols(now - 60_000), follow(false)]];
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
      const u = String(url);
      asked.push(u);
      if (u === "/api/crypto/symbols") return json(answers[stage][0]);
      if (u === "/api/crypto/follow") return json(answers[stage][1]);
      if (u.startsWith("/api/crypto/bars/")) {
        const t = [now - 120_000, now - 60_000];
        const c = [[100, 101], [103, 104], [99, 100], [101, 102]];
        return json({ pair: "BTC_JPY", frame: "m1", pip_size: 1, t, bid: c, ask: c, minutes: [1, 1], volume: [1, 1], untraded: [false, false], total: 2, truncated: false, elapsed_ms: 1 });
      }
      return json({ error: { code: "NOT_FOUND", message: "no such API" } }, 404);
    }));
    render(<CryptoView />);
    expect(await screen.findByText(/暗号資産の足はまだ取り込まれていません/)).toBeInTheDocument();
    expect(await screen.findByText(/BTC\/JPY は取り込みの途中です（まだ足はありません）/)).toBeInTheDocument();
    // Bars up to 2021-06-01 come in: the chart is there, and the note says the last bar.
    stage = 1;
    await vi.advanceTimersByTimeAsync(READ_AGAIN_MS);
    expect(await screen.findByRole("heading", { name: "BTC/JPY" })).toBeInTheDocument();
    expect(await screen.findByText(/BTC\/JPY は取り込みの途中です（取り込み済みの最後の足 2021-06-01 09:00）/)).toBeInTheDocument();
    expect(screen.queryByText(/暗号資産の足はまだ取り込まれていません/)).toBeNull();
    // Caught up: the note goes, and the reading again stops.
    stage = 2;
    await vi.advanceTimersByTimeAsync(READ_AGAIN_MS);
    await vi.waitFor(() => expect(screen.queryByText(/取り込みの途中です/)).toBeNull());
    expect(screen.getByText(/取り込み済みの1分足は/)).toHaveTextContent(`取り込み済みの1分足は ${jstText(now - 60_000)} まで`);
    const reads = asked.filter(u => u === "/api/crypto/symbols").length;
    await vi.advanceTimersByTimeAsync(3 * READ_AGAIN_MS);
    expect(asked.filter(u => u === "/api/crypto/symbols").length).toBe(reads);
    expect(asked.some(u => u.startsWith("/api/crypto/bars/BTC_JPY/"))).toBe(true);
  } finally { vi.useRealTimers(); }
});

/** 配る版のペルソナ 2026-12-22: the first step follows where the providers stand. */
/**: gmo-coin with no settings at all (the public market data) has no key to enter: only its approval is waited for, and no word of a key or an account. */
it("tells only the approval, with no key and no account, for a gmo-coin that has no settings", async () => {
  const symbols = { pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 };
  const withProviders = (providers: unknown[]) => {
    serve(symbols);
    const inner = globalThis.fetch as unknown as (u: RequestInfo | URL) => Promise<Response>;
    vi.stubGlobal("fetch", vi.fn(async (u: RequestInfo | URL) => String(u) === "/api/providers" ? json({ providers }) : inner(u)));
  };
  expect(cryptoStart([{ name: "gmo-coin", approval: "PENDING", params: [] }])).toBe("waitingFree");
  expect(cryptoStart([{ name: "gmo-coin", approval: "APPROVED", params: [], connection: { reason: { code: "AUTH_REQUIRED" } } }])).toBe("approved");
  withProviders([{ name: "gmo-coin", approval: "PENDING", params: [], spec: null }]);
  const first = render(<CryptoView />);
  const empty = await screen.findByText(/先に、/);
  expect(empty).toHaveTextContent("先に、データ設定の「プロバイダー」で gmo-coin を開いて承認します。キーも口座も要りません");
  expect(empty).not.toHaveTextContent("API キーと API シークレットを入れて");
  expect(empty).not.toHaveTextContent("口座を持つ人だけ");
  expect(within(empty).getByRole("link")).toHaveAttribute("href", "/setup#setup-providers");
  first.unmount();
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params: [], connection: { state: "READY" }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }]);
  const approved = render(<CryptoView />);
  expect(await screen.findByText(/で銘柄を選ぶと/)).not.toHaveTextContent("キー");
  approved.unmount();
  // Updated from a version that took a key: the declaration changed (CHANGED), so it is approved again; no key is asked for.
  expect(cryptoStart([{ name: "gmo-coin", approval: "CHANGED", params: [] }])).toBe("changedFree");
  withProviders([{ name: "gmo-coin", approval: "CHANGED", params: [], spec: null }]);
  render(<CryptoView />);
  const changed = await screen.findByText(/内容が変わりました/);
  expect(changed).toHaveTextContent("もう一度承認します。キーも口座も要りません（前に入れたキーは使いません）");
  expect(changed).not.toHaveTextContent("API キーと API シークレットを入れて");
});

it("tells the key and the approval first while gmo-coin is not approved, the key again while it is not taken, the symbols once it is, and no approval where no provider of crypto is installed", async () => {
  const symbols = { pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 };
  const withProviders = (providers: unknown[]) => {
    serve(symbols);
    const inner = globalThis.fetch as unknown as (u: RequestInfo | URL) => Promise<Response>;
    vi.stubGlobal("fetch", vi.fn(async (u: RequestInfo | URL) => String(u) === "/api/providers" ? json({ providers }) : inner(u)));
  };
  withProviders([{ name: "gmo-coin", approval: "PENDING", spec: null }]);
  const { unmount } = render(<CryptoView />);
  let empty = await screen.findByText(/先に、/);
  // (the user 2026-12-22): gmo-coin is for a person with a GMOコイン account, its key entered first.
  expect(empty).toHaveTextContent("先に、データ設定の「プロバイダー」で gmo-coin を開き、GMOコインの口座の API キーと API シークレットを入れて、承認します（GMOコインの口座を持つ人だけが使えます。入れるのは「暗号資産 API」で発行したキーです（外国為替FX の API キーとは別に発行します。為替の gmo-fx に入れたキーでは使えません）。");
  expect(empty).toHaveTextContent("キーの権限は資産残高の照会だけで足り、注文や送付の権限は要りません");
  expect(empty).not.toHaveTextContent("口座・APIキーは要りません");
  expect(within(empty).getByRole("link")).toHaveAttribute("href", "/setup#setup-providers");
  unmount();
  const params = [{ name: "api_key", kind: "secret" }, { name: "api_secret", kind: "secret" }];
  // Approved without the key: it does not connect (missing_params), so the symbols are not there yet (2026-12-22).
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params, secrets: { api_key: false, api_secret: false }, missing_params: ["api_key", "api_secret"],
    connection: { state: "DISABLED", reason: { code: "PARAM_REQUIRED", message: "" } }, spec: null }]);
  const keyless = render(<CryptoView />);
  empty = await screen.findByText(/まだ入っていないので、つないでいません/);
  expect(empty).toHaveTextContent("gmo-coin は承認してありますが、API キーと API シークレットがまだ入っていないので、つないでいません。データ設定の「プロバイダー」で gmo-coin にキーを入れます");
  expect(within(empty).getByRole("link")).toHaveAttribute("href", "/setup#setup-providers");
  keyless.unmount();
  // The key entered and refused by GMOコイン (AUTH_REQUIRED, needs_human).
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params, secrets: { api_key: true, api_secret: true }, missing_params: [],
    connection: { state: "ATTENTION", reason: { code: "AUTH_REQUIRED", message: "" }, needs_human: true }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }]);
  const refused = render(<CryptoView />);
  empty = await screen.findByText(/受け付けませんでした/);
  expect(empty).toHaveTextContent("GMOコインが、入れた API キーを受け付けませんでした");
  expect(empty).toHaveTextContent("API キーと API シークレットを入れ直します");
  refused.unmount();
  withProviders([{ name: "gmo-coin", approval: "APPROVED", params, secrets: { api_key: true, api_secret: true }, connection: { state: "READY" }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }]);
  const second = render(<CryptoView />);
  empty = await screen.findByText(/で銘柄を選ぶと/);
  expect(empty).not.toHaveTextContent("承認");
  expect(empty).not.toHaveTextContent("要りません");
  expect(within(empty).getByRole("link")).toHaveAttribute("href", "/setup#setup-crypto-follow");
  second.unmount();
  withProviders([{ name: "gmo-fx", approval: "APPROVED", spec: { capabilities: [], markets: ["FX"] } }]);
  render(<CryptoView />);
  empty = await screen.findByText(/プロバイダーが入っていません/);
  expect(empty).not.toHaveTextContent("gmo-coin");
  expect(within(empty).queryByRole("link")).toBeNull();
});

/**: a record of the version that took a key may still hold AUTH_REQUIRED; for a provider with no key to enter it is not told as a key refused. */
it("does not tell to enter the key again for a taking in whose provider has no key to enter", async () => {
  followAnswer = { on: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: { status: "FAILED", code: "AUTH_REQUIRED" } }], every_choices: [15], pair_choices: ["BTC_JPY"] };
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  const inner = globalThis.fetch as unknown as (u: RequestInfo | URL) => Promise<Response>;
  vi.stubGlobal("fetch", vi.fn(async (u: RequestInfo | URL) => String(u) === "/api/providers"
    ? json({ providers: [{ name: "gmo-coin", approval: "APPROVED", params: [], connection: { state: "READY" }, spec: { capabilities: ["events"], markets: ["CRYPTO"] } }] })
    : inner(u)));
  render(<CryptoView />);
  expect(await screen.findByText(/取り込みの途中です/)).toBeInTheDocument();
  expect(screen.queryByText(/の取り込みが止まっています/)).toBeNull();
  expect(screen.queryByText(/API キー/)).toBeNull();
});

/** 2026-12-22: GMOコイン refused the key in the taking in (AUTH_REQUIRED): not 「取り込みの途中」, the key again. */
it("tells a taking in refused for the key apart from one on its way", async () => {
  followAnswer = { on: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: { status: "FAILED", code: "AUTH_REQUIRED" } }], every_choices: [15], pair_choices: ["BTC_JPY"] };
  serve({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: null }], max_bars: 20000, closed_windows: [], elapsed_ms: 1 });
  render(<CryptoView />);
  const note = await screen.findByText(/の取り込みが止まっています/);
  expect(note).toHaveTextContent("BTC/JPY の取り込みが止まっています。GMOコインが、入れた API キーを受け付けませんでした");
  expect(within(note).getByRole("link")).toHaveAttribute("href", "/setup#setup-providers");
  expect(screen.queryByText(/取り込みの途中です/)).toBeNull();
});
