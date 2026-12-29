#!/usr/bin/env node
// The release notes (docs/release/README.md): a draft from the merged PRs, the check of the notes,
// and the CHANGELOG built from them.
//
//   node scripts/release-notes.mjs draft --since WHEN [--until WHEN] [--tag vYYYY.MM.DD.N] [--out FILE] [--no-pr-links]
//                                  (WHEN: YYYY-MM-DD, or YYYY-MM-DDTHH:MM:SS+09:00 for a second release on one day)
//   node scripts/release-notes.mjs changelog        # write CHANGELOG.md from docs/release/notes/*.md
//   node scripts/release-notes.mjs changelog --no-pr-links --out FILE   # the same text without the PR links
//   node scripts/release-notes.mjs note --tag vYYYY.MM.DD.N [--no-pr-links] [--out FILE]   # one note, as written
//   node scripts/release-notes.mjs check            # the notes and the CHANGELOG are in the form the README says
//   node scripts/release-notes.mjs labels --pr N | --since WHEN [--until WHEN]   # labels that disagree with the body
//
// draft      lists the PRs merged into main on or after --since (and before --until, when given), found
//            with `gh`, as a Markdown draft: the part to read before updating (PRs labelled
//            release:data or release:result-change, or whose body says so), then the changes by area,
//            then the PRs without a release label. The draft is not written into docs/release/notes/:
//            a person rewrites it in the users' words and saves it there.
// changelog  writes CHANGELOG.md (newest first) from the notes.
// note       prints one note of docs/release/notes/ (the body of a Release is copied from it).
// --no-pr-links  for a text shown outside this repository: the PR links (`[#123](https://…/pull/123)`),
//            which carry the repository's address and its owner's name, are left out. In a draft the
//            parts a person deletes anyway (unclassified, internal, to confirm) keep a bare `#123`.
// check      exits 1 with the problems found (a note that is not in the form, a stale CHANGELOG.md).
// labels     exits 1 with the PRs (one, or the ones merged since WHEN, found with `gh`) whose release:data or
//            release:result-change label disagrees with the body's データ形式・移行 or 結果が変わる: a section
//            that is not 「なし」 without its label (also when only release:internal is on), or the label on
//            a section that is 「なし」. The draft lists them under 要確認 too.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

export const LABELS = {
  "release:user": { color: "0e8a16", description: "リリースノートに載る（利用者に見える変更）" },
  "release:internal": { color: "c5def5", description: "利用者に見えない内部の変更（リリースノートに載せない）" },
  "release:data": { color: "d93f0b", description: "データ形式・移行（更新前に必ず読む）" },
  "release:result-change": { color: "fbca04", description: "同じ入力で結果が変わる（更新前に必ず読む）" },
};

/** The areas of the notes, in the order they are written. The last one takes what no rule names. */
export const AREAS = ["Strategyを書く", "確認・試算", "運用", "QQL", "配布・導入", "データ", "その他"];

/** The first rule a title (and the users' sentence) matches decides the area, unless the body says `領域: …`. */
const AREA_RULES = [
  ["QQL", /QQL|instruments|portfolio\b|search\b|trade_stats/i],
  ["運用", /運用|Paper|練習|注文|日バッチ/],
  ["データ", /データ|取得|取り込|取込|J-Quants|上場|universe|業種/i],
  ["配布・導入", /配布|導入|install|update|desktop|Windows|Mac\b|取説|autostart|起動/i],
  ["Strategyを書く", /Strategy|DSL|Feature|分析指標|式|script|chart|エディタ/i],
  ["確認・試算", /確認|試算|Preview|グラフ|チャート|結果|表示/i],
];

/** Words that mean a result of the user's own data (the notes carry none: docs/release/README.md). */
const RESULT_WORDS = /[0-9０-９]+(\.[0-9]+)?\s*(%|％|円|pt|bps)|勝率|成績|リターン|損益/;

