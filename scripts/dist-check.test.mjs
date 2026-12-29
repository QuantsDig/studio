import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { SOURCES_FILE, check, checkLedger, executableOs, ledgerEntry, readSources, record, sourceOf } from "./dist-check.mjs";
import { tmpDir } from "./test-tmp.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "dist-check.mjs");
const HOST = "0123456789abcdef0123456789abcdef01234567";
const unix = process.platform !== "win32";

/** A program that answers `hello` as the connector `name` of `version` speaking `protocol`, and `shutdown`. */
function program(name, version, protocol = "0.2", spec = "{}") {
  return `#!/bin/sh\nread line\nprintf '{"id":1,"result":{"epoch":"e","now":"t","protocol":"${protocol}","provider":{"name":"${name}","version":"${version}"}}}\\n'\nread line\nprintf '{"id":2,"result":${spec}}\\n'\n`;
}

const NAMES = { "gmo-fx": "0.6.6", "gmo-coin": "0.3.0" };

/** A dist with the two connectors (and the checkout they came from: `git` makes it a git checkout). */
function fixture({ git = false } = {}) {
  const base = tmpDir("dist-check-");
  const dist = path.join(base, "dist");
  const src = path.join(base, "connectors");
  fs.mkdirSync(dist);
  fs.writeFileSync(path.join(dist, "BUILD_ID"), `${HOST}\n`);
  // The host's program: only its first bytes matter to the check (an ELF header).
  fs.writeFileSync(path.join(dist, "quantsdig"), Buffer.from([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0]));
  for (const [name, version] of Object.entries(NAMES)) {
    fs.mkdirSync(path.join(dist, "plugins", name), { recursive: true });
    fs.writeFileSync(path.join(dist, "plugins", name, "provider.json"), JSON.stringify({ name, version, protocol: { min: "0.2", max: "0.2" } }));
    fs.writeFileSync(path.join(dist, `qrp-provider-${name}`), program(name, version), { mode: 0o755 });
    fs.mkdirSync(path.join(src, `provider-${name}`), { recursive: true });
    fs.writeFileSync(path.join(src, `provider-${name}`, "Cargo.lock"), `lock of ${name}\n`);
  }
  let commit = "none";
  if (git) {
    const run = (...args) => spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: src, encoding: "utf8" });
    run("init", "-q");
    run("add", "-A");
    assert.equal(run("commit", "-q", "-m", "t").status, 0);
    commit = run("rev-parse", "HEAD").stdout.trim();
  }
  return { base, dist, src, commit };
}

const recorded = (f) => record(f.dist, { hostBuild: HOST, connectorsDir: f.src });
const REQUIRE = ["gmo-fx", "gmo-coin"];

test("a dist with the connectors passes, with and without the record", () => {
  const f = fixture();
  assert.deepEqual(check(f.dist, { require: REQUIRE }), []);
  recorded(f);
  assert.deepEqual(check(f.dist, { require: REQUIRE }), []);
});

test("record writes the names, versions, protocols, hashes and the commit of the checkout", () => {
  const f = fixture({ git: true });
  const entries = recorded(f);
  const file = JSON.parse(fs.readFileSync(path.join(f.dist, "connectors.json"), "utf8"));
  assert.equal(file.host_build, HOST);
  assert.deepEqual(file.connectors.map((c) => [c.name, c.version]), [["gmo-coin", "0.3.0"], ["gmo-fx", "0.6.6"]]);
  assert.deepEqual(entries, file.connectors);
  for (const c of file.connectors) {
    assert.match(c.program_sha256, /^[0-9a-f]{64}$/);
    assert.match(c.declaration_sha256, /^[0-9a-f]{64}$/);
    assert.match(c.cargo_lock_sha256, /^[0-9a-f]{64}$/);
    assert.deepEqual(c.protocol, { min: "0.2", max: "0.2" });
    assert.deepEqual(c.source, { commit: f.commit, dirty: false });
  }
  assert.deepEqual(check(f.dist, { require: REQUIRE, connectorsCommit: f.commit, buildId: HOST }), []);
});

test("a checkout with changes is recorded as dirty and is a finding; a directory outside a checkout has the commit none", () => {
  const f = fixture({ git: true });
  fs.writeFileSync(path.join(f.src, "provider-gmo-fx", "Cargo.lock"), "changed\n");
  assert.deepEqual(sourceOf(path.join(f.src, "provider-gmo-fx")), { commit: f.commit, dirty: true });
  recorded(f);
  assert.match(check(f.dist, { require: REQUIRE }).join("\n"), /gmo-fx: built from a checkout with changes/);
  const g = fixture();
  assert.deepEqual(sourceOf(path.join(g.src, "provider-gmo-fx")), { commit: "none", dirty: false });
});

test("a connector that is required and missing, empty or without a good declaration is a finding", () => {
  const f = fixture();
  fs.rmSync(path.join(f.dist, "qrp-provider-gmo-fx"));
  fs.writeFileSync(path.join(f.dist, "qrp-provider-gmo-coin"), "");
  assert.deepEqual(check(f.dist, { require: REQUIRE }), [
    "gmo-fx: the program qrp-provider-gmo-fx is not in the dist",
    "gmo-coin: the program is empty",
  ]);
  const g = fixture();
  fs.rmSync(path.join(g.dist, "plugins/gmo-fx"), { recursive: true });
  fs.writeFileSync(path.join(g.dist, "plugins/gmo-coin/provider.json"), JSON.stringify({ name: "other", protocol: { min: "0.2" } }));
  const problems = check(g.dist, { require: REQUIRE });
  assert.match(problems.join("\n"), /gmo-fx: the declaration plugins\/gmo-fx\/provider\.json is not in the dist/);
  assert.match(problems.join("\n"), /gmo-coin: plugins\/gmo-coin\/provider\.json names "other"/);
  assert.match(problems.join("\n"), /gmo-coin: its declaration has no version/);
  assert.match(problems.join("\n"), /gmo-coin: its declaration has no protocol/);
});

