// The fetch settings in each language (旧番号 1449): what Japanese showed stays, and English shows the words of the same places.
import { render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import AcquisitionPanel from "./AcquisitionPanel";
import BojAcquisitionPanel from "./BojAcquisitionPanel";
import { taskStatus, narrowedNote, waitNote } from "./Tasks";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import type { Snapshot, Task } from "./api";

afterEach(() => { setLang("ja"); localStorage.clear(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const task = (over: Partial<Task>): Task => ({ id: 7, source: "jquants", from: "2024-01-04", to: "2024-03-29", state: "COMPLETED", origin: "CONFIRM", progress: { done: 0, total: 0 }, cancel_requested: false, queued_at: "2024-04-01T00:00:00Z", ...over });
const jquants = (): Snapshot["jquants"] => ({ credential: "CONFIGURED", rate_limit_per_minute: 5, rate_limit_error: null, connection: { ok: true, start: "2020-01-06", end: "2024-01-05", checked_at: "2024-01-05T10:30:00Z" }, daily: { enabled: true, start: "2024-01-04", last_run: { day: "2024-01-05", at: "2024-01-05T10:00:00Z", outcome: "UP_TO_DATE" } }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage: null });
const tasks = [
  task({ id: 9, state: "FAILED", reason: "JQUANTS_HTTP_429", completed_through: "2024-02-01" }),
  task({ id: 8, state: "RUNNING", progress: { done: 3, total: 10, rate_limit_wait: { retry: 1, retries: 4, seconds: 30 } } }),
  task({ id: 7, state: "FAILED", reason: "JQUANTS_HTTP_418" }),
];
const noApi = () => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "NOT_FOUND", message: "no such API" } }), { status: 404, headers: { "content-type": "application/json" } })));
const panels = () => (<>
  <AcquisitionPanel jquants={jquants()} tasks={tasks} changed={async () => {}} keyMissing />
  <BojAcquisitionPanel boj={{ connection: { ok: true, latest: "2024-01-04", checked_at: "2024-01-05T10:30:00Z" }, coverage: null }} daily={jquants().daily} tasks={[]} changed={async () => {}} keyMissing />
</>);

it("shows the fetch settings in Japanese as they were", async () => {
  noApi();
  const { container } = render(panels());
  expect(screen.getByRole("heading", { name: "日本株（J-Quants V2）" })).toBeInTheDocument();
  expect(screen.getByText("APIキーを保存する")).toBeInTheDocument();
  expect(screen.getByText(/接続できました。取得できる期間: 2020-01-06 〜 2024-01-05（取得できる最新日 2024-01-05）/)).toBeInTheDocument();
  expect(screen.getByText("#9 失敗: 取得元の要求数の上限を超えました（JQUANTS_HTTP_429）")).toBeInTheDocument();
  expect(screen.getByText("#7 失敗: 取得元が要求を受け付けませんでした（HTTP 418）（JQUANTS_HTTP_418）")).toBeInTheDocument();
  expect(screen.getByText("J-Quantsの回数制限で30秒待っています（再試行 1/4）")).toBeInTheDocument();
  expect(screen.getAllByText("再開（#9）").length).toBe(1);
  expect(container.textContent).toContain("2024-02-01 まで取得済みです。再開すると翌日から 2024-03-29 までを取得します。");
  expect(container.textContent).toContain("前回: 2024-01-05 · 取得済み（追加なし）");
});

it("shows the same places in English, the failures of a task too, and no key of the words as it is", async () => {
  setLang("en");
  noApi();
  const { container } = render(panels());
  expect(screen.getByRole("heading", { name: "Japanese stocks (J-Quants V2)" })).toBeInTheDocument();
  expect(screen.getByText("Save the API key")).toBeInTheDocument();
  expect(screen.getByText(/Connected. Period that can be fetched: 2020-01-06 – 2024-01-05 \(latest day that can be fetched: 2024-01-05\)/)).toBeInTheDocument();
  expect(screen.getByText("#9 Failed: The request limit of the source was exceeded (JQUANTS_HTTP_429)")).toBeInTheDocument();
  expect(screen.getByText("#7 Failed: The source did not accept the request (HTTP 418) (JQUANTS_HTTP_418)")).toBeInTheDocument();
  expect(screen.getByText("Waiting 30s for the rate limit of J-Quants (retry 1/4)")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Resume (#9)" })).toBeInTheDocument();
  expect(container.textContent).toContain("Fetched up to 2024-02-01. Resuming fetches from the next day to 2024-03-29.");
  expect(container.textContent).toContain("Last run: 2024-01-05 · Already fetched (nothing added)");
  expect(container.textContent).toContain("Bank of Japan");
  // The code elements stay where the sentence needs them, and the sentence has its spaces.
  expect(container.querySelector("code")!.parentElement!.textContent).toMatch(/No API key is needed\. In an expression it is read with fx\.rate of usdjpy/);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("writes the status, the narrowed period and the wait of a task in both languages", () => {
  const narrowed = task({ progress: { done: 1, total: 1, narrowed: { from: "2020-01-06", to: "2024-03-29" } } });
  expect(taskStatus(undefined)).toBe("取得履歴なし");
  expect(narrowedNote(narrowed)).toBe("2024-01-04 〜 2024-03-29 のうち、契約の期間外の日は取れないため 2020-01-06 〜 2024-03-29 を取得しました。");
  expect(waitNote(task({ source: "boj", progress: { done: 0, total: 0, rate_limit_wait: { retry: 2, retries: 3, seconds: 5 } } }))).toBe("日本銀行の回数制限で5秒待っています（再試行 2/3）");
  setLang("en");
  expect(taskStatus(undefined)).toBe("No fetch history");
  expect(taskStatus(task({ state: "QUEUED" }))).toBe("Waiting");
  expect(narrowedNote(narrowed)).toBe("Days of 2024-01-04 – 2024-03-29 outside the contract period cannot be fetched, so 2020-01-06 – 2024-03-29 was fetched.");
  expect(waitNote(task({ source: "boj", progress: { done: 0, total: 0, rate_limit_wait: { retry: 2, retries: 3, seconds: 5 } } }))).toBe("Waiting 5s for the rate limit of Bank of Japan (retry 2/3)");
});
