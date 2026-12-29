// The screens a first-time reader passes through, read in English (旧番号 1449): the disclaimer as a marked translation, the handbook link's hover text,
// the Strategy edit screen's market and price band, "what it targets", and a sale mark's tooltip.
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { settledCurve } from "./AssetCurves";
import { NOT_ADVICE } from "./brand";
import { docsTitle } from "./handbookWeb";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { NotAdvice } from "./NotAdvice";
import { ScriptMarkets, ScriptPriceBand } from "./ScriptMarkets";
import StrategyFacts from "./StrategyFacts";
import type { StrategyAnalysis } from "./api";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); });

const BODY = "\nentry(s.adj_close > 1)\nexit(s.adj_close < 1)\n";
const script = (universe: string) => `import primary jquants.equity.daily as s\nuniverse(${universe})${BODY}`;
const plain = `import primary jquants.equity.daily as s${BODY}`;

it("shows the disclaimer as it is in Japanese and, in English, as a translation next to the Japanese original", () => {
  const ja = render(<NotAdvice className="muted home-not-advice" />);
  expect(ja.container.querySelector("p.home-not-advice")?.textContent).toBe(NOT_ADVICE);
  expect(ja.container.querySelector("details")).toBeNull();
  cleanup();

  setLang("en");
  const view = render(<NotAdvice className="muted home-not-advice" />);
  const p = view.container.querySelector("p.home-not-advice")!;
  expect(p.textContent).toContain("not investment advice, a solicitation or a recommendation");
  expect(p.textContent).toContain("English translation. The Japanese text is the authoritative version.");
  expect(written.test(p.textContent ?? "")).toBe(false);
  expect(rawKeysIn(view.container.textContent ?? "")).toEqual([]);
  // The Japanese original is kept, word for word, in a fold marked as Japanese.
  const original = view.container.querySelector("details p[lang=ja]")!;
  expect(original.textContent).toBe(NOT_ADVICE);
  expect(within(view.container.querySelector("details")!).getByText("Japanese original")).toBeTruthy();
});

it("says in English that the handbook link opens the site and that the handbook is Japanese", () => {
  expect(docsTitle()).toMatch(/^quantsdig\.com の取説/);
  setLang("en");
  expect(docsTitle()).toBe("Opens the quantsdig.com handbook in your browser (needs an internet connection; the handbook is in Japanese)");
});

