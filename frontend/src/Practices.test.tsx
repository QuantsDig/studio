import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Practices, { PracticeCreator } from "./Practices";
import type { PracticeShadow, PracticeAnswers, PracticeComparison, PracticeDetail, PracticeQuestion, PracticeResult, PreviewContext, StrategyVersion } from "./api";

afterEach(() => {
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
});

const context: PreviewContext = {
  sessions: ["2025-01-06", "2025-01-07", "2025-01-08"],
  first: "2025-01-06",
  last: "2025-01-08",
  instruments: [
    { instrument_id: "JP_7203", code: "72030", name: "トヨタ" },
    { instrument_id: "JP_6758", code: "67580", name: "ソニー" },
  ],
  groups: [],
  default_instrument: "JP_7203",
};

const saved: StrategyVersion = {
  strategy_id: "s1", version: 2, name: "MACD", description: "MACD",
  script: "$p:14\nimport primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(pct_change(s.close, 1) < -0.02)",
  saved_at: "2025-01-09T00:00:00Z", former_max_positions: 5,
};

const base = {
  practice_id: "p1", name: "MACD 練習", strategy_id: "s1", strategy_saved_at: saved.saved_at, parameters: { p: 14 },
  from: "2025-01-06", to: "2025-01-08", initial_cash: "1000000", provider: "RATE" as const, commission_rate: 0, slippage_bps: 10,
  blind: true, repeat: false, created_at: "2025-01-09T00:00:00Z", finished: null,
};

const question: PracticeQuestion = {
  decision: "2025-01-07", cash: "1000000", free_slots: 1, holdings: 1, selling: ["JP_9984"], previous_day: "2025-01-06",
  days: ["2025-01-06", "2025-01-07"], market: [100, 101],
  candidates: [
    { instrument_id: "JP_7203", rank: 1, lot_cost: "250000", closes: [2500, 2550], shape: { stop_width: 0.073, d: [0, 0, 1], f: [0, 1, 2], m: [-1, 3, 3], returns: { d: [0, 0, 0.01], f: [0, 0.02, 0.05], m: [-0.03, 0.2, 0.2] } } },
    { instrument_id: "JP_6758", rank: 2, lot_cost: "120000", closes: [1200, null], shape: null },
  ],
};

const shadow: PracticeShadow = {
  day: "2025-01-07",
  truncated: 2,
  holdings: [
    { instrument_id: "JP_7203", rank: 3, passed_day: "2025-01-06", buy_day: "2025-01-07", state: "open", sell_day: null, return: 0.031 },
    { instrument_id: "JP_6758", rank: 1, passed_day: "2025-01-03", buy_day: "2025-01-06", state: "closed", sell_day: "2025-01-07", return: -0.02 },
  ],
};

const detail: PracticeDetail = { ...base, records: [{ kind: "decision", day: "2025-01-06", choices: [{ instrument_id: "JP_7203", choice: "pass" }] }], next: { state: "question", question, unmatched: [] } };

const result: PracticeResult = {
  ...base, finished: { finished_at: "2025-01-09T00:00:00Z", end_day: "2025-01-06" },
  summary: {
    decision_start: "2025-01-06T00:00:00Z", decision_end: "2025-01-06T00:00:00Z",
    result: { initial_equity: 1_000_000, final_equity: 1_050_000, total_return: 0.05, maximum_drawdown: 0.01 },
    counts: { fills: 2 },
    decisions: { outcomes: { HUMAN_PASSED: 1 } },
  },
} as unknown as PracticeResult;

const comparison: PracticeComparison = {
  practice_id: "p1", end_day: "2025-01-06", first_divergence: "2025-01-06",
  human: { result: result.summary.result, fills: 2 },
  auto: { result: { ...result.summary.result, final_equity: 1_020_000, total_return: 0.02 }, fills: 3 },
  human_curve: [{ as_of: "2025-01-06", equity: 1_000_000 }, { as_of: "2025-01-07", equity: 1_050_000 }],
  auto_curve: [{ as_of: "2025-01-06", equity: 1_000_000 }, { as_of: "2025-01-07", equity: 1_020_000 }],
  divergences: [{ kind: "decision", day: "2025-01-06", shown: 2, bought: 1, unshown: 1, passed: [{ instrument_id: "JP_7203", rank: 1, reason: "高い" }] }],
};

