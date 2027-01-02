import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import FxView, { MarkKey, fxSecondBarsNote, clampSpan, paramFrom, secondsEnd, zoomAtLatest } from "./FxView";
import { DAY, MINI_LEAST, MINUTE, faintOf, midOf, miniSpan, spreadFaint, type Kept } from "./fxViewLogic";
import { resetScreenBridge, runScreenAction, screenHandle } from "./screenBridge";
import { fxViewApi, strategyApi } from "./api";
import { ShowcaseContext, SyntheticContext } from "./showcase";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); localStorage.clear(); ticksHeld = null; autoStanding = undefined; setLang("ja"); });

const end = Date.UTC(2026, 10, 24, 22, 0);
const pairs = [
  { pair: "USD_JPY", pip_size: 0.01, held: { first_day: end - 900 * DAY, last_day: end - DAY, days: 700 }, last: { t: end - 60_000, bid: 150.123, ask: 150.125 }, previous_close: { t: end - 2 * DAY, bid: 149.8, ask: 149.802 } },
  { pair: "EUR_JPY", pip_size: 0.01, held: null },
  { pair: "EUR_USD", pip_size: 0.0001, held: { first_day: end - 10 * DAY, last_day: end - DAY, days: 8 }, last: { t: end - 60_000, bid: 1.08, ask: 1.0801 }, previous_close: { t: end - 2 * DAY, bid: 1.081, ask: 1.0811 } },
];

const shapesAnswer = {
  run_id: "r", query_id: "q", at: "2026-11-25T06:59:00+09:00",
  points: [
    { side: "valley", time: "2026-11-25T03:00:00+09:00", price: "149", confirmed_at: "2026-11-25T03:05:00+09:00" },
    { side: "peak", time: "2026-11-25T04:00:00+09:00", price: "150.5", confirmed_at: "2026-11-25T04:05:00+09:00" },
    { side: "valley", time: "2026-11-25T05:00:00+09:00", price: "149.5", confirmed_at: "2026-11-25T05:05:00+09:00" },
    { side: "peak", time: "2026-11-25T06:00:00+09:00", price: "151", confirmed_at: "2026-11-25T06:05:00+09:00" },
  ],
  open: { side: "valley", time: "2026-11-25T06:50:00+09:00", price: "150.2", confirmed_at: null },
  wide: { k: 8, same_within: 0.1, points: 4, segments_truncated: false, segments: [
    { from: "2026-11-25T03:00:00+09:00", to: "2026-11-25T06:00:00+09:00", open: false, run: "up", start_price: 149, end_price: 151, bars: 181, points: 4, net_pips: 200, path_pips: 400, net_over_path: 0.5, band_pips: 200, peaks: "higher", valleys: "higher" },
    { from: "2026-11-25T06:00:00+09:00", to: "2026-11-25T06:59:00+09:00", open: true, run: "neither", start_price: 151, end_price: 150.3, bars: 60, points: 1, net_pips: -70, path_pips: 70, net_over_path: 1, band_pips: 80, peaks: null, valleys: null },
  ] },
  candidates: [
    { shape: "double_top", stage: "forming", evidence: 1.6, points_used: 4, points_total: 5, provisional: true, score_min: 0.8, score_mean: 0.9, next: { side: "peak", low: "150.9", high: "151.1", bars_from: null, bars_to: null } },
    { shape: "mystery_shape", points_used: 3, points_total: 4, provisional: false, score_min: 0.5, score_mean: 0.6, next: null },
  ],
  branches: [
    { kind: "line", role: "complete", cross: "above", price: 151.3, shapes: ["double_top"] },
    { kind: "next", side: "peak", low: 150.9, high: 151.1, shapes: ["double_top", "mystery_shape"] },
  ],
  points_truncated: false,
};

/** The rows of `standing` that `GET /api/fx/auto` answers (none when unset), for the tests of the entries whose result is not known. */
let autoStanding: unknown[] | undefined;
/** Bars the Service joins after the last minute taken in (from the live rates), for the test that reads them apart. */
let liveBarsJoined: number[] = [];
/** The bars' times in place of the three daily ones, for the test that pans across a gap. */
let barTimes: number[] | undefined;
/** The close of each bar by its time, in place of 150.5, for the test that moves into the past (the bars kept run on past the window). */
let barClose: ((t: number) => number) | undefined;
/** How long the Service takes to answer a read of the shapes (ms), for the test that moves while a read is out. */
let shapesDelay = 0;
/** The bars answered only inside the span asked (as the Service does), for the test that pans past the bars read so far. */
let barsByRange = false;
/** The ticker's answer while the market is closed: 200, closed, when it opens and the last rates kept. */
let tickerClosed: number | undefined;
/** The live minutes' answer in place of none (the last rate kept and a minute being made), for the closed market's test. */
let liveAnswer: ((pair: string) => unknown) | undefined;
/** The live minutes cannot be read (the Service has stopped): their reads fail. */
let liveFails = false;
/** The trial's trades in place of none, for the test that sets the calls beside them. */
let trialRows: unknown[][] = [];
let trialColumns = ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"];

/** How long the bars of a frame take to come (ms), for the test of the AI's action waiting for them. */
let barsDelay: Record<string, number> = {};
/** How long the list of Strategies takes to come (ms), for the same test. */
let strategiesDelay = 0;

/** The account's positions (`GET /api/fx/positions`) while a test sets them; otherwise the read is not answered as positions. */
let positionsAnswer: unknown;
/** The positions of one account (`?account=`) while a test sets them: an answer, `"refuse"` (the Service refuses them, as while the ledger cannot be found) or `"wait"` (never answered). */
let positionsBy: Record<string, unknown> = {};
/** The rates written down (`GET /api/fx/ticks/held`) while a test sets them; otherwise none. */
let ticksHeld: { first: number; last: number } | null = null;
/** The Service's refusal of a binding (its code and words) while a test sets it. */
let bindRefusal: { code: string; message: string } | undefined;

function serve(bound: Record<string, unknown> = {}, quotes?: { pair: string; bid: number; ask: number; t: number }[]) {
  const asked: string[] = [];
  // Each pair's bindings in the order bound (a row alone stands for one).
  const watch: Record<string, { strategy: { id: string } }[]> = Object.fromEntries(Object.entries(bound).map(([pair, row]) => [pair, (Array.isArray(row) ? row : [row]) as { strategy: { id: string } }[]]));
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    asked.push(url);
    const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
    const watched = () => json({ pairs: Object.fromEntries(Object.entries(watch).map(([pair, row]) => [pair, { bindings: row }])) });
    if (url === "/api/fx/watch") return watched();
    if (url.startsWith("/api/fx/auto?")) { asked.push(`auto ${decodeURIComponent(url.split("account=")[1])}`); return json({ account: "a1", day: "2026-11-24", standing: autoStanding ?? [] }); }
    if (url.startsWith("/api/fx/positions")) {
      const of = decodeURIComponent(url.split("account=")[1]?.split("&")[0] ?? "");
      if (positionsBy[of] === "refuse") return new Response(JSON.stringify({ error: { code: "FX_LEDGER_MISSING", message: "記録が見つかりません" } }), { status: 503, headers: { "content-type": "application/json" } });
      if (positionsBy[of] === "wait") return new Promise<Response>(() => {});
      if (positionsBy[of]) return json(positionsBy[of]);
      if (positionsAnswer) return json(positionsAnswer);
    }
    if (url.startsWith("/api/fx/ticks/held/")) return json({ pair: url.split("/")[5], held: ticksHeld && { ...ticksHeld, days: 1 }, widths: [1, 5, 15, 30] });
    if (url.startsWith("/api/fx/ticks/bars/")) {
      const t = [end - 20_000, end - 15_000, end - 5_000];
      const c = (v: number) => t.map(() => v);
      return json({ pair: "USD_JPY", frame: "s5", pip_size: 0.01, t, bid: [c(150), c(150.02), c(149.99), c(150.01)], ask: [c(150.002), c(150.022), c(149.992), c(150.012)],
        ticks: [3, 4, 1], gaps: [[end - 15_000 + 2_000, end - 5_000 + 1_000]], total: 3, truncated: false, from: end - 600_000, elapsed_ms: 1 });
    }
    if (url === "/api/setup") return json({ fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: { account_id: "x1", name: "DIG の模擬の口座", provider: "synth-fx", env: "PAPER", stage: 2 } } });
    if (url === "/api/accounts") return json({ accounts: [{ account_id: "a3", version: 1, name: "GMO", provider: "gmo-fx", account: "", currency: "JPY", stage: 2, consent_at: "", saved_at: "" }] });
    if (url.startsWith("/api/fx/watch/") && url.endsWith("/auto")) {
      const body = JSON.parse(init!.body as string);
      const [pair, id] = url.split("/").slice(4);
      asked.push(`mark ${id} ${JSON.stringify(body)}`);
      const row = (watch[pair] ?? []).find(b => b.strategy.id === id) as { auto?: unknown } | undefined;
      if (row) row.auto = body.auto && { ...body.auto, marked_at: end };
      return watched();
    }
    if (url.startsWith("/api/fx/watch/") && bindRefusal) return new Response(JSON.stringify({ error: bindRefusal }), { status: 400, headers: { "content-type": "application/json" } });
    if (url.startsWith("/api/fx/watch/")) {
      const body = JSON.parse(init!.body as string);
      asked.push(`bind ${init!.method} ${url.split("/")[5]} ${JSON.stringify(body)}`);
      const [pair, id] = url.split("/").slice(4);
      const strategy = { id, version: body.version };
      const rest = (watch[pair] ?? []).filter(b => b.strategy.id !== id), at = (watch[pair] ?? []).findIndex(b => b.strategy.id === id);
      const row = body.version === null ? undefined : { strategy, signal: body.signal, since: body.signal ? end : null, changed: end, checked: body.signal ? end : null, last_bar: null, error: null,
        calls: body.signal ? [{ strategy, entry: true, side: "long", decided: end - 5 * 60_000, filled: null, price: null, reason: null, recorded: end }] : [], total_calls: body.signal ? 1 : 0 };
      watch[pair] = row ? (at < 0 ? [...rest, row] : [...rest.slice(0, at), row, ...rest.slice(at)]) : rest;
      if (!watch[pair].length) delete watch[pair];
      return watched();
    }
    if (url.startsWith("/api/fx/live/") && liveFails) return new Response("down", { status: 503 });
    if (url.startsWith("/api/fx/live/") && liveAnswer) return json(liveAnswer(url.split("/")[4]));
    if (url.startsWith("/api/fx/live/")) return json({ pair: url.split("/")[4], provider: null, current: null, bars: [], last: null });
    if (url === "/api/fx/ticker" && tickerClosed !== undefined) return json({ closed: true, opens_at: tickerClosed, source: "closed", pairs: quotes ?? [], elapsed_ms: 0, cached: false });
    if (url === "/api/fx/ticker") return quotes ? json({ pairs: quotes, elapsed_ms: 2, provider: "gmo-fx", as_of: end, cached: false })
      : new Response(JSON.stringify({ error: { code: "FX_QUOTES_UNAVAILABLE", message: "x" } }), { status: 404, headers: { "content-type": "application/json" } });
    if (url === "/api/fx/pairs") return json({ pairs, max_bars: 5000, elapsed_ms: 3 });
    if (url === "/api/strategies" && strategiesDelay) await new Promise(r => setTimeout(r, strategiesDelay));
    if (url === "/api/strategies") return json({ strategies: [
      { strategy_id: "s50", versions: [{ strategy_id: "s50", version: 1, name: "EMAの交差", description: "", saved_at: "t", market: "fx", fx: { asset: "gmo.fx.usdjpy.m1", frame: "m15" }, script: "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)" }, { strategy_id: "s50", version: 2, name: "EMAの交差", description: "", saved_at: "t", market: "fx", fx: { asset: "gmo.fx.usdjpy.m1", frame: "m5" }, script: "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)" }] },
      { strategy_id: "s51", versions: [{ strategy_id: "s51", version: 1, name: "ユーロドル", description: "", saved_at: "t", market: "fx", fx: { asset: "gmo.fx.eurusd.m1", frame: "m15" }, script: "market(fx, asset = gmo.fx.eurusd.m1, frame = m15)" }] },
      { strategy_id: "s52", versions: [{ strategy_id: "s52", version: 1, name: "形の売買", description: "", saved_at: "t", market: "fx", fx: { asset: null, frame: "h1" }, script: "market(fx, frame = h1)" }] },
      { strategy_id: "s53", versions: [{ strategy_id: "s53", version: 1, name: "DIGの名指し", description: "", saved_at: "t", market: "fx", fx: { asset: "synth.fx.xtsjpy.m1", frame: "m15" }, script: "market(fx, asset = synth.fx.xtsjpy.m1, frame = m15)" }] },
      { strategy_id: "s1", versions: [{ strategy_id: "s1", version: 1, name: "株", description: "", saved_at: "t", market: "jp", script: "entry(x)" }] },
    ] });
    if (url.startsWith("/api/fx/shapes/")) {
      // The screen's read of the shapes (not QQL): the pair and frame in the path, the rest in the query string.
      const u = new URL(url, "http://x"), [, , , , pair, frame] = u.pathname.split("/");
      asked.push(`shapes ${JSON.stringify({ pair, frame, from: u.searchParams.get("from"), to: u.searchParams.get("to"), k: Number(u.searchParams.get("k")) })}`);
      asked.push(`k_wide ${u.searchParams.get("k_wide")}`);
      if (shapesDelay) await new Promise(r => setTimeout(r, shapesDelay));
      return json(shapesAnswer);
    }
    if (url === "/api/qql/run") { asked.push(`trial ${JSON.stringify(JSON.parse(init!.body as string).query)}`); return json({ run_id: "r", query_id: "q", columns: trialColumns, rows: trialRows, total_rows: 12, truncated: false }); }
    const [, , , pair, frame] = url.split("/");
    const asking = url.split("/")[5];
    if (barsDelay[asking]) await new Promise(r => setTimeout(r, barsDelay[asking]));
    const [, , , , , , from, to] = url.split("/");
    const t = (barTimes ?? [end - 3 * DAY, end - 2 * DAY, end - DAY, ...liveBarsJoined]).filter(x => !barsByRange || (x >= Number(from) && x < Number(to)));
    return json({ pair, frame, pip_size: 0.01, t, bid: [t.map(() => 150), t.map(() => 151), t.map(() => 149), t.map(x => barClose?.(x) ?? 150.5)], ask: [t.map(() => 150), t.map(() => 151), t.map(() => 149), t.map(x => barClose?.(x) ?? 150.5)], minutes: t.map(() => 1440), total: 3, truncated: false, elapsed_ms: 4 });
  }));
  return asked;
}

