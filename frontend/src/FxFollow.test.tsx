import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import FxFollowPanel, { syncTicks, catchUp, refusedText } from "./FxFollow";
import type { FxFollow, HistoryPlan } from "./api";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

type Call = { method: string; url: string; body?: Record<string, unknown> };
const json = (status: number, v: unknown) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const dataset = { market: "FX", id: "fx.m1", symbols: ["USD_JPY", "EUR_JPY"], storable: { value: "CONDITIONAL", conditions: ["自分だけで使う"] }, relation: "fx_bar_m1", granularity: { MIN1: { from: "2023-10-27T00:00:00Z" } } };
const plan = (over: Partial<HistoryPlan>): HistoryPlan => ({ relation: "fx_bar_m1", from: "2023-10-27T00:00:00Z", to: "2026-12-06T04:00:00Z", calls: 10, seconds: 10, storable: dataset.storable, stored_through: null, terms_confirmed: true, ...over });

/** The follow file (GET/PUT) and gmo-fx's history (the list, a pair's plan, a fetch). */
function serve(get: [number, unknown], put: (body: Record<string, unknown>) => FxFollow = () => get[1] as FxFollow, plans: Record<string, HistoryPlan> = {}) {
  const calls: Call[] = [];
  let now = get; // the file as written last: a later read gives what was put
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    if (String(url) === "/api/fx/follow") { if (method !== "GET") now = [200, put(body)]; return json(...now); }
    if (!body?.symbol) return json(200, { datasets: [dataset] });
    if (body.fetch) return json(200, { calls: 20, rows: 1200, through: "2023-10-28T00:00:00Z", done: false });
    return json(200, plans[body.symbol as string] ?? plan({}));
  }));
  return calls;
}

const off: FxFollow = { on: false, every: 1, pairs: [], every_choices: [1, 5, 15, 30, 60], pair_choices: ["USD_JPY", "EUR_JPY"] };

it("starts a pair at once when it is chosen, with the conditions ticked the first time, then writes the pairs with human_confirmed", async () => {
  const calls = serve([200, off], body => ({ ...off, on: true, every: body.every as number, pairs: [{ provider: "gmo-fx", pair: "USD_JPY", last: null }] }),
    { USD_JPY: plan({ terms_confirmed: false, calls: 4800 }) });
  render(<FxFollowPanel />);
  expect(await screen.findByText("まだ選んでいません")).toBeTruthy();
  expect(calls.some(c => c.url.includes("/history"))).toBe(false); // nothing asked of the provider before choosing
  fireEvent.click(screen.getByRole("button", { name: "変更" }));
  expect(await screen.findByText(/GMO にある最初（2023\/10\/27）から順に追い付きます/)).toBeTruthy();
  expect((screen.getByLabelText("取り込みの間隔") as HTMLSelectElement).value).toBe("15");
  fireEvent.click(screen.getByLabelText("USD/JPY"));
  await waitFor(() => expect(calls.some(c => c.body?.symbol === "USD_JPY" && !c.body.fetch)).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "確認へ" }));
  expect(screen.getByText(/USD\/JPY の公式の1分足を、15分ごとに取り込みます/)).toBeTruthy();
  // The first time for the pair: its conditions, ticked by the person, before anything is fetched or written.
  expect(await screen.findByRole("group", { name: "保存の条件" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "条件を確かめて取り込む" })).toBeDisabled();
  fireEvent.click(screen.getByLabelText("この条件で使います"));
  fireEvent.click(screen.getByRole("button", { name: "条件を確かめて取り込む" }));
  await waitFor(() => expect(screen.getByText("取り込みを始めました。この後は 15分ごとです。")).toBeTruthy());
  const writes = calls.filter(c => c.body?.fetch || c.method === "PUT");
  expect(writes.map(c => c.body)).toEqual([
    { market: "FX", id: "fx.m1", symbol: "USD_JPY", fetch: true, human_confirmed: true, terms_confirmed: true },
    { human_confirmed: true, every: 15, pairs: [{ provider: "gmo-fx", pair: "USD_JPY" }] },
  ]);
  // Started now, and how far it is: no blank wait for the next round (the user, 12-06 13:27).
  await waitFor(() => expect(document.querySelector(".fx-follow-pairs")?.textContent).toMatch(/USD\/JPY 取得を始めました。追い付いている途中です。まだ公式の1分足はありません。あと8回ほど、15分ごとなら約2時間の見込み（推測）。/));
});

