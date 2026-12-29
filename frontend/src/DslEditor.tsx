import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { HighlightedCode } from "./HighlightedCode";
import { isJpVariable, type DslDiagnostic, type FeatureCall, type FunctionHelp, type Help, type HindsightFunction, type Parameter, type ScriptVariable } from "./api";
import { CodeEditor, type CodeEditorHandle } from "./CodeEditor";
import { t, useLang } from "./i18n";
import { Link } from "./nav";
import { SAMPLE_STRATEGY } from "./sampleStrategy";
import { SNIPPETS, insertSnippet, snippetNote, snippetOf, snippetText, type SnippetId } from "./scriptSnippets";

/**
 * The 「計算式と使うデータ」 editor: a text box (CodeMirror, with colours) with completion of inputs, fields,
 * functions and parameters, and the backend's diagnostics with their source positions.
 * The meaning is the backend's analysis; the local reading of `input` / `$` lines here only
 * feeds completion.
 */

/** `snippet`: accepting writes a snippet into the script (variables above `entry`, charts at the end) instead of `insert`; `back`: characters the caret moves back after `insert` (into a pair of quotes). */
type Completion = { label: string; insert: string; detail: string; snippet?: SnippetId; back?: number };

/** UTF-16 index of a character (Unicode scalar) offset of `source`. */
export function utf16Index(source: string, chars: number): number {
  return Array.from(source).slice(0, chars).join("").length;
}

/** 1-based line and column of a character offset. */
export function lineColumn(source: string, chars: number): { line: number; column: number } {
  const before = Array.from(source).slice(0, chars);
  const lastBreak = before.lastIndexOf("\n");
  return { line: before.filter(c => c === "\n").length + 1, column: before.length - lastBreak };
}

function declarations(source: string, help: Help) {
  const inputs: { alias: string; interface_id: string }[] = [];
  const params: string[] = [];
  const snapshots: string[] = [];
  const tracks: string[] = [];
  for (const line of source.split("\n")) {
    const input = /^\s*input\s+(?:primary\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z0-9_]+)/.exec(line);
    if (input) inputs.push({ alias: input[1], interface_id: input[2] });
    // Strategy: `import [primary] <asset> as <alias>`; the asset names its interface.
    const imported = /^\s*import\s+(?:primary\s+)?([A-Za-z0-9_.]+)\s+as\s+([A-Za-z_][A-Za-z0-9_]*)/.exec(line);
    const iface = imported && help.interfaces.find(i => i.asset_id === imported[1]);
    if (imported && iface) inputs.push({ alias: imported[2], interface_id: iface.interface_id });
    const param = /^\s*\$([A-Za-z_][A-Za-z0-9_]*)\s*:/.exec(line);
    if (param) params.push(param[1]);
    const snapshot = /^\s*snapshot\s+([A-Za-z_][A-Za-z0-9_]*)\s*=/.exec(line);
    if (snapshot) snapshots.push(snapshot[1]);
    const track = /^\s*track\s+([A-Za-z_][A-Za-z0-9_]*)\s*=/.exec(line);
    if (track) tracks.push(track[1]);
  }
  return { inputs, params, snapshots, tracks };
}

import { commentStart } from "./scriptText";

/** The list under the line being typed needs room for its rows (about this tall, at most 232px) and for the fixed bar at the bottom of the window (px). */
const COMPLETION_ROW = 28;
const COMPLETION_BAR = 64;
/** The gap kept between the list and the edge of the window (px). */
const COMPLETION_MARGIN = 8;

/**
 * Where the completion list stands, as the style of an absolutely placed list in the editor's box: under the line being typed, or over it
 * when the window has too little room under it (the rows of the list and the fixed bar at the bottom) and more above.
 */
export function completionStyle(anchor: { left: number; top: number; bottom: number; below: number; above: number; right: number; boxLeft: number }, rows: number, width = 0): React.CSSProperties {
  // At the caret's x, moved left by what would run past the right edge of the window (the list is `width` wide, measured after it was drawn), and no further than the left edge of the window.
  const over = Math.max(width - (anchor.right - COMPLETION_MARGIN), 0);
  const left = Math.round(Math.max(Math.max(anchor.left, 0) - over, COMPLETION_MARGIN - anchor.boxLeft));
  const need = Math.min(rows * COMPLETION_ROW + 16, 232) + COMPLETION_BAR;
  const common = { left, maxWidth: `min(36rem, calc(100vw - ${2 * COMPLETION_MARGIN}px))` };
  return anchor.below < need && anchor.above > anchor.below
    ? { ...common, bottom: `calc(100% - ${Math.round(anchor.top)}px + 2px)` }
    : { ...common, top: Math.round(anchor.bottom) + 2 };
}
export { commentStart, withoutComments } from "./scriptText";

/** Whether a parenthesis is still open at the end of `text` (comments and strings left out): a script statement goes on over the lines. */
function insideParens(text: string): boolean {
  let depth = 0;
  for (const line of text.split("\n")) {
    let quoted = false;
    for (const c of line) {
      if (c === "\"") quoted = !quoted;
      else if (!quoted && c === "#") break;
      else if (!quoted && c === "(") depth++;
      else if (!quoted && c === ")") depth = Math.max(0, depth - 1);
    }
  }
  return depth > 0;
}

