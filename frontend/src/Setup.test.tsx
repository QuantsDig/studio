import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Setup from "./Setup";
import type { Snapshot, Task } from "./api";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function task(fields: Partial<Task>): Task {
  return {
    id: 1, source: "jquants", from: "2024-01-04", to: "2024-01-05", state: "QUEUED", origin: "CONFIRM",
    progress: { done: 0, total: 0 }, cancel_requested: false, queued_at: "2024-01-05T10:00:00Z", ...fields,
  };
}

function snapshot(): Snapshot {
  return {
    demo: false,
    jquants: {
      credential: "CONFIGURED", rate_limit_per_minute: 5, rate_limit_error: null,
      connection: { ok: true, start: "2024-01-01", end: "2024-01-05", checked_at: "2024-01-05T10:00:00Z" },
      daily: { enabled: false }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage: null,
    },
    boj: { connection: null, coverage: null },
    settings: null,
    tasks: [],
  };
}

type Call = { method: string; url: string; body?: unknown };

/** A stand-in Service: answers from `remote`, records every call. */
function serve(remote: Snapshot, answers: Record<string, (body: unknown) => [number, unknown]> = {}) {
  const calls: Call[] = [];
  const fetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    const answer = answers[`${method} ${url}`];
    const [status, value] = answer ? answer(body) : method === "GET" ? [200, remote] : [404, { error: { code: "NOT_FOUND", message: "no such API" } }];
    return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  });
  vi.stubGlobal("fetch", fetch);
  return calls;
}

// The data-check is a read asked with POST (its body is a script), not a write.
const writes = (calls: Call[]) => calls.filter(c => c.method !== "GET" && c.url !== "/api/strategies/data-check");

it("shows coverage, task state and daily fetch per target, and Settings as unset until saved", async () => {
  const remote = snapshot();
  remote.jquants.coverage = { first: "2024-01-04", last: "2024-01-05", instruments: 4321, fetched_at: "2024-01-05T10:30:00Z" };
  remote.jquants.daily = { enabled: true, start: "2024-01-04" };
  remote.tasks = [task({ id: 2, state: "RUNNING", progress: { done: 3, total: 10 } }), task({ id: 1, state: "COMPLETED" })];
  serve(remote);
  render(<Setup />);
  const row = (await screen.findByRole("rowheader", { name: "日本株" })).closest("tr")!;
  expect(within(row).getByText("4,321銘柄")).toBeInTheDocument();
  expect(within(row).getByText(/2024-01-04/)).toBeInTheDocument();
  expect(within(row).getByText("取得中")).toBeInTheDocument();
  expect(within(row).getByText("最後に取得を終えた日時: 2024/1/5 19:30:00")).toBeInTheDocument();
  expect(within(row).getByText("日次取得: 有効（毎日19:00 JST）")).toBeInTheDocument();
  const bar = within(row).getByRole("progressbar", { name: "日本株の取得進捗" });
  expect(bar).toHaveAttribute("value", "3");
  expect(bar).toHaveAttribute("max", "10");
  const fx = screen.getByRole("rowheader", { name: "USD/JPY" }).closest("tr")!;
  expect(within(fx).getByText("未取得")).toBeInTheDocument();
  expect(within(fx).getByText("APIキー不要")).toBeInTheDocument();
  // The budget says what it is for, and that it is not the Preview's initial cash.
  expect(screen.getByLabelText("基本条件")).toHaveTextContent("予算（買付対象の条件） 未設定");
  expect(screen.getByLabelText("基本条件")).toHaveTextContent("Strategyの試算で売買に使う初期資金とは別の値");
  // Screens QRP does not have are not offered.
  expect(screen.queryByText(/削除|Raw|Research|Warmup/)).not.toBeInTheDocument();
});

it("has no key of a screen's AI (taken out 2026-12-19): the AI is joined from the AI's own app through MCP", async () => {
  serve(snapshot());
  render(<Setup />);
  await screen.findByRole("region", { name: "基本条件" });
  expect(screen.queryByRole("region", { name: "画面のAI" })).toBeNull();
  expect(screen.getByRole("region", { name: "AIにつなぐ" })).toBeInTheDocument();
});

it("is named 'データ設定' and has a table of contents that points to the parts of the page", async () => {
  serve(snapshot());
  render(<Setup />);
  const toc = await screen.findByRole("navigation", { name: "この画面の目次" });
  expect(screen.getByRole("heading", { level: 1, name: "データ設定" })).toBeInTheDocument();
  expect(within(toc).getAllByRole("link").map(a => [a.textContent, a.getAttribute("href")])).toEqual([
    ["基本条件", "#setup-basics"], ["取得済みデータ", "#setup-data"], ["為替の対象ペア", "#setup-fx-follow"], ["遅れの計測", "#setup-fx-ticks"], ["通知", "#setup-notify"], ["プロバイダー", "#setup-providers"], ["AI接続", "#setup-ai"], ["更新", "#setup-update"], ["利用条件", "#setup-legal"],
  ]);
  for (const a of within(toc).getAllByRole("link")) expect(document.getElementById(a.getAttribute("href")!.slice(1))).not.toBeNull();
  expect(screen.queryByRole("region", { name: "暗号資産の市場の取引履歴" })).toBeNull();
});

