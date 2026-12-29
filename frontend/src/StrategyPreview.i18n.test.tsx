// The trial screen (conditions, run, result) in each language (旧番号 1449): what Japanese showed stays, and English shows the words of the same places.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Strategies from "./Strategies";
import { forgetRuns } from "./StrategyPreview";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import type { DayEvent, PreviewContext, StrategyAnalysis, StrategyResult, StrategyVersion } from "./api";

afterEach(() => { cleanup(); setLang("ja"); vi.restoreAllMocks(); vi.unstubAllGlobals(); history.replaceState(null, "", "/"); localStorage.clear(); forgetRuns(); });

const SCRIPT = "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, 1) < -0.02)";
const version = (): StrategyVersion => ({ strategy_id: "s1", version: 1, name: "RSI", description: "RSI\nnote", script: SCRIPT, saved_at: "2025-01-09T00:00:00Z", former_max_positions: 5 });
const analysis: StrategyAnalysis = {
  diagnostics: [], parameters: [], imports: [{ alias: "s", asset_id: "jquants.equity.daily", interface_id: "equity_bar", primary: true }],
  outlines: {}, variables: [], arguments: [], annotations: [], charts: [], calls: [], draft: { name: "linear_score Entry", description: "draft" }, entry_threshold: 0.4,
};
const help = { interfaces: [], keywords: [], position: [], functions: [], features: [] };
const context: PreviewContext = { sessions: ["2025-01-06", "2025-01-07", "2025-01-08"], first: "2025-01-06", last: "2025-01-08", instruments: [], groups: [], default_instrument: "JP_7203" };
const settings = { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 };
const day = (i: number, fills: number): DayEvent => ({
  event: "day", day_index: i, total_days: 2, observation_time: `2025-01-0${6 + i}T06:00:00Z`, decision_time: `2025-01-0${6 + i}T09:00:00Z`,
  equity: { as_of: `2025-01-0${6 + i}T06:00:00Z`, cash: 1000, equity: 1000 + i },
  fills: Array.from({ length: fills }, (_, k) => ({ order_id: k, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 })),
});
const complete = (): StrategyResult => ({
  event: "complete", preview_id: "p1", total_days: 2, decision_start: "2025-01-06T09:00:00Z", decision_end: "2025-01-07T09:00:00Z",
  result: {
    initial_cash: 1000, final_cash: 900, initial_equity: 1000, final_equity: 1001, total_return: 0.001,
    maximum_drawdown: 0.05, maximum_drawdown_peak: "2025-01-06T09:00:00Z", maximum_drawdown_trough: "2025-01-07T09:00:00Z",
    drawdowns: [{ peak: "2025-01-06T09:00:00Z", trough: "2025-01-07T09:00:00Z", recovery: null, depth: 0.05, days: 1 }],
    years: [{ year: 2025, first: "2025-01-06T09:00:00Z", last: "2025-01-07T09:00:00Z", start_equity: 1000, end_equity: 1001, total_return: 0.001, maximum_drawdown: 0.05, fills: 2 }],
    equity_curve: [day(0, 0).equity!, day(1, 0).equity!],
  },
  counts: { fills: 2, orders: { FILLED: 2, REJECTED: 0, UNFILLED: 0, CANCELLED: 0 } },
  decisions: { total: 5, outcomes: { CANDIDATE: 3, ENTRY_BELOW_THRESHOLD: 2 }, not_qualified: {}, limit_day_waits: 1,
    buys: { signals: 4, filled: 2, insufficient_cash_at_open: 1, no_open_price: 0, limit_day_unfilled: 1, insufficient_volume: 0, cancelled: 0, pending: 0 },
    sells: { signals: 0, filled: 0, cancelled: 0, pending: 0 } },
  trade_dates: [{ date: "2025-01-07", time: "2025-01-07T00:00:00Z", buys: 2, sells: 0 }],
  unquoted_holdings: [], unknown_cells: [], open_positions: 1,
  request: { from: "2025-01-06", to: "2025-01-07", initial_cash: "1000", commission_rate: 0, slippage_bps: 0, parameters: {}, settings },
}) as StrategyResult;

