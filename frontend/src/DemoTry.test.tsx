import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import DemoTry, { DEFAULTS, MADE_UP_ASSET, READY_EVERY, exampleScript, settingWhy } from "./DemoTry";
import { DAY } from "./fxViewLogic";

afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

const end = Date.UTC(2026, 11, 19, 12, 0);
const row = { pair: "XTS_JPY", pip_size: 0.01, held: { first_day: end - 30 * DAY, last_day: end - DAY, days: 30 }, last: { t: end - 60_000, bid: 150, ask: 150.01 }, synthetic: true, shown_as: "DIG/JPY" };
const columns = ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return", "pips"];

/** The Service as the demo sees it: `notReady` trials answered 409 FX_SYNTHETIC_NOT_READY first, the pair's bars held or not yet. */
function serve({ on = true, held = true, notReady = 0, refuse }: { on?: boolean; held?: boolean; notReady?: number;
  /** A trial of the short bars refused with this answer instead (the nth trial asked, from 0). */
  refuse?: (short: number, n: number) => { status: number; code: string } | undefined } = {}) {
  const asked: string[] = [];
  const trials: unknown[] = [];
  let refused = notReady;
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    asked.push(url);
    const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    if (url === "/api/setup") return json({ fx_synthetic: { on, pair: "XTS_JPY", shown_as: "DIG/JPY", account: null } });
    if (url === "/api/fx/pairs") return json({ pairs: [{ pair: "USD_JPY", pip_size: 0.01, held: null }, ...(on ? [{ ...row, held: held ? row.held : null }] : [])], max_bars: 5000, elapsed_ms: 1 });
    if (url === "/api/qql/run") {
      const query = JSON.parse(init!.body as string).query;
      trials.push(query);
      if (refused > 0) { refused--; return json({ error: { code: "FX_SYNTHETIC_NOT_READY", message: "合成の足を用意しています" } }, 409); }
      const short = /\$short_bars:(\d+)/.exec(query.strategy.definition.script)![1];
      const no = refuse?.(Number(short), trials.length - 1);
      if (no) return json({ error: { code: no.code, message: `断りました（${no.code}）` } }, no.status);
      // One trade a setting, at a time of its own (the short bars in hours before the end), so the two charts differ.
      const at = end - 2 * DAY + Number(short) * 3_600_000;
      return json({ run_id: "r", query_id: "q", columns, rows: [[new Date(at).toISOString(), "long", 150, new Date(at + 3_600_000).toISOString(), 150.2, "EXIT", 4, 0.0013, 20]], total_rows: 1, truncated: false,
        summary: { all: { trades: 1, win_rate: 1, sum_pips: 20, mean_pips: 20 } } });
    }
    if (url.startsWith("/api/fx/bars/")) {
      const t = [end - 3 * DAY, end - 2 * DAY, end - DAY];
      const c = (v: number) => t.map(() => v);
      return json({ pair: "XTS_JPY", frame: "m15", pip_size: 0.01, t, bid: [c(150), c(151), c(149), c(150.5)], ask: [c(150), c(151), c(149), c(150.5)], minutes: c(15), total: 3, truncated: false, elapsed_ms: 1 });
    }
    return json({});
  }));
  return { asked, trials };
}

it("writes each setting's numbers into the example script, which trades the made-up pair and is never saved", () => {
  const script = exampleScript({ short: 10, long: 40 });
  expect(script).toContain(`market(fx, asset = ${MADE_UP_ASSET}, frame = m15)`);
  expect(script).toContain("$short_bars:10");
  expect(script).toContain("$long_bars:40");
  expect(script).toContain('@comment "短い移動平均の本数（15分足）"');
  expect(settingWhy({ short: 10, long: 40 })).toBeUndefined();
  expect(settingWhy({ short: 40, long: 10 })).toBe("短い方の本数は、長い方より小さくします");
  expect(settingWhy({ short: 0, long: 10 })).toBe("本数は1から1,000の整数で入れます");
  expect(settingWhy({ short: 2.5, long: 10 })).toBe("本数は1から1,000の整数で入れます");
});