/** The 12/20 build keeps crypto shut (the user 2026-12-16): its part and its link show only where the /crypto menu does (unlocks.ts). */
it("shows the crypto part and its link only when crypto data is open, as the menu does", async () => {
  const { setDataKinds } = await import("./unlocks");
  setDataKinds({ fx: true, accounts: true, jp: true, crypto: true });
  try {
    serve(snapshot());
    render(<Setup />);
    const toc = await screen.findByRole("navigation", { name: "この画面の目次" });
    expect(within(toc).getByRole("link", { name: "暗号資産の市場の取引履歴" })).toHaveAttribute("href", "#setup-crypto-ticks");
    expect(within(toc).getByRole("link", { name: "暗号資産の対象銘柄" })).toHaveAttribute("href", "#setup-crypto-follow");
    expect(document.getElementById("setup-crypto-follow")).not.toBeNull();
    expect(document.getElementById("setup-crypto-ticks")).not.toBeNull();
  } finally {
    setDataKinds({ fx: true, accounts: true, jp: true, crypto: false });
  }
});

it("shows the part of the page named by the address's fragment once it has loaded", async () => {
  serve(snapshot());
  const scrolled: string[] = [];
  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this.id); };
  history.replaceState(null, "", "/setup#setup-providers");
  try {
    render(<Setup />);
    await screen.findByRole("navigation", { name: "この画面の目次" });
    await waitFor(() => expect(scrolled).toEqual(["setup-providers"]));
  } finally {
    Element.prototype.scrollIntoView = original;
    history.replaceState(null, "", "/");
  }
});

it("keeps an unknown total indeterminate", async () => {
  const remote = snapshot();
  remote.tasks = [task({ state: "RUNNING" })];
  serve(remote);
  render(<Setup />);
  const bar = await screen.findByRole("progressbar", { name: "日本株の取得進捗" });
  expect(bar).not.toHaveAttribute("value");
  expect(screen.getByText("進捗を確認中")).toBeInTheDocument();
});

it("shows a J-Quants 429 wait while it lasts, in the table and in the task list", async () => {
  const remote = snapshot();
  remote.tasks = [task({ id: 2, state: "RUNNING", progress: { done: 3, total: 10, rate_limit_wait: { retry: 1, retries: 3, seconds: 60 } } })];
  serve(remote);
  render(<Setup />);
  const row = (await screen.findByRole("rowheader", { name: "日本株" })).closest("tr")!;
  const note = "J-Quantsの回数制限で60秒待っています（再試行 1/3）";
  expect(within(row).getByRole("status")).toHaveTextContent(note);
  expect(within(row).getByRole("progressbar", { name: "日本株の取得進捗" })).toHaveAttribute("value", "3");
  fireEvent.click(screen.getByRole("button", { name: "設定（日本株）" }));
  expect(within(screen.getByRole("list", { name: "日本株の取得task" })).getByText(note)).toBeInTheDocument();
  // The next poll after the request was sent again no longer says it waits.
  remote.tasks = [task({ id: 2, state: "RUNNING", progress: { done: 4, total: 10 } })];
  await waitFor(() => expect(screen.queryByText(note)).not.toBeInTheDocument(), { timeout: 3000 });
});

it("saves Settings only on submit and shows the saved values", async () => {
  const remote = snapshot();
  const calls = serve(remote, {
    "PUT /api/setup/settings": body => {
      remote.settings = body as Snapshot["settings"];
      return [200, { settings: body }];
    },
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "変更" }));
  fireEvent.change(screen.getByLabelText("予算（円）"), { target: { value: "3000000" } });
  fireEvent.click(screen.getByRole("button", { name: "キャンセル" }));
  expect(writes(calls)).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "変更" }));
  expect(screen.getByLabelText("予算（円）")).toHaveValue(null);
  fireEvent.change(screen.getByLabelText("予算（円）"), { target: { value: "3000000" } });
  fireEvent.change(screen.getByLabelText("最低単元数（買付対象の条件）"), { target: { value: "2" } });
  // One name for the setting on every screen (round 9): not 母集団判定.
  expect(screen.getByText(/予算と最低単元数は買付対象の条件です/)).toBeInTheDocument();
  expect(document.body.textContent).not.toMatch(/候補判定|候補資格|母集団判定/);
  fireEvent.click(screen.getByRole("button", { name: "設定を保存" }));
  expect(await screen.findByText("基本条件を保存しました。")).toBeInTheDocument();
  expect(writes(calls)).toEqual([{ method: "PUT", url: "/api/setup/settings", body: { target_gross_budget_jpy: 3000000, minimum_purchasable_lots: 2, withholding_tax: true, budget_follows_cash: true } }]);
  expect(screen.getByText("¥3,000,000")).toBeInTheDocument();
  expect(screen.getByText("Strategyの現金に追従")).toBeInTheDocument();
});

