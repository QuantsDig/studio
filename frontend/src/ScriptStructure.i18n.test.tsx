// The structure panel of a script (旧番号 2033): its headings, counts and rows read in English; the Japanese stays as it was.
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { FxScriptStructure, ScriptStructure } from "./ScriptStructure";
import type { ScriptArgument, JpScriptVariable } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { cleanup(); setLang("ja"); });
const written = /[\u3040-\u30ff\u3400-\u9fff]/;
const span = (start: number, end: number) => ({ start, end });
const variables: JpScriptVariable[] = [
  { name: "liquidity", span: span(10, 40), body: span(22, 40), kind: "market", used: true, comment: null },
  { name: "stop", span: span(41, 80), body: span(48, 80), kind: "position", used: true, comment: null },
  { name: "spare", span: span(81, 100), body: span(89, 100), kind: "market", used: false, comment: null },
];
const args: ScriptArgument[] = [
  { call: "entry", index: 0, name: "liquidity", span: span(130, 139), expanded: "(s.close > 100)" },
  { call: "exit", index: 0, name: "stop", span: span(200, 204), expanded: "(position.bars_held >= 6)" },
  { call: "exit", index: 1, name: null, span: span(210, 240), expanded: "(s.close < position.entry_price * 0.9) & (s.volume > 100000)" },
];
const fx = { let: { atr: "rolling_mean(m.high - m.low, 14)" },
  long: { entry: "m.close > m.open", exit: null, stop_loss: 0.003, take_profit: null, max_bars: 48, stop_trail: "atr / m.close * 2", stop_breakeven: 0.001, take_profit_close: 0.004 },
  short: null };

it("keeps the Japanese words", () => {
  const { container } = render(<ScriptStructure variables={variables} args={args} parameters={[{ name: "n", default: 5, comment: null } as never]} />);
  expect(container.textContent).toContain("変数 3個（市場の値 2・保有を読む 1）");
  expect(container.textContent).toContain("条件1つ・すべて真のとき");
  expect(container.textContent).toContain("使っていない: spare");
});

it("reads the structure of a script in English", () => {
  setLang("en");
  const { container } = render(<ScriptStructure variables={variables} args={args} parameters={[{ name: "n", default: 5, comment: null } as never]} />);
  expect(container.textContent).toContain("Variables: 3 (market values 2 · reading the holding 1)");
  expect(container.textContent).toContain("· Not used: spare");
  expect(screen.getByRole("region", { name: "Buy (entry)" }).textContent).toContain("Conditions: 1 · when all are true");
  expect(screen.getByRole("region", { name: "Sell (exit)" }).textContent).toContain("reads the holding");
  expect(screen.getAllByText("Show the whole expression").length).toBeGreaterThan(0);
  expect(container.textContent).toContain("1 in all");
  expect(container.textContent).toContain("default 5");
  expect(written.test(container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("reads an FX script's structure in English: sides, levels, the trial-only note", () => {
  setLang("en");
  const { container } = render(<FxScriptStructure variables={[{ name: "atr", comment: null }]} fx={fx} />);
  const long = screen.getByRole("region", { name: "Start with a buy (long)" });
  expect(long.textContent).toContain("Entry condition (entry): m.close > m.open");
  expect(long.textContent).toContain("Stop loss (stop_loss): 0.3% of the entry price");
  expect(long.textContent).toContain("Longest hold in bars (max_bars): 48 bars");
  expect(long.textContent).toContain("Trail the stop to the close (stop_trail): atr / m.close * 2");
  expect(long.textContent).toContain("Move the stop to the entry price (stop_breakeven): when it moves 0.1% of the entry price in favor");
  expect(long.textContent).toContain("Take profit judged on the close (take_profit_close): 0.4% of the entry price");
  expect(screen.getByRole("note").textContent).toMatch(/cannot yet be bound to the signals and automatic trading/);
  expect(written.test(container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});
