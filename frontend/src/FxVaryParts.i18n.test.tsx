// The views of an おまかせ search's runs (旧番号 2033): the scattered points, the picked run, the drawdown/learn-test/history views, the checks and the terrain's button.
// Their words read in both languages, and no key shows through as text.
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { varyRuns } from "./fxVaryLogic";
import { FxVarySample } from "./FxVarySample";
import { VaryEffects, VaryLearnTest } from "./FxVaryCharts";
import { VaryChecks } from "./FxVaryChecks";
import { FxVarySlice } from "./FxVarySlice";
import { VaryPicked } from "./FxVaryPicked";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const rows = Array.from({ length: 12 }, (_, i) => [5 + i * 3, 20 + (i * 7) % 30, 4 + (i % 5), (i - 5) * 3.2, 10 + (i % 4) * 5, (i - 3) * 2, (5 - i) * 1.5]);
const data = varyRuns({ columns: ["fast_n", "slow_n", "trades", "sum_pips", "max_drawdown_pips", "learn_sum_pips", "test_sum_pips"], rows });
const stub = () => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
  const trade = [["2026-11-27T09:05+09:00", "2026-11-27T12:00+09:00", "long", 10], ["2026-12-01T09:05+09:00", "2026-12-01T12:00+09:00", "short", -4]];
  const body = String(url).startsWith("/api/qql/run") ? { columns: ["entry_time", "exit_time", "side", "pips"], rows: trade, total_rows: trade.length }
    : { t: [], bid: [[], [], [], []], ask: [[], [], [], []], pair: "USD_JPY", frame: "h1", total: 0, truncated: false };
  return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
}));
const query = { kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m5", from: "2026-11-26", to: "2026-12-26", let: { fast: "ema(m.close, n)" } };
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label]")).map(e => e.getAttribute("aria-label") ?? ""),
  ...Array.from(root.querySelectorAll("option")).map(e => e.textContent ?? "")].join("\n");

it("keeps the Japanese words of the scattered points as they were", () => {
  stub();
  const { container } = render(<FxVarySample data={data} total={12} query={query} pair="USD_JPY" minTrades={5} first={data.runs[3].seq} />);
  const text = texts(container);
  expect(text).toContain("範囲の全体に散らした点です（格子ではないので、どの通りも全部の名前の値が違います）。1点が1通りで、損益がプラスは青の丸、マイナスは橙の四角、取引が5回より少ない点（良い所に選ばない）は灰色。");
  expect(text).toContain("試した数");
  expect(text).toContain("/ 12通り");
  expect(text).toContain("名前ごとの効き");
  expect(text).toContain("試した順");
  expect(text).toContain("fast_n 14・slow_n 41");
});