const TAG = /^v\d{4}\.\d{2}\.\d{2}\.\d+$/;
/** A day, or a time with its offset (a second release on the same day starts from the first one's time). */
const WHEN = /^\d{4}-\d{2}-\d{2}(T\d{2}:\d{2}:\d{2}(Z|[+-]\d{2}:\d{2}))?$/;
const NONE = /^(なし|無し|いいえ|-|ー|—|n\/a|該当なし)$/i;
/**
 * The first sentence of an answer that says 「なし」 in the author's own words: it starts with 「なし」
 * (「なし。理由」「なし（表示だけ）」「変更なし」「いいえ。」) or ends by saying nothing changes (「保存の形は同じです」
 * 「Data Plane は変わりません」「新しい保存の形なし」). A closing aside in brackets is not part of the ending.
 */
const NONE_START = /^(なし|無し|いいえ|該当なし|変更なし)(?=$|[、,:：\s（(])/;
const NONE_END = /(なし|無し|変わりません|変わらない|変えていません|変えていない|同じです|同じ|ありません)$/;

/** The sections of a PR body: `## 見出し` and the text under it. */
export function sections(body) {
  const found = {};
  let current = null;
  for (const line of String(body ?? "").replace(/\r/g, "").split("\n")) {
    const heading = /^##\s+(.+?)\s*$/.exec(line);
    if (heading) {
      current = heading[1];
      found[current] = [];
    } else if (current !== null) {
      found[current].push(line);
    }
  }
  // A comment in the template (`<!-- … -->`) is not an answer.
  return Object.fromEntries(
    Object.entries(found).map(([name, lines]) => [
      name,
      lines.join("\n").replace(/<!--[\s\S]*?-->/g, "").trim(),
    ]),
  );
}

/**
 * What a section says (its lines joined), or null for nothing: blank or 「なし」. Lines written under
 * the template's 「なし」 are the answer (the author added to it without deleting it), so they count.
 */
function said(text) {
  if (!text) return null;
  const lines = text.split("\n").map(l => l.replace(/^[-*]\s+/, "").trim()).filter(l => l !== "");
  if (lines.length === 0) return null;
  const rest = NONE.test(lines[0]) ? lines.slice(1) : lines;
  return rest.length === 0 ? null : rest.join(" ");
}

/**
 * What the データ形式・移行 or 結果が変わる section answers, as `{ kind, text }`:
 * - "none": blank, the template's 「なし」 with nothing under it, a first sentence that starts with 「なし」
 *   (「なし。理由」「なし（表示だけ）」「変更なし」; the rest is its reason), or a lone sentence that says
 *   nothing changes (「保存の形は変わりません（…）。」).
 * - "denied": a first sentence that says one thing does not change (「Data Plane は変わりません。」), followed
 *   by more. The author may go on to name a change, so it is 「なし」 only for a PR without the label.
 * - "said": anything else, the answer in `text`. Lines under the template's bare 「なし」 are the answer.
 */
function verdict(section) {
  const lines = String(section ?? "").split("\n").map(l => l.replace(/^[-*]\s+/, "").trim()).filter(l => l !== "");
  if (lines.length === 0) return { kind: "none", text: null };
  if (NONE.test(lines[0])) return lines.length > 1 ? { kind: "said", text: lines.slice(1).join(" ") } : { kind: "none", text: null };
  const text = lines.join(" ");
  const first = firstSentence(lines[0]);
  if (NONE_START.test(first)) return { kind: "none", text: null };
  if (NONE_END.test(withoutClosingAside(first))) {
    const alone = lines.length === 1 && lines[0].replace(/[。．]$/, "").trim() === first;
    return { kind: alone ? "none" : "denied", text };
  }
  return { kind: "said", text };
}

const OPEN = "（(";
const CLOSE = "）)";

/** A line up to its first 「。」 outside brackets (an aside in brackets may hold sentences of its own). */
function firstSentence(line) {
  let depth = 0;
  for (let i = 0; i < line.length; i++) {
    if (OPEN.includes(line[i])) depth++;
    else if (CLOSE.includes(line[i])) depth = Math.max(0, depth - 1);
    else if (depth === 0 && "。．".includes(line[i])) return line.slice(0, i).trim();
  }
  return line.trim();
}

/** A sentence without the aside in brackets it ends with: 「数字は変わらない（描き方だけ）」 → 「数字は変わらない」. */
function withoutClosingAside(sentence) {
  if (!CLOSE.includes(sentence.at(-1) ?? "")) return sentence;
  let depth = 0;
  for (let i = sentence.length - 1; i >= 0; i--) {
    if (CLOSE.includes(sentence[i])) depth++;
    else if (OPEN.includes(sentence[i]) && --depth === 0) return sentence.slice(0, i).trim();
  }
  return sentence;
}

/** What a PR says for the notes: its labels and the answers in its body. */
export function describe(pr) {
  const body = sections(pr.body);
  const labels = new Set((pr.labels ?? []).map(l => (typeof l === "string" ? l : l.name)));
  const user = said(body["利用者向けの変更"]);
  const answers = { data: verdict(body["データ形式・移行"]), result: verdict(body["結果が変わる"]) };
  const data = answers.data.kind === "said" ? answers.data.text : null;
  const result = answers.result.kind === "said" ? answers.result.text : null;
  const area = /^領域\s*[:：]\s*(.+)$/m.exec(String(pr.body ?? "").replace(/<!--[\s\S]*?-->/g, ""))?.[1]?.trim();
  return {
    number: pr.number,
    title: String(pr.title ?? "").trim(),
    url: pr.url,
    labels,
    user,
    data,
    result,
    answers,
    area: AREAS.includes(area) ? area : null,
    isData: labels.has("release:data") || data !== null,
    isResult: labels.has("release:result-change") || result !== null,
    isUser: labels.has("release:user"),
    isInternal: labels.has("release:internal"),
  };
}

/** The sections whose answer must agree with a label: the section, its label, and the key of its answer. */
const LABELLED = [
  ["データ形式・移行", "release:data", "data"],
  ["結果が変わる", "release:result-change", "result"],
];

/**
 * The ways a described PR's release:data / release:result-change labels disagree with its body: an answer
 * that is not 「なし」 without its label (also when only release:internal is on), or the label on 「なし」.
 * An answer that denies one thing and goes on ("denied") agrees with either.
 */
export function labelProblems(d) {
  const problems = [];
  for (const [section, label, key] of LABELLED) {
    const has = d.labels.has(label);
    const kind = d.answers[key].kind;
    if (kind === "said" && !has) problems.push(`本文の「${section}」が「なし」でないのに、${label} が付いていない`);
    if (kind === "none" && has) problems.push(`${label} が付いているのに、本文の「${section}」が「なし」`);
  }
  return problems;
}

/** The area a user-facing PR is written under. */
export function areaOf(d) {
  if (d.area) return d.area;
  const text = `${d.title} ${d.user ?? ""}`;
  for (const [area, pattern] of AREA_RULES) if (pattern.test(text)) return area;
  return "その他";
}

const link = d => (d.url ? `[#${d.number}](${d.url})` : `#${d.number}`);

/** A text of the notes without its PR links (`[#123](…)`), and without the space before each. */
export function withoutPrLinks(text) {
  return text.replace(/[ \t]*\[#\d+\]\([^)\n]*\)/g, "");
}

/** The Markdown draft of the notes from the merged PRs (oldest first in each part). */
export function draft(prs, { tag, since, until, dataFormat, generated, prLinks = true }) {
  // `kept` ends a line that stays in the note, `dropped` one of a part a person deletes.
  const kept = d => (prLinks ? ` ${link(d)}` : "");
  const dropped = d => (prLinks ? link(d) : `#${d.number}`);
  const list = prs.map(describe).sort((a, b) => a.number - b.number);
  const mustRead = list.filter(d => d.isData || d.isResult);
  const changes = list.filter(d => d.isUser && !d.isData && !d.isResult);
  const unlabelled = list.filter(d => !d.isUser && !d.isInternal && !d.isData && !d.isResult);
  const internal = list.filter(d => d.isInternal && !d.isData && !d.isResult);
  const out = [];
  out.push(`# ${tag ?? "vYYYY.MM.DD.N"}`);
  out.push("");
  out.push(
    `<!-- 下書き（release-notes.mjs draft）: 対象 ${since} 以降${until ? ` ${until} より前` : ""}のマージ済みPR ${list.length} 件。利用者の言葉に直して、この行を消してから docs/release/notes/ に置く -->`,
  );
  out.push("");
  out.push(`データ形式: ${dataFormat}`);
  if (generated) out.push(`<!-- 生成: ${generated} -->`);
  out.push("");
  out.push("## 更新前に必ず読む");
  out.push("");
  if (mustRead.length === 0) out.push("なし");
  for (const d of mustRead) {
    const kinds = [d.isData ? "データ形式・移行" : null, d.isResult ? "結果が変わる" : null].filter(Boolean);
    out.push(`- ${d.user ?? d.title}（${kinds.join("・")}）${prLinks ? link(d) : ""}`);
    if (d.data) out.push(`  - データ形式・移行: ${d.data}`);
    if (d.result) out.push(`  - 結果が変わる: ${d.result}`);
  }
  out.push("");
  out.push("## 変更");
  out.push("");
  const byArea = new Map(AREAS.map(area => [area, []]));
  for (const d of changes) byArea.get(areaOf(d)).push(d);
  let any = false;
  for (const [area, items] of byArea) {
    if (items.length === 0) continue;
    any = true;
    out.push(`### ${area}`);
    out.push("");
    for (const d of items) {
      out.push(d.user ? `- ${d.user}${kept(d)}` : `- ${d.title}（要書き直し: 利用者向けの変更の欄が空）${kept(d)}`);
    }
    out.push("");
  }
  if (!any) {
    out.push("なし");
    out.push("");
  }
  out.push("## 未分類（人が release ラベルを振る）");
  out.push("");
  if (unlabelled.length === 0) out.push("なし");
  for (const d of unlabelled) out.push(`- ${d.title} ${dropped(d)}`);
  out.push("");
  out.push(`## 内部の変更（載せない、${internal.length} 件）`);
  out.push("");
  for (const d of internal) out.push(`- ${d.title} ${dropped(d)}`);
  if (internal.length === 0) out.push("なし");
  out.push("");
  const worries = list.filter(d => RESULT_WORDS.test(`${d.title} ${d.user ?? ""}`));
  const disagree = list.filter(d => labelProblems(d).length > 0);
  out.push("## 要確認");
  out.push("");
  if (worries.length === 0 && disagree.length === 0) out.push("なし");
  for (const d of worries) out.push(`- 成績・数字・勝率などの語がある（実データの結果を載せない）: ${d.title} ${dropped(d)}`);
  for (const d of disagree) out.push(`- ラベルと本文が合わない（${labelProblems(d).join("。")}）: ${d.title} ${dropped(d)}`);
  out.push("");
  return out.join("\n");
}

/** The data format of the build (crates/qrp-data/src/store.rs). */
export function dataFormat(root = defaultRoot) {
  const source = fs.readFileSync(path.join(root, "crates", "qrp-data", "src", "store.rs"), "utf8");
  const found = /pub\(crate\) const FORMAT: u32 = (\d+);/.exec(source);
  if (!found) throw new Error("the data format (FORMAT in crates/qrp-data/src/store.rs) is not found");
  return Number(found[1]);
}

/** The notes of `docs/release/notes/`: file name, tag and text, newest tag first. */
export function readNotes(root = defaultRoot) {
  const dir = path.join(root, "docs", "release", "notes");
  if (!fs.existsSync(dir)) return [];
  return fs
    .readdirSync(dir)
    .filter(name => name.endsWith(".md"))
    .map(name => ({ file: name, tag: name.slice(0, -3), text: fs.readFileSync(path.join(dir, name), "utf8") }))
    .sort((a, b) => compareTags(b.tag, a.tag));
}

/** `vYYYY.MM.DD.N`: by the date, then by N as a number. */
export function compareTags(a, b) {
  const parts = tag => tag.replace(/^v/, "").split(".").map(Number);
  const [x, y] = [parts(a), parts(b)];
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

/** The problems of one note: the form docs/release/README.md says. */
export function problemsOf(note) {
  const problems = [];
  const at = message => problems.push(`${note.file}: ${message}`);
  if (!TAG.test(note.tag)) at("ファイル名は <タグ>.md（タグは vYYYY.MM.DD.N）にします");
  const lines = note.text.replace(/\r/g, "").split("\n");
  if (lines[0] !== `# ${note.tag}`) at(`1行目は「# ${note.tag}」にします`);
  if (/<!--\s*下書き/.test(note.text)) at("下書きの注記が残っています（利用者の言葉に直して消します）");
  const format = /^データ形式:\s*(\d+)\s*$/m.exec(note.text);
  if (!format) at("「データ形式: 数字」の行がありません");
  const headings = lines.filter(l => /^## /.test(l));
  if (headings[0] !== "## 更新前に必ず読む") at("最初の節は「## 更新前に必ず読む」にします（なければ中身を「なし」と書く）");
  if (headings[1] !== "## 変更") at("2番目の節は「## 変更」にします");
  const allowed = new Set(["## 更新前に必ず読む", "## 変更"]);
  for (const h of headings) if (!allowed.has(h)) at(`節「${h}」は置けません（下書きの「未分類」「内部の変更」「要確認」は消します）`);
  // A part with nothing in it, or 「なし」 beside something, is a part someone forgot to write.
  let current = null;
  const bodies = {};
  for (const line of lines) {
    if (/^## /.test(line)) {
      current = line;
      bodies[current] = [];
    } else if (current !== null) {
      bodies[current].push(line);
    }
  }
  for (const [heading, body] of Object.entries(bodies)) {
    if (!allowed.has(heading)) continue;
    const kept = body.map(l => l.trim()).filter(l => l !== "");
    if (kept.length === 0) at(`「${heading}」が空です（なければ「なし」と書きます）`);
    else if (NONE.test(kept[0]) && kept.length > 1) at(`「${heading}」に「なし」と中身が並んでいます`);
  }
  return problems;
}

/** Every heading one level down (a `#` line inside a code fence is not a heading). */
export function demote(text) {
  let fenced = false;
  return text
    .split("\n")
    .map(line => {
      if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
      return !fenced && /^#{1,5} /.test(line) ? `#${line}` : line;
    })
    .join("\n");
}

/** CHANGELOG.md from the notes: a heading of each tag, everything below it one level down. */
export function changelog(notes, { prLinks = true } = {}) {
  const head = [
    "# 更新履歴",
    "",
    "新しい版が上です。各版の先頭の「データ形式」が上がっている版は、更新の前に「更新前に必ず読む」を読んでください。",
    "<!-- docs/release/notes/ から `node scripts/release-notes.mjs changelog` で作ります。手で直さないでください -->",
    "",
  ];
  if (notes.length === 0) return `${[...head, "まだ配布した版はありません。", ""].join("\n")}`;
  const body = notes.map(note => demote(note.text.replace(/\r/g, "")).trimEnd());
  const text = `${[...head, body.join("\n\n"), ""].join("\n")}`;
  return prLinks ? text : withoutPrLinks(text);
}

/** Every problem of the notes and of CHANGELOG.md. */
export function check(root = defaultRoot) {
  const notes = readNotes(root);
  const problems = notes.flatMap(problemsOf);
  const file = path.join(root, "CHANGELOG.md");
  const current = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : null;
  if (current !== changelog(notes)) problems.push("CHANGELOG.md が docs/release/notes/ と合っていません（node scripts/release-notes.mjs changelog で作り直します）");
  return problems;
}

const PR_FIELDS = "number,title,body,labels,url";

function merged({ since, until }) {
  const search = `merged:>=${since}${until ? ` merged:<${until}` : ""}`;
  const out = execFileSync(
    "gh",
    ["pr", "list", "--state", "merged", "--base", "main", "--search", search, "--limit", "1000", "--json", PR_FIELDS],
    { encoding: "utf8", maxBuffer: 1 << 28 },
  );
  return JSON.parse(out);
}

function option(args, name) {
  const i = args.indexOf(name);
  if (i < 0) return undefined;
  if (i + 1 >= args.length || args[i + 1].startsWith("--")) throw new Error(`${name} needs a value`);
  return args[i + 1];
}

function main(argv) {
  const [command, ...all] = argv;
  const prLinks = !all.includes("--no-pr-links");
  const args = all.filter(a => a !== "--no-pr-links");
  if (command === "draft") {
    const since = option(args, "--since");
    const until = option(args, "--until");
    const tag = option(args, "--tag");
    if (!since || !WHEN.test(since) || (until && !WHEN.test(until)) || (tag && !TAG.test(tag))) {
      throw new Error(
        "usage: release-notes.mjs draft --since WHEN [--until WHEN] [--tag vYYYY.MM.DD.N] [--out FILE] [--no-pr-links] (WHEN: YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS+09:00)",
      );
    }
    const text = draft(merged({ since, until }), {
      tag,
      since,
      until,
      dataFormat: dataFormat(),
      generated: new Date().toISOString().slice(0, 10),
      prLinks,
    });
    const out = option(args, "--out");
    if (out) fs.writeFileSync(out, text);
    else process.stdout.write(text);
  } else if (command === "changelog") {
    // CHANGELOG.md of the repository is the one `check` compares, so the text without links goes elsewhere.
    const out = option(args, "--out");
    if (!prLinks && !out) throw new Error("changelog --no-pr-links needs --out FILE (CHANGELOG.md keeps the links)");
    fs.writeFileSync(out ?? path.join(defaultRoot, "CHANGELOG.md"), changelog(readNotes(), { prLinks }));
  } else if (command === "note") {
    const tag = option(args, "--tag");
    const note = readNotes().find(n => n.tag === tag);
    if (!note) throw new Error(`usage: release-notes.mjs note --tag vYYYY.MM.DD.N [--no-pr-links] [--out FILE] (no note of ${tag ?? "that tag"})`);
    const text = prLinks ? note.text : withoutPrLinks(note.text);
    const out = option(args, "--out");
    if (out) fs.writeFileSync(out, text);
    else process.stdout.write(text);
  } else if (command === "labels") {
    const number = option(args, "--pr");
    const since = option(args, "--since");
    const until = option(args, "--until");
    if ((number === undefined) === (since === undefined) || (number !== undefined && !/^\d+$/.test(number)) || (since && !WHEN.test(since)) || (until && !(since && WHEN.test(until)))) {
      throw new Error("usage: release-notes.mjs labels --pr N | --since WHEN [--until WHEN] (WHEN: YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS+09:00)");
    }
    const prs = number !== undefined
      ? [JSON.parse(execFileSync("gh", ["pr", "view", number, "--json", PR_FIELDS], { encoding: "utf8", maxBuffer: 1 << 24 }))]
      : merged({ since, until });
    const found = prs.map(describe).flatMap(d => labelProblems(d).map(p => `#${d.number} ${d.title}: ${p}`));
    if (found.length > 0) {
      for (const p of found) console.error(`release-notes: ${p}`);
      process.exit(1);
    }
    console.error(`release-notes: labels ok (${prs.length} 件)`);
  } else if (command === "check") {
    const problems = check();
    if (problems.length > 0) {
      for (const p of problems) console.error(`release-notes: ${p}`);
      process.exit(1);
    }
    console.error("release-notes: ok");
  } else {
    throw new Error("usage: release-notes.mjs draft|changelog|note|labels|check");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(`release-notes: ${error.message}`);
    process.exit(2);
  }
}