it("lists every pair with its numbers, sorts them, and opens the picked pair on its latest 1-minute bars", async () => {
  const asked = serve();
  render(<FxView />);
  const table = await screen.findByRole("table", { name: "通貨ペア" });
  const rows = within(table).getAllByRole("row");
  expect(rows).toHaveLength(4);
  expect(rows[1].textContent).toContain("USD/JPY150.124+32.3 pips0.2 pips");
  expect(rows[2].textContent).toContain("足がまだありません");
  // The move since the day before, descending: the pair without bars stays last.
  fireEvent.click(within(table).getByRole("button", { name: "前日比" }));
  fireEvent.click(within(table).getByRole("button", { name: "前日比 ▲" }));
  expect(within(table).getAllByRole("row").slice(1).map(r => r.querySelector("button")!.textContent)).toEqual(["USD/JPY", "EUR/USD", "EUR/JPY"]);
  expect(localStorage.getItem("qrp.fx-view.sort")).toBe("change:desc");
  // The first pair with bars is open on its latest bars, automatically in 1-minute bars (no QQL history).
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/m1/"))).toBe(true));
  expect(asked.some(u => u.includes("/api/qql"))).toBe(false);
  expect(screen.getByRole("button", { name: "自動（1分）" })).toHaveAttribute("aria-pressed", "true");
  // No read or draw times under the chart (they flickered); the latest minute is said.
  expect(await screen.findByText(/最後の1分足 /)).toBeInTheDocument();
  expect(screen.queryByText(/読み取り 4ms/)).toBeNull();
  // A frame chosen by hand reads that frame.
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1時間" }));
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/h1/"))).toBe(true));
  expect(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1時間" })).toHaveAttribute("aria-pressed", "true");
  // Only this pair's FX Strategies and those of no pair (marked 全ペア) are offered; one picked is tried once over the last year
  // and remembered on this device.
  const pick = screen.getByRole("combobox", { name: "Strategy" });
  await within(pick).findByRole("option", { name: "EMAの交差（5分）" });
  expect(within(pick).getAllByRole("option").map(o => o.textContent)).toEqual(["なし", "EMAの交差（5分）", "形の売買（1時間・全ペア）"]);
  fireEvent.change(pick, { target: { value: "s50" } });
  expect(await screen.findByText(/EMAの交差（5分で判断）: 直近1年の取引12回/)).toBeInTheDocument();
  // The line says the day the trial's entries are judged up to (a trade entered is followed to its exit after it): the edit screen says the same of its own, so the two counts can be compared.
  expect(screen.getByText(/直近1年の取引12回。新規に建てる判断は\d{4}-\d{2}-\d{2}の足までで、建てた取引はその後も決済まで追います。/)).toBeInTheDocument();
  // The totals line, numbers only (no trade came back here).
  expect(screen.getByLabelText("試算の合計").textContent).toBe("直近1年: 決済した取引なし表示中の範囲: 決済した取引なし（slippage 0、建てた時刻で数えます）");
  expect(asked.find(u => u.startsWith("trial"))).toContain('"kind":"fx_trial","strategy":{"id":"s50","version":2}');
  expect(localStorage.getItem("qrp.fx-view.strategy.USD_JPY")).toBe("s50");
  // A Strategy of no pair is tried on the pair open: the trial is told its asset.
  fireEvent.change(pick, { target: { value: "s52" } });
  await waitFor(() => expect(asked.filter(u => u.startsWith("trial")).at(-1)).toContain('"strategy":{"id":"s52","version":1},"asset":"gmo.fx.usdjpy.m1"'));
  // A pair without bars says so.
  fireEvent.click(within(table).getByRole("button", { name: "EUR/JPY" }));
  expect(screen.getByText(/EUR\/JPY の足はまだありません/)).toBeInTheDocument();
});

it("draws the overlay's rows only while its fold is open, so a closed fold does not change with every redraw", async () => {
  serve();
  render(<FxView />);
  const summary = await screen.findByText(/^重ねる線/);
  const fold = summary.closest("details")!;
  expect(fold.querySelectorAll("input")).toHaveLength(0);
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
  await waitFor(() => expect(fold.querySelectorAll("input[type=checkbox]").length).toBeGreaterThan(0));
  fold.open = false;
  fireEvent(fold, new Event("toggle"));
  await waitFor(() => expect(fold.querySelectorAll("input")).toHaveLength(0));
});

it("brings the chart into view when a pair is picked in the list below it, and leaves the page where it is when the chart is in view", async () => {
  serve();
  const into = vi.fn();
  Element.prototype.scrollIntoView = into;
  render(<FxView />);
  const table = await screen.findByRole("table", { name: "通貨ペア" });
  const chart = document.querySelector(".fx-view-chart")!;
  vi.spyOn(chart, "getBoundingClientRect").mockReturnValue({ top: 20 } as DOMRect);
  fireEvent.click(within(table).getByRole("button", { name: "EUR/JPY" }));
  expect(into).not.toHaveBeenCalled();
  vi.spyOn(chart, "getBoundingClientRect").mockReturnValue({ top: -600 } as DOMRect);
  fireEvent.click(within(table).getByRole("button", { name: "USD/JPY" }));
  expect(into).toHaveBeenCalledTimes(1);
  expect(into.mock.instances[0]).toBe(chart);
});

it("puts the longer frames under the main chart on a phone's width, and over it on a wider one", async () => {
  localStorage.setItem("qrp.fx-view.upper", "on");
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 720px)", addEventListener: () => {}, removeEventListener: () => {} }));
  serve();
  render(<FxView />);
  await waitFor(() => expect(document.querySelector(".fx-upper")).not.toBeNull());
  const upper = document.querySelector(".fx-upper")!;
  const main = (await screen.findAllByRole("img", { name: /ローソク足/ })).find(c => c.tabIndex === 0)!;
  expect(main.compareDocumentPosition(upper) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

it("keeps the room of the row of the higher frames for the day, which has none above it, so that the chart does not move when a zoom brings the row back", async () => {
  localStorage.setItem("qrp.fx-view.upper", "on");
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {}, media: query }));
  serve();
  render(<FxView />);
  await waitFor(() => expect(document.querySelector(".fx-upper-card")).not.toBeNull());
  expect(document.querySelector(".fx-upper-none")).toBeNull();
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "日足" }));
  await waitFor(() => expect(document.querySelector(".fx-upper-none")).not.toBeNull());
  expect(document.querySelector(".fx-upper-card")).toBeNull();
  expect(document.querySelector(".fx-upper-none")).toHaveTextContent("この足より上の足はありません");
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "4時間" }));
  await waitFor(() => expect(document.querySelector(".fx-upper-card")).not.toBeNull());
  expect(document.querySelector(".fx-upper-none")).toBeNull();
});

it("turns the browser's sideways overscroll (going back) off while the pointer is over the chart, as on the Strategy's charts", async () => {
  serve();
  const { unmount } = render(<FxView />);
  // The main chart (the longer frames above it only show).
  const chart = (await screen.findAllByRole("img", { name: /ローソク足/ })).find(c => c.tabIndex === 0)!;
  const root = document.documentElement.style;
  fireEvent.mouseEnter(chart);
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("none");
  fireEvent.mouseLeave(chart);
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("");
  fireEvent.mouseEnter(chart);
  unmount();
  expect(root.getPropertyValue("overscroll-behavior-x")).toBe("");
});

it("names the source of the bars, but not on the pictures' synthetic data", async () => {
  serve();
  const { unmount } = render(<FxView />);
  expect(await screen.findByText(/値はGMOコインの足で/)).toBeInTheDocument();
  unmount();
  serve();
  render(<ShowcaseContext.Provider value={true}><FxView /></ShowcaseContext.Provider>);
  expect(await screen.findByText(/値は撮影用の合成データの足です。/)).toBeInTheDocument();
  expect(screen.queryByText(/GMOコイン/)).toBeNull();
});

it("shows the frame picked by hand on 60 of its bars, so its readout names it (not the shorter frame drawn before)", async () => {
  serve();
  render(<FxView />);
  const frames = await screen.findByRole("group", { name: "足の長さ" });
  fireEvent.click(within(frames).getByRole("button", { name: "4時間" }));
  await waitFor(() => expect(document.querySelector(".fx-view-readout")!.textContent).toContain("（4時間・3本"));
});

it("leaves the upper charts off on a narrow window until turned on, and on on a wide one", async () => {
  serve();
  const { unmount } = render(<FxView />);
  const button = await screen.findByRole("button", { name: "上位足" });
  expect(window.innerWidth).toBeLessThan(1400);
  expect(button.getAttribute("aria-pressed")).toBe("false");
  expect(screen.queryByLabelText("上位足", { selector: "div" })).toBeNull();
  unmount();
  vi.stubGlobal("innerWidth", 1600);
  render(<FxView />);
  expect((await screen.findByRole("button", { name: "上位足" })).getAttribute("aria-pressed")).toBe("true");
});

it("reads an upper chart's bars past a weekend, so its 60 bars are there to count on a Monday morning", async () => {
  // 2026-11-30: 15分 read only 60 bars' length of time and found only Monday's bars (50 of them).
  const asked = serve();
  vi.stubGlobal("innerWidth", 1600);
  render(<FxView />);
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/m15/"))).toBe(true));
  const from = Math.min(...asked.filter(u => u.startsWith("/api/fx/bars/USD_JPY/m15/")).map(u => Number(u.split("/")[6])));
  expect(from).toBeLessThanOrEqual(end - 60 * 15 * 60_000 - 4 * 86_400_000);
});

it("lays the longer frames over the main chart, coarsest first and four at most", async () => {
  const { upperFrames } = await import("./FxView");
  expect(upperFrames("m1")).toEqual(["d1", "h4", "h1", "m15"]);
  expect(upperFrames("m15")).toEqual(["d1", "h4", "h1"]);
  expect(upperFrames("h4")).toEqual(["d1"]);
  expect(upperFrames("d1")).toEqual([]);
});

it("names a signal by the bar it was judged on, the signal and the fill", async () => {
  const { signalText } = await import("./FxView");
  const entry = Date.UTC(2024, 2, 18, 0, 20);
  expect(signalText({ entry, exit: entry + 20 * 60_000, side: "long", entryPrice: 150.1, exitPrice: 150.25, won: true, reason: "TAKE" }, "m5", 3))
    .toBe("5分足 03-18 09:15〜09:20 の確定で買いの合図、09:20 の始値 150.100 で建て。03-18 09:40 に利確で決済（150.250）");
});

it("names a call written down for the readout: what, when judged, and its fill", async () => {
  const { callText } = await import("./FxView");
  const decided = Date.UTC(2026, 10, 26, 1, 14);
  const c = { strategy: { id: "s", version: 1 }, entry: true, side: "short" as const, decided, filled: decided, price: 155.123, reason: null, recorded: decided + 2000 };
  expect(callText(c, 3)).toBe("記録した合図（s 版1）: 売りで建て（判断 2026-11-26 10:14・約定 10:14 155.123）");
  expect(callText({ ...c, filled: null, price: null }, 3)).toMatch(/次の足の始値を待っています/);
});

it("binds the Strategy to the pair, turns its signals on and shows the calls written down", async () => {
  const asked = serve();
  render(<FxView />);
  // The choices come in after the list: wait for the one to pick.
  const pick = await screen.findByRole("combobox", { name: "Strategy" });
  await within(pick).findByRole("option", { name: "EMAの交差（5分）" });
  fireEvent.change(pick, { target: { value: "s50" } });
  fireEvent.click(await screen.findByRole("button", { name: "このペアに結び付ける" }));
  const toggle = await screen.findByRole("button", { name: "EMAの交差 のシグナル" });
  expect(toggle).toHaveTextContent("オフ");
  expect(asked).toContain('bind PUT s50 {"human_confirmed":true,"version":2,"signal":false}');
  expect(screen.getByText(/注文は出しません/)).toBeInTheDocument();
  fireEvent.click(toggle);
  await waitFor(() => expect(screen.getByRole("button", { name: "EMAの交差 のシグナル" })).toHaveAttribute("aria-pressed", "true"));
  const calls = screen.getByRole("table", { name: "記録した合図 s50" });
  expect(within(calls).getAllByRole("row")[1].textContent).toContain("買いで建て次の足の始値を待っています");
  expect(within(calls).getAllByRole("row")[1].textContent).toContain("5分");
  // The list shows the newest call of the pair.
  expect(within(screen.getByRole("table", { name: "通貨ペア" })).getAllByRole("row")[1].textContent).toContain("買い建て11-25 06:55");
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 を外す" }));
  expect(await screen.findByRole("button", { name: "このペアに結び付ける" })).toBeInTheDocument();
});

it("says in the Service's words why a Strategy for trials only is not bound (STRATEGY_TRIAL_ONLY), and binds nothing", async () => {
  bindRefusal = { code: "STRATEGY_TRIAL_ONLY", message: "Strategy s50 版2 は stop_trail を書いています。この文は試算だけで、合図の見張りと自動売買にはまだ結び付けられません（持っている間に損切りの注文を動かす仕組みがまだ無いため）" };
  try {
    serve();
    render(<FxView />);
    const pick = await screen.findByRole("combobox", { name: "Strategy" });
    await within(pick).findByRole("option", { name: "EMAの交差（5分）" });
    fireEvent.change(pick, { target: { value: "s50" } });
    fireEvent.click(await screen.findByRole("button", { name: "このペアに結び付ける" }));
    expect(await screen.findByText(/stop_trail を書いています。この文は試算だけで/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "EMAの交差 のシグナル" })).toBeNull();
  } finally { bindRefusal = undefined; }
});

it("shows the bound Strategy first and an older bound version can be moved to the latest", async () => {
  const asked = serve({ USD_JPY: { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0 } });
  render(<FxView />);
  expect(await screen.findByRole("button", { name: "EMAの交差 のシグナル" })).toHaveAttribute("aria-pressed", "true");
  expect(await screen.findByText("チャートに出している EMAの交差: 版1 で結び付け")).toBeInTheDocument();
  expect(within(screen.getByRole("table", { name: "通貨ペア" })).getAllByRole("row")[1].textContent).toContain("オン（まだなし）");
  // The marks and the totals are of the version bound, as the calls are; the newer one is said in a line.
  await waitFor(() => expect(asked.find(u => u.startsWith("trial"))).toContain('"strategy":{"id":"s50","version":1}'));
  expect(await screen.findByText("印と合計は、結び付けた版1で試算しています（このStrategyの新しい版は版2）。")).toBeInTheDocument();
  expect(screen.getByText(/15分で判断/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "版2に替える" }));
  await waitFor(() => expect(asked).toContain('bind PUT s50 {"human_confirmed":true,"version":2,"signal":true}'));
});

it("sets each call written down beside the trial redone on the bars held now", async () => {
  const HOUR_MS = 3_600_000, w = 15 * 60_000, at = end - 6 * HOUR_MS, jst = (t: number) => new Date(t + 9 * 3_600_000).toISOString().slice(0, 19) + "+09:00";
  trialRows = [
    [jst(at), "long", 150.1, jst(at + 4 * w), 150.3, "EXIT", 4, 0.001],
    [jst(at + 8 * w), "short", 150.5, jst(at + 10 * w), 150.4, "TAKE", 2, 0.001],
  ];
  const call = (entry: boolean, side: "long" | "short", decided: number, price: number, reason: string | null = null, strategy = { id: "s50", version: 1 }) =>
    ({ strategy, entry, side, decided, filled: decided, price, reason, recorded: decided + 3000 });
  serve({ USD_JPY: { strategy: { id: "s50", version: 1 }, signal: true, since: at - HOUR_MS, changed: at - HOUR_MS, checked: end, last_bar: end - w, error: null,
    calls: [call(false, "long", at + 4 * w, 150.28, "EXIT"), call(true, "long", at, 150.12), call(true, "short", at - 2 * w, 150.6), call(true, "long", at - 4 * w, 150.1, null, { id: "s31", version: 1 })], total_calls: 4 } });
  try {
    render(<FxView />);
    const table = await screen.findByRole("table", { name: "記録した合図 s50" });
    await waitFor(() => expect(within(table).getAllByRole("row")[0].textContent).toContain("いまの足の試算"));
    const rows = within(table).getAllByRole("row").slice(1).map(r => r.textContent);
    // The exit: written 150.280, the trial 150.300; selling lower by 2 pips is the side it pays.
    expect(rows[0]).toContain("150.300（+2.0）");
    // The entry: written 150.120, the trial 150.100; buying higher by 2 pips.
    expect(rows[1]).toContain("150.100（+2.0）");
    expect(rows[2]).toContain("試算にない");
    // The recorded time with the wait since the judgement, in one column; no account column with no fill in a call's bar.
    expect(rows[1]).toContain("（3秒）");
    expect(within(table).getAllByRole("row")[0].textContent).not.toContain("あなたの約定");
    expect(screen.getByText("あなたの今日の約定に、合図の足に入る同じ向きのものはありません。")).toBeInTheDocument();
    // A call of the Strategy bound before is folded apart, named, and not set beside this trial (2026-11-30).
    expect(rows).toHaveLength(3);
    const before = screen.getByRole("table", { name: "前に結び付けていた合図" });
    expect(within(before).getAllByRole("row")[1].textContent).toContain("買いで建てs31 版1");
    expect(screen.getByText(/s50 版1 の合図3件のうち.*（前に結び付けていたStrategy・版の合図1件は下に畳んであり、比べていません）/)).toBeInTheDocument();
    // Whether it is being judged: the last judgement, the bar it reached and the calls of the version bound since it was on.
    expect(screen.getByText(/^最後の判断 \d\d:\d\d（いまから.+、\d\d:\d\d の足まで）・オンにしてからs50 版1 の合図 3件$/)).toBeInTheDocument();
    // The trial's short entered without a call written down.
    expect(screen.getByText(/ないもの 1件（.*合図の記録がない取引 1回/)).toBeInTheDocument();
  } finally { trialRows = []; }
});

