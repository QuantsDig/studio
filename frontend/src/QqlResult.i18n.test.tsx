// The query result page's portfolio parts and search table (旧番号 2033): their words read in both languages, and no key shows through as text.
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { PortfolioResult, PortfolioRun, SavedResult } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import QqlResult, { runLabel } from "./QqlResult";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const ID = "b".repeat(64);
const dist = (median: number) => ({ count: 3, mean: median, min: median - 0.1, p05: median - 0.08, p25: median - 0.05, median, p75: median + 0.05, p95: median + 0.08, max: median + 0.1, positive: 1 });
const side = (cash: string | null) => ({ buys: 2, sells: 1, cash });
const run = (cash: string, median: number, labels?: Record<string, number>): PortfolioRun => ({
  initial_cash: cash, settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 5 }, max_positions: 10, labels, stale_windows: 2,
  total_return: dist(median), maximum_drawdown: dist(0.1), budget_capw_return: dist(0.05), sells: dist(10), trade_win_rate: dist(0.5),
  beats: { mkt_capw_return: 0.67, budget_capw_return: 1 }, rank_corr_sells_return: -0.5,
  capital_use: { cash_ratio_mean: dist(0.4), top_weight_max: dist(0.2), insufficient_cash_share: dist(0.1) },
  sell_reasons: [{ reason: "delisting", sells: 3, trades: 2, trade_win_rate: 0.5, mean_trade_return: -0.06, trades_per_window: dist(2) }],
} as unknown as PortfolioRun);
const result = {
  kind: "portfolio", windows: 3, sessions: 4, runs: [run("1000000", 0.3), run("100000", 0.1)],
  benchmarks: {}, rows: [{ from: "2024-01-04", to: "2024-12-27", part: null }, { from: "2024-02-01", to: "2025-01-30", part: null }, { from: "2025-03-03", to: "2026-02-27", part: null }],
  groups: [{ labels: {}, refused: ["x"], metrics: { total_return: { median: 0.2, p05: 0.1, median_range: [0.1, 0.3] }, beats: { mkt_capw_return: 0.5 } }, diff: { median_of_differences: 0.01, beats_baseline: 0.5 } }],
  split: { at: "2025-02-01", learn_windows: 1, test_windows: 1, across: 1, runs: [], rank_corr_medians: null, best_in_learn: { run: 0, learn_median: 0.3, test_median: 0.4, test_place: 1, runs: 2 } },
  compare: [{ a: {}, b: {}, parted: 1, kinds: { INSTRUMENTS: 1 }, first: [{ fill_day: "2024-02-05", decision_day: "2024-02-02", kind: "INSTRUMENTS", a: side("500000"), b: side(null), differences: [{ instrument_id: "JP_7203", a: { quantity: 100, outcome: "BUY" }, b: { quantity: null, outcome: null } }] }, null, null] }],
  deflated: { days: 400, windows_used: 2, windows_skipped: 1, trials: { this_query: 2, prior: 3, total: 5, family: "s1", lines_read: 4, lines_unreadable: 1, sharpes_from_history: 2 },
    runs: [{ labels: { k: 2 }, sharpe_daily: 0.1, sharpe_annual: 1.5, skew: 0.2, kurtosis: 3 }], sr_variance_source: "runs_and_history", sr_variance_n: 4,
    best: { run: 0, labels: {}, sharpe_daily: 0.1, sharpe_annual: 1.5, psr: 0.9, sr0_daily: 0.05, dsr: 0.7 } },
} as unknown as PortfolioResult;
const saved = (value: unknown, kind = "portfolio", query?: unknown): SavedResult => ({
  at: "2026-10-25T12:00:00Z", caller: "screen", query_id: ID, elapsed_ms: 7300, result_digest: "d", code: "abc", data_last_day: "2026-10-23",
  history: { at: "2026-10-24T12:00:00Z", caller: "ai", elapsed_ms: 5000 }, same_as_history: false,
  query: query ?? { kind, source: { id: "s1", version: 2 }, period: { from: "2024-01-04", to: "2026-10-23" } }, result: value, series_runs: 2, charts: [],
} as unknown as SavedResult);
const stub = (value: SavedResult) => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } })));

it("keeps the Japanese words of the run labels", () => {
  expect(runLabel(result.runs[0], result.runs)).toBe("#0 1,000,000円");
  expect(runLabel({ ...result.runs[0], labels: { k: 2, band: "top20" } }, [result.runs[0]])).toBe("k=2 band=top20");
});