function ndjson(events: unknown[]): Response {
  return new Response(events.map(e => JSON.stringify(e)).join("\n") + "\n", { status: 200, headers: { "content-type": "application/x-ndjson" } });
}
const serve = () => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
  const key = `${init?.method ?? "GET"} ${url}`;
  if (key === "POST /api/strategies/preview") return ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete()]);
  const out: Record<string, unknown> = {
    "GET /api/strategies": { strategies: [{ strategy_id: "s1", versions: [version()] }] },
    "GET /api/features/help": help,
    "GET /api/features/context": { context, settings },
    "POST /api/strategies/analyze": analysis,
    "POST /api/strategies/preview/earliest": { from: "2025-01-06" },
    "POST /api/strategies/preview/latest": { preview_id: "p1", decision_start: "", decision_end: "", result: {}, counts: {}, decisions: {}, open_orders: [], open_holdings: [] },
  };
  return key in out ? new Response(JSON.stringify(out[key]), { status: 200, headers: { "content-type": "application/json" } }) : new Response(JSON.stringify({ error: { code: "NOT_FOUND", message: "no such API" } }), { status: 404, headers: { "content-type": "application/json" } });
}));

it("shows the conditions and the result in Japanese as they were", async () => {
  serve();
  render(<Strategies path="/strategies/s1/1" />);
  const result = await screen.findByRole("region", { name: "試算結果" });
  expect(within(result).getByRole("group", { name: "結果の要約" }).textContent).toBe("2025-01-06〜2025-01-08、初期資金1,000,000円で試算 → 期末資産 1,001円（増減 0.1%）・最大下落 5%・約定 2回");
  expect(screen.getByRole("button", { name: "試算する" })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "初期資金" })).toBeInTheDocument();
  expect(within(result).getAllByText("費用").length).toBeGreaterThan(0);
});

it("shows the conditions, the run and the result in English, and no key of the words as it is", async () => {
  setLang("en");
  serve();
  const view = render(<Strategies path="/strategies/s1/1" />);
  const result = await screen.findByRole("region", { name: "Backtest result" });
  expect(within(result).getByRole("group", { name: "Result summary" }).textContent).toBe("2025-01-06 to 2025-01-08, backtest with initial cash ¥1,000,000 → final assets ¥1,001 (change 0.1%), maximum drawdown 5%, 2 fills");
  expect(screen.getByRole("button", { name: "Run backtest" })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Initial cash" })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Holding limit" })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Budget per instrument" })).toBeInTheDocument();
  expect(screen.getByRole("group", { name: "Period" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Last 1 year" })).toBeInTheDocument();
  expect(within(result).getByText("Final assets")).toBeInTheDocument();
  expect(within(result).getAllByText("Costs").length).toBeGreaterThan(0);
  // The decision line: kinds first, then what became of the buys.
  const decisions = within(result).getByRole("group", { name: "Decision breakdown" });
  expect(decisions.textContent).toContain("Decisions 5: Buy candidate 3, Score below threshold 2");
  expect(decisions.textContent).toContain("Buy 4 → filled 2, not enough cash at the next open 1, next day locked at the limit, cannot buy 1");
  expect(within(result).getByText("Conditions of this result")).toBeInTheDocument();
  expect(within(result).getByText("How to read the numbers of this result")).toBeInTheDocument();
  // The trial runs to the last day with bars: the orders for the next open are asked for.
  expect(await screen.findByRole("heading", { name: "Decision of 2025-01-08: orders for the next business day’s open" })).toBeInTheDocument();
  expect(await screen.findByText("There are no orders to place at the next business day’s open.")).toBeInTheDocument();
  expect(rawKeysIn(view.container.innerHTML)).toEqual([]);
});

it("tells in the public demo, before anything is pressed, that a Japanese stock trial is not there, and runs none (the demo answers 403 to it), in both languages", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    serve();
    const view = render(<Strategies path="/strategies/s1/1" />);
    const run = await screen.findByRole("button", { name: "試算する" });
    expect(run).toBeDisabled();
    expect(await screen.findByText("公開デモでは、日本株の試算はできません。QuantsDig を自分の PC で動かす版で使えます。")).toBeInTheDocument();
    const calls = (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.map(c => `${(c[1] as RequestInit | undefined)?.method ?? "GET"} ${c[0]}`);
    expect(calls).not.toContain("POST /api/strategies/preview");
    view.unmount();
    setLang("en");
    const en = render(<Strategies path="/strategies/s1/1" />);
    expect(await screen.findByRole("button", { name: "Run backtest" })).toBeDisabled();
    expect(await screen.findByText(/The public demo does not run trials on Japanese stocks\./)).toBeInTheDocument();
    expect(rawKeysIn(en.container.textContent ?? "")).toEqual([]);
  } finally { setPublicDemo(false); }
});
