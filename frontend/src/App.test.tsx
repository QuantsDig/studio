import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App, { publicDemoOpens } from "./App";
import type { Snapshot } from "./api";
import { NOT_ADVICE } from "./brand";
import { forgetShut } from "./shutFeatures";
import { setLang, t } from "./i18n";

afterEach(() => {
  forgetShut();
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
  localStorage.clear();
});

it("offers only the screens that exist and routes to the data settings", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 503 })));
  render(<App />);
  // On a first opening the menu is held unseen until the Service has answered (or could not be reached).
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent)).toEqual(["データ設定", "Strategy", "分析指標", "部品", "運用", "レポート", "為替", "口座", "前提とルール", "取説", "用語集", "この PC の速さ"]);
  expect(await screen.findByRole("heading", { name: "Quants Dig Studio" })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("link", { name: "データ設定" }));
  expect(location.pathname).toBe("/setup");
  // The keyboard focus moves to the new content, not back to <body>.
  expect(document.activeElement).toBe(document.getElementById("main-content"));
  expect(await screen.findByRole("alert")).toHaveTextContent("Serviceに接続できません");
});

it("folds the menu behind one button on a phone: it opens, and a choice or Escape folds it", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 503 })));
  render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  // The first draw of the menu comes before the screen settles (the Service's answer re-draws the page): wait for the settled page, so that
  // the button pressed is the one that stays (pressed on a loaded machine in between, the press went to a menu that was drawn anew).
  await screen.findByRole("heading", { name: "Quants Dig Studio" });
  const toggle = screen.getByRole("button", { name: "メニュー" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(toggle).toHaveAttribute("aria-controls", nav.id);
  fireEvent.click(toggle);
  expect(screen.getByRole("button", { name: "閉じる" })).toHaveAttribute("aria-expanded", "true");
  expect(nav.closest("header")).toHaveClass("nav-open");
  fireEvent.click(within(nav).getByRole("link", { name: "為替" }));
  expect(location.pathname).toBe("/fx");
  expect(nav.closest("header")).not.toHaveClass("nav-open");
  fireEvent.click(screen.getByRole("button", { name: "メニュー" }));
  fireEvent.keyDown(window, { key: "Escape" });
  expect(screen.getByRole("button", { name: "メニュー" })).toHaveAttribute("aria-expanded", "false");
});

it("shows Not Found for other paths", async () => {
  history.replaceState(null, "", "/trading");
  render(<App />);
  expect(await screen.findByRole("heading", { name: "このページはありません" })).toBeInTheDocument();
});

it("draws the menu as it was the last time before the Service answers, so the page does not move down when it does", async () => {
  // A first opening on real data, with no provider: the menu ends with 設定, without 為替 or 口座 (unlocks.ts).
  vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(url === "/api/providers" ? { providers: [] } : setupSnapshot()), { status: 200, headers: { "content-type": "application/json" } })));
  const first = render(<App />);
  const links = () => Array.from(screen.getByRole("navigation", { name: "メインナビゲーション" }).querySelectorAll("a")).map(a => a.textContent);
  await waitFor(() => expect(links()).toEqual(["Strategy", "分析指標", "部品", "運用", "レポート", "前提とルール", "取説", "用語集", "データ設定", "この PC の速さ"]));
  first.unmount();
  // The next opening, with a Service that has not answered yet: the same links from the start.
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
  render(<App />);
  expect(screen.getByRole("status")).toHaveTextContent("読み込んでいます");
  expect(links()).toEqual(["Strategy", "分析指標", "部品", "運用", "レポート", "前提とルール", "取説", "用語集", "データ設定", "この PC の速さ"]);
});

function setupSnapshot(fields: Partial<Snapshot> = {}, coverage: Snapshot["jquants"]["coverage"] = null): Snapshot {
  return {
    demo: false,
    jquants: {
      credential: "MISSING", rate_limit_per_minute: null, rate_limit_error: null, connection: null,
      daily: { enabled: false }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage,
    },
    boj: { connection: null, coverage: null },
    settings: null,
    tasks: [],
    ...fields,
  };
}

/** An approved provider of the FX market and a pair with bars kept: every screen the data opens is open (unlocks.ts). */
const FX_PROVIDER = { name: "gmo-fx", approval: "APPROVED", spec: { capabilities: ["account.balance", "orders.list"], markets: ["FX"] }, params: [], values: {}, connection: { state: "READY" } };
const HELD_PAIR = { pair: "USD_JPY", pip_size: 0.01, held: { first_day: 0, last_day: 1, days: 2 } };
function serveSetup(snapshot: Snapshot, { providers = [FX_PROVIDER], pairs = [HELD_PAIR] }: { providers?: unknown[]; pairs?: unknown[] } = {}) {
  const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/providers" ? json({ providers }) : url === "/api/fx/pairs" ? json({ pairs, max_bars: 0, elapsed_ms: 0 }) : json(snapshot)));
}