it("saves a key without showing it again and does not fetch", async () => {
  const remote = snapshot();
  remote.jquants.credential = "MISSING";
  remote.jquants.connection = null;
  const calls = serve(remote, {
    "PUT /api/setup/credentials/jquants": () => {
      remote.jquants.credential = "CONFIGURED";
      return [200, { credential: "CONFIGURED" }];
    },
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByRole("button", { name: "接続・取得可能期間を確認" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("APIキー"), { target: { value: "test-only-key" } });
  fireEvent.click(screen.getByRole("button", { name: "APIキーを保存" }));
  expect(await screen.findByText("APIキーを保存しました。データ取得は開始していません。")).toBeInTheDocument();
  expect(screen.getByLabelText("APIキー")).toHaveValue("");
  expect(screen.getByText("APIキー設定済み。保存したキーは表示しません。")).toBeInTheDocument();
  expect(screen.queryByDisplayValue("test-only-key")).not.toBeInTheDocument();
  expect(writes(calls).map(c => c.url)).toEqual(["/api/setup/credentials/jquants"]);
  expect(screen.getByRole("button", { name: "取得計画を確認" })).toBeDisabled();
});

/** Windows の確認 行16 (2026-12-13): with data copied from another machine the fetch stopped at DATA_KEY_MISSING. The fetch now moves that
 *  data aside; the person is told before the confirmation, and where it went after it. */
it("says before the confirmation that data this machine cannot open is moved aside, and where it went", async () => {
  const remote = { ...snapshot(), data_key_missing: true };
  serve(remote, {
    "POST /api/setup/plans": body => [200, { plan_id: "plan-1", target: "ALL_INSTRUMENTS", estimate: null, ...(body as object) }],
    "POST /api/setup/plans/plan-1/confirm": () => [202, { task: task({ id: 8 }), set_aside: "data-plane.unreadable-20261213T000000Z" }],
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  fireEvent.click(screen.getByRole("button", { name: "取得計画を確認" }));
  const plan = await screen.findByRole("group", { name: "取得計画の確認" });
  expect(within(plan).getByRole("note")).toHaveTextContent("消さずに別の名前のフォルダ");
  fireEvent.click(within(plan).getByRole("button", { name: "この内容で取得を開始" }));
  expect(await screen.findByText(/取得 #8 を登録しました.*開けなかったデータは data-plane\.unreadable-20261213T000000Z へよけました（消していません）。/)).toBeInTheDocument();
});

it("plans, confirms with human_confirmed and reports the queued task, not success", async () => {
  const remote = snapshot();
  const calls = serve(remote, {
    "POST /api/setup/plans": body => [200, { plan_id: "plan-1", target: "ALL_INSTRUMENTS", estimate: { requests: 601, per_minute: 5, minutes: 121 }, ...(body as object) }],
    "POST /api/setup/plans/plan-1/confirm": () => {
      const queued = task({ id: 7 });
      remote.tasks = [queued];
      return [202, { task: queued }];
    },
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByLabelText("取得開始日")).toHaveValue("2024-01-01");
  expect(screen.getByLabelText("取得終了日")).toHaveValue("2024-01-05");
  // The order of the work, with what is done and where the user is (words, not colour).
  const steps = screen.getByRole("list", { name: "取得の手順" });
  expect(within(steps).getAllByRole("listitem").map(li => li.textContent)).toEqual([
    "APIキーを保存する（済）", "接続と取得できる期間を確認する（済）", "取得する期間を選び、取得計画を確認する（今ここ）", "この内容で取得を開始する"]);
  expect(within(steps).getByText(/取得する期間を選び/).closest("li")).toHaveAttribute("aria-current", "step");
  fireEvent.change(screen.getByLabelText("取得開始日"), { target: { value: "2024-01-04" } });
  fireEvent.click(screen.getByLabelText(/日次取得を有効にする/));
  fireEvent.click(screen.getByRole("button", { name: "取得計画を確認" }));
  const plan = await screen.findByRole("group", { name: "取得計画の確認" });
  expect(plan).toHaveTextContent("J-Quants · 全銘柄 · 2024-01-04 〜 2024-01-05");
  expect(plan).toHaveTextContent("日次取得: 有効（毎日19:00 JST）");
  expect(plan).toHaveTextContent("目安: 最大601要求・上限5/分で約2時間1分");
  expect(within(plan).queryByRole("note")).toBeNull();
  // Nothing is queued before the Confirm.
  expect(writes(calls).map(c => c.url)).toEqual(["/api/setup/plans"]);
  fireEvent.click(within(plan).getByRole("button", { name: "この内容で取得を開始" }));
  expect(await screen.findByText("取得 #7 を登録しました（待機中）。取得の完了は進捗で確認してください。")).toBeInTheDocument();
  expect(writes(calls)).toEqual([
    { method: "POST", url: "/api/setup/plans", body: { source: "jquants", from: "2024-01-04", to: "2024-01-05", daily: true } },
    { method: "POST", url: "/api/setup/plans/plan-1/confirm", body: { human_confirmed: true } },
  ]);
  expect(screen.queryByRole("group", { name: "取得計画の確認" })).not.toBeInTheDocument();
  expect(within(screen.getByRole("list", { name: "日本株の取得task" })).getByText("#7 待機中")).toBeInTheDocument();
});

it("forgets a plan when its inputs change", async () => {
  const calls = serve(snapshot(), {
    "POST /api/setup/plans": body => [200, { plan_id: "plan-1", target: "ALL_INSTRUMENTS", ...(body as object) }],
    "PUT /api/setup/jquants/rate-limit": body => [200, { rate_limit_per_minute: (body as { per_minute: number }).per_minute }],
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  fireEvent.click(screen.getByRole("button", { name: "取得計画を確認" }));
  await screen.findByRole("group", { name: "取得計画の確認" });
  fireEvent.change(screen.getByLabelText("取得終了日"), { target: { value: "2024-01-04" } });
  expect(screen.queryByRole("group", { name: "取得計画の確認" })).not.toBeInTheDocument();
  expect(calls.some(c => c.url.endsWith("/confirm"))).toBe(false);
  // A new request limit makes the plan's time estimate stale.
  fireEvent.click(screen.getByRole("button", { name: "取得計画を確認" }));
  await screen.findByRole("group", { name: "取得計画の確認" });
  fireEvent.change(screen.getByLabelText("1分あたりの要求数の上限"), { target: { value: "60" } });
  fireEvent.click(screen.getByRole("button", { name: "上限を保存" }));
  await waitFor(() => expect(screen.queryByRole("group", { name: "取得計画の確認" })).not.toBeInTheDocument());
});

it("shows a failed check and a refused plan as errors", async () => {
  const remote = snapshot();
  remote.jquants.connection = { ok: false, error: "JQUANTS_HTTP_401", checked_at: "2024-01-05T10:00:00Z" };
  serve(remote);
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByRole("alert")).toHaveTextContent("接続できません: JQUANTS_HTTP_401 — APIキーが正しくない可能性があります");
  expect(screen.getByRole("button", { name: "取得計画を確認" })).toBeDisabled();
});

it("cancels an active task, resumes a failed one, and disables the daily fetch", async () => {
  const remote = snapshot();
  remote.jquants.daily = { enabled: true, start: "2024-01-04", last_run: { day: "2024-01-05", at: "2024-01-05T10:00:00Z", outcome: "JQUANTS_HTTP_401" } };
  remote.tasks = [task({ id: 2, state: "RUNNING", progress: { done: 1, total: 2 } }), task({ id: 1, state: "FAILED", reason: "INTERRUPTED" })];
  const calls = serve(remote, {
    "POST /api/setup/tasks/2/cancel": () => [200, { task: task({ id: 2, state: "RUNNING", cancel_requested: true }) }],
    "POST /api/setup/tasks/1/resume": () => [202, { task: task({ id: 3 }) }],
    "PUT /api/setup/jquants/daily": () => [200, { daily: { enabled: false } }],
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  const list = screen.getByRole("list", { name: "日本株の取得task" });
  expect(within(list).getByText("#1 中断（INTERRUPTED）")).toBeInTheDocument();
  expect(within(list).getByText(/取得済みの日はありません。再開すると 2024-01-04 から取得します。/)).toBeInTheDocument();
  expect(within(list).getByRole("progressbar", { name: "#2の進捗" })).toHaveAttribute("value", "1");
  expect(screen.getByText("前回: 2024-01-05 · 失敗: JQUANTS_HTTP_401")).toBeInTheDocument();
  expect(within(list).queryByRole("button", { name: "再開（#2）" })).not.toBeInTheDocument();
  fireEvent.click(within(list).getByRole("button", { name: "中断（#2）" }));
  expect(await screen.findByText("task #2 の中断を要求しました。")).toBeInTheDocument();
  fireEvent.click(within(list).getByRole("button", { name: "再開（#1）" }));
  expect(await screen.findByText("task #3 で再開しました（待機中）。")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "日次取得を無効にする" }));
  expect(await screen.findByText("日次取得を無効にしました。")).toBeInTheDocument();
  expect(writes(calls).map(c => `${c.method} ${c.url}`)).toEqual([
    "POST /api/setup/tasks/2/cancel",
    "POST /api/setup/tasks/1/resume",
    "PUT /api/setup/jquants/daily",
  ]);
});

it("plans and confirms the USD/JPY rate without a key or a daily fetch", async () => {
  const remote = snapshot();
  remote.boj = { connection: { ok: true, latest: "2024-01-05", checked_at: "2024-01-05T10:00:00Z" }, coverage: null };
  const calls = serve(remote, {
    "POST /api/setup/plans": body => [200, { plan_id: "plan-2", target: "USDJPY", ...(body as object) }],
    "POST /api/setup/plans/plan-2/confirm": () => [202, { task: task({ id: 4, source: "boj" }) }],
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（USD/JPY）" }));
  expect(screen.queryByLabelText(/APIキー/)).not.toBeInTheDocument();
  expect(screen.getByText("接続できました。値のある最新の日: 2024-01-05 · 確認 2024/1/5 19:00:00")).toBeInTheDocument();
  expect(screen.getByLabelText("取得終了日")).toHaveValue("2024-01-05");
  fireEvent.click(screen.getByRole("button", { name: "USD/JPYの取得計画を確認" }));
  const plan = await screen.findByRole("group", { name: "USD/JPY取得計画の確認" });
  expect(plan).toHaveTextContent("日本銀行 · USD/JPY · 1998-01-05 〜 2024-01-05");
  fireEvent.click(within(plan).getByRole("button", { name: "USD/JPYの取得を開始" }));
  expect(await screen.findByText(/取得 #4 を登録しました（待機中）/)).toBeInTheDocument();
  expect(writes(calls)[0].body).toEqual({ source: "boj", from: "1998-01-05", to: "2024-01-05", daily: false });
});

it("shows that the USD/JPY rate follows the daily fetch, with its part of the last run", async () => {
  const remote = snapshot();
  remote.jquants.daily = { enabled: true, start: "2024-01-04",
    last_run: { day: "2024-01-12", at: "2024-01-12T10:00:00Z", outcome: "UP_TO_DATE", boj: { outcome: "QUEUED", task: 7 } } };
  remote.boj = { connection: null, coverage: { first: "2023-12-04", last: "2024-01-03", fetched_at: "2024-01-05T10:30:00Z" } };
  serve(remote);
  render(<Setup />);
  const fx = (await screen.findByRole("rowheader", { name: "USD/JPY" })).closest("tr")!;
  expect(within(fx).getByText("日次取得: 有効（日本株の日次取得と一緒）")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "設定（USD/JPY）" }));
  expect(screen.getByText("前回: 2024-01-12 · task #7 を登録")).toBeInTheDocument();
});

it("shows a day that is not published yet as waiting, and the state of the daily compute", async () => {
  const remote = snapshot();
  remote.jquants.daily = { enabled: true, start: "2024-01-04",
    last_run: { day: "2024-01-12", at: "2024-01-12T10:00:00Z", outcome: "NOT_PUBLISHED", retry_at: 1_705_057_800 },
    compute: { day: "2024-01-11", at: "2024-01-11T16:00:00Z", outcome: "DERIVED_FAILED", attempts: 1, retry_at: 1_705_057_800 } };
  serve(remote);
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByText("前回: 2024-01-12 · 当日分の公開待ち（次の確認 20:10）")).toBeInTheDocument();
  expect(screen.getByText(/計算（派生store・運用）: 取得の翌日の1:00 JST以降に1回。前回: 2024-01-11 の分は派生storeが失敗（1回目、.*）。次の再試行 20:10。/)).toBeInTheDocument();
});

it("says the daily compute has not run yet and that it is done", async () => {
  const remote = snapshot();
  remote.jquants.daily = { enabled: true, start: "2024-01-04" };
  serve(remote);
  const { unmount } = render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByText(/取得の翌日の1:00 JST以降に1回。まだ実行していません。/)).toBeInTheDocument();
  unmount();
  remote.jquants.daily = { enabled: true, start: "2024-01-04", compute: { day: "2024-01-11", at: "2024-01-11T16:00:00Z", outcome: "DONE", attempts: 1 } };
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  expect(screen.getByText(/前回: 2024-01-11 の分まで完了（.*）。/)).toBeInTheDocument();
});

it("polls the state and keeps showing the last one when the Service stops answering", async () => {
  vi.useFakeTimers();
  const remote = snapshot();
  remote.tasks = [task({ state: "QUEUED" })];
  let down = false;
  vi.stubGlobal("fetch", vi.fn(async () => down
    ? Promise.reject(new TypeError("Failed to fetch"))
    : new Response(JSON.stringify(remote), { headers: { "content-type": "application/json" } })));
  render(<Setup />);
  await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  expect(screen.getByText("待機中")).toBeInTheDocument();
  remote.tasks = [task({ state: "COMPLETED" })];
  await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
  expect(screen.getByText("完了")).toBeInTheDocument();
  down = true;
  await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
  expect(screen.getByRole("alert")).toHaveTextContent("状態を更新できません。最後に読めた状態を表示しています。");
  expect(screen.getByText("完了")).toBeInTheDocument();
});

it("explains a failed task in Japanese with what 再開 will fetch", async () => {
  const remote = snapshot();
  remote.tasks = [task({ id: 4, state: "FAILED", reason: "JQUANTS_HTTP_500", from: "2024-07-01", to: "2025-09-15", completed_through: "2024-12-30" })];
  serve(remote, {});
  render(<Setup />);
  expect(await screen.findByText("失敗: 取得元のサーバが応答できませんでした（JQUANTS_HTTP_500）")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "設定（日本株）" }));
  const list = screen.getByRole("list", { name: "日本株の取得task" });
  expect(within(list).getByText(/時間をおいて再開してください。2024-12-30 まで取得済みです。再開すると翌日から 2025-09-15 までを取得します。/)).toBeInTheDocument();
});

it("says when a failed daily task is retried automatically", async () => {
  const remote = snapshot();
  remote.tasks = [task({ id: 5, state: "FAILED", reason: "JQUANTS_HTTP_503", origin: "DAILY", attempt: 1, retry_at: "2024-07-01T10:30:00Z" })];
  serve(remote, {});
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  const list = screen.getByRole("list", { name: "日本株の取得task" });
  expect(within(list).getByText(/自動で再試行します: .*（2回目）/)).toBeInTheDocument();
});

it("says what a narrowed task fetched and why a hole stopped one, without 再開", async () => {
  const remote = snapshot();
  remote.tasks = [
    task({ id: 6, state: "FAILED", reason: "JQUANTS_PERIOD_GAP", from: "2024-01-05", to: "2024-01-10",
      progress: { done: 0, total: 0, narrowed: { from: "2024-01-09", to: "2024-01-10", gap: { from: "2024-01-05", to: "2024-01-08" } } } }),
    task({ id: 5, state: "COMPLETED", from: "2024-01-04", to: "2024-01-06",
      progress: { done: 1, total: 1, narrowed: { from: "2024-01-05", to: "2024-01-06" } } }),
  ];
  serve(remote, {});
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定（日本株）" }));
  const list = screen.getByRole("list", { name: "日本株の取得task" });
  expect(within(list).getByText("2024-01-04 〜 2024-01-06 のうち、契約の期間外の日は取れないため 2024-01-05 〜 2024-01-06 を取得しました。")).toBeInTheDocument();
  expect(within(list).getByText(/2024-01-05 〜 2024-01-08（平日）は契約の期間外で取れないため、取得せずに止めました。/)).toBeInTheDocument();
  expect(within(list).getByText(/失敗: 取得済みの日の後に、契約の期間外で取れない日が挟まります（JQUANTS_PERIOD_GAP）/)).toBeInTheDocument();
  expect(within(list).queryByRole("button", { name: "再開（#6）" })).not.toBeInTheDocument();
});

it("saves the LINE destination without showing the token again, and sends a test only once it is set", async () => {
  const remote = snapshot();
  let line = "MISSING";
  const calls = serve(remote, {
    "GET /api/notify": () => [200, { line, mail: "MISSING" }],
    "PUT /api/notify/line": () => { line = "CONFIGURED"; return [200, { line, mail: "MISSING" }]; },
    "POST /api/notify/test": () => [200, { outcome: "SENT" }],
  });
  render(<Setup />);
  const section = await screen.findByRole("region", { name: "通知" });
  await waitFor(() => expect(section.textContent).toContain("LINE 未設定・メール 未設定"));
  fireEvent.click(within(section).getByRole("button", { name: "設定" }));
  const form = await screen.findByRole("form", { name: "LINEの設定" });
  await waitFor(() => expect(within(form).getByRole("heading").textContent).toBe("LINE（未設定）"));
  expect(within(form).getByRole("button", { name: "テスト送信（LINE）" })).toBeDisabled();
  fireEvent.change(within(form).getByLabelText("チャネルアクセストークン"), { target: { value: " secret-token " } });
  fireEvent.change(within(form).getByLabelText("送り先のユーザーID"), { target: { value: "U123" } });
  fireEvent.click(within(form).getByRole("button", { name: "LINEを保存" }));
  expect(await screen.findByText("LINEの送り先を保存しました。")).toBeInTheDocument();
  expect(within(form).getByLabelText("チャネルアクセストークン")).toHaveValue("");
  expect(document.body.textContent).not.toContain("secret-token");
  fireEvent.click(within(form).getByRole("button", { name: "テスト送信（LINE）" }));
  expect(await screen.findByText(/テスト送信しました/)).toBeInTheDocument();
  expect(writes(calls)).toEqual([
    { method: "PUT", url: "/api/notify/line", body: { channel_access_token: "secret-token", to: "U123" } },
    { method: "POST", url: "/api/notify/test", body: { channel: "line" } },
  ]);
  await waitFor(() => expect(section.textContent).toContain("LINE 設定済み"));
});

it("shows the newest evening report as it was kept, with each channel's outcome, and only reads", async () => {
  const calls = serve(snapshot(), {
    "GET /api/notify": () => [200, { line: "CONFIGURED", mail: "MISSING" }],
    "GET /api/reports/latest": () => [200, { report: { day: "2026-11-17", created_at: "2026-11-17T16:30:00Z", text: "QRP 2026-11-17(火)\n1位 o1", sent: { line: "SENT", mail: "NOT_CONFIGURED" } } }],
  });
  render(<Setup />);
  const section = await screen.findByRole("region", { name: "通知" });
  fireEvent.click(within(section).getByRole("button", { name: "最新のレポートを見る" }));
  const dialog = await screen.findByRole("dialog", { name: "最新のレポート" });
  expect(await within(dialog).findByText(/2026-11-17 の分/)).toHaveTextContent("LINE 送信済み・メール 未設定");
  expect(within(dialog).getByLabelText("レポートの本文")).toHaveTextContent("1位 o1");
  expect(writes(calls)).toEqual([]);
});

it("says there is no report yet, and that a kept report has not been sent", async () => {
  serve(snapshot(), { "GET /api/notify": () => [200, { line: "MISSING", mail: "MISSING" }], "GET /api/reports/latest": () => [200, { report: null }] });
  const first = render(<Setup />);
  fireEvent.click(within(await screen.findByRole("region", { name: "通知" })).getByRole("button", { name: "最新のレポートを見る" }));
  expect(await screen.findByText(/まだレポートがありません/)).toBeInTheDocument();
  first.unmount();
  serve(snapshot(), { "GET /api/notify": () => [200, { line: "MISSING", mail: "MISSING" }], "GET /api/reports/latest": () => [200, { report: { day: "2026-11-17", created_at: "2026-11-17T16:30:00Z", text: "本文", sent: {} } }] });
  render(<Setup />);
  fireEvent.click(within(await screen.findByRole("region", { name: "通知" })).getByRole("button", { name: "最新のレポートを見る" }));
  expect(await screen.findByText(/送信の記録はまだありません/)).toBeInTheDocument();
});

it("shows the MCP registration of this home to copy, as JSON and TOML", async () => {
  const written: string[] = [];
  vi.stubGlobal("navigator", { clipboard: { writeText: async (text: string) => { written.push(text); } } });
  serve(snapshot(), {
    "GET /api/mcp": () => [200, {
      command: "/bin/sh", args: ["-c", "exec \"$QUANTSDIG_HOME/releases/$(cat \"$QUANTSDIG_HOME/current\")/quantsdig\" mcp --read-only"],
      env: { QUANTSDIG_HOME: "/Users/u/.qrp-rs" }, stable: true,
    }],
  });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "設定を見る" }));
  expect(await screen.findByText("/Users/u/.qrp-rs")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "コピー（Codex・ChatGPTのデスクトップアプリ（TOML））" }));
  await waitFor(() => expect(written).toHaveLength(1));
  expect(written[0]).toBe(
    '[mcp_servers.quantsdig]\ncommand = "/bin/sh"\nargs = ["-c", "exec \\"$QUANTSDIG_HOME/releases/$(cat \\"$QUANTSDIG_HOME/current\\")/quantsdig\\" mcp --read-only"]\nenv = { QUANTSDIG_HOME = "/Users/u/.qrp-rs" }\n',
  );
  fireEvent.click(screen.getByRole("button", { name: "コピー（Claude Desktop など（JSON））" }));
  await waitFor(() => expect(written).toHaveLength(2));
  expect(JSON.parse(written[1]).mcpServers.quantsdig.env).toEqual({ QUANTSDIG_HOME: "/Users/u/.qrp-rs" });
  // Copying again after an update is not asked of a command that follows `current`.
  expect(screen.queryByText(/コピーし直してください/)).toBeNull();
});

it("offers the switch out of the demo when fetched days wait and no fetch runs, and the way out with nothing fetched", async () => {
  const remote = snapshot();
  remote.demo = true;
  serve(remote);
  const { unmount } = render(<Setup />);
  const section = await screen.findByRole("region", { name: "合成データ" });
  expect(section).toHaveTextContent("日本株」の「設定」から取得");
  expect(within(section).queryByRole("button", { name: "今ある分で実データに切り替える" })).not.toBeInTheDocument();
  unmount();

  // With nothing fetched the demo is left as it is (runtime.md 1.6): the screens that need data stay out of the menu.
  const leaving = serve(remote, { "POST /api/setup/demo/finish": () => [200, { demo: false }] });
  const first = render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "合成データを外す" }));
  expect(screen.getByRole("dialog")).toHaveTextContent("合成データには戻せません");
  expect(writes(leaving)).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "外す" }));
  await waitFor(() => expect(writes(leaving)).toEqual([{ method: "POST", url: "/api/setup/demo/finish", body: { human_confirmed: true } }]));
  first.unmount();

  remote.jquants.coverage = { first: "2024-01-04", last: "2024-01-05", instruments: 4321, fetched_at: null };
  remote.tasks = [task({ id: 2, state: "RUNNING", progress: { done: 3, total: 10 } })];
  serve(remote);
  const second = render(<Setup />);
  expect(await screen.findByRole("region", { name: "合成データ" })).toHaveTextContent("取得が動いています");
  expect(screen.queryByRole("button", { name: "今ある分で実データに切り替える" })).not.toBeInTheDocument();
  second.unmount();

  remote.tasks = [task({ id: 2, state: "FAILED", reason: "JQUANTS_HTTP_500" })];
  const calls = serve(remote, { "POST /api/setup/demo/finish": () => [200, { demo: false }] });
  render(<Setup />);
  fireEvent.click(await screen.findByRole("button", { name: "今ある分で実データに切り替える" }));
  expect(screen.getByRole("dialog")).toHaveTextContent("2024-01-04 〜 2024-01-05");
  expect(writes(calls)).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "切り替える" }));
  await waitFor(() => expect(writes(calls)).toEqual([{ method: "POST", url: "/api/setup/demo/finish", body: { human_confirmed: true } }]));
});

