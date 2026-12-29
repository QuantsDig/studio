import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Operations from "./Operations";
import type { OperationDetail, OperationRow, PreviewContext, StrategyVersion } from "./api";

afterEach(() => {
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
});

// Fixed sample responses in the shape of the operations API contract (v0).

const context: PreviewContext = {
  sessions: ["2025-01-06", "2025-01-07", "2025-01-08"],
  first: "2025-01-06",
  last: "2025-01-08",
  instruments: [{ instrument_id: "JP_7203", code: "72030", name: "トヨタ" }],
  groups: [],
  default_instrument: "JP_7203",
};

const saved: StrategyVersion = {
  strategy_id: "s1", version: 2, name: "MACD", description: "MACD",
  script: "$p:14\nimport primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, 1) < -0.02)",
  saved_at: "2025-01-09T00:00:00Z", former_max_positions: 5,
};

const restated = { day: "2025-01-07", recorded_equity: 1_000_000, recorded_cash: 500_000, equity: 1_001_000, cash: 500_000, holdings_differ: false };

const row: OperationRow = {
  operation_id: "o1", name: "MACD / 100万", strategy_id: "s1", version: 2, strategy_name: "MACD", parameters: { p: 14 }, from: "2025-01-06",
  account: { kind: "virtual", account_id: null, label: "仮想口座(この運用専用)", initial_cash: "1000000" },
  batch_enabled: true, stopped_at: null, can_resume: false,
  budget_jpy: "1000000", reinvest: true, priority: 1, settings_version: 2,
  commission_rate: 0, slippage_bps: 10,
  settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 },
  effective: {
    as_of_day: "2025-01-08", operation_cash: "500000", held_cost: "500000", usable: "500000",
    account_available: null, account_available_source: { method: null, read_at: null },
    earlier_in_order: "0", effective: "500000", smaller_side: "unknown",
  },
  book: { cash: "500000", holdings_value: "510000", equity: "1010000", day: "2025-01-08" },
  last: { day: "2025-01-08", equity: "1010000", cash: "500000", holdings: 1, next_orders: 1, restated },
  state: "RUNNING",
};

const detail: OperationDetail = {
  ...row,
  restated,
  journal: [{
    day: "2025-01-08", recorded_at: "2025-01-08T10:00:00Z", build_id: "abc", view: 3, cash: 500_000, equity: 1_010_000,
    holdings: [{ instrument_id: "JP_7203", quantity: 200, price: 2550, market_value: 510_000, bars_held: 1,
      entry_price: 2500, first_entry_price: 2500, high_since_entry: 2560, stage: 0 }],
    fills: [],
    next_orders: [{ order_id: 3, instrument_id: "JP_7203", decision_time: "2025-01-08T09:00:00Z", direction: "SELL",
      reason: "EXIT_ALL", rank: null, estimated_quantity: 200, estimated_price: 2547.45 }],
    restated,
  }],
  latest: null,
  settings_history: [
    { n: 1, at: "2025-01-06T01:00:00Z", effective_from: "2025-01-06", changes: { budget_jpy: ["", "1000000"] }, source: "manual" },
    { n: 2, at: "2025-01-08T01:00:00Z", effective_from: "2025-01-09", changes: { budget_jpy: ["300000", "1000000"], reinvest: [false, true] }, source: "manual", memo: "増額" },
  ],
};

function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
}

type Calls = { method: string; path: string; body: unknown }[];
function serve(routes: Record<string, (body: any) => unknown>): Calls {
  const calls: Calls = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const path = String(url);
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, path, body });
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    const route = routes[`${method} ${path}`];
    if (route) {
      const value = route(body);
      return value instanceof Response ? value : json(value);
    }
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  return calls;
}

it("lists the operations with the effective budget and the state", async () => {
  serve({ "GET /api/operations": () => ({ operations: [row, { ...row, operation_id: "o2", name: null, state: "STOPPED", batch_enabled: false, stopped_at: "2025-01-08T05:00:00Z", last: null }] }) });
  render(<Operations path="/operations" />);
  const link = await screen.findByRole("link", { name: "MACD / 100万" });
  const first = link.closest("tr")!;
  expect(first).toHaveTextContent("仮想口座(この運用専用)");
  expect(first).toHaveTextContent("1,010,000");
  expect(first).toHaveTextContent("1%");
  expect(first).toHaveTextContent("500,000");
  expect(first).toHaveTextContent("稼働中");
  expect(first).toHaveTextContent("過去の記録と違う日あり");
  const second = screen.getByRole("link", { name: "MACD" }).closest("tr")!;
  expect(second).toHaveTextContent("停止");
  // A phone keeps the main columns (the layout is CSS: the secondary columns carry `narrow-hide`, the others do not).
  const hidden = within(first.closest("table")!).getAllByRole("columnheader").filter(h => h.classList.contains("narrow-hide")).map(h => h.textContent);
  expect(hidden).toEqual(["口座", "開始日", "最後の記録", "保有", "実効予算（円）"]);
  expect(first.querySelectorAll("td.narrow-hide")).toHaveLength(5);
  expect(first.closest("table")).toHaveClass("list-table");
});

