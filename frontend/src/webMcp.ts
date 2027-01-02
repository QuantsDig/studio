// The screen's tools for an AI in the browser (WebMCP, design 2026-12-17-webmcp-next 段2): where the browser offers
// `document.modelContext` (or the older `navigator.modelContext`), the screen tools (screenBridge.ts) are registered there, so an
// agent the user runs in the browser can read the open screen and change what is shown. Where it offers none, nothing happens.
// No tool deletes, marks a binding for automatic orders or resumes one (design 2026-12-16-browser-and-webmcp 9章): the actions come
// from the same table the Service holds them to (screenActions.json), and the rest only move or fill the screen. The one exception
// is the currency orders (the user 2026-12-18): while the currency chart is open and only for the accounts
// the person let AIs send for (the accounts screen), the same orders a press sends, through the same checks, with `by`.
import { ApiError, fxOrdersApi, strategyApi, type FxOrderAsk, type FxOrderPlan, type FxPositions, type StrategyVersion } from "./api";
import { fxSeat, watchFxTrading } from "./fxAiSeat";
import { pressOf, noAnswer, pressOutcome, refusedBeforeSending } from "./FxOrderTicket";
import { docsHref } from "./handbookWeb";
import { SCREEN_HELP, helpHref } from "./ScreenHelp";
import { definitionOf, readGlossary } from "./Term";
import { isFxScript } from "./FxStrategy";
import { applyScreenTool, runScreenAction, screenActions, screenHandle, screenKind, screenToken, stillReading, screenState, watchScreen, type ScreenActionArg, type ScreenChange } from "./screenBridge";

type Tool = {
  name: string; description: string; inputSchema: Record<string, unknown>;
  execute: (input: Record<string, unknown>) => Promise<ToolResult>;
};
type ToolResult = { content: { type: "text"; text: string }[]; isError?: boolean };
/** The browser's model context, as much of it as is used here: tools are added with a signal that takes them away. */
type ModelContext = { registerTool: (tool: Tool, options?: { signal?: AbortSignal }) => unknown /* Chrome: a Promise */; unregisterTool?: (name: string) => unknown };

/** The newer draft's place (webmachinelearning/webmcp, 2026-12-16): a tool's words under `naturalLanguageProperties`. */
type ToolManager = { registerTool: (tool: { name: string; naturalLanguageProperties: Record<string, unknown>; execute: Tool["execute"] }, options?: { signal?: AbortSignal }) => unknown };

/**
 * The browser's model context, where there is one. The newer draft's `window.toolManager` first (no browser has it yet, 2026-12-17:
 * Chrome 158 has only `document.modelContext` with the flat form), so that the day a browser moves to it nothing breaks.
 */
export function modelContext(): ModelContext | undefined {
  const manager = (window as unknown as { toolManager?: ToolManager }).toolManager;
  if (manager && typeof manager.registerTool === "function") return {
    registerTool: (t, options) => manager.registerTool({
      name: t.name, execute: t.execute,
      naturalLanguageProperties: { description: t.description, inputSchema: t.inputSchema, outputSchema: { type: "object" } },
    }, options),
  };
  const found = (document as unknown as { modelContext?: ModelContext }).modelContext
    ?? (navigator as unknown as { modelContext?: ModelContext }).modelContext;
  return found && typeof found.registerTool === "function" ? found : undefined;
}