it("draws a bar fainter for its spread (as is up to 1 pip, faintest at 20, on a log scale), and not a day's bar", () => {
  const k = { t: [0, 1, 2], from: 0, to: 3, bid: [[1, 1, 1], [1, 1, 1], [1, 0.9, 1], [1, 0.99, 1]], ask: [[1.001, 1.001, 1.001], [1.001, 1.001, 1.001], [1.001, 0.91, 1.001], [1.001, 1.3, 1.001]] } as unknown as Kept;
  const v = spreadFaint(k, 0, 3, 0.01, 60_000);
  expect(v[0]).toBe(1);
  expect(v[1]).toBeCloseTo(0.25);
  expect(faintOf(0.2)).toBe(1);
  expect(faintOf(Math.sqrt(20))).toBeCloseTo(1 - 0.75 / 2);
  expect(faintOf(500)).toBeCloseTo(0.25);
  expect(spreadFaint(k, 0, 3, 0.01, 24 * 3_600_000)).toEqual([]);
});

it("draws the middle's high and low without the wick of a spread that widens on both sides (New York's close)", () => {
  // Bar 0: calm, spread 0.4 pips both ends. Bar 1: the BID falls to 149.80 and the ASK rises to 150.20 inside it while both ends stay calm.
  const bid = [[150.000, 150.000], [150.050, 150.010], [149.980, 149.800], [150.020, 150.000]];
  const ask = [[150.004, 150.004], [150.054, 150.200], [149.984, 150.004], [150.024, 150.004]];
  const [o, h, l, c] = midOf(bid, ask);
  expect([o[0], h[0], l[0], c[0]].map(v => v.toFixed(3))).toEqual(["150.002", "150.052", "149.982", "150.022"]);
  expect([h[1], l[1]].map(v => v.toFixed(3))).toEqual(["150.012", "150.002"]);
});

it("draws the middle price by default (the BID drops each day at New York's close) and remembers the price picked", async () => {
  serve();
  const { unmount } = render(<FxView />);
  const pick = await screen.findByLabelText("値") as HTMLSelectElement;
  expect(pick.value).toBe("mid");
  fireEvent.change(pick, { target: { value: "bid" } });
  expect(localStorage.getItem("qrp.fx-view.side")).toBe("bid");
  unmount();
  render(<FxView />);
  expect((await screen.findByLabelText("値") as HTMLSelectElement).value).toBe("bid");
});

it("lays the picked pair out large and the other pairs with bars small, following its frame, with the lines and the load", async () => {
  const asked = serve();
  render(<FxView />);
  fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
  expect(localStorage.getItem("qrp.fx-view.layout")).toBe("grid");
  // The small chart of the other pair with bars reads the same frame as the large one; the pair without bars is not laid out.
  expect(await screen.findByRole("region", { name: "EUR/USD の小さいチャート" })).toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "EUR/JPY の小さいチャート" })).toBeNull();
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/EUR_USD/m1/"))).toBe(true));
  expect(screen.getByText("足がまだないペア（1）は並べていません。")).toBeInTheDocument();
  expect(screen.getByLabelText("並べた負荷").textContent).toMatch(/^並べたチャート 2枚・読み取り 合計/);
  // A line switched on is kept on the device with its parameters (the rows are drawn once the fold is open).
  const fold = screen.getByText(/^重ねる線/).closest("details")!;
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
  fireEvent.click(await screen.findByLabelText("RSI"));
  // Emptied to type anew, the box stays empty (the number in use stays until a new one is typed), and leaving it puts the number back.
  fireEvent.change(screen.getByLabelText("RSIの本数"), { target: { value: "" } });
  expect(screen.getByLabelText("RSIの本数")).toHaveValue(null);
  fireEvent.blur(screen.getByLabelText("RSIの本数"));
  expect(screen.getByLabelText("RSIの本数")).toHaveValue(14);
  fireEvent.change(screen.getByLabelText("RSIの本数"), { target: { value: "9" } });
  expect(JSON.parse(localStorage.getItem("qrp.fx-view.overlay")!).rsi).toEqual({ on: true, p: [9] });
  // A number out of the range is taken as the nearest end on leaving the box (-5 → the least, 2), not as what was taken last.
  fireEvent.change(screen.getByLabelText("RSIの本数"), { target: { value: "-5" } });
  fireEvent.blur(screen.getByLabelText("RSIの本数"));
  expect(screen.getByLabelText("RSIの本数")).toHaveValue(2);
  expect(JSON.parse(localStorage.getItem("qrp.fx-view.overlay")!).rsi).toEqual({ on: true, p: [2] });
  fireEvent.change(screen.getByLabelText("RSIの本数"), { target: { value: "9" } });
  // Pressing a small chart makes it the large one.
  fireEvent.click(within(screen.getByRole("region", { name: "EUR/USD の小さいチャート" })).getByRole("button"));
  expect(await screen.findByRole("region", { name: "USD/JPY の小さいチャート" })).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "EUR/USD" })).toBeInTheDocument();
});

it("reads the latest quotes for the forming bar, and stops when the Service has none", async () => {
  const asked = serve({}, [{ pair: "EUR_USD", bid: 1.0812, ask: 1.0813, t: end + 60_000 }]);
  render(<FxView />);
  fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
  // The small chart's numbers follow the quote; the load line says how long the quotes took.
  const card = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
  await waitFor(() => expect(card.textContent).toContain("1.08125"));
  expect(screen.getByLabelText("並べた負荷").textContent).toContain("現在値の読み取り 2ms（2秒ごと）");
  expect(asked.filter(u => u === "/api/fx/ticker").length).toBeGreaterThan(0);
  // The live minutes of every pair laid out are asked for; none came, so the screen stops asking.
  await waitFor(() => expect(asked).toContain("/api/fx/live/EUR_USD"));
  expect(asked).toContain("/api/fx/live/USD_JPY");
});

it("says 合成 on each small card of 並べる while the screens read the install's synthetic data, and on none otherwise", async () => {
  serve({}, [{ pair: "EUR_USD", bid: 1.0812, ask: 1.0813, t: end + 60_000 }]);
  const first = render(<FxView />);
  fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
  const plain = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
  expect(plain.querySelector(".fx-made-up")).toBeNull();
  first.unmount();
  serve({}, [{ pair: "EUR_USD", bid: 1.0812, ask: 1.0813, t: end + 60_000 }]);
  render(<SyntheticContext.Provider value={true}><FxView /></SyntheticContext.Provider>);
  fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
  const card = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
  expect(card.querySelector(".fx-made-up")).toHaveTextContent("合成");
});

it("says the market is closed and when it opens in place of the first sentence (one row), and takes none of the last rates kept as the quote", async () => {
  // Monday 2026-11-30 07:00 in Japan.
  tickerClosed = Date.UTC(2026, 10, 29, 22, 0);
  try {
    serve({}, [{ pair: "EUR_USD", bid: 1.0812, ask: 1.0813, t: end + 60_000 }]);
    render(<FxView />);
    expect(await screen.findByText(/^休場中（11\/30\(月\) 7:00 から）。値はGMOコインの足です。$/)).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    const card = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
    await new Promise(r => setTimeout(r, 50));
    expect(card.textContent).not.toContain("1.08125");
    expect(screen.getByLabelText("並べた負荷").textContent).not.toContain("現在値の読み取り");
  } finally { tickerClosed = undefined; }
});

it("while closed, draws no bar after the last one held from the live minutes' last rate (no forming bar, no 「うちリアルタイム」)", async () => {
  tickerClosed = Date.UTC(2026, 10, 29, 22, 0);
  const t = end + 7 * 3_600_000;
  liveAnswer = pair => ({ pair, provider: "gmo-fx", bars: [], last: { bid: 150.2, ask: 150.21, t },
    current: { t: t - (t % 60_000), bid: [150.2, 150.2, 150.2, 150.2], ask: [150.21, 150.21, 150.21, 150.21], gap: false } });
  barTimes = Array.from({ length: 60 }, (_, i) => end - (60 - i) * 60_000);
  try {
    serve();
    render(<FxView />);
    expect(await screen.findByText(/^休場中/)).toBeInTheDocument();
    // Waits for what is asked, not for a fixed time (under load the bars came after 300 ms): the live minutes read, then the bars held
    // drawn, and once more after a pause in which a live bar would have been added.
    await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([u]) => String(u).startsWith("/api/fx/live/"))).toBe(true), { timeout: 5000 });
    expect(await screen.findByText(/（1分・60本）/, undefined, { timeout: 5000 })).toBeInTheDocument();
    await new Promise(r => setTimeout(r, 200));
    expect(screen.queryByText(/うちリアルタイム/)).toBeNull();
    expect(screen.getByText(/（1分・60本）/)).toBeInTheDocument();
  } finally { tickerClosed = undefined; liveAnswer = undefined; barTimes = undefined; }
});

it("makes the bars after the last one held: of the live minutes when there are any, else of the quotes seen", async () => {
  const { liveBars } = await import("./FxView");
  const t0 = Date.UTC(2026, 10, 24, 0, 0), m = 60_000;
  const q = (t: number, bid: number) => ({ pair: "USD_JPY", bid, ask: bid + 0.002, t });
  const L = { o: 150, h: 150, l: 150, c: 150 };
  const seen = [q(t0 + m + 5_000, 150.1), q(t0 + m + 20_000, 150.3), q(t0 + m + 40_000, 149.9)];
  expect(liveBars({ now: seen[2], seen }, t0, m, L, "bid")).toEqual([{ at: 1, o: 150.1, h: 150.3, l: 149.9, c: 149.9, forming: true, gap: false }]);
  // One quote only, right after the last bar: it opens at the last close.
  expect(liveBars({ now: seen[0], seen: [seen[0]] }, t0, m, L, "bid")).toEqual([{ at: 1, o: 150, h: 150.1, l: 150, c: 150.1, forming: true, gap: false }]);
  // A quote inside the last bar is not a new bar.
  expect(liveBars({ now: q(t0 + 30_000, 150), seen: [] }, t0, m, L, "bid")).toEqual([]);
  // Live minutes in 5-minute bars: a minute inside the last bar held is added to it (place 0), the bar holding the minute being made is forming.
  const w = 5 * m;
  const bar = (t: number, b: [number, number, number, number], gap = false) => ({ t, bid: b, ask: b.map(v => v + 0.002) as [number, number, number, number], ticks: 3, first: t, last: t + 50_000, gap });
  const live = { pair: "USD_JPY", provider: "gmo-fx", as_of: t0 + 2 * w + 2 * m + 10_000,
    bars: [bar(t0 + 4 * m, [1, 1, 1, 1]), bar(t0 + w, [150, 151, 149.5, 150.5]), bar(t0 + w + m, [150.5, 152, 150, 151], true), bar(t0 + 2 * w, [151, 151.2, 150.8, 151.1])],
    current: bar(t0 + 2 * w + 2 * m, [151.1, 151.5, 151, 151.4]), last: { bid: 151.4, ask: 151.402, t: t0 + 2 * w + 2 * m + 9_000, received: t0 + 2 * w + 2 * m + 9_100 } };
  const made = liveBars({ now: q(live.last.t, 151.4), seen: [], live }, t0, w, L, "bid");
  expect(made).toMatchObject([
    { at: 0, o: 150, h: 150, l: 1, c: 1, forming: false, gap: false },
    { at: 1, o: 150, h: 152, l: 149.5, c: 151, forming: false, gap: true },
    { at: 2, o: 151, h: 151.5, l: 150.8, c: 151.4, forming: true, gap: false },
  ]);
  // Each bar carries the widest spread of its minutes (ASK − BID), so it is drawn as faint as the bars held.
  made.forEach(x => expect(x.spread).toBeCloseTo(0.002, 9));
  // Only the minutes after the last minute taken in are added: the minute at t0 + 4m was taken in, so the last bar stays as it is.
  expect(liveBars({ now: q(live.last.t, 151.4), seen: [], live }, t0, w, L, "bid", t0 + 4 * m)[0]).toMatchObject({ at: 1, o: 150, h: 152, l: 149.5, c: 151, forming: false, gap: true });
});

/** The user 2026-12-16: between the reads of the bars written down, the bars of seconds come of the rates seen, one each width. */
it("makes the bars of seconds after the last one read of the rates seen, not of the live minutes", async () => {
  const { liveBars } = await import("./FxView");
  const t0 = Date.UTC(2026, 11, 16, 5, 6), s = 5_000;
  const q = (t: number, bid: number) => ({ pair: "USD_JPY", bid, ask: bid + 0.003, t });
  const L = { o: 150, h: 150.01, l: 149.99, c: 150 };
  // The minute being made spans the whole minute: it is not put into the bar of 5 seconds read last.
  const minute = { t: t0, bid: [150, 150.3, 149.8, 150.1] as [number, number, number, number], ask: [150.003, 150.303, 149.803, 150.103] as [number, number, number, number], ticks: 90, first: t0, last: t0 + 31_000, gap: false };
  const seen = [q(t0 - 1_000, 149), q(t0 + 1_000, 150.02), q(t0 + 6_000, 150.05), q(t0 + 8_000, 150.04), q(t0 + 21_000, 150.1)];
  const live = { pair: "USD_JPY", provider: "gmo-fx", bars: [], current: minute, last: { bid: 150.1, ask: 150.103, t: t0 + 21_000, received: t0 + 21_050 }, as_of: t0 + 21_050 };
  expect(liveBars({ now: seen[4], seen, live }, t0, s, L, "bid")).toMatchObject([
    // The last bar read, with the rates seen inside it (one before it is not).
    { at: 0, o: 150, h: 150.02, l: 149.99, c: 150.02, forming: false },
    { at: 1, o: 150.05, h: 150.05, l: 150.04, c: 150.04, forming: false },
    // No rate came in 10〜20 s: no bar there (as the bars written down), the next in its own slot.
    { at: 4, o: 150.1, h: 150.1, l: 150.1, c: 150.1, forming: true },
  ]);
  // The latest rate not yet among those seen counts too.
  expect(liveBars({ now: q(t0 + 26_000, 150.2), seen, live }, t0, s, L, "bid").at(-1)).toMatchObject({ at: 5, o: 150.2, c: 150.2, forming: true });
  // No rate after the last bar read: nothing.
  expect(liveBars({ now: seen[0], seen: [seen[0]] }, t0, s, L, "bid")).toEqual([]);
});

it("reads the shapes only when 形の候補 is opened, lists every candidate and remembers the choice of k", async () => {
  const asked = serve();
  render(<FxView />);
  const fold = (await screen.findByText("形の候補")).closest("details")!;
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/m1/"))).toBe(true));
  expect(asked.some(u => u.startsWith("shapes "))).toBe(false);
  fold.open = true; fireEvent(fold, new Event("toggle"));
  await waitFor(() => expect(asked.some(u => u.startsWith("shapes "))).toBe(true));
  const query = JSON.parse(asked.find(u => u.startsWith("shapes "))!.slice(7));
  // k follows the bars in view at first: 3 hours of 1-minute bars, 180 × 0.04 ≒ 7 → 8.
  expect(query).toMatchObject({ pair: "USD_JPY", frame: "m1", k: 8 });
  expect(screen.getByRole("checkbox", { name: "表示幅に合わせる" })).toBeChecked();
  expect(asked.some(u => u.startsWith("/api/qql/run"))).toBe(false);
  expect(query.to).toMatch(/\+09:00$/);
  const list = await screen.findByRole("radiogroup", { name: "形の候補" });
  // The pale bands of the first three are drawn at first; the candidate of too few points is folded away, counted, and can still be picked.
  const radios = within(list).getAllByRole("radio");
  expect(radios).toHaveLength(4);
  expect(radios[0]).toBeChecked();
  expect(list.textContent).toContain("ダブルトップ ↓次の点待ち・4/5点（先端含む）・当てはまり 最小 0.80・平均 0.90・次の山 150.900〜151.100");
  // By family at first: Dow's trend, support and resistance, and the first listed of each family with its fit and the textbook way out.
  const families = [...screen.getByLabelText("系統ごとのまとめ").querySelectorAll("dt, dd")].map(e => e.textContent?.trim());
  expect(families.slice(0, 2)).toEqual(["ダウ理論", "上昇（山も谷も切り上げ）。終値が 149.500（直近の谷）を下に抜けると、切り上げの並びが終わります"]);
  expect(families[2]).toBe("支持・抵抗");
  expect(families.slice(4)).toEqual(["トレンドライン・チャネル", "一覧の条件（4点以上・最小 0.20 以上）に入る形なし",
    "反転型", "反転↓: ダブルトップ・4/5点（先端含む）・当てはまり 最小 0.80・平均 0.90・次の点待ち", "継続型", "一覧の条件（4点以上・最小 0.20 以上）に入る形なし"]);
  expect(screen.getByText(/形の候補（1件、ほか1件）/)).toBeInTheDocument();
  expect(within(list).getByText("条件の外 1件")).toBeInTheDocument();
  expect(list.textContent).toContain("mystery_shape");
  // A family's shape is drawn only when ticked (kept on this device): its ways on, highest price first, named by the family's tag.
  expect(screen.queryByText(/分かれ道/)).toBeNull();
  fireEvent.click(screen.getByRole("checkbox", { name: "反転型" }));
  expect(localStorage.getItem("qrp.fx-view.shapes.families")).toBe("reversal");
  fireEvent.click(screen.getByText("分かれ道 2本"));
  expect([...document.querySelectorAll(".fx-shapes-ways li")].map(li => li.textContent)).toEqual(["完成の線 151.300（上に越えると）：反転↓", "次の山 150.900〜151.100：反転↓"]);
  fireEvent.click(radios[2]);
  expect(radios[2]).toBeChecked();
  expect(localStorage.getItem("qrp.fx-view.shapes")).toBe("on");
  // The list's conditions are this screen's: fewer points lists the other one too, and is kept on this device (nothing is read again).
  const reads = asked.filter(u => u.startsWith("shapes ")).length;
  fireEvent.change(screen.getByLabelText("一覧に出す点の数"), { target: { value: "3" } });
  fireEvent.change(screen.getByLabelText("当てはまり（最小）"), { target: { value: "0" } });
  expect(screen.getByText(/形の候補（2件）/)).toBeInTheDocument();
  expect(localStorage.getItem("qrp.fx-view.shapes.points")).toBe("3");
  expect(localStorage.getItem("qrp.fx-view.shapes.score")).toBe("0");
  expect(asked.filter(u => u.startsWith("shapes ")).length).toBe(reads);
  // Another k reads again and is kept on this device.
  // A k typed by hand stops the following, and is kept on this device; ticked again, it follows once more.
  fireEvent.change(screen.getByLabelText("山谷の左右の本数"), { target: { value: "13" } });
  await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).at(-1)).toContain('"k":13'));
  expect(localStorage.getItem("qrp.fx-view.shapes.k")).toBe("13");
  expect(screen.getByRole("checkbox", { name: "表示幅に合わせる" })).not.toBeChecked();
  fireEvent.click(screen.getByRole("checkbox", { name: "表示幅に合わせる" }));
  await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).at(-1)).toContain('"k":8'));
  expect(localStorage.getItem("qrp.fx-view.shapes.k")).toBe("auto");
  const before = asked.filter(u => u.startsWith("shapes ")).length;
  fireEvent.click(screen.getByRole("button", { name: "今の右端で読み直す" }));
  await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).length).toBe(before + 1));
});

