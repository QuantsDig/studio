import { openMenu, pickBar } from "./chartTestHelpers";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { type ComponentProps, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Period } from "./period";
import { SyntheticContext } from "./showcase";
import { swingPoints } from "./StrategyChart";
import type { PreviewContext, StrategyDefinition } from "./api";
import { countsShown, candidateLabel, holding, InstrumentTrace as Trace, movingAverage, type TraceShape, judgedDays, partLanes, partsReadout, shadeClass, signalMarks, spans, termsWhere, tradeBands } from "./InstrumentTrace";

/** How long a wait may take: the same as the findBy* in test-setup.ts (a loaded machine runs these slowly; 3 s was too short there). */
const WAIT = 15_000;

afterEach(() => vi.unstubAllGlobals());

/** The screen that holds the period the 確認 shares with the 試算 (it starts unset, as with no history). */
function InstrumentTrace(props: Omit<ComponentProps<typeof Trace>, "period">) {
  const [period, setPeriod] = useState<Period>({ from: "", to: "" });
  return <Trace {...props} period={{ period, setPeriod }} />;
}

const answer = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
const noOverview = { instruments: { qualified_at_peak: 0, traded: 0, never_entered: 0 }, trades: { total: 0, per_instrument: {} }, e: { above_1: null, distribution: {}, histogram: [] }, worst: [], best: [], entered: [] as string[] };
/** The stub of a test about the instrument below: the overview above answers with nothing, or with the instruments that had a buy. */
const stubFetch = (fetcher: (url: RequestInfo | URL, init?: RequestInit) => Promise<Response>, entered: string[] = []) =>
  vi.stubGlobal("fetch", (url: RequestInfo | URL, init?: RequestInit) => String(url).endsWith("/overview") ? Promise.resolve(answer({ ...noOverview, entered })) : fetcher(url, init));

const SCRIPT = "import primary jquants.equity.daily as s\nentry(s.close > 0, score = s.close, threshold = 0.5)\nexit(s.close < 1)";
const definition: StrategyDefinition = { script: SCRIPT };
/** What the analysis says the script has: a Condition and a buy score. */
const shape: TraceShape = { condition: true, signal: true, exitSignal: false, selection: false };
const context: PreviewContext = {
  sessions: ["2025-01-06", "2025-01-07", "2025-01-08"], first: "2025-01-06", last: "2025-01-08",
  instruments: [{ instrument_id: "JP_1301", code: "1301", name: "極洋" }, { instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車" }],
  groups: [], default_instrument: "JP_7203",
};

it("lists the runs of days a condition holds and names a candidate with its former names", () => {
  expect(spans(["a", "b", "c", "d"], i => i === 1 || i === 2).map(s => [s.from, s.to])).toEqual([["b", "c"]]);
  expect(spans(["a", "b"], i => i === 1).map(s => [s.from, s.to])).toEqual([["b", "b"]]);
  expect(candidateLabel({ instrument_id: "JP_6752", code: "6752", name: "パナソニック ホールディングス", former_names: ["松下電器産業"] }))
    .toBe("6752 パナソニック ホールディングス（松下電器産業）");
});

it("asks the trace of the default instrument, shows its name, and steps to the next one", async () => {
  const asked: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return new Response(JSON.stringify({ from: "2025-01-06" }), { status: 200, headers: { "content-type": "application/json" } });
    asked.push(body.instrument_id);
    return new Response(JSON.stringify({
      instrument_id: body.instrument_id, code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [50, 50.5, 51], signal: [0.2, 0.6, 0.7], condition: [false, true, true], qualified: [true, true, true] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [{ buy_date: "2025-01-08", buy_price: 102, sells: [] }],
    }), { status: 200, headers: { "content-type": "application/json" } });
  }), ["JP_1301", "JP_7203"]);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  expect(screen.getByText("トヨタ自動車")).toBeTruthy();
  // Nothing to step through until the instruments with a buy are known.
  expect(screen.getByRole("button", { name: "次 ›" })).toBeDisabled();
  expect(screen.getByRole("status")).toHaveTextContent("評価しています");
  await screen.findByText(/売買は1回/);
  expect(asked).toEqual(["JP_7203"]);
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "次 ›" })).toBeEnabled(), { timeout: WAIT });
  expect(screen.getByText(/移動先: 期間中にEntryがあった2銘柄/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "次 ›" }));
  expect(await screen.findByText("極洋")).toBeTruthy();
  await vi.waitFor(() => expect(asked).toEqual(["JP_7203", "JP_1301"]), { timeout: WAIT });
});

it("shows another instrument over all its days, though the one before was zoomed and the days are the same", async () => {
  const asked: string[] = [];
  const date = Array.from({ length: 60 }, (_, i) => `2025-0${1 + Math.floor(i / 30)}-${String(1 + (i % 30)).padStart(2, "0")}`);
  const col = (v: number) => date.map(() => v);
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return answer({ from: date[0] });
    asked.push(body.instrument_id);
    return answer({
      instrument_id: body.instrument_id, code: "x", name: "n", period: { from: date[0], to: date[59] },
      days: { date, close: col(100), adj_open: col(50), adj_high: col(51), adj_low: col(49), adj_close: col(50), adj_volume: col(5), signal: col(0.2), condition: date.map(() => true), qualified: date.map(() => true) },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [{ buy_date: date[50], buy_price: 100, sells: [] }],
    });
  }), ["JP_1301", "JP_7203"]);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={{ ...context, sessions: date, first: date[0], last: date[59] }} />);
  await screen.findByText(/売買は1回/);
  const ranges = () => within(screen.getAllByRole("group", { name: "表示期間" })[0]);
  fireEvent.click(ranges().getByRole("button", { name: "1か月" }));
  expect(ranges().getByRole("button", { name: "1か月" })).toHaveAttribute("aria-pressed", "true");
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "次 ›" })).toBeEnabled(), { timeout: WAIT });
  fireEvent.click(screen.getByRole("button", { name: "次 ›" }));
  await vi.waitFor(() => expect(asked).toEqual(["JP_7203", "JP_1301"]), { timeout: WAIT });
  await vi.waitFor(() => expect(ranges().getByRole("button", { name: "全期間" })).toHaveAttribute("aria-pressed", "true"), { timeout: WAIT });
  expect(ranges().getByRole("button", { name: "1か月" })).toHaveAttribute("aria-pressed", "false");
});

it("shows an instrument that has an Entry first, when the one it opened with has none, and only once", async () => {
  const asked: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    asked.push(body.instrument_id);
    return answer({
      instrument_id: body.instrument_id, code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [50, 50.5, 51], signal: [0.2, 0.6, 0.7], condition: [false, true, true], qualified: [true, true, true] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }), ["JP_1301"]);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  // It opens with the default instrument (7203, no Entry) and moves to 1301, the one with an Entry, when the list is known.
  expect(screen.getByText("トヨタ自動車")).toBeTruthy();
  expect(await screen.findByText("極洋")).toBeTruthy();
  await vi.waitFor(() => expect(asked[asked.length - 1]).toBe("JP_1301"), { timeout: WAIT });
});

it("does not ask while the definition cannot run", () => {
  const fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} blocked="Exitの式が空です。" context={context} />);
  expect(fetchMock).not.toHaveBeenCalled();
});

it("starts the trace on the earliest day the expressions have history for, not on the first stored day", async () => {
  const traced: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    const answer = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-07" });
    traced.push(body.from);
    return answer({
      instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-07", to: "2025-01-08" },
      days: { date: ["2025-01-07", "2025-01-08"], close: [101, 102], adj_open: [101, 102], adj_high: [101, 102], adj_low: [101, 102], adj_close: [101, 102], adj_volume: [101, 102], signal: [0.6, 0.7], condition: [true, true], qualified: [true, true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }));
  render(<InstrumentTrace definition={{ script: SCRIPT.replace("score = s.close", "score = rolling_max(s.close, 250)") }} shape={shape} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(traced).toEqual(["2025-01-07"]);
  expect(screen.getByLabelText("確認の開始日")).toHaveValue("2025-01-07");
  expect(screen.getByLabelText("確認の開始日").getAttribute("title")).toMatch(/2025-01-07以降/);
});

it("keeps the period buttons on one chart for both, and gives the Signal a 0..1 axis", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest")
    ? new Response(JSON.stringify({ from: "2025-01-06" }), { status: 200, headers: { "content-type": "application/json" } })
    : new Response(JSON.stringify({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
    days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [50, 50.5, 51], signal: [0.2, 0.6, 0.7], condition: [true, true, true], qualified: [true, true, true] },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  }), { status: 200, headers: { "content-type": "application/json" } })));
  const { container } = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(screen.getAllByRole("group", { name: "表示期間" })).toHaveLength(1);
  expect(container.querySelector(".strategy-chart-band-strip title")).toHaveTextContent("Conditionが真");
  const volumeTicks = [...container.querySelectorAll("figure")[1].querySelectorAll(".feature-chart-tick")].map(t => t.textContent);
  expect(volumeTicks).not.toContain("0");
  const signal = container.querySelectorAll("figure")[2];
  const ticks = [...signal.querySelectorAll(".feature-chart-tick")].map(t => t.textContent);
  expect(ticks).toContain("0");
  expect(ticks).toContain("1");
});

it("steps only through the instruments that had a buy, and says why one shows no trade or no buy", async () => {
  const asked: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return new Response(JSON.stringify({ from: "2025-01-06" }), { status: 200, headers: { "content-type": "application/json" } });
    asked.push(body.instrument_id);
    return new Response(JSON.stringify({
      instrument_id: body.instrument_id, code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [100, 101, 102], adj_high: [100, 101, 102], adj_low: [100, 101, 102], adj_close: [100, 101, 102], adj_volume: [100, 101, 102], signal: [null, null, null], condition: [null, null, null], qualified: [false, false, false] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    }), { status: 200, headers: { "content-type": "application/json" } });
  }), ["JP_1301", "JP_7203"]);
  const withEtf: PreviewContext = {
    ...context,
    instruments: [
      { instrument_id: "JP_1301", code: "1301", name: "極洋", stock: true },
      { instrument_id: "JP_1489", code: "1489", name: "日経高配当株50ETF", stock: false },
      { instrument_id: "JP_2000", code: "2000", name: "廃止済み", stock: true, listed_at_last: false },
      { instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", stock: true },
    ],
    default_instrument: "JP_1301",
  };
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={withEtf} />);
  expect(await screen.findByText(/母集団の外/)).toBeTruthy();
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "次 ›" })).toBeEnabled(), { timeout: WAIT });
  fireEvent.click(screen.getByRole("button", { name: "次 ›" }));
  expect(await screen.findByText("トヨタ自動車")).toBeTruthy();
  await vi.waitFor(() => expect(asked).toEqual(["JP_1301", "JP_7203"]), { timeout: WAIT });
});

it("says an instrument out of the population for the reason it was, not always as a kind of instrument", async () => {
  const outside = (notQualified: Record<string, number>) => answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
    days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [null, null], condition: [null, null], qualified: [false, false], not_qualified: notQualified },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  });
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    return outside({ MARKET_NOT_SELECTED: 2 });
  }), ["JP_7203"]);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  expect(await screen.findByText(/期間中ずっと、このStrategyの母集団に入っていません（銘柄の名指し、市場区分、業種、規模区分のどれかの外）/)).toBeTruthy();
  expect(screen.queryByText(/ETF・REITなど内国株でない/)).toBeNull();
});

