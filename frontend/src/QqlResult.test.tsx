import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { dropAllFx, useKeptFx } from "./compareStore";
import QqlResult, { Comparisons, cell, extent, heldSpan, runLabel, winInterval } from "./QqlResult";
import { formatValue } from "./QqlCharts";
import { percent } from "./strategyLabels";
import type { ChartDefinition, Distribution, PortfolioResult, PortfolioRun, SavedResult } from "./api";

afterEach(() => {
  act(() => dropAllFx());
  vi.unstubAllGlobals();
});

const ID = "a".repeat(64);
const dist = (median: number): Distribution => ({ count: 3, mean: median, min: median - 0.1, p05: median - 0.08, p25: median - 0.05, median, p75: median + 0.05, p95: median + 0.08, max: median + 0.1, positive: 1 });
const run = (cash: string, median: number): PortfolioRun => ({
  initial_cash: cash, settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 5 }, max_positions: 10,
  total_return: dist(median), maximum_drawdown: dist(0.1), budget_capw_return: dist(0.05), sells: dist(10), trade_win_rate: dist(0.5),
  beats: { mkt_capw_return: 0.67, budget_capw_return: 1 }, rank_corr_sells_return: -0.5,
  sell_reasons: [
    { reason: "s.close < position.entry_price * 0.95", sells: 7, trades: 7, trade_win_rate: 0, mean_trade_return: -0.06, trades_per_window: dist(2) },
    { reason: "exit1", sells: 3, trades: 0, trade_win_rate: null, mean_trade_return: null, trades_per_window: dist(0) },
  ],
});
const windows = [["2024-01-04", "2024-12-27", "learn"], ["2024-02-01", "2025-01-30", null], ["2025-03-03", "2026-02-27", "test"]] as const;
const result: PortfolioResult = {
  kind: "portfolio", windows: 3, sessions: 4,
  runs: [run("1000000", 0.3), run("100000", 0.1)],
  benchmarks: { mkt_capw_return: dist(0.08), budget_capw_return: dist(0.05) },
  rows: windows.map(([from, to, part], w) => ({
    from, to, part, mkt_capw_return: 0.08, budget_capw_return: 0.05,
    runs: [0.3, 0.1].map(m => ({
      total_return: m + w * 0.05, maximum_drawdown: 0.1, final_equity: 1, fills: 10, buys: 5, sells: 5, trades: 4,
      trade_win_rate: 0.5, mean_trade_return: 0.01, budget_capw_return: 0.05, sell_reason_trades: [w + 1, 0],
    })),
  })),
  split: {
    at: "2025-02-01", learn_windows: 1, test_windows: 1, across: 1,
    runs: [{ learn: dist(0.3), test: dist(0.4) }, { learn: dist(0.1), test: dist(0.2) }],
    rank_corr_medians: null,
    best_in_learn: { run: 0, learn_median: 0.3, test_median: 0.4, test_place: 1, runs: 2 },
  },
};
const saved: SavedResult = {
  at: "2026-10-25T12:00:00Z", caller: "ai", query_id: ID, elapsed_ms: 7300, result_digest: "d",
  query: { kind: "portfolio", strategy: { definition: {} }, source: { id: "s1", version: 2 }, period: { from: "2024-01-04", to: "2026-10-23" } },
  result,
  series_runs: 2,
};
const at = (w: number) => `${windows[w][0]}〜${windows[w][1]}`;
const part = (w: number) => windows[w][2] ?? "none";
/** The charts the Service defines for `result` (qrp_qql::charts), as the page reads them. */
const definitions: ChartDefinition[] = [
  {
    id: "distribution", kind: "dist", title: "窓ごとの成績の分布（3本、各4営業日）", unit: "percent",
    windows: windows.map((_, w) => ({ part: part(w), at: at(w) })),
    rows: [["1,000,000円", 0.3], ["100,000円", 0.1], ["市場（時価総額加重）", 0.08], ["予算内（時価総額加重）", 0.05]].map(([label, m]) => ({
      label: label as string, bench: (label as string).includes("時価総額") || undefined, p05: (m as number) - 0.08, p25: (m as number) - 0.05, median: m as number, p75: (m as number) + 0.05, p95: (m as number) + 0.08,
      values: windows.map((_, w) => (m as number) + w * 0.05),
    })),
  },
  ...[0, 1].map((r): ChartDefinition => ({
    id: `equity:${r}`, kind: "band", title: `資産曲線の束（${r ? "100,000円" : "1,000,000円"}、初期資金からの増減）`, unit: "percent",
    sessions: 4, windows: 3, at: [0, 1, 2, 3],
    band: { median: [0, 0.01, 0.2, 0.3], p05: [0, 0, null, 0.2], p95: [0, 0.02, 0.3, 0.4] },
    curves: windows.map((_, w) => ({ values: [0, 0.01 + r * 0.01, null, 0.3 + w * 0.05 - r * 0.2], part: part(w), at: at(w), total_return: 0.3 })),
  })),
  { id: "split", kind: "bars", title: "学びの部と評価の部の中央値（2025-02-01 で分ける）", unit: "percent", x: "流し方",
    categories: ["1,000,000円", "100,000円"], series: [{ name: "学びの部", values: [0.3, 0.1] }, { name: "評価の部", values: [0.4, null] }] },
  ...[0, 1].flatMap(r => [0, 1].map((k): ChartDefinition => ({
    id: `sell_reason_windows:${r}:${k}`, kind: "scatter", title: `窓ごと: 理由${k}`, unit: "percent", x: "取引数（件）", x_unit: "count", y: "窓の成績",
    points: windows.map((_, w) => ({ x: k === 0 ? w + 1 : 0, y: 0.1 + w * 0.05, part: part(w), at: at(w) })),
  }))),
];

/** The run of a run's chart (its equity bundle and sells), as the Service names it. */
const runOf = (id: string) => /^(?:equity|sell_reasons|sell_reason_windows):(\d+)/.exec(id)?.[1];

/** The Service: the saved result at `base` with its charts (whole, but each run's by id), and each run's charts. */
function service(base: string, value: SavedResult, charts = definitions) {
  const listed = charts.map(c => {
    const r = runOf(c.id);
    return r === undefined ? { ...c, data: `${base}/charts/${c.id}` }
      : { id: c.id, kind: c.kind, title: c.title, data: `${base}/charts/${c.id}`, run_charts: `${base}/charts/run:${r}` };
  });
  return vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === base) return json({ ...value, charts: listed });
    const run = path.startsWith(`${base}/charts/run:`) ? path.slice(`${base}/charts/run:`.length) : undefined;
    if (run !== undefined) return json({ charts: charts.filter(c => runOf(c.id) === run) });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  });
}

function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
}

it("names a run by what differs from the other runs", () => {
  expect(result.runs.map(r => runLabel(r, result.runs))).toEqual(["#0 1,000,000円", "#1 100,000円"]);
  const axes = [{ ...result.runs[0], labels: { k: 2, band: "top20" } }, { ...result.runs[0], labels: { k: 2.5, band: "top20" } }];
  expect(axes.map(r => runLabel(r, axes))).toEqual(["#0 k=2 band=top20", "#1 k=2.5 band=top20"]);
});