it("says how far each pair is and what was refused, and offers to stop when every pair is taken off", async () => {
  const on: FxFollow = { ...off, on: true, every: 5, pairs: [{ provider: "gmo-fx", pair: "USD_JPY", last: { status: "ok", rows: 60 } }, { provider: "gmo-fx", pair: "EUR_JPY", last: { status: "error", code: "TERMS_CONFIRMATION_REQUIRED" } }] };
  const calls = serve([200, on], () => off, { USD_JPY: plan({ stored_through: "2026-12-06T03:59:00Z", calls: 2 }) });
  render(<FxFollowPanel />);
  expect(await screen.findByText("2ペア・5分ごと")).toBeTruthy();
  expect(await screen.findByText(/最後の足 2026\/12\/6 12:59/)).toBeTruthy();
  expect(screen.getByText("保存の条件がまだ確かめられていないため、取り込めませんでした。「変更」でこのペアを選び直すと確かめられます。")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "変更" }));
  fireEvent.click(screen.getByLabelText("USD/JPY"));
  fireEvent.click(screen.getByLabelText("EUR/JPY"));
  fireEvent.click(screen.getByRole("button", { name: "確認へ" }));
  expect(screen.getByText(/為替の取り込みを止めます/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "取り込みを止める" }));
  await waitFor(() => expect(screen.getByText("取り込みを止めました。")).toBeTruthy());
  expect(calls.find(c => c.method === "PUT")?.body).toEqual({ human_confirmed: true, every: 5, pairs: [] });
  expect(calls.some(c => c.body?.fetch)).toBe(false);
});

it("shows a pair being fetched now with how far it got, the share marked as rough", async () => {
  const going: FxFollow = { ...off, on: true, every: 5, pairs: [{ provider: "gmo-fx", pair: "USD_JPY", last: { status: "ok", going: true, rows: 1200, batches: 1, through: "2024-01-15T00:00:00Z" } }] };
  serve([200, going], () => going);
  render(<FxFollowPanel />);
  await waitFor(() => expect(document.querySelector(".fx-follow-pairs")?.textContent).toMatch(/USD\/JPY 取得しています。2024\/1\/15 .*の分まで取りました（約\d+%。割合は目安です）。/));
  expect(screen.getByRole("progressbar", { name: "USD/JPY の進み" })).toBeTruthy();
});

it("says the last bar stored apart from the time a round looked up to, while the market is closed", async () => {
  const closed: FxFollow = { ...off, on: true, every: 5, pairs: [{ provider: "gmo-fx", pair: "USD_JPY", last: { status: "ok", rows: 0, through: "2026-12-06T04:45:00Z" } }] };
  serve([200, closed], () => closed, { USD_JPY: plan({ stored_through: "2026-12-04T21:00:00Z", calls: 1 }) });
  render(<FxFollowPanel />);
  await waitFor(() => expect(document.querySelector(".fx-follow-pairs")?.textContent).toBe("USD/JPY 最後の足 2026/12/5 06:00。"));
  expect(screen.getByText("休場中など：2026/12/6 13:45 まで確かめました。足の無い間は、最後の足の時刻のままです。")).toBeTruthy();
});

it("shows no fields on a LAN screen, only that it can't be read there", async () => {
  serve([403, { error: { code: "FORBIDDEN", message: "this machine only" } }]);
  render(<FxFollowPanel />);
  expect(await screen.findByText(/自宅LANの端末からは見られません/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "変更" })).toBeNull();
});