it("lists the reasons when an instrument was out of the population for a different reason on different days, and says ずっと only for one", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    return answer({
      instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [1, 2, 3], adj_open: [1, 2, 3], adj_high: [1, 2, 3], adj_low: [1, 2, 3], adj_close: [1, 2, 3], adj_volume: [1, 2, 3], signal: [null, null, null], condition: [null, null, null], qualified: [false, false, false], not_qualified: { PRICE_OUTSIDE_BAND: 2, MARKET_NOT_SELECTED: 1 } },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }), ["JP_7203"]);
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  const note = await screen.findByText(/理由は日によって違います/);
  expect(note.textContent).toMatch(/PRICE_OUTSIDE_BAND|価格帯の外/);
  expect(note.textContent).toMatch(/2日/);
  expect(note.textContent).toMatch(/1日/);
  expect(note.textContent).not.toMatch(/ずっと/);
});

it("says when the shown instrument had no buy, and steps from it to the next one that had one", async () => {
  const noBuy = (id: string) => answer({
    instrument_id: id, code: "x", name: `銘柄${id}`, period: { from: "2025-01-06", to: "2025-01-08" },
    days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [0.2, 0.2], condition: [true, true], qualified: [true, true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  });
  const asked: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    const id = JSON.parse(init!.body as string).instrument_id;
    asked.push(id);
    return noBuy(id);
  }), ["JP_1301", "JP_9984"]);
  const three: PreviewContext = { ...context, instruments: [...context.instruments, { instrument_id: "JP_9984", code: "9984", name: "ソフトバンクグループ" }] };
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={three} />);
  expect(await screen.findByText(/表示期間中にEntryがありません/)).toBeTruthy();
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "次 ›" })).toBeEnabled(), { timeout: WAIT });
  // The screen opened with JP_7203, which is not in the list: it moved to the first one with a buy (1301) by itself; 次 is 9984.
  await vi.waitFor(() => expect(asked.at(-1)).toBe("JP_1301"), { timeout: WAIT });
  fireEvent.click(screen.getByRole("button", { name: "次 ›" }));
  await vi.waitFor(() => expect(asked.at(-1)).toBe("JP_9984"), { timeout: WAIT });
  // Random never lands on the instrument already shown.
  fireEvent.click(screen.getByRole("button", { name: "ランダム" }));
  expect(await screen.findByText("銘柄JP_1301")).toBeTruthy();
});

it("holds a trade from its buy to the sale of the rest, or to the last day", () => {
  expect(holding({ buy_date: "a", buy_price: 1, sells: [{ date: "c", price: 1, all: true }] }, "z")).toEqual({ from: "a", to: "c" });
  expect(holding({ buy_date: "a", buy_price: 1, sells: [{ date: "c", price: 1, all: false }] }, "z")).toEqual({ from: "a", to: "z" });
  expect(holding({ buy_date: "a", buy_price: 1, sells: [] }, "z")).toEqual({ from: "a", to: "z" });
});

it("fills each trade over the days held, the whole height of the plot, by its result, and writes the result beside it", async () => {
  const date = Array.from({ length: 140 }, (_, i) => new Date(Date.UTC(2025, 0, 6 + i)).toISOString().slice(0, 10));
  const close = date.map((_, i) => (i === 25 ? null : 100 + i));
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: date[0], to: date[139] },
    days: { date, close, adj_open: close, adj_high: close, adj_low: close, adj_close: close, adj_volume: close, signal: date.map(() => 0.6), condition: date.map(() => true), qualified: date.map(() => true) },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [{ buy_date: date[20], buy_price: 120, sells: [{ date: date[24], price: 124, all: true }] }],
  })));
  const { container } = render(<InstrumentTrace definition={definition} shape={{ ...shape, condition: false }} parameters={[]} context={context} />);
  await screen.findByText(/売買は1回/);
  const fills = container.querySelectorAll(".strategy-trade-fill");
  expect(fills).toHaveLength(1);
  expect(fills[0]).toHaveClass("strategy-trade-win-1");
  expect(fills[0].querySelector("title")).toHaveTextContent(`${date[20]}〜${date[24]} 買値120 → 売値124（+3.3%）`);
  // The colour runs from the top to the bottom of the plot, past the buy and sale lines (4 apart on the axis).
  const [fillTop, fillHeight] = [Number(fills[0].getAttribute("y")), Number(fills[0].getAttribute("height"))];
  // The buy line runs to the day of the sale, where a step goes to the sale price: "M x,buyY V sellY h tread".
  const buyY = Number(container.querySelector(".strategy-trade-buy-line")!.getAttribute("y1"));
  const step = /^M([\d.]+),([\d.]+)V([\d.]+)h([\d.]+)$/.exec(container.querySelector(".strategy-trade-step")!.getAttribute("d")!)!;
  expect(step).not.toBeNull();
  expect(Number(step[2])).toBeCloseTo(buyY, 1);
  expect(Number(step[1])).toBeCloseTo(Number(container.querySelector(".strategy-trade-buy-line")!.getAttribute("x2")), 1);
  const sellY = Number(step[3]);
  expect(sellY).toBeLessThan(buyY); // 124 over 120: a win steps up (a smaller y)
  expect(fillTop).toBeLessThan(Math.min(buyY, sellY) - 20);
  expect(fillTop + fillHeight).toBeGreaterThan(Math.max(buyY, sellY) + 20);
  expect(container.querySelectorAll(".strategy-trade-buy-line")).toHaveLength(1);
  expect(container.querySelector(".strategy-trade-sell text")).toHaveTextContent("+3.3% 4日");
});

it("says the Selection is not applied here, only when the definition has one", async () => {
  const date = ["2025-01-06", "2025-01-07"];
  const stub = () => stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: date[0], to: date[1] },
    days: { date, close: [101, 102], adj_open: [101, 102], adj_high: [101, 102], adj_low: [101, 102], adj_close: [101, 102], adj_volume: [1, 1], signal: [0.6, 0.7], condition: [true, true], qualified: [true, true] },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  })));
  stub();
  const without = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(screen.queryByText(/この定義の選別は適用していません/)).toBeNull();
  without.unmount();
  stub();
  render(<InstrumentTrace definition={{ script: `${SCRIPT}\nselect(s.close <= 1750)` }} shape={{ ...shape, selection: true }} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(screen.getByText(/この定義の選別は適用していません/)).toBeInTheDocument();
});

it("tells a trade by its sign and size, a half sale and the rest as two bands, a held trade at the last close", () => {
  expect([0.049, 0.05, 0.1, 0.2, 0.5].map(shadeClass)).toEqual(["strategy-trade-win-1", "strategy-trade-win-2", "strategy-trade-win-3", "strategy-trade-win-4", "strategy-trade-win-4"]);
  expect([-0.04, -0.05, -0.1, -0.2].map(shadeClass)).toEqual(["strategy-trade-loss-1", "strategy-trade-loss-2", "strategy-trade-loss-3", "strategy-trade-loss-4"]);
  expect(shadeClass(0)).toBe("strategy-trade-even");
  const trace = {
    // A 1:2 split on the 4th day: the traded prices halve while the adjusted ones continue.
    period: { from: "d1", to: "d5" },
    days: { date: ["d1", "d2", "d3", "d4", "d5"], close: [200, 200, 200, 100, 100], adj_close: [100, 100, 100, 100, 100] },
    trades: [
      { buy_date: "d1", buy_price: 200, sells: [{ date: "d3", price: 240, all: false }, { date: "d4", price: 90, all: true }] },
      { buy_date: "d4", buy_price: 100, sells: [] },
      { buy_date: "d2", buy_price: null, sells: [] },
    ],
  } as unknown as Parameters<typeof tradeBands>[0];
  const bands = tradeBands(trace);
  expect(bands.map(b => [b.trade, b.from, b.to, b.row, b.open ?? false])).toEqual([[0, "d1", "d3", 0, false], [0, "d1", "d4", 1, false], [1, "d4", "d5", 0, true]]);
  // The half sale at 240 of a buy at 200 is +20%; the rest sold at 90 after the split against the same buy (100 adjusted) is -10%.
  expect(bands[0]).toMatchObject({ buy: 100, sell: 120, className: "strategy-trade-win-4", text: "一部 +20.0% 2日" });
  expect(bands[1]).toMatchObject({ buy: 100, sell: 90, className: "strategy-trade-loss-3", text: "-10.0% 3日" });
  expect(bands[2]).toMatchObject({ sell: 100, className: "strategy-trade-even", text: "保有中 0.0%" });
});

it("runs the band of a trade still held to the last day of the period, valued at the last day that has a price", () => {
  const trace = {
    period: { from: "d1", to: "d5" },
    days: { date: ["d1", "d2", "d3", "d4", "d5"], close: [100, 100, 110, null, null], adj_close: [100, 100, 110, null, null] },
    trades: [{ buy_date: "d1", buy_price: 100, sells: [] }],
  } as unknown as Parameters<typeof tradeBands>[0];
  const [band] = tradeBands(trace);
  expect(band).toMatchObject({ from: "d1", to: "d5", sell: 110, open: true, text: "保有中 +10.0%" });
  expect(band.label).toContain("d3 の終値（最終日に値段がないため");
});

it("shades the days held, bridges the days without a price, draws the volume, and a mark shows its position", async () => {
  const date = Array.from({ length: 140 }, (_, i) => new Date(Date.UTC(2025, 0, 6 + i)).toISOString().slice(0, 10));
  const close = date.map((_, i) => (i === 25 ? null : 100 + i));
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: date[0], to: date[139] },
    days: { date, close, adj_open: close, adj_high: close, adj_low: close, adj_close: close, adj_volume: close, signal: date.map(() => 0.6), condition: date.map(() => true), qualified: date.map(() => true) },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [{ buy_date: date[20], buy_price: 120, sells: [{ date: date[24], price: 124, all: true }] }],
  })));
  const { container } = render(<InstrumentTrace definition={definition} shape={{ ...shape, condition: false }} parameters={[]} context={context} />);
  await screen.findByText(/売買は1回/);
  expect(container.querySelector(".strategy-trade-fill title")).toHaveTextContent(`${date[20]}〜${date[24]}`);
  expect(container.querySelector(".strategy-bars")!.getAttribute("d")!.match(/M/g)).toHaveLength(139);
  // The bar length is automatic: 139 days on the screen are shown in 2-day bars, and the daily candles come with 日足.
  pickBar("日足");
  expect(container.querySelectorAll("g.strategy-candles > g")).toHaveLength(139);
  expect(container.querySelector(".strategy-line-bridge")).toBeNull();
  pickBar("線");
  expect(container.querySelector(".strategy-line-bridge")!.getAttribute("d")).toMatch(/^M[\d.,]+L[\d.,]+$/);
  expect(container.querySelector("g.strategy-candles")).toBeNull();
  pickBar("日足");
  fireEvent.click(screen.getByRole("button", { name: /^買い/ }));
  // The five days held and a margin of three on each side, as candles but for the day without a price.
  expect(container.querySelectorAll("g.strategy-candles > g")).toHaveLength(10);
  expect(container.querySelector(".strategy-line-bridge")).toBeNull();
  expect(screen.getByRole("img", { name: /の株価/ }).textContent).toContain(date[17]);
  expect(screen.getByRole("img", { name: /の株価/ }).textContent).toContain(date[27]);
});

