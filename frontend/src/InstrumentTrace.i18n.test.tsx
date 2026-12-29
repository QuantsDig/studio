// The rest of the instrument check (旧番号 2033): the trade bands, the lanes, the marks, the overview and the panel read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { type ComponentProps, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import type { InstrumentTrace as TraceAnswer, PreviewContext, StrategyDefinition } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { tick } from "./StrategyChart";
import { candidateLabel, InstrumentTrace as Trace, judgedDays, partLanes, partsReadout, signalMarks, spans, tradeBands, type TraceShape } from "./InstrumentTrace";
import type { Period } from "./period";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const dates = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09", "2025-01-10", "2025-01-14"];
const price = [100, 100, 101, 102, 105, 110];
const trace: TraceAnswer = {
  instrument_id: "JP_7203", code: "7203", name: "Acme Motors", period: { from: dates[0], to: dates[5] },
  days: {
    date: dates, close: price, adj_open: price, adj_high: price, adj_low: price, adj_close: price, adj_volume: [10, 20, 30, 40, 50, 60],
    signal: [0.2, 0.6, 0.7, 0.3, 0.8, 0.9], exit_signal: [0.1, 0.1, 0.2, 0.6, 0.1, 0.1], condition: [true, true, false, true, true, true], qualified: [true, true, true, true, true, true],
  },
  threshold: 0.5, exit_threshold: 0.5, levels: [], levels_omitted: 0,
  trades: [{ buy_date: "2025-01-07", buy_price: 100, sells: [{ date: "2025-01-09", price: 102, all: false }] }],
  parts: {
    condition: [{ text: "s.close > 0", days: "tttttt", name: "listed" }, { text: "s.close > s.open", days: "ttfttu" }],
    exit: [{ text: "s.close < 1", days: "ffftff", name: null }, { text: "s.close < 50", days: "fuftff" }], exit_unavailable: null,
  },
};
const day = (n: number) => dates[n];
/** The same days with no trade, so a day the Signal reached the threshold is not inside a holding. */
const notHeld: TraceAnswer = { ...trace, trades: [] };

it("keeps the Japanese words of the bands, lanes and marks as they were", () => {
  expect(spans(dates, i => i === 1).map(b => b.label)).toEqual(["Conditionが真（2025-01-07〜2025-01-07）"]);
  const bands = tradeBands(trace);
  expect(bands.map(b => b.text)).toEqual(["一部 +2.0% 2日", "保有中 +10.0%"]);
  expect(bands[0].label).toBe("一部売り 2025-01-07〜2025-01-09 買値100 → 売値102（+2.0%）");
  expect(bands[1].label).toBe("保有中 2025-01-07〜2025-01-14 買値100 → 最終日の終値110（+10.0%）");
  expect(partLanes(trace).map(l => l.label)).toEqual(["条件 listed", "条件 s.close > s.open", "買い成立（全条件 かつ スコア≥閾値）", "売り s.close < 1", "売り s.close < 50", "売り成立（どれかの項）"]);
  expect(partsReadout(trace, day(2))).toBe("条件 listed ○ / 条件 s.close > s.open × ｜ 売り s.close < 1 × / 売り s.close < 50 ×");
  expect(signalMarks(notHeld, true).map(m => m.label)).toContain("スコア 0.7 2025-01-08（Conditionが不成立 — 不成立: s.close > s.open）");
  expect(judgedDays(dates, day(1), "entry", "Entryの判断", () => undefined).map(m => m.label)).toEqual(["Entryの判断 2025-01-06（約定は 2025-01-07 の始値）"]);
  expect(candidateLabel({ instrument_id: "JP_6752", code: "6752", name: "パナソニック", former_names: ["松下", "電器"] })).toBe("6752 パナソニック（松下・電器）");
});

it("says the bands, lanes and marks in English", () => {
  setLang("en");
  const said = [
    ...spans(dates, i => i === 1).map(b => b.label),
    ...tradeBands(trace).flatMap(b => [b.text, b.label]),
    ...partLanes(trace).flatMap(l => [l.label, ...l.cells.map(c => c.label)]),
    partsReadout(trace, day(2)),
    ...signalMarks(notHeld, true).map(m => m.label),
    ...judgedDays(dates, day(1), "entry", "Entry decision", () => undefined).map(m => m.label),
    candidateLabel({ instrument_id: "JP_6752", code: "6752", name: "Panasonic", former_names: ["Matsushita", "Denki"] }),
  ];
  expect(said).toContain("Condition true (2025-01-07 to 2025-01-07)");
  expect(said).toContain("Partial +2.0% 2d");
  expect(said).toContain("Partial sale 2025-01-07 to 2025-01-09, buy price 100 → sell price 102 (+2.0%)");
  expect(said).toContain("Open 2025-01-07 to 2025-01-14, buy price 100 → last-day close 110 (+10.0%)");
  expect(said).toContain("Buy met (all conditions and score ≥ threshold)");
  expect(said).toContain("Sell met (any term)");
  expect(said).toContain("Condition listed ○ / Condition s.close > s.open × ｜ Sell s.close < 1 × / Sell s.close < 50 ×");
  expect(said).toContain("Score 0.7 2025-01-08 (Condition not met — Not met: s.close > s.open)");
  expect(said).toContain("Entry decision 2025-01-06 (filled at the open of 2025-01-07)");
  expect(said).toContain("6752 Panasonic (Matsushita, Denki)");
  expect(said.some(text => text.includes("Met") || text.includes("Not met") || text.includes("Unknown"))).toBe(true);
  expect(said.filter(text => written.test(text))).toEqual([]);
});