it("says a refusal in words when the person can act on it, and keeps the code otherwise", () => {
  expect(refusedText({ status: "error", code: "PROVIDER_NOT_APPROVED" })).toMatch(/^gmo-fx がまだ承認されていないため、取り込めませんでした。プロバイダーの gmo-fx で承認してください。$/);
  expect(refusedText({ status: "error", code: "PROVIDER_NOT_FOUND" })).toBe("gmo-fx が置かれていない（プロバイダーの欄にない）ため、取り込めませんでした。プロバイダーの欄に gmo-fx が出ているか見てください。gmo-fx を置かないなら、「変更」でペアを全部外すと取り込みの設定を止められます。");
  expect(refusedText({ status: "error", code: "SOMETHING_ELSE" })).toBe("前の回は断られました（SOMETHING_ELSE）。");
  expect(refusedText({ status: "ok" })).toBeUndefined();
});

it("counts the rounds left to catch up at most 600 requests a round, and nothing for one round or less", () => {
  expect(catchUp(4800, 15)).toEqual({ rounds: 8, minutes: 120 });
  expect(catchUp(600, 15)).toBeUndefined();
});

/** The capture of the rates (遅れの計測) as read, and the PUTs made to it. */
function ticks(capture: Record<string, unknown> | number) {
  const puts: Record<string, unknown>[] = [];
  let now = capture;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    expect(String(url)).toBe("/api/fx/ticks/capture");
    if (typeof now === "number") return json(now, { error: { code: "FORBIDDEN", message: "x" } });
    if (init?.method === "PUT") {
      const body = JSON.parse(init.body as string); puts.push(body);
      now = body.stop ? { ...now, capturing: false, stopped: "STOPPED", stopped_at: 42 } : { ...now, capturing: true, pairs: body.pairs, stopped: null };
    }
    return json(200, now);
  }));
  return puts;
}
const capture = (over: Record<string, unknown>) => ({ capturing: true, pairs: ["USD_JPY"], started: 1, stopped: null, stopped_at: null, bytes: 0, max_bytes: 1, max_days: 365, max_pairs: 3, pruned: null, ...over });

it("adds the pairs taken in to the rates written down, up to the most pairs, restarting a capture going (2026-12-18)", async () => {
  const puts = ticks(capture({}));
  const note = await syncTicks(["EUR_JPY", "GBP_JPY", "AUD_JPY"]);
  expect(puts).toEqual([{ human_confirmed: true, stop: true }, { human_confirmed: true, pairs: ["USD_JPY", "EUR_JPY", "GBP_JPY"] }]);
  expect(note).toMatch(/EUR\/JPY・GBP\/JPY のレートの書き留めも始めました/);
  expect(note).toMatch(/AUD\/JPY は、遅れの計測が3ペアまでのため/);
});

it("starts a capture never started, and leaves a stopped one stopped", async () => {
  expect(ticks(capture({ capturing: false, started: null, pairs: null }))).toBeDefined();
  expect(await syncTicks(["EUR_JPY"])).toMatch(/始めました/);
  const puts = ticks(capture({ capturing: false, started: 1, stopped: "STOPPED" }));
  expect(await syncTicks(["EUR_JPY"])).toMatch(/止めています/);
  expect(puts).toEqual([]);
});

it("says nothing where this screen may not change the capture", async () => {
  ticks(403);
  expect(await syncTicks(["EUR_JPY"])).toBe("");
});

