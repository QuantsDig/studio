/**
 * Syntax colouring of a script: which stretches of a line are a comment, a string, an `@` attribute,
 * a `$parameter`, a keyword, a number or a function called (a name before `(`). Reading only, line by line, with no meaning: the backend's analysis
 * decides what a script means (an unknown word is simply not coloured).
 */

export type HighlightClass = "dsl-tok-comment" | "dsl-tok-string" | "dsl-tok-annotation" | "dsl-tok-param" | "dsl-tok-keyword"
  | "dsl-tok-number" | "dsl-tok-function" | "dsl-tok-key" | "dsl-tok-literal";
export type Token = { from: number; to: number; cls: HighlightClass };

/** Where a `#` comment starts in `line` (not inside a string), or -1. */
function commentAt(line: string): number {
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    if (line[i] === "\"") quoted = !quoted;
    else if (!quoted && line[i] === "#") return i;
  }
  return -1;
}

/** The words coloured as keywords when the backend's help has not arrived yet. */
export const FALLBACK_KEYWORDS: readonly string[] = ["import", "input", "as", "primary", "snapshot", "track", "when", "first", "true", "false", "entry", "exit", "exit_held", "chart"];

const WORD = /"[^"]*"?|[$@]?[A-Za-z_][A-Za-z0-9_]*|\d+(?:\.\d+)?/g;

/** The tokens of one line, as offsets (UTF-16) into `line`. */
export function highlightLine(line: string, keywords: ReadonlySet<string>): Token[] {
  const out: Token[] = [];
  const hash = commentAt(line);
  const code = hash < 0 ? line : line.slice(0, hash);
  const attributeLine = /^\s*@/.test(code);
  WORD.lastIndex = 0;
  for (let match = WORD.exec(code); match; match = WORD.exec(code)) {
    const text = match[0];
    const from = match.index;
    const to = from + text.length;
    if (text.startsWith("\"")) out.push({ from, to, cls: "dsl-tok-string" });
    else if (text.startsWith("$")) out.push({ from, to, cls: "dsl-tok-param" });
    // An attribute name only at the start of a line (`@comment "…"`), as the language has it.
    else if (text.startsWith("@")) { if (attributeLine && /^\s*$/.test(code.slice(0, from))) out.push({ from, to, cls: "dsl-tok-annotation" }); }
    // A field after a dot (`s.close`) is the data's, not a keyword.
    else if (keywords.has(text) && code[from - 1] !== ".") out.push({ from, to, cls: "dsl-tok-keyword" });
    else if (/^\d/.test(text)) out.push({ from, to, cls: "dsl-tok-number" });
    // A name called (`rolling_mean(`), not a field after a dot.
    else if (code[from - 1] !== "." && /^\s*\(/.test(code.slice(to))) out.push({ from, to, cls: "dsl-tok-function" });
  }
  if (hash >= 0) out.push({ from: hash, to: line.length, cls: "dsl-tok-comment" });
  return out;
}

const JSON_TOKEN = /"(?:[^"\\]|\\.)*"?(\s*:)?|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|\b(?:true|false|null)\b/g;

/** The tokens of one line of JSON (a query, a tool's input): keys, strings, numbers and true・false・null. */
export function highlightJsonLine(line: string): Token[] {
  const out: Token[] = [];
  JSON_TOKEN.lastIndex = 0;
  for (let match = JSON_TOKEN.exec(line); match; match = JSON_TOKEN.exec(line)) {
    const text = match[0], from = match.index;
    if (text.startsWith("\"")) {
      const key = match[1] !== undefined;
      out.push({ from, to: from + text.length - (key ? match[1].length : 0), cls: key ? "dsl-tok-key" : "dsl-tok-string" });
    } else out.push({ from, to: from + text.length, cls: /^[tfn]/.test(text) ? "dsl-tok-literal" : "dsl-tok-number" });
  }
  return out;
}
