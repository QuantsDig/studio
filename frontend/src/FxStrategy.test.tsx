import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { FxTrialRunner, cryptoCostsWhy, hoursAfter } from "./FxStrategy";
import { readHours } from "./fxHours";
import { SyntheticContext } from "./showcase";
import { autoOf, holdFromOf } from "./FxVaryRunner";

afterEach(() => vi.unstubAllGlobals());
const setLang2 = () => import("./i18n").then(m => m.setLang("ja"));

const VARY = "値を振る（規則の数を動かして、良い所と効く数を探す）";
/** Opens 値を振る and takes the grid (おまかせ is the default). */
function openGrid() {
  openOwn();
  fireEvent.click(screen.getByRole("radio", { name: /格子/ }));
}
/** Opens 値を振る and chooses the ranges by hand (おまかせ is the default). */
function openOwn() {
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("radio", { name: /自分で決める/ }));
}

it("takes the AI's conditions, runs once with them, and tells the conditions it holds", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const told: unknown[] = [];
  const view = render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} onConditions={c => told.push(c)} />);
  view.rerender(<FxTrialRunner strategy={{ id: "s1", version: 1 }} onConditions={c => told.push(c)} ask={{ from: "2024-01-01", to: "2024-03-01", slippage_bps: 2, n: 1 }} />);
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]).toMatchObject({ query: { kind: "fx_trial", strategy: { id: "s1", version: 1 }, from: "2024-01-01", to: "2024-03-01", slippage_bps: 2 } });
  expect(screen.getByLabelText("期間の始まり")).toHaveValue("2024-01-01");
  expect(told.at(-1)).toEqual({ from: "2024-01-01", to: "2024-03-01", slippage_bps: 2 });
  await screen.findByRole("alert");
});

it("says the last day the trial judges entries on (the end of the period is not included; a trade entered is followed to its exit), in both languages, and follows the date typed", async () => {
  const { setLang } = await import("./i18n");
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 400, headers: { "content-type": "application/json" } })));
  try {
    const { container } = render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} />);
    fireEvent.change(screen.getByLabelText("期間の終わり"), { target: { value: "2026-12-29" } });
    expect(screen.getByText("新規に建てる判断は2026-12-28の足まで。建てた取引はその後も決済まで追います。")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("期間の終わり"), { target: { value: "2027-01-01" } });
    expect(screen.getByText("新規に建てる判断は2026-12-31の足まで。建てた取引はその後も決済まで追います。")).toBeInTheDocument();
    await act(async () => { setLang("en"); });
    expect(container.textContent).toContain("New entries are judged on bars up to 2026-12-31. A trade that was entered is followed to its exit after that.");
  } finally { await setLang2(); }
});

it("says why the trial cannot run in English too (the line beside the button, the bar's note, the costs and the hours)", async () => {
  const { setLang } = await import("./i18n");
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 400, headers: { "content-type": "application/json" } })));
  const guides: Array<string | undefined> = [];
  try {
    const { container } = render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} runAsk={0} onGuide={g => guides.push(g)} />);
    const slippage = screen.getByLabelText("slippage（bps）"), end = screen.getByLabelText("期間の終わり");
    fireEvent.change(slippage, { target: { value: "" } });
    expect(container.querySelector(".strategy-blocked")!.textContent).toBe("slippage は0以上1000以下の数で入れます");
    await act(async () => { setLang("en"); });
    expect(container.querySelector(".strategy-blocked")!.textContent).toBe("Enter slippage as a number from 0 to 1000");
    fireEvent.change(slippage, { target: { value: "0" } });
    fireEvent.change(end, { target: { value: "2000-01-01" } });
    expect(container.querySelector(".strategy-blocked")!.textContent).toBe("The end of the period must be after its start");
    expect(cryptoCostsWhy("", "4")).toBe("For crypto, enter the spread (bps) as a number from 0 up to, but not including, 10000 (an assumed BID/ASK gap)");
    expect(cryptoCostsWhy("10", "")).toBe("For crypto, enter the carry cost (bps/day) as a number from 0 to 100 (4 for 0.04% a day, 0 for none)");
    expect(readHours("x", "9:00", "")).toBe("Enter the entry hours as hour:minute, such as 9:00");
    expect(readHours("9:00", "9:00", "")).toBe("The start and the end of the entry hours are the same");
    expect(readHours("9:00", "5:30", "x")).toBe("Enter the time to close as hour:minute, such as 5:30");
  } finally { await setLang2(); }
});

it("writes the words of the trial section in English: the fields, the hours, the notes and the button", async () => {
  const { setLang } = await import("./i18n");
  vi.stubGlobal("fetch", vi.fn(async () => new Response("{}", { status: 400, headers: { "content-type": "application/json" } })));
  try {
    const { container } = render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} />);
    const before = container.textContent!;
    expect(before).toContain("期間の終わり（含まない）");
    expect(before).toContain("日本時間で数えます。BIDとASK");
    await act(async () => { setLang("en"); });
    const text = container.textContent!;
    expect(text).toContain("End of the period (not included)");
    expect(text).toContain("Slippage");
    expect(text).toContain("Hours to run");
    expect(text).toContain("Days are counted in Japan time. The gap between BID and ASK");
    expect(screen.getByRole("button", { name: "Run backtest" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "FX backtest" })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Hours to run"), { target: { value: "own" } });
    expect(container.textContent).toContain("Enter ");
    expect(screen.getByLabelText("Time to close (Japan time)")).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "9:00 to 5:30 the next day (close at 5:30)" })).toBeInTheDocument();
    // No Japanese is left in the section's own words (the glossary's term, in its own place, is not counted here).
    expect(container.textContent!.replace(/スリッページ|BID・ASK/g, "")).not.toMatch(/[\u3040-\u30ff\u4e00-\u9fff]/);
  } finally { await setLang2(); }
});

it("does not run when the bar's 試算する is pressed while a condition is unusable: the field takes the focus and the bar is told why, and nothing is kept to run later", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const guides: Array<string | undefined> = [];
  const view = (runAsk: number) => <FxTrialRunner strategy={{ id: "s1", version: 1 }} runAsk={runAsk} onGuide={g => guides.push(g)} />;
  const { rerender } = render(view(0));
  fireEvent.change(screen.getByLabelText("slippage（bps）"), { target: { value: "" } });
  rerender(view(1));
  await waitFor(() => expect(screen.getByLabelText("slippage（bps）")).toHaveFocus());
  await waitFor(() => expect(guides.at(-1)).toBe("slippage は0以上1000以下の数で入れます"));
  expect(bodies).toHaveLength(0);
  // Making it usable takes the line away, and the press is not kept: nothing runs by itself.
  fireEvent.change(screen.getByLabelText("slippage（bps）"), { target: { value: "0" } });
  await waitFor(() => expect(guides.at(-1)).toBeUndefined());
  await new Promise(resolve => setTimeout(resolve, 50));
  expect(bodies).toHaveLength(0);
  // The next press runs it.
  rerender(view(2));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]).toMatchObject({ query: { kind: "fx_trial", strategy: { id: "s1", version: 1 }, slippage_bps: 0 } });
});

it("says in plain words that the demo has no FX bars, not the Service's code", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ error: { code: "DEMO_ACTIVE", message: "合成データの間はQQLを使えません" } }), { status: 409, headers: { "content-type": "application/json" } })));
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} />);
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent("お試しの合成データのため、FXの試算はできません");
  expect(alert.textContent).not.toMatch(/DEMO_ACTIVE|QQL/);
});

