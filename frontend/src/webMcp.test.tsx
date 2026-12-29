import { act, fireEvent, render, screen } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { resetScreenBridge, useScreenHandle } from "./screenBridge";
import { argsProblem, placed, screenPath, startWebMcp } from "./webMcp";
import { WebMcpNotice } from "./WebMcpNotice";

type Registered = { name: string; inputSchema: Record<string, unknown>; execute: (i: Record<string, unknown>) => Promise<{ content: { text: string }[]; isError?: boolean }> };

/** A stand-in for the browser's model context: the tools it holds now (a tool goes when its signal aborts). */
function fakeContext() {
  const tools = new Map<string, Registered>();
  return {
    tools,
    registerTool: vi.fn((t: Registered, o?: { signal?: AbortSignal }) => {
      tools.set(t.name, t);
      o?.signal?.addEventListener("abort", () => { if (tools.get(t.name) === t) tools.delete(t.name); });
    }),
  };
}

beforeEach(() => resetScreenBridge());
afterEach(() => { delete (document as unknown as { modelContext?: unknown }).modelContext; vi.restoreAllMocks(); });

/** A chart's screen: an action that sets its frame, and an editor's script. */
function Chart({ frames }: { frames: string[] }) {
  const [frame, setFrame] = useState("1m");
  const [script, setScript] = useState("entry(close > 1)");
  useScreenHandle({ kind: "fx", script, editScript: setScript, ready: true, view: { frame },
    actions: [{ name: "set_frame", about: "足の幅を替える", args: { frame: { type: "string", required: true, enum: ["1m", "5m"] } },
      run: a => { frames.push(String(a.frame)); setFrame(String(a.frame)); } }] });
  return <><p aria-label="frame">{frame}</p><pre aria-label="script">{script}</pre></>;
}

it("registers nothing where the browser has no model context", () => {
  render(<WebMcpNotice />);
  expect(screen.queryByRole("status")).toBeNull();
  expect(startWebMcp(undefined)).toBeTypeOf("function");
});

it("lists the screen's tools, does an action with its arguments checked, and takes the action away with the screen", async () => {
  const ctx = fakeContext();
  (document as unknown as { modelContext: unknown }).modelContext = ctx;
  const frames: string[] = [];
  const view = render(<><Chart frames={frames} /><WebMcpNotice /></>);
  expect([...ctx.tools.keys()].sort()).toEqual(["quantsdig_edit_script", "quantsdig_glossary", "quantsdig_handbook_read", "quantsdig_handbook_search", "quantsdig_open_screen",
    "quantsdig_propose_save", "quantsdig_read_screen", "quantsdig_screen_help", "quantsdig_set_frame", "quantsdig_set_strategy_name", "quantsdig_strategy_check", "quantsdig_strategy_list"]);
  expect(ctx.tools.get("quantsdig_set_frame")!.inputSchema).toMatchObject({ required: ["frame"], properties: { frame: { enum: ["1m", "5m"] } } });
  // Nothing that orders, marks, resumes, deletes or saves by itself is there (propose_save only opens the person's confirmation).
  expect([...ctx.tools.keys()].some(n => /order|mark|resume|delete|cancel|_save$/.test(n.replace("propose_save", "")))).toBe(false);

  const read = await ctx.tools.get("quantsdig_read_screen")!.execute({});
  expect(JSON.parse(read.content[0].text)).toMatchObject({ kind: "fx", view: { frame: "1m" } });
  // The screen's actions are named by their tools only: what they do and their arguments are the tools' own.
  expect(JSON.parse(read.content[0].text).actions).toContain("quantsdig_set_frame");

  const bad = await ctx.tools.get("quantsdig_set_frame")!.execute({ frame: "7m" });
  expect(bad.isError).toBe(true);
  expect(frames).toEqual([]);
  let done!: { content: { text: string }[] };
  await act(async () => { done = await ctx.tools.get("quantsdig_set_frame")!.execute({ frame: "5m" }); });
  expect(frames).toEqual(["5m"]);
  // The answer is the screen after the action (in the tests, React renders once act ends: read again).
  expect(JSON.parse(done.content[0].text)).toMatchObject({ kind: "fx" });
  const after = await ctx.tools.get("quantsdig_read_screen")!.execute({});
  expect(JSON.parse(after.content[0].text)).toMatchObject({ view: { frame: "5m" } });
  expect(screen.getByRole("status")).toHaveTextContent("ブラウザの AI: set_frame をしました。");

  // The editor takes a draft (one that passes the check), said above the screen with its undo.
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ diagnostics: [] }), { status: 200, headers: { "content-type": "application/json" } })));
  await act(async () => { await ctx.tools.get("quantsdig_edit_script")!.execute({ script: "entry(close > 2)", note: "閾値を2に" }); });
  expect(screen.getByLabelText("script")).toHaveTextContent("entry(close > 2)");
  expect(screen.getByRole("status")).toHaveTextContent("ブラウザの AI: スクリプトを書き換えました（閾値を2に）。保存はしていません。");
  fireEvent.click(screen.getByRole("button", { name: "元に戻す" }));
  expect(screen.getByLabelText("script")).toHaveTextContent("entry(close > 1)");

  // Off the screen, its action goes; the fixed tools stay until the app goes.
  view.rerender(<WebMcpNotice />);
  expect(ctx.tools.has("quantsdig_set_frame")).toBe(false);
  expect(ctx.tools.has("quantsdig_read_screen")).toBe(true);
  view.unmount();
  expect(ctx.tools.size).toBe(0);
});