/** Currency bars alone are real data (runtime.md 1.6): a person with only those can switch, and is told the Japanese-stock screens wait. */
it("offers the switch out of the demo on currency bars alone, and says the Japanese-stock screens wait for daily bars", async () => {
  const remote = { ...snapshot(), demo: true, data_kinds: { jp_equity: false, fx: true } };
  const calls = serve(remote, { "POST /api/setup/demo/finish": () => [200, { demo: false }] });
  render(<Setup />);
  const section = await screen.findByRole("region", { name: "合成データ" });
  expect(section).toHaveTextContent("為替の足を取り込むと切り替わります。取り込み済みの為替の足があります。今ある分で切り替えられます。");
  fireEvent.click(within(section).getByRole("button", { name: "今ある分で実データに切り替える" }));
  const dialog = screen.getByRole("dialog");
  expect(dialog).toHaveTextContent("取り込み済みの為替の足に切り替えます。");
  expect(dialog).toHaveTextContent("「分析指標」「運用」「レポート」の画面は、日本株の日足を取得するまでメニューに出ません。");
  fireEvent.click(within(dialog).getByRole("button", { name: "切り替える" }));
  await waitFor(() => expect(writes(calls)).toEqual([{ method: "POST", url: "/api/setup/demo/finish", body: { human_confirmed: true } }]));
});

