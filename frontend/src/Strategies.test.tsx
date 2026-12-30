import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { screenHandle } from "./screenBridge";
import Strategies, { ANALYZE_TIMEOUT, STRATEGIES_REFRESH_MS, lineDiff } from "./Strategies";
import { forgetRuns, jumpToResult } from "./StrategyPreview";
import { setHistoryScope } from "./previewHistory";
import { EditSection } from "./EditSections";
import { pressKey, scriptOf, selectionOf, typeScript } from "./scriptEditorTest";
import type { DayEvent, Help, PreviewContext, StrategyAnalysis, StrategyResult, StrategyVersion } from "./api";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
  localStorage.clear();
  forgetRuns();
});

const help: Help = {
  interfaces: [
    { interface_id: "equity_bar", asset_id: "jquants.equity.daily", label: "日本株の日足", fields: [{ name: "close", label: "終値", unit: "Price<JPY>" }] },
  ],
  keywords: [
    { name: "input", place: "feature_declaration", detail: "使うデータの宣言" }, { name: "import", place: "strategy_declaration", detail: "使うデータの宣言" },
    { name: "snapshot", place: "strategy_declaration", detail: "買った日の値を残す" }, { name: "track", place: "strategy_declaration", detail: "保有中の最大・最小" },
    { name: "when", place: "track_line", detail: "条件が真の日だけ" }, { name: "first", place: "start", detail: "start=first" },
    { name: "primary", place: "declaration_modifier", detail: "母集団を決める主なデータ" }, { name: "as", place: "import_alias", detail: "別名" },
    { name: "true", place: "expression", detail: "真" }, { name: "false", place: "expression", detail: "偽" },
  ],
  position: [
    { name: "bars_held", label: "保有日数", unit: "Int" }, { name: "entry_price", label: "平均約定価格", unit: "Price<JPY>" },
    { name: "close_high_since_entry", label: "買ってからの終値の高値", unit: "Price<JPY>" }, { name: "stage", label: "売りの段", unit: "Int" },
  ],
  functions: [
    { name: "linear_score", params: [{ name: "x", default: null }, { name: "low", default: null }, { name: "high", default: null }], summary: "線形スコア", example: "linear_score(x, 30, 70)" },
    { name: "pct_change", params: [{ name: "x", default: null }, { name: "periods", default: null }], summary: "変化率", example: "pct_change(s.close, 1)" },
  ],
  features: [
    { name: "rsi", feature_id: "f1", version: 2, description: "Wilder RSI", inputs: [{ alias: "c", interface_id: "equity_bar", primary: true }], parameters: [{ name: "Period", kind: "Int", default: 14 }], output: null },
  ],
};

const context: PreviewContext = {
  sessions: ["2025-01-06", "2025-01-07", "2025-01-08"],
  first: "2025-01-06",
  last: "2025-01-08",
  instruments: [{ instrument_id: "JP_7203", code: "72030", name: "トヨタ" }],
  groups: [],
  default_instrument: "JP_7203",
};
const settings = { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 };

function analysis(fields: Partial<StrategyAnalysis> = {}): StrategyAnalysis {
  return {
    diagnostics: [], parameters: [],
    imports: [{ alias: "s", asset_id: "jquants.equity.daily", interface_id: "equity_bar", primary: true }],
    outlines: {}, variables: [], arguments: [], annotations: [], charts: [], calls: [], draft: { name: "linear_score Entry", description: "下書き" }, entry_threshold: 0.4, ...fields,
  };
}

const SCRIPT = "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, 1) < -0.02)";

function saved(fields: Partial<StrategyVersion> = {}): StrategyVersion {
  return {
    strategy_id: "s1", version: 1, name: "RSI逆張り", description: "RSI逆張り\n説明文",
    script: SCRIPT,
    saved_at: "2025-01-09T00:00:00Z", former_max_positions: 5, ...fields,
  };
}

const day = (i: number, fills: number): DayEvent => ({
  event: "day", day_index: i, total_days: 2, observation_time: `2025-01-0${6 + i}T06:00:00Z`, decision_time: `2025-01-0${6 + i}T09:00:00Z`,
  equity: { as_of: `2025-01-0${6 + i}T06:00:00Z`, cash: 1000, equity: 1000 + i },
  fills: Array.from({ length: fills }, (_, k) => ({ order_id: k, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 })),
});

function complete(previewId: string, fills: number): StrategyResult {
  return {
    event: "complete", preview_id: previewId, total_days: 2, decision_start: "2025-01-06T09:00:00Z", decision_end: "2025-01-07T09:00:00Z",
    result: {
      initial_cash: 1000, final_cash: 900, initial_equity: 1000, final_equity: 1001, total_return: 0.001,
      maximum_drawdown: fills ? 0.05 : 0, maximum_drawdown_peak: fills ? "2025-01-06T09:00:00Z" : null, maximum_drawdown_trough: fills ? "2025-01-07T09:00:00Z" : null,
      drawdowns: fills ? [{ peak: "2025-01-06T09:00:00Z", trough: "2025-01-07T09:00:00Z", recovery: null, depth: 0.05, days: 1 }] : [],
      years: [{ year: 2025, first: "2025-01-06T09:00:00Z", last: "2025-01-07T09:00:00Z", start_equity: 1000, end_equity: 1001, total_return: 0.001, maximum_drawdown: fills ? 0.05 : 0, fills }],
      equity_curve: [day(0, 0).equity!, day(1, 0).equity!],
    },
    counts: { fills, orders: { FILLED: fills, REJECTED: 0, UNFILLED: 0, CANCELLED: 0 } },
    decisions: fills
      ? { total: fills + 3, outcomes: { CANDIDATE: fills + 1, ENTRY_BELOW_THRESHOLD: 2 }, not_qualified: {}, limit_day_waits: 1,
          buys: { signals: fills + 2, filled: fills, insufficient_cash_at_open: 1, no_open_price: 0, limit_day_unfilled: 1, insufficient_volume: 0, cancelled: 0, pending: 0 },
          sells: { signals: 0, filled: 0, cancelled: 0, pending: 0 } }
      : { total: 4, outcomes: { NOT_QUALIFIED: 4 }, not_qualified: { UNIT_RULE_OUTSIDE_APPLICABILITY: 4 },
          buys: { signals: 0, filled: 0, insufficient_cash_at_open: 0, no_open_price: 0, limit_day_unfilled: 0, insufficient_volume: 0, cancelled: 0, pending: 0 },
          sells: { signals: 0, filled: 0, cancelled: 0, pending: 0 } },
    trade_dates: fills ? [{ date: "2025-01-07", time: "2025-01-07T00:00:00Z", buys: fills, sells: 0 }] : [],
    unquoted_holdings: [], unknown_cells: [], open_positions: fills ? 1 : 0,
    request: { from: "2025-01-06", to: "2025-01-07", initial_cash: "1000", commission_rate: 0, slippage_bps: 0, parameters: {}, settings },
  };
}

type Call = { method: string; url: string; body?: any };
type Answer = (body: any) => [number, unknown] | Response;

/** A stand-in Service: answers by `METHOD path`; an answer may be a raw (streaming) Response. */
function serve(answers: Record<string, Answer>) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    const answer = answers[`${method} ${url}`];
    const out = answer ? answer(body) : [404, { error: { code: "NOT_FOUND", message: "no such API" } }] as [number, unknown];
    if (out instanceof Response) return out;
    return new Response(JSON.stringify(out[1]), { status: out[0], headers: { "content-type": "application/json" } });
  }));
  return calls;
}

/** An NDJSON body, split mid-line to exercise the reader's buffering. */
function ndjson(events: unknown[]): Response {
  const text = events.map(e => JSON.stringify(e)).join("\n") + "\n";
  const cut = Math.floor(text.length / 2);
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(encoder.encode(text.slice(0, cut)));
      controller.enqueue(encoder.encode(text.slice(cut)));
      controller.close();
    },
  });
  return new Response(body, { status: 200, headers: { "content-type": "application/x-ndjson" } });
}

const common = (strategies: StrategyVersion[][] = []): Record<string, Answer> => ({
  "GET /api/strategies": () => [200, { strategies: strategies.map(versions => ({ strategy_id: versions[0].strategy_id, versions })) }],
  "GET /api/features/help": () => [200, help],
  "GET /api/features/context": () => [200, { context, settings }],
});

it("lists saved strategies by name with their latest version", async () => {
  serve(common([[saved(), saved({ version: 2, name: "RSI逆張り2", description: "RSI逆張り2" })]]));
  render(<Strategies path="/strategies" />);
  const link = await screen.findByRole("link", { name: "RSI逆張り2" });
  expect(link).toHaveAttribute("href", "/strategies/s1");
  // The list shows no version number: one row per Strategy, with when it was last saved.
  expect(screen.queryByText(/第\d+版/)).toBeNull();
  expect(screen.getByRole("columnheader", { name: "更新" })).toBeInTheDocument();
});

it("reads the help again in English when the language is switched to English, and keeps the one in view while it comes", async () => {
  try {
    const calls = serve({ ...common(), "GET /api/features/help?lang=en": () => [200, { ...help, functions: help.functions.map(f => ({ ...f, summary: `${f.name} in English` })) }] });
    render(<Strategies path="/strategies/new" />);
    await screen.findByRole("textbox", { name: "スクリプト" });
    expect(calls.filter(c => c.url.startsWith("/api/features/help")).map(c => c.url)).toEqual(["/api/features/help"]);
    await act(async () => { setLang("en"); });
    await waitFor(() => expect(calls.some(c => c.url === "/api/features/help?lang=en")).toBe(true));
    expect(screen.getByRole("textbox", { name: /Script|スクリプト/ })).toBeInTheDocument();
  } finally {
    setLang("ja");
  }
});

it("asks the help again without the language when the Service does not know the question, and shows what it answers", async () => {
  const { featureApi } = await import("./api");
  const calls = serve({ ...common(), "GET /api/features/help?lang=en": () => [400, { error: { code: "INVALID_LANG", message: "no" } }] });
  const got = await featureApi.help("en");
  expect(got.functions.length).toBe(help.functions.length);
  expect(calls.map(c => c.url)).toEqual(["/api/features/help?lang=en", "/api/features/help"]);
  // Japanese asks the plain URL only.
  calls.length = 0;
  await featureApi.help("ja");
  expect(calls.map(c => c.url)).toEqual(["/api/features/help"]);
});

it("shows a Strategy saved from elsewhere (an AI app through MCP) when the window comes back and every 30 seconds, and keeps the list when a read fails", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    let stored: StrategyVersion[][] = [[saved()]];
    let fail = false;
    const answers = common([]);
    answers["GET /api/strategies"] = () => fail ? [500, { error: { code: "X", message: "down" } }] : [200, { strategies: stored.map(versions => ({ strategy_id: versions[0].strategy_id, versions })) }];
    const calls = serve(answers);
    render(<Strategies path="/strategies" />);
    expect(await screen.findByRole("link", { name: "RSI逆張り" })).toBeInTheDocument();
    const reads = () => calls.filter(c => c.url === "/api/strategies").length;
    expect(reads()).toBe(1);
    stored = [[saved()], [saved({ strategy_id: "s2", name: "AIが保存した戦略" })]];
    // Coming back to the window reads it again.
    await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
    expect(await screen.findByRole("link", { name: "AIが保存した戦略" })).toBeInTheDocument();
    expect(reads()).toBe(2);
    // The interval reads it again; an answer that is the same changes nothing, and a read that fails leaves the list.
    await act(async () => { vi.advanceTimersByTime(STRATEGIES_REFRESH_MS); });
    await waitFor(() => expect(reads()).toBe(3));
    fail = true;
    await act(async () => { vi.advanceTimersByTime(STRATEGIES_REFRESH_MS); });
    await waitFor(() => expect(reads()).toBe(4));
    expect(screen.getByRole("link", { name: "AIが保存した戦略" })).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

it("reads the list once on the edit screen: what a person is typing in is not moved by a Strategy saved elsewhere", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  try {
    const calls = serve(common([[saved()]]));
    render(<Strategies path="/strategies/s1/edit" />);
    await screen.findByRole("textbox", { name: /名前/ });
    await act(async () => { vi.advanceTimersByTime(STRATEGIES_REFRESH_MS * 3); document.dispatchEvent(new Event("visibilitychange")); window.dispatchEvent(new Event("focus")); });
    expect(calls.filter(c => c.url === "/api/strategies").length).toBe(1);
  } finally {
    vi.useRealTimers();
  }
});

it("opens the latest content by id, with the earlier contents in a history", async () => {
  const two = [saved(), saved({ version: 2, name: "RSI逆張り2", description: "RSI逆張り2", saved_at: "2025-01-10T00:00:00Z" })];
  serve({ ...common([two]), "POST /api/strategies/analyze": () => [200, analysis()] });
  const latest = render(<Strategies path="/strategies/s1" />);
  expect(await screen.findByRole("heading", { name: "RSI逆張り2" })).toBeInTheDocument();
  expect(screen.queryByRole("combobox", { name: "版" })).toBeNull();
  const history = screen.getByText("変更履歴（2件）").closest("details")!;
  const earlier = within(history).getByRole("link", { name: /2025\/1\/9/, hidden: true });
  expect(earlier).toHaveAttribute("href", "/strategies/s1/1");
  latest.unmount();

  render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByRole("heading", { name: "RSI逆張り" })).toBeInTheDocument();
  expect(screen.getByText(/過去の内容です/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "今の内容を開く" })).toHaveAttribute("href", "/strategies/s1");
});

it("lets an edit update the Strategy or be saved as another Strategy", async () => {
  const edit = async (choose: string) => {
    const calls = serve({
      ...common([[saved()]]),
      "POST /api/strategies/analyze": () => [200, analysis()],
      "POST /api/strategies": () => [200, { strategy_id: choose === "copy" ? "s2" : "s1", version: choose === "copy" ? 1 : 2 }],
    });
    const view = render(<Strategies path="/strategies/s1/edit" />);
    fireEvent.change(await screen.findByRole("textbox", { name: "名前" }), { target: { value: "改名" } });
    await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
    const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
    const update = within(dialog).getByRole("radio", { name: /を更新する/ });
    const copy = within(dialog).getByRole("radio", { name: /別のStrategyとして保存する/ });
    expect(update).toBeChecked();
    if (choose === "copy") fireEvent.click(copy);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /保存を承認する/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
    await waitFor(() => expect(location.pathname).toBe(choose === "copy" ? "/strategies/s2" : "/strategies/s1"));
    view.unmount();
    return calls.find(c => c.method === "POST" && c.url === "/api/strategies")!.body as Record<string, unknown>;
  };
  expect(await edit("update")).toMatchObject({ strategy_id: "s1", human_confirmed: true });
  expect(await edit("copy")).not.toHaveProperty("strategy_id");
});

it("has no minimum lots and no holding limit in the Strategy: no field, no row in the confirmation, nothing sent in the definition; the Preview states the Settings' lots", async () => {
  const lots = { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 5 };
  const context5 = { "GET /api/features/context": (): [number, unknown] => [200, { context, settings: lots }] };
  const calls = serve({ ...common([[saved()]]), ...context5, "POST /api/strategies/analyze": () => [200, analysis()], "POST /api/strategies": () => [200, { strategy_id: "s1", version: 2 }] });
  const old = render(<Strategies path="/strategies/s1/edit" />);
  await screen.findByRole("textbox", { name: "スクリプト" });
  // The only fields are the trial's own, in the fold of the costs (run values, not part of the Strategy).
  expect(screen.getAllByRole("textbox", { name: "最低単元数" })).toHaveLength(1);
  expect(screen.getByRole("textbox", { name: "最低単元数" }).closest("details")).toHaveClass("strategy-costs");
  expect(screen.getAllByRole("textbox", { name: "保有上限" })).toHaveLength(1);
  // The holding limit is a condition the trial asks for, so it is not hidden in the fold of the costs.
  expect(screen.getByRole("textbox", { name: "保有上限" }).closest(".strategy-costs")).toBeNull();
  expect(screen.queryByText("配分（保有銘柄数）")).toBeNull();
  expect(screen.queryByRole("textbox", { name: "保有銘柄数の上限" })).toBeNull();
  expect(screen.queryByRole("textbox", { name: "1銘柄あたりの上限" })).toBeNull();
  await waitFor(() => expect(calls.some(c => c.url === "/api/strategies/analyze")).toBe(true));
  expect(calls.filter(c => c.url === "/api/strategies/analyze").every(c => !("minimum_purchasable_lots" in (c.body as object)) && !("max_positions" in (c.body as object)))).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "名前" }), { target: { value: "改名" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(within(dialog).queryByText("最低単元数", { selector: "dt" })).toBeNull();
  expect(within(dialog).queryByText("保有銘柄数", { selector: "dt" })).toBeNull();
  fireEvent.click(within(dialog).getByRole("checkbox", { name: /保存を承認する/ }));
  fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body).toMatchObject({ name: "改名" }));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body).not.toHaveProperty("minimum_purchasable_lots");
  expect(calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body).not.toHaveProperty("max_positions");
  old.unmount();
  localStorage.clear();

  // The detail lists no allocation; the Preview's own line says the conditions it used (the Settings' lots).
  serve({ ...common([[saved()]]), ...context5, ...runOnce("p1", 0), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByText(/買付対象の条件（予算.*・最低5単元）/)).toBeInTheDocument();
  expect(screen.queryByText("最低単元数", { selector: "dt" })).toBeNull();
  expect(screen.queryByText("保有銘柄数", { selector: "dt" })).toBeNull();
});

const sectioned = "名前\n【買い】新高値を更新\n【売り】高値から15%下で全売り";