it("on the synthetic data runs the one trial, says it is invented and kept nowhere, links no page, and keeps varying and crypto closed", async () => {
  const side = { trades: 1, wins: 1, losses: 0, win_rate: 1, sum_return: 0.001, mean_return: 0.001, median_return: 0.001, mean_win: 0.001, mean_loss: null,
    profit_factor: null, best: 0.001, worst: 0.001, max_drawdown: 0, mean_bars: 5, reasons: { STOP: 0, TAKE: 1, EXIT: 0, MAX_BARS: 0 } };
  const answer = { query_id: "q1", query: {}, code: "", elapsed_ms: 1, result_digest: "d",
    kind: "fx_trial", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "m5", summary: { all: side, long: side, short: null },
    columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return"], rows: [], total_rows: 1, truncated: false,
    bars_in_period: 100, bars_evaluated: 100, notes: [], trade_days: ["2026-12-01"], monthly: { columns: ["month", "trades", "sum_return", "sum_pips"], rows: [] },
    demo: { synthetic: true, kept: false, note: "合成の値の試算です。成績として扱えず、記録に残りません。" } };
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify(answer), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  const shown: unknown[] = [];
  const view = render(<SyntheticContext.Provider value={true}><FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} onShown={v => shown.push(v)} /></SyntheticContext.Provider>);
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  expect(await screen.findByText("合成の値の試算です。成績として扱えず、記録に残りません。")).toHaveAttribute("role", "note");
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial" });
  expect(screen.queryByRole("link", { name: /結果のページ/ })).toBeNull();
  expect(screen.queryByText("固定のリンク")).toBeNull();
  // The AI is told once the effect after the result ran (it may come a render after the note).
  await waitFor(() => expect(shown.at(-1)).toMatchObject({ data_is: "synthetic", kept: false }));
  // Varying is kept nowhere on it too (S2): open, and said once.
  fireEvent.click(screen.getByText(VARY));
  expect(screen.getByText(/合成データの値振りは記録に残りません/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "おまかせで試算する" })).toBeEnabled();
  view.unmount();
  // No crypto bars on the synthetic data: said before anything is sent.
  render(<SyntheticContext.Provider value={true}><FxTrialRunner rules={{ ...rules, asset: "gmo.crypto.btcjpy.m1" }} /></SyntheticContext.Provider>);
  expect(screen.getAllByText(/暗号資産の試算はできません/).length).toBeGreaterThan(0);
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
  expect(bodies).toHaveLength(1);
});

it("offers the made-up pair DIG/JPY to a pairless trial, sends its own asset, and varies it alone, kept nowhere", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url) === "/api/fx/pairs") return new Response(JSON.stringify({ pairs: [{ pair: "USD_JPY", held: true }, { pair: "XTS_JPY", held: false, synthetic: true, shown_as: "DIG/JPY" }], max_bars: 0, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    const body = JSON.parse(init!.body as string);
    bodies.push(body);
    // The made-up pair's sweep is kept nowhere: no run, no page.
    if (body.query.kind === "fx_trial_vary") return new Response([
      { type: "start", total_runs: 2, columns: ["fast_n", "trades", "sum_pips"] },
      { type: "rows", done: 2, rows: [[6, 3, 12], [12, 2, -4]] },
      { type: "done", result: { query_id: "q1", query: {}, code: "", elapsed_ms: 1, result_digest: "", total_runs: 2, demo: { synthetic: true, kept: false, note: "" } } },
    ].map(l => JSON.stringify(l) + "\n").join(""), { status: 200, headers: { "content-type": "application/x-ndjson" } });
    return new Response(JSON.stringify({ error: { code: "FX_SYNTHETIC_NOT_READY", message: "架空のペアの足はまだ入っていません" } }), { status: 409, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: null, frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner rules={rules} />);
  const pick = await screen.findByRole("combobox", { name: /ペア/ });
  await screen.findByRole("option", { name: "DIG/JPY（架空）" });
  fireEvent.change(pick, { target: { value: "XTS_JPY" } });
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("架空のペアの足はまだ入っていません");
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial", asset: "synth.fx.xtsjpy.m1" });
  fireEvent.click(screen.getByText(VARY));
  // Said once, and no other pair is offered beside it.
  expect(screen.getByText(/架空のペア DIG\/JPY の値振りは記録に残りません/)).toBeInTheDocument();
  expect(screen.queryByText(/ほかのペアも一緒に試す/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  expect(await screen.findByText(/2通りを試し終えました/)).toBeInTheDocument();
  expect(bodies[1].query).toMatchObject({ kind: "fx_trial_vary", asset: "synth.fx.xtsjpy.m1" });
  expect(bodies[1].query.assets).toBeUndefined();
  expect(screen.queryByRole("link", { name: "結果のページを開く" })).toBeNull();
  expect(screen.getAllByText(/記録に残りません/)).toHaveLength(1);
});

it("varies the numbers picked in the rules as one fx_trial_vary, lands the runs as they arrive, and links its page", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    // The rows come in two lines, the second cut in the middle of a line.
    const text = [
      { type: "start", total_runs: 6, columns: ["fast_n", "n1", "trades", "sum_pips"] },
      { type: "rows", done: 2, rows: [[8, 9, 3, 12], [8, 10, 2, -4]] },
      { type: "rows", done: 6, rows: [[12, 9, 3, 5], [12, 10, 1, 0], [16, 9, 4, 20], [16, 10, 2, -1]] },
      { type: "done", result: { run_id: "r7", query_id: "q7", query: {}, run_page: "/qql/run/r7", code: "", elapsed_ms: 1, result_digest: "" } },
    ].map(l => JSON.stringify(l) + "\n").join("");
    const cut = text.indexOf("[16, 9") > 0 ? text.indexOf("[16, 9") : text.indexOf("[16,9");
    const bytes = new TextEncoder();
    return new Response(new ReadableStream({ start(c) { c.enqueue(bytes.encode(text.slice(0, cut))); c.enqueue(bytes.encode(text.slice(cut))); c.close(); } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)", slow: "ema(m.close, 26)" }, long: { entry: "fast > slow & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  expect(screen.getByRole("button", { name: "値を振って試算する" })).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("checkbox", { name: /（9）$/ }));
  fireEvent.click(screen.getByRole("checkbox", { name: /（0\.002）$/ }));
  // A range for each, and the fineness at about 12 combinations: 3 × 2 × 2 (9〜10 holds only 2 whole numbers).
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最小" }), { target: { value: "8" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最大" }), { target: { value: "16" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "入り: m.hour と比べる数 の最小" }), { target: { value: "9" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "入り: m.hour と比べる数 の最大" }), { target: { value: "10" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "損切りの幅（値に対する比） の最小" }), { target: { value: "0.002" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "損切りの幅（値に対する比） の最大" }), { target: { value: "0.003" } });
  fireEvent.change(screen.getByRole("slider", { name: "細かさ" }), { target: { value: "3" } });
  expect(screen.getByText("3値（8, 12, 16）")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "12通りを試算する" }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toHaveAttribute("href", "/qql/run/r7");
  expect(screen.getByText(/6通りを試し終えました/)).toBeInTheDocument();
  await waitFor(() => expect(document.querySelector(".fx-vary-count")!.textContent).toBe("試した数6 / 6通り"));
  expect(screen.getByText(/いちばん大きいのは fast_n 16・n1 9（\+20\.0）/)).toBeInTheDocument();
  expect(bodies[0]).toMatchObject({ stream: true, query: { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m5",
    let: { fast: "ema(m.close, fast_n)", slow: "ema(m.close, 26)" }, long: { entry: "fast > slow & m.hour == n1", stop_loss: "stop_loss" },
    vary: [{ name: "fast_n", values: [8, 12, 16] }, { name: "n1", values: [9, 10] }, { name: "stop_loss", values: [0.002, 0.003] }] } });
  // A value that is not a number says why.
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最大" }), { target: { value: "8" } });
  expect(screen.getByText("fast の ema の期間: 最大は最小より大きくします")).toBeInTheDocument();
  // Finer: more values for each, up to the aim.
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最大" }), { target: { value: "80" } });
  fireEvent.change(screen.getByRole("slider", { name: "細かさ" }), { target: { value: "100" } });
  // As near the aim (10,000) as the whole numbers in the ranges allow, never over.
  const runs = Number(screen.getByRole("button", { name: /^(\d|,)+通りを試算する$/ }).textContent!.replace(/[^\d]/g, ""));
  expect(runs).toBeGreaterThan(9000);
  expect(runs).toBeLessThanOrEqual(10000);
});

it("varies up to six numbers, the bars held among them", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)", slow: "ema(m.close, 26)" },
    long: { entry: "fast > slow & m.hour == 9 & m.minute == 30", exit: null, stop_loss: 0.002, take_profit: 0.004, max_bars: 48 }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  expect(screen.getByText("持つ足の数の上限")).toBeInTheDocument();
  for (const n of ["12", "26", "9", "0.002", "0.004", "48"]) fireEvent.click(screen.getByRole("checkbox", { name: new RegExp(`（${n.replace(".", "\\.")}）$`) }));
  // The seventh cannot be picked.
  expect(screen.getByRole("checkbox", { name: /（30）$/ })).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: /通りを試算する$/ }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  const q = bodies[0].query as { long: { max_bars: unknown }; vary: { name: string; values: number[] }[] };
  expect(q.long.max_bars).toBe("max_bars");
  expect(q.vary.map(v => v.name)).toEqual(["fast_n", "slow_n", "n1", "stop_loss", "take_profit", "max_bars"]);
  expect(q.vary[5].values.every(Number.isInteger)).toBe(true);
});