it("moves the start with the shortcut buttons, and never before the earliest day", async () => {
  const traced: string[] = [];
  const wide: PreviewContext = { ...context, first: "2020-01-06", last: "2025-06-30" };
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return answer({ from: "2024-01-05" });
    traced.push(body.from);
    return answer({
      instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: body.from, to: "2025-06-30" },
      days: { date: [body.from], close: [1], adj_open: [1], adj_high: [1], adj_low: [1], adj_close: [1], adj_volume: [1], signal: [0.6], condition: [true], qualified: [true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={wide} />);
  const start = () => within(screen.getByRole("group", { name: "開始日のショートカット" }));
  await vi.waitFor(() => expect(traced).toEqual(["2024-01-05"]), { timeout: WAIT });
  fireEvent.click(start().getByRole("button", { name: "1年" }));
  await vi.waitFor(() => expect(traced).toEqual(["2024-01-05", "2024-06-30"]), { timeout: WAIT });
  expect(start().getByRole("button", { name: "1年" })).toHaveAttribute("aria-pressed", "true");
  fireEvent.click(start().getByRole("button", { name: "2年" }));
  expect(screen.getByLabelText("確認の開始日")).toHaveValue("2024-01-05");
  expect(start().getByRole("button", { name: "全期間" })).toHaveAttribute("aria-pressed", "true");
});

it("draws no Signal chart for a definition without a Signal", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-07" },
    days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [1, 1], condition: [true, false], qualified: [true, true] },
    threshold: 1, levels: [], levels_omitted: 0, trades: [],
  })));
  render(<InstrumentTrace definition={{ script: "import primary jquants.equity.daily as s\nentry(s.close > 0)\nexit(s.close < 1)" }} shape={{ ...shape, signal: false }} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(screen.queryByRole("img", { name: /スコアと閾値/ })).toBeNull();
  expect(screen.getByRole("img", { name: /の株価/ })).toBeTruthy();
});

it("hands a one-line summary up, and drops it when the overview of the changed definition fails instead of keeping the old numbers", async () => {
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median: 1.23, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [] }, worst: [], best: [],
  };
  let failing = false;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) return failing ? new Response(JSON.stringify({ detail: "評価できません" }), { status: 500, headers: { "content-type": "application/json" } }) : answer(overview);
    return new Promise<Response>(() => { /* the trace below is not the subject */ });
  }));
  const summaries: (string | undefined)[] = [];
  const onSummary = (summary: string | undefined) => { summaries.push(summary); };
  const { rerender } = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} onSummary={onSummary} />);
  await vi.waitFor(() => expect(summaries.at(-1)).toBe("期間 2025-01-06〜2025-01-08・買った2銘柄・倍率の中央値 1.23"), { timeout: WAIT });
  // The count is the instruments that bought: the population count is not the number evaluated, so it is not in the line.
  expect(summaries.at(-1)).not.toMatch(/3銘柄/);
  failing = true;
  rerender(<InstrumentTrace definition={{ script: SCRIPT.replace("exit(s.close < 1)", "exit(s.close < 2)") }} shape={shape} parameters={[]} context={context} onSummary={onSummary} />);
  await vi.waitFor(() => expect(summaries.at(-1)).toBe("期間 2025-01-06〜2025-01-08・全銘柄の評価に失敗しました"), { timeout: WAIT });
  expect(summaries.slice(summaries.indexOf("全銘柄を評価しています…")).join("|")).not.toContain("1.23（評価しています）");
});

it("keeps the previous start day in the box, marked as being asked again, while the earliest day of a changed definition is asked, and asks nothing with it", async () => {
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median: 1.23, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [] }, worst: [], best: [],
  };
  let release: (from: string) => void = () => {};
  let asked = 0;
  const overviewFrom: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/earliest")) {
      asked += 1;
      if (asked === 1) return answer({ from: "2025-01-06" });
      return new Promise<Response>(resolve => { release = from => resolve(answer({ from })); });
    }
    if (String(url).endsWith("/overview")) { overviewFrom.push(JSON.parse(String(init?.body ?? "{}")).from ?? ""); return answer(overview); }
    return new Promise<Response>(() => { /* the trace below is not the subject */ });
  }));
  const { rerender } = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  const box = () => screen.getByLabelText("確認の開始日") as HTMLInputElement;
  await vi.waitFor(() => expect(box().value).toBe("2025-01-06"), { timeout: WAIT });
  await vi.waitFor(() => expect(overviewFrom.length).toBeGreaterThan(0), { timeout: WAIT });
  const askedWith = overviewFrom.length;
  expect(box()).not.toHaveAttribute("aria-busy");
  // The definition changes: the earliest day is asked again (not answered yet).
  rerender(<InstrumentTrace definition={{ script: SCRIPT.replace("exit(s.close < 1)", "exit(s.close < 2)") }} shape={shape} parameters={[]} context={context} />);
  await vi.waitFor(() => expect(asked).toBe(2), { timeout: WAIT });
  expect(box().value).toBe("2025-01-06");
  expect(box()).toHaveAttribute("aria-busy", "true");
  expect(box().title).toMatch(/聞き直しています/);
  await new Promise(resolve => setTimeout(resolve, 400));
  // Nothing was asked with the day shown while it is the previous one's.
  expect(overviewFrom.length).toBe(askedWith);
  release("2025-02-03");
  await vi.waitFor(() => expect(box().value).toBe("2025-02-03"), { timeout: WAIT });
  expect(box()).not.toHaveAttribute("aria-busy");
  await vi.waitFor(() => expect(overviewFrom.at(-1)).toBe("2025-02-03"), { timeout: WAIT });
});

/** Continuous typing: each edit asks again, and an answer to an earlier edit that comes after the last one's must not replace it (the requests are not answered in the order they were asked). */
it("keeps the answer to the last edit when the answers to the earlier edits come later, in any order", async () => {
  const overviewOf = (median: number) => ({
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [] }, worst: [], best: [],
  });
  // The script of each edit says which answer it gets: the first two are held until released, the last answers at once.
  const held = new Map<string, () => void>();
  const medians: Record<string, number> = { "exit(s.close < 1)": 9.11, "exit(s.close < 2)": 8.22, "exit(s.close < 3)": 1.23 };
  vi.stubGlobal("fetch", vi.fn((url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/earliest")) return Promise.resolve(answer({ from: "2025-01-06" }));
    if (!String(url).endsWith("/overview")) return new Promise<Response>(() => { /* the trace below is not the subject */ });
    const script = String(JSON.parse(init!.body as string).definition.script);
    const key = Object.keys(medians).find(k => script.includes(k))!;
    if (key.endsWith("3)")) return Promise.resolve(answer(overviewOf(medians[key])));
    return new Promise<Response>(resolve => held.set(key, () => resolve(answer(overviewOf(medians[key])))));
  }));
  const summaries: (string | undefined)[] = [];
  const onSummary = (summary: string | undefined) => { summaries.push(summary); };
  const edit = (exit: string) => <InstrumentTrace definition={{ script: SCRIPT.replace("exit(s.close < 1)", exit) }} shape={shape} parameters={[]} context={context} onSummary={onSummary} />;
  const { rerender } = render(edit("exit(s.close < 1)"));
  await vi.waitFor(() => expect(held.size).toBe(1), { timeout: WAIT });
  rerender(edit("exit(s.close < 2)"));
  await vi.waitFor(() => expect(held.size).toBe(2), { timeout: WAIT });
  rerender(edit("exit(s.close < 3)"));
  await vi.waitFor(() => expect(summaries.at(-1)).toBe("期間 2025-01-06〜2025-01-08・買った2銘柄・倍率の中央値 1.23"), { timeout: WAIT });
  // The earlier answers arrive after it, the later edit's before the earlier one's.
  held.get("exit(s.close < 2)")!();
  held.get("exit(s.close < 1)")!();
  await new Promise(resolve => setTimeout(resolve, 50));
  expect(summaries.at(-1)).toBe("期間 2025-01-06〜2025-01-08・買った2銘柄・倍率の中央値 1.23");
  expect(summaries.join("|")).not.toMatch(/9\.11|8\.22/);
});

describe("the counts over the distribution's bars", () => {
  it("writes every count when each fits its bar, and leaves out the smaller of two that would touch (the tallest first), never breaking one", () => {
    // 30 bars of 18px, 7px a digit: a 3-digit count is 21px (wider than its bar), 2 digits 14px.
    const counts = [12, 88, 340, 526, 1200, 2110, 3980, 3512, 1873, 922, 410, 150, 67, 526, 640, 701, 833, 905, 777, 612, 540, 480, 305, 220, 130, 90, 44, 20, 9, 3];
    const shown = countsShown(counts, 18, 7);
    expect(shown.has(6)).toBe(true);
    expect(shown.size).toBeLessThan(counts.length);
    // No two written counts touch.
    const spans = [...shown].sort((a, b) => a - b).map(at => [at * 20 + 9 - String(counts[at]).length * 3.5, at * 20 + 9 + String(counts[at]).length * 3.5]);
    for (let i = 1; i < spans.length; i++) expect(spans[i][0]).toBeGreaterThanOrEqual(spans[i - 1][1] + 2);
    // Wide bars: all written; zero is never written.
    expect(countsShown([5, 0, 12], 40, 7).size).toBe(2);
    expect([...countsShown([5, 0, 12], 40, 7)].sort()).toEqual([0, 2]);
  });
});

it("keeps the room of the loading line and of the previous-result line while nothing is loading, so the result does not move when they come and go", async () => {
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median: 1, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [{ from: null, to: 1, count: 123 }, { from: 1, to: null, count: 456 }] }, worst: [], best: [],
  };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer({
      instrument_id: "JP_1301", code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [0.6, 0.6], condition: [true, true], qualified: [true, true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  expect(await screen.findByText("50.0%")).toBeTruthy();
  // Idle: both lines' places are there, empty, and not announced.
  const idleRooms = () => [...document.querySelectorAll(".strategy-trace-room")].filter(r => r.closest(".strategy-overview, .strategy-overview-bars") === null);
  expect(idleRooms().length).toBeGreaterThanOrEqual(2);
  // The overview can come before the trace's own answer: wait until nothing is loading (the line holds its text until then).
  await waitFor(() => expect(idleRooms().every(r => r.textContent === "")).toBe(true));
  // The idle line of a previous-result note carries the text it will have (an attribute, so it holds as many lines), not as text.
  expect(document.querySelectorAll(".strategy-trace-previous.strategy-trace-room[data-room]").length).toBeGreaterThan(0);
  expect([...document.querySelectorAll(".strategy-trace-previous.strategy-trace-room[data-room]")].every(r => /前の結果です/.test(r.getAttribute("data-room") ?? ""))).toBe(true);
  expect(screen.queryByText(/全銘柄を評価しています/)).toBeNull();
});

it("says 合成データ over the distribution of every instrument while the screens read the install's synthetic data, and not otherwise", async () => {
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median: 1, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [{ from: null, to: 1, count: 123 }, { from: 1, to: null, count: 456 }] }, worst: [], best: [],
  };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) return answer(overview);
    return answer({
      instrument_id: "JP_1301", code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [0.6, 0.6], condition: [true, true], qualified: [true, true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }));
  const plain = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  expect(await screen.findByText("50.0%")).toBeTruthy();
  expect(document.querySelector(".strategy-overview-axis .synthetic-tag")).toBeNull();
  plain.unmount();
  render(<SyntheticContext.Provider value={true}><InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} /></SyntheticContext.Provider>);
  expect(await screen.findByText("50.0%")).toBeTruthy();
  expect(document.querySelector(".strategy-overview-axis .synthetic-tag")).toHaveTextContent("合成データ");
});