it("shows no demo section on real data", async () => {
  serve(snapshot());
  render(<Setup />);
  await screen.findByRole("rowheader", { name: "日本株" });
  expect(screen.queryByRole("region", { name: "合成データ" })).not.toBeInTheDocument();
});

it("counts the placed providers, marks the ones to look at, and opens the Providers dialog", async () => {
  const { provider } = await import("./providerFixtures");
  const list = [
    provider(),
    provider({ name: "kabu", approval: "UNAPPROVED", connection: { state: "DISABLED", since: "2026-11-21T01:00:00Z" } }),
    provider({ name: "moo", connection: { state: "ATTENTION", since: "2026-11-21T01:00:00Z", reason: { code: "AUTH_REQUIRED", message: "" } } }),
  ];
  serve(snapshot(), { "GET /api/providers": () => [200, { providers: list }] });
  render(<Setup />);
  const section = await screen.findByLabelText("プロバイダー", { selector: "section" });
  await waitFor(() => expect(section).toHaveTextContent("置かれたプロバイダー 3"));
  expect(section).toHaveTextContent("承認済み 2・未承認 1");
  expect(section).toHaveTextContent("接続中 1");
  expect(section).toHaveTextContent("要確認 1");
  expect(section).toHaveTextContent("起動または接続を許した分だけ、つなぎます。");
  fireEvent.click(within(section).getByRole("button", { name: "プロバイダーを見る" }));
  const dialog = await screen.findByRole("dialog", { name: "プロバイダー" });
  expect(await within(dialog).findByRole("rowheader", { name: /^kabu/ })).toBeInTheDocument();
});

