// The detail tables and the instrument panel (旧番号 2033): their words read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { strategyApi, type DecisionRow, type DetailKind, type DetailPage, type FillRow, type InstrumentView } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { InstrumentPanel, StrategyDetails, tradeBandsOf } from "./StrategyDetails";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
const fill = (order_id: number, day: string, quantity: number): FillRow =>
  ({ order_id, instrument_id: "JP_7203", fill_time: `${day}T00:00:00Z`, quantity, price: 100, cost: 1 });
const decision = (day: string, over: Partial<DecisionRow> = {}): DecisionRow => ({
  observation_day: day, decision_time: `${day}T00:00:00Z`, instrument_id: "JP_7203", qualification: "QUALIFIED", order_qualification: "QUALIFIED",
  filter: { value: 1, reason: null }, entry: { value: 2.5, reason: null }, exit: { value: 0, reason: null }, held: false, outcome: "CANDIDATE", adopted: true, ...over,
});
const ref = { preview_id: "p1" };
const period = { from: "2025-01-01", to: "2025-12-31" };

beforeEach(() => {
  vi.spyOn(strategyApi, "details").mockImplementation((async (_r: unknown, kind: DetailKind) => {
    if (kind === "decisions") return { preview_id: "p1", kind, page: 0, page_rows: 50, total: 1, rows: [decision("2025-02-03", { held: true, position: { bars_held: 3, entry_price: 100, first_entry_price: 100, high_since_entry: 110, lots: 2, stage: 1, exit_terms: [] } })] } satisfies DetailPage<"decisions">;
    if (kind === "volume_limits") return { preview_id: "p1", kind, page: 0, page_rows: 50, total: 1, rows: [{ order_id: 1, instrument_id: "JP_7203", day: "2025-02-04", quantity_before: 300, quantity_filled: 0, session_volume: 1000, unit: 100 }] } satisfies DetailPage<"volume_limits">;
    const page = (rows: unknown[], extra = {}) => ({ preview_id: "p1", kind, page: 0, page_rows: 50, total: rows.length, rows, ...extra });
    if (kind === "orders") return page([{ order_id: 1, instrument_id: "JP_7203", decision_time: "2025-02-03T00:00:00Z", resolution_time: "2025-02-04T00:00:00Z", direction: "BUY", priority: 1, reason: "ENTRY", status: "FILLED", cash_before: 1000, cash_after: 900 }]);
    if (kind === "contributions") return page([{ as_of: "2025-02-04", instrument_id: "JP_7203", quantity_before: 0, quantity_after: 100, holding_value_change: 10, trading_cashflow: -10000, cost: 1, contribution: 9, total_change: 9 }]);
    if (kind === "instruments") return page([{ instrument_id: "JP_7203", contribution: 9, holding_value_change: 10, trading_cashflow: -10000, cost: 1, buys: 1, sells: 1, quantity_after: 0 }], { total_change: 9, cash_adjustment: 0 });
    if (kind === "holdings") return page([{ as_of: "2025-02-04", instrument_id: "JP_7203", quantity: 100, price: 101, market_value: 10100 }]);
    return { preview_id: "p1", kind, page: 0, page_rows: 50, total: 2, rows: [fill(1, "2025-02-04", 100), { ...fill(2, "2025-03-04", -100), tax: -5 }] } satisfies DetailPage<"trades">;
  }) as never);
  vi.spyOn(strategyApi, "instrument").mockResolvedValue({
    preview_id: "p1", instrument_id: "JP_7203", code: "7203", name: "Sample", period, decisions: [decision("2025-02-03")], decisions_truncated: true,
    fills: [fill(1, "2025-02-04", 100), fill(2, "2025-03-04", -100)],
    prices: [{ day: "2025-02-03", open: 100, high: 105, low: 99, close: 101 }, { day: "2025-03-04", open: 110, high: 112, low: 108, close: 111 }],
    splits: [{ day: "2025-02-20", factor: 2 }],
  } satisfies InstrumentView);
});
afterEach(() => { cleanup(); setLang("ja"); vi.restoreAllMocks(); });