it("shows no next-day order count for a stopped operation in the list", async () => {
  serve({ "GET /api/operations": () => ({ operations: [
    { ...row, operation_id: "o2", name: "止めた運用", state: "STOPPED", batch_enabled: false, stopped_at: "2025-01-08T05:00:00Z" },
  ] }) });
  render(<Operations path="/operations" />);
  const stopped = (await screen.findByRole("link", { name: "止めた運用" })).closest("tr")!;
  // The row still has last.next_orders = 1 (the count at the stop), which the list must not present as tomorrow's orders.
  expect(within(stopped).getAllByRole("cell")[7]).toHaveTextContent("—停止中");
});

it("says there are no operations yet", async () => {
  serve({ "GET /api/operations": () => ({ operations: [] }) });
  render(<Operations path="/operations" />);
  expect(await screen.findByText(/まだ運用はありません/)).toBeInTheDocument();
});

it("shows the orders, the holdings, the journal, the restated day and the settings history", async () => {
  serve({ "GET /api/operations/o1": () => detail });
  render(<Operations path="/operations/o1" />);
  const orders = await screen.findByRole("region", { name: "翌営業日の寄付きの注文（2025-01-08 の判断）" });
  const line = within(orders).getAllByRole("row")[1];
  expect(line.textContent).toContain("売り");
  expect(line.textContent).toContain("全数量売却（売る条件）");
  expect(line.textContent).toContain("200株");
  expect(within(orders).getByText("トヨタ")).toBeTruthy();
  const holdings = screen.getByRole("region", { name: "保有（2025-01-08 の終値）" });
  expect(holdings.textContent).toContain("1,010,000円");
  expect(holdings.textContent).toContain("1%");
  expect(screen.getByRole("alert").textContent).toContain("2025-01-07 の記録と、今回の流し直しの結果が違います");
  expect(screen.getByRole("region", { name: "日ごとの記録（新しい順）" }).textContent).toContain("2025-01-07 が違う");
  // A virtual account has no proposals to send: nothing about them; the day's row is there for a link to land on.
  expect(screen.getByRole("alert").textContent).not.toContain("口座の注文案");
  expect(document.getElementById("day-2025-01-08")?.textContent).toContain("2025-01-08");
  const history = screen.getByRole("region", { name: "設定の変更履歴" });
  expect(history).toHaveTextContent("予算（円）: 300000 → 1000000");
  expect(history).toHaveTextContent("再投資: オフ → オン");
  expect(history).toHaveTextContent("2025-01-09");
  expect(history).toHaveTextContent("増額");
});

it("says, on an operation bound to an account whose past changed, that its proposals put the ledger's holdings on the new computation", async () => {
  serve({ "GET /api/operations/o1": () => ({ ...detail, account: { kind: "bound", account_id: "a1", label: "IBKRペーパー", initial_cash: "1000000" } }) });
  render(<Operations path="/operations/o1" />);
  const note = await screen.findByRole("alert");
  expect(note.textContent).toContain("口座の注文案は、新しい計算に保有を合わせた物です（新しい計算では持っていない台帳の銘柄は売ります）。");
  expect(within(note).getByRole("link", { name: "2025-01-07 の記録へ" })).toHaveAttribute("href", "#day-2025-01-07");
});

it("shows every material of the effective budget, the account side as not read, and no verdict", async () => {
  serve({ "GET /api/operations/o1": () => detail });
  render(<Operations path="/operations/o1" />);
  const panel = await screen.findByRole("region", { name: /実効予算/ });
  expect(panel).toHaveTextContent("再投資オン: 予算 + 累計損益 − 保有の簿価");
  const account = within(panel).getByRole("rowheader", { name: "口座の買える額" }).closest("tr")!;
  expect(account).toHaveTextContent("未取得");
  expect(account).toHaveTextContent("読み取りも申告もありません");
  expect(within(panel).getByRole("rowheader", { name: "実効予算" }).closest("tr")).toHaveTextContent("口座の買える額が取れていないため、比べていません。");
});

it("shows which side is smaller and where the account amount came from", async () => {
  const withAccount: OperationDetail = { ...detail, reinvest: false, effective: {
    ...detail.effective, account_available: "300000", account_available_source: { method: "declared", read_at: "2025-01-08T08:30:00Z" },
    earlier_in_order: "100000", effective: "200000", smaller_side: "account",
  } };
  serve({ "GET /api/operations/o1": () => withAccount });
  render(<Operations path="/operations/o1" />);
  const panel = await screen.findByRole("region", { name: /実効予算/ });
  expect(panel).toHaveTextContent("再投資オフ: min(運用の台帳の現金, 予算 − 保有の簿価)");
  expect(within(panel).getByRole("rowheader", { name: "口座の買える額" }).closest("tr")).toHaveTextContent(/申告（2025\/1\/8/);
  expect(within(panel).getByRole("rowheader", { name: "実効予算" }).closest("tr")).toHaveTextContent("小さいのは口座の買える額");
});