it("names the next step of each provider that lacks something, and opens that provider's detail from it", async () => {
  const { provider } = await import("./providerFixtures");
  const list = [
    provider(),
    provider({ name: "kabu", approval: "UNAPPROVED", connection: { state: "DISABLED", since: "2026-11-21T01:00:00Z" } }),
    provider({ name: "ib", connection: { state: "READY", since: "2026-11-21T01:00:00Z", layers: { "3": { up: false, needs_human: true } } } }),
  ];
  serve(snapshot(), { "GET /api/providers": () => [200, { providers: list }] });
  render(<Setup />);
  const next = await screen.findByRole("list", { name: "プロバイダーの次の一手" });
  expect(within(next).getAllByRole("listitem").map(li => li.firstElementChild?.textContent)).toEqual([
    "kabu: 承認が済んでいません。",
    "ib: ゲートウェイと証券会社の間が切れています。ゲートウェイの画面でログインなどの操作が要ります。操作が済むと、そのまま戻ります。",
  ]);
  fireEvent.click(within(next).getByRole("button", { name: "ib を開く" }));
  const dialog = await screen.findByRole("dialog", { name: "プロバイダー" });
  expect(await within(dialog).findByRole("heading", { name: /^ib/ })).toBeInTheDocument();
  expect(dialog).toHaveTextContent("あと足りないもの: ゲートウェイと証券会社の間が切れています。");
});

