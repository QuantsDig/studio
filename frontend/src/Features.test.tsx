import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Features from "./Features";
import { pressKey, scriptOf, typeScript } from "./scriptEditorTest";
import { callAt, callExample, completionStyle, completions, lineColumn, strategyExample, utf16Index, withoutComments, type CompletionScope } from "./DslEditor";
import type { Analysis, Feature, Help, PreviewContext, PreviewResult } from "./api";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
});

const help: Help = {
  interfaces: [
    { interface_id: "equity_bar", asset_id: "jquants.equity.daily", label: "日本株の日足", fields: [{ name: "close", label: "終値", unit: "Price<JPY>" }, { name: "volume", label: "出来高", unit: "Volume" }] },
    { interface_id: "sector33", asset_id: "jquants.classification.sector33", label: "東証33業種", fields: [{ name: "value", label: "業種キー", unit: "GroupKey" }] },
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
    { name: "wilder_mean", params: [{ name: "x", default: null }, { name: "period", default: null }, { name: "start", default: null }], summary: "Wilder平均", example: "wilder_mean(c.close, 14, start=\"2025-01-06T00:00:00Z\")" },
    { name: "rolling_mean", params: [{ name: "x", default: null }, { name: "window", default: null }], summary: "移動平均", example: "rolling_mean(c.close, 5)" },
    { name: "mean", params: [{ name: "x", default: null }], summary: "市場平均", example: "mean(c.close)" },
  ],
  features: [
    { name: "rsi", feature_id: "f1", version: 2, description: "Wilder RSI", inputs: [{ alias: "c", interface_id: "equity_bar", primary: true }], parameters: [{ name: "Period", kind: "Int", default: 14 }], output: null },
  ],
  script: { statements: [
    { name: "entry", detail: "買う条件(すべて真のとき買う)", args: [{ name: "score", detail: "順位づけの式" }, { name: "threshold", detail: "購入閾値" }] },
    { name: "exit", detail: "売る条件(どれかが真のとき売る)", args: [{ name: "signal", detail: "Exitスコア" }, { name: "threshold", detail: "売却閾値" }] },
    { name: "exit1", detail: "第1段の売り", args: [{ name: "ratio", detail: "売る割合" }] },
    { name: "select", detail: "選別", args: [] },
  ] },
};

const context: PreviewContext = {
  sessions: ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"],
  first: "2025-01-06",
  last: "2025-01-09",
  instruments: [{ instrument_id: "JP_1301", code: "13010", name: "極洋" }, { instrument_id: "JP_7203", code: "72030", name: "トヨタ" }],
  groups: [{ key: "0050", name: "水産" }],
  default_instrument: "JP_7203",
};

function analysis(fields: Partial<Analysis> = {}): Analysis {
  return {
    diagnostics: [], save_diagnostics: [],
    output: { scope: "Instrument", group_alias: null, kind: "number", unit: "Price<JPY>", type_label: "Series<Instrument,Price<JPY>>", aggregate: false },
    parameters: [{ name: "n", kind: "Int", default: 2 }],
    inputs: [{ alias: "c", interface_id: "equity_bar", primary: true }],
    fields: ["c.close"], draft: { name: "rolling_mean（close）", description: "closeから計算する銘柄ごとの日ごとの値。" },
    outline: null, warmup_observations: 1, reads_from_start: false, digest: "d", calls: [], ...fields,
  };
}

function result(fields: Partial<PreviewResult> = {}): PreviewResult {
  return {
    output: analysis().output!,
    points: [
      { day: "2025-01-07", available_time: "2025-01-07T09:00:00Z", value: null, reason: "INCOMPLETE_WINDOW", admitted: null, excluded: null },
      { day: "2025-01-08", available_time: "2025-01-08T09:00:00Z", value: 101.5, reason: null, admitted: null, excluded: null },
      { day: "2025-01-09", available_time: "2025-01-09T09:00:00Z", value: 102.5, reason: null, admitted: null, excluded: null },
    ],
    source_close: [101, 102, 103],
    range_hint: { first_output_day: "2025-01-07", warmup_observations: 1 },
    saved: null,
    ...fields,
  };
}

function version(v: number, fields: Partial<Feature["versions"][number]> = {}): Feature["versions"][number] {
  return {
    feature_id: "f1", version: v, name: `RSI 第${v}`, description: "Wilder RSI", purpose: "逆張り",
    source: "$n:2\ninput primary c: equity_bar\nrolling_mean(c.close, $n)", digest: "d", saved_at: "2025-01-09T00:00:00Z", hidden: false, ...fields,
  };
}

type Call = { method: string; url: string; body?: any; signal?: AbortSignal };
type Answer = (body: any, call: Call) => [number, unknown] | Promise<[number, unknown]>;

/** A stand-in Service: answers by `METHOD path`, records every call. */
function serve(answers: Record<string, Answer>) {
  const calls: Call[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const method = init?.method ?? "GET";
    const body = init?.body ? JSON.parse(init.body as string) : undefined;
    const call = { method, url: String(url), body, signal: init?.signal ?? undefined };
    calls.push(call);
    const answer = answers[`${method} ${url}`];
    const [status, value] = answer ? await answer(body, call) : [404, { error: { code: "NOT_FOUND", message: "no such API" } }];
    if (call.signal?.aborted) throw new DOMException("aborted", "AbortError");
    return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
  }));
  return calls;
}