const answers: PracticeAnswers = {
  practice_id: "p1",
  answers: [
    { day: "2025-01-06", instrument_id: "JP_7203", rank: 1, choice: "pass", reason: "高い", status: "closed", buy_day: "2025-01-07", sell_day: "2025-01-20", return: 0.08 },
    { day: "2025-01-06", instrument_id: "JP_6758", rank: 2, choice: "buy", reason: null, status: "open", buy_day: "2025-01-07", sell_day: null, return: null },
  ],
  bought: { candidates: 1, sold: 0, wins: 0, mean_return: null },
  passed: { candidates: 1, sold: 1, wins: 1, mean_return: 0.08 },
};

function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
}

/**
 * What the server answers to `/estimate`: the first buys up to the free slots are ordered, the rest are withheld by the slots
 * (the screen has no allocation of its own; this stands in for the engine's).
 */
function estimateReply(init: RequestInit | undefined, free: number | null) {
  const body = JSON.parse(init?.body as string) as { day: string; buys: string[] };
  const buys = body.buys.map(instrument_id => ({ instrument_id }));
  const ordered = buys.slice(0, free ?? buys.length).length;
  return json({
    day: body.day, free_slots: free, ordered, filled: free !== null && ordered >= free,
    buys: buys.map((b, k) => ({ instrument_id: b.instrument_id, rank: k + 1, ordered: k < ordered, quantity: k < ordered ? 100 : null, price: null, outcome: k < ordered ? null : "POSITION_LIMIT_REACHED" })),
  });
}

it("asks the candidates blind, sends every answer and finishes at the day before", async () => {
  const posted: { path: string; body: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/practices/p1/estimate") return estimateReply(init, 1);
    if (init?.method === "POST") posted.push({ path, body: JSON.parse(init.body as string) });
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json(detail);
    if (path === "/api/practices/p1/shadow") return json(shadow);
    if (path === "/api/practices/p1/decide") return json({ state: "complete", unmatched: [] });
    if (path === "/api/practices/p1/finish") return json(result);
    if (path === "/api/practices/p1/comparison") return json(comparison);
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  // Blind: names and codes stay hidden. The passed candidates follow once they are read.
  await waitFor(() => expect(panel.textContent).toContain("2025-01-06 の候補3"));
  expect(panel.textContent).toContain("2025-01-07 に売り");
  expect(panel.textContent).toContain("2件は、10件の上限で表示しません");
  // The holding sold at the next open is said, the count alone while blind.
  expect(panel.textContent).toContain("翌営業日の寄付きで売る保有: 1銘柄（この分は空き枠に数えています）");
  // The day first, then one card per candidate: an answer moves to the next, the review confirms.
  fireEvent.click(within(panel).getByRole("button", { name: "候補を見る（2件）" }));
  expect(panel.textContent).toContain("候補 1 / 2");
  expect(panel.textContent).toContain("候補1");
  expect(within(panel).queryByRole("button", { name: "この日を確定" })).toBeNull();
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  expect(panel.textContent).toContain("候補 2 / 2");
  fireEvent.change(within(panel).getByLabelText("理由（候補2）"), { target: { value: "割高" } });
  fireEvent.click(within(panel).getByRole("button", { name: /^見送る/ }));
  expect(panel.textContent).toContain("買う 1・見送る 1・未提示 0");
  expect(panel.textContent).not.toContain("トヨタ");
  expect(panel.textContent).not.toContain("JP_7203");
  // The expected buys come from the server: one ordered of the one free slot.
  await waitFor(() => expect(panel.textContent).toContain("購入予定 1件 / 空き枠 1"));
  expect(panel.textContent).toContain("候補1 ― 買う　→ 購入予定（100株）");
  const confirm = within(panel).getByRole("button", { name: "この日を確定" }) as HTMLButtonElement;
  expect(confirm.disabled).toBe(false);
  fireEvent.click(confirm);
  expect(confirm.textContent).toContain("確定しています");
  await waitFor(() => expect(posted.map(p => p.path)).toEqual(["/api/practices/p1/decide"]));
  expect(posted[0].body).toEqual({
    day: "2025-01-07", human_confirmed: true,
    answered: 2, buys: ["JP_7203"], reasons: { JP_6758: "割高" },
  });
  fireEvent.click(await screen.findByRole("button", { name: "終了して結果を見る" }));
  const done = await screen.findByRole("region", { name: /^結果/ });
  expect(done.textContent).toContain("1,050,000円");
  // The last day's buys fill after the end, so they are not in the fills.
  expect(done.textContent).toContain("最後の日（2025-01-06）の判断は、翌営業日の寄付きで約定するので");
  expect(done.textContent).toContain("増減 5%");
  expect(posted[1]).toEqual({ path: "/api/practices/p1/finish", body: { human_confirmed: true } });
});

it("stops at the day before the question only after the confirmation", async () => {
  const posted: { path: string; body: unknown }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (init?.method === "POST") posted.push({ path, body: JSON.parse(init.body as string) });
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, blind: false });
    if (path === "/api/practices/p1/shadow") return json(shadow);
    if (path === "/api/practices/p1/finish") return json(result);
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  expect(panel.textContent).toContain("トヨタ");
  fireEvent.click(screen.getByRole("button", { name: "練習を終了する" }));
  expect(posted).toEqual([]);
  // No dialog: the question opens in place, and "やめる" closes it again.
  expect(screen.queryByRole("dialog")).toBeNull();
  const sure = await screen.findByRole("group", { name: "練習を終了する" });
  expect(sure.textContent).toContain("2025-01-06 までの判断で終了します");
  fireEvent.click(within(sure).getByRole("button", { name: "やめる" }));
  expect(screen.queryByRole("group", { name: "練習を終了する" })).toBeNull();
  expect(posted).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "練習を終了する" }));
  fireEvent.click(within(await screen.findByRole("group", { name: "練習を終了する" })).getByRole("button", { name: "終了する" }));
  await waitFor(() => expect(posted).toEqual([{ path: "/api/practices/p1/finish", body: { end_day: "2025-01-06", human_confirmed: true } }]));
});