/** The variables a script defines above `lineStart` (a character offset into `source`), `name = expression` lines: from the analysis when it has them, else read from the text. */
function scriptVariables(source: string, lineStart: number, help: Help, known: ScriptVariable[] | undefined): { name: string; kind?: "market" | "position"; comment?: string | null }[] {
  // An FX script's analysis names its variables without where they are written (no `span`): those are read from the text, not from the analysis.
  if (known && known.every(isJpVariable)) {
    const before = Array.from(source.slice(0, lineStart)).length;
    return known.filter(v => v.span.end <= before).map(v => ({ name: v.name, kind: v.kind, comment: v.comment }));
  }
  const reserved = new Set([...(help.script?.statements ?? []).flatMap(s => [s.name, ...s.args.map(a => a.name)]), ...help.keywords.map(k => k.name)]);
  const out: { name: string }[] = [];
  for (const line of source.slice(0, lineStart).split("\n")) {
    const name = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=(?!=)/.exec(line)?.[1];
    if (name && !reserved.has(name) && !out.some(v => v.name === name)) out.push({ name });
  }
  return out;
}

/**
 * The call whose argument list the caret is in: its name, the names its own arguments already give
 * (`name=`; an inner call's are not counted), how many positional arguments come before the one being
 * typed, and the text of the argument being typed.
 */
function enclosingCall(before: string): { name: string; given: string[]; positional: number; current: string } | undefined {
  let depth = 0;
  let open = -1;
  for (let i = before.length - 1; i >= 0 && open < 0; i--) {
    if (before[i] === ")") depth++;
    else if (before[i] === "(") { if (depth === 0) open = i; else depth--; }
  }
  const name = open < 0 ? undefined : /([A-Za-z_][A-Za-z0-9_]*)(?:@[0-9]+)?\s*$/.exec(before.slice(0, open))?.[1];
  if (open < 0 || !name) return undefined;
  // The arguments after the parenthesis, split at the commas of this call's own level (not inside an inner call or a string).
  const segments: string[] = [""];
  let nest = 0;
  let quoted = false;
  for (const c of before.slice(open + 1)) {
    if (c === "\"") quoted = !quoted;
    if (!quoted && (c === "(" || c === "[")) nest++;
    else if (!quoted && (c === ")" || c === "]")) nest--;
    if (!quoted && nest === 0 && c === ",") segments.push("");
    else segments[segments.length - 1] += c;
  }
  const current = segments.pop() ?? "";
  const given: string[] = [];
  let positional = 0;
  for (const segment of segments) {
    const named = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=(?!=)/.exec(segment)?.[1];
    if (named) given.push(named);
    else positional++;
  }
  return { name, given, positional, current };
}