const base = (features: Feature[]): Record<string, Answer> => ({
  "GET /api/features": () => [200, { features }],
  "GET /api/features/help": () => [200, help],
  "GET /api/features/context": () => [200, { context, settings: { target_gross_budget_jpy: 1000000, minimum_purchasable_lots: 1 } }],
  "POST /api/features/analyze": () => [200, analysis()],
  "POST /api/features/preview": () => [200, result()],
});

it("shows a description's first non-empty line whole in the list and folds the lines after it", async () => {
  serve(base([{ feature_id: "f1", versions: [version(1, { description: "\n短期の平均\nもう1行の説明" })] }]));
  render(<Features path="/features" />);
  const table = await screen.findByRole("table");
  expect(within(table).getByText("短期の平均").closest("details")).toBeNull();
  const summary = within(table).getByText("続き（1行）", { selector: "summary" });
  expect(summary.closest("details")).toHaveTextContent("もう1行の説明");
});

it("lists the latest visible version and shows hidden versions only when asked, without internal ids", async () => {
  serve(base([{ feature_id: "f1", versions: [version(1), version(2, { hidden: true })] }, { feature_id: "f2", versions: [version(1, { feature_id: "f2", name: "隠した", hidden: true })] }]));
  render(<Features path="/features" />);
  const table = await screen.findByRole("table");
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  expect(within(table).getByRole("link", { name: "RSI 第1" })).toHaveAttribute("href", "/features/f1/1");
  expect(within(table).getByText("rolling_mean(c.close, $n)")).toBeInTheDocument();
  expect(table).not.toHaveTextContent("f1");
  fireEvent.click(screen.getByLabelText("非表示にした版も表示"));
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  expect(within(table).getByText("隠した")).toBeInTheDocument();
});

it("analyzes while typing, shows diagnostics with positions and completes fields and functions", async () => {
  const calls = serve({
    ...base([]),
    "POST /api/features/analyze": body => [200, body.source.includes("+")
      ? analysis({ diagnostics: [{ code: "DSL_UNIT_MISMATCH", message: "単位が違います", span: { start: 28, end: 46 } }], output: null })
      : analysis()],
  });
  render(<Features path="/features/new" />);
  const editor = await screen.findByLabelText("計算式と使うデータ");
  expect(scriptOf(editor)).toBe("input primary c: equity_bar\n");
  typeScript(editor, "input primary c: equity_bar\nc.close + c.volume");
  const list = await screen.findByRole("list", { name: "計算式の診断" });
  expect(list).toHaveTextContent("2行1列");
  expect(list).toHaveTextContent("DSL_UNIT_MISMATCH");
  expect(list).toHaveTextContent("c.close + c.volume");
  expect(calls.filter(c => c.url === "/api/features/preview")).toHaveLength(0);

  // Inside a call, a line under the box names its parameters, the one being written in bold.
  typeScript(editor, "input primary c: equity_bar\nrolling_mean(c.close, ");
  const hint = await screen.findByLabelText("引数のヒント");
  expect(hint).toHaveTextContent("rolling_mean(x, window) 移動平均");
  expect(hint.querySelector("strong")?.textContent).toBe("window");

  // Completion of the declared alias's fields, then of functions.
  const text = "input primary c: equity_bar\nc.vo";
  typeScript(editor, text);
  const options = await screen.findByRole("listbox", { name: "補完の候補" });
  expect(within(options).getAllByRole("option").map(o => o.querySelector("code")?.textContent)).toEqual(["c.volume"]);
  // Enter is left to the text box (a newline; the only one on an iPhone: the list closes) and Tab accepts.
  pressKey(editor, "Enter");
  expect(scriptOf(editor)).toBe(`${text}\n`);
  await waitFor(() => expect(screen.queryByRole("listbox", { name: "補完の候補" })).toBeNull());
  const more = `${text}l`;
  typeScript(editor, more);
  await screen.findByRole("listbox", { name: "補完の候補" });
  expect(pressKey(editor, "Tab")).toBe(false);
  expect(scriptOf(editor)).toBe("input primary c: equity_bar\nc.volume");
});

it("stands the completion list under the line being typed, over it where the window has no room under, and inside the window at the right edge", () => {
  const line = { left: 209, top: 590, bottom: 612, right: 1000, boxLeft: 100 };
  const max = "min(36rem, calc(100vw - 16px))";
  expect(completionStyle({ ...line, below: 288, above: 590 }, 1)).toEqual({ left: 209, maxWidth: max, top: 614 });
  // Near the bottom of the window (the fixed bar there too): over the line, with its bottom edge at the line's top.
  expect(completionStyle({ ...line, below: 60, above: 590 }, 3)).toEqual({ left: 209, maxWidth: max, bottom: "calc(100% - 590px + 2px)" });
  // No more room over it than under it: stays under.
  expect(completionStyle({ ...line, below: 60, above: 40 }, 3)).toMatchObject({ top: 614 });
  // A caret at the left of the box's own edge is not put outside it.
  expect(completionStyle({ ...line, left: -5, below: 500, above: 0 }, 1)).toMatchObject({ left: 0 });
  // The list (400px wide) would run past the right edge of the window from a caret 150px from it: moved left by the overflow plus the margin.
  expect(completionStyle({ ...line, left: 900, right: 150, below: 500, above: 0 }, 1, 400)).toMatchObject({ left: 900 - (400 - (150 - 8)) });
  // Wider than the room to the caret's left too: stays 8px inside the window's left edge.
  expect(completionStyle({ ...line, left: 20, boxLeft: 40, right: 100, below: 500, above: 0 }, 1, 900)).toMatchObject({ left: 8 - 40 });
});

