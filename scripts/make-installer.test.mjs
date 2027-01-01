// scripts/make-installer.ps1 in a made-up checkout: its make-dist.ps1, notices and the programs it calls (cargo, npm,
// npx tauri) are stand-ins that write down what they were asked, so that what is tested is the order and the
// arguments of the steps, the stops, and what is left beside the installer. It needs PowerShell (`pwsh`, or the program
// named by PWSH), and a unix shell for the stand-ins; without them it says so and passes.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { tmpDir } from "./test-tmp.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const real = (f) => fs.readFileSync(path.join(here, f), "utf8");
const pwsh = [process.env.PWSH, "pwsh"].filter(Boolean).find((p) => spawnSync(p, ["-NoProfile", "-Command", "exit 0"], { encoding: "utf8" }).status === 0);
const skip = process.platform === "win32" ? "stand-ins are shell scripts" : pwsh ? false : "no PowerShell (pwsh) here";
if (skip) console.error(`make-installer.test: not run: ${skip}`);

const NAMES = { "gmo-fx": "0.7.1", "gmo-coin": "0.4.0" };
const sh = (cwd, ...args) => {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const put = (file, text, mode) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text, { mode });
};

// The stand-in of scripts/make-dist.ps1: the same parameters, a dist of the same shape (BUILD_ID, a Windows program, the
// declarations of the two connectors), and, with -ConnectorsDir, the record of the real dist-check.
const MAKE_DIST = `param([Parameter(Mandatory = $true)][string]$OutDir, [switch]$DirectRead, [switch]$WithDemo, [switch]$HandedOut, [switch]$WithoutConnectors, [string]$ConnectorsDir, [string]$ConnectorSources, [string]$PublicCommit)
$ErrorActionPreference = 'Stop'
$root = (git rev-parse --show-toplevel).Trim()
$id = (git rev-parse HEAD).Trim()
Add-Content -LiteralPath $env:STUB_LOG -Value "make-dist OutDir=$([IO.Path]::GetFileName($OutDir)) HandedOut=$HandedOut ConnectorsDir=$ConnectorsDir ConnectorSources=$ConnectorSources PublicCommit=$PublicCommit"
if (Test-Path -LiteralPath $OutDir) { throw 'make-dist: exists' }
New-Item -ItemType Directory -Path $OutDir | Out-Null
[IO.File]::WriteAllText((Join-Path $OutDir 'BUILD_ID'), "$($env:STUB_BUILD_ID ? $env:STUB_BUILD_ID : $id)\`n")
[IO.File]::WriteAllBytes((Join-Path $OutDir 'quantsdig.exe'), [byte[]](0x4d, 0x5a, 0x90, 0, 3, 0, 0, 0))
if ($env:STUB_NO_CONNECTORS) {
    [IO.File]::WriteAllText((Join-Path $OutDir 'connectors-not-included.txt'), "connectors not included: stub\`n")
    return
}
foreach ($name in @('gmo-fx', 'gmo-coin')) {
    $version = if ($name -eq 'gmo-fx') { '${NAMES["gmo-fx"]}' } else { '${NAMES["gmo-coin"]}' }
    New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "plugins/$name") | Out-Null
    [IO.File]::WriteAllText((Join-Path $OutDir "plugins/$name/provider.json"), "{\`"name\`":\`"$name\`",\`"version\`":\`"$version\`",\`"protocol\`":{\`"min\`":\`"0.2\`",\`"max\`":\`"0.2\`"}}")
    [IO.File]::WriteAllBytes((Join-Path $OutDir "qrp-provider-$name.exe"), [byte[]](0x4d, 0x5a, 0x90, 0, 3, 0, 0, 0, 1, 2, 3))
}
if ($ConnectorsDir -and -not $env:STUB_NO_RECORD) {
    $a = @((Join-Path $root 'scripts/dist-check.mjs'), 'record', $OutDir, '--host-build', $id, '--connectors-dir', $ConnectorsDir)
    if ($ConnectorSources) { $a += @('--sources', $ConnectorSources) }
    node @a
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
`;

// The stand-ins of the programs the script calls: each writes its line (and the directory it is in) to the log.
const PROGRAM = (name) => `#!/bin/sh
printf '%s %s\\n' "${name}" "$*" >> "$STUB_LOG"
case "${name} $*" in
  "npx tauri build"*)
    printf 'RUSTFLAGS=%s\\n' "$RUSTFLAGS" >> "$STUB_LOG"
    printf 'version.json=%s\\n' "$(cat version.json)" >> "$STUB_LOG"
    mkdir -p src-tauri/target/release/bundle/nsis
    printf 'installer bytes' > "src-tauri/target/release/bundle/nsis/Quants Dig Studio_2026.12.29_x64-setup.exe"
    ;;
  "cargo run"*) mkdir -p desktop/dist/demo; printf 'demo' > desktop/dist/demo/marker ;;
esac
`;
const NOTICES = `import fs from "node:fs";
const a = process.argv.slice(2);
fs.appendFileSync(process.env.STUB_LOG, \`notices \${a.join(" ")}\\n\`);
fs.writeFileSync(a[a.indexOf("--out") + 1], "notices\\n");
`;

