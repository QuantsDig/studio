// The edit screen's section row, its bar of save and trial, and the folded lines of a list description (旧番号 2033).
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SaveBar, SectionNav } from "./EditSections";
import { ListDescription } from "./ListDescription";
import { setLang } from "./i18n";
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