it("reads the market boxes in English, keeps the script's market_in and shows no key", () => {
  setLang("en");
  const changes: string[] = [];
  const view = render(<ScriptMarkets script={script("market_in(111,113)")} onChange={s => changes.push(s)} />);
  expect(screen.getByRole("group", { name: "Market segments to include" })).toBeTruthy();
  expect(screen.getAllByRole("checkbox").map(c => c.parentElement?.textContent)).toEqual(["Prime (111)", "Standard (112)", "Growth (113)"]);
  expect(screen.getByRole("checkbox", { name: /Standard/ })).not.toBeChecked();
  fireEvent.click(screen.getByRole("checkbox", { name: /Standard/ }));
  // All three boxes checked again writes no market_in: the script is back to the one without a universe line.
  expect(changes.at(-1)).toBe(plain);
  expect(view.container.querySelector("code")?.textContent).toBe("universe(market_in(111,113))");
  expect(view.container.textContent).toContain("Only stocks in the selected segments make up the population");
  expect(written.test(view.container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(view.container.textContent ?? "")).toEqual([]);

  view.rerender(<ScriptMarkets script={plain} onChange={() => {}} />);
  expect(view.container.textContent).toContain("With all selected, the market doesn't narrow anything");
  view.rerender(<ScriptMarkets script="entry(1)" onChange={() => {}} />);
  expect(view.container.textContent).toContain("can't be read, so you can't choose here");
  expect(written.test(view.container.textContent ?? "")).toBe(false);
});

it("reads the price band in English: labels, the placeholder, the reasons and the fold", () => {
  setLang("en");
  const view = render(<ScriptPriceBand script={plain} onChange={() => {}} />);
  expect(screen.getByRole("group", { name: "Price band" })).toBeTruthy();
  const low = screen.getByRole("textbox", { name: "Lower end of the price band" });
  const high = screen.getByRole("textbox", { name: "Upper end of the price band" });
  expect(low).toHaveAttribute("placeholder", "None");
  expect(view.container.querySelector("legend")?.textContent).toBe("Price band (JPY)");
  expect(view.container.textContent).toContain("Lower");
  expect(view.container.textContent).toContain("Upper");
  expect(view.container.textContent).toContain("about ¥850 is the guide, not ¥1,000");
  expect(view.container.querySelectorAll("code")).toHaveLength(3);
  fireEvent.change(low, { target: { value: "0" } });
  expect(screen.getByRole("alert").textContent).toBe("Enter a number above 0 (JPY) for the lower end.");
  fireEvent.change(low, { target: { value: "500" } });
  fireEvent.change(high, { target: { value: "100" } });
  expect(screen.getByRole("alert").textContent).toBe("The lower end must not be above the upper end.");
  fireEvent.change(high, { target: { value: "-1" } });
  expect(screen.getByRole("alert").textContent).toBe("Enter a number above 0 (JPY) for the upper end.");
  expect(written.test(view.container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(view.container.textContent ?? "")).toEqual([]);
});

const analysis = (over: Partial<StrategyAnalysis> = {}) => ({
  imports: [{ alias: "s", asset_id: "jquants.equity.daily", interface_id: "x", primary: true }], outlines: {}, parts: [], calls: [], ...over,
}) as unknown as StrategyAnalysis;

it("states the target of a saved script in English and in Japanese", () => {
  const view = render(<StrategyFacts script={script("market_in(111,113), price_min(500), price_max(5000)")} analysis={analysis()} />);
  expect(view.container.textContent).toContain("プライム（111）・グロース（113）");
  expect(view.container.textContent).toContain("500〜5,000円");
  cleanup();

  setLang("en");
  const en = render(<StrategyFacts script={script("market_in(111,113), price_min(500), price_max(5000)")} analysis={analysis()} />);
  const text = en.container.textContent ?? "";
  expect(text).toContain("Target and what it uses");
  expect(text).toContain("Prime (111), Growth (113)");
  expect(text).toContain("¥500 to ¥5,000 (unadjusted close on the decision day)");
  expect(text).toContain("s = jquants.equity.daily (primary)");
  expect(written.test(text)).toBe(false);
  expect(rawKeysIn(text)).toEqual([]);
  en.rerender(<StrategyFacts script={script("price_max(3000)")} analysis={analysis({ outlines: { selection: {} } as never })} />);
  expect(en.container.textContent).toContain("¥3,000 or less");
  expect(en.container.textContent).toContain("No limit (Prime, Standard and Growth)");
  expect(en.container.textContent).toContain("Selection");
  expect(written.test(en.container.textContent ?? "")).toBe(false);
  en.rerender(<StrategyFacts script={plain} analysis={analysis({ imports: [] })} />);
  expect(en.container.textContent).toContain("No limit");
  expect(en.container.textContent).toContain("None");
});

it("words a sale mark's tooltip in English with a signed amount in yen", () => {
  const point = (as_of: string, cash: number, equity: number) => ({ as_of, cash, equity });
  const fill = (day: string, quantity: number, price: number, cost: number) => ({ order_id: 1, instrument_id: "JP_1", fill_time: `${day}T00:00:00Z`, quantity, price, cost });
  const curve = [point("2025-01-06T00:00:00Z", 7_000, 10_000), point("2025-01-07T00:00:00Z", 7_000, 10_000), point("2025-01-08T00:00:00Z", 8_598, 8_598)];
  const fills = [fill("2025-01-06", 100, 10, 0), fill("2025-01-06", 100, 20, 0), fill("2025-01-08", -200, 8, 2)];
  expect(settledCurve(curve, fills, 10_000, 8_598, 0)!.flags[0].label).toBe("2025-01-08 売って確定: -1,402円（負け、手数料・税を引いた額）");
  setLang("en");
  expect(settledCurve(curve, fills, 10_000, 8_598, 0)!.flags[0].label).toBe("2025-01-08 Sold and settled: -¥1,402 (loss, after commission and tax)");
  const win = [point("2025-01-06T00:00:00Z", 10_000, 10_000), point("2025-01-07T00:00:00Z", 8_999, 9_300), point("2025-01-09T00:00:00Z", 10_197, 10_197)];
  expect(settledCurve(win, [fill("2025-01-07", 100, 10, 1), fill("2025-01-09", -100, 12, 2)], 10_000, 10_197, 0)!.flags[0].label).toBe("2025-01-09 Sold and settled: +¥198 (win, after commission and tax)");
});