it("keeps the line breaks of a description: the first line whole and the rest folded in the list, whole in the definition", async () => {
  serve(common([[saved({ description: sectioned + "\n" + "長い説明".repeat(20) })]]));
  const list = render(<Strategies path="/strategies" />);
  // The first line whole (not cut with "…"), so the rows can be compared without opening each.
  const first = await screen.findByText("【買い】新高値を更新");
  expect(first.closest("details")).toBeNull();
  const fold = screen.getByText("続き（2行）", { selector: "summary" }).closest("details")!;
  expect(fold).not.toHaveAttribute("open");
  expect(fold.querySelector(".strategy-description")?.textContent).toBe("【売り】高値から15%下で全売り\n" + "長い説明".repeat(20));
  // One button opens every row's rest at once, and closes them again.
  fireEvent.click(screen.getByRole("button", { name: "説明の続きをすべて開く" }));
  expect(screen.getByText("続き（2行）", { selector: "summary" }).closest("details")).toHaveAttribute("open");
  fireEvent.click(screen.getByRole("button", { name: "説明の続きをたたむ" }));
  expect(screen.getByText("続き（2行）", { selector: "summary" }).closest("details")).not.toHaveAttribute("open");
  list.unmount();

  serve({ ...common([[saved({ description: sectioned })]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  // Under the title (not in the folded definition, which holds the script only).
  const under = (await screen.findByRole("heading", { level: 1 })).closest(".section-heading")!.nextElementSibling;
  expect(under?.querySelector(".strategy-description")?.textContent).toBe("【買い】新高値を更新\n【売り】高値から15%下で全売り");
  // The Preview comes before the definition (ユーザー指示 2026-11-15: まず試算を見せる).
  const definition = screen.getByRole("region", { name: "保存した定義" });
  expect(screen.getByRole("textbox", { name: "初期資金" }).compareDocumentPosition(definition) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

it("offers an overwrite only on the latest content, and leaves the hidden versions out of the history", async () => {
  const body = async (path: string, versions: ReturnType<typeof saved>[], choose?: RegExp) => {
    const calls = serve({
      ...common([versions]),
      "POST /api/strategies/analyze": () => [200, analysis()],
      "POST /api/strategies": () => [200, { strategy_id: "s1", version: 3 }],
    });
    const view = render(<Strategies path={path} />);
    fireEvent.change(await screen.findByRole("textbox", { name: "名前" }), { target: { value: "改名" } });
    await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
    const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
    const overwrite = within(dialog).queryByRole("radio", { name: /上書きする/ });
    if (choose) {
      fireEvent.click(within(dialog).getByRole("radio", { name: choose }));
      fireEvent.click(within(dialog).getByRole("checkbox", { name: /保存を承認する/ }));
      fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
      await waitFor(() => expect(calls.some(c => c.method === "POST" && c.url === "/api/strategies")).toBe(true));
    }
    view.unmount();
    return { overwrite, save: calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body as Record<string, unknown> | undefined };
  };
  const versions = [saved({ hidden: true }), saved({ version: 2, saved_at: "2025-01-10T00:00:00Z" })];
  const latest = await body("/strategies/s1/edit", versions, /上書きする/);
  expect(latest.overwrite).not.toBeNull();
  // It names the version the edit started from, so the server can refuse when a save came after it.
  expect(latest.save).toMatchObject({ strategy_id: "s1", overwrite: true, replaces: 2, human_confirmed: true });
  // Editing an earlier content cannot overwrite: the latest is what an overwrite replaces.
  const earlier = await body("/strategies/s1/1/edit", versions);
  expect(earlier.overwrite).toBeNull();
  // The plain update sends no overwrite.
  const update = await body("/strategies/s1/edit", versions, /を更新する/);
  expect(update.save).not.toHaveProperty("overwrite");

  serve({ ...common([versions]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1" />);
  await screen.findByRole("heading", { name: "RSI逆張り" });
  // The hidden first version is left out: only the latest remains, so there is no history to open.
  expect(screen.queryByText(/変更履歴/)).toBeNull();
});

const usingOperation = (id: string, strategy: string, batch: boolean) => ({
  operation_id: id, name: "RSI逆張り", strategy_id: strategy, strategy_name: "RSI逆張り", version: 1, from: "2025-01-06",
  account: { kind: "virtual", account_id: null, label: "仮想口座(この運用専用)", initial_cash: "300000" }, batch_enabled: batch,
}) as never;

it("deletes a Strategy after listing the operations that use it (nothing cascades)", async () => {
  const paper = usingOperation("o1", "s1", false);
  const other = usingOperation("o2", "s2", true);
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "GET /api/operations": () => [200, { operations: [paper, other] }],
    "POST /api/strategies/s1/delete": () => [200, { strategy_id: "s1" }],
  });
  render(<Strategies path="/strategies/s1" />);
  fireEvent.click(await screen.findByRole("button", { name: "削除" }));
  const dialog = await screen.findByRole("dialog", { name: "Strategyの削除" });
  const list = await within(dialog).findByRole("list", { name: "使っている運用" });
  expect(list).toHaveTextContent("o1");
  expect(list).not.toHaveTextContent("o2");
  expect(within(dialog).getByText(/すべて停止済み/)).toBeInTheDocument();
  const remove = within(dialog).getByRole("button", { name: "削除する" });
  expect(remove).toBeDisabled();
  fireEvent.click(within(dialog).getByRole("checkbox"));
  fireEvent.click(remove);
  await waitFor(() => expect(location.pathname).toBe("/strategies"));
  const call = calls.find(c => c.url === "/api/strategies/s1/delete")!;
  expect(call.body).toMatchObject({ human_confirmed: true });
});

it("blocks the Strategy delete while an operation on the daily batch uses it", async () => {
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "GET /api/operations": () => [200, { operations: [usingOperation("o1", "s1", true)] }],
  });
  render(<Strategies path="/strategies/s1" />);
  fireEvent.click(await screen.findByRole("button", { name: "削除" }));
  const dialog = await screen.findByRole("dialog", { name: "Strategyの削除" });
  const list = await within(dialog).findByRole("list", { name: "使っている運用" });
  expect(list).toHaveTextContent("日バッチ対象");
  expect(within(dialog).getByText(/先に運用を止めてください/)).toBeInTheDocument();
  fireEvent.click(within(dialog).getByRole("checkbox"));
  expect(within(dialog).getByRole("button", { name: "削除する" })).toBeDisabled();
});

it("shows diagnostics of the script, blocks with a reason and saves only after human confirmation", async () => {
  const calls = serve({
    ...common(),
    "POST /api/strategies/analyze": body => [200, analysis({
      diagnostics: body.script.includes("??")
        ? [{ role: "exit", code: "DSL_PARSE", message: "式を読めません", span: { start: 0, end: 1 } } as never]
        : [],
    })],
    "POST /api/strategies": () => [200, { strategy_id: "s1", version: 1 }],
  });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  // A new Strategy starts from its data and the two calls; the editor is the only field of the definition.
  expect(scriptOf(script)).toBe("import primary jquants.equity.daily as s\n\nentry()\nexit()\n");
  expect(screen.queryByRole("textbox", { name: /^(スコア|Exit|Condition|選別)の式$/ })).toBeNull();

  typeScript(script, "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(??)");
  const diagnostics = await screen.findByRole("list", { name: "スクリプトの診断" });
  expect(diagnostics).toHaveTextContent("式を読めません");
  expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeDisabled();

  typeScript(script, SCRIPT);
  await waitFor(() => expect(screen.queryByRole("list", { name: "スクリプトの診断" })).toBeNull());
  // The name follows the draft until edited.
  await waitFor(() => expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("linear_score Entry"));
  fireEvent.change(screen.getByRole("textbox", { name: "名前" }), { target: { value: "RSI逆張り" } });

  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  const confirm = within(dialog).getByRole("button", { name: "Strategyを保存" });
  expect(confirm).toBeDisabled();
  fireEvent.click(within(dialog).getByRole("checkbox"));
  fireEvent.click(confirm);
  await waitFor(() => expect(location.pathname).toBe("/strategies/s1"));
  const save = calls.find(c => c.method === "POST" && c.url === "/api/strategies")!;
  expect(save.body).toMatchObject({ name: "RSI逆張り", human_confirmed: true, script: SCRIPT });
  // The script is the whole definition: no role is sent beside it.
  for (const old of ["declarations", "entry", "exit", "filter", "entry_threshold"]) expect(save.body).not.toHaveProperty(old);
});

it("has a 銘柄別の確認 on a saved version's screen that asks for nothing until it is opened, and then reads only", async () => {
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const fold = (await screen.findByRole("region", { name: "銘柄別の確認" })).querySelector("details")!;
  expect(fold.open).toBe(false);
  await screen.findByRole("region", { name: "試算結果" });
  expect(calls.some(c => c.url.endsWith("/earliest"))).toBe(false);
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
  await waitFor(() => expect(calls.some(c => c.url.endsWith("/earliest"))).toBe(true));
  expect(await screen.findByRole("region", { name: "銘柄別評価" })).toBeInTheDocument();
  // It reads the saved definition: no way to write a snippet into a script is offered.
  expect(screen.queryByRole("group", { name: "グラフの例" })).toBeNull();
});

it("starts the 銘柄別の確認 as it was left (per browser), and closed on a phone", async () => {
  const answers: Record<string, Answer> = {
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }],
  };
  const calls = serve(answers);
  const first = render(<Strategies path="/strategies/s1/1" />);
  const fold = (await screen.findByRole("region", { name: "銘柄別の確認" })).querySelector("details")!;
  expect(fold.open).toBe(false);
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
  await waitFor(() => expect(localStorage.getItem("qrp.strategyDetail.traceOpen")).toBe("1"));
  first.unmount();

  // Coming back (the same page again, or another version) it is open, and the evaluation starts.
  const before = calls.filter(c => c.url.endsWith("/earliest")).length;
  render(<Strategies path="/strategies/s1/1" />);
  const again = (await screen.findByRole("region", { name: "銘柄別の確認" })).querySelector("details")!;
  expect(again.open).toBe(true);
  await waitFor(() => expect(calls.filter(c => c.url.endsWith("/earliest")).length).toBeGreaterThan(before));
  again.open = false;
  fireEvent(again, new Event("toggle"));
  await waitFor(() => expect(localStorage.getItem("qrp.strategyDetail.traceOpen")).toBe("0"));
  cleanup();

  // On a phone nothing is computed by opening the screen: it starts closed even when it was left open.
  localStorage.setItem("qrp.strategyDetail.traceOpen", "1");
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: true, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
  render(<Strategies path="/strategies/s1/1" />);
  const phone = (await screen.findByRole("region", { name: "銘柄別の確認" })).querySelector("details")!;
  expect(phone.open).toBe(false);
});

it("puts 値を振る beside 試算する, above the result, and opens it from there", async () => {
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis({ parameters: [{ name: "p", kind: "Int", default: 14 }] })],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const result = await screen.findByRole("region", { name: "試算結果" });
  const fold = document.getElementById("stock-optimize") as HTMLDetailsElement;
  expect(fold.open).toBe(false);
  // The fold comes before the result, as in 為替 (a result does not push it down).
  expect(fold.compareDocumentPosition(result) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "値を振る（最適化）…" }));
  expect(fold.open).toBe(true);
  expect(document.activeElement).toBe(fold.querySelector("summary"));
});

it("evaluates every instrument with the parameter values typed in the 試算's conditions, not the declared ones", async () => {
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis({ parameters: [{ name: "p", kind: "Int", default: 14 }] })],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const fold = (await screen.findByRole("region", { name: "銘柄別の確認" })).querySelector("details")!;
  await screen.findByRole("region", { name: "試算結果" });
  fireEvent.change(screen.getByLabelText("$p"), { target: { value: "250" } });
  fold.open = true;
  fireEvent(fold, new Event("toggle"));
  // Each wait says which ask did not come (a bare "expected false to be true" did not).
  await waitFor(() => expect(calls.some(c => c.url.endsWith("/earliest") && c.body?.parameters?.p === 250), "the earliest day asked with 250").toBe(true));
  await waitFor(() => expect(calls.some(c => c.url.endsWith("/overview") && c.body?.parameters?.p === 250), "the overview asked with 250").toBe(true));
  expect(await screen.findByRole("region", { name: "銘柄別評価" })).toBeInTheDocument();
  // Every request of the 確認 carries the typed value; none asks with the declared 14 once it is typed.
  const asked = calls.filter(c => c.url.endsWith("/overview") || c.url.endsWith("/trace") || c.url.endsWith("/earliest"));
  expect(asked.at(-1)!.body.parameters, "the last ask of the 確認").toEqual({ p: 250 });
  // A value that cannot be read (being retyped) keeps the last evaluation on the screen, says so, and asks for nothing.
  const before = calls.length;
  fireEvent.change(screen.getByLabelText("$p"), { target: { value: "" } });
  expect(await screen.findByText(/直前に読めた値での評価を表示しています/)).toBeInTheDocument();
  expect(screen.getByRole("region", { name: "銘柄別評価" })).toBeInTheDocument();
  // A request already on its way (asked with 250 before the retyping) may still land under load; none asks with another value.
  expect(calls.slice(before).filter(c => c.body?.parameters && c.body.parameters.p !== 250), "asks while the value cannot be read").toEqual([]);
  fireEvent.change(screen.getByLabelText("$p"), { target: { value: "60" } });
  await waitFor(() => expect(calls.filter(c => c.url.endsWith("/overview")).at(-1)?.body.parameters, "the overview asked again with 60").toEqual({ p: 60 }));
  expect(screen.queryByText(/直前に読めた値での評価/)).toBeNull();
});

it("streams a Preview, keeps results when conditions change, and compares runs", async () => {
  let runs = 0;
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => {
      runs += 1;
      return runs === 1
        ? ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)])
        : ndjson([{ event: "started", preview_id: "p2" }, day(0, 0), day(1, 0), complete("p2", 0)]);
    },
    "POST /api/strategies/preview/details": body => body.preview_id === "p1" && runs > 1
      ? [409, { error: { code: "PREVIEW_EXPIRED", message: "expired" } }]
      : [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  // A saved version's screen runs the Preview once it opens, with the conditions a screen
  // with no history starts from: 直近1年 (here every stored day), 1,000,000円, 0 and 10bps.
  const result = await screen.findByRole("region", { name: "試算結果" });
  // The result has the fill count; the order counts and the traded total have no card (only the cost stays).
  expect(within(result).getAllByText("約定回数", { selector: "dt" })[0].parentElement).toHaveTextContent("2回");
  expect(within(result).queryByText("注文", { selector: "dt" })).toBeNull();
  // The drawdown periods and the year table the Preview computed.
  expect(within(within(result).getByRole("region", { name: "下落の期間" })).getByText("未回復")).toBeInTheDocument();
  expect(within(result).getByRole("region", { name: "年別" })).toHaveTextContent("202501-06〜01-070.1%5%2件");
  expect(within(result).queryByText(/USD\/JPY/)).toBeNull();
  expect(calls.find(c => c.url === "/api/strategies/preview")!.body).toMatchObject({
    strategy_id: "s1", version: 1, from: "2025-01-06", to: "2025-01-08", initial_cash: "1000000", commission_rate: 0, slippage_bps: 10, parameters: {},
  });
  expect(calls.filter(c => c.url === "/api/strategies/preview")).toHaveLength(1);
  expect(screen.queryByRole("note")).toBeNull();

  // A change of conditions keeps the result and marks it.
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0.001" } });
  expect(screen.getByRole("note")).toHaveTextContent("変更前の条件による結果です");
  expect(screen.getByRole("region", { name: "試算結果" })).toBeInTheDocument();

  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  expect(await screen.findByText(/この条件では売買が0件でした/)).toBeInTheDocument();
  // The comparison table of the past runs is gone (ユーザー指示 2026-11-15): the new result replaces the shown one.
  expect(screen.queryByRole("region", { name: "試算履歴の比較" })).toBeNull();
});

it("shows the role values the decisions could not use, by role", async () => {
  const unknown = [
    ...[0, 1, 2].map(i => ({ instrument_id: `JP_${i}`, decision_time: "2025-01-07T09:00:00Z", role: "exit", reason: "OUTSIDE_PRIMARY_MEMBERSHIP" })),
    { instrument_id: "JP_3", decision_time: "2025-01-07T09:00:00Z", role: "entry", reason: "ZERO_STANDARD_DEVIATION" },
  ];
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 1), { ...complete("p1", 1), unknown_cells: unknown }]),
    "POST /api/strategies/preview/details": body => [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  fireEvent.change(await screen.findByLabelText("開始日"), { target: { value: "2025-01-06" } });
  fireEvent.change(screen.getByLabelText("終了日"), { target: { value: "2025-01-07" } });
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "1000" } });
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "0" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const note = (await screen.findByText(/値が分からず判断に使えなかった日/)).closest("[role=note]") as HTMLElement;
  expect(note).toHaveTextContent("4件（スコア 1件・Exit 3件）");
  expect(note).toHaveTextContent("その日は買わず売りもしません");
  const items = within(note).getAllByRole("listitem").map(li => li.textContent);
  expect(items).toHaveLength(4);
  expect(items[0]).toContain("0 · 観測日 2025-01-07 · Exit · 対象の銘柄でない日");
  // The reason is in words; its code is only the element's title.
  expect(items[0]).not.toContain("OUTSIDE_PRIMARY_MEMBERSHIP");
  expect(within(note).getAllByTitle("OUTSIDE_PRIMARY_MEMBERSHIP")).toHaveLength(3);
  expect(note).toHaveTextContent("ほか1件");
  expect(note).not.toHaveTextContent("JP_3");
  // The details table is closed until it is opened; once opened it loads, and must not show an error either.
  expect(calls.some(c => c.url === "/api/strategies/preview/details")).toBe(false);
  fireEvent.click(screen.getByText(/^詳細表（/));
  await waitFor(() => expect(calls.some(c => c.url === "/api/strategies/preview/details")).toBe(true));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("shows the fractions of a share a split or consolidation paid in cash", async () => {
  const fractional = [
    { instrument_id: "JP_0", effective_time: "2025-01-07T00:00:00Z", factor: 0.37, quantity_before: 100, quantity_after: 270, fraction: 10 / 37, cash_in_lieu: 1 },
    { instrument_id: "JP_1", effective_time: "2025-01-07T00:00:00Z", factor: 1000, quantity_before: 100, quantity_after: 0, fraction: 0.1, cash_in_lieu: 1000 },
  ];
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 1), { ...complete("p1", 1), fractional_adjustments: fractional }]),
    "POST /api/strategies/preview/details": body => [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  fireEvent.change(await screen.findByLabelText("開始日"), { target: { value: "2025-01-06" } });
  fireEvent.change(screen.getByLabelText("終了日"), { target: { value: "2025-01-07" } });
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "1000" } });
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "0" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const note = (await screen.findByText(/端数になった株を、換算後の前日終値で現金にしました/)).closest("[role=note]") as HTMLElement;
  expect(note).toHaveTextContent("現金にしました: 2件");
  const items = within(note).getAllByRole("listitem").map(li => li.textContent);
  expect(items).toHaveLength(2);
  expect(items[0]).toContain("0 · 2025-01-07 · 端数 0.270株 · 1円");
  expect(items[1]).toContain("1,000円（保有は0株になり、売り切りました）");
});

it("says what to do before asking the Service: no data, a reversed period, an unreachable Service", async () => {
  const answers = common([[saved()]]);
  serve({ ...answers, "GET /api/features/context": () => [200, { context: { ...context, sessions: [], first: null, last: null, instruments: [] }, settings }], "POST /api/strategies/analyze": () => [200, analysis()] });
  const view = render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByText(/日本株の日足がまだありません/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  view.unmount();

  serve({ ...answers, "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-08" } });
  expect(screen.getByText(/開始日が終了日より後です/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-06" } });
  vi.mocked(fetch).mockRejectedValueOnce(new TypeError("Failed to fetch"));
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("Serviceに接続できません。QuantsDig を起動して（アプリを開くか、`quantsdig start`）から");
  expect(alert).not.toHaveTextContent("Failed to fetch");
});

/**
 * With the tax withheld, a fill's `cost` is the commission plus the tax (`tax` is the part of
 * it): the summary's 手数料＋slippage must not count the tax, and the tax is shown on its own.
 */
it("keeps the withheld tax out of the commission in the cost tiles", async () => {
  const taxed = (i: number): DayEvent => ({
    ...day(i, 0),
    // A BUY with a commission of 1 yen; a SELL with a commission of 1 and a tax of 40 withheld.
    fills: i === 1 ? [
      { order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 },
      { order_id: 2, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: -100, price: 10, cost: 41, tax: 40 },
    ] : [],
  });
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, taxed(0), taxed(1),
      { ...complete("p1", 2), result: { ...complete("p1", 2).result, taxes_paid: 40 } }]),
    "POST /api/strategies/preview/details": body => [200, {
      preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 2,
      rows: body.kind === "trades" ? [
        { order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 },
        { order_id: 2, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: -100, price: 10, cost: 41, tax: 40 },
      ] : [],
    }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "0" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  // Commission 1 + 1 and no slippage: 2 yen. The 40 yen of tax is its own tile.
  expect(result).toHaveTextContent("費用2円初期資金の0.2%手数料＋slippage");
  expect(result).toHaveTextContent("引かれた税（源泉あり）40円");
  // The trade table: the SELL's commission is 1 yen, its tax 40 yen.
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  const details = await screen.findByRole("region", { name: "詳細表" });
  const sell = (await within(details).findByText("売り")).closest("tr")!;
  expect(within(details).getAllByRole("columnheader").map(h => h.textContent)).toContain("税");
  expect(Array.from(sell.querySelectorAll("td")).map(td => td.textContent).slice(-2)).toEqual(["1", "40"]);
  // No row has a negative tax here, so the note on refunded tax is not shown.
  expect(details).not.toHaveTextContent("戻った分");
});

it("shows the traded value and costs of a result", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0.001" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "5" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  // Two fills of 100 × 10 yen with a cost of 1 yen each; slippage 5bps of each 1,000 yen.
  expect(result).not.toHaveTextContent("売買代金");
  expect(result).toHaveTextContent("費用3円初期資金の0.3%手数料＋slippage");
});

