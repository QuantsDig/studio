import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import crypto from "node:crypto";
import { DOCUMENTS, INSTALLER, checkInstaller, checkLegal, copyLegal, installerConsent, plain } from "./legal-docs.mjs";
import { tmpDir } from "./test-tmp.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "legal-docs.mjs");

/** A throwaway repo root with the two sources (the given texts), and an empty dist. */
function fixture(terms = "T\n", privacy = "P\n") {
  const root = tmpDir("legal-");
  fs.mkdirSync(path.join(root, "docs", "legal"), { recursive: true });
  if (terms !== null) fs.writeFileSync(path.join(root, "docs/legal/terms.md"), terms);
  if (privacy !== null) fs.writeFileSync(path.join(root, "docs/legal/privacy.md"), privacy);
  const out = path.join(root, "dist");
  fs.mkdirSync(out);
  return { root, out };
}

test("LICENSE and PRIVACY are the two sources, directly under the dist, and the check passes", () => {
  const { root, out } = fixture("T\n", "P\n");
  assert.deepEqual(copyLegal(out, root), ["LICENSE", "PRIVACY"]);
  assert.equal(fs.readFileSync(path.join(out, "LICENSE"), "utf8"), "T\n");
  assert.equal(fs.readFileSync(path.join(out, "PRIVACY"), "utf8"), "P\n");
  assert.deepEqual(checkLegal(out, root), []);
});

test("the check names a missing document and a changed one", () => {
  const { root, out } = fixture();
  copyLegal(out, root);
  fs.rmSync(path.join(out, "PRIVACY"));
  fs.writeFileSync(path.join(out, "LICENSE"), "changed");
  const problems = checkLegal(out, root);
  assert.equal(problems.length, 2);
  assert.match(problems[0], /LICENSE/);
  assert.match(problems[1], /PRIVACY/);
});

test("a dist without a source, or with an empty one, is not made", () => {
  const missing = fixture(null, "P");
  assert.throws(() => copyLegal(missing.out, missing.root), /ありません/);
  const { root, out } = fixture("T", "");
  assert.throws(() => copyLegal(out, root), /空です/);
  assert.throws(() => checkLegal(out, root), /空です/);
});

test("the command copies and checks, and exits 1 on a dist that lacks them", () => {
  const { root, out } = fixture();
  assert.equal(spawnSync("node", [script, "check", out, root]).status, 1);
  execFileSync("node", [script, "copy", out, root], { stdio: "pipe" });
  assert.equal(spawnSync("node", [script, "check", out, root]).status, 0);
});

test("the repository's own sources are there and a dist made from them passes", () => {
  const out = tmpDir("legal-dist-");
  assert.deepEqual(copyLegal(out), DOCUMENTS.map(({ name }) => name));
  assert.deepEqual(checkLegal(out), []);
});

const repo = path.resolve(path.dirname(script), "..");

test("the installer's text and versions are those of docs/legal", () => {
  assert.deepEqual(checkInstaller(), []);
  const { versions, text } = installerConsent();
  assert.match(versions, /^terms=\S+ privacy=\S+$/);
  // The mark is compared as one string by the installer and by the Service: no quote, no line end.
  assert.doesNotMatch(versions, /["\r\n$]/);
  assert.ok(text.includes("\n利用条件\n") && text.includes("\nデータの取り扱い\n"));
  assert.ok(!text.includes("\n---\n"), "the front matter is not shown");
  // The page is plain text: no mark of Markdown is left on it.
  assert.doesNotMatch(text, /^#|\*\*|`|^\|/m);
});

test("the installer's plain text drops the marks of Markdown and keeps every word in its order", () => {
  assert.equal(plain("# 題\n\n1. **目的**: `a.json` を読む\n\n| 宛先 | 止め方 |\n|---|:--|\n| x.example | 押さない |\n- 項\n"), "題\n\n1. 目的: a.json を読む\n\n宛先 / 止め方\nx.example / 押さない\n- 項\n");
  // The real documents: without the marks and the white space, the two are the same string.
  const bare = (s) => s.replace(/[#*`|/\-\s]/g, "");
  for (const { source } of DOCUMENTS) {
    const body = fs.readFileSync(path.join(repo, source), "utf8").replace(/^---\n[\s\S]*?\n---\n/, "");
    assert.equal(bare(plain(body)), bare(body), source);
    assert.ok(bare(body).length > 500, source);
  }
});

test("the installer's files that fell behind the sources are named", () => {
  const root = tmpDir("legal-");
  for (const { source } of DOCUMENTS) {
    fs.mkdirSync(path.dirname(path.join(root, source)), { recursive: true });
    fs.copyFileSync(path.join(repo, source), path.join(root, source));
  }
  for (const name of Object.values(INSTALLER)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.copyFileSync(path.join(repo, name), path.join(root, name));
  }
  assert.deepEqual(checkInstaller(root), []);
  const terms = path.join(root, DOCUMENTS[0].source);
  fs.writeFileSync(terms, fs.readFileSync(terms, "utf8").replace(/^version: .*$/m, "version: 2099-01-01"));
  assert.equal(checkInstaller(root).length, 2);
});

/** The template is Tauri's own (`@tauri-apps/cli` of desktop/package.json) with the blocks between `; QDS>>>` and `; QDS<<<` added.
 *  When the cli is raised, take its installer.nsi (crates/tauri-bundler/src/bundle/windows/nsis/ at the tag `tauri-cli-v<version>`),
 *  put the blocks back, and set the two values here. */
test("the installer's template is Tauri's with the marked blocks added", () => {
  const cli = JSON.parse(fs.readFileSync(path.join(repo, "desktop/package.json"), "utf8")).devDependencies["@tauri-apps/cli"];
  assert.equal(cli, "2.12.2");
  const template = fs.readFileSync(path.join(repo, INSTALLER.template), "utf8");
  const upstream = template.replace(/^; QDS>>>[\s\S]*?^; QDS<<<\n/gm, "").replace("FunctionEnd\n\n\nFunction CreateOrUpdateStartMenuShortcut", "FunctionEnd\n\nFunction CreateOrUpdateStartMenuShortcut");
  assert.equal(crypto.createHash("sha256").update(upstream).digest("hex"), "166f9677d42e81c7f712a1bf80d9d8c089c21d2967d8398474768b5eac14b494");
});