it("sums up every instrument alone, and a case on it opens that instrument below", async () => {
  const asked: string[] = [];
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301", "JP_7203"],
    e: { above_1: 0.5, distribution: { median: 1, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [{ from: null, to: 0.907029, count: 0 }, { from: 0.907029, to: 0.952381, count: 0 }, { from: 0.952381, to: 1, count: 1 },
      { from: 1, to: 1.05, count: 1 }, { from: 1.05, to: 1.1025, count: 0 }, { from: 1.1025, to: null, count: 0 }] },
    worst: [{ instrument_id: "JP_1301", trades: 3, e: 0.8, first_entry_date: "2025-01-06", peak_date: "2025-01-07", held_at_peak: false }],
    best: [{ instrument_id: "JP_7203", trades: 2, e: 1.4, first_entry_date: "2025-01-06", peak_date: "2025-01-07", held_at_peak: true }],
  };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) { expect(body.instrument_id).toBeUndefined(); return answer(overview); }
    asked.push(body.instrument_id);
    return answer({
      instrument_id: body.instrument_id, code: "x", name: "n", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07"], close: [1, 2], adj_open: [1, 2], adj_high: [1, 2], adj_low: [1, 2], adj_close: [1, 2], adj_volume: [1, 2], signal: [0.6, 0.6], condition: [true, true], qualified: [true, true] }, threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
    });
  }));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  expect(await screen.findByText("50.0%")).toBeTruthy();
  const bars = [...screen.getByRole("list", { name: "銘柄ごとの資金の倍率の分布" }).querySelectorAll("li")];
  expect(bars).toHaveLength(6);
  // The lower end in % on every bar, none left out (the ends say what they hold); the title has the whole span.
  expect(bars.map(b => b.querySelector(".strategy-overview-label")!.textContent)).toEqual(["<−9.3%", "−9.3%", "−4.8%", "±0%", "+5%", "≥+10%"]);
  expect(bars[3].title).toBe("倍率 1〜1.05（±0%〜+5%）: 1銘柄");
  expect(screen.getByRole("list", { name: "銘柄ごとの資金の倍率の分布" }).querySelector(".strategy-overview-lose")).toBeTruthy();
  // The instruments at both ends open from the instrument box's 上位・下位, and choosing one closes the list.
  expect(screen.queryByRole("group", { name: "倍率の低い銘柄・高い銘柄" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: /上位・下位/ }));
  expect(screen.getByRole("group", { name: "倍率の低い銘柄・高い銘柄" })).toBeInTheDocument();
  // The bar sticks at the top of the pane however far it is scrolled, so the chart of what is chosen is brought under it (not left out of the screen).
  const scrolled: Element[] = [];
  const original = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (this: Element) { scrolled.push(this); };
  try {
    fireEvent.click(screen.getByRole("button", { name: "1301 極洋" }));
    expect(screen.queryByRole("group", { name: "倍率の低い銘柄・高い銘柄" })).toBeNull();
    await vi.waitFor(() => expect(asked.at(-1)).toBe("JP_1301"), { timeout: WAIT });
    await vi.waitFor(() => expect(scrolled.length).toBeGreaterThan(0), { timeout: WAIT });
    expect(scrolled.at(-1)).toBe(document.querySelector(".strategy-trace-name"));
  } finally { Element.prototype.scrollIntoView = original; }
});

it("draws the cursor on every chart of the stack from a hover on any of them", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
    days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [50, 50.5, 51], signal: [0.2, 0.6, 0.7], condition: [true, true, true], qualified: [true, true, true] },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  })));
  const { container } = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  const charts = container.querySelectorAll(".strategy-chart-stack svg");
  expect(charts).toHaveLength(3);
  expect(container.querySelectorAll(".feature-chart-cursor")).toHaveLength(0);
  fireEvent.mouseMove(charts[1], { clientX: 200 });
  expect(container.querySelectorAll(".feature-chart-cursor")).toHaveLength(3);
  fireEvent.mouseLeave(charts[1]);
  expect(container.querySelectorAll(".feature-chart-cursor")).toHaveLength(0);
});

it("draws the sell Signal with the buy Signal, and the volume on a log axis", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
    days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [10, 1000, 0], signal: [0.2, 0.6, 0.7], exit_signal: [0.1, 0.2, 0.8], condition: [true, true, true], qualified: [true, true, true] },
    threshold: 0.5, exit_threshold: 0.6, levels: [], levels_omitted: 0, trades: [],
  })));
  const { container } = render(<InstrumentTrace definition={{ script: SCRIPT.replace("exit(s.close < 1)", "exit(s.close < 1, signal = s.close, threshold = 0.6)") }} shape={{ ...shape, exitSignal: true }} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(container.querySelector("path.strategy-line-exit-signal")).not.toBeNull();
  expect(container.querySelector("path.strategy-line-exit-threshold")).not.toBeNull();
  expect(screen.getByText("売りスコア")).toBeTruthy();
  // A log axis has no place for a volume of 0: two of the three days have a bar.
  expect(container.querySelector(".strategy-bars")!.getAttribute("d")!.match(/M/g)).toHaveLength(2);
  expect(screen.getByRole("img", { name: /出来高（分割調整済み、対数）/ })).toBeTruthy();
});

it("compares the overview with holding", async () => {
  const asked: unknown[] = [];
  const compare = { hold: { instruments: 3, above_1: 0.7, distribution: { median: 1.38 } } };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body ?? "{}"));
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) {
      asked.push(Object.keys(body).includes("compare_random"));
      return answer({ ...noOverview, e: { above_1: 0.71, distribution: { median: 1.22 }, histogram: [{ from: null, to: 1, count: 1 }, { from: 1, to: null, count: 1 }] }, compare });
    }
    return answer({ instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 110], adj_open: [100, 101, 110], adj_high: [100, 101, 110], adj_low: [100, 101, 110], adj_close: [100, 101, 110], adj_volume: [1, 1, 1], signal: [0.6, 0.2, 0.2], condition: [true, true, true], qualified: [true, true, true] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [] });
  }));
  const { container } = render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  await screen.findByText("買って持ちっぱなし");
  expect(container.querySelector(".strategy-overview-hold")).toBeNull();
  // The overview never asks for random buys: there is no such field and no button.
  expect(asked).toEqual([false]);
  expect(screen.queryByRole("button", { name: /無作為/ })).toBeNull();
  expect(screen.getByRole("row", { name: /持ちっぱなしとの差/ })).toBeTruthy();
});

it("asks for the grade of the Entry and the Exit on the button, not with the overview", async () => {
  const asked: unknown[] = [];
  const dist = { count: 10, mean: 0.01, median: 0.01, p05: -0.05, p95: 0.06, positive: 0.5 };
  const grade = {
    entry: { qualified_days: 100, lit_days: 10, lit_share: 0.1, lit_instruments: 3, gap: dist, horizons: [3, 5, 10, 20].map(h => ({ h, return: dist, excess: dist, same_day_mean: 0.005, max_drawdown: dist, max_runup: dist })) },
    exit: {
      trades: { total: 3, closed: 3, open: 0, first_stage: 0 },
      all_trades: { return: dist, days: dist, max_drawdown: dist, max_runup: dist },
      closed: { return: dist, sale_over_high: dist, after: [3, 5, 10, 20].map(h => ({ h, move: dist })) },
      fixed_days: [3, 5, 10, 20].map(h => ({ h, return: dist, actual_minus: dist })),
      hold: { return: dist, actual_minus: dist }, worst: [], best: [],
    },
  };
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body ?? "{}"));
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) {
      asked.push(body.grade ?? false);
      return answer({ ...noOverview, e: { above_1: 0.71, distribution: { median: 1.22 }, histogram: [{ from: null, to: 1, count: 1 }, { from: 1, to: null, count: 1 }] }, ...(body.grade ? { grade } : {}) });
    }
    return answer({ instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 110], adj_open: [100, 101, 110], adj_high: [100, 101, 110], adj_low: [100, 101, 110], adj_close: [100, 101, 110], adj_volume: [1, 1, 1], signal: [null, null, null], exit_signal: [null, null, null], condition: [true, true, true], qualified: [true, true, true] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [] });
  }));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  const button = await screen.findByRole("button", { name: "EntryとExitの成績を出す" });
  expect(screen.queryByRole("region", { name: "EntryとExitの成績" })).toBeNull();
  expect(asked).toEqual([false]);
  fireEvent.click(button);
  await screen.findByRole("region", { name: "EntryとExitの成績" });
  expect(asked).toEqual([false, true]);
});

it("lets the grade be asked for again after its answer failed", async () => {
  const dist = { count: 10, mean: 0.01, median: 0.01, p05: -0.05, p95: 0.06, positive: 0.5 };
  const grade = {
    entry: { qualified_days: 100, lit_days: 10, lit_share: 0.1, lit_instruments: 3, gap: dist, horizons: [3, 5, 10, 20].map(h => ({ h, return: dist, excess: dist, same_day_mean: 0.005, max_drawdown: dist, max_runup: dist })) },
    exit: {
      trades: { total: 3, closed: 3, open: 0, first_stage: 0 },
      all_trades: { return: dist, days: dist, max_drawdown: dist, max_runup: dist },
      closed: { return: dist, sale_over_high: dist, after: [3, 5, 10, 20].map(h => ({ h, move: dist })) },
      fixed_days: [3, 5, 10, 20].map(h => ({ h, return: dist, actual_minus: dist })),
      hold: { return: dist, actual_minus: dist }, worst: [], best: [],
    },
  };
  let graded = 0;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body ?? "{}"));
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) {
      if (!body.grade) return answer({ ...noOverview, e: { above_1: 0.71, distribution: { median: 1.22 }, histogram: [{ from: null, to: 1, count: 1 }, { from: 1, to: null, count: 1 }] } });
      graded += 1;
      if (graded === 1) return new Response(JSON.stringify({ code: "BUSY", message: "計算を受け付けられませんでした" }), { status: 503, headers: { "content-type": "application/json" } });
      return answer({ ...noOverview, e: { above_1: 0.71, distribution: { median: 1.22 }, histogram: [{ from: null, to: 1, count: 1 }, { from: 1, to: null, count: 1 }] }, grade });
    }
    return answer({ instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
      days: { date: ["2025-01-06", "2025-01-07", "2025-01-08"], close: [100, 101, 110], adj_open: [100, 101, 110], adj_high: [100, 101, 110], adj_low: [100, 101, 110], adj_close: [100, 101, 110], adj_volume: [1, 1, 1], signal: [null, null, null], exit_signal: [null, null, null], condition: [true, true, true], qualified: [true, true, true] },
      threshold: 0.5, levels: [], levels_omitted: 0, trades: [] });
  }));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  fireEvent.click(await screen.findByRole("button", { name: "EntryとExitの成績を出す" }));
  // The failed answer leaves the button to press again, and pressing it asks again.
  await waitFor(() => expect(graded).toBe(1), { timeout: WAIT });
  fireEvent.click(await screen.findByRole("button", { name: "EntryとExitの成績を出す" }));
  await screen.findByRole("region", { name: "EntryとExitの成績" });
  expect(graded).toBe(2);
});