test("a dist made without the connectors is a finding when they are required, and a mark with declarations is always one", () => {
  const f = fixture();
  fs.rmSync(path.join(f.dist, "plugins"), { recursive: true });
  fs.writeFileSync(path.join(f.dist, "connectors-not-included.txt"), "connectors not included: gmo-fx, gmo-coin\n");
  assert.deepEqual(check(f.dist, {}), []);
  assert.match(check(f.dist, { require: REQUIRE }).join("\n"), /made without the connectors .*gmo-fx, gmo-coin are required/);
  const g = fixture();
  fs.writeFileSync(path.join(g.dist, "connectors-not-included.txt"), "connectors not included: gmo-fx, gmo-coin\n");
  assert.match(check(g.dist, {}).join("\n"), /connectors-not-included\.txt and also carries a connector declaration/);
});

test("what no longer matches the record is a finding: a program, a declaration, a version, the host build, a name", () => {
  const f = fixture();
  recorded(f);
  fs.appendFileSync(path.join(f.dist, "qrp-provider-gmo-fx"), "# changed\n");
  assert.match(check(f.dist, { require: REQUIRE }).join("\n"), /gmo-fx: the program is not the one recorded/);
  const g = fixture();
  recorded(g);
  fs.writeFileSync(path.join(g.dist, "plugins/gmo-coin/provider.json"), JSON.stringify({ name: "gmo-coin", version: "0.9.9", protocol: { min: "0.2", max: "0.2" } }));
  const problems = check(g.dist, { require: REQUIRE }).join("\n");
  assert.match(problems, /gmo-coin: the declaration is not the one recorded/);
  assert.match(problems, /gmo-coin: connectors\.json says 0\.3\.0; the declaration says 0\.9\.9/);
  const h = fixture();
  recorded(h);
  fs.writeFileSync(path.join(h.dist, "BUILD_ID"), "ffffffffffffffffffffffffffffffffffffffff\n");
  assert.match(check(h.dist, { require: REQUIRE }).join("\n"), /says the host build is 0123.*BUILD_ID is ffff/);
  const i = fixture();
  recorded(i);
  fs.rmSync(path.join(i.dist, "plugins/gmo-coin"), { recursive: true });
  assert.match(check(i.dist, {}).join("\n"), /connectors\.json lists gmo-coin, gmo-fx; the dist carries gmo-fx/);
});

test("a release's list (--expect, --build-id, --connectors-commit) is held to: a version, a name, a commit", () => {
  const f = fixture({ git: true });
  recorded(f);
  const ok = { require: REQUIRE, expect: [["gmo-fx", "0.6.6"], ["gmo-coin", "0.3.0"]], buildId: HOST, connectorsCommit: f.commit };
  assert.deepEqual(check(f.dist, ok), []);
  assert.match(check(f.dist, { ...ok, expect: [["gmo-fx", "0.6.7"], ["gmo-coin", "0.3.0"]] }).join("\n"), /gmo-fx: the dist carries 0\.6\.6, 0\.6\.7 is expected/);
  assert.match(check(f.dist, { ...ok, expect: [["gmo-fx", "0.6.6"]] }).join("\n"), /gmo-coin: the dist carries it and it is not in the expected list/);
  assert.match(check(f.dist, { ...ok, expect: [...ok.expect, ["kabu", "1.0.0"]] }).join("\n"), /kabu@1\.0\.0 is expected and the dist does not carry it/);
  assert.match(check(f.dist, { ...ok, buildId: "ab".repeat(20) }).join("\n"), /BUILD_ID is 0123.*not abab/);
  assert.match(check(f.dist, { ...ok, connectorsCommit: "cd".repeat(20) }).join("\n"), /gmo-fx: built from .*, not cdcd/);
  const g = fixture();
  assert.match(check(g.dist, { connectorsCommit: HOST }).join("\n"), /connectors\.json is missing: the commit the connectors were built from is not known/);
});

test("--hello starts each program and holds it to its declaration: name, version, protocol", { skip: !unix }, () => {
  const f = fixture();
  assert.deepEqual(check(f.dist, { require: REQUIRE, hello: true }), []);
  fs.writeFileSync(path.join(f.dist, "qrp-provider-gmo-fx"), program("gmo-fx", "0.6.5"), { mode: 0o755 });
  fs.writeFileSync(path.join(f.dist, "qrp-provider-gmo-coin"), program("gmo-fx", "0.3.0"), { mode: 0o755 });
  const problems = check(f.dist, { require: REQUIRE, hello: true }).join("\n");
  assert.match(problems, /gmo-fx: the program is 0\.6\.5, its declaration says 0\.6\.6/);
  assert.match(problems, /gmo-coin: the program says it is gmo-fx/);
  const g = fixture();
  fs.writeFileSync(path.join(g.dist, "qrp-provider-gmo-fx"), program("gmo-fx", "0.6.6", "0.1"), { mode: 0o755 });
  fs.writeFileSync(path.join(g.dist, "qrp-provider-gmo-coin"), "#!/bin/sh\nexit 3\n", { mode: 0o755 });
  const more = check(g.dist, { require: REQUIRE, hello: true }).join("\n");
  assert.match(more, /gmo-fx: the program speaks 0\.1, outside its declaration's 0\.2–0\.2/);
  assert.match(more, /gmo-coin: hello: no answer \(exit 3\)/);
});

test("the command: exit 0 on a good dist, 1 on a finding, 2 on a wrong use; record writes the file", () => {
  const f = fixture();
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  assert.equal(run("record", f.dist, "--host-build", HOST, "--connectors-dir", f.src).status, 0);
  assert.ok(fs.existsSync(path.join(f.dist, "connectors.json")));
  const ok = run("check", f.dist, "--require", "gmo-fx,gmo-coin", "--expect", "gmo-fx@0.6.6,gmo-coin@0.3.0", "--build-id", HOST);
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(ok.stderr, /dist-check: ok \(gmo-coin, gmo-fx, connectors\.json\)/);
  const bad = run("check", f.dist, "--require", "gmo-fx,kabu");
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /kabu: the program qrp-provider-kabu is not in the dist/);
  assert.equal(run("check", f.dist, "--expect", "gmo-fx").status, 2);
  assert.equal(run("record", f.dist).status, 2);
  assert.equal(run("nothing", f.dist).status, 2);
});

// --- the ledger of what was handed out: the same BUILD_ID is the same build (update refuses it as already current) ---