/** The screens `open_screen` may move to (`SCREENS` below): this screen's own pages, never another site or the API. */
const SCREENS = ["", "fx", "crypto", "compare", "strategies", "features", "parts", "operations", "report", "accounts", "rules", "qql", "setup"];
export function screenPath(path: string): boolean {
  if (!path.startsWith("/") || path.length > 300 || path.includes("//") || path.includes("..")) return false;
  if (!/^[A-Za-z0-9/_\-.?=&%:#]*$/.test(path)) return false;
  return SCREENS.includes(path.slice(1).split(/[/?#]/)[0]);
}

/** An action's arguments as a JSON Schema (the browser shows it to the agent). */
export function schemaOf(args: Record<string, ScreenActionArg> | undefined): Record<string, unknown> {
  const properties: Record<string, unknown> = {};
  const required: string[] = [];
  for (const [name, a] of Object.entries(args ?? {})) {
    properties[name] = {
      type: a.type, ...(a.about ? { description: a.about } : {}), ...(a.enum ? { enum: a.enum } : {}),
      ...(a.min !== undefined ? { minimum: a.min } : {}), ...(a.max !== undefined ? { maximum: a.max } : {}),
      ...(a.max_chars !== undefined ? { maxLength: a.max_chars } : {}),
    };
    if (a.required) required.push(name);
  }
  return { type: "object", properties, ...(required.length ? { required } : {}), additionalProperties: false };
}

/** Why `input` does not fit an action's arguments (checked here, in the page), or nothing when it fits. */
export function argsProblem(args: Record<string, ScreenActionArg> | undefined, input: Record<string, unknown>): string | undefined {
  const spec = args ?? {};
  for (const name of Object.keys(input)) if (!(name in spec)) return `${name} はこの動作の引数にありません`;
  for (const [name, a] of Object.entries(spec)) {
    const v = input[name];
    if (v === undefined || v === null) { if (a.required) return `${name} が要ります`; continue; }
    if (a.type === "string") {
      if (typeof v !== "string") return `${name} は文字列`;
      if (v.length > (a.max_chars ?? 300)) return `${name} は ${a.max_chars ?? 300} 文字まで`;
      if (a.enum && !a.enum.includes(v)) return `${name} は ${a.enum.join("・")} のどれか`;
    } else if (a.type === "boolean") {
      if (typeof v !== "boolean") return `${name} は true か false`;
    } else {
      if (typeof v !== "number" || !Number.isFinite(v)) return `${name} は数`;
      if (a.type === "integer" && !Number.isInteger(v)) return `${name} は整数`;
      if (a.min !== undefined && v < a.min) return `${name} は ${a.min} 以上`;
      if (a.max !== undefined && v > a.max) return `${name} は ${a.max} 以下`;
    }
  }
  return undefined;
}

/**
 * Why `input` does not fit the schema of a tool that sends orders, or nothing when it fits. A value of another type, one not among the choices, or a name that
 * is not there is refused, never read as left out (a stop-loss given as "10" would be an order with no stop-loss) and never turned into another. null is left out, as before.
 */
export function inputProblem(schema: Record<string, unknown>, input: unknown): string | undefined {
  if (!input || typeof input !== "object" || Array.isArray(input)) return "引数は名前と値の組で渡してください";
  const given = input as Record<string, unknown>, known = schema.properties as Record<string, { type: string; enum?: string[]; maxLength?: number; pattern?: string; minimum?: number; exclusiveMinimum?: number }>;
  const shown = (v: unknown) => JSON.stringify(v)?.slice(0, 60) ?? String(v);
  for (const name of Object.keys(given)) if (!Object.hasOwn(known, name)) return `${name} という引数はありません。使える名前: ${Object.keys(known).join("・")}`;
  for (const name of (schema.required as string[] | undefined) ?? []) if (given[name] === undefined || given[name] === null) return `${name} が要ります`;
  for (const [name, a] of Object.entries(known)) {
    const v = given[name];
    if (v === undefined || v === null) continue;
    if (a.type === "string") {
      if (typeof v !== "string") return `${name} は文字列で渡してください(渡された値: ${shown(v)})`;
      if (a.enum && !a.enum.includes(v)) return `${name} は ${a.enum.join("・")} のどれかです(渡された値: ${shown(v)})`;
      if (v === "" || a.maxLength !== undefined && v.length > a.maxLength || a.pattern && !new RegExp(a.pattern).test(v)) return `${name} の形が違います(渡された値: ${shown(v)})`;
    } else {
      if (typeof v !== "number" || !Number.isFinite(v)) return `${name} は数で渡してください(文字列は数に読み替えません。渡された値: ${shown(v)})`;
      if (a.type === "integer" && !Number.isSafeInteger(v)) return `${name} は整数です(渡された値: ${shown(v)})`;
      if (a.minimum !== undefined && v < a.minimum) return `${name} は ${a.minimum} 以上です(渡された値: ${shown(v)})`;
      if (a.exclusiveMinimum !== undefined && v <= a.exclusiveMinimum) return `${name} は ${a.exclusiveMinimum} より大きい数です(渡された値: ${shown(v)})`;
    }
  }
  return undefined;
}
/** A tool that sends orders: nothing is read or asked of the Service for an input that does not fit its schema. */
const checkedTool = (tool: Tool): Tool => ({ ...tool, execute: async input => {
  const problem = inputProblem(tool.inputSchema, input);
  return problem ? refuse(`送っていません: ${problem}`) : tool.execute(input);
} });

const PREFIX = "quantsdig_";
const here = () => `${location.pathname}${location.search}`.slice(0, 300);
const answer = (value: unknown): ToolResult => ({ content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }] });
/**
 * The open screen's state as the tools return it. Its actions are named by their tools only: each is a tool of its own, with
 * what it does and its arguments, so they are not told twice; the names say which of them work on the screen of now.
 */
function stateNow(): unknown {
  const { actions, ...state } = screenState(here());
  return actions ? { ...state, actions: actions.map(a => `${PREFIX}${a.name}`) } : state;
}
const refuse = (why: string): ToolResult => ({ content: [{ type: "text", text: why }], isError: true });

/** What a tool did to the screen, for the line above it (WebMcpNotice), with an undo. */
let tell: (change: ScreenChange) => void = () => {};
export function onWebMcpChange(f: (change: ScreenChange) => void): () => void { tell = f; return () => { if (tell === f) tell = () => {}; }; }
const said = (change: ScreenChange): ScreenChange => ({ ...change, text: `ブラウザの AI: ${change.text.replace(/^AIが/, "")}` });

/** The tools that are there on every screen: read it, move it, put a script in the editor. */
function fixedTools(): Tool[] {
  return [
    {
      name: `${PREFIX}read_screen`,
      description: "QuantsDig の今の画面を読む: 画面の種類と path、編集中のスクリプト、試算の条件、画面に出ている数字(試算の結果・表の行・チャートの最後の足)と、この画面で使える動作の道具の名前(actions)。`view.data_is` があれば合成データ(作った値)で、実在の相場・成績として語らないこと。変えるものはない。",
      inputSchema: { type: "object", properties: {}, additionalProperties: false },
      execute: async () => answer(stateNow()),
    },
    {
      name: `${PREFIX}open_screen`,
      description: "QuantsDig の画面を path へ移す: `/`、`/strategies`、`/strategies/<id>`、`/fx`(為替)、`/crypto`(暗号資産。配る版では塞いである)、`/compare`、`/features`、`/parts`、`/operations`、`/operations/<id>`、`/report`、`/accounts`、`/rules`、`/setup`、結果の `/qql/run/<id>`。見せる物が変わるだけ。移った後の画面を返す。`view.data_is` があれば合成データ(作った値)で、実在の相場・成績として語らないこと。",
      inputSchema: { type: "object", properties: { path: { type: "string", maxLength: 300, description: "画面の path" } }, required: ["path"], additionalProperties: false },
      execute: async input => {
        const path = typeof input?.path === "string" ? input.path : "";
        if (!screenPath(path)) return refuse("この画面の path ではありません");
        let change: ScreenChange | undefined;
        const before = screenToken(), kind = screenKind();
        applyScreenTool("screen_open", { path }, c => { change = c; });
        if (!change) return refuse("画面を移せませんでした(残す変更のある画面にいる)");
        tell(said(change));
        // The answer is the screen moved to: its handle comes once its page has loaded (a lazy screen, its first reads), so the
        // answer waits for it rather than reading the screen left (2026-12-17: path new, view still the chart's).
        await screenSettled(before, kind);
        return answer(stateNow());
      },
    },
    {
      name: `${PREFIX}screen_help`,
      description: "今の画面の取説の章・節(画面の上の「この画面の説明」と同じ)と、続けて読む節、それぞれの web の取説の番地。本文は、AI アプリの道具 handbook_read(章・節)で読める。変えるものはない。",
      inputSchema: { type: "object", properties: {}, additionalProperties: false },
      execute: async () => {
        const path = location.pathname;
        const help = SCREEN_HELP.find(h => h.match(path));
        if (!help) return answer({ path, help: null, note: "この画面に取説の章の対応はありません。handbook_search で語から引けます。" });
        const one = (h: { chapter: string; heading?: string; title: string }) => ({ chapter: h.chapter, section: h.heading ?? null, title: h.title, page: helpHref(h) });
        // The text itself where the Service has the handbook's door; a Service without it (404) leaves the pointer.
        const read = await handbook({ chapter: help.chapter, ...(help.heading ? { section: help.heading } : {}) });
        return answer({ path, help: one(help), more: [...(help.more ?? []), ...(help.fxMore ?? [])].map(one),
          ...("value" in read ? { text: read.value } : { note: read.error }) });
      },
    },
    {
      name: `${PREFIX}handbook_search`,
      description: "取説を語で引く(語は空白で区切る。全部の語を含む節が先)。当たった節の章・見出し・抜粋・web の番地を返す。本文は handbook_read で。AI アプリの handbook_search と同じ。",
      inputSchema: { type: "object", additionalProperties: false, required: ["query"], properties: {
        query: { type: "string", maxLength: 200, description: "引く語(空白で区切る)" }, limit: { type: "integer", minimum: 1, maximum: 20, description: "返す節の数(省略は8)" } } },
      execute: async input => {
        const query = typeof input?.query === "string" ? input.query.trim() : "";
        if (!query) return refuse("query を書きます");
        const limit = typeof input?.limit === "number" ? input.limit : undefined;
        const found = await handbook({ q: query, ...(limit === undefined ? {} : { limit: String(limit) }) }, "search");
        return "value" in found ? answer(found.value) : refuse(found.error);
      },
    },
    {
      name: `${PREFIX}handbook_read`,
      description: "取説を読む。引数なしは章の一覧、`chapter` だけは節の一覧(短い章は全文)、`section`(見出し)つきはその節の本文と web の番地。AI アプリの handbook_read と同じ。",
      inputSchema: { type: "object", additionalProperties: false, properties: {
        chapter: { type: "string", maxLength: 100, description: "章(例: 03-strategy)" }, section: { type: "string", maxLength: 200, description: "節の見出し" } } },
      execute: async input => {
        const chapter = typeof input?.chapter === "string" ? input.chapter : undefined, section = typeof input?.section === "string" ? input.section : undefined;
        const read = await handbook({ ...(chapter ? { chapter } : {}), ...(section ? { section } : {}) });
        return "value" in read ? answer(read.value) : refuse(read.error);
      },
    },
    {
      name: `${PREFIX}glossary`,
      description: "用語集の1語の説明(画面の語の横の「?」と同じ文)。`term` は用語集の見出しの語(例: スリッページ、BID・ASK)。",
      inputSchema: { type: "object", additionalProperties: false, required: ["term"], properties: { term: { type: "string", maxLength: 100, description: "用語集の見出しの語" } } },
      execute: async input => {
        const term = typeof input?.term === "string" ? input.term.trim() : "";
        if (!term) return refuse("term を書きます");
        try {
          const doc = await readGlossary();
          const text = definitionOf(doc, term);
          if (text.length) return answer({ term, text: text.join("\n"), page: docsHref("12-glossary", term) });
          const near = [...doc.querySelectorAll("h3[id]")].map(h => h.id).filter(id => id.includes(term) || term.includes(id)).slice(0, 10);
          return refuse(JSON.stringify({ problem: `用語集に「${term}」の見出しはありません`, near }));
        } catch (e) { return refuse(`用語集を読めませんでした: ${e instanceof Error ? e.message : String(e)}`); }
      },
    },
    {
      name: `${PREFIX}strategy_list`,
      description: "保存してある Strategy の一覧。/mcp の strategy_list と同じく、引数なしは要約(strategy_id・名前・最新の版・市場・説明、式なし)、`strategy_id` でその Strategy の全部の版を式つきで、`version` も付けるとその版だけ、`brief: false` だけなら全部を式つきで返す(`brief: true` は式を外す)。/mcp と違い、データの範囲・設定は付けない。開くには open_screen で `/strategies/<strategy_id>`、編集は `/strategies/<strategy_id>/edit`。変えるものはない。",
      inputSchema: {
        type: "object", additionalProperties: false,
        properties: {
          strategy_id: { type: "string", description: "この Strategy だけ(全部の版)" },
          version: { type: "integer", minimum: 1, description: "strategy_id と一緒に: この版だけ" },
          brief: { type: "boolean", description: "true は式を外す、false は付ける。既定は strategy_id なしで true、ありで false" },
        },
      },
      execute: async input => {
        const id = typeof input?.strategy_id === "string" ? input.strategy_id : undefined;
        const version = input?.version, brief = input?.brief;
        if (input?.strategy_id !== undefined && id === undefined) return refuse("strategy_id は文字列");
        if (version !== undefined && (!Number.isInteger(version) || (version as number) < 1)) return refuse("version は 1 以上の整数");
        if (version !== undefined && id === undefined) return refuse("version は strategy_id と一緒に書きます");
        if (brief !== undefined && typeof brief !== "boolean") return refuse("brief は true か false");
        try {
          const { strategies } = await strategyApi.list();
          const marketOf = (v: StrategyVersion) => v.market ?? (isFxScript(v.script) ? "fx" : "jp");
          const full = (v: StrategyVersion, withScript: boolean) => ({ version: v.version, name: v.name, market: marketOf(v), description: v.description, saved_at: v.saved_at, ...(withScript ? { script: v.script } : {}) });
          if (id === undefined) {
            if (brief === false) return answer(strategies.map(x => ({ strategy_id: x.strategy_id, versions: x.versions.map(v => full(v, true)) })));
            return answer(strategies.map(x => {
              const v = x.versions[x.versions.length - 1];
              return { strategy_id: x.strategy_id, name: v?.name, version: v?.version, market: v && marketOf(v), description: v?.description };
            }));
          }
          const one = strategies.find(x => x.strategy_id === id);
          if (!one) return refuse(JSON.stringify({ problem: `strategy_id「${id}」の Strategy はありません`, saved: strategies.map(x => x.strategy_id) }));
          const versions = version === undefined ? one.versions : one.versions.filter(v => v.version === version);
          if (!versions.length) return refuse(JSON.stringify({ problem: `「${id}」に版 ${version} はありません`, versions: one.versions.map(v => v.version) }));
          return answer({ strategy_id: id, versions: versions.map(v => full(v, brief !== true)) });
        } catch (e) { return refuse(e instanceof Error ? e.message : String(e)); }
      },
    },
    {
      name: `${PREFIX}strategy_check`,
      description: "Strategy のスクリプト(全文、`definition.script`)を式の検査にかけ、/mcp の strategy_check と同じ答え(診断〔code・message・span に line・column・line_text を足した物〕・市場・宣言した値など)を返す。/mcp と違い `help` は無い(取説は handbook_read)。画面には入れない、保存もしない。診断が空なら edit_script で入れられる。",
      inputSchema: {
        type: "object", additionalProperties: false, required: ["definition"],
        properties: { definition: { type: "object", additionalProperties: false, required: ["script"], properties: { script: { type: "string", maxLength: 40_000, description: "Strategy のスクリプトの全文" } } } },
      },
      execute: async input => {
        const d = input?.definition as { script?: unknown } | undefined;
        const script = typeof d?.script === "string" ? d.script : undefined;
        if (script === undefined || script.length > 40_000) return refuse("definition.script は 40,000 文字までの文字列");
        const checked = await checked_(script);
        return "error" in checked ? refuse(checked.error) : answer(checked);
      },
    },
    {
      name: `${PREFIX}edit_script`,
      description: "式の検査を通ったスクリプト(全文)だけを、Strategy の編集の画面に下書きとして入れる。何を変えたかを `note` に1行で書く(画面の上に「元に戻す」と一緒に出る)。編集の画面でなければ新しい Strategy の画面を開いて入れる。診断があれば入れずに診断を返す。保存はしない。",
      inputSchema: {
        type: "object", additionalProperties: false, required: ["script", "note"],
        properties: { script: { type: "string", maxLength: 40_000, description: "Strategy のスクリプトの全文" }, note: { type: "string", maxLength: 200, description: "何を変えたか(1行)" } },
      },
      execute: async input => {
        const script = typeof input?.script === "string" ? input.script : undefined;
        const note = typeof input?.note === "string" ? input.note.slice(0, 200) : "";
        if (script === undefined || script.length > 40_000 || !script.trim()) return refuse("script は空でない 40,000 文字までの文字列");
        // A script that does not compile is not put on the screen.
        const checked = await checked_(script);
        if ("error" in checked) return refuse(checked.error);
        if (checked.diagnostics.length) return refuse(JSON.stringify({ problem: "式の検査で診断があるため、画面に入れていません", diagnostics: checked.diagnostics }));
        let change: ScreenChange | undefined;
        applyScreenTool("screen_edit_script", { script, note }, c => { change = c; tell(said(c)); });
        // The answer is the editor with the script in and read (its diagnostics, a trial that can start): 【ペルソナ】 got the
        // screen before the script, and a run_trial right after it did not start.
        if (change) await editorTook(script);
        // A new editor takes the script once it has loaded: the answer says so rather than waiting for it.
        return change ? answer(stateNow()) : answer("新しい Strategy の画面を開いています。開いたらスクリプトが入ります。read_screen で確かめてください。");
      },
    },
    {
      name: `${PREFIX}set_strategy_name`,
      description: "Strategy の編集の画面の名前・説明の欄に入れる(下書き。保存はしない)。書かなかった欄はそのまま。名前は1行。",
      inputSchema: {
        type: "object", additionalProperties: false,
        properties: { name: { type: "string", maxLength: 100, description: "名前(1行)" }, description: { type: "string", maxLength: 2_000, description: "説明" } },
      },
      execute: async input => {
        const h = screenHandle();
        if (!h?.editNaming) return refuse("Strategy の編集の画面ではありません(open_screen で /strategies/new か /strategies/<id>/edit へ)");
        const name = typeof input?.name === "string" ? input.name : undefined, description = typeof input?.description === "string" ? input.description : undefined;
        if (name === undefined && description === undefined) return refuse("name か description を書きます");
        if (name !== undefined && (name.includes("\n") || !name.trim())) return refuse("name は空でない1行");
        h.editNaming({ name, description });
        tell({ text: `ブラウザの AI: Strategy の${name !== undefined ? "名前" : ""}${name !== undefined && description !== undefined ? "・" : ""}${description !== undefined ? "説明" : ""}を書きました。保存はしていません。` });
        await new Promise(r => setTimeout(r, 0));
        return answer(stateNow());
      },
    },
    {
      name: `${PREFIX}propose_save`,
      description: "Strategy の編集の画面に「保存内容の確認」を開く。保存されるのは、利用者がその確認で内容を見て、承認の印を付けて「Strategyを保存」を押した時だけ(この道具では保存されない。保存したと言わないこと)。保存できない時(診断・名前なし・変更なし)は理由を返す。押されたかは後で read_screen で見る(保存されると Strategy の詳細の画面に移る)。",
      inputSchema: { type: "object", properties: {}, additionalProperties: false },
      execute: async () => {
        const h = screenHandle();
        if (!h?.askSave) return refuse("Strategy の編集の画面ではありません");
        const why = h.askSave();
        if (why) return refuse(`保存の確認を開けません: ${why}`);
        tell({ text: "ブラウザの AI: 保存の確認を開きました。内容を見て、よければ保存を押してください。" });
        return answer("保存の確認を画面に開いた。利用者が確かめて押すまで保存されない。");
      },
    },
  ];
}

/** The handbook's door of the Service (`GET /api/handbook`, `/api/handbook/search`): its answer, or why there is none. */
async function handbook(params: Record<string, string>, path: "" | "search" = ""): Promise<{ value: unknown } | { error: string }> {
  try {
    const r = await fetch(`/api/handbook${path ? `/${path}` : ""}?${new URLSearchParams(params)}`);
    // A Service before the door answers 404 (a wrong argument is a 400 INVALID_HANDBOOK_QUERY).
    if (r.status === 404) {
      return { error: "この版の Service には取説の口がありません。AI アプリの道具 handbook_read・handbook_search か、page の番地で読めます。" };
    }
    const body = await r.json() as { error?: { code?: string; message?: string } };
    return r.ok ? { value: body } : { error: body.error?.message ?? `HTTP ${r.status}` };
  } catch (e) { return { error: `取説を読めませんでした: ${e instanceof Error ? e.message : String(e)}` }; }
}

/** A diagnostic with where it is as a person reads it (as /mcp's strategy_check): the line and column (from 1) of its span's start, and that line. */
export function placed(script: string, d: unknown): unknown {
  const start = (d as { span?: { start?: unknown } })?.span?.start;
  if (typeof start !== "number" || start < 0) return d;
  // The span counts characters (code points), as the editor selects it.
  const before = [...script].slice(0, start).join("");
  const line = before.split("\n").length, from = before.lastIndexOf("\n") + 1;
  return { ...(d as object), line, column: [...before.slice(from)].length + 1, line_text: script.split("\n")[line - 1] ?? "" };
}

/** How long edit_script waits at most for the editor to show the script and read it. */
const EDIT_WAIT_MS = 5_000;
/** Waits until the open editor holds `script` and has read it (no longer 「式を確認しています…」), or EDIT_WAIT_MS. */
async function editorTook(script: string): Promise<void> {
  const started = Date.now();
  for (;;) {
    await new Promise(r => setTimeout(r, 50));
    const h = screenHandle();
    if ((h?.script === script && !stillReading(h.trialBlocked)) || Date.now() - started >= EDIT_WAIT_MS) return;
  }
}

/** The script through the Service's check (the editor's own analysis): its diagnostics, market and `$名前` values, or why it could not be asked. */
/** As /mcp strategy_check: a diagnostic whose message names near fields goes without `known_fields` (every field of the alias). */
function nearOnly(d: unknown): unknown {
  if (!d || typeof d !== "object") return d;
  const { known_fields, ...rest } = d as { known_fields?: unknown; message?: unknown };
  return typeof rest.message === "string" && rest.message.includes("近い名前: ") ? rest : d;
}

async function checked_(script: string): Promise<{ diagnostics: unknown[]; market?: string; parameters?: unknown } | { error: string }> {
  try {
    const a = await strategyApi.analyze({ script }) as unknown as { diagnostics?: unknown[]; analysis?: { diagnostics?: unknown[]; market?: string; parameters?: unknown }; market?: string; parameters?: unknown };
    const body = a.analysis ?? a;
    return { ...body, diagnostics: (body.diagnostics ?? []).map(d => nearOnly(placed(script, d))) };
  } catch (e) { return { error: `式の検査を頼めませんでした: ${e instanceof Error ? e.message : String(e)}` }; }
}

/** How long `open_screen` waits for the screen moved to at most, and for a screen that offers no handle at all. */
const OPEN_WAIT_MS = 3_000;
const NO_HANDLE_MS = 1_000;
/**
 * Waits until the screen left has taken its handle down and the one moved to has put its own up (or, for a screen with none, a
 * while after the one left went). A chart's handle stays a moment after the move (2026-12-17 on Chrome 158: answered
 * in 28 ms with the chart's kind): the screen is read only once the handle is another than the one before.
 */
async function screenSettled(before: object | undefined, kind: string | undefined): Promise<void> {
  const started = Date.now();
  let gone: number | undefined;
  for (;;) {
    await new Promise(r => setTimeout(r, 50));
    const now = screenToken();
    // Another handle of the same kind is the screen left put up again (Chrome 158: the chart's, in 26 ms), unless the
    // one before was seen to go first.
    if (now !== undefined && now !== before && (gone !== undefined || screenKind() !== kind)) return;
    if (now === undefined) gone ??= Date.now();
    const spent = Date.now() - started;
    if (spent >= OPEN_WAIT_MS || (now === undefined && Date.now() - gone! >= NO_HANDLE_MS) || (before === undefined && spent >= NO_HANDLE_MS)) return;
  }
}

/** The name an AI gives for itself, as the Service takes it after `webmcp:` (letters, digits, - _ . ; 1–40). */
export const AGENT_NAME = /^[A-Za-z0-9._-]{1,40}$/;
const agentArg = { type: "string", pattern: "^[A-Za-z0-9._-]{1,40}$", description: "自分(AI)の名前。英数字と - _ . の1〜40文字(例: claude、gemini)。帳簿の「誰が」に残る" };
const accountArg = { type: "string", maxLength: 100, description: "口座の id(quantsdig_fx_positions の accounts)。AI の売買を許した口座が1つだけなら省略可" };
const problemOf = (e: unknown) => e instanceof Error ? e.message : String(e);

/** The account a tool acts on: the one named, or the only one offered. */
function accountOf(input: Record<string, unknown>): { id: string } | { error: string } {
  const seat = fxSeat();
  if (!seat) return { error: "AI の売買を許した口座がありません(為替の画面を開き、口座の画面で「AI の売買を許す」を入れた口座だけで使えます)" };
  const named = typeof input.account === "string" ? input.account : undefined;
  if (named) return seat.accounts.some(a => a.id === named) ? { id: named } : { error: `口座 ${named} は AI の売買を許していません。使える口座: ${seat.accounts.map(a => a.id).join("、")}` };
  return seat.accounts.length === 1 ? { id: seat.accounts[0].id } : { error: `口座を account で選んでください: ${seat.accounts.map(a => `${a.id}(${a.name})`).join("、")}` };
}

/**
 * Plans an order as a press would, and sends it only when the Service would send it now (no failed check, the real account's entry
 * open), with `by` in the press's place. A refusal says the checks that failed.
 */
async function planAndSend(ask: FxOrderAsk, agent: unknown, what: string): Promise<ToolResult> {
  if (typeof agent !== "string" || !AGENT_NAME.test(agent)) return refuse("agent(自分の名前、英数字と - _ . の1〜40文字)が要ります");
  let plan: FxOrderPlan;
  const by = `webmcp:${agent}`;
  // A new order held back until the person has checked a stopped one (`FX_AI_HELD`): the person is told too, as only they can let it go.
  const held = (e: unknown) => { if (e instanceof ApiError && e.code === "FX_AI_HELD") tell({ text: `ブラウザの AI（${agent}）: ${what}は送っていません。止まったまま確かめていない注文があります。チャートの下の赤い枠の「確かめた」を見てください。` }); };
  try { plan = await fxOrdersApi.planBy(ask, by); }
  catch (e) { held(e); fxSeat()?.refresh(); return refuse(`送っていません: ${problemOf(e)}`); }
  const failed = plan.checks.filter(c => !c.ok);
  if (failed.length > 0) return refuse(`送っていません(検査で止まった): ${JSON.stringify({ failed, steps: plan.steps.map(x => x.text) })}`);
  if (plan.dry_run_only) return refuse("送っていません: 実口座の入口が開いていません(予行だけ)");
  try {
    const run = await fxOrdersApi.sendBy(plan.plan_id, by, Date.now());
    fxSeat()?.refresh();
    // Taken by the Service is not placed (2026-12-18 on a fake GMO: a step REJECTED answered sent): what came of the order itself is
    // said by its steps. One that went out is never said as not placed (an AI would send it again), and one not known is said as not known.
    const x = pressOutcome(run), why = [run.stopped?.message ?? run.stopped?.code, run.notice, ...run.steps.filter(s => s.state === "REJECTED").map(s => s.reason ?? "REJECTED")].filter(Boolean).join("・");
    const guards = { "": "", off: "損切り・利確の注文は取り消されていて、付け直していません。", offSome: "損切り・利確の注文の一部は取り消されていて、付け直していません。", offUnknown: "損切り・利確の注文が残っているかは分かりません。", remains: "前の損切り・利確が取引先に残っている見込みです。" }[ask.action === "cancel" ? "" : x.guards];
    const after = { "": "", unput: "損切り・利確は付いていません。", unputUnknown: "損切り・利確が付いたかは分かりません。", oldRemains: "前の損切り・利確が取引先に残っている見込みなので、残りの建玉の損切り・利確は送っていません。", remains: "前の損切り・利確が取引先に残っている見込みです。", notKnown: "損切り・利確は送っていません。建玉に損切りが付いているかは分かりません。" }[x.after];
    // A plan still going on whose other step (a cancel before the order, the stop-loss after it) was refused or has no known answer.
    const going = run.state !== "STOPPED" && x.order === "sent" && run.steps.some(s => s.state === "UNKNOWN" || s.state === "REJECTED");
    if (x.order === "unknown" || going && !x.orderOut || x.order === "none" && run.state !== "STOPPED" && run.steps.some(s => s.state === "UNKNOWN")) {
      tell({ text: `ブラウザの AI（${agent}）: ${what}を送りましたが、通ったか分かりません。` });
      return refuse(`通ったか分かりません。${guards}quantsdig_fx_positions で確かめ、同じ注文を送り直さないこと: ${JSON.stringify(run)}`);
    }
    if (x.order === "part" || going) {
      tell({ text: `ブラウザの AI（${agent}）: ${what}を送りましたが、${going ? "まだ終わっていません" : "途中で止まりました"}。${after}` });
      return refuse(`${ask.action === "close" ? "決済" : "新規の注文"}は${x.filled ? "約定しました" : "送りました"}が、${going ? "その後の注文が済んでいません" : "その後で止まりました"}${why ? `(${why})` : ""}。${after}同じ注文を送り直さないこと。quantsdig_fx_positions で建玉を確かめること: ${JSON.stringify(run)}`);
    }
    if (run.state === "STOPPED" || x.order === "refused" || run.steps.some(s => s.state === "REJECTED")) {
      // A cancel of one order: cancelled, and stopped after it (how much was filled is not known); or not cancelled.
      const cancelled = ask.action === "cancel" && run.steps.some(s => s.state === "CANCELLED");
      tell({ text: `ブラウザの AI（${agent}）: ${what}は${cancelled ? "済みましたが、途中で止まりました" : "通りませんでした"}。${guards}` });
      return refuse(`${cancelled ? "注文は取り消されましたが、途中で止まりました" : x.order === "notSent" ? (ask.action === "close" ? "決済は送っていません" : "送っていません") : "通っていません"}(${why})。${guards}${JSON.stringify(run)}`);
    }
    // Filled, and its stop-loss is not on yet: the order is placed (not to be sent again), and the position is said to have none for now.
    const yet = ask.action === "close" ? { "": "", notYet: "残りの建玉の損切り・利確は、まだ送っていません。", confirming: "残りの建玉の損切り・利確は、まだ送っていません。残りの数量を確かめています（押してから2分まで。確かめられなければ、送らずに止まります）。" }[x.waiting]
      : { "": "", notYet: "損切り・利確はまだ付いていません。", confirming: "損切り・利確はまだ付いていません。約定した数量を確かめています（押してから2分まで。確かめられなければ、付けずに止まります）。" }[x.waiting];
    tell({ text: `ブラウザの AI（${agent}）: ${what}を送りました。${yet}` });
    return answer({ sent: true, ...(yet ? { note: `${yet}同じ注文を送り直さないこと。quantsdig_fx_positions で、損切りが付いたかを確かめること` } : {}), steps: plan.steps.map(x => x.text), estimates: plan.estimates, run });
  } catch (e) {
    fxSeat()?.refresh();
    // Only a refusal that is made before anything goes to the company is said as not sent, in the Service's own words. Anything else (no answer, an
    // error of the Service, FX_ACCOUNT_UNAVAILABLE of a later step after an earlier one went, 2026-12-18) may have gone: not known.
    held(e);
    if (refusedBeforeSending(e)) return refuse(`送っていません(${(e as ApiError).code}): ${problemOf(e)}`);
    // Something was given to the company before the error: the Service says what is known of it.
    if (e instanceof ApiError && e.code === "FX_ORDER_SENT_UNRECORDED") return refuse(`${problemOf(e)} 同じ注文を送り直さないこと。quantsdig_fx_positions で確かめること`);
    return refuse(`送れたか分かりません。quantsdig_fx_positions で確かめ、同じ注文を送り直さないこと: ${noAnswer(e) ? "Service から返事がありません" : problemOf(e)}`);
  }
}

/** A position that is not in QuantsDig's record (origin outside) with no stop-loss in it: whether the broker has one is not known (`stop_known: false`), which is not the same as none. The Service says so itself; only an older Service's answer is filled in here. */
function withStopKnown(positions: FxPositions | string): FxPositions | string {
  if (typeof positions === "string" || !Array.isArray(positions?.positions)) return positions;
  return { ...positions, positions: positions.positions.map(p => typeof p.stop_known === "boolean" || !(p.origin === "outside" && p.protect?.covered !== true) ? p : { ...p, stop_known: false }) };
}

/** The order tools of the currency chart, for the accounts the person let AIs send for. */
export function fxTradingTools(): Tool[] {
  return [
    {
      name: `${PREFIX}fx_positions`,
      description: "為替の口座(AI の売買を許した口座)の建玉・残高・決まり(数量の単位 limits.size_unit など。AI が1回に送れる上限は fx_order の説明)と、直近24時間の注文(片付いていない注文は、それより前の物も)。読むだけ。account を省くと許した口座すべて。値は本物の口座の数字。各建玉の protect は QuantsDig の記録にある損切り・利確だけです。origin が outside(QuantsDig の記録に無い建玉)で protect が null・covered が false でも、取引先に損切りがあるかは分かりません(stop_known: false)。そのとき closing_orders_at_broker は、取引先で待っている注文のうち、この建玉の決済の注文かもしれない物の数です(QuantsDig の記録に無い注文で、別の建玉の注文も入り得ます。0=読んで見当たらない、null=読めていません)。origin が outside でないのに stop_known が false の時は、QuantsDig の記録に書けないので、損切りを付けられたか分かりません。orders の fills_unread が NOT_READ なら取引先の約定を読めていず、CUT_OFF なら一覧が途中で切れている可能性があります。outside_unread が NOT_READ なら、取引先の注文の一覧を読めていません。どちらも、空の一覧は「無い」という意味ではありません。",
      inputSchema: { type: "object", additionalProperties: false, properties: { account: accountArg } },
      execute: async input => {
        const seat = fxSeat();
        if (!seat) return refuse("AI の売買を許した口座がありません");
        const named = typeof input?.account === "string" ? input.account : undefined;
        const which = named ? seat.accounts.filter(a => a.id === named) : seat.accounts;
        if (which.length === 0) return refuse(`口座 ${named} は AI の売買を許していません`);
        const out = await Promise.all(which.map(async a => {
          const [positions, orders] = await Promise.all([fxOrdersApi.positions(a.id).catch(problemOf), fxOrdersApi.list(a.id).catch(problemOf)]);
          return { account: a.id, name: a.name, positions: withStopKnown(positions), orders };
        }));
        return answer({ accounts: out });
      },
    },
    checkedTool({
      name: `${PREFIX}fx_order`,
      description: "為替の新規・買い増し・売り増しの注文を本物の口座へ送る(人が画面で「買い」「売り」を押すのと同じ検査と手順)。反対向きの建玉がある時は送らない(閉じるのは quantsdig_fx_close)。entry: MARKET=成行(bound_pips まで滑りを許す)、LIMIT=今の値から limit_pips 有利な指値(損切りが要る)。stop_pips・take_pips は約定からの幅。人が画面で送る注文と違い、AI が送る注文には上限が2つある: 1回は100通貨まで、損切り(stop_pips)がない時は送った後の実効レバレッジが口座の時価の2倍まで(計算できない時も)。超える注文は、構えの段では通って見えても、送る時に断られる(403 FX_AI_LIMIT)。数量を減らすか損切りを付ける。同じ通貨ペアに、結果が分からないまま止まった注文、約定したのに損切りが付かないまま止まった注文、損切りを外した後で決済が通らなかった注文のどれかがあり、本人がまだ確かめていない間は断られる(409 FX_AI_HELD。quantsdig_fx_positions の注文では holds_ai: true)。解けるのは本人だけなので、送り直さず、本人に確かめてもらう。決済は断られない。",
      inputSchema: { type: "object", additionalProperties: false, required: ["pair", "side", "size", "agent"], properties: {
        account: accountArg, agent: agentArg,
        pair: { type: "string", maxLength: 20, description: "通貨ペア(例: USD_JPY)" },
        side: { type: "string", enum: ["BUY", "SELL"] },
        size: { type: "integer", minimum: 1, description: "数量(通貨)。単位は fx_positions の limits.size_unit の倍数。AI が1回に送れるのは100通貨まで(縮めて送ることはしない)" },
        entry: { type: "string", enum: ["MARKET", "LIMIT"], description: "既定は MARKET" },
        bound_pips: { type: "number", minimum: 0, description: "成行の滑りを許す幅(pips、既定 3)" },
        limit_pips: { type: "number", minimum: 0, description: "LIMIT の時、今の値から有利な向きの幅(pips)" },
        stop_pips: { type: "number", exclusiveMinimum: 0, description: "損切りの幅(pips、任意)" },
        take_pips: { type: "number", exclusiveMinimum: 0, description: "利確の幅(pips、任意)" },
      } },
      execute: async input => {
        const acc = accountOf(input ?? {});
        if ("error" in acc) return refuse(acc.error);
        // (Of the types of the schema: checkedTool.)
        const pair = input.pair as string, side = input.side as "BUY" | "SELL", size = input.size as number, limit = input.entry === "LIMIT";
        if (!/^[A-Z]{3}_[A-Z]{3}$/.test(pair)) return refuse("送っていません: pair の形が違います(例: USD_JPY)");
        const num = (v: unknown) => typeof v === "number" ? String(v) : null;
        if (limit && num(input.limit_pips) === null) return refuse("送っていません: LIMIT には limit_pips が要ります");
        // A width that the way in does not use is not dropped in silence: with limit_pips alone a market order would go.
        if (!limit && num(input.limit_pips) !== null) return refuse("送っていません: limit_pips は entry が LIMIT の時だけ使います。指値なら entry: \"LIMIT\" を付け、成行なら limit_pips を外してください");
        if (limit && num(input.bound_pips) !== null) return refuse("送っていません: bound_pips は成行の時だけ使います。LIMIT では外してください");
        let positions: FxPositions;
        try { positions = await fxOrdersApi.positions(acc.id); } catch (e) { return refuse(`送っていません: 建玉を読めません(${problemOf(e)})`); }
        const does = pressOf(pair, side, positions);
        if (does.action === "close") return refuse(`送っていません: ${pair} に反対向きの建玉(${does.other.position})があり、この口座は両建てをしません。閉じるなら quantsdig_fx_close`);
        const ask: FxOrderAsk = {
          account: acc.id, pair, action: does.action, side, size: String(size),
          ...(limit ? { entry: "IFDOCO" as const, limit_pips: num(input.limit_pips) } : { bound_pips: num(input.bound_pips) ?? "3" }),
          stop_pips: num(input.stop_pips), take_pips: num(input.take_pips),
        };
        return planAndSend(ask, input.agent, `${pair} ${side === "BUY" ? "買い" : "売り"} ${size}`);
      },
    }),
    checkedTool({
      name: `${PREFIX}fx_close`,
      description: "為替の建玉を成行で閉じる注文を本物の口座へ送る(人が画面で決済を押すのと同じ)。position は fx_positions の positions[].position。size を省くと全部。建玉より大きい数量は縮めず、送らずに断る。",
      inputSchema: { type: "object", additionalProperties: false, required: ["position", "agent"], properties: {
        account: accountArg, agent: agentArg,
        position: { type: "string", maxLength: 100 }, size: { type: "integer", minimum: 1, description: "閉じる数量(省くと全部)" },
      } },
      execute: async input => {
        const acc = accountOf(input ?? {});
        if ("error" in acc) return refuse(acc.error);
        let positions: FxPositions;
        try { positions = await fxOrdersApi.positions(acc.id); } catch (e) { return refuse(`送っていません: 建玉を読めません(${problemOf(e)})`); }
        const p = positions.positions.find(x => x.position === input.position);
        if (!p) return refuse(`送っていません: 建玉 ${input.position as string} がありません(閉じ済みか、別の口座)`);
        if (p.origin === "auto") return refuse("送っていません: 自動の印の Strategy が建てた建玉は閉じません(人の画面と同じ)");
        // A size larger than the position is not shortened to it: nothing is sent, and the position's own size is said.
        if (typeof input.size === "number" && input.size > Number(p.size)) return refuse(`送っていません: 渡された数量 ${input.size} が、建玉 ${p.position} の数量 ${p.size} より大きいです。数量を ${p.size} 以下にするか、size を省いて全部を閉じてください`);
        const size = typeof input.size === "number" ? input.size : Number(p.size);
        return planAndSend({ account: acc.id, pair: p.pair, action: "close", position: p.position, size: String(size), order_type: "MARKET", price: null }, input.agent, `${p.pair} の建玉 ${size} の決済`);
      },
    }),
    checkedTool({
      name: `${PREFIX}fx_cancel`,
      description: "為替の、会社にかかったままの注文(指値など)を取り消す。client_id は fx_positions の orders の steps[].client_id。",
      inputSchema: { type: "object", additionalProperties: false, required: ["client_id", "pair", "agent"], properties: {
        account: accountArg, agent: agentArg,
        pair: { type: "string", maxLength: 20, description: "その注文の通貨ペア" }, client_id: { type: "string", maxLength: 100 },
      } },
      execute: async input => {
        const acc = accountOf(input ?? {});
        if ("error" in acc) return refuse(acc.error);
        const clientId = input.client_id as string, pair = input.pair as string;
        return planAndSend({ account: acc.id, pair, action: "cancel", client_ids: [clientId] }, input.agent, `${pair} の注文の取り消し`);
      },
    }),
  ];
}

/** One tool for one action the open screen offers (its arguments as the screen declares them); answers the screen afterwards. */
function actionTool(a: { name: string; about: string; args?: Record<string, ScreenActionArg> }): Tool {
  return {
    name: `${PREFIX}${a.name}`,
    description: `${a.about}。今の画面の動作で、画面が移ると無くなる。終わった後の画面(数字を含む)を返す。view.data_is があれば合成データ(作った値)で、実在の相場・成績として語らないこと。保存・注文・削除はしない。`,
    inputSchema: schemaOf(a.args),
    execute: async input => {
      const args = input && typeof input === "object" ? input : {};
      // The screen may have moved since the tool was listed: the action is looked up again on the screen of now.
      const now = screenActions().find(x => x.name === a.name);
      if (!now) return refuse(`この画面には ${a.name} がありません(画面が移った)`);
      const problem = argsProblem(now.args, args);
      if (problem) return refuse(problem);
      const done = await runScreenAction({ ticket: "webmcp", action: a.name, args }, here);
      if ("error" in done) return refuse(done.error);
      tell({ text: `ブラウザの AI: ${a.name} をしました。` });
      return answer(done.screen);
    },
  };
}

/**
 * Registers the tools in the browser's model context while the app is open, and the open screen's actions while it offers them.
 * Answers how to take them all away. Does nothing (and answers a no-op) where the browser has no model context.
 */
export function startWebMcp(context = modelContext()): () => void {
  if (!context) return () => {};
  const add = (tools: Tool[]) => {
    const stop = new AbortController();
    for (const t of tools) {
      // Chrome answers a Promise, refused for a name taken twice (InvalidStateError, 2026-12-17 on Chrome 158): left out either way.
      try { Promise.resolve(context.registerTool(t, { signal: stop.signal })).catch(() => {}); } catch { /* a browser that throws: left out */ }
    }
    return () => {
      stop.abort();
      // A browser that does not take the signal (the older registerTool) takes the name.
      for (const t of tools) { try { context.unregisterTool?.(t.name); } catch { /* already gone */ } }
    };
  };
  const dropFixed = add(fixedTools());
  // Called at once with the actions of now, then at each change of them.
  let dropActions = () => {};
  const unwatch = watchScreen(() => { dropActions(); dropActions = add(screenActions().map(actionTool)); });
  // The currency orders, while the chart offers accounts the person let AIs send for.
  let dropTrading = () => {};
  const unwatchTrading = watchFxTrading(() => { dropTrading(); dropTrading = fxSeat() ? add(fxTradingTools()) : () => {}; });
  return () => { unwatch(); unwatchTrading(); dropTrading(); dropActions(); dropFixed(); };
}