const tables = (container: HTMLElement) => [...container.querySelectorAll("table")].map(t => t.textContent ?? "").join(" ");

it("keeps the Japanese tables as they were", async () => {
  const { container } = render(<StrategyDetails result={ref} period={period} names={new Map()} onSelectInstrument={() => undefined} onExpired={() => undefined} />);
  expect(await screen.findByText("約定（始値）")).toBeInTheDocument();
  expect(screen.getByRole("tab", { name: "銘柄別の寄与" })).toBeInTheDocument();
  expect(container.textContent).toContain("2件中 1〜2件");
  expect(container.textContent).toContain("100株");
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("reads the tables in English: headings, units, counts, tabs", async () => {
  setLang("en");
  const { container } = render(<StrategyDetails result={ref} period={period} names={new Map()} onSelectInstrument={() => undefined} onExpired={() => undefined} />);
  expect(await screen.findByText("Fill (at the open)")).toBeInTheDocument();
  expect(container.textContent).toContain("1–2 of 2");
  expect(container.textContent).toContain("100 shares");
  expect(container.textContent).toContain("returned");
  expect(screen.getByRole("button", { name: "Make a CSV (2 rows)" })).toBeInTheDocument();
  expect(written.test(container.textContent ?? "")).toBe(false);
  for (const name of ["Decisions", "Orders", "Contributions", "Contribution by instrument", "Holdings", "Ratio to volume"]) {
    fireEvent.click(screen.getByRole("tab", { name }));
    await waitFor(() => expect(screen.getByRole("tab", { name })).toHaveAttribute("aria-selected", "true"));
    await waitFor(() => expect(screen.queryByText("Loading…")).toBeNull());
    expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
    expect(written.test(tables(container))).toBe(false);
  }
});

it("says a sort in English when a heading is pressed", async () => {
  setLang("en");
  render(<StrategyDetails result={ref} period={period} names={new Map()} onSelectInstrument={() => undefined} onExpired={() => undefined} />);
  fireEvent.click(await screen.findByRole("button", { name: "Fill (at the open)" }));
  await waitFor(() => expect(screen.getByText(/by Fill \(at the open\), oldest first; rows with no value come last/)).toBeInTheDocument());
});

it("words the bands of a trade in both languages", () => {
  const fills = [fill(1, "2025-02-04", 100), fill(2, "2025-03-04", -100), fill(3, "2025-04-01", 100)];
  const prices = [{ day: "2025-06-30", close: 120 }];
  const ja = tradeBandsOf(fills, "2025-06-30", [], [], prices);
  expect(ja[0].label).toContain("買値100 → 売値100");
  expect(ja[1].text).toBe("保有中 +20.0%");
  setLang("en");
  const en = tradeBandsOf(fills, "2025-06-30", [], [], prices);
  expect(en[0].label).toBe("Sale 2025-02-04 to 2025-03-04, buy price 100 → sell price 100 (0.0%)");
  expect(en[1].text).toBe("Open +20.0%");
  expect(written.test(JSON.stringify(en))).toBe(false);
  const split = tradeBandsOf(fills, "2025-06-30", [], [{ day: "2025-02-20" }], prices);
  expect(split[0].text).toBe("Split in between");
  expect(split[0].label).toContain("no profit or loss is shown");
});

it("reads the instrument panel in English", async () => {
  setLang("en");
  const { container } = render(<InstrumentPanel result={ref} instrumentId="JP_7203" onExpired={() => undefined} onClose={() => undefined} />);
  expect(await screen.findByText("Sample (7203)")).toBeInTheDocument();
  expect(screen.getByText("How to read the chart")).toBeInTheDocument();
  expect(screen.getByText("Decisions of this instrument (1; the first 1,024 only)")).toBeInTheDocument();
  expect(container.textContent).toContain("adj_close");
  expect(container.textContent).toContain("Split days: 2025-02-20 (adjustment factor 2)");
  expect(screen.getByRole("button", { name: "Close the instrument view" })).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  expect(written.test(tables(container))).toBe(false);
});
