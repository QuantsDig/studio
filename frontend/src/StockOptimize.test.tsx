import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Parameter } from "./api";
import { StockOptimize, about, finishedIn, finishedText, large } from "./StockOptimize";

afterEach(() => { vi.unstubAllGlobals(); });

const json = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
/** The first day the Service accepts for the values (`/api/strategies/preview/earliest`): none later than the start here. */
const earliest = (url: string, from: string | null = null) => url.endsWith("/api/strategies/preview/earliest") ? json({ from }) : undefined;

const params: Parameter[] = [{ name: "hold_days", kind: "Int", default: 10, comment: "持つ日数" }, { name: "avoid", kind: "Bool", default: true }];
const conditions = { from: "2021-12-01", to: "2026-11-30", commission_rate: 0, slippage_bps: 10, parameters: { hold_days: 10, avoid: true } };
// A synthetic answer of the query (qql.md `sample`), as the Service gives it back with its page.
const point = (name: string, w: number, d: number) => ({ name, stage: 0, values: { hold_days: w }, decision_days: 20,
  summary: { trades: { strategy: 40, expected: 40 }, mean_return: { strategy: 0.01 + d, expected: 0.01, difference: d } } });
const answer = { kind: "instruments", period: { from: "2021-12-01", to: "2026-11-30" },
  sample: { query: { names: [{ name: "hold_days", from: 5, to: 20, whole: true }] }, points: [point("p01", 5, 0.002), point("p02", 12, -0.001)] },
  run_id: "r1", query_id: "q1", query: { kind: "instruments" }, run_page: "/qql/run/r1", code: "c", elapsed_ms: 183000, result_digest: "d" };

it("sends one instruments query with おまかせ, effects, narrow and hold, and reads the answer below", async () => {
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => { const early = earliest(url); if (early) return early;
    const body = JSON.parse(String(init?.body)); sent.push(body.query);
    expect(body.stream).toBe(true);
    const lines = [{ type: "start", job: 7, total_runs: 2, max_runs: 2 }, { type: "done", result: answer }];
    return new Response(lines.map(l => JSON.stringify(l)).join("\n") + "\n", { status: 200, headers: { "content-type": "application/x-ndjson" } }); }));
  render(<StockOptimize source={{ strategy_id: "s29", version: 8 }} conditions={conditions} parameters={params} />);
  expect(screen.getByRole("radio", { name: /おまかせで最適化/ })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: /確かめる月を残す/ })).toBeChecked();
  expect(screen.getByLabelText("確かめる月の始まり")).toHaveValue("2025-06");
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  const status = await screen.findByText(/3:03 で試し終えました/);
  expect(within(status).getByRole("link", { name: "結果のページを開く" })).toHaveAttribute("href", "/qql/run/r1");
  expect(sent[0]).toMatchObject({ kind: "instruments", strategy: { id: "s29", version: 8 }, expected: true, auto: {},
    effects: { by: "mean_return_difference", min_trades: 30 }, narrow: { by: "mean_return_difference", min_trades: 30 }, hold: { from: "2025-06" } });
  const result = screen.getByRole("region", { name: "値を振った結果" });
  expect(result.textContent).toContain("2点を1本ずつ試算しました");
  // Each number by its meaning (its @comment), the `$name` small beside it.
  expect(result.textContent).toContain("Strategy の数を 持つ日数 で動かし");
  expect(Array.from(result.querySelectorAll(".instruments-search-points thead th")).map(th => th.textContent)).toContain("持つ日数 hold_days");
});

it("asks for the numbers to move, and moves only numbers (a true/false is not a range)", () => {
  render(<StockOptimize source={{ strategy_id: "s29", version: 8 }} conditions={conditions} parameters={params} />);
  fireEvent.click(screen.getByRole("radio", { name: /範囲も自分で決める/ }));
  expect(screen.getByRole("status").textContent).toBe("動かす数に印を付けてください");
  expect(screen.queryByRole("checkbox", { name: "$avoid" })).toBeNull();
  fireEvent.click(screen.getByRole("checkbox", { name: "$hold_days" }));
  expect(screen.getByLabelText("$hold_days の最小")).toHaveValue(5);
  expect(screen.getByRole("button", { name: "最大 64点を試算する" })).toBeEnabled();
});

it("says why it cannot run with a commission table", () => {
  render(<StockOptimize source={{ strategy_id: "s29", version: 8 }} conditions={undefined} parameters={params} why="値を振るのは手数料率で流します" />);
  expect(screen.getByRole("status").textContent).toContain("手数料率で流します");
  expect(screen.getByRole("button", { name: "おまかせで試算する" })).toBeDisabled();
});

