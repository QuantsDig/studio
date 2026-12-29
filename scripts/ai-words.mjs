#!/usr/bin/env node
// The screen's words in what the AI beside the screen is told (failure-signals 2026-12-13 ai-wording-gap; ベータ台帳 #13: the
// AI said 「現金に合わせる」 where the screen says 「予算を現金に追従させる」, from a rule text that said it so).
//
//   node scripts/ai-words.mjs check
//
// A word the AI is given in 「」 names something on the screen (a button, a field, a setting). Each must be a word of the screen:
// written in frontend/src (not a test) outside any 「」, as a label is. Read for the AI's texts:
//   - crates/qrp-cli/src/agent.rs: its string literals (the system text and the tools' descriptions), not its comments;
//   - frontend/src: the lines of a screen's actions (`about:`) and of the rules the AI reads (`…_rule`, `conditionsForAi`).
// A paraphrase to avoid is written without 「」 (the system text's "such as …").
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const defaultRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const QUOTED = /「([^「」\n]{1,60})」/g;

function walk(dir, found = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) { if (entry.name !== "node_modules") walk(p, found); }
    else if (/\.(ts|tsx)$/.test(entry.name) && !/\.test\.(ts|tsx)$/.test(entry.name)) found.push(p);
  }
  return found;
}

/** The string literals of Rust source ("…" and r"…"/r#"…"#), comments left out. */
export function rustStrings(source) {
  const out = [];
  let i = 0;
  while (i < source.length) {
    const c = source[i];
    if (c === "/" && source[i + 1] === "/") { i = source.indexOf("\n", i); if (i < 0) break; continue; }
    if (c === "/" && source[i + 1] === "*") { i = source.indexOf("*/", i + 2); if (i < 0) break; i += 2; continue; }
    if (c === "'" ) {
      // A char literal ('"', '\'') or a lifetime: skip a char literal only.
      const m = /^'(\\.|[^\\'])'/.exec(source.slice(i, i + 4));
      i += m ? m[0].length : 1;
      continue;
    }
    const raw = /^r(#*)"/.exec(source.slice(i, i + 10));
    if (raw && !/[A-Za-z0-9_]/.test(source[i - 1] ?? "")) {
      const end = `"${raw[1]}`;
      const from = i + raw[0].length, to = source.indexOf(end, from);
      if (to < 0) break;
      out.push(source.slice(from, to));
      i = to + end.length;
      continue;
    }
    if (c === "\"") {
      let j = i + 1, text = "";
      while (j < source.length && source[j] !== "\"") { if (source[j] === "\\") { text += source[j + 1] === "n" ? "\n" : source[j + 1]; j += 2; } else text += source[j++]; }
      out.push(text);
      i = j + 1;
      continue;
    }
    i++;
  }
  return out;
}

/** The lines of a screen file the AI reads: its actions' `about`, and the rules said in words (`…_rule`, `conditionsForAi`). */
export function aiLines(source) {
  const lines = source.split("\n"), out = [];
  let inRules = false;
  for (const line of lines) {
    if (/function conditionsForAi\b/.test(line)) inRules = true;
    if (inRules || /\babout:|_rule\b/.test(line)) out.push(line);
    if (inRules && /^}/.test(line)) inRules = false;
  }
  return out.join("\n");
}

const quoted = text => [...text.matchAll(QUOTED)].map(m => m[1].trim()).filter(Boolean);

/** The problems: each word given to the AI in 「」 that the screen does not write. */
export function checkAiWords(root = defaultRoot) {
  const files = walk(path.join(root, "frontend/src"));
  const sources = files.map(f => ({ file: path.relative(root, f), text: fs.readFileSync(f, "utf8") }));
  // The screen's words: its text with every 「…」 taken out, so a word quoted to the AI does not find itself.
  const screen = sources.map(s => s.text.replace(QUOTED, " ")).join("\n");
  const asked = [];
  const agent = path.join(root, "crates/qrp-cli/src/agent.rs");
  if (fs.existsSync(agent)) for (const text of rustStrings(fs.readFileSync(agent, "utf8"))) for (const w of quoted(text)) asked.push({ word: w, where: "crates/qrp-cli/src/agent.rs" });
  for (const s of sources) for (const w of quoted(aiLines(s.text))) asked.push({ word: w, where: s.file });
  const seen = new Set();
  return asked.filter(a => {
    const key = `${a.where}\u0000${a.word}`;
    if (seen.has(key) || screen.includes(a.word)) return false;
    seen.add(key);
    return true;
  }).map(a => `${a.where}: AI に渡す語「${a.word}」が画面(frontend/src)にありません(画面の語で書く。言い換えの悪い例は「」を付けずに書く)`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv[2] !== "check") { console.error("usage: node scripts/ai-words.mjs check"); process.exit(2); }
  const problems = checkAiWords();
  for (const p of problems) console.error(p);
  if (problems.length) process.exit(1);
  console.error("ai-words: ok");
}
