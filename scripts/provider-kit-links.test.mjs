import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { FILES, render } from "./provider-kit.mjs";
import { PUBLIC_REPO, brokenLinks, headingSlug, headingsOf, releasePin, writeLinks } from "./provider-kit-links.mjs";
import { tmpDir } from "./test-tmp.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..");
const git = (cwd, ...args) => execFileSync("git", ["-C", cwd, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

test("a heading is given the id GitHub gives it", () => {
  assert.equal(headingSlug("4.22 暗号資産の1分足（crypto_bar_m1、2026-12-10）"), "422-暗号資産の1分足crypto_bar_m12026-12-10");
  assert.equal(headingSlug("3.1 `foo` bar"), "31-foo-bar");
  const found = headingsOf("# A\n```\n# not\n```\n## A\ntext\n");
  assert.deepEqual([...found.keys()], ["a", "a-1"]);
});

const kit = [
  ["docs/guide/a.md", "see [B](b.md#two), [spec](../spec/x.md#sec-one), [`code`](../spec/x.md), `[no](nowhere.md)` and [web](https://example.org/x)\n```\n[fence](nowhere.md)\n```\n"],
  ["docs/guide/b.md", "# B\n## Two\n"],
];
const repo = { "docs/spec/x.md": "# X\n## Sec one\n" };
const read = (file) => repo[file] ?? null;

test("a link to the kit stays, one outside is words or an address, code and fences are not links", () => {
  const plain = writeLinks(kit, read, null);
  assert.deepEqual(plain.problems, []);
  assert.match(plain.texts[0][1], /\[B\]\(b\.md#two\)/);
  assert.match(plain.texts[0][1], /spec（QuantsDig Studio のリポジトリの docs\/spec\/x\.md、「Sec one」の節）/);
  assert.match(plain.texts[0][1], /`code`（QuantsDig Studio のリポジトリの docs\/spec\/x\.md）/);
  assert.match(plain.texts[0][1], /`\[no\]\(nowhere\.md\)`/);
  assert.match(plain.texts[0][1], /\[fence\]\(nowhere\.md\)/);
  assert.deepEqual(plain.outside, ["docs/spec/x.md"]);
  const pinned = writeLinks(kit, read, { sha: "a".repeat(40), base: `${PUBLIC_REPO}/blob/${"a".repeat(40)}/` });
  assert.match(pinned.texts[0][1], new RegExp(`\\[spec\\]\\(${PUBLIC_REPO}/blob/a{40}/docs/spec/x\\.md#sec-one\\)`));
  const one = writeLinks(kit, read, null, true);
  assert.match(one.texts[0][1], /B（この文書の中の docs\/guide\/b\.md、「Two」の節）/);
  assert.deepEqual(brokenLinks(plain.texts), []);
  assert.deepEqual(brokenLinks(one.texts, true), []);
});

test("an English text gets English words", () => {
  const texts = [["docs/guide/a.en.md", "[spec](../spec/x.md#sec-one) and [docs/spec/x.md](../spec/x.md)\n"]];
  const { texts: out } = writeLinks(texts, read, null);
  assert.match(out[0][1], /spec \(docs\/spec\/x\.md in the QuantsDig Studio repository, section "Sec one"\)/);
  assert.match(out[0][1], /docs\/spec\/x\.md \(in the QuantsDig Studio repository\)/);
});

test("a heading or a file that is not there is a problem, in either form, and the written text is never silently changed", () => {
  const broken = [["docs/guide/a.md", "[x](../spec/x.md#nope) [y](../spec/gone.md) [z](b.md#nope)\n"], ["docs/guide/b.md", "# B\n"]];
  for (const pin of [null, { sha: "b".repeat(40), base: "https://example.org/" }]) {
    const { problems, texts } = writeLinks(broken, read, pin);
    assert.equal(problems.length, 3, problems.join("\n"));
    assert.match(problems[0], /docs\/guide\/a\.md:1 \.\.\/spec\/x\.md#nope: docs\/spec\/x\.md has no heading #nope/);
    assert.match(problems[1], /no such file/);
    assert.equal(texts[0][1], broken[0][1]);
  }
  assert.equal(brokenLinks(broken).length, 3);
});

test("the repository's check of the English editions is not left in a text of the kit", () => {
  const texts = [
    ["a.md", "# A\n"],
    ["a.en.md", "English edition of [A](a.md) (the Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when it changed after this text was written). Next.\n"],
    ["b.en.md", "The Japanese text is the original; `node scripts/i18n-sync.mjs check` reports when the Japanese changed after this text was written. Some.\n"],
    ["c.en.md", "Right. `node scripts/i18n-sync.mjs check` reports when the Japanese changed after this text was written.\n"],
  ];
  const { texts: out, problems } = writeLinks(texts, read, null);
  assert.deepEqual(problems, []);
  assert.equal(out[1][1], "English edition of [A](a.md) (the Japanese text is the original). Next.\n");
  assert.equal(out[2][1], "The Japanese text is the original. Some.\n");
  assert.equal(out[3][1], "Right.\n");
  const other = writeLinks([["d.en.md", "Run `node scripts/i18n-sync.mjs stamp` now.\n"]], read, null);
  assert.match(other.problems[0], /still names the repository's check/);
});

/** A repository of its own with the kit's files and the files they link to, as the build reads them. */
function copyOfTheRepo(commit = true) {
  const dir = tmpDir("kit-links-");
  const { outside } = render(repoRoot);
  for (const file of [...FILES, ...outside]) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.copyFileSync(path.join(repoRoot, file), path.join(dir, file));
  }
  if (commit) {
    git(dir, "init", "-q");
    git(dir, "add", "-A");
    git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "kit");
  }
  return dir;
}

test("the kit of this tree has no link that does not open, in the files and in provider-kit.md", () => {
  const plain = render(repoRoot);
  assert.equal(plain.pin, null);
  assert.deepEqual(brokenLinks(plain.files), []);
  assert.deepEqual(brokenLinks(plain.one, true), []);
  assert.ok(plain.outside.includes("docs/spec/data.md"), plain.outside.join(" "));
  for (const [, text] of [...plain.files, ...plain.one]) {
    assert.ok(!text.includes("i18n-sync.mjs"));
    assert.ok(!text.includes(PUBLIC_REPO) && !/[0-9a-f]{40}/.test(text), "no address and no commit in the words form");
  }
});

test("the addresses of a commit are written only when the builder names it, and the commit is checked from the local git alone", () => {
  const dir = copyOfTheRepo();
  const head = git(dir, "rev-parse", "HEAD");
  // By default: words, and the tags are not looked at.
  assert.equal(releasePin(dir, undefined), null);
  git(dir, "tag", "v2026.12.31.7");
  assert.equal(releasePin(dir, undefined), null, "a release tag does not make addresses");
  assert.equal(render(dir).pin, null);
  // Named: it is HEAD, the tree has no changes.
  const pin = releasePin(dir, head);
  assert.deepEqual(pin, { sha: head, base: `${PUBLIC_REPO}/blob/${head}/` });
  const made = render(dir, head);
  const all = made.files.map(([, t]) => t).join("\n");
  assert.ok(all.includes(`${PUBLIC_REPO}/blob/${head}/docs/spec/data.md`));
  assert.deepEqual(brokenLinks(made.files), []);
  assert.deepEqual(brokenLinks(made.one, true), []);
  // A commit that does not fit stops with the reason; it is never quietly words.
  assert.throws(() => releasePin(dir, head.slice(0, 8)), /40 hex digits/);
  assert.throws(() => releasePin(dir, head.toUpperCase()), /40 hex digits/);
  assert.throws(() => releasePin(dir, "0".repeat(40)), /is not HEAD/);
  fs.appendFileSync(path.join(dir, "docs/spec/data.md"), "\nchanged\n");
  assert.throws(() => render(dir, head), /the tree has changes/);
  assert.equal(render(dir).pin, null, "words need no commit");
});

test("the same commit and the same naming make the same bytes, with a release tag on it or without", () => {
  const dir = copyOfTheRepo();
  const head = git(dir, "rev-parse", "HEAD");
  const kit = path.join(here, "provider-kit.mjs");
  const build = (name, ...args) => {
    const out = path.join(tmpDir("kit-out-"), name);
    execFileSync("node", [kit, "build", "--root", dir, "--out", out, ...args], { stdio: "pipe" });
    return out;
  };
  const list = (out) => {
    const found = [];
    const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).forEach((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : found.push(path.relative(out, path.join(d, e.name)))));
    walk(out);
    return found.sort().map((f) => [f, fs.readFileSync(path.join(out, f), "utf8")]);
  };
  const wordsBefore = list(build("w1"));
  const pinnedBefore = list(build("p1", "--public-commit", head));
  git(dir, "tag", "v2026.12.31.1");
  git(dir, "tag", "another");
  assert.deepEqual(list(build("w2")), wordsBefore);
  assert.deepEqual(list(build("p2", "--public-commit", head)), pinnedBefore);
  // Words: no address and no commit anywhere, in the files or in provider-kit.md (and its head names no commit).
  for (const [name, text] of wordsBefore) {
    assert.ok(!text.includes(PUBLIC_REPO) && !text.includes(head.slice(0, 8)), name);
  }
  const wordsOne = wordsBefore.find(([name]) => name === "provider-kit.md")[1];
  assert.match(wordsOne, /^この QuantsDig の配布物に同梱。次の \d+ 個/m);
  // Addresses: the commit is named in provider-kit.md.
  const pinnedOne = pinnedBefore.find(([name]) => name === "provider-kit.md")[1];
  assert.match(pinnedOne, new RegExp(`QuantsDig ${head.slice(0, 8)} に同梱`));
  assert.ok(pinnedOne.includes(`${PUBLIC_REPO}/blob/${head}/docs/spec/data.md`));
});

test("a build that is not in a git checkout is words, and cannot be asked for addresses", () => {
  const dir = copyOfTheRepo(false);
  assert.equal(render(dir).pin, null);
  assert.throws(() => render(dir, "a".repeat(40)), /not a git checkout/);
});

test("a heading that was changed is found, and the build stops before it writes anything", () => {
  for (const named of [false, true]) {
    const dir = copyOfTheRepo();
    const file = path.join(dir, "docs/spec/data.md");
    const text = fs.readFileSync(file, "utf8");
    const heading = text.split("\n").find((line) => /^### 4\.13 /.test(line));
    assert.ok(heading, "data.md has the heading the spec links to");
    fs.writeFileSync(file, text.replace(heading, heading.replace("4.13", "4.13a")));
    git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "heading");
    const head = git(dir, "rev-parse", "HEAD");
    assert.throws(() => render(dir, named ? head : undefined), (error) => /docs\/spec\/provider\.md:\d+ data\.md#413-.*has no heading #413-/.test(error.message), String(named));
    const out = path.join(tmpDir("kit-out-"), "kit");
    assert.throws(() => execFileSync("node", [path.join(here, "provider-kit.mjs"), "build", "--root", dir, "--out", out, ...(named ? ["--public-commit", head] : [])], { stdio: "pipe" }));
    assert.ok(!fs.existsSync(out), "nothing is written");
  }
});

test("a file that is on disk and not in the named commit is a problem for the build with addresses (its address would not open)", () => {
  const dir = copyOfTheRepo();
  fs.copyFileSync(path.join(repoRoot, "docs/spec/live.md"), path.join(dir, "docs/spec/ignored.md"));
  fs.writeFileSync(path.join(dir, ".gitignore"), "docs/spec/ignored.md\n");
  fs.appendFileSync(path.join(dir, "docs/spec/provider.md"), "\n[x](ignored.md)\n");
  git(dir, "add", "-A");
  git(dir, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "link");
  assert.equal(render(dir).pin, null, "as words it is found on disk");
  assert.throws(() => render(dir, git(dir, "rev-parse", "HEAD")), /docs\/spec\/provider\.md:\d+ ignored\.md: no such file/);
});