it("searches by default: scatters points, reads the names, narrows to good places, checks them on a period kept back, and writes one back", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    const rows = Array.from({ length: 12 }, (_, i) => [0, 3 + i * 4, 0.001 + i / 10000, 10 + i, i % 3 ? i / 100 : -i / 100]);
    const t = (columns: string[], rows: unknown[][]) => ({ columns, rows });
    const text = [
      { type: "start", total_runs: 12, max_runs: 30, columns: ["stage", "fast_n", "stop_loss", "trades", "day_ratio"], job: 3 },
      { type: "rows", done: 12, rows },
      { type: "stage", stage: 1, runs: 2, around: [[43, 0.0021]] },
      { type: "rows", done: 14, rows: [[1, 41, 0.002, 30, 0.12], [1, 45, 0.0022, 31, 0.1]] },
      { type: "done", result: { run_id: "r9", query_id: "q9", query: {}, run_page: "/qql/run/r9", code: "", elapsed_ms: 1400, result_digest: "", total_runs: 14,
        effects: { by: "day_ratio", parts: 4, min_trades: 10, runs: 12, left_out: 0,
          all: { positive_share: 0.58, median: 0.02, part_medians: [], ranges: t(["name", "from", "to"], []) },
          names: t(["name", "width", "best_bin", "worst_bin", "agree", "parts_read"], [["fast_n", 0.09, 4, 0, 3, 4], ["stop_loss", 0.01, 1, 2, 1, 4]]),
          bins: t(["name", "bin", "from", "to", "runs", "median", "positive_share"], [["fast_n", 4, 40, 48, 3, 0.1, 1], ["fast_n", 0, 3, 12, 3, -0.05, 0], ["stop_loss", 1, 0.001, 0.0015, 3, 0.03, 0.6], ["stop_loss", 2, 0.0015, 0.002, 3, 0.01, 0.5]]),
          pairs: t(["a", "b", "width", "beyond_each", "agree", "parts_read", "least_runs"], []) },
        narrow: { by: "day_ratio", min_trades: 10, done: [{ stage: 1, around: 1, runs: 2, half_width: 0.05, edges: 0 }], edges: t(["stage", "name", "side", "value"], []),
          places: t(["run", "stage", "day_ratio", "near_median"], [[12, 1, 0.12, 0.08]]), alike: t(["run", "runs", "fast_n", "stop_loss"], [[12, 5, [38, 45], [0.0018, 0.0024]]]) },
        hold: { from: "2026-06-01", search_to: "2026-06-01", places: t(["run", "period", "trades", "wins", "losses", "sum_return", "day_ratio"], [[12, "search", 30, 20, 10, 0.012, 0.12], [12, "hold", 9, 3, 6, -0.005, -0.02]]),
          sample: { by: "day_ratio", min_trades: 10, runs: 12, left_out: 0, columns: ["period", "runs", "positive_share", "median"], rows: [["search", 12, 0.58, 0.02], ["hold", 12, 0.42, -0.01]], rank_corr: 0.21 },
          looks_before: { searched: 2, held: 0 } },
        tried_before: { queries: 1, runs: 400, added_at_most: 0, lines_unreadable: 0 } } },
    ].map(l => JSON.stringify(l) + "\n").join("");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null };
  const applied: unknown[] = [];
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} onApply={(numbers, hours) => { applied.push([numbers, hours]); }} />);
  openOwn();
  // Each number by what it means, the number itself beside.
  fireEvent.click(screen.getByRole("checkbox", { name: "fast の ema の期間（12）" }));
  fireEvent.click(screen.getByRole("checkbox", { name: /（0\.002）$/ }));
  expect(screen.getByRole("radio", { name: /おまかせで探す/ })).toBeChecked();
  expect(screen.getByText("範囲全体（3〜48の整数）")).toBeInTheDocument();
  // The stop button is on the screen before a run, not pressable yet.
  expect(screen.getByRole("button", { name: "止める" })).toBeDisabled();
  fireEvent.change(screen.getByLabelText("確かめる期間の始まり"), { target: { value: "2026-06-01" } });
  fireEvent.click(screen.getByRole("button", { name: /^最大 (\d|,)+通りを試算する$/ }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toBeInTheDocument();
  expect(bodies[0].query).toMatchObject({ daily: true, sample: { runs: 400, seed: 1 }, effects: { by: "day_ratio" }, narrow: { by: "day_ratio" }, hold: { from: "2026-06-01", all: true },
    vary: [{ name: "fast_n", from: 3, to: 48, whole: true }, { name: "stop_loss", from: 0.0005, to: 0.008 }] });
  expect(bodies[0].query.refine).toBeUndefined();
  // First, in plain numbers: the runs tried, and each place on the period searched beside the period kept back.
  const first = screen.getByRole("region", { name: "まず読む" });
  expect(first.textContent).toContain("今回 14通り試しました（この規則では以前にも 400通りまで）");
  const place = within(first).getByRole("row", { name: /所 1/ });
  expect(place.textContent).toContain("+1.20%（20勝10敗）");
  expect(place.textContent).toContain("-0.50%（3勝6敗）");
  expect(within(first).getByRole("row", { name: /範囲の点全体/ }).textContent).toContain("プラスだった点 58.0%（12点）プラスだった点 42.0%（12点）");
  // Then, folded, in reading order: the whole rule, the names that move it, the good places, the period kept back.
  const sections = ["まず読む", "規則全体の分布", "どの数が効くか", "良い所", "確かめた結果"].map(name => screen.getByRole("region", { name }));
  for (let i = 1; i < sections.length; i++) expect(sections[i - 1].compareDocumentPosition(sections[i]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(sections[1].textContent).toContain("58.0%");
  expect(sections[1].textContent).toContain("1回・400通り");
  expect(sections[2].querySelector("tbody tr")!.textContent).toContain("fast の ema の期間");
  expect(sections[3].textContent).toContain("fast の ema の期間 41（38〜45）");
  expect(sections[3].textContent).toContain("同じくらい良かった通り 5");
  expect(sections[4].textContent).toContain("相関: +0.21");
  // Written back only on a second press; the numbers go to the caller.
  fireEvent.click(screen.getByRole("button", { name: "この値を規則に戻す" }));
  fireEvent.click(screen.getByRole("button", { name: "書き換える" }));
  expect(applied).toEqual([[[{ text: "12", value: 41 }, { text: "0.002", value: 0.002 }], undefined]]);
  expect(screen.getByText(/規則に戻しました: fast の ema の期間 → 41/)).toBeInTheDocument();
});

it("shows the runs tried on several pairs before any row comes, and says none came when stopped then", async () => {
  let push: (line: unknown) => void = () => {}, close = () => {};
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/cancel")) {
      push({ type: "error", error: { code: "QQL_CANCELLED", message: "止めました" } });
      close();
      return new Response(JSON.stringify({ cancelled: true }), { status: 200, headers: { "content-type": "application/json" } });
    }
    const bytes = new TextEncoder();
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      close = () => c.close();
      push({ type: "start", total_runs: 6, columns: ["fast_n", "trades", "sum_pips"], job: 7 });
      push({ type: "tried", tried: 5, pairs: 2 });
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: /通りを試算する$/ }));
  expect(await screen.findByText(/2ペアでは、どの通りも全ペアで試し終えてから届きます。いま 5 \/ 12回（通り×ペア）/)).toBeInTheDocument();
  expect((screen.getByRole("progressbar", { name: "ペアごとに試した数" }) as HTMLProgressElement).value).toBe(5);
  await waitFor(() => expect(screen.getByRole("button", { name: "止める" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "止める" }));
  expect(await screen.findByText(/どの通りも届く前に止めました（5回まで試していましたが、2ペアの通りは全ペアを試し終えてから届くため、図はありません）/)).toBeInTheDocument();
  expect(screen.queryByText(/0 \/ 6通りを試したところ/)).toBeNull();
});