const CHARTED = "import primary jquants.equity.daily as s\nentry(s.close > 0, score = s.close, threshold = 0.5)\nexit(s.close < 1)\nchart(ema(s.adj_close, 12), name = \"EMA12\")\nchart(macd, signal, pane = 1)";
const chartDays = ["2025-01-06", "2025-01-07", "2025-01-08"];
const chartTrace = (levels: unknown[] = []) => ({
  instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-08" },
  days: { date: chartDays, close: [100, 101, 102], adj_open: [50, 50.5, 51], adj_high: [50, 50.5, 51], adj_low: [50, 50.5, 51], adj_close: [50, 50.5, 51], adj_volume: [50, 50.5, 51], signal: [0.2, 0.6, 0.7], condition: [false, true, true], qualified: [true, true, true] },
  threshold: 0.5, levels, levels_omitted: 0, trades: [],
});
const chartAnswer = {
  instrument_id: "JP_7203", evaluated_from: "2025-01-06", days: chartDays,
  charts: [
    { span: { start: 100, end: 140 }, pane: false, log: false, hline: null, ymin: null, ymax: null, lines: [{ name: "EMA12", values: [null, 50.2, 50.4] }], bars: null },
    { span: { start: 141, end: 180 }, pane: true, log: false, hline: 0, ymin: null, ymax: null, lines: [{ name: "macd", values: [null, null, 0.3] }, { name: "signal", values: [null, null, 0.2] }], bars: { name: "hist", values: [null, null, 0.1] } },
  ],
};

it("draws the script's chart statements beside the trace: lines on the price, a pane as a chart of its own, asked once and without evaluating the Strategy again", async () => {
  const traces: Record<string, unknown>[] = [];
  const charts: Record<string, unknown>[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) { charts.push(body); return answer(chartAnswer); }
    traces.push(body);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  expect(await screen.findByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  expect(traces).toHaveLength(1);
  expect(traces[0].macd).toBeUndefined();
  // The statements are the instrument's own over the trace's days.
  expect(charts).toEqual([{ definition: { script: CHARTED }, parameters: {}, instrument_id: "JP_7203", from: "2025-01-06", to: "2025-01-08" }]);
  expect(document.querySelector("svg path.strategy-line-chart-over-0")).not.toBeNull();
  expect(document.querySelector(".strategy-line-chart-pane-1")).not.toBeNull();
  expect(document.querySelector(".strategy-line-chart-bars")).not.toBeNull();
  expect(document.querySelector(".strategy-chart-hline")).not.toBeNull();
  // Taking an overlay's line off (menu) and putting it back asks for nothing again.
  openMenu();
  fireEvent.click(screen.getByRole("checkbox", { name: "EMA12" }));
  expect(document.querySelector("svg path.strategy-line-chart-over-0")).toBeNull();
  openMenu();
  fireEvent.click(screen.getByRole("checkbox", { name: "EMA12" }));
  expect(document.querySelector("svg path.strategy-line-chart-over-0")).not.toBeNull();
  expect(charts).toHaveLength(1);
  expect(traces).toHaveLength(1);
});

it("puts the chart the script draws as its own pane right under the price, before the volume, so that what is being written shows beside it without a scroll", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : String(url).endsWith("/charts") ? answer(chartAnswer) : answer(chartTrace())));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  const pane = await screen.findByRole("img", { name: /^macd・signal・hist/ });
  const price = screen.getByRole("img", { name: /株価/ });
  const volume = screen.getByRole("img", { name: /出来高/ });
  const before = (a: Element, b: Element) => Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
  expect(before(price, pane)).toBe(true);
  expect(before(pane, volume)).toBe(true);
});

/** The chart lines are asked for the period the screen asked the trace for, not the period the trace answered with: the trace may start later (the history its levels read), and a line is put on the trace's days by date, so a longer answer does not shift it. */
it("puts the chart lines on the trace's days by date when the trace starts later than the period it was asked for", async () => {
  const later = () => {
    const full = chartTrace() as { period: { from: string; to: string }; days: Record<string, unknown[]> };
    return { ...full, period: { from: "2025-01-07", to: full.period.to }, days: Object.fromEntries(Object.entries(full.days).map(([k, v]) => [k, v.slice(1)])) };
  };
  const drawn = async (days: string[], values: (number | null)[]) => {
    const asked: { from: string; to: string }[] = [];
    stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
      if (String(url).endsWith("/charts")) {
        const body = JSON.parse(init!.body as string);
        asked.push({ from: body.from, to: body.to });
        return answer({ ...chartAnswer, days, charts: [{ ...chartAnswer.charts[0], lines: [{ name: "EMA12", values }] }, ...chartAnswer.charts.slice(1).map(c => ({ ...c, lines: c.lines.map(l => ({ ...l, values: days.map(() => null) })), bars: null }))] });
      }
      return answer(later());
    }));
    const shown = render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
    await vi.waitFor(() => expect(document.querySelector("svg path.strategy-line-chart-over-0")).not.toBeNull(), { timeout: WAIT });
    const d = document.querySelector("svg path.strategy-line-chart-over-0")!.getAttribute("d");
    shown.unmount();
    return { d, asked };
  };
  // The answer that starts on the day before the trace's first day, and the one that starts on it: the same line.
  const wider = await drawn(["2025-01-06", "2025-01-07", "2025-01-08"], [50.2, 50.4, 50.6]);
  const exact = await drawn(["2025-01-07", "2025-01-08"], [50.4, 50.6]);
  expect(wider.d).toBeTruthy();
  expect(wider.d).toBe(exact.d);
  // Asked for the period of the screen, and once.
  expect(wider.asked).toEqual([{ from: "2025-01-06", to: "2025-01-08" }]);
});

/** An edit makes the script unchecked for a moment (and a mistake keeps it so): the result stays where it was, marked as the previous one, instead of the section going away. */
it("keeps the result on the screen, marked as the previous one, while the script cannot be checked, and drops the mark when it can", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    return answer(chartTrace());
  }));
  const view = (blocked?: string) => <InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} blocked={blocked} />;
  const { rerender } = render(view());
  expect(await screen.findByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  expect(screen.queryByText(/前の結果です/)).toBeNull();
  const price = document.querySelector("svg path.strategy-line-chart-over-0");
  rerender(view("式を確かめています…"));
  // The chart is the same element (not drawn again), the line stays, and the page says it is not the latest.
  expect(document.querySelector("svg path.strategy-line-chart-over-0")).toBe(price);
  expect(screen.getByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  // The trace and the overview each say it (the overview is asked at once now, so it is there to be marked too).
  expect(screen.getAllByText(/前の結果です。最新ではありません（\d{2}:\d{2}:\d{2} [A-Z+0-9]+ に出したものです）/).length).toBeGreaterThan(0);
  expect(price!.closest(".strategy-trace-stale")).not.toBeNull();
  // Checked again, with the same script: the result is the current one, so no mark.
  rerender(view());
  await vi.waitFor(() => expect(screen.queryByText(/前の結果です/)).toBeNull(), { timeout: WAIT });
  expect(price!.closest(".strategy-trace-stale")).toBeNull();
});

it("keeps the previous result with its mark when the new one fails, and shows the failure", async () => {
  let failing = false;
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    if (failing) return new Response(JSON.stringify({ detail: "評価できません" }), { status: 500, headers: { "content-type": "application/json" } });
    return answer(chartTrace());
  }));
  const view = (script: string) => <InstrumentTrace definition={{ script }} shape={shape} charts={2} parameters={[]} context={context} />;
  const { rerender } = render(view(CHARTED));
  expect(await screen.findByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  failing = true;
  rerender(view(CHARTED.replace("exit(s.close < 1)", "exit(s.close < 2)")));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  expect(screen.getByText(/前の結果です。最新ではありません/)).toBeTruthy();
});

/** The chart drawn is the previous instrument's until the next one's answer comes: its title is that instrument's, and the mark says whose it is. */
it("names the instrument the shown chart is of, not the one asked for, until its answer comes", async () => {
  let release: (() => void) | undefined;
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse((init?.body as string) ?? "{}");
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    if (body.instrument_id === "JP_1301") await new Promise<void>(resolve => { release = resolve; });
    return answer(body.instrument_id === "JP_1301" ? { ...chartTrace(), instrument_id: "JP_1301", code: "1301", name: "極洋" } : chartTrace());
  }), ["JP_1301", "JP_7203"]);
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  await screen.findByRole("img", { name: /^macd・signal・hist/ });
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "次 ›" })).toBeEnabled(), { timeout: WAIT });
  fireEvent.click(screen.getByRole("button", { name: "次 ›" }));
  // The heading is the one asked for; the chart and its title are of the instrument whose values they are.
  expect(await screen.findByText(/前の銘柄（7203 トヨタ自動車）の結果です。最新ではありません/)).toBeTruthy();
  expect(screen.getByText("極洋")).toBeTruthy();
  expect(screen.queryByText(/極洋の株価|極洋 の株価/)).toBeNull();
  expect(screen.getAllByText(/トヨタ自動車/).length).toBeGreaterThan(1);
  release!();
  await vi.waitFor(() => expect(screen.queryByText(/前の銘柄/)).toBeNull(), { timeout: WAIT });
  expect(screen.queryByText(/前の結果です/)).toBeNull();
});

it("keeps the result of every instrument, marked as the previous one, when only its re-run fails", async () => {
  const overview = {
    instruments: { qualified_at_peak: 3, traded: 2, never_entered: 1 }, trades: { total: 5, per_instrument: { mean: 2.5 } }, entered: ["JP_1301"],
    e: { above_1: 0.5, distribution: { median: 1.23, mean: 1.1, p05: 0.8, p95: 1.4 }, histogram: [] }, worst: [], best: [],
  };
  let failing = false;
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/overview")) return failing ? new Response(JSON.stringify({ detail: "評価できません" }), { status: 500, headers: { "content-type": "application/json" } }) : answer(overview);
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    return answer(chartTrace());
  }));
  const view = (script: string) => <InstrumentTrace definition={{ script }} shape={shape} charts={2} parameters={[]} context={context} />;
  const { rerender } = render(view(CHARTED));
  await vi.waitFor(() => expect(document.querySelector(".strategy-overview-cases, .strategy-overview")).not.toBeNull(), { timeout: WAIT });
  failing = true;
  rerender(view(CHARTED.replace("exit(s.close < 1)", "exit(s.close < 2)")));
  await vi.waitFor(() => expect(screen.getAllByRole("alert").length).toBeGreaterThan(0), { timeout: WAIT });
  // The overview of the earlier script is still there, dimmed and marked (the instrument's own chart answered, so it is the current one).
  expect(document.querySelector(".strategy-trace-stale .strategy-overview-cases, .strategy-trace-stale .strategy-overview")).not.toBeNull();
  expect(screen.getAllByText(/前の結果です。最新ではありません/).length).toBe(1);
});