it("shows the deflated Sharpe ratio, and says why it cannot when the variance is not known", async () => {
  const deflated: PortfolioResult["deflated"] = {
    days: 120, windows_used: 3, windows_skipped: 3,
    trials: { this_query: 2, prior: 5, total: 7, family: "s1", lines_read: 4, lines_unreadable: 1 },
    runs: [{ labels: {}, sharpe_daily: 0.1, sharpe_annual: 1.58, skew: -0.2, kurtosis: 3.4 }, { labels: {}, sharpe_daily: 0.05, sharpe_annual: 0.79, skew: 0, kurtosis: 3 }],
    best: { run: 0, labels: {}, sharpe_daily: 0.1, sharpe_annual: 1.58, psr: 0.95, sr0_daily: 0.04, dsr: 0.88 },
    sr_variance_source: "runs",
    sr_variance_n: 2,
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, { ...saved, result: { ...result, deflated } }));
  const { unmount } = render(<QqlResult path={`/qql/${ID}`} />);
  const section = await screen.findByRole("region", { name: "多重検定の補正（Deflated Sharpe Ratio）" });
  expect(section.textContent).toContain("試した数 7（この問い合わせ 2・履歴の先行 5");
  expect(section.textContent).toContain("補正前 95% → 補正後 88%");
  expect(section.textContent).toContain("偶然の水準は2本のSharpeのばらつきから出しています。本数が少ないと偶然の水準は小さく出ます");
  expect(section.textContent).not.toContain("履歴の同じ標本");
  unmount();
  const kept: PortfolioResult["deflated"] = { ...deflated, trials: { ...deflated.trials, sharpes_from_history: 3 }, sr_variance_source: "runs_and_history" };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, { ...saved, result: { ...result, deflated: kept } }));
  const again = render(<QqlResult path={`/qql/${ID}`} />);
  const withHistory = await screen.findByRole("region", { name: "多重検定の補正（Deflated Sharpe Ratio）" });
  expect(withHistory.textContent).toContain("履歴の同じ標本（同じ窓）で測った3本のSharpeも使っています");
  again.unmount();
  const unknown: PortfolioResult["deflated"] = { ...deflated, best: { ...deflated.best!, sr0_daily: null, dsr: null }, sr_variance_source: "unavailable" };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, { ...saved, result: { ...result, deflated: unknown } }));
  render(<QqlResult path={`/qql/${ID}`} />);
  const none = await screen.findByRole("region", { name: "多重検定の補正（Deflated Sharpe Ratio）" });
  expect(none.textContent).toContain("偶然の水準と補正後の確率は出せません（Sharpeを出せる流し方が2本未満");
});

it("says why the corrected probability is missing when the history had lines it could not count", async () => {
  const torn: PortfolioResult["deflated"] = {
    days: 120, windows_used: 3, windows_skipped: 3,
    trials: { this_query: 2, prior: 5, total: 7, family: "s1", lines_read: 4, lines_unreadable: 2, complete: false },
    runs: [{ labels: {}, sharpe_daily: 0.1, sharpe_annual: 1.58, skew: -0.2, kurtosis: 3.4 }, { labels: {}, sharpe_daily: 0.05, sharpe_annual: 0.79, skew: 0, kurtosis: 3 }],
    best: { run: 0, labels: {}, sharpe_daily: 0.1, sharpe_annual: 1.58, psr: 0.95, sr0_daily: null, dsr: null, dsr_unavailable: "履歴に数えられなかった行があり、試した数が分かりません" },
    sr_variance_source: "runs",
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, { ...saved, result: { ...result, deflated: torn } }));
  render(<QqlResult path={`/qql/${ID}`} />);
  const section = await screen.findByRole("region", { name: "多重検定の補正（Deflated Sharpe Ratio）" });
  expect(section.textContent).toContain("数えられない2行があります");
  expect(section.textContent).toContain("確率は出せません（履歴に数えられなかった行があり、試した数が分かりません）");
});

it("gives the best learner no place when the evaluation part has no result of it", async () => {
  const noTest: SavedResult = { ...saved, result: { ...result, split: { ...result.split!, best_in_learn: { run: 0, learn_median: 0.3, test_median: null, test_place: null, runs: 2 } } } };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, noTest));
  render(<QqlResult path={`/qql/${ID}`} />);
  const split = await screen.findByRole("region", { name: "学びの部と評価の部" });
  expect(split.textContent).toContain("学びの中央値がいちばん大きい「#0 1,000,000円」は評価の成績がなく、順位は付きません");
  expect(split.textContent).not.toContain("位／");
});

it("draws the saved portfolio: the windows' returns, the curves, the split and the sells by reason", async () => {
  const fetch = service(`/api/qql/results/${ID}`, saved);
  vi.stubGlobal("fetch", fetch);
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  const dist = await screen.findByRole("region", { name: "窓ごとの成績の分布" });
  // One dot per window per run and per benchmark, coloured by the window's part.
  await within(dist).findByRole("img");
  expect(dist.querySelectorAll("circle.qql-dot")).toHaveLength(3 * 4);
  expect(dist.querySelectorAll("circle.qql-learn")).toHaveLength(4);
  expect(dist.querySelectorAll("circle.qql-test")).toHaveLength(4);
  expect(within(dist).getAllByRole("row")[1].textContent).toContain("30%");
  // The bundle: one curve per window and the median; an unknown value breaks the line and the band.
  const bundle = screen.getByRole("region", { name: "資産曲線の束" });
  await within(bundle).findByRole("img", { name: /1,000,000円/ });
  const curves = bundle.querySelectorAll("path.qql-curve");
  expect(curves).toHaveLength(3);
  expect(curves[0].getAttribute("d")!.match(/M/g)).toHaveLength(2);
  expect(curves[0].classList.contains("qql-learn")).toBe(true);
  expect(bundle.querySelectorAll("path.qql-band")).toHaveLength(2);
  expect(bundle.querySelector("path.qql-curve-median")).toBeTruthy();
  fireEvent.change(within(bundle).getByRole("combobox"), { target: { value: "1" } });
  await within(bundle).findByRole("img", { name: /100,000円/ });
  expect(screen.getByRole("heading", { name: "売りの理由（#1 100,000円）" })).toBeTruthy();
  const split = screen.getByRole("region", { name: "学びの部と評価の部" });
  expect(split.textContent).toContain("学びの中央値がいちばん大きい「#0 1,000,000円」は評価で 1位／2本");
  // Two bars for the first run, one for the second (its evaluation median is unknown).
  expect((await within(split).findByRole("img")).querySelectorAll("rect.qql-bar")).toHaveLength(3);
  const sells = screen.getByRole("region", { name: "売りの理由（#1 100,000円）" });
  expect(within(sells).getAllByRole("row")[2].textContent).toContain("exit1");
  expect((await within(sells).findByRole("img", { name: "窓ごと: 理由0" })).querySelectorAll("circle.qql-dot")).toHaveLength(3);
  fireEvent.click(within(sells).getAllByRole("button", { name: "窓の成績と並べる" })[1]);
  await within(sells).findByRole("img", { name: "窓ごと: 理由1" });
  expect(container.textContent).toContain("AI");
  // The result once, then the shown run's charts (its bundle and sells) once per run.
  expect(fetch.mock.calls.map(c => String(c[0]))).toEqual(
    [`/api/qql/results/${ID}`, ...[0, 1].map(r => `/api/qql/results/${ID}/charts/run:${r}`)]);
});

it("says when the query has no saved result", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ error: { code: "NOT_FOUND", message: "この問い合わせの結果は保存されていません" } }, 404)));
  render(<QqlResult path={`/qql/${ID}`} />);
  expect((await screen.findByRole("alert")).textContent).toContain("保存されていません");
});

it("finds the extent of many values without spreading them", () => {
  const many = Array.from({ length: 1_250_000 }, (_, i) => (i % 1000) / 1000);
  expect(extent(many, 1)).toEqual([0, 1]);
  expect(extent([null, -0.5, Number.NaN, 2], 0)).toEqual([-0.5, 2]);
});

it("shows a whole number exactly and other numbers to 6 significant digits", () => {
  expect(cell(2_777_962)).toBe("2777962");
  expect(cell(0.0123456789)).toBe("0.0123457");
  expect(cell(null)).toBe("—");
  expect(cell("2024")).toBe("2024");
});

it("draws a template's tables and its expanded search beside the main table", async () => {
  const feature: SavedResult = {
    ...saved, query: { kind: "feature", period: { from: "2022-11-01", to: "2026-09-24" } }, series_runs: 0,
    result: {
      columns: ["days", "ic_mom20", "n"], rows: [[940, 0.0123456789, 2_777_962]], total_rows: 2_777_962, truncated: false,
      tables: [
        { name: "ic_by0", columns: ["year(date)", "ic_mom20"], rows: [[2023, 0.02], [2024, -0.01]], total_groups: 2, truncated: false },
        { name: "q_mom20", columns: ["bucket(mom20, 5)", "n", "q"], rows: [[1, 555_593, -0.001]], total_groups: 5, truncated: true },
      ],
      expanded: { kind: "search", let: { mom20: "pct_change(s.adj_close, 20)" } },
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, feature, [
    { id: "ic_by0:ic_mom20", kind: "bars", title: "ic_mom20 = rank_corr(mom20, xr)（year(date) ごと）", unit: "plain", x: "year(date)",
      categories: ["2023", "2024"], series: [{ name: "ic_mom20", values: [0.02, -0.01] }] },
  ]));
  render(<QqlResult path={`/qql/${ID}`} />);
  const main = await screen.findByRole("table", { name: "全体" });
  // A table's charts are drawn above it.
  const ic = await within(screen.getByRole("region", { name: "ic_by0" })).findByRole("img");
  expect(ic.querySelectorAll("rect.qql-bar")).toHaveLength(2);
  expect(ic.textContent).toContain("0.02");
  expect(within(main).getAllByRole("row")[1].textContent).toBe("9400.01234572777962");
  const byYear = screen.getByRole("table", { name: "ic_by0" });
  expect(within(byYear).getAllByRole("row")).toHaveLength(3);
  const q = screen.getByRole("region", { name: "q_mom20" });
  expect(q.textContent).toContain("5グループのうち1グループを表示");
  expect(within(q).getAllByRole("row")[1].textContent).toContain("555593");
  expect(screen.getByText("展開した検索")).toBeTruthy();
  expect(document.querySelector(".qql-expanded pre")!.textContent).toContain("pct_change(s.adj_close, 20)");
});