it("shows the result of a finished practice again", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...base, finished: result.finished, records: [
      { kind: "decision", day: "2025-01-06", shown: [{ instrument_id: "JP_7203", rank: 1 }, { instrument_id: "JP_6758", rank: 2 }], choices: [{ instrument_id: "JP_7203", choice: "pass", reason: "高い" }] },
    ] });
    if (path === "/api/practices/p1/result") return json(result);
    if (path === "/api/practices/p1/comparison") return json(comparison);
    if (path === "/api/practices/p1/answers") return json({ ...answers, unshown: 2 });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const done = await screen.findByRole("region", { name: /^結果/ });
  expect(done.textContent).toContain("1,050,000円");
  expect(done.textContent).toContain("見送る 7203（トヨタ）「高い」");
  // A day's content folds (a long reason must not make the table many times the frame).
  expect(within(done).getByText(/見送る 7203（トヨタ）「高い」/).closest("td")).toHaveClass("wrap");
  // Beside the automatic world: both results, the difference and the day they parted.
  const versus = await screen.findByRole("region", { name: "全自動との比較" });
  expect(versus.textContent).toContain("2025-01-06 から判断が分かれ");
  expect(versus.textContent).toContain("1,020,000円");
  expect(versus.textContent).toContain("30,000円");
  // The answers: what the passed candidate would have returned.
  const checked = await screen.findByRole("region", { name: "判断の答え合わせ" });
  expect(checked.textContent).toContain("8%（2025-01-07 買い → 2025-01-20 売り）");
  expect(checked.textContent).toContain("見送った候補");
  expect(versus.textContent).toContain("候補2件のうち 1件を買い、見送り: 7203（トヨタ）（1位）「高い」");
  // The candidates not asked about are told apart from the passed ones.
  expect(done.textContent).toContain("見送る 7203（トヨタ）「高い」・未提示 1件");
  expect(checked.textContent).toContain("尋ねなかった候補（未提示）が 2件あります");
  expect(versus.textContent).toContain("、未提示 1件");
  expect(screen.queryByRole("button", { name: "練習を終了する" })).toBeNull();
  // A result without the trade totals has no such line and no such columns.
  expect(done).not.toHaveTextContent("勝率");
  expect(within(versus).queryByRole("columnheader", { name: "勝率" })).toBeNull();
});