it("puts the data settings last on real data, first on the demo, and marks them while a provider needs a look", async () => {
  const { provider } = await import("./providerFixtures");
  const real = setupSnapshot({}, { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" });
  const providers = [provider({ connection: { state: "READY", since: "2026-11-21T01:00:00Z", layers: { "3": { up: false, needs_human: true } } } })];
  const serve = (snapshot: Snapshot) => vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(
    JSON.stringify(url === "/api/providers" ? { providers } : snapshot), { status: 200, headers: { "content-type": "application/json" } })));
  serve(real);
  const first = render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  await waitFor(() => expect(within(nav).getByRole("group", { name: "設定" })).toBeInTheDocument());
  expect(within(nav).queryByRole("group", { name: "はじめに" })).toBeNull();
  await waitFor(() => expect(within(nav).getByRole("link", { name: /^データ設定\s*要確認$/ })).toHaveAttribute("href", "/setup"));
  expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent).at(-2)).toBe("データ設定 要確認");
  first.unmount();
  serve({ ...real, demo: true });
  render(<App />);
  const demoNav = screen.getByRole("navigation", { name: "メインナビゲーション" });
  await screen.findByRole("note");
  expect(within(demoNav).getByRole("group", { name: "はじめに" })).toHaveTextContent("データ設定");
  // On the demo the data settings come first; 設定 holds only the speed of this PC.
  expect(within(demoNav).getByRole("group", { name: "設定" })).not.toHaveTextContent("データ設定");
});

it("points the home to the data settings until data is fetched and the Settings are saved", async () => {
  serveSetup(setupSnapshot());
  render(<App />);
  const notice = await screen.findByRole("region", { name: "はじめにデータ設定を" });
  expect(notice).toHaveTextContent("日足をまだ取得していません");
  expect(notice).toHaveTextContent("買う候補にする銘柄の条件（いくらまでの銘柄を候補にするか）をまだ決めていません");
  fireEvent.click(within(notice).getByRole("link", { name: "データ設定" }));
  expect(location.pathname).toBe("/setup");
});

it("says the daily bars are being fetched while the first fetch runs", async () => {
  serveSetup(setupSnapshot({
    settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true },
    tasks: [{ id: 1, source: "jquants", from: "2024-01-04", to: "2024-01-05", state: "RUNNING", origin: "CONFIRM",
      progress: { done: 0, total: 2 }, cancel_requested: false, queued_at: "2024-01-05T10:00:00Z" }],
  }));
  render(<App />);
  const notice = await screen.findByRole("region", { name: "はじめにデータ設定を" });
  expect(notice).toHaveTextContent("日足を取得中です");
  expect(notice).not.toHaveTextContent("未設定");
});

it("shows no setup notice once the setup is complete", async () => {
  const snapshot = setupSnapshot(
    { settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true } },
    { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" },
  );
  serveSetup(snapshot);
  render(<App />);
  await waitFor(() => expect(fetch).toHaveBeenCalled());
  // The entrances stay hidden until the setup answers (HomePage's `ready`), and a hidden list is not found by role: wait for the link, then look for the notice.
  expect(await screen.findByRole("link", { name: "Strategyの一覧" })).toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "はじめにデータ設定を" })).not.toBeInTheDocument();
});

function serveHome(snapshot: Snapshot, strategies: number, others: { operations?: number; practices?: number; accounts?: number } = {}) {
  const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
  const rows = (n: number | undefined) => n === undefined ? undefined : Array.from({ length: n }, () => ({}));
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    const u = String(url);
    if (u.endsWith("/api/strategies")) return json({ strategies: Array.from({ length: strategies }, (_, i) => ({ strategy_id: `s${i + 1}`, versions: [{}, {}] })) });
    if (u.endsWith("/api/operations")) return rows(others.operations) ? json({ operations: rows(others.operations) }) : new Response("{}", { status: 503 });
    if (u.endsWith("/api/practices")) return rows(others.practices) ? json({ practices: rows(others.practices) }) : new Response("{}", { status: 503 });
    if (u.endsWith("/api/accounts")) return rows(others.accounts) ? json({ accounts: rows(others.accounts) }) : new Response("{}", { status: 503 });
    return json(snapshot);
  }));
}

it("gives the six steps on the home while the demo runs, each with the state it is in and no 'not fetched' line", async () => {
  history.replaceState(null, "", "/");
  serveHome(setupSnapshot({ demo: true }), 2, { operations: 0, practices: 3, accounts: 1 });
  render(<App />);
  const guide = await screen.findByRole("region", { name: "はじめの6ステップ" });
  expect(within(guide).getAllByRole("listitem").map(li => li.querySelector("strong")?.textContent)).toEqual(
    ["サンプルで画面を試す", "実データを取得する", "自分のStrategyを作る", "試算して保存する", "運用で毎日見る", "口座をつなぐ"]);
  expect(guide).toHaveTextContent("状態: 日本株はまだ取得していません。");
  await waitFor(() => expect(guide).toHaveTextContent("運用はまだありません。"));
  expect(guide).toHaveTextContent("保存したStrategyは2件");
  expect(guide).toHaveTextContent("保存した版は4件");
  expect(guide).toHaveTextContent("口座は1件");
  expect(screen.queryByRole("region", { name: "はじめにデータ設定を" })).not.toBeInTheDocument();
  fireEvent.click(within(guide).getByRole("link", { name: "Strategyの一覧を開く" }));
  expect(location.pathname).toBe("/strategies");
});

it("says a fact that could not be read as not read, not as none", async () => {
  history.replaceState(null, "", "/");
  serveHome(setupSnapshot({ demo: true }), 1);
  render(<App />);
  const guide = await screen.findByRole("region", { name: "はじめの6ステップ" });
  await waitFor(() => expect(guide).toHaveTextContent("保存したStrategyは1件"));
  await act(async () => {});
  expect(guide).toHaveTextContent("運用は読めませんでした。");
  expect(guide).toHaveTextContent("口座は読めませんでした");
});

