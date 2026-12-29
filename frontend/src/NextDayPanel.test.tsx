import { render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { NextDayPanel } from "./StrategyPreview";

afterEach(() => vi.unstubAllGlobals());

it("shows the orders for the next open and the holdings of a trial to the last day, and says how to get them otherwise", async () => {
  const bodies: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    bodies.push([String(url), JSON.parse(init!.body as string)]);
    return new Response(JSON.stringify({
      preview_id: "p1", decision_start: "", decision_end: "", result: {}, counts: {}, decisions: {},
      open_orders: [{ order_id: 1, instrument_id: "JP_7203", decision_time: "2026-11-21T09:00:00Z", direction: "BUY", reason: "ENTRY", rank: 1, estimated_quantity: 100, estimated_price: 3000 }],
      open_holdings: [{ instrument_id: "JP_6758", quantity: 100, price: 3300, market_value: 330000, bars_held: 4, entry_price: 3000, stage: 0 }],
    }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  const names = new Map([["JP_7203", "トヨタ"]]);
  const view = render(<NextDayPanel previewId="p1" to="2026-11-21" lastDay="2026-11-21" names={names} onExpired={() => {}} />);
  expect(await screen.findByRole("heading", { name: "2026-11-21 の判断: 翌営業日の寄付きの注文" })).toBeInTheDocument();
  expect(await screen.findByText("トヨタ")).toBeInTheDocument();
  expect(screen.getByText("2026-11-21 の終値での保有（1銘柄）")).toBeInTheDocument();
  expect(bodies).toEqual([["/api/strategies/preview/latest", { preview_id: "p1" }]]);
  view.rerender(<NextDayPanel previewId="p1" to="2026-10-31" lastDay="2026-11-21" names={names} onExpired={() => {}} />);
  expect(screen.getByText(/終了日を最後の日足（2026-11-21）にすると/)).toBeInTheDocument();
  expect(bodies).toHaveLength(1);
});