/** The keys of a conversion (a Japanese input method's candidates) are the conversion's: the completion list neither takes them nor closes. */
it("leaves Tab and Escape to the input method while a conversion is open", async () => {
  serve({ ...base([]), "POST /api/features/analyze": () => [200, analysis()] });
  render(<Features path="/features/new" />);
  const editor = await screen.findByLabelText("計算式と使うデータ");
  const text = "input primary c: equity_bar\nc.vo";
  typeScript(editor, text);
  await screen.findByRole("listbox", { name: "補完の候補" });
  // (Enter and the arrows are also the text box's own newline and caret moves here, which jsdom does not hold back during a conversion as a browser does.)
  for (const key of ["Tab", "Escape"]) {
    // As the browsers send it during a conversion: composing, keyCode 229.
    act(() => { editor.dispatchEvent(new KeyboardEvent("keydown", { key, keyCode: 229, bubbles: true, cancelable: true, isComposing: true })); });
    // The list neither took the key (nothing accepted) nor closed.
    expect(scriptOf(editor)).toBe(text);
    expect(screen.getByRole("listbox", { name: "補完の候補" })).toBeInTheDocument();
  }
  expect(scriptOf(editor)).toBe(text);
  expect(screen.getByRole("listbox", { name: "補完の候補" })).toBeInTheDocument();
  // After the conversion, Tab accepts as before.
  expect(pressKey(editor, "Tab")).toBe(false);
  expect(scriptOf(editor)).toBe("input primary c: equity_bar\nc.volume");
});

it("completes the chart statement's words, the attributes of a variable and the snippets of chart lines", () => {
  const withChart = { ...help, script: { statements: [...help.script!.statements, { name: "chart", detail: "グラフ", args: [{ name: "pane", detail: "別段" }, { name: "axis", detail: "対数軸" }] }] } };
  const scope: CompletionScope = { script: true };
  const script = "import primary jquants.equity.daily as s\nema_fast = ema(s.close, 12, start=first)\n";
  const at = (tail: string) => completions(script + tail, (script + tail).length, withChart, "", scope);
  // The snippets are found by their word at the start of a line, and write lines (no text of their own).
  const macd = at("mac").items;
  expect(macd.map(i => [i.label, i.snippet, i.insert])).toEqual([["macd", "macd", ""]]);
  expect(at("rs").items.map(i => i.snippet)).toEqual(["rsi"]);
  expect(at("bol").items.map(i => i.snippet)).toEqual(["bollinger"]);
  // Not inside an argument.
  expect(at("entry(mac").items.filter(i => i.snippet)).toEqual([]);
  // The values of chart's named arguments.
  expect(at("chart(ema_fast, pane = t").items.map(i => i.label)).toEqual(["true"]);
  expect(at("chart(ema_fast, axis = l").items.map(i => i.label)).toEqual(["log"]);
  expect(at("entry(axis = l").items.map(i => i.label)).not.toContain("log");
  expect(at("chart(above, mark = f").items.map(i => i.label)).toContain("filled");
  expect(at("chart(above, mark = h").items.map(i => i.label)).toContain("hollow");
  expect(at("chart(above, band = t").items.map(i => i.label)).toContain("true");
  expect(at("entry(mark = f").items.map(i => i.label)).not.toContain("filled");
  // The hindsight functions: at the start of a chart argument only.
  expect(at("chart(hindsight_i").items.map(i => i.label)).toEqual(["hindsight_is_min", "hindsight_is_max"]);
  expect(at("chart(hindsight_m").items.map(i => i.insert)).toEqual(["hindsight_min(", "hindsight_max("]);
  expect(at("chart(ema(hindsight_m").items.map(i => i.label)).not.toContain("hindsight_min");
  expect(at("entry(hindsight_m").items.map(i => i.label)).not.toContain("hindsight_min");
  // The attributes of a variable at the start of a line, with the caret to go between the quotes.
  const attributes = at("@");
  expect(attributes.items.map(i => i.label)).toEqual(["@comment", "@label", "@color", "@range"]);
  // `@range` takes two numbers, not a string: no quotes put in.
  expect(at("@ra").items.map(i => [i.insert, i.back])).toEqual([["@range ", undefined]]);
  expect(attributes.from).toBe((script + "@").length - 1);
  expect(at("@la").items.map(i => [i.insert, i.back])).toEqual([['@label ""', 1]]);
  // The colour names, with or without the opening quote.
  expect(at("@color \"pur").items.map(i => i.insert)).toEqual(['purple"']);
  expect(at("@color pu").items.map(i => i.insert)).toEqual(['"purple"']);
  expect(at("@color \"").items).toHaveLength(12);
  // A feature's `名前@2(` call and an attribute in the editor of a Feature are not attribute lines.
  expect(completions("@la", 3, withChart, "", {}).items).toEqual([]);
});

