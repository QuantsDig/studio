import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import LiveReport, { calendarBasis, noticeLine, orderedInstruments, orderLine } from "./LiveReport";
import type { InstrumentView, OpenOrder, PreviewContext } from "./api";

afterEach(() => { vi.unstubAllGlobals(); });

const context: PreviewContext = {
  sessions: ["2025-01-07", "2025-01-08"], first: "2025-01-07", last: "2025-01-08",
  instruments: [{ instrument_id: "JP_7203", code: "72030", name: "トヨタ" }], groups: [], default_instrument: "JP_7203",
};
const buy: OpenOrder = { order_id: 1, instrument_id: "JP_7203", decision_time: "2025-01-08T09:00:00Z", direction: "BUY", reason: "ENTRY_NEW", rank: 1, estimated_quantity: 100, estimated_price: 2500 };
const view: InstrumentView = {
  preview_id: "p", instrument_id: "JP_7203", code: "72030", name: "トヨタ", period: { from: "2025-01-07", to: "2025-01-08" },
  decisions: [], decisions_truncated: false, fills: [],
  prices: [{ day: "2025-01-07", open: 2400, high: 2520, low: 2390, close: 2500 }, { day: "2025-01-08", open: 2500, high: 2560, low: 2480, close: 2550 }],
  splits: [],
};

// The one read of the report (docs/spec/operations.md 「レポートの読み口」), synthetic.
const report = {
  frame: { data_last_day: "2025-01-08", today: "2025-01-10", calendar_days_behind: 2, generated_at: "2025-01-10T00:30:00Z" },
  accounts: [],
  operations: [{ operation_id: "o1", name: "本命", strategy_id: "s19", strategy_name: "s19", account: { kind: "virtual", account_id: null, label: "仮想口座(この運用専用)" },
    decision_day: "2025-01-08", current: true, execution: { kind: "OPEN_MARKET", session: { day: "2025-01-09", estimated: true } },
    buys: [{ order_id: 1, instrument_id: "JP_7203", rank: 1, estimated_quantity: 100, estimated_price: 2500, reason: "ENTRY_NEW" }],
    sells: [{ order_id: 2, instrument_id: "JP_9984", rank: null, estimated_quantity: null, estimated_price: null, reason: "EXIT_ALL" }],
    holdings: [{ instrument_id: "JP_9984", quantity: 100, bars_held: 4, entry_price: 1000, price: 1100 }], book: null, notice: null }],
  notices: [
    { kind: "DATA_BEHIND", data_last_day: "2025-01-08", today: "2025-01-10", calendar_days: 2, sessions: 2 },
    { kind: "ORDER_WITHOUT_ESTIMATE", operation_id: "o1", order_id: 2, instrument_id: "JP_9984", direction: "SELL", reason: "EXIT_ALL", estimated_quantity: null, estimated_price: null },
  ],
};

function json(value: unknown, status = 200) { return new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } }); }