it("moves only to the screen's own pages", async () => {
  expect(screenPath("/fx")).toBe(true);
  expect(screenPath("/crypto")).toBe(true);
  expect(screenPath("/qql/run/abc")).toBe(true);
  expect(screenPath("/")).toBe(true);
  for (const p of ["https://example.com", "//example.com", "/api/bench", "/fx/../api", "/fx?x=<script>"]) expect(screenPath(p)).toBe(false);
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  const r = await ctx.tools.get("quantsdig_open_screen")!.execute({ path: "/api/agent" });
  expect(r.isError).toBe(true);
  stop();
});

it("checks an action's arguments as the Service does", () => {
  const args = { n: { type: "integer" as const, min: 1, max: 5 }, s: { type: "string" as const, max_chars: 3 } };
  expect(argsProblem(args, { n: 2 })).toBeUndefined();
  expect(argsProblem(args, { n: 2.5 })).toMatch(/整数/);
  expect(argsProblem(args, { n: 9 })).toMatch(/以下/);
  expect(argsProblem(args, { s: "abcd" })).toMatch(/3 文字/);
  expect(argsProblem(args, { x: 1 })).toMatch(/引数にありません/);
});

it("leaves out a tool the browser refuses by a rejected Promise, without an unhandled error", async () => {
  const names: string[] = [];
  const ctx = { registerTool: vi.fn((t: { name: string }) => {
    if (t.name === "quantsdig_open_screen") return Promise.reject(new DOMException("Duplicate tool name", "InvalidStateError"));
    names.push(t.name); return Promise.resolve();
  }) };
  const stop = startWebMcp(ctx as never);
  await new Promise(r => setTimeout(r, 0));
  expect(names).toContain("quantsdig_read_screen");
  expect(names).not.toContain("quantsdig_open_screen");
  stop();
});

function List() { useScreenHandle({ kind: "strategy_list", view: { rows: 3 } }); return <p>一覧</p>; }

