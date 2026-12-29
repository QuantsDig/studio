// The screen that varies the numbers of the rules (旧番号 2033): its words read in both languages, and no key shows through as text.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { FxRules } from "./api";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import { FxVaryRunner, durationText, stagesText } from "./FxVaryRunner";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); });
const rules: FxRules = {
  asset: "gmo.fx.usdjpy.m1", frame: "m5",
  let: { fast: "ema(m.close, 12, start=first)", slow: "ema(m.close, 26, start=first)" },
  long: { entry: "fast > slow & m.hour == 9", exit: "fast < slow", stop_loss: 0.002, take_profit: 0.004, max_bars: 48 },
  short: { entry: "fast < slow & m.hour == 9", exit: null, stop_loss: 0.002, take_profit: 0.004, max_bars: null },
};
const conditions = { asset: "gmo.fx.usdjpy.m1", from: "2026-01-01", to: "2026-12-01", slippage_bps: 0.5 };
const stub = () => vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ pairs: [{ pair: "USD_JPY", held: true }, { pair: "EUR_JPY", held: true }] }), { status: 200, headers: { "content-type": "application/json" } })));
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label],[title],[placeholder]")).map(e => `${e.getAttribute("aria-label") ?? ""} ${e.getAttribute("title") ?? ""} ${e.getAttribute("placeholder") ?? ""}`),
  ...Array.from(root.querySelectorAll("option")).map(e => e.textContent ?? "")].join("\n");

it("keeps the Japanese words of the screen as they were", () => {
  stub();
  const { container } = render(<FxVaryRunner rules={rules} conditions={conditions} />);
  const text = texts(container);
  expect(text).toContain("値を振る（規則の数を動かして、良い所と効く数を探す）");
  expect(text).toContain("おまかせで最適化（何も選ばない）");
  expect(text).toContain("規則に書いた数から、動かす数と範囲を決めてもらいます（0と1、時刻と比べる数は動かしません。6つまで）。");
  expect(text).toContain("1分足1年なら約10,000通りまで。");
  expect(durationText(30_000)).toBe("30秒");
  expect(durationText(300_000)).toBe("5分");
  expect(stagesText([400, 54, 38])).toBe("：最初 400 + 細かく 54 + 38");
});

it("reads the whole screen in English, with no Japanese and no key showing through", () => {
  setLang("en");
  stub();
  const { container } = render(<FxVaryRunner rules={rules} conditions={conditions} />);
  let text = texts(container);
  expect(text).toContain("Vary the numbers (move the numbers of the rules to find the good places and the numbers that matter)");
  expect(text).toContain("Optimize for me (choose nothing)");
  expect(text).toContain("Optimize only the numbers I choose (the ranges are decided for me)");
  expect(text).toContain("The numbers to vary and their ranges are decided from the numbers written in the rules");
  expect(text).toContain("About 10,000 runs for one year of 1-minute bars.");
  expect(text).toContain("An estimate of the time appears after one run.");
  expect(text).toContain("Run for me");
  expect(text).toContain("Stop can be pressed once it starts.");
  // The hand-made mode: the table of the numbers, the ranges and how to look.
  fireEvent.click(screen.getByRole("radio", { name: /Decide the ranges and how to look myself/ }));
  text = texts(container);
  expect(text).toContain("Meaning of the number");
  expect(text).toContain("Expression of fast");
  expect(text).toContain("Period of ema in fast");
  expect(text).toContain("Buy entry, Sell entry; name n1");
  expect(text).toContain("Search for me");
  expect(text).toContain("Scatter points over the whole range → read which numbers matter");
  expect(text).toContain("Number of first points");
  expect(text).toContain("Keep a validation period back");
  fireEvent.click(screen.getByRole("radio", { name: /Try the chosen values in every combination/ }));
  text = texts(container);
  expect(text).toContain("Fineness of the values");
  expect(text).toContain("Grid only");
  expect(text).toContain("Compare with the largest by chance");
  expect(text).toContain("Try other pairs too");
  const clone = container.cloneNode(true) as HTMLElement;
  clone.querySelectorAll(".term").forEach(e => e.remove());
  expect(texts(clone)).not.toMatch(written);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  expect(durationText(30_000)).toBe("30 s");
  expect(durationText(300_000)).toBe("5 min");
  expect(stagesText([400, 54, 38])).toBe(": first 400 + refined 54 + 38");
  expect(stagesText([400, 1, 2, 3, 4, 5])).toBe(": first 400 + refined 15 over 5 stages");
});

it("tells in the public demo, before anything is pressed, that varying is not there, and leaves nothing to press (the demo answers 403 to it), in both languages", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    stub();
    const { unmount } = render(<FxVaryRunner rules={rules} conditions={conditions} />);
    expect(screen.getByRole("note")).toHaveTextContent("公開デモでは、値を振る試算はできません。QuantsDig を自分の PC で動かす版で使えます。");
    const run = screen.getByRole("button", { name: "おまかせで試算する" });
    expect(run).toBeDisabled();
    expect(screen.getByRole("status")).toHaveTextContent("公開デモでは値を振れません");
    unmount();
    setLang("en");
    const en = render(<FxVaryRunner rules={rules} conditions={conditions} />);
    expect(screen.getByRole("note")).toHaveTextContent("The public demo does not run trials that vary the numbers.");
    expect(screen.getByRole("button", { name: "Run for me" })).toBeDisabled();
    expect(rawKeysIn(texts(en.container))).toEqual([]);
  } finally { setPublicDemo(false); }
  // Not the public demo: no note, and the button is as it was.
  stub();
  render(<FxVaryRunner rules={rules} conditions={conditions} />);
  expect(screen.queryByRole("note")).toBeNull();
});