it("shows the closed trades of a finished practice and of the automatic run", async () => {
  const totals = (closed: number, wins: number, pnl: number) => ({ closed, open: 0, wins, losses: closed - wins, pnl_sum: pnl * closed, win_pnl_sum: 0, loss_pnl_sum: 0, holding_days_sum: 10 * closed,
    average_pnl: pnl, average_win: 20_000, average_loss: -5_000, payoff_ratio: 4, average_days: 10 });
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...base, finished: result.finished, records: [] });
    if (path === "/api/practices/p1/result") return json({ ...result, summary: { ...result.summary, trades: totals(4, 3, 10_000) } });
    if (path === "/api/practices/p1/comparison") return json({ ...comparison, human: { ...comparison.human, trades: totals(4, 3, 10_000) }, auto: { ...comparison.auto, trades: totals(5, 2, -1_000) } });
    if (path === "/api/practices/p1/answers") return json({ ...answers, unshown: 0 });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const done = await screen.findByRole("region", { name: /^結果/ });
  expect(done).toHaveTextContent("取引: 閉じた 4件（勝ち 3・負け 1）・勝率 75%・平均損益 10,000円");
  const versus = await screen.findByRole("region", { name: "全自動との比較" });
  const rows = within(versus).getAllByRole("row");
  expect(rows[1]).toHaveTextContent("あなた");
  expect(rows[1]).toHaveTextContent("4件75%10,000円");
  expect(rows[2]).toHaveTextContent("全自動");
  expect(rows[2]).toHaveTextContent("5件40%-1,000円");
});

/** The practice is taken out for now (2026-12-24, user: hide the practice): its address for a new one says so and sends to the list,
 * where a practice made before still opens; the list says it too. */
it("starts no new practice by its address, and keeps the list of those made before", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url) === "/api/practices") return json({ practices: [] });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  const view = render(<Practices path="/practices/new/s1" />);
  expect(screen.getByText(/新しい練習は、いまは始められません/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "この条件で練習を始める" })).toBeNull();
  expect(screen.getByRole("link", { name: "練習の一覧へ" })).toHaveAttribute("href", "/practices");
  view.unmount();
  render(<Practices path="/practices" />);
  expect(await screen.findByText("練習はありません。")).toBeInTheDocument();
  expect(screen.getByText(/前に始めた練習は、ここから開いて続けたり結果を見たりできます/)).toBeInTheDocument();
});

it("creates a practice with one press, from the conditions already in the form", async () => {
  history.replaceState(null, "", "/practices/new/s1");
  const posted: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/strategies") return json({ strategies: [{ strategy_id: "s1", versions: [saved] }] });
    if (path === "/api/strategies/analyze") return json({ diagnostics: [], parameters: [{ name: "p", kind: "Int", default: 14 }], imports: [], outlines: {}, draft: null, entry_threshold: 0.4 });
    if (path === "/api/practices" && init?.method === "POST") { posted.push(JSON.parse(init.body as string)); return json(detail); }
    if (path === "/api/practices/p1") return json(detail);
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<PracticeCreator strategyId="s1" />);
  const start = await screen.findByRole("button", { name: "この条件で練習を始める" }) as HTMLButtonElement;
  // Nothing has to be typed: the last month of the stored days and the usual conditions are in.
  await waitFor(() => expect(screen.getByLabelText("開始日")).toHaveValue("2025-01-06"));
  expect(screen.getByLabelText("終了日")).toHaveValue("2025-01-08");
  expect(screen.getByLabelText("初期資金")).toHaveValue("1000000");
  expect(screen.getByLabelText("手数料率")).toHaveValue("0");
  expect(screen.getByLabelText("slippage")).toHaveValue("10");
  expect(screen.queryByText(/^未入力:/)).toBeNull();
  // A start day cleared by the reader is said missing (the defaults are not put back), and the button says why it does not go.
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "" } });
  expect(screen.getByText("未入力: 開始日")).toBeInTheDocument();
  expect(start.disabled).toBe(true);
  fireEvent.change(screen.getByLabelText("開始日"), { target: { value: "2025-01-06" } });
  expect(screen.queryByText(/^未入力:/)).toBeNull();
  fireEvent.click(screen.getByLabelText(/ブラインド表示/));
  expect(start.disabled).toBe(false);
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.click(start);
  await waitFor(() => expect(posted).toEqual([{
    strategy_id: "s1", parameters: { p: 14 }, from: "2025-01-06", to: "2025-01-08", initial_cash: "1000000", blind: true,
    commission_rate: 0, slippage_bps: 10, minimum_purchasable_lots: 1, target_gross_budget_jpy: 1000000, budget_follows_cash: false, max_positions: 5, human_confirmed: true,
  }]));
  await waitFor(() => expect(location.pathname).toBe("/practices/p1"));
});