function ledgerOf(f, entries) {
  const file = path.join(f.base, "ledger.json");
  fs.writeFileSync(file, JSON.stringify({ releases: entries }));
  return file;
}
const KIND = { kind: "handed-out", os: "linux" };

test("the ledger's line of a dist: BUILD_ID, kind, OS, where the connectors come from, and each one's name, version, source commit (and program hash, which is shown and not compared)", () => {
  const f = fixture({ git: true });
  const entries = recorded(f);
  assert.deepEqual(ledgerEntry(f.dist, KIND), {
    build_id: HOST,
    ...KIND,
    connectors_source: "external",
    connectors: [
      { name: "gmo-coin", version: "0.3.0", source_commit: f.commit, program_sha256: entries[0].program_sha256 },
      { name: "gmo-fx", version: "0.6.6", source_commit: f.commit, program_sha256: entries[1].program_sha256 },
    ],
  });
  const cmd = spawnSync(process.execPath, [script, "entry", f.dist, "--kind", "handed-out", "--os", "linux"], { encoding: "utf8" });
  assert.equal(cmd.status, 0);
  assert.deepEqual(JSON.parse(cmd.stdout), ledgerEntry(f.dist, KIND));
});

test("a BUILD_ID that was handed out with other connectors is stopped; a new BUILD_ID, the same connectors again, and another kind or OS pass", () => {
  const f = fixture({ git: true });
  recorded(f);
  const same = ledgerEntry(f.dist, KIND);
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, []), KIND), [], "not in the ledger");
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [same]), KIND), [], "the same connectors again");
  // gmo-fx is B: another version, built from another commit.
  const other = { ...same, connectors: same.connectors.map((c) => (c.name === "gmo-fx" ? { ...c, version: "0.6.7", source_commit: "b".repeat(40) } : c)) };
  const stopped = checkLedger(f.dist, ledgerOf(f, [other]), KIND);
  assert.equal(stopped.length, 1);
  assert.match(stopped[0], new RegExp(`BUILD_ID ${HOST} \\(handed-out, linux\\) was handed out with connectors .*gmo-fx@0\\.6\\.7`));
  assert.match(stopped[0], /raise the connector's version in its Cargo\.toml and its declaration/);
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [{ ...other, build_id: "c".repeat(40) }]), KIND), [], "a new BUILD_ID");
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [{ ...other, kind: "web" }]), KIND), [], "another kind");
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [{ ...other, os: "windows" }]), KIND), [], "another OS");
  // The same version from another commit is another build too (a fix without a version raised).
  const fixed = { ...same, connectors: same.connectors.map((c) => ({ ...c, source_commit: "d".repeat(40) })) };
  assert.equal(checkLedger(f.dist, ledgerOf(f, [fixed]), KIND).length, 1);
  // A connector missing, or one more, is another set.
  assert.equal(checkLedger(f.dist, ledgerOf(f, [{ ...same, connectors: same.connectors.slice(0, 1) }]), KIND).length, 1);
});

/** The dist without the connectors (made with --without-connectors). */
function withoutConnectors(f) {
  fs.rmSync(path.join(f.dist, "plugins"), { recursive: true });
  for (const name of Object.keys(NAMES)) fs.rmSync(path.join(f.dist, `qrp-provider-${name}`));
  fs.writeFileSync(path.join(f.dist, "connectors-not-included.txt"), "connectors not included: gmo-fx, gmo-coin\n");
}

test("a dist without the connectors (the web build) is its own entry; a source whose commit is not known cannot be put in the ledger", () => {
  const f = fixture();
  withoutConnectors(f);
  assert.deepEqual(ledgerEntry(f.dist, { kind: "web", os: "linux" }).connectors, []);
  assert.equal(ledgerEntry(f.dist, { kind: "web", os: "linux" }).connectors_source, "none");
  const g = fixture(); // no git: the commit is "none"
  recorded(g);
  const problems = checkLedger(g.dist, ledgerOf(g, []), KIND);
  assert.equal(problems.length, 2);
  assert.match(problems[0], /gmo-coin: the commit its source was built from is not known/);
  assert.match(checkLedger(g.dist, path.join(g.base, "nowhere.json"), KIND)[0], /the ledger .* cannot be read/);
});

test("the command: --ledger needs --kind and --os, and stops with 1 on a conflict", () => {
  const f = fixture({ git: true });
  recorded(f);
  const same = ledgerEntry(f.dist, KIND);
  const other = { ...same, connectors: same.connectors.map((c) => ({ ...c, version: "9.9.9" })) };
  const run = (...args) => spawnSync(process.execPath, [script, "check", f.dist, ...args], { encoding: "utf8" });
  assert.equal(run("--ledger", ledgerOf(f, [same])).status, 2);
  assert.equal(run("--ledger", ledgerOf(f, [same]), "--kind", "handed-out", "--os", "linux").status, 0);
  const bad = run("--ledger", ledgerOf(f, [other]), "--kind", "handed-out", "--os", "linux");
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /was handed out with connectors/);
});

test("a dist with the connectors built in the host's tree (no connectors.json) and one without them are not told apart by their lack of a record: each way is stopped", () => {
  const inTree = fixture(); // declarations and programs, no connectors.json
  const none = fixture();
  withoutConnectors(none);
  const a = ledgerEntry(inTree.dist, KIND);
  const b = ledgerEntry(none.dist, KIND);
  assert.equal(a.connectors_source, "in-tree");
  assert.deepEqual(a.connectors.map((c) => [c.name, c.version, c.source_commit]), [["gmo-coin", "0.3.0", "in-tree"], ["gmo-fx", "0.6.6", "in-tree"]]);
  assert.equal(b.connectors_source, "none");
  // In the ledger: the one, and this is the other (both ways).
  assert.match(checkLedger(none.dist, ledgerOf(none, [a]), KIND).join("\n"), /was handed out with connectors in-tree: gmo-coin@0\.3\.0\(in-tree\).*this dist has none: no connectors/);
  assert.match(checkLedger(inTree.dist, ledgerOf(inTree, [b]), KIND).join("\n"), /was handed out with connectors none: no connectors; this dist has in-tree: /);
  // The same again passes; so does the web kind of the one without connectors.
  assert.deepEqual(checkLedger(inTree.dist, ledgerOf(inTree, [a]), KIND), []);
  assert.deepEqual(checkLedger(none.dist, ledgerOf(none, [b]), { kind: "web", os: "linux" }), []);
  // In-tree and external are other sources of the same names.
  const external = fixture({ git: true });
  recorded(external);
  assert.equal(checkLedger(external.dist, ledgerOf(external, [a]), KIND).length, 1);
});