it("previews the entered source, drops answers for older conditions and saves only after confirmation", async () => {
  let release: (() => void) | undefined;
  const calls = serve({
    ...base([]),
    "POST /api/features/preview": body => body.parameters.n === 2
      ? new Promise(resolve => { release = () => resolve([200, result({ points: [{ ...result().points[2], value: -1 }] })]); })
      : [200, result()],
    "POST /api/features": () => [200, { feature_id: "f3", version: 1 }],
  });
  render(<Features path="/features/new" />);
  const editor = await screen.findByLabelText("計算式と使うデータ");
  typeScript(editor, "$n:2\ninput primary c: equity_bar\nrolling_mean(c.close, $n)");
  // The first Preview (n = 2) is still running when the parameter changes.
  await waitFor(() => expect(release).toBeDefined(), { timeout: 2000 });
  const first = calls.find(c => c.url === "/api/features/preview")!;
  expect(first.body).toEqual({
    source: "$n:2\ninput primary c: equity_bar\nrolling_mean(c.close, $n)", parameters: { n: 2 },
    from: "2025-01-07", to: "2025-01-09", target: { kind: "instrument", id: "JP_7203" },
  });
  fireEvent.change(screen.getByLabelText("$n"), { target: { value: "3" } });
  await act(async () => { release!(); });
  expect(first.signal?.aborted).toBe(true);
  const range = await screen.findByLabelText("出力範囲", {}, { timeout: 2000 });
  expect(range).toHaveTextContent("2025-01-07〜2025-01-09");
  expect(range).toHaveTextContent("暖機 1観測");
  expect(screen.getByRole("img")).toBeInTheDocument();
  fireEvent.click(screen.getByText(/^日ごとの値（/));
  const days = screen.getByRole("table", { name: "日ごとの値" });
  expect(days).toHaveTextContent("窓に必要な観測が足りない（INCOMPLETE_WINDOW）");
  expect(days).not.toHaveTextContent("-1");

  // The name follows the draft; the dialog closes without a request and keeps the input.
  expect(screen.getByLabelText("名前")).toHaveValue("rolling_mean（close）");
  fireEvent.change(screen.getByLabelText("用途"), { target: { value: "順張り" } });
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const dialog = screen.getByRole("dialog", { name: "保存内容の確認" });
  expect(within(dialog).getByRole("button", { name: "分析指標を保存" })).toBeDisabled();
  fireEvent(dialog, new Event("cancel"));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(calls.filter(c => c.method === "POST" && c.url === "/api/features")).toHaveLength(0);
  expect(screen.getByLabelText("用途")).toHaveValue("順張り");

  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const again = screen.getByRole("dialog", { name: "保存内容の確認" });
  fireEvent.click(within(again).getByRole("button", { name: "キャンセル" }));
  expect(calls.filter(c => c.method === "POST" && c.url === "/api/features")).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "保存内容を確認" }));
  const confirm = screen.getByRole("dialog", { name: "保存内容の確認" });
  fireEvent.click(within(confirm).getByLabelText(/保存を承認する/));
  fireEvent.click(within(confirm).getByRole("button", { name: "分析指標を保存" }));
  await waitFor(() => expect(location.pathname).toBe("/features/f3/1"));
  expect(calls.find(c => c.method === "POST" && c.url === "/api/features")!.body).toEqual({
    name: "rolling_mean（close）", description: "closeから計算する銘柄ごとの日ごとの値。", purpose: "順張り",
    source: "$n:2\ninput primary c: equity_bar\nrolling_mean(c.close, $n)", human_confirmed: true,
  });
});

it("shows a saved version with its Preview, the selected day's detail and hides it after confirmation", async () => {
  const market = analysis({ output: { scope: "Market", group_alias: null, kind: "number", unit: "Price<JPY>", type_label: "Series<Market,Price<JPY>>", aggregate: true }, parameters: [] });
  const points = result().points.map((p, i) => ({ ...p, value: 100 + i, reason: null, admitted: 2, excluded: i }));
  const calls = serve({
    ...base([{ feature_id: "f1", versions: [version(1, { source: "input primary c: equity_bar\nmean(c.close)" })] }]),
    "POST /api/features/analyze": () => [200, market],
    "POST /api/features/preview": () => [200, result({ output: market.output!, points, source_close: null })],
    "POST /api/features/preview/evidence": body => [200, { day: body.day, members: [{ instrument_id: "JP_1301", group_key: "0050" }], admitted: 2, excluded: 1, value: 101, reason: null }],
    "POST /api/features/f1/versions/1/hide": () => [200, { hidden: true }],
  });
  render(<Features path="/features/f1/1" />);
  expect(await screen.findByRole("heading", { name: "RSI 第1" })).toBeInTheDocument();
  expect(await screen.findByText(/Series<Market/)).toBeInTheDocument();
  await screen.findByLabelText("出力範囲", {}, { timeout: 2000 });
  expect(calls.find(c => c.url === "/api/features/preview")!.body).toMatchObject({ feature_id: "f1", version: 1, target: { kind: "market" } });

  fireEvent.click(screen.getByText("当日観測された対象を確認"));
  const detail = await screen.findByLabelText("選択日の詳細");
  expect(calls.find(c => c.url === "/api/features/preview/evidence")!.body).toMatchObject({ day: "2025-01-09", feature_id: "f1" });
  expect(detail).toHaveTextContent("採用 2件 · 除外 1件");
  expect(detail).toHaveTextContent("1301 極洋 → 0050");
  fireEvent.change(screen.getByLabelText("選択日"), { target: { value: "2025-01-08" } });
  await waitFor(() => expect(calls.filter(c => c.url === "/api/features/preview/evidence").at(-1)!.body.day).toBe("2025-01-08"));

  fireEvent.click(screen.getByRole("button", { name: "非表示にする" }));
  const dialog = screen.getByRole("dialog", { name: "「RSI 第1」を非表示" });
  expect(dialog).toHaveTextContent("物理削除ではありません");
  fireEvent.click(within(dialog).getByRole("button", { name: "閉じる" }));
  expect(calls.filter(c => c.url.endsWith("/hide"))).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "非表示にする" }));
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "非表示にする" }));
  await waitFor(() => expect(location.pathname).toBe("/features"));
  expect(calls.filter(c => c.url.endsWith("/hide"))).toHaveLength(1);
});

