// The part of scripts/make-dist.sh that decides what the dist carries of the shipped providers
// (gmo-fx, gmo-coin): a tree without their sources stops unless `--without-connectors` is given or
// `--connectors-dir <dir>` names the sources, a dist made without them says so, and nothing else changes. The builds are stood in for by
// small programs (cargo, npm, node) that only write the files the script copies, so the test
// runs in seconds and builds nothing.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { tmpDir } from "./test-tmp.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "make-dist.sh");

const CARGO = `#!/bin/sh
echo "cargo $*" >> "$LOG"
dir=
manifest=
while [ "$#" -gt 0 ]; do
    [ "$1" = --manifest-path ] && manifest=$2
    shift
done
t=$CARGO_TARGET_DIR/release
mkdir -p "$t"
case "$manifest" in
    *provider-gmo-fx*|*make-dist-gmo-fx*) echo stub > "$t/qrp-provider-gmo-fx" ;;
    *provider-gmo-coin*) echo stub > "$t/qrp-provider-gmo-coin" ;;
    *) : > "$t/quantsdig"; : > "$t/qrp" ;;
esac
`;
const NPM = `#!/bin/sh
echo "npm $*" >> "$LOG"
case "$*" in
    "run --prefix "*) p=$3; mkdir -p "$p/dist"; : > "$p/dist/index.html" ;;
esac
`;
// node <script> ... [--out FILE|DIR]: writes what was asked for; \`copy\`/\`check\` of legal-docs write nothing.
// scripts/dist-check.mjs is the real one (REAL_NODE): what it writes and checks is what the tests look at.
const NODE = `#!/bin/sh
echo "node $*" >> "$LOG"
case "$1" in */dist-check.mjs) exec "$REAL_NODE" "$@" ;; esac
prev=
for a in "$@"; do
    if [ "$prev" = --out ]; then
        case "$a" in */provider-kit) mkdir -p "$a" ;; *) : > "$a" ;; esac
    fi
    prev=$a
done
`;

/** A git tree with make-dist.sh, with or without the sources of the two connectors, and the three stand-in programs. */
function fixture({ sources }) {
  const dir = fs.realpathSync(tmpDir("make-dist-"));
  const root = path.join(dir, "tree");
  fs.mkdirSync(path.join(root, "scripts"), { recursive: true });
  fs.copyFileSync(script, path.join(root, "scripts/make-dist.sh"));
  fs.copyFileSync(path.join(path.dirname(script), "dist-check.mjs"), path.join(root, "scripts/dist-check.mjs"));
  fs.writeFileSync(path.join(root, "Cargo.toml"), "");
  if (sources) {
    for (const name of ["gmo-fx", "gmo-coin"]) {
      const d = path.join(root, "examples", `provider-${name}`);
      fs.mkdirSync(d, { recursive: true });
      fs.writeFileSync(path.join(d, "Cargo.toml"), "");
      fs.writeFileSync(path.join(d, "provider.json"), "{}");
    }
  } else {
    // What a tree that keeps the sources elsewhere may still hold: the declarations.
    for (const name of ["gmo-fx", "gmo-coin"]) {
      const d = path.join(root, "examples", `provider-${name}`);
      fs.mkdirSync(d, { recursive: true });
      fs.writeFileSync(path.join(d, "provider.json"), "{}");
    }
  }
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  for (const [name, text] of [["cargo", CARGO], ["npm", NPM], ["node", NODE]]) {
    fs.writeFileSync(path.join(bin, name), text, { mode: 0o755 });
  }
  const git = (...args) =>
    spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: root, encoding: "utf8" });
  git("init", "-q");
  git("add", "-A");
  assert.equal(git("commit", "-q", "-m", "t").status, 0);
  return { dir, root, bin, log: path.join(dir, "log.txt") };
}

function run(f, args, extraEnv = {}) {
  const out = path.join(f.dir, "out");
  fs.writeFileSync(f.log, "");
  const r = spawnSync("sh", ["scripts/make-dist.sh", out, ...args], {
    cwd: f.root,
    encoding: "utf8",
    env: { ...process.env, ...extraEnv, PATH: `${f.bin}:${process.env.PATH}`, LOG: f.log, REAL_NODE: process.execPath, CARGO_TARGET_DIR: path.join(f.dir, "target") },
  });
  return { ...r, out, log: fs.readFileSync(f.log, "utf8") };
}