it("stops a vary run when asked, and says how many runs it tried", async () => {
  const urls: string[] = [];
  let push: (line: unknown) => void = () => {}, close = () => {};
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    urls.push(String(url));
    if (String(url).endsWith("/cancel")) {
      push({ type: "error", error: { code: "QQL_CANCELLED", message: "止めました" } });
      close();
      return new Response(JSON.stringify({ cancelled: true }), { status: 200, headers: { "content-type": "application/json" } });
    }
    const bytes = new TextEncoder();
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      close = () => c.close();
      push({ type: "start", total_runs: 6, columns: ["fast_n", "trades", "sum_pips"], job: 7 });
      push({ type: "rows", done: 2, rows: [[8, 3, 12], [12, 2, -4]] });
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: /通りを試算する$/ }));
  await waitFor(() => expect(screen.getByRole("button", { name: "止める" })).toBeEnabled());
  // A grid has no stages to finish early.
  expect(screen.queryByRole("button", { name: "ここまでで切り上げる" })).toBeNull();
  // The largest so far moves on while runs arrive: it is chosen once they are all in.
  expect(screen.getByText("（終わると選べます）")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "この通りを選ぶ" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "止める" }));
  expect(await screen.findByText(/2 \/ 6通りを試したところで止めました/)).toBeInTheDocument();
  expect(urls).toContain("/api/qql/jobs/7/cancel");
  // No page (the Service keeps no result of a run stopped), no error said.
  expect(screen.queryByRole("link", { name: "結果のページを開く" })).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByRole("button", { name: "止める" })).toBeDisabled();
});

it("says nothing wrong when 止める comes as the run ends on its own, and says it ended first", async () => {
  // The run is done at the Service when the stop arrives: the stop is refused as not found, the run's end follows.
  let push: (line: unknown) => void = () => {}, close = () => {};
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/cancel")) {
      push({ type: "rows", done: 6, rows: [[16, 1, 3], [20, 1, 1], [24, 0, 0], [28, 0, 0]] });
      push({ type: "done", result: { run_id: "r5", query_id: "q5", query: {}, run_page: "/qql/run/r5", code: "", elapsed_ms: 1, result_digest: "", total_runs: 6 } });
      close();
      return new Response(JSON.stringify({ error: { code: "QQL_JOB_NOT_FOUND", message: "その番号の実行は、いま流れていません（終わったか、番号が違います）" } }), { status: 404, headers: { "content-type": "application/json" } });
    }
    const bytes = new TextEncoder();
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      close = () => c.close();
      push({ type: "start", total_runs: 6, columns: ["fast_n", "trades", "sum_pips"], job: 8 });
      push({ type: "rows", done: 2, rows: [[8, 3, 12], [12, 2, -4]] });
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: /通りを試算する$/ }));
  await waitFor(() => expect(screen.getByRole("button", { name: "止める" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "止める" }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toHaveAttribute("href", "/qql/run/r5");
  expect(screen.getByText(/止める前に、6通りを試し終えました/)).toBeInTheDocument();
  await act(async () => { await new Promise(r => setTimeout(r, 20)); });
  expect(screen.queryByRole("alert")).toBeNull();
});

it("says the error a vary run stops with partway", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => {
    const text = [{ type: "start", total_runs: 2, columns: ["fast_n", "trades", "sum_pips"] }, { type: "rows", done: 1, rows: [[8, 3, 12]] },
      { type: "error", error: { code: "QQL_TOO_LARGE", message: "大きすぎます" } }].map(l => JSON.stringify(l)).join("\n");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: "46通りを試算する" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("大きすぎます（QQL_TOO_LARGE）");
  expect(screen.getByText(/届いた通りから描いています（1 \/ 2通り）/)).toBeInTheDocument();
});

it("writes the hours chosen into the trial and the vary, and says why typed hours cannot be used", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.fx.nzdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner rules={rules} />);
  // None at first: the query has no hours.
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query.hours).toBeUndefined();
  fireEvent.change(screen.getByRole("combobox", { name: "動かす時間帯" }), { target: { value: "0900-0530" } });
  expect(screen.getByText(/9:00〜翌5:30に建て、5:30に手じまいます/)).toBeInTheDocument();
  expect(screen.getByText(/このペアには「9:00〜翌2:30（2:30に手じまい）」の例もあります/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1].query.hours).toEqual({ entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" });
  // Typed hours.
  fireEvent.change(screen.getByRole("combobox", { name: "動かす時間帯" }), { target: { value: "own" } });
  fireEvent.change(screen.getByRole("textbox", { name: "入りの始まり（日本時間）" }), { target: { value: "21:00" } });
  fireEvent.change(screen.getByRole("textbox", { name: "入りの終わり（日本時間）" }), { target: { value: "2:00" } });
  fireEvent.change(screen.getByRole("textbox", { name: "手じまいの時刻（日本時間）" }), { target: { value: "" } });
  expect(screen.getByText(/21:00〜翌2:00に建てます/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(3));
  expect(bodies[2].query.hours).toEqual({ entry_jst: [["21:00", "02:00"]] });
  // The vary takes the same hours.
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: "46通りを試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(4));
  expect(bodies[3].query).toMatchObject({ kind: "fx_trial_vary", hours: { entry_jst: [["21:00", "02:00"]] } });
  // A time of the hours can be varied too: its name written in its place, the values in minutes from 00:00, five minutes apart.
  fireEvent.click(screen.getByRole("checkbox", { name: /（21:00）$/ }));
  expect(screen.getByRole("textbox", { name: "入りの始まり（日本時間） の最小" })).toHaveValue("19:00");
  fireEvent.change(screen.getByRole("textbox", { name: "入りの始まり（日本時間） の最大" }), { target: { value: "21:00" } });
  fireEvent.click(screen.getByRole("button", { name: /通りを試算する$/ }));
  await waitFor(() => expect(bodies).toHaveLength(5));
  const timed = bodies[4].query as { hours: unknown; vary: { name: string; values: number[] }[] };
  expect(timed.hours).toEqual({ entry_jst: [["entry_start_min", "02:00"]] });
  const minutes = timed.vary.find(v => v.name === "entry_start_min")!.values;
  expect(minutes[0]).toBe(1140);
  expect(minutes[minutes.length - 1]).toBe(1260);
  expect(minutes.every(m => m % 5 === 0)).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "入りの始まり（日本時間） の最大" }), { target: { value: "18:00" } });
  expect(screen.getByText("入りの始まり（日本時間）: 最大は最小より後の時刻にします（日をまたぐ範囲は振れません）")).toBeInTheDocument();
  fireEvent.change(screen.getByRole("textbox", { name: "入りの終わり（日本時間）" }), { target: { value: "25:00" } });
  expect(screen.getAllByText("入りの時間帯は 9:00 のように時:分で入れます")[0]).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "試算する" })).toBeDisabled();
});

it("refines when asked: sends refine, counts every stage into the runs tried, and marks the later stages apart", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    const text = [
      { type: "start", total_runs: 3, max_runs: 40, columns: ["stage", "fast_n", "trades", "sum_pips"] },
      { type: "rows", done: 3, rows: [[0, 8, 30, 12], [0, 12, 30, 40], [0, 16, 30, -4]] },
      { type: "stage", stage: 1, runs: 2, around: [[12]] },
      { type: "rows", done: 5, rows: [[1, 10, 30, 25], [1, 14, 30, 33]] },
      { type: "done", result: { run_id: "r8", query_id: "q8", query: {}, run_page: "/qql/run/r8", code: "", elapsed_ms: 1, result_digest: "", total_runs: 5 } },
    ].map(l => JSON.stringify(l)).join("\n");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)", slow: "ema(m.close, 26)" }, long: { entry: "fast > slow", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最小" }), { target: { value: "8" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "fast の ema の期間 の最大" }), { target: { value: "16" } });
  fireEvent.change(screen.getByRole("slider", { name: "細かさ" }), { target: { value: "0" } });
  fireEvent.click(screen.getByRole("radio", { name: "自動で細かく（良い所の周りをもう一度振る）" }));
  fireEvent.change(screen.getByRole("combobox", { name: "細かくする回数" }), { target: { value: "1" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "選ぶ通りの取引の下限" }), { target: { value: "25" } });
  fireEvent.click(screen.getByRole("button", { name: /^最大 (\d|,)+通りを試算する$/ }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toHaveAttribute("href", "/qql/run/r8");
  expect(screen.getByText(/5通りを試し終えました：最初 3 \+ 細かく 2/)).toBeInTheDocument();
  await waitFor(() => expect(document.querySelector(".fx-vary-count")!.textContent).toBe("試した数5 / 5通り最初 3 + 細かく 2"));
  expect(screen.getByText(/いちばん大きいのは fast_n 12（\+40\.0）/)).toBeInTheDocument();
  expect(screen.getByText(/自動で細かくした通り/)).toBeInTheDocument();
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial_vary", refine: { by: "sum_pips", stages: 1, around: 3, min_trades: 25 } });
  // The grid and every stage at its most over 10,000: refused here before sending.
  fireEvent.click(screen.getByRole("checkbox", { name: /（26）$/ }));
  fireEvent.change(screen.getByRole("spinbutton", { name: "slow の ema の期間 の最大" }), { target: { value: "2000" } });
  fireEvent.change(screen.getByRole("slider", { name: "細かさ" }), { target: { value: "100" } });
  expect(screen.getByText(/細かくする分を合わせると最大 .*通りで、10,000通りを超えます/)).toBeInTheDocument();
});