test("a dist that says neither that it carries the connectors nor that it does not, or says both, is stopped (no row says none by default)", () => {
  const f = fixture();
  fs.rmSync(path.join(f.dist, "plugins"), { recursive: true });
  for (const name of Object.keys(NAMES)) fs.rmSync(path.join(f.dist, `qrp-provider-${name}`));
  assert.equal(ledgerEntry(f.dist, KIND).connectors_source, "unknown");
  assert.match(checkLedger(f.dist, ledgerOf(f, []), KIND).join("\n"), /says neither that it carries the connectors .* nor that it does not/);
  const g = fixture();
  fs.writeFileSync(path.join(g.dist, "connectors-not-included.txt"), "connectors not included: gmo-fx, gmo-coin\n");
  assert.equal(ledgerEntry(g.dist, KIND).connectors_source, "unknown");
  assert.equal(checkLedger(g.dist, ledgerOf(g, []), KIND).length, 1);
});

test("--os, --kind are held to what the dist shows: the executable's format, demo/, and no connectors for web", () => {
  const f = fixture();
  const headers = { linux: [0x7f, 0x45, 0x4c, 0x46], windows: [0x4d, 0x5a, 0x90, 0x00], macos: [0xcf, 0xfa, 0xed, 0xfe] };
  for (const [os, bytes] of Object.entries(headers)) {
    fs.writeFileSync(path.join(f.dist, "quantsdig"), Buffer.from([...bytes, 0, 0, 0, 0]));
    assert.equal(executableOs(path.join(f.dist, "quantsdig")), os);
    const problems = checkLedger(f.dist, ledgerOf(f, []), KIND).join("\n");
    if (os === "linux") assert.equal(problems, "");
    else assert.match(problems, new RegExp(`--os is linux, and quantsdig in the dist is a ${os} executable`));
  }
  // A format that is not recognised is said, and does not stop.
  fs.writeFileSync(path.join(f.dist, "quantsdig"), "#!/bin/sh\n");
  const notes = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, []), KIND, notes), []);
  assert.match(notes.join("\n"), /quantsdig: the executable format is not one of ELF, PE, Mach-O: --os linux was not checked/);
  // demo/ is for other people; web has no connectors.
  fs.mkdirSync(path.join(f.dist, "demo"));
  assert.match(checkLedger(f.dist, ledgerOf(f, []), { kind: "own", os: "linux" }).join("\n"), /has demo\/ .*its kind is handed-out, not own/);
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, []), KIND, []), []);
  assert.match(checkLedger(f.dist, ledgerOf(f, []), { kind: "web", os: "linux" }).join("\n"), /kind web carries no connectors, and this dist does/);
});

const TREE_A = "a1".repeat(20);
const TREE_B = "b2".repeat(20);

test("the ledger's line carries host_tree and artifacts only when they are given (the line of a dist without them is as it was)", () => {
  const f = fixture({ git: true });
  recorded(f);
  const plain = ledgerEntry(f.dist, KIND);
  assert.equal("host_tree" in plain, false);
  assert.equal("artifacts" in plain, false);
  const installer = path.join(f.base, "QuantsDigStudio_x64-setup.exe");
  fs.writeFileSync(installer, "installer bytes");
  const run = (...args) => spawnSync(process.execPath, [script, "entry", f.dist, "--kind", "handed-out", "--os", "linux", ...args], { encoding: "utf8" });
  const cmd = run("--host-tree", TREE_A, "--artifact", `installer=${installer}`, "--artifact-sha256", `web-image=qd-web-demo=${"c".repeat(64)}`);
  assert.equal(cmd.status, 0, cmd.stderr);
  const line = JSON.parse(cmd.stdout);
  assert.equal(line.host_tree, TREE_A);
  assert.deepEqual(line.artifacts, [
    { kind: "installer", name: "QuantsDigStudio_x64-setup.exe", sha256: crypto.createHash("sha256").update("installer bytes").digest("hex") },
    { kind: "web-image", name: "qd-web-demo", sha256: "c".repeat(64) },
  ]);
  assert.deepEqual({ ...line, host_tree: undefined, artifacts: undefined }, { ...plain, host_tree: undefined, artifacts: undefined });
  // What is not a tree, a file or a sha256 is refused with 2, and nothing is printed.
  for (const args of [["--host-tree", "abc"], ["--artifact", "installer"], ["--artifact", `installer=${path.join(f.base, "nothing")}`], ["--artifact-sha256", "web-image=x=zz"]]) {
    const bad = run(...args);
    assert.equal(bad.status, 2, args.join(" "));
    assert.equal(bad.stdout, "");
  }
});

test("the same BUILD_ID from another tree is stopped; a row without host_tree (written before) is read and not compared", () => {
  const f = fixture({ git: true });
  recorded(f);
  const same = ledgerEntry(f.dist, KIND);
  const withTree = (tree) => ({ ...same, host_tree: tree });
  // The old row: no host_tree. It passes, with or without --host-tree.
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [same]), KIND), []);
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [same]), { ...KIND, hostTree: TREE_A }), []);
  // A row with a tree.
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [withTree(TREE_A)]), { ...KIND, hostTree: TREE_A }), []);
  const stopped = checkLedger(f.dist, ledgerOf(f, [withTree(TREE_A)]), { ...KIND, hostTree: TREE_B });
  assert.equal(stopped.length, 1);
  assert.match(stopped[0], new RegExp(`BUILD_ID ${HOST} \\(handed-out, linux\\) was handed out from the tree ${TREE_A}; this dist is from the tree ${TREE_B}`));
  // The tree is not given: shown, not stopped.
  const notes = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [withTree(TREE_A)]), KIND, notes), []);
  assert.match(notes.join("\n"), /--host-tree was not given, so the tree was not compared/);
  // Another BUILD_ID, kind or OS is another build: its tree is not compared.
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [{ ...withTree(TREE_A), kind: "web" }]), { ...KIND, hostTree: TREE_B }), []);
  assert.match(checkLedger(f.dist, ledgerOf(f, [withTree(TREE_A)]), { ...KIND, hostTree: "abc" }).join("\n"), /is not a 40-digit git tree/);
  // The command: the same.
  const run = spawnSync(process.execPath, [script, "check", f.dist, "--ledger", ledgerOf(f, [withTree(TREE_A)]), "--kind", "handed-out", "--os", "linux", "--host-tree", TREE_B], { encoding: "utf8" });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /was handed out from the tree/);
});