test("a tree without the connectors' sources stops, builds nothing, and says how to ask for a dist without them", () => {
  const f = fixture({ sources: false });
  const r = run(f, []);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /the source of the connector\(s\) gmo-fx, gmo-coin is not in this tree/);
  assert.match(r.stderr, /make-dist\.sh .*out --without-connectors/);
  assert.equal(r.log, "", "nothing is built before the stop");
  assert.equal(fs.existsSync(r.out), false);
});

test("--without-connectors on such a tree makes the dist: no program, no declaration, one line and one file that name what is missing", () => {
  const f = fixture({ sources: false });
  const r = run(f, ["--without-connectors"]);
  assert.equal(r.status, 0, r.stderr);
  assert.ok(fs.existsSync(path.join(r.out, "quantsdig")));
  assert.ok(fs.existsSync(path.join(r.out, "web/index.html")));
  assert.ok(fs.existsSync(path.join(r.out, "BUILD_ID")));
  for (const gone of ["qrp-provider-gmo-fx", "qrp-provider-gmo-coin", "plugins"]) {
    assert.equal(fs.existsSync(path.join(r.out, gone)), false, gone);
  }
  assert.equal(fs.readFileSync(path.join(r.out, "connectors-not-included.txt"), "utf8"), "connectors not included: gmo-fx, gmo-coin\n");
  assert.match(r.stderr, /make-dist: connectors not included: gmo-fx, gmo-coin/);
  assert.doesNotMatch(r.log, /provider-gmo/, "the connectors are not built");
  assert.match(r.log, /third-party-notices\.mjs --out .*THIRD-PARTY-NOTICES\.txt --without-connectors/);
});

test("a tree with the sources builds and carries them as before, with no flag and no mark", () => {
  const f = fixture({ sources: true });
  const r = run(f, []);
  assert.equal(r.status, 0, r.stderr);
  for (const there of ["qrp-provider-gmo-fx", "qrp-provider-gmo-coin", "plugins/gmo-fx/provider.json", "plugins/gmo-coin/provider.json"]) {
    assert.ok(fs.existsSync(path.join(r.out, there)), there);
  }
  assert.equal(fs.existsSync(path.join(r.out, "connectors-not-included.txt")), false);
  assert.doesNotMatch(r.stderr, /connectors not included/);
  assert.match(r.log, /provider-gmo-fx\/Cargo\.toml/);
  assert.match(r.log, /provider-gmo-coin\/Cargo\.toml/);
  assert.doesNotMatch(r.log, /--without-connectors/);
});

test("the flag is the only way: it is not read from the environment, and an unknown flag still fails", () => {
  const f = fixture({ sources: false });
  fs.writeFileSync(f.log, "");
  const r = spawnSync("sh", ["scripts/make-dist.sh", path.join(f.dir, "out")], {
    cwd: f.root,
    encoding: "utf8",
    env: { ...process.env, PATH: `${f.bin}:${process.env.PATH}`, LOG: f.log, CARGO_TARGET_DIR: path.join(f.dir, "t"), QDS_WITHOUT_CONNECTORS: "1", WITHOUT_CONNECTORS: "1" },
  });
  assert.equal(r.status, 1);
  const bad = run(f, ["--without-connector"]);
  assert.equal(bad.status, 2);
});

// --- --connectors-dir: the declarations are the tree's, the sources are in another directory ---

const DECLARED = { "gmo-fx": "0.6.6", "gmo-coin": "0.3.0" };
const declaration = (name, version = DECLARED[name]) => `${JSON.stringify({ name, version, protocol: { min: "0.2", max: "0.2" } }, null, 2)}\n`;

