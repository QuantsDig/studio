import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { linked, render } from "./third-party-notices.mjs";

const metadata = {
  packages: [
    { id: "app", name: "app", source: null },
    { id: "a", name: "a", source: "registry" },
    { id: "b", name: "b", source: "registry" },
    { id: "only-dev", name: "only-dev", source: "registry" },
    { id: "only-build", name: "only-build", source: "registry" },
    { id: "other", name: "other", source: null },
  ],
  resolve: {
    root: null,
    nodes: [
      {
        id: "app",
        deps: [
          { pkg: "a", dep_kinds: [{ kind: null }] },
          { pkg: "only-dev", dep_kinds: [{ kind: "dev" }] },
          { pkg: "only-build", dep_kinds: [{ kind: "build" }] },
        ],
      },
      { id: "a", deps: [{ pkg: "b", dep_kinds: [{ kind: "build" }, { kind: null }] }] },
      { id: "b", deps: [{ pkg: "a", dep_kinds: [{ kind: null }] }] },
      { id: "only-dev", deps: [] },
      { id: "only-build", deps: [] },
      { id: "other", deps: [{ pkg: "only-dev", dep_kinds: [{ kind: null }] }] },
    ],
  },
};

test("what is linked is what the normal dependencies reach from the package named", () => {
  assert.deepEqual([...linked(metadata, "app")].sort(), ["a", "app", "b"]);
  assert.throws(() => linked(metadata, "none"));
  assert.deepEqual([...linked({ ...metadata, resolve: { ...metadata.resolve, root: "other" } }, null)].sort(), [
    "only-dev",
    "other",
  ]);
});

test("a component is listed once, a text once with all that carry it, and MPL names its source", () => {
  const of = (name, license, texts, kind = "crate") => ({
    kind,
    name,
    version: "1.0.0",
    license,
    where: `https://example.invalid/${name}`,
    source: `https://example.invalid/${name}/1.0.0`,
    texts,
  });
  const text = render([
    of("zed", "MIT", [{ file: "LICENSE", text: "Permission is hereby granted\r\n" }]),
    of("abc", "MIT", [{ file: "LICENSE-MIT", text: "Permission is hereby granted  \n\n" }]),
    of("abc", "MIT", [{ file: "LICENSE-MIT", text: "Permission is hereby granted  \n\n" }]),
    of("moz", "MPL-2.0", [{ file: "LICENSE", text: "Mozilla Public License Version 2.0" }]),
    of("bare", "Apache-2.0", []),
    of("react", "MIT", [{ file: "LICENSE", text: "MIT License, Meta" }], "npm"),
  ]);
  assert.match(text, /Components \(5\)/);
  assert.equal(text.match(/^abc 1\.0\.0 — MIT/gm).length, 1);
  assert.match(text, /^react 1\.0\.0 \(npm\) — MIT/m);
  // The two MIT texts differ only in line ends and trailing blanks: written once, under both.
  assert.equal(text.match(/Permission is hereby granted/g).length, 1);
  assert.match(text, /abc 1\.0\.0 \(LICENSE-MIT\)\nzed 1\.0\.0 \(LICENSE\)/);
  assert.match(text, /used unmodified[\s\S]*moz 1\.0\.0 — https:\/\/example\.invalid\/moz\/1\.0\.0/);
  assert.match(text, /ship no licence text of their own[\s\S]*bare 1\.0\.0 — Apache-2\.0/);
  // Without an MPL component the part is not written.
  assert.doesNotMatch(render([of("zed", "MIT", [])]), /Mozilla/);
});

test("--connector-source name=dir goes with --connectors-dir and is a name and a directory (checked before anything is read)", () => {
  const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "third-party-notices.mjs");
  const run = (...args) => spawnSync(process.execPath, [script, "--out", "/nonexistent/notices.txt", ...args], { encoding: "utf8" });
  for (const args of [["--connector-source", "gmo-fx=/x"], ["--connectors-dir", "/x", "--connector-source", "gmo-fx"], ["--connectors-dir", "/x", "--connector-source"]]) {
    const r = run(...args);
    assert.equal(r.status, 2, args.join(" "));
    assert.match(r.stderr, /--connector-source name=dir/);
  }
});