/** The trace and the chart lines are asked at once and answer in either order: what is drawn is the pair of one input, never a new trade over an old line. */
describe("the trace and the chart lines of one input", () => {
  const parameters = [{ name: "k", default: 1 }] as never;
  const lineOf = (values: (number | null)[]) => ({ ...chartAnswer, charts: [{ ...chartAnswer.charts[0], lines: [{ name: "EMA12", values }] }, ...chartAnswer.charts.slice(1)] });
  const OLD = [null, 50.2, 50.4], NEW = [null, 60.2, 60.6];
  async function run(slow: "trace" | "charts") {
    const holds: (() => void)[] = [];
    stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      const body = JSON.parse((init?.body as string) ?? "{}");
      if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
      const changed = body.parameters?.k === 2;
      const isCharts = String(url).endsWith("/charts");
      if (changed && (isCharts ? slow === "charts" : slow === "trace")) await new Promise<void>(resolve => holds.push(resolve));
      // The new input has a trade the old one had not, so that a new trace drawn over an old line can be seen.
      return answer(isCharts ? lineOf(changed ? NEW : OLD) : { ...chartTrace(), trades: changed ? [{ buy_date: "2025-01-08", buy_price: 102, sells: [] }] : [] });
    }));
    const view = (k: number) => <InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={parameters} runValues={{ k }} context={context} />;
    const shown = render(view(1));
    await vi.waitFor(() => expect(document.querySelector("svg path.strategy-line-chart-over-0")).not.toBeNull(), { timeout: WAIT });
    const old = document.querySelector("svg path.strategy-line-chart-over-0")!.getAttribute("d");
    shown.rerender(view(2));
    // The answer that was not held has come; the other has not.
    await vi.waitFor(() => expect(holds.length).toBe(1), { timeout: WAIT });
    await new Promise(resolve => setTimeout(resolve, 80));
    return { shown, holds, old, line: () => document.querySelector("svg path.strategy-line-chart-over-0")?.getAttribute("d") };
  }

  for (const slow of ["trace", "charts"] as const) {
    it(`keeps the earlier pair, marked, while the ${slow} of the new input is awaited, and shows the new pair together`, async () => {
      const r = await run(slow);
      // The new input's answer that came first is not drawn: the line is still the old one, and the page says it is the previous result.
      expect(r.line()).toBe(r.old);
      expect(screen.queryByText(/売買は1回/)).toBeNull();
      expect(screen.getAllByText(/前の結果です。最新ではありません/).length).toBeGreaterThan(0);
      r.holds[0]();
      await vi.waitFor(() => expect(r.line()).not.toBe(r.old), { timeout: WAIT });
      expect(await screen.findByText(/売買は1回/)).toBeTruthy();
      await vi.waitFor(() => expect(screen.queryByText(/前の結果です/)).toBeNull(), { timeout: WAIT });
    });
  }
});

it("says from which day the chart lines are computed when the server had to start later than the period, and asks only once", async () => {
  const asked: string[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) {
      asked.push(JSON.parse(init!.body as string).from);
      return answer({ ...chartAnswer, evaluated_from: "2025-01-07", charts: [{ ...chartAnswer.charts[0], lines: [{ name: "EMA12", values: [null, 50.2, 50.4] }] }] });
    }
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={1} parameters={[]} context={context} />);
  expect(await screen.findByText(/2025-01-07 から描きます/)).toBeTruthy();
  expect(asked).toEqual(["2025-01-06"]);
  expect(document.querySelector("svg path.strategy-line-chart-over-0")).not.toBeNull();
  expect(screen.queryByText(/chart を読めません/)).toBeNull();
});

it("says nothing about a start day when the chart lines are computed from the period's start", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  expect(await screen.findByRole("img", { name: /^macd・signal・hist/ })).toBeTruthy();
  expect(screen.queryByText(/から描きます/)).toBeNull();
});

it("draws a line in the colour and under the name its variable's @color and @label give", async () => {
  const styled = {
    ...chartAnswer,
    charts: [
      { ...chartAnswer.charts[0], lines: [{ name: "ema_fast", label: "短期EMA", color: "purple", values: [null, 50.2, 50.4] }] },
      { ...chartAnswer.charts[1], lines: [{ name: "macd", label: null, color: "#BE185D".toLowerCase(), values: [null, null, 0.3] }, { name: "signal", label: null, color: null, values: [null, null, 0.2] }], bars: { name: "hist", label: "差", color: "gray", values: [null, null, 0.1] } },
    ],
  };
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(styled);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  expect(await screen.findByRole("img", { name: /^macd・signal・差/ })).toBeTruthy();
  const over = document.querySelector<SVGPathElement>("svg path.strategy-line-chart-over-0")!;
  // A colour name is the theme's token of its tone (styles.css), so it follows the light and dark page.
  expect(over.style.stroke).toBe("var(--c-6b4c9a)");
  // The legend says the label, and its swatch has the colour.
  expect(screen.getByRole("button", { name: /短期EMA/ })).toBeTruthy();
  expect((document.querySelector(".strategy-swatch.strategy-line-chart-over-0") as HTMLElement).style.color).toBe("var(--c-6b4c9a)");
  // A colour written as #rrggbb is drawn as it is; a line without one keeps its palette class alone.
  expect(document.querySelector<SVGPathElement>("svg path.strategy-line-chart-pane-0")!.style.stroke).toBe("rgb(190, 24, 93)");
  expect(document.querySelector<SVGPathElement>("svg path.strategy-line-chart-pane-1")!.style.stroke).toBe("");
  expect(document.querySelector<SVGPathElement>("svg path.strategy-line-chart-bars")!.style.stroke).toBe("var(--c-6b7280)");
});

const conditionAnswer = (lines: unknown[], pane = false) => ({
  ...chartAnswer, charts: [{ span: { start: 100, end: 140 }, pane, log: false, hline: null, ymin: null, ymax: null, lines, bars: null }],
});

it("draws a line of conditions as a band over the true days and as marks stacked when they share a day, and nothing on unknown days", async () => {
  const answerOf = conditionAnswer([
    { name: "above", label: "上", color: null, kind: "condition", mark: null, band: true, values: [true, true, null] },
    { name: "dip", label: "押し", color: null, kind: "condition", mark: "filled", band: false, values: [null, true, false] },
    { name: "gap", label: "窓", color: "orange", kind: "condition", mark: "hollow", band: false, values: [null, true, true] },
  ]);
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(answerOf);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={1} parameters={[]} context={context} />);
  await waitFor(() => expect(document.querySelectorAll(".strategy-chart-band-script")).toHaveLength(1), { timeout: WAIT });
  // One band over the two true days; the unknown third day is no band (and not a "false" either).
  expect(document.querySelector(".strategy-chart-band-script title")!.textContent).toBe("上: 成立（2025-01-06〜2025-01-07）");
  expect(document.querySelectorAll(".strategy-mark-chart-filled")).toHaveLength(1);
  const hollow = document.querySelectorAll(".strategy-mark-chart-hollow");
  expect(hollow).toHaveLength(2);
  // The marks of 01-07 (filled and hollow) are on different rows; the lone hollow mark of 01-08 is on the lowest.
  const filled = document.querySelector<SVGCircleElement>(".strategy-mark-chart-filled circle")!;
  const [onSharedDay, alone] = [...hollow].map(g => g.querySelector("circle")!);
  expect(filled.getAttribute("cx")).toBe(onSharedDay.getAttribute("cx"));
  expect(Number(filled.getAttribute("cy"))).toBeGreaterThan(Number(onSharedDay.getAttribute("cy")));
  expect(alone.getAttribute("cy")).toBe(filled.getAttribute("cy"));
  expect(onSharedDay.style.stroke).toBe("var(--c-d9731a)");
  // Switching a line off in the 表示 menu takes its band and marks away, and nothing is asked again.
  openMenu();
  fireEvent.click(screen.getByRole("checkbox", { name: "上" }));
  expect(document.querySelectorAll(".strategy-chart-band-script")).toHaveLength(0);
  expect(document.querySelectorAll(".strategy-mark-chart-hollow")).toHaveLength(2);
});

it("names a hindsight function's line and marks as such, apart in the menu, and draws it dotted", async () => {
  const answerOf = {
    ...chartAnswer,
    charts: [
      { span: { start: 100, end: 140 }, pane: false, log: false, hline: null, ymin: null, ymax: null, lines: [{ name: "hindsight_min(s.adj_close, 1)", label: null, color: null, kind: "number", values: [null, 50.2, 50.4] }], bars: null },
      { span: { start: 141, end: 180 }, pane: false, log: false, hline: null, ymin: null, ymax: null, lines: [{ name: "hindsight_is_min(s.adj_close, 1)", label: null, color: null, kind: "condition", mark: "filled", band: false, values: [null, true, null] }], bars: null },
    ],
  };
  const statements = [
    { span: { start: 100, end: 140 }, pane: false, log: false, hline: null, ymin: null, ymax: null, lines: [{ name: "hindsight_min(s.adj_close, 1)", span: { start: 108, end: 140 }, expanded: "s.adj_close", label: null, color: null, hindsight: { function: "hindsight_min" as const, k: 1 } }], bars: null },
    { span: { start: 141, end: 180 }, pane: false, log: false, hline: null, ymin: null, ymax: null, mark: "filled" as const, lines: [{ name: "hindsight_is_min(s.adj_close, 1)", span: { start: 149, end: 180 }, expanded: "s.adj_close", label: null, color: null, hindsight: { function: "hindsight_is_min" as const, k: 1 } }], bars: null },
  ];
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(answerOf);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} chartStatements={statements} parameters={[]} context={context} />);
  await waitFor(() => expect(document.querySelectorAll(".strategy-mark-chart-filled")).toHaveLength(1), { timeout: WAIT });
  expect(document.querySelector(".strategy-mark-chart-filled title")!.textContent).toBe("hindsight_is_min(s.adj_close, 1)（後知恵）: 成立（2025-01-07）");
  expect(document.querySelector("svg path.strategy-line-hindsight")).not.toBeNull();
  openMenu();
  expect(screen.getByText(/後知恵: 判断日より後の値を読みます/)).toBeTruthy();
  expect(screen.getByRole("checkbox", { name: /^hindsight_min\(s\.adj_close, 1\)（後知恵）/ })).toBeTruthy();
});

it("draws a pane of conditions as rows of three states, not as lines", async () => {
  const answerOf = conditionAnswer([{ name: "trend", label: "上昇", color: null, kind: "condition", mark: null, band: true, values: [true, false, null] }], true);
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(answerOf);
    return answer(chartTrace());
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={1} parameters={[]} context={context} />);
  await waitFor(() => expect(document.querySelectorAll(".strategy-lane-condition-t")).toHaveLength(1), { timeout: WAIT });
  expect(document.querySelectorAll(".strategy-lane-condition-u")).toHaveLength(1);
  expect(document.querySelector(".strategy-lane-condition-t title")!.textContent).toBe("上昇: 成立（2025-01-06）");
  expect(document.querySelector(".strategy-lane-condition-u title")!.textContent).toBe("上昇: 不明（2025-01-08）");
  expect(document.querySelector(".strategy-line-chart-pane-0")).toBeNull();
});