it("says which codes written are outside the population (ETF・REIT…), not a silent 0 rows", async () => {
  const search: SavedResult = {
    ...saved, query: { kind: "search", codes: ["JP_1306", "JP_7203"] }, series_runs: 0,
    result: { columns: ["code"], rows: [["JP_7203"]], total_rows: 1, truncated: false, codes_not_stocks: ["JP_1306"] },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, search, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const note = await screen.findByRole("note");
  expect(note.textContent).toContain("1306 は、内国株の普通株ではない銘柄（ETF・ETN・REIT など）");
  expect(note.textContent).toMatch(/母集団.*の外なので行が出ません/);
  expect(within(note).getByRole("link")).toHaveAttribute("href", expect.stringContaining("12-glossary.html"));
});

it("tells what an exit_return exit cannot take, and that the values are the same", async () => {
  const search: SavedResult = {
    ...saved, query: { kind: "search" }, series_runs: 0,
    result: {
      columns: ["n"], rows: [[4]], total_rows: 4, truncated: false,
      exit_notes: [
        { exit: "x", kind: "bars_held", role: "exit_held", condition: "position.bars_held >= 9", message: "`position.bars_held >= 9` は成り立ちません。horizon 10 では、売りを判定する日の position.bars_held は 0 から 8 までです" },
        { exit: "x", kind: "snapshot_unknown", snapshot: "mid", positions: 24, unknown: 4, message: "24 件の保有のうち 4 件は、判断の日に position.snap.mid が分かりませんでした" },
      ],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, search, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const note = await screen.findByRole("note", { name: "出口について" });
  expect(note.textContent).toContain("表の値は、この前提で計算したものです");
  // The condition is code, without its backticks.
  expect(within(note).getByText("position.bars_held >= 9", { selector: "code" })).toBeInTheDocument();
  expect(note.textContent).not.toContain("`");
  expect(within(note).getAllByRole("listitem")).toHaveLength(2);
  expect(note.textContent).toContain("position.bars_held >= 9");
  expect(note.textContent).toContain("24 件の保有のうち 4 件");
});

it("shows no exit note when the answer has none", async () => {
  const search: SavedResult = {
    ...saved, query: { kind: "search" }, series_runs: 0,
    result: { columns: ["n"], rows: [[4]], total_rows: 4, truncated: false },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, search, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText(/4行/);
  expect(screen.queryByRole("note", { name: "出口について" })).toBeNull();
});

it("draws the bars of a currency pair: the numbers of every bar that passed, then the bars shown", async () => {
  const bars: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_bars", asset: "gmo.fx.usdjpy.m1", frame: "h1", from: "2024-02-29T06:00:00+09:00", to: "2024-03-01T06:00:00+09:00" },
    result: {
      kind: "fx_bars", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "h1",
      columns: ["t", "bid_close", "ask_close", "minutes"],
      rows: [["2024-02-29T06:00+09:00", 150.07, 150.072, 60], ["2024-02-29T07:00+09:00", 150.13, 150.132, 60]],
      total_rows: 24, bars_in_period: 24, truncated: true,
      summary: { bars: 24, minutes: 1440, crossed: 0, spread_close: { mean: 0.002, max: 0.003 }, range_mid_mean: 0.099,
        open_to_close_mid: { mean: 0.000393, std: 0.00001, up: 24, down: 0, flat: 0 } },
      held: { first_day: "2024-02-29T06:00+09:00", last_day: "2024-03-01T06:00+09:00", minutes: 2880 },
      notes: ["時刻は足の始まり（日本時間）"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, bars, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const table = await screen.findByRole("table", { name: "足" });
  expect(within(table).getAllByRole("row")).toHaveLength(3);
  expect(within(table).getAllByRole("row")[1].textContent).toBe("2024-02-29T06:00+09:00150.07150.07260");
  const page = document.querySelector(".qql-page")!.textContent!;
  expect(page).toContain("USD/JPY の1時間足。条件に合う足は24本（期間の足は24本、表は2本）");
  expect(page).toContain("平均 0.002、最大 0.003");
  expect(page).toContain("平均 0.0393%、標準偏差 0.001%（上げ 24本、下げ 0本、同じ 0本）");
  expect(page).toContain("2024-02-29〜2024-03-01（1分足 2880本）");
  expect(page).toContain("2024-02-29T06:00:00+09:00〜2024-03-01T06:00:00+09:00");
  expect(page).toContain("時刻は足の始まり（日本時間）");
});

it("writes the moves of a currency pair in pips first when the Service gives the pip size and the pips", async () => {
  const bars: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_bars", asset: "gmo.fx.usdjpy.m1", frame: "h1", from: "2024-02-29T06:00:00+09:00", to: "2024-03-01T06:00:00+09:00" },
    result: {
      kind: "fx_bars", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "h1", pip_size: 0.01,
      columns: ["t", "bid_close", "ask_close", "minutes"], rows: [], total_rows: 24, bars_in_period: 24, truncated: false,
      summary: { bars: 24, minutes: 1440, crossed: 0, spread_close: { mean: 0.002, max: 0.003 }, range_mid_mean: 0.099,
        open_to_close_mid: { mean: 0.000393, std: 0.00001, up: 24, down: 0, flat: 0, mean_pips: 5.9, std_pips: 0.15 } },
      held: null, notes: [],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, bars, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByRole("table", { name: "足" });
  const page = document.querySelector(".qql-page")!.textContent!;
  // A price difference is divided by the pip size on the screen; a ratio needs the pips the Service counted from each price.
  expect(page).toContain("平均 0.2 pips（0.002）、最大 0.3 pips（0.003）");
  expect(page).toContain("平均 9.9 pips（0.099）");
  expect(page).toContain("平均 5.9 pips（0.0393%）、標準偏差 0.1 pips（0.001%）");
});

it("draws a search over the bars of a currency pair: the bars that passed, then the groups", async () => {
  const search: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_search", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2024-02-29T06:00+09:00", to: "2024-03-02T06:00+09:00" },
    result: {
      kind: "fx_search", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "m15",
      columns: ["hour(time)", "mean", "n"], rows: [[9, 0.00012, 8], [10, -0.00003, 8]],
      total_rows: 120, total_groups: 24, truncated: true, bars_in_period: 192, unknown_rows: 2, bars_evaluated: 192, horizon: 4,
      held: { first_day: "2024-02-29T06:00+09:00", last_day: "2024-03-01T06:00+09:00", minutes: 2880 },
      notes: ["measure は次の足の始値で入り、h 本あとの足の終値で出たときの値"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, search, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const table = await screen.findByRole("table", { name: "集計" });
  expect(within(table).getAllByRole("row")).toHaveLength(3);
  const page = document.querySelector(".qql-page")!.textContent!;
  expect(page).toContain("USD/JPY の15分足。条件に合う足は120本（期間の足は192本、条件の値が分からない足は2本、24グループ、表は2グループ）");
  expect(page).toContain("2024-02-29〜2024-03-01（1分足 2880本）");
  expect(page).toContain("measure は次の足の始値で入り");
});

it("draws one rule tried on several pairs: the pairs together, each pair, and the months, with no trades table", async () => {
  const one = { trades: 3, wins: 2, losses: 1, win_rate: 2 / 3, sum_return: 0.003, mean_return: 0.001, median_return: 0.001, mean_win: 0.002, mean_loss: -0.001,
    profit_factor: 4, best: 0.002, worst: -0.001, max_drawdown: 0.001, mean_bars: 4, reasons: { STOP: 1, TAKE: 2, EXIT: 0, MAX_BARS: 0 },
    sum_pips: 45, mean_pips: 15, median_pips: 15, max_drawdown_pips: 15 };
  const together = { trades: 5, wins: 3, losses: 2, win_rate: 0.6, sum_return: 0.002, mean_return: 0.0004, sum_pips: 30, mean_pips: 6, gross_profit: 0.005, gross_loss: 0.003, profit_factor: 5 / 3, mean_bars: 4.4 };
  const pairs: SavedResult = {
    ...saved, caller: "ai", series_runs: 0,
    query: { kind: "fx_trial_pairs", assets: ["gmo.fx.usdjpy.m1", "gmo.fx.eurusd.m1"], strategy: { id: "s60", version: 2 }, from: "2025-01-01", to: "2026-01-01" },
    result: {
      kind: "fx_trial_pairs", frame: "h1",
      summary: { all: together, long: together, short: null },
      monthly: { columns: ["month", "trades", "sum_return", "sum_pips"], rows: [["2025-01", 3, 0.003, 45], ["2025-02", 2, -0.001, -15]] },
      pairs: [
        { asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, trades: 3, summary: { all: one, long: one, short: null }, open_position: null, unknown_entries: 0, unknown_exits: 0,
          held: { first_day: "2025-01-01T06:00+09:00", last_day: "2025-12-31T06:00+09:00", minutes: 370000 } },
        { asset: "gmo.fx.eurusd.m1", pair: "EUR_USD", pip_size: 0.0001, trades: 2, summary: { all: { ...one, trades: 2, sum_pips: -15, sum_return: -0.001 }, long: null, short: null },
          open_position: { side: "long", entry_time: "x", entry_price: 1.1, last_time: "y", last_price: 1.1005, unrealised_return: 0.00045, unrealised_pips: 5 }, unknown_entries: 0, unknown_exits: 0, held: null },
      ],
      notes: ["ペアを増やして成績の良いペアだけを選ぶと、試した数が増えます"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, pairs, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const whole = await screen.findByRole("table", { name: "全ペアの合計" });
  expect(within(whole).getAllByRole("row")).toHaveLength(3);
  expect(within(whole).getAllByRole("row")[1].textContent).toContain("全体53260.0%");
  const each = within(screen.getByRole("table", { name: "ペアごとの成績" })).getAllByRole("row");
  expect(each.map(r => r.querySelector("td")?.textContent)).toEqual([undefined, "USD/JPY", "EUR/USD"]);
  expect(each[2].textContent).toContain("足がまだありません");
  const page = document.querySelector(".qql-page")!.textContent!;
  expect(page).toContain("2ペアの1時間足で同じ規則を試算しました。取引は合計5回です。");
  expect(page).toContain("USD/JPY、EUR/USD");
  expect(page).toContain("s60 版2");
  expect(page).toContain("最後の足でまだ持っている建玉（上の成績には入っていません）: EUR/USD 買いから");
  expect(screen.getByRole("img", { name: "月ごとの損益の棒（2か月、合計 +30.0 pips）" })).toBeInTheDocument();
  // Each pair's trades are in its own fx_trial: no trades table here.
  expect(screen.queryByRole("table", { name: "取引" })).toBeNull();
});

it("draws a trial on the bars of a currency pair: the numbers by side, the months, then the trades", async () => {
  const side = { trades: 2, wins: 1, losses: 1, win_rate: 0.5, sum_return: 0.0004, mean_return: 0.0002, median_return: 0.0002, mean_win: 0.001, mean_loss: -0.0006,
    profit_factor: 1.6667, best: 0.001, worst: -0.0006, max_drawdown: 0.0006, mean_bars: 5, reasons: { STOP: 1, TAKE: 1, EXIT: 0, MAX_BARS: 0 } };
  const trial: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2024-02-29T06:00+09:00", to: "2024-03-02T06:00+09:00" },
    result: {
      kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "m15",
      summary: { all: side, long: side, short: null },
      columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"],
      rows: [["2024-02-29T09:15+09:00", "long", 150.1, "2024-02-29T10:15+09:00", 150.25, "TAKE", 5, 0.001]],
      total_rows: 2, truncated: true,
      monthly: { columns: ["month", "trades", "sum_return", "sum_pips"], rows: [["2024-02", 1, 0.001, 15.000000000000568], ["2024-03", 1, -0.0006, -9.04]] },
      open_position: { side: "long", entry_time: "2024-03-02T05:45+09:00", entry_price: 150.3, last_time: "2024-03-02T05:45+09:00", last_price: 150.31, unrealised_return: 0.00007 },
      bars_in_period: 192, bars_evaluated: 192, flat_bars: 180, unknown_entries: 3, unknown_exits: 0, unknown_levels: 0, conflicts: 1, unfilled: 0,
      held: { first_day: "2024-02-29T06:00+09:00", last_day: "2024-03-01T06:00+09:00", minutes: 2880 },
      notes: ["判断は足の終値のあと、約定は次の足の始値"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, trial, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const sides = await screen.findByRole("table", { name: "向き別の成績" });
  // The trial asked no slippage: said on top, before the numbers (the default stays 0).
  expect(document.querySelector(".fx-trial-no-slip")?.textContent).toContain("0 の試算です");
  // The whole and the side that was asked for; no row for the side that was not.
  expect(within(sides).getAllByRole("row")).toHaveLength(3);
  expect(within(sides).getAllByRole("row")[2].textContent).toContain("買いから21150.0%");
  expect(within(sides).getAllByRole("row")[2].textContent).toContain("損切り 1、利確 1");
  const months = within(screen.getByRole("table", { name: "月ごと" })).getAllByRole("row");
  expect(months).toHaveLength(3);
  // Pips to one decimal and the returns as percentages, whatever digits the Service sent.
  expect(within(months[1]).getAllByRole("cell").map(c => c.textContent)).toEqual(["2024-02", "1", "0.10%", "15.0"]);
  expect(within(months[2]).getAllByRole("cell").map(c => c.textContent)).toEqual(["2024-03", "1", "-0.06%", "-9.0"]);
  // The months as bars from 0: a month that made money up and blue, one that lost down and orange.
  const bars = screen.getByRole("img", { name: "月ごとの損益の棒（2か月、合計 +6.0 pips）" });
  const rects = Array.from(bars.querySelectorAll("rect"));
  expect(rects.map(r => r.getAttribute("class"))).toEqual(["fx-monthly-win", "fx-monthly-loss"]);
  expect(rects.map(r => r.querySelector("title")!.textContent)).toEqual(["2024-02 +15.0 pips（1回）", "2024-03 -9.0 pips（1回）"]);
  expect(within(screen.getByRole("table", { name: "取引" })).getAllByRole("row")).toHaveLength(2);
  const page = document.querySelector(".qql-page")!.textContent!;
  expect(page).toContain("USD/JPY の15分足。取引は2回（期間の足は192本）。");
  // The tables have Japanese headings (the Service's names on their tooltips), fold away, and say how many trades they hold.
  expect(within(months[0]).getAllByRole("columnheader").map(c => c.textContent)).toEqual(["月", "取引", "損益の合計（%）", "損益の合計（pips）"]);
  expect(page).toContain("取引の表（2回のうち、最初の1回）");
  const trade = within(screen.getByRole("table", { name: "取引" })).getAllByRole("row")[1];
  expect(within(trade).getAllByRole("cell").map(c => c.textContent)).toContain("買いから");
  expect(within(trade).getAllByRole("cell").map(c => c.textContent)).toContain("利確");
  expect(within(sides).getAllByRole("row")[1].textContent).toContain("1.67");
  expect(within(sides).getAllByRole("row")[1].textContent).toContain("5.0本");
  expect(page).toContain("この結果の数字の読み方");
  expect(page).toContain("最後の足でまだ持っている建玉: 買いから");
  expect(page).toContain("買いと売りが同じ足で点いて見送った足 1本、入る条件の値が分からない足 3本。");
  expect(page).toContain("判断は足の終値のあと、約定は次の足の始値");
  // The period in two halves: the table cut, so by the months closed in.
  const halves = within(screen.getByRole("table", { name: "前半・後半" })).getAllByRole("row").slice(1).map(r => r.textContent);
  expect(halves).toEqual(["前半（2024-02-29〜2024-02-29）115.0 pips15.0 pips", "後半（2024-03-01〜2024-03-01）1-9.0 pips-9.0 pips"]);
  expect(page).toContain("決済した月で分けています");
});

it("draws where the runs of a comparison first fill differently", async () => {
  const compared: SavedResult = {
    ...saved,
    result: {
      ...result, split: undefined,
      compare: [{
        a: {}, b: {}, parted: 1, kinds: { INSTRUMENTS: 1 },
        first: [null, {
          fill_day: "2024-02-05", decision_day: "2024-02-02", kind: "INSTRUMENTS",
          a: { buys: 2, sells: 0, cash: "1000000" }, b: { buys: 1, sells: 0, cash: "100000" },
          differences: [{ instrument_id: "JP_7203", a: { quantity: 500, outcome: "BUY" }, b: { quantity: null, outcome: "ALLOCATION_SHARE_INSUFFICIENT" } }],
        }, null],
      }],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, compared));
  render(<QqlResult path={`/qql/${ID}`} />);
  const region = await screen.findByRole("region", { name: "流し方の比較（最初に約定が分かれた日）" });
  expect(region.textContent).toContain("3本のうち1本で約定が分かれた（INSTRUMENTS 1本）");
  const rows = within(region).getAllByRole("row");
  expect(rows).toHaveLength(2);
  expect(rows[1].textContent).toContain("2024-02-01〜2025-01-30");
  expect(rows[1].textContent).toContain("2024-02-02");
  expect(rows[1].textContent).toContain("2024-02-05");
  expect(rows[1].textContent).toContain("1,000,000円");
  expect(rows[1].textContent).toContain("7203 500（BUY）→ —（ALLOCATION_SHARE_INSUFFICIENT）");
});

it("names a comparison by its place when it has no run of its own, and keeps tables of the same name apart", async () => {
  const pair = { a: {}, b: {}, parted: 0, kinds: {}, first: [null, null, null] };
  render(<Comparisons result={{ ...result, compare: [pair, pair] }} labels={["1,000,000円", "100,000円"]} />);
  expect(screen.getByText(/100,000円: 3本のうち0本/)).toBeTruthy();
  expect(screen.getByText(/流し方3: 3本のうち0本/)).toBeTruthy();
  const twice: SavedResult = {
    ...saved, series_runs: 0, query: { kind: "search" },
    result: {
      columns: ["n"], rows: [[1]], total_rows: 1, truncated: false,
      tables: [0, 1].map(k => ({ name: "t", columns: ["n"], rows: [[k]], total_groups: 1, truncated: false })),
    },
  };
  vi.stubGlobal("fetch", vi.fn(async () => json(twice)));
  render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByRole("table", { name: "全体" });
  expect(screen.getAllByRole("region", { name: "t" })).toHaveLength(2);
});

it("draws one run by its id, with its own charts, and links the query's latest run", async () => {
  const RUN = "b".repeat(64);
  const fetch = service(`/api/qql/runs/${RUN}`, { ...saved, run_id: RUN });
  vi.stubGlobal("fetch", fetch);
  render(<QqlResult path={`/qql/run/${RUN}`} />);
  const bundle = await screen.findByRole("region", { name: "資産曲線の束" });
  await within(bundle).findByRole("img");
  expect(screen.getByRole("link", { name: "最新の実行" }).getAttribute("href")).toBe(`/qql/${ID}`);
  expect(screen.getByRole("link", { name: "固定のリンク" }).getAttribute("href")).toBe(`/qql/run/${RUN}`);
  expect(fetch.mock.calls.map(c => String(c[0]))).toEqual([`/api/qql/runs/${RUN}`, `/api/qql/runs/${RUN}/charts/run:0`]);
});

it("writes a chart's values in its unit", () => {
  expect(formatValue(0.123, "percent")).toBe(percent(0.123));
  expect(formatValue(2_777_962, "count")).toBe("2777962");
  expect(formatValue(0.000615, "plain")).toBe("0.000615");
  expect(formatValue(-0.00208, "plain")).toBe("-0.00208");
  expect(formatValue(null, "plain")).toBe("—");
});

it("draws a condition template's table by year (by0) with its chart", async () => {
  const signal: SavedResult = {
    ...saved, query: { kind: "condition", period: { from: "2022-11-01", to: "2026-09-24" } }, series_runs: 0,
    result: {
      columns: ["n", "signal", "random"], rows: [[1200, 0.012, 0.004]], total_rows: 1200, truncated: false,
      tables: [{ name: "by0", columns: ["year(date)", "n", "signal", "random"], rows: [[2023, 400, 0.01, 0.003], [2024, 800, 0.013, 0.005]], total_groups: 2, truncated: false }],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, signal, [
    { id: "by0:signal", kind: "bars", title: "signal = mean(exit_return)（year(date) ごと）", unit: "percent", x: "year(date)",
      categories: ["2023", "2024"], series: [{ name: "signal", values: [0.01, 0.013] }] },
  ]));
  render(<QqlResult path={`/qql/${ID}`} />);
  const by0 = await screen.findByRole("region", { name: "by0" });
  expect(within(by0).getAllByRole("row")).toHaveLength(3);
  expect(within(by0).getAllByRole("row")[2].textContent).toContain("2024");
  expect(within(by0).getByRole("img").querySelectorAll("rect.qql-bar")).toHaveLength(2);
});

it("says the code, the data's last day and whether the result still matches the recorded run", async () => {
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, {
    ...saved, code: "abc123", data_last_day: "2026-10-30", same_as_history: false,
    history: { at: "2026-10-25T12:00:00Z", caller: "ai", code: "old999", elapsed_ms: 7300, result_digest: "d0" },
  }));
  const { container } = render(<QqlResult path={`/qql/${ID}`} />);
  await screen.findByText("abc123");
  expect(container.textContent).toContain("2026-10-30");
  expect(screen.getByRole("note")).toHaveTextContent("結果が記録と違います");
});

it("shows the groups with the seeds' range and the difference from the baseline, and no values for a refused group", async () => {
  const groups = [
    { labels: { band: "none" }, runs: [0], refused: [], metrics: { total_return: { median: 0.1, p05: -0.2, median_range: [0.05, 0.15] }, beats: { mkt_capw_return: 0.5, budget_capw_return: 0.5 } }, diff: { median_of_differences: 0, difference_of_medians: 0, beats_baseline: 0 } },
    { labels: { band: "top20" }, runs: [1], refused: [{ run: 1, code: "DSL_INSUFFICIENT_HISTORY", message: "x" }], metrics: null, diff: null },
  ];
  const withGroups = { ...saved, result: { ...(saved.result as object), groups } };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, withGroups));
  render(<QqlResult path={`/qql/${ID}`} />);
  const section = await screen.findByRole("region", { name: "グループごとの比較" });
  expect(within(section).getByText("band=none")).toBeInTheDocument();
  expect(within(section).getByText(/流せない流し方が1本/)).toBeInTheDocument();
});

it("reads the months of a trial in pips, or in % from a Service without pips", async () => {
  const { monthBars } = await import("./FxMonthly");
  expect(monthBars({ columns: ["month", "trades", "sum_return", "sum_pips"], rows: [["2024-02", 3, 0.001, 15]] }))
    .toEqual({ unit: "pips", bars: [{ month: "2024-02", trades: 3, value: 15 }] });
  expect(monthBars({ columns: ["month", "trades", "sum_return"], rows: [["2024-02", 3, 0.001]] }))
    .toEqual({ unit: "%", bars: [{ month: "2024-02", trades: 3, value: 0.1 }] });
});

it("sets the slips measured beside the trial's hours (the calls written down and the manual market entries, apart)", async () => {
  const side = { trades: 2, wins: 1, losses: 1, win_rate: 0.5, sum_return: 0, mean_return: 0, median_return: 0, mean_win: 0, mean_loss: 0,
    profit_factor: 1, best: 0, worst: 0, max_drawdown: 0, mean_bars: 1, reasons: {} };
  const trial: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30", slippage_bps: 1 },
    result: {
      kind: "fx_trial", pair: "USD_JPY", frame: "m15", pip_size: 0.01,
      summary: { all: side, long: side, short: null },
      columns: ["entry_time", "side", "entry_price", "pips", "entry_spread_pips"],
      rows: [["2026-11-10T09:15+09:00", "long", 150, 5, 0.2], ["2026-11-20T09:30+09:00", "long", 150, -3, 0.4]],
      total_rows: 2, truncated: false, monthly: { columns: ["month", "trades", "sum_pips"], rows: [["2026-11", 2, 2]] },
      open_position: null, bars_in_period: 100, flat_bars: 90, unknown_entries: 0, unknown_exits: 0, unknown_levels: 0, conflicts: 0, unfilled: 0,
      held: null, notes: [],
    },
  };
  const base = service(`/api/qql/results/${ID}`, trial, []);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    asked.push(String(url));
    if (String(url).startsWith("/api/fx/slippage/")) return json({
      pair: "USD_JPY", from: Date.UTC(2026, 9, 31, 15), to: Date.UTC(2026, 10, 29, 15), days_read: 29, lines_unreadable: 0, notes: [],
      signals: { count: 3, mean_pips: 0.4, max_pips: 1.2, min_pips: -0.1, hours: [{ hour: 9, count: 2, mean_pips: 0.3, max_pips: 0.5, min_pips: 0.1 }, { hour: 22, count: 1, mean_pips: 1.2, max_pips: 1.2, min_pips: 1.2 }] },
      orders: { count: 2, mean_pips: 0, max_pips: 0, min_pips: 0, hours: [{ hour: 9, count: 2, mean_pips: 0, max_pips: 0, min_pips: 0 }] },
    });
    return base(url);
  }));
  render(<QqlResult path={`/qql/${ID}`} />);
  const table = await screen.findByRole("table", { name: "建てた時間帯" });
  await waitFor(() => expect(within(table).getAllByRole("columnheader").map(c => c.textContent)).toContain("手動の成行の滑り（pips）"));
  expect(asked.find(u => u.startsWith("/api/fx/slippage/"))).toBe(`/api/fx/slippage/USD_JPY/${Date.UTC(2026, 9, 31, 15)}/${Date.UTC(2026, 10, 29, 15)}`);
  const rows = within(table).getAllByRole("row").slice(1).map(r => within(r).getAllByRole("cell").map(c => c.textContent));
  expect(rows[0]).toEqual(["9時台", "2", "0.3 pips", "0.4 pips", "2.0 pips", "0.30（最大 0.50、2回）", "0.00（最大 0.00、2回）"]);
  // An hour with a slip measured and no trade of the trial.
  expect(rows[1]).toEqual(["22時台", "0", "—", "—", "—", "1.20（最大 1.20、1回）", "—"]);
  expect(document.querySelector(".qql-page")!.textContent).toContain("注文の滑りではありません");
  // With a slippage asked, no line on top.
  expect(document.querySelector(".fx-trial-no-slip")).toBeNull();
});

it("draws the runs of a vary on a terrain with how many were run, the largest said with that count, and every run in a table", async () => {
  const vary: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30", vary: [{ name: "fast", values: [5, 8] }, { name: "slow", values: [20, 40, 60] }] },
    result: {
      kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, frame: "m15", total_runs: 6,
      runs: {
        columns: ["fast", "slow", "trades", "wins", "losses", "win_rate", "sum_return", "mean_return", "sum_pips", "mean_pips", "gross_profit", "gross_loss", "profit_factor", "mean_bars"],
        rows: [
          [5, 20, 10, 6, 4, 0.6, 0.001, 0.0001, 12.5, 1.25, 30, 17.5, 1.714, 4],
          [5, 40, 8, 3, 5, 0.375, -0.0004, -0.00005, -3, -0.375, 10, 13, 0.769, 6],
          [5, 60, 0, 0, 0, null, 0, null, 0, null, 0, 0, null, null],
          [8, 20, 9, 5, 4, 0.556, 0.002, 0.0002, 20, 2.2, 32, 12, 2.667, 5],
          [8, 40, 7, 3, 4, 0.429, -0.001, -0.0001, -8, -1.1, 6, 14, 0.429, 7],
          [8, 60, 6, 3, 3, 0.5, 0.0003, 0.00005, 2, 0.3, 9, 7, 1.286, 8],
        ],
      },
      notes: ["成績の良い値だけを選ぶと、試した数のぶん良く見える。"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, vary, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  expect(await screen.findByText("USD/JPY の15分足。fast（2通り）×slow（3通り）＝6通りを、同じ規則で試算しました。")).toBeInTheDocument();
  const count = document.querySelector(".fx-vary-count")!;
  await waitFor(() => expect(count.textContent).toBe("試した数6 / 6通り"));
  expect(screen.getByRole("img", { name: "fastとslowごとの損益の合計（pips）（6通り）" })).toBeInTheDocument();
  // Every run's spread, four figures of the same size: the largest one of them, with how many it is out of.
  const spread = screen.getByRole("region", { name: "振った全部の分布" });
  expect(Array.from(spread.querySelectorAll("dt")).map(d => d.textContent)).toEqual(["中央", "下位5%", "上位5%", "いちばん大きい"]);
  expect(spread.textContent).toContain("中央+1.0");
  expect(spread.textContent).toContain("いちばん大きい+20.06通りのうち");
  // The largest is said with the count of runs, never called good.
  expect(screen.getByText(/6通りの中で損益の合計（pips）がいちばん大きいのは fast 8・slow 20（\+20\.0）/)).toBeInTheDocument();
  // The largest is picked first, on the right, with a slider per name that stops only at the values tried.
  fireEvent.click(screen.getByRole("button", { name: "この通りを選ぶ" }));
  const picked = screen.getByRole("region", { name: "選んだ通り" });
  expect(picked.textContent).toContain("4番目に試算した通り");
  expect(within(picked).getByRole("slider", { name: "fast の値" })).toHaveAttribute("aria-valuetext", "8");
  expect(picked.textContent).toContain("利益÷損失2.67");
  expect(picked.textContent).toContain("勝率55.6%");
  // Moving a slider picks the run with that value and the others kept.
  fireEvent.change(within(picked).getByRole("slider", { name: "slow の値" }), { target: { value: "2" } });
  expect(picked.textContent).toContain("6番目に試算した通り");
  // The height chosen changes what is the largest.
  fireEvent.change(screen.getByRole("combobox", { name: "高さ" }), { target: { value: "trades" } });
  expect(screen.getByText(/いちばん大きいのは fast 5・slow 20（10）/)).toBeInTheDocument();
  const rows = within(screen.getByRole("table", { name: "通りごと" })).getAllByRole("row");
  expect(rows).toHaveLength(7);
  expect(within(rows[0]).getAllByRole("columnheader").map(c => c.textContent).slice(0, 4)).toEqual(["fast", "slow", "取引", "勝ち"]);
});

it("says a refined vary's stages, the points each tried around, and counts every stage as tried", async () => {
  const vary: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30", vary: [{ name: "fast", values: [4, 8, 12] }, { name: "slow", values: [20, 40] }], refine: { by: "sum_pips", stages: 1, around: 1, min_trades: 5 } },
    result: {
      kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, frame: "m15", total_runs: 9,
      runs: {
        columns: ["stage", "fast", "slow", "trades", "sum_pips"],
        rows: [[0, 4, 20, 10, 1], [0, 4, 40, 10, 2], [0, 8, 20, 10, 9], [0, 8, 40, 10, 3], [0, 12, 20, 10, 4], [0, 12, 40, 10, 0],
          [1, 6, 20, 10, 5], [1, 10, 20, 10, 12], [1, 8, 30, 10, 6]],
      },
      refine: { by: "sum_pips", stages: 1, around: 1, min_trades: 5, done: [{ stage: 1, around: [[8, 20]], runs: 3 }] },
      notes: ["選んだ点は試した9通りの中から。別期間のfx_trialで確かめる"],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, vary, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  expect(await screen.findByText(/fast（3通り）×slow（2通り）＝6通りを試したあと、良い所の周りを1回細かくして 3通り、合わせて 9通りを/)).toBeInTheDocument();
  expect(screen.getByText("1回目: fast 8・slow 20 の周りを 3通り")).toBeInTheDocument();
  await waitFor(() => expect(document.querySelector(".fx-vary-count")!.textContent).toBe("試した数9 / 9通り最初 6 + 細かく 3"));
  // The spread is of the even grid (6 runs, median 2.5); the largest is of all 9.
  const spread = screen.getByRole("region", { name: "振った全部の分布" });
  expect(spread.textContent).toContain("最初に等しい間隔で試した6通り");
  expect(spread.textContent).toContain("中央+2.5");
  expect(spread.textContent).toContain("いちばん大きい+12.09通りのうち");
  expect(screen.getByText(/9通りの中で損益の合計（pips）がいちばん大きいのは fast 10・slow 20（\+12\.0）/)).toBeInTheDocument();
  // The slider moves to the nearest run tried when the exact combination was not.
  fireEvent.click(screen.getByRole("button", { name: "この通りを選ぶ" }));
  const picked = screen.getByRole("region", { name: "選んだ通り" });
  fireEvent.change(within(picked).getByRole("slider", { name: "slow の値" }), { target: { value: "1" } });
  expect(within(picked).getByRole("slider", { name: "slow の値" })).toHaveAttribute("aria-valuetext", "30");
  expect(within(picked).getByRole("slider", { name: "fast の値" })).toHaveAttribute("aria-valuetext", "8");
  const rows = within(screen.getByRole("table", { name: "通りごと" })).getAllByRole("row");
  expect(within(rows[0]).getAllByRole("columnheader")[0].textContent).toBe("段（0 が最初）");
});

it("draws the runs of a sample as scattered points, each name's effect cut into parts, not as a terrain", async () => {
  const rows = Array.from({ length: 24 }, (_, i) => [3 + i, 0.001 + (i * 7 % 24) / 10000, 10 + i % 5, (i % 2 ? -1 : 1) * i]);
  const vary: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30",
      vary: [{ name: "fast", from: 3, to: 26, whole: true, scale: "linear" }, { name: "w", from: 0.001, to: 0.004, whole: false, scale: "log" }], sample: { runs: 24, seed: 1 } },
    result: {
      kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, frame: "m15", total_runs: 24,
      runs: { columns: ["fast", "w", "trades", "sum_pips"], rows },
      notes: [],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, vary, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  expect(await screen.findByText(/fast（3〜26の整数）・w（0\.001〜0\.004・比で均等）の範囲全体に散らした 24通り/)).toBeInTheDocument();
  expect(document.querySelector(".fx-vary-count")!.textContent).toBe("試した数24 / 24通り");
  expect(screen.getByRole("img", { name: "fastとwごとの通り（24通り）" })).toBeInTheDocument();
  // Each name cut into parts of about the same count of runs (24 runs: 8 parts of 3).
  expect(screen.getByRole("img", { name: "fast で区切った損益の合計（pips）の中央値" })).toBeInTheDocument();
  expect(screen.getByText("fast（8つに区切り、1つ約3通り）")).toBeInTheDocument();
  // Not a terrain (no grid to draw a surface over).
  expect(screen.queryByRole("group", { name: "見え方" })).toBeNull();
  expect(screen.getByText(/24通りの中で損益の合計（pips）がいちばん大きいのは fast 25・w/)).toBeInTheDocument();
});

it("says the pairs of a vary run on several pairs together, and sets its largest beside chance", async () => {
  const vary: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial_vary", assets: ["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"], frame: "m15", from: "2026-11-01", to: "2026-11-30", vary: [{ name: "fast", values: [4, 8] }], chance: { by: "sum_return" } },
    result: {
      kind: "fx_trial_vary", assets: ["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"], frame: "m15", total_runs: 2,
      runs: { columns: ["fast", "trades", "sum_return", "positive_pairs", "pairs_traded"], rows: [[4, 20, 0.01, 2, 2], [8, 20, -0.002, 1, 2]] },
      chance: { by: "sum_return", draws: 1000, block: 5, max: { observed: 0.01, chance_median: 0.004, chance_p95: 0.011, share_at_least: 0.08 } },
      notes: [],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, vary, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  expect(await screen.findByText(/USD\/JPY・EUR\/JPY（2ペアを合わせた数字）の15分足/)).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "偶然で出る最大" }).textContent).toContain("偶然が実際の最大以上になった割合8.0%");
  expect(screen.queryByRole("region", { name: "選び直した場合" })).toBeNull();
});

it("narrows a vary by trades, takes the neighbours' median, sets drop against gain and learn against test, and tries the run picked as an fx_trial", async () => {
  const query = { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30",
    let: { f: "ema(close, fast)" }, long: { entry: "cross_over(f, ema(close, 40))" }, vary: [{ name: "fast", values: [5, 8, 12] }] };
  const vary: SavedResult = {
    ...saved, caller: "cli", series_runs: 0, query,
    result: {
      kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", pip_size: 0.01, frame: "m15", total_runs: 3,
      runs: {
        columns: ["fast", "trades", "wins", "losses", "sum_pips", "profit_factor", "max_drawdown_pips", "learn_sum_pips", "test_sum_pips"],
        rows: [[5, 12, 7, 5, 30, 1.5, 10, 20, 10], [8, 2, 2, 0, 50, null, 0, 40, -5], [12, 9, 4, 5, -6, 0.8, 22, -2, 3]],
      },
      notes: [],
    },
  };
  const posted: unknown[] = [];
  const base = service(`/api/qql/results/${ID}`, vary, []);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url) === "/api/qql/run") { posted.push(JSON.parse(String(init?.body))); return json({ run_id: "r9", query_id: "q9", query: {}, run_page: "/qql/r9", code: "", elapsed_ms: 1, result_digest: "",
      columns: ["entry_time", "side", "exit_time", "pips"], rows: [["2026-11-05T10:00+09:00", "long", "2026-11-05T12:00+09:00", 25], ["2026-11-03T10:00+09:00", "short", "2026-11-03T11:00+09:00", 25]], total_rows: 2 }); }
    return base(url);
  }));
  render(<QqlResult path={`/qql/${ID}`} />);
  await waitFor(() => expect(document.querySelector(".fx-vary-count")!.textContent).toBe("試した数3 / 3通り"));
  expect(screen.getByText(/3通りの中で損益の合計（pips）がいちばん大きいのは fast 8（\+50\.0）/)).toBeInTheDocument();
  // Nothing is picked at first (the largest alone is not the answer): pressing この通りを選ぶ picks it.
  expect(screen.queryByRole("region", { name: "選んだ通り" })).toBeNull();
  expect(posted).toHaveLength(0);
  fireEvent.click(screen.getAllByRole("button", { name: "この通りを選ぶ" })[0]);
  // A run without a loss says so, not a number.
  expect(screen.getByRole("region", { name: "選んだ通り" }).textContent).toContain("利益÷損失損失なし");
  // At least 5 trades: the run of 2 is drawn faint and not counted.
  fireEvent.change(screen.getByRole("spinbutton", { name: "取引の回数の下限" }), { target: { value: "5" } });
  expect(screen.getByText("3通りのうち 2通りを表示（取引が5回より少ない通りは薄く描き、数えていません）。")).toHaveAttribute("role", "status");
  expect(screen.getByText(/表示している2通りの中で損益の合計（pips）がいちばん大きいのは fast 5（\+30\.0）/)).toBeInTheDocument();
  // The neighbours' median: fast 5's only neighbour is fast 8, too few for a median.
  fireEvent.change(screen.getByRole("spinbutton", { name: "取引の回数の下限" }), { target: { value: "" } });
  fireEvent.change(screen.getByRole("combobox", { name: "高さの取り方" }), { target: { value: "near" } });
  expect(screen.getByText(/損益の合計（pips）の隣の中央値がいちばん大きいのは fast 8（\+12\.0）/)).toBeInTheDocument();
  // Drop against gain: no run beats fast 8 (no drop, the most pips), the others are circles.
  const edge = screen.getByRole("region", { name: "落ち込みと損益" });
  expect(edge.textContent).toContain("3 通りのうち 1 通りは");
  expect(edge.querySelectorAll("path")).toHaveLength(1);
  // Learn against test, with the learn's largest and where it came in the test.
  const lt = screen.getByRole("region", { name: "学びと評価" });
  expect(lt.textContent).toContain("順位の相関-0.50");
  expect(lt.textContent).toContain("学びでいちばん大きい通りの評価-5.0（3 通り中 3 番目）");
  expect(lt.textContent).toContain("評価の中央値+3.0");
  expect(screen.getByRole("img", { name: "fast ごとの損益の合計（pips）の中央値" })).toBeInTheDocument();
  // The run picked is tried here as an fx_trial with the value written over the name, and its page opens from the link.
  await waitFor(() => expect(posted).toHaveLength(1));
  expect(posted[0]).toEqual({ query: { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30",
    let: { f: "ema(close, (8))" }, long: { entry: "cross_over(f, ema(close, 40))" }, short: undefined, limit: 5000, order: "desc" } });
  expect(await screen.findByRole("link", { name: "この値の試算のページを開く" })).toHaveAttribute("href", "/qql/r9");
  expect(document.querySelector(".fx-vary-run-chart figcaption")!.textContent).toContain("2回");
});

it("says the hours a trial ran in, the entries not made outside them, and the closes at the time to close", async () => {
  const side = { trades: 2, wins: 1, losses: 1, win_rate: 0.5, sum_return: 0, mean_return: 0, median_return: 0, mean_win: 0, mean_loss: 0,
    profit_factor: 1, best: 0, worst: 0, max_drawdown: 0, mean_bars: 1, reasons: { STOP: 1, TIME: 1 } };
  const trial: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m15", from: "2026-11-01", to: "2026-11-30", slippage_bps: 1,
      hours: { entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" } },
    result: {
      kind: "fx_trial", pair: "USD_JPY", frame: "m15", pip_size: 0.01,
      summary: { all: side, long: side, short: null },
      columns: ["entry_time", "side", "entry_price", "pips"], rows: [], total_rows: 2, truncated: false,
      monthly: { columns: ["month", "trades", "sum_pips"], rows: [["2026-11", 2, 2]] },
      open_position: null, bars_in_period: 100, flat_bars: 90, unknown_entries: 0, unknown_exits: 0, unknown_levels: 0, conflicts: 0, unfilled: 0,
      outside_hours: 4, held: null, notes: [],
    },
  };
  vi.stubGlobal("fetch", service(`/api/qql/results/${ID}`, trial, []));
  render(<QqlResult path={`/qql/${ID}`} />);
  const summary = await screen.findByText("動かす時間帯");
  expect(summary.nextElementSibling!.textContent).toBe("9:00〜翌5:30に建て、5:30に手じまい（日本時間）");
  expect(screen.getByText(/動かす時間帯の外で建てなかった入り 4回/)).toBeInTheDocument();
  expect(within(screen.getByRole("table", { name: "向き別の成績" })).getAllByText("損切り 1、手じまいの時刻 1")).toHaveLength(2);
});

it("gives the reach of a win rate by its trades (the 95% Wilson interval), wide for a few trades and narrow for many", () => {
  expect(winInterval(3, 4)!.map(x => Math.round(x * 100))).toEqual([30, 95]);
  expect(winInterval(143, 388)!.map(x => Math.round(x * 100))).toEqual([32, 42]);
  expect(winInterval(0, 0)).toBeUndefined();
  expect(winInterval(0, 5)![0]).toBe(0);
});

it("cuts the fx halves to the stored bars when the period starts before them", () => {
  const held = { first_day: "2026-05-29T00:00:00+09:00", last_day: "2026-11-25T00:00:00+09:00" };
  expect(heldSpan("2025-12-11", "2026-12-11", held)).toEqual({ from: "2026-05-29", to: "2026-11-26", clipped: true });
  expect(heldSpan("2026-06-01", "2026-11-01", held)).toEqual({ from: "2026-06-01", to: "2026-11-01", clipped: false });
  expect(heldSpan("2025-01-01", "2025-02-01", held)).toEqual({ from: "2025-01-01", to: "2025-02-01", clipped: false });
  expect(heldSpan("2025-12-11", "2026-12-11", null)).toEqual({ from: "2025-12-11", to: "2026-12-11", clipped: false });
});

it("says a crypto trial's assumed spread and carry on top, gives its moves in yen, and leaves out the currency slips", async () => {
  const side = { trades: 1, wins: 1, losses: 0, win_rate: 1, sum_return: 0.01, sum_pips: 150000, mean_return: 0.01, mean_pips: 150000, median_return: 0.01, mean_win: 0.01, mean_loss: null,
    profit_factor: null, best: 0.01, worst: 0.01, max_drawdown: 0, mean_bars: 3, reasons: {} };
  const trial: SavedResult = {
    ...saved, caller: "cli", series_runs: 0,
    query: { kind: "fx_trial", asset: "gmo.crypto.btcjpy.m1", frame: "h1", from: "2026-11-01", to: "2026-11-30", slippage_bps: 0, spread_bps: 10, carry_bps_per_day: 4 },
    result: {
      kind: "fx_trial", pair: "BTC_JPY", frame: "h1", pip_size: 1,
      summary: { all: side, long: side, short: null },
      columns: ["entry_time", "side", "entry_price", "pips", "entry_spread_pips"],
      rows: [["2026-11-10T09:00+09:00", "long", 15000000, 150000, 15000]],
      total_rows: 1, truncated: false, monthly: { columns: ["month", "trades", "sum_pips"], rows: [["2026-11", 1, 150000]] },
      open_position: null, bars_in_period: 700, flat_bars: 690, unknown_entries: 0, unknown_exits: 0, unknown_levels: 0, conflicts: 0, unfilled: 0,
      held: null, notes: [],
    },
  };
  const asked: string[] = [];
  const base = service(`/api/qql/results/${ID}`, trial, []);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => { asked.push(String(url)); return base(url); }));
  render(<QqlResult path={`/qql/${ID}`} />);
  const note = await screen.findByText(/暗号資産の試算です/);
  expect(note).toHaveTextContent("スプレッド10bps");
  expect(note).toHaveTextContent("持ち越しの費用4bps/日");
  const table = screen.getByRole("table", { name: "向き別の成績" });
  expect(within(table).getAllByRole("cell").map(c => c.textContent)).toContain("150,000円（1.00%）");
  expect(screen.queryByRole("table", { name: "建てた時間帯" })).toBeNull();
  expect(asked.some(u => u.startsWith("/api/fx/slippage/"))).toBe(false);
});