it("hides and shows the Help panel", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  await screen.findByRole("textbox", { name: "スクリプト" });
  // Help starts hidden (ユーザー指示 2026-11-04).
  expect(screen.queryByRole("complementary", { name: "関数とデータのHelp" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Helpを飛ばして口座の試算へ移動" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "書き方の説明を表示" }));
  expect(await screen.findByRole("complementary", { name: "関数とデータのHelp" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Helpを飛ばして口座の試算へ移動" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "書き方の説明を隠す" }));
  expect(screen.queryByRole("complementary", { name: "関数とデータのHelp" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Helpを飛ばして口座の試算へ移動" })).toBeNull();
});

it("shows what the script lacks as its diagnostics, and fills the Preview period from the stored days", async () => {
  serve({
    ...common(),
    "POST /api/strategies/analyze": () => [200, analysis({
      diagnostics: [
        { role: null, code: "STRATEGY_SCRIPT_EXIT_REQUIRED", message: "exit(…) が必要です", span: { start: 0, end: 0 } } as never,
      ],
    })],
  });
  render(<Strategies path="/strategies/new" />);
  // The untouched template is no error yet: no list of diagnostics and a note instead; once typed in, the diagnostics show.
  const editor = await screen.findByRole("textbox", { name: "スクリプト" });
  expect(await screen.findByText(/まだ式が入っていません/)).toBeInTheDocument();
  expect(screen.queryByRole("list", { name: "スクリプトの診断" })).toBeNull();
  expect((await screen.findAllByText("式を入力すると試算・保存できます。")).length).toBeGreaterThan(0);
  typeScript(editor, "import primary jquants.equity.daily as s\n\nentry(s.adj_close > 1)\n");
  expect(await screen.findByRole("list", { name: "スクリプトの診断" })).toHaveTextContent("exit(…) が必要です");
  expect(screen.getAllByText("式の診断を解消すると試算・保存できます。").length).toBeGreaterThan(0);

  const group = await screen.findByRole("group", { name: "期間" });
  fireEvent.click(within(group).getByRole("button", { name: "全期間" }));
  expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-06");
  expect(screen.getByLabelText("終了日")).toHaveValue("2025-01-08");
  fireEvent.click(within(group).getByRole("button", { name: "直近1年" }));
  expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-06");
});

it("offers rule types on the empty editor, and a chosen one fills the script and the name without saving", async () => {
  const calls = serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const editor = await screen.findByRole("textbox", { name: "スクリプト" });
  const types = await screen.findByRole("region", { name: "売買ルールの型" });
  expect(types).toHaveTextContent("成績の良し悪しの見本ではありません");
  fireEvent.click(within(types).getByRole("button", { name: "底の切り上げ" }));
  expect(editor).toHaveTextContent("value_when(valley");
  expect(screen.getByLabelText("名前")).toHaveValue("[サンプル] 底の切り上げ");
  expect((screen.getByLabelText("説明") as HTMLTextAreaElement).value).toContain("買い: 直近の底（谷）が、1つ前の底より高いとき。");
  expect(screen.getByText(/「底の切り上げ」の型を入れました/)).toBeInTheDocument();
  // A type left as it came keeps the types offered, so another can be taken (nothing is lost): a second one replaces it.
  fireEvent.click(within(screen.getByRole("region", { name: "売買ルールの型" })).getByRole("button", { name: "平均の上抜け" }));
  expect(editor).toHaveTextContent("rolling_mean(s.adj_close, 25)");
  expect(screen.getByLabelText("名前")).toHaveValue("[サンプル] 平均の上抜け");
  // Once the name is edited, the types are gone: the edit would be lost by taking another.
  fireEvent.change(screen.getByLabelText("名前"), { target: { value: "私の平均線" } });
  expect(screen.queryByRole("region", { name: "売買ルールの型" })).toBeNull();
  // ...and they do not come back when a later edit makes the name the type's own again (a list opening there moved the screen down by its height).
  fireEvent.change(screen.getByLabelText("名前"), { target: { value: "[サンプル] 平均の上抜け" } });
  expect(screen.queryByRole("region", { name: "売買ルールの型" })).toBeNull();
  expect(calls.filter(c => c.method === "POST" && c.url === "/api/strategies").length).toBe(0);
});

it("does not open the type list again when edits bring the script back to the empty one (the third market ticked took its line away)", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const editor = await screen.findByRole("textbox", { name: "スクリプト" });
  expect(await screen.findByRole("region", { name: "売買ルールの型" })).toBeInTheDocument();
  const empty = scriptOf(editor);
  typeScript(editor, `${empty}\nuniverse(market in (prime, standard))\n`);
  expect(screen.queryByRole("region", { name: "売買ルールの型" })).toBeNull();
  typeScript(editor, empty);
  expect(scriptOf(screen.getByRole("textbox", { name: "スクリプト" }))).toBe(empty);
  expect(screen.queryByRole("region", { name: "売買ルールの型" })).toBeNull();
});

it("starts the period as the last 245 observation days, and the period buttons follow the stored days", async () => {
  const sessions = Array.from({ length: 600 }, (_, i) => new Date(Date.UTC(2023, 0, 2) + i * 86_400_000).toISOString().slice(0, 10));
  // The calendar runs two days past the last day with bars: the period still ends on (and counts back from) the last day.
  const days = { ...context, sessions: [...sessions, "2024-08-24", "2024-08-25"], first: sessions[5], last: sessions[599] };
  serve({
    ...common([[saved()]]),
    "GET /api/features/context": () => [200, { context: days, settings }],
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview/earliest": () => [200, { from: sessions[300] }],
  });
  const { unmount } = render(<Strategies path="/strategies/s1/1" />);
  const group = await screen.findByRole("group", { name: "期間" });
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue(sessions[355]));
  expect(screen.getByLabelText("終了日")).toHaveValue(sessions[599]);
  expect(within(group).getByRole("button", { name: "直近1年" })).toHaveAttribute("aria-pressed", "true");
  expect(group).toHaveTextContent("245営業日");

  // 直近2年 would start before the first day the definition can start: the start moves there and says so.
  fireEvent.click(within(group).getByRole("button", { name: "直近2年" }));
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue(sessions[300]));
  expect(screen.getByText(new RegExp(`取得済みの日足に収めた最初の日（${sessions[300]}）`))).toBeInTheDocument();
  expect(within(group).getByRole("button", { name: "直近2年" })).toHaveAttribute("aria-pressed", "true");

  // A typed day leaves the buttons.
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: sessions[400] } });
  expect(within(group).getByRole("button", { name: "直近2年" })).toHaveAttribute("aria-pressed", "false");
  expect(group).toHaveTextContent("200営業日");
  unmount();
});

it("keeps the 確認's period and the 試算's period apart in the editor, names each, and says when they differ", async () => {
  const sessions = Array.from({ length: 600 }, (_, i) => new Date(Date.UTC(2023, 0, 2) + i * 86_400_000).toISOString().slice(0, 10));
  const days = { ...context, sessions, first: sessions[5], last: sessions[599] };
  serve({
    ...common([[saved()]]),
    "GET /api/features/context": () => [200, { context: days, settings }],
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview/earliest": () => [200, { from: sessions[10] }],
  });
  const { unmount } = render(<Strategies path="/strategies/s1/edit" />);
  const group = await screen.findByRole("group", { name: "期間" });
  expect(within(group).getByText("試算の期間")).toBeInTheDocument();
  expect(screen.getByText("確認の期間")).toBeInTheDocument();
  // The 試算 starts at 直近1年; the 確認 starts at the first day the definition can start: they differ, and each says so.
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue(sessions[355]));
  await waitFor(() => expect(screen.getByLabelText("確認の開始日")).toHaveValue(sessions[10]));
  expect(screen.getByText(new RegExp(`試算の期間は ${sessions[355]}〜${sessions[599]} で、確認の期間とは別です`))).toBeInTheDocument();
  expect(await screen.findByText(new RegExp(`確認の期間は ${sessions[10]}〜${sessions[599]} で、試算の期間とは別です`))).toBeInTheDocument();

  // Changing the 確認 does not change the 試算.
  fireEvent.change(screen.getByLabelText("確認の開始日"), { target: { value: sessions[400] } });
  expect(screen.getByLabelText("開始日")).toHaveValue(sessions[355]);

  // 「試算の期間にそろえる」 takes the 試算's days for the 確認; then neither says it differs.
  fireEvent.click(screen.getByRole("button", { name: "試算の期間にそろえる" }));
  await waitFor(() => expect(screen.getByLabelText("確認の開始日")).toHaveValue(sessions[355]));
  expect(screen.queryByText(/期間とは別です/)).toBeNull();

  // The other way: change the 確認, then take its days for the 試算 (the Preview is not run by it).
  fireEvent.change(screen.getByLabelText("確認の開始日"), { target: { value: sessions[300] } });
  fireEvent.click(await screen.findByRole("button", { name: "確認の期間にそろえる" }));
  expect(screen.getByLabelText("開始日")).toHaveValue(sessions[300]);
  expect(within(group).getByRole("button", { name: "直近1年" })).toHaveAttribute("aria-pressed", "false");
  expect(screen.queryByText(/期間とは別です/)).toBeNull();
  unmount();
});

it("runs the Preview by itself when a period button is pressed, not when a day is typed or in the editor", async () => {
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 0), "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }] });
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  const view = render(<Strategies path="/strategies/s1/1" />);
  await screen.findByRole("region", { name: "試算結果" });
  expect(previews()).toHaveLength(1);

  // The same conditions again: the shown result is already of them.
  fireEvent.click(within(screen.getByRole("group", { name: "期間" })).getByRole("button", { name: "直近2年" }));
  await waitFor(() => expect(calls.filter(c => c.url === "/api/strategies/preview/earliest")).toHaveLength(1));
  expect(previews()).toHaveLength(1);
  // A typed condition waits for 「試算する」.
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "500000" } });
  fireEvent.click(within(screen.getByRole("group", { name: "期間" })).getByRole("button", { name: "直近1年" }));
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body).toMatchObject({ initial_cash: "500000", from: "2025-01-06", to: "2025-01-08" });
  fireEvent.change(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" }), { target: { value: "2025-01-07" } });
  await new Promise(r => setTimeout(r, 50));
  expect(previews()).toHaveLength(2);
  view.unmount();
  forgetRuns();
  localStorage.clear();

  // The editor does not run on opening.
  render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  fireEvent.change(screen.getByRole("textbox", { name: "保有上限" }), { target: { value: "5" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  await new Promise(r => setTimeout(r, 50));
  expect(previews()).toHaveLength(2);
});

it("keeps a button's period on the next day as that button's days up to the new last day", async () => {
  const sessions = Array.from({ length: 400 }, (_, i) => new Date(Date.UTC(2023, 0, 2) + i * 86_400_000).toISOString().slice(0, 10));
  const answers = { ...common([[saved()]]), ...runOnce("p1", 0) };
  let days = { ...context, sessions: sessions.slice(0, 399), first: sessions[0], last: sessions[398] };
  serve({ ...answers, "GET /api/features/context": () => [200, { context: days, settings }] });
  const first = render(<Strategies path="/strategies/s1/1" />);
  await waitFor(() => expect(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" })).toHaveValue(sessions[154]));
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "1000" } });
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "0" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });
  first.unmount();

  // The same stored days: the same period, so the result is current.
  render(<Strategies path="/strategies/s1/1" />);
  await screen.findByRole("region", { name: "試算結果" });
  expect(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" })).toHaveValue(sessions[154]);
  expect(screen.queryByText("変更前の条件による結果です。再試算が必要です。")).toBeNull();
  cleanup();

  // One more day: 直近1年 up to it.
  days = { ...context, sessions, first: sessions[0], last: sessions[399] };
  render(<Strategies path="/strategies/s1/1" />);
  await waitFor(() => expect(screen.getByLabelText("終了日", { selector: "input[aria-label='終了日']" })).toHaveValue(sessions[399]));
  expect(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" })).toHaveValue(sessions[155]);
  expect(screen.getByRole("textbox", { name: "初期資金" })).toHaveValue("1000");
});

/** Holds the answers to `paths` back until `release` is called (after the others arrived). */
function holdBack(paths: string[]) {
  const answer = globalThis.fetch;
  let release!: () => void;
  const released = new Promise<void>(r => { release = r; });
  vi.stubGlobal("fetch", async (url: RequestInfo | URL, init?: RequestInit) => {
    if (paths.includes(String(url))) await released;
    return answer(url, init);
  });
  return release;
}

it("runs on opening with the period of the stored days when they arrive after the definition's check", async () => {
  const sessions = Array.from({ length: 400 }, (_, i) => new Date(Date.UTC(2023, 0, 2) + i * 86_400_000).toISOString().slice(0, 10));
  let days = { ...context, sessions: sessions.slice(0, 399), first: sessions[0], last: sessions[398] };
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 0), "GET /api/features/context": () => [200, { context: days, settings }] });
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  const first = render(<Strategies path="/strategies/s1/1" />);
  await screen.findByRole("region", { name: "試算結果" });
  expect(previews()[0].body).toMatchObject({ from: sessions[154], to: sessions[398] });
  first.unmount();

  // The next day: the definition's check answers first, the stored days later.
  days = { ...context, sessions, first: sessions[0], last: sessions[399] };
  const release = holdBack(["/api/features/context"]);
  render(<Strategies path="/strategies/s1/1" />);
  await waitFor(() => expect(calls.filter(c => c.url === "/api/strategies/analyze").length).toBeGreaterThan(1));
  await new Promise(r => setTimeout(r, 50));
  expect(previews()).toHaveLength(1);
  release();
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body).toMatchObject({ from: sessions[155], to: sessions[399] });
});

it("drops the run waiting for the definition's check when a condition is typed meanwhile", async () => {
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 0) });
  const release = holdBack(["/api/strategies/analyze"]);
  render(<Strategies path="/strategies/s1/1" />);
  fireEvent.change(await screen.findByRole("textbox", { name: "初期資金" }), { target: { value: "500000" } });
  release();
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  await new Promise(r => setTimeout(r, 50));
  expect(calls.filter(c => c.url === "/api/strategies/preview")).toHaveLength(0);
});

it("moves the start to the first day the Service accepts and runs again when the start is too early for the history", async () => {
  let asked = 0;
  const calls = serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview": () => ++asked === 1
      ? [400, { error: { code: "DSL_INSUFFICIENT_HISTORY", message: "暦の先頭より前の履歴が必要な式です", diagnostics: [] } }]
      : ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-07" }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });
  expect(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" })).toHaveValue("2025-01-07");
  expect(screen.getByText(/開始日を2025-01-06から2025-01-07に動かして試算しました/)).toBeInTheDocument();
  expect(screen.queryByRole("alert")).toBeNull();
  const previews = calls.filter(c => c.url === "/api/strategies/preview");
  expect(previews.map(c => c.body.from)).toEqual(["2025-01-06", "2025-01-07"]);
});

it("fills 「全期間」 from the first start the Service accepts for the definition", async () => {
  let earliest: [number, unknown] = [200, { from: "2025-01-07" }];
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis({ parameters: [{ name: "p", kind: "Int", default: 14 }] })],
    "POST /api/strategies/preview/earliest": () => earliest,
  });
  render(<Strategies path="/strategies/s1/1" />);
  // The parameter's field holds its declared value once the analysis is in.
  await waitFor(() => expect(screen.getByLabelText("$p")).toHaveValue("14"));
  const group = await screen.findByRole("group", { name: "期間" });
  const button = within(group).getByRole("button", { name: "全期間" });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  // The day the Service names: the stored days and the history the expressions read before the start.
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-07"));
  expect(screen.getByLabelText("終了日")).toHaveValue("2025-01-08");
  expect(calls.find(c => c.url === "/api/strategies/preview/earliest")?.body).toEqual({ strategy_id: "s1", version: 1, parameters: { p: 14 } });
  expect(screen.getByText(/取得済みの日足に収めた最初の日（2025-01-07）/)).toBeInTheDocument();

  // A definition that cannot be checked, or no start that works: the first day with bars.
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-08" } });
  earliest = [400, { error: { code: "DSL_PARAMETER_BINDING_REQUIRED", message: "x", diagnostics: [] } }];
  fireEvent.click(button);
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-06"));
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-08" } });
  earliest = [200, { from: null }];
  fireEvent.click(button);
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-06"));
  expect(screen.queryByText(/取得済みの日足に収めた最初の日/)).toBeNull();
});

