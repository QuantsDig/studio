// The building blocks screen (旧番号 2305): list, detail, hide dialog, editor with its save dialog, and the uses a Strategy script shows. They read in both languages, and no key shows through.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { setLang } from "./i18n";
import { rawKeysIn } from "./i18n/rawKeys";
import Parts from "./Parts";
import { FloatingPartsNote, PartUses } from "./PartUses";
import type { Part, PartUse, PartVersion } from "./api";

const written = /[\u3040-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); setLang("ja"); vi.unstubAllGlobals(); history.replaceState(null, "", "/"); });

const v = (version: number, extra: Partial<PartVersion> = {}): PartVersion => ({
  part_id: "p1", version, name: "boll", description: "High of the last N days", saved_at: "2026-11-20T01:00:00Z", hidden: false,
  source: "$N: 20\ninput primary s: equity_bar\nhigh = rolling_max(s.adj_close, $N)\nexport high, stop\n",
  exports: [{ name: "high", reads_position: false, parameters: ["N"] }, { name: "stop", reads_position: true, parameters: [] }],
  ...extra,
});
const part: Part = { part_id: "p1", versions: [v(1), v(2, { hidden: true }), v(3)] };
const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });
const serve = () => vi.stubGlobal("fetch", vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
  const path = String(url);
  if (path === "/api/parts" && (init?.method ?? "GET") === "GET") return json({ parts: [part] });
  if (path === "/api/features/help") return json({ interfaces: [], keywords: [], position: [], functions: [], features: [] });
  if (path === "/api/parts/analyze") return json({ diagnostics: [], exports: part.versions[2].exports, inputs: [], parameters: [] });
  return json({ error: { code: "NOT_FOUND", message: "no" } }, 404);
}));
const texts = (root: HTMLElement) => [root.textContent ?? "", ...Array.from(root.querySelectorAll("[aria-label]")).map(e => e.getAttribute("aria-label") ?? "")].join("\n");
const uses: PartUse[] = [{ name: "boll", prefix: "p", version: null, resolved_version: 3, span: { start: 0, end: 4 } } as PartUse, { name: "gone", prefix: "q", version: 2, resolved_version: null, span: { start: 5, end: 9 } } as PartUse];

it("keeps the Japanese words of the list as they were", async () => {
  serve();
  const { container } = render(<Parts path="/parts" />);
  await screen.findByRole("link", { name: "boll" });
  expect(texts(container)).toContain("よく使う変数のまとまりに名前を付けて保存し、Strategyのスクリプトから use で呼びます。");
  expect(texts(container)).toContain("版3（最新）");
});

it("reads the list, the detail, the hide dialog and the editor in English", async () => {
  setLang("en");
  serve();
  const list = render(<Parts path="/parts" />);
  await screen.findByRole("link", { name: "boll" });
  let text = texts(list.container);
  expect(text).toContain("Building blocks");
  expect(text).toContain("Save a group of variables you use often under a name, and call it from a Strategy script with use.");
  expect(text).toContain("Version 3 (latest)");
  expect(text).toContain("(Reads the holding. Usable only inside exit_held and exit1 to exit4)");
  expect(text).toContain("(Parameters used: $N)");
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
  list.unmount();

  const detail = render(<Parts path="/parts/p1/3" />);
  await screen.findByText("use boll(s, N=20) as p");
  fireEvent.click(screen.getByRole("button", { name: "Hide" }));
  const dialog = await screen.findByRole("dialog");
  text = texts(detail.container) + texts(dialog);
  expect(text).toContain("Pin this version:");
  expect(text).toContain("Hide version 3 of “boll” from the list.");
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
  detail.unmount();

  const editor = render(<Parts path="/parts/new" />);
  await screen.findByText("Information to save");
  // The Help panel beside the editor (FeatureHelp, with the DslEditor) is moved last (旧番号 2305), so the editor's own column is read.
  text = texts(editor.container.querySelector(".feature-editor") as HTMLElement) + texts(editor.container.querySelector("h1") as HTMLElement);
  expect(text).toContain("Add a building block");
  expect(text).toContain("The name a script calls with use name.");
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});

it("reads the uses a script makes in English", () => {
  setLang("en");
  const { container } = render(<><PartUses uses={uses} /><FloatingPartsNote uses={uses} /></>);
  const text = texts(container);
  expect(text).toContain("Building blocks in use (2)");
  expect(text).toContain("Not written (reads the latest)");
  expect(text).toContain("No saved version");
  expect(text).toContain("To pin it, write the version like use block@2(…).");
  expect(text).toContain("Building blocks boll are called without a version.");
  expect(text).not.toMatch(written);
  expect(rawKeysIn(text)).toEqual([]);
});