it("says the time left while the runs arrive, at their pace so far (2026-12-06: no fixed seconds)", async () => {
  // Each read of the clock 10 s on: the start, then a quarter of the runs.
  let clock = 0;
  vi.spyOn(Date, "now").mockImplementation(() => (clock += 10_000));
  vi.stubGlobal("fetch", vi.fn(async () => {
    const lines = [
      { type: "start", job: 7, total_runs: 46, columns: ["fast_n", "trades", "sum_pips"] },
      { type: "rows", done: 12, rows: Array.from({ length: 12 }, (_, i) => [i + 1, 30, i]) },
    ].map(l => JSON.stringify(l) + "\n").join("");
    // The stream stays open: the runs after these are still being tried.
    const body = new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode(lines)); } });
    return new Response(body, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: "46通りを試算する" }));
  // 12 of 46 in the time from the start to the rows: 34 more at that pace.
  expect(await screen.findByText(/届いた通りから描いています（12 \/ 46通り）。残り 約\d+秒（ここまでの速さから）。/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "止める" })).toBeEnabled();
});

it("leaves refine out of the query when it is off", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByRole("button", { name: "46通りを試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query.refine).toBeUndefined();
});

it("tries the runs on other pairs together, chooses again stretch by stretch and sets the largest beside chance, in numbers only", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url) === "/api/fx/pairs") return new Response(JSON.stringify({ pairs: [{ pair: "USD_JPY", held: true }, { pair: "EUR_JPY", held: true }, { pair: "GBP_JPY", held: false }], max_bars: 0, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    bodies.push(JSON.parse(init!.body as string));
    const tally = (r: number, t: number) => ({ trades: t, sum_return: r, mean_return: r / t });
    const text = [
      { type: "start", total_runs: 2, columns: ["fast_n", "trades", "sum_return", "positive_pairs", "pairs_traded"] },
      { type: "rows", done: 2, rows: [[8, 30, 0.012, 2, 2], [16, 30, -0.004, 1, 2]] },
      { type: "done", result: { run_id: "r9", query_id: "q9", query: {}, run_page: "/qql/run/r9", code: "", elapsed_ms: 1, result_digest: "", total_runs: 2,
        roll: { total: { steps: 12, picked_steps: 10, kept_steps: 1, idle_steps: 1, switches: 4, chained: tally(0.003, 40), fixed: tally(0.005, 42), runs_median: tally(0.001, 41), best_run: tally(0.012, 30) } },
        chance: { by: "sum_return", draws: 1000, block: 5, max: { observed: 0.012, chance_median: 0.009, chance_p95: 0.016, share_at_least: 0.31 } } } },
    ].map(l => JSON.stringify(l)).join("\n");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByText(/ほかのペアも一緒に試す/));
  fireEvent.click(await screen.findByRole("checkbox", { name: "EUR/JPY" }));
  expect(screen.getByRole("checkbox", { name: "USD/JPY" })).toBeDisabled();
  expect(screen.queryByRole("checkbox", { name: "GBP/JPY" })).toBeNull();
  fireEvent.click(screen.getByRole("radio", { name: "選び直して確かめる" }));
  fireEvent.change(screen.getByRole("combobox", { name: "選ぶのに使う日" }), { target: { value: "all" } });
  fireEvent.change(screen.getByRole("spinbutton", { name: "選び直す通りの取引の下限" }), { target: { value: "10" } });
  fireEvent.click(screen.getByRole("checkbox", { name: "偶然で出る最大と比べる" }));
  fireEvent.click(screen.getByRole("button", { name: /^(\d|,)+通りを試算する$/ }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toBeInTheDocument();
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial_vary", assets: ["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"],
    roll: { learn: "all", apply: 5, by: "sum_return", min_trades: 10 }, chance: { by: "sum_return" } });
  expect(bodies[0].query.asset).toBeUndefined();
  const roll = screen.getByRole("region", { name: "選び直した場合" });
  expect(Array.from(roll.querySelectorAll("dt")).map(d => d.textContent)).toEqual(["選び直した場合", "最初の通りに固定した場合", "全通りの中央", "後から見た最大"]);
  expect(roll.textContent).toContain("選び直した場合0.30%");
  expect(roll.textContent).not.toContain("pips");
  expect(roll.textContent).toContain("12区間のうち、選んだ区間 10・選べず前の通りを続けた区間 1・まだ選べず建てなかった区間 1。選んだ通りが替わったのは 4回。");
  const chance = screen.getByRole("region", { name: "偶然で出る最大" });
  expect(chance.textContent).toContain("偶然で出る最大の中央0.90%");
  expect(chance.textContent).toContain("偶然で出る最大の95%点1.60%");
  expect(chance.textContent).toContain("偶然が実際の最大以上になった割合31.0%");
  // The terrain starts on the returns (the rows have no pips).
  expect(screen.getByRole("combobox", { name: "高さ" })).toHaveValue("sum_return");
});

it("keeps a year back to check on when the period is two years or more, else its last third", () => {
  expect(holdFromOf("2024-01-01", "2026-01-01")).toBe("2025-01-01");
  expect(holdFromOf("2026-01-01", "2026-04-01")).toBe("2026-03-02");
  expect(holdFromOf("2026-01-01", "2026-01-01")).toBeUndefined();
});

it("writes the times of a place back into the trial's hours", () => {
  expect(hoursAfter({ entry_jst: [["09:00", "05:30"]], flat_jst: "05:30" }, [{ text: "05:30", value: 300 }])).toEqual({ entry_jst: [["09:00", "05:00"]], flat_jst: "05:00" });
});

it("folds the numbers inside the expressions when there are many, keeps the named ones out, and finds one by its words", () => {
  const terms = Array.from({ length: 14 }, (_, i) => `m.close > ${i + 100}`).join(" & ");
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: terms, exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} described={{ parameters: [{ name: "fast_len", value: 12, comment: "速い平均の足の数" }] }} />);
  openOwn();
  expect(screen.getByRole("checkbox", { name: "速い平均の足の数（12）" })).toBeVisible();
  expect(screen.getByRole("checkbox", { name: /（0\.002）$/ })).toBeVisible();
  expect(screen.getByText("式の中のほかの数（14個）")).toBeInTheDocument();
  fireEvent.click(screen.getByText("式の中のほかの数（14個）"));
  fireEvent.change(screen.getByRole("searchbox", { name: "数をさがす" }), { target: { value: "113" } });
  const rest = document.querySelector(".fx-vary-rest tbody")!;
  expect(rest.querySelectorAll("tr")).toHaveLength(1);
  expect(rest.textContent).toContain("113");
});

it("gives how long a run may take from the last run in this browser, and says it has none before the first", () => {
  localStorage.clear();
  vi.restoreAllMocks();
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  const first = render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openOwn();
  expect(screen.getByText(/かかる時間の目安は、1回流すと次から出ます/)).toBeInTheDocument();
  first.unmount();
  localStorage.setItem("qrp.fx-vary.speed", JSON.stringify({ runs: 100, ms: 20_000, pairs: 1 }));
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openOwn();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  // おまかせ 400 points with the period kept back and every point checked: at most 1,203 runs, 0.2 s each.
  expect(screen.getByText(/かかる時間の目安: 約4分（前回 100通りを 20秒で試した速さから/)).toBeInTheDocument();
  expect(screen.queryByText(/前回は最大/)).toBeNull();
  localStorage.clear();
  vi.restoreAllMocks();
});

