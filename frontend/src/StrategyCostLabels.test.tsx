import { fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { StrategyDetails } from "./StrategyDetails";
import { percent, yen } from "./strategyLabels";

afterEach(() => vi.unstubAllGlobals());

/**
 * The summary's 費用 is commission + slippage; a fill's `cost` is the commission only (the
 * slippage is inside its price). The detail tables must not call the commission 費用, or the
 * column's sum cannot be reconciled with the tile (persona round 6).
 */
it("names a fill's cost the commission and its price as including the slippage", async () => {
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    const rows = body.kind === "trades"
      ? [{ order_id: 1, instrument_id: "JP_7203", fill_time: "2025-01-07T00:00:00Z", quantity: 100, price: 1000.5, cost: 100.05 }]
      : [{ as_of: "2025-01-07T09:00:00Z", total_change: -200.05, cash_adjustment: 0, instrument_id: "JP_7203",
           quantity_before: 0, quantity_after: 100, holding_value_change: 99_850, trading_cashflow: -100_050, cost: 100.05, contribution: -300.05 }];
    return new Response(JSON.stringify({ preview_id: "p", kind: body.kind, page: 0, page_rows: 50, total: 1, rows }),
      { status: 200, headers: { "content-type": "application/json" } });
  }));
  render(<StrategyDetails result={{ preview_id: "p" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  const details = screen.getByRole("region", { name: "詳細表" });
  const headers = async () => (await within(details).findAllByRole("columnheader")).map(h => h.textContent);
  expect(await headers()).toEqual(["約定（始値）", "銘柄", "売買", "数量", "約定価格（slippage込み）", "手数料"]);
  fireEvent.click(within(details).getByRole("tab", { name: "寄与" }));
  await within(details).findByText("-300.05");
  // The contributions' cost holds the tax withheld too.
  expect(await headers()).toContain("手数料・税");
  expect(await headers()).not.toContain("費用");
});

it("never shows a value that rounds to zero as -0", () => {
  expect(percent(-0.000001)).toBe("0%");
  expect(percent(-0.0001)).toBe("-0.01%");
  expect(percent(0.554515)).toBe("55.45%");
  expect(yen(-0.001)).toBe("0");
  expect(yen(-1234.567)).toBe("-1,234.57");
});

/** The volume record (quantity-engine.md §4.2a): facts side by side, and a plain note for a result without the record. */
it("shows the shares before and after the volume cap, the share of the volume, and the amount cut", async () => {
  let recorded = true;
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    const rows = body.kind === "volume_limits" && recorded
      ? [
        { order_id: 1, instrument_id: "JP_72030", day: "2025-01-07", quantity_before: 5000, quantity_filled: 2000, session_volume: 2000, unit: 100, fill_price: 1000 },
        { order_id: 2, instrument_id: "JP_67580", day: "2025-01-08", quantity_before: 300, quantity_filled: 0, session_volume: 80, unit: 100, fill_price: null },
        { order_id: 3, instrument_id: "JP_99840", day: "2025-01-09", quantity_before: 100, quantity_filled: 100, session_volume: 100000, unit: 100, fill_price: 500 },
      ]
      : [];
    return new Response(JSON.stringify({ preview_id: "p", kind: body.kind, page: 0, page_rows: 50, total: rows.length, rows, ...(body.kind === "volume_limits" ? { recorded } : {}) }),
      { status: 200, headers: { "content-type": "application/json" } });
  }));
  const view = render(<StrategyDetails result={{ preview_id: "p" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  const details = screen.getByRole("region", { name: "詳細表" });
  fireEvent.click(within(details).getByRole("tab", { name: "出来高との比" }));
  const rows = await within(details).findAllByRole("row");
  const cells = (row: HTMLElement) => within(row).getAllByRole("cell").map(c => c.textContent);
  // 2,000 of 2,000 shares of volume = 100%; 3,000 shares (3,000,000 yen) cut.
  expect(cells(rows[1])).toContain("100%");
  expect(cells(rows[1])).toContain("3,000株");
  expect(cells(rows[1])).toContain("3,000,000円");
  // Released for want of one lot: no price, so no amount.
  expect(cells(rows[2])[4]).toBe("0株（1単元に届かず見送り）");
  expect(cells(rows[2])[7]).toBe("— (約定価格なし)");
  // Not cut: nothing to show as cut.
  expect(cells(rows[3])[6]).toBe("なし");
  view.unmount();
  recorded = false;
  render(<StrategyDetails result={{ preview_id: "p" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  fireEvent.click(within(screen.getByRole("region", { name: "詳細表" })).getByRole("tab", { name: "出来高との比" }));
  expect(await screen.findByText(/この結果には出来高の記録がありません/)).toBeInTheDocument();
});

it("offers the volume table only for a Preview result", () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ preview_id: "p", kind: "trades", page: 0, page_rows: 50, total: 0, rows: [] }), { status: 200 })));
  render(<StrategyDetails result={{ operation_id: "o1" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  expect(screen.queryByRole("tab", { name: "出来高との比" })).not.toBeInTheDocument();
});

/** A held position's Exit terms are read by the variable's comment, then its name; only a term the server could not name shows the expression (shortened). */
it("names the Exit's terms in the decisions by comment first, then by variable name, else the shortened expression", async () => {
  const bodies: Record<string, unknown>[] = [];
  const long = "close < (low_since_entry + 0.5 * (high_since_entry - low_since_entry)) and bars_held > 5";
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    bodies.push(body);
    const ok = { value: 1, reason: null };
    const rows = body.kind === "decisions" ? [{
      observation_day: "2025-01-07", decision_time: "2025-01-07T06:00:00Z", instrument_id: "JP_72030", qualification: "QUALIFIED", order_qualification: "QUALIFIED",
      filter: null, entry: { value: 0, reason: null }, exit: ok, held: true, outcome: "EXIT_SELL", adopted: true,
      position: {
        bars_held: 3, entry_price: 1000, first_entry_price: 1000, high_since_entry: 1100, lots: 1, stage: 0,
        exit_terms: [
          { text: "held3 expanded", name: "held3", comment: "3日たったら売る", value: 1, reason: null },
          { text: "crash expanded", name: "crash", value: 0, reason: null },
          { text: long, value: 0, reason: null },
        ],
      },
    }] : [];
    return new Response(JSON.stringify({ preview_id: "p", kind: body.kind, page: 0, page_rows: 50, total: rows.length, rows }), { status: 200 });
  }));
  render(<StrategyDetails result={{ preview_id: "p", definition: { script: "entry(1)" } }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  const details = screen.getByRole("region", { name: "詳細表" });
  fireEvent.click(within(details).getByRole("tab", { name: "判断" }));
  expect(await within(details).findByText("3日たったら売る")).toBeInTheDocument();
  expect(within(details).getByText("held3")).toBeInTheDocument();
  expect(within(details).getByText("crash")).toBeInTheDocument();
  expect(within(details).queryByText("held3 expanded")).not.toBeInTheDocument();
  expect(within(details).queryByText(long)).not.toBeInTheDocument();
  expect(within(details).getByText(`${long.slice(0, 39)}…`)).toHaveAttribute("title", long);
  // The script the result was made from goes along, so the server can name the terms.
  expect(bodies.find(b => b.kind === "decisions")?.definition).toEqual({ script: "entry(1)" });
});