/** J-Quants 段A (data.md 2.3): the sources the app reads by itself are listed beside the providers, with what they hold. */
it("lists the built-in sources with their markets, key, arrival and held period, and groups the hidden screens by kind", async () => {
  const { setDataKinds } = await import("./unlocks");
  setDataKinds({ fx: true, accounts: true, jp: false, crypto: false });
  const rel = (first: string | null, last: string | null) => ({ relation: "r", rows: first ? 10 : 0, first, last });
  serve({ ...snapshot(), sources: [
    { id: "jquants", name: "J-Quants", kind: "DATA", markets: ["JP"], needs_key: true, arrival: "FETCHED", holds: true, relations: [rel("2024-01-04", "2026-10-20"), rel("2021-01-04", "2026-10-17")], series: [] },
    { id: "boj", name: "日本銀行", kind: "DATA", markets: ["FX"], needs_key: false, arrival: "FETCHED", holds: false, relations: [rel(null, null)], series: [] },
    { id: "ecb", name: "ECB", kind: "DATA", markets: ["FX"], needs_key: false, arrival: "IMPORTED", holds: true, relations: [], series: [{ file: "a.csv", kept: true }, { file: "b.csv", kept: false }] },
  ] });
  render(<Setup />);
  const list = await screen.findByRole("list", { name: "組み込みの取得元" });
  expect(within(list).getAllByRole("listitem").map(li => li.textContent)).toEqual([
    "J-Quants日本株・APIキーが必要・アプリが取得・2021-01-04〜2026-10-20",
    "日本銀行為替・APIキー不要・アプリが取得・未取得",
    "ECB為替・APIキー不要・ファイルを取り込み・ファイル 1/2",
  ]);
  expect(screen.getByText(/組み込みの取得元/, { selector: "summary" })).toHaveTextContent("組み込みの取得元 3（データだけ・口座なし） データあり 2");
  const hidden = screen.getByRole("list", { name: "まだメニューにない画面" });
  expect(hidden).toHaveTextContent("「分析指標」「運用」「レポート」の画面は、日本株の日足を取得すると出ます。");
  // 暗号資産 is told of where this build does not keep it shut (2026-12-22, the owner's decision): (gmo-coin no longer takes a key).
  await waitFor(() => expect(within(hidden).getAllByRole("listitem")).toHaveLength(2));
  expect(hidden).toHaveTextContent("「暗号資産」の画面は、暗号資産の足を扱うプロバイダー（例: GMOコイン 暗号資産）を承認するか、足を取り込むと出ます。");
  setDataKinds({ fx: true, accounts: true, jp: true, crypto: false });
});

