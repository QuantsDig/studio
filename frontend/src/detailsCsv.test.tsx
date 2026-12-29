import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { CSV_MAX_ROWS, readAllRows, toCsv } from "./detailsCsv";
import { StrategyDetails } from "./StrategyDetails";
import type { FillRow } from "./api";

afterEach(() => vi.unstubAllGlobals());

const fill = (i: number): FillRow => ({ order_id: i, instrument_id: "JP_7203", fill_time: `2025-01-${String(7 + (i % 20)).padStart(2, "0")}T00:00:00Z`, quantity: i % 2 ? -100 : 100, price: 1000.5, cost: 100.05, tax: i % 2 ? 20 : 0 });

/** A Service with `total` fills, 50 a page; the bodies it was asked are kept. */
function service(total: number) {
  const asked: Record<string, unknown>[] = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(init!.body as string);
    asked.push(body);
    const page = body.page ?? 0;
    const n = body.kind === "trades" ? total : 0;
    const rows = Array.from({ length: Math.max(0, Math.min(50, n - page * 50)) }, (_, k) => fill(page * 50 + k));
    return new Response(JSON.stringify({ preview_id: "p", kind: body.kind, page, page_rows: 50, total: n, rows }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  return asked;
}

it("writes the screen's headings and the numbers as they are, quoting a field with a comma", () => {
  const text = toCsv("trades", [fill(1)], new Map([["JP_7203", "トヨタ自動車, 本社"]]));
  expect(text).toBe("約定日,銘柄コード,銘柄名,売買,数量（株）,約定価格（slippage込み）,手数料,税,注文番号\r\n2025-01-08,7203,\"トヨタ自動車, 本社\",売り,100,1000.5,80.05,20,1\r\n");
});

it("reads every page under the filter", async () => {
  const asked = service(120);
  const progress: number[] = [];
  const rows = await readAllRows({ preview_id: "p" }, "trades", { instrument_id: "JP_7203" }, read => progress.push(read));
  expect(rows).toHaveLength(120);
  expect(asked.map(a => a.page)).toEqual([0, 1, 2]);
  expect(progress).toEqual([50, 100, 120]);
  // It asks for all of them in one page; a Service that gives 50 a page is read page by page.
  expect(asked[0]).toMatchObject({ page_rows: CSV_MAX_ROWS });
});

it("reads the rows in the screen's order", async () => {
  const asked = service(3);
  await readAllRows({ preview_id: "p" }, "trades", {}, () => {}, undefined, { key: "price", desc: true });
  expect(asked[0]).toMatchObject({ sort: { key: "price", desc: true }, page_rows: CSV_MAX_ROWS });
});

it("refuses a table longer than the limit before reading it all", async () => {
  const asked = service(CSV_MAX_ROWS + 1);
  await expect(readAllRows({ preview_id: "p" }, "trades", {}, () => {})).rejects.toThrow(/期間か銘柄で絞ってください/);
  expect(asked).toHaveLength(1);
});

it("offers the CSV of the table on the screen, and not of the decisions", async () => {
  service(3);
  const made: Blob[] = [];
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: (b: Blob) => { made.push(b); return "blob:x"; }, revokeObjectURL: () => {} }));
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  render(<StrategyDetails result={{ preview_id: "p" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  const details = screen.getByRole("region", { name: "詳細表" });
  fireEvent.click(await within(details).findByRole("button", { name: "CSVにする（3行）" }));
  await within(details).findByText("3行をCSVにしました。");
  expect(click).toHaveBeenCalledTimes(1);
  const bytes = new Uint8Array(await made[0].arrayBuffer());
  expect([...bytes.slice(0, 3)]).toEqual([0xef, 0xbb, 0xbf]);
  const text = await made[0].text();
  expect(text.startsWith("約定日,")).toBe(true);
  expect(text.trim().split("\r\n")).toHaveLength(4);
  click.mockRestore();
  fireEvent.click(within(details).getByRole("tab", { name: "判断" }));
  await waitFor(() => expect(within(details).queryByRole("button", { name: /CSVにする/ })).toBeNull());
});

it("sorts the table by a heading: up, down, then the table's own order", async () => {
  const asked = service(3);
  render(<StrategyDetails result={{ preview_id: "p" }} period={{ from: "2025-01-06", to: "2025-01-31" }} names={new Map()}
    onSelectInstrument={() => {}} onExpired={() => {}} />);
  const details = screen.getByRole("region", { name: "詳細表" });
  const price = await within(details).findByRole("button", { name: /約定価格/ });
  fireEvent.click(price);
  await within(details).findByText(/約定価格（slippage込み）の小さい順/);
  expect(asked.at(-1)).toMatchObject({ sort: { key: "price" }, page: 0 });
  fireEvent.click(await within(details).findByRole("button", { name: /約定価格/ }));
  await within(details).findByText(/約定価格（slippage込み）の大きい順/);
  expect(asked.at(-1)).toMatchObject({ sort: { key: "price", desc: true } });
  expect((await within(details).findByRole("columnheader", { name: /約定価格/ })).getAttribute("aria-sort")).toBe("descending");
  fireEvent.click(await within(details).findByRole("button", { name: /約定（始値）/ }));
  await within(details).findByText(/約定（始値）の古い順/);
  fireEvent.click(await within(details).findByRole("button", { name: /約定（始値）/ }));
  fireEvent.click(await within(details).findByRole("button", { name: /約定（始値）/ }));
  await waitFor(() => expect(within(details).queryByText(/の(古い|新しい|小さい|大きい)順/)).toBeNull());
  expect(asked.at(-1)!).not.toHaveProperty("sort");
  // 売買 and 数量 are not sorted (the quantity is signed: its order is not the column's).
  expect(within(details).queryByRole("button", { name: "売買" })).toBeNull();
});
