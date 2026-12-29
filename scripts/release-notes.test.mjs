// node --test scripts/release-notes.test.mjs
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { AREAS, LABELS, areaOf, changelog, check, compareTags, dataFormat, demote, describe, draft, labelProblems, problemsOf, readNotes, sections, withoutPrLinks } from "./release-notes.mjs";
import { tmpDir } from "./test-tmp.mjs";

const realRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const pr = (number, title, labels, body = "") => ({ number, title, labels: labels.map(name => ({ name })), body, url: `https://example.test/pull/${number}` });

test("the sections of a PR body drop the template's comments", () => {
  const found = sections("## 利用者向けの変更\n<!-- 説明 -->\n運用の一覧が見やすくなりました。\n\n## 結果が変わる\n<!-- なし / あり -->\nなし\n");
  assert.equal(found["利用者向けの変更"], "運用の一覧が見やすくなりました。");
  assert.equal(found["結果が変わる"], "なし");
});

test("an answer of 「なし」 (any of its spellings) says nothing", () => {
  for (const none of ["なし", "- なし", "無し", "いいえ", "該当なし", "n/a", ""]) {
    const d = describe(pr(1, "t", ["release:internal"], `## データ形式・移行\n${none}\n`));
    assert.equal(d.data, null, none);
    assert.equal(d.isData, false, none);
  }
  const d = describe(pr(1, "t", [], "## データ形式・移行\n要upgrade: qrp upgrade-x\n"));
  assert.equal(d.isData, true);
  assert.match(d.data, /要upgrade/);
});

test("a line written under the template's 「なし」 is the answer, not nothing", () => {
  const d = describe(pr(1, "t", [], "## データ形式・移行\nなし\n取り直し: 保存した版を作り直す\n"));
  assert.equal(d.isData, true);
  assert.equal(d.data, "取り直し: 保存した版を作り直す");
  assert.equal(describe(pr(2, "t", [], "## 結果が変わる\nなし\nあり: 数字が変わる\n")).isResult, true);
});

test("「なし」 in the author's own words says nothing: a reason after it, an aside, a lone sentence that nothing changes", () => {
  for (const none of [
    "なし。台帳を読むだけで、何も書きません。",
    "なし（表示だけ）。",
    "なし(新しい入口。既存の試算・値を振る（為替）の数字は変わりません)",
    "変更なし。",
    "いいえ。",
    "いいえ(計算の結果は同じ。道具の答えの欄が減るだけ)。続けて理由を書く。",
    "保存の形は変わりません（`samples-loaded.txt` に名前が入るだけ。形は同じ）。",
    "数字は変わらない（描き方だけ）。",
  ]) {
    const d = describe(pr(1, "t", ["release:user"], `## データ形式・移行\n${none}\n\n## 結果が変わる\n${none}\n`));
    assert.equal(d.data, null, none);
    assert.equal(d.result, null, none);
    assert.deepEqual(labelProblems(d), [], none);
  }
});

test("a section that is not 「なし」 needs its label, also when only release:internal is on", () => {
  const d = describe(pr(1, "t", ["release:internal"], "## データ形式・移行\n`consent.json` は新しいファイル。\n\n## 結果が変わる\nあり: 開始日が後ろへ動く\n"));
  assert.deepEqual(labelProblems(d), [
    "本文の「データ形式・移行」が「なし」でないのに、release:data が付いていない",
    "本文の「結果が変わる」が「なし」でないのに、release:result-change が付いていない",
  ]);
  const labelled = describe(pr(2, "t", ["release:internal", "release:data", "release:result-change"], "## データ形式・移行\n`consent.json` は新しいファイル。\n\n## 結果が変わる\nあり: 開始日が後ろへ動く\n"));
  assert.deepEqual(labelProblems(labelled), []);
  // A line written under the template's 「なし」 is an answer too.
  assert.equal(labelProblems(describe(pr(3, "t", ["release:user"], "## 結果が変わる\nなし\nあり: 数字が変わる\n"))).length, 1);
});