/** A tree that holds the declarations only, and a directory beside it with the sources (a git checkout when `git`). */
function split({ git = false } = {}) {
  const dir = fs.realpathSync(tmpDir("make-dist-split-"));
  const root = path.join(dir, "tree");
  const src = path.join(dir, "connectors");
  fs.mkdirSync(path.join(root, "scripts"), { recursive: true });
  fs.copyFileSync(script, path.join(root, "scripts/make-dist.sh"));
  fs.copyFileSync(path.join(path.dirname(script), "dist-check.mjs"), path.join(root, "scripts/dist-check.mjs"));
  fs.writeFileSync(path.join(root, "Cargo.toml"), "");
  for (const name of Object.keys(DECLARED)) {
    fs.mkdirSync(path.join(root, "examples", `provider-${name}`), { recursive: true });
    fs.writeFileSync(path.join(root, "examples", `provider-${name}`, "provider.json"), declaration(name));
    fs.mkdirSync(path.join(src, `provider-${name}`, "src"), { recursive: true });
    fs.writeFileSync(path.join(src, `provider-${name}`, "Cargo.toml"), `[package]\nname = "qrp-provider-${name}"\nversion = "${DECLARED[name]}"\n\n[dependencies]\nversion = "9"\n`);
    fs.writeFileSync(path.join(src, `provider-${name}`, "Cargo.lock"), `lock of ${name}\n`);
    fs.writeFileSync(path.join(src, `provider-${name}`, "provider.json"), declaration(name));
  }
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  for (const [name, text] of [["cargo", CARGO], ["npm", NPM], ["node", NODE]]) fs.writeFileSync(path.join(bin, name), text, { mode: 0o755 });
  const at = (cwd) => (...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd, encoding: "utf8" });
  const tree = at(root);
  tree("init", "-q");
  tree("add", "-A");
  assert.equal(tree("commit", "-q", "-m", "t").status, 0);
  let commit = null;
  if (git) {
    const g = at(src);
    g("init", "-q");
    g("add", "-A");
    assert.equal(g("commit", "-q", "-m", "c").status, 0);
    commit = g("rev-parse", "HEAD").stdout.trim();
  }
  return { dir, root, src, bin, log: path.join(dir, "log.txt"), commit };
}

test("--connectors-dir: a tree with the declarations only builds from the sources in the directory and carries them, with connectors.json", () => {
  const f = split({ git: true });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 0, r.stderr);
  for (const there of ["qrp-provider-gmo-fx", "qrp-provider-gmo-coin", "plugins/gmo-fx/provider.json", "plugins/gmo-coin/provider.json", "connectors.json"]) {
    assert.ok(fs.existsSync(path.join(r.out, there)), there);
  }
  assert.equal(fs.existsSync(path.join(r.out, "connectors-not-included.txt")), false);
  assert.equal(fs.readFileSync(path.join(r.out, "plugins/gmo-fx/provider.json"), "utf8"), declaration("gmo-fx"), "the declaration is the tree's");
  assert.match(r.log, new RegExp(`--manifest-path ${f.src}/provider-gmo-fx/Cargo\\.toml`));
  assert.match(r.log, new RegExp(`--manifest-path ${f.src}/provider-gmo-coin/Cargo\\.toml`));
  assert.match(r.log, new RegExp(`third-party-notices\\.mjs --out .*THIRD-PARTY-NOTICES\\.txt --connectors-dir ${f.src}`));
  assert.match(r.log, /dist-check\.mjs check .* --require gmo-fx,gmo-coin --build-id /);
  const recorded = JSON.parse(fs.readFileSync(path.join(r.out, "connectors.json"), "utf8"));
  assert.equal(recorded.host_build, fs.readFileSync(path.join(r.out, "BUILD_ID"), "utf8").trim());
  assert.deepEqual(recorded.connectors.map((c) => [c.name, c.version, c.source.commit, c.source.dirty]), [
    ["gmo-coin", "0.3.0", f.commit, false],
    ["gmo-fx", "0.6.6", f.commit, false],
  ]);
  assert.match(r.stderr, /dist-check: ok \(gmo-coin, gmo-fx, connectors\.json\)/);
});

function sourcesFile(f, names) {
  const file = path.join(f.dir, "connector-sources.json");
  const ledger = {
    studio_commit: null,
    assembled_in: { kind: "work-dir", commit: "work-dir-commit" },
    connectors: names.map((name) => ({ name, parts: [{ part: "public", repo: "providers", commit: "b".repeat(40), tree_sha256: "c".repeat(64) }] })),
  };
  fs.writeFileSync(file, `${JSON.stringify(ledger, null, 2)}\n`);
  return file;
}