it("draws the bars as candles or as boxes from the high to the low, the choice kept on this device for every chart", async () => {
  serve();
  render(<FxView />);
  const pick = await screen.findByLabelText("足の形");
  expect(pick).toHaveValue("candle");
  fireEvent.change(pick, { target: { value: "box" } });
  expect(screen.getByLabelText("足の形")).toHaveValue("box");
  expect(localStorage.getItem("qrp.fx-view.bars")).toBe("box");
  fireEvent.change(screen.getByLabelText("足の形"), { target: { value: "candle" } });
  expect(localStorage.getItem("qrp.fx-view.bars")).toBe("candle");
});

it("marks the bars the Service returns after the last minute taken in as live, without a quote (they read apart from the bars taken in)", async () => {
  liveBarsJoined = [end];
  try {
    serve();
    render(<FxView />);
    const key = (await screen.findByText("印の見方")).closest("details")!;
    expect(key.textContent).toContain("うっすら塗った所は、まだ取り込んでいない足");
  } finally { liveBarsJoined = []; }
});

it("pans by bars, so a gap without bars (the minutes missing while the Service was restarted) keeps the candles' count and width", async () => {
  // 8 hours of 1-minute bars up to the last minute taken in, with 40 minutes missing 2 hours before it.
  const last = end - 60_000;
  barTimes = Array.from({ length: 480 }, (_, i) => last - (479 - i) * 60_000).filter(t => t < last - 160 * 60_000 || t >= last - 120 * 60_000);
  try {
    serve();
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const count = () => Number(/（1分・(\d+)本/.exec(document.querySelector(".fx-view-readout")!.textContent!)![1]);
    await waitFor(() => expect(count()).toBeGreaterThan(100));
    // The first step leaves the latest bar's room on the right (its empty slots fill with bars); from there on, every step
    // keeps as many bars in view while the gap passes the left edge, and moves them on.
    fireEvent.keyDown(chart, { key: "ArrowLeft" });
    const counts: number[] = [], starts: string[] = [];
    for (let k = 0; k < 12; k++) {
      fireEvent.keyDown(chart, { key: "ArrowLeft" });
      counts.push(count()); starts.push(document.querySelector(".fx-view-readout")!.textContent!.split(" 〜")[0]);
    }
    expect(new Set(counts).size).toBe(1);
    expect(new Set(starts).size).toBe(12);
  } finally { barTimes = undefined; }
});

it("cuts the move into stretches by wider swing points: asks k_wide (about the bars in view ÷ 12), lists them newest first, and stops asking when turned off", async () => {
  const asked = serve();
  localStorage.setItem("qrp.fx-view.shapes", "on");
  render(<FxView />);
  const list = await screen.findByText(/区間 2つ（新しい順）/);
  const wide = asked.filter(u => u.startsWith("k_wide ")).map(u => Number(u.slice(7)));
  const k = JSON.parse(asked.find(u => u.startsWith("shapes "))!.slice(7)).k;
  expect(wide[0]).toBeGreaterThanOrEqual(k);
  const table = list.closest("details")!.querySelector("table")!;
  const rows = within(table).getAllByRole("row");
  // Newest first: the open one runs to now, and says only the run of the peaks and valleys.
  expect(rows[1].textContent).toContain("〜今");
  expect(rows[1].textContent).toContain("↔ そろわない");
  expect(rows[2].textContent).toContain("↗ 山谷とも切り上げ");
  expect(rows[2].textContent).toContain("+200.0 pips");
  expect(rows[2].textContent).toContain("0.50");
  const before = asked.filter(u => u.startsWith("k_wide ")).length;
  fireEvent.click(screen.getByLabelText(/区間で切る/));
  expect(localStorage.getItem("qrp.fx-view.shapes.segments")).toBe("off");
  await waitFor(() => expect(asked.filter(u => u.startsWith("k_wide ")).length).toBe(before + 1));
  expect(asked.filter(u => u.startsWith("k_wide ")).at(-1)).toBe("k_wide null");
  localStorage.removeItem("qrp.fx-view.shapes.segments");
});

it("reads the shapes again at the new right end once a move to the past stops", async () => {
  barTimes = Array.from({ length: 480 }, (_, i) => end - 60_000 - (479 - i) * 60_000);
  try {
  const asked = serve();
  localStorage.setItem("qrp.fx-view.shapes", "on");
  render(<FxView />);
  const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
  await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).length).toBe(1));
  const first = JSON.parse(asked.find(u => u.startsWith("shapes "))!.slice(7));
  fireEvent.keyDown(chart, { key: "ArrowLeft" });
  fireEvent.keyDown(chart, { key: "ArrowLeft" });
  // One read for the whole move, at its end, with the new right end.
  await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).length).toBe(2));
  const again = JSON.parse(asked.filter(u => u.startsWith("shapes ")).at(-1)!.slice(7));
  expect(again.to < first.to).toBe(true);
  await new Promise(r => setTimeout(r, 900));
  expect(asked.filter(u => u.startsWith("shapes ")).length).toBe(2);
  } finally { barTimes = undefined; }
});

it.each([
  // [the close at the window's right end, the close of the bars kept past it, what the summary says after the move]:
  // support < close < resistance, or none below / above; and what lies past the window changes nothing.
  [150, 152, /抵抗 150\.500/, /支持 149\.500/],
  [150, 50, /抵抗 150\.500/, /支持 149\.500/],
  [148, 152, /抵抗 150\.500/, /下に確定した谷なし/],
  [151.5, 152, /上に確定した山なし/, /支持 149\.500/],
])("works out support and resistance against the close at the right end of the window (%s, %s past it), not the last bar kept, after a move into the past", async (close, later, resistance, support) => {
  // 8 hours of 1-minute bars; the last 20 minutes close at `later`, the rest at `close`. The points: valleys 149 and 149.5, peaks 150.5
  // and 151 (shapesAnswer).
  barTimes = Array.from({ length: 480 }, (_, i) => end - 60_000 - (479 - i) * 60_000);
  barClose = x => x > end - 21 * 60_000 ? later : close;
  try {
    const asked = serve();
    localStorage.setItem("qrp.fx-view.shapes", "on");
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const text = () => screen.getByLabelText("系統ごとのまとめ").textContent ?? "";
    await waitFor(() => expect(text()).toContain("支持"));
    // Moved into the past, the bars up to `later` are still kept (to the right of the window): the close is that of the window's right end.
    const reads = asked.filter(u => u.startsWith("shapes ")).length;
    for (let k = 0; k < 12; k++) fireEvent.keyDown(chart, { key: "ArrowLeft" });
    await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).length).toBeGreaterThan(reads));
    const now = JSON.parse(asked.filter(u => u.startsWith("shapes ")).at(-1)!.slice(7));
    expect(Date.parse(now.to)).toBeLessThan(end - 21 * 60_000);
    await waitFor(() => expect(text()).toMatch(resistance));
    expect(text()).toMatch(support);
  } finally { barTimes = undefined; barClose = undefined; }
});

it("keeps the levels of the window the shapes were read for while the read of the next window is out: its points are not set against the new window's close", async () => {
  barTimes = Array.from({ length: 480 }, (_, i) => end - 60_000 - (479 - i) * 60_000);
  // Window A (at the latest bar) closes at 152 (no peak above it, support 149.5); window B (moved back) closes at 150 (resistance 150.5).
  barClose = x => x > end - 21 * 60_000 ? 152 : 150;
  try {
    const asked = serve();
    localStorage.setItem("qrp.fx-view.shapes", "on");
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const text = () => screen.getByLabelText("系統ごとのまとめ").textContent ?? "";
    await waitFor(() => expect(text()).toContain("上に確定した山なし"));
    expect(text()).toMatch(/支持 149\.500/);
    shapesDelay = 1500;
    const reads = asked.filter(u => u.startsWith("shapes ")).length;
    for (let k = 0; k < 12; k++) fireEvent.keyDown(chart, { key: "ArrowLeft" });
    await waitFor(() => expect(asked.filter(u => u.startsWith("shapes ")).length).toBeGreaterThan(reads));
    // B's read is out and A's shapes are still the ones held: A's levels, not A's points with B's close (which would give 抵抗 150.500).
    await new Promise(r => setTimeout(r, 300));
    expect(text()).toContain("上に確定した山なし");
    expect(text()).not.toMatch(/抵抗 150\.500/);
    // Its answer comes: B's points with B's close.
    await waitFor(() => expect(text()).toMatch(/抵抗 150\.500/), { timeout: 3000 });
  } finally { barTimes = undefined; barClose = undefined; shapesDelay = 0; }
});

it("keeps the frame 自動 picked while panning, so a weekend coming into the span does not flip it to a longer frame mid-swipe", async () => {
  // 1-minute bars: 3 hours up to the last minute, and 3 hours before a weekend of 60 hours without bars.
  const last = end - 60_000, gap = 60 * 3_600_000;
  barTimes = [...Array.from({ length: 180 }, (_, i) => last - gap - (359 - i) * 60_000), ...Array.from({ length: 180 }, (_, i) => last - (179 - i) * 60_000)];
  barsByRange = true;
  try {
    serve();
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const readout = () => document.querySelector(".fx-view-readout")!.textContent!;
    await waitFor(() => expect(readout()).toMatch(/（1分・\d+本/));
    for (let k = 0; k < 14; k++) { fireEvent.keyDown(chart, { key: "ArrowLeft" }); await new Promise(r => setTimeout(r, 200)); }
    // The span now holds the weekend (far longer in time than the 3 hours it began with), and is still drawn in 1-minute bars.
    expect(readout()).toMatch(/（1分・\d+本/);
    expect(screen.getByRole("img", { name: /1分のローソク足/ })).toBeInTheDocument();
  } finally { barTimes = undefined; barsByRange = false; }
});

it("reads the earlier bars ahead while a move into the past goes on, before it stops", async () => {
  barTimes = Array.from({ length: 3 * 1440 }, (_, i) => end - 60_000 - (3 * 1440 - 1 - i) * 60_000);
  barsByRange = true;
  try {
    const asked = serve();
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const reads = () => asked.filter(u => /\/m1\/\d+\/\d+$/.test(u) || u.includes("/m1/"));
    await waitFor(() => expect(reads().length).toBeGreaterThan(0));
    await new Promise(r => setTimeout(r, 300));
    const before = reads().length;
    // Steps closer together than the read on stopping waits (150 ms): only the read ahead can come during them.
    for (let k = 0; k < 12; k++) { fireEvent.keyDown(chart, { key: "ArrowLeft" }); await new Promise(r => setTimeout(r, 30)); }
    expect(reads().length).toBeGreaterThan(before);
  } finally { barTimes = undefined; barsByRange = false; }
});

it("moves by time past the bars read so far, so a held ← does not shrink the bars in view at their left end", async () => {
  barTimes = Array.from({ length: 3 * 1440 }, (_, i) => end - 60_000 - (3 * 1440 - 1 - i) * 60_000);
  barsByRange = true;
  try {
    serve();
    render(<FxView />);
    const chart = await screen.findByRole("img", { name: /1分のローソク足/ });
    const count = () => Number(/（1分・(\d+)本/.exec(document.querySelector(".fx-view-readout")!.textContent!)?.[1] ?? 0);
    await waitFor(() => expect(count()).toBeGreaterThan(150));
    // Held down: far more steps than the bars read before the earlier ones come.
    for (let k = 0; k < 60; k++) fireEvent.keyDown(chart, { key: "ArrowLeft" });
    await waitFor(() => expect(count()).toBeGreaterThan(150));
    await new Promise(r => setTimeout(r, 300));
    expect(count()).toBeGreaterThan(150);
  } finally { barTimes = undefined; barsByRange = false; }
});

it("a drag on the price labels stretches the prices shown around their middle (down widens, up narrows) and holds them", async () => {
  const { stretched } = await import("./FxView");
  const r = { lo: 150, hi: 151 };
  const wide = stretched(r, 100);
  expect((wide.lo + wide.hi) / 2).toBeCloseTo(150.5);
  expect(wide.hi - wide.lo).toBeCloseTo(Math.E);
  const narrow = stretched(r, -100);
  expect(narrow.hi - narrow.lo).toBeCloseTo(1 / Math.E);
  // A long drag is bounded (×e³ either way), so the axis never flips or vanishes.
  expect(stretched(r, -10_000).hi - stretched(r, -10_000).lo).toBeCloseTo(Math.exp(-3));
});

it("the main chart has the price labels to drag (the small charts do not)", async () => {
  serve();
  render(<FxView />);
  const axis = await screen.findByTestId("price-axis");
  expect(axis.title).toContain("ダブルクリックで自動に戻ります");
  expect(screen.queryByRole("button", { name: "縦を自動に戻す" })).toBeNull();
});

it("the spread pane's scale is log over a fixed 0.1〜50 pips: 1 pip sits a third of the way up whatever the bars hold, and the ends hold the rest", async () => {
  const { logY } = await import("./FxView");
  const { indicatorOf } = await import("./indicators");
  const d = indicatorOf("spread")!;
  expect(d.log).toBe(true);
  expect(d.range).toEqual([0.1, 50]);
  const y = logY(0.1, 50, 0, 100);
  expect(y(50)).toBeCloseTo(0);
  expect(y(0.1)).toBeCloseTo(100);
  expect(y(0)).toBeCloseTo(100);
  expect(y(500)).toBeCloseTo(0);
  // log(1/0.1) / log(50/0.1) of the height from the bottom.
  expect(100 - y(1)).toBeCloseTo(100 * Math.log(10) / Math.log(500));
});

it("draws a box as faint as its spread: the outline and the dividers keep the bar's faintness, the pale fill fainter still", async () => {
  const { drawBar } = await import("./FxView");
  const seen: [string, number][] = [];
  const g = { globalAlpha: 1, lineWidth: 1, strokeStyle: "", fillStyle: "",
    fillRect() { seen.push(["fill", this.globalAlpha]); }, strokeRect() { seen.push(["outline", this.globalAlpha]); },
    beginPath() {}, moveTo() {}, lineTo() {}, stroke() { seen.push(["dividers", this.globalAlpha]); } };
  g.globalAlpha = 0.4;
  drawBar(g as unknown as CanvasRenderingContext2D, "box", 10, v => v, 1, 3, 0, 2, 10, "#315c9b", true);
  expect(seen.map(([k]) => k)).toEqual(["fill", "outline", "dividers"]);
  expect(seen[0][1]).toBeCloseTo(0.4 * 0.14);
  expect(seen[1][1]).toBeCloseTo(0.4);
  expect(seen[2][1]).toBeCloseTo(0.4);
});

