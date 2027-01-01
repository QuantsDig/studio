// docs/release/README.md names the flags of the scripts that build and check a release. A flag the document names and the
// script does not take is a step that cannot be done as written (the installer's script once lacked the flag that the
// document says is passed when the candidate is built). These tests hold the document and the scripts to each other.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const readme = read("docs/release/README.md");

// The sections of the document, by their `##` heading.
const sections = [];
for (const part of readme.split(/^(?=## )/m)) {
  const heading = part.split("\n", 1)[0];
  sections.push({ heading, body: part });
}

// A PowerShell script takes a flag `-Name` when its param block declares `$Name`; a shell or node script when it
// writes the flag `--name` (a case or an argument check).
const takes = (script, flag) => {
  const text = read(script);
  if (script.endsWith(".ps1")) return new RegExp(String.raw`\$${flag.slice(1)}\b`).test(text);
  return text.includes(flag);
};

test("a section headed by a script names only flags that script takes", () => {
  const checked = [];
  for (const { heading, body } of sections) {
    const m = heading.match(/`(scripts\/[A-Za-z0-9._-]+)`/);
    if (!m) continue;
    const script = m[1];
    assert.ok(fs.existsSync(path.join(root, script)), `${heading}: ${script} is not in the tree`);
    // Only the flags written as code (`-Flag` or `--flag`), not words in a sentence.
    const flags = new Set([...body.matchAll(/`(--?[A-Za-z][A-Za-z-]*)/g)].map((x) => x[1]));
    for (const flag of flags) {
      assert.ok(takes(script, flag), `${script} does not take ${flag}, which the section "${heading}" names`);
      checked.push(`${script} ${flag}`);
    }
  }
  // The installer's section is the one this test was made for: it is read, and it names the flags it should.
  for (const flag of ["-ConnectorsDir", "-Ledger", "-PublicCommit"]) {
    assert.ok(checked.includes(`scripts/make-installer.ps1 ${flag}`), `the installer's section does not name ${flag}: ${checked.join(", ")}`);
  }
});

test("the flag the document says is passed when the candidate is built is taken by every way of building one", () => {
  // docs/release/README.md, "タグと実物": the links of the kit are fixed to a public commit by passing it when the candidate is built.
  assert.match(readme, /`--public-commit <その commit>`/, "the document no longer names --public-commit where the candidate is built");
  const builders = [
    ["scripts/make-dist.sh", "--public-commit"],
    ["scripts/make-dist.ps1", "-PublicCommit"],
    ["scripts/make-installer.ps1", "-PublicCommit"],
  ];
  for (const [script, flag] of builders) assert.ok(takes(script, flag), `${script} does not take ${flag}`);
});

test("a way of building the handed-out Windows installer hands -PublicCommit on to make-dist.ps1", () => {
  // Taking the flag is not enough: it has to reach the script that writes the kit.
  const text = read("scripts/make-installer.ps1");
  assert.match(text, /\$makeDist\.PublicCommit\s*=\s*\$PublicCommit/);
});