it("writes the compact axis numbers in the language of the screen (万 in Japanese, K in English)", () => {
  expect(tick(123456, true)).toBe("12.35万");
  setLang("en");
  expect(tick(123456, true)).toBe("123.5K");
});

const answer = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
const shape: TraceShape = { condition: true, signal: true, exitSignal: true, selection: true };
const definition: StrategyDefinition = { script: "import primary jquants.equity.daily as s\nentry(s.close > 0, score = s.close, threshold = 0.5)\nexit(s.close < 1)" };
const context: PreviewContext = {
  sessions: dates, first: dates[0], last: dates[5], instruments: [{ instrument_id: "JP_7203", code: "7203", name: "Acme Motors" }], groups: [], default_instrument: "JP_7203",
};
const overview = {
  instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_7203"],
  e: { above_1: 0.5, distribution: { median: 1, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [{ from: null, to: 0.95, count: 0 }, { from: 0.95, to: 1, count: 1 }, { from: 1, to: 1.05, count: 1 }, { from: 1.05, to: null, count: 0 }] },
  worst: [{ instrument_id: "JP_7203", trades: 3, e: 0.8, first_entry_date: dates[0], peak_date: dates[1], held_at_peak: false }],
  best: [{ instrument_id: "JP_7203", trades: 1, e: 1.4, first_entry_date: dates[0], peak_date: dates[1], held_at_peak: true }],
  compare: { hold: { instruments: 3, above_1: 0.7, distribution: { median: 1.38, mean: 1.4, p05: 0.9, p95: 1.9 } } },
};

function Screen(props: Omit<ComponentProps<typeof Trace>, "period">) {
  const [period, setPeriod] = useState<Period>({ from: "", to: "" });
  return <Trace {...props} period={{ period, setPeriod }} />;
}

it("shows the panel, the charts and the overview in English, with no Japanese and no key showing through", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: dates[0] });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer(trace);
  }));
  const { container } = render(<Screen definition={definition} shape={shape} parameters={[]} context={context} other={{ from: "2024-01-04", to: "2024-12-30" }} />);
  await screen.findAllByText("Instruments that grew");
  await screen.findByText(/Trades: 1\./, undefined, { timeout: 15_000 });
  const text = () => container.textContent ?? "";
  expect(text()).toContain("Check by instrument");
  expect(text()).toContain("Period to check");
  expect(text()).toContain("The backtest period is 2024-01-04 to 2024-12-30, separate from the period to check.");
  expect(text()).toContain("Run through all instruments");
  expect(text()).toContain("Instruments bought 2 (1 never bought)");
  expect(text()).toContain("Buy and hold");
  expect(text()).toContain("Difference from buy and hold");
  expect(text()).toContain("Prev, next and random go to: the 1 instrument that had an Entry in the period (33.3% of the 3 in the population)");
  expect(screen.getByRole("list", { name: "Spread of each instrument's capital multiple" }).querySelectorAll("li")[2].getAttribute("title")).toBe("Multiple 1 to 1.05 (±0% to +5%): 1 instrument");
  expect(screen.getByRole("button", { name: "Show the Entry and Exit grades" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Top / bottom ▾" })).toBeEnabled();
  fireEvent.click(screen.getByRole("button", { name: "Top / bottom ▾" }));
  expect(screen.getByRole("group", { name: "Instruments with the lowest and highest multiples" })).toBeTruthy();
  expect(text()).toContain("Lowest multiples");
  expect(text()).toContain("×0.80 · 3 trades");
  expect(text()).toContain("×1.40 · 1 trade");
  // The chart menus and the folds hold sentences too: open them.
  for (const button of screen.getAllByRole("button", { name: /^View/ })) fireEvent.click(button);
  expect(text()).toContain("Swing highs and lows (marks known only afterwards)");
  expect(text()).toContain("Volume moving averages");
  expect(text()).toContain("Height");
  for (const fold of container.querySelectorAll("details")) fold.open = true;
  expect(text()).toContain("Reading the charts");
  expect(text()).toContain("Selection is not applied");
  const labels = [...container.querySelectorAll("[aria-label], [title], [placeholder]")].flatMap(e => [e.getAttribute("aria-label"), e.getAttribute("title"), e.getAttribute("placeholder")]).filter((x): x is string => Boolean(x));
  expect([text(), ...labels].filter(x => written.test(x))).toEqual([]);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("offers the chart examples with English headings (the examples keep their own words until the editor's change)", async () => {
  setLang("en");
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: dates[0] }) : String(url).endsWith("/overview") ? answer(overview) : answer(trace)));
  const { container } = render(<Screen definition={definition} shape={shape} parameters={[]} context={context} onSnippet={() => undefined} charts={0} />);
  await screen.findAllByText("Instruments that grew");
  await screen.findByText(/Trades: 1\./, undefined, { timeout: 15_000 });
  expect(screen.getByRole("group", { name: "Chart examples" }).textContent).toContain("Write chart(…) in the script and the chart appears here. Add an example:");
  expect(screen.getAllByRole("button", { name: "Insert MACD" }).length).toBeGreaterThan(0);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("keeps the Japanese panel as it was", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: dates[0] });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer(trace);
  }));
  const { container } = render(<Screen definition={definition} shape={shape} parameters={[]} context={context} />);
  await screen.findAllByText("増えた銘柄");
  await screen.findByText(/売買は1回/, undefined, { timeout: 15_000 });
  expect(container.textContent).toContain("前・次・ランダムの移動先: 期間中にEntryがあった1銘柄（母集団3銘柄の33.3%）");
  expect(container.textContent).toContain("買った銘柄 2（買わなかった 1）");
  expect(screen.getByRole("list", { name: "銘柄ごとの資金の倍率の分布" }).querySelectorAll("li")[2].getAttribute("title")).toBe("倍率 1〜1.05（±0%〜+5%）: 1銘柄");
});