it("says why no candidate came up when the whole period is decided without a question", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...base, records: [], next: { state: "complete", unmatched: [], outcomes: { INSUFFICIENT_CURRENT_CASH: 12, ENTRY_BELOW_THRESHOLD: 300, HUMAN_UNASKED: 1 } } });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const heading = await screen.findByRole("heading", { name: "期間中、買い候補が1件も出ませんでした" });
  const section = heading.closest("section")!;
  expect(section.textContent).toContain("初期資金を増やして作り直してみてください");
  expect(section.textContent).toContain("判断時の残金不足: 12件");
  expect(section.textContent).toContain("スコアが閾値未満: 300件");
  expect(section.textContent).not.toContain("練習で未提示");
});

it("goes back to answer again, answers by key, and shows on the review which buys the server's allocation drops", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/practices/p1/estimate") return estimateReply(init, 1);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, blind: false });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  expect(panel.textContent).toContain("トヨタ");
  // B buys and moves on; ← comes back to the card, which says what it was answered.
  fireEvent.keyDown(window, { key: "b" });
  expect(panel.textContent).toContain("候補 2 / 2");
  expect(panel.textContent).toContain("ソニー");
  fireEvent.keyDown(window, { key: "ArrowLeft" });
  expect(panel.textContent).toContain("候補 1 / 2");
  expect(panel.textContent).toContain("この候補は「買う」と答えています");
  // Typing in a field does not answer.
  fireEvent.keyDown(within(panel).getByLabelText(/^理由/), { key: "p" });
  expect(panel.textContent).toContain("候補 1 / 2");
  fireEvent.keyDown(window, { key: "p" });
  fireEvent.keyDown(window, { key: "b" });
  expect(panel.textContent).toContain("買う 1・見送る 1・未提示 0");
  await waitFor(() => expect(panel.textContent).toContain("ソニー ― 買う　→ 購入予定（100株）"));
  // Back to the first card from the review's list, and buy it too: one slot only, so the server drops one.
  fireEvent.click(within(panel).getByRole("button", { name: /^1位/ }));
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  fireEvent.keyDown(window, { key: "b" });
  expect(panel.textContent).toContain("買う 2・見送る 0・未提示 0");
  await waitFor(() => expect(panel.textContent).toContain("購入予定 1件 / 空き枠 1"));
  await waitFor(() => expect(panel.textContent).toContain("トヨタ ― 買う　→ 購入予定（100株）"));
  expect(panel.textContent).toContain("ソニー ― 買う　→ 外れる（保有枠の上限）");
});

const threeCandidates: PracticeQuestion = {
  ...question, free_slots: 2,
  candidates: [
    ...question.candidates,
    { instrument_id: "JP_9984", rank: 3, lot_cost: "90000", closes: [900, 910], shape: null },
  ],
};

it("goes to the confirmation once the buys fill the slots, and sends only the answered candidates", async () => {
  const posted: { path: string; body: unknown }[] = [];
  let estimates = 0;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/practices/p1/estimate") { estimates += 1; return estimateReply(init, 2); }
    if (init?.method === "POST") posted.push({ path, body: JSON.parse(init.body as string) });
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, blind: false, next: { state: "question", question: threeCandidates, unmatched: [] } });
    if (path === "/api/practices/p1/shadow") return json(shadow);
    if (path === "/api/practices/p1/decide") return json({ state: "complete", unmatched: [] });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  // Passing asks nothing of the server and moves to the next in the purchase order; no early way yet.
  fireEvent.click(within(panel).getByRole("button", { name: /^見送る/ }));
  expect(estimates).toBe(0);
  expect(panel.textContent).toContain("候補 2 / 3");
  expect(panel.textContent).toContain("購入予定 0件 / 空き枠 2");
  expect(within(panel).queryByRole("button", { name: "確認へ進む" })).toBeNull();
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  // One of two slots: the card of the third shows the count, not yet a way to stop.
  await waitFor(() => expect(estimates).toBe(1));
  await waitFor(() => expect(panel.textContent).toContain("購入予定 1件 / 空き枠 2"));
  expect(within(panel).queryByRole("button", { name: "確認へ進む" })).toBeNull();
  // Going back to buy the first too fills the slots; the next card then offers to confirm.
  fireEvent.keyDown(window, { key: "ArrowLeft" });
  fireEvent.keyDown(window, { key: "ArrowLeft" });
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  await waitFor(() => expect(estimates).toBe(2));
  expect(panel.textContent).toContain("候補 3 / 3");
  fireEvent.click(await within(panel).findByRole("button", { name: "確認へ進む" }));
  // The third candidate was not answered: it is 未提示, not a pass, and the day can be confirmed.
  expect(panel.textContent).toContain("買う 2・見送る 0・未提示 1");
  expect(panel.textContent).toContain("3位　9984 ― 未提示");
  expect(panel.textContent).toContain("未提示の候補は、尋ねなかった候補として記録します（見送りには数えません）");
  fireEvent.click(within(panel).getByRole("button", { name: "この日を確定" }));
  await waitFor(() => expect(posted.map(p => p.path)).toEqual(["/api/practices/p1/decide"]));
  expect(posted[0].body).toEqual({
    day: "2025-01-07", human_confirmed: true,
    answered: 2, buys: ["JP_7203", "JP_6758"],
  });
});