async function enterConditions() {
  fireEvent.change(await screen.findByLabelText("開始日"), { target: { value: "2025-01-06" } });
  fireEvent.change(screen.getByLabelText("終了日"), { target: { value: "2025-01-07" } });
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "1000" } });
  fireEvent.change(screen.getByRole("textbox", { name: "手数料率" }), { target: { value: "0" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "0" } });
  // The holding limit is asked for when nothing gives it a value (a new script).
  fireEvent.change(screen.getByRole("textbox", { name: "保有上限" }), { target: { value: "5" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
}

const runOnce = (id: string, fills: number): Record<string, Answer> => ({
  "POST /api/strategies/analyze": () => [200, analysis()],
  "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: id }, day(0, 0), day(1, fills), complete(id, fills)]),
  "POST /api/strategies/preview/details": body => [200, {
    preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 1,
    rows: body.kind === "trades" ? [{ order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 }] : [],
  }],
});

it("runs the 試算 from the bar at the bottom, and tells the result's facts in one line at its top", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  await enterConditions();
  // The bar's button is the only one of its kind in the first view; it goes to the 試算 and runs it.
  fireEvent.click(screen.getByRole("button", { name: /^試算する（試算の区画へ移動して実行）/ }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  const line = within(result).getByRole("group", { name: "結果の要約" });
  expect(line).toHaveTextContent(/2025-01-06〜2025-01-07、初期資金1,000円で試算 → 期末資産 .*円（増減 .*）・最大下落 .*・約定 2回/);
  expect(line).not.toHaveTextContent(/良い|悪い|成功|失敗/);
  // A script of the user's own is shown as written, whole, in a fold (never cut with "…").
  expect(within(result).getByText("売買の条件（スクリプトに書いた式）")).toBeInTheDocument();
  expect(result.querySelectorAll(".strategy-rule-text").length).toBeGreaterThan(0);
  expect(result.querySelector(".strategy-rule-text")?.textContent).not.toMatch(/…$/);
});

/** Everything the 試算 needs except the fields named in `skip`. */
async function enterConditionsExcept(skip: string[]) {
  fireEvent.change(await screen.findByLabelText("開始日"), { target: { value: "2025-01-06" } });
  fireEvent.change(screen.getByLabelText("終了日"), { target: { value: "2025-01-07" } });
  const fields: Array<[string, string]> = [["初期資金", "1000"], ["手数料率", "0"], ["slippage", "0"], ["保有上限", "5"]];
  for (const [name, value] of fields) if (!skip.includes(name)) fireEvent.change(screen.getByRole("textbox", { name }), { target: { value } });
  // The script's analysis has answered (before it has, the press waits for it as it always did).
  await waitFor(() => expect(screen.queryByText("式を確認しています…")).toBeNull());
}
const trialButton = () => screen.getByRole("button", { name: /^試算する（試算の区画へ移動して実行）/ });

it("does not run when 試算する at the bottom bar is pressed with the holding limit unset: it goes to that field and says what is unset beside the button", async () => {
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  await enterConditionsExcept(["保有上限"]);
  const bar = screen.getByRole("region", { name: "保存" });
  expect(within(bar).queryByText(/未設定/)).toBeNull();
  fireEvent.click(trialButton());
  await waitFor(() => expect(screen.getByRole("textbox", { name: "保有上限" })).toHaveFocus());
  expect(within(bar).getByText("未設定: 保有上限")).toBeInTheDocument();
  expect(calls.some(c => c.url === "/api/strategies/preview")).toBe(false);
  // Setting it takes the note away; the press is not kept to run by itself afterwards.
  fireEvent.change(screen.getByRole("textbox", { name: "保有上限" }), { target: { value: "5" } });
  await waitFor(() => expect(within(bar).queryByText(/未設定/)).toBeNull());
  await new Promise(resolve => setTimeout(resolve, 50));
  expect(calls.some(c => c.url === "/api/strategies/preview")).toBe(false);
  fireEvent.click(trialButton());
  await screen.findByRole("region", { name: "試算結果" });
  expect(calls.filter(c => c.url === "/api/strategies/preview")).toHaveLength(1);
});

it("does not keep the bar's note about what is unset when the script is changed to the FX one and back", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/analyze": body => [200, String((body as { script: string }).script).startsWith("market(fx")
      ? analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules }) : analysis({ diagnostics: [] })] });
  render(<Strategies path="/strategies/new" />);
  const editor = await screen.findByRole("textbox", { name: "スクリプト" });
  typeScript(editor, SCRIPT);
  await enterConditionsExcept(["保有上限"]);
  const bar = screen.getByRole("region", { name: "保存" });
  fireEvent.click(trialButton());
  await waitFor(() => expect(within(bar).getByText("未設定: 保有上限")).toBeInTheDocument());
  // The Japanese-stock trial part leaves the screen: the note it put on the bar goes with it.
  typeScript(editor, FX_SCRIPT);
  await screen.findByRole("region", { name: "FXの試算" });
  expect(within(bar).queryByText(/未設定/)).toBeNull();
  // And it does not come back when the script goes back to the Japanese stocks.
  typeScript(editor, SCRIPT);
  await waitFor(() => expect(screen.queryByRole("region", { name: "FXの試算" })).toBeNull());
  expect(within(bar).queryByText(/未設定/)).toBeNull();
});

it("opens the fold of the costs for an unset slippage, and names every unset field in the order of the screen", async () => {
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  await enterConditionsExcept([]);
  // Both have a value when the screen opens; a cleared field is unset.
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "" } });
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "" } });
  const costs = document.querySelector("details.strategy-costs") as HTMLDetailsElement;
  expect(costs.open).toBe(false);
  fireEvent.click(trialButton());
  const bar = screen.getByRole("region", { name: "保存" });
  await waitFor(() => expect(screen.getByRole("textbox", { name: "初期資金" })).toHaveFocus());
  expect(within(bar).getByText("未設定: 初期資金、slippage")).toBeInTheDocument();
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "1000" } });
  fireEvent.click(trialButton());
  await waitFor(() => expect(screen.getByRole("textbox", { name: "slippage" })).toHaveFocus());
  expect(costs.open).toBe(true);
  expect(within(bar).getByText("未設定: slippage")).toBeInTheDocument();
  expect(calls.some(c => c.url === "/api/strategies/preview")).toBe(false);
});

it("says that a sample's name is the sample's, in the save fields and in the confirmation", async () => {
  serve(common([[saved()]]));
  render(<Strategies path="/strategies/new/sample" />);
  expect(((await screen.findByLabelText("名前")) as HTMLInputElement).value).toMatch(/^\[サンプル\]/);
  expect(screen.getByText(/名前がサンプルのままです。自分のStrategyとして残すなら/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("名前"), { target: { value: "私の25日線" } });
  expect(screen.queryByText(/名前がサンプルのままです/)).toBeNull();
});

it("says when the sample's description stays after the script is rewritten, and drafts it again from the script when asked", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new/sample" />);
  const description = await screen.findByLabelText("説明") as HTMLTextAreaElement;
  const was = description.value;
  expect(screen.queryByText(/説明はサンプルのままです/)).toBeNull();
  typeScript(screen.getByRole("textbox", { name: "スクリプト" }), SCRIPT);
  expect(await screen.findByText(/説明はサンプルのままです（式は書き換えています）/)).toBeInTheDocument();
  expect(description.value).toBe(was);
  fireEvent.click(screen.getByRole("button", { name: "説明を式から下書きし直す" }));
  await waitFor(() => expect(description.value).toBe("下書き"));
  expect(screen.queryByText(/説明はサンプルのままです/)).toBeNull();
});

it("keeps the conditions and the last result through saving", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2), "POST /api/strategies": () => [200, { strategy_id: "s1", version: 1 }] });
  const { rerender } = render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });

  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  fireEvent.click(within(dialog).getByRole("checkbox"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
  await waitFor(() => expect(location.pathname).toBe("/strategies/s1"));
  rerender(<Strategies path="/strategies/s1" />);

  // The saved version's screen has the conditions and the result, not marked stale.
  expect(await screen.findByRole("textbox", { name: "初期資金" })).toHaveValue("1000");
  expect(screen.getByLabelText("開始日", { selector: "input[aria-label='開始日']" })).toHaveValue("2025-01-06");
  expect(screen.getByRole("textbox", { name: "手数料率" })).toHaveValue("0");
  await screen.findByRole("region", { name: "試算結果" });
  expect(screen.queryByText("変更前の条件による結果です。再試算が必要です。")).toBeNull();
});

it("keeps nothing of the results in browser storage, and starts from the defaults after a reload", async () => {
  localStorage.setItem("qrp.strategy.history", "[]");
  serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  const first = render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  expect(within(result).getByRole("region", { name: "下落の期間" })).toHaveTextContent("5%2025-01-062025-01-07未回復1日（期末まで）");
  // Instrument names next to ids in the detail tables.
  expect(await within(result).findByText("トヨタ")).toBeInTheDocument();
  // Nothing is kept in the browser (ユーザー指示 2026-11-15): the old history key is cleared too.
  expect(localStorage.getItem("qrp.strategy.history")).toBeNull();
  expect(localStorage.getItem("qrp.strategy.history.demo")).toBeNull();

  first.unmount();
  forgetRuns();
  render(<Strategies path="/strategies/s1/1" />);
  // After a reload the conditions are the defaults, not the last ones typed, and no result is shown.
  expect(await screen.findByRole("textbox", { name: "初期資金" })).toHaveValue("1000000");
  expect(screen.queryByRole("region", { name: "試算結果" })).toBeNull();
});

it("filters the decisions table by outcome", async () => {
  const calls = serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  fireEvent.click(screen.getByRole("tab", { name: "判断" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "判断" }), { target: { value: "ENTRY_BELOW_THRESHOLD" } });
  await waitFor(() => expect(calls.some(c => c.url === "/api/strategies/preview/details" && c.body.outcome === "ENTRY_BELOW_THRESHOLD")).toBe(true));
});

it("counts the decisions under the summary and lists the instruments by contribution", async () => {
  const calls = serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview/details": body => [200, body.kind === "instruments"
      ? { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 2, total_change: 1, cash_adjustment: 0, rows: [
          { instrument_id: "JP_7203", contribution: 3, holding_value_change: 3, trading_cashflow: 0, cost: 1, buys: 2, sells: 0, quantity_after: 200 },
          { instrument_id: "JP_6758", contribution: -2, holding_value_change: 0, trading_cashflow: -2, cost: 0, buys: 0, sells: 0, quantity_after: 0 },
        ] }
      : { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const counts = await screen.findByRole("group", { name: "判断の内訳" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  // Most first; the BUY signals say how many the cash at the next open could not buy.
  expect(counts).toHaveTextContent("判断 5件: 購入候補 3・スコアが閾値未満 2");
  expect(counts).toHaveTextContent("買い 4件 → 約定 2・翌日の始値で残金不足 1・翌日が買えない一字の日 1");
  // The carried orders are SELLs and ADD BUYs together, so they are not a part of the SELL line: no SELL signal, yet one carried.
  expect(counts).toHaveTextContent("売り 0件 → 約定 0");
  expect(counts).not.toHaveTextContent("約定 0・一字の日");
  expect(counts).toHaveTextContent("一字の日で持ち越し 1（売り・追加の買い）");
  fireEvent.click(screen.getByRole("tab", { name: "銘柄別の寄与" }));
  const table = (await screen.findByRole("columnheader", { name: "期末の数量" })).closest("table")!;
  expect(within(table).getAllByRole("row")[1]).toHaveTextContent("7203トヨタ33012・0200");
  expect(screen.getByText(/資産の増減 1円 = 銘柄の寄与の合計 \+ 現金の調整 0円/)).toBeInTheDocument();
  expect(calls.some(c => c.url === "/api/strategies/preview/details" && c.body.kind === "instruments")).toBe(true);
});

it("says why a run did not buy: the reasons of the rows outside the purchase targets", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 0) });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const counts = await screen.findByRole("group", { name: "判断の内訳" });
  expect(counts).toHaveTextContent("判断 4件: 買付対象の条件外 4（単元規則の適用期間外 4）");
  expect(counts).toHaveTextContent("買い 0件 → 約定 0");
});

it("marks split days in the instrument view", async () => {
  serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview/instrument": () => [200, {
      preview_id: "p1", instrument_id: "JP_7203", code: "72030", name: "トヨタ", period: { from: "2025-01-06", to: "2025-01-07" },
      decisions: [], decisions_truncated: false, fills: [],
      prices: [{ day: "2025-01-06", open: 20, high: 20, low: 20, close: 20 }, { day: "2025-01-07", open: 10, high: 10, low: 10, close: 10 }], splits: [{ day: "2025-01-07", factor: 0.5 }],
    }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  fireEvent.click(await within(result).findByRole("button", { name: "7203" }));
  const panel = await screen.findByRole("region", { name: "銘柄の判断と価格" });
  expect(await within(panel).findByRole("img", { name: /2025-01-07 分割（調整係数 0.5）/ })).toBeInTheDocument();
  expect(within(panel).getByRole("note")).toHaveTextContent("分割日: 2025-01-07（調整係数 0.5）");
});

it("draws each trade of the instrument as a band shaded by its result, with its buy and sale prices, and lists the holding periods", async () => {
  serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview/instrument": () => [200, {
      preview_id: "p1", instrument_id: "JP_7203", code: "72030", name: "トヨタ", period: { from: "2025-01-06", to: "2025-01-10" },
      decisions: [], decisions_truncated: false,
      fills: [
        { order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-06T00:00:00Z", quantity: 100, price: 10, cost: 1 },
        { order_id: 2, instrument_id: "JP_7203", fill_time: "2025-01-08T00:00:00Z", quantity: -100, price: 11, cost: 1 },
        { order_id: 3, instrument_id: "JP_7203", fill_time: "2025-01-09T00:00:00Z", quantity: 100, price: 12, cost: 1 },
      ],
      prices: ["06", "07", "08", "09", "10"].map((d, i) => ({ day: `2025-01-${d}`, open: 10 + i, high: 10 + i, low: 10 + i, close: 10 + i })), splits: [],
    }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  fireEvent.click(await within(result).findByRole("button", { name: "7203" }));
  const panel = await screen.findByRole("region", { name: "銘柄の判断と価格" });
  expect(await within(panel).findByText(/帯=保有期間/)).toHaveTextContent("2025-01-06〜2025-01-08、2025-01-09〜期末（保有中）");
  // The sale at 11 over a buy at 10 is a win; the trade still held is valued at the last close (14) over its buy at 12.
  expect([...panel.querySelectorAll(".strategy-trade-fill title")].map(t => t.textContent)).toEqual([
    "売り 2025-01-06〜2025-01-08 買値10 → 売値11（+10.0%）",
    "保有中 2025-01-09〜2025-01-10 買値12 → 期末の終値14（+16.7%）",
  ]);
  expect(panel.querySelectorAll(".strategy-trade-win-2, .strategy-trade-win-3").length).toBeGreaterThan(0);
});

it("says a sale past the cut of the decisions cannot be told as a part or the whole, and runs a held band to the end of the period", async () => {
  serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview/instrument": () => [200, {
      preview_id: "p1", instrument_id: "JP_7203", code: "72030", name: "トヨタ", period: { from: "2025-01-06", to: "2025-01-10" },
      // The decisions stop at 2025-01-07 (a count); the sale on 01-08 is past it.
      decisions: [{ observation_day: "2025-01-07", decision_time: "2025-01-07T09:00:00Z", instrument_id: "JP_7203", qualification: "QUALIFIED", order_qualification: "QUALIFIED", filter: null,
        entry: { value: 0, reason: null }, exit: { value: 0, reason: null }, held: true, outcome: "NO_ENTRY", adopted: false }], decisions_truncated: true,
      fills: [
        { order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-06T00:00:00Z", quantity: 100, price: 10, cost: 1 },
        { order_id: 2, instrument_id: "JP_7203", fill_time: "2025-01-08T00:00:00Z", quantity: -100, price: 11, cost: 1 },
        { order_id: 3, instrument_id: "JP_7203", fill_time: "2025-01-09T00:00:00Z", quantity: 100, price: 12, cost: 1 },
      ],
      prices: ["06", "07", "08", "09"].map((d, i) => ({ day: `2025-01-${d}`, open: 10 + i, high: 10 + i, low: 10 + i, close: 10 + i })), splits: [],
    }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  fireEvent.click(await within(result).findByRole("button", { name: "7203" }));
  const panel = await screen.findByRole("region", { name: "銘柄の判断と価格" });
  expect(await within(panel).findByText(/帯=保有期間/)).toHaveTextContent("2025-01-06〜2025-01-08（一部か全部か判定できません）");
  expect(panel).toHaveTextContent("2025-01-07 より後の売りは、一部売り（exit1〜exit4）か全売りかを判定できません");
  expect([...panel.querySelectorAll(".strategy-trade-fill title")].map(t => t.textContent)).toEqual([
    expect.stringContaining("判断の履歴が途中で切れているため"),
  ]);
});

it("shows the Strategy's import syntax in Help", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "書き方の説明を表示" }));
  const help = await screen.findByRole("complementary", { name: "関数とデータのHelp" });
  await waitFor(() => expect(help).toHaveTextContent("import [primary] jquants.equity.daily as 名前"));
  expect(help).toHaveTextContent("import primary jquants.equity.daily as s → s.close");
  expect(help).not.toHaveTextContent("input [primary]");
});

it("writes a chart snippet from Help into the script: variables above entry, charts at the end, and says what it did", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" }) 
  typeScript(script, SCRIPT);
  fireEvent.click(await screen.findByRole("button", { name: "書き方の説明を表示" }));
  const pane = await screen.findByRole("complementary", { name: "関数とデータのHelp" });
  expect(pane).toHaveTextContent("グラフ（chart）と変数の属性");
  // The Help starts with the shortest example and what each of its lines does.
  expect(pane).toHaveTextContent("最短の例（3行）");
  expect(within(pane).getByRole("link", { name: "この例を開いて試算する" })).toHaveAttribute("href", "/strategies/new/sample");
  expect(pane).toHaveTextContent("chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)");
  fireEvent.click(within(pane).getByRole("button", { name: "MACDのスニペットを挿入" }));
  const lines = scriptOf(script).split("\n");
  expect(lines.indexOf("macd_hist = macd_line - macd_signal")).toBeLessThan(lines.findIndex(l => l.startsWith("entry(")));
  expect(lines.at(-2)).toBe("chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)");
  expect(screen.getAllByRole("status").some(e => e.textContent?.includes("「MACD」をスクリプトに書き足しました"))).toBe(true);
  // Again: the names are taken, so the whole set takes _2.
  fireEvent.click(within(pane).getByRole("button", { name: "MACDのスニペットを挿入" }));
  expect(scriptOf(script)).toContain("macd_signal_2 = ema(macd_line_2, $macd_signal_bars_2, start=first)");
  expect(screen.getAllByRole("status").some(e => e.textContent?.includes("末尾に _2 を付けました"))).toBe(true);
});

it("keeps the structure while the next answer is awaited (dimmed, its names not jumping), and gives it back live when the answer comes", async () => {
  const text = "import primary jquants.equity.daily as s\ncheap = s.close < 100\nentry(cheap)\nexit(s.close < 1)";
  const at = (piece: string) => { const start = text.indexOf(piece); return { start, end: start + piece.length }; };
  const withCheap = () => analysis({ variables: [{ name: "cheap", span: at("cheap = s.close < 100"), body: at("s.close < 100"), kind: "market", used: true, comment: null }],
    arguments: [{ call: "entry", index: 0, name: "cheap", span: at("cheap)"), expanded: "(s.close < 100)" }] });
  let asked = 0;
  let finish = () => {};
  serve({
    ...common([[saved({ script: text })]]),
    "POST /api/strategies/analyze": () => {
      asked += 1;
      if (asked === 1) return [200, withCheap()];
      // The second answer is held back until the test lets it go.
      return new Response(new ReadableStream<Uint8Array>({ start(controller) {
        finish = () => { controller.enqueue(new TextEncoder().encode(JSON.stringify(withCheap()))); controller.close(); };
      } }), { status: 200, headers: { "content-type": "application/json" } });
    },
  });
  render(<Strategies path="/strategies/s1/edit" />);
  const structure = await screen.findByRole("complementary", { name: "構成" });
  expect(structure.closest("[aria-busy]")).toBeNull();
  expect(within(structure).getByRole("button", { name: "cheap" })).toBeInTheDocument();
  typeScript(screen.getByRole("textbox", { name: "スクリプト" }), `${text}\n`);
  await waitFor(() => expect(asked).toBe(2));
  // Awaiting: the structure is still there, marked as busy, and its names are plain text (their places are the old text's).
  const waiting = screen.getByRole("complementary", { name: "構成" });
  expect(waiting.closest("[aria-busy='true']")).not.toBeNull();
  expect(waiting).toHaveTextContent("cheap");
  expect(within(waiting).queryAllByRole("button")).toHaveLength(0);
  finish();
  await waitFor(() => expect(screen.getByRole("complementary", { name: "構成" }).closest("[aria-busy]")).toBeNull());
  expect(within(screen.getByRole("complementary", { name: "構成" })).getByRole("button", { name: "cheap" })).toBeInTheDocument();
});

it("keeps the trial's parameter fields (dimmed) while the next answer is awaited, and does not let the trial run on them", async () => {
  const text = "import primary jquants.equity.daily as s\nentry(s.close > $n)\nexit(s.close < 1)";
  const withParameter = () => analysis({ parameters: [{ name: "n", kind: "Int", default: 20 }] });
  let asked = 0;
  let finish = () => {};
  serve({
    ...common([[saved({ script: text })]]),
    "POST /api/strategies/analyze": () => {
      asked += 1;
      if (asked === 1) return [200, withParameter()];
      return new Response(new ReadableStream<Uint8Array>({ start(controller) {
        finish = () => { controller.enqueue(new TextEncoder().encode(JSON.stringify(withParameter()))); controller.close(); };
      } }), { status: 200, headers: { "content-type": "application/json" } });
    },
  });
  render(<Strategies path="/strategies/s1/edit" />);
  const field = await screen.findByRole("textbox", { name: "$n" });
  expect(field.closest("[aria-busy]")).toBeNull();
  typeScript(screen.getByRole("textbox", { name: "スクリプト" }), `${text}\n`);
  await waitFor(() => expect(asked).toBe(2));
  // Awaiting: the field stays (dimmed, busy), and the run button waits.
  const waiting = screen.getByRole("textbox", { name: "$n" });
  expect(waiting.closest("[aria-busy='true']")).not.toBeNull();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  finish();
  await waitFor(() => expect(screen.getByRole("textbox", { name: "$n" }).closest("[aria-busy]")).toBeNull());
});

