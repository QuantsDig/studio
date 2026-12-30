// The edit screen's section row, its bar of save and trial, and the folded lines of a list description (旧番号 2033).
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SaveBar, SectionNav } from "./EditSections";
import { ListDescription } from "./ListDescription";
import { setLang, t } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { cleanup(); setLang("ja"); });
const written = /[\u3040-\u30ff\u3400-\u9fff]/;

it("keeps the Japanese words", () => {
  const { container } = render(<><SectionNav active="make" onGo={() => undefined} /><SaveBar changed canSave detail="名前" onSave={() => undefined} onTrial={() => undefined} /></>);
  expect(screen.getByRole("button", { name: "確認" })).toBeInTheDocument();
  expect(container.textContent).toContain("未保存の変更があります（名前）");
  expect(screen.getByRole("button", { name: "試算する（試算の区画へ移動して実行）" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "保存内容を確認" })).toBeInTheDocument();
});

it("reads the sections, the state and the buttons in English", () => {
  setLang("en");
  const onTrial = vi.fn();
  const { container, rerender } = render(<><SectionNav active="make" onGo={() => undefined} /><SaveBar changed canSave detail="name" onSave={() => undefined} onTrial={onTrial} /></>);
  expect(screen.getByRole("navigation", { name: "Sections of the edit screen" })).toBeInTheDocument();
  expect(container.textContent).toContain("There are unsaved changes (name)");
  fireEvent.click(screen.getByRole("button", { name: "Run backtest (go to the Backtest section and run it)" }));
  expect(onTrial).toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Review what will be saved" })).toBeInTheDocument();
  rerender(<SaveBar changed={false} canSave={false} onSave={() => undefined} />);
  expect(container.textContent).toContain("No changes");
  expect(written.test(container.textContent ?? "")).toBe(false);
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("says what the 試算 lacks beside 試算する, and the words of the unset fields, in both languages", () => {
  const { container } = render(<SaveBar changed canSave guide="未設定: 保有上限" onSave={() => undefined} onTrial={() => undefined} />);
  expect(container.querySelector(".strategy-save-guide")?.textContent).toBe("未設定: 保有上限");
  expect(screen.getByRole("button", { name: /^試算する/ })).toHaveAttribute("title", expect.stringContaining("未設定の欄があるときは、実行せずにその欄へ移動します"));
  cleanup(); setLang("en");
  const en = render(<SaveBar changed canSave guide="Not set: Holding limit" onSave={() => undefined} onTrial={() => undefined} />);
  expect(en.container.querySelector(".strategy-save-guide")?.textContent).toBe("Not set: Holding limit");
  expect(screen.getByRole("button", { name: /^Run backtest/ })).toHaveAttribute("title", expect.stringContaining("if a field is not set, it does not run"));
  expect([t("trial.short.max"), t("trial.short.positionBudget"), t("trial.short.lots"), t("trial.short.budget"), t("trial.short.slippage")]).toEqual(["Holding limit", "Budget per instrument", "Minimum lots", "Budget for buy targets", "slippage"]);
  expect(t("trial.unset", { list: t("trial.short.max") })).toBe("Not set: Holding limit");
  expect(written.test(en.container.textContent ?? "")).toBe(false);
});

it("counts the folded lines of a description in both languages", () => {
  const { container } = render(<ListDescription text={"first\nsecond\nthird"} />);
  expect(container.textContent).toContain("続き（2行）");
  cleanup(); setLang("en");
  const en = render(<ListDescription text={"first\nsecond"} />);
  expect(en.container.textContent).toContain("More (1 line)");
  cleanup();
  const many = render(<ListDescription text={"first\nsecond\nthird"} />);
  expect(many.container.textContent).toContain("More (2 lines)");
});