it("shows each running operation's orders with a chart of the instrument, and says the facts to look at first, then the orders of the next session and what is held", async () => {
  const gets: string[] = [];
  const calendarBodies: { instruments?: string[] }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url);
    if (path === "/api/features/context") return json({ context, settings: { target_gross_budget_jpy: 1, minimum_purchasable_lots: 1 } });
    if (path === "/api/live-report") { gets.push(path); return json(report); }
    if (path === "/api/earnings-calendar") {
      const body = JSON.parse(init!.body as string);
      calendarBodies.push(body);
      const events = [
        { instrument_id: "JP_7203", code: "72030", name: "トヨタ", quarter: "fy", date: "2025-02-05", sessions_until: 18, listed_on_last_day: true },
        { instrument_id: "JP_6758", code: "67580", name: "ソニー", quarter: "3q", date: "2025-02-06", sessions_until: 19, listed_on_last_day: true },
      ];
      return json({ today: "2025-04-01", data_last_day: "2025-01-08", days_before_today: 83, from: "2025-01-08", to: "2025-02-08", unknown_instruments: [],
        events: body.instruments ? events.filter(e => body.instruments.includes(e.instrument_id)) : events });
    }
    if (path === "/api/strategies/preview/instrument") { expect(JSON.parse(init!.body as string)).toMatchObject({ operation_id: "o1" }); return json(view); }
    return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
  }));
  render(<LiveReport />);
  expect(await screen.findByRole("link", { name: "本命" })).toHaveAttribute("href", "/operations/o1");
  expect((await screen.findAllByText(/株価（分割調整済み、2025-01-08 まで）/)).length).toBe(2);
  expect(screen.getByText("買い 100株（新規購入）・概算 2,500円")).toBeInTheDocument();
  // What to do first: the facts, then the orders of the estimated next session, then what is held.
  expect(screen.getByRole("heading", { name: "今日の注意（2件）" })).toBeInTheDocument();
  expect(screen.getByText(/日足は 2025-01-08 までです（今日 2025-01-10 まで暦日で2日、営業日で2日/)).toBeInTheDocument();
  expect(screen.getByText(/運用「本命」の 9984 の売りは、概算の株数と価格がありません/)).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "2025-01-09（推定）の寄付きに出す注文" })).toBeInTheDocument();
  const held = screen.getByRole("heading", { name: "持っている銘柄（2025-01-08 の記録）" }).nextElementSibling!;
  expect(held).toHaveTextContent("9984");
  expect(held).toHaveTextContent("10%");
  // The dates of the instruments the orders name, with what the dates are (facts of the Lake's last day).
  expect(await screen.findByText("予定日は 2025-01-08 までに公表されたものです（今日の83日前）。2025-01-08 〜 2025-02-08 に入る分を出します。")).toBeInTheDocument();
  const dated = (await screen.findAllByText("2025-02-05"))[0].closest("tr")!;
  expect(dated).toHaveTextContent("7203トヨタ");
  expect(dated).toHaveTextContent("本決算");
  expect(dated).toHaveTextContent("注文あり");
  expect(screen.queryByText("2025-02-06")).toBeNull(); // another instrument's date waits for the market-wide list
  expect(calendarBodies[0]).toEqual({ instruments: ["JP_7203", "JP_9984"] });
  // The market-wide list is asked for only when it is opened.
  expect(calendarBodies).toHaveLength(1);
  fireEvent.click(screen.getByText("全銘柄の予定日"));
  expect(await screen.findByText("2025-02-06")).toBeInTheDocument();
  expect(calendarBodies[1]).toEqual({});
  await waitFor(() => expect(gets).toEqual(["/api/live-report"]));
});

it("lists an instrument once even when it has two orders", () => {
  const sell: OpenOrder = { ...buy, order_id: 2, direction: "SELL", reason: "EXIT_ALL", estimated_quantity: null, estimated_price: null };
  expect(orderedInstruments([buy, sell, { ...buy, order_id: 3, instrument_id: "JP_6758" }]).map(i => [i.instrument_id, i.orders.length])).toEqual([["JP_7203", 2], ["JP_6758", 1]]);
  expect(orderLine(sell)).toContain("株数なし");
});

it("says there is no day to count the dates from before any daily bars, not 「null」", () => {
  const empty = { today: "2026-12-08", data_last_day: null, days_before_today: null, from: null, to: null, events: [], unknown_instruments: [] };
  expect(calendarBasis(empty)).toBe("日足がまだないので、予定日を数える基準の日がありません。データ設定で日足を取得すると出ます。");
  expect(calendarBasis(empty)).not.toContain("null");
});

it("says an operation's ledger holdings are left out when the data to convert them by could not be read", () => {
  const line = noticeLine({ kind: "LEDGER_CONVERSIONS_UNREADABLE", operation_id: "o1", message: "x" }, () => "", () => "s29");
  expect(line).toEqual({ tag: "運用", text: "運用「s29」の台帳の保有は出していません。分割・併合の換算に使うデータを読めませんでした。", href: "/operations/o1" });
});