test("--connector-sources: the dist carries the ledger, connectors.json records its hash, and the check asks for it", () => {
  const f = split();
  const r = run(f, ["--connectors-dir", f.src, "--connector-sources", sourcesFile(f, ["gmo-fx", "gmo-coin"])]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.log, /dist-check\.mjs check .* --require gmo-fx,gmo-coin --build-id .* --require-sources/);
  const recorded = JSON.parse(fs.readFileSync(path.join(r.out, "connectors.json"), "utf8"));
  assert.equal(recorded.sources.file, "connector-sources.json");
  assert.ok(fs.existsSync(path.join(r.out, "connector-sources.json")));
  assert.match(r.stderr, /dist-check: ok/);
  // Without the flag the dist is the one it was.
  const g = split();
  const plain = run(g, ["--connectors-dir", g.src]);
  assert.equal(plain.status, 0, plain.stderr);
  assert.equal("sources" in JSON.parse(fs.readFileSync(path.join(plain.out, "connectors.json"), "utf8")), false);
  assert.equal(fs.existsSync(path.join(plain.out, "connector-sources.json")), false);
});

test("--connector-sources goes only with --connectors-dir, needs a file, and a ledger that leaves a connector out stops the make", () => {
  const f = split();
  const file = sourcesFile(f, ["gmo-fx", "gmo-coin"]);
  const alone = run(f, ["--connector-sources", file]);
  assert.equal(alone.status, 2);
  assert.match(alone.stderr, /goes with --connectors-dir/);
  assert.equal(run(f, ["--connectors-dir", f.src, "--connector-sources", path.join(f.dir, "nowhere.json")]).status, 2);
  assert.equal(run(f, ["--connectors-dir", f.src, "--connector-sources"]).status, 2);
  const short = run(f, ["--connectors-dir", f.src, "--connector-sources", sourcesFile(f, ["gmo-fx"])]);
  assert.equal(short.status, 1);
  assert.match(short.stderr, /gmo-coin is built from the connectors' sources and is not in it/);
});

test("--connectors-dir: a source that is not there stops before any build", () => {
  const f = split();
  fs.rmSync(path.join(f.src, "provider-gmo-coin"), { recursive: true });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /the source of the connector\(s\) gmo-coin is not in .*connectors \(provider-<name>\/Cargo\.toml\)/);
  assert.equal(r.log, "");
  assert.equal(fs.existsSync(r.out), false);
});

test("--connectors-dir: a declaration that differs by one byte from the tree's stops before any build", () => {
  const f = split();
  fs.appendFileSync(path.join(f.src, "provider-gmo-fx", "provider.json"), " ");
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /provider-gmo-fx\/provider\.json is not the declaration of this tree/);
  assert.equal(r.log, "");
});

test("--connectors-dir: a Cargo.toml whose version is not the declaration's stops before any build (a version in another table does not count)", () => {
  const f = split();
  fs.writeFileSync(path.join(f.src, "provider-gmo-coin", "Cargo.toml"), '[package]\nname = "x"\nversion = "0.3.1"\n\n[dependencies]\nversion = "0.3.0"\n');
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /gmo-coin: the version of .*Cargo\.toml \(0\.3\.1\) is not the declaration's \(0\.3\.0\)/);
  assert.equal(r.log, "");
});

test("--connectors-dir: a directory that is a checkout with changes stops before any build", () => {
  const f = split({ git: true });
  fs.writeFileSync(path.join(f.src, "provider-gmo-fx", "Cargo.lock"), "changed\n");
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /has changes; commit or remove them first/);
  assert.equal(r.log, "");
});

test("--connectors-dir cannot be given with --without-connectors, needs an existing directory, and is not read from the environment", () => {
  const f = split();
  const both = run(f, ["--connectors-dir", f.src, "--without-connectors"]);
  assert.equal(both.status, 2);
  assert.match(both.stderr, /cannot be given together/);
  assert.equal(run(f, ["--without-connectors", "--connectors-dir", f.src]).status, 2);
  assert.equal(run(f, ["--connectors-dir"]).status, 2);
  assert.equal(run(f, ["--connectors-dir", path.join(f.dir, "nowhere")]).status, 2);
  assert.equal(run(f, ["--connectors-dir", f.src, "--connectors-dir", f.src]).status, 2);
  // The environment names a directory with sources; without the flag the tree (declarations only) still stops.
  const env = run(f, [], { QDS_CONNECTOR_DIR: f.src, CONNECTORS_DIR: f.src });
  assert.equal(env.status, 1);
  assert.match(env.stderr, /is not in this tree/);
  assert.equal(env.log, "");
});

test("--connectors-dir with the other flags: the arguments are read in any order, and the flag's value may be a relative path", () => {
  const f = split();
  const r = run(f, ["--handed-out", "--connectors-dir", path.relative(f.root, f.src), "--direct-read"]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.log, /--features direct-read,handed-out/);
  // The shell resolves a relative path from its working directory, which is the real path (macOS: /var is a link to /private/var).
  const real = fs.realpathSync(f.src);
  assert.match(r.log, new RegExp(`--manifest-path ${real}/provider-gmo-fx/Cargo\\.toml`), "the path the build gets is absolute");
});