it("says the fetch is running in the second step, and offers a new Strategy when the demo has no sample", async () => {
  history.replaceState(null, "", "/");
  serveHome(setupSnapshot({
    demo: true,
    tasks: [{ id: 1, source: "jquants", from: "2024-01-04", to: "2024-01-05", state: "RUNNING", origin: "CONFIRM",
      progress: { done: 0, total: 2 }, cancel_requested: false, queued_at: "2024-01-05T10:00:00Z" }],
  }), 0);
  render(<App />);
  const guide = await screen.findByRole("region", { name: "はじめの6ステップ" });
  expect(guide).toHaveTextContent("状態: 日本株は取得中です");
  expect(within(guide).getByRole("link", { name: "サンプルを開く" })).toHaveAttribute("href", "/strategies/new/sample");
  expect(within(guide).getByRole("link", { name: "新しいStrategyを作る" })).toHaveAttribute("href", "/strategies/new");
  expect(within(guide).queryByRole("link", { name: "AIに頼む" })).toBeNull();
});

it("gives the first step not taken on real data, with the six folded, and nothing once each is taken", async () => {
  history.replaceState(null, "", "/");
  const done = setupSnapshot(
    { settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true } },
    { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" },
  );
  const next = async (strategies: number, others: { operations: number; practices: number; accounts: number }) => {
    serveHome(done, strategies, others);
    const view = render(<App />);
    const region = await screen.findByRole("region", { name: "次の一歩" }).catch(() => null);
    return { view, region };
  };
  let r = await next(0, { operations: 0, practices: 0, accounts: 0 });
  expect(r.region).toHaveTextContent("Strategyを作ります。");
  expect(within(r.region!.querySelector("p")!).getByRole("link", { name: "新しいStrategyを作る" })).toBeInTheDocument();
  expect(r.region!.querySelector("details")).not.toHaveAttribute("open");
  r.view.unmount();
  r = await next(1, { operations: 0, practices: 0, accounts: 0 });
  await waitFor(() => expect(screen.getByRole("region", { name: "次の一歩" })).toHaveTextContent("保存したStrategyで運用を始めます。"));
  r.view.unmount();
  // After an operation is made, the next step is its report of tomorrow's orders, the account beside it.
  r = await next(1, { operations: 1, practices: 0, accounts: 0 });
  await waitFor(() => expect(screen.getByRole("region", { name: "次の一歩" })).toHaveTextContent("運用の次の営業日の注文は、レポートで見ます。"));
  expect(within(screen.getByRole("region", { name: "次の一歩" }).querySelector("p")!).getByRole("link", { name: "レポートを開く" })).toHaveAttribute("href", "/report");
  r.view.unmount();
  // A practice made before does not count as a step: the practice is taken out for now (2026-12-24).
  r = await next(1, { operations: 0, practices: 2, accounts: 0 });
  await waitFor(() => expect(screen.getByRole("region", { name: "次の一歩" })).toHaveTextContent("保存したStrategyで運用を始めます。"));
  r.view.unmount();
  serveHome(done, 1, { operations: 1, practices: 0, accounts: 1 });
  render(<App />);
  await waitFor(() => expect(fetch).toHaveBeenCalled());
  await act(async () => {});
  await act(async () => {});
  expect(screen.queryByRole("region", { name: "次の一歩" })).not.toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "はじめの6ステップ" })).not.toBeInTheDocument();
});

it("lists every entrance of the home with a line, including the accounts", async () => {
  history.replaceState(null, "", "/");
  serveSetup(setupSnapshot(
    { settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true } },
    { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" },
  ));
  render(<App />);
  const links = await screen.findByRole("list", { name: "画面の入口" });
  // What the numbers are and are not, in the words of the terms.
  expect(screen.getByText(NOT_ADVICE)).toHaveClass("home-not-advice");
  expect(within(links).getAllByRole("listitem").every(li => (li.querySelector(".muted")?.textContent ?? "") !== "")).toBe(true);
  expect(within(links).getByRole("link", { name: "口座" })).toHaveAttribute("href", "/accounts");
});

it("has no AI of its own (taken out 2026-12-19): no menu link, /ai is not found, and /api/agent is never asked", async () => {
  history.replaceState(null, "", "/");
  // Even a Service that still serves the AI (an older one) is not asked.
  vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/agent"
    ? new Response(JSON.stringify({ credential: "CONFIGURED", model: "m", default_model: "m", entry: "ALWAYS" }), { status: 200, headers: { "content-type": "application/json" } })
    : new Response("{}", { status: 503 })));
  render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  await waitFor(() => expect(within(nav).getByRole("link", { name: "取説" })).toBeInTheDocument());
  expect(within(nav).queryByRole("link", { name: "AI" })).toBeNull();
  expect(screen.queryByRole("button", { name: "AIに聞く" })).toBeNull();
  history.replaceState(null, "", "/ai");
  dispatchEvent(new PopStateEvent("popstate"));
  expect(await screen.findByRole("heading", { name: "このページはありません" })).toBeInTheDocument();
  expect(vi.mocked(fetch).mock.calls.some(c => String(c[0]).startsWith("/api/agent"))).toBe(false);
});

it("says the data is synthetic on every screen while the demo is active", async () => {
  serveSetup(setupSnapshot({ demo: true }));
  render(<App />);
  expect(await screen.findByRole("note")).toHaveTextContent("合成データです。実在の銘柄や実際の成績ではありません");
  fireEvent.click(screen.getByRole("link", { name: "運用" }));
  expect(screen.getByRole("note")).toHaveTextContent("合成データです");
  // The screens sit in the box whose charts carry the watermark 合成 (styles.css).
  expect(document.querySelector(".synthetic-data")).not.toBeNull();
});