it("changes only the fields that differ (the priority; the budget and the reinvest cannot be changed yet), and shows the appended history", async () => {
  const after: OperationDetail = { ...detail, priority: 2, settings_version: 3, settings_history: [...detail.settings_history,
    { n: 3, at: "2025-01-08T02:00:00Z", effective_from: "2025-01-09", changes: { priority: [1, 2] }, source: "manual" }] };
  const calls = serve({ "GET /api/operations/o1": () => detail, "POST /api/operations/o1/settings": () => after });
  render(<Operations path="/operations/o1" />);
  fireEvent.click(await screen.findByRole("button", { name: "設定を変える" }));
  const dialog = await screen.findByRole("dialog", { name: "運用の設定を変える" });
  const save = within(dialog).getByRole("button", { name: "変更を記録する" });
  expect(save).toBeDisabled();
  // The service refuses a change of the budget or the reinvest (OPERATION_SETTING_NOT_SUPPORTED): no field offers it, and the dialog says why.
  expect(within(dialog).queryByLabelText("予算")).toBeNull();
  expect(within(dialog).getAllByRole("checkbox")).toHaveLength(1);
  expect(within(dialog).getByRole("checkbox", { name: "Strategyの最新に追従する" })).not.toBeChecked();
  expect(dialog).toHaveTextContent("いまの段階では変えられません");
  fireEvent.change(within(dialog).getByLabelText("優先順位"), { target: { value: "2" } });
  expect(within(dialog).getByRole("list", { name: "変更する内容" })).toHaveTextContent("優先順位: 1 → 2");
  fireEvent.click(save);
  await waitFor(() => expect(calls.find(c => c.path.endsWith("/settings"))?.body).toEqual({ priority: 2, human_confirmed: true }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.getByRole("region", { name: "設定の変更履歴" })).toHaveTextContent("優先順位: 1 → 2");
});

it("says a virtual account's stop cannot be taken back, and then allows the delete", async () => {
  const stopped: OperationDetail = { ...detail, batch_enabled: false, stopped_at: "2025-01-08T11:00:00Z", state: "STOPPED" };
  const calls = serve({
    "GET /api/operations/o1": () => detail,
    "POST /api/operations/o1/stop": () => stopped,
    "POST /api/operations/o1/delete": () => ({ deleted: "o1" }),
    "GET /api/operations": () => ({ operations: [] }),
  });
  render(<Operations path="/operations/o1" />);
  // On the daily batch: no delete button yet.
  fireEvent.click(await screen.findByRole("button", { name: "停止する" }));
  expect(screen.queryByRole("button", { name: "削除する" })).toBeNull();
  const dialog = await screen.findByRole("dialog", { name: "運用を停止する" });
  expect(dialog).toHaveTextContent("停止は取り消せません");
  expect(calls.some(c => c.path.endsWith("/stop"))).toBe(false);
  fireEvent.click(within(dialog).getByRole("button", { name: "停止する" }));
  await waitFor(() => expect(calls.find(c => c.path.endsWith("/stop"))?.body).toEqual({ human_confirmed: true }));
  // Stopped: no settings, no stop, a delete.
  const remove = await screen.findByRole("button", { name: "削除する" });
  expect(screen.queryByRole("button", { name: "設定を変える" })).toBeNull();
  // The orders of the last day stay as a record, told apart from the next day's orders of a running operation.
  const kept = screen.getByRole("region", { name: "停止時点の注文案（2025-01-08 の判断）" });
  expect(kept).toHaveTextContent("この運用は停止しているため、更新されません。");
  expect(screen.queryByRole("region", { name: /^翌営業日の寄付きの注文/ })).toBeNull();
  expect(screen.getByRole("heading", { name: /実効予算.*停止中/ })).toBeInTheDocument();
  fireEvent.click(remove);
  const confirm = await screen.findByRole("dialog", { name: "運用を削除する" });
  expect(calls.some(c => c.path.endsWith("/delete"))).toBe(false);
  fireEvent.click(within(confirm).getByRole("button", { name: "削除する" }));
  await waitFor(() => expect(location.pathname).toBe("/operations"));
});

it("starts the holding limit at the one the version carried before the move, and says so", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [{ ...saved, former_max_positions: 1 }] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
  });
  render(<Operations path="/operations/new/s1/2" />);
  const limit = await screen.findByLabelText("保有上限");
  expect(limit).toHaveValue("1");
  // The field starts from the limit the version had, with no sentence under it.
  expect(screen.queryByText(/この版は以前/)).toBeNull();
});

it("says as a fact which parts are called without a version, and shows nothing when each names one", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  const span = { start: 0, end: 1 };
  serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4, parts: [
      { name: "p18", prefix: "a", version: null, resolved_version: 3, span },
      { name: "p18", prefix: "b", version: null, resolved_version: 3, span },
      { name: "p2", prefix: "c", version: 1, resolved_version: 1, span },
    ] }),
  });
  const first = render(<Operations path="/operations/new/s1/2" />);
  expect(await screen.findByText("部品 p18 を版を決めずに呼んでいます。部品を保存すると、この運用の動きも変わります。")).toBeInTheDocument();
  expect(screen.queryByText(/p2 を版を決めずに/)).toBeNull();
  first.unmount();
  serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4, parts: [{ name: "p2", prefix: "c", version: 1, resolved_version: 1, span }] }),
  });
  render(<Operations path="/operations/new/s1/2" />);
  await screen.findByLabelText("保有上限");
  expect(screen.queryByText(/版を決めずに/)).toBeNull();
});