it("says when the last run ended short of its most, beside the estimate counted at the most", () => {
  localStorage.setItem("qrp.fx-vary.speed", JSON.stringify({ runs: 120, ms: 400, pairs: 1, max: 1_600 }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  openOwn();
  expect(screen.getByText(/最大の通りで数えています。前回は最大 1,600通りのうち 120通りで終わりました）/)).toBeInTheDocument();
  localStorage.clear();
  vi.restoreAllMocks();
});

it("puts the first place's trades beside the points once a single pair's おまかせ ends, not the largest point's", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    bodies.push(body);
    if (!body.stream) return new Response(JSON.stringify({ run_id: "t1", query_id: "t", run_page: "/qql/run/t1", code: "", elapsed_ms: 1, result_digest: "",
      columns: ["entry_time", "side", "entry_price", "exit_time", "exit_price", "reason", "bars", "return", "pips"], rows: [], total_rows: 0 }), { status: 200, headers: { "content-type": "application/json" } });
    const written = { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, fast_n)" }, long: { entry: "m.close > fast", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null,
      from: "2024-01-01", to: "2024-12-31", slippage_bps: 0, vary: [{ name: "fast_n", from: 6, to: 24, whole: true }], sample: { runs: 2, seed: 1 } };
    const text = [
      { type: "start", total_runs: 2, columns: ["stage", "fast_n", "trades", "sum_pips"], job: 1 },
      { type: "rows", done: 2, rows: [[0, 9, 30, 12], [0, 20, 30, 8]] },
      { type: "done", result: { run_id: "r1", query_id: "q1", query: written, pair: "USD_JPY", run_page: "/qql/run/r1", code: "", elapsed_ms: 10, result_digest: "", total_runs: 2,
        narrow: { by: "sum_pips", min_trades: 20, done: [], edges: { columns: [], rows: [] }, places: { columns: ["run", "stage", "sum_pips", "near_median"], rows: [[1, 0, 8, 6]] } } } },
    ].map(l => JSON.stringify(l) + "\n").join("");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner varyRules={rules} rules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  // Nothing pressed: the search's first place (not the largest point) is tried by itself (its names put back as numbers), beside the points.
  await waitFor(() => expect(bodies.some(b => b.query.kind === "fx_trial")).toBe(true), { timeout: 3000 });
  const trial = bodies.find(b => b.query.kind === "fx_trial")!.query;
  expect(trial.let).toEqual({ fast: "ema(m.close, (20))" });
  expect(trial.vary).toBeUndefined();
  expect(within(await screen.findByRole("region", { name: "選んだ通り" })).getByRole("heading")).toHaveTextContent("良い所 1（周りと合わせた中央値で選んだ所）");
});

it("runs the two names that tell most on a grid after a search when asked, the others held at the first place, and draws it as a terrain", async () => {
  const bodies: { query: Record<string, unknown>; stream?: boolean }[] = [];
  const t = (columns: string[], rows: unknown[][]) => ({ columns, rows });
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    bodies.push(body);
    if (!body.stream) return new Response(JSON.stringify({ run_id: "t1", query_id: "t", run_page: "/qql/run/t1", code: "", elapsed_ms: 1, result_digest: "", columns: ["entry_time", "pips"], rows: [], total_rows: 0 }), { status: 200 });
    const lines = body.query.auto ? [
      { type: "start", total_runs: 2, columns: ["stage", "a", "b", "c", "trades", "sum_pips"], job: 1 },
      { type: "rows", done: 2, rows: [[0, 9, 0.5, 30, 30, 12], [0, 20, 1.5, 40, 30, 8]] },
      { type: "done", result: { run_id: "r1", query_id: "q1", pair: "USD_JPY", run_page: "/qql/run/r1", code: "", elapsed_ms: 10, result_digest: "", total_runs: 2,
        query: { kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { f: "ema(m.close, a)" }, long: { entry: "m.close > f + b", exit: null, stop_loss: null, take_profit: null, max_bars: "c" }, short: null,
          from: "2024-01-01", to: "2025-01-01", slippage_bps: 0, vary: [{ name: "a", from: 5, to: 30, whole: true }, { name: "b", from: 0.5, to: 1.5 }, { name: "c", from: 10, to: 60, whole: true }],
          sample: { runs: 2, seed: 1 }, effects: {}, narrow: {}, hold: { from: "2024-10-01" } },
        effects: { by: "sum_pips", runs: 2, left_out: 0, all: { positive_share: 1, median: 10, ranges: t([], []) }, names: t(["name", "width"], [["a", 3], ["b", 1], ["c", 9]]), bins: t([], []), pairs: t([], []) },
        narrow: { by: "sum_pips", min_trades: 20, done: [], edges: t([], []), places: t(["run", "stage", "sum_pips", "near_median"], [[1, 0, 8, 6]]) } } },
    ] : [
      { type: "start", total_runs: 4, columns: ["c", "a", "trades", "sum_pips"], job: 2 },
      { type: "rows", done: 4, rows: [[10, 5, 20, 1], [10, 30, 20, 2], [60, 5, 20, -1], [60, 30, 20, 3]] },
      { type: "done", result: { run_id: "r2", query_id: "q2", pair: "USD_JPY", run_page: "/qql/run/r2", code: "", elapsed_ms: 10, result_digest: "", total_runs: 4 } },
    ];
    return new Response(lines.map(l => JSON.stringify(l) + "\n").join(""), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { f: "ema(m.close, 12)" }, long: { entry: "m.close > f + 1", exit: null, stop_loss: null, take_profit: null, max_bars: 30 }, short: null };
  render(<FxTrialRunner varyRules={rules} rules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  // Nothing more runs by itself (a slice would count in the runs tried): one press of 地形を描く.
  fireEvent.click(await screen.findByRole("button", { name: "地形を描く" }));
  // The widest two (c, a) on a grid over the period searched; b held at the first place's value (run 1: 1.5).
  await waitFor(() => expect(bodies.filter(b => b.stream)).toHaveLength(2));
  const slice = bodies.filter(b => b.stream)[1].query;
  expect(slice).toMatchObject({ kind: "fx_trial_vary", to: "2024-10-01", let: { f: "ema(m.close, a)" }, long: { entry: "m.close > f + (1.5)", max_bars: "c" } });
  expect((slice.vary as { name: string }[]).map(v => v.name)).toEqual(["c", "a"]);
  expect(slice.sample).toBeUndefined();
  const terrain = await screen.findByRole("region", { name: "効く2つの地形" });
  expect(within(terrain).getByRole("heading", { name: "効く2つの地形: c × a" })).toBeInTheDocument();
  expect(within(terrain).getByRole("button", { name: "b（1.5 で止めている）を奥の軸に入れる" })).toBeInTheDocument();
  await waitFor(() => expect(within(terrain).getByRole("img", { name: /cとaごとの/ })).toBeInTheDocument());
});

it("optimizes with nothing chosen (おまかせ), or only the numbers chosen, the ranges decided by the Service, and says what it moved", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    const t = (columns: string[], rows: unknown[][]) => ({ columns, rows });
    const text = [
      { type: "start", total_runs: 2, max_runs: 4, columns: ["stage", "fast_n", "trades", "day_ratio"], job: 1 },
      { type: "rows", done: 2, rows: [[0, 9, 30, 0.1], [0, 20, 30, -0.1]] },
      { type: "done", result: { run_id: "r1", query_id: "q1", query: {}, run_page: "/qql/run/r1", code: "", elapsed_ms: 10, result_digest: "", total_runs: 2,
        // The shape the Service writes (fx_trial_auto.rs): tables of columns and rows.
        auto: { names: t(["name", "value", "from", "to", "whole", "places"], [["fast_n", 12, 6, 24, true, ["let.fast"]]]),
          left_out: t(["name", "value", "places", "why"], [["n1", 9, ["long.entry"], "時刻と比べる数"]]), names_from: "rules", runs: 80, seed: 1, by: "day_ratio", hold_from: null },
        narrow: { by: "day_ratio", min_trades: 10, done: [{ stage: 1, around: 1, runs: 0, half_width: 0.1, edges: 0 }], edges: t([], []), places: t(["run", "stage", "day_ratio", "near_median"], [[0, 0, 0.1, 0.05]]) } } },
    ].map(l => JSON.stringify(l) + "\n").join("");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: null, max_bars: null }, short: null };
  const applied: unknown[] = [];
  const view = render(<FxTrialRunner varyRules={rules} rules={rules} onApply={numbers => { applied.push(numbers); }} />);
  fireEvent.click(screen.getByText(VARY));
  // おまかせ is the default: nothing to choose.
  expect(screen.getByRole("radio", { name: /おまかせで最適化/ })).toBeChecked();
  expect(screen.queryByRole("checkbox", { name: /（12）$/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toBeInTheDocument();
  expect(bodies[0].query).toEqual({ kind: "fx_trial_vary", asset: "gmo.fx.usdjpy.m1", frame: "m5", let: rules.let, long: rules.long, short: null,
    from: expect.any(String), to: expect.any(String), slippage_bps: 0, auto: {} });
  expect(screen.getByText(/おまかせで動かした数: fast の ema の期間（6〜24）/)).toBeInTheDocument();
  fireEvent.click(screen.getByText("動かさなかった数（1個）"));
  expect(screen.getByText("入り: m.hour と比べる数（9）: 時刻と比べる数")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "この値を規則に戻す" }));
  fireEvent.click(screen.getByRole("button", { name: "書き換える" }));
  expect(applied).toEqual([[{ text: "12", value: 9 }]]);
  // Only the numbers chosen: their names written in, given as parameters; the period kept back can be left out.
  fireEvent.click(screen.getByRole("radio", { name: /選んだ数だけ最適化/ }));
  expect(screen.getByRole("button", { name: "選んだ数で試算する" })).toBeDisabled();
  fireEvent.click(screen.getByRole("checkbox", { name: /（0\.002）$/ }));
  fireEvent.click(screen.getByRole("checkbox", { name: /確かめる期間を残す/ }));
  fireEvent.click(screen.getByRole("button", { name: "選んだ数で試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1].query).toMatchObject({ long: { stop_loss: "stop_loss" }, auto: { parameters: [{ name: "stop_loss", value: 0.002 }], hold: false } });
  view.unmount();
  // A saved version is named by its id: the Service reads its $名前 and @range.
  render(<FxTrialRunner strategy={{ id: "s9", version: 3 }} varyRules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(3));
  expect(bodies[2].query).toMatchObject({ kind: "fx_trial_vary", strategy: { id: "s9", version: 3 }, asset: "gmo.fx.usdjpy.m1", auto: {} });
  expect(bodies[2].query.let).toBeUndefined();
});

it("reads the decided names and the numbers left out from the tables the Service writes, unnamed ones too", () => {
  // As fx_trial_auto::expand writes it (captured from its test query, 2026-12-04).
  const decided = autoOf({"by":"day_ratio","hold_from":"2024-08-01","left_out":{"columns":["name","value","places","why"],"rows":[[null,9.0,["let push"],"時刻・曜日・暦と比べる数は、自動では振りません"],[null,1.0,["long.entry"],"0 と 1 は式の形の一部として扱います"],[null,0.0,["long.entry"],"0 と 1 は式の形の一部として扱います"],["max_bars",24.0,["long.max_bars"],"一度に振る名前は6つまでです（auto の names で選べます）"],[null,16.0,["short.entry"],"時刻・曜日・暦と比べる数は、自動では振りません"],["n2",2.5,["short.take_profit"],"一度に振る名前は6つまでです（auto の names で選べます）"]]},"names":{"columns":["name","value","from","to","whole","places"],"rows":[["fast_n",12.0,6.0,24.0,true,["let fast"]],["push_n",20.0,10.0,40.0,true,["let push"]],["push_n2",1.5,0.75,3.0,false,["let push"]],["slow_n",48.0,24.0,96.0,true,["let slow"]],["n1",150.25,75.12,300.5,false,["long.entry"]],["stop_loss",0.004,0.002,0.008,false,["long.stop_loss","short.stop_loss"]]]},"names_from":"rules","runs":240,"seed":1});
  expect(decided!.names.map(n => [n.name, n.value, n.from, n.to, n.whole])).toEqual([["fast_n", 12, 6, 24, true], ["push_n", 20, 10, 40, true], ["push_n2", 1.5, 0.75, 3, false], ["slow_n", 48, 24, 96, true], ["n1", 150.25, 75.12, 300.5, false], ["stop_loss", 0.004, 0.002, 0.008, false]]);
  expect(decided!.left_out).toHaveLength(6);
  expect(decided!.left_out![0]).toEqual({ name: null, value: 9, places: ["let push"], why: "時刻・曜日・暦と比べる数は、自動では振りません" });
  expect(autoOf(undefined)).toBeUndefined();
});

it("runs in the script's hours(…): shows them instead of the choice, leaves them out of a query naming the saved Strategy, and keeps their times still", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const hours = { entry_jst: [["09:00", "15:00"]] as [string, string][], flat_jst: "05:30" };
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null, hours };
  const view = render(<FxTrialRunner strategy={{ id: "s1", version: 2 }} varyRules={rules} />);
  expect(screen.queryByRole("combobox", { name: "動かす時間帯" })).toBeNull();
  expect(screen.getByText("動かす時間帯: script の hours(…) のとおり")).toBeInTheDocument();
  expect(screen.getByText(/9:00〜15:00に建て、5:30に手じまいます/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial", strategy: { id: "s1", version: 2 } });
  expect(bodies[0].query.hours).toBeUndefined();
  // おまかせ names the saved Strategy too: no hours written.
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1].query).toMatchObject({ kind: "fx_trial_vary", strategy: { id: "s1", version: 2 } });
  expect(bodies[1].query.hours).toBeUndefined();
  // Choosing by hand: the times are not offered (they belong to the script), the rules go as they are with their hours.
  fireEvent.click(screen.getByRole("radio", { name: /自分で決める/ }));
  expect(screen.queryByRole("checkbox", { name: /（09:00）$/ })).toBeNull();
  view.unmount();
  // Rules being edited go as they are, with the script's hours in the query.
  render(<FxTrialRunner rules={rules} />);
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(3));
  expect(bodies[2].query.hours).toEqual(hours);
});