it("says on every screen that the pictures' data is synthetic, and names no real source on the data settings", async () => {
  serveSetup(setupSnapshot({ showcase: true }, { first: "2021-11-01", last: "2026-11-24", instruments: 120, fetched_at: null }));
  render(<App />);
  expect(await screen.findByRole("note")).toHaveTextContent("撮影用の合成データです。銘柄・値段・成績は実在しません。");
  // The pictures' data carries no watermark (its pictures are for the site).
  expect(document.querySelector(".synthetic-data")).toBeNull();
  fireEvent.click(within(screen.getByRole("navigation", { name: "メインナビゲーション" })).getByRole("link", { name: "データ設定" }));
  expect(screen.getByRole("note")).toHaveTextContent("撮影用の合成データです");
  const table = await screen.findByRole("table");
  expect(within(table).getAllByText("合成データ")).toHaveLength(2);
  expect(within(table).queryByText(/J-Quants|日本銀行/)).toBeNull();
});

it("says nothing of the demo on real data", async () => {
  serveSetup(setupSnapshot());
  render(<App />);
  await screen.findByRole("region", { name: "はじめにデータ設定を" });
  expect(screen.queryByText(/合成データ/)).not.toBeInTheDocument();
});

it("says the data has switched when the fetch ends the demo", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let demo = true;
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(setupSnapshot({ demo })), { status: 200, headers: { "content-type": "application/json" } })));
    render(<App />);
    await screen.findByRole("note");
    demo = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(await screen.findByText("合成データを外しました。")).toBeInTheDocument();
    expect(screen.queryByText("合成データです。")).not.toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

/**
 * A failed first look at the setup leaves it unknown whether the data is synthetic: the screens
 * wait (they do not pass for real data) and the look is made again until it is answered.
 */
it("does not take unknown data for real, and asks again until the Service answers", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let calls = 0;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (++calls === 1) throw new TypeError("Failed to fetch");
      return new Response(JSON.stringify(setupSnapshot({ demo: true })), { status: 200, headers: { "content-type": "application/json" } });
    }));
    render(<App />);
    expect(await screen.findByText("実データか合成データかを確認できません。")).toBeInTheDocument();
    // The Strategy screen (its history is kept by this answer) waits for it.
    fireEvent.click(screen.getByRole("link", { name: "Strategy" }));
    expect(screen.getByText(/Strategyの画面は開きません/)).toBeInTheDocument();
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(await screen.findByRole("note")).toHaveTextContent("合成データです。実在の銘柄や実際の成績ではありません");
    expect(screen.queryByText(/確認できません/)).not.toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

it("keeps looking for the end of the demo after a look that failed", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    let demo = true, down = false;
    vi.stubGlobal("fetch", vi.fn(async () => {
      if (down) throw new TypeError("Failed to fetch");
      return new Response(JSON.stringify(setupSnapshot({ demo })), { status: 200, headers: { "content-type": "application/json" } });
    }));
    render(<App />);
    await screen.findByRole("note");
    down = true;
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(screen.getByRole("note")).toHaveTextContent("合成データです");
    down = false;
    demo = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(await screen.findByText("合成データを外しました。")).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

it("says the data has switched at once when the switch is pressed", async () => {
  history.replaceState(null, "", "/setup");
  let demo = true;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (init?.method === "POST" && String(url) === "/api/setup/demo/finish") demo = false;
    const coverage = { first: "2024-01-04", last: "2024-01-05", instruments: 1, fetched_at: null };
    return new Response(JSON.stringify(setupSnapshot({ demo }, coverage)), { status: 200, headers: { "content-type": "application/json" } });
  }));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "今ある分で実データに切り替える" }));
  fireEvent.click(screen.getByRole("button", { name: "切り替える" }));
  expect(await screen.findByText("合成データを外しました。")).toBeInTheDocument();
});

/** The tab names the screen. */
it("titles the tab with the screen's name", async () => {
  const { titleOf } = await import("./App");
  expect(titleOf("/strategies/s1/2")).toBe("Strategy — Quants Dig Studio");
  expect(titleOf("/strategies/new")).toBe("新しいStrategy — Quants Dig Studio");
  expect(titleOf("/operations/new/s1/1")).toBe("運用を始める — Quants Dig Studio");
  expect(titleOf("/fx")).toBe("為替 — Quants Dig Studio");
  expect(titleOf("/fxx")).toBe("Quants Dig Studio");
  expect(titleOf("/")).toBe("Quants Dig Studio");
  // /ai is a page not found (the screen's AI was taken out): no AI in the tab.
  expect(titleOf("/ai")).toBe("Quants Dig Studio");
});

/** The screens of a kind of data wait for it (user 2026-12-08): no FX provider and no pair kept → no 為替; no approved provider → no 口座.
 *  The data settings say what brings them. Data kept opens the screen without a provider. */
it("shows 為替 and 口座 only when their data or a provider of it is there, and says in the data settings what brings them", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  const real = setupSnapshot({ settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true } },
    { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" });
  serveSetup(real, { providers: [], pairs: [] });
  const first = render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  // The home's entries are hidden until what is held has been read (App.tsx `ready`): wait for them, so the links missing below are
  // missing after the read, not before it (under a full parallel run the read came later than the first look and the list was not found).
  const home = await screen.findByRole("list", { name: "画面の入口" }, { timeout: 5000 });
  expect(within(nav).queryByRole("link", { name: "為替" })).toBeNull();
  expect(within(nav).queryByRole("link", { name: "口座" })).toBeNull();
  expect(within(nav).getByRole("link", { name: "Strategy" })).toBeInTheDocument();
  expect(within(home).queryByRole("link", { name: "為替" })).toBeNull();
  first.unmount();
  // Bars kept open 為替 with no provider; an approved provider of another market opens 口座 only.
  serveSetup(real, { providers: [{ ...FX_PROVIDER, name: "ibkr", spec: { capabilities: ["accounts.list"], markets: ["US"] } }], pairs: [HELD_PAIR] });
  render(<App />);
  const again = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(await within(again).findByRole("link", { name: "為替" })).toBeInTheDocument();
  expect(within(again).getByRole("link", { name: "口座" })).toBeInTheDocument();
});

