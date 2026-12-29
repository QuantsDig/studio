// The small parts of a result (drawdown periods, holdings with no price, trading units) in each language (旧番号 1449).
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { NamedUnits, saveRefusal, sharesOf } from "./NamedUnits";
import { RiskPeriods } from "./StrategyRisk";
import { UnquotedPanel } from "./UnquotedPanel";
import type { StrategyResult, UnquotedHolding } from "./api";

afterEach(() => { cleanup(); setLang("ja"); });

const result = {
  initial_cash: 1000, final_cash: 1210, initial_equity: 1000, final_equity: 1210, total_return: 0.21, maximum_drawdown: 0.25,
  maximum_drawdown_peak: "2025-01-16T09:00:00Z", maximum_drawdown_trough: "2025-01-17T09:00:00Z",
  drawdowns: [{ peak: "2025-01-16T09:00:00Z", trough: "2025-01-17T09:00:00Z", recovery: null, depth: 0.25, days: 4 }],
  years: [{ year: 2025, first: "2025-01-06T09:00:00Z", last: "2025-01-20T09:00:00Z", start_equity: 1100, end_equity: 1210, total_return: 0.1, maximum_drawdown: 0.05, fills: 3 }],
  equity_curve: [],
} as StrategyResult["result"];
const held: UnquotedHolding[] = [
  { instrument_id: "JP_9919", first_observation: "2025-05-01T00:00:00Z", last_observation: "2026-11-05T00:00:00Z", days: 554, cause: "DELISTED", unresolved: true, quantity: 1000, last_price: 280, market_value: 280_000, equity_share: 0.2, committed_cost: 300_000, sell_pending: true, settlement: "UNKNOWN", delisting_date: "2025-05-01" } as UnquotedHolding,
  { instrument_id: "JP_4380", first_observation: "2026-03-05T00:00:00Z", last_observation: "2026-03-07T00:00:00Z", days: 1, cause: "SOURCE_NULL_PRICE", unresolved: false },
];

it("keeps what Japanese showed", () => {
  const risk = render(<RiskPeriods result={result} />);
  expect(within(risk.container).getByText("未回復")).toBeInTheDocument();
  expect(risk.container.textContent).toContain("4日（期末まで）");
  expect(risk.container.textContent).toContain("01-06〜01-20");
  expect(sharesOf("0").error).toBe("株数は1〜1,000,000で入れてください。");
  const panel = render(<UnquotedPanel held={held} names={new Map()} />);
  expect(panel.container.textContent).toContain("9919 · 1,000株 · 最終価格 280円 · 参考評価額 280,000円（資産の20%）· 拘束額（取得に使った額）300,000円");
  expect(panel.container.textContent).toContain("上場廃止日 2025-05-01（決定日不明） · 売り注文は価格行を待っている");
});

it("shows them in English, and no key as it is", () => {
  setLang("en");
  const risk = render(<RiskPeriods result={result} />);
  expect(within(risk.container).getByRole("region", { name: "Drawdown period" })).toBeInTheDocument();
  expect(within(risk.container).getByText("Not recovered")).toBeInTheDocument();
  expect(risk.container.textContent).toContain("4 days (to period end)");
  expect(risk.container.textContent).toContain("01-06 to 01-20");
  expect(within(risk.container).getByTitle("¥1,100 → ¥1,210")).toBeInTheDocument();
  expect(rawKeysIn(risk.container.innerHTML)).toEqual([]);
  const panel = render(<UnquotedPanel held={held} names={new Map()} />);
  const text = panel.container.textContent ?? "";
  expect(text).toContain("9919 · 1,000 shares · last price ¥280 · reference value ¥280,000 (20% of assets) · committed cost (the amount used to acquire) ¥300,000");
  expect(text).toContain("delisting date 2025-05-01 (decision date unknown) · the sell order is waiting for a price row");
  expect(text).toContain("Holdings whose price stopped but came back by the end of the period: 1");
  expect(rawKeysIn(panel.container.innerHTML)).toEqual([]);
  expect(sharesOf("0").error).toBe("Enter a number of shares from 1 to 1,000,000.");
  expect(saveRefusal(new Error("x"))).toBe("Could not save. Check that the Service is running.");
  const units = render(<NamedUnits units={[{ code: "1305", shares: 1, source: "person" }]} />);
  expect(units.container.textContent).toContain("1 shares (Value you entered)");
  expect(screen.getByRole("textbox", { name: "Shares in one lot of 1305" })).toBeInTheDocument();
  expect(rawKeysIn(units.container.innerHTML)).toEqual([]);
});