test("--connectors-dir: a dist whose program is not there is a finding of the dist-check that ends the make", () => {
  const f = split();
  // A cargo that builds the connectors without their programs.
  fs.writeFileSync(path.join(f.bin, "cargo"), CARGO.replace(/echo stub > "\$t\/qrp-provider-gmo-coin"/, ": > \"$t/qrp-provider-gmo-coin\""), { mode: 0o755 });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /gmo-coin: the program is empty/);
});

test("the bundled providers are still read as both names when the flag is used (provider-hosts)", async () => {
  const f = split();
  const { bundledProviders, pluginNames } = await import("./provider-hosts.mjs");
  assert.deepEqual(bundledProviders(path.dirname(script) + "/.."), ["gmo-fx", "gmo-coin"]);
  assert.deepEqual(pluginNames(path.dirname(script) + "/.."), ["gmo-fx", "gmo-coin"]);
  assert.ok(f.root);
});

// --- the account part of gmo-fx: where the source has it, the dist is built with it and carries its declaration ---

const KEYED = `${JSON.stringify({ name: "gmo-fx", version: "0.7.0", protocol: { min: "0.2", max: "0.2" }, params: [{ name: "api_key", kind: "secret", label: "k" }] }, null, 2)}\n`;
const KEYLESS = `${JSON.stringify({ name: "gmo-fx", version: "0.7.0", protocol: { min: "0.2", max: "0.2" }, hosts: ["forex-api.coin.z.com"] }, null, 2)}\n`;

/** Puts the account part in the fixture's gmo-fx source (`examples/provider-gmo-fx/account/`), as the author's tree has it. */
function withAccount(f, { mod = true, decl = KEYED } = {}) {
  const d = path.join(f.root, "examples", "provider-gmo-fx");
  fs.writeFileSync(path.join(d, "provider.json"), KEYLESS);
  fs.writeFileSync(path.join(d, "Cargo.toml"), '[package]\nname = "x"\nversion = "0.7.0"\n');
  fs.mkdirSync(path.join(d, "account"), { recursive: true });
  if (mod) fs.writeFileSync(path.join(d, "account", "mod.rs"), "");
  if (decl !== null) fs.writeFileSync(path.join(d, "account", "provider.json"), decl);
}

/** Commits what the test changed in the fixture's tree (make-dist stops on a dirty tree). */
function commit(f) {
  const git = (...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: f.root, encoding: "utf8" });
  git("add", "-A");
  assert.equal(git("commit", "-q", "-m", "t2").status, 0);
}

const gmoBuildLine = (log) => log.split("\n").find((l) => l.startsWith("cargo build") && (l.includes("provider-gmo-fx") || l.includes("make-dist-gmo-fx")));
const coinBuildLine = (log) => log.split("\n").find((l) => l.startsWith("cargo build") && l.includes("provider-gmo-coin"));

test("a tree that has the account part builds gmo-fx with it and carries the account declaration (the key), and gmo-coin without", () => {
  const f = fixture({ sources: true });
  withAccount(f);
  commit(f);
  const r = run(f, []);
  assert.equal(r.status, 0, r.stderr);
  assert.match(gmoBuildLine(r.log), /--features account /);
  assert.doesNotMatch(coinBuildLine(r.log), /--features/);
  assert.equal(fs.readFileSync(path.join(r.out, "plugins/gmo-fx/provider.json"), "utf8"), KEYED);
});

test("a tree without the account part builds the public gmo-fx and carries the tree's declaration (no key)", () => {
  const f = fixture({ sources: true });
  const d = path.join(f.root, "examples", "provider-gmo-fx");
  fs.writeFileSync(path.join(d, "provider.json"), KEYLESS);
  commit(f);
  const r = run(f, []);
  assert.equal(r.status, 0, r.stderr);
  assert.doesNotMatch(gmoBuildLine(r.log), /--features/);
  assert.equal(fs.readFileSync(path.join(r.out, "plugins/gmo-fx/provider.json"), "utf8"), KEYLESS);
});

