import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { FILES, combine, problems } from "./provider-kit.mjs";
import { tmpDir } from "./test-tmp.mjs";

test("the texts of the kit carry none of the project's own notes", () => {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  for (const name of FILES) {
    assert.deepEqual(problems(name, fs.readFileSync(path.join(root, name), "utf8")), []);
  }
});

test("a quote, a thread or a design path is refused, with its line", () => {
  const found = problems("a.md", "ok\n決めた（ユーザー「こうして」）\n【周辺接続】が見た\ndesign/2026-12-01-x/README.md");
  assert.equal(found.length, 3);
  assert.match(found[0], /^a\.md:2: a quote of the user/);
  assert.match(found[1], /^a\.md:3: a thread of the work/);
  assert.match(found[2], /^a\.md:4: a path of the design notes/);
});

test("the labels of the spec are not notes", () => {
  assert.deepEqual(problems("s.md", "【予約】【提案】【事実】 ユーザーが止めた"), []);
});

test("one file carries every text in order, code in fences", () => {
  const one = combine([["x/A.md", "# A\n"], ["x/p.py", "print(1)\n"]], "v1");
  assert.match(one, /QuantsDig v1 に同梱/);
  assert.ok(one.indexOf("<!-- file: x/A.md -->") < one.indexOf("<!-- file: x/p.py -->"));
  assert.match(one, /```python\nprint\(1\)\n```/);
});

test("build writes the repository's paths and refuses a directory that exists", async () => {
  const { execFileSync } = await import("node:child_process");
  const script = fileURLToPath(new URL("./provider-kit.mjs", import.meta.url));
  const out = path.join(tmpDir("kit-"), "provider-kit");
  execFileSync("node", [script, "build", "--out", out]);
  for (const name of FILES) assert.ok(fs.existsSync(path.join(out, name)), name);
  assert.ok(fs.statSync(path.join(out, "provider-kit.md")).size > 50_000);
  // The user follows the commands written in the texts handed out, from the kit and not from the source
  // tree: every `python3 examples/…/x.py` of a text is a file the kit carries (and provider-kit.md carries it
  // too). The series README names pit_check.py; a command whose file is missing ends in Python's own exit
  // code 2, which pit_check.py also uses for "no failure, something untested".
  const combined = fs.readFileSync(path.join(out, "provider-kit.md"), "utf8");
  const programs = new Set();
  for (const name of FILES.filter((file) => file.endsWith(".md"))) {
    const text = fs.readFileSync(path.join(out, name), "utf8");
    for (const match of text.matchAll(/^\s*python3 (?:-B )?(examples\/provider-[^\s]+\.py)\b/gm)) programs.add(match[1]);
  }
  assert.ok(programs.has("examples/provider-series/pit_check.py"), [...programs].join(" "));
  for (const program of programs) {
    assert.ok(fs.existsSync(path.join(out, program)), `${program} is named in a text but not in the kit`);
    assert.ok(combined.includes(`<!-- file: ${program} -->`), `${program} is not in provider-kit.md`);
  }
  assert.throws(() => execFileSync("node", [script, "build", "--out", out], { stdio: "pipe" }));
});