it("does not tell of the 暗号資産 screen where this build keeps it shut", async () => {
  const { setDataKinds } = await import("./unlocks");
  const { forgetShut } = await import("./shutFeatures");
  forgetShut();
  setDataKinds({ fx: true, accounts: true, jp: false, crypto: false });
  serve({ ...snapshot(), sources: [] }, { "GET /api/health": () => [200, { build_id: "b", shut: ["crypto"] }] });
  render(<Setup />);
  const hidden = await screen.findByRole("list", { name: "まだメニューにない画面" });
  await new Promise(r => setTimeout(r, 50));
  expect(within(hidden).getAllByRole("listitem")).toHaveLength(1);
  expect(hidden).not.toHaveTextContent("暗号資産");
  forgetShut();
  setDataKinds({ fx: true, accounts: true, jp: true, crypto: false });
});

it("tells in the J-Quants part that the data is deleted by the user when the contract ends, with the handbook's heading for how", async () => {
  serve(snapshot());
  render(<Setup />);
  const row = (await screen.findByRole("rowheader", { name: "日本株" })).closest("tr")!;
  fireEvent.click(within(row).getByRole("button", { name: "設定（日本株）" }));
  const section = await screen.findByLabelText("J-Quants設定");
  expect(section).toHaveTextContent("J-Quants の契約をやめた時は、取得したデータを自分で消します");
  const link = within(section).getByRole("link", { name: "取説「契約をやめた時」" });
  expect(link).toHaveAttribute("href", "https://quantsdig.com/docs/02-data.html#%E5%A5%91%E7%B4%84%E3%82%92%E3%82%84%E3%82%81%E3%81%9F%E6%99%82");
  expect(link).toHaveAttribute("target", "_blank");
  // The heading is in the handbook (the link would lead nowhere otherwise).
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const text = readFileSync("../docs/handbook/02-data.md", "utf8") as string;
  expect(text.split("\n")).toContain("### 契約をやめた時");
});