it("tells a small chart with no bar in the span so, also when its pair ends before the span and nothing is read", async () => {
  const eur = pairs[2] as { last: { t: number } }, was = eur.last.t;
  eur.last.t = end - 2 * DAY;
  try {
    serve();
    render(<FxView />);
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    const card = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
    await waitFor(() => expect(card.textContent).toContain("この範囲に足がありません"));
    expect(card.textContent).toContain("最後の足は");
  } finally { eur.last.t = was; }
});

it("shows one note in place of the list while no pair has bars, without the closing line or the source of the bars", async () => {
  const held = pairs.map(p => p.held);
  pairs.forEach(p => { p.held = null; });
  tickerClosed = end + DAY;
  try {
    serve();
    render(<FxView />);
    expect(await screen.findByText(/為替の足はまだありません/)).toBeInTheDocument();
    expect(screen.queryByRole("table", { name: "通貨ペア" })).toBeNull();
    expect(screen.queryByRole("group", { name: "並べ方" })).toBeNull();
    expect(screen.queryByText(/休場中/)).toBeNull();
    expect(screen.queryByText(/値はGMOコインの足です/)).toBeNull();
  } finally { pairs.forEach((p, i) => { p.held = held[i] as typeof p.held; }); tickerClosed = undefined; }
});

it("says the made-up bars are being made, not to connect a provider, while a synthetic install has no bars yet, and shows the list by itself once they are in", async () => {
  const held = pairs.map(p => p.held);
  pairs.forEach(p => { p.held = null; });
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    serve();
    render(<SyntheticContext.Provider value={true}><FxView /></SyntheticContext.Provider>);
    expect(await screen.findByText(/合成データの為替の足を作っています/)).toBeInTheDocument();
    expect(screen.queryByText(/gmo-fx をつなぎ/)).toBeNull();
    expect(screen.queryByRole("table", { name: "通貨ペア" })).toBeNull();
    pairs.forEach((p, i) => { p.held = held[i] as typeof p.held; });
    await act(async () => { await vi.advanceTimersByTimeAsync(3_500); });
    expect(await screen.findByRole("table", { name: "通貨ペア" })).toBeInTheDocument();
    expect(screen.queryByText(/合成データの為替の足を作っています/)).toBeNull();
  } finally { vi.useRealTimers(); pairs.forEach((p, i) => { p.held = held[i] as typeof p.held; }); }
});

it("stops the 3-second re-reading after a minute without bars, and says so, so a failed take-in is not asked for for ever", async () => {
  const held = pairs.map(p => p.held);
  pairs.forEach(p => { p.held = null; });
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let reads = 0;
    serve();
    const base = globalThis.fetch;
    vi.stubGlobal("fetch", ((input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input).includes("/api/fx/pairs")) reads += 1;
      return base(input, init);
    }) as typeof fetch);
    render(<SyntheticContext.Provider value={true}><FxView /></SyntheticContext.Provider>);
    expect(await screen.findByText(/合成データの為替の足を作っています/)).toBeInTheDocument();
    await act(async () => { await vi.advanceTimersByTimeAsync(61_000); });
    expect(await screen.findByText(/1分たっても、合成データの為替の足ができていません/)).toBeInTheDocument();
    expect(screen.queryByText(/合成データの為替の足を作っています/)).toBeNull();
    const after = reads;
    await act(async () => { await vi.advanceTimersByTimeAsync(20_000); });
    expect(reads).toBe(after);
  } finally { vi.unstubAllGlobals(); vi.useRealTimers(); pairs.forEach((p, i) => { p.held = held[i] as typeof p.held; }); }
});

it("does not draw the chart again and again while the live minutes are made into the last bar (a drawing sets a timing, which must not draw it again)", async () => {
  // 5-minute bars up to 4 minutes before `end` (the last bar runs on to a minute past it), and a live minute inside that bar: the last bar is drawn with it (merged).
  const last = end - 4 * 60_000;
  barTimes = Array.from({ length: 60 }, (_, i) => last - (59 - i) * 300_000);
  liveAnswer = pair => ({ pair, provider: "gmo-fx", as_of: end + 30_000, bars: [],
    last: { bid: 150.2, ask: 150.21, t: end + 30_000 },
    current: { t: end, bid: [150.2, 150.3, 150.1, 150.2], ask: [150.21, 150.31, 150.11, 150.21], gap: false } });
  let draws = 0;
  const g = new Proxy({}, { get: (_, name) => name === "clearRect" ? () => { draws++; } : () => ({}), set: () => true });
  vi.stubGlobal("devicePixelRatio", 1);
  const getContext = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => g) as unknown as typeof HTMLCanvasElement.prototype.getContext);
  try {
    serve();
    render(<FxView />);
    fireEvent.click(await screen.findByRole("button", { name: "5分" }));
    await waitFor(() => expect(draws).toBeGreaterThan(0));
    await new Promise(r => setTimeout(r, 300));
    const settled = draws;
    await new Promise(r => setTimeout(r, 500));
    // Quiet for half a second: nothing changed, so nothing is drawn (a loop drew hundreds of times a second).
    expect(draws - settled).toBeLessThan(5);
  } finally { getContext.mockRestore(); liveAnswer = undefined; barTimes = undefined; }
});

it("says when the signals were last judged, the bar reached and the calls since, or that the judgement has stopped", async () => {
  const { judgedText } = await import("./FxView");
  const t = Date.parse("2026-12-04T03:00:00Z");
  const w = { strategy: { id: "s47", version: 4 }, signal: true, since: t - 9 * 3_600_000, changed: 0, checked: t - 60_000, last_bar: t - 3_600_000, error: null,
    calls: [{ strategy: { id: "s31", version: 2 }, entry: true, side: "long" as const, decided: t - 20 * 3_600_000, filled: null, price: null, reason: null, recorded: 0 }], total_calls: 20 };
  expect(judgedText(w, t)).toBe("最後の判断 11:59（いまから1分、11:00 の足まで）・オンにしてからs47 版4 の合図 0件");
  expect(judgedText({ ...w, error: { code: "X", message: "足を読めません" } }, t)).toBe("判断が止まっています: 足を読めません（最後の判断 11:59（いまから1分、11:00 の足まで））");
  expect(judgedText({ ...w, checked: null, last_bar: null }, t)).toBe("まだ判断していません・オンにしてからs47 版4 の合図 0件");
});

it("takes a number typed for a line into its range and onto its steps", () => {
  expect(paramFrom("-5", 1, 999, 1)).toBe(1);
  expect(paramFrom("2000", 1, 999, 1)).toBe(999);
  expect(paramFrom("1.5", 1, 999, 1)).toBe(2);
  expect(paramFrom("2.3", 0.5, 5, 0.5)).toBe(2.5);
  expect(paramFrom("0.07", 0.05, 20, 0.05)).toBe(0.05);
  expect(paramFrom("abc", 1, 999, 1)).toBeUndefined();
  expect(paramFrom(" ", 1, 999, 1)).toBeUndefined();
});

it("binds a second Strategy beside the first, tells their calls apart and says when they hold opposite sides", async () => {
  const row = (id: string, side: "long" | "short", decided: number) => ({ strategy: { id, version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null,
    calls: [{ strategy: { id, version: 1 }, entry: true, side, decided, filled: decided, price: 150.1, reason: null, recorded: decided + 1000 }], total_calls: 1 });
  const asked = serve({ USD_JPY: [row("s50", "long", end - 3_600_000), row("s52", "short", end - 1_800_000)] });
  render(<FxView />);
  const bound = await screen.findByRole("table", { name: "このペアに結び付けているStrategy" });
  expect(within(bound).getAllByRole("row")).toHaveLength(3);
  expect(screen.getByText(/^このペアに結び付けているStrategy（2\/4本）/)).toBeInTheDocument();
  // The list: how many are on and whose the newest call is.
  expect(within(screen.getByRole("table", { name: "通貨ペア" })).getAllByRole("row")[1].textContent).toContain("2/2本オン売り建て");
  expect(within(screen.getByRole("table", { name: "通貨ペア" })).getAllByRole("row")[1].textContent).toContain("（s52）");
  expect(screen.getByText(/s50 が買い・s52 が売りで建てた状態です（逆向きが同時にあります/)).toBeInTheDocument();
  // Each Strategy's calls in a list of its own, named.
  expect(await screen.findByText(/^記録した合図 EMAの交差（s50 版1）・1件$/)).toBeInTheDocument();
  expect(await screen.findByText(/^記録した合図 形の売買（s52 版1）・1件$/)).toBeInTheDocument();
  // Unbinding one leaves the other.
  fireEvent.click(screen.getByRole("button", { name: "形の売買 を外す" }));
  await waitFor(() => expect(asked).toContain('bind PUT s52 {"human_confirmed":true,"version":null,"signal":false}'));
  await waitFor(() => expect(within(screen.getByRole("table", { name: "このペアに結び付けているStrategy" })).getAllByRole("row")).toHaveLength(2));
  // Binding another Strategy is beside the one bound, not in its place.
  fireEvent.change(screen.getByRole("combobox", { name: "Strategy" }), { target: { value: "s52" } });
  fireEvent.click(await screen.findByRole("button", { name: "形の売買 も結び付ける" }));
  await waitFor(() => expect(asked).toContain('bind PUT s52 {"human_confirmed":true,"version":1,"signal":false}'));
  expect(asked.filter(u => u.startsWith("bind PUT s50"))).toEqual([]);
});

it("says the pair's signals in the list for one or several Strategies bound", async () => {
  const { watchText, heldSides } = await import("./FxView");
  const w = (id: string, signal: boolean, calls: unknown[] = []) => ({ strategy: { id, version: 1 }, signal, since: null, changed: 0, checked: null, last_bar: null, error: null, calls, total_calls: calls.length }) as never;
  expect(watchText(undefined)).toBe("—");
  expect(watchText([w("s1", false)])).toBe("オフ");
  expect(watchText([w("s1", true)])).toBe("オン（まだなし）");
  expect(watchText([w("s1", false), w("s2", false)])).toBe("2本ともオフ");
  expect(watchText([w("s1", true), w("s2", false)])).toBe("1/2本オン（まだなし）");
  const exit = { strategy: { id: "s2", version: 1 }, entry: false, side: "long", decided: 5, filled: 5, price: 1, reason: "EXIT", recorded: 6 };
  expect(heldSides([w("s1", true, [{ ...exit, strategy: { id: "s1", version: 1 }, entry: true }]), w("s2", true, [exit])])).toEqual([{ id: "s1", side: "long" }]);
});

it("marks a binding 自動 at this machine, says when the rule has no stop, and holds its switches while marked", async () => {
  // The positions of the account are read (none the record does not have): the words of the mark are said with them known.
  positionsAnswer = { positions: [], balance: { cash: "0", available: "0", margin: null, margin_ratio: null }, limits: { size_unit: "1" }, as_of: end };
  const row = { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0, has_stop_loss: false, has_take_profit: false };
  const asked = serve({ USD_JPY: row });
  render(<FxView />);
  fireEvent.click(await screen.findByRole("button", { name: "EMAの交差 を自動にする" }));
  const dialog = await screen.findByRole("dialog", { name: "EMAの交差 を自動にする" });
  expect(within(dialog).getByText("この規則には損切りがありません。")).toBeInTheDocument();
  await waitFor(() => expect(within(dialog).getByLabelText("口座")).toHaveValue("a3"));
  fireEvent.change(within(dialog).getByLabelText("1回に建てる数量（通貨）"), { target: { value: "1000" } });
  fireEvent.change(within(dialog).getByLabelText("保険の損切り（pips、任意）"), { target: { value: "20" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "自動にする" }));
  await waitFor(() => expect(asked).toContain('mark s50 {"human_confirmed":true,"auto":{"account":"a3","size":"1000","cross_pips":"0.3","guard_stop_pips":"20"}}'));
  expect(await screen.findByText("自動（a3・1回 1,000通貨・今の値を越えて指値を置く幅 0.3pips・保険の損切り 20pips）")).toBeInTheDocument();
  // While marked, the signals, unbinding and the version are held (the Service refuses them).
  expect(screen.getByRole("button", { name: "EMAの交差 のシグナル" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "EMAの交差 を外す" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "版2に替える" })).toBeDisabled();
  expect(screen.getByText(/自動の印がある間は、シグナルのオフ・外す・版の差し替えはできません/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "EMAの交差 の自動の印を外す" }));
  await waitFor(() => expect(asked).toContain('mark s50 {"human_confirmed":true,"auto":null}'));
  await waitFor(() => expect(screen.getByRole("button", { name: "EMAの交差 のシグナル" })).toBeEnabled());
  positionsAnswer = undefined;
});

it("says under the bound Strategies that a position the record does not have is not closed by a signal, with a mark and without one, and says nothing of it when the record has every position", async () => {
  const row = { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0, has_stop_loss: false, has_take_profit: false };
  const held = (position: string, origin: string) => ({ position, pair: pairs[0].pair, side: "BUY", size: "1000", avg_price: "150.123", opened_at: end - DAY, unrealized_pnl: "120", unrealized_pips: "1.2", protect: null, origin });
  const answer = (...positions: unknown[]) => ({ positions, balance: { cash: "0", available: "0", margin: null, margin_ratio: null }, limits: { size_unit: "1" }, as_of: end });
  try {
    // The record has it: nothing said, and the usual words of a mark taken off.
    positionsAnswer = answer(held("p1", "qrp"));
    serve({ USD_JPY: row });
    const first = render(<FxView />);
    await screen.findByRole("table", { name: "このペアに結び付けているStrategy" });
    await waitFor(() => expect(document.querySelector("[data-outside]")).toBeNull());
    first.unmount();
    // Two positions the record does not have: said under the table, with no mark on the binding.
    positionsAnswer = answer(held("p1", "qrp"), held("p2", "outside"), held("p3", "outside"));
    serve({ USD_JPY: row });
    render(<FxView />);
    const note = await waitFor(() => { const n = document.querySelector("[data-outside]"); expect(n).not.toBeNull(); return n!; });
    expect(note.textContent).toBe("取引先に、QuantsDig の記録に無い建玉が2件あります（記録を作り直した後に残った物や、QuantsDig の外で建てた物）。合図が手じまいを言っても、これらは決済しません。取引先の画面で決済してください。");
    expect(note.getAttribute("data-outside")).toBe("2");
    cleanup();
    // The same with the mark on: the words of the mark say that a signal does not close them, before the usual words.
    serve({ USD_JPY: { ...row, auto: { account: "a3", size: "1000", cross_pips: "0.3", guard_stop_pips: null, marked_at: end - DAY } } });
    render(<FxView />);
    const marked = await screen.findByText(/自動の印がある間は、シグナルのオフ・外す・版の差し替えはできません/);
    await waitFor(() => expect(marked.textContent).toContain("QuantsDig の記録に無い建玉が2件あります。合図が手じまいを言っても、これらは決済しません。取引先の画面で決済してください。"));
    expect(marked.textContent).toContain("持っている建玉と待っている指値はすぐには消えず、合図が手じまいを言ったときに決済します");
    expect(document.querySelector("[data-outside]")).not.toBeNull();
  } finally { positionsAnswer = undefined; }
});

