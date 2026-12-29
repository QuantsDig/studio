import { render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ReportFx, sizeText } from "./ReportFx";

afterEach(() => { vi.unstubAllGlobals(); });

const json = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
const at = (iso: string) => Date.parse(iso);
// `GET /api/fx/book` as live.md §7 has it (synthetic).
const book = {
  account: "a1", from: at("2026-11-07T00:00:00Z"), to: at("2026-12-07T05:00:00Z"),
  bindings: [
    { pair: "USD_JPY", strategy: { id: "s47", version: 4 }, signal: true, mode: "auto", since: at("2026-12-04T22:15:00Z") },
    { pair: "EUR_JPY", strategy: { id: "s46", version: 6 }, signal: true, mode: "manual", since: at("2026-12-01T00:00:00Z") },
  ],
  positions: [
    { position: "9", pair: "USD_JPY", side: "SELL", size: "1000", closed_size: "0", opened_at: at("2026-12-07T04:00:00Z"), closed_at: null, open_price: "151.410", close_price: null,
      pips: null, realized_pnl: null, origin: "manual", keeper: "person", strategy: null, closes: [], closed_by: null },
    { position: "8", pair: "USD_JPY", side: "BUY", size: "1000", closed_size: "1000", opened_at: at("2026-12-06T01:00:00Z"), closed_at: at("2026-12-06T03:00:00Z"),
      open_price: "151.230", close_price: "151.030", pips: "-20.0", realized_pnl: "-200", origin: "auto", keeper: "strategy", strategy: { id: "s47", version: 4 },
      closes: [{ at: at("2026-12-06T03:00:00Z"), size: "1000", price: "151.030", by: "RESTING", realized_pnl: "-200" }], closed_by: "RESTING" },
    { position: "7", pair: "EUR_JPY", side: "BUY", size: "1000", closed_size: "1000", opened_at: at("2026-12-05T01:00:00Z"), closed_at: at("2026-12-05T02:00:00Z"),
      open_price: "163.100", close_price: "163.250", pips: "15.0", realized_pnl: "150", origin: "outside", keeper: null, strategy: null,
      closes: [{ at: at("2026-12-05T02:00:00Z"), size: "1000", price: "163.250", by: "OUTSIDE", realized_pnl: "150" }], closed_by: "OUTSIDE" },
  ],
  fills_noted_at: at("2026-12-07T04:01:00Z"), as_of: at("2026-12-07T05:00:00Z"),
};

it("shows each pair × Strategy with the way it runs now, then the positions with who opened them and how they closed", async () => {
  vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url);
    if (path === "/api/accounts") return json({ accounts: [
      { account_id: "a1", name: "GMO 本番", provider: "gmo-fx", stage: 2 },
      { account_id: "a2", name: "読み取りだけ", provider: "gmo-fx", stage: 1 },
    ] });
    if (path === "/api/fx/book?account=a1") return json(book);
    return new Response("{}", { status: 404 });
  }));
  render(<ReportFx />);
  expect(await screen.findByRole("heading", { name: "GMO 本番" })).toBeInTheDocument();
  expect(screen.queryByText("読み取りだけ")).toBeNull();
  const modes = (await screen.findByRole("heading", { name: "ペアと Strategy（いまの形）" })).nextElementSibling as HTMLElement;
  const usd = within(modes).getByText("USD/JPY").closest("tr")!;
  expect(usd).toHaveTextContent("s47 版4");
  expect(usd).toHaveTextContent("全自動");
  expect(usd).toHaveTextContent("12/05 07:15");
  expect(within(modes).getByText("EUR/JPY").closest("tr")).toHaveTextContent("手動");
  const held = screen.getByRole("heading", { name: "持っている建玉（書き留めた約定から）" }).nextElementSibling as HTMLElement;
  expect(held).toHaveTextContent("売り");
  expect(held).toHaveTextContent("手動");
  expect(held).toHaveTextContent("本人");
  const closed = screen.getByRole("heading", { name: /閉じた建玉/ }).nextElementSibling as HTMLElement;
  const rows = within(closed).getAllByRole("row").slice(1);
  expect(rows[0]).toHaveTextContent("自動 s47 版4");
  expect(rows[0]).toHaveTextContent("預けた損切り・利確");
  expect(rows[0]).toHaveTextContent("-20.0");
  expect(rows[1]).toHaveTextContent("QuantsDigの外");
  expect(rows[1]).toHaveTextContent("+15.0");
});

it("leaves the section out when no FX account takes orders", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => json({ accounts: [] })));
  const { container } = render(<ReportFx />);
  await new Promise(r => setTimeout(r, 0));
  expect(container.textContent).toBe("");
});

it("shows what is left of a partly closed position", () => {
  const p = { ...book.positions[0], size: "3000", closed_size: "1000" } as Parameters<typeof sizeText>[0];
  expect(sizeText(p, true)).toBe("2,000");
  expect(sizeText(p)).toBe("3,000");
});