test("--host-tree is held to git where git has the commit: another tree stops, no checkout or no commit is a note, no tree given is not asked", () => {
  const f = fixture({ git: true });
  fs.writeFileSync(path.join(f.dist, "BUILD_ID"), `${f.commit}\n`);
  const tree = spawnSync("git", ["-C", f.src, "rev-parse", `${f.commit}^{tree}`], { encoding: "utf8" }).stdout.trim();
  assert.match(tree, /^[0-9a-f]{40}$/);
  const empty = path.join(f.base, "ledger-empty.json");
  fs.writeFileSync(empty, JSON.stringify({ releases: [] }));
  const REPO = { ...KIND, repo: f.src };
  // The tree git has: nothing to say. Another one: stopped, with the value to give.
  const notes = [];
  assert.deepEqual(checkLedger(f.dist, empty, { ...REPO, hostTree: tree }, notes).filter((p) => /host-tree/.test(p)), []);
  assert.deepEqual(notes.filter((n) => /host-tree/.test(n)), []);
  const wrong = checkLedger(f.dist, empty, { ...REPO, hostTree: TREE_B }, notes).filter((p) => /host-tree/.test(p));
  assert.equal(wrong.length, 1);
  assert.ok(wrong[0].includes(`git has the tree ${tree} for the commit ${f.commit}`));
  assert.ok(wrong[0].includes(`git rev-parse ${f.commit}^{tree}`));
  // Not asked when no tree is given, or when the BUILD_ID is not a commit (a label has no tree).
  const quiet = [];
  checkLedger(f.dist, empty, REPO, quiet);
  assert.deepEqual(quiet.filter((n) => /git/.test(n)), []);
  // No checkout at --repo, or a checkout without the commit: a note, not a stop.
  const none = [];
  assert.deepEqual(checkLedger(f.dist, empty, { ...KIND, repo: f.base, hostTree: TREE_B }, none).filter((p) => /host-tree/.test(p)), []);
  assert.match(none.join("\n"), /--host-tree was not checked against git: .* is not in a git checkout/);
  fs.writeFileSync(path.join(f.dist, "BUILD_ID"), `${HOST}\n`);
  const gone = [];
  assert.deepEqual(checkLedger(f.dist, empty, { ...REPO, hostTree: TREE_B }, gone).filter((p) => /host-tree/.test(p)), []);
  assert.match(gone.join("\n"), new RegExp(`--host-tree was not checked against git: the commit ${HOST} is not in the checkout`));
  // The commands: entry prints nothing and ends with 2 for another tree; check ends with 1.
  fs.writeFileSync(path.join(f.dist, "BUILD_ID"), `${f.commit}\n`);
  const cmd = (command, ...args) => spawnSync(process.execPath, [script, command, f.dist, "--kind", "handed-out", "--os", "linux", "--repo", f.src, ...args], { encoding: "utf8" });
  const bad = cmd("entry", "--host-tree", TREE_B);
  assert.equal(bad.status, 2);
  assert.equal(bad.stdout, "");
  assert.match(bad.stderr, /git has the tree/);
  const good = cmd("entry", "--host-tree", tree);
  assert.equal(good.status, 0, good.stderr);
  assert.equal(JSON.parse(good.stdout).host_tree, tree);
  const check = cmd("check", "--ledger", empty, "--host-tree", TREE_B);
  assert.equal(check.status, 1);
  assert.match(check.stderr, /git has the tree/);
});

test("another sha256 of an artifact under the same BUILD_ID is shown and does not stop; the same one is not mentioned", () => {
  const f = fixture({ git: true });
  recorded(f);
  const was = { ...ledgerEntry(f.dist, KIND), artifacts: [{ kind: "installer", name: "setup.exe", sha256: "d".repeat(64) }] };
  const quiet = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [was]), { ...KIND, artifacts: [{ kind: "installer", name: "setup.exe", sha256: "d".repeat(64) }] }, quiet), []);
  assert.deepEqual(quiet, []);
  const notes = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [was]), { ...KIND, artifacts: [{ kind: "installer", name: "setup.exe", sha256: "e".repeat(64) }] }, notes), []);
  assert.equal(notes.length, 1);
  assert.match(notes[0], /installer setup\.exe was handed out under BUILD_ID .* with the sha256 dddddddddddd; this one is eeeeeeeeeeee/);
  // The command: the same note, and the end is 0.
  const run = spawnSync(process.execPath, [script, "check", f.dist, "--ledger", ledgerOf(f, [was]), "--kind", "handed-out", "--os", "linux", "--artifact-sha256", `installer=setup.exe=${"e".repeat(64)}`], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stderr, /dist-check: note: installer setup\.exe was handed out under BUILD_ID/);
  // Another name is another thing; a row from before has no artifacts.
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [was]), { ...KIND, artifacts: [{ kind: "installer", name: "other.exe", sha256: "e".repeat(64) }] }, []), []);
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [ledgerEntry(f.dist, KIND)]), { ...KIND, artifacts: [{ kind: "installer", name: "setup.exe", sha256: "e".repeat(64) }] }, []), []);
});

test("--ledger stops a BUILD_ID that is not a 40-digit commit (a label is for trying a build); the check without --ledger does not", () => {
  const f = fixture({ git: true });
  recorded(f);
  fs.writeFileSync(path.join(f.dist, "BUILD_ID"), "rehearsal\n");
  const problems = checkLedger(f.dist, ledgerOf(f, []), KIND);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /BUILD_ID "rehearsal" is not a 40-digit commit/);
  const g = fixture({ git: true });
  recorded(g);
  assert.deepEqual(checkLedger(g.dist, ledgerOf(g, []), KIND), []);
});

