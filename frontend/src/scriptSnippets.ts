/**
 * Snippets of a Strategy script's `chart(…)` statements (strategy.md 2.2): a few variable lines and
 * the chart lines that draw them. They are written into the script as the person would have typed
 * them: the variables above `entry(`, the charts at the end. The text is a script's, not a
 * definition: nothing here is read by the daily batch (chart statements are outside the definition).
 */
import { t } from "./i18n";

export type SnippetId = "macd" | "rsi" | "bollinger" | "ma";

export type Snippet = {
  id: SnippetId;
  /** The word that finds it in the completion list. */
  word: string;
  readonly label: string;
  readonly detail: string;
  /**
   * The numbers the snippet's lines read (`$name:value`, as a person writes a parameter), written above its variables with the
   * `@comment` that says what each is. The periods are parameters, not numbers inside the lines, so that changing one is one edit and
   * nothing the screen writes (a `@label`, a name) states a number that may no longer be the one in use.
   */
  parameters?: { name: string; value: number; readonly comment: string }[];
  /** Variables in order: `name = body`, with the attribute lines (`@label "…"`) written above it. */
  variables: { name: string; body: string; readonly attributes?: string[] }[];
  charts: string[];
};

export const SNIPPETS: Snippet[] = [
  {
    id: "macd",
    word: "macd",
    get label() { return t("snip.macd.label"); },
    get detail() { return t("snip.macd.detail"); },
    parameters: [
      { name: "macd_fast_bars", value: 12, get comment() { return t("snip.macd.pFast"); } },
      { name: "macd_slow_bars", value: 26, get comment() { return t("snip.macd.pSlow"); } },
      { name: "macd_signal_bars", value: 9, get comment() { return t("snip.macd.pSignal"); } },
    ],
    variables: [
      { name: "ema_fast", body: "ema(s.adj_close, $macd_fast_bars, start=first)" },
      { name: "ema_slow", body: "ema(s.adj_close, $macd_slow_bars, start=first)" },
      { name: "macd_line", body: "ema_fast - ema_slow" },
      { name: "macd_signal", body: "ema(macd_line, $macd_signal_bars, start=first)" },
      { name: "macd_hist", body: "macd_line - macd_signal" },
    ],
    charts: [
      "chart(ema_fast, ema_slow)",
      "chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)",
    ],
  },
  {
    id: "rsi",
    word: "rsi",
    get label() { return t("snip.rsi.label"); },
    get detail() { return t("snip.rsi.detail"); },
    parameters: [{ name: "rsi_bars", value: 14, get comment() { return t("snip.rsi.p"); } }],
    variables: [
      { name: "rsi_change", body: "difference(s.adj_close, 1)" },
      { name: "rsi_up", body: "wilder_mean(max(rsi_change, 0), $rsi_bars, start=first)" },
      { name: "rsi_down", body: "wilder_mean(max(0 - rsi_change, 0), $rsi_bars, start=first)" },
      { name: "rsi_value", body: "100 * rsi_up / (rsi_up + rsi_down)", attributes: ['@label "RSI"'] },
    ],
    charts: ["chart(rsi_value, hline = 50, ymin = 0, ymax = 100, pane = true)"],
  },
  {
    id: "bollinger",
    word: "bollinger",
    get label() { return t("snip.bb.label"); },
    get detail() { return t("snip.bb.detail"); },
    parameters: [
      { name: "bb_bars", value: 20, get comment() { return t("snip.bb.pBars"); } },
      { name: "bb_sigma", value: 2, get comment() { return t("snip.bb.pSigma"); } },
    ],
    variables: [
      { name: "bb_mid", body: "rolling_mean(s.adj_close, $bb_bars)", get attributes() { return [`@label "${t("snip.bb.mid")}"`]; } },
      { name: "bb_width", body: "$bb_sigma * rolling_std(s.adj_close, $bb_bars)" },
      { name: "bb_upper", body: "bb_mid + bb_width", get attributes() { return [`@label "${t("snip.bb.upper")}"`]; } },
      { name: "bb_lower", body: "bb_mid - bb_width", get attributes() { return [`@label "${t("snip.bb.lower")}"`]; } },
    ],
    charts: ["chart(bb_mid, bb_upper, bb_lower)"],
  },
  {
    id: "ma",
    word: "ma",
    get label() { return t("snip.ma.label"); },
    get detail() { return t("snip.ma.detail"); },
    parameters: [
      { name: "ma_short_bars", value: 25, get comment() { return t("snip.ma.pShort"); } },
      { name: "ma_mid_bars", value: 75, get comment() { return t("snip.ma.pMid"); } },
      { name: "ma_long_bars", value: 200, get comment() { return t("snip.ma.pLong"); } },
    ],
    variables: [
      { name: "ma_short", body: "rolling_mean(s.adj_close, $ma_short_bars)", get attributes() { return [`@label "${t("snip.ma.short")}"`]; } },
      { name: "ma_mid", body: "rolling_mean(s.adj_close, $ma_mid_bars)", get attributes() { return [`@label "${t("snip.ma.mid")}"`]; } },
      { name: "ma_long", body: "rolling_mean(s.adj_close, $ma_long_bars)", get attributes() { return [`@label "${t("snip.ma.long")}"`]; } },
    ],
    charts: ["chart(ma_short, ma_mid, ma_long)"],
  },
];

export const snippetOf = (id: SnippetId) => SNIPPETS.find(s => s.id === id)!;

/** The parameters' lines of a snippet: each `@comment` above its `$name:value`. */
const parameterLines = (snippet: Snippet) => (snippet.parameters ?? []).flatMap(p => [`@comment "${p.comment}"`, `$${p.name}:${p.value}`]);