it("shows how much it computes and the points as they end, with the time left, and stops when asked", async () => {
  const bytes = new TextEncoder();
  let push: (line: unknown) => void = () => undefined, end: () => void = () => undefined;
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    const early = earliest(url); if (early) return early;
    asked.push(url);
    if (url.endsWith("/cancel")) return new Response("{}", { status: 200, headers: { "content-type": "application/json" } });
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      end = () => c.close();
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  render(<StockOptimize source={{ strategy_id: "s29", version: 8 }} conditions={conditions} parameters={params} />);
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  await waitFor(() => expect(asked).toHaveLength(1));
  push({ type: "start", job: 7, total_runs: 32, max_runs: 64 });
  push({ type: "stage", stage: 0, points: 32, planned_runs: 64, instruments: 4000, sessions: 1215, evaluations: 32 * 4000 * 1215 });
  // The second point ends first: the rows come in the order they end.
  push({ type: "point", done: 1, planned_runs: 64, running_ms: 6000, remaining_ms: 378000,
    point: { ...point("p02", 12, -0.001), instruments: { traded: 900, above_1: 0.4, gains: { instruments: 360, sum: 12.3, top_1_sum: 4, top_5_sum: 7, top_10_sum: 9, effective: 20 },
      losses: { instruments: 540, sum: 8.1, top_1_sum: 0.9, top_5_sum: 4, top_10_sum: 6, effective: 300 }, net: 4.2, gain_to_loss: 1.52,
      tails: [{ times: 3, gains: { instruments: 2, sum: 6 }, losses: { instruments: 5, sum: 3.9 }, net_instruments: -3, net: 2.1 }] } } });
  const progress = await screen.findByText(/1\/64/);
  expect(progress.closest("p")?.textContent).toContain("点済み・残り約6分18秒");
  expect(screen.getByText(/計算する量/).textContent).toContain("1.56億");
  const live = screen.getByLabelText("終わった点");
  expect(live.textContent).toContain("p02");
  expect(live.textContent).toContain("+1,230%");
  expect(live.textContent).toContain("1.52倍");
  fireEvent.click(screen.getByRole("button", { name: "止める" }));
  await waitFor(() => expect(asked).toContain("/api/qql/jobs/7/cancel"));
  push({ type: "error", error: { code: "QQL_CANCELLED", message: "途中で止めました" } });
  end();
  expect(await screen.findByText(/止めました。済んだ点は下の表に残っています/)).toBeTruthy();
  expect(screen.getByLabelText("終わった点").textContent).toContain("p02");
  // Stopped: no more "it stops when the point going ends".
  expect(document.body.textContent).not.toContain("流している点が終わったら止まります");
});

it("says a time left and a large count the short way", () => {
  expect(about(40_400)).toBe("約40秒");
  expect(about(200_000)).toBe("約3分20秒");
  expect(about(120_000)).toBe("約2分");
  expect(large(155_520_000)).toBe("1.56億");
  expect(large(48_000)).toBe("4.8万");
  expect(large(59_340_800)).toBe("5,930万");
});

it("moves the start when the top of a range reads further back than it, and says so", async () => {
  const asked: { url: string; body: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    asked.push({ url, body: JSON.parse(String(init?.body)) });
    if (url.endsWith("/api/strategies/preview/earliest")) return json({ from: "2022-07-14" });
    return new Response(JSON.stringify({ type: "done", result: answer }) + "\n", { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const ranged: Parameter[] = [{ name: "trend_days", kind: "Int", default: 100, range: { from: 50, to: 200 } }, { name: "dip_ratio", kind: "Number", default: 0.96 }];
  render(<StockOptimize source={{ strategy_id: "s29", version: 8 }} parameters={ranged}
    conditions={{ ...conditions, parameters: { trend_days: 100, dip_ratio: 0.96 } }} />);
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  await screen.findByText(/で試し終えました/);
  // おまかせ moves the number with @range only: asked at the top of its range, the other at its value.
  expect(asked[0].body).toMatchObject({ strategy_id: "s29", version: 8, parameters: { trend_days: 200, dip_ratio: 0.96 } });
  expect((asked[1].body.query as { period: unknown }).period).toMatchObject({ from: "2022-07-14", to: "2026-11-30" });
  expect(screen.getByText(/開始日を 2021-12-01 から 2022-07-14 に動かして流しています/)).toBeInTheDocument();
});

it("says the time the person waited, never less than the Service's own", () => {
  // The Service answered in under a second, but the wait from the button was 15 s (the first-day check and the way back): 0:15, not 0:00.
  expect(finishedIn(400, 15_000)).toBe(15_000);
  expect(finishedIn(183_000, 50)).toBe(183_000);
  expect(finishedIn(undefined, 2_000)).toBe(2_000);
});

it("says a run under a second as such, not 0:00", () => {
  expect(finishedText(870)).toBe("1秒未満で試し終えました");
  expect(finishedText(1_000)).toBe("0:01 で試し終えました");
  expect(finishedText(183_000)).toBe("3:03 で試し終えました");
});