test("a release:data or release:result-change label on a section that is 「なし」 is a problem", () => {
  const d = describe(pr(1, "t", ["release:user", "release:data", "release:result-change"], "## データ形式・移行\nなし\n\n## 結果が変わる\n変わりません。\n"));
  assert.deepEqual(labelProblems(d), [
    "release:data が付いているのに、本文の「データ形式・移行」が「なし」",
    "release:result-change が付いているのに、本文の「結果が変わる」が「なし」",
  ]);
  // A label on a body without the section.
  assert.equal(labelProblems(describe(pr(2, "t", ["release:data"], "## 利用者向けの変更\nなし\n"))).length, 1);
});

test("a first sentence that denies one thing and goes on agrees with the label and with no label", () => {
  const body = "## データ形式・移行\nData Plane は変わりません。新しく `bench/machine-id` を作ります。\n";
  assert.deepEqual(labelProblems(describe(pr(1, "t", ["release:user", "release:data"], body))), []);
  const unlabelled = describe(pr(2, "t", ["release:user"], body));
  assert.deepEqual(labelProblems(unlabelled), []);
  assert.equal(unlabelled.isData, false);
});

test("the draft lists the PRs whose labels disagree with the body under 要確認", () => {
  const text = draft(
    [pr(40, "期間の開始日を動かす", ["release:user"], "## 結果が変わる\nあり: 開始日が後ろへ動く\n"), pr(41, "形式の札だけ", ["release:internal", "release:data"])],
    { since: "2026-11-03", dataFormat: 6 },
  );
  const worries = text.split("## 要確認")[1];
  assert.match(worries, /ラベルと本文が合わない（本文の「結果が変わる」が「なし」でないのに、release:result-change が付いていない）: 期間の開始日を動かす/);
  assert.match(worries, /ラベルと本文が合わない（release:data が付いているのに、本文の「データ形式・移行」が「なし」）: 形式の札だけ/);
  assert.equal(draft([pr(42, "見た目", ["release:user"])], { since: "2026-11-03", dataFormat: 6 }).split("## 要確認")[1].trim(), "なし");
});

test("a label or an answer other than 「なし」 puts a PR in the part to read before updating", () => {
  const prs = [
    pr(10, "形式を上げる", ["release:data"]),
    pr(11, "数字が変わる", [], "## 結果が変わる\nあり: 約定の丸めが変わる\n"),
    pr(12, "見た目", ["release:user"], "## 利用者向けの変更\n一覧が見やすくなりました。\n"),
  ];
  const text = draft(prs, { tag: "v2026.12.10.1", since: "2026-11-03", dataFormat: 6 });
  const before = text.split("## 変更")[0];
  assert.match(before, /形式を上げる/);
  assert.match(before, /約定の丸めが変わる/);
  assert.doesNotMatch(before, /一覧が見やすくなりました/);
  assert.match(text, /データ形式: 6/);
});

test("a user-facing PR is written under its area: the body's 領域 first, then the words of the title", () => {
  assert.equal(areaOf(describe(pr(1, "運用の一覧を直す", ["release:user"], "領域: QQL\n"))), "QQL");
  assert.equal(areaOf(describe(pr(2, "運用の一覧を直す", ["release:user"]))), "運用");
  assert.equal(areaOf(describe(pr(3, "instruments に列を足す", ["release:user"]))), "QQL");
  assert.equal(areaOf(describe(pr(4, "窓の色", ["release:user"]))), "その他");
  // An area that is not one of the areas is ignored.
  assert.equal(areaOf(describe(pr(5, "窓の色", ["release:user"], "領域: 未知\n"))), "その他");
  // The area line inside the template's comment is not an answer.
  assert.equal(areaOf(describe(pr(6, "窓の色", ["release:user"], "## 領域\n<!-- 領域: 運用 のように書く -->\n"))), "その他");
});

