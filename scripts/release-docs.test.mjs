// docs/release/README.md names the flags of the scripts that build and check a release. A flag the document names and the
// script does not take is a step that cannot be done as written (the installer's script once lacked the flag that the
// document says is passed when the candidate is built). These tests hold the document and the scripts to each other.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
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

// "番号の書き方（3つの形）": one version is written in three forms (the tag, the app's version, the installer's and the place's).
// The table's example must be what the tools do with it, so that a tool that changes its form, or a document that drifts, fails here.
test("the three forms of a version in the document are what the tools read and write", () => {
  const tag = "v2027.01.01.1";
  const app = "2027.1.1+1";
  const place = "2027.1.1.1";
  const file = `QuantsDig-Setup-${place}.exe`;
  const table = readme.slice(readme.indexOf("### 番号の書き方"), readme.indexOf("## ", readme.indexOf("### 番号の書き方") + 4));
  for (const example of [tag, app, place, file]) assert.ok(table.includes(`\`${example}\``), `the table no longer shows ${example}`);

  // The conversions the document states, done the way it says.
  const toApp = (t) => { const m = t.match(/^v(\d{4})\.(\d{2})\.(\d{2})\.(\d+)$/); return `${+m[1]}.${+m[2]}.${+m[3]}+${+m[4]}`; };
  const toPlace = (a) => a.replace("+", ".");
  assert.equal(toApp(tag), app);
  assert.equal(toPlace(app), place);

  // Form 1: the tag. release-notes.mjs reads `vYYYY.MM.DD.N` only (month and day in two digits).
  const tagPattern = read("scripts/release-notes.mjs").match(/^const TAG = \/(.+)\/;$/m);
  assert.ok(tagPattern, "release-notes.mjs has no `const TAG = /.../;` line");
  const TAG = new RegExp(tagPattern[1]);
  assert.ok(TAG.test(tag));
  assert.ok(!TAG.test("v2027.1.1.1"), "the tag is read without the two digits of month and day");

  // Form 2: the app's version, made from the tag by the workflow (as an integer for the year, month, day and number, then `+N`).
  const workflow = read(".github/workflows/desktop.yml");
  assert.ok(workflow.includes(String.raw`'^v(\d{4})\.(\d{2})\.(\d{2})\.(\d+)$'`), "desktop.yml no longer reads the tag as vYYYY.MM.DD.N");
  assert.ok(workflow.includes(String.raw`"{0}.{1}.{2}+{3}" -f [int]$Matches[1], [int]$Matches[2], [int]$Matches[3], [int]$Matches[4]`), "desktop.yml no longer makes the app's version YYYY.M.D+N from the tag");

  // Form 3: the installer's name and the place's folder. make-installer.ps1 writes the `+` as a dot; installer-name.ps1 reads it back.
  assert.ok(read("scripts/make-installer.ps1").includes("'QuantsDig-Setup-' + ($Version -replace '\\+', '.')"), "make-installer.ps1 no longer names the installer from the app's version with `+` as a dot");
  assert.ok(read("scripts/installer-name.ps1").includes(String.raw`'^QuantsDig-Setup-(\d+\.\d+\.\d+)(?:\.(\d+))?(?:-noai)?\.exe$'`), "installer-name.ps1 no longer reads QuantsDig-Setup-YYYY.M.D.N.exe");

  // place-check.mjs records the version as the place's form, the app's version as the second form, the file as the installer's name.
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "release-docs-"));
  try {
    fs.mkdirSync(path.join(dir, place));
    fs.writeFileSync(path.join(dir, place, file), "installer");
    const run = (version) => spawnSync(process.execPath, [path.join(root, "scripts/place-check.mjs"), "record", "--place", dir, "--version", version, "--published", "2027-01-01"], { encoding: "utf8" });
    const ok = run(place);
    assert.equal(ok.status, 0, ok.stderr);
    const rec = JSON.parse(ok.stdout);
    assert.equal(rec.version, place);
    assert.equal(rec.app_version, app);
    assert.equal(rec.file, file);
    assert.notEqual(run("2027.01.01.1").status, 0, "place-check takes a version with zeros in the month and the day");
    assert.notEqual(run(app).status, 0, "place-check takes the app's form where the place's form is asked");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