it("reads the portfolio result in Japanese as it was", async () => {
  stub(saved(result));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("窓ごとの成績の分布");
  const text = container.textContent ?? "";
  expect(text).toContain("窓 3本（各4営業日）× 流し方 2通り。");
  expect(text).toContain("試した数 5（この問い合わせ 2・履歴の先行 3。同じStrategy「s1」の履歴 4行を読み、数えられない1行があります）。 重ならない窓 2本（400日）で測り、重なる1本は使っていません。");
  expect(text).toContain("学び 1窓・評価 1窓（分け目 2025-02-01、またぐ窓 1本は除く）。 中央値の順位相関（Spearman）—（3本未満）。 学びの中央値がいちばん大きい「#0 1,000,000円」は評価で 1位／2本。");
  expect(text).toContain("#0 1,000,000円 と #1 100,000円: 3本のうち1本で約定が分かれた（INSTRUMENTS 1本）。");
  expect(text).toContain("価格が途切れたまま持ち続けた保有のある窓があります: #0 1,000,000円 2窓、#1 100,000円 2窓。");
  expect(text).toContain("流せない流し方が1本あるので値を出しません");
  expect(text).toContain("上場廃止");
});

it("reads the portfolio result in English, with no Japanese and no key showing through", async () => {
  setLang("en");
  stub(saved(result));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("Distribution of results by window");
  const text = container.textContent ?? "";
  expect(text).toContain("Query result");
  expect(text).toContain("3 windows (4 trading days each) × 2 ways to run.");
  expect(text).toContain("Number tried: 5 (this query 2 · earlier in the history 3. Read 4 lines of the history of the same Strategy “s1”, with 1 lines that could not be counted). Measured on 2 non-overlapping windows (400 days); the 1 overlapping windows are not used.");
  expect(text).toContain("Among those tried, the largest annualized Sharpe is “#0 ¥1,000,000” (1.5).");
  expect(text).toContain("Learning 1 windows, test 1 windows (split at 2025-02-01; the 1 windows that straddle it are excluded). Rank correlation of the medians (Spearman): — (fewer than 3 runs). The run with the largest learning median, “#0 ¥1,000,000”, ranks 1 of 2 in the test.");
  expect(text).toContain("#0 ¥1,000,000 and #1 ¥100,000: the fills differ in 1 of 3 windows (INSTRUMENTS: 1).");
  expect(text).toContain("2024-01-04 to 2024-12-27");
  expect(text).toContain("Some windows have holdings that were kept while their prices stopped: #0 ¥1,000,000: 2 windows, #1 ¥100,000: 2 windows.");
  expect(text).toContain("1 run cannot be run, so no value is shown");
  expect(text).toContain("delisting");
  expect(text).toContain("Recorded run");
  expect(text).toContain("The result differs from the record");
  expect(text).toMatch(/Run at.*\(a query from screen, 7\.3 s\./);
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

it("reads the search table's notes in English", async () => {
  setLang("en");
  stub(saved({ columns: ["code", "n"], rows: [["1301", 1]], total_rows: 1, truncated: false, codes_not_stocks: ["JP_1489"], exit_notes: [{ exit: "s.close < 1", kind: "never", role: "exit1", message: "never holds" }], tables: [{ name: "by_month", columns: ["m"], rows: [["01"]], total_rows: 1, total_groups: 12, truncated: true }] }, "search"));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("1 row");
  const text = container.textContent ?? "";
  expect(text).toContain("Of the instruments you wrote, 1489 are not domestic common stocks");
  expect(text).toContain("outside the population");
  expect(text).toContain("About the exits: these are the conditions you wrote");
  expect(text).toContain("Exit s.close < 1 (exit1): never holds");
  expect(text).toContain("Showing 1 of 12 groups");
  expect(screen.getByRole("table", { name: "Overall" })).toBeTruthy();
  // The 「?」 beside 母集団 names the handbook's glossary entry, which stays Japanese.
  expect(text.replace(/母集団/g, "")).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

// ---- the FX and crypto results (旧番号 2033): the numbers of a trial, a bar table, a search, several pairs and a run of varied names.
const fxSide = {
  trades: 4, wins: 3, losses: 1, win_rate: 0.75, sum_return: 0.012, mean_return: 0.003, median_return: 0.002, mean_win: 0.006, mean_loss: -0.004, profit_factor: 4.5,
  best: 0.01, worst: -0.004, max_drawdown: 0.004, mean_bars: 12.5, reasons: { STOP: 1, TAKE: 2, MAX_BARS: 1 },
  sum_pips: 12.3, mean_pips: 3.1, median_pips: 2, mean_win_pips: 6, mean_loss_pips: -4, best_pips: 10, worst_pips: -4, max_drawdown_pips: 4,
};
const trial = (extra: Record<string, unknown> = {}) => ({
  kind: "fx_trial", pair: "USD_JPY", frame: "m5",
  columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return", "pips", "entry_spread_pips"],
  rows: [
    ["2026-01-05T00:00:00Z", "long", 150, "2026-01-05T01:00:00Z", 150.1, "TAKE", 12, 0.0006, 10, 0.3],
    ["2026-02-05T00:00:00Z", "short", 151, "2026-02-05T01:00:00Z", 151.04, "STOP", 8, -0.0003, -4, 0.5],
  ],
  total_rows: 4, truncated: true,
  summary: { all: fxSide, long: fxSide, short: null },
  monthly: { columns: ["month", "trades", "sum_return", "sum_pips"], rows: [["2026-01", 3, 0.01, 10], ["2026-02", 1, 0.002, 2.3]] },
  open_position: { side: "short", entry_time: "2026-03-01T00:00:00Z", entry_price: 151, last_time: "2026-03-01T01:00:00Z", last_price: 150.5, unrealised_return: 0.003, unrealised_pips: 5 },
  pip_size: 0.01, fx_data: { last_stored_bar: "2026-02-10T00:00:00Z", period_end: "2026-03-01T00:00:00Z" }, outside_hours: 2,
  bars_in_period: 1000, flat_bars: 3, unknown_entries: 5, unknown_exits: 1, unknown_levels: 2, conflicts: 1, unfilled: 1, held: null, notes: ["note of the Service"],
  ...extra,
});
const slippage = { pair: "USD_JPY", from: Date.parse("2026-01-01T00:00:00Z"), to: Date.parse("2026-03-01T00:00:00Z"),
  signals: { count: 2, mean_pips: 0.4, max_pips: 0.9, min_pips: 0, hours: [{ hour: 9, count: 2, mean_pips: 0.4, max_pips: 0.9, min_pips: 0 }] },
  orders: { count: 0, mean_pips: null, max_pips: null, min_pips: null, hours: [] }, days_read: 3, lines_unreadable: 0, notes: [] };
const stubRouted = (value: SavedResult) => vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(String(url).includes("/api/fx/slippage") ? slippage : value), { status: 200, headers: { "content-type": "application/json" } })));
const fxQuery = { kind: "fx_trial", from: "2026-01-01", to: "2026-05-01", slippage_bps: 0, order: "desc" };

it("reads an FX trial in Japanese as it was", async () => {
  stubRouted(saved(trial(), "fx_trial", fxQuery));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("この結果の数字の読み方");
  const text = container.textContent ?? "";
  expect(text).toContain("USD/JPY の5分足。取引は4回（期間の足は1000本）。勝率 75.0% は、4回の取引から見ると 95% の幅で");
  expect(text).toContain("買いと売りが同じ足で点いて見送った足 1本、入る条件の値が分からない足 5本、損切り・利確の幅が分からず見送った足 2本、出る条件の値が分からず持ち続けた足 1本、次の足がなく建てられなかった判断 1回、動かす時間帯の外で建てなかった入り 2回。");
  expect(text).toContain("12.3 pips（1.20%）");
  expect(text).toContain("損切り 1、利確 2、足数の上限 1");
  expect(text).toContain("この通貨ペアのFXの足がまだないため、取引はありません。足はデータ設定のプロバイダーから取り込みます。");
  expect(text).toContain("滑り（slippage?）0 の試算です。");
  expect(text).toContain("最後の足でまだ持っている建玉: 売りから、2026-03-01T00:00:00Z に 151、最後の値 150.5（5.0 pips（0.30%））。上の成績には入っていません。");
  expect(text).toContain("保存されている足は 2026-02-10 09:00 までです（期間の終わりは 2026-03-01 09:00）。");
  expect(text).toContain("取引の表（4回のうち、新しい2回）");
  expect(text).toContain("月ごとの表（2か月）");
  expect(text).toContain("期間を前半・後半に分けた成績");
  expect(text).toContain("前半（2026-01-01〜2026-02-28）");
  await screen.findByText(/実測は 2026-01-01〜2026-03-01 の記録から/);
});

it("reads an FX trial in English, with no Japanese and no key showing through", async () => {
  setLang("en");
  stubRouted(saved(trial(), "fx_trial", fxQuery));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("How to read the numbers of this result");
  await screen.findByText(/Measured from the records of 2026-01-01 to 2026-03-01/);
  const text = container.textContent ?? "";
  expect(text).toContain("USD/JPY, 5-minute bars. Trades: 4 (bars in the period: 1000). The win rate of 75.0% from 4 trades has a 95% interval of");
  expect(text).toContain("Bars skipped because buy and sell lit on the same bar: 1, Bars where the entry condition's value is unknown: 5, Bars skipped because the stop and take widths are unknown: 2, Bars held on because the exit condition's value is unknown: 1, Decisions not entered for lack of a next bar: 1, Entries not made outside the trading hours: 2.");
  expect(text).toContain("12.3 pips (1.20%)");
  expect(text).toContain("Stop loss 1, Take profit 2, Bar limit 1");
  expect(text).toContain("This pair has no FX bars yet, so there are no trades. Bars are imported from Providers in the data setup.");
  expect(text).toContain("This trial assumes a slippage? of 0. A real order can fill at a worse price than the signal's. Measured slippage is in 'Slippage and spread by hour' below.");
  expect(text).toContain("Position still held at the last bar: From sell, entered at 151 on 2026-03-01T00:00:00Z, last price 150.5 (5.0 pips (0.30%)). Not included in the results above.");
  expect(text).toContain("Stored bars end at 2026-02-10 09:00 (the period ends at 2026-03-01 09:00).");
  expect(text).toContain("Trade table (latest 2 of 4 trades)");
  expect(text).toContain("Monthly table (months: 2)");
  expect(text).toContain("First half (2026-01-01 to 2026-02-28)");
  expect(text).toContain("9:00");
  expect(screen.getByRole("table", { name: "Results by side" })).toBeTruthy();
  expect(screen.getByRole("img", { name: /Bars of the monthly P\/L \(months: 2, total \+12\.3 pips\)/ })).toBeTruthy();
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

it("reads a crypto trial in English with the yen as its pips", async () => {
  setLang("en");
  const query = { kind: "fx_trial", asset: "gmo.crypto.btcjpy.m1", from: "2026-01-01", to: "2026-03-01", slippage_bps: 3, spread_bps: 5, carry_bps_per_day: 2 };
  stubRouted(saved(trial({ pair: "BTC_JPY", pip_size: 1, held: { first_day: "2026-01-01T00:00:00Z", last_day: "2026-03-01T00:00:00Z", minutes: 500 }, open_position: null, fx_data: undefined }), "fx_trial", query));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("How to read the numbers of this result");
  const text = container.textContent ?? "";
  expect(text).toContain("This is a trial on a crypto asset. Assumed spread: 5 bps");
  expect(text).toContain("¥12.3 (1.20%)");
  expect(text).toContain("2026-01-01 to 2026-03-01 (1-minute bars: 500)");
  expect(text).not.toContain("slippage? of 0");
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

it("reads the bars and the search of a pair in English", async () => {
  setLang("en");
  const bars = {
    kind: "fx_bars", pair: "USD_JPY", frame: "h1", columns: ["t", "close"], rows: [["2026-01-05T00:00:00Z", 150]], total_rows: 40, bars_in_period: 90, truncated: true, pip_size: 0.01,
    summary: { bars: 40, minutes: 2400, crossed: 1, spread_close: { mean: 0.003, max: 0.01 }, range_mid_mean: 0.2,
      open_to_close_mid: { mean: 0.001, std: 0.1, up: 20, down: 19, flat: 1, mean_pips: 0.1, std_pips: 10 } },
    held: { first_day: "2026-01-01T00:00:00Z", last_day: "2026-03-01T00:00:00Z", minutes: 500 }, notes: ["a note"],
  };
  stub(saved(bars, "fx_bars"));
  const first = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("How to read the columns");
  let text = first.container.textContent ?? "";
  expect(text).toContain("USD/JPY, 1-hour bars. Bars matching the conditions: 40 (bars in the period: 90, in the table: 1).");
  expect(text).toContain("ASK − BID (close)mean 0.3 pips (0.003), max 1.0 pips (0.01)");
  expect(text).toContain("mean 0.1 pips (0.1%), standard deviation 10.0 pips (10%) (up 20, down 19, flat 1)");
  expect(text).toContain("up 20, down 19, flat 1");
  expect(text).toContain("Bars where ASK is below BID1 bar");
  expect(text).not.toMatch(written);
  cleanup();
  const search = { kind: "fx_search", pair: "USD_JPY", frame: "m5", columns: ["day", "n"], rows: [["2026-01-05", 3]], total_rows: 7, total_groups: 2, truncated: true, bars_in_period: 90, unknown_rows: 4, bars_evaluated: 86, horizon: 1, held: null, notes: ["a note"] };
  stub(saved(search, "fx_search"));
  const second = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("How to read the columns");
  text = second.container.textContent ?? "";
  expect(text).toContain("USD/JPY, 5-minute bars. Bars matching the condition: 7 (bars in the period: 90, bars where the condition's value is unknown: 4, groups: 2, groups in the table: 1).");
  expect(text).toContain("This pair has no bars yet");
  expect(screen.getByRole("table", { name: "Aggregates" })).toBeTruthy();
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

it("reads the pairs of a trial and the runs of varied names in English", async () => {
  setLang("en");
  const pairSide = { trades: 5, wins: 3, losses: 2, win_rate: 0.6, sum_return: 0.01, mean_return: 0.002, sum_pips: 20, mean_pips: 4, gross_profit: 0.03, gross_loss: -0.02, profit_factor: 1.5, mean_bars: 1 };
  const pairs = {
    kind: "fx_trial_pairs", frame: "m5", summary: { all: pairSide, long: pairSide, short: null },
    monthly: { columns: ["month", "trades", "sum_return", "sum_pips"], rows: [["2026-01", 5, 0.01, 20]] },
    pairs: [
      { asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, trades: 3, summary: { all: fxSide, long: null, short: null },
        open_position: { side: "long", entry_time: "2026-03-01T00:00:00Z", entry_price: 151, last_time: "x", last_price: 151.2, unrealised_return: 0.001, unrealised_pips: 2 },
        unknown_entries: 0, unknown_exits: 0, held: { first_day: "2026-01-01T00:00:00Z", last_day: "2026-03-01T00:00:00Z", minutes: 5 } },
      { asset: "gmo.fx.eurjpy.m1", pair: "EUR_JPY", pip_size: 0.01, trades: 2, summary: { all: fxSide, long: null, short: null }, open_position: null, unknown_entries: 0, unknown_exits: 0, held: null },
    ],
    notes: ["a note"],
  };
  stub(saved(pairs, "fx_trial_pairs"));
  const first = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("How to read the numbers of this result");
  let text = first.container.textContent ?? "";
  expect(text).toContain("The same rule was tried on 2 pairs (5-minute bars). Trades in total: 5.");
  expect(text).toContain("Positions still held at the last bar (not included in the results above): USD/JPY From buy (2.0 pips (0.10%)).");
  expect(text).toContain("The total pips adds the pairs as they are");
  expect(text).toContain("No bars yet");
  expect(screen.getByRole("table", { name: "Results by pair" })).toBeTruthy();
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
  cleanup();
  const vary = {
    kind: "fx_trial_vary", pair: "USD_JPY", frame: "h4", total_runs: 20, runs: { columns: [], rows: [] }, notes: ["a note"],
    refine: { by: "sum_pips", stages: 2, around: 3, min_trades: 20, done: [{ stage: 0, around: [], runs: 12 }, { stage: 1, around: [], runs: 8 }] },
  };
  const query = { kind: "fx_trial_vary", vary: [{ name: "fast", values: [5, 10, 15] }, { name: "slow", values: [20, 30, 40, 50] }] };
  stub(saved(vary, "fx_trial_vary", query));
  const second = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("Assumptions and how to read");
  text = second.container.textContent ?? "";
  expect(text).toContain("USD/JPY, 4-hour bars. The same rule was run on fast (3 values) × slow (4 values) = 12 runs, then refined around the good places (rounds: 1) with 8 runs, 20 runs in all.");
  expect(text).toContain("Places refined automatically (rounds: 1)");
  expect(text).toContain("Table of runs (runs: 0)");
  expect(text.replace("損益の合計（pips）", "")).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});