test("a PR without a release label is listed as unclassified, an internal one is not written", () => {
  const prs = [pr(20, "ラベルなし", []), pr(21, "内部の整理", ["release:internal"]), pr(22, "見えるもの", ["release:user"])];
  const text = draft(prs, { since: "2026-11-03", dataFormat: 6 });
  const unclassified = text.split("## 未分類")[1].split("## 内部の変更")[0];
  assert.match(unclassified, /ラベルなし/);
  assert.doesNotMatch(unclassified, /内部の整理/);
  assert.doesNotMatch(text.split("## 未分類")[0], /内部の整理/);
  assert.match(text.split("## 内部の変更")[1], /内部の整理/);
});

test("a user-facing PR with no sentence is marked to be rewritten, and result words are flagged", () => {
  const text = draft(
    [pr(30, "表示を直す", ["release:user"]), pr(31, "勝率のカード", ["release:user"], "## 利用者向けの変更\n勝率が見られます。\n")],
    { since: "2026-11-03", dataFormat: 6 },
  );
  assert.match(text, /表示を直す（要書き直し/);
  assert.match(text.split("## 要確認")[1], /勝率のカード/);
});

test("the tags are compared by the date and then by the number", () => {
  assert.ok(compareTags("v2026.11.03.10", "v2026.11.03.2") > 0);
  assert.ok(compareTags("v2026.12.01.1", "v2026.11.30.9") > 0);
  assert.equal(compareTags("v2026.11.03.2", "v2026.11.03.2"), 0);
});

function note(tag, extra = "") {
  return { file: `${tag}.md`, tag, text: `# ${tag}\n\nデータ形式: 6\n\n## 更新前に必ず読む\n\nなし\n\n## 変更\n\n### 運用\n- 一覧が見やすくなりました。${extra}\n` };
}

test("a note in the form has no problem, and each way out of it is named", () => {
  assert.deepEqual(problemsOf(note("v2026.12.10.1")), []);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), file: "x.md", tag: "x" }).join("\n"), /ファイル名/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.2").text }).join("\n"), /1行目/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.1").text.replace("データ形式: 6", "") }).join("\n"), /データ形式/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.1").text.replace("# v2026.12.10.1\n", "# v2026.12.10.1\n<!-- 下書き -->\n") }).join("\n"), /下書き/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: `${note("v2026.12.10.1").text}\n## 未分類（人が release ラベルを振る）\n` }).join("\n"), /節/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.1").text.replace("## 更新前に必ず読む", "## 読む") }).join("\n"), /最初の節/);
  // A required part with nothing in it, or 「なし」 beside something.
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.1").text.replace("\nなし\n", "\n\n") }).join("\n"), /空です/);
  assert.match(problemsOf({ ...note("v2026.12.10.1"), text: note("v2026.12.10.1").text.replace("\nなし\n", "\nなし\n- 取り直しが要ります\n") }).join("\n"), /並んでいます/);
});

test("every heading goes one level down in the CHANGELOG, a `#` in a code fence does not", () => {
  const text = "# v\n\n## a\n\n#### d\n\n```\n# comment\n```\n";
  assert.equal(demote(text), "## v\n\n### a\n\n##### d\n\n```\n# comment\n```\n");
});

