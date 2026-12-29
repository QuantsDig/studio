import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { bundledProviders, carries, checkHosts, hostsOf, pluginNames, programHosts, REFERENCE_ONLY } from "./provider-hosts.mjs";
import { tmpDir } from "./test-tmp.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "provider-hosts.mjs");
const realRoot = path.resolve(path.dirname(script), "..");

/** A throwaway root: a make-dist.sh that bundles `names`, each with the given declaration and sources, and a privacy text. */
function fixture({ privacy, providers, crates = {} }) {
  const root = tmpDir("hosts-");
  fs.mkdirSync(path.join(root, "scripts"), { recursive: true });
  fs.mkdirSync(path.join(root, "docs/legal"), { recursive: true });
  fs.writeFileSync(path.join(root, "docs/legal/privacy.md"), privacy);
  const lines = [];
  for (const [name, { manifest = {}, files = {} }] of Object.entries(providers)) {
    const dir = path.join(root, "examples", `provider-${name}`);
    fs.mkdirSync(path.join(dir, "src"), { recursive: true });
    fs.writeFileSync(path.join(dir, "provider.json"), JSON.stringify({ name, version: "1.0.0", ...manifest }));
    for (const [file, text] of Object.entries(files)) fs.writeFileSync(path.join(dir, "src", file), text);
    lines.push(`p_${name.replace(/-/g, "_")}="$root/examples/provider-${name}"`);
  }
  for (const [file, text] of Object.entries(crates)) {
    fs.mkdirSync(path.dirname(path.join(root, "crates", file)), { recursive: true });
    fs.writeFileSync(path.join(root, "crates", file), text);
  }
  const plugins = Object.keys(providers).map((name) => `mkdir -p "$out/plugins/${name}"`);
  fs.writeFileSync(path.join(root, "scripts/make-dist.sh"), `#!/bin/sh\n# provider-notbundled is only a word here\n${lines.join("\n")}\n${plugins.join("\n")}\n`);
  return root;
}

test("a host in the table passes; one that is not in it is a gap that names the provider, the host and the file", () => {
  const files = { "gmo.rs": 'pub const BASE_URL: &str = "https://api.example.org/public";\n' };
  const ok = fixture({ privacy: "| a(api.example.org) |", providers: { a: { files } } });
  assert.deepEqual(checkHosts(ok), []);
  const gap = fixture({ privacy: "| nothing |", providers: { a: { files } } });
  const problems = checkHosts(gap);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /同梱の a が通信する api\.example\.org\(examples\/provider-a\/src\/gmo\.rs\)/);
});

test("`hosts` of the declaration and wss:// addresses count; tests.rs, this machine's address, .test and example.com do not", () => {
  const root = fixture({
    privacy: "",
    providers: {
      a: {
        manifest: { hosts: ["decl.example.org"] },
        files: {
          "ws.rs": 'const W: &str = "wss://stream.example.org/ws";\n',
          "tests.rs": 'let u = "https://only-in-tests.example.org";\n',
          "main.rs": '// "http://127.0.0.1:1/" "https://gmo.test/x" "http://example.com" "http://localhost:8"\n',
        },
      },
    },
  });
  assert.deepEqual(hostsOf("a", root).map((h) => h.host).sort(), ["decl.example.org", "stream.example.org"]);
});

test("a name that is only the end of a longer name is not the host (api.coin.z.com is not in forex-api.coin.z.com)", () => {
  assert.equal(carries("(GMO コイン: forex-api.coin.z.com など)", "api.coin.z.com"), false);
  assert.equal(carries("(GMO コイン: forex-api.coin.z.com など)", "forex-api.coin.z.com"), true);
  assert.equal(carries("宛先 api.coin.z.com。", "api.coin.z.com"), true);
  assert.equal(carries("宛先 api.coin.z.com.evil.example", "api.coin.z.com"), false);
  const root = fixture({
    privacy: "forex-api.coin.z.com など",
    providers: { c: { manifest: { hosts: ["api.coin.z.com"] } } },
  });
  assert.equal(checkHosts(root).length, 1);
});

test("only what make-dist.sh assigns is bundled; a root with none is a problem", () => {
  const root = fixture({ privacy: "", providers: { a: {}, "b-c": {} } });
  assert.deepEqual(bundledProviders(root), ["a", "b-c"]);
  const none = fixture({ privacy: "", providers: {} });
  assert.equal(checkHosts(none).length, 1);
});

test("this repository: the providers make-dist.sh bundles are gmo-fx and gmo-coin, and their hosts are in privacy.md", () => {
  assert.deepEqual(bundledProviders(realRoot), ["gmo-fx", "gmo-coin"]);
  assert.deepEqual(checkHosts(realRoot), []);
});

test("the command exits 1 on a gap and 0 when there is none", () => {
  const gap = fixture({ privacy: "", providers: { a: { manifest: { hosts: ["x.example.org"] } } } });
  const bad = spawnSync(process.execPath, [script, "check", gap], { encoding: "utf8" });
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /x\.example\.org/);
  const fine = fixture({ privacy: "x.example.org", providers: { a: { manifest: { hosts: ["x.example.org"] } } } });
  assert.equal(spawnSync(process.execPath, [script, "check", fine], { encoding: "utf8" }).status, 0);
});

