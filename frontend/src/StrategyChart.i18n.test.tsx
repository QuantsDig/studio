// The chart's own words (the key of the marks, the bar menu, the period buttons, the readout) in each language (旧番号 1449).
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TimeChart } from "./StrategyChart";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });

const days = ["2025-01-06", "2025-01-07", "2025-01-08", "2025-01-09"];
const candles = days.map((day, i) => ({ day, open: 100 + i, high: 110 + i, low: 90 + i, close: 105 + i }));
const draw = () => render(<TimeChart title="Price" from={days[0]} to={days[3]}
  series={[{ label: "Close", className: "strategy-line-price", points: days.map((day, i) => ({ day, value: 105 + i })), candles }]}
  marks={[{ day: days[0], kind: "buy", label: "buy", onSelect: () => {} }, { day: days[2], kind: "sell", label: "sell", onSelect: () => {} }]} />);

it("keeps what Japanese showed", () => {
  const { container } = draw();
  expect(container.textContent).toContain("買い（下の段）");
  expect(container.textContent).toContain("売り（上の段）");
  expect(screen.getByText(/カーソルを載せた日/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /表示（自動：/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "1か月" })).toBeInTheDocument();
  expect(screen.getByRole("group", { name: "表示期間" })).toBeInTheDocument();
});

it("says the same in English, with no key and no Japanese left", () => {
  setLang("en");
  const { container } = draw();
  expect(container.textContent).toContain("Buy (lower row)");
  expect(container.textContent).toContain("Sell (upper row)");
  expect(screen.getByText(/Open, high, low and close of the day under the cursor/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^View \(Auto: / })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "1M" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "All" })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /^View \(Auto: / }));
  expect(screen.getByText("Bars")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
  expect(screen.getByRole("radio", { name: "Line" })).toBeInTheDocument();
  expect(rawKeysIn(document.body.textContent ?? "")).toEqual([]);
  expect(document.body.textContent ?? "").not.toMatch(/[ぁ-んァ-ヶ一-龥]/);
});
