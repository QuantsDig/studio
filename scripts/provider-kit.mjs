#!/usr/bin/env node
// The provider kit a dist carries (docs/provider-guide/README.md §8, docs/spec/provider.md §10):
// what a user, or the user's AI, needs to write a provider of their own, without the repository.
//
//   node scripts/provider-kit.mjs build --out DIR [--public-commit SHA]
//                                                   # writes DIR (refuses one that exists)
//   node scripts/provider-kit.mjs check             # the texts are fit to hand out, and their links can be written
//   (--root DIR names a checkout other than the one of this script)
//
// DIR keeps the repository's paths of the files (docs/spec/provider.md, docs/provider-guide/…,
// examples/provider-template/…, examples/provider-series/…, examples/provider-mock/…), so their links to each
// other and the commands in them work from DIR as they do from the repository. DIR/provider-kit.md is the same
// texts in one file, to attach to an AI that reads no files.
//
// The links to a file the kit does not carry (docs/spec/data.md and the like) are written again for the reader of
// the kit (scripts/provider-kit-links.mjs): by default as the name of the repository and the path, with no address
// and no commit (the tags are not looked at); as the address of that file in the public repository at a commit only
// when --public-commit names one (the 40 digits of a commit that is in the public repository: it must be HEAD and the
// tree clean, the local git alone is read, nothing is fetched). A link whose file or heading is not there, or a
// --public-commit that does not fit, stops the build before anything is written.
//
// `check` refuses a text with the project's own notes in it: who decided what, quotes, the
// names of the work's threads and the paths of the design notes. Those stay in the repository.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { brokenLinks, releasePin, repoReader, writeLinks } from "./provider-kit-links.mjs";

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
export const NO_LINKS_NOTE =
  "規格(docs/spec/provider.md)の中の、ほかの仕様書(live.md・qql.md など)へのリンクは、この写しには含まれていません。規格を作るのに要る決まりは、規格の中に書いてあります。";

export function combine(texts, version, note = NO_LINKS_NOTE) {
  // `version`: the commit (8 digits) of the build when the links are addresses of it; otherwise null, and no commit is named.
  const head = [
    "# QuantsDig プロバイダーの作り方(1枚にまとめた写し)",
    "",
    `${version ? `QuantsDig ${version} に同梱` : "この QuantsDig の配布物に同梱"}。次の ${texts.length} 個のファイルを順に並べたものです。AI に渡すときは、このファイルを添付するか、同じフォルダのファイルを読ませてください。最初に並ぶ docs/provider-guide/AI.en.md(英語)と AI.md(日本語)が、同じ内容の AI への作業の指示です。`,
    "",
    ...texts.map(([name]) => `- ${name}`),
    "",
    `English: these are ${texts.length} files in one, in order. If you are an AI that was handed this file to build a QuantsDig provider, start with the first text, docs/provider-guide/AI.en.md, and read the English editions (the files named *.en.md) first. A Japanese text is the original of its English edition; the parts of docs/spec/provider.en.md marked "Not yet translated" are in docs/spec/provider.md only.`,
    "",
    note,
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
  const texts = read(root);
  const found = texts.flatMap(([name, text]) => problems(name, text));
  // The links and the sentences written for the kit's reader can be written (no link without its file and heading),
  // as words: the form that needs no git and no release.
  found.push(...writeLinks(texts, repoReader(root, null), null).problems);
  for (const line of found) console.error(`provider-kit: ${line}`);
  return found.length === 0;
}

/** The note of provider-kit.md about the links, for the way they were written. */
function linksNote(pin) {
  return pin
    ? `キットの外のファイル(docs/spec/data.md など)へのリンクは、この版(commit ${pin.sha.slice(0, 8)})の公開リポジトリの住所です。規格を作るのに要る決まりは、規格の中に書いてあります。\n\nEnglish: the links to files outside the kit (such as docs/spec/data.md) go to the public repository at this version (commit ${pin.sha.slice(0, 8)}).`
    : "キットの外のファイル(docs/spec/data.md など)は、この写しにも、キットにも入っていません。文書の中では、QuantsDig Studio のリポジトリのパスで書いてあります。規格を作るのに要る決まりは、規格の中に書いてあります。\n\nEnglish: the files outside the kit (such as docs/spec/data.md) are not in the kit or in this file; the texts name them by their path in the QuantsDig Studio repository.";
}

/**
 * The files and the one file of a kit, written in memory: stops (throws) before anything is written when a link or a
 * sentence cannot be written, or when the written texts still have a link that does not open.
 * `publicCommit`: undefined (words) or the commit that is named as published (releasePin).
 */
export function render(root, publicCommit) {
  const texts = read(root);
  const pin = releasePin(root, publicCommit);
  const reader = repoReader(root, pin);
  const separate = writeLinks(texts, reader, pin, false);
  const one = writeLinks(texts, reader, pin, true);
  const all = [...separate.problems, ...one.problems.filter((line) => !separate.problems.includes(line))];
  if (all.length) throw new Error(`the links of the kit cannot be written:\n  ${all.join("\n  ")}`);
  const left = [...brokenLinks(separate.texts), ...brokenLinks(one.texts, true)];
  if (left.length) throw new Error(`a link of the written texts does not open:\n  ${left.join("\n  ")}`);
  return { pin, files: separate.texts, one: one.texts, outside: separate.outside };
}

function build(root, out, publicCommit) {
  if (fs.existsSync(out)) throw new Error(`${out} already exists`);
  if (!check(root)) throw new Error("the texts carry the project's own notes, or a link cannot be written (above)");
  const { pin, files, one } = render(root, publicCommit);
  for (const [name, text] of files) {
    const to = path.join(out, name);
    fs.mkdirSync(path.dirname(to), { recursive: true });
    fs.writeFileSync(to, text);
  }
  fs.writeFileSync(path.join(out, "provider-kit.md"), combine(one, pin ? pin.sha.slice(0, 8) : null, linksNote(pin)));
  console.log(pin ? `provider-kit: links to ${pin.base}` : "provider-kit: links written as repository paths (no --public-commit)");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) {
  const [what, ...rest] = process.argv.slice(2);
  const flag = (name) => (rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined);
  const root = flag("--root") ? path.resolve(flag("--root")) : defaultRoot;
  try {
    const known = ["--out", "--public-commit", "--root"];
    const options = rest.every((a, i) => known.includes(a) || known.includes(rest[i - 1]));
    if (what === "check" && options && !flag("--out") && !flag("--public-commit")) {
      process.exit(check(root) ? 0 : 1);
    } else if (what === "build" && flag("--out") && options) {
      build(root, path.resolve(flag("--out")), flag("--public-commit"));
    } else {
      console.error("usage: node scripts/provider-kit.mjs check | build --out DIR [--public-commit SHA] [--root DIR]");
      process.exit(2);
    }
  } catch (e) {
    console.error(`provider-kit: ${e.message}`);
    process.exit(1);
  }
}