it("keeps the editor when the completion list cannot be made (a help whose statement has no arguments), and tells the console", async () => {
  const errors = vi.spyOn(console, "error").mockImplementation(() => {});
  // A statement without `args` makes the list of reserved words throw (`s.args.map`): a help this screen cannot read.
  const broken = { ...help, script: { ...help.script, statements: [{ name: "entry" }] } };
  serve({ ...common(), "GET /api/features/help": () => [200, broken], "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  typeScript(script, `${SCRIPT}\nx = pc`);
  await new Promise(resolve => setTimeout(resolve, 500));
  expect(screen.getByRole("textbox", { name: "スクリプト" })).toBeInTheDocument();
  expect(errors).toHaveBeenCalledWith("completion failed", expect.any(TypeError));
  errors.mockRestore();
});

it("writes a snippet from the completion at the start of a line, in place of the word typed", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  const typed = `${SCRIPT}\nrs`;
  typeScript(script, typed);
  const options = await screen.findByRole("listbox", { name: "補完の候補" });
  expect(options).toHaveTextContent("スニペット: RSI");
  expect(pressKey(script, "Tab")).toBe(false);
  expect(scriptOf(script)).toContain("rsi_value = 100 * rsi_up / (rsi_up + rsi_down)");
  expect(scriptOf(script)).not.toMatch(/^rs$/m);
  expect(scriptOf(script).endsWith("chart(rsi_value, hline = 50, ymin = 0, ymax = 100, pane = true)\n")).toBe(true);
});

it("keeps the caret on the empty line after a completion's snippet, so that the next one can be typed at once, and never takes a line that is not the typed word", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  typeScript(script, `${SCRIPT}\nrsi`);
  await screen.findByRole("listbox", { name: "補完の候補" });
  expect(pressKey(script, "Tab")).toBe(false);
  // The caret is at the end (after the chart line), not on the first line the snippet wrote.
  const after = scriptOf(script);
  expect(selectionOf(script)).toEqual([after.length, after.length]);
  expect(after.endsWith("pane = true)\n")).toBe(true);
  // The next word typed there and completed leaves the RSI's lines (its @comment above all) as they are.
  typeScript(script, `${after}macd`);
  await screen.findByRole("listbox", { name: "補完の候補" });
  expect(pressKey(script, "Tab")).toBe(false);
  const both = scriptOf(script);
  expect(both).toContain('@comment "RSI(Wilder平均)の期間（本数）"');
  expect(both).toContain("macd_hist = macd_line - macd_signal");
  // A word typed in front of other text on its line goes alone: the rest of the line stays.
  typeScript(script, `${SCRIPT}\n@comment "memo"`, SCRIPT.length + 1);
  typeScript(script, `${SCRIPT}\nrsi@comment "memo"`, SCRIPT.length + 4);
  await screen.findByRole("listbox", { name: "補完の候補" });
  expect(pressKey(script, "Tab")).toBe(false);
  expect(scriptOf(script)).toContain('@comment "memo"');
  expect(scriptOf(script)).not.toContain("rsi@comment");
});

it("lists the callable Features in Help and shows what a call stands for", async () => {
  serve({
    ...common(),
    "POST /api/strategies/analyze": () => [200, analysis({ calls: [{ role: "entry", name: "rsi", feature_id: "f1", version: 2, span: { start: 13, end: 32 }, expanded: "(100 - s.close)" }] })],
  });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "書き方の説明を表示" }));
  const helpPane = await screen.findByRole("complementary", { name: "関数とデータのHelp" });
  await waitFor(() => expect(helpPane).toHaveTextContent("rsi(s, Period=14)"));
  expect(helpPane).toHaveTextContent("保存した分析指標（1）");
  const details = await screen.findByLabelText("呼び出した分析指標");
  fireEvent.click(within(details).getByText(/展開後の式を見る/));
  expect(details.querySelector("pre.feature-source")!.textContent).toContain("(100 - s.close)");
});

it("moves to the result after a Preview and, on reopening on the same page, says the last result at the top", async () => {
  const scrolled: Element[] = [];
  const scrollIntoView = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function () { scrolled.push(this); };
  serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  const first = render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  // The finished result takes the focus and the view, so a phone does not scroll past the conditions.
  await waitFor(() => expect(document.activeElement).toBe(result));
  expect(scrolled).toContain(result);
  // The line at the top says the result and jumps to it.
  const last = screen.getByRole("group", { name: "直前の結果" });
  expect(last).toHaveTextContent("増減 0.1%・最大下落 5%・約定2件");
  fireEvent.change(screen.getByRole("textbox", { name: "初期資金" }), { target: { value: "2000" } });
  expect(screen.getByRole("group", { name: "直前の結果" })).toHaveTextContent("直前の結果（条件の変更前）");

  // Reopening the screen on the same page (the editor saved and moved here): the last result is at the top before any new Preview.
  first.unmount();
  scrolled.length = 0;
  render(<Strategies path="/strategies/s1/1" />);
  const reopened = await screen.findByRole("group", { name: "直前の結果" });
  await waitFor(() => expect(reopened).toHaveTextContent("増減 0.1%"));
  expect(scrolled).toHaveLength(0);
  fireEvent.click(within(reopened).getByRole("button", { name: "結果へ移動" }));
  expect(scrolled).toEqual([screen.getByRole("region", { name: "試算結果" })]);
  Element.prototype.scrollIntoView = scrollIntoView;
});

it("shows the variables' names and comments on the version's own screen, read only (no need to open the editor)", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis({
    variables: [{ name: "thin", span: { start: 0, end: 5 }, body: { start: 2, end: 5 }, kind: "market", used: true, comment: "出来高が薄い銘柄を外す" }],
    arguments: [{ call: "entry", index: 0, name: "thin", span: { start: 10, end: 14 }, expanded: "(s.volume > 100)" }],
    parameters: [{ name: "n", kind: "Int", default: 20, comment: "何日の平均で見るか" }],
  })] });
  render(<Strategies path="/strategies/s1/1" />);
  const panel = await screen.findByRole("complementary", { name: "構成" });
  expect(panel).toHaveTextContent("出来高が薄い銘柄を外す thin");
  expect(panel).toHaveTextContent("何日の平均で見るか $n（整数） 既定 20");
  // Nothing in it moves or changes a script: this is a page to read.
  expect(within(panel).queryAllByRole("button")).toHaveLength(0);
  expect(screen.queryByRole("textbox", { name: "スクリプト" })).toBeNull();
});

it("does not run the Preview by itself on a phone when a version's screen opens, and runs it from the button", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 640px)", addEventListener() {}, removeEventListener() {} }));
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  expect(await screen.findByText("開いただけでは試算しません。「試算する」を押すと始まります。")).toBeInTheDocument();
  await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeEnabled());
  await new Promise(r => setTimeout(r, 50));
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  expect(previews()).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });
  expect(previews()).toHaveLength(1);
});

it("folds the saved definition on a phone", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 640px)", addEventListener() {}, removeEventListener() {} }));
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const summary = await screen.findByText("定義（スクリプト）");
  expect(summary.closest("details")).not.toHaveAttribute("open");
});

it("starts the Help lists closed where Help sits below the editor", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 900px)", addEventListener() {}, removeEventListener() {} }));
  serve({ ...common([]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "書き方の説明を表示" }));
  const data = await screen.findByText("使えるデータ");
  expect(data.closest("details")).not.toHaveAttribute("open");
  expect(screen.getByText(/^関数（/).closest("details")).not.toHaveAttribute("open");
});

it("offers the pages above a long detail table as well", async () => {
  serve({
    ...common([[saved()]]), ...runOnce("p1", 2),
    "POST /api/strategies/preview/details": body => [200, {
      preview_id: body.preview_id, kind: body.kind, page: body.page, page_rows: 50, total: 120,
      rows: body.kind === "trades" ? [{ order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 10, cost: 1 }] : [],
    }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  const above = await screen.findByRole("group", { name: "ページ（表の上）" });
  expect(above).toHaveTextContent("1 / 3ページ");
  expect(screen.getByRole("group", { name: "ページ（表の下）" })).toHaveTextContent("1 / 3ページ");
  fireEvent.click(within(above).getByRole("button", { name: "次の50件" }));
  await waitFor(() => expect(screen.getByRole("group", { name: "ページ（表の上）" })).toHaveTextContent("2 / 3ページ"));
});

it("calls the budget and lots setting by one name, 買付対象の条件", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const result = await screen.findByRole("region", { name: "試算結果" });
  fireEvent.click(screen.getByText(/^詳細表（/));
  await screen.findByRole("region", { name: "詳細表" });
  expect(within(result).getByText("買付対象の条件", { selector: "dt" })).toBeInTheDocument();
  expect(screen.getByText(/買付対象の条件（予算/)).toHaveTextContent("候補に入れる銘柄を絞る基準です");
  fireEvent.click(screen.getByRole("tab", { name: "判断" }));
  const outcome = await screen.findByRole("combobox", { name: "判断" });
  expect(within(outcome).getByRole("option", { name: "買付対象の条件を満たさない" })).toBeInTheDocument();
  expect(document.body.textContent).not.toMatch(/候補判定|候補資格|母集団判定/);
});

it("sends only the script, and keeps select(…) in the script, not in a field of its own", async () => {
  const asked: { script: string }[] = [];
  const calls = serve({
    ...common(),
    "POST /api/strategies/analyze": body => { asked.push(body); return [200, analysis({ diagnostics: [] })]; },
    "POST /api/strategies": () => [200, { strategy_id: "s1", version: 1 }],
  });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  const text = `${SCRIPT}\nselect(s.close <= 1750)`;
  typeScript(script, text);
  await waitFor(() => expect(asked.at(-1)).toMatchObject({ script: text }));
  expect(asked.at(-1)).not.toHaveProperty("max_positions");
  // The selection has no field.
  expect(screen.queryByRole("textbox", { name: "選別の式" })).toBeNull();
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(within(dialog).getByText("スクリプト").nextElementSibling).toHaveTextContent("select(s.close <= 1750)");
  fireEvent.click(within(dialog).getByRole("checkbox", { name: /保存を承認する/ }));
  fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body).toMatchObject({ script: text }));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/strategies")?.body).not.toHaveProperty("max_positions");
});

it("shows the script's structure from the analysis and moves the editor to a name's place", async () => {
  const text = "import primary jquants.equity.daily as s\ncheap = s.close < 100\nunused = s.close > 1\nentry(cheap, s.close > 5)\nexit(s.close < 1)";
  const at = (piece: string, from = 0) => { const start = text.indexOf(piece, from); return { start, end: start + piece.length }; };
  serve({
    ...common([[saved({ script: text })]]),
    "POST /api/strategies/analyze": () => [200, analysis({
      variables: [
        { name: "cheap", span: at("cheap = s.close < 100"), body: at("s.close < 100"), kind: "market", used: true, comment: null },
        { name: "unused", span: at("unused = s.close > 1"), body: at("s.close > 1", text.indexOf("unused")), kind: "market", used: false, comment: null },
      ],
      arguments: [
        { call: "entry", index: 0, name: "cheap", span: at("cheap", text.indexOf("entry(")), expanded: "(s.close < 100)" },
        { call: "entry", index: 1, name: null, span: at("s.close > 5"), expanded: "s.close > 5" },
        { call: "exit", index: 0, name: null, span: at("s.close < 1", text.indexOf("exit(")), expanded: "s.close < 1" },
      ],
    })],
  });
  render(<Strategies path="/strategies/s1/edit" />);
  const structure = await screen.findByRole("complementary", { name: "構成" });
  expect(structure).toHaveTextContent("変数 2個");
  expect(within(structure).getByRole("region", { name: "買う（entry）" })).toHaveTextContent("条件2つ・すべて真のとき");
  expect(within(structure).getByRole("region", { name: "売る（exit）" })).toHaveTextContent("条件1つ・どれかが真のとき");
  // A name moves the editor to its place in the script and selects it.
  fireEvent.click(within(within(structure).getByRole("region", { name: "買う（entry）" })).getByRole("button", { name: "cheap" }));
  const editor = screen.getByRole("textbox", { name: "スクリプト" });
  const place = at("cheap", text.indexOf("entry("));
  await waitFor(() => expect(selectionOf(editor)).toEqual([place.start, place.end]));
  // A variable nothing uses is named in the structure, as a button to its definition.
  fireEvent.click(within(structure).getByRole("button", { name: "unused" }));
  const definition = at("unused = s.close > 1");
  await waitFor(() => expect(selectionOf(editor)).toEqual([definition.start, definition.end]));
});

it("shows a saved script in the definition and in the editor, whole with its comments", async () => {
  const text = "import primary jquants.equity.daily as s\n# 買う条件\nentry(s.close > 1) # 1円より上\nexit(s.close < 1)";
  serve({ ...common([[saved({ script: text })]]), ...runOnce("p1", 0), "POST /api/strategies/analyze": () => [200, analysis()] });
  const detail = render(<Strategies path="/strategies/s1/1" />);
  expect((await screen.findByText("スクリプト", { selector: "dt" })).nextElementSibling?.textContent).toBe(text);
  detail.unmount();
  localStorage.clear();
  serve({ ...common([[saved({ script: text })]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/edit" />);
  expect(scriptOf(await screen.findByRole("textbox", { name: "スクリプト" }))).toBe(text);
});

it("copies a Strategy into a new one: its content and a copy name, no way to update or overwrite the original", async () => {
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })],
    "POST /api/strategies": () => [200, { strategy_id: "s2", version: 1 }],
  });
  render(<Strategies path="/strategies/s1/copy" />);
  expect(await screen.findByRole("heading", { name: /を複製/ })).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("RSI逆張り（コピー）");
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(within(dialog).queryByRole("radio")).toBeNull();
  fireEvent.click(within(dialog).getByRole("checkbox", { name: /保存を承認する/ }));
  fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
  await waitFor(() => expect(location.pathname).toBe("/strategies/s2"));
  const body = calls.find(c => c.method === "POST" && c.url === "/api/strategies")!.body as Record<string, unknown>;
  expect(body).not.toHaveProperty("strategy_id");
  expect(body).not.toHaveProperty("overwrite");
  expect(body).toMatchObject({ name: "RSI逆張り（コピー）", human_confirmed: true });
  expect(body).not.toHaveProperty("max_positions");
});

it("offers the copy from the list and the detail", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  const list = render(<Strategies path="/strategies" />);
  fireEvent.click(await screen.findByRole("button", { name: "RSI逆張り を複製" }));
  expect(location.pathname).toBe("/strategies/s1/copy");
  list.unmount();
  render(<Strategies path="/strategies/s1" />);
  fireEvent.click(await screen.findByRole("button", { name: "複製して新しいStrategyを作る" }));
  expect(location.pathname).toBe("/strategies/s1/copy");
});

it("cannot save an edit of a saved Strategy until something differs, names what differs, and shows it in the confirmation", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  render(<Strategies path="/strategies/s1/edit" />);
  await screen.findByRole("textbox", { name: "スクリプト" });
  const bar = screen.getByRole("region", { name: "保存" });
  // Nothing typed (the conditions of the Preview are not part of the saved content): nothing to save.
  await waitFor(() => expect(within(bar).getByText("変更はありません")).toBeInTheDocument());
  expect(within(bar).getByRole("button", { name: "保存内容を確認" })).toBeDisabled();
  expect(await within(bar).findByText("変更がないため保存できません")).toBeInTheDocument();
  fireEvent.change(await screen.findByLabelText("開始日"), { target: { value: "2025-01-06" } });
  expect(within(bar).getByRole("button", { name: "保存内容を確認" })).toBeDisabled();
  fireEvent.change(screen.getByRole("textbox", { name: "名前" }), { target: { value: "改名" } });
  await waitFor(() => expect(within(bar).getByText("未保存の変更があります（名前）")).toBeInTheDocument());
  await waitFor(() => expect(within(bar).getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(within(bar).getByRole("button", { name: "保存内容を確認" }));
  const diff = within(screen.getByRole("dialog", { name: "保存内容の確認" })).getByRole("region", { name: "前の内容との違い" });
  expect(diff).toHaveTextContent("RSI逆張り → 改名");
  expect(diff).not.toHaveTextContent("スクリプト");
});

it("does not show a difference in the newlines at the end as an empty line", () => {
  expect(lineDiff("a\nb\n", "a\nb")).toEqual([]);
  expect(lineDiff("a\nb", "a\nb\n\n")).toEqual([]);
  expect(lineDiff("a\nb\n", "a\nc\n")).toEqual([{ sign: "-", line: "b" }, { sign: "+", line: "c" }]);
});

it("points an empty list to the sample, and names the source of a copy", async () => {
  serve(common());
  const empty = render(<Strategies path="/strategies" />);
  expect(await screen.findByRole("link", { name: "サンプルを開いて" })).toHaveAttribute("href", "/strategies/new/sample");
  empty.unmount();
  serve(common([[saved()]]));
  render(<Strategies path="/strategies/s1/copy" />);
  expect(await screen.findByText(/複製元は s1「RSI逆張り」 です/)).toBeInTheDocument();
});

it("lists the lines that differ between two scripts", () => {
  expect(lineDiff("a\nb\nc", "a\nb\nc")).toEqual([]);
  expect(lineDiff("a\nb\nc", "a\nx\nc\nd")).toEqual([
    { sign: "-", line: "b" }, { sign: "+", line: "x" }, { sign: "+", line: "d" },
  ]);
});

it("opens the sample from the home link into a new Strategy: its script and names, a note, no draft apart from a new one", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  render(<Strategies path="/strategies/new/sample" />);
  expect(await screen.findByRole("heading", { name: "サンプルを開く" })).toBeInTheDocument();
  expect(scriptOf(await screen.findByRole("textbox", { name: "スクリプト" }))).toContain("rolling_mean(s.adj_close, 25)");
  expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("[サンプル] 25日平均の上抜けで買う（最短の例）");
  expect(screen.queryByText(/まだ式が入っていません/)).toBeNull();
  // The sample's description points to the holding limit of the trial instead of stating a Strategy's own.
  expect((screen.getByRole("textbox", { name: "説明" }) as HTMLTextAreaElement).value).toMatch(/保有上限は試算の条件で決めます/);
});