it("shows the guidance of a Preview that cannot run", async () => {
  serve({
    ...base([]),
    "POST /api/features/preview": () => [400, { error: { code: "DSL_INSUFFICIENT_HISTORY", message: "暦の先頭より前の履歴が必要な式です" } }],
  });
  render(<Features path="/features/new" />);
  typeScript(await screen.findByLabelText("計算式と使うデータ"), "$n:2\ninput primary c: equity_bar\nrolling_mean(c.close, $n)");
  const alert = await screen.findByText(/開始日を後ろにするか/, {}, { timeout: 2000 });
  expect(alert.closest("[role=alert]")).toHaveTextContent("値の確かめを計算できません");
});

it("maps character offsets and completes only what the source declares", () => {
  const source = "input primary 𝑐: equity_bar\n𝑐.close";
  expect(lineColumn(source, 28)).toEqual({ line: 2, column: 1 });
  expect(utf16Index(source, 15)).toBe(16);
  const withInput = "input primary c: equity_bar\ninput s: sec";
  expect(completions(withInput, withInput.length, help).items.map(i => i.label)).toEqual(["sector33"]);
  const fn = "input primary c: equity_bar\nwil";
  expect(completions(fn, fn.length, help).items.map(i => i.insert)).toEqual(["wilder_mean("]);
  const unknown = "input primary c: equity_bar\nd.";
  expect(completions(unknown, unknown.length, help).items).toEqual([]);
});

/** 旧番号 2126: a word typed out in full keeps its candidate when taking it changes the text, so that one can check it is the one meant. */
it("keeps the candidate of a function or a snippet typed out in full, with the shape of its arguments, and drops one that would write the same word again", () => {
  const items = (source: string, scope: CompletionScope = { script: true }) => completions(source, source.length, help, "", scope).items;
  const base = "import primary jquants.equity.daily as s\nx = ";
  // A function: its name and arguments are told at once, `wilder_mean(x, period, start)`, and taking it writes the opening parenthesis.
  const fn = items(`${base}wilder_mean`).find(i => i.label === "wilder_mean");
  expect(fn?.insert).toBe("wilder_mean(");
  expect(fn?.detail).toBe("wilder_mean(x, period, start) — Wilder平均");
  // Short of the full name the detail is the summary alone, as before.
  expect(items(`${base}wilder_m`).find(i => i.label === "wilder_mean")?.detail).toBe("Wilder平均");
  // A snippet word (rsi, macd): taking it writes the snippet, so it stays when typed out.
  expect(items("rsi", { script: true, declarations: true }).some(i => i.snippet === "rsi")).toBe(true);
  // A variable typed out in full: taking it would write the same word, so nothing is offered (the list does not stay after the Tab).
  expect(items("import primary jquants.equity.daily as s\nrsi_value = s.close\nentry(rsi_value").some(i => i.label === "rsi_value")).toBe(false);
  // Taking the function writes `wilder_mean(`: the word before the caret is then empty, so the list is gone.
  expect(items(`${base}wilder_mean(`)).toEqual([]);
  // The alias: `s` offers `s.`, and once taken (`s.`) the fields are listed instead.
  expect(items(`${base}s`).some(i => i.label === "s" && i.insert === "s.")).toBe(true);
});

it("completes `position` and its fields, the declared snapshots and tracks, in the Exit only", () => {
  const shared = "import primary jquants.equity.daily as s\nsnapshot stop = s.low\ntrack floor = max(s.low) when s.close > 1";
  const labels = (source: string, scope = { position: true }) => completions(source, source.length, help, shared, scope).items.map(i => i.label);
  expect(labels("pos")).toContain("position");
  expect(labels("pos", { position: false })).not.toContain("position");
  const fields = labels("position.");
  expect(fields).toEqual(expect.arrayContaining(["position.bars_held", "position.entry_price", "position.close_high_since_entry", "position.stage", "position.snap.stop", "position.track.floor"]));
  expect(labels("position.snap.")).toEqual(["position.snap.stop"]);
  expect(labels("s.close < position.ent")).toEqual(["position.entry_price"]);
  expect(labels("position.", { position: false })).toEqual([]);
  // No declaration is dropped however many there are.
  const many = Array.from({ length: 30 }, (_, i) => `snapshot s${i} = s.low`).join("\n");
  const all = completions("position.", 9, help, many, { position: true }).items.map(i => i.label);
  expect(all).toContain("position.snap.s29");
  expect(all).toHaveLength(help.position.length + 30);
  // Declarations: the Strategy's keywords at the start of a line, not `input`.
  const keywords = completions("sn", 2, help, "", { declarations: true }).items.map(i => i.label);
  expect(keywords).toEqual(["snapshot"]);
  expect(completions("t", 1, help, "", { declarations: true }).items.map(i => i.label)).toContain("track");
});