it("answers open_screen with the screen moved to, once it has put itself up", async () => {
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  const view = render(<Chart frames={[]} />);
  const asked = ctx.tools.get("quantsdig_open_screen")!.execute({ path: "/strategies" });
  // The chart's handle stays a moment after the move (Chrome 158), then the page moved to comes (a lazy screen).
  await new Promise(r => setTimeout(r, 80));
  // …and is put up again by another chart for a moment (Chrome 158: answered with kind fx in 26 ms).
  act(() => { view.rerender(<Chart key="again" frames={[]} />); });
  await new Promise(r => setTimeout(r, 80));
  act(() => { view.rerender(<p>読み込んでいます…</p>); });
  await new Promise(r => setTimeout(r, 120));
  act(() => { view.rerender(<List />); });
  const done = await asked;
  expect(JSON.parse(done.content[0].text)).toMatchObject({ kind: "strategy_list", path: "/strategies", view: { rows: 3 } });
  stop();
});

it("registers in the newer draft's form where the browser has window.toolManager", () => {
  const seen: { name: string; naturalLanguageProperties: Record<string, unknown> }[] = [];
  (window as unknown as { toolManager?: unknown }).toolManager = { registerTool: (t: never) => { seen.push(t); return Promise.resolve(); } };
  try {
    const stop = startWebMcp();
    expect(seen.map(t => t.name)).toContain("quantsdig_read_screen");
    expect(seen[0].naturalLanguageProperties).toMatchObject({ outputSchema: { type: "object" }, inputSchema: { type: "object" } });
    expect(typeof seen[0].naturalLanguageProperties.description).toBe("string");
    stop();
  } finally { delete (window as unknown as { toolManager?: unknown }).toolManager; }
});

/** An editor's stand-in: the script, the name and the save's confirmation the browser's AI reaches. */
function Editor({ saves }: { saves: string[] }) {
  const [script, setScript] = useState("entry(close > 1)");
  const [name, setName] = useState("");
  useScreenHandle({ kind: "strategy_edit", script, view: { naming: { name } }, ready: true, editScript: setScript,
    editNaming: n => { if (n.name !== undefined) setName(n.name); },
    askSave: () => name ? void saves.push(name) : "保存には名前が必要です" });
  return <pre aria-label="script">{script}</pre>;
}

it("puts only a script that passes the check, names it, and opens the save's confirmation without saving", async () => {
  const analyze = vi.fn(async (_: string, init?: RequestInit) => {
    const { script } = JSON.parse(String(init!.body)) as { script: string };
    return new Response(JSON.stringify({ diagnostics: script.includes("??") ? [{ message: "式が読めません", role: "entry" }] : script.includes("volum)") ? [{ message: "`s` にfield `volum` はありません。近い名前: volume", known_fields: ["close", "volume"] }] : [], parameters: [], market: "jp" }), { status: 200, headers: { "content-type": "application/json" } });
  });
  vi.stubGlobal("fetch", analyze);
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  const saves: string[] = [];
  render(<Editor saves={saves} />);
  const tool = (n: string) => ctx.tools.get(`quantsdig_${n}`)!;

  const bad = await tool("edit_script").execute({ script: "entry(close ?? 2)", note: "x" });
  expect(bad.isError).toBe(true);
  expect(bad.content[0].text).toMatch(/式が読めません/);
  expect(screen.getByLabelText("script")).toHaveTextContent("entry(close > 1)");
  expect(JSON.parse((await tool("strategy_check").execute({ definition: { script: "entry(close > 3)" } })).content[0].text)).toMatchObject({ diagnostics: [], market: "jp" });
  const near = JSON.parse((await tool("strategy_check").execute({ definition: { script: "entry(s.volum)" } })).content[0].text);
  expect(near.diagnostics[0].message).toMatch(/近い名前: volume/);
  expect(near.diagnostics[0].known_fields).toBeUndefined();

  await act(async () => { await tool("edit_script").execute({ script: "entry(close > 2)", note: "閾値を2に" }); });
  expect(screen.getByLabelText("script")).toHaveTextContent("entry(close > 2)");

  expect((await tool("propose_save").execute({})).content[0].text).toMatch(/保存には名前が必要です/);
  await act(async () => { await tool("set_strategy_name").execute({ name: "押し目" }); });
  const asked = await tool("propose_save").execute({});
  expect(asked.isError).toBeUndefined();
  expect(saves).toEqual(["押し目"]);
  stop();
  vi.unstubAllGlobals();
});