/** User decision 2026-11-21 (made required): with no value to start from (a version that never had a limit, a first run), the field is asked for; no limit is an answer given on purpose. */
it("asks for the holding limit when nothing gives it a value, and takes 'no limit' only when it is said", async () => {
  const calls = serve({
    ...common([[saved({ former_max_positions: undefined })]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  const limit = await screen.findByRole("textbox", { name: "保有上限" });
  expect(limit).toHaveValue("");
  expect(limit).toHaveAttribute("placeholder", "必須（銘柄数）");
  // Asked for in the open, beside the cash (a greyed button with the field folded away looked like a broken Preview).
  expect(limit.closest(".strategy-costs")).toBeNull();
  await waitFor(() => expect(screen.getByText(/未設定: .*保有上限/)).toBeInTheDocument());
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  expect(calls.filter(c => c.url === "/api/strategies/preview")).toHaveLength(0);
  // Unanswered is "未設定" in the line of the costs, not a stated "no limit".
  expect(screen.getByText(/^費用: .*保有上限未設定/)).toBeInTheDocument();
  expect(screen.queryByText(/^費用: .*保有上限なし/)).toBeNull();
  // "No limit" is a press (on the label's line), not an empty field left alone. No sentence is under the field before or after.
  expect(limit.closest(".max-positions-field")!.querySelector("small")).toBeNull();
  // The button is beside the label (a button inside a label would be named by it and take its clicks).
  expect(screen.getByRole("button", { name: "上限なしにする" }).closest("label")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "上限なしにする" }));
  expect(screen.getByText(/^費用: .*保有上限なし/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "上限なしにする" })).toBeNull();
  expect(limit).toHaveAttribute("placeholder", "銘柄数（空欄は上限なし）");
  // The saved version's screen runs once the conditions are all given.
  await waitFor(() => expect(calls.filter(c => c.url === "/api/strategies/preview")).toHaveLength(1));
  expect(calls.filter(c => c.url === "/api/strategies/preview")[0].body).toHaveProperty("max_positions", null);
});

it("names the holding limit of a run: it starts at 5, an empty field is no limit, and anything else is not an answer", async () => {
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  await screen.findByRole("region", { name: "試算結果" });
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  expect(previews()[0].body).toMatchObject({ max_positions: 5 });
  const limit = screen.getByRole("textbox", { name: "保有上限" });
  expect(limit).toHaveValue("5");
  // An empty field is the answer "no limit": it is sent as null, and the line of the costs says so.
  fireEvent.change(limit, { target: { value: "" } });
  expect(screen.getByText(/^費用: .*保有上限なし/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body).toHaveProperty("max_positions", null);
  // A value that is not a whole number of 1 or more is refused.
  fireEvent.change(limit, { target: { value: "0" } });
  expect(screen.getByText(/未設定: .*保有上限/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(limit, { target: { value: "3" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(3));
  expect(previews()[2].body).toMatchObject({ max_positions: 3 });
  expect(screen.getByRole("region", { name: "試算結果" })).toHaveTextContent("保有上限3銘柄まで");
});

/** 1銘柄の予算: sent only when given; with it alone there is no count limit, so the holding limit is not asked for. */
it("names the per-instrument budget only when given, and lets it stand for the holding limit", async () => {
  const calls = serve({
    ...common([[saved({ former_max_positions: undefined })]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  const budget = await screen.findByRole("textbox", { name: "1銘柄の予算" });
  const limit = screen.getByRole("textbox", { name: "保有上限" });
  // Nothing given: the holding limit is still asked for, and the budget stays out of the line of the costs.
  expect(budget).toHaveValue("");
  expect(screen.getByText(/^費用: .*保有上限未設定/)).toBeInTheDocument();
  expect(screen.queryByText(/1銘柄.*円まで/)).toBeNull();
  // Not a whole number: refused.
  fireEvent.change(budget, { target: { value: "0" } });
  await waitFor(() => expect(screen.getByText(/未設定: .*1銘柄の予算/)).toBeInTheDocument());
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  expect(screen.queryByText(/1銘柄0円まで/)).toBeNull();
  // The budget alone answers the holding limit (no count limit): no "上限なしにする" is asked for.
  fireEvent.change(budget, { target: { value: "300000" } });
  expect(screen.queryByRole("button", { name: "上限なしにする" })).toBeNull();
  expect(limit).toHaveAttribute("placeholder", "銘柄数（空欄は上限なし）");
  expect(screen.getByText(/^費用: .*保有上限なし・1銘柄300,000円まで/)).toBeInTheDocument();
  await waitFor(() => expect(previews()).toHaveLength(1));
  expect(previews()[0].body).toMatchObject({ max_positions: null, position_budget: 300000 });
  // With a count too, both are named.
  fireEvent.change(limit, { target: { value: "4" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body).toMatchObject({ max_positions: 4, position_budget: 300000 });
  // Emptied again, the key is left out (a run without it is the one of before).
  fireEvent.change(budget, { target: { value: "" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(3));
  expect(previews()[2].body).not.toHaveProperty("position_budget");
});

/** 信用の買い建て (quantity-engine.md 4.1c): the terms come from the provider's declaration (the Service's), the result says the values taken. */
it("asks for margin by 口座 and the leverage limit, and says the terms the answer took", async () => {
  const taken = { kind: "margin", interest_rate: 0.028, margin_rate: 0.6, min_margin_jpy: 300000, maintenance_rate: 0.2, term_months: 6, max_leverage: 2 };
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": (body: { account_spec?: unknown }) => {
      const done = complete("p1", 2) as unknown as { request: Record<string, unknown> };
      if (body?.account_spec) done.request = { ...done.request, account_spec: taken };
      return ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), done]);
    },
  });
  render(<Strategies path="/strategies/s1/1" />);
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  const account = await screen.findByRole("combobox", { name: "口座" });
  await waitFor(() => expect(previews()).toHaveLength(1));
  expect(previews()[0].body).not.toHaveProperty("account_spec");
  fireEvent.change(account, { target: { value: "margin" } });
  expect(screen.getByText(/手数料で選んだ取引先の宣言から取ります/)).toBeInTheDocument();
  fireEvent.change(screen.getByRole("textbox", { name: "レバレッジの上限" }), { target: { value: "0" } });
  await waitFor(() => expect(screen.getByText(/レバレッジの上限は 0 より大きく/)).toBeInTheDocument());
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(screen.getByRole("textbox", { name: "レバレッジの上限" }), { target: { value: "2" } });
  fireEvent.click(screen.getByRole("checkbox", { name: /レバレッジ型・インバース型/ }));
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body.account_spec).toEqual({ margin: true, leveraged_products: true, max_leverage: 2 });
  await waitFor(() => expect(screen.getByRole("region", { name: "試算結果" })).toHaveTextContent("保証金の率 60%・金利 年2.8%・維持率 20%・最低保証金 300,000円・期限 6か月・レバレッジの上限 2倍"));
  // A written interest is sent; back to cash, nothing is written.
  fireEvent.change(screen.getByRole("textbox", { name: "信用の金利" }), { target: { value: "2.94" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(3));
  expect(previews()[2].body.account_spec).toMatchObject({ interest_rate: 0.0294 });
  fireEvent.change(account, { target: { value: "cash" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(4));
  expect(previews()[3].body).not.toHaveProperty("account_spec");
});

it("tells the per-instrument budget (money) from the price filter in a folded line, with the upper bound of the price it leaves", async () => {
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  const budget = await screen.findByRole("textbox", { name: "1銘柄の予算" });
  const note = screen.getByText("1銘柄の予算と、株価で絞るフィルターの違い").closest("details")!;
  // Closed, one line; what is inside names the filters to use for a price.
  expect(note).not.toHaveAttribute("open");
  expect(note).toHaveTextContent("お金の上限です");
  expect(note).toHaveTextContent("price_max(…)");
  expect(note).toHaveTextContent("s.close <= $hi");
  expect(note).toHaveTextContent("予算を入れると、予算 ÷ 1単元の株数（100株）で、買える株価の上限の目安がここに出ます。");
  fireEvent.change(budget, { target: { value: "300000" } });
  expect(note).toHaveTextContent("予算 ÷ 1単元の株数（100株）＝ 3,000円が上限の目安です。実際の上限は、翌日ストップ高の幅と手数料の分、これより低くなります。");
  // The minimum lots belong to the other budget: they do not move the bound.
  fireEvent.change(screen.getByRole("textbox", { name: "最低単元数" }), { target: { value: "2" } });
  expect(note).toHaveTextContent("＝ 3,000円が上限の目安です");
  fireEvent.change(budget, { target: { value: "150000" } });
  expect(note).toHaveTextContent("＝ 1,500円が上限の目安です");
});

it("asks for the holding limit again when the per-instrument budget is taken back", async () => {
  serve({
    ...common([[saved({ former_max_positions: undefined })]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const budget = await screen.findByRole("textbox", { name: "1銘柄の予算" });
  fireEvent.change(budget, { target: { value: "300000" } });
  expect(screen.queryByRole("button", { name: "上限なしにする" })).toBeNull();
  fireEvent.change(budget, { target: { value: "" } });
  expect(screen.getByRole("button", { name: "上限なしにする" })).toBeInTheDocument();
});

it("keeps an edit not saved when the screen is left, until it is saved or discarded", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  const first = render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), "s.close > 1");
  await waitFor(() => expect(localStorage.getItem("qrp.strategy.draft.new")).toContain("s.close > 1"));
  first.unmount();

  const second = render(<Strategies path="/strategies/new" />);
  expect(scriptOf(await screen.findByRole("textbox", { name: "スクリプト" }))).toBe("s.close > 1");
  expect(screen.getByText(/保存していない入力を復元しました/)).toBeTruthy();
  // The type list is not offered over a half-written script, and the note says why.
  expect(screen.getByText(/書きかけがあるあいだは「型から始める」の一覧を出しません/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "入力を破棄する" }));
  await waitFor(() => expect(scriptOf(screen.getByRole("textbox", { name: "スクリプト" }))).toBe("import primary jquants.equity.daily as s\n\nentry()\nexit()\n"));
  expect(localStorage.getItem("qrp.strategy.draft.new")).toBeNull();
  second.unmount();

  render(<Strategies path="/strategies/new" />);
  await screen.findByRole("textbox", { name: "スクリプト" });
  expect(screen.queryByText(/保存していない入力を復元しました/)).toBeNull();
});

it("asks before leaving an edit not saved, by a link or by closing the page, and not when nothing was typed", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  const ask = vi.spyOn(window, "confirm").mockReturnValue(false);
  const { unmount } = render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  history.replaceState(null, "", "/strategies/new");
  // Nothing typed: no question.
  const closing = (): boolean => { const event = new Event("beforeunload", { cancelable: true }); window.dispatchEvent(event); return event.defaultPrevented; };
  expect(closing()).toBe(false);
  fireEvent.click(screen.getByRole("link", { name: "← 一覧へ戻る" }));
  expect(ask).not.toHaveBeenCalled();
  expect(location.pathname).toBe("/strategies");
  history.replaceState(null, "", "/strategies/new");

  typeScript(script, `${SCRIPT}\n# 決算避け`);
  await waitFor(() => expect(closing()).toBe(true));
  // Declined: the screen stays and the edit is kept.
  fireEvent.click(screen.getByRole("link", { name: "← 一覧へ戻る" }));
  expect(ask).toHaveBeenCalledTimes(1);
  expect(location.pathname).toBe("/strategies/new");
  expect(scriptOf(script)).toBe(`${SCRIPT}\n# 決算避け`);
  // Accepted: it leaves, and the draft stays in the browser.
  ask.mockReturnValue(true);
  fireEvent.click(screen.getByRole("link", { name: "← 一覧へ戻る" }));
  expect(location.pathname).toBe("/strategies");
  expect(localStorage.getItem("qrp.strategy.draft.new")).toContain("決算避け");
  unmount();
});

it("leaves an edit without asking on the public demo, which saves nothing (to 比べる, say), keeping it as the draft", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  const ask = vi.spyOn(window, "confirm").mockReturnValue(false);
  setPublicDemo(true);
  try {
    const { unmount } = render(<Strategies path="/strategies/new" />);
    const script = await screen.findByRole("textbox", { name: "スクリプト" });
    history.replaceState(null, "", "/strategies/new");
    typeScript(script, `${SCRIPT}\n# 決算避け`);
    await waitFor(() => expect(localStorage.getItem("qrp.strategy.draft.new")).toContain("決算避け"));
    fireEvent.click(screen.getByRole("link", { name: "← 一覧へ戻る" }));
    expect(ask).not.toHaveBeenCalled();
    expect(location.pathname).toBe("/strategies");
    unmount();
  } finally { setPublicDemo(false); }
});

it("tells the AI that the public demo saves nothing, whatever the script and the name (read_screen's save and the save ask)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  setPublicDemo(true);
  try {
    const { unmount } = render(<Strategies path="/strategies/new" />);
    const script = await screen.findByRole("textbox", { name: "スクリプト" });
    typeScript(script, `${SCRIPT}\n# 決算避け`);
    await waitFor(() => expect(localStorage.getItem("qrp.strategy.draft.new")).toContain("決算避け"));
    const handle = screenHandle()!;
    const view = handle.view as () => { save: string };
    expect(view().save).toBe("公開デモでは保存しません（試算だけです）");
    expect(handle.askSave!()).toBe("公開デモでは保存しません（試算だけです）");
    unmount();
  } finally { setPublicDemo(false); }
});

it("restricts the universe by the market checkboxes, which write the universe line of the script", async () => {
  const asked: { script: string }[] = [];
  serve({ ...common(), "POST /api/strategies/analyze": body => { asked.push(body); return [200, analysis({ diagnostics: [] })]; } });
  render(<Strategies path="/strategies/new" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  const group = screen.getByRole("group", { name: "対象の市場区分" });
  expect(within(group).getAllByRole("checkbox").map(c => (c as HTMLInputElement).checked)).toEqual([true, true, true]);
  fireEvent.click(within(group).getByRole("checkbox", { name: /グロース/ }));
  expect(scriptOf(script)).toBe("import primary jquants.equity.daily as s\nuniverse(market_in(111,112))\n\nentry()\nexit()\n");
  // A box ticked is one decision: its script is checked at once, not after the pause kept for typing (150ms).
  await waitFor(() => expect(asked.at(-1)?.script).toContain("universe(market_in(111,112))"), { timeout: 120, interval: 5 });
  // The script is the place it is kept: editing the line by hand moves the boxes.
  typeScript(script, "import primary jquants.equity.daily as s\nuniverse(market_in(113))\nentry()\nexit()\n");
  expect(within(group).getByRole("checkbox", { name: /グロース/ })).toBeChecked();
  expect(within(group).getByRole("checkbox", { name: /プライム/ })).not.toBeChecked();
});

it("keeps the save dialog open while the save is out, so the edit cannot change under it", async () => {
  let answer!: () => void;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    if (`${method} ${url}` === "POST /api/strategies") return new Promise<Response>(resolve => { answer = () => resolve(new Response(JSON.stringify({ strategy_id: "s1", version: 1 }), { status: 200, headers: { "content-type": "application/json" } })); });
    if (`${method} ${url}` === "POST /api/strategies/analyze") return new Response(JSON.stringify(analysis({ diagnostics: [] })), { status: 200, headers: { "content-type": "application/json" } });
    if (url === "/api/strategies") return new Response(JSON.stringify({ strategies: [] }), { status: 200, headers: { "content-type": "application/json" } });
    if (url === "/api/features/help") return new Response(JSON.stringify(help), { status: 200, headers: { "content-type": "application/json" } });
    if (url === "/api/features/context") return new Response(JSON.stringify({ context, settings }), { status: 200, headers: { "content-type": "application/json" } });
    return new Response(JSON.stringify({ error: { code: "NOT_FOUND", message: "no such API" } }), { status: 404, headers: { "content-type": "application/json" } });
  }));
  render(<Strategies path="/strategies/new" />);
  typeScript(await screen.findByRole("textbox", { name: "スクリプト" }), SCRIPT);
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  fireEvent.click(within(dialog).getByRole("checkbox"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Strategyを保存" }));
  await waitFor(() => expect(answer).toBeDefined());
  // Out: cancel is off and Escape does not close it.
  expect(within(dialog).getByRole("button", { name: "キャンセル" })).toBeDisabled();
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(screen.queryByRole("dialog", { name: "保存内容の確認" })).not.toBeNull();
  answer();
  await waitFor(() => expect(location.pathname).toBe("/strategies/s1"));
});

it("keeps an edit of only the name or the description, and none when nothing was typed", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  localStorage.clear();
  const opened = render(<Strategies path="/strategies/s1/edit" />);
  await waitFor(() => expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("RSI逆張り"));
  expect(localStorage.getItem("qrp.strategy.draft.s1")).toBeNull();
  fireEvent.change(screen.getByRole("textbox", { name: "名前" }), { target: { value: "RSI逆張り改" } });
  await waitFor(() => expect(localStorage.getItem("qrp.strategy.draft.s1")).toContain("RSI逆張り改"));
  opened.unmount();

  render(<Strategies path="/strategies/s1/edit" />);
  expect(await screen.findByText(/保存していない入力を復元しました/)).toBeTruthy();
  expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("RSI逆張り改");
});

it("restores a kept edit only against the version it started from, and drops one from another version", async () => {
  const versions = [saved(), saved({ version: 2, saved_at: "2025-01-10T00:00:00Z" })];
  // An edit started from version 1 was kept; version 2 was saved meanwhile (by the MCP, say).
  const open = async (draft: Record<string, unknown>) => {
    localStorage.clear();
    const kept = { fields: { script: SCRIPT, maxPositions: "", maxRatio: "", minLots: "1" }, naming: { name: "RSI逆張り", description: "" }, edited: [], ...draft };
    localStorage.setItem("qrp.strategy.draft.s1", JSON.stringify(kept));
    serve({ ...common([versions]), "POST /api/strategies/analyze": () => [200, analysis()] });
    const view = render(<Strategies path="/strategies/s1/edit" />);
    await waitFor(() => expect(screen.getByRole("textbox", { name: "名前" })).toHaveValue("RSI逆張り"));
    const result = { restored: screen.queryByText(/保存していない入力を復元しました/)?.textContent, dropped: screen.queryByText(/古い下書きは/)?.textContent, kept: localStorage.getItem("qrp.strategy.draft.s1") };
    view.unmount();
    return result;
  };
  // From version 1 while version 2 is the latest: not restored, said so, and forgotten.
  const stale = await open({ from: 1 });
  expect(stale.restored).toBeUndefined();
  expect(stale.dropped).toContain("別の保存内容をもとにした古い下書きは、いまの保存内容と違うため破棄しました");
  expect(stale.kept).toBeNull();
  // An older kept edit does not say where it started: dropped too.
  const unknown = await open({});
  expect(unknown.restored).toBeUndefined();
  expect(unknown.dropped).toContain("どの内容をもとにしたか分からない");
  // Started from the latest: restored, and it says it differs from the saved version.
  const same = await open({ from: 2 });
  expect(same.restored).toContain("保存した内容とは違う内容です");
  expect(same.dropped).toBeUndefined();
});

it("forgets the results of the demo when the screen switches to real data", async () => {
  setHistoryScope(true);
  try {
    serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
    const first = render(<Strategies path="/strategies/s1/1" />);
    await enterConditions();
    fireEvent.click(screen.getByRole("button", { name: "試算する" }));
    await screen.findByRole("region", { name: "試算結果" });
    expect(localStorage.getItem("qrp.strategy.history.demo")).toBeNull();
    first.unmount();
    setHistoryScope(false);
    render(<Strategies path="/strategies/s1/1" />);
    await screen.findByRole("textbox", { name: "初期資金" });
    expect(screen.queryByRole("region", { name: "試算結果" })).toBeNull();
  } finally {
    setHistoryScope(false);
    forgetRuns();
  }
});

it("does not offer an operation on the demo", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 2), "GET /api/features/context": () => [200, { context, settings, demo: true }] });
  render(<Strategies path="/strategies/s1/1" />);
  await waitFor(() => expect(screen.getByRole("button", { name: "運用を始める" })).toBeDisabled());
  // The reason is on the screen (not only in the title, which a phone and a keyboard do not show).
  expect(screen.getByText(/「運用を始める」は、合成データの間は押せません。/)).toBeInTheDocument();
  // The practice is taken out for now (2026-12-24): no door to a new one here.
  expect(screen.queryByRole("button", { name: "練習する" })).toBeNull();
});

/** 運用・練習 are Japanese-stock screens; without Japanese daily bars they are not offered, and the line says why. */
it("does not offer an operation or a practice without Japanese daily bars", async () => {
  const { setDataKinds } = await import("./unlocks");
  setDataKinds({ fx: true, accounts: true, jp: false, crypto: false });
  try {
    serve({ ...common([[saved()]]), ...runOnce("p1", 2) });
    render(<Strategies path="/strategies/s1/1" />);
    expect(await screen.findByText(/「運用を始める」は、日本株の日足を取得すると出ます/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "運用を始める" })).toBeNull();
    expect(screen.queryByRole("button", { name: "練習する" })).toBeNull();
  } finally { setDataKinds({ fx: true, accounts: true, jp: true, crypto: false }); }
});

it("says beside the result that it is of the synthetic data, and says nothing of the kind for real data", async () => {
  setHistoryScope(true);
  try {
    serve({ ...common([[saved()]]), ...runOnce("p1", 2), "GET /api/features/context": () => [200, { context, settings, demo: true }] });
    const demo = render(<Strategies path="/strategies/s1/1" />);
    await enterConditions();
    fireEvent.click(screen.getByRole("button", { name: "試算する" }));
    const region = await screen.findByRole("region", { name: "試算結果" });
    expect(within(region).getByText("合成データの結果です。")).toBeInTheDocument();
    demo.unmount();
  } finally {
    setHistoryScope(false);
    forgetRuns();
  }
  serve({ ...common([[saved()]]), ...runOnce("p2", 2) });
  render(<Strategies path="/strategies/s1/1" />);
  await enterConditions();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const real = await screen.findByRole("region", { name: "試算結果" });
  expect(within(real).queryByText("合成データの結果です。")).not.toBeInTheDocument();
  // The numbers of the result are explained in a fold of its own.
  expect(within(real).getByText("この結果の数字の読み方")).toBeInTheDocument();
  expect(within(real).getByText(/手数料とslippage（想定より不利に約定する分）の合計です/)).toBeInTheDocument();
});

it("splits the edit screen into three parts with a row to go to each, a bar that says whether an edit is unsaved, and folds kept in the browser", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  const first = render(<Strategies path="/strategies/new" />);
  const nav = await screen.findByRole("navigation", { name: "編集画面の節" });
  expect(within(nav).getAllByRole("button").map(b => b.textContent)).toEqual(["つくる", "確認", "試算"]);
  // The bar at the bottom: nothing typed yet, then an unsaved edit.
  const bar = screen.getByRole("region", { name: "保存" });
  expect(bar).toHaveTextContent("変更はありません");
  typeScript(screen.getByRole("textbox", { name: "スクリプト" }), "s.close > 1");
  await waitFor(() => expect(bar).toHaveTextContent("未保存の変更があります"));
  // A part folds and the fold is kept: a new screen opens it folded, and a press on its name in the row opens it.
  const trial = document.getElementById("strategy-section-trial") as HTMLDetailsElement;
  expect(trial.open).toBe(true);
  trial.open = false;
  fireEvent(trial, new Event("toggle"));
  await waitFor(() => expect(localStorage.getItem("qrp.strategy.sections")).toBe('["trial"]'));
  first.unmount();
  render(<Strategies path="/strategies/new" />);
  await screen.findByRole("navigation", { name: "編集画面の節" });
  expect((document.getElementById("strategy-section-trial") as HTMLDetailsElement).open).toBe(false);
  fireEvent.click(within(screen.getByRole("navigation", { name: "編集画面の節" })).getByRole("button", { name: "試算" }));
  await waitFor(() => expect((document.getElementById("strategy-section-trial") as HTMLDetailsElement).open).toBe(true));
});

it("puts the 確認 and the 試算 in one pane, and a press on their name opens the pane when it is folded (the strip of a narrow window)", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  render(<Strategies path="/strategies/new" />);
  const nav = await screen.findByRole("navigation", { name: "編集画面の節" });
  const pane = screen.getByRole("region", { name: "確認と試算" });
  // Both parts are in the pane, and the script's editor is not.
  expect(pane.contains(document.getElementById("strategy-section-check"))).toBe(true);
  expect(pane.contains(document.getElementById("strategy-section-trial"))).toBe(true);
  expect(pane.contains(screen.getByRole("textbox", { name: "スクリプト" }))).toBe(false);
  const toggle = within(pane).getByRole("button", { name: /確認と試算/ });
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  fireEvent.click(within(nav).getByRole("button", { name: "確認" }));
  await waitFor(() => expect(toggle).toHaveAttribute("aria-expanded", "true"));
  // The script is not touched by the fold.
  fireEvent.click(toggle);
  expect(screen.getByRole("textbox", { name: "スクリプト" })).toBeInTheDocument();
});