/** The script's text of a snippet, as it is in the Help (the alias is `s`). */
export function snippetText(snippet: Snippet): string {
  return [...parameterLines(snippet), ...snippet.variables.flatMap(v => [...(v.attributes ?? []), `${v.name} = ${v.body}`]), "", ...snippet.charts].join("\n");
}

/** Words a variable cannot be (strategy.md 2.2) besides the names the script declares. */
const RESERVED = ["entry", "exit", "exit_held", "exit1", "exit2", "exit3", "exit4", "select", "universe", "chart", "bars", "pane", "axis", "hline", "mark", "band", "ymin", "ymax", "score", "threshold", "signal", "ratio", "position", "first", "import", "primary", "snapshot", "track"];

/** The names a script has taken: variables, import aliases, snapshots, tracks and parameters, and the reserved words. */
export function takenNames(script: string): Set<string> {
  const names = new Set(RESERVED);
  for (const line of script.split("\n")) {
    const variable = /^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=(?!=)/.exec(line);
    if (variable) names.add(variable[1]);
    const alias = /^\s*import\s+(?:primary\s+)?\S+\s+as\s+([A-Za-z_][A-Za-z0-9_]*)/.exec(line);
    if (alias) names.add(alias[1]);
    const declared = /^\s*(?:snapshot|track)\s+([A-Za-z_][A-Za-z0-9_]*)/.exec(line);
    if (declared) names.add(declared[1]);
    const parameter = /^\s*\$([A-Za-z_][A-Za-z0-9_]*)\s*:/.exec(line);
    if (parameter) names.add(parameter[1]);
  }
  return names;
}

/** The alias of the `primary` import (the one the chart lines read), or the first import's; `s` when there is none. */
export function primaryAlias(script: string): string {
  const imports = [...script.matchAll(/^\s*import\s+(primary\s+)?\S+\s+as\s+([A-Za-z_][A-Za-z0-9_]*)/gm)];
  return (imports.find(m => m[1]) ?? imports[0])?.[2] ?? "s";
}

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export type Inserted = {
  script: string;
  /** Where the snippet starts (the first inserted line), for the caret. */
  at: number;
  /** The suffix the variables took (`_2`) because a name was already taken; null when none was. */
  suffix: string | null;
};

/**
 * Writes the snippet into the script: its variables above the first `entry(` (above the `#` comment lines
 * that sit right over it), its chart lines at the end. A variable whose name is already taken makes the
 * snippet's variables all take the same suffix (`_2`, `_3`, …) so that nothing collides and the lines still
 * read as one set. The data is read through the script's own alias (`s` in the snippet).
 */
export function insertSnippet(script: string, snippet: Snippet): Inserted {
  const taken = takenNames(script);
  const params = (snippet.parameters ?? []).map(p => p.name);
  const own = [...snippet.variables.map(v => v.name), ...params];
  let suffix: string | null = null;
  if (own.some(n => taken.has(n))) {
    for (let k = 2; ; k++) {
      if (own.every(n => !taken.has(`${n}_${k}`))) { suffix = `_${k}`; break; }
    }
  }
  const alias = primaryAlias(script);
  const rewrite = (text: string) => {
    let out = alias === "s" ? text : text.replace(/(?<![A-Za-z0-9_.])s\./g, `${alias}.`);
    if (suffix) {
      for (const n of own) out = out.replace(new RegExp(`(?<![A-Za-z0-9_.$@"])${escape(n)}(?![A-Za-z0-9_])`, "g"), `${n}${suffix}`);
      for (const n of params) out = out.replace(new RegExp(`\\$${escape(n)}(?![A-Za-z0-9_])`, "g"), `$${n}${suffix}`);
    }
    return out;
  };
  const variableLines = [...parameterLines(snippet).map(rewrite), ...snippet.variables.flatMap(v => [...(v.attributes ?? []), rewrite(`${v.name} = ${v.body}`)])];
  const chartLines = snippet.charts.map(rewrite);

  const lines = script.split("\n");
  let entry = lines.findIndex(l => /^\s*entry\s*\(/.test(l));
  let before: string[];
  let after: string[];
  if (entry >= 0) {
    // The `#` lines right over `entry(` are its own comment: the variables go above them.
    while (entry > 0 && lines[entry - 1].trim().startsWith("#")) entry--;
    before = lines.slice(0, entry);
    after = lines.slice(entry);
  } else {
    before = lines;
    after = [];
  }
  while (before.length > 0 && before[before.length - 1].trim() === "") before.pop();
  const head = before.length > 0 ? [...before, ""] : [];
  const withVariables = [...head, ...variableLines, ...(after.length > 0 ? ["", ...after] : [])];
  const at = withVariables.slice(0, head.length).join("\n").length + (head.length > 0 ? 1 : 0);
  // The charts follow the last statement; a chart already at the end keeps them together.
  while (withVariables.length > 0 && withVariables[withVariables.length - 1].trim() === "") withVariables.pop();
  const last = withVariables[withVariables.length - 1] ?? "";
  const joined = [...withVariables, ...(last.startsWith("chart(") ? [] : [""]), ...chartLines].join("\n") + "\n";
  return { script: joined, at, suffix };
}

/** What the screen says after an insertion. */
export function snippetNote(snippet: Snippet, inserted: Inserted): string {
  return `${t("snip.note", { label: snippet.label })}${inserted.suffix ? t("snip.noteSuffix", { suffix: inserted.suffix }) : ""}`;
}