it("creates an operation on a virtual account only after the confirmation, with the budget as the initial cash", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  const calls = serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [{ name: "p", kind: "Int", default: 14 }], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
    "POST /api/operations": () => detail,
    "GET /api/operations/o1": () => detail,
  });
  render(<Operations path="/operations/new/s1/2" />);
  const start = await screen.findByLabelText("開始日") as HTMLInputElement;
  await waitFor(() => expect(start.value).toBe("2025-01-08"));
  const confirm = screen.getByRole("button", { name: "作成内容を確認" }) as HTMLButtonElement;
  expect(screen.getByText(/口座に結び付けるには、口座の画面で段階3以上/)).toBeInTheDocument();
  // The amount and the costs start at the same values as the Preview's (1,000,000 yen, rate 0, slippage 10bps); each can be emptied and is then asked for.
  expect(screen.getByLabelText("予算・初期資金")).toHaveValue("1000000");
  expect(screen.getByLabelText("手数料率")).toHaveValue("0");
  expect(screen.getByLabelText("slippage")).toHaveValue("10");
  for (const label of ["予算・初期資金", "手数料率", "slippage"]) {
    fireEvent.change(screen.getByLabelText(label), { target: { value: "" } });
    expect(confirm.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText(label), { target: { value: label === "予算・初期資金" ? "1000000" : label === "slippage" ? "10" : "0" } });
  }
  fireEvent.change(screen.getByLabelText("$p"), { target: { value: "20" } });
  expect(confirm.disabled).toBe(false);
  // The minimum lots start at the Settings' value and cannot be left out.
  expect(screen.getByLabelText("最低単元数")).toHaveValue("1");
  fireEvent.change(screen.getByLabelText("最低単元数"), { target: { value: "" } });
  expect(confirm.disabled).toBe(true);
  expect(screen.getByText(/未入力: .*最低単元数/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("最低単元数"), { target: { value: "1" } });
  // The budget (of the candidates) is named too, from the Settings, and cannot be left out.
  expect(screen.getByLabelText("買付対象の予算")).toHaveValue("1000000");
  fireEvent.change(screen.getByLabelText("買付対象の予算"), { target: { value: "0" } });
  expect(confirm.disabled).toBe(true);
  fireEvent.change(screen.getByLabelText("買付対象の予算"), { target: { value: "1000000" } });
  // The holding limit starts at 5; anything but a whole number of 1 or more is refused (an empty field is "no limit", checked below).
  expect(screen.getByLabelText("保有上限")).toHaveValue("5");
  fireEvent.change(screen.getByLabelText("保有上限"), { target: { value: "0" } });
  expect(confirm.disabled).toBe(true);
  fireEvent.change(screen.getByLabelText("保有上限"), { target: { value: "5" } });
  expect(confirm.disabled).toBe(false);
  fireEvent.click(confirm);
  expect(calls.some(c => c.method === "POST" && c.path === "/api/operations")).toBe(false);
  expect(await screen.findByRole("dialog")).toHaveTextContent("保有上限5銘柄");
  fireEvent.click(await screen.findByRole("button", { name: "作成する" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.path === "/api/operations")?.body).toEqual({
    strategy_id: "s1", version: 2, parameters: { p: 20 }, from: "2025-01-08",
    account: { kind: "virtual", initial_cash: "1000000" }, budget_jpy: "1000000", reinvest: true, batch_enabled: true,
    commission_rate: 0, slippage_bps: 10, minimum_purchasable_lots: 1, target_gross_budget_jpy: 1000000, budget_follows_cash: false, max_positions: 5, position_budget: null, follow: true, human_confirmed: true,
  }));
  await waitFor(() => expect(location.pathname).toBe("/operations/o1"));
});

it("sends the name and the provider (without a commission rate), with the budget, the reinvest and the daily batch as the service takes them now", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  const calls = serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
    "POST /api/operations": () => detail,
    "GET /api/operations/o1": () => detail,
  });
  render(<Operations path="/operations/new/s1/2" />);
  await waitFor(() => expect((screen.getByLabelText("開始日") as HTMLInputElement).value).toBe("2025-01-08"));
  fireEvent.change(screen.getByLabelText("名前"), { target: { value: "30万" } });
  fireEvent.change(screen.getByLabelText("予算・初期資金"), { target: { value: "300000" } });
  fireEvent.change(screen.getByLabelText("slippage"), { target: { value: "10" } });
  fireEvent.change(screen.getByLabelText("1銘柄の予算"), { target: { value: "100000" } });
  fireEvent.change(screen.getByLabelText("手数料の決め方"), { target: { value: "TACHIBANA" } });
  expect(screen.queryByLabelText("手数料率")).toBeNull();
  // Nothing to switch: the service takes the budget as the initial cash, the reinvest on and the daily batch on.
  expect(screen.queryByRole("checkbox", { name: /再投資|日バッチ/ })).toBeNull();
  expect(screen.getByText(/いまの段階の取り決め/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "作成内容を確認" }));
  fireEvent.click(await screen.findByRole("button", { name: "作成する" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.path === "/api/operations")?.body).toEqual({
    strategy_id: "s1", version: 2, parameters: {}, from: "2025-01-08", name: "30万",
    account: { kind: "virtual", initial_cash: "300000" }, budget_jpy: "300000", reinvest: true, batch_enabled: true,
    provider: "TACHIBANA", commission_rate: 0, slippage_bps: 10, minimum_purchasable_lots: 1, target_gross_budget_jpy: 1000000, budget_follows_cash: false, max_positions: 5, position_budget: 100000, follow: true, human_confirmed: true,
  }));
});

