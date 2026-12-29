#!/usr/bin/env node
// The terms of use and the data-handling document a dist carries: `LICENSE` and `PRIVACY` directly under
// the dist's root, as THIRD-PARTY-NOTICES.txt is, made from the two sources of the repository
// (docs/legal/terms.md and docs/legal/privacy.md; the same text, byte for byte, with its version line).
// The desktop app bundles the whole dist (desktop/src-tauri/tauri.conf.json `resources`), so they reach the
// installer through it.
//
//   node scripts/legal-docs.mjs copy  OUT_DIR [ROOT]   # docs/legal/{terms,privacy}.md -> OUT_DIR/{LICENSE,PRIVACY}  (make-dist)
//   node scripts/legal-docs.mjs check OUT_DIR [ROOT]   # the two are in OUT_DIR, byte for byte the sources
//   node scripts/legal-docs.mjs installer              # docs/legal -> the text and the versions the Windows installer asks the consent to
//
// Exits 1 when a source is missing or empty (a dist without them is not made) or, with `check`, when a
// file is missing from OUT_DIR or differs from its source.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

/** The source in the repository and the name in the dist, of each document. */
export const DOCUMENTS = [
  { source: "docs/legal/terms.md", name: "LICENSE" },
  { source: "docs/legal/privacy.md", name: "PRIVACY" },
];

/** The text of the sources (bytes); throws on one that is missing or empty. */
function sources(root) {
  return DOCUMENTS.map(({ source, name }) => {
    const file = path.join(root, source);
    if (!fs.existsSync(file)) throw new Error(`${file} がありません`);
    const bytes = fs.readFileSync(file);
    if (bytes.length === 0) throw new Error(`${file} が空です`);
    return { name, bytes };
  });
}

/** Writes the documents directly under `out` (which exists). Returns the names. */
export function copyLegal(out, root = defaultRoot) {
  const docs = sources(root);
  for (const { name, bytes } of docs) fs.writeFileSync(path.join(out, name), bytes);
  return docs.map(({ name }) => name);
}

/** The problems of `out` as a dist: a document missing or changed. */
export function checkLegal(out, root = defaultRoot) {
  const problems = [];
  for (const { name, bytes } of sources(root)) {
    const target = path.join(out, name);
    if (!fs.existsSync(target)) problems.push(`${name} が ${out} 直下にありません`);
    else if (!fs.readFileSync(target).equals(bytes)) problems.push(`${name} が正本（${DOCUMENTS.find((d) => d.name === name).source}）と違います`);
  }
  return problems;
}

/** The installer's page of the consent (docs/spec/runtime.md 1.10): the text it shows, and the template that names the versions. */
export const INSTALLER = {
  text: "desktop/src-tauri/windows/consent.txt",
  template: "desktop/src-tauri/windows/installer.nsi",
};

/** A source's front matter (`document`, `version`, `title`) and the text after it. */
function parse(bytes, source) {
  const match = /^---\n([\s\S]*?)\n---\n+([\s\S]*)$/.exec(bytes.toString("utf8").replaceAll("\r\n", "\n"));
  if (!match) throw new Error(`${source} に前置きがありません`);
  const field = (name) => {
    const line = match[1].split("\n").find((l) => l.split(":")[0].trim() === name);
    const value = line?.slice(line.indexOf(":") + 1).trim();
    if (!value) throw new Error(`${source} の前置きに ${name} がありません`);
    return value;
  };
  return { id: field("document"), version: field("version"), title: field("title"), text: match[2] };
}

/** A document's Markdown as the installer's page shows it: the page is plain text, and showed the marks as they are (`# `, `**`;
 *  seen 2026-12-13 on Windows). The marks go and every word stays, in its order: a heading is its line, bold and code are their
 *  words, a table's row is its cells with ` / ` between them (the row of dashes under the head goes). */
export function plain(markdown) {
  return markdown
    .split("\n")
    .filter((line) => !/^\|(?:\s*:?-+:?\s*\|)+\s*$/.test(line))
    .map((line) => {
      const row = /^\|(.*)\|\s*$/.exec(line);
      const text = row ? row[1].split("|").map((cell) => cell.trim()).join(" / ") : line.replace(/^#+\s+/, "");
      return text.replace(/\*\*/g, "").replace(/`/g, "");
    })
    .join("\n");
}

/** What the installer carries of the sources: the versions as the mark holds them (`terms=… privacy=…`), and the one text its page shows. */
export function installerConsent(root = defaultRoot) {
  const docs = DOCUMENTS.map(({ source }) => parse(fs.readFileSync(path.join(root, source)), source));
  const versions = docs.map((d) => `${d.id}=${d.version}`).join(" ");
  const rule = "=".repeat(60);
  const text = docs.map((d) => `${rule}\n${d.title}（版 ${d.version}）\n${rule}\n\n${plain(d.text).trimEnd()}\n`).join("\n\n");
  return { versions, text };
}

const VERSIONS_LINE = /^!define QDS_CONSENT_VERSIONS "[^"\n]*"$/m;

/** Writes the installer's text and the versions line of its template. */
export function writeInstaller(root = defaultRoot) {
  const { versions, text } = installerConsent(root);
  fs.writeFileSync(path.join(root, INSTALLER.text), text);
  const file = path.join(root, INSTALLER.template);
  const template = fs.readFileSync(file, "utf8");
  if (!VERSIONS_LINE.test(template)) throw new Error(`${INSTALLER.template} に QDS_CONSENT_VERSIONS の行がありません`);
  fs.writeFileSync(file, template.replace(VERSIONS_LINE, `!define QDS_CONSENT_VERSIONS "${versions}"`));
  return versions;
}

/** The problems of the installer's files: a text or a versions line that is not that of the sources. */
export function checkInstaller(root = defaultRoot) {
  const { versions, text } = installerConsent(root);
  const problems = [];
  const read = (name) => (fs.existsSync(path.join(root, name)) ? fs.readFileSync(path.join(root, name), "utf8") : null);
  if (read(INSTALLER.text) !== text) problems.push(`${INSTALLER.text} が正本と違います（node scripts/legal-docs.mjs installer で作り直す）`);
  if (!read(INSTALLER.template)?.includes(`!define QDS_CONSENT_VERSIONS "${versions}"\n`)) problems.push(`${INSTALLER.template} の QDS_CONSENT_VERSIONS が正本の版（${versions}）と違います（node scripts/legal-docs.mjs installer で直す）`);
  return problems;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const [command, out, root = defaultRoot] = process.argv.slice(2);
  try {
    if (command === "installer") {
      console.error(`legal-docs: installer ${writeInstaller()}`);
      process.exit(0);
    }
    if (!out || !fs.existsSync(out)) throw new Error("usage: legal-docs.mjs copy|check OUT_DIR [ROOT] (OUT_DIR must exist)");
    if (command === "copy") {
      console.error(`legal-docs: ${copyLegal(out, root).join(", ")}`);
    } else if (command === "check") {
      const problems = checkLegal(out, root);
      if (problems.length > 0) {
        for (const problem of problems) console.error(`legal-docs: ${problem}`);
        process.exit(1);
      }
    } else {
      throw new Error("usage: legal-docs.mjs copy|check OUT_DIR [ROOT]");
    }
  } catch (error) {
    console.error(`legal-docs: ${error.message}`);
    process.exit(1);
  }
}