it("opens a kind of data by a kept pair or an approved provider that declares it, never by an unapproved one", async () => {
  const { dataKindsOf, LOCKED_SCREENS } = await import("./unlocks");
  expect(dataKindsOf([], [])).toEqual({ fx: false, accounts: false, crypto: false });
  expect(dataKindsOf([{ ...FX_PROVIDER, approval: "UNAPPROVED" } as never], [])).toEqual({ fx: false, accounts: false, crypto: false });
  expect(dataKindsOf([{ ...FX_PROVIDER, spec: { capabilities: [], markets: ["FX"] } } as never], [])).toEqual({ fx: true, accounts: false, crypto: false });
  // An account feature declared opens 口座; a provider not connected yet (no declaration read) counts as before.
  expect(dataKindsOf([{ ...FX_PROVIDER, spec: { capabilities: ["account.balance"], markets: ["FX"] } } as never], [])).toEqual({ fx: true, accounts: true, crypto: false });
  expect(dataKindsOf([{ ...FX_PROVIDER, spec: null } as never], [])).toEqual({ fx: false, accounts: true, crypto: false });
  // gmo-coin connected (bars and trades of crypto, no account feature) opens the crypto screen alone (配る版のペルソナ 2026-12-22).
  expect(dataKindsOf([{ ...FX_PROVIDER, name: "gmo-coin", spec: { capabilities: ["events"], markets: ["CRYPTO"] } } as never], [])).toEqual({ fx: false, accounts: false, crypto: true });
  // Crypto: a symbol with bars kept, or a provider that declares the market (the user 2026-12-13, /crypto).
  expect(dataKindsOf([], [], { pairs: [{ pair: "BTC_JPY", pip_size: 1, held: { first: 1, last: 2, minutes: 2, first_day: 0, last_day: 0 } }], max_bars: 1, closed_windows: [], elapsed_ms: 0 }).crypto).toBe(true);
  expect(dataKindsOf([{ ...FX_PROVIDER, spec: { capabilities: [], markets: ["CRYPTO"] } } as never], []).crypto).toBe(true);
  expect(LOCKED_SCREENS.map(s => t(s.name))).toEqual(["為替", "暗号資産", "口座", "分析指標", "運用", "レポート"]);
});

/** A screen opened by its address before its data has come in says why the menu has no link to it. */
it("says on a screen opened by its address that it is not in the menu yet, and what brings it", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/accounts");
  serveSetup(setupSnapshot({}, { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" }), { providers: [], pairs: [] });
  render(<App />);
  expect(await screen.findByText(/この「口座」の画面は、まだメニューに出ていません。/)).toBeInTheDocument();
});

/** J-Quants 段A (data.md 2.3): the Japanese-stock screens come with the Japanese daily bars, on real data; the demo shows them all. */
it("shows the Japanese-stock screens only with Japanese daily bars on real data, and on the demo", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  const real = setupSnapshot({ data_kinds: { jp_equity: false, fx: true } }, { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" });
  serveSetup(real);
  const first = render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(await within(nav).findByRole("link", { name: "為替" })).toBeInTheDocument();
  await waitFor(() => expect(within(nav).queryByRole("link", { name: "運用" })).toBeNull());
  for (const name of ["分析指標", "レポート"]) expect(within(nav).queryByRole("link", { name })).toBeNull();
  expect(within(await screen.findByRole("list", { name: "画面の入口" })).queryByRole("link", { name: "運用の一覧" })).toBeNull();
  first.unmount();
  localStorage.clear();
  serveSetup({ ...real, demo: true });
  render(<App />);
  const demoNav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(await within(demoNav).findByRole("link", { name: "運用" })).toBeInTheDocument();
});

/** the notice above the entrances came in after them and pushed them down; they now wait, hidden in place, for its answers. */
it("keeps the home's entrances hidden in place until the notice above them has its answers", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  let release = () => {};
  const held = new Promise<void>(r => { release = r; });
  const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
  const snapshot = setupSnapshot({}, { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/providers" ? json({ providers: [] }) : url === "/api/fx/pairs" ? json({ pairs: [], max_bars: 0, elapsed_ms: 0 })
    : url.startsWith("/api/strategies") ? held.then(() => json({ strategies: [] })) : json(snapshot)));
  render(<App />);
  await waitFor(() => expect(document.querySelector("ul.home-links")).not.toBeNull());
  const list = () => document.querySelector("ul.home-links") as HTMLElement;
  expect(list().style.visibility).toBe("hidden");
  release();
  await waitFor(() => expect(list().style.visibility).toBe(""));
});

/** a person with only currency bars is not told to fetch the Japanese daily bars, and the steps say how currencies come in. */
it("does not ask a person with only currency bars for the Japanese daily bars, and says how currencies come in", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  const snapshot = setupSnapshot({ data_kinds: { jp_equity: false, fx: true } });
  const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/providers" ? json({ providers: [] }) : url === "/api/fx/pairs" ? json({ pairs: [], max_bars: 0, elapsed_ms: 0 })
    : url.startsWith("/api/strategies") ? json({ strategies: [] }) : json(snapshot)));
  render(<App />);
  const guide = await screen.findByRole("region", { name: "次の一歩" });
  fireEvent.click(within(guide).getByText("はじめの6ステップ"));
  expect(screen.queryByRole("region", { name: "はじめにデータ設定を" })).toBeNull();
  expect(guide).toHaveTextContent("為替だけを使うなら、為替の足を扱うプロバイダー");
  expect(guide).toHaveTextContent("為替の足があります。");
  expect(guide).toHaveTextContent("運用は日本株の画面で、日本株の日足を取得すると出ます。");
});