const configOf = (log) => JSON.parse(log.filter((l) => l.startsWith("version.json=")).pop().slice("version.json=".length));

function fixture({ connectors = false } = {}) {
  const base = tmpDir("make-installer-");
  const repo = path.join(base, "repo");
  const bin = path.join(base, "bin");
  put(path.join(repo, "scripts/make-installer.ps1"), real("make-installer.ps1"));
  put(path.join(repo, "scripts/dist-check.mjs"), real("dist-check.mjs"));
  put(path.join(repo, "scripts/make-dist.ps1"), MAKE_DIST);
  put(path.join(repo, "scripts/third-party-notices.mjs"), NOTICES);
  put(path.join(repo, ".gitignore"), "desktop/dist/\ndesktop/version.json\ntarget/\ndesktop/src-tauri/target/\n");
  put(path.join(repo, "desktop/package.json"), "{}\n");
  put(path.join(repo, "desktop/src-tauri/Cargo.toml"), "[package]\n");
  for (const name of Object.keys(NAMES)) put(path.join(repo, `examples/provider-${name}/Cargo.toml`), `[package]\nname = "${name}"\n`);
  sh(repo, "init", "-q");
  sh(repo, "add", "-A");
  sh(repo, "commit", "-q", "-m", "t");
  for (const name of ["cargo", "npm", "npx"]) put(path.join(bin, name), PROGRAM(name), 0o755);
  const log = path.join(base, "log.txt");
  fs.writeFileSync(log, "");
  let dir;
  if (connectors) {
    // The folder of the connectors' sources, a checkout of its own.
    dir = path.join(base, "connectors");
    for (const name of Object.keys(NAMES)) {
      put(path.join(dir, `provider-${name}/Cargo.toml`), `[package]\nname = "${name}"\n`);
      put(path.join(dir, `provider-${name}/Cargo.lock`), `lock of ${name}\n`);
    }
    sh(dir, "init", "-q");
    sh(dir, "add", "-A");
    sh(dir, "commit", "-q", "-m", "c");
  }
  const bundle = path.join(repo, "desktop/src-tauri/target/release/bundle/nsis");
  const run = (args = [], env = {}) =>
    spawnSync(pwsh, ["-NoProfile", "-File", path.join(repo, "scripts/make-installer.ps1"), ...args], {
      cwd: base,
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}${path.delimiter}${process.env.PATH}`, STUB_LOG: log, USERPROFILE: "/home/tester", CARGO_HOME: "/home/tester/.cargo", RUSTFLAGS: "", ...env },
    });
  const lines = () => fs.readFileSync(log, "utf8").split("\n").filter(Boolean);
  const reset = () => fs.writeFileSync(log, "");
  return { base, repo, bundle, dir, run, lines, reset, tree: sh(repo, "rev-parse", "HEAD^{tree}"), commit: sh(repo, "rev-parse", "HEAD") };
}

test("without a folder of connectors: the steps of the workflow in their order, the installer named, its checksum and the ledger's line", { skip }, () => {
  const f = fixture();
  const r = f.run(["-Version", "2026.12.29", "-Checks"]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const log = f.lines();
  // The dist from this tree alone, as before; nothing about connectors.
  assert.equal(log[0], "make-dist OutDir=dist HandedOut=True ConnectorsDir= ConnectorSources= PublicCommit=");
  assert.ok(log.includes("cargo run --release --locked -p qrp-data --example make_demo -- " + path.join(f.repo, "desktop/dist/demo")));
  assert.ok(log.includes(`notices --out ${path.join(f.repo, "desktop/dist/THIRD-PARTY-NOTICES.txt")} --desktop`), log.join("\n"));
  // The app's checks, only because they were asked for, before the installer.
  const order = ["cargo fmt --check", "cargo clippy --all-targets --locked -- -D warnings", "cargo test --locked", "npm ci --no-audit --no-fund", "npx tauri build --ci --config version.json"];
  const at = order.map((l) => log.indexOf(l));
  assert.ok(at.every((i) => i >= 0) && at.every((i, k) => k === 0 || i > at[k - 1]), `${order.join(" | ")} in ${log.join(" | ")}`);
  assert.match(log.find((l) => l.startsWith("RUSTFLAGS=")), /--remap-path-prefix=\/home\/tester=\/home --remap-path-prefix=\/home\/tester\/\.cargo=\/cargo/);
  assert.deepEqual(configOf(log), { version: "2026.12.29" });
  // The installer under the name it is put by (no space, no `+`), the checksum that names it, the ledger's line.
  const name = "QuantsDig-Setup-2026.12.29.exe";
  assert.deepEqual(fs.readdirSync(f.bundle).sort(), [name, "SHA256SUMS.txt", "ledger-entry.json"]);
  const sha = crypto.createHash("sha256").update("installer bytes").digest("hex");
  assert.equal(fs.readFileSync(path.join(f.bundle, "SHA256SUMS.txt"), "utf8"), `${sha}  ${name}\n`);
  const entry = JSON.parse(fs.readFileSync(path.join(f.bundle, "ledger-entry.json"), "utf8"));
  assert.equal(entry.build_id, f.commit);
  assert.equal(entry.kind, "handed-out");
  assert.equal(entry.os, "windows");
  assert.equal(entry.host_tree, f.tree);
  assert.equal(entry.connectors_source, "in-tree");
  assert.deepEqual(entry.artifacts, [{ kind: "installer", name, sha256: sha }]);
});

test("a tag's version (YYYY.M.D+N) names the installer YYYY.M.D.N, the same in the file, SHA256SUMS.txt and the ledger's line; a version with a space stops before the installer is built", { skip }, () => {
  const f = fixture();
  const r = f.run(["-Version", "2026.12.24+3"]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(configOf(f.lines()), { version: "2026.12.24+3" });
  const name = "QuantsDig-Setup-2026.12.24.3.exe";
  assert.deepEqual(fs.readdirSync(f.bundle).sort(), [name, "SHA256SUMS.txt", "ledger-entry.json"]);
  const sha = crypto.createHash("sha256").update("installer bytes").digest("hex");
  assert.equal(fs.readFileSync(path.join(f.bundle, "SHA256SUMS.txt"), "utf8"), `${sha}  ${name}\n`);
  const entry = JSON.parse(fs.readFileSync(path.join(f.bundle, "ledger-entry.json"), "utf8"));
  assert.deepEqual(entry.artifacts, [{ kind: "installer", name, sha256: sha }]);
  const bad = fixture();
  const stop = bad.run(["-Version", "2026.12.24 3"]);
  assert.equal(stop.status, 2, stop.stdout + stop.stderr);
  assert.match(stop.stderr, /-Version has a character a file name should not have/);
  assert.ok(!bad.lines().some((l) => l.startsWith("npm") || l.startsWith("npx")), bad.lines().join("\n"));
});

test("without -Checks the app's checks are not run, and a build that is not of a tag is named by the day of its commit; -Ai off and -Sign", { skip }, () => {
  const f = fixture();
  const r = f.run(["-Ai", "off"]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const log = f.lines();
  assert.ok(!log.some((l) => /^cargo (fmt|clippy|test)/.test(l)), log.join("\n"));
  const day = new Date(Number(sh(f.repo, "show", "-s", "--format=%ct", "HEAD")) * 1000);
  assert.deepEqual(configOf(log), { version: `${day.getUTCFullYear()}.${day.getUTCMonth() + 1}.${day.getUTCDate()}` });
  assert.ok(fs.readdirSync(f.bundle).some((n) => /^QuantsDig-Setup-\d+\.\d+\.\d+-noai\.exe$/.test(n)), fs.readdirSync(f.bundle).join(","));
  // -Sign without the key stops before anything is made; with it, the config asks for the update files.
  const stop = f.run(["-Sign"], { TAURI_SIGNING_PRIVATE_KEY: "" });
  assert.equal(stop.status, 2);
  assert.match(stop.stderr, /TAURI_SIGNING_PRIVATE_KEY is empty/);
  const signed = f.run(["-Sign", "-Version", "1.2.3"], { TAURI_SIGNING_PRIVATE_KEY: "not a key" });
  assert.equal(signed.status, 0, signed.stdout + signed.stderr);
  assert.deepEqual(configOf(f.lines()), { version: "1.2.3", bundle: { createUpdaterArtifacts: true } });
});

test("-PublicCommit is handed to make-dist as it is (and only when it is given), so the kit's links can be fixed to the public commit when the candidate is built", { skip }, () => {
  const f = fixture();
  const r = f.run(["-Version", "2026.12.29", "-PublicCommit", f.commit]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(f.lines()[0], `make-dist OutDir=dist HandedOut=True ConnectorsDir= ConnectorSources= PublicCommit=${f.commit}`);
  // Not asked: nothing is handed over (the kit then names the files by their path).
  const g = fixture();
  assert.equal(g.run(["-Version", "2026.12.29"]).status, 0);
  assert.equal(g.lines()[0], "make-dist OutDir=dist HandedOut=True ConnectorsDir= ConnectorSources= PublicCommit=");
});

test("with a folder of connectors: handed to make-dist, the dist must carry connectors.json, the notices are made from the same folder, the line says external", { skip }, () => {
  const f = fixture({ connectors: true });
  const sources = path.join(f.base, "sources.json");
  const r = f.run(["-Version", "2026.12.29", "-ConnectorsDir", f.dir]);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const log = f.lines();
  assert.equal(log[0], `make-dist OutDir=dist HandedOut=True ConnectorsDir=${fs.realpathSync(f.dir)} ConnectorSources= PublicCommit=`);
  assert.ok(
    log.some((l) => l.includes(`--connectors-dir ${fs.realpathSync(f.dir)} --connector-source gmo-fx=${path.join(fs.realpathSync(f.dir), "provider-gmo-fx")} --connector-source gmo-coin=${path.join(fs.realpathSync(f.dir), "provider-gmo-coin")}`)),
    log.join("\n"),
  );
  const entry = JSON.parse(fs.readFileSync(path.join(f.bundle, "ledger-entry.json"), "utf8"));
  assert.equal(entry.connectors_source, "external");
  assert.deepEqual(entry.connectors.map((c) => `${c.name}@${c.version}`), ["gmo-coin@0.4.0", "gmo-fx@0.7.1"]);
  // A sources file without the folder is not a request: stopped before anything is made.
  fs.writeFileSync(sources, "{}");
  const bad = f.run(["-ConnectorSources", sources]);
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /-ConnectorSources goes with -ConnectorsDir/);
});

test("stops before the installer: a dist without the connectors, a folder handed over and no connectors.json, a BUILD_ID that is not a commit, a tree the ledger has another for", { skip }, () => {
  const none = fixture();
  const a = none.run([], { STUB_NO_CONNECTORS: "1" });
  assert.equal(a.status, 1);
  assert.match(a.stderr, /the dist lacks the connectors/);
  const noRecord = fixture({ connectors: true });
  const b = noRecord.run(["-ConnectorsDir", noRecord.dir], { STUB_NO_RECORD: "1" });
  assert.equal(b.status, 1);
  assert.match(b.stderr, /no connectors\.json/);
  for (const f of [none, noRecord]) assert.ok(!f.lines().some((l) => l.startsWith("npx")), f.lines().join("\n"));
  // The ledger: the same BUILD_ID (this commit) handed out from another tree stops the run before npm and tauri.
  const f = fixture();
  const ledger = path.join(f.base, "ledger.json");
  assert.equal(f.run([]).status, 0);
  // The line this build leaves is what a ledger would have had for it: the same build, then, from another tree.
  const past = JSON.parse(fs.readFileSync(path.join(f.bundle, "ledger-entry.json"), "utf8"));
  assert.equal(past.build_id, f.commit);
  fs.writeFileSync(ledger, JSON.stringify({ releases: [{ ...past, host_tree: "b2".repeat(20) }] }));
  f.reset();
  const c = f.run(["-Ledger", ledger]);
  assert.equal(c.status, 1, c.stdout + c.stderr);
  assert.match(c.stderr, new RegExp(`was handed out from the tree ${"b2".repeat(20)}; this dist is from the tree ${f.tree}`));
  assert.ok(!f.lines().some((l) => l.startsWith("npm") || l.startsWith("npx")), f.lines().join("\n"));
  // A BUILD_ID that is not a commit (a label) does not go into a ledger-held build.
  const g = fixture();
  fs.writeFileSync(path.join(g.base, "empty.json"), '{"releases":[]}');
  const d = g.run(["-Ledger", path.join(g.base, "empty.json")], { STUB_BUILD_ID: "rehearsal" });
  assert.equal(d.status, 1);
  assert.match(d.stderr, /is not a 40-digit commit/);
  // The ledger that fits: it goes through, and the ledger is not written to (a line goes in when the thing is handed out).
  fs.writeFileSync(ledger, JSON.stringify({ releases: [{ ...past, host_tree: f.tree }] }));
  const before = fs.readFileSync(ledger, "utf8");
  const ok = f.run(["-Ledger", ledger]);
  assert.equal(ok.status, 0, ok.stdout + ok.stderr);
  assert.equal(fs.readFileSync(ledger, "utf8"), before);
});