test("a half of the account part (no mod.rs or no declaration) stops before any build", () => {
  for (const half of [{ mod: false }, { decl: null }]) {
    const f = fixture({ sources: true });
    withAccount(f, half);
    commit(f);
    const r = run(f, []);
    assert.equal(r.status, 1, JSON.stringify(half));
    assert.match(r.stderr, /the account part of gmo-fx .* needs both mod\.rs and provider\.json/);
    assert.equal(r.log, "");
    assert.equal(fs.existsSync(r.out), false);
  }
});

test("a program and a declaration that disagree stop before any build (account part with a keyless declaration, public part with a keyed one)", () => {
  const f = fixture({ sources: true });
  withAccount(f, { decl: KEYLESS });
  commit(f);
  const a = run(f, []);
  assert.equal(a.status, 1);
  assert.match(a.stderr, /built with its account part but .* asks for no key/);
  assert.equal(a.log, "");
  const g = fixture({ sources: true });
  fs.writeFileSync(path.join(g.root, "examples", "provider-gmo-fx", "provider.json"), KEYED);
  commit(g);
  const b = run(g, []);
  assert.equal(b.status, 1);
  assert.match(b.stderr, /built without its account part but .* asks for a key/);
  assert.equal(b.log, "");
});

/** A split tree whose sources have the account part (declaration 0.7.0, the tree's is the keyless public one). */
function splitWithAccount(accountVersion = "0.7.0") {
  const f = split({ git: false });
  const d = path.join(f.src, "provider-gmo-fx");
  fs.writeFileSync(path.join(d, "Cargo.toml"), '[package]\nname = "x"\nversion = "0.7.0"\n');
  fs.writeFileSync(path.join(f.root, "examples", "provider-gmo-fx", "provider.json"), KEYLESS);
  fs.writeFileSync(path.join(d, "provider.json"), KEYLESS);
  fs.mkdirSync(path.join(d, "account"));
  fs.writeFileSync(path.join(d, "account", "mod.rs"), "");
  fs.writeFileSync(path.join(d, "account", "provider.json"), KEYED.replace("0.7.0", accountVersion));
  commit(f);
  return f;
}

test("--connectors-dir with the account part in the sources: built with it and the account declaration carried", () => {
  const f = splitWithAccount();
  const ok = run(f, ["--connectors-dir", f.src]);
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(gmoBuildLine(ok.log), /--features account /);
  assert.equal(fs.readFileSync(path.join(ok.out, "plugins/gmo-fx/provider.json"), "utf8"), KEYED);
});

test("--connectors-dir: the account declaration's version is checked against the Cargo.toml's before any build", () => {
  const f = splitWithAccount("0.7.1");
  const bad = run(f, ["--connectors-dir", f.src]);
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /gmo-fx: the version of .*Cargo\.toml \(0\.7\.0\) is not the declaration's \(0\.7\.1\)/);
  assert.equal(bad.log, "");
});

// --connectors-dir with the connectors of the public part in the tree itself: a connector that is not in the directory is built
// from the tree, and the account part of gmo-fx alone in the directory is laid over the tree's gmo-fx.

/** A split fixture whose tree also holds the public sources (gmo-fx 0.7.0 keyless, gmo-coin) and whose directory is what is asked for. */
function mixed({ dir = "account" } = {}) {
  const f = split({ git: false });
  for (const name of Object.keys(DECLARED)) {
    const own = path.join(f.root, "examples", `provider-${name}`);
    fs.mkdirSync(path.join(own, "src"), { recursive: true });
    fs.writeFileSync(path.join(own, "src", "main.rs"), "");
    fs.writeFileSync(path.join(own, "Cargo.lock"), `lock of ${name} in the tree\n`);
    fs.writeFileSync(path.join(own, "Cargo.toml"), `[package]\nname = "qrp-provider-${name}"\nversion = "${name === "gmo-fx" ? "0.7.0" : DECLARED[name]}"\n`);
  }
  fs.writeFileSync(path.join(f.root, "examples", "provider-gmo-fx", "provider.json"), KEYLESS);
  commit(f);
  fs.rmSync(f.src, { recursive: true });
  if (dir === "account") {
    const account = path.join(f.src, "provider-gmo-fx", "account");
    fs.mkdirSync(account, { recursive: true });
    fs.writeFileSync(path.join(account, "mod.rs"), "");
    fs.writeFileSync(path.join(account, "provider.json"), KEYED);
  } else if (dir === "fx") {
    fs.mkdirSync(path.join(f.src, "provider-gmo-fx", "src"), { recursive: true });
    fs.writeFileSync(path.join(f.src, "provider-gmo-fx", "Cargo.toml"), '[package]\nname = "x"\nversion = "0.7.0"\n');
    fs.writeFileSync(path.join(f.src, "provider-gmo-fx", "Cargo.lock"), "lock of gmo-fx in the dir\n");
  } else fs.mkdirSync(f.src, { recursive: true });
  // The directory is a checkout, as the connectors' repository is.
  const g = (...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: f.src, encoding: "utf8" });
  g("init", "-q");
  g("add", "-A");
  if (dir !== "empty") assert.equal(g("commit", "-q", "-m", "c").status, 0);
  f.commit = dir === "empty" ? null : g("rev-parse", "HEAD").stdout.trim();
  return f;
}

