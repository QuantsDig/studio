#!/usr/bin/env node
// The English editions of the docs (docs/provider-guide/README.en.md, …) and the Japanese originals
// they were written from. Each `X.en.md` starts with one line
//
//   <!-- i18n: source=X.md sha256=0123456789ab -->
//
// naming the original next to it and the first 12 hex digits of the SHA-256 of the original's text
// (line endings taken as `\n`). The Japanese text is the original: when it is edited, the hash no
// longer matches, and `check` says which English text has to be looked at.
//
//   node scripts/i18n-sync.mjs check               # every English edition is as new as its original
//   node scripts/i18n-sync.mjs stamp [FILE.en.md]  # write the hash of the original as it is now
//
// `stamp` is what you run after you made the English say what the Japanese says (it does not
// translate anything). A stamp is a promise that a person looked at both.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");
/** Where English editions are looked for (the folders of the docs; the examples keep their own README). */
export const FOLDERS = ["docs", "examples", "."];
const STAMP = /^<!-- i18n: source=(\S+) sha256=([0-9a-f]{12}) -->\r?\n/;
const SKIP = new Set(["node_modules", "target", ".git", "dist"]);

/** The first 12 hex digits of the SHA-256 of `text` with its line endings as `\n`. */
export function digest(text) {
  return createHash("sha256").update(text.replace(/\r\n/g, "\n")).digest("hex").slice(0, 12);
}

function* walk(dir, depth) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (SKIP.has(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (depth > 0) yield* walk(full, depth - 1);
    } else if (entry.name.endsWith(".en.md")) {
      yield full;
    }
  }
}

/** The English editions under `root`: absolute paths, sorted. */
export function editions(root) {
  const found = new Set();
  for (const folder of FOLDERS) {
    const dir = path.join(root, folder);
    if (fs.existsSync(dir)) for (const file of walk(dir, folder === "." ? 0 : 4)) found.add(file);
  }
  return [...found].sort();
}

/** What is wrong with one English edition (`file`), or an empty list. */
export function problemsOf(root, file) {
  const name = path.relative(root, file).split(path.sep).join("/");
  const text = fs.readFileSync(file, "utf8");
  const stamp = STAMP.exec(text);
  if (!stamp) return [`${name}: the first line must be <!-- i18n: source=<original>.md sha256=<12 hex> --> (run: node scripts/i18n-sync.mjs stamp ${name})`];
  const source = path.join(path.dirname(file), stamp[1]);
  if (!fs.existsSync(source)) return [`${name}: the original ${stamp[1]} is not next to it`];
  if (path.basename(file).replace(/\.en\.md$/, ".md") !== stamp[1]) {
    return [`${name}: the original must be ${path.basename(file).replace(/\.en\.md$/, ".md")}, not ${stamp[1]}`];
  }
  const now = digest(fs.readFileSync(source, "utf8"));
  if (now !== stamp[2]) {
    return [`${name}: ${stamp[1]} changed after this text was written (stamped ${stamp[2]}, now ${now}). Make the English say what the Japanese says, then run: node scripts/i18n-sync.mjs stamp ${name}`];
  }
  return [];
}

/** Writes the hash of the original into the first line of `file` (the line is added when absent). */
export function stamp(file) {
  let text = fs.readFileSync(file, "utf8");
  const had = STAMP.exec(text);
  const source = had ? had[1] : path.basename(file).replace(/\.en\.md$/, ".md");
  const hash = digest(fs.readFileSync(path.join(path.dirname(file), source), "utf8"));
  const line = `<!-- i18n: source=${source} sha256=${hash} -->\n`;
  text = had ? text.replace(STAMP, line) : line + text;
  fs.writeFileSync(file, text);
}

function check(root) {
  const found = editions(root).flatMap((file) => problemsOf(root, file));
  for (const line of found) console.error(`i18n-sync: ${line}`);
  return found.length === 0;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  const [what, file] = process.argv.slice(2);
  if (what === "check" && !file) {
    process.exit(check(defaultRoot) ? 0 : 1);
  } else if (what === "stamp") {
    const files = file ? [path.resolve(file)] : editions(defaultRoot);
    for (const f of files) stamp(f);
  } else {
    console.error("usage: node scripts/i18n-sync.mjs check | stamp [FILE.en.md]");
    process.exit(2);
  }
}
