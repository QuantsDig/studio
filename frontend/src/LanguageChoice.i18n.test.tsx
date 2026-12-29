// The language choice (旧番号 1449): it changes the language at once, keeps it on this device, and its words read in both languages.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import LanguageChoice from "./LanguageChoice";
import { getLang, setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";

afterEach(() => { cleanup(); setLang("ja"); localStorage.clear(); });

it("offers both languages by their own names and starts in Japanese", () => {
  const { container } = render(<LanguageChoice />);
  expect(screen.getByRole("radio", { name: "日本語" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "English" })).not.toBeChecked();
  expect(screen.getByText("言語 / Language")).toBeInTheDocument();
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
});

it("changes the language at once and keeps the choice on this device", () => {
  const { container } = render(<LanguageChoice />);
  fireEvent.click(screen.getByRole("radio", { name: "English" }));
  expect(getLang()).toBe("en");
  expect(localStorage.getItem("qrp.lang")).toBe("en");
  expect(document.documentElement.lang).toBe("en");
  expect(screen.getByText("Language")).toBeInTheDocument();
  expect(screen.getByRole("radio", { name: "English" })).toBeChecked();
  expect(container.textContent).toContain("Some screens are still in Japanese");
  expect(rawKeysIn(container.textContent ?? "")).toEqual([]);
  fireEvent.click(screen.getByRole("radio", { name: "日本語" }));
  expect(getLang()).toBe("ja");
  expect(localStorage.getItem("qrp.lang")).toBe("ja");
});