test("the same sources with another program are shown and do not stop; the same program is not mentioned", () => {
  const f = fixture({ git: true });
  recorded(f);
  const first = ledgerEntry(f.dist, KIND);
  const quiet = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [first]), KIND, quiet), []);
  assert.deepEqual(quiet.filter((n) => /was handed out under/.test(n)), []);
  // Built again from the same commit, bytes that are not the same.
  fs.appendFileSync(path.join(f.dist, "qrp-provider-gmo-fx"), "# another build\n");
  recorded(f);
  const notes = [];
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [first]), KIND, notes), []);
  assert.equal(notes.length, 1);
  assert.match(notes[0], /gmo-fx@0\.6\.6 \(.*\) was handed out under BUILD_ID .* with the program [0-9a-f]{12}; this dist has [0-9a-f]{12}/);
  assert.match(notes[0], /a home that has the first keeps it/);
  // The command prints the note and still ends with 0.
  const run = spawnSync(process.execPath, [script, "check", f.dist, "--ledger", ledgerOf(f, [first]), "--kind", "handed-out", "--os", "linux"], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stderr, /dist-check: note: gmo-fx@0\.6\.6/);
});

test("--hello: a declaration with secret parameters gets made-up values in hello, and only then does the account program declare its accounts", { skip: !unix }, () => {
  // A program that declares the account features only when its `hello` carries secrets (as the account build of gmo-fx does).
  const onlyWithSecrets = `#!/bin/sh\nread line\ncase "$line" in *'"secrets"'*) S='{"features":{"accounts.list":{}}}';; *) S='{"features":{}}';; esac\nprintf '{"id":1,"result":{"epoch":"e","now":"t","protocol":"0.2","provider":{"name":"gmo-fx","version":"0.6.6"}}}\\n'\nread line\nprintf '{"id":2,"result":%s}\\n' "$S"\n`;
  const keyed = (f, optional) => fs.writeFileSync(path.join(f.dist, "plugins", "gmo-fx", "provider.json"), JSON.stringify({ name: "gmo-fx", version: "0.6.6", protocol: { min: "0.2", max: "0.2" }, params: [{ name: "api_key", kind: "secret", optional, label: "k" }] }));
  const a = fixture();
  keyed(a, true);
  fs.writeFileSync(path.join(a.dist, "qrp-provider-gmo-fx"), onlyWithSecrets, { mode: 0o755 });
  assert.deepEqual(check(a.dist, { require: REQUIRE, hello: true }), []);
  // A declaration without secret parameters gets none, so the same program shows no accounts: that is the public build.
  const b = fixture();
  fs.writeFileSync(path.join(b.dist, "qrp-provider-gmo-fx"), onlyWithSecrets, { mode: 0o755 });
  assert.deepEqual(check(b.dist, { require: REQUIRE, hello: true }), []);
});

test("--hello: gmo-fx's program and declaration have to be the same build (the account part and the key go together)", { skip: !unix }, () => {
  const WITH = '{"features":{"accounts.list":{},"events":{}}}';
  const WITHOUT = '{"features":{"events":{}}}';
  const keyed = (f) => fs.writeFileSync(path.join(f.dist, "plugins", "gmo-fx", "provider.json"), JSON.stringify({ name: "gmo-fx", version: "0.6.6", protocol: { min: "0.2", max: "0.2" }, params: [{ name: "api_key", kind: "secret", label: "k" }] }));
  const put = (f, spec) => fs.writeFileSync(path.join(f.dist, "qrp-provider-gmo-fx"), program("gmo-fx", "0.6.6", "0.2", spec), { mode: 0o755 });
  // The same build: with the account part and a declaration with the key; without it and a declaration without.
  const a = fixture();
  keyed(a);
  put(a, WITH);
  assert.deepEqual(check(a.dist, { require: REQUIRE, hello: true }), []);
  const b = fixture();
  put(b, WITHOUT);
  assert.deepEqual(check(b.dist, { require: REQUIRE, hello: true }), []);
  // The account part with the declaration that asks for no key, and the public program with the declaration that asks for it.
  const c = fixture();
  put(c, WITH);
  assert.match(check(c.dist, { require: REQUIRE, hello: true }).join("\n"), /gmo-fx: the program has the account part but its declaration does not ask for the key: they are not the same build/);
  const d = fixture();
  keyed(d);
  put(d, WITHOUT);
  assert.match(check(d.dist, { require: REQUIRE, hello: true }).join("\n"), /gmo-fx: the program does not have the account part but its declaration asks for the key/);
});

// A connector built from the host's own tree (and, for gmo-fx, with a checkout laid over it): its source is the host's commit.

/** `fixture` with gmo-coin built from a directory of the host's tree and gmo-fx from the tree with the checkout `f.src/provider-gmo-fx` over it. */
function treeFixture() {
  const f = fixture({ git: true });
  const tree = path.join(f.base, "tree-gmo-coin");
  fs.mkdirSync(tree);
  fs.writeFileSync(path.join(tree, "Cargo.lock"), "lock of gmo-coin in the tree\n");
  const copy = path.join(f.base, "copy-gmo-fx");
  fs.mkdirSync(copy);
  fs.writeFileSync(path.join(copy, "Cargo.lock"), "lock of gmo-fx in the tree\n");
  const entries = record(f.dist, { hostBuild: HOST, connectorsDir: f.src, fromTree: { "gmo-coin": tree, "gmo-fx": copy }, overlay: { "gmo-fx": path.join(f.src, "provider-gmo-fx") } });
  return { ...f, entries };
}

