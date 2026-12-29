import { useState } from "react";
import { t, useLang } from "./i18n";
import { tn } from "./i18n/nodes";
import { commentStart } from "./scriptText";

/** The market divisions a Strategy's universe can be restricted to (dsl.md §5 `market_in`): the codes of `classification`'s `market_code`. */
export const MARKETS: { code: number; readonly label: string }[] = [
  { code: 111, get label() { return t("smk.prime"); } },
  { code: 112, get label() { return t("smk.standard"); } },
  { code: 113, get label() { return t("smk.growth"); } },
];

/** `import primary <asset> as <alias>` and nothing after the alias (the population is the `universe(…)` line's, dsl.md §5). */
const PRIMARY_IMPORT = /^\s*import\s+primary\b/;
const PRIMARY_READABLE = /^\s*import\s+primary\s+[A-Za-z0-9_.]+\s+as\s+[A-Za-z_][A-Za-z0-9_]*\s*$/;
const UNIVERSE_CALL = /^\s*universe\s*\(/;
const UNIVERSE_LINE = /^(\s*)universe\s*\((.*)\)\s*$/;
const MARKET_IN = /^market_in\(\s*([0-9\s,]*)\)$/;
const PRICE_TERM = /^price_(min|max)\(\s*([0-9.]+)\s*\)$/;

type Universe = { line: number; indent: string; terms: string[]; rest: string };
type Located = { importLine: number; universe: Universe | undefined };

/** The comma-separated terms of a `universe(…)` call's arguments (a comma inside a term's parentheses belongs to the term). */
function splitTerms(inner: string): string[] {
  const terms: string[] = [];
  let depth = 0;
  let from = 0;
  for (let i = 0; i <= inner.length; i++) {
    const c = inner[i];
    if (c === "(") depth++;
    else if (c === ")") depth--;
    else if ((c === "," && depth === 0) || i === inner.length) { terms.push(inner.slice(from, i).trim()); from = i + 1; }
  }
  return terms.filter(t => t !== "");
}

/**
 * The script's primary import line and its one-line `universe(…)` call, as written; undefined when there is no primary import, the
 * import has anything after its alias, or the call is on several lines or written twice (a form the boxes cannot read).
 */
function locate(lines: string[]): Located | undefined {
  let importLine = -1;
  let universe: Universe | undefined;
  for (let i = 0; i < lines.length; i++) {
    const at = commentStart(lines[i]);
    const code = at < 0 ? lines[i] : lines[i].slice(0, at);
    if (PRIMARY_IMPORT.test(code)) {
      if (importLine >= 0 || !PRIMARY_READABLE.test(code)) return undefined;
      importLine = i;
    } else if (UNIVERSE_CALL.test(code)) {
      const match = UNIVERSE_LINE.exec(code);
      if (universe || !match) return undefined;
      universe = { line: i, indent: match[1], terms: splitTerms(match[2]), rest: at < 0 ? "" : lines[i].slice(at) };
    }
  }
  return importLine < 0 ? undefined : { importLine, universe };
}

/** The script with the `universe(…)` call's terms replaced by `terms`: the call goes when none is left (a comment on its line stays), and is added after the primary import when there was none. */
function withTerms(lines: string[], found: Located, terms: string[]): string {
  const at = found.universe;
  if (at) {
    const comment = at.rest ? `${at.indent}${at.rest}` : "";
    const text = terms.length === 0 ? comment : `${at.indent}universe(${terms.join(", ")})${at.rest ? `  ${at.rest}` : ""}`;
    if (text === "") lines.splice(at.line, 1);
    else lines[at.line] = text;
  } else if (terms.length > 0) {
    lines.splice(found.importLine + 1, 0, `universe(${terms.join(", ")})`);
  }
  return lines.join("\n");
}

/** The `price_min`/`price_max` terms of the script's `universe(…)` as a band (`500..5000`, `..5000`, `500..`), as written; null when it has none. */
export function readPriceBand(script: string): string | null {
  const terms = locate(script.split("\n"))?.universe?.terms ?? [];
  let lo = "";
  let hi = "";
  for (const term of terms) {
    const m = PRICE_TERM.exec(term);
    if (m) (m[1] === "min" ? (lo = m[2]) : (hi = m[2]));
  }
  return lo === "" && hi === "" ? null : `${lo}..${hi}`;
}

/**
 * The market codes the script's `universe(…)` restricts to with `market_in(…)`: all three without one (the same universe as all
 * three written out). `null` when the script has no primary import this can read, or the term is not a list of the three codes.
 */
export function readMarkets(script: string): number[] | null {
  const found = locate(script.split("\n"));
  if (!found) return null;
  const term = found.universe?.terms.find(t => t.startsWith("market_in"));
  if (term === undefined) return MARKETS.map(m => m.code);
  const match = MARKET_IN.exec(term);
  if (!match) return null;
  const codes = match[1].split(",").map(c => c.trim());
  if (codes.some(c => !/^11[123]$/.test(c))) return null;
  return MARKETS.map(m => m.code).filter(code => codes.includes(String(code)));
}

/**
 * The script with its `universe(…)` restricted to `codes` by `market_in(…)` (ascending, no repeats): all three, or none, writes no
 * term, as the language reads them the same. The other terms and a comment stay; the call is added after the primary import (and goes
 * when it is left empty). The script is returned as it was when it has no primary import this can read.
 */
export function writeMarkets(script: string, codes: number[]): string {
  const lines = script.split("\n");
  const found = locate(lines);
  if (!found) return script;
  const chosen = MARKETS.map(m => m.code).filter(code => codes.includes(code));
  const term = chosen.length === 0 || chosen.length === MARKETS.length ? null : `market_in(${chosen.join(",")})`;
  const rest = (found.universe?.terms ?? []).filter(t => !t.startsWith("market_in"));
  return withTerms(lines, found, term === null ? rest : [term, ...rest]);
}

/**
 * The checkboxes of the markets the universe is restricted to. They read and rewrite the script's `universe(…)` line, so the
 * script stays the only place the definition is kept. The last box cannot be unchecked: no market at all is refused.
 */
export function ScriptMarkets({ script, onChange }: { script: string; onChange: (script: string) => void }) {
  useLang();
  const chosen = readMarkets(script);
  const restricted = chosen !== null && chosen.length < MARKETS.length;
  return <fieldset className="strategy-markets" aria-label={t("smk.legend")}>
    <legend>{t("smk.legend")}</legend>
    {MARKETS.map(m => {
      const on = chosen?.includes(m.code) ?? false;
      return <label key={m.code}>
        <input type="checkbox" checked={on} disabled={chosen === null || (on && chosen.length === 1)}
          onChange={() => chosen && onChange(writeMarkets(script, on ? chosen.filter(c => c !== m.code) : [...chosen, m.code]))} />
        {t("smk.label", { name: m.label, code: m.code })}
      </label>;
    })}
    {chosen === null
      ? <small className="muted">{t("smk.unreadable")}</small>
      : <details className="strategy-field-note">
        <summary>{t("setup.note")}</summary>
        {restricted
          ? <small className="muted">{tn("smk.restricted", { code: <code>universe(market_in({chosen.join(",")}))</code> })}</small>
          : <small className="muted">{t("smk.all")}</small>}
      </details>}
  </fieldset>;
}

/**
 * The script with its `universe(…)`'s `price_min`/`price_max` terms set to `band` (`500..5000`, `..5000`, `500..`), or without them for
 * null. The other terms and a comment on the line stay as written. The script is returned as it was when it has no primary import
 * this can read.
 */
export function writePriceBand(script: string, band: string | null): string {
  const lines = script.split("\n");
  const found = locate(lines);
  if (!found) return script;
  const rest = (found.universe?.terms ?? []).filter(t => !PRICE_TERM.test(t));
  const m = band === null ? null : /^([0-9.]*)\.\.([0-9.]*)$/.exec(band);
  const prices = m ? [m[1] !== "" ? `price_min(${m[1]})` : "", m[2] !== "" ? `price_max(${m[2]})` : ""].filter(t => t !== "") : [];
  return withTerms(lines, found, [...rest, ...prices]);
}

const NUMBER = /^(?:\d+(?:\.\d+)?|\.\d+)$/;
const splitBand = (band: string | null): [string, string] => {
  const m = band === null ? null : /^([0-9.]*?)\.\.([0-9.]*)$/.exec(band);
  return m ? [m[1], m[2]] : ["", ""];
};

/** What is wrong with the typed band (dsl.md §5: numbers above 0, the lower not above the upper), or null. */
export function priceBandProblem(lo: string, hi: string): string | null {
  const bad = (t: string) => t !== "" && (!NUMBER.test(t) || !(Number(t) > 0) || !Number.isFinite(Number(t)));
  if (bad(lo)) return t("smk.problem.low");
  if (bad(hi)) return t("smk.problem.high");
  if (lo !== "" && hi !== "" && Number(lo) > Number(hi)) return t("smk.problem.order");
  return null;
}

/**
 * The price band of the universe (dsl.md §5 `price_min(500), price_max(5000)`): the unadjusted close of the decision day between the two
 * numbers, ends included, one end alone allowed. It reads and rewrites the script's `universe(…)` line, as the market boxes
 * do. A band that is not valid is shown with its reason and not written, so the script keeps its last valid band.
 */
export function ScriptPriceBand({ script, onChange }: { script: string; onChange: (script: string) => void }) {
  useLang();
  const band = readPriceBand(script);
  const readable = locate(script.split("\n")) !== undefined;
  const [text, setText] = useState<[string, string]>(() => splitBand(band));
  const [seen, setSeen] = useState(band);
  // A band that came from outside (a version loaded, the script typed by hand) replaces the boxes' text.
  if (band !== seen) { setSeen(band); setText(splitBand(band)); }
  const [lo, hi] = text;
  const problem = priceBandProblem(lo, hi);
  const type = (next: [string, string]) => {
    setText(next);
    if (priceBandProblem(next[0], next[1]) === null) onChange(writePriceBand(script, next[0] === "" && next[1] === "" ? null : `${next[0]}..${next[1]}`));
  };
  return <fieldset className="strategy-markets strategy-price-band" aria-label={t("smk.band.aria")}>
    <legend>{t("smk.band.legend")}</legend>
    <label>{t("smk.band.low")}<input inputMode="decimal" aria-label={t("smk.band.lowAria")} value={lo} disabled={!readable} placeholder={t("smk.band.none")} aria-invalid={problem !== null} onChange={e => type([e.target.value.trim(), hi])} /></label>
    {t("smk.band.to")}
    <label>{t("smk.band.high")}<input inputMode="decimal" aria-label={t("smk.band.highAria")} value={hi} disabled={!readable} placeholder={t("smk.band.none")} aria-invalid={problem !== null} onChange={e => type([lo, e.target.value.trim()])} /></label>
    {problem !== null && <small role="alert">{problem}</small>}
    {problem === null && !readable && <small className="muted">{t("smk.band.unreadable")}</small>}
    {problem === null && readable && <details className="strategy-field-note strategy-price-band-note">
      <summary>{t("setup.note")}</summary>
      <small className="muted">{tn("smk.band.note1", { universe: <code>universe(…)</code>, min: <code>price_min</code>, max: <code>price_max</code> })}</small>
      <small className="muted">{t("smk.band.note2")}</small>
    </details>}
  </fieldset>;
}