test("--connectors-dir with the account part alone: gmo-fx is built from a copy of the tree's with the account part over it, gmo-coin from the tree", () => {
  const f = mixed();
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stderr, /gmo-fx: built from this tree with its account part from /);
  assert.match(r.stderr, /gmo-coin: built from this tree \(not in /);
  assert.match(gmoBuildLine(r.log), /--features account --manifest-path .*\/target\/make-dist-gmo-fx\/Cargo\.toml/);
  assert.match(coinBuildLine(r.log), new RegExp(`--manifest-path ${f.root}/examples/provider-gmo-coin/Cargo\\.toml`));
  assert.equal(fs.readFileSync(path.join(r.out, "plugins/gmo-fx/provider.json"), "utf8"), KEYED, "the account declaration is carried");
  assert.equal(fs.readFileSync(path.join(r.out, "plugins/gmo-coin/provider.json"), "utf8"), declaration("gmo-coin"));
  assert.ok(fs.existsSync(path.join(f.root, "target/make-dist-gmo-fx/account/mod.rs")), "the copy has the account part");
  assert.ok(fs.existsSync(path.join(f.root, "target/make-dist-gmo-fx/src/main.rs")), "and the tree's public part");
  assert.match(r.log, /third-party-notices\.mjs .*--connector-source gmo-fx=.*\/target\/make-dist-gmo-fx --connector-source gmo-coin=.*\/examples\/provider-gmo-coin/);
  const host = fs.readFileSync(path.join(r.out, "BUILD_ID"), "utf8").trim();
  const recorded = JSON.parse(fs.readFileSync(path.join(r.out, "connectors.json"), "utf8"));
  const [coin, fx] = recorded.connectors;
  assert.deepEqual([coin.name, coin.source, coin.overlay], ["gmo-coin", { commit: host, dirty: false, origin: "host-tree" }, undefined]);
  assert.deepEqual([fx.name, fx.source, fx.overlay], ["gmo-fx", { commit: host, dirty: false, origin: "host-tree" }, { commit: f.commit, dirty: false }]);
  assert.match(r.stderr, /dist-check: ok \(gmo-coin, gmo-fx, connectors\.json\)/);
});

test("--connectors-dir with a full gmo-fx source and nothing of gmo-coin: gmo-fx from the directory, gmo-coin from the tree", () => {
  const f = mixed({ dir: "fx" });
  fs.writeFileSync(path.join(f.src, "provider-gmo-fx", "provider.json"), KEYLESS);
  spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "add", "-A"], { cwd: f.src });
  spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "d"], { cwd: f.src });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 0, r.stderr);
  assert.match(gmoBuildLine(r.log), new RegExp(`--manifest-path ${f.src}/provider-gmo-fx/Cargo\\.toml`));
  assert.match(coinBuildLine(r.log), new RegExp(`--manifest-path ${f.root}/examples/provider-gmo-coin/Cargo\\.toml`));
  const [coin, fx] = JSON.parse(fs.readFileSync(path.join(r.out, "connectors.json"), "utf8")).connectors;
  assert.equal(coin.source.origin, "host-tree");
  assert.equal(fx.source.origin, undefined, "the one from the directory is recorded as before");
  assert.match(fx.source.commit, /^[0-9a-f]{40}$/);
});

test("--connectors-dir that holds none of the connectors stops before any build, tree or no tree", () => {
  const f = mixed({ dir: "empty" });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /holds none of the connectors/);
  assert.equal(r.log, "");
});

