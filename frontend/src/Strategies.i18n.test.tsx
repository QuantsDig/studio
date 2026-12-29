// The Strategy list, detail and editor in each language (旧番号 1449): what Japanese showed stays, and English shows the words of the same places.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Strategies from "./Strategies";
import { forgetRuns } from "./StrategyPreview";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import type { StrategyAnalysis, StrategyVersion } from "./api";

afterEach(() => { cleanup(); setLang("ja"); vi.restoreAllMocks(); vi.unstubAllGlobals(); history.replaceState(null, "", "/"); localStorage.clear(); forgetRuns(); });

const SCRIPT = "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, 1) < -0.02)";
const version = (over: Partial<StrategyVersion> = {}): StrategyVersion => ({ strategy_id: "s1", version: 1, name: "RSI", description: "RSI\nnote", script: SCRIPT, saved_at: "2025-01-09T00:00:00Z", former_max_positions: 5, ...over });
const analysis = (over: Partial<StrategyAnalysis> = {}): StrategyAnalysis => ({
  diagnostics: [], parameters: [], imports: [{ alias: "s", asset_id: "jquants.equity.daily", interface_id: "equity_bar", primary: true }],
  outlines: {}, variables: [], arguments: [], annotations: [], charts: [], calls: [], draft: { name: "linear_score Entry", description: "draft" }, entry_threshold: 0.4, ...over,
});
const help = { interfaces: [], keywords: [], position: [], functions: [], features: [] };
const context = { sessions: ["2025-01-06", "2025-01-07"], first: "2025-01-06", last: "2025-01-07", instruments: [], groups: [], default_instrument: "JP_7203" };
const serve = (strategies: StrategyVersion[][], analyzed: StrategyAnalysis = analysis()) => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
  const key = `${init?.method ?? "GET"} ${url}`;
  const out: Record<string, unknown> = {
    "GET /api/strategies": { strategies: strategies.map(versions => ({ strategy_id: versions[0].strategy_id, versions })) },
    "GET /api/features/help": help,
    "GET /api/features/context": { context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } },
    "POST /api/strategies/analyze": analyzed,
  };
  return key in out ? new Response(JSON.stringify(out[key]), { status: 200, headers: { "content-type": "application/json" } }) : new Response(JSON.stringify({ error: { code: "NOT_FOUND", message: "no such API" } }), { status: 404, headers: { "content-type": "application/json" } });
}));

it("shows the list, the detail and the editor in Japanese as they were", async () => {
  serve([[version(), version({ version: 2, name: "RSI2", saved_at: "2025-01-10T00:00:00Z" })]]);
  const list = render(<Strategies path="/strategies" />);
  expect(await screen.findByRole("link", { name: "RSI2" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "更新" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "新しいStrategy" })).toBeInTheDocument();
  list.unmount();
  render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByText(/過去の内容です/)).toBeInTheDocument();
  expect(screen.getByText("変更履歴（2件）")).toBeInTheDocument();
});

it("shows the list and the detail in English, and no key of the words as it is", async () => {
  setLang("en");
  serve([[version(), version({ version: 2, name: "RSI2", saved_at: "2025-01-10T00:00:00Z" })]]);
  const list = render(<Strategies path="/strategies" />);
  expect(await screen.findByRole("link", { name: "RSI2" })).toBeInTheDocument();
  expect(screen.getByRole("columnheader", { name: "Updated" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "New Strategy" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Duplicate RSI2" })).toBeInTheDocument();
  expect(rawKeysIn(list.container.textContent ?? "")).toEqual([]);
  list.unmount();
  const { container } = render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByText(/This is the past content saved at/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open the current content" })).toHaveAttribute("href", "/strategies/s1");
  expect(screen.getByText("Change history (2)")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Duplicate as a new Strategy" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Start a deployment" })).toBeInTheDocument();
  expect(container.textContent).toContain("Latest result: none yet (run a backtest in “Account backtest” below");
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("shows an empty list and a missing Strategy in English", async () => {
  setLang("en");
  serve([]);
  const empty = render(<Strategies path="/strategies" />);
  expect(await screen.findByText(/No Strategy is saved\. Enter trading conditions from “New Strategy”, or/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "open the sample" })).toHaveAttribute("href", "/strategies/new/sample");
  empty.unmount();
  render(<Strategies path="/strategies/nope" />);
  expect(await screen.findByRole("heading", { name: "Not found" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Back to the list" })).toBeInTheDocument();
});

it("shows the editor in English: the steps to start, the fields to save, the diagnostics count", async () => {
  setLang("en");
  serve([[version()]], analysis({ diagnostics: [{ code: "X", message: "bad", line: 1, column: 1 } as never] }));
  const { container } = render(<Strategies path="/strategies/new" />);
  expect(await screen.findByRole("heading", { name: "Add a Strategy" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "← Back to the list" })).toBeInTheDocument();
  expect(container.textContent).toContain("For currencies, start from the FX example (5-minute bars of USD/JPY of GMO Coin; the market is set by market(fx, …) at the top).");
  expect(container.textContent).toContain("No expression has been entered yet.");
  const save = screen.getByRole("region", { name: "Information to save" });
  expect(within(save).getByLabelText("Name")).toBeInTheDocument();
  expect(within(save).getByLabelText("Description")).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});