it("tries both settings at once on the made-up pair, unsaved, and lays each one's trades over a chart of its own", async () => {
  const { asked, trials } = serve();
  render(<DemoTry />);
  await waitFor(() => expect(trials).toHaveLength(2));
  // Unsaved (a definition, no id), over the 30 days held, no costs.
  for (const [k, q] of (trials as { kind: string; strategy: { definition: { script: string } }; from: string; to: string; slippage_bps: number }[]).entries()) {
    expect(q.kind).toBe("fx_trial");
    expect((q as { asset?: string }).asset).toBe(MADE_UP_ASSET);
    expect(q.strategy).toEqual({ definition: { script: exampleScript(DEFAULTS[k]) } });
    expect(q.slippage_bps).toBe(0);
    expect(q.from).toBe("2026-11-19");
  }
  expect(asked.some(u => u.startsWith("/api/strategies"))).toBe(false);
  const a = await screen.findByRole("region", { name: "設定Aのチャート" });
  expect(within(a).getByRole("heading")).toHaveTextContent("設定A: 短い 20本・長い 75本");
  expect(await within(a).findByLabelText("設定Aの試算の合計")).toHaveTextContent("1回・勝率 100.0%・合計 +20 pips");
  expect(screen.getByRole("region", { name: "設定Bのチャート" })).toHaveTextContent("設定B: 短い 5本・長い 25本");
  await waitFor(() => expect(asked.some(u => u.startsWith("/api/fx/bars/XTS_JPY/m15/"))).toBe(true));
  // The page says what it is: made-up prices, nothing kept.
  expect(screen.getByRole("note")).toHaveTextContent("架空のペア DIG/JPY の合成データ（作った値）で試します。実在の相場・成績ではありません。試した結果も Strategy も保存しません。");
});

it("tries the numbers typed, and says why a setting cannot be tried", async () => {
  const { trials } = serve();
  render(<DemoTry />);
  await waitFor(() => expect(trials).toHaveLength(2));
  const b = screen.getByRole("group", { name: "設定B" });
  fireEvent.change(within(b).getByLabelText(/短い移動平均/), { target: { value: "30" } });
  expect(within(b).getByRole("alert")).toHaveTextContent("短い方の本数は、長い方より小さくします");
  expect(screen.getByRole("button", { name: "2つの設定で試す" })).toBeDisabled();
  fireEvent.change(within(b).getByLabelText(/長い移動平均/), { target: { value: "90" } });
  fireEvent.click(screen.getByRole("button", { name: "2つの設定で試す" }));
  await waitFor(() => expect(trials).toHaveLength(4));
  expect((trials[3] as { strategy: { definition: { script: string } } }).strategy.definition.script).toBe(exampleScript({ short: 30, long: 90 }));
  expect(await screen.findByRole("heading", { name: "設定B: 短い 30本・長い 90本" })).toBeInTheDocument();
});

it("waits while the place makes its bars (409 FX_SYNTHETIC_NOT_READY) and tries again by itself", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { trials } = serve({ notReady: 2 });
  render(<DemoTry />);
  expect(await screen.findByRole("status")).toHaveTextContent("合成データを用意しています（初回は10〜20秒ほどかかります）");
  await waitFor(() => expect(trials).toHaveLength(2));
  await act(async () => { await vi.advanceTimersByTimeAsync(READY_EVERY); });
  await waitFor(() => expect(trials).toHaveLength(4));
  expect(await screen.findByLabelText("設定Aの試算の合計")).toHaveTextContent("1回");
  expect(screen.queryByText(/合成データを用意しています/)).toBeNull();
});

it("waits for the pair's bars to be held before trying, and says where to switch the made-up pair on when it is off", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { trials } = serve({ held: false });
  render(<DemoTry />);
  expect(await screen.findByRole("status")).toHaveTextContent("合成データを用意しています");
  await act(async () => { await vi.advanceTimersByTimeAsync(READY_EVERY * 2); });
  expect(trials).toHaveLength(0);
  expect(screen.getByRole("button", { name: "2つの設定で試す" })).toBeDisabled();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  serve({ on: false });
  render(<DemoTry />);
  const off = await screen.findByText(/架空のペア DIG\/JPY が切ってあります/);
  expect(within(off).getByRole("link", { name: "データ設定" })).toHaveAttribute("href", "/setup#setup-fx-synthetic");
});