it("counts the positions the record does not have in the account the mark is for (not the screen's account), says it is not known when they cannot be read, and says nothing before they are read", async () => {
  const marked = (account: string) => ({ strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0, has_stop_loss: false, has_take_profit: false, auto: { account, size: "1000", cross_pips: "0.3", guard_stop_pips: null, marked_at: end - DAY } });
  const held = (position: string, origin: string) => ({ position, pair: pairs[0].pair, side: "BUY", size: "1000", avg_price: "150.123", opened_at: end - DAY, unrealized_pnl: "120", unrealized_pips: "1.2", protect: null, origin });
  const answer = (...positions: unknown[]) => ({ positions, balance: { cash: "0", available: "0", margin: null, margin_ratio: null }, limits: { size_unit: "1" }, as_of: end });
  const NOTE = /自動の印がある間は、シグナルのオフ・外す・版の差し替えはできません/;
  try {
    // The screen's account (a3) has none; the mark's account (a4) has one the record does not: it is said, with the usual words after it.
    positionsBy = { a3: answer(held("p1", "qrp")), a4: answer(held("p9", "outside")) };
    serve({ USD_JPY: marked("a4") });
    const first = render(<FxView />);
    const line = await waitFor(() => { const n = document.querySelector("[data-outside]"); expect(n).not.toBeNull(); return n!; });
    expect(line.getAttribute("data-outside")).toBe("1");
    expect(line.textContent).toContain("QuantsDig の記録に無い建玉が1件あります");
    expect((await screen.findByText(NOTE)).textContent).toContain("QuantsDig の記録に無い建玉が1件あります。");
    first.unmount();
    // The mark's account has one, the screen's account has not: the other way is not mixed in either.
    positionsBy = { a3: answer(held("p1", "outside")), a4: answer(held("p9", "qrp")) };
    serve({ USD_JPY: marked("a4") });
    const second = render(<FxView />);
    await screen.findByText(NOTE);
    await waitFor(() => expect(screen.getByText(NOTE).textContent).toContain("持っている建玉と待っている指値はすぐには消えず"));
    expect(document.querySelector("[data-outside]")).toBeNull();
    expect(screen.getByText(NOTE).textContent).not.toContain("記録に無い建玉");
    second.unmount();
    // The positions of the mark's account cannot be read (the Service refuses them): not known, and the usual words alone are not said as if it were known.
    positionsBy = { a3: "refuse" };
    serve({ USD_JPY: marked("a3") });
    const third = render(<FxView />);
    const unknown = await waitFor(() => { const n = document.querySelector("[data-outside]"); expect(n).not.toBeNull(); return n!; });
    expect(unknown.getAttribute("data-outside")).toBe("unknown");
    expect(unknown.textContent).toBe("取引先の建玉をまだ読めていないので、QuantsDig の記録に無い建玉があるかは分かりません。記録に無い建玉は、合図が手じまいを言っても決済しません。");
    expect((await screen.findByText(NOTE)).textContent).toContain("取引先の建玉をまだ読めていないので、記録に無い建玉があるかは分かりません。");
    third.unmount();
    // Two accounts marked on the pair: each line says which account it is about.
    positionsBy = { a3: answer(held("p1", "outside")), a4: answer(held("p9", "outside"), held("p8", "outside")) };
    serve({ USD_JPY: [marked("a3"), { ...marked("a4"), strategy: { id: "s52", version: 1 } }] });
    const fourth = render(<FxView />);
    await waitFor(() => expect(document.querySelectorAll("[data-outside]")).toHaveLength(2));
    expect(Array.from(document.querySelectorAll("[data-outside]")).map(n => n.textContent!.split("取引先に")[0])).toEqual(["GMO: ", "a4: "]);
    expect(Array.from(document.querySelectorAll("[data-outside]")).map(n => n.getAttribute("data-outside"))).toEqual(["1", "2"]);
    fourth.unmount();
    // Before they are read, nothing of it is said, and the words of the mark are not shown with the usual sentence alone.
    positionsBy = { a3: "wait" };
    serve({ USD_JPY: marked("a3") });
    render(<FxView />);
    await screen.findByRole("table", { name: "このペアに結び付けているStrategy" });
    await new Promise(r => setTimeout(r, 50));
    expect(screen.queryByText(NOTE)).toBeNull();
    expect(document.querySelector("[data-outside]")).toBeNull();
    // The tooltips of the switches say the same as the paragraph: not the usual sentence alone while it is not read yet.
    const title = screen.getByRole("button", { name: "EMAの交差 のシグナル" }).getAttribute("title") ?? "";
    expect(title).toContain("自動の印がある間は、シグナルのオフ・外す・版の差し替えはできません");
    expect(title).not.toContain("決済します");
  } finally { positionsBy = {}; positionsAnswer = undefined; }
});

it("puts the widths the trial's trades went against them beside the guard stop, as facts", async () => {
  const { adverseOf } = await import("./FxAutoMark");
  expect(adverseOf([])).toBeUndefined();
  const facts = adverseOf([-10, -20, -30, -40, -50, -60, -70, -80, -90, -100, -110, 2, null], 50)!;
  // A trade that never went against it counts as 0; one without the value is left out.
  expect(facts.n).toBe(12);
  expect(facts.most).toBe(110);
  expect(facts.half).toBe(55);
  expect(facts.tenth).toBeCloseTo(99);
  expect(facts.reached).toEqual({ count: 7, share: 7 / 12 });
  expect(adverseOf([-5], Number("x"))!.reached).toBeUndefined();

  const row = { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0, has_stop_loss: false, has_take_profit: false };
  const asked = serve({ USD_JPY: row });
  trialColumns = ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return", "pips", "best_pips", "best_bar", "worst_pips"];
  trialRows = [-12, -25, -8, -40].map((w, i) => [end - (i + 2) * DAY, "long", 150, end - (i + 1) * DAY, 150.1, "EXIT", 3, 0.001, 10, 15, 2, w]);
  try {
    render(<FxView />);
    fireEvent.click(await screen.findByRole("button", { name: "EMAの交差 を自動にする" }));
    const dialog = await screen.findByRole("dialog", { name: "EMAの交差 を自動にする" });
    const note = await within(dialog).findByLabelText("試算の取引が不利に動いた幅");
    expect(note).toHaveTextContent(/4件が、建ててから決済までに不利に動いた幅: いちばん大きい 40\.0pips・10件に1件は 35\.5pips 以上・半分は 18\.5pips 以上。/);
    expect(asked.some(a => a.startsWith('trial {"kind":"fx_trial","strategy":{"id":"s50","version":1},"asset":"gmo.fx.usdjpy.m1"'))).toBe(true);
    fireEvent.change(within(dialog).getByLabelText("保険の損切り（pips、任意）"), { target: { value: "20" } });
    expect(within(dialog).getByText("20pips 以上不利に動いた取引: 2件（50.0%）。")).toBeInTheDocument();
  } finally {
    trialRows = [];
    trialColumns = ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"];
  }
});

it("knows the screen of this machine by its host", async () => {
  const { onThisMachine } = await import("./FxAutoMark");
  expect(onThisMachine("127.0.0.1")).toBe(true);
  expect(onThisMachine("localhost")).toBe(true);
  expect(onThisMachine("mac.tail1234.ts.net")).toBe(false);
  expect(onThisMachine("192.168.1.5")).toBe(false);
});

it("says a small chart's middle and 前日比 as its row in the list says them, also while closed (EUR/GBP)", async () => {
  tickerClosed = Date.UTC(2026, 10, 29, 22, 0);
  liveAnswer = pair => ({ pair, provider: "gmo-fx", bars: [], last: pair === "EUR_USD" ? { bid: 1.0701, ask: 1.0703, t: end + 60_000 } : null, current: null });
  try {
    serve();
    render(<FxView />);
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    const card = await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
    await waitFor(() => expect(card.textContent).toContain("1.07020"));
  } finally { tickerClosed = undefined; liveAnswer = undefined; }
});

it("reads a small chart's bars up to its live minutes when its bars taken in stop days before (EUR/GBP's empty frame)", async () => {
  // Closed; both pairs have live minutes three days after the bars taken in (EUR/GBP: not among the pairs taken in, its live minutes go on).
  // While closed the live rates come without the minutes (the Service's answer on 12-06): the list's live_to says where they end.
  const late = end + 3 * DAY;
  tickerClosed = Date.UTC(2026, 10, 29, 22, 0);
  liveAnswer = pair => ({ pair, provider: "gmo-fx", bars: [], last: { bid: 1, ask: 1, t: late + DAY }, current: null });
  for (const row of pairs) if (row.held) Object.assign(row, { live_to: late });
  try {
    const asked = serve();
    render(<FxView />);
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    await screen.findByRole("region", { name: "EUR/USD の小さいチャート" });
    // Its read reaches the live minutes (before, it stopped at the last bar taken in and the span shown, after it, read nothing).
    await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/EUR_USD/") && Number(u.split("/")[7]) > end + 2 * DAY)).toBe(true));
  } finally { tickerClosed = undefined; liveAnswer = undefined; for (const row of pairs) delete (row as { live_to?: number }).live_to; }
});

it("says where the candles drawn between two x are, wicks included, and nothing where none is", async () => {
  const { barsUnder } = await import("./FxView");
  // Bars 0..3 at 10 px a step: centres 5, 15, 25, 35; highs and lows, read on y = -v.
  const ohlc = [[1, 1, 1, 1], [3, 5, 4, 9], [0, 2, 1, -1], [1, 1, 1, 1]];
  expect(barsUnder(ohlc, 0, 4, 10, 12, 28, v => -v)).toEqual({ t: -5, b: -1 });
  // Past the last bar drawn: none.
  expect(barsUnder(ohlc, 0, 3, 10, 31, 60, v => -v)).toBeUndefined();
});

/** ユーザー 2026-12-08: the positions held on the chart (a dot, a line and a badge), and why their price sits off the bars of the side drawn. */
it("tells the positions held on the chart in the key, with the side they were filled at and the side the bars are of", async () => {
  positionsAnswer = { positions: [{ position: "p1", pair: pairs[0].pair, side: "BUY", size: "1000", avg_price: "150.123", opened_at: end - DAY, unrealized_pnl: "120", unrealized_pips: "1.2", protect: null, origin: "qrp" }],
    balance: { cash: "0", available: "0", margin: null, margin_ratio: null }, limits: { size_unit: "1" }, as_of: end };
  try {
    serve();
    render(<FxView />);
    const key = (await screen.findByText("印の見方")).closest("details")!;
    await waitFor(() => expect(key.textContent).toContain("今の建玉です。"));
    expect(key.textContent).toContain("買いは ASK、売りは BID で約定します");
    expect(key.textContent).toContain("このチャートは中値（BID と ASK の真ん中）の足なので、建値は足からスプレッドの半分ほどずれて見えます");
  } finally { positionsAnswer = undefined; }
});

it("answers the AI's change of frame once the new frame's bars are read, not with the bars drawn before", async () => {
  resetScreenBridge();
  const asked = serve();
  barsDelay = { h1: 400 };
  try {
    render(<FxView />);
    await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/m1/"))).toBe(true));
    await screen.findByText(/最後の1分足 /);
    const answer = await runScreenAction({ ticket: "t", action: "set_frame", args: { frame: "h1" } }, () => "/fx") as { screen: { view: Record<string, unknown> } };
    expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/h1/"))).toBe(true);
    expect(answer.screen.view).toMatchObject({ frame: "h1", bars_frame: "h1" });
    expect(answer.screen.view.action_running).toBeUndefined();
  } finally { barsDelay = {}; }
});


it("answers the AI's change of frame with the Strategy laid over and its calls, once they are read", async () => {
  resetScreenBridge();
  serve({ USD_JPY: { strategy: { id: "s50", version: 2 }, signal: true, since: end, changed: end, checked: end, last_bar: null, error: null, calls: [], total_calls: 0 } });
  strategiesDelay = 600;
  try {
    render(<FxView />);
    await screen.findByText(/最後の1分足 /);
    // Asked at once, before the Strategies and the trial are read: the answer waits for them.
    const answer = await runScreenAction({ ticket: "t", action: "set_frame", args: { frame: "h1" } }, () => "/fx") as { screen: { view: Record<string, unknown> } };
    expect(answer.screen.view).toMatchObject({ bars_frame: "h1", strategy: { id: "s50", version: 2, bound: true }, calls: [{ strategy: { id: "s50", version: 2 } }], trial: { label: "直近1年" } });
  } finally { strategiesDelay = 0; }
});

it("does not take the Strategies for read before the screen has drawn them (an answer to the AI would say that no Strategy is laid over, and its trial would be missing)", async () => {
  resetScreenBridge();
  serve({ USD_JPY: { strategy: { id: "s50", version: 2 }, signal: true, since: end, changed: end, checked: end, last_bar: null, error: null, calls: [], total_calls: 0 } });
  // The list is held until the test lets it go, so that the moment between its answer and the screen's render is not left to timers.
  let release!: (list: Awaited<ReturnType<typeof strategyApi.list>>) => void;
  const held = new Promise<Awaited<ReturnType<typeof strategyApi.list>>>(done => { release = done; });
  vi.spyOn(strategyApi, "list").mockReturnValue(held);
  render(<FxView />);
  await screen.findByText(/最後の1分足 /);
  const settled = screenHandle()!.actions!.find(a => a.name === "set_frame")!.settled!;
  expect(settled()).toBe(false);
  const list = await (await fetch("/api/strategies")).json() as Awaited<ReturnType<typeof strategyApi.list>>;
  const env = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  const was = env.IS_REACT_ACT_ENVIRONMENT;
  env.IS_REACT_ACT_ENVIRONMENT = false;
  try {
    // The list has answered (the screen's own callback ran first) and React has not drawn it yet: not settled.
    release(list);
    await held;
    expect(settled()).toBe(false);
  } finally { env.IS_REACT_ACT_ENVIRONMENT = was; }
  await waitFor(() => expect(settled()).toBe(true), { timeout: 5000 });
  // Settled means the Strategy is laid over and its trial is there.
  const view = screenHandle()!.view;
  expect(typeof view === "function" ? view() : view).toMatchObject({ strategy: { id: "s50" }, trial: { label: "直近1年" } });
});

it("does not take \"no Strategy is bound\" for known before the bound Strategies were asked for (the answer to the AI would have no Strategy and no calls)", async () => {
  resetScreenBridge();
  localStorage.clear();
  serve({ USD_JPY: { strategy: { id: "s50", version: 2 }, signal: true, since: end, changed: end, checked: end, last_bar: null, error: null, calls: [], total_calls: 0 } });
  // The bound Strategies are held until the test lets them go; the list of Strategies answers at once.
  type Watched = Awaited<ReturnType<typeof fxViewApi.watch>>;
  let release!: (w: Watched) => void;
  const held = new Promise<Watched>(done => { release = done; });
  vi.spyOn(fxViewApi, "watch").mockReturnValue(held);
  render(<FxView />);
  await screen.findByText(/最後の1分足 /);
  const settled = screenHandle()!.actions!.find(a => a.name === "set_frame")!.settled!;
  // The Strategies are read and nothing is known of what is bound: not settled, however long the bars and the list took.
  await new Promise(done => setTimeout(done, 300));
  expect(settled()).toBe(false);
  const watched = await (await fetch("/api/fx/watch")).json() as Watched;
  const env = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  const was = env.IS_REACT_ACT_ENVIRONMENT;
  env.IS_REACT_ACT_ENVIRONMENT = false;
  try {
    release(watched);
    await held;
    expect(settled()).toBe(false);
  } finally { env.IS_REACT_ACT_ENVIRONMENT = was; }
  await waitFor(() => expect(settled()).toBe(true), { timeout: 5000 });
  const view = screenHandle()!.view;
  expect(typeof view === "function" ? view() : view).toMatchObject({ strategy: { id: "s50", bound: true }, calls: [{ strategy: { id: "s50" } }], trial: { label: "直近1年" } });
});

it("ends the wait after \"no Strategy\" was chosen on a pair that has a binding (on the screen or by the AI), and on a pair opened after it", async () => {
  resetScreenBridge();
  localStorage.clear();
  serve({ USD_JPY: { strategy: { id: "s50", version: 2 }, signal: true, since: end, changed: end, checked: end, last_bar: null, error: null, calls: [], total_calls: 0 } });
  render(<FxView />);
  await screen.findByText(/最後の1分足 /);
  const pick = await screen.findByLabelText("Strategy") as HTMLSelectElement;
  await waitFor(() => expect(pick.value).toBe("s50"));
  // The AI takes the Strategy off: the screen shows none, and a change of frame after it is answered at once (not at the limit of the wait), with no trial.
  const off = await runScreenAction({ ticket: "t1", action: "overlay_trial", args: { strategy: "" } }, () => "/fx", 4000) as { screen?: { view: Record<string, unknown> } };
  expect(off.screen?.view.action_running).toBeUndefined();
  await waitFor(() => expect(pick.value).toBe(""));
  const started = Date.now();
  const framed = await runScreenAction({ ticket: "t2", action: "set_frame", args: { frame: "h1" } }, () => "/fx", 4000) as { screen: { view: Record<string, unknown> } };
  expect(Date.now() - started).toBeLessThan(3500);
  expect(framed.screen.view.action_running).toBeUndefined();
  expect(framed.screen.view).toMatchObject({ bars_frame: "h1", trial: null });
  // The same by hand: chosen again, then off with the select.
  fireEvent.change(pick, { target: { value: "s50" } });
  await waitFor(() => expect(pick.value).toBe("s50"));
  fireEvent.change(pick, { target: { value: "" } });
  const again = await runScreenAction({ ticket: "t3", action: "set_frame", args: { frame: "m15" } }, () => "/fx", 4000) as { screen: { view: Record<string, unknown> } };
  expect(again.screen.view.action_running).toBeUndefined();
  // A pair opened after it (another pair, and back to the bound one) is a new screen of the chart: the first bound Strategy is put in again and the wait ends with its trial.
  const table = screen.getByRole("table", { name: "通貨ペア" });
  fireEvent.click(within(table).getByRole("button", { name: "EUR/JPY" }));
  expect(await screen.findByText(/EUR\/JPY の足はまだありません/)).toBeInTheDocument();
  fireEvent.click(within(table).getByRole("button", { name: "USD/JPY" }));
  await screen.findByText(/最後の1分足 /);
  const back = await runScreenAction({ ticket: "t4", action: "set_frame", args: { frame: "h1" } }, () => "/fx", 8000) as { screen: { view: Record<string, unknown> } };
  expect(back.screen.view.action_running).toBeUndefined();
  expect(back.screen.view).toMatchObject({ strategy: { id: "s50", bound: true }, trial: { label: "直近1年" } });
});