it("starts a new operation following the Strategy's latest content, says so in the confirmation, and sends the choice when it is switched off", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  const calls = serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
    "POST /api/operations": () => detail,
    "GET /api/operations/o1": () => detail,
  });
  render(<Operations path="/operations/new/s1/2" />);
  await waitFor(() => expect((screen.getByLabelText("開始日") as HTMLInputElement).value).toBe("2025-01-08"));
  const follow = screen.getByRole("checkbox", { name: "Strategyの最新に追従する" });
  expect(follow).toBeChecked();
  fireEvent.click(screen.getByRole("button", { name: "作成内容を確認" }));
  expect(await screen.findByRole("dialog")).toHaveTextContent("最新に追従）");
  fireEvent.click(screen.getByRole("button", { name: "閉じる" }));
  fireEvent.click(follow);
  fireEvent.click(screen.getByRole("button", { name: "作成内容を確認" }));
  expect(await screen.findByRole("dialog")).toHaveTextContent("この内容のまま動きます（最新に追従しない）");
  fireEvent.click(await screen.findByRole("button", { name: "作成する" }));
  await waitFor(() => expect((calls.find(c => c.method === "POST" && c.path === "/api/operations")?.body as { follow: boolean }).follow).toBe(false));
});

it("shows a change of parameters one name per line, and a recorded reason without its version numbers", async () => {
  const changed: OperationDetail = { ...detail, follow: true, version: 4, wanted_version: 7,
    settings_history: [
      { n: 2, at: "2025-01-06T01:00:00Z", effective_from: "2025-01-06", changes: { follow: [false, true] }, source: "created" },
      { n: 3, at: "2025-01-07T01:00:00Z", effective_from: "2025-01-08", changes: { parameters: { pre_from: [14, 10], pre_sessions: [false, true] }, priority: [1, 2] }, source: "manual" },
    ],
    versions: [
      { n: 1, from: "2025-01-06", version: 4, source: "created" },
      { n: 2, from: "2025-01-08", version: 4, source: "fallback", wanted_version: 7, code: "STRATEGY_VERSION_STRUCTURE_DIFFERS", message: "第7版は第4版と構造が違うため、運用はまだ切り替えられません: 列が違います" },
    ] };
  serve({ "GET /api/operations/o1": () => changed });
  render(<Operations path="/operations/o1" />);
  const history = await screen.findByRole("region", { name: "設定の変更履歴" });
  expect(history).toHaveTextContent("$pre_from: 14 → 10");
  expect(history).toHaveTextContent("$pre_sessions: オフ → オン");
  expect(history).toHaveTextContent("優先順位: 1 → 2");
  expect(screen.getByRole("note")).toHaveTextContent("新しく保存した内容は、いま動いている内容と構造が違うため、運用はまだ切り替えられません: 列が違います");
  expect(document.body).not.toHaveTextContent(/第\d+版/);
});

it("switches the follow in the settings, and shows it in the header, the list, the history and the switches of the content", async () => {
  const following: OperationDetail = { ...detail, follow: true, version: 3, wanted_version: 4,
    settings_history: [{ n: 2, at: "2025-01-06T01:00:00Z", effective_from: "2025-01-06", changes: { follow: [false, true] }, source: "created" }],
    versions: [
      { n: 1, from: "2025-01-06", version: 2, source: "created" },
      { n: 2, from: "2025-01-07", version: 3, source: "follow", saved_at: "2025-01-06T03:00:00Z" },
      { n: 3, from: "2025-01-08", version: 3, source: "fallback", wanted_version: 4, code: "STRATEGY_VERSION_STRUCTURE_DIFFERS", message: "使う役割の列が違います" },
    ] };
  const off: OperationDetail = { ...following, follow: false, wanted_version: null };
  const calls = serve({
    "GET /api/operations": () => ({ operations: [following] }),
    "GET /api/operations/o1": () => following,
    "POST /api/operations/o1/settings": () => off,
  });
  const list = render(<Operations path="/operations" />);
  expect(await screen.findByText(/s1（最新に追従・切り替え待ち）/)).toBeInTheDocument();
  list.unmount();
  render(<Operations path="/operations/o1" />);
  expect(await screen.findByRole("link", { name: "s1（いま動いている内容・最新に追従）" })).toHaveAttribute("href", "/strategies/s1/3");
  expect(screen.getByRole("note")).toHaveTextContent("切り替えられず、いまの内容のまま動いています。");
  expect(screen.getByRole("note")).toHaveTextContent("理由使う役割の列が違います");
  // It follows: the content switches without a person, so the screen offers no switch.
  expect(screen.queryByRole("button", { name: "新しい内容に切り替える" })).toBeNull();
  const switches = screen.getByRole("region", { name: "Strategyの内容の切り替え" });
  expect(within(switches).getAllByRole("row")).toHaveLength(4);
  expect(switches).toHaveTextContent("最新に追従");
  expect(switches).toHaveTextContent("切り替えられず");
  const history = screen.getByRole("region", { name: "設定の変更履歴" });
  expect(history).toHaveTextContent("Strategyの最新に追従: オフ → オン");
  expect(history).toHaveTextContent("作成時");
  fireEvent.click(screen.getByRole("button", { name: "設定を変える" }));
  const dialog = await screen.findByRole("dialog", { name: "運用の設定を変える" });
  const follow = within(dialog).getByRole("checkbox", { name: "Strategyの最新に追従する" });
  expect(follow).toBeChecked();
  fireEvent.click(follow);
  expect(within(dialog).getByRole("list", { name: "変更する内容" })).toHaveTextContent("Strategyの最新に追従: オン → オフ");
  fireEvent.click(within(dialog).getByRole("button", { name: "変更を記録する" }));
  await waitFor(() => expect(calls.find(c => c.path.endsWith("/settings"))?.body).toEqual({ follow: false, human_confirmed: true }));
  expect(await screen.findByRole("link", { name: "s1（作成時の内容）" })).toBeInTheDocument();
  // An operation that does not follow waits for nothing.
  expect(screen.queryByRole("note")).toBeNull();
});

