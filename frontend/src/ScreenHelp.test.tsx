import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { SCREEN_HELP, ScreenHelp, helpHref } from "./ScreenHelp";

it("points every screen at a chapter and heading the handbook has", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  for (const h of SCREEN_HELP.flatMap(h => [h, ...(h.more ?? [])])) {
    const text = readFileSync(`../docs/handbook/${h.chapter}.md`, "utf8") as string;
    if (h.heading) expect(text.split("\n").some(l => /^#{2,4} /.test(l) && l.replace(/^#+ /, "").trim() === h.heading), `${h.chapter}#${h.heading}`).toBe(true);
  }
});

it("links the screen to its part of the handbook in another tab, and nothing on a screen it does not know", () => {
  const { unmount } = render(<ScreenHelp path="/operations/o3" />);
  const link = screen.getByRole("link", { name: "この画面の説明（取説「運用」）" });
  expect(link).toHaveAttribute("href", "https://quantsdig.com/docs/07-operations.html#%E9%81%8B%E7%94%A8");
  expect(link).toHaveAttribute("target", "_blank");
  unmount();
  expect(helpHref({ chapter: "02-data", heading: "通知と AI" })).toBe(`https://quantsdig.com/docs/02-data.html#${encodeURIComponent("通知と-AI")}`);
  const { container } = render(<ScreenHelp path="/nowhere" />);
  expect(container).toBeEmptyDOMElement();
});

it("gives a Strategy's own screen the chapters of trying and varying it as well, and its editor only the Strategy chapter", () => {
  const { unmount } = render(<ScreenHelp path="/strategies/s1/3" />);
  expect(screen.getByRole("link", { name: "試算" }).getAttribute("href")).toContain("06-backtest.html#");
  expect(screen.getByRole("link", { name: "値を振る" })).toBeTruthy();
  unmount();
  render(<ScreenHelp path="/strategies/s1/edit" />);
  expect(screen.queryByRole("link", { name: "試算" })).toBeNull();
});

/** An FX Strategy's screen leads to the FX part of chapter 03, not to the stock chapter 06. */
it("points an FX Strategy's screen to the FX trial", async () => {
  const { useFxHelp } = await import("./ScreenHelp");
  const Fx = () => { useFxHelp(true); return null; };
  const { container, rerender } = render(<><ScreenHelp path="/strategies/s47" /><Fx /></>);
  expect(container.querySelector('a[href*="03-strategy.html#FX"]')).not.toBeNull();
  expect(container.querySelector('a[href*="06-backtest"]')).toBeNull();
  rerender(<ScreenHelp path="/strategies/s47" />);
  expect(container.querySelector('a[href*="06-backtest"]')).not.toBeNull();
});

/** 検証 2026-12-22: the public demo has no binding, auto orders or 値を振る; only the screen's own part is linked. */
it("links only the screen's own part on the public demo", async () => {
  const { setPublicDemo } = await import("./publicDemo");
  setPublicDemo(true);
  try {
    render(<ScreenHelp path="/fx" />);
    expect(screen.getAllByRole("link").map(a => a.textContent)).toEqual(["この画面の説明（取説「為替の足を見る」）"]);
  } finally { setPublicDemo(false); }
});