it("folds the script's column beside the pane without unmounting the editor, and a press on つくる opens it again", async () => {
  serve({ ...common(), "POST /api/strategies/analyze": () => [200, analysis({ diagnostics: [] })] });
  render(<Strategies path="/strategies/new" />);
  const nav = await screen.findByRole("navigation", { name: "編集画面の節" });
  const editor = screen.getByRole("textbox", { name: "スクリプト" });
  typeScript(editor, "s.close > 1");
  const split = document.querySelector(".strategy-split") as HTMLElement;
  expect(split.dataset.editor).toBe("open");
  fireEvent.click(screen.getByRole("button", { name: "編集欄を畳む" }));
  expect(split.dataset.editor).toBe("folded");
  // The same element, with the same text: nothing was rebuilt (CSS hides it).
  expect(screen.getByRole("textbox", { name: "スクリプト" })).toBe(editor);
  fireEvent.click(within(nav).getByRole("button", { name: "つくる" }));
  expect(split.dataset.editor).toBe("open");
  expect(screen.getByRole("textbox", { name: "スクリプト" })).toBe(editor);
});

it("opens a folded section before moving into it, so 結果へ移動 and the jump past Help are not lost in a closed part", () => {
  const onFold = vi.fn();
  render(<EditSection id="trial" title="試算" folded onFold={onFold}><section id="strategy-result" tabIndex={-1}>結果</section></EditSection>);
  const part = document.getElementById("strategy-section-trial") as HTMLDetailsElement;
  expect(part.open).toBe(false);
  jumpToResult();
  expect(part.open).toBe(true);
  expect(document.activeElement?.id).toBe("strategy-result");
});

/** The saved Strategy's screen with the analysis request failing as a phone's can: broken, or never answered. */
function analyzeFailing(fail: (n: number, signal?: AbortSignal | null) => Promise<Response> | undefined) {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  const inner = globalThis.fetch;
  let n = 0;
  vi.stubGlobal("fetch", (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url) === "/api/strategies/analyze") {
      const failed = fail(n++, init?.signal);
      if (failed) return failed;
    }
    return inner(url, init);
  });
  return () => n;
}

it("asks the analysis of a saved Strategy again when the connection broke or no answer came, and goes on", async () => {
  const before = ANALYZE_TIMEOUT.ms;
  ANALYZE_TIMEOUT.ms = 60;
  try {
    const asked = analyzeFailing((n, signal) => n === 0 ? Promise.reject(new TypeError("Load failed"))
      : n === 1 ? new Promise<Response>((_, reject) => signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))))
      : undefined);
    render(<Strategies path="/strategies/s1/1" />);
    await waitFor(() => expect(screen.getByRole("button", { name: "試算する" })).toBeInTheDocument());
    await waitFor(() => expect(screen.queryByText("定義を確認しています…")).toBeNull());
    expect(asked()).toBe(3);
    expect(screen.queryByText("定義を確認できませんでした")).toBeNull();
  } finally { ANALYZE_TIMEOUT.ms = before; }
});

it("says that the analysis could not be made, after the tries, and asks once more on the button", async () => {
  const asked = analyzeFailing(n => n < 3 ? Promise.reject(new TypeError("Load failed")) : undefined);
  render(<Strategies path="/strategies/s1/1" />);
  const alert = await screen.findByText(/Serviceに接続できません/);
  expect(asked()).toBe(3);
  expect(screen.getByText("定義を確認できませんでした")).toBeInTheDocument();
  fireEvent.click(within(alert.closest("p")!).getByRole("button", { name: "もう一度確認する" }));
  await waitFor(() => expect(screen.queryByText(/Serviceに接続できません/)).toBeNull());
  await waitFor(() => expect(screen.queryByText("定義を確認できませんでした")).toBeNull());
  expect(asked()).toBe(4);
});

it("leaves out the name a description repeats on its second line, so an old version does not show it twice", async () => {
  const { descriptionRest } = await import("./Strategies");
  expect(descriptionRest({ description: "名前\n説明の本文\n2行目" })).toBe("説明の本文\n2行目");
  expect(descriptionRest({ description: "名前\n名前\n説明の本文" })).toBe("説明の本文");
  expect(descriptionRest({ description: "名前\n名前" })).toBe("");
  expect(descriptionRest({ description: "名前" })).toBe("");
  // Only the second line; the same words later in the text stay.
  expect(descriptionRest({ description: "名前\n本文\n名前" })).toBe("本文\n名前");
});

it("folds the costs into one line of the defaults, to open only when they are to change", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const summary = await screen.findByText(/^費用: 手数料率 0%・slippage 10 bps・最低1単元・保有上限5銘柄・予算1,000,000円$/);
  expect(summary.closest("details")).not.toHaveAttribute("open");
  fireEvent.change(screen.getByRole("textbox", { name: "slippage" }), { target: { value: "5" } });
  expect(screen.getByText(/^費用: 手数料率 0%・slippage 5 bps・最低1単元・保有上限5銘柄・予算1,000,000円$/)).toBeInTheDocument();
});

it("always names the minimum lots: the Settings' value is only what the field starts with, and a value that is not a whole number is refused", async () => {
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), complete("p1", 2)]),
  });
  render(<Strategies path="/strategies/s1/1" />);
  await screen.findByRole("region", { name: "試算結果" });
  const previews = () => calls.filter(c => c.url === "/api/strategies/preview");
  expect(previews()[0].body).toMatchObject({ minimum_purchasable_lots: 1, target_gross_budget_jpy: 1000000, budget_follows_cash: false, max_positions: 5 });
  // The budget is named as well, and cannot be left out; "follow the cash" is named too.
  const budget = screen.getByRole("textbox", { name: "買付対象の予算" });
  expect(budget).toHaveValue("1000000");
  fireEvent.change(budget, { target: { value: "" } });
  expect(screen.getByText(/未設定: .*買付対象の予算/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(budget, { target: { value: "2000000" } });
  fireEvent.click(screen.getByRole("checkbox", { name: "予算を現金に追従させる" }));
  expect(screen.getByText(/^費用: 手数料率 0%・slippage 10 bps・最低1単元・保有上限5銘柄・予算は現金に追従$/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(2));
  expect(previews()[1].body).toMatchObject({ target_gross_budget_jpy: 2000000, budget_follows_cash: true });
  fireEvent.click(screen.getByRole("checkbox", { name: "予算を現金に追従させる" }));
  fireEvent.change(budget, { target: { value: "1000000" } });
  const input = screen.getByRole("textbox", { name: "最低単元数" });
  expect(input).toHaveValue("1");
  fireEvent.change(input, { target: { value: "" } });
  expect(screen.getByText(/未設定: .*最低単元数/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(input, { target: { value: "1.5" } });
  expect(screen.getByText(/未設定: .*最低単元数/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  fireEvent.change(input, { target: { value: "3" } });
  expect(screen.getByText(/^費用: 手数料率 0%・slippage 10 bps・最低3単元・保有上限5銘柄・予算1,000,000円$/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(previews()).toHaveLength(3));
  expect(previews()[2].body).toMatchObject({ minimum_purchasable_lots: 3 });
});

it("notes in the save confirmation that another Strategy has the same name, but not for the Strategy's own name", async () => {
  serve({
    ...common([[saved()], [saved({ strategy_id: "s2", name: "別の名前" })]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
  });
  render(<Strategies path="/strategies/s1/edit" />);
  const name = await screen.findByRole("textbox", { name: "名前" });
  // The Strategy's own name (an edit that keeps it) is not a duplicate.
  fireEvent.change(screen.getByRole("textbox", { name: "説明" }), { target: { value: "説明を変えた" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  let dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(within(dialog).queryByText(/同じ名前のStrategyがあります/)).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "キャンセル" }));
  fireEvent.change(name, { target: { value: "別の名前" } });
  await waitFor(() => expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(dialog).toHaveTextContent("同じ名前のStrategyがあります（s2）。保存はできます。");
});

it("adds nothing under the initial cash input while it is typed (the layout does not move)", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const cash = await screen.findByRole("textbox", { name: "初期資金" });
  const label = cash.closest("label")!;
  const before = label.textContent;
  fireEvent.change(cash, { target: { value: "2500000" } });
  expect(label.textContent).toBe(before);
  expect(label.querySelector("small")).toBeNull();
});

it("shows the trade totals of a result as cards", async () => {
  const trades = { closed: 4, open: 1, wins: 3, losses: 1, pnl_sum: 40_000, win_pnl_sum: 60_000, loss_pnl_sum: -20_000, holding_days_sum: 22,
    average_pnl: 10_000, average_win: 20_000, average_loss: -20_000, payoff_ratio: 1, average_days: 5.5 };
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), { ...complete("p1", 2), trades }]),
    "POST /api/strategies/preview/details": body => [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const result = await screen.findByRole("region", { name: "試算結果" });
  const card = (label: string) => within(result).getAllByText(label, { selector: "dt" })[0].parentElement!;
  expect(card("勝率")).toHaveTextContent("75%");
  expect(card("勝率")).toHaveTextContent("勝ち 3・負け 1（閉じた取引 4件）");
  expect(card("平均損益")).toHaveTextContent("10,000円");
  expect(card("損益比")).toHaveTextContent("1");
  expect(card("平均保有日数")).toHaveTextContent("5.5日");
});

it("shows no trade cards when the result has no totals", async () => {
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p2" }, day(0, 0), day(1, 2), complete("p2", 2)]),
    "POST /api/strategies/preview/details": body => [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const plain = await screen.findByRole("region", { name: "試算結果" });
  expect(within(plain).queryAllByText("勝率", { selector: "dt" })).toHaveLength(0);
});

it("shows the three largest decision outcomes and folds the rest", async () => {
  const many = (): StrategyResult => {
    const c = complete("p1", 2);
    return { ...c, decisions: { ...c.decisions!, total: 15, outcomes: { CANDIDATE: 6, ENTRY_BELOW_THRESHOLD: 4, EXIT_CONDITION_MATCHED: 3, PRICE_ROW_MISSING: 2 } } };
  };
  serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": () => ndjson([{ event: "started", preview_id: "p1" }, day(0, 0), day(1, 2), many()]),
    "POST /api/strategies/preview/details": body => [200, { preview_id: body.preview_id, kind: body.kind, page: 0, page_rows: 50, total: 0, rows: [] }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const counts = await screen.findByRole("group", { name: "判断の内訳" });
  const line = counts.querySelector("p")!;
  expect(line).toHaveTextContent("判断 15件: 購入候補 6・スコアが閾値未満 4・");
  expect(line).toHaveTextContent("ほか1項目");
  expect(line).not.toHaveTextContent("価格");
  const fold = counts.querySelector("details")!;
  expect(fold).toHaveTextContent("すべての内訳（4項目）");
  expect(fold.querySelector("p")).toHaveTextContent("購入候補 6");
});

it("shows on the detail what the edit screen shows beyond the script: markets, price band, data, parts, called Features, selection", async () => {
  const text = "import primary jquants.equity.daily as s\nuniverse(market_in(111,113), price_min(500), price_max(5000))\nentry(s.close > 1)\nexit(s.close < 1)\nselect(s.close <= 1750)";
  serve({
    ...common([[saved({ script: text })]]),
    ...runOnce("p1", 0),
    "POST /api/strategies/analyze": () => [200, analysis({
      outlines: { selection: { kind: "compare", text: "s.close <= 1750", children: [] } } as never,
      parts: [{ prefix: "m", name: "momentum", version: null, resolved_version: 2, span: { start: 0, end: 1 } }] as never,
      calls: [{ name: "rsi14", version: 3, span: { start: 0, end: 1 }, expanded: "rsi(s.close, 14)", role: "entry" }] as never,
    })],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const facts = await screen.findByRole("region", { name: "対象と使うもの" });
  expect(within(facts).getByText("対象の市場区分").nextElementSibling).toHaveTextContent("プライム（111）・グロース（113）");
  expect(within(facts).getByText("価格帯").nextElementSibling).toHaveTextContent("500〜5,000円");
  expect(within(facts).getByText("使うデータ").nextElementSibling).toHaveTextContent("s = jquants.equity.daily（primary）");
  expect(within(facts).getByText("選別").nextElementSibling).toHaveTextContent("あり");
  expect(within(facts).getByText("使っている部品（1件）")).toBeInTheDocument();
  expect(within(facts).getByText(/呼び出した分析指標（1件）/)).toBeInTheDocument();
  // Reading only: nothing in it can be typed into.
  expect(within(facts).queryAllByRole("textbox")).toHaveLength(0);
  expect(within(facts).queryAllByRole("checkbox")).toHaveLength(0);
});

it("says no restriction when the script has none", async () => {
  serve({ ...common([[saved()]]), ...runOnce("p1", 0), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const facts = await screen.findByRole("region", { name: "対象と使うもの" });
  expect(within(facts).getByText("対象の市場区分").nextElementSibling).toHaveTextContent("絞りなし");
  expect(within(facts).getByText("価格帯").nextElementSibling).toHaveTextContent("絞りなし");
  expect(within(facts).queryByText("選別")).not.toBeInTheDocument();
});

it("keeps the notes that come and go below the run button, so nothing above them moves", async () => {
  serve({ ...common([[saved()]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const run = await screen.findByRole("button", { name: /試算する|試算しています/ });
  const notes = document.querySelector(".strategy-conditions-notes")!;
  expect(notes).not.toBeNull();
  expect(run.compareDocumentPosition(notes) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  // The holding-limit field has no sentence under it: it is the height of the fields beside it. The press that states "no limit" sits on the label's line until the field is answered.
  const limit = screen.getByRole("textbox", { name: "保有上限" });
  const field = limit.closest(".max-positions-field") as HTMLElement;
  expect(field.querySelector("small")).toBeNull();
  expect(field.textContent).not.toMatch(/毎回決めます|空欄は上限なしです/);
  expect(within(field).queryByRole("button", { name: "上限なしにする" })).toBeNull(); // this version had a limit: the field starts answered
  fireEvent.change(limit, { target: { value: "7" } });
  expect(limit).toHaveValue("7");
});

it("keeps the line of the last result in its place before there is a result (it does not appear and push the screen down)", async () => {
  serve({ ...common([[saved({ former_max_positions: undefined })]]), "POST /api/strategies/analyze": () => [200, analysis()] });
  render(<Strategies path="/strategies/s1/1" />);
  const last = await screen.findByRole("group", { name: "直前の結果" });
  expect(last).toHaveTextContent("直前の結果: まだありません");
  expect(within(last).queryByRole("button")).toBeNull();
});

const FX_SCRIPT = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\nentry(m.hour == 9)\nmax_bars(3)\n";
const fxRules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: {}, long: { entry: "m.hour == 9", exit: null, stop_loss: null, take_profit: null, max_bars: 3 }, short: null };
const fxSide = { trades: 1, wins: 1, losses: 0, win_rate: 1, sum_return: 0.001, mean_return: 0.001, median_return: 0.001, mean_win: 0.001, mean_loss: null,
  profit_factor: null, best: 0.001, worst: 0.001, max_drawdown: 0, mean_bars: 3, reasons: { STOP: 0, TAKE: 0, EXIT: 0, MAX_BARS: 1 } };
const fxAnswer = {
  kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "m5", summary: { all: fxSide, long: fxSide, short: null },
  columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"], rows: [], total_rows: 1, truncated: false,
  monthly: { columns: ["month", "trades", "sum_return"], rows: [] }, open_position: null, bars_in_period: 10, bars_evaluated: 10, flat_bars: 7,
  unknown_entries: 0, unknown_exits: 0, unknown_levels: 0, conflicts: 0, unfilled: 0, held: null, notes: [],
  run_id: "run1", query_id: "q1", query: {}, code: "c", elapsed_ms: 5, result_digest: "d", run_page: "/qql/run/run1",
};

it("opens an FX Strategy on its own page: the trial of its version, no Preview, operation or practice", async () => {
  const calls = serve({
    ...common([[saved({ strategy_id: "s30", name: "FX朝", description: "FX朝", script: FX_SCRIPT, market: "fx" })]]),
    "POST /api/strategies/analyze": () => [200, analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules })],
    "POST /api/qql/run": () => [200, fxAnswer],
  });
  render(<Strategies path="/strategies/s30" />);
  await screen.findByRole("heading", { name: "FX朝FX" });
  expect(screen.queryByRole("button", { name: "運用を始める" })).toBeNull();
  expect(screen.queryByRole("button", { name: "練習する" })).toBeNull();
  expect(screen.queryByRole("region", { name: "銘柄別の確認" })).toBeNull();
  fireEvent.change(screen.getByLabelText("期間の始まり"), { target: { value: "2024-01-01" } });
  fireEvent.change(screen.getByLabelText("期間の終わり"), { target: { value: "2024-07-01" } });
  fireEvent.change(screen.getByLabelText("slippage（bps）"), { target: { value: "0.5" } });
  const run = await screen.findByRole("button", { name: "試算する" });
  await waitFor(() => expect(run).toBeEnabled());
  fireEvent.click(run);
  await screen.findByRole("table", { name: "向き別の成績" });
  expect(calls.find(c => c.url === "/api/qql/run")!.body).toEqual({ query: { kind: "fx_trial", strategy: { id: "s30", version: 1 }, from: "2024-01-01", to: "2024-07-01", slippage_bps: 0.5 } });
  expect(screen.getByRole("link", { name: "この試算の結果のページを開く" })).toHaveAttribute("href", "/qql/run/run1");
  expect(calls.some(c => c.url.startsWith("/api/strategies/preview"))).toBe(false);
});

it("tries an FX Strategy of no pair on a pair picked (the one last opened on the FX screen first) and lists the pairs it is bound to", async () => {
  localStorage.setItem("qrp.fx-view.pair", "EUR_USD");
  const held = { first_day: 0, last_day: 1 };
  const calls = serve({
    ...common([[saved({ strategy_id: "s52", name: "形の売買", description: "形の売買", script: "market(fx, frame = m5)\nentry(m.hour == 9)\nmax_bars(3)\n", market: "fx", fx: { asset: null, frame: "m5" } })]]),
    "POST /api/strategies/analyze": () => [200, analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: { ...fxRules, asset: null } })],
    "GET /api/fx/pairs": () => [200, { pairs: [{ pair: "USD_JPY", pip_size: 0.01, held }, { pair: "EUR_USD", pip_size: 0.0001, held }, { pair: "EUR_JPY", pip_size: 0.01 }], max_bars: 5000, elapsed_ms: 1 }],
    "GET /api/fx/watch": () => [200, { pairs: { GBP_JPY: { bindings: [{ strategy: { id: "s9", version: 1 }, signal: false }, { strategy: { id: "s52", version: 1 }, signal: true }] }, USD_JPY: { bindings: [{ strategy: { id: "s52", version: 1 }, signal: false }] }, EUR_USD: { bindings: [{ strategy: { id: "s9", version: 1 }, signal: true }] } } }],
    "POST /api/qql/run": () => [200, fxAnswer],
  });
  render(<Strategies path="/strategies/s52" />);
  await screen.findByRole("heading", { name: "形の売買FX 全ペア" });
  expect(await screen.findByText("為替の画面で結び付けているペア: GBP/JPY（版1・合図オン）、USD/JPY（版1・合図オフ）")).toBeInTheDocument();
  const pair = await screen.findByRole("combobox", { name: "試すペア" });
  await waitFor(() => expect(pair).toHaveValue("EUR_USD"));
  // Only the pairs with bars.
  expect(within(pair).getAllByRole("option").map(o => o.textContent)).toEqual(["USD/JPY", "EUR/USD"]);
  const run = await screen.findByRole("button", { name: "試算する" });
  await waitFor(() => expect(run).toBeEnabled());
  fireEvent.click(run);
  await screen.findByRole("table", { name: "向き別の成績" });
  expect((calls.find(c => c.url === "/api/qql/run")!.body as { query: Record<string, unknown> }).query).toMatchObject({ kind: "fx_trial", strategy: { id: "s52", version: 1 }, asset: "gmo.fx.eurusd.m1" });
  localStorage.clear();
});

it("marks an FX Strategy in the list", async () => {
  serve(common([[saved()], [saved({ strategy_id: "s30", name: "FX朝", description: "FX朝", script: FX_SCRIPT, market: "fx" })]]));
  render(<Strategies path="/strategies" />);
  const link = await screen.findByRole("link", { name: "FX朝" });
  expect(link.closest("td")!.textContent).toContain("FX朝FX");
  expect(link.closest("td")!.textContent).not.toContain("全ペア");
  expect(screen.getByRole("link", { name: "RSI逆張り" }).closest("td")!.textContent).not.toContain("FX");
});

it("starts a new Strategy from the FX example and tries the script being edited with the rules the analysis read", async () => {
  const calls = serve({
    ...common(),
    "POST /api/strategies/analyze": body => [200, String((body as { script: string }).script).startsWith("market(fx")
      ? analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules }) : analysis({ diagnostics: [] })],
    "POST /api/qql/run": () => [200, fxAnswer],
  });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "FXの例から始める" }));
  // DIG/JPY is not shown here (the setup does not say it is on): its example is not offered.
  expect(screen.queryByRole("button", { name: "DIG/JPY の例から始める" })).toBeNull();
  expect(screen.getByLabelText("名前")).toHaveValue("FX USD/JPY 5分足 EMAの交差");
  await waitFor(() => expect(screen.getByText("FXのStrategyは、下の試算の結果で、日ごとの足と売買の印を見ます。")).toBeInTheDocument());
  const trial = screen.getByRole("region", { name: "FXの試算" });
  const run = await within(trial).findByRole("button", { name: "試算する" });
  await waitFor(() => expect(run).toBeEnabled());
  fireEvent.click(run);
  await screen.findByRole("table", { name: "向き別の成績" });
  const query = (calls.find(c => c.url === "/api/qql/run")!.body as { query: Record<string, unknown> }).query;
  expect(query).toMatchObject({ kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", frame: "m5", let: {}, long: fxRules.long, short: null, slippage_bps: 0 });
  expect(calls.some(c => c.url.startsWith("/api/strategies/preview"))).toBe(false);
});

/** B: a script on the made-up pair was begun only by knowing its asset's name, shown on no screen. */
it("offers the example of the made-up pair beside the FX one while DIG/JPY is shown", async () => {
  serve({ ...common(), "GET /api/setup": () => [200, { fx_synthetic: { on: true, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } }],
    "POST /api/strategies/analyze": () => [200, analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules })] });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "DIG/JPY の例から始める" }));
  expect(scriptOf(screen.getByRole("textbox", { name: "スクリプト" }))).toContain("market(fx, asset = synth.fx.xtsjpy.m1, frame = m15)");
  expect(screen.getByLabelText("名前")).toHaveValue("DIG/JPY の移動平均の交差（例）");
  expect(screen.getByText(/架空のペア DIG\/JPY の例を入れました/)).toBeInTheDocument();
});

it("completes the variables of an FX script while its analysis names them without where they are written (typing there took the page down)", async () => {
  serve({
    ...common(),
    "POST /api/strategies/analyze": () => [200, analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules, variables: [{ name: "fast", comment: null }, { name: "slow", comment: null }] as never })],
  });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "FXの例から始める" }));
  const editor = screen.getByRole("textbox", { name: "スクリプト" });
  await waitFor(() => expect(screen.queryByText(/式を確認しています/)).toBeNull());
  typeScript(editor, `market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\nfast = ema(m.close, 12)\nmine = fa`);
  // The analysis of the new text comes after its pause (150ms): the list is made again with the variables it names.
  await new Promise(resolve => setTimeout(resolve, 500));
  expect(screen.getByRole("textbox", { name: "スクリプト" })).toBeInTheDocument();
  expect(await screen.findByRole("listbox", { name: "補完の候補" })).toHaveTextContent("fast");
});