it("offers everything Help lists: each field, position field, keyword and named argument by its own prefix", () => {
  const scope = { position: true, strategy: true };
  const shared = "import primary jquants.equity.daily as s";
  const has = (source: string, label: string, sc: CompletionScope = scope) => completions(source, source.length, help, shared, sc).items.some(i => i.label === label);
  for (const f of help.interfaces[0].fields) expect(has(`s.${f.name.slice(0, 2)}`, `s.${f.name}`), `s.${f.name}`).toBe(true);
  for (const f of help.position) expect(has(`position.${f.name}`.slice(0, -1), `position.${f.name}`), `position.${f.name}`).toBe(true);
  for (const k of help.keywords.filter(k => k.place === "strategy_declaration")) expect(has(k.name.slice(0, 2), k.name, { declarations: true }), k.name).toBe(true);
  for (const k of help.keywords.filter(k => k.place === "feature_declaration")) expect(has(k.name.slice(0, 2), k.name, {}), k.name).toBe(true);
  expect(has("track floor = max(s.low) wh", "when", { declarations: true })).toBe(true);
  expect(has("track floor = min(max(s.low, s.close)) wh", "when", { declarations: true })).toBe(true);
  // `when` only follows a closed max(…) / min(…): not in the name, the expression, or after another call.
  expect(has("track wh", "when", { declarations: true })).toBe(false);
  expect(has("track floor = max(wh", "when", { declarations: true })).toBe(false);
  expect(has("track floor = max(s.low, wh", "when", { declarations: true })).toBe(false);
  expect(has("track floor = abs(s.low) wh", "when", { declarations: true })).toBe(false);
  // A call that pins a version still gets its parameters by name.
  expect(has("rsi@2(s, Pe", "Period", {})).toBe(true);
  expect(has("ema(s.close, 12, start=fi", "first")).toBe(true);
  expect(has("x > 0 & tr", "true")).toBe(true);
  // A named argument is offered inside the call's own parentheses, once, and not for another call.
  for (const f of help.functions) for (const p of f.params.filter(p => p.name.length > 2)) {
    expect(has(`${f.name}(s.close, ${p.name.slice(0, 2)}`, p.name, {}), `${f.name}(${p.name}=)`).toBe(true);
  }
  expect(has("wilder_mean(s.close, period=14, per", "period", {})).toBe(false);
  // An inner call's named argument does not fill the outer one; a positional argument does fill its slot.
  expect(has("rolling_mean(rolling_mean(s.close, window=5), win", "window", {})).toBe(true);
  expect(has("rolling_mean(s.close, win", "window", {})).toBe(true);
  expect(has("rolling_mean(s.close, 5, win", "window", {})).toBe(false);
  expect(has("rolling_mean(s.close + win", "window", {})).toBe(false);
  expect(has("ema(s.close, 12, start=\"a,b(\", st", "start", {})).toBe(false);
  // `primary` after `input` / `import`, `as` after an import's asset, and a saved Feature's parameters by name.
  expect(has("input pr", "primary", {})).toBe(true);
  expect(has("import pr", "primary", { declarations: true })).toBe(true);
  expect(has("import jquants.equity.daily a", "as", { declarations: true })).toBe(true);
  expect(has("import primary jquants.equity.daily as", "as", { declarations: true })).toBe(false);
  expect(has("rsi(s, Pe", "Period", {})).toBe(true);
  expect(has("rsi(s, Period=14, Pe", "Period", {})).toBe(false);
  for (const k of help.keywords.filter(k => k.place === "declaration_modifier")) expect(has("input pr", k.name, {}), k.name).toBe(true);
  for (const k of help.keywords.filter(k => k.place === "import_alias")) expect(has("import jquants.equity.daily a", k.name, { declarations: true }), k.name).toBe(true);
  // `s.` lists every field, not the first eight.
  const manyFields = { ...help, interfaces: [{ ...help.interfaces[0], fields: Array.from({ length: 30 }, (_, i) => ({ name: `f${i}`, label: "x", unit: "Ratio" })) }, ...help.interfaces.slice(1)] };
  expect(completions("s.", 2, manyFields, shared, {}).items).toHaveLength(30);
  // Many saved Features with the same prefix do not push a named argument or a keyword past the limit.
  const crowded = { ...help, features: Array.from({ length: 12 }, (_, i) => ({ ...help.features[0], name: `st${i}`, feature_id: `st${i}` })) };
  const among = (source: string, label: string, sc: CompletionScope = {}) => completions(source, source.length, crowded, shared, sc).items.some(i => i.label === label);
  expect(among("wilder_mean(s.close, 14, st", "start")).toBe(true);
  expect(among("tr", "true", { strategy: true })).toBe(true);
  expect(completions("wilder_mean(s.close, 14, st", 27, crowded, shared, {}).items.length).toBeLessThanOrEqual(8);
  // The expression keywords are offered at the start of a line too, except in the declarations.
  expect(has("tr", "true", { strategy: true })).toBe(true);
  expect(has("fa", "false", {})).toBe(true);
  expect(has("tr", "true", { declarations: true })).toBe(false);
  expect(has("rolling_mean(s.close, 5) + mea", "window", {})).toBe(false);
  expect(has("mean(rolling_mean(s.close, wi", "window", {})).toBe(true);
});

it("narrows the instrument list by code or name and moves to the first match", async () => {
  const calls = serve({ ...base([]), "POST /api/features/preview": () => [200, result()] });
  render(<Features path="/features/new" />);
  const editor = await screen.findByLabelText("計算式と使うデータ");
  typeScript(editor, "input primary c: equity_bar\nrolling_mean(c.close, 2)");
  const select = await screen.findByLabelText("銘柄");
  expect(within(select).getAllByRole("option")).toHaveLength(2);

  fireEvent.change(screen.getByLabelText("銘柄を探す"), { target: { value: "極洋" } });
  expect(within(screen.getByLabelText("銘柄")).getAllByRole("option")).toHaveLength(1);
  expect(screen.getByLabelText("銘柄")).toHaveValue("JP_1301");
  await waitFor(() => expect(calls.filter(c => c.url === "/api/features/preview").some(c => (c.body as { target: { id: string } }).target.id === "JP_1301")).toBe(true), { timeout: 2000 });

  fireEvent.change(screen.getByLabelText("銘柄を探す"), { target: { value: "存在しない" } });
  expect(screen.getByText("一致する銘柄がありません。")).toBeInTheDocument();
});