it("answers the screen's part of the handbook and a word of the glossary, as the screen's help and 「?」 do", async () => {
  let door = true;
  const asked: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    asked.push(url);
    if (url.startsWith("/api/handbook")) return door
      ? new Response(JSON.stringify(url.includes("/search") ? { found: 1, sections: [{ chapter: "03-strategy", section: "保存", excerpt: "…" }] } : { text: "Strategy の章の本文", page: "https://quantsdig.com/docs/03-strategy.html" }), { status: 200 })
      : new Response(JSON.stringify({ error: { code: "NOT_FOUND" } }), { status: 404 });
    return new Response("<h3 id=\"スリッページ\">スリッページ</h3><p>思った値段と約定の値段の差です。</p><h3 id=\"BID・ASK\">BID・ASK</h3><p>売値と買値。</p>", { status: 200 });
  }));
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  history.pushState(null, "", "/strategies");
  const help = JSON.parse((await ctx.tools.get("quantsdig_screen_help")!.execute({})).content[0].text);
  expect(help).toMatchObject({ path: "/strategies", help: { chapter: "03-strategy", page: expect.stringContaining("https://quantsdig.com/docs/03-strategy.html") } });
  expect(help.text).toMatchObject({ text: "Strategy の章の本文" });
  expect(asked).toContain("/api/handbook?chapter=03-strategy");
  const search = JSON.parse((await ctx.tools.get("quantsdig_handbook_search")!.execute({ query: "保存 版" })).content[0].text);
  expect(search).toMatchObject({ found: 1 });
  expect(asked).toContain("/api/handbook/search?q=%E4%BF%9D%E5%AD%98+%E7%89%88");
  // A Service before the door: the pointer stays, and the reading tools say where else to read.
  door = false;
  expect(JSON.parse((await ctx.tools.get("quantsdig_screen_help")!.execute({})).content[0].text).note).toMatch(/handbook_read/);
  expect((await ctx.tools.get("quantsdig_handbook_read")!.execute({ chapter: "03-strategy" })).isError).toBe(true);
  const word = JSON.parse((await ctx.tools.get("quantsdig_glossary")!.execute({ term: "スリッページ" })).content[0].text);
  expect(word).toMatchObject({ term: "スリッページ", text: "思った値段と約定の値段の差です。" });
  const missing = await ctx.tools.get("quantsdig_glossary")!.execute({ term: "BID" });
  expect(missing.isError).toBe(true);
  expect(missing.content[0].text).toMatch(/BID・ASK/);
  history.pushState(null, "", "/");
  stop();
  vi.unstubAllGlobals();
});

it("places a diagnostic at its line and column, as the person reads the script", () => {
  const script = "a = close\n価格 = ?? 1\nentry(a > 1)";
  expect(placed(script, { code: "E", message: "m", span: { start: 15, end: 17 } })).toMatchObject({ line: 2, column: 6, line_text: "価格 = ?? 1" });
  expect(placed(script, { code: "E", message: "m" })).toEqual({ code: "E", message: "m" });
});

/** An editor that reads a new script for a moment (「式を確認しています…」) before its trial can run, as the real one does. */
function ReadingEditor({ runs }: { runs: string[] }) {
  const [script, setScript] = useState("entry(close > 1)");
  const [reading, setReading] = useState(false);
  const [result, setResult] = useState<{ from: string; to: string; stale: boolean; n: number }>();
  useEffect(() => { if (!reading) return; const t = setTimeout(() => setReading(false), 150); return () => clearTimeout(t); }, [reading]);
  useScreenHandle({ kind: "strategy_edit", script, ready: true, view: { result }, trialInView: true,
    trialBlocked: reading ? "式を確認しています…" : undefined,
    editScript: s => { setScript(s); setReading(true); },
    runTrial: c => { if (reading) return; runs.push(script); setResult({ from: c.from, to: c.to, stale: false, n: runs.length }); } });
  return <><pre aria-label="script">{script}</pre><button type="button" onClick={() => setReading(true)}>読み直す</button></>;
}

