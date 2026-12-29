// The data settings in each language (旧番号 1449): what Japanese showed stays, and English shows the words of the same places.
import { render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import Setup from "./Setup";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import type { Snapshot } from "./api";

afterEach(() => { setLang("ja"); localStorage.clear(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const remote = (): Snapshot => ({
  demo: false,
  jquants: { credential: "CONFIGURED", rate_limit_per_minute: 5, rate_limit_error: null, connection: null, daily: { enabled: true, start: "2024-01-04" }, daily_hour_jst: 19, daily_compute_hour_jst: 1, coverage: { first: "2024-01-04", last: "2024-01-05", instruments: 4321, fetched_at: "2024-01-05T10:30:00Z" } },
  boj: { connection: null, coverage: null },
  settings: { target_gross_budget_jpy: 1_000_000, minimum_purchasable_lots: 1, withholding_tax: true, budget_follows_cash: true },
  tasks: [],
});
const serve = () => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL) => new Response(JSON.stringify(String(url) === "/api/setup" ? remote() : { error: { code: "NOT_FOUND", message: "no such API" } }), { status: String(url) === "/api/setup" ? 200 : 404, headers: { "content-type": "application/json" } })));

it("shows the source of each target by its name in Japanese, the Bank of Japan's too", async () => {
  serve();
  render(<Setup />);
  const boj = (await screen.findByRole("rowheader", { name: "USD/JPY" })).closest("tr")!;
  expect(within(boj).getByText("日本銀行（東京17時）")).toBeInTheDocument();
  expect(within(boj).getByText("APIキー不要")).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "データ設定" })).toBeInTheDocument();
});

it("shows the same places in English, and no key of the words as it is", async () => {
  setLang("en");
  serve();
  const { container } = render(<Setup />);
  await screen.findByRole("rowheader", { name: "USD/JPY" });
  expect(screen.getByRole("heading", { level: 1, name: "Data settings" })).toBeInTheDocument();
  const boj = screen.getByRole("rowheader", { name: "USD/JPY" }).closest("tr")!;
  expect(within(boj).getByText("Bank of Japan (Tokyo 5 pm)")).toBeInTheDocument();
  expect(within(screen.getByRole("rowheader", { name: "Japanese stocks" }).closest("tr")!).getByText("4,321 stocks")).toBeInTheDocument();
  expect(screen.getByText("¥1,000,000")).toBeInTheDocument();
  // A key shown as it is (a place moved with no word for it) is one of the keys of ja.ts.
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});