/** Windows の確認表 行16 (2026-12-13): encrypted data copied from another machine was shown as "not fetched yet" on the home and in the
 *  data settings, and nothing said why it could not be read. Both now say that the key of this machine does not open it. */
it("says on the home and in the data settings that encrypted data copied from another machine cannot be opened", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    if (url === "/api/providers") return json({ providers: [] });
    if (url === "/api/fx/pairs") return json({ pairs: [], max_bars: 0, elapsed_ms: 0 });
    if (url.startsWith("/api/strategies")) return json({ strategies: [] });
    return json({ ...setupSnapshot({}), data_key_missing: true, data_sealed: true });
  }));
  render(<App />);
  const home = await screen.findByRole("region", { name: "はじめにデータ設定を" });
  expect(home).toHaveTextContent("この機械（このユーザー）の鍵では開けません");
  expect(home).not.toHaveTextContent("まだ取得していません");
  cleanup();
  history.replaceState(null, "", "/setup");
  render(<App />);
  const cell = await screen.findByText(/暗号化されていて、この機械（このユーザー）の鍵では開けません/);
  expect(cell).not.toHaveTextContent("未取得");
});

/** RC 確認 2026-12-08: data of the previous format (an update from v2026.11.23.1) was shown as not fetched, the Japanese screens left the menu,
 *  and nothing said why. Every screen now says so, keeps those screens, and moves it with one button. */
it("tells of data of the previous format on every screen, keeps the Japanese screens, and moves it with one button", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  let outdated = true;
  const calls: string[] = [];
  const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (url === "/api/setup/upgrade") { calls.push(String(init?.body)); outdated = false; return json({ upgraded: true, view: 3 }); }
    if (url === "/api/providers") return json({ providers: [] });
    if (url === "/api/fx/pairs") return json({ pairs: [], max_bars: 0, elapsed_ms: 0 });
    if (url.startsWith("/api/strategies")) return json({ strategies: [] });
    return json(outdated
      ? { ...setupSnapshot({ data_kinds: { jp_equity: false, fx: false } }), data_plane_format_outdated: true }
      : setupSnapshot({ data_kinds: { jp_equity: true, fx: false } }, { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" }));
  }));
  render(<App />);
  const notice = await screen.findByText("データが前の版の形式のままです。");
  expect(notice.closest("[role=alert]")).toHaveTextContent("quantsdig upgrade-data-plane");
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(await within(nav).findByRole("link", { name: "運用" })).toBeInTheDocument();
  // The home does not also ask for the daily bars, which are held.
  expect(screen.queryByRole("region", { name: "はじめにデータ設定を" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "新しい形式に移す" }));
  await waitFor(() => expect(screen.queryByText("データが前の版の形式のままです。")).toBeNull());
  expect(calls).toEqual([JSON.stringify({ human_confirmed: true })]);
});

it("says why the data could not be moved, and where to fetch it again", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    if (url === "/api/setup/upgrade") return json({ error: { code: "DATA_PLANE_UPGRADE_ASKS_SOURCES", message: "この形式はJ-Quantsに日ごとに問い合わせて移します。" } }, 409);
    if (url === "/api/providers") return json({ providers: [] });
    if (url === "/api/fx/pairs") return json({ pairs: [], max_bars: 0, elapsed_ms: 0 });
    if (url.startsWith("/api/strategies")) return json({ strategies: [] });
    return json({ ...setupSnapshot({}), data_plane_format_outdated: true });
  }));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "新しい形式に移す" }));
  const said = await screen.findByText(/移せませんでした: この形式はJ-Quantsに日ごとに問い合わせて移します。/);
  expect(within(said).getByRole("link", { name: "データ設定" })).toHaveAttribute("href", "/setup");
});