it("says the ranges are decided when only the numbers are chosen, and asks for them by hand otherwise", () => {
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner rules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("radio", { name: /選んだ数だけ/ }));
  expect(screen.getByText(/動かす数に印を付けます（範囲は今の値の半分〜2倍で決めてもらいます）/)).toBeInTheDocument();
  expect(screen.queryByText(/範囲を入れます/)).toBeNull();
  fireEvent.click(screen.getByRole("radio", { name: /自分で決める/ }));
  expect(screen.getByText(/動かす数に印を付け、範囲を入れます（初めは今の値の4分の1〜4倍/)).toBeInTheDocument();
});

it("goes on until finished early when asked, and says the stages it finished at", async () => {
  const urls: string[] = [], bodies: { query: Record<string, unknown>; stream?: boolean }[] = [];
  let push: (line: unknown) => void = () => {}, close = () => {};
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    urls.push(String(url));
    if (String(url).endsWith("/finish")) {
      push({ type: "stage", stage: 2, runs: 60, around: [] });
      push({ type: "finished", stages: 2 });
      push({ type: "done", result: { run_id: "r9", query_id: "q9", query: {}, run_page: "/qql/run/r9", code: "", elapsed_ms: 1, result_digest: "", total_runs: 200 } });
      close();
      return new Response(JSON.stringify({ finishing: true }), { status: 200, headers: { "content-type": "application/json" } });
    }
    const body = JSON.parse(init!.body as string);
    bodies.push(body);
    const bytes = new TextEncoder();
    return new Response(new ReadableStream({ start(c) {
      push = line => c.enqueue(bytes.encode(JSON.stringify(line) + "\n"));
      close = () => c.close();
      push({ type: "start", total_runs: 80, max_runs: 1283, columns: ["stage", "fast_n", "trades", "sum_pips"], job: 9 });
      push({ type: "rows", done: 2, rows: [[0, 8, 30, 12], [0, 12, 30, -4]] });
    } }), { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner varyRules={rules} rules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("checkbox", { name: /切り上げるまで続ける/ }));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "ここまでで切り上げる" })).toBeEnabled());
  expect(bodies[0].query.narrow).toEqual({ stages: 20, runs: 60, fresh: 30 });
  fireEvent.click(screen.getByRole("button", { name: "ここまでで切り上げる" }));
  expect(await screen.findByRole("link", { name: "結果のページを開く" })).toHaveAttribute("href", "/qql/run/r9");
  expect(urls).toContain("/api/qql/jobs/9/finish");
  expect(screen.getByText(/細かくする段を2段で切り上げました/)).toBeInTheDocument();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.queryByRole("button", { name: "ここまでで切り上げる" })).toBeNull();
});

it("names a number the Service moved by what it is also when the rules write it with a trailing 0 (2.0 comes back as 2)", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => {
    const t = (columns: string[], rows: unknown[][]) => ({ columns, rows });
    const text = [
      { type: "start", total_runs: 2, max_runs: 4, columns: ["stage", "n2", "trades", "day_ratio"], job: 1 },
      { type: "rows", done: 2, rows: [[0, 1.5, 30, 0.1], [0, 3, 30, -0.1]] },
      { type: "done", result: { run_id: "r1", query_id: "q1", query: {}, run_page: "/qql/run/r1", code: "", elapsed_ms: 10, result_digest: "", total_runs: 2,
        auto: { names: t(["name", "value", "from", "to", "whole", "places"], [["n2", 2, 1, 4, false, ["let.wide"]]]), left_out: t(["name", "value", "places", "why"], []), names_from: "rules", runs: 80, seed: 1, by: "day_ratio", hold_from: null } } },
    ].map(l => JSON.stringify(l) + "\n").join("");
    return new Response(text, { status: 200, headers: { "content-type": "application/x-ndjson" } });
  }));
  const rules = { asset: "gmo.fx.usdjpy.m1", frame: "m5", let: { wide: "rolling_std(m.close, 20) * 2.0" }, long: { entry: "m.close > wide", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner varyRules={rules} rules={rules} />);
  fireEvent.click(screen.getByText(VARY));
  fireEvent.click(screen.getByRole("button", { name: "おまかせで試算する" }));
  const line = await screen.findByText(/おまかせで動かした数:/);
  expect(line.textContent).not.toMatch(/n2（/);
});