it("asks for no chart when the script has no chart statement, and says so when the answer is refused", async () => {
  const charts: Record<string, unknown>[] = [];
  stubFetch(vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) { charts.push(JSON.parse(init!.body as string)); return new Response(JSON.stringify({ code: "STRATEGY_CHART", message: "式を読めません" }), { status: 400, headers: { "content-type": "application/json" } }); }
    return answer(chartTrace());
  }));
  const shown = render(<InstrumentTrace definition={definition} shape={shape} charts={0} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(charts).toHaveLength(0);
  shown.rerender(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  expect(await screen.findByText(/chart を読めません/)).toBeTruthy();
  expect(charts.length).toBeGreaterThan(0);
});

it("offers the chart snippets under the price chart (and in its menu) only where the script can be written to", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : answer(chartTrace())));
  const written: string[] = [];
  const shown = render(<InstrumentTrace definition={definition} shape={shape} charts={0} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  // Without a way to write the script (the screens that only read) nothing is offered.
  expect(screen.queryByRole("group", { name: "グラフの例" })).toBeNull();
  shown.rerender(<InstrumentTrace definition={definition} shape={shape} charts={0} parameters={[]} context={context} onSnippet={id => written.push(id)} snippetNote="「MACD」をスクリプトに書き足しました。" />);
  const row = await screen.findByRole("group", { name: "グラフの例" });
  expect(row).toHaveTextContent("scriptに chart(…) を書くと、ここにグラフが出ます");
  expect(row).toHaveTextContent("「MACD」をスクリプトに書き足しました。");
  fireEvent.click(within(row).getByRole("button", { name: "RSIを挿入" }));
  expect(written).toEqual(["rsi"]);
  // The same three are in the price chart's 表示 menu; choosing one closes the menu.
  fireEvent.click(screen.getAllByRole("button", { name: /^表示/ })[0]);
  const menu = await screen.findByRole("group", { name: /の表示$/ });
  fireEvent.click(within(menu).getByRole("button", { name: /^MACDを挿入/ }));
  expect(written).toEqual(["rsi", "macd"]);
  expect(screen.queryByRole("group", { name: /の表示$/ })).toBeNull();
});

it("tells a chart line apart from a Strategy line of the same name, one legend entry and one line each, however often it is switched", async () => {
  const levels = [{ label: "ema(s.adj_close, 12)", name: "EMA12", band: null, values: [50, 50.1, 50.2] }];
  stubFetch(vi.fn(async (url: RequestInfo | URL) => {
    if (String(url).endsWith("/earliest")) return answer({ from: "2025-01-06" });
    if (String(url).endsWith("/charts")) return answer(chartAnswer);
    return answer(chartTrace(levels));
  }));
  render(<InstrumentTrace definition={{ script: CHARTED }} shape={shape} charts={2} parameters={[]} context={context} />);
  await screen.findByRole("img", { name: /^macd・signal・hist/ });
  const entries = () => [...document.querySelectorAll(".feature-chart-legend")[0].querySelectorAll("span")].map(e => e.textContent!.trim());
  const lines = () => document.querySelectorAll("svg[aria-label^='トヨタ自動車の株価'] .strategy-line").length;
  expect(entries().filter(t => t.startsWith("EMA12"))).toEqual(["EMA12", "EMA12（chart）"]);
  expect(new Set(entries()).size).toBe(entries().length);
  // The Strategy's own line starts hidden; switching it on gives one more line and no more legend entries.
  const own = within(document.querySelectorAll<HTMLElement>(".feature-chart-legend")[0]).getByRole("button", { name: "EMA12" });
  const hiddenLines = lines();
  fireEvent.click(own);
  expect(lines()).toBe(hiddenLines + 1);
  const before = { entries: entries().length, lines: lines() };
  for (let k = 0; k < 3; k++) {
    fireEvent.click(own);
    expect(entries()).toHaveLength(before.entries);
    expect(lines()).toBe(before.lines - 1);
    fireEvent.click(own);
    expect(entries()).toHaveLength(before.entries);
    expect(lines()).toBe(before.lines);
  }
});

describe("judgedDays", () => {
  const date = ["2022-11-07", "2022-11-08", "2022-11-09", "2022-11-10"];
  it("marks the session before a fill: the day the Entry or the Exit held, the fill being the next open", () => {
    const marks = judgedDays(date, "2022-11-09", "entry", "Entryの判断", () => {});
    expect(marks).toHaveLength(1);
    expect(marks[0]).toMatchObject({ day: "2022-11-08", kind: "entry" });
    expect(marks[0].label).toContain("約定は 2022-11-09 の始値");
  });
  it("marks a sale only where the session before it has an open: a sale whose open was missing is carried, so its decision day is not known", () => {
    const opens = [100, 101, null, 102];
    // Filled on the 10th: the 9th has no open, so the sale was decided on the 9th or earlier: no mark.
    expect(judgedDays(date, "2022-11-10", "exit", "Exitの判断（売り）", () => {}, opens)).toEqual([]);
    // Filled on the 9th: the 8th has its open, so the sale was decided on the 8th.
    expect(judgedDays(date, "2022-11-09", "exit", "Exitの判断（売り）", () => {}, opens)).toMatchObject([{ day: "2022-11-08", kind: "exit" }]);
  });
  it("marks nothing for a fill on the first day or on a day the trace does not have", () => {
    expect(judgedDays(date, "2022-11-07", "entry", "Entryの判断", () => {})).toEqual([]);
    expect(judgedDays(date, "2022-12-01", "exit", "Exitの判断（売り）", () => {})).toEqual([]);
  });
});

describe("signalMarks", () => {
  const trace = {
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-14" },
    days: { date: ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09", "2025-01-10", "2025-01-14"], close: [], adj_open: [], adj_high: [], adj_low: [], adj_close: [], adj_volume: [],
      signal: [0.6, 0.6, 0.6, 0.2, 0.6, 0.7], condition: [true, true, true, true, false, true], qualified: [true, true, true, true, true, true] },
    threshold: 0.5, levels: [], levels_omitted: 0,
    trades: [{ buy_date: "2025-01-07", buy_price: 100, sells: [{ date: "2025-01-09", price: 100, all: true }] }],
  };

  it("marks the days the Signal reached the threshold and were not bought, by why, and none while held", () => {
    const marks = signalMarks(trace, true);
    expect(marks.map(m => [m.day, m.kind])).toEqual([
      ["2025-01-10", "signal-filtered"],
      ["2025-01-14", "signal-skipped"],
    ]);
  });

  it("does not cross out every day when there is no Signal of its own", () => {
    expect(signalMarks(trace, false).map(m => m.kind)).not.toContain("signal-filtered");
  });
});

describe("the terms of the Condition and the Exit", () => {
  const date = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09", "2025-01-10", "2025-01-14"];
  const base = {
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: "2025-01-06", to: "2025-01-14" },
    days: { date, close: [], adj_open: [], adj_high: [], adj_low: [], adj_close: [], adj_volume: [],
      signal: [0.6, 0.6, 0.6, 0.2, 0.6, 0.7], condition: [true, true, true, true, false, true], qualified: [true, true, true, true, true, true] },
    threshold: 0.5, levels: [], levels_omitted: 0,
    trades: [{ buy_date: "2025-01-07", buy_price: 100, sells: [{ date: "2025-01-09", price: 100, all: true }] }],
    parts: {
      condition: [{ text: "流動性", days: "tttttt" }, { text: "転換", days: "tttfft" }],
      exit: [{ text: "幅のトレーリング", days: "-ffu--" }, { text: "最長6日", days: "-fft--" }],
      exit_unavailable: null,
    },
  };

  it("draws a lane per term, with a cell per run of days, and the Condition's only when it has two or more terms", () => {
    const lanes = partLanes(base);
    expect(lanes.map(l => l.kind)).toEqual(["condition", "condition", "buy", "exit", "exit", "sell"]);
    expect(lanes.filter(l => l.kind !== "buy" && l.kind !== "sell").map(l => l.label)).toEqual(["条件 流動性", "条件 転換", "売り 幅のトレーリング", "売り 最長6日"]);
    expect(lanes[1].cells.map(c => [c.from, c.to, c.state])).toEqual([["2025-01-06", "2025-01-08", "t"], ["2025-01-09", "2025-01-10", "f"], ["2025-01-14", "2025-01-14", "t"]]);
    // A day the Exit was not decided has no cell; an unknown one has its own.
    expect(lanes[3].cells.map(c => [c.from, c.to, c.state])).toEqual([["2025-01-07", "2025-01-08", "f"], ["2025-01-09", "2025-01-09", "u"]]);
    expect(lanes[1].cells[1].label).toBe("転換: 不成立（2025-01-09〜2025-01-10）");
    // 買い成立: every condition true and the Signal (0.2 on the 9th) at the threshold (0.5).
    expect(lanes[2].cells.map(c => [c.from, c.to, c.state])).toEqual([["2025-01-06", "2025-01-08", "t"], ["2025-01-09", "2025-01-10", "f"], ["2025-01-14", "2025-01-14", "t"]]);
    // 売り成立: any term true (on the 9th one is unknown and the other true), on the days decided only.
    expect(lanes[5].cells.map(c => [c.from, c.to, c.state])).toEqual([["2025-01-07", "2025-01-08", "f"], ["2025-01-09", "2025-01-09", "t"]]);
    expect(lanes[5].cells[1].label).toBe("売り成立: 成立（2025-01-09）");
    // One term of a role is that role: its summary lane is not drawn twice.
    const single = { ...base, parts: { ...base.parts, condition: [{ text: "流動性", days: "tttttt" }], exit: [{ text: "最長6日", days: "-fft--" }] } };
    expect(partLanes(single).map(l => l.kind)).toEqual(["exit"]);
    // An unknown Signal leaves 買い成立 unknown unless a condition is false.
    const unknown = { ...base, days: { ...base.days, signal: [null, 0.6, 0.6, 0.2, 0.6, 0.7] } };
    expect(partLanes(unknown)[2].cells[0]).toMatchObject({ from: "2025-01-06", to: "2025-01-06", state: "u" });
    expect(partLanes({ ...base, parts: undefined })).toEqual([]);
  });

  it("says in the marks which terms made the Condition fail and which made the Exit sell", () => {
    expect(termsWhere(base, "condition", 3, "f")).toEqual(["転換"]);
    expect(termsWhere(base, "exit", 3, "t")).toEqual(["最長6日"]);
    expect(termsWhere({ ...base, parts: undefined }, "exit", 3, "t")).toEqual([]);
    const marks = signalMarks(base, true);
    expect(marks.find(m => m.kind === "signal-filtered")?.label).toBe("スコア 0.6 2025-01-10（Conditionが不成立 — 不成立: 転換）");
    const unknown = { ...base, parts: { ...base.parts, condition: [{ text: "流動性", days: "tttttt" }, { text: "転換", days: "tttfut" }] } };
    expect(signalMarks(unknown, true).find(m => m.kind === "signal-filtered")?.label).toContain("不明: 転換");
  });

  it("names a term by its variable when the script gives one", () => {
    const named = { ...base, parts: { ...base.parts,
      condition: [{ text: "(s.close > 100)", name: "liquidity", days: "tttttt" }, { text: "s.close > s.open | s.low < 1", name: null, days: "tttfft" }],
      exit: [{ text: "(position.bars_held >= 6)", name: "time_stop", days: "-fft--" }] } };
    expect(partLanes(named).filter(l => l.kind === "condition" || l.kind === "exit").map(l => l.label)).toEqual(["条件 liquidity", "条件 s.close > s.open | s.low < 1", "売り time_stop"]);
    expect(termsWhere(named, "exit", 3, "t")).toEqual(["time_stop"]);
    expect(partsReadout(named, "2025-01-09")).toBe("条件 liquidity ○ / 条件 s.close > s.open | s.low < 1 × ｜ 売り time_stop ○");
  });

  it("adds a variable's @comment to its lane, the reasons on a mark and the terms that sold, without changing the name", () => {
    const named = { ...base, parts: { ...base.parts,
      condition: [{ text: "(s.close > 100)", name: "liquidity", days: "tttttt" }, { text: "(s.close > s.open)", name: "turn", days: "tttfut" }],
      exit: [{ text: "(position.bars_held >= 6)", name: "time_stop", days: "-fft--" }] } };
    const comments = new Map([["turn", "前日の陰線のあとの陽線"], ["time_stop", "6営業日で手じまい"]]);
    const lanes = partLanes(named, comments);
    expect(lanes.filter(l => l.kind === "condition" || l.kind === "exit").map(l => [l.label, l.note])).toEqual([
      ["条件 liquidity", undefined], ["条件 前日の陰線のあとの陽線", "turn: 前日の陰線のあとの陽線"], ["売り 6営業日で手じまい", "time_stop: 6営業日で手じまい"]]);
    expect(termsWhere(named, "condition", 3, "f", comments)).toEqual(["前日の陰線のあとの陽線（turn）"]);
    expect(termsWhere(named, "exit", 3, "t", comments)).toEqual(["6営業日で手じまい（time_stop）"]);
    expect(signalMarks(named, true, comments).find(m => m.kind === "signal-filtered")?.label).toContain("不明: 前日の陰線のあとの陽線（turn）");
    // A term told by its expression (no name) gets no comment, and a long comment is cut.
    expect(termsWhere({ ...base, parts: { ...base.parts, condition: [{ text: "x > 1", days: "ffffff" }] } }, "condition", 0, "f", comments)).toEqual(["x > 1"]);
    expect(termsWhere(named, "condition", 3, "f", new Map([["turn", "あ".repeat(60)]]))[0]).toBe(`${"あ".repeat(29)}…（turn）`);
  });

  it("reads what each term said on the day under the pointer", () => {
    expect(partsReadout(base, "2025-01-09")).toBe("条件 流動性 ○ / 条件 転換 × ｜ 売り 幅のトレーリング ？ / 売り 最長6日 ○");
    expect(partsReadout(base, "2025-01-06")).toBe("条件 流動性 ○ / 条件 転換 ○");
    expect(partsReadout(base, "2030-01-01")).toBe("");
    // The comment first when the term is a variable that has one.
    const named = { ...base, parts: { ...base.parts, condition: [{ text: "(s.close > 100)", name: "liquidity", days: "tttttt" }], exit: [] } };
    expect(partsReadout(named, "2025-01-09", new Map([["liquidity", "出来高が十分ある"]]))).toBe("");
    expect(partsReadout({ ...named, parts: { ...named.parts, condition: [{ text: "(s.close > 100)", name: "liquidity", days: "tttttt" }, { text: "x > 1", name: "turn", days: "tttttt" }] } }, "2025-01-09", new Map([["liquidity", "出来高が十分ある"]]))).toBe("条件 出来高が十分ある ○ / 条件 turn ○");
  });
});

