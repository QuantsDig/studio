import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { FxDayView, bidBars, dayLines, dayText, tradeDays } from "./FxDay";
import type { FxDay } from "./api";

afterEach(() => vi.unstubAllGlobals());

const table = {
  columns: ["day", "trades", "sum_pips", "sum_return", "stop", "take", "exit", "max_bars"],
  rows: [["2024-03-15", 1, 12.3, 0.0008, 0, 1, 0, 0], ["2024-03-18", 2, -20.04, -0.0013, 1, 0, 1, 0]],
};

const bar = (t: string, o: number, h: number, l: number, c: number) => [t, o, h, l, c, o + 0.003, h + 0.003, l + 0.003, c + 0.003];
const day = (d: string): FxDay => ({
  kind: "fx_day", asset: "gmo.fx.usdjpy.m1", pair: "USD_JPY", frame: "m1", trial_frame: "m15", pip_size: 0.01, day: d,
  from: `${d}T06:00+09:00`, to: `${d}T06:00+09:00`.replace(/(\d\d)T/, (_, x) => `${String(Number(x) + 1).padStart(2, "0")}T`),
  bars: { columns: ["t", "bid_open", "bid_high", "bid_low", "bid_close", "ask_open", "ask_high", "ask_low", "ask_close"],
    rows: [bar(`${d}T09:00+09:00`, 150.1, 150.2, 150.0, 150.15), bar(`${d}T09:01+09:00`, 150.15, 150.3, 150.1, 150.12)] },
  trades: [{ entry_time: `${d}T09:00+09:00`, side: "short", entry_price: 150.1, exit_time: `${d}T09:45+09:00`, exit_price: 150.3, reason: "STOP",
    bars: 3, return: -0.00133, pips: -20.0, stop_price: 150.3, take_price: 149.9 }],
  open_position: null, lines: [],
});

it("reads the trial's days and the BID candles of a day", () => {
  const days = tradeDays(table);
  expect(days[1]).toEqual({ day: "2024-03-18", trades: 2, pips: -20.04, ret: -0.0013, stop: 1, take: 0, exit: 1, maxBars: 0 });
  expect(dayText(days[1])).toBe("2024-03-18（2回、-20.0 pips、損切り1）");
  expect(dayText(days[0])).toBe("2024-03-15（1回、+12.3 pips）");
  expect(bidBars(day("2024-03-18")).map(b => b.close)).toEqual([150.15, 150.12]);
  expect(tradeDays(undefined)).toEqual([]);
});

it("opens the last day, then a day from the list of the days with a stop, with the trades marked on the bars", async () => {
  const fetch = vi.fn(async (url: RequestInfo | URL) => {
    const m = /fx_day\/(\d{4}-\d\d-\d\d)\/m1$/.exec(String(url));
    return new Response(JSON.stringify(day(m![1])), { status: 200, headers: { "content-type": "application/json" } });
  });
  vi.stubGlobal("fetch", fetch);
  render(<FxDayView runId="r1" days={tradeDays(table)} trialFrame="m15" pair="USD_JPY" />);
  // The last day first.
  await screen.findByRole("img", { name: "2024-03-18 の足と売買（取引1回）" });
  expect(String(fetch.mock.calls[0][0])).toBe("/api/qql/runs/r1/fx_day/2024-03-18/m1");
  const chart = screen.getByRole("img", { name: /の足と売買/ });
  // A sale: a triangle pointing down at its entry, the exit a circle, the trade lost (orange), its stop and take dashed.
  expect(chart.querySelector(".fx-day-entry.fx-day-short")).not.toBeNull();
  expect(chart.querySelector(".fx-day-trade.fx-day-loss .fx-day-exit title")!.textContent).toBe("売り 09:00 150.100 → 損切り 09:45 150.300（-20.0 pips）");
  expect(chart.querySelectorAll(".fx-day-stop, .fx-day-take")).toHaveLength(2);
  const trades = screen.getByRole("table", { name: "この日の取引" });
  expect(within(trades).getAllByRole("row")[1].textContent).toContain("損切り-20.0 pips（-0.133%）");
  // The days with a stop, each opening its chart.
  fireEvent.click(screen.getByText("損切りのあった日（1日）"));
  fireEvent.click(screen.getByRole("button", { name: "2024-03-18（2回、-20.0 pips、損切り1）" }));
  fireEvent.click(screen.getByRole("button", { name: "前の日" }));
  await screen.findByRole("img", { name: "2024-03-15 の足と売買（取引1回）" });
  expect(screen.getByRole("button", { name: "前の日" })).toBeDisabled();
  // A trade in the table zooms the chart onto it, and back.
  fireEvent.click(screen.getByRole("button", { name: "この取引に寄る" }));
  fireEvent.click(screen.getByRole("button", { name: "1日全体に戻す" }));
  expect(screen.queryByRole("button", { name: "1日全体に戻す" })).toBeNull();
});

const line = (name: string, condition: boolean, values: (number | null)[], d = "2024-03-18") => ({
  name, text: `${name}の式`, condition, frame: "m15", columns: ["t", "value"],
  rows: values.map((v, i) => [`${d}T09:${String(i * 15).padStart(2, "0")}+09:00`, v] as [string, number | null]),
});

it("puts a let line over the prices, in a pane of its own scale, or as a lane of a condition", () => {
  const bars = [{ high: 150.3, low: 150.0 }];
  const placed = dayLines([line("ema", false, [150.1, null, 150.2]), line("rsi", false, [55, 60, 40]), line("up", true, [1, 0, 1])], bars, 15 * 60_000);
  expect(placed.map(l => l.place)).toEqual(["price", "pane", "condition"]);
  // A value is placed at the close of its bar.
  expect(placed[0].points[0]).toEqual({ t: Date.parse("2024-03-18T09:15+09:00"), v: 150.1 });
  expect(placed[0].points[1].v).toBeNull();
});

it("draws the let lines of the day and switches each off from its name", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ ...day("2024-03-18"),
    lines: [line("ema", false, [150.1, 150.15, 150.2]), line("rsi", false, [55, 60, 40]), line("up", true, [1, 0, 1])] }),
    { status: 200, headers: { "content-type": "application/json" } })));
  render(<FxDayView runId="r1" days={tradeDays(table)} trialFrame="m15" pair="USD_JPY" />);
  const chart = await screen.findByRole("img", { name: /の足と売買/ });
  expect(chart.querySelectorAll("path.fx-day-line")).toHaveLength(2);
  expect(chart.querySelector(".fx-day-pane path")!.querySelector("title")!.textContent).toBe("rsi = rsiの式");
  expect(chart.querySelectorAll(".fx-day-lane rect")).toHaveLength(2);
  const legend = screen.getByRole("group", { name: "式の線" });
  fireEvent.click(within(legend).getByRole("button", { name: "rsi" }));
  expect(within(legend).getByRole("button", { name: "rsi" })).toHaveAttribute("aria-pressed", "false");
  expect(chart.querySelector(".fx-day-pane")).toBeNull();
});