test("the program's own hosts: a top-level `const X: &str = \"https://...\"` counts; a comment, a test, a function's string and a local address do not", () => {
  const root = fixture({
    privacy: "",
    providers: { a: {} },
    crates: {
      "cli/src/swaps.rs": [
        "/// the page (https://doc-only.example.org/x)",
        'const SOURCE: &str = "https://coin.example.org/api/v1/x";',
        'pub const PLACE: &str = "https://updates.example.org/";',
        'pub(crate) const LOCAL: &str = "http://127.0.0.1:9/";',
        'fn f() { let u = "https://in-function.example.org/"; }',
        '    const INDENTED: &str = "https://in-a-test-module.example.org/";',
      ].join("\n"),
      "cli/src/tests.rs": 'const T: &str = "https://only-in-tests.example.org/";\n',
      "cli/tests/it.rs": 'const T: &str = "https://integration-test.example.org/";\n',
    },
  });
  assert.deepEqual(programHosts(root).map((h) => h.host), ["coin.example.org", "updates.example.org"]);
  assert.equal(programHosts(root)[0].from, "crates/cli/src/swaps.rs");
});

test("a host the program calls that privacy.md does not carry is a gap that names the host and the file; a reference-only one is not", () => {
  const crates = {
    "cli/src/swaps.rs": 'const SOURCE: &str = "https://coin.example.org/api";\nconst SEEN: &str = "https://jpx-jquants.com/spec";\n',
  };
  const gap = checkHosts(fixture({ privacy: "", providers: { a: {} }, crates }));
  assert.equal(gap.length, 1);
  assert.match(gap[0], /本体が通信する coin\.example\.org\(crates\/cli\/src\/swaps\.rs\)/);
  assert.deepEqual(checkHosts(fixture({ privacy: "coin.example.org", providers: { a: {} }, crates })), []);
  assert.ok(REFERENCE_ONLY.has("jpx-jquants.com"));
});

test("this repository: the program's hosts include coin.z.com (fetch-fx-swaps) and api.jquants.com, and are all in privacy.md", () => {
  const hosts = programHosts(realRoot).map((h) => h.host);
  for (const h of ["coin.z.com", "api.jquants.com", "updates.quantsdig.com", "api.line.me"]) assert.ok(hosts.includes(h), h);
  assert.ok(!hosts.includes("jpx-jquants.com"));
});

test("make-dist lines that changed their shape cannot make the check pass with fewer providers: the plugins/ lines are read apart", () => {
  const root = fixture({ privacy: "", providers: { a: {}, b: {} } });
  assert.deepEqual(checkHosts(root), []);
  // One variable line takes another shape (the way a move of the sources would write it): `bundledProviders` loses it.
  const file = path.join(root, "scripts/make-dist.sh");
  fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace('p_b="$root/examples/provider-b"', 'p_b="$connectors/provider-b"'));
  assert.deepEqual(bundledProviders(root), ["a"]);
  const problems = checkHosts(root);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /scripts\/make-dist\.sh の plugins\/ の行\(a, b\)と、同梱として読めたプロバイダー\(a\)が違います/);
});

test("make-dist.ps1, when there is one, names the same providers as make-dist.sh", () => {
  const root = fixture({ privacy: "", providers: { a: {}, b: {} } });
  fs.writeFileSync(path.join(root, "scripts/make-dist.ps1"), "New-Item (Join-Path $OutDir 'plugins\\a')\nNew-Item (Join-Path $OutDir 'plugins\\b')\n");
  assert.deepEqual(checkHosts(root), []);
  fs.writeFileSync(path.join(root, "scripts/make-dist.ps1"), "New-Item (Join-Path $OutDir 'plugins\\a')\n");
  const problems = checkHosts(root);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /scripts\/make-dist\.ps1 の plugins\/ の行\(a\)と/);
  assert.deepEqual(pluginNames(root, "scripts/make-dist.ps1"), ["a"]);
  assert.equal(pluginNames(root, "scripts/missing.sh"), null);
});

test("the real tree: the plugins/ lines of make-dist.sh and .ps1 and the bundled providers are the same two names", () => {
  assert.deepEqual(pluginNames(realRoot).sort(), bundledProviders(realRoot).sort());
  assert.deepEqual(pluginNames(realRoot, "scripts/make-dist.ps1").sort(), bundledProviders(realRoot).sort());
  assert.deepEqual(bundledProviders(realRoot).sort(), ["gmo-coin", "gmo-fx"]);
});

test("--connectors-dir reads the sources from that directory; the declarations stay the tree's", () => {
  const root = fixture({ privacy: "| api.example.org |", providers: { a: { manifest: { hosts: ["decl.example.org"] } } } });
  // The tree holds the declaration only; the source is in another directory.
  const dir = tmpDir("hosts-connectors-");
  fs.mkdirSync(path.join(dir, "provider-a", "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "provider-a", "src", "main.rs"), 'const U: &str = "https://api.example.org/x";\nconst V: &str = "https://elsewhere.example.org/";\n');
  assert.deepEqual(hostsOf("a", root, dir).map((h) => h.host).sort(), ["api.example.org", "decl.example.org", "elsewhere.example.org"]);
  assert.match(hostsOf("a", root, dir).find((h) => h.host === "elsewhere.example.org").from, /provider-a\/src\/main\.rs \(connectors-dir\)/);
  const problems = checkHosts(root, dir);
  assert.equal(problems.length, 2);
  assert.match(problems.join("\n"), /decl\.example\.org/);
  assert.match(problems.join("\n"), /elsewhere\.example\.org/);
  // The command: the flag is read, a missing value is a usage error, and the real tree is fine with a copy of its sources.
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  assert.equal(run("check", root, "--connectors-dir", dir).status, 1);
  assert.equal(run("check", root, "--connectors-dir").status, 2);
  const real = tmpDir("hosts-real-");
  for (const name of bundledProviders(realRoot)) {
    const from = path.join(realRoot, "examples", `provider-${name}`, "src");
    if (!fs.existsSync(from)) continue;
    fs.cpSync(from, path.join(real, `provider-${name}`, "src"), { recursive: true });
  }
  if (fs.existsSync(path.join(real, "provider-gmo-fx"))) assert.deepEqual(checkHosts(realRoot, real), []);
});