it("shows what a switch to the latest content does to each parameter value, and switches with the value typed for a new name", async () => {
  const waiting: OperationDetail = { ...detail, follow: true, wanted_version: 3,
    versions: [
      { n: 1, from: "2025-01-06", version: 2, source: "created" },
      { n: 2, from: "2025-01-08", version: 2, source: "fallback", wanted_version: 3, code: "OPERATION_PARAMETER_DROPPED", message: "新しい内容は、運用が値を持つ $p を宣言していません" },
    ] };
  const switched: OperationDetail = { ...detail, follow: true, version: 3, wanted_version: null, parameters: { p: 14, q: 14 },
    versions: [{ n: 1, from: "2025-01-06", version: 2, source: "created" }, { n: 2, from: "2025-01-09", version: 3, source: "manual", saved_at: "2025-01-08T03:00:00Z" }] };
  const calls = serve({
    "GET /api/operations/o1": () => waiting,
    "POST /api/operations/o1/switch/check": () => ({ operation_id: "o1", version: 2, latest_version: 3, saved_at: "2025-01-08T03:00:00Z", newer: true,
      runnable: true, code: null, message: null, carried: [{ name: "w", value: 20 }], dropped: [{ name: "p", value: 14 }], filled: [{ name: "q", value: 9 }], needs_approval: true }),
    "POST /api/operations/o1/switch": () => switched,
  });
  render(<Operations path="/operations/o1" />);
  await screen.findByRole("note");
  fireEvent.click(within(screen.getByRole("note")).getByRole("button", { name: "対応を確かめて切り替える" }));
  const dialog = await screen.findByRole("dialog", { name: "新しい内容に切り替える" });
  const table = await within(dialog).findByRole("list", { name: "parameterの対応" });
  expect(table).toHaveTextContent("引き継ぐ値: $w=20");
  expect(table).toHaveTextContent("使われなくなる値（新しい内容が宣言していません）: $p=14");
  expect(table).toHaveTextContent("新しく宣言された名前（初めは宣言の既定値）: $q=9");
  const save = within(dialog).getByRole("button", { name: "この対応で切り替える" });
  // A word that is not a number is not sent.
  fireEvent.change(within(dialog).getByLabelText("$q"), { target: { value: "x" } });
  expect(save).toBeDisabled();
  fireEvent.change(within(dialog).getByLabelText("$q"), { target: { value: "14" } });
  fireEvent.click(save);
  await waitFor(() => expect(calls.find(c => c.path.endsWith("/switch"))?.body).toEqual({ parameters: { q: 14 }, human_confirmed: true }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.queryByRole("note")).toBeNull();
  expect(screen.getByRole("region", { name: "Strategyの内容の切り替え" })).toHaveTextContent("確かめて切り替え");
});

it("says so when nothing newer was saved or the newer content cannot run, and offers no switch", async () => {
  const plan = { operation_id: "o1", version: 2, latest_version: 2, saved_at: null, newer: false, runnable: null, code: null, message: null, carried: [], dropped: [], filled: [], needs_approval: false };
  let answer: unknown = plan;
  serve({ "GET /api/operations/o1": () => detail, "POST /api/operations/o1/switch/check": () => answer });
  render(<Operations path="/operations/o1" />);
  fireEvent.click(await screen.findByRole("button", { name: "新しい内容に切り替える" }));
  let dialog = await screen.findByRole("dialog", { name: "新しい内容に切り替える" });
  expect(await within(dialog).findByText("いま動いている内容より新しい保存はありません。")).toBeInTheDocument();
  expect(within(dialog).queryByRole("button", { name: "この対応で切り替える" })).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "閉じる" }));
  answer = { ...plan, latest_version: 3, newer: true, runnable: false, code: "STRATEGY_VERSION_STRUCTURE_DIFFERS", message: "使う役割の列が違います" };
  fireEvent.click(screen.getByRole("button", { name: "新しい内容に切り替える" }));
  dialog = await screen.findByRole("dialog", { name: "新しい内容に切り替える" });
  expect(await within(dialog).findByRole("note")).toHaveTextContent("切り替えられません: 使う役割の列が違います");
  expect(within(dialog).queryByRole("button", { name: "この対応で切り替える" })).toBeNull();
});