it("asks again shortly when the public demo is busy (429 PUBLIC_DEMO_BUSY), sending again only the setting refused", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const { trials } = serve();
  // The first trial of B is refused as busy, once.
  const answer = (globalThis.fetch as unknown as { getMockImplementation: () => (url: string, init?: RequestInit) => Promise<Response> }).getMockImplementation();
  let busy = 1;
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (url === "/api/qql/run" && JSON.parse(init!.body as string).query.strategy.definition.script.includes("$short_bars:5") && busy-- > 0) {
      trials.push("busy");
      return new Response(JSON.stringify({ error: { code: "PUBLIC_DEMO_BUSY", message: "混んでいます" } }), { status: 429, headers: { "content-type": "application/json" } });
    }
    return answer(url, init);
  }));
  render(<DemoTry />);
  expect(await screen.findByText(/ほかの試算が混んでいます。3秒ごとに送り直しています/)).toBeInTheDocument();
  await waitFor(() => expect(trials).toHaveLength(2));
  await act(async () => { await vi.advanceTimersByTimeAsync(READY_EVERY); });
  await waitFor(() => expect(trials).toHaveLength(3));
  expect(await screen.findByLabelText("設定Bの試算の合計")).toHaveTextContent("1回");
  expect(screen.queryByText(/混んでいます/)).toBeNull();
});

/** Types new numbers into a setting. */
function type(k: "A" | "B", short: string, long: string) {
  const g = screen.getByRole("group", { name: `設定${k}` });
  fireEvent.change(within(g).getByLabelText(/短い移動平均/), { target: { value: short } });
  fireEvent.change(within(g).getByLabelText(/長い移動平均/), { target: { value: long } });
}
const sums = (k: "A" | "B") => within(screen.getByRole("region", { name: `設定${k}のチャート` })).queryByLabelText(`設定${k}の試算の合計`);

it("shows no earlier results beside a new script: a setting whose new trial fails says why and nothing else", async () => {
  // Both tried well, then new numbers: A's trial fails, B's goes well.
  const { trials } = serve({ refuse: (short, n) => n >= 2 && short === 30 ? { status: 500, code: "QQL_FAILED" } : undefined });
  render(<DemoTry />);
  await waitFor(() => expect(sums("A")).not.toBeNull());
  await waitFor(() => expect(sums("B")).not.toBeNull());
  type("A", "30", "90"); type("B", "6", "26");
  fireEvent.click(screen.getByRole("button", { name: "2つの設定で試す" }));
  await waitFor(() => expect(trials).toHaveLength(4));
  const a = screen.getByRole("region", { name: "設定Aのチャート" });
  expect(await within(a).findByRole("alert")).toHaveTextContent("断りました（QQL_FAILED）");
  expect(within(a).getByRole("heading")).toHaveTextContent("設定A: 短い 30本・長い 90本");
  expect(sums("A")).toBeNull();
  await waitFor(() => expect(within(screen.getByRole("region", { name: "設定Bのチャート" })).getByRole("heading")).toHaveTextContent("設定B: 短い 6本・長い 26本"));
  expect(sums("B")).not.toBeNull();
});

it("shows neither setting's earlier results when both new trials fail", async () => {
  const { trials } = serve({ refuse: (_, n) => n >= 2 ? { status: 500, code: "QQL_FAILED" } : undefined });
  render(<DemoTry />);
  await waitFor(() => expect(sums("A")).not.toBeNull());
  type("A", "30", "90"); type("B", "6", "26");
  fireEvent.click(screen.getByRole("button", { name: "2つの設定で試す" }));
  await waitFor(() => expect(trials).toHaveLength(4));
  for (const k of ["A", "B"] as const) {
    expect(await within(screen.getByRole("region", { name: `設定${k}のチャート` })).findByRole("alert")).toHaveTextContent("QQL_FAILED");
    expect(sums(k)).toBeNull();
  }
});

it("shows no earlier results while a new trial waits behind the others (429), and the new ones once answered", async () => {
  // The third trial (A's second) is refused once as busy, then answered.
  const { trials } = serve({ refuse: (_, n) => n === 2 ? { status: 429, code: "PUBLIC_DEMO_BUSY" } : undefined });
  render(<DemoTry />);
  await waitFor(() => expect(sums("A")).not.toBeNull());
  await waitFor(() => expect(sums("B")).not.toBeNull());
  vi.useFakeTimers({ shouldAdvanceTime: true });
  type("A", "30", "90");
  fireEvent.click(screen.getByRole("button", { name: "2つの設定で試す" }));
  expect(await screen.findByText(/ほかの試算が混んでいます/)).toBeInTheDocument();
  expect(sums("A")).toBeNull();
  await act(async () => { await vi.advanceTimersByTimeAsync(READY_EVERY); });
  await waitFor(() => expect(trials).toHaveLength(5));
  await waitFor(() => expect(sums("A")).not.toBeNull());
  expect(within(screen.getByRole("region", { name: "設定Aのチャート" })).getByRole("heading")).toHaveTextContent("設定A: 短い 30本・長い 90本");
  expect(sums("B")).not.toBeNull();
});
