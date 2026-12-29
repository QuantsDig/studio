// The 確認 and 試算 pane of the edit screen (旧番号 2192): open or folded, its height from the keyboard, the clamp, and the English words.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { PANE_MIN, PreviewPane, SIDE_MIN, clampPane, clampSide, paneMax, sideMax, usePane } from "./PreviewPane";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

beforeEach(() => { localStorage.clear(); });
afterEach(() => { cleanup(); setLang("ja"); });

function Harness() {
  const pane = usePane();
  return <PreviewPane pane={pane} summary="期間 2025〜2026"><p>中身</p></PreviewPane>;
}

it("clamps the height between the least and what leaves the script room", () => {
  expect(clampPane(10, 800)).toBe(PANE_MIN);
  expect(clampPane(9999, 800)).toBe(paneMax(800));
  expect(paneMax(800)).toBe(500);
  expect(clampPane(300, 800)).toBe(300);
  // A window too short for the room still leaves the least.
  expect(paneMax(200)).toBe(PANE_MIN);
});

it("folds to one line with what is in it, opens again, and keeps both in the browser", () => {
  const first = render(<Harness />);
  const toggle = screen.getByRole("button", { name: /確認と試算/ });
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(screen.queryByText("期間 2025〜2026")).toBeNull();
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByText("期間 2025〜2026")).toBeInTheDocument();
  expect(document.querySelector(".strategy-pane-wrap")?.getAttribute("data-open")).toBe("false");
  expect(localStorage.getItem("qrp.strategy.pane.open")).toBe("0");
  // The body stays mounted (CSS hides it): the editor above and what is in the pane are never rebuilt.
  expect(screen.getByText("中身")).toBeInTheDocument();
  first.unmount();
  render(<Harness />);
  expect(screen.getByRole("button", { name: /確認と試算/ })).toHaveAttribute("aria-expanded", "false");
});

it("changes its height with the arrow keys, Home and End, and keeps it", () => {
  render(<Harness />);
  const grip = screen.getByRole("separator", { name: /高さ/ });
  const start = Number(grip.getAttribute("aria-valuenow"));
  fireEvent.keyDown(grip, { key: "ArrowUp" });
  expect(Number(grip.getAttribute("aria-valuenow"))).toBe(start + 40);
  fireEvent.keyDown(grip, { key: "ArrowDown" });
  fireEvent.keyDown(grip, { key: "ArrowDown" });
  expect(Number(grip.getAttribute("aria-valuenow"))).toBe(start - 40);
  fireEvent.keyDown(grip, { key: "Home" });
  expect(grip).toHaveAttribute("aria-valuenow", String(PANE_MIN));
  expect(localStorage.getItem("qrp.strategy.pane.height")).toBe(String(PANE_MIN));
  fireEvent.keyDown(grip, { key: "End" });
  expect(grip).toHaveAttribute("aria-valuenow", grip.getAttribute("aria-valuemax"));
  expect(document.querySelector<HTMLElement>(".strategy-pane-wrap")?.style.getPropertyValue("--pane-h")).toBe(`${paneMax(innerHeight)}px`);
});

it("has no grip while folded, and reads in English", () => {
  setLang("en");
  const { container } = render(<Harness />);
  expect(screen.getByRole("separator", { name: /Height of the check and trial/ })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /Check and trial/ }));
  expect(screen.queryByRole("separator", { name: /Height/ })).toBeNull();
  expect(screen.getByRole("separator", { name: /Width of the check and trial/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Fold the editor" })).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  expect(screen.getByRole("region", { name: "Check and trial" })).toBeInTheDocument();
});

it("clamps the width beside the script between the least and what leaves the script a column", () => {
  expect(clampSide(10, 1440)).toBe(SIDE_MIN);
  expect(clampSide(9999, 1440)).toBe(sideMax(1440));
  // The script's column keeps at least 560px: main is 1440 less its padding, less the gap.
  expect(sideMax(1440)).toBe(1440 - 32 - 15 - 560);
  // main stops growing at 1760px: a wider window gives the pane no more.
  expect(sideMax(2560)).toBe(1760 - 32 - 15 - 560);
  expect(clampSide(500, 1440)).toBe(500);
});

it("changes its width with the left and right arrows, Home and End, folds the editor's column, and keeps both", () => {
  // A window wide enough for the steps (the jsdom one leaves 17px between the least and the greatest).
  const was = innerWidth;
  Object.defineProperty(window, "innerWidth", { value: 1440, configurable: true, writable: true });
  onTestFinished(() => { Object.defineProperty(window, "innerWidth", { value: was, configurable: true, writable: true }); });
  const first = render(<Harness />);
  const grip = screen.getByRole("separator", { name: /幅/ });
  // From the least, so that the steps are not clamped by the width of this window.
  fireEvent.keyDown(grip, { key: "Home" });
  const start = Number(grip.getAttribute("aria-valuenow"));
  fireEvent.keyDown(grip, { key: "ArrowLeft" });
  fireEvent.keyDown(grip, { key: "ArrowLeft" });
  expect(Number(grip.getAttribute("aria-valuenow"))).toBe(start + 80);
  fireEvent.keyDown(grip, { key: "ArrowRight" });
  expect(Number(grip.getAttribute("aria-valuenow"))).toBe(start + 40);
  fireEvent.keyDown(grip, { key: "Home" });
  expect(grip).toHaveAttribute("aria-valuenow", String(SIDE_MIN));
  expect(localStorage.getItem("qrp.strategy.pane.width")).toBe(String(SIDE_MIN));
  fireEvent.keyDown(grip, { key: "End" });
  expect(document.querySelector<HTMLElement>(".strategy-pane-wrap")?.style.getPropertyValue("--pane-w")).toBe(`${sideMax(innerWidth)}px`);
  const fold = screen.getByRole("button", { name: "編集欄を畳む" });
  expect(fold).toHaveAttribute("aria-pressed", "false");
  fireEvent.click(fold);
  expect(fold).toHaveAttribute("aria-pressed", "true");
  expect(fold).toHaveTextContent("編集欄を開く");
  expect(localStorage.getItem("qrp.strategy.pane.editor")).toBe("1");
  first.unmount();
  render(<Harness />);
  expect(screen.getByRole("button", { name: "編集欄を開く" })).toHaveAttribute("aria-pressed", "true");
});

it("hands the height the strip covers to the page, so that the editor is never taller than the room above it (and nothing where the pane is not fixed)", () => {
  const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(210);
  const { container } = render(<div className="strategy-edit"><Harness /></div>);
  const root = container.firstElementChild as HTMLElement;
  expect(root.style.getPropertyValue("--strip-h")).toBe("0px");
  cleanup();
  const style = vi.spyOn(window, "getComputedStyle").mockReturnValue({ position: "fixed" } as CSSStyleDeclaration);
  const again = render(<div className="strategy-edit"><Harness /></div>);
  expect((again.container.firstElementChild as HTMLElement).style.getPropertyValue("--strip-h")).toBe("210px");
  style.mockRestore();
  height.mockRestore();
});