it("shows the refusal in words and keeps the input when the creation is refused", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
    "POST /api/operations": () => json({ error: { code: "NO_DAILY_BARS", message: "開始日の日足がありません" } }, 409),
  });
  render(<Operations path="/operations/new/s1/2" />);
  await waitFor(() => expect((screen.getByLabelText("開始日") as HTMLInputElement).value).toBe("2025-01-08"));
  fireEvent.change(screen.getByLabelText("予算・初期資金"), { target: { value: "300000" } });
  fireEvent.change(screen.getByLabelText("手数料率"), { target: { value: "0" } });
  fireEvent.change(screen.getByLabelText("slippage"), { target: { value: "10" } });
  fireEvent.click(screen.getByRole("button", { name: "作成内容を確認" }));
  fireEvent.click(await screen.findByRole("button", { name: "作成する" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("開始日の日足がありません");
  expect((screen.getByLabelText("予算・初期資金") as HTMLInputElement).value).toBe("300000");
});

it("shows the stop of the advance and the days that went on without buying as they are, and a mark in the list", async () => {
  const notice = {
    operation_id: "o1",
    stop: { day: "2025-01-08", code: "ADJUSTMENT_ROW_MISSING", message: "保有の係数の行がありません", in_decision: false, last_success_day: "2025-01-07", at: "2025-01-09T10:00:00Z", next_check: "取引日の係数の行を確かめる" },
    degraded: Array.from({ length: 7 }, (_, i) => ({ day: `2025-01-0${i + 1}`, code: "DECISION_STOPPED", message: `止まった${i + 1}` })),
  };
  serve({ "GET /api/operations/o1": () => ({ ...detail, notice }), "GET /api/operations": () => ({ operations: [{ ...detail, notice }] }) });
  const view = render(<Operations path="/operations/o1" />);
  const panel = await screen.findByRole("note", { name: "前進の注意" });
  expect(panel).toHaveTextContent("前進が止まっています");
  expect(panel).toHaveTextContent("2025-01-08 の処理で止まりました（ADJUSTMENT_ROW_MISSING）: 保有の係数の行がありません");
  expect(panel).toHaveTextContent("次に手で確かめること: 取引日の係数の行を確かめる");
  expect(panel).toHaveTextContent("7日。保有の売りは止めていません。");
  expect(panel).toHaveTextContent("ほか2日");
  view.unmount();
  render(<Operations path="/operations" />);
  expect(await screen.findByText("前進が止まっています（ADJUSTMENT_ROW_MISSING）")).toBeInTheDocument();
});

it("shows no notice panel when the operation has nothing to tell", async () => {
  serve({ "GET /api/operations/o1": () => ({ ...detail, notice: null }) });
  render(<Operations path="/operations/o1" />);
  await screen.findByRole("heading", { level: 1 });
  await waitFor(() => expect(screen.queryByRole("note", { name: "前進の注意" })).toBeNull());
});

it("shows the closed trades added up in one line, and nothing when the response has none", async () => {
  const trades = { closed: 4, open: 1, wins: 3, losses: 1, pnl_sum: 40_000, win_pnl_sum: 60_000, loss_pnl_sum: -20_000, holding_days_sum: 22,
    average_pnl: 10_000, average_win: 20_000, average_loss: -20_000, payoff_ratio: 1, average_days: 5.5 };
  const withLatest = (t: unknown) => ({ ...detail, latest: {
    decision_start: "2025-01-06T09:00:00Z", decision_end: "2025-01-08T09:00:00Z", result: { equity_curve: [] }, counts: { fills: 0, orders: {} }, decisions: {},
    open_orders: [], open_holdings: [], trades: t,
  } }) as unknown as OperationDetail;
  serve({ "GET /api/operations/o1": () => withLatest(trades) });
  const { unmount } = render(<Operations path="/operations/o1" />);
  const holdings = await screen.findByRole("region", { name: "保有（2025-01-08 の終値）" });
  expect(holdings).toHaveTextContent("閉じた 4件（勝ち 3・負け 1）・勝率 75%・平均損益 10,000円・損益比 1・平均保有日数 5.5日・保有中 1件");
  unmount();
  serve({ "GET /api/operations/o1": () => withLatest(undefined) });
  render(<Operations path="/operations/o1" />);
  const again = await screen.findByRole("region", { name: "保有（2025-01-08 の終値）" });
  expect(again).not.toHaveTextContent("閉じた");
  expect(again).toHaveTextContent("取引の要約を持たない版で作られた記録です");
});

it("says in the header when the operation was created after its start day, and names the provider as the way commission is calculated", async () => {
  serve({ "GET /api/operations/o1": () => ({ ...detail, created_at: "2025-01-08T01:00:00Z", provider: "MOOMOO", settings: { ...detail.settings, max_positions: 5 } }) });
  render(<Operations path="/operations/o1" />);
  const header = (await screen.findByRole("heading", { name: "MACD / 100万" })).closest("div")!.parentElement!;
  expect(header).toHaveTextContent("開始日 2025-01-06（作成 2025-01-08。作成前は過去を流した分）");
  expect(header).toHaveTextContent("手数料の計算は 0円（売買手数料なし）");
  expect(header).toHaveTextContent("保有上限 5銘柄");
});

it("creates an operation on a bound account at the last day, not following, and shows its ledger", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  const paper = { account_id: "a1", version: 3, name: "IBKRペーパー", provider: "ibkr", account: "DU1", currency: "JPY", env: "PAPER", stage: 3, budget: "1900000", consent_at: "t", saved_at: "t" };
  const bound = { ...row, operation_id: "o9", account: { kind: "bound" as const, account_id: "a1", label: "IBKRペーパー", initial_cash: "300000" } };
  const calls = serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [saved] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
    "GET /api/accounts": () => ({ accounts: [paper, { ...paper, account_id: "a2", stage: 1 }] }),
    "GET /api/operations": () => ({ operations: [bound] }),
    "POST /api/operations": () => detail,
    "GET /api/operations/o1": () => detail,
  });
  render(<Operations path="/operations/new/s1/2" />);
  const select = await screen.findByLabelText("口座");
  await waitFor(() => expect(within(select).getAllByRole("option")).toHaveLength(2));
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-06" } });
  fireEvent.change(select, { target: { value: "a1" } });
  expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-08");
  expect(screen.getByLabelText("開始日")).toBeDisabled();
  expect(screen.getByText(/割り付けの合計 300,000円。口座のQuantsDigの予算は割り付けの上限にしません/)).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("この運用への割り付け"), { target: { value: "100000" } });
  fireEvent.change(screen.getByLabelText("slippage"), { target: { value: "10" } });
  fireEvent.click(screen.getByRole("button", { name: "作成内容を確認" }));
  fireEvent.click(await screen.findByRole("button", { name: "作成する" }));
  await waitFor(() => expect(calls.find(c => c.method === "POST" && c.path === "/api/operations")?.body).toMatchObject({
    from: "2025-01-08", account: { kind: "bound", account_id: "a1" }, budget_jpy: "100000", follow: false,
  }));
});

