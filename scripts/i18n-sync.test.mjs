import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { digest, editions, problemsOf, stamp } from "./i18n-sync.mjs";
import { tmpDir } from "./test-tmp.mjs";

function tree() {
  const root = tmpDir("i18n-");
  fs.mkdirSync(path.join(root, "docs", "guide"), { recursive: true });
  fs.writeFileSync(path.join(root, "docs", "guide", "A.md"), "# 日本語\n");
  fs.writeFileSync(path.join(root, "docs", "guide", "A.en.md"), "# English\n");
  return root;
}

test("the editions of this repository are as new as their originals", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const files = editions(root);
  assert.ok(files.length >= 2, files.join(" "));
  for (const file of files) assert.deepEqual(problemsOf(root, file), []);
});

test("a text with no stamp is refused, and stamp writes one that holds", () => {
  const root = tree();
  const en = path.join(root, "docs", "guide", "A.en.md");
  assert.match(problemsOf(root, en)[0], /first line must be/);
  stamp(en);
  assert.deepEqual(problemsOf(root, en), []);
  assert.match(fs.readFileSync(en, "utf8"), /^<!-- i18n: source=A\.md sha256=[0-9a-f]{12} -->\n# English\n$/);
});

test("an edit of the original is found, in either line ending, and a new stamp clears it", () => {
  const root = tree();
  const en = path.join(root, "docs", "guide", "A.en.md");
  stamp(en);
  const ja = path.join(root, "docs", "guide", "A.md");
  fs.writeFileSync(ja, "# 日本語\n".replace(/\n/g, "\r\n"));
  assert.deepEqual(problemsOf(root, en), [], "line endings alone are not a change");
  fs.writeFileSync(ja, "# 日本語\n直した\n");
  const found = problemsOf(root, en);
  assert.equal(found.length, 1);
  assert.match(found[0], /A\.md changed after this text was written/);
  assert.match(found[0], /stamp docs\/guide\/A\.en\.md/);
  stamp(en);
  assert.deepEqual(problemsOf(root, en), []);
});

test("a stamp that names another original, or one that is missing, is refused", () => {
  const root = tree();
  const en = path.join(root, "docs", "guide", "A.en.md");
  fs.writeFileSync(en, `<!-- i18n: source=B.md sha256=${digest("x")} -->\n# English\n`);
  assert.match(problemsOf(root, en)[0], /original B\.md is not next to it/);
  fs.writeFileSync(path.join(root, "docs", "guide", "B.md"), "x");
  assert.match(problemsOf(root, en)[0], /must be A\.md, not B\.md/);
});
