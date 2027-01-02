import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import EarlierHomes, { NOTE_FILE, OWN_FOLDER, namesOf } from "./EarlierHomes";
import { setLang } from "./i18n";

const JAPANESE = /[\u3040-\u30fa\u30fc-\u30ff\u3400-\u9fff]/;
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); setLang("ja"); });

const serve = (status: number, body: unknown) => {
  const calls: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => { calls.push(url); return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } }); }));
  return calls;
};

it("keeps only what is a folder's name, at most 20, and none from an answer of another shape", () => {
  expect(namesOf({ undecided: ["io.github.alice.quantsdig", "io.github.bob.qrp"] })).toEqual(["io.github.alice.quantsdig", "io.github.bob.qrp"]);
  expect(namesOf({ undecided: ["C:\\Users\\x\\a", "/home/x/a", "a b", 3, null, "io.github.alice.qrp"] })).toEqual(["io.github.alice.qrp"]);
  expect(namesOf({ undecided: Array.from({ length: 30 }, (_, i) => `io.github.o${i}.qrp`) })).toHaveLength(20);
  expect([null, undefined, {}, { undecided: "x" }, []].map(namesOf)).toEqual([[], [], [], [], []]);
});

it("says nothing when the Service names no folder, one folder, or has no such API", async () => {
  for (const [status, body] of [[200, { undecided: [] }], [200, { undecided: ["io.github.alice.qrp"] }], [404, { error: { code: "NOT_FOUND", message: "no such API" } }]] as const) {
    const calls = serve(status, body);
    const { container } = render(<EarlierHomes />);
    await waitFor(() => expect(calls).toEqual(["/api/earlier-homes"]));
    await new Promise(r => setTimeout(r, 20));
    expect(container.textContent).toBe("");
    cleanup();
  }
});

it("says, as facts, that the earlier data may be in one of several folders and that nothing was chosen, moved or deleted, with the folders' names and no path", async () => {
  serve(200, { undecided: ["io.github.alice.quantsdig", "io.github.bob.qrp"] });
  render(<EarlierHomes />);
  const box = await screen.findByRole("status");
  expect(box.textContent).toContain("以前のデータの場所が決められません");
  expect(box.textContent).toContain("以前の名前のアプリのデータフォルダが2つ見つかり、どれがこのアプリのものか決められないため、新しい場所で始めています。");
  expect(Array.from(box.querySelectorAll("li")).map(li => li.textContent)).toEqual(["io.github.alice.quantsdig", "io.github.bob.qrp"]);
  expect(box.textContent).toContain("どのフォルダも、選ばず、移さず、消していません。この画面には、選ぶ操作はありません。");
  expect(box.textContent).toContain("このアプリのデータフォルダ(名前は io.github.quantsdig.studio)にある several-homes.txt だけを消し、");
  expect(box.textContent).toContain("もう一度起動してください。上のフォルダを消す必要はありません。");
  expect(box.textContent).toContain("どちらの場合も、データの場所は今の新しい場所のままで、上のフォルダには切り替わりません。");
  expect(box.querySelector("button, a, input")).toBeNull();
  expect(box.textContent).not.toMatch(/[\\/]Users[\\/]|AppData/);
});

it("says it in English without Japanese", async () => {
  setLang("en");
  serve(200, { undecided: ["io.github.alice.quantsdig", "io.github.bob.qrp"] });
  render(<EarlierHomes />);
  const box = await screen.findByRole("status");
  expect(box.textContent).toContain("2 data folders of apps with an earlier name were found");
  expect(box.textContent).toContain("None of the folders was chosen, moved or deleted.");
  expect(box.textContent).toContain("delete only several-homes.txt in this app's data folder (named io.github.quantsdig.studio), quit the app from its tray icon and start it again. The folders above do not need to be deleted.");
  expect(box.textContent).toContain("the app does not switch to any of the folders above.");
  expect(box.textContent).not.toMatch(JAPANESE);
});

it("names the folder and the file the desktop app really uses", async () => {
  // @ts-expect-error node:fs has no types here (the frontend is a browser build; the test runs in Node from `frontend/`)
  const { readFileSync } = await import("node:fs");
  const desktop = (path: string) => readFileSync(`../desktop/src-tauri/${path}`, "utf8") as string;
  expect(JSON.parse(desktop("tauri.conf.json")).identifier).toBe(OWN_FOLDER);
  expect(desktop("src/home.rs")).toContain(`pub const SEVERAL_NOTE: &str = "${NOTE_FILE}";`);
});