it("draws where a trial not kept by the Service bought and sold, keeps it for 比べる, and reads no slippage for the synthetic pair", async () => {
  class FakeResizeObserver { observe() {} disconnect() {} unobserve() {} }
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  const side = { trades: 2, wins: 1, losses: 1, win_rate: 0.5, sum_return: 0, mean_return: 0, median_return: 0, mean_win: 0, mean_loss: 0,
    profit_factor: 1.67, best: 0, worst: 0, max_drawdown: 0, mean_bars: 1, reasons: {}, sum_pips: 2, mean_pips: 1, max_drawdown_pips: 3 };
  const trial: SavedResult = {
    ...saved, caller: "screen", series_runs: 0,
    query: { kind: "fx_trial", asset: "synthetic.fx.xts_jpy", frame: "m15", from: "2026-11-01", to: "2026-11-30", let: { short_bars: "20" }, long: { entry: "fast > slow", exit: "fast < slow", max_bars: null, stop_loss: 30 } },
    result: {
      kind: "fx_trial", pair: "XTS_JPY", frame: "m15", pip_size: 0.01,
      summary: { all: side, long: side, short: null },
      columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "pips"],
      rows: [["2026-11-10T09:15+09:00", "long", 150, "2026-11-10T10:15+09:00", 150.05, 5], ["2026-11-20T09:30+09:00", "short", 150, "2026-11-20T11:00+09:00", 150.03, -3]],
      total_rows: 2, truncated: false, monthly: { columns: ["month", "trades", "sum_pips"], rows: [["2026-11", 2, 2]] },
      open_position: null, bars_in_period: 100, flat_bars: 90, unknown_entries: 0, unknown_exits: 0, unknown_levels: 0, conflicts: 0, unfilled: 0,
      held: { first_day: "2026-11-01T06:00+09:00", last_day: "2026-11-29T06:00+09:00", minutes: 40000 }, notes: [],
    },
  };
  const base = service(`/api/qql/results/${ID}`, trial, []);
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => { asked.push(String(url)); return base(url); }));
  let kept: ReturnType<typeof useKeptFx> = [];
  const Watch = () => { kept = useKeptFx(); return null; };
  render(<><QqlResult path={`/qql/${ID}`} /><Watch /></>);
  // No run id: the chart of the marks over the bars, in place of the days to open one by one.
  expect(await screen.findByRole("region", { name: "売買の場所" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "比べる用に残す" }));
  expect(kept).toHaveLength(1);
  expect(kept[0].rules).toEqual(["short_bars = 20", "買い: 建てる fast > slow、決済 fast < slow、stop_loss=30"]);
  expect(kept[0].totals).toMatchObject({ trades: 2, wins: 1, sum_pips: 2 });
  expect(kept[0].curve).toEqual([{ day: "2026-11-10", pips: 5 }, { day: "2026-11-20", pips: 2 }]);
  expect(screen.getByRole("link", { name: "残した試算を比べる（1本）" })).toBeTruthy();
  expect(screen.getByText("比べる用に残しています。")).toBeTruthy();
  expect(asked.some(u => u.startsWith("/api/fx/slippage/"))).toBe(false);
});