it("offers no 移動平均を試す on the home while the made-up pair DIG/JPY is on, and the old address /try says where the trial is now", async () => {
  serveSetup({ ...setupSnapshot(), fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
  const first = render(<App />);
  const entrances = await screen.findByRole("list", { name: "画面の入口" });
  expect(within(entrances).queryByRole("link", { name: "移動平均を試す" })).toBeNull();
  expect(Array.from(entrances.querySelectorAll("a")).map(a => a.getAttribute("href"))).not.toContain("/try");
  first.unmount();
  window.history.pushState({}, "", "/try");
  render(<App />);
  expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent("「移動平均を試す」は廃止しました");
  expect(screen.getByRole("link", { name: "新しいStrategy" })).toHaveAttribute("href", "/strategies/new");
});

it("says at the old address /try, in both languages and in the public demo too, that 移動平均を試す is removed and links to the new Strategy", async () => {
  try {
    for (const [lang, demo] of [["ja", false], ["en", false], ["ja", true], ["en", true]] as const) {
      setLang(lang);
      serveSetup({ ...setupSnapshot(), ...(demo ? { demo: true, public_demo: true } : {}), fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
      window.history.pushState({}, "", "/try");
      const view = render(<App />);
      expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent(lang === "ja" ? "「移動平均を試す」は廃止しました" : "\"Try moving averages\" has been removed");
      expect(screen.getByRole("link", { name: lang === "ja" ? "新しいStrategy" : "New Strategy" })).toHaveAttribute("href", "/strategies/new");
      expect(screen.queryByText(/この画面は公開デモでは使えません|not available in the public demo/)).toBeNull();
      view.unmount(); cleanup(); forgetShut();
    }
  } finally { setLang("ja"); }
});

it("opens the public demo on the usual home and menu, less the screens its table does not serve, and says so at any other address", async () => {
  serveSetup({ ...setupSnapshot(), public_demo: true, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
  const first = render(<App />);
  // オーナー 2026-12-22: no home or menu made for the demo (synthetic data only if possible, the rest left as it is).
  expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent("Quants Dig Studio");
  expect(screen.getByText(/^公開デモです。/)).toHaveTextContent("Strategyは登録されません。編集中の式は、このブラウザで下書きとして復元されることがあります（試算はできます）。");
  expect(screen.getByText(/^公開デモです。/).textContent).not.toContain("保存");
  // The entrances are hidden until the home is ready, and a hidden list is not found by role: wait for it (the heading comes first).
  const entrances = await screen.findByRole("list", { name: "画面の入口" });
  expect(within(entrances).getAllByRole("listitem")[0]).toHaveTextContent("「新しいStrategy」から、DIG/JPYの例をそのまま試算できます。");
  expect(within(entrances).getAllByRole("link").map(a => a.getAttribute("href"))).toEqual(["/strategies", "/fx", "/rules"]);
  // No setup notice (no key to save here), and the menu has no data settings, accounts or speed of this PC.
  expect(screen.queryByRole("region", { name: "はじめにデータ設定を" })).toBeNull();
  const nav = screen.getByRole("navigation", { name: "メインナビゲーション" });
  expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent)).toEqual(["Strategy", "為替", "前提とルール", "取説", "用語集"]);
  expect(within(nav).queryByRole("group", { name: "設定" })).toBeNull();
  expect(screen.queryByRole("link", { name: "移動平均を試す" })).toBeNull();
  first.unmount();
  window.history.pushState({}, "", "/accounts");
  render(<App />);
  const shut = await screen.findByText(/この画面は公開デモでは使えません/);
  expect(within(shut).getAllByRole("link").map(a => a.getAttribute("href"))).toEqual(["/fx", "/strategies/new"]);
  window.history.pushState({}, "", "/");
});

it("says the public demo is starting while it answers 503 PUBLIC_DEMO_STARTING, then opens it", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let starting = true;
  const snapshot = { ...setupSnapshot(), public_demo: true, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } };
  vi.stubGlobal("fetch", vi.fn(async (url: string) => starting
    ? new Response(JSON.stringify({ error: { code: "PUBLIC_DEMO_STARTING", message: "公開デモを起こしています" } }), { status: 503, headers: { "content-type": "application/json" } })
    : new Response(JSON.stringify(url === "/api/fx/pairs" ? { pairs: [], max_bars: 0, elapsed_ms: 0 } : snapshot), { status: 200, headers: { "content-type": "application/json" } })));
  render(<App />);
  expect(await screen.findByRole("status")).toHaveTextContent("公開デモを起こしています（初回は10〜20秒ほどかかります）");
  expect(screen.queryByText(/確認できません/)).toBeNull();
  starting = false;
  await act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
  expect(await screen.findByText(/^公開デモです。/)).toBeInTheDocument();
  vi.useRealTimers();
});

/** Real data with BTC/JPY's bars held (the crypto screen opens, unlocks.ts); `health` is what GET /api/health answers. */
function serveShut(health: unknown) {
  const asked: string[] = [];
  const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    const u = String(url);
    asked.push(u);
    if (u === "/api/health") return json(health);
    if (u === "/api/providers") return json({ providers: [FX_PROVIDER] });
    if (u === "/api/fx/pairs") return json({ pairs: [HELD_PAIR], max_bars: 0, elapsed_ms: 0 });
    if (u === "/api/crypto/symbols") return json({ pairs: [{ pair: "BTC_JPY", pip_size: 1, held: { first: 1, last: 2, minutes: 2, first_day: 0, last_day: 0 } }], max_bars: 1, closed_windows: [], elapsed_ms: 0 });
    if (u.startsWith("/api/crypto/")) return json({ error: { code: "FEATURE_SHUT", message: "shut" } }, 404);
    return json(setupSnapshot());
  }));
  return asked;
}

it("leaves crypto out of the menu and the home, and asks none of its calls, on a build that keeps it shut", async () => {
  const asked = serveShut({ build_id: "b", data_root_readable: true, shut: ["crypto"] });
  render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  await waitFor(() => expect(within(nav).getByRole("link", { name: "為替" })).toBeInTheDocument());
  await act(async () => { await new Promise(done => setTimeout(done, 50)); });
  expect(within(nav).queryByRole("link", { name: "暗号資産" })).toBeNull();
  expect(screen.queryByRole("link", { name: "暗号資産" })).toBeNull();
  expect(asked.filter(u => u.startsWith("/api/crypto/"))).toEqual([]);
});

it("says the crypto screen is shut when opened by its address on such a build, without a word of a provider", async () => {
  history.replaceState(null, "", "/crypto");
  const asked = serveShut({ build_id: "b", data_root_readable: true, shut: ["crypto"] });
  render(<App />);
  expect(await screen.findByText(/暗号資産の画面は閉じています/)).toBeInTheDocument();
  expect(screen.queryByText(/まだメニューに出ていません/)).toBeNull();
  await act(async () => { await new Promise(done => setTimeout(done, 50)); });
  expect(asked.filter(u => u.startsWith("/api/crypto/"))).toEqual([]);
});