test("the CHANGELOG puts the newest tag first and keeps the notes' parts one level down", () => {
  const text = changelog([note("v2026.12.10.2"), note("v2026.12.10.1")]);
  assert.ok(text.indexOf("## v2026.12.10.2") < text.indexOf("## v2026.12.10.1"));
  assert.match(text, /### 更新前に必ず読む/);
  assert.match(text, /#### 運用/);
  assert.doesNotMatch(text, /^# v2026/m);
  assert.match(changelog([]), /まだ配布した版はありません/);
});

/** A throwaway repo root: the given notes and a CHANGELOG.md. */
function fixture(notes, changelogText) {
  const root = tmpDir("release-notes-");
  fs.mkdirSync(path.join(root, "docs", "release", "notes"), { recursive: true });
  for (const n of notes) fs.writeFileSync(path.join(root, "docs", "release", "notes", n.file), n.text);
  if (changelogText !== undefined) fs.writeFileSync(path.join(root, "CHANGELOG.md"), changelogText);
  return root;
}

test("check stops on a stale or missing CHANGELOG.md and on a bad note", () => {
  const notes = [note("v2026.12.10.1")];
  assert.deepEqual(check(fixture(notes, changelog(notes))), []);
  assert.match(check(fixture(notes, "古い")).join("\n"), /CHANGELOG\.md/);
  assert.match(check(fixture(notes)).join("\n"), /CHANGELOG\.md/);
  const bad = [{ ...note("v2026.12.10.1"), text: "# 違う\n" }];
  assert.match(check(fixture(bad, changelog(bad))).join("\n"), /1行目/);
  // No notes yet: the CHANGELOG says so.
  assert.deepEqual(check(fixture([], changelog([]))), []);
});

test("the repository's own notes and CHANGELOG.md pass", () => {
  assert.deepEqual(check(realRoot), []);
  for (const n of readNotes(realRoot)) assert.deepEqual(problemsOf(n), []);
});

test("the labels and the areas are the ones the README names", () => {
  const readme = fs.readFileSync(path.join(realRoot, "docs", "release", "README.md"), "utf8");
  for (const name of Object.keys(LABELS)) assert.ok(readme.includes(`\`${name}\``), name);
  for (const area of AREAS) assert.ok(readme.includes(area), area);
  const template = fs.readFileSync(path.join(realRoot, ".github", "pull_request_template.md"), "utf8");
  for (const name of Object.keys(LABELS)) assert.ok(template.includes(name), name);
  for (const heading of ["利用者向けの変更", "データ形式・移行", "結果が変わる", "known-limits", "取説", "検証"]) {
    assert.ok(template.includes(`## ${heading}`), heading);
  }
});

test("the data format is read from the data store's source", () => {
  assert.equal(typeof dataFormat(realRoot), "number");
  assert.ok(dataFormat(realRoot) >= 6);
});

test("without the PR links, the lines that stay carry no address and the parts to delete keep a bare number", () => {
  const prs = [
    pr(40, "形式を上げる", ["release:data"], "## 利用者向けの変更\n形式が上がります。\n## データ形式・移行\n1回流します。\n"),
    pr(41, "見えるもの", ["release:user"], "## 利用者向けの変更\n見えます。\n"),
    pr(42, "ラベルなし", []),
    pr(43, "内部の整理", ["release:internal"]),
  ];
  const text = draft(prs, { since: "2026-11-03", dataFormat: 6, prLinks: false });
  assert.doesNotMatch(text, /example\.test|\]\(/);
  const stays = text.split("## 未分類")[0];
  assert.doesNotMatch(stays, /#4\d/);
  assert.match(stays, /^- 見えます。$/m);
  assert.match(stays, /^- 形式が上がります。（データ形式・移行）$/m);
  assert.match(text, /^- ラベルなし #42$/m);
  assert.match(text, /^- 内部の整理 #43$/m);
  assert.match(draft(prs, { since: "2026-11-03", dataFormat: 6 }), /見えます。 \[#41\]\(https:\/\/example\.test\/pull\/41\)/);
});

test("the PR links are taken out of a written note and of the changelog, and nothing else", () => {
  const note = "# v2026.12.10.1\n\nデータ形式: 7\n\n## 更新前に必ず読む\n\nなし\n\n## 変更\n\n### 運用\n- 一つ目 [#1](https://example.test/pull/1) [#2](https://example.test/pull/2)\n- [取説](https://example.test/doc)を見ます #3\n";
  const bare = withoutPrLinks(note);
  assert.match(bare, /^- 一つ目$/m);
  assert.match(bare, /^- \[取説\]\(https:\/\/example\.test\/doc\)を見ます #3$/m);
  const notes = [{ file: "v2026.12.10.1.md", tag: "v2026.12.10.1", text: note }];
  assert.equal(changelog(notes, { prLinks: false }), withoutPrLinks(changelog(notes)));
  assert.doesNotMatch(changelog(notes, { prLinks: false }), /pull\//);
  assert.match(changelog(notes), /pull\/1/);
});