test("--connectors-dir: the account part in the tree and in the directory is stopped; a connector in neither stops", () => {
  const both = mixed();
  const own = path.join(both.root, "examples/provider-gmo-fx/account");
  fs.mkdirSync(own);
  fs.writeFileSync(path.join(own, "mod.rs"), "");
  commit(both);
  const r = run(both, ["--connectors-dir", both.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /the account part of gmo-fx is in this tree .* and in .*: it is in one of them/);
  assert.equal(r.log, "");
  const none = mixed();
  fs.rmSync(path.join(none.root, "examples/provider-gmo-coin/Cargo.toml"));
  commit(none);
  const s = run(none, ["--connectors-dir", none.src]);
  assert.equal(s.status, 1);
  assert.match(s.stderr, /the source of the connector\(s\) gmo-coin is not in .* nor in this tree/);
  assert.equal(s.log, "");
});

test("--connectors-dir: a folder of a connector that holds nothing of it stops (it is not left to the tree), before any build", () => {
  for (const name of ["gmo-fx", "gmo-coin"]) {
    const f = mixed({ dir: "empty" });
    fs.mkdirSync(path.join(f.src, `provider-${name}`));
    const r = run(f, ["--connectors-dir", f.src]);
    assert.equal(r.status, 1, name);
    assert.match(r.stderr, new RegExp(`provider-${name} holds neither its source \\(Cargo\\.toml\\)`), name);
    assert.equal(r.log, "", name);
  }
  // A folder that holds the account part (gmo-fx) is a connector of the directory, and the other connector may stay with the tree.
  const ok = mixed();
  assert.equal(run(ok, ["--connectors-dir", ok.src]).status, 0);
});

test("--connectors-dir: a half of the account part in the directory is told by the directory's path, and nothing is copied", () => {
  for (const missing of ["mod.rs", "provider.json"]) {
    const f = mixed();
    fs.rmSync(path.join(f.src, "provider-gmo-fx/account", missing));
    spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-am", "half"], { cwd: f.src });
    const r = run(f, ["--connectors-dir", f.src]);
    assert.equal(r.status, 1, missing);
    assert.match(r.stderr, new RegExp(`the account part of gmo-fx \\(${f.src.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/provider-gmo-fx/account\\) needs both mod\\.rs and provider\\.json`), missing);
    assert.equal(r.log, "", missing);
    assert.ok(!fs.existsSync(path.join(f.root, "target/make-dist-gmo-fx")), "no copy is made before the directory is found whole");
  }
});

test("--connectors-dir: the account declaration is held to the version of the tree's Cargo.toml in the overlay too", () => {
  const f = mixed();
  fs.writeFileSync(path.join(f.src, "provider-gmo-fx/account/provider.json"), KEYED.replace("0.7.0", "0.7.2"));
  spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-am", "v"], { cwd: f.src });
  const r = run(f, ["--connectors-dir", f.src]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /gmo-fx: the version of .*\/make-dist-gmo-fx\/Cargo\.toml \(0\.7\.0\) is not the declaration's \(0\.7\.2\)/);
  assert.equal(r.log, "");
});

test("--public-commit: handed to the kit build when it is HEAD; without it the kit build gets no commit; one that is not HEAD stops before any build", () => {
  const f = fixture({ sources: true });
  fs.writeFileSync(path.join(f.root, ".gitignore"), "target/\ndist/\n");
  commit(f);
  const head = spawnSync("git", ["rev-parse", "HEAD"], { cwd: f.root, encoding: "utf8" }).stdout.trim();
  const plain = run(f, []);
  assert.equal(plain.status, 0, plain.stderr);
  assert.match(plain.log, /provider-kit\.mjs build --out [^\n]*provider-kit\n/);
  assert.doesNotMatch(plain.log, /--public-commit/);
  fs.rmSync(plain.out, { recursive: true });
  const named = run(f, ["--public-commit", head]);
  assert.equal(named.status, 0, named.stderr);
  assert.match(named.log, new RegExp(`provider-kit\\.mjs build --out [^\\n]*provider-kit --public-commit ${head}\\n`));
  fs.rmSync(named.out, { recursive: true });
  const other = run(f, ["--public-commit", "0".repeat(40)]);
  assert.equal(other.status, 1);
  assert.match(other.stderr, /--public-commit 0{40} is not HEAD/);
  assert.equal(other.log, "", "nothing is built before the stop");
  assert.equal(fs.existsSync(other.out), false);
  assert.equal(run(f, ["--public-commit"]).status, 2);
});