it("tells how a saved Feature is called, by its latest version and by a pinned one", async () => {
  serve(base([{ feature_id: "f1", versions: [version(1, { name: "rsi" }), version(2, { name: "rsi" })] }]));
  const first = render(<Features path="/features/f1/2" />);
  const section = await screen.findByRole("region", { name: "式からの呼び出し" });
  await waitFor(() => expect(section).toHaveTextContent("rsi(s, n=2)"));
  expect(section).toHaveTextContent("rsi@2(s, n=2)");
  expect(screen.queryByRole("button", { name: "Strategy用に式をコピー" })).toBeNull();
  first.unmount();
  // An older version is called only by its number.
  render(<Features path="/features/f1/1" />);
  const older = await screen.findByRole("region", { name: "式からの呼び出し" });
  await waitFor(() => expect(older).toHaveTextContent("rsi@1(s, n=2)"));
  expect(older).not.toHaveTextContent("最新の版を読む");
});

it("does not offer a call for a name that is not an identifier", async () => {
  serve(base([{ feature_id: "f1", versions: [version(1, { name: "RSI 14" })] }]));
  render(<Features path="/features/f1/1" />);
  const section = await screen.findByRole("region", { name: "式からの呼び出し" });
  expect(section).toHaveTextContent("式から名前で呼べません");
});

it("lists the callable Features in Help and completes their names", () => {
  expect(callExample("rsi", [{ alias: "c", interface_id: "equity_bar" }], [{ name: "Period", kind: "Int", default: 14 }], "strategy")).toBe("rsi(s, Period=14)");
  expect(callExample("rsi", [{ alias: "c", interface_id: "equity_bar" }], [{ name: "Period", kind: "Int", default: 14 }], "feature", 3)).toBe("rsi@3(c, Period=14)");
  const source = "input primary c: equity_bar\nrs";
  const found = completions(source, source.length, help);
  expect(found.items.map(i => i.label)).toContain("rsi");
  expect(found.items.find(i => i.label === "rsi")?.insert).toBe("rsi(");
});

it("shows the expression a call stands for in the editor", async () => {
  serve({
    ...base([]),
    "POST /api/features/analyze": () => [200, analysis({ calls: [{ name: "rsi", feature_id: "f1", version: 2, span: { start: 0, end: 10 }, expanded: "(100 - c.close)" }] })],
  });
  render(<Features path="/features/new" />);
  const details = await screen.findByLabelText("呼び出した分析指標");
  fireEvent.click(within(details).getByText(/展開後の式を見る/));
  expect(details.querySelector("pre.feature-source")!.textContent).toContain("(100 - c.close)");
  expect(details).toHaveTextContent("rsi@2");
});

it("writes function examples with the Strategy's aliases", () => {
  expect(strategyExample("group_rank(pct_change(c.adj_close, 20), s)")).toBe("group_rank(pct_change(s.adj_close, 20), sec)");
  expect(strategyExample("wilder_mean(c.close, 14, start=\"2025-01-06T00:00:00Z\")")).toBe("wilder_mean(s.close, 14, start=\"2025-01-06T00:00:00Z\")");
});

it("explains the empty expression of a new Feature as guidance, not as an error", async () => {
  serve({
    ...base([]),
    "POST /api/features/analyze": body => [200, body.source.trim() === "input primary c: equity_bar"
      ? analysis({ diagnostics: [{ code: "DSL_EMPTY_EXPRESSION", message: "式が空です", span: { start: 28, end: 28 } }], output: null })
      : analysis()],
  });
  render(<Features path="/features/new" />);
  expect(await screen.findByText(/の次の行に計算式を書いてください/)).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByText("解析しています…")).toBeNull());
  expect(screen.queryByText("DSL_EMPTY_EXPRESSION")).toBeNull();
  expect(screen.queryByRole("list", { name: "計算式の診断" })).toBeNull();
  typeScript(screen.getByLabelText("計算式と使うデータ"), "input primary c: equity_bar\nrolling_mean(c.close, 20)");
  expect(screen.queryByText(/の次の行に計算式を書いてください/)).toBeNull();
});