it("shows a bound operation's ledger: each order in its last state, why it differs from the computation, and what is really held", async () => {
  const ledgered: OperationDetail = { ...detail, account: { kind: "bound", account_id: "a1", label: "IBKRペーパー", initial_cash: "1000000" },
    ledger: [
      { n: 1, at: "t", kind: "PROPOSED", decision_day: "2025-01-08", client_id: "q.o1.2025-01-08.JP_7203.S", instrument_id: "JP_7203", side: "SELL", quantity: 0, computed_quantity: 200, note: "NOTHING_HELD" },
      { n: 2, at: "t", kind: "PROPOSED", decision_day: "2025-01-08", client_id: "q.o1.2025-01-08.JP_6758.B", instrument_id: "JP_6758", side: "BUY", quantity: 100, computed_quantity: 100, reference_price: 3000, rank: 1, note: "AS_COMPUTED" },
      { n: 3, at: "t", kind: "SKIPPED", decision_day: "2025-01-08", client_id: "q.o1.2025-01-08.JP_6758.B", instrument_id: "JP_6758", side: "BUY", quantity: 100, reason: "HELD_OVER" },
    ],
    ledger_book: { held: {}, cash: 1_000_000, fills: 0 } };
  serve({ "GET /api/operations/o1": () => ledgered });
  render(<Operations path="/operations/o1" />);
  const ledger = await screen.findByRole("region", { name: "口座の台帳" });
  expect(within(ledger).getByText(/台帳の現金/).textContent).toBe("台帳の現金 1,000,000円・実際の保有 0銘柄・約定 0件");
  const rows = within(ledger).getAllByRole("table")[0].querySelectorAll("tbody tr");
  expect(rows).toHaveLength(2);
  expect(within(rows[1] as HTMLElement).getByText("出さなかった（保留）")).toBeInTheDocument();
  expect(within(rows[0] as HTMLElement).getByText("実際には持っていない")).toBeInTheDocument();
  expect(within(ledger).getByText("台帳の全行（3行、古い順）")).toBeInTheDocument();
});

/** The holding limit sits outside the fold: leaving it empty does not open 「費用と買い方の条件」. */
it("keeps the costs fold closed while only the holding limit is unanswered", async () => {
  history.replaceState(null, "", "/operations/new/s1/2");
  serve({
    "GET /api/strategies": () => ({ strategies: [{ strategy_id: "s1", versions: [{ ...saved, former_max_positions: undefined }] }] }),
    "POST /api/strategies/analyze": () => ({ diagnostics: [], parameters: [], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 }),
  });
  render(<Operations path="/operations/new/s1/2" />);
  const limit = await screen.findByLabelText("保有上限") as HTMLInputElement;
  await waitFor(() => expect((screen.getByLabelText("開始日") as HTMLInputElement).value).toBe("2025-01-08"));
  expect(limit.value).toBe("");
  const fold = screen.getByText("費用と買い方の条件").closest("details")!;
  expect(fold.open).toBe(false);
  fireEvent.change(screen.getByLabelText("slippage"), { target: { value: "" } });
  await waitFor(() => expect(fold.open).toBe(true));
});