it("keeps crypto as before on a Service of an earlier build, whose health says nothing of shut", async () => {
  const asked = serveShut({ build_id: "b", data_root_readable: true });
  render(<App />);
  const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
  expect(await within(nav).findByRole("link", { name: "暗号資産" })).toBeInTheDocument();
  expect(asked).toContain("/api/crypto/symbols");
});

/** 配る版のペルソナ 2026-12-22: gmo-coin approved and not connected yet counted for 口座 until the next move. */
it("reads the providers again while an approved one is not connected yet, so the menu follows its declaration once it connects", async () => {
  localStorage.clear();
  history.replaceState(null, "", "/");
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    const real = setupSnapshot({ settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true } },
      { first: "2024-01-04", last: "2026-10-20", instruments: 4000, fetched_at: "2026-10-20T10:00:00Z" });
    let connected = false;
    const coin = () => ({ ...FX_PROVIDER, name: "gmo-coin", spec: connected ? { capabilities: ["events"], markets: ["CRYPTO"] } : null });
    const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
    vi.stubGlobal("fetch", vi.fn(async (url: string) => url === "/api/providers" ? json({ providers: [coin()] })
      : url === "/api/fx/pairs" ? json({ pairs: [], max_bars: 0, elapsed_ms: 0 })
      : url === "/api/crypto/symbols" ? json({ pairs: [], max_bars: 1, closed_windows: [], elapsed_ms: 0 }) : json(real)));
    render(<App />);
    const nav = await screen.findByRole("navigation", { name: "メインナビゲーション" });
    expect(await within(nav).findByRole("link", { name: "口座" })).toBeInTheDocument();
    connected = true;
    await vi.advanceTimersByTimeAsync(6000);
    await waitFor(() => expect(within(nav).queryByRole("link", { name: "口座" })).toBeNull());
    expect(within(nav).getByRole("link", { name: "暗号資産" })).toBeInTheDocument();
  } finally { vi.useRealTimers(); }
});

it("opens 比べる in the public demo, with the trials, and not the screens that read or write the install's own data", () => {
  expect(["/compare", "/fx", "/strategies/new", "/rules"].map(p => publicDemoOpens(p))).toEqual([true, true, true, true]);
  expect(["/operations", "/accounts", "/features", "/settings"].map(p => publicDemoOpens(p))).toEqual([false, false, false, false]);
});

it("shows the public demo with synthetic stocks (demo and public_demo both on) without the install demo's notice, steps or switch to real data", async () => {
  serveSetup({ ...setupSnapshot(), demo: true, public_demo: true, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
  render(<App />);
  expect(await screen.findByText(/^公開デモです。/)).toBeTruthy();
  expect(screen.queryByText(/実データは/)).toBeNull();
  expect(screen.queryByText(/実データへ切り替/)).toBeNull();
  expect(screen.queryByText(/状態: 合成データで動いています/)).toBeNull();
  expect(screen.queryByRole("link", { name: "データ設定" })).toBeNull();
});

it("tells on the home, in both languages, that the public demo's Strategy list is not added to and the example runs as is, and leaves the usual home's line as it was", async () => {
  try {
    for (const lang of ["ja", "en"] as const) {
      setLang(lang);
      serveSetup({ ...setupSnapshot(), demo: true, public_demo: true, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
      const demo = render(<App />);
      const notice = await screen.findByText(lang === "ja" ? /^公開デモです。/ : /^This is the public demo\./);
      const drafts = lang === "ja" ? "Strategyは登録されません。編集中の式は、このブラウザで下書きとして復元されることがあります。分析指標は保存しません" : "Strategies aren’t added to the list. This browser may restore the expression you were editing as a draft. Indicators are not saved";
      expect(notice).toHaveTextContent(drafts);
      const entrances = await screen.findByRole("list", { name: lang === "ja" ? "画面の入口" : /entrances/i });
      expect(within(entrances).getAllByRole("listitem")[0]).toHaveTextContent(lang === "ja" ? "「新しいStrategy」から、DIG/JPYの例をそのまま試算できます。" : "Open “New Strategy” to run the DIG/JPY example as is.");
      expect(within(entrances).getAllByRole("listitem")[0].textContent).not.toMatch(/保存|save/i);
      demo.unmount(); cleanup(); forgetShut();
      serveSetup({ ...setupSnapshot() });
      const usual = render(<App />);
      const first = (await screen.findByRole("list", { name: lang === "ja" ? "画面の入口" : /entrances/i })).querySelector("li")!;
      expect(first).toHaveTextContent(lang === "ja" ? "定義を書いて、試算して保存する" : "Write a definition, run a backtest and save it");
      usual.unmount(); cleanup(); forgetShut();
    }
  } finally { setLang("ja"); }
});

it("adds 分析指標 to the public demo's menu and home once it holds the synthetic stocks, and still no 部品", async () => {
  serveSetup({ ...setupSnapshot(), demo: true, public_demo: true, fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
  render(<App />);
  expect(await screen.findByText(/^公開デモです。/)).toHaveTextContent("架空の日本株30銘柄");
  const entrances = await screen.findByRole("list", { name: "画面の入口" });
  expect(within(entrances).getAllByRole("link").map(a => a.getAttribute("href"))).toEqual(["/strategies", "/features", "/fx", "/rules"]);
  const nav = screen.getByRole("navigation", { name: "メインナビゲーション" });
  expect(Array.from(nav.querySelectorAll("a")).map(a => a.textContent)).toEqual(["Strategy", "分析指標", "為替", "前提とルール", "取説", "用語集"]);
  expect(publicDemoOpens("/features/f1/1/edit", true)).toBe(true);
  expect(publicDemoOpens("/features", false)).toBe(false);
  expect(publicDemoOpens("/parts", true)).toBe(false);
});