it("lets the keyboard skip the function Help to the Preview, as the Strategy editor does", async () => {
  serve(base([]));
  const scrolled = vi.fn();
  Element.prototype.scrollIntoView = scrolled;
  render(<Features path="/features/new" />);
  const skip = await screen.findByRole("button", { name: "Helpを飛ばして値の確かめへ移動" });
  // The link sits after the editor's fields and before the Help.
  const insert = await screen.findByRole("button", { name: "rolling_mean を挿入" });
  expect(skip.compareDocumentPosition(insert) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  fireEvent.click(skip);
  const preview = screen.getByRole("region", { name: "値の確かめ" });
  expect(preview).toHaveFocus();
  expect(scrolled).toHaveBeenCalledWith({ block: "start" });
});

it("completes a Strategy script: its statements, the variables above, the named arguments, and nothing in a comment", () => {
  const scope: CompletionScope = { script: true };
  const script = [
    "# s17: the first line is a comment",
    "import primary jquants.equity.daily as s",
    "snapshot tp = s.close",
    "liquidity = s.close > 100",
    "vol_band = s.volume > 5  # not a statement word",
    "stop = position.bars_held >= 6",
    "",
  ].join("\n");
  const at = (tail: string, sc: CompletionScope = scope) => completions(script + tail, (script + tail).length, help, "", sc).items.map(i => i.label);
  // At the start of a line: the statements, the declaration keywords, and no expression candidates.
  expect(at("en")).toEqual(["entry"]);
  expect(at("ex")).toEqual(["exit", "exit1"]);
  expect(at("se")).toEqual(["select"]);
  expect(at("sn")).toEqual(["snapshot"]);
  expect(at("li")).toEqual([]);
  // Every statement and every named argument Help lists is offered by its own prefix.
  for (const st of help.script!.statements) expect(at(st.name.slice(0, 2)), st.name).toContain(st.name);
  for (const st of help.script!.statements) for (const a of st.args) expect(at(`${st.name}(liquidity, ${a.name.slice(0, 2)}`), `${st.name}(${a.name}=)`).toContain(a.name);
  // In an argument: the variables defined above (not a word that is only a comment), then the rest.
  expect(at("entry(li")).toEqual(["liquidity"]);
  expect(at("entry(liquidity, v")).toContain("vol_band");
  expect(at("exit(st")).toEqual(["stop"]);
  // A variable is not offered before its definition, nor in the line that defines it.
  expect(completions("a = 1\nb = 2\nc = b + 1\nd = 4", 21, help, "", scope).items.map(i => i.label)).not.toContain("c");
  expect(completions("liquidity = li", 14, help, "", scope).items.map(i => i.label)).not.toContain("liquidity");
  // A named argument is offered once, and only the ones not given.
  expect(at("entry(liquidity, score = x, sc")).not.toContain("score");
  expect(at("entry(liquidity, th")).toContain("threshold");
  // `position.` and the snapshot names work in any expression of the script.
  expect(at("exit(position.sn")).toEqual(["position.snap.tp"]);
  expect(at("late = position.bars")).toContain("position.bars_held");
  // A line inside an open parenthesis is an expression (a variable's name is offered), not a statement.
  expect(at("entry(\n  li")).toEqual(["liquidity"]);
  // Nothing is offered in a comment (a `#` in a string is not one).
  expect(at("x = 1  # en")).toEqual([]);
  expect(at("x = value_when(s.close > 0, 1, start=\"2022#\") + li")).toContain("liquidity");
  // The variables the analysis reports are used when it has them, with what they read.
  const known = [
    { name: "liquidity", span: { start: 0, end: 5 }, body: { start: 0, end: 5 }, kind: "market" as const, used: true, comment: null },
    { name: "stop", span: { start: 0, end: 5 }, body: { start: 0, end: 5 }, kind: "position" as const, used: true, comment: null },
  ];
  const details = completions(`${script}exit(st`, script.length + 7, help, "", { script: true, variables: known }).items;
  expect(details.map(i => [i.label, i.detail])).toEqual([["stop", "変数（保有を読む。exit_held・exit1〜exit4だけ）"]]);
  // A variable's @comment follows its description.
  const commented = [{ ...known[1], comment: "含み益が出たあとの値幅" }];
  expect(completions(`${script}exit(st`, script.length + 7, help, "", { script: true, variables: commented }).items.map(i => i.detail))
    .toEqual(["変数（保有を読む。exit_held・exit1〜exit4だけ） — 含み益が出たあとの値幅"]);
  // Without a script scope the strategy roles complete as before (no statements, no variables).
  expect(completions("en", 2, help, "", { strategy: true }).items.map(i => i.label)).toEqual([]);
});

it("leaves the `@comment` lines out of what a script means, as it does a `#` comment (editing one asks nothing again)", () => {
  const plain = "x = s.close > 1\nentry(x)";
  expect(withoutComments(`@comment "説明 # これは文字列"\nx = s.close > 1  # 末尾\n  @comment "別"\nentry(x)`)).toBe(plain);
  expect(withoutComments(plain)).toBe(plain);
});

it("names the call at the caret and the argument being written, by position or by name", () => {
  const at = (text: string) => { const caret = text.indexOf("|"); const r = callAt(text.replace("|", ""), caret, help); return r && `${r.fn.name}:${r.arg}`; };
  expect(at("x = rolling_mean(|")).toBe("rolling_mean:0");
  expect(at("x = rolling_mean(s.close, |")).toBe("rolling_mean:1");
  expect(at("x = rolling_mean(mean(s.close|), 5)")).toBe("mean:0");
  expect(at("x = rolling_mean(mean(s.close), |5)")).toBe("rolling_mean:1");
  expect(at("x = wilder_mean(s.close, 14, start=|")).toBe("wilder_mean:2");
  expect(at("x = wilder_mean(start=first, |")).toBe("wilder_mean:1");
  expect(at("x = rolling_mean(s.close, 5)|")).toBeUndefined();
  expect(at("entry(|")).toBeUndefined();
  expect(at("# rolling_mean(|")).toBeUndefined();
});

it("opens the samples on the public demo to read, rewrite and try, with no save and no hide (the demo keeps nothing)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  const calls = serve(base([{ feature_id: "f1", versions: [version(1)] }]));
  setPublicDemo(true);
  try {
    const detail = render(<Features path="/features/f1/1" />);
    expect(await screen.findByRole("heading", { name: "RSI 第1" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "非表示にする" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "書き換えて試す" }));
    detail.unmount();
    render(<Features path="/features/f1/1/edit" />);
    expect(await screen.findByRole("heading", { name: "「RSI 第1」を書き換えて試す" })).toBeInTheDocument();
    expect(screen.getByText(/公開デモでは保存しません/)).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "保存する情報" })).toBeNull();
    expect(screen.queryByRole("button", { name: "保存内容を確認" })).toBeNull();
    await waitFor(() => expect(calls.some(c => c.url === "/api/features/preview")).toBe(true));
    expect(calls.some(c => c.method === "POST" && c.url === "/api/features")).toBe(false);
  } finally { setPublicDemo(false); }
});