/** Whether `line` is `track <name> = max(…)` / `min(…)` with the parenthesis closed, so a `when` may follow. */
function afterTrackAggregate(line: string): boolean {
  const head = /^\s*track\s+[A-Za-z_][A-Za-z0-9_]*\s*=\s*(?:max|min)\(/.exec(line);
  if (!head) return false;
  let depth = 1;
  let quoted = false;
  let index = head[0].length;
  for (; index < line.length && depth > 0; index++) {
    const c = line[index];
    if (c === "\"") quoted = !quoted;
    else if (!quoted && c === "(") depth++;
    else if (!quoted && c === ")") depth--;
  }
  return depth === 0 && /^\s*[A-Za-z]*$/.test(line.slice(index));
}

/** Keywords and named arguments the word may be: from Help (the grammar's reserved words) and the call's parameters. */
function keywordItems(help: Help, line: string, word: string, before: string, scope: CompletionScope): Completion[] {
  const items: Completion[] = [];
  const atLineStart = line.trim() === word;
  const declaring = scope.declarations || scope.script;
  const place = declaring ? "strategy_declaration" : scope.strategy ? undefined : "feature_declaration";
  const afterStart = /\bstart\s*=\s*[A-Za-z_]*$/.test(line);
  const declarationWord = declaring ? "import" : scope.strategy ? undefined : "input";
  // `primary` after the declaration keyword; `as` after an import's asset (the asset id typed by hand).
  const modifier = declarationWord !== undefined && new RegExp(`^\\s*${declarationWord}\\s+[A-Za-z]*$`).test(line);
  const aliasing = declaring === true && /^\s*import\s+(?:primary\s+)?[A-Za-z0-9_.]+\s+[A-Za-z]*$/.test(line);
  if (modifier || aliasing || /^\s*(?:input|import)\b/.test(line)) {
    for (const k of help.keywords) {
      if ((modifier && k.place === "declaration_modifier") || (aliasing && k.place === "import_alias")) items.push({ label: k.name, insert: `${k.name} `, detail: k.detail });
    }
    return items;
  }
  for (const k of help.keywords) {
    if (atLineStart && k.place === place) items.push({ label: k.name, insert: `${k.name} `, detail: k.detail });
    else if (k.place === "track_line" && declaring && afterTrackAggregate(line)) items.push({ label: k.name, insert: `${k.name} `, detail: k.detail });
    else if (k.place === "start" && afterStart) items.push({ label: k.name, insert: k.name, detail: k.detail });
    else if (k.place === "expression" && !afterStart && !(atLineStart && declaring)) items.push({ label: k.name, insert: k.name, detail: k.detail });
  }
  // A script's statements at the start of a line, and the snippets that write a few lines of them.
  if (scope.script && atLineStart) {
    for (const s of help.script?.statements ?? []) items.push({ label: s.name, insert: `${s.name}(`, detail: s.detail });
    for (const s of SNIPPETS) items.push({ label: s.word, insert: "", detail: t("snip.complete", { label: s.label }), snippet: s.id });
  }
  // The words a `chart(…)` argument takes: `pane = true`, `axis = log`.
  if (scope.script && !afterStart) {
    const call = enclosingCall(before);
    if (call?.name === "chart") {
      // The hindsight functions, at the start of an argument only (they are written outermost, never inside another expression).
      if (call.current.trim() === word) for (const h of HINDSIGHT_HELP) items.push({ label: h.name, insert: `${h.name}(`, detail: h.detail });
      if (/\bpane\s*=\s*[A-Za-z]*$/.test(line)) items.push({ label: "true", insert: "true", detail: t("dslc.pane") });
      if (/\baxis\s*=\s*[A-Za-z]*$/.test(line)) items.push({ label: "log", insert: "log", detail: t("dslc.log") });
      if (/\bmark\s*=\s*[A-Za-z]*$/.test(line)) items.push(
        { label: "filled", insert: "filled", detail: t("dslc.filled") },
        { label: "hollow", insert: "hollow", detail: t("dslc.hollow") });
      if (/\bband\s*=\s*[A-Za-z]*$/.test(line)) items.push({ label: "true", insert: "true", detail: t("dslc.band") });
    }
  }
  if (!afterStart) {
    const call = enclosingCall(before);
    // The named arguments of a script statement (`score = `, `threshold = `, `signal = `, `ratio = `), only the ones not given yet.
    const statement = scope.script && call ? help.script?.statements.find(s => s.name === call.name) : undefined;
    if (call && statement && call.current.trim() === word) {
      for (const a of statement.args) {
        if (!call.given.includes(a.name)) items.push({ label: a.name, insert: `${a.name} = `, detail: a.detail });
      }
    }
    const fn = call && help.functions.find(f => f.name === call.name);
    // A saved Feature's call: its inputs are positional; its parameters are given by name.
    const feature = call && !fn ? help.features.find(f => f.name === call.name) : undefined;
    if (call && feature && call.current.trim() === word) {
      for (const p of feature.parameters) {
        if (!call.given.includes(p.name)) items.push({ label: p.name, insert: `${p.name}=`, detail: t("dslc.paramOf", { name: call.name, default: String(p.default) }) });
      }
    }
    // Only at the start of an argument, and only the parameters no earlier argument has taken (by position or by name).
    if (call && fn && call.current.trim() === word) {
      fn.params.forEach((p, index) => {
        if (index >= call.positional && !call.given.includes(p.name)) items.push({ label: p.name, insert: `${p.name}=`, detail: t("dslc.argOf", { name: call.name }) + (p.default === null ? "" : t("dslc.argDefault", { default: p.default })) });
      });
    }
  }
  return items;
}

/** The hindsight functions of a `chart(…)` (they read the days after each day: for looking at the chart, never for a decision). */
const HINDSIGHT_HELP: { name: HindsightFunction; detail: string }[] = [
  { name: "hindsight_min", get detail() { return t("dslc.h.min"); } },
  { name: "hindsight_max", get detail() { return t("dslc.h.max"); } },
  { name: "hindsight_is_min", get detail() { return t("dslc.h.ismin"); } },
  { name: "hindsight_is_max", get detail() { return t("dslc.h.ismax"); } },
];

/** A variable's attributes: `@comment "…"`, `@label "…"` (the legend name) and `@color "…"` (a name or `#rrggbb`). */
const ATTRIBUTES = [
  { name: "@comment", get detail() { return t("dslc.a.comment"); } },
  { name: "@label", get detail() { return t("dslc.a.label"); } },
  { name: "@color", get detail() { return t("dslc.a.color"); } },
  { name: "@range", get detail() { return t("dslc.a.range"); } },
];
export const COLOR_NAMES = ["purple", "green", "magenta", "teal", "slate", "olive", "gray", "red", "gold", "blue", "orange", "black"];

/** The completion of an attribute line (a line that is `@…` or `@color …`), or null when the line is not one. */
function attributeItems(line: string, caret: number): { from: number; items: Completion[] } | null {
  const name = /^\s*(@[a-z]*)$/.exec(line);
  if (name) {
    const from = caret - name[1].length;
    const items = ATTRIBUTES.filter(a => a.name.startsWith(name[1]) && a.name !== name[1]).map(a => a.name === "@range" ? { label: a.name, insert: "@range ", detail: a.detail } : { label: a.name, insert: `${a.name} ""`, detail: a.detail, back: 1 });
    return { from, items };
  }
  const color = /^\s*@color\s+("?)([a-z]*)$/.exec(line);
  if (color) {
    const items = COLOR_NAMES.filter(c => c.startsWith(color[2]) && c !== color[2]).map(c => ({ label: c, insert: color[1] ? `${c}"` : `"${c}"`, detail: t("dslc.color") }));
    return { from: caret - color[2].length, items };
  }
  return null;
}

/** What the editor knows beyond the text: whether `position` can be read here, and whether this is the Strategy's declarations. */
export type CompletionScope = { position?: boolean; declarations?: boolean; strategy?: boolean; script?: boolean; variables?: ScriptVariable[] };

/**
 * Completions for the word before `caret`, and where that word starts. `shared` is text
 * whose declarations also apply (a Strategy role reads the shared declarations). `scope.position`
 * offers `position` and its fields (the Exit and exit1 only); `scope.declarations` offers the
 * Strategy's declaration keywords at the start of a line.
 */
export function completions(source: string, caret: number, help: Help | undefined, shared = "", scope: CompletionScope = {}): { from: number; items: Completion[] } {
  const before = source.slice(0, caret);
  const line = before.slice(before.lastIndexOf("\n") + 1);
  if (help && scope.script) {
    const attribute = attributeItems(line, caret);
    if (attribute) return attribute;
  }
  const word = /[A-Za-z_$][A-Za-z0-9_.]*$/.exec(before)?.[0] ?? "";
  const from = caret - word.length;
  if (!help || !word) return { from, items: [] };
  // Nothing is offered inside a comment.
  if (scope.script && commentStart(line) >= 0) return { from, items: [] };
  const { inputs, params, snapshots, tracks } = declarations(`${shared}\n${source}`, help);
  const canPosition = scope.position || scope.script;
  let items: Completion[] = [];
  if (/^\s*input\s+(?:primary\s+)?[A-Za-z_][A-Za-z0-9_]*\s*:\s*[A-Za-z0-9_]*$/.test(line)) {
    items = help.interfaces.map(i => ({ label: i.interface_id, insert: i.interface_id, detail: i.label }));
  } else if (/^\s*import\s+(?:primary\s+)?[A-Za-z0-9_.]*$/.test(line) && !/^\s*import\s*$/.test(line)) {
    items = help.interfaces.map(i => ({ label: i.asset_id, insert: `${i.asset_id} as `, detail: i.label }));
  } else if (word.startsWith("$")) {
    items = params.map(p => ({ label: `$${p}`, insert: `$${p}`, detail: "parameter" }));
  } else if (canPosition && word.startsWith("position.")) {
    items = [
      ...help.position.map(f => ({ label: `position.${f.name}`, insert: `position.${f.name}`, detail: `${f.label}（${f.unit}）` })),
      ...snapshots.map(n => ({ label: `position.snap.${n}`, insert: `position.snap.${n}`, detail: t("dslc.snap") })),
      ...tracks.map(n => ({ label: `position.track.${n}`, insert: `position.track.${n}`, detail: t("dslc.track") })),
    ];
  } else if (word.includes(".")) {
    const alias = word.slice(0, word.indexOf("."));
    const input = inputs.find(i => i.alias === alias);
    const fields = help.interfaces.find(i => i.interface_id === input?.interface_id)?.fields ?? [];
    items = fields.map(f => ({ label: `${alias}.${f.name}`, insert: `${alias}.${f.name}`, detail: `${f.label}（${f.unit}）` }));
  } else {
    const variables = scope.script ? scriptVariables(source, before.length - line.length, help, scope.variables) : [];
    items = [
      ...variables.map(v => ({ label: v.name, insert: v.name, detail: `${v.kind === "position" ? t("dslc.var.position") : v.kind === "market" ? t("dslc.var.market") : t("dslc.var")}${v.comment ? ` — ${v.comment}` : ""}` })),
      ...inputs.map(i => ({ label: i.alias, insert: `${i.alias}.`, detail: t("dslc.input", { id: i.interface_id }) })),
      ...help.functions.map(f => ({ label: f.name, insert: `${f.name}(`, detail: word === f.name ? `${f.name}(${f.params.map(p => p.default === null ? p.name : `${p.name}=${p.default}`).join(", ")}) — ${f.summary}` : f.summary })),
      ...help.features.map(f => ({ label: f.name, insert: `${f.name}(`, detail: t("dslc.feature", { what: f.description || f.name }) })),
      ...(canPosition ? [{ label: "position", insert: "position.", detail: scope.script ? t("dslc.pos.script") : t("dslc.pos") }] : []),
    ];
  }
  // The start of a script's line, outside any parenthesis, is a statement (a keyword, or a variable's name being typed): no expression candidates.
  if (scope.script && line.trim() === word && !insideParens(before)) items = [];
  // What belongs to this place only (named arguments, keywords) comes first, so a long list of broad
  // candidates (many saved Features with the same prefix) never pushes it past the limit.
  items = [...keywordItems(help, line, word, before, scope), ...items];
  const query = word.toLowerCase();
  // After `alias.` or `position.` every field is listed (the list scrolls): they are a closed set, and the
  // way to find one is to read them. Broad candidates (functions, Features) stay at 8 and narrow as one types.
  const limit = word.includes(".") ? Infinity : 8;
  const seen = new Set<string>();
  // A word typed out in full keeps its candidate when taking it would change the text (a function: `rsi(`, a snippet, an alias: `s.`), so that
  // one can check it is the one meant and read its arguments; one that would write the same word again (a variable, a keyword) is not offered.
  const unique = items.filter(i => i.label.toLowerCase().startsWith(query) && i.insert.trimEnd() !== word && !seen.has(`${i.label}\0${i.insert}`) && seen.add(`${i.label}\0${i.insert}`));
  return { from, items: unique.slice(0, limit) };
}

/** The function name at `caret`, if any (for the Help pane). */
export function functionAt(source: string, caret: number, help: Help | undefined): string | undefined {
  const left = /[A-Za-z0-9_]*$/.exec(source.slice(0, caret))?.[0] ?? "";
  const right = /^[A-Za-z0-9_]*/.exec(source.slice(caret))?.[0] ?? "";
  const word = left + right;
  return help?.functions.some(f => f.name === word) ? word : undefined;
}

/**
 * The call the caret is inside (the innermost open parenthesis of its line), with the argument the caret is on:
 * by its name when it is written `name = …`, else by its position. Undefined outside a known function's call.
 */
export function callAt(source: string, caret: number, help: Help | undefined): { fn: FunctionHelp; arg: number } | undefined {
  if (!help) return undefined;
  const before = source.slice(0, caret);
  const line = before.slice(before.lastIndexOf("\n") + 1);
  const comment = line.indexOf("#");
  if (comment >= 0) return undefined;
  let depth = 0, commas = 0, argStart = line.length;
  for (let i = line.length - 1; i >= 0; i--) {
    const c = line[i];
    if (c === ")") depth++;
    else if (c === "(") {
      if (depth > 0) { depth--; continue; }
      const name = /[A-Za-z_][A-Za-z0-9_]*$/.exec(line.slice(0, i))?.[0];
      const fn = help.functions.find(f => f.name === name);
      if (!fn) return undefined;
      const named = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=(?!=)/.exec(line.slice(commas === 0 ? i + 1 : argStart))?.[1];
      const byName = named === undefined ? -1 : fn.params.findIndex(p => p.name === named);
      return { fn, arg: byName >= 0 ? byName : commas };
    } else if (c === "," && depth === 0) {
      if (commas === 0) argStart = i + 1;
      commas++;
    }
  }
  return undefined;
}

/** One line under the editor: the parameters of the call at the caret, the one being written in bold, and what the function does. */
function SignatureHint({ call }: { call: { fn: FunctionHelp; arg: number } }) {
  const { fn, arg } = call;
  return <p className="dsl-signature" aria-label="引数のヒント">
    <code>{fn.name}({fn.params.map((p, i) => <span key={p.name}>{i > 0 && ", "}{i === arg ? <strong>{p.name}{p.default === null ? "" : `=${p.default}`}</strong> : `${p.name}${p.default === null ? "" : `=${p.default}`}`}</span>)})</code>
    {" "}<span className="muted">{fn.summary}</span>
  </p>;
}

export function DslEditor({ value, onChange, help, diagnostics, onCursor, readOnly = false, label = "計算式と使うデータ", shared = "", rows = 5, scope, reveal, onSnippet, onDecided }: {
  value: string;
  onChange: (value: string) => void;
  /** Told just before a completion (a word or a snippet) is taken: its edit is one decision, not typing. */
  onDecided?: () => void;
  help: Help | undefined;
  diagnostics: DslDiagnostic[];
  onCursor?: (caret: number) => void;
  readOnly?: boolean;
  /** The textarea's accessible name. */
  label?: string;
  /** Declarations that also apply to this text (completion only). */
  shared?: string;
  /** The fewest rows shown. */
  rows?: number;
  /** What completion may offer beyond the text (see `completions`). */
  scope?: CompletionScope;
  /** Move to a span (character offsets, as a diagnostic's) and select it: a new `nonce` asks again for the same span. */
  reveal?: { start: number; end: number; nonce: number };
  /** Told in words what a snippet written from the completion did (renamed variables). */
  onSnippet?: (note: string) => void;
}) {
  const area = useRef<CodeEditorHandle>(null);
  const listId = `dsl-completions-${useId().replace(/:/g, "")}`;
  const [caret, setCaret] = useState<number>();
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const lang = useLang();
  const suggestion = useMemo(
    () => {
      if (caret === undefined || dismissed || readOnly) return { from: 0, items: [] };
      // A list that cannot be made is no list, not a page that goes blank: the box stays and the text can be written on (the error is told to the console).
      try { return completions(value, caret, help, shared, scope); } catch (e) { console.error("completion failed", e); return { from: 0, items: [] }; }
    },
    [value, caret, help, dismissed, readOnly, shared, scope?.position, scope?.declarations, scope?.script, scope?.variables, lang],
  );
  // The list stands at the line being typed (under it, or over it where the window has no room under), not at the bottom of the box.
  const [anchor, setAnchor] = useState<ReturnType<CodeEditorHandle["caretBox"]>>();
  useLayoutEffect(() => { setAnchor(suggestion.items.length > 0 ? area.current?.caretBox() : undefined); }, [suggestion, value, caret]);
  // The list's own width, as drawn (its rows decide it): the next drawing keeps it inside the window.
  const listBox = useRef<HTMLUListElement>(null);
  const [listWidth, setListWidth] = useState(0);
  useLayoutEffect(() => {
    const width = listBox.current?.getBoundingClientRect().width ?? 0;
    if (width > 0 && Math.abs(width - listWidth) > 1) setListWidth(width);
  });
  const nearCaret = anchor && suggestion.items.length > 0 ? completionStyle(anchor, suggestion.items.length, listWidth) : undefined;
  const call = useMemo(() => caret === undefined || readOnly ? undefined : callAt(value, caret, help), [value, caret, help, readOnly]);
  // What the colours call a keyword: the language's own words, as the backend's help lists them.
  const keywords = useMemo(
    () => help ? [...new Set([...help.keywords.map(k => k.name), ...(help.script?.statements ?? []).map(s => s.name)])] : undefined,
    [help],
  );

  function accept(item: Completion) {
    if (caret === undefined) return;
    if (item.snippet) {
      // The typed word goes, and its line with it when nothing else is on the line; the snippet is written where it belongs.
      // Only the word: a line that has other text (a comment the word was typed in front of) keeps it.
      const lineStart = value.lastIndexOf("\n", suggestion.from - 1) + 1;
      const lineEnd = value.indexOf("\n", caret);
      const others = value.slice(lineStart, suggestion.from) + value.slice(caret, lineEnd < 0 ? value.length : lineEnd);
      const rest = others.trim() === ""
        ? value.slice(0, lineStart) + value.slice(lineEnd < 0 ? value.length : lineEnd + 1)
        : value.slice(0, suggestion.from) + value.slice(caret);
      const snippet = snippetOf(item.snippet);
      const inserted = insertSnippet(rest, snippet);
      onDecided?.();
      // The caret goes to the empty line at the end, where the next word can be typed (not into the lines the snippet wrote).
      area.current?.edit(0, value.length, inserted.script, inserted.script.length);
      onSnippet?.(snippetNote(snippet, inserted));
      setActive(0);
      return;
    }
    onDecided?.();
    const position = suggestion.from + item.insert.length - (item.back ?? 0);
    area.current?.edit(suggestion.from, caret, item.insert, position);
    setActive(0);
  }

  /** A key before the text box takes it; true when the completion list did. */
  function keyDown(event: KeyboardEvent): boolean {
    // While a Japanese (or other) conversion is open the keys are the conversion's: Enter, Tab, the arrows and Escape choose and confirm the candidates of the input method.
    if (event.isComposing || event.keyCode === 229) return false;
    const items = suggestion.items;
    if (!items.length) return false;
    if (event.key === "ArrowDown") { event.preventDefault(); setActive(i => (i + 1) % items.length); return true; }
    if (event.key === "ArrowUp") { event.preventDefault(); setActive(i => (i + items.length - 1) % items.length); return true; }
    // Tab accepts, as in VS Code with acceptSuggestionOnEnter off; Enter stays a newline (the
    // only one an iPhone keyboard has), and closes the list.
    if (event.key === "Tab") { event.preventDefault(); accept(items[Math.min(active, items.length - 1)]); return true; }
    if (event.key === "Enter") setDismissed(true);
    else if (event.key === "Escape") { event.preventDefault(); setDismissed(true); return true; }
    return false;
  }

  useEffect(() => {
    if (reveal) select({ span: { start: reveal.start, end: reveal.end } } as DslDiagnostic);
  }, [reveal?.nonce]);

  function select(diagnostic: DslDiagnostic) {
    const start = utf16Index(value, diagnostic.span.start);
    const end = utf16Index(value, Math.max(diagnostic.span.end, diagnostic.span.start));
    area.current?.select(start, end);
  }

  return <div className="dsl-editor">
    <CodeEditor
      ref={area}
      label={label}
      value={value}
      readOnly={readOnly}
      rows={Math.max(rows, value.split("\n").length + 1)}
      invalid={diagnostics.length > 0}
      listId={listId}
      keywords={keywords}
      onChange={text => { setDismissed(false); setActive(0); onChange(text); }}
      onCaret={position => { setCaret(position); onCursor?.(position); }}
      onKey={keyDown}
      onBlur={() => window.setTimeout(() => setCaret(undefined), 150)}
    />
    {call && <SignatureHint call={call} />}
    {suggestion.items.length > 0 && <ul id={listId} ref={listBox} role="listbox" aria-label="補完の候補" className={nearCaret ? "dsl-completions dsl-completions-near" : "dsl-completions"} style={nearCaret}>
      {suggestion.items.map((item, index) => <li
        key={`${item.label}\0${item.insert}`}
        role="option"
        aria-selected={index === active}
        ref={el => { if (index === active) el?.scrollIntoView?.({ block: "nearest" }); }}
        onMouseDown={event => { event.preventDefault(); accept(item); }}
      ><code>{item.label}</code> <small>{item.detail}</small></li>)}
    </ul>}
    {diagnostics.length > 0 && <ul className="dsl-diagnostics" aria-label={label === "計算式と使うデータ" ? "計算式の診断" : `${label}の診断`}>
      {diagnostics.map((d, index) => {
        const at = lineColumn(value, d.span.start);
        const excerpt = Array.from(value).slice(d.span.start, d.span.end).join("");
        return <li key={`${d.code}:${d.span.start}:${index}`}>
          <button type="button" className="link" onClick={() => select(d)}>{at.line}行{at.column}列</button>
          {" "}{d.message}{excerpt && <> <code>{excerpt.length > 40 ? `${excerpt.slice(0, 40)}…` : excerpt}</code></>} <small>{d.code}</small>
        </li>;
      })}
    </ul>}
  </div>;
}

/**
 * A function example as the Strategy screen writes it: the price data imported as `s`
 * (`import primary jquants.equity.daily as s`) and the sector as `sec`. The examples are
 * written for the 分析指標 screen (`c` and `s`).
 */
export function strategyExample(example: string): string {
  return example.replace(/\bs\b(?!\.)/g, "sec").replace(/\bc\./g, "s.");
}

const STRATEGY_ALIASES: Record<string, string> = { equity_bar: "s", sector33: "sec", usdjpy: "fx" };

/**
 * How a saved Feature is written as a call: its inputs by the caller's aliases (the
 * Strategy screen's names in `strategy` mode, the Feature's own otherwise), then its
 * parameters by name. `version` writes `name@N`; left out, the call reads the latest shown version.
 */
export function callExample(
  name: string,
  inputs: { alias: string; interface_id: string }[],
  parameters: Parameter[],
  mode: "feature" | "strategy",
  version?: number,
): string {
  const aliases = inputs.map(i => mode === "strategy" ? STRATEGY_ALIASES[i.interface_id] ?? i.alias : i.alias);
  const params = parameters.map(p => `${p.name}=${p.default}`);
  return `${name}${version === undefined ? "" : `@${version}`}(${[...aliases, ...params].join(", ")})`;
}

/** Whether a Feature name can be written as a call (a plain identifier). */
export function isCallName(name: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name);
}

/** Matches features.css: below this width the workbench is one column and Help follows the editor. */
const ONE_COLUMN = "(max-width: 900px)";

/** Help for the function at the cursor, then every input field and function. */

export function FeatureHelp({ help, focus, onInsert, onSnippet, mode = "feature" }: {
  help: Help | undefined;
  focus?: string;
  onInsert?: (text: string) => void;
  /** Writes a snippet of chart lines into the script (the Strategy's Help only). */
  onSnippet?: (id: SnippetId) => void;
  /** The declaration syntax shown: `input` (分析指標) or `import` (Strategy). */
  mode?: "feature" | "strategy";
}) {
  const [query, setQuery] = useState("");
  // Where Help sits below the editor (one column), it starts closed so the Preview is not pushed far down.
  const [listsOpen] = useState(() => !window.matchMedia?.(ONE_COLUMN).matches);
  if (!help) return <aside className="feature-help" aria-label="関数とデータのHelp"><p role="status">Helpを読み込んでいます…</p></aside>;
  const focused = help.functions.find(f => f.name === focus);
  const q = query.trim().toLowerCase();
  const functions = help.functions.filter(f => !q || f.name.includes(q) || f.summary.includes(query.trim()));
  const example = (text: string) => mode === "strategy" ? strategyExample(text) : text;
  const signature = (f: Help["functions"][number]) => `${f.name}(${f.params.map(p => p.default === null ? p.name : `${p.name}=${p.default}`).join(", ")})`;
  return <aside className="feature-help" aria-label="関数とデータのHelp">
    <h3>DigScript の Help</h3>
    {focused && <section className="feature-help-focus" aria-label="カーソル位置の関数">
      <code>{signature(focused)}</code><p>{focused.summary}</p><p className="muted">例: <code>{example(focused.example)}</code></p>
    </section>}
    {mode === "strategy" && <details open={listsOpen}>
      <summary>最短の例（3行）</summary>
      <HighlightedCode className="feature-source" text={SAMPLE_STRATEGY.script.trimEnd()} />
      <ul>
        <li>1行目 <code>import … as s</code>: 使う日足のデータに <code>s</code> という名前を付けます。</li>
        <li>2行目 <code>entry(…)</code>: 式が真になった日の判断で買う候補にします（約定は次の観測市場日の始値）。</li>
        <li>3行目 <code>exit(…)</code>: 式が真になった日の判断で、保有を全部売ります。</li>
      </ul>
      <p className="muted"><Link href="/strategies/new/sample">この例を開いて試算する</Link></p>
    </details>}
    {mode === "strategy" && <details open={listsOpen}>
      <summary>グラフ（chart）と変数の属性</summary>
      <p>銘柄別の確認のグラフに、式の線を描けます。売買の判断には使わず、日バッチも読みません。位置引数が線（変数を介さず式をそのまま書けます）、書かなければ株価に重ねます（価格の式だけ）。</p>
      <ul>
        <li><code>chart(ema_fast, ema_slow)</code> 株価に重ねる線。</li>
        <li><code>chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)</code> 別の段（1文が1つのグラフ）。<code>bars</code> 棒・<code>hline</code> 基準線・<code>axis = log</code> 対数軸・<code>ymin</code>/<code>ymax</code> 軸の範囲。</li>
        <li><code>chart(s.close &gt; ma_200, mark = filled)</code> 真偽の式は、真の日を帯（既定）か印で描きます。<code>mark = filled</code> 塗り・<code>hollow</code> 白抜き、<code>band = true</code> 帯。印が同じ日に重なると上に積みます。不明の日は何も描かず（別段では灰色）、偽とは区別します。数の式とは1文に混ぜられず、<code>pane = true</code> なら別段の3状態の行になります。</li>
        <li><code>chart(hindsight_is_min(s.adj_close, 5), mark = filled)</code> 後知恵の関数（各日の前後k日の窓を読む）。<code>hindsight_min</code>・<code>hindsight_max</code>（窓の最安・最高）と <code>hindsight_is_min</code>・<code>hindsight_is_max</code>（その日が窓の最安・最高か）を、<code>chart</code> の式の<strong>最も外側</strong>にだけ書けます（<code>(式, k)</code>、k は1〜250の整数）。判断日より後の値を読むので、グラフでは「（後知恵）」と点線で区別し、Entry・Exitなど売買の式には書けません（<code>DSL_HINDSIGHT_NOT_ALLOWED</code>）。データの端で窓が足りない日は描きません。</li>
        <li>変数の直前の行に <code>@label "短期EMA"</code>（凡例名、1〜40文字）、<code>@color "purple"</code>（名前か <code>#rrggbb</code>。名前は {COLOR_NAMES.join("・")}）、<code>@comment "説明"</code>。chart の引数が変数名だけのときに、凡例名と色が効きます。</li>
        <li>数の <code>$名前: 数</code> の直前の行に <code>@range 5..50</code>（小さい数..大きい数）で、その数を探すときの範囲を書けます。<code>@comment</code> と並べられ、どちらが先でもかまいません。意味には入らず、書いても試算の結果は変わりません。Strategy の詳細の数の横に範囲が出ます。</li>
      </ul>
      {onSnippet && <>
        <p className="muted">スニペットを挿入すると、変数が entry の上に、chart が末尾に入ります（同じ名前の変数があるときは、名前の末尾に _2 を付けます）。エディタの行頭で <code>macd</code>・<code>rsi</code>・<code>bollinger</code>・<code>ma</code> と打っても選べます。</p>
        <ul className="feature-help-snippets">
          {SNIPPETS.map(s => <li key={s.id}>
            <strong>{s.label}</strong> {s.detail}{" "}
            <button type="button" className="link" onClick={() => onSnippet(s.id)} aria-label={`${s.label}のスニペットを挿入`}>挿入</button>
            <HighlightedCode className="feature-source" text={snippetText(s)} />
          </li>)}
        </ul>
      </>}
    </details>}
    {mode === "strategy" && <details open={listsOpen}>
      <summary>宣言と保有の書き方</summary>
      <ul>
        <li><code>$p:14</code> parameter。式の中で <code>$p</code> と書く。宣言は全ての式で共通。</li>
        <li><code>import primary jquants.equity.daily as s</code> 使うデータ。</li>
        <li><code>snapshot stop = s.low</code> 買った日の判断時点の値を保有中ずっと残す。exit_held・exit1〜exit4から <code>position.snap.stop</code> で読む。</li>
        <li><code>track floor = max(rolling_min(s.low, 10)) when position.close_high_since_entry &gt; position.snap.line</code> 保有中に毎日、条件が真の日だけ最大（<code>min</code> なら最小）を残す。<code>position.track.floor</code> で読む。更新前はunknownなので <code>is_known(position.track.floor) &amp; …</code> と書く。</li>
        <li>exit_held・exit1〜exit4が読める保有の状態: <code>position.entry_price</code>（平均約定価格・slippage込み）・<code>first_entry_price</code>・<code>high_since_entry</code>・<code>low_since_entry</code>・<code>bars_held</code>・<code>lots</code>・<code>stage</code>。例: 損切り <code>s.close &lt;= position.entry_price * 0.95</code></li>
        <li>exit1: 成立した日（Exitが成立していない日）に保有単元の一部（既定は半分。「exit1で売る割合」で変える。単元に切り捨て）を翌日の始値で売る。1つの保有につき1回、売る単元が1以上のときだけ（半分なら2単元以上、30%なら4単元以上）。</li>
        <li><code>exit2</code>〜<code>exit4</code>: 2〜4段目の一部売り。前の段を書いたときだけ書ける（<code>exit3</code> は <code>exit2</code> の後）。前の段を売った後で成立すると、<code>ratio</code>（最初の買いの単元数の割合。省略は半分）だけ売る。1日に売る段は1つ。<code>position.stage</code> は売った段の数。</li>
        <li><code>exit_held</code> は保有銘柄だけで計算し、保有していない銘柄の購入は止めない。<code>exit</code> は市場の条件で、保有を読めず、保有していない銘柄でも判断するので、買う日に成り立てば買わない。</li>
        <li>保有上限（試算・運用・練習の条件。Strategyには書きません）: 数を入れると、空いている枠の数だけスコアの高い順に新しい銘柄を買い、判断日の現金を等分する（余りは順位順に1単元ずつ追加）。1単元の金額は判断日の終値のストップ高の値段で数える。等分した額で1単元を買えない銘柄は飛ばし、次の銘柄に枠を回す。保有中の銘柄には買い増ししない。その日にExitで全数量を売る銘柄の枠は空きに数える（売った代金は翌日の判断から使う）。空欄（上限なし）なら、購入順に判断日の現金で買える最大の単元を買う。</li>
      </ul>
    </details>}
    <details open={listsOpen}>
      <summary>使えるデータ</summary>
      {help.interfaces.map(i => <div key={i.interface_id}>
        {mode === "strategy"
          ? <p><code>import [primary] {i.asset_id} as 名前</code> {i.label}<br /><small>例: <code>import {i.interface_id === "equity_bar" ? "primary " : ""}{i.asset_id} as {STRATEGY_ALIASES[i.interface_id] ?? "x"}</code>{i.interface_id === "equity_bar" && <> → <code>s.close</code></>}</small></p>
          : <p><code>input [primary] 名前: {i.interface_id}</code> {i.label}</p>}
        <ul>{i.fields.map(f => <li key={f.name}><code>.{f.name}</code> {f.label} <small>{f.unit}</small></li>)}</ul>
      </div>)}
    </details>
    <details open={listsOpen}>
      <summary>保存した分析指標（{help.features.length}）</summary>
      <p className="muted">式の中で名前を書いて呼べます。入力は呼ぶ側の名前で順に、parameter は <code>名前=値</code> で渡します（省略すると保存した値）。版を省略すると最新の版、<code>名前@2(…)</code> で版を指定できます。呼び出しは実行前に分析指標の式へ展開され、手で書いた式と同じ計算になります。</p>
      {help.features.length === 0 && <p className="muted">保存した分析指標はまだありません。</p>}
      <ul className="feature-help-functions">
        {help.features.map(f => <li key={f.feature_id}>
          <code>{callExample(f.name, f.inputs, f.parameters, mode)}</code> {f.description}
          <br /><small>最新は版{f.version}{f.output ? ` · ${f.output.type_label}` : ""}</small>
          {onInsert && <> <button type="button" className="link" onClick={() => onInsert(`${f.name}(`)} aria-label={`${f.name} を挿入`}>挿入</button></>}
        </li>)}
      </ul>
    </details>
    <details open={listsOpen}>
      <summary>関数（{help.functions.length}）</summary>
      <label>関数を探す<input type="search" value={query} onChange={e => setQuery(e.target.value)} /></label>
      <ul className="feature-help-functions">
        {functions.map(f => <li key={f.name}>
          <code>{signature(f)}</code> {f.summary}
          <br /><small>例: <code>{example(f.example)}</code></small>
          {onInsert && <> <button type="button" className="link" onClick={() => onInsert(`${f.name}(`)} aria-label={`${f.name} を挿入`}>挿入</button></>}
        </li>)}
      </ul>
    </details>
  </aside>;
}

/** The saved Features a formula calls and the expression each call stands for (what runs). */
export function ExpandedCalls({ calls, label = "呼び出した分析指標" }: { calls: FeatureCall[]; label?: string }) {
  if (calls.length === 0) return null;
  return <details className="feature-calls" aria-label={label}>
    <summary>{label}（{calls.length}件）の展開後の式を見る</summary>
    <ul>
      {calls.map((c, i) => <li key={`${c.span.start}-${i}`}>
        <code>{c.name}@{c.version}</code>
        <HighlightedCode className="feature-source" text={c.expanded} />
      </li>)}
    </ul>
  </details>;
}