it("takes the pairs taken off the taking in off the rates written down too, freeing their places", async () => {
  const puts = ticks(capture({ pairs: ["USD_JPY", "EUR_JPY", "GBP_JPY"] }));
  const note = await syncTicks(["AUD_JPY"], ["EUR_JPY"]);
  expect(puts).toEqual([{ human_confirmed: true, stop: true }, { human_confirmed: true, pairs: ["USD_JPY", "GBP_JPY", "AUD_JPY"] }]);
  expect(note).toMatch(/AUD\/JPY のレートの書き留めも始めました.*EUR\/JPY のレートの書き留めをやめました/);
  // The last pair taken off stops the capture; a pair it does not write down changes nothing.
  const last = ticks(capture({ pairs: ["USD_JPY"] }));
  expect(await syncTicks([], ["USD_JPY"])).toMatch(/止まっています/);
  expect(last).toEqual([{ human_confirmed: true, stop: true }]);
  const none = ticks(capture({ pairs: ["USD_JPY"] }));
  expect(await syncTicks([], ["EUR_JPY"])).toBe("");
  expect(none).toEqual([]);
});

it("starts again a capture stopped here when its last pair was taken off, once a pair is added", async () => {
  localStorage.clear();
  const puts = ticks(capture({ pairs: ["USD_JPY"] }));
  expect(await syncTicks([], ["USD_JPY"])).toMatch(/止まっています/);
  expect(await syncTicks(["EUR_JPY"])).toMatch(/EUR\/JPY のレートの書き留めも始めました/);
  expect(puts.at(-1)).toEqual({ human_confirmed: true, pairs: ["EUR_JPY"] });
  // A capture the person stopped (another stop time) stays stopped.
  ticks(capture({ capturing: false, started: 1, stopped: "STOPPED", stopped_at: 99 }));
  expect(await syncTicks(["EUR_JPY"])).toMatch(/止めています/);
});

/** The crypto symbols' taking in (qql.md 2.9i): the same panel on /api/crypto/follow, gmo-coin's CRYPTO history and the symbols' words. */
it("takes in the crypto symbols from gmo-coin with the same panel, its own entry and words", async () => {
  const calls: Call[] = [];
  const crypto = { market: "CRYPTO", id: "crypto.m1", symbols: ["BTC_JPY"], storable: { value: "CONDITIONAL", conditions: ["自分だけで使う"] }, relation: "crypto_bar_m1", granularity: { MIN1: { from: "2021-01-01T00:00:00Z" } } };
  const empty: FxFollow = { on: false, every: 5, pairs: [], every_choices: [1, 5, 15], pair_choices: ["BTC_JPY", "ETH_JPY", "XRP_JPY"] };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    calls.push({ method, url: String(url), body });
    if (String(url) === "/api/crypto/follow") return json(200, method === "GET" ? empty : { ...empty, on: true, every: body.every, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY", last: null }] });
    if (!body?.symbol) return json(200, { datasets: [dataset, crypto] });
    return json(200, plan({ relation: "crypto_bar_m1", terms_confirmed: true }));
  }));
  render(<FxFollowPanel kind="crypto" />);
  const part = await screen.findByRole("region", { name: "暗号資産の対象銘柄" });
  expect(part).toHaveTextContent("選んだ銘柄は、GMOコイン の公式の1分足を決めた間隔で取り込みます。");
  fireEvent.click(screen.getByRole("button", { name: "変更" }));
  expect(await screen.findByRole("group", { name: "銘柄（GMOコイン から）" })).toBeTruthy();
  fireEvent.click(screen.getByLabelText("BTC/JPY"));
  fireEvent.click(screen.getByRole("button", { name: "確認へ" }));
  fireEvent.click(await screen.findByRole("button", { name: "この内容で取り込む" }));
  await waitFor(() => expect(calls.some(c => c.method === "PUT")).toBe(true));
  expect(calls.filter(c => c.method === "PUT").map(c => [c.url, c.body])).toEqual([["/api/crypto/follow", { human_confirmed: true, every: 15, pairs: [{ provider: "gmo-coin", pair: "BTC_JPY" }] }]]);
  // The provider's crypto history only, never the currency one.
  expect(calls.filter(c => c.url.includes("/providers/")).every(c => c.url.includes("gmo-coin"))).toBe(true);
  expect(calls.some(c => c.url === "/api/fx/follow")).toBe(false);
});