it("says the FX example's description stays after the script is rewritten, without offering a draft the FX analysis does not give", async () => {
  serve({
    ...common(),
    "POST /api/strategies/analyze": body => [200, String((body as { script: string }).script).startsWith("market(fx")
      ? analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules }) : analysis({ diagnostics: [] })],
  });
  render(<Strategies path="/strategies/new" />);
  fireEvent.click(await screen.findByRole("button", { name: "FXの例から始める" }));
  const description = screen.getByLabelText("説明") as HTMLTextAreaElement;
  const was = description.value;
  typeScript(screen.getByRole("textbox", { name: "スクリプト" }), "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\nentry(m.close > m.open)\n");
  expect(await screen.findByText(/説明はFXの例のままです（式は書き換えています）。内容に合わせて直してください/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "説明を式から下書きし直す" })).toBeNull();
  expect(description.value).toBe(was);
});

it("opens a stock Strategy's edit with the values 値を振る wrote back over its $name declarations, not saved", async () => {
  const script = "import primary jquants.equity.daily as s\n@comment \"持つ日数\"\n$hold_days: 10 # 既定\n$cut: 0.05\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, $hold_days) < -$cut)";
  serve({
    ...common([[saved({ script })]]),
    "POST /api/strategies/analyze": () => [200, analysis({ parameters: [{ name: "hold_days", kind: "Int", default: 10, comment: "持つ日数" }, { name: "cut", kind: "Number", default: 0.05 }] })],
  });
  // An Int with a fraction and a Number of more than 6 digits: the notice says them as written (1079120 said, 1079115.09 written).
  sessionStorage.setItem("qrp.varyApply/s1", JSON.stringify({ from: 1, numbers: [], parameters: { hold_days: 31.6, cut: 1079115.0912, gone: 3 } }));
  render(<Strategies path="/strategies/s1/edit" />);
  const box = await screen.findByRole("textbox", { name: "スクリプト" });
  await waitFor(() => expect(scriptOf(box)).toContain("$hold_days: 32 # 既定\n$cut: 1079115.09\n"));
  const said = screen.getByText(/値を振るで選んだ値をスクリプトに書き込みました/).textContent;
  expect(said).toContain("$hold_days → 32、$cut → 1079115.09");
  expect(said).toContain("$gone は「$名前: 数」の形で見つからず、書き換えていません。");
  expect(sessionStorage.getItem("qrp.varyApply/s1")).toBeNull();
});

/**
 * The write-back's round trip on the screen (engine bug classification B, 2026-12-24; writebackRoundtrip.test.ts has the functions'
 * cases): for values of each size and sign, the notice says for each name the text the script now holds, and an Int stays digits,
 * a Number keeps its decimal point.
 */
it("says in the notice the text each value was written as, for values of each size and sign", async () => {
  const cases: [number, number][] = [[31.6, 1079115.0912], [9, 100000], [-3.4, 0.000123], [12345678.9, 2.5], [0, -15000000], [301910595, 9]];
  for (const [hold, cut] of cases) {
    cleanup();
    const script = "import primary jquants.equity.daily as s\n$hold_days: 10\n$cut: 0.05\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, $hold_days) < -$cut)";
    serve({
      ...common([[saved({ script })]]),
      "POST /api/strategies/analyze": () => [200, analysis({ parameters: [{ name: "hold_days", kind: "Int", default: 10 }, { name: "cut", kind: "Number", default: 0.05 }] })],
    });
    sessionStorage.setItem("qrp.varyApply/s1", JSON.stringify({ from: 1, numbers: [], parameters: { hold_days: hold, cut } }));
    render(<Strategies path="/strategies/s1/edit" />);
    const box = await screen.findByRole("textbox", { name: "スクリプト" });
    await waitFor(() => expect(scriptOf(box)).not.toContain("$cut: 0.05\n"));
    const text = scriptOf(box);
    const holdText = /\$hold_days: (\S+)/.exec(text)![1], cutText = /\$cut: (\S+)/.exec(text)![1];
    const where = JSON.stringify({ hold, cut, holdText, cutText });
    expect(holdText, where).toMatch(/^-?(0|[1-9]\d*)$/);
    expect(cutText, where).toMatch(/[.e]/);
    const said = screen.getByText(/値を振るで選んだ値をスクリプトに書き込みました/).textContent;
    expect(said, where).toContain(`$hold_days → ${holdText}、$cut → ${cutText}`);
  }
});

it("opens the edit with the values 値を振る wrote back from the Strategy's page, and the times in the trial's hours, not saved", async () => {
  serve({
    ...common([[saved({ strategy_id: "s30", name: "FX朝", description: "FX朝", script: FX_SCRIPT, market: "fx" })]]),
    "POST /api/strategies/analyze": () => [200, analysis({ imports: [], draft: null, entry_threshold: null, market: "fx", fx: fxRules })],
  });
  sessionStorage.setItem("qrp.varyApply/s30", JSON.stringify({ from: 1, numbers: [{ text: "9", value: 10 }, { text: "3", value: 5 }], hours: { entry_jst: [["10:00", "05:30"]], flat_jst: "05:30" } }));
  render(<Strategies path="/strategies/s30/edit" />);
  const script = await screen.findByRole("textbox", { name: "スクリプト" });
  await waitFor(() => expect(scriptOf(script)).toBe("market(fx, asset = gmo.fx.usdjpy.m1, frame = m5)\nentry(m.hour == 10)\nmax_bars(5)\n"));
  expect(screen.getByText(/値を振るで選んだ値をスクリプトに書き込みました（9 → 10、3 → 5）/)).toBeInTheDocument();
  await waitFor(() => expect(screen.getByRole("textbox", { name: "入りの始まり（日本時間）" })).toHaveValue("10:00"));
  // Read once.
  expect(sessionStorage.getItem("qrp.varyApply/s30")).toBeNull();
});

it("keeps 試算する in its place while a run goes (pressed again, it does nothing) and puts 中断 beside it", async () => {
  const encoder = new TextEncoder();
  const open = () => new Response(new ReadableStream<Uint8Array>({ start(c) { c.enqueue(encoder.encode(JSON.stringify({ event: "started", preview_id: "p1" }) + "\n")); } }),
    { status: 200, headers: { "content-type": "application/x-ndjson" } });
  const calls = serve({
    ...common([[saved()]]),
    "POST /api/strategies/analyze": () => [200, analysis()],
    "POST /api/strategies/preview": open,
    "POST /api/strategies/preview/earliest": () => [200, { from: "2025-01-06" }],
  });
  render(<Strategies path="/strategies/s1/1" />);
  const stop = await screen.findByRole("button", { name: "試算を中断" });
  const run = screen.getByRole("button", { name: "試算しています…" });
  expect(run).toBeDisabled();
  expect(run.compareDocumentPosition(stop) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  fireEvent.click(run);
  expect(screen.getByRole("button", { name: "試算を中断" })).toBeInTheDocument();
  expect(calls.filter(c => c.url.includes("/cancel"))).toEqual([]);
});

it("tells in both languages, in the public demo, that the list is not added to and the example runs as is; the usual wording stays outside the demo", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  const refused = () => [403, { error: { code: "PUBLIC_DEMO_NOT_ALLOWED", message: "公開デモでは呼べません" } }] as [number, unknown];
  serve({ "GET /api/strategies": () => [200, { strategies: [] }], "GET /api/features/help": () => [200, help], "GET /api/features/context": refused, "POST /api/strategies/analyze": () => [200, analysis()] });
  const said = { ja: ["「新しいStrategy」を開くと、初回はDIG/JPYの例をそのまま試算できます。", "表示中の式は、そのままでも、本数や条件を変えても試算できます。公開デモではStrategyは登録されません。"],
    en: ["The first time you open “New Strategy”, you can run the DIG/JPY example as is.", "Run the expression shown here as is, or change the number of bars or the conditions first. The demo doesn’t add strategies to the list."] };
  setPublicDemo(true);
  try {
    for (const lang of ["ja", "en"] as const) {
      setLang(lang); localStorage.clear();
      const list = render(<Strategies path="/strategies" />);
      expect(await screen.findByText(new RegExp(said[lang][0].slice(0, 20)))).toHaveTextContent(said[lang][0]);
      list.unmount();
      const edit = render(<Strategies path="/strategies/new" />);
      expect(await screen.findByText(said[lang][1])).toBeInTheDocument();
      edit.unmount();
    }
  } finally { setPublicDemo(false); setLang("ja"); }
  render(<Strategies path="/strategies/new" />);
  await screen.findByRole("textbox", { name: "スクリプト" });
  expect(screen.queryByText(said.ja[1])).toBeNull();
});

it("starts a new Strategy of the public demo from the made-up pair's example, and offers no save", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  const refused = () => [403, { error: { code: "PUBLIC_DEMO_NOT_ALLOWED", message: "公開デモでは呼べません" } }] as [number, unknown];
  const calls = serve({ "GET /api/strategies": () => [200, { strategies: [] }], "GET /api/features/help": () => [200, help], "GET /api/features/context": refused,
    "POST /api/strategies/analyze": () => [200, analysis()] });
  setPublicDemo(true);
  const asked: string[] = [];
  try {
    for (const path of ["/strategies/new", "/strategies/new/sample"]) {
      localStorage.clear();
      const { unmount } = render(<Strategies path={path} />);
      await screen.findByRole("textbox", { name: "スクリプト" });
      asked.push(...calls.map(c => c.url));
      calls.length = 0;
      await waitFor(() => expect(calls.find(c => c.url === "/api/strategies/analyze")?.body?.script).toContain("market(fx, asset = synth.fx.xtsjpy.m1, frame = m15)"));
      asked.push(...calls.map(c => c.url));
      expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Strategyを書いて試す");
      expect(screen.queryByRole("button", { name: "保存内容を確認" })).toBeNull();
      expect(screen.queryByRole("region", { name: "保存する情報" })).toBeNull();
      expect(screen.getByRole("region", { name: "試算" })).toHaveTextContent("公開デモでは保存しません（試算だけです）");
      // The help is answered; the context, which the demo refuses, is not asked; no errors, no Japanese stocks' types.
      expect(asked).not.toContain("/api/features/context");
      expect(screen.queryByRole("alert")).toBeNull();
      expect(screen.queryByText(/Helpを取得できません/)).toBeNull();
      expect(screen.queryByRole("button", { name: "FXの例から始める" })).toBeNull();
      unmount();
    }
    render(<Strategies path="/strategies" />);
    expect(await screen.findByText("「新しいStrategy」を開くと、初回はDIG/JPYの例をそのまま試算できます。公開デモではStrategyは一覧に登録されませんが、このブラウザの下書きが復元されることがあります。")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "サンプルを開いて" })).toBeNull();
  } finally { setPublicDemo(false); }
});