it("reads the scattered points, the effects, the history and the drawdown view in English", async () => {
  setLang("en");
  stub();
  const { container } = render(<FxVarySample data={data} total={12} query={query} pair="USD_JPY" minTrades={5} first={data.runs[3].seq} />);
  const text = texts(container);
  expect(text).toContain("Points scattered over the whole range (not a grid, so every run differs in the value of every name). One point is one run; a positive P/L is a blue circle, a negative one an orange square, and a point with fewer than 5 trades (not chosen as a good place) is grey.");
  expect(text).toContain("Runs tried");
  expect(text).toContain("/ 12 runs");
  expect(text).toContain("Result (the number below)");
  expect(text).toContain("Effect of each name");
  expect(text).toContain("cut into 4 parts, about");
  expect(text).toContain("In the order tried");
  expect(text).toContain("Each point is one run; the line is the largest value so far.");
  expect(text).toContain("Drawdown and");
  expect(text).toContain("Good place 1 (chosen by the median together with its neighbours)");
  expect(text).toContain("fast_n 14, slow_n 41");
  expect(await screen.findByText(/trades\./, {}, { timeout: 2000 })).toBeInTheDocument();
  expect(container.textContent).toContain("▲ buy, ▼ sell: where each trade was entered (blue ended above 0, orange below 0). 2 trades.");
  expect(texts(container)).not.toMatch(written);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("reads the learn-and-test view and a name's effect in English", () => {
  setLang("en");
  const a = render(<VaryLearnTest data={data} metric="sum_pips" setPicked={() => undefined} />);
  let text = texts(a.container);
  expect(text).toContain("Rank correlation");
  expect(text).toContain("Test result of the run largest in learning");
  expect(text).toContain("Above the diagonal line are runs where the test is larger");
  expect(text).not.toMatch(written);
  a.unmount();
  const b = render(<VaryEffects data={data} metric="sum_pips" />);
  text = texts(b.container);
  expect(text).toContain("Effect of each name");
  expect(text).toContain("Median Total P/L (pips) by fast_n");
  expect(text).not.toMatch(written);
});

it("reads the checks in English and keeps them in Japanese", () => {
  const roll = { steps: 6, picked_steps: 4, kept_steps: 1, idle_steps: 1, switches: 2,
    chained: { trades: 9, sum_pips: 12, sum_return: 0.03 }, fixed: { trades: 8, sum_pips: -3, sum_return: -0.01 }, runs_median: { trades: 7, sum_pips: 1, sum_return: 0 }, best_run: { trades: 10, sum_pips: 40, sum_return: 0.1 } };
  const answer = { roll: { total: roll }, chance: { by: "sum_pips", draws: 1000, block: 5, max: { observed: 40, chance_median: 20, chance_p95: 35, share_at_least: 0.02 } } };
  const ja = render(<VaryChecks answer={answer} pips />);
  expect(ja.container.textContent).toContain("区間ごとに、その前の日で選び直して当てた成績。6区間のうち、選んだ区間 4・選べず前の通りを続けた区間 1・まだ選べず建てなかった区間 1。選んだ通りが替わったのは 2回。");
  expect(ja.container.textContent).toContain("同じ期間の日を5日ずつ引き直して1,000回試算し直した");
  ja.unmount();
  setLang("en");
  const en = render(<VaryChecks answer={answer} pips />);
  const text = texts(en.container);
  expect(text).toContain("Of 6 stretches: chosen 4; could not choose and kept the previous run 1; could not choose yet and did not trade 1. The chosen run changed 2 times.");
  expect(text).toContain("If the first run is kept");
  expect(text).toContain("blocks of 5 days and run again 1,000 times");
  expect(text).toContain("Share of draws where chance reached the actual largest or more");
  expect(text).toContain("trades 9");
  expect(text).not.toMatch(written);
});

it("reads the terrain's button and the held numbers in English", () => {
  setLang("en");
  const tb = (columns: string[], rows: unknown[][]) => ({ columns, rows });
  const answer = { effects: { by: "sum_pips", runs: 12, left_out: 0, all: { positive_share: 0.5, median: 1, ranges: tb([], []) },
    names: tb(["name", "width"], [["fast_n", 10], ["slow_n", 4]]), bins: tb([], []), pairs: tb([], []) },
    narrow: { by: "sum_pips", done: [], places: tb(["run", "stage", "sum_pips", "near_median"], [[data.runs[3].seq, 0, 1, 1]]), edges: tb([], []) } };
  const { container } = render(<FxVarySlice written={{ ...query, vary: [{ name: "fast_n", from: 5, to: 40, whole: true }, { name: "slow_n", from: 20, to: 80, whole: true }] }} answer={answer} data={data} pair="USD_JPY" infos={{}} auto={false} />);
  const text = texts(container);
  expect(text).toContain("Draw the terrain");
  expect(text).toContain("The two numbers that matter most (fast_n, slow_n) are made a grid, the other numbers are held at the values of place 1, and");
  expect(text).toContain("(they count in the runs tried on this rule)");
  expect(text).not.toMatch(written);
});

it("reads the picked run's sliders and note in English", async () => {
  setLang("en");
  stub();
  const { container } = render(<VaryPicked data={data} query={query} pair="USD_JPY" setPicked={() => undefined} />);
  const text = texts(container);
  expect(text).toContain("Run picked");
  expect(text).toContain("Value of fast_n");
  expect(text).toContain("12 values");
  expect(text).toContain("Run number 1 in the order run.");
  expect(await screen.findByText(/2 trades\./, {}, { timeout: 2000 })).toBeInTheDocument();
  expect(container.textContent).not.toMatch(written);
});

it("writes the periods beside the picked run's chart in English once a period was kept back", async () => {
  setLang("en");
  stub();
  const { container } = render(<VaryPicked data={data} query={query} pair="USD_JPY" held="2026-12-17T00:00+09:00" setPicked={() => undefined} />);
  expect(screen.getByText("These figures are for the search period (11/26/2026 to before 12/17/2026).")).toBeInTheDocument();
  expect(await screen.findByText(/These are the trades and P\/L of the whole period \(11\/26\/2026 to before 12\/26\/2026\): 2 trades \(entered in the search period: 2; in the kept-back period: 0\)\./, {}, { timeout: 2000 })).toBeInTheDocument();
  expect(container.textContent).not.toMatch(written);
});