it("keeps the note of the instruments with an Entry (dimmed) while the next answer of the definition is awaited, so that it does not leave and come back", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: dates[0] });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer(trace);
  }));
  const note = "前・次・ランダムの移動先: 期間中にEntryがあった1銘柄（母集団3銘柄の33.3%）";
  const props = { shape, parameters: [], context };
  const { rerender } = render(<Screen definition={definition} {...props} />);
  await screen.findByText(note, undefined, { timeout: 15_000 });
  expect(screen.getByText(note)).not.toHaveAttribute("aria-busy");
  // The script is edited and its answer is awaited (the screen passes it as blocked, asking): the note stays, dimmed, and stepping waits.
  rerender(<Screen definition={{ script: definition.script.replace("s.close < 1", "s.close < 2") }} blocked="式を確認しています…" asking {...props} />);
  expect(screen.getByText(note)).toHaveAttribute("aria-busy", "true");
  expect(screen.getByText(note)).toHaveClass("strategy-trace-asking");
  expect(screen.getByRole("button", { name: "‹ 前" })).toBeDisabled();
});

it("dims the same note as soon as the answer of the definition is awaited, also before the definition's meaning has changed (it is the numbers of the previous text until then)", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: dates[0] });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer(trace);
  }));
  const note = "前・次・ランダムの移動先: 期間中にEntryがあった1銘柄（母集団3銘柄の33.3%）";
  const props = { shape, parameters: [], context };
  const { rerender } = render(<Screen definition={definition} {...props} />);
  await screen.findByText(note, undefined, { timeout: 15_000 });
  rerender(<Screen definition={definition} blocked="式を確認しています…" asking {...props} />);
  expect(screen.getByText(note)).toHaveAttribute("aria-busy", "true");
  expect(screen.getByText(note)).toHaveClass("strategy-trace-asking");
  rerender(<Screen definition={definition} {...props} />);
  expect(screen.getByText(note)).not.toHaveAttribute("aria-busy");
});

it("asks nothing in the public demo and says in one line, in both languages, that the check of a Japanese stock script is not there (the demo answers 403 to it)", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    const asked = vi.fn(async () => answer(trace));
    vi.stubGlobal("fetch", asked);
    const { unmount } = render(<Screen definition={definition} shape={shape} parameters={[]} context={context} />);
    expect(screen.getByRole("note")).toHaveTextContent("公開デモでは、日本株の確認はできません。QuantsDig を自分の PC で動かす版で使えます。");
    unmount();
    setLang("en");
    const en = render(<Screen definition={definition} shape={shape} parameters={[]} context={context} />);
    expect(screen.getByRole("note")).toHaveTextContent("The public demo does not check Japanese stocks.");
    expect(en.container.textContent).not.toMatch(written);
    await new Promise(r => setTimeout(r, 100));
    expect(asked).not.toHaveBeenCalled();
  } finally { setPublicDemo(false); }
});
