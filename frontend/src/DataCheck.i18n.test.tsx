// The data check beside a period (旧番号 2033): its line, its fold and the plan ranges read in English, and the Japanese stays as it was.
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { DataCheckNote, PlanRanges, dataCheckLine, lastDayLine } from "./DataCheck";
import type { DataCheck } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });
const written = /[\u3040-\u30ff\u3400-\u9fff]/;

const plans = (covers: boolean[]) => ["Free", "Light", "Standard", "Premium"].map((plan, i) => ({ plan, provided: true, reaches: { from: "2024-08-01", to: "2026-08-24" }, covers_period: covers[i] }));
const check = (over: Partial<DataCheck> = {}): DataCheck => ({
  period: { from: "2021-01-04", to: "2026-10-30" }, today: "2026-11-19",
  needs: [
    { source: "equities/bars/daily", provider: "J-Quants", relation: "equity_bar", reads: ["close"], lake: { rows: 900, from: "2021-01-04", to: "2026-10-30" }, gaps: [], plans: plans([false, true, true, true]) },
    { source: "fins/summary", provider: "J-Quants", relation: "fins", reads: ["f_op"], lake: { rows: 1050, from: "2024-08-01", to: "2026-08-24" },
      gaps: [{ kind: "before_first_row", from: "2021-01-04", to: "2024-07-31" }, { kind: "after_last_row", from: "2026-08-25", to: "2026-10-30" }], plans: plans([false, true, true, true]) },
    { source: "boj/FM08/FXERD04", provider: "Bank of Japan", relation: "fx_usdjpy", reads: [], lake: { rows: 0, from: null, to: null }, gaps: [{ kind: "no_rows", from: "2021-01-04", to: "2026-10-30" }] },
  ],
  plan_table: { source: "https://example.test", checked_on: "2026-11-19", of: "" }, unchecked_roles: 2, data_last_day: "2026-08-24", days_before_today: 87,
  ...over,
} as DataCheck);
const answer = (value: DataCheck) => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } })));

it("keeps the Japanese line as it was", () => {
  expect(dataCheckLine(check())).toBe("期間 2021-01-04〜2026-10-30 のうち、Lakeにない日: 財務情報（決算短信） 2021-01-04〜2024-07-31（最初の行より前）ほか2件。この期間を取れるプラン: Light・Standard・Premium");
  expect(lastDayLine(check())).toBe("データの最後の日 2026-08-24（今日の87日前）");
});

it("says the line and the last day in English", () => {
  setLang("en");
  expect(dataCheckLine(check())).toBe("Of the period 2021-01-04 to 2026-10-30, days not in the Lake: Financial statements (earnings summary) 2021-01-04 to 2024-07-31 (before the first row) and 2 more. Plans that can fetch this period: Light, Standard, Premium");
  expect(lastDayLine(check())).toBe("Last day with data: 2026-08-24 (87 days before today)");
  expect(lastDayLine(check({ days_before_today: 1 }))).toBe("Last day with data: 2026-08-24 (1 day before today)");
  expect(lastDayLine(check({ days_before_today: 0 }))).toBe("Last day with data: 2026-08-24 (today)");
});

it("reads the fold in English: the sources, the Lake's rows and days, the plans", async () => {
  setLang("en");
  answer(check());
  render(<DataCheckNote source={{ definition: { script: "x" } as never }} parameters={{}} from="2021-01-04" to="2026-10-30" />);
  const group = await screen.findByRole("group", { name: "Data to read" });
  const table = within(group).getByRole("table");
  const row = within(table).getByText("Financial statements (earnings summary)").closest("tr")!;
  expect(row).toHaveTextContent("1,050 rows · 2024-08-01 to 2026-08-24");
  expect(row).toHaveTextContent("Does not cover the period");
  expect(row.querySelectorAll("td")[4]).toHaveAttribute("title", "Days reachable today (2026-11-19): 2024-08-01 to 2026-08-24");
  expect(within(table).getByText("USD/JPY (Bank of Japan)").closest("tr")!).toHaveTextContent("0 rows");
  expect(group).toHaveTextContent("Roles that have a diagnostic are not read (2).");
  expect(group.textContent).toContain("Data to read and plan ranges (3)");
  expect(written.test(group.textContent ?? "")).toBe(false);
  expect(rawKeysIn(group.textContent ?? "")).toEqual([]);
});

it("reads the plan ranges beside the plan choice in English, naming the button as it is on the screen", async () => {
  setLang("en");
  answer(check());
  render(<PlanRanges />);
  const note = await screen.findByRole("note");
  expect(note).toHaveTextContent("Last day with data: 2026-08-24 (87 days before today). Days a contract plan can fetch today (2026-11-19): Free 2024-08-01 to 2026-08-24, Light 2024-08-01 to 2026-08-24");
  expect(note).toHaveTextContent("The Lake's daily bars now are 2021-01-04 to 2026-10-30. This is a copy of the provider's official page (2026-11-19)");
  expect(written.test(note.textContent ?? "")).toBe(false);
});