it("ends the wait when the bound Strategies cannot be read (nothing is known of them, and the screen says so by having none)", async () => {
  resetScreenBridge();
  localStorage.clear();
  serve();
  vi.spyOn(fxViewApi, "watch").mockRejectedValue(new Error("down"));
  render(<FxView />);
  await screen.findByText(/最後の1分足 /);
  const settled = screenHandle()!.actions!.find(a => a.name === "set_frame")!.settled!;
  await waitFor(() => expect(settled()).toBe(true), { timeout: 5000 });
});

it("offers bars of seconds over the rates written down, reads them from the ticks API and says they are not the venue's", async () => {
  ticksHeld = { first: end - 2 * 3_600_000, last: end - 1_000 };
  // Minute bars in the last hour, so a minute frame picked after the seconds has bars to draw there.
  barTimes = [end - 50 * 60_000, end - 20 * 60_000, end - 2 * 60_000];
  const asked = serve();
  render(<FxView />);
  const five = await screen.findByRole("button", { name: /^5秒足/ });
  // The chart still opens on 1-minute bars: seconds only by hand or zoomed in under an hour.
  expect(screen.getByRole("button", { name: /自動（1分）/ })).toBeInTheDocument();
  expect(screen.queryByText(fxSecondBarsNote())).toBeNull();
  expect(screen.getByText(/この機械が書き留めたレートは/)).toBeInTheDocument();
  fireEvent.click(five);
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/ticks/bars/USD_JPY/5/"))).toBe(true));
  const note = await screen.findByText(fxSecondBarsNote());
  expect(note).toBeInTheDocument();
  // Under the chart: over it, the note moved the chart down when a zoom reached the seconds.
  const chart = (await screen.findAllByRole("img", { name: /ローソク足/ })).find(c => c.tabIndex === 0)!;
  expect(chart.compareDocumentPosition(note) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  // Back to a minute frame: the minute bars, and the note goes.
  fireEvent.click(within(screen.getByRole("group", { name: "足の長さ" })).getByRole("button", { name: "1分" }));
  await waitFor(() => expect(screen.queryByText(fxSecondBarsNote())).toBeNull());
  barTimes = undefined;
});

it("lets the AI pick a frame of seconds only while the pair's rates are written down", async () => {
  resetScreenBridge();
  ticksHeld = { first: end - 2 * 3_600_000, last: end - 1_000 };
  barTimes = [end - 50 * 60_000, end - 20 * 60_000, end - 2 * 60_000];
  const asked = serve();
  try {
    render(<FxView />);
    await screen.findByRole("button", { name: /^5秒足/ });
    const answer = await runScreenAction({ ticket: "t", action: "set_frame", args: { frame: "s5" } }, () => "/fx") as { screen: { view: Record<string, unknown> } };
    expect(asked.some(u => u.startsWith("/api/fx/ticks/bars/USD_JPY/5/"))).toBe(true);
    expect(answer.screen.view).toMatchObject({ frame: "s5" });
  } finally { barTimes = undefined; }
});

it("refuses a frame of seconds to the AI without rates written down", async () => {
  resetScreenBridge();
  serve();
  render(<FxView />);
  await screen.findByRole("button", { name: "自動（1分）" });
  expect(await runScreenAction({ ticket: "t", action: "set_frame", args: { frame: "s5" } }, () => "/fx")).toMatchObject({ error: expect.stringMatching(/frame/) });
});

it("offers no bars of seconds without rates written down", async () => {
  serve();
  render(<FxView />);
  await screen.findByRole("button", { name: "自動（1分）" });
  expect(screen.queryByRole("button", { name: /秒足/ })).toBeNull();
});

it("says the bars are synthetic and offers no order while the screens read the install's synthetic data", async () => {
  serve();
  render(<SyntheticContext.Provider value={true}><FxView /></SyntheticContext.Provider>);
  expect(await screen.findByText(/値は合成データの足です（作った値で、実在の相場ではありません）/)).toBeInTheDocument();
  expect(await screen.findByText("合成データの間は注文できません（足が作った値のため）。")).toBeInTheDocument();
  expect(screen.queryByText(/値はGMOコインの足です/)).toBeNull();
});

it("zooming out with the latest bar in view keeps it at the right edge, also past the widest span, and never begins before the first bar", () => {
  const H = 3_600_000, first = 0, end = 1_000 * H, pad = 26 * H;
  const b = { end, first, widest: (end - first) * 1.1 + pad, minSpan: 30 * 60_000, pad };
  let span = { from: end - 100 * H, to: end + pad };
  const seen: { from: number; to: number }[] = [];
  for (let i = 0; i < 30; i++) { span = zoomAtLatest(span, Math.exp(0.5), b); seen.push(span); }
  for (const s of seen) {
    expect(s.from).toBeGreaterThanOrEqual(first);
    expect(s.to).toBeGreaterThan(end);
    // The room on the right stays a part of the span (it grew without end, leaving most of the chart empty).
    expect(s.to - end).toBeLessThanOrEqual((s.to - s.from) * 0.3 + 1);
  }
  // At the widest the span stops moving: from the first bar, the latest still in view (it slid into the past a step at a time).
  expect(seen.at(-1)).toEqual(seen.at(-2));
  expect(seen.at(-1)!.from).toBe(first);
});

it("a span cut to the widest keeps its middle away from the latest bar, and does not reach before the first bar", () => {
  const b = { end: 1_000, first: 100, widest: 400, minSpan: 10, pad: 10 };
  expect(clampSpan(200, 800, b)).toEqual({ from: 300, to: 700 });
  expect(clampSpan(0, 300, b)).toEqual({ from: 100, to: 400 });
});

it("the right end of bars of seconds is the bar the time now is in, not past the end of the minute being made", () => {
  const end = 120_000;
  expect(secondsEnd(end, 1_000, 61_400)).toBe(62_000);
  expect(secondsEnd(end, 5_000, 61_400)).toBe(65_000);
  expect(secondsEnd(end, 1_000, 130_000)).toBe(end);
  expect(secondsEnd(end, 1_000, undefined)).toBe(end);
});

it("offers the made-up pair's bars of seconds from the rates written down under its place (after that change, 2026-12-20: it was decided to add them)", async () => {
  const made = { pair: "XTS_JPY", pip_size: 0.01, synthetic: true, shown_as: "DIG/JPY", held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 100, ask: 100.02 } };
  pairs.push(made as unknown as typeof pairs[number]);
  ticksHeld = { first: end - 2 * 3_600_000, last: end - 1_000 };
  try {
    const asked = serve();
    render(<FxView />);
    const table = await screen.findByRole("table", { name: "通貨ペア" });
    fireEvent.click(within(within(table).getAllByRole("row").find(r => r.textContent?.startsWith("DIG/JPY"))!).getByRole("button", { name: "DIG/JPY" }));
    const chart = await screen.findByRole("region", { name: "DIG/JPY のチャート" });
    await waitFor(() => expect(asked).toContain("/api/fx/ticks/held/XTS_JPY"));
    fireEvent.click(await within(chart).findByRole("button", { name: /^5秒足/ }));
    await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/ticks/bars/XTS_JPY/5/"))).toBe(true));
  } finally { pairs.pop(); }
});

it("offers a Strategy that names the made-up pair on DIG/JPY's chart, and not on a real pair's", async () => {
  const made = { pair: "XTS_JPY", pip_size: 0.01, synthetic: true, shown_as: "DIG/JPY", held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 100, ask: 100.02 } };
  pairs.push(made as unknown as typeof pairs[number]);
  try {
    serve();
    render(<FxView />);
    const table = await screen.findByRole("table", { name: "通貨ペア" });
    const open = (name: string) => fireEvent.click(within(within(table).getAllByRole("row").find(r => r.textContent?.startsWith(name))!).getByRole("button", { name }));
    open("DIG/JPY");
    const pick = await screen.findByRole("combobox", { name: "Strategy" });
    await within(pick).findByRole("option", { name: /DIGの名指し/ });
    open("EUR/USD");
    await screen.findByRole("region", { name: "EUR/USD のチャート" });
    await within(await screen.findByRole("combobox", { name: "Strategy" })).findByRole("option", { name: /ユーロドル/ });
    expect(within(screen.getByRole("combobox", { name: "Strategy" })).queryByRole("option", { name: /DIGの名指し/ })).toBeNull();
  } finally { pairs.pop(); }
});

it("does not call the made-up pair's bars GMO Coin's: the line of the source names the pair beside the real ones", async () => {
  const made = { pair: "XTS_JPY", pip_size: 0.01, synthetic: true, shown_as: "DIG/JPY", held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 100, ask: 100.02 } };
  pairs.push(made as unknown as typeof pairs[number]);
  try {
    serve();
    render(<FxView />);
    expect(await screen.findByText(/値は、実在のペアはGMOコインの足、DIG\/JPY は合成データの足です（作った値で、実在の相場ではありません）/)).toBeInTheDocument();
    expect(screen.queryByText(/値はGMOコインの足です/)).toBeNull();
  } finally { pairs.pop(); }
});

it("lists the made-up pair under its own name marked 合成, runs it while the market is closed, takes a pair's Strategy bound with its signal, and trades on its made-up account alone, marked 合成", async () => {
  tickerClosed = Date.UTC(2026, 10, 29, 22, 0);
  const made = { pair: "XTS_JPY", pip_size: 0.01, synthetic: true, shown_as: "DIG/JPY", held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 100, ask: 100.02 } };
  pairs.push(made as unknown as typeof pairs[number]);
  try {
    const asked = serve({ XTS_JPY: { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0 } },
      [{ pair: "EUR_USD", bid: 1.0812, ask: 1.0813, t: end + 60_000 }, { pair: "XTS_JPY", bid: 101.5, ask: 101.52, t: end + 60_000, synthetic: true } as never]);
    render(<FxView />);
    expect(await screen.findByText(/^休場中（11\/30\(月\) 7:00 から）。DIG\/JPY（架空）は動いています。/)).toBeInTheDocument();
    // While closed, the made-up pair's rate is still its quote (the real pairs' last rates are not taken).
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    const card = await screen.findByRole("region", { name: "DIG/JPY の小さいチャート" });
    await waitFor(() => expect(card.textContent).toContain("101.51"));
    expect(screen.getByRole("region", { name: "EUR/USD の小さいチャート" }).textContent).not.toContain("1.08125");
    fireEvent.click(screen.getByRole("button", { name: "一覧と1枚" }));
    const table = await screen.findByRole("table", { name: "通貨ペア" });
    const row = within(table).getAllByRole("row").find(r => r.textContent?.startsWith("DIG/JPY"))!;
    expect(row).toHaveTextContent("DIG/JPY合成");
    fireEvent.click(within(row).getByRole("button", { name: "DIG/JPY" }));
    const chart = await screen.findByRole("region", { name: "DIG/JPY のチャート" });
    expect(chart).toHaveClass("synthetic-data");
    expect(within(chart).getAllByRole("note")[0]).toHaveTextContent("架空のペアです");
    // Its orders go to the made-up account (x1), said 合成（作りものの約定）.
    expect(within(chart).getAllByText("合成（作りものの約定）").length).toBeGreaterThan(0);
    await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/positions") && u.includes("x1"))).toBe(true));
    // A Strategy written for USD/JPY is bound to it, its signal on; the trial drawn runs over the made-up pair's own asset.
    expect(within(chart).getByRole("combobox", { name: "Strategy" })).toBeInTheDocument();
    expect(await within(chart).findByRole("button", { name: "EMAの交差 のシグナル" })).toHaveAttribute("aria-pressed", "true");
    expect(within(chart).getByRole("button", { name: "EMAの交差 を自動にする" })).toBeInTheDocument();
    await waitFor(() => expect(asked.find(u => u.startsWith("trial") && u.includes("synth.fx.xtsjpy.m1"))).toBeDefined());

  } finally { pairs.pop(); tickerClosed = undefined; }
});

it("shows no order buttons on the public demo, which refuses the orders (runtime.md 1.6.3)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  serve();
  setPublicDemo(true);
  try {
    render(<FxView />);
    expect(await screen.findByText("公開デモでは、注文と Strategy の結び付けはできません（試算は使えます）。")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "買い" })).toBeNull();
    expect(screen.queryByRole("button", { name: /結び付ける/ })).toBeNull();
    expect(screen.queryByRole("table", { name: "このペアに結び付けているStrategy" })).toBeNull();
  } finally { setPublicDemo(false); }
});

it("draws the bars at their place in the span: the part before the first bar is left empty on the left, not on the right", async () => {
  const { leadSlots } = await import("./FxView");
  const h = 3_600_000;
  // A span of 10 hours whose first 4 hours come before the first bar: 60 bars over the 6 hours held, 100 slots.
  expect(leadSlots(60, 100, 0, 4 * h, 6 * h)).toBe(40);
  // A span inside the bars: nothing before them.
  expect(leadSlots(60, 60, 0, 0, 10 * h)).toBe(0);
  // Never more than the slots the bars leave over (the room on the right stays the right's).
  expect(leadSlots(60, 80, 0, 4 * h, 6 * h)).toBe(20);
});

it("leaves the newest bars of seconds to the rates seen, read again once a minute, not on each width", async () => {
  const { leftToRates } = await import("./FxView");
  const have = { from: 0, to: 600_000, t: [598_000, 599_000] };
  // 1秒: the span moved on by 3 seconds, read 20 s ago: not read.
  expect(leftToRates("s1", have, 100_000, 603_000, 1_000, 21_000, 560_000)).toBe(true);
  // Read a minute ago or more, or never read up to the newest: read.
  expect(leftToRates("s1", have, 100_000, 603_000, 1_000, 61_000, 560_000)).toBe(false);
  expect(leftToRates("s1", have, 100_000, 603_000, undefined, 21_000, 560_000)).toBe(false);
  // More than 60 bars missing, or bars missing on the left: read.
  expect(leftToRates("s1", have, 100_000, 661_000, 1_000, 21_000, 560_000)).toBe(false);
  expect(leftToRates("s1", have, -1_000, 603_000, 1_000, 21_000, 560_000)).toBe(false);
  // The last bar kept has left the view (no bar to join the rates seen to): read.
  expect(leftToRates("s1", have, 100_000, 603_000, 1_000, 21_000, 599_001)).toBe(false);
  // Minute bars and longer: as before.
  expect(leftToRates("m1", have, 100_000, 603_000, 1_000, 21_000, 560_000)).toBe(false);
});

/** 2026-12-22 本番 /crypto read the shapes twice on opening; the currency chart (its end from the list and the quote) reads them once. */
it("reads the shapes once on opening with 形の候補 left on, the quote come", async () => {
  localStorage.setItem("qrp.fx-view.shapes", "on");
  const asked = serve({}, [{ pair: "USD_JPY", bid: 150.1, ask: 150.11, t: end + 30_000 }]);
  render(<FxView />);
  await waitFor(() => expect(asked.some(u => u.startsWith("shapes "))).toBe(true));
  await new Promise(r => setTimeout(r, 1000));
  expect(asked.filter(u => u.startsWith("shapes "))).toHaveLength(1);
});