test("record: a connector built from the host's tree has the host's commit as its source, and an overlay adds the commit of the checkout laid over it", () => {
  const f = treeFixture();
  const [coin, fx] = f.entries;
  assert.deepEqual(coin.source, { commit: HOST, dirty: false, origin: "host-tree" });
  assert.equal(coin.overlay, undefined);
  assert.deepEqual(fx.source, { commit: HOST, dirty: false, origin: "host-tree" });
  assert.deepEqual(fx.overlay, sourceOf(path.join(f.src, "provider-gmo-fx")));
  assert.notEqual(coin.cargo_lock_sha256, fx.cargo_lock_sha256);
  assert.deepEqual(check(f.dist, { require: REQUIRE, buildId: HOST }), []);
  // An overlay needs a tree that it is laid over.
  const g = fixture({ git: true });
  assert.throws(() => record(g.dist, { hostBuild: HOST, connectorsDir: g.src, overlay: { "gmo-fx": path.join(g.src, "provider-gmo-fx") } }), /an overlay is laid over the host's tree/);
});

test("--connectors-commit is held to the connectors' checkout: not to a connector from the host's tree, and to the overlay of one that has it", () => {
  const f = treeFixture();
  const overlayCommit = f.entries[1].overlay.commit;
  assert.deepEqual(check(f.dist, { require: REQUIRE, connectorsCommit: overlayCommit }), []);
  const bad = check(f.dist, { require: REQUIRE, connectorsCommit: "cd".repeat(20) }).join("\n");
  assert.match(bad, /gmo-fx: built from .*, not cdcd/);
  assert.doesNotMatch(bad, /gmo-coin: built from/);
  // A checkout with changes under the overlay is a finding.
  const file = path.join(f.dist, "connectors.json");
  const text = JSON.parse(fs.readFileSync(file, "utf8"));
  text.connectors.find((c) => c.name === "gmo-fx").overlay.dirty = true;
  fs.writeFileSync(file, JSON.stringify(text));
  assert.match(check(f.dist, { require: REQUIRE }).join("\n"), /gmo-fx: built from a checkout with changes/);
});

test("the ledger tells a connector from the host's tree, one with an overlay (and which), and one from another checkout apart", () => {
  const f = treeFixture();
  const entry = ledgerEntry(f.dist, KIND);
  assert.deepEqual(entry.connectors.map((c) => [c.name, c.source_commit]), [
    ["gmo-coin", "host-tree"],
    ["gmo-fx", `host-tree+${f.entries[1].overlay.commit}`],
  ]);
  assert.equal(entry.connectors_source, "external");
  // Another overlay commit under the same BUILD_ID is another build of the connectors: the ledger stops it.
  const other = { ...entry, connectors: entry.connectors.map((c) => (c.name === "gmo-fx" ? { ...c, source_commit: "host-tree+" + "ab".repeat(20) } : c)) };
  assert.deepEqual(checkLedger(f.dist, ledgerOf(f, [entry]), KIND), []);
  assert.match(checkLedger(f.dist, ledgerOf(f, [other]), KIND).join("\n"), /gmo-fx/);
});

test("the command: record takes --from-tree and --overlay (name=dir) more than once, and wants name=dir", () => {
  const f = fixture({ git: true });
  const tree = path.join(f.base, "t");
  fs.mkdirSync(tree);
  fs.writeFileSync(path.join(tree, "Cargo.lock"), "x\n");
  const ok = spawnSync(process.execPath, [script, "record", f.dist, "--host-build", HOST, "--connectors-dir", f.src, "--from-tree", `gmo-fx=${tree}`, "--from-tree", `gmo-coin=${tree}`, "--overlay", `gmo-fx=${f.src}/provider-gmo-fx`], { encoding: "utf8" });
  assert.equal(ok.status, 0, ok.stderr);
  const file = JSON.parse(fs.readFileSync(path.join(f.dist, "connectors.json"), "utf8"));
  assert.deepEqual(file.connectors.map((c) => c.source.origin), ["host-tree", "host-tree"]);
  const bad = spawnSync(process.execPath, [script, "record", f.dist, "--host-build", HOST, "--connectors-dir", f.src, "--from-tree", "gmo-fx"], { encoding: "utf8" });
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /this is name=directory/);
});

// The ledger of where the connectors' sources come from (`--sources`): the dist carries it, connectors.json records its hash.
const SHA40 = (c) => c.repeat(40);
const SHA64 = (c) => c.repeat(64);
function provenanceOf(names, { assembled = "work-dir-commit", studio = SHA40("a") } = {}) {
  return {
    studio_commit: studio,
    assembled_in: { kind: "work-dir", commit: assembled },
    connectors: names.map((name) => ({
      name,
      parts: [
        { part: "public", repo: "providers", commit: SHA40("b"), tree_sha256: SHA64("c") },
        ...(name === "gmo-fx" ? [{ part: "account", repo: "internal", commit: SHA40("d"), tree_sha256: SHA64("e"), path: "examples/provider-gmo-fx/account" }] : []),
      ],
    })),
  };
}
function writeLedger(f, ledger, name = "connector-sources.json") {
  const file = path.join(f.base, name);
  fs.writeFileSync(file, `${JSON.stringify(ledger, null, 2)}\n`);
  return file;
}

test("record --sources: the dist carries the ledger, connectors.json records its hash, and the check holds the dist to it", () => {
  const f = fixture({ git: true });
  const file = writeLedger(f, provenanceOf(["gmo-fx", "gmo-coin"]));
  record(f.dist, { hostBuild: HOST, connectorsDir: f.src, sources: file });
  const recordedFile = JSON.parse(fs.readFileSync(path.join(f.dist, "connectors.json"), "utf8"));
  assert.equal(recordedFile.sources.file, SOURCES_FILE);
  assert.match(recordedFile.sources.sha256, /^[0-9a-f]{64}$/);
  assert.equal(fs.readFileSync(path.join(f.dist, SOURCES_FILE), "utf8"), fs.readFileSync(file, "utf8"));
  assert.deepEqual(check(f.dist, { require: REQUIRE, buildId: HOST, requireSources: true }), []);
});

test("without --sources connectors.json is the one it was (no sources key); the ledger is only asked for by --require-sources", () => {
  const f = fixture({ git: true });
  recorded(f);
  assert.equal("sources" in JSON.parse(fs.readFileSync(path.join(f.dist, "connectors.json"), "utf8")), false);
  assert.deepEqual(check(f.dist, { require: REQUIRE, buildId: HOST }), []);
  assert.match(check(f.dist, { require: REQUIRE, buildId: HOST, requireSources: true }).join("\n"), /does not record where the sources/);
});

