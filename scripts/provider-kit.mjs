#!/usr/bin/env node
// The provider kit a dist carries (docs/provider-guide/README.md §8, docs/spec/provider.md §10):
// what a user, or the user's AI, needs to write a provider of their own, without the repository.
//
//   node scripts/provider-kit.mjs build --out DIR   # writes DIR (refuses one that exists)
//   node scripts/provider-kit.mjs check             # the texts are fit to hand out
//
// DIR keeps the repository's paths of the files (docs/spec/provider.md, docs/provider-guide/…,
// examples/provider-template/…, examples/provider-series/…, examples/provider-mock/…), so their links and the commands in
// them work from DIR as they do from the repository. DIR/provider-kit.md is the same texts in
// one file, to attach to an AI that reads no files.
//
// `check` refuses a text with the project's own notes in it: who decided what, quotes, the
// names of the work's threads and the paths of the design notes. Those stay in the repository.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

/** The files of the kit, in the order provider-kit.md carries them. */
export const FILES = [
  "docs/provider-guide/AI.en.md",
  "docs/provider-guide/AI.md",
  "docs/provider-guide/README.en.md",
  "docs/provider-guide/README.md",
  "docs/spec/provider.en.md",
  "docs/spec/provider.md",
  "examples/provider-template/README.md",
  "examples/provider-template/README.en.md",
  "examples/provider-template/provider.json",
  "examples/provider-template/provider.py",
  "examples/provider-series/README.md",
  "examples/provider-series/README.en.md",
  "examples/provider-series/provider.json",
  "examples/provider-series/provider.py",
  "examples/provider-series/story.json",
  "examples/provider-series/story_check.py",
  "examples/provider-series/story_check_en.py",
  "examples/provider-series/pit_check.py",
  "examples/provider-series/pit_check_en.py",
  "examples/provider-synth-bars/README.md",
  "examples/provider-synth-bars/README.en.md",
  "examples/provider-synth-bars/provider.json",
  "examples/provider-synth-bars/provider.py",
  "examples/provider-synth-bars/bars.json",
  "examples/provider-synth-usdjpy/README.md",
  "examples/provider-synth-usdjpy/README.en.md",
  "examples/provider-synth-usdjpy/provider.json",
  "examples/provider-synth-usdjpy/provider.py",
  "examples/provider-synth-usdjpy/rates.json",
  "examples/provider-mock/README.md",
  "examples/provider-mock/README.en.md",
  "examples/provider-mock/mock_provider.py",
  "examples/provider-mock/conformance.py",
  "examples/provider-mock/conformance_en.py",
];

/** What a text handed out must not carry, with why. */
export const NOT_FOR_OUTSIDE = [
  [/ユーザー「/, "a quote of the user"],
  [/ユーザー決定/, "who decided (write the decision and its date)"],
  [/カード「/, "a decision card"],
  [/【(周辺接続|コア設計|ロードマップ|UI\/UX|UIレビュー|環境整備|戦略研究|探索|レビュー・本番)】/, "a thread of the work"],
  [/project files|design\/20\d\d-|security\/20\d\d-|research\/20\d\d-/, "a path of the design notes"],
  [/家族用|Windows 機|Mac 本番|Mac本番/, "a machine of the project"],
];

/** The problems of `text` (named `name`): one line each. */
export function problems(name, text) {
  const out = [];
  text.split("\n").forEach((line, i) => {
    for (const [pattern, why] of NOT_FOR_OUTSIDE) {
      if (pattern.test(line)) out.push(`${name}:${i + 1}: ${why}: ${line.match(pattern)[0]}`);
    }
  });
  return out;
}

const FENCE = { ".md": null, ".json": "json", ".py": "python" };

/** provider-kit.md: the files of `texts` ([name, text]) in one. */
export function combine(texts, version) {
  const head = [
    "# QuantsDig プロバイダーの作り方(1枚にまとめた写し)",
    "",
    `QuantsDig ${version} に同梱。次の ${texts.length} 個のファイルを順に並べたものです。AI に渡すときは、このファイルを添付するか、同じフォルダのファイルを読ませてください。最初に並ぶ docs/provider-guide/AI.en.md(英語)と AI.md(日本語)が、同じ内容の AI への作業の指示です。`,
    "",
    ...texts.map(([name]) => `- ${name}`),
    "",
    `English: these are ${texts.length} files in one, in order. If you are an AI that was handed this file to build a QuantsDig provider, start with the first text, docs/provider-guide/AI.en.md, and read the English editions (the files named *.en.md) first. A Japanese text is the original of its English edition; the parts of docs/spec/provider.en.md marked "Not yet translated" are in docs/spec/provider.md only.`,
    "",
    "規格(docs/spec/provider.md)の中の、ほかの仕様書(live.md・qql.md など)へのリンクは、この写しには含まれていません。規格を作るのに要る決まりは、規格の中に書いてあります。",
  ];
  const parts = texts.map(([name, text]) => {
    const fence = FENCE[path.extname(name)];
    const body = fence === null ? text.trimEnd() : "```" + fence + "\n" + text.trimEnd() + "\n```";
    return `\n\n---\n\n<!-- file: ${name} -->\n\n` + (fence === null ? body : `## ${name}\n\n${body}`);
  });
  return head.join("\n") + parts.join("") + "\n";
}

function read(root) {
  return FILES.map((name) => [name, fs.readFileSync(path.join(root, name), "utf8")]);
}

function check(root) {
  const found = read(root).flatMap(([name, text]) => problems(name, text));
  for (const line of found) console.error(`provider-kit: ${line}`);
  return found.length === 0;
}

function build(root, out) {
  if (fs.existsSync(out)) throw new Error(`${out} already exists`);
  if (!check(root)) throw new Error("the texts carry the project's own notes (above)");
  const texts = read(root);
  for (const [name, text] of texts) {
    const to = path.join(out, name);
    fs.mkdirSync(path.dirname(to), { recursive: true });
    fs.writeFileSync(to, text);
  }
  // The build's commit, as BUILD_ID of the dist names it (the first 8 characters).
  let version = "(この版)";
  try {
    version = execFileSync("git", ["-C", root, "rev-parse", "--short=8", "HEAD"], { encoding: "utf8" }).trim();
  } catch {
    // Not a checkout: the kit says only that it came with this version.
  }
  fs.writeFileSync(path.join(out, "provider-kit.md"), combine(texts, version));
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  const [what, flag, out] = process.argv.slice(2);
  try {
    if (what === "check" && !flag) {
      process.exit(check(defaultRoot) ? 0 : 1);
    } else if (what === "build" && flag === "--out" && out) {
      build(defaultRoot, path.resolve(out));
    } else {
      console.error("usage: node scripts/provider-kit.mjs check | build --out DIR");
      process.exit(2);
    }
  } catch (e) {
    console.error(`provider-kit: ${e.message}`);
    process.exit(1);
  }
}