/** 検証 2026-12-22: on the public demo the list held 14 real pairs without bars above the made-up one, and said the bars were GMO's. */
it("lists on the public demo the made-up pair first and only the pairs with bars, says its bars are made up, and has no column of signals", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  const made = { pair: "XTS_JPY", pip_size: 0.01, synthetic: true, shown_as: "DIG/JPY", held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 100, ask: 100.02 } };
  pairs.push(made as unknown as typeof pairs[number]);
  setPublicDemo(true);
  try {
    serve();
    render(<FxView />);
    const table = await screen.findByRole("table", { name: "通貨ペア" });
    const names = within(table).getAllByRole("row").slice(1).map(r => r.querySelector("button")?.textContent);
    expect(names).toEqual(["DIG/JPY", "USD/JPY", "EUR/USD"]);
    expect(within(table).queryByRole("columnheader", { name: "合図" })).toBeNull();
    expect(screen.getByText(/値は合成データの足です（作った値で、実在の相場ではありません）。/)).toBeInTheDocument();
    expect(screen.queryByText(/値はGMOコインの足です/)).toBeNull();
  } finally { setPublicDemo(false); pairs.pop(); }
});

it("reads in English: the list, the chart's tools, the Strategy laid over and the totals, with no key showing through and no Japanese", async () => {
  setLang("en");
  const asked = serve();
  const { container } = render(<FxView />);
  const table = await screen.findByRole("table", { name: "Currency pairs" });
  const rows = within(table).getAllByRole("row");
  expect(rows[1].textContent).toContain("USD/JPY150.124+32.3 pips0.2 pips");
  expect(rows[2].textContent).toContain("No bars yet");
  expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("FX");
  expect(screen.getByText(/^Bars of currency pairs, from 1-minute to daily bars\. Prices are GMO Coin bars\.$/)).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Auto (1m)" })).toHaveAttribute("aria-pressed", "true");
  expect(await screen.findByText(/Last 1-minute bar /)).toBeInTheDocument();
  const frames = within(screen.getByRole("group", { name: "Bar length" }));
  fireEvent.click(frames.getByRole("button", { name: "1h" }));
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/USD_JPY/h1/"))).toBe(true));
  expect(within(screen.getByRole("group", { name: "Range" })).getAllByRole("button").map(b => b.textContent)).toEqual(["1 day", "1 week", "1 month", "3 months", "1 year", "All"]);
  const pick = screen.getByRole("combobox", { name: "Strategy" });
  await within(pick).findByRole("option", { name: "EMAの交差 (5m)" });
  expect(within(pick).getAllByRole("option").map(o => o.textContent)).toEqual(["None", "EMAの交差 (5m)", "形の売買 (1h, all pairs)"]);
  fireEvent.change(pick, { target: { value: "s50" } });
  expect(await screen.findByText(/judged on 5m bars\): 12 trades in the last year\. New entries are judged on bars up to \d{4}-\d{2}-\d{2}; a trade that was entered is followed to its exit after that\. The marks are backtested with slippage/)).toBeInTheDocument();
  expect(screen.getByLabelText("Backtest totals").textContent).toBe("Last year: No closed tradesIn view: No closed trades(slippage 0; counted by entry time)");
  fireEvent.click(within(table).getByRole("button", { name: "EUR/JPY" }));
  expect(screen.getByText(/There are no bars for EUR\/JPY yet\./)).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  // What is shown of the screen is English apart from the Strategies' own names (written by the user).
  const shown = (container.textContent ?? "").replace(/EMAの交差|形の売買|ユーロドル|株/g, "");
  expect(shown).not.toMatch(/[\u3040-\u30ff\u3400-\u9fff]/);
});

it("reads in English with Strategies bound: the list's column, the bound table, the calls, the readout key and the opposite-sides line", async () => {
  setLang("en");
  const row = (id: string, side: "long" | "short", decided: number) => ({ strategy: { id, version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null,
    calls: [{ strategy: { id, version: 1 }, entry: true, side, decided, filled: decided, price: 150.1, reason: null, recorded: decided + 1000 }], total_calls: 1 });
  serve({ USD_JPY: [row("s50", "long", end - 3_600_000), row("s52", "short", end - 1_800_000)] });
  const { container } = render(<FxView />);
  const bound = await screen.findByRole("table", { name: "Strategies bound to this pair" });
  expect(within(bound).getAllByRole("row")).toHaveLength(3);
  expect(within(bound).getAllByRole("columnheader").map(h => h.textContent).slice(0, 4)).toEqual(["Strategy · version", "Signal", "Last call", "Orders"]);
  expect(screen.getByText(/^Strategies bound to this pair \(2\/4\)\. Each is judged and recorded separately\.$/)).toBeInTheDocument();
  const listRow = within(screen.getByRole("table", { name: "Currency pairs" })).getAllByRole("row")[1].textContent;
  expect(listRow).toContain("2/2on · Sell entry");
  expect(listRow).toContain("(s52)");
  expect(screen.getByText(/^By the calls, this pair is entered as: s50 is buy, s52 is sell \(opposite sides at once\./)).toBeInTheDocument();
  expect(await screen.findByText(/^Recorded calls EMAの交差 \(s50 v1\) · 1 calls$/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Unbind 形の売買" }));
  expect(screen.getByRole("button", { name: "Signal of EMAの交差" })).toHaveTextContent("On");
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("says the rates have stopped coming under the chart, not above it, so that the chart does not move when it appears", async () => {
  const lost = /^為替レートの更新が止まっています/;
  liveFails = true;
  try {
    serve();
    render(<FxView />);
    // One chart with the list: the note is in the chart's column, after the chart.
    const note = await screen.findByText(lost, undefined, { timeout: 12_000 });
    const chart = document.querySelector(".fx-view-chart")!;
    expect(chart.contains(note)).toBe(true);
    expect(chart.firstElementChild).not.toBe(note);
    // Laid out: the note follows the large chart and comes before the small ones.
    fireEvent.click(await screen.findByRole("button", { name: "並べる" }));
    const grid = await waitFor(() => { const g = document.querySelector(".fx-grid"); expect(g).not.toBeNull(); return g!; });
    const inGrid = await within(grid as HTMLElement).findByText(lost);
    expect(grid.firstElementChild).not.toBe(inGrid);
    expect(grid.querySelectorAll("p[role=status]").length).toBe(1);
    expect(document.querySelector(".fx-view-head")!.nextElementSibling).not.toBe(inGrid);
  } finally { liveFails = false; }
}, 30_000);

it("widens the span the small charts of 並べる read to an hour while the large chart draws bars of seconds, keeping the right end", () => {
  const to = 1_800_000_000_000;
  // Seconds drawn, a span of 3 minutes: an hour back from the same right end.
  expect(miniSpan(true, to - 3 * MINUTE, to)).toEqual({ from: to - MINI_LEAST, to });
  // A span already wider than an hour is kept as it is.
  expect(miniSpan(true, to - 5 * 60 * MINUTE, to)).toEqual({ from: to - 5 * 60 * MINUTE, to });
  // Not seconds: the large chart's own span.
  expect(miniSpan(false, to - 3 * MINUTE, to)).toEqual({ from: to - 3 * MINUTE, to });
});

it("keeps the line of the mark key's place once it has been shown, when nothing is drawn (the chart moved to the past), so the chart under it does not move", () => {
  const none = { live: false, trades: false, calls: false, shapes: false, top: false, pick: false };
  const { container, rerender } = render(<MarkKey {...none} />);
  // Never shown: no place is taken (a chart that never had marks has no gap above it).
  expect(container.firstChild).toBeNull();
  rerender(<MarkKey {...none} live />);
  expect(container.querySelector("details.fx-mark-key")).not.toBeNull();
  // Moved to the past: the details go, an empty line of the same place stays, and it is not announced.
  rerender(<MarkKey {...none} />);
  expect(container.querySelector("details")).toBeNull();
  expect(container.querySelector(".fx-mark-key-room")).toHaveAttribute("aria-hidden", "true");
  expect(container.textContent).toBe("");
  // Moved back: the key comes again in the same place.
  rerender(<MarkKey {...none} live />);
  expect(container.querySelector(".fx-mark-key-room")).toBeNull();
  expect(container.querySelector("details.fx-mark-key")).not.toBeNull();
});

it("brings an opened mark key back opened after the chart has been to the past", () => {
  const none = { live: false, trades: false, calls: false, shapes: false, top: false, pick: false };
  const { container, rerender } = render(<MarkKey {...none} live />);
  const details = () => container.querySelector("details") as HTMLDetailsElement;
  details().open = true;
  fireEvent(details(), new Event("toggle"));
  rerender(<MarkKey {...none} />);
  expect(container.querySelector("details")).toBeNull();
  rerender(<MarkKey {...none} live />);
  expect(details().open).toBe(true);
});

// An entry whose result is not known (design 2026-12-30-unsettled-screen): the note is in the binding's row, and a position the ledger does not hold is also said over the screen.
const markedS50 = { strategy: { id: "s50", version: 1 }, signal: true, since: end - DAY, changed: end - DAY, checked: end, last_bar: end - 300_000, error: null, calls: [], total_calls: 0, auto: { account: "a1", size: "100", cross_pips: "0.3", marked_at: end } };
const unsettledRow = (extra: Record<string, unknown>) => ({ plan_id: "p1", pair: "USD_JPY", strategy: { id: "s50", version: 1 }, stands: "UNSETTLED", step: { state: "UNKNOWN", sent_at: Date.now() - 4 * 60_000 }, ...extra });

it("says an entry with no known result in the binding's row, and over the screen when a position of the broker is in no line of the ledger", async () => {
  autoStanding = [unsettledRow({ held_unlisted: true, checked_at: Date.now() - 20_000 })];
  const asked = serve({ USD_JPY: markedS50 });
  render(<FxView />);
  const band = await screen.findByRole("alert");
  expect(band.textContent).toContain("取引先の画面で建玉を確かめてください");
  expect(band.textContent).toContain("USD/JPY");
  expect(asked).toContain("auto a1");
  const note = await waitFor(() => { const n = document.querySelector("tr.fx-unsettled-row"); expect(n).not.toBeNull(); return n!; });
  expect(note.textContent).toMatch(/規則の損切りと手じまいは出ません.*送ってから4分。\d{2}:\d{2}に確認。/);
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("EMAの交差（s50 版1）"));
});

it("says an entry with no known result in the row only, for 'none found' and 'not read yet', and nothing for an older Service", async () => {
  autoStanding = [unsettledRow({ held_unlisted: false, checked_at: Date.now() })];
  serve({ USD_JPY: markedS50 });
  const first = render(<FxView />);
  const note = await waitFor(() => { const n = document.querySelector("tr.fx-unsettled-row"); expect(n).not.toBeNull(); return n!; });
  expect(note.textContent).toContain("取引先に、その注文の約定かもしれない建玉は見つかっていません");
  expect(screen.queryByRole("alert")).toBeNull();
  first.unmount();
  autoStanding = [unsettledRow({ held_unlisted: null, checked_at: null })];
  serve({ USD_JPY: markedS50 });
  const second = render(<FxView />);
  await waitFor(() => expect(document.querySelector("tr.fx-unsettled-row")?.textContent).toContain("確認中です"));
  expect(screen.queryByRole("alert")).toBeNull();
  second.unmount();
  autoStanding = [unsettledRow({})];
  serve({ USD_JPY: markedS50 });
  render(<FxView />);
  await screen.findByRole("table", { name: "このペアに結び付けているStrategy" });
  expect(document.querySelector("tr.fx-unsettled-row")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

// A close whose result is not known, or that was stopped (`exit_unsettled`): in the binding's row, and over the screen with what is known of the stop.
const heldRow = (exit: unknown) => ({ plan_id: "p9", pair: "USD_JPY", strategy: { id: "s50", version: 1 }, stands: "HELD", exit_unsettled: exit });

it("says a close with no known result in the binding's row, and over the screen with what is known of the stop; a Service without the field says nothing", async () => {
  autoStanding = [heldRow({ kind: "CLOSE_UNKNOWN", since: Date.now() - 4 * 60_000, stop: "RESTING" })];
  serve({ USD_JPY: markedS50 });
  const first = render(<FxView />);
  await waitFor(() => expect(document.querySelector("tr.fx-unsettled-row")?.textContent).toBe("全自動の決済を送りましたが、結果を確かめられていません。決済が済んだとは限りません。新しい決済は送らず、確かめ続けます。送ってから4分。外した損切りは付け直しました。決済が済んでいた時は、その損切りの注文が取引先に残ることがあります。取引先の画面で、建玉と注文を確かめてください。"));
  expect((await screen.findByRole("alert")).textContent).toContain("外した損切りは付け直しました。");
  first.unmount();
  autoStanding = [heldRow({ kind: "CLOSE_UNKNOWN", since: Date.now() - 4 * 60_000, stop: "MISSING" })];
  serve({ USD_JPY: markedS50 });
  const second = render(<FxView />);
  const band = await screen.findByRole("alert");
  expect(band.textContent).toMatch(/^全自動の決済の結果を確かめられていません: USD\/JPY・.*s50 版1.*。外した損切りは付け直せていません。建玉が残っていれば、損切りの無い状態です。取引先の画面で、建玉と注文を確かめてください。$/);
  expect(document.querySelector("tr.fx-unsettled-row")?.textContent).toContain("外した損切りは付け直せていません。");
  second.unmount();
  autoStanding = [heldRow(null)];
  serve({ USD_JPY: markedS50 });
  render(<FxView />);
  await screen.findByRole("table", { name: "このペアに結び付けているStrategy" });
  expect(document.querySelector("tr.fx-unsettled-row")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("says the positions cannot be read in the row at once, and over the screen after 10 minutes", async () => {
  autoStanding = [unsettledRow({ held_unlisted: null, checked_at: null, positions_unread: true, unread_since: Date.now() - 3 * 60_000 })];
  serve({ USD_JPY: markedS50 });
  const first = render(<FxView />);
  await waitFor(() => expect(document.querySelector("tr.fx-unsettled-row")?.textContent).toContain("建玉を読めないので、この注文は結果が分からないまま残し、新しい新規を送らずに待っています（3分前から）"));
  expect(document.querySelector("tr.fx-unsettled-row")?.textContent).not.toContain("確認中です");
  expect(screen.queryByRole("alert")).toBeNull();
  first.unmount();
  autoStanding = [unsettledRow({ held_unlisted: null, checked_at: null, positions_unread: true, unread_since: Date.now() - 12 * 60_000 })];
  serve({ USD_JPY: markedS50 });
  render(<FxView />);
  expect((await screen.findByRole("alert")).textContent).toContain("建玉を10分以上読めていません");
});

it("writes the note and the line in English, and reads no account while no binding is marked", async () => {
  setLang("en");
  autoStanding = [unsettledRow({ held_unlisted: true, checked_at: Date.now() })];
  const asked = serve({ USD_JPY: { ...markedS50, auto: undefined } });
  render(<FxView />);
  await screen.findByRole("table", { name: "Strategies bound to this pair" });
  expect(asked.some(a => a.startsWith("auto "))).toBe(false);
  expect(document.querySelector("tr.fx-unsettled-row")).toBeNull();
  cleanup();
  const asked2 = serve({ USD_JPY: markedS50 });
  render(<FxView />);
  expect((await screen.findByRole("alert")).textContent).toContain("Check the position on the broker's own screen.");
  expect(asked2).toContain("auto a1");
  // The Strategy's own name (written by the person, Japanese here) is not the screen's words; it may or may not have been read yet.
  expect(screen.getByRole("alert").textContent!.replace("EMAの交差", "")).not.toMatch(/[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/);
});

/** 本番 2026-12-31 (並べる): the list of pairs failed once (a 500) and answered at its next reading, and the red warning stayed. */
it("clears the warning of a failed list of pairs when the next reading answers", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    serve();
    const base = globalThis.fetch;
    let reads = 0;
    vi.stubGlobal("fetch", ((input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input) === "/api/fx/pairs" && ++reads === 1) return Promise.resolve(new Response(JSON.stringify({ error: { code: "TEMP_DOWN", message: "一時の失敗" } }), { status: 500, headers: { "content-type": "application/json" } }));
      return base(input, init);
    }) as typeof fetch);
    render(<FxView />);
    expect((await screen.findAllByText(/一時の失敗/)).length).toBeGreaterThan(0);
    await act(async () => { await vi.advanceTimersByTimeAsync(61_000); });
    await vi.waitFor(() => expect(reads).toBeGreaterThan(1));
    await vi.waitFor(() => expect(screen.queryByText(/一時の失敗/)).toBeNull());
  } finally { vi.unstubAllGlobals(); vi.useRealTimers(); }
});
