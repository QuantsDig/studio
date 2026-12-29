// The link from each screen to the handbook (旧番号 2033): the words around the title read in both languages; the titles themselves are the handbook's (Japanese).
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { setLang } from "./i18n";
import { ScreenHelp } from "./ScreenHelp";

afterEach(() => { cleanup(); setLang("ja"); });

it("says in English that the handbook is in Japanese, and keeps its title", () => {
  setLang("en");
  render(<ScreenHelp path="/operations/o3" />);
  const link = screen.getByRole("link", { name: "About this screen (the handbook is in Japanese: “運用”)" });
  expect(link).toHaveAttribute("href", "https://quantsdig.com/docs/07-operations.html#%E9%81%8B%E7%94%A8");
});
