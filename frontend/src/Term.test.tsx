import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TERMS, Term, termHref } from "./Term";

it("every word with a 「?」 is a heading of the glossary", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const glossary = readFileSync("../docs/handbook/12-glossary.md", "utf8") as string;
  const headings = new Set(glossary.split("\n").filter(l => l.startsWith("### ")).map(l => l.slice(4).trim()));
  expect(TERMS.filter(t => !headings.has(t))).toEqual([]);
});

afterEach(() => vi.unstubAllGlobals());

it("shows the word's entry of the glossary in place, read from the glossary page, and folds it on 閉じる", async () => {
  const page = `<h3 id="pips">pips</h3><p>為替の値動きの単位です。</p><p>ドル円では 0.01円。</p><h3 id="BID・ASK">BID・ASK</h3><p>売値と買値。</p>`;
  const fetch = vi.fn(async () => new Response(page, { status: 200 }));
  vi.stubGlobal("fetch", fetch);
  render(<p>1 pips<Term name="pips" /> の幅</p>);
  const link = screen.getByRole("link", { name: "pipsとは（用語集）" });
  fireEvent.click(link);
  expect(link).toHaveAttribute("aria-expanded", "true");
  const note = await screen.findByRole("note", { name: "pipsとは" });
  await screen.findByText("為替の値動きの単位です。");
  expect(note.textContent).toContain("ドル円では 0.01円。");
  expect(note.textContent).not.toContain("売値と買値");
  expect(screen.getByRole("link", { name: "用語集で開く" })).toHaveAttribute("href", "https://quantsdig.com/docs/12-glossary.html#pips");
  fireEvent.click(screen.getByRole("button", { name: "閉じる" }));
  expect(screen.queryByRole("note")).toBeNull();
});

it("keeps the link to the glossary for a press with a key held (a new tab)", () => {
  render(<Term name="BID・ASK" />);
  const link = screen.getByRole("link", { name: "BID・ASKとは（用語集）" });
  expect(link).toHaveAttribute("href", "https://quantsdig.com/docs/12-glossary.html#BID%E3%83%BBASK");
  expect(link).toHaveAttribute("target", "_blank");
  expect(decodeURIComponent(termHref("スリッページ"))).toBe("https://quantsdig.com/docs/12-glossary.html#スリッページ");
});