it("does not offer to confirm early while the buys do not fill the slots", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/practices/p1/estimate") return estimateReply(init, 2);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, blind: false, next: { state: "question", question: threeCandidates, unmatched: [] } });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  fireEvent.click(within(panel).getByRole("button", { name: /^買う/ }));
  await waitFor(() => expect(panel.textContent).toContain("購入予定 1件 / 空き枠 2"));
  expect(within(panel).queryByRole("button", { name: "確認へ進む" })).toBeNull();
  // Passing the rest answers every candidate, and then the confirmation is open: the slots do not have to be full.
  fireEvent.keyDown(window, { key: "p" });
  fireEvent.keyDown(window, { key: "p" });
  expect(panel.textContent).toContain("買う 1・見送る 2・未提示 0");
  expect((within(panel).getByRole("button", { name: "この日を確定" }) as HTMLButtonElement).disabled).toBe(false);
});

it("asks what a run of buys becomes once, after they settle", async () => {
  const asked: string[][] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/practices/p1/estimate") { asked.push((JSON.parse(init?.body as string) as { buys: string[] }).buys); return estimateReply(init, 2); }
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, blind: false, next: { state: "question", question: threeCandidates, unmatched: [] } });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  // Three buys in a row: the first two are not asked about (each ask runs the Preview to the day on the server).
  fireEvent.keyDown(window, { key: "b" });
  fireEvent.keyDown(window, { key: "b" });
  fireEvent.keyDown(window, { key: "b" });
  await waitFor(() => expect(panel.textContent).toContain("購入予定 2件 / 空き枠 2"));
  expect(asked).toHaveLength(1);
  expect(asked[0]).toHaveLength(3);
});

it("draws the candidate as candles when the question has bars", async () => {
  const withBars: PracticeQuestion = { ...question, candidates: question.candidates.map(c => ({ ...c, bars: [[2500, 2600, 2480, 2550], null] as [number, number, number, number][] | null })) as PracticeQuestion["candidates"] };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, next: { state: "question", question: withBars, unmatched: [] } });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  const { container } = render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  expect(container.querySelectorAll(".strategy-candles > g")).toHaveLength(1);
  fireEvent.click(within(panel).getByRole("button", { name: /^表示（自動/ }));
  expect(within(panel).getByRole("radio", { name: /^自動/ })).toBeChecked();
  // No volume in this question: no volume chart either.
  expect(screen.queryByRole("img", { name: /^出来高/ })).toBeNull();
});

it("draws the volume in shares under the candles, apart from the days without one", async () => {
  const withVolume: PracticeQuestion = { ...question, candidates: question.candidates.map(c => ({
    ...c, bars: [[2500, 2600, 2480, 2550], [2550, 2600, 2500, 2520]] as [number, number, number, number][], volumes: [12_000, null],
  })) as PracticeQuestion["candidates"] };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } });
    if (path === "/api/practices/p1") return json({ ...detail, next: { state: "question", question: withVolume, unmatched: [] } });
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  const { container } = render(<Practices path="/practices/p1" />);
  const panel = await screen.findByRole("region", { name: "2025-01-07 の判断" });
  fireEvent.click(within(panel).getByRole("button", { name: /^候補を見る/ }));
  // The unit is stated; the day without a volume has no bar (not a 0), the other one has.
  expect(screen.getByRole("img", { name: /^出来高（株、分割調整済み/ })).toBeInTheDocument();
  expect(panel.textContent).toContain("出来高（株）");
  const bars = container.querySelector("path.strategy-bars")!.getAttribute("d")!;
  expect(bars.match(/M/g)).toHaveLength(1);
});