test("record --sources stops on a ledger that is not good: a connector missing, a commit or hash that is not one, a name twice", () => {
  const f = fixture({ git: true });
  const run = (ledger) => () => record(f.dist, { hostBuild: HOST, connectorsDir: f.src, sources: writeLedger(f, ledger) });
  assert.throws(run(provenanceOf(["gmo-fx"])), /gmo-coin is built from the connectors' sources and is not in it/);
  const shortCommit = provenanceOf(["gmo-fx", "gmo-coin"]);
  shortCommit.connectors[0].parts[0].commit = "abc";
  assert.throws(run(shortCommit), /commit is not a 40-digit commit/);
  const badHash = provenanceOf(["gmo-fx", "gmo-coin"]);
  badHash.connectors[1].parts[0].tree_sha256 = "x";
  assert.throws(run(badHash), /tree_sha256 is not a SHA-256/);
  const twice = provenanceOf(["gmo-fx", "gmo-coin", "gmo-coin"]);
  assert.throws(run(twice), /gmo-coin is listed twice/);
  const noAssembled = provenanceOf(["gmo-fx", "gmo-coin"]);
  delete noAssembled.assembled_in;
  assert.throws(run(noAssembled), /assembled_in\.commit is missing/);
  assert.equal(fs.existsSync(path.join(f.dist, "connectors.json")), false, "nothing is written when the ledger is refused");
  assert.match(readSources(path.join(f.base, "nothing.json")).problems.join(), /ENOENT|no such file/i);
});

test("a connector built from the host's tree alone needs no entry in the ledger; one with an overlay does", () => {
  const f = fixture({ git: true });
  const tree = path.join(f.base, "tree-coin");
  fs.mkdirSync(tree);
  fs.writeFileSync(path.join(tree, "Cargo.lock"), "lock\n");
  const only = writeLedger(f, provenanceOf(["gmo-fx"]));
  record(f.dist, { hostBuild: HOST, connectorsDir: f.src, fromTree: { "gmo-coin": tree }, sources: only });
  assert.deepEqual(check(f.dist, { require: REQUIRE, buildId: HOST, requireSources: true }), []);
  const g = fixture({ git: true });
  const treeG = path.join(g.base, "tree-fx");
  fs.mkdirSync(treeG);
  fs.writeFileSync(path.join(treeG, "Cargo.lock"), "lock\n");
  const missingFx = writeLedger(g, provenanceOf(["gmo-coin"]));
  assert.throws(() => record(g.dist, { hostBuild: HOST, connectorsDir: g.src, fromTree: { "gmo-fx": treeG }, overlay: { "gmo-fx": path.join(g.src, "provider-gmo-fx") }, sources: missingFx }), /gmo-fx is built from the connectors' sources and is not in it/);
});

test("the check finds a ledger that was changed, taken out, or put in without being recorded", () => {
  const f = fixture({ git: true });
  record(f.dist, { hostBuild: HOST, connectorsDir: f.src, sources: writeLedger(f, provenanceOf(["gmo-fx", "gmo-coin"])) });
  const target = path.join(f.dist, SOURCES_FILE);
  const original = fs.readFileSync(target, "utf8");
  fs.writeFileSync(target, original.replace(SHA40("b"), SHA40("f")));
  assert.match(check(f.dist, { require: REQUIRE, buildId: HOST }).join("\n"), /is not the one recorded \(sha256\)/);
  fs.rmSync(target);
  assert.match(check(f.dist, { require: REQUIRE, buildId: HOST }).join("\n"), /connector-sources\.json is not in the dist/);
  const g = fixture({ git: true });
  recorded(g);
  fs.writeFileSync(path.join(g.dist, SOURCES_FILE), "{}\n");
  assert.match(check(g.dist, { require: REQUIRE, buildId: HOST }).join("\n"), /is in the dist and connectors\.json does not record it/);
});

test("a ledger that starts with a byte order mark is read; one that cannot be read is reported once, not as every connector missing", () => {
  const f = fixture({ git: true });
  const bom = path.join(f.base, "connector-sources-bom.json");
  fs.writeFileSync(bom, `\uFEFF${JSON.stringify(provenanceOf(["gmo-fx", "gmo-coin"]), null, 2)}\n`);
  assert.deepEqual(readSources(bom).problems, []);
  record(f.dist, { hostBuild: HOST, connectorsDir: f.src, sources: bom });
  assert.deepEqual(check(f.dist, { require: REQUIRE, buildId: HOST, requireSources: true }), []);

  const broken = path.join(f.base, "connector-sources-broken.json");
  fs.writeFileSync(broken, "{ not json\n");
  const g = fixture({ git: true });
  assert.throws(
    () => record(g.dist, { hostBuild: HOST, connectorsDir: g.src, sources: broken }),
    (error) => /connector-sources\.json: /.test(error.message) && !/is not in it/.test(error.message),
  );

  const h = fixture({ git: true });
  record(h.dist, { hostBuild: HOST, connectorsDir: h.src, sources: writeLedger(h, provenanceOf(["gmo-fx", "gmo-coin"])) });
  fs.copyFileSync(broken, path.join(h.dist, SOURCES_FILE));
  const recordFile = path.join(h.dist, "connectors.json");
  const recordedJson = JSON.parse(fs.readFileSync(recordFile, "utf8"));
  recordedJson.sources.sha256 = crypto.createHash("sha256").update(fs.readFileSync(broken)).digest("hex");
  fs.writeFileSync(recordFile, `${JSON.stringify(recordedJson, null, 2)}\n`);
  const problems = check(h.dist, { require: REQUIRE, buildId: HOST, requireSources: true });
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /connector-sources\.json: /);
});

test("the command: record --sources and check --require-sources; a wrong ledger stops record with 1", () => {
  const f = fixture({ git: true });
  const file = writeLedger(f, provenanceOf(["gmo-fx", "gmo-coin"]));
  const rec = spawnSync(process.execPath, [script, "record", f.dist, "--host-build", HOST, "--connectors-dir", f.src, "--sources", file], { encoding: "utf8" });
  assert.equal(rec.status, 0, rec.stderr);
  const ok = spawnSync(process.execPath, [script, "check", f.dist, "--require", "gmo-fx,gmo-coin", "--require-sources"], { encoding: "utf8" });
  assert.equal(ok.status, 0, ok.stderr);
  const g = fixture({ git: true });
  const bad = spawnSync(process.execPath, [script, "record", g.dist, "--host-build", HOST, "--connectors-dir", g.src, "--sources", writeLedger(g, provenanceOf(["gmo-fx"]))], { encoding: "utf8" });
  assert.equal(bad.status, 1);
  assert.match(bad.stderr, /is not in it/);
});