it("asks a crypto symbol's trial for its spread and carry, with no defaults, and writes both into the trial and the vary", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.crypto.btcjpy.m1", frame: "h1", let: {}, long: { entry: "m.close > 0", stop_loss: 0.02 }, short: null };
  render(<FxTrialRunner rules={rules} />);
  const run = screen.getByRole("button", { name: "試算する" });
  expect(run).toBeDisabled();
  expect(screen.getAllByText(/スプレッド（bps）を0以上10000未満/).length).toBeGreaterThan(0);
  fireEvent.change(screen.getByLabelText("スプレッド（bps）"), { target: { value: "10" } });
  expect(screen.getAllByText(/持ち越しの費用（bps\/日）を0以上100以下/).length).toBeGreaterThan(0);
  fireEvent.change(screen.getByLabelText("持ち越しの費用（bps/日）"), { target: { value: "4" } });
  expect(run).toBeEnabled();
  fireEvent.click(run);
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial", asset: "gmo.crypto.btcjpy.m1", spread_bps: 10, carry_bps_per_day: 4 });
  // The vary carries the same two; a crypto symbol is not tried together with the currency pairs.
  fireEvent.click(screen.getByText(VARY));
  expect(screen.queryByText(/ほかのペアも一緒に試す/)).toBeNull();
});

it("tries a crypto symbol's runs on the other crypto symbols taken in, with the same spread and carry, never with the currency pairs", async () => {
  const bodies: { url: string; query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url) === "/api/fx/pairs") throw new Error("the currency pairs are not read for a crypto symbol");
    if (String(url) === "/api/crypto/symbols") return new Response(JSON.stringify({ pairs: [
      { pair: "BTC_JPY", pip_size: 1, held: { first: 0, last: 1, minutes: 1, first_day: 0, last_day: 1 } },
      { pair: "ETH_JPY", pip_size: 1, held: { first: 0, last: 1, minutes: 1, first_day: 0, last_day: 1 } },
      { pair: "XRP_JPY", pip_size: 0.001, held: null }], max_bars: 0, closed_windows: [], elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    bodies.push({ url: String(url), ...JSON.parse(init!.body as string) });
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "gmo.crypto.btcjpy.m1", frame: "h1", let: { fast: "ema(m.close, 12)" }, long: { entry: "m.close > fast", stop_loss: 0.02 }, short: null };
  render(<FxTrialRunner strategy={{ id: "s1", version: 1 }} varyRules={rules} />);
  fireEvent.change(screen.getByLabelText("スプレッド（bps）"), { target: { value: "10" } });
  fireEvent.change(screen.getByLabelText("持ち越しの費用（bps/日）"), { target: { value: "4" } });
  openGrid();
  fireEvent.click(screen.getByRole("checkbox", { name: /（12）$/ }));
  fireEvent.click(screen.getByText(/ほかの銘柄も一緒に試す/));
  fireEvent.click(await screen.findByRole("checkbox", { name: "ETH/JPY" }));
  expect(screen.getByRole("checkbox", { name: "BTC/JPY" })).toBeDisabled();
  expect(screen.queryByRole("checkbox", { name: "XRP/JPY" })).toBeNull();
  expect(screen.getByText(/為替のペアとは一緒に試せません/)).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /^(\d|,)+通りを試算する$/ }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query).toMatchObject({ kind: "fx_trial_vary", assets: ["gmo.crypto.btcjpy.m1", "gmo.crypto.ethjpy.m1"], spread_bps: 10, carry_bps_per_day: 4 });
  expect(screen.getByText(/ほかの銘柄も一緒に試す（2銘柄）/)).toBeInTheDocument();
});

it("leaves the crypto fields off a currency pair's trial", async () => {
  const bodies: { query: Record<string, unknown> }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push(JSON.parse(init!.body as string));
    return new Response(JSON.stringify({ error: { code: "X", message: "止めました" } }), { status: 400, headers: { "content-type": "application/json" } });
  }));
  render(<FxTrialRunner rules={{ asset: "gmo.fx.usdjpy.m1", frame: "m5", let: {}, long: { entry: "m.close > 0" }, short: null }} />);
  expect(screen.queryByLabelText("スプレッド（bps）")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "試算する" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0].query).not.toHaveProperty("spread_bps");
  expect(bodies[0].query).not.toHaveProperty("carry_bps_per_day");
});

it("starts the period where the pair's bars start, says the days held, and keeps a period written by hand", async () => {
  const day = (d: string) => Date.parse(`${d}T00:00:00+09:00`);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url) === "/api/fx/pairs") return new Response(JSON.stringify({ pairs: [{ pair: "XTS_JPY", pip_size: 0.01, held: { first_day: day("2026-11-23"), last_day: day("2026-12-22"), days: 30 }, synthetic: true, shown_as: "DIG/JPY" }], max_bars: 0, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    return new Response(JSON.stringify({ error: { code: "X", message: "no" } }), { status: 404, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: "synth.fx.xtsjpy.m1", frame: "m15", let: {}, long: { entry: "m.close > 0", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  const view = render(<FxTrialRunner rules={rules} />);
  // 検証 2026-12-23: the year opened by default over about 30 days of bars.
  await waitFor(() => expect(screen.getByLabelText("期間の始まり")).toHaveValue("2026-11-23"));
  expect(screen.getByText("DIG/JPY（架空） の足は 2026-11-23 〜 2026-12-22 にあります。")).toBeInTheDocument();
  view.unmount();
  render(<FxTrialRunner rules={rules} />);
  const start = screen.getByLabelText("期間の始まり");
  fireEvent.change(start, { target: { value: "2026-01-05" } });
  await screen.findByText(/の足は 2026-11-23/);
  expect(start).toHaveValue("2026-01-05");
});

it("decides the start again for each pair picked while the period is not written (USD/JPY → DIG/JPY → USD/JPY)", async () => {
  localStorage.clear();
  vi.restoreAllMocks();
  const day = (d: string) => Date.parse(`${d}T00:00:00+09:00`);
  const yearAgo = (() => { const d = new Date(); d.setFullYear(d.getFullYear() - 1); return new Date(d.getTime() + 9 * 3_600_000).toISOString().slice(0, 10); })();
  const recent = new Date(Date.now() - 20 * 86_400_000 + 9 * 3_600_000).toISOString().slice(0, 10);
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url) === "/api/fx/pairs") return new Response(JSON.stringify({ pairs: [
      { pair: "USD_JPY", pip_size: 0.01, held: { first_day: day("2020-01-06"), last_day: Date.now(), days: 1800 } },
      { pair: "XTS_JPY", pip_size: 0.01, held: { first_day: day(recent), last_day: Date.now(), days: 20 }, synthetic: true, shown_as: "DIG/JPY" }], max_bars: 0, elapsed_ms: 1 }), { status: 200, headers: { "content-type": "application/json" } });
    return new Response(JSON.stringify({ error: { code: "X", message: "no" } }), { status: 404, headers: { "content-type": "application/json" } });
  }));
  const rules = { asset: null, frame: "m15", let: {}, long: { entry: "m.close > 0", exit: null, stop_loss: null, take_profit: null, max_bars: null }, short: null };
  render(<FxTrialRunner rules={rules} />);
  const pick = await screen.findByRole("combobox", { name: /ペア/ });
  await screen.findByText(/USD\/JPY の足は 2020-01-06/);
  const start = screen.getByLabelText("期間の始まり");
  expect(start).toHaveValue(yearAgo);
  fireEvent.change(pick, { target: { value: "XTS_JPY" } });
  await waitFor(() => expect(start).toHaveValue(recent));
  // Back on USD/JPY: the year again, not the start the made-up pair moved it to (その変更のレビュー).
  fireEvent.change(pick, { target: { value: "USD_JPY" } });
  await waitFor(() => expect(start).toHaveValue(yearAgo));
  await screen.findByText(/USD\/JPY の足は 2020-01-06/);
  expect(start).toHaveValue(yearAgo);
});