it("answers edit_script once the editor has the script read, and starts run_trial right after it", async () => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ diagnostics: [] }), { status: 200, headers: { "content-type": "application/json" } })));
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  const runs: string[] = [];
  render(<ReadingEditor runs={runs} />);
  // Outside act: the screen renders as in the browser while the tool waits for it.
  const actEnv = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
  const before = actEnv.IS_REACT_ACT_ENVIRONMENT;
  actEnv.IS_REACT_ACT_ENVIRONMENT = false;
  let ran: { content: { text: string }[]; isError?: boolean };
  try {
    const edited = await ctx.tools.get("quantsdig_edit_script")!.execute({ script: "entry(close > 2)", note: "2に" });
    expect(JSON.parse(edited.content[0].text)).toMatchObject({ script: "entry(close > 2)" });
    // Edited again and asked at once: the trial waits for the reading, then runs the new script.
    await ctx.tools.get("quantsdig_edit_script")!.execute({ script: "entry(close > 3)", note: "3に" });
    ran = await ctx.tools.get("quantsdig_run_trial")!.execute({ from: "2025-01-01", to: "2025-06-30" });
    // Asked while the screen reads its script (another hand changed it): the run waits for the reading rather than being dropped.
    fireEvent.click(screen.getByRole("button", { name: "読み直す" }));
    await new Promise(r => setTimeout(r, 20));
    const again = await ctx.tools.get("quantsdig_run_trial")!.execute({ from: "2025-02-01", to: "2025-06-30" });
    expect(again.isError).toBeUndefined();
    expect(runs).toHaveLength(2);
  } finally { actEnv.IS_REACT_ACT_ENVIRONMENT = before; }
  expect(ran.isError).toBeUndefined();
  expect(runs[0]).toBe("entry(close > 3)");
  stop();
  vi.unstubAllGlobals();
});

it("lists the Strategies briefly, and one Strategy with its scripts when named, as /mcp strategy_list does", async () => {
  const v = (version: number, script: string) => ({ strategy_id: "s1", version, name: `名前${version}`, description: "", saved_at: "2026-12-01T00:00:00Z", script, market: "jp" });
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ strategies: [{ strategy_id: "s1", versions: [v(1, "entry(close > 1)"), v(2, "entry(close > 2)")] }] }), { status: 200, headers: { "content-type": "application/json" } })));
  const ctx = fakeContext();
  const stop = startWebMcp(ctx as never);
  const list = (args: Record<string, unknown>) => ctx.tools.get("quantsdig_strategy_list")!.execute(args);
  const read = async (args: Record<string, unknown>) => JSON.parse((await list(args)).content[0].text);
  expect(await read({})).toEqual([{ strategy_id: "s1", name: "名前2", version: 2, market: "jp", description: "" }]);
  expect((await read({ strategy_id: "s1" })).versions.map((x: { script: string }) => x.script)).toEqual(["entry(close > 1)", "entry(close > 2)"]);
  expect(await read({ strategy_id: "s1", version: 2 })).toMatchObject({ versions: [{ version: 2, script: "entry(close > 2)" }] });
  expect((await read({ strategy_id: "s1", brief: true })).versions[0].script).toBeUndefined();
  expect((await read({ brief: false }))[0].versions).toHaveLength(2);
  expect((await list({ strategy_id: "nope" })).isError).toBe(true);
  expect((await list({ version: 1 })).isError).toBe(true);
  stop();
  vi.unstubAllGlobals();
});