it("movingAverage starts after the days it needs, and leaves a day unknown when the window has an unknown value or a mean of 0", () => {
  const days = ["a", "b", "c", "d", "e", "f"];
  expect(movingAverage(days, [10, 20, 30, null, 50, 60], 3).map(p => p.value)).toEqual([null, null, 20, null, null, null]);
  expect(movingAverage(days, [0, 0, 0, 4, 4, 4], 3).map(p => p.value)).toEqual([null, null, null, 4 / 3, 8 / 3, 4]);
});

it("draws the volume's 5- and 25-day averages under the bars, and a legend entry or the volume chart's menu switches each", async () => {
  const date = Array.from({ length: 60 }, (_, i) => new Date(Date.UTC(2025, 0, 6 + i)).toISOString().slice(0, 10));
  const price = date.map((_, i) => 100 + i);
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: date[0], to: date[59] },
    days: { date, close: price, adj_open: price, adj_high: price, adj_low: price, adj_close: price, adj_volume: date.map((_, i) => 1000 + i), signal: date.map(() => 0.6), condition: date.map(() => true), qualified: date.map(() => true) },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  })));
  const { container } = render(<InstrumentTrace definition={definition} shape={{ ...shape, condition: false }} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  // The 5-day line starts on the 5th day (56 days), the 25-day line on the 25th (36 days).
  const d = (cls: string) => container.querySelector(`path.strategy-line-volume-ma-${cls}`)!.getAttribute("d")!;
  expect(d("short").match(/[ML]/g)).toHaveLength(56);
  expect(d("long").match(/[ML]/g)).toHaveLength(36);
  fireEvent.click(screen.getByRole("button", { name: "出来高5日平均" }));
  expect(container.querySelector("path.strategy-line-volume-ma-short")).toBeNull();
  expect(container.querySelector("path.strategy-line-volume-ma-long")).not.toBeNull();
  fireEvent.click(screen.getAllByRole("button", { name: /^表示/ })[1]);
  fireEvent.click(screen.getByRole("checkbox", { name: /出来高5日平均/ }));
  expect(container.querySelector("path.strategy-line-volume-ma-short")).not.toBeNull();
});

it("draws the volume and Signal charts low, and a chart's 高さ choice widens just that one", async () => {
  const date = Array.from({ length: 30 }, (_, i) => new Date(Date.UTC(2025, 0, 6 + i)).toISOString().slice(0, 10));
  const price = date.map((_, i) => 100 + i);
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer({
    instrument_id: "JP_7203", code: "7203", name: "トヨタ自動車", period: { from: date[0], to: date[29] },
    days: { date, close: price, adj_open: price, adj_high: price, adj_low: price, adj_close: price, adj_volume: price, signal: date.map(() => 0.6), condition: date.map(() => true), qualified: date.map(() => true) },
    threshold: 0.5, levels: [], levels_omitted: 0, trades: [],
  })));
  render(<InstrumentTrace definition={definition} shape={{ ...shape, condition: false }} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  const heightOfChart = (name: RegExp) => Number(screen.getByRole("img", { name }).getAttribute("viewBox")!.split(" ")[3]);
  const [volume, signal] = [heightOfChart(/^出来高/), heightOfChart(/^スコア/)];
  expect(volume).toBe(72);
  expect(signal).toBe(96);
  // The volume chart's own menu: 高い widens it and leaves the Signal chart as it is.
  fireEvent.click(screen.getAllByRole("button", { name: /^表示/ })[1]);
  fireEvent.click(screen.getByRole("radio", { name: "高い" }));
  expect(heightOfChart(/^出来高/)).toBe(150);
  expect(heightOfChart(/^スコア/)).toBe(96);
  fireEvent.click(screen.getByRole("radio", { name: "低い" }));
  expect(heightOfChart(/^出来高/)).toBe(72);
});

describe("swingPoints", () => {
  const bar = (high: number, low: number) => ({ high, low });
  it("marks the bar whose high (low) is the highest (lowest) of n bars each side, and not the bars without n on both sides", () => {
    const bars = [bar(5, 4), bar(6, 5), bar(9, 8), bar(7, 6), bar(5, 3), bar(6, 5), bar(8, 7)];
    expect(swingPoints(bars, 2)).toEqual({ highs: [2], lows: [4] });
    expect(swingPoints(bars, 1)).toEqual({ highs: [2], lows: [4] });
    expect(swingPoints(bars, 3)).toEqual({ highs: [], lows: [] });
  });
  it("marks the first of equal highs only, and nothing for n below 1", () => {
    const bars = [bar(1, 1), bar(9, 5), bar(9, 6), bar(1, 7), bar(1, 8)];
    expect(swingPoints(bars, 1).highs).toEqual([1]);
    expect(swingPoints(bars, 0)).toEqual({ highs: [], lows: [] });
  });
});

it("draws swing highs above and swing lows below the bars once a number of bars is chosen in the menu, and none before", async () => {
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: "2025-01-06" }) : answer(chartTrace())));
  render(<InstrumentTrace definition={definition} shape={shape} charts={0} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  expect(document.querySelector(".strategy-swing")).toBeNull();
  openMenu();
  const menu = await screen.findByRole("group", { name: /の表示$/ });
  fireEvent.click(within(menu).getByRole("radio", { name: /前後3本/ }));
  // Three days are too few for a swing of 3 bars on each side: no mark, but the choice is kept.
  expect(within(menu).getByRole("radio", { name: /前後3本/ })).toBeChecked();
  expect(document.querySelectorAll(".strategy-swing-high, .strategy-swing-low")).toHaveLength(0);
});

it("puts a hollow mark above the bar of a swing high and below the bar of a swing low, from the bars on the screen", async () => {
  const date = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09", "2025-01-10", "2025-01-14", "2025-01-15", "2025-01-16", "2025-01-17"];
  const high = [5, 6, 7, 8, 9, 8, 7, 6, 5], low = [3, 4, 5, 6, 7, 6, 5, 4, 3];
  const trace = {
    ...chartTrace(), period: { from: date[0], to: date[8] },
    days: { date, close: high, adj_open: high, adj_high: high, adj_low: low, adj_close: high, adj_volume: high, signal: high.map(() => 0.5), condition: high.map(() => true), qualified: high.map(() => true) },
  };
  stubFetch(vi.fn(async (url: RequestInfo | URL) => String(url).endsWith("/earliest") ? answer({ from: date[0] }) : answer(trace)));
  render(<InstrumentTrace definition={definition} shape={shape} charts={0} parameters={[]} context={context} />);
  await screen.findByText(/売買は0回/);
  openMenu();
  const menu = await screen.findByRole("group", { name: /の表示$/ });
  fireEvent.click(within(menu).getByRole("radio", { name: /前後3本/ }));
  // Only the fifth day has 3 bars on both sides; it is the highest high, and its low is not the lowest of the seven.
  expect(document.querySelectorAll(".strategy-swing-high")).toHaveLength(1);
  expect(document.querySelectorAll(".strategy-swing-low")).toHaveLength(0);
  expect(document.querySelector(".strategy-swing-high title")?.textContent).toContain("2025-01-10");
  fireEvent.click(within(menu).getByRole("radio", { name: "出さない" }));
  expect(document.querySelector(".strategy-swing")).toBeNull();
});

it("hands the height of the picker bar to the mark of a previous result, so that the mark can stick under it", async () => {
  const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(56);
  stubFetch(vi.fn(async () => new Response("{}", { status: 400, headers: { "content-type": "application/json" } })));
  render(<InstrumentTrace definition={definition} shape={shape} parameters={[]} context={context} />);
  const section = document.querySelector<HTMLElement>(".strategy-trace")!;
  expect(section.style.getPropertyValue("--trace-bar-h")).toBe("56px");
  height.mockRestore();
});
