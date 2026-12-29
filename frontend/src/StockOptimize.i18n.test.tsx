// The stock Strategy's 「値を振る」 panel (旧番号 2033): its words read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { Parameter } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { StockOptimize, about, finishedText, large } from "./StockOptimize";
import { holdWhy, rangeWhy } from "./stockOptimizeQuery";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const params: Parameter[] = [{ name: "hold_days", kind: "Int", default: 10, comment: "hold days" }, { name: "avoid", kind: "Bool", default: true }];
const conditions = { from: "2021-12-01", to: "2026-11-30", commission_rate: 0, slippage_bps: 10, parameters: { hold_days: 10, avoid: true } };
const source = { strategy_id: "s29", version: 8 };
/** The panel's own text: the measure choice (`metricName`) and the Terms' 「?」 carry the Fx screens' Japanese names for now. */
const own = (container: HTMLElement) => {
  const copy = container.cloneNode(true) as HTMLElement;
  copy.querySelectorAll("select, .term").forEach(e => e.remove());
  return copy.textContent ?? "";
};

it("keeps the Japanese words of the panel as they were", () => {
  render(<StockOptimize source={source} conditions={conditions} parameters={params} />);
  expect(screen.getByText("値を振る（規則の数を動かして、良い所と効く数を探す）")).toBeTruthy();
  expect(screen.getByRole("button", { name: "おまかせで試算する" })).toBeEnabled();
  expect(screen.getByLabelText("確かめる月の始まり")).toHaveValue("2025-06");
  expect(about(200_000)).toBe("約3分20秒");
  expect(about(40_400)).toBe("約40秒");
  expect(finishedText(870)).toBe("1秒未満で試し終えました");
  expect(large(59_340_800)).toBe("5,930万");
  expect(holdWhy("2021-12", "2021-12-01", "2026-11-30")).toContain("2か月目（2022-01）");
  expect(rangeWhy(params[0], { from: "5.5", to: "20" })).toBe("整数の数は、範囲も整数で入れます");
});

it("reads the panel in English, with no Japanese and no key showing through", () => {
  setLang("en");
  const { container } = render(<StockOptimize source={source} conditions={conditions} parameters={params} />);
  const text = own(container);
  expect(text).toContain("Vary the numbers (move the rule's numbers to find good places and the numbers that matter)");
  expect(text).toContain("What to move");
  expect(text).toContain("Optimize automatically (choose nothing)");
  expect(text).toContain("Moves each number from half to twice its current value");
  expect(text).toContain("Ignore points with fewer than");
  expect(text).toContain("Keep months back for checking");
  expect(text).toContain("32 points are scattered over the whole range");
  expect(text).toContain("It takes a few minutes");
  expect(screen.getByRole("button", { name: "Run automatically" })).toBeEnabled();
  expect(screen.getByLabelText("Minimum trades")).toBeTruthy();
  fireEvent.click(screen.getByRole("radio", { name: /Decide the ranges yourself/ }));
  expect(screen.getByRole("status").textContent).toBe("Tick the numbers to move");
  fireEvent.click(screen.getByRole("checkbox", { name: "$hold_days" }));
  expect(screen.getByLabelText("Minimum of $hold_days")).toHaveValue(5);
  expect(screen.getByRole("button", { name: "Run up to 64 points" })).toBeEnabled();
  expect(about(200_000)).toBe("about 3 min 20 s");
  expect(about(120_000)).toBe("about 2 min");
  expect(finishedText(183_000)).toBe("Finished in 3:03");
  expect(large(155_520_000)).toBe("156M");
  expect(holdWhy("2021-12", "2021-12-01", "2026-11-30")).toContain("second month of the trial's period (2022-01)");
  expect(rangeWhy(params[0], { from: "0.2", to: "0.1" })).toBe("Enter the range as the smaller number to the larger number");
  expect(own(container)).not.toMatch(written);
  expect(rawKeysIn(own(container))).toEqual([]);
});

it("reads a run in English: the stages, the points done, the time left and the stop", async () => {
  setLang("en");
  const bytes = new TextEncoder();
  let push: (line: unknown) => void = () => undefined, end: () => void = () => undefined;
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    if (url.endsWith("/api/strategies/preview/earliest")) return new Response(JSON.stringify({ from: "2022-07-14" }), { status: 200, headers: { "content-type": "application/json" } });
    asked.push(url);
    if (url.endsWith("/cancel")) return new Response("{}", { status: 200, headers: { "content-type": "application/json" } });
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      end = () => c.close();
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const { container } = render(<StockOptimize source={source} conditions={{ ...conditions, parameters: { hold_days: 100, avoid: true } }} parameters={[{ name: "hold_days", kind: "Int", default: 100, range: { from: 50, to: 200 }, comment: "hold days" }, params[1]]} />);
  expect(own(container)).toContain("Moves the numbers that have a written search range (@range) (hold days) within that range.");
  fireEvent.click(screen.getByRole("button", { name: "Run automatically" }));
  await waitFor(() => expect(asked).toHaveLength(1));
  expect(await screen.findByText(/the start day is moved from 2021-12-01 to 2022-07-14 for this run/)).toBeTruthy();
  push({ type: "start", job: 7, total_runs: 32, max_runs: 64 });
  push({ type: "stage", stage: 0, points: 32, planned_runs: 64, instruments: 4000, sessions: 1215, evaluations: 32 * 4000 * 1215 });
  push({ type: "point", done: 1, planned_runs: 64, running_ms: 6000, remaining_ms: 378000,
    point: { name: "p02", stage: 0, values: { hold_days: 12 }, decision_days: 20, summary: { trades: { strategy: 40, expected: 40 }, mean_return: { strategy: 0.009, expected: 0.01, difference: -0.001 } } } });
  const progress = await screen.findByText(/1\/64/);
  expect(progress.closest("p")?.textContent).toContain("1/64 points done · about 6 min 18 s left (an estimate from the pace so far. The stages around the good places are counted with the largest number of points they may add)");
  const stage = screen.getByText(/amount to compute/);
  expect(stage.textContent).toBe("Points scattered over the range: amount to compute 156M (32 points × 4,000 instruments × 1,215 trading days)");
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  await waitFor(() => expect(asked).toContain("/api/qql/jobs/7/cancel"));
  expect(await screen.findByText(/It stops when the points running now have ended/)).toBeTruthy();
  push({ type: "error", error: { code: "QQL_CANCELLED", message: "stopped" } });
  end();
  expect(await screen.findByText("Stopped. The points done remain in the table below (no result page was made).")).toBeTruthy();
  expect(screen.getByLabelText("Finished points")).toBeTruthy();
  expect(rawKeysIn(own(container))).toEqual([]);
});

it("tells in the public demo that varying the numbers of a Japanese stock Strategy is not there, and leaves nothing to press", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    render(<StockOptimize source={source} conditions={conditions} parameters={params} />);
    expect(screen.getByRole("note")).toHaveTextContent("公開デモでは、値を振る試算はできません。");
    expect(screen.getByRole("button", { name: "おまかせで試算する" })).toBeDisabled();
    expect(screen.getByRole("status")).toHaveTextContent("公開デモでは値を振れません");
  } finally { setPublicDemo(false); }
});
