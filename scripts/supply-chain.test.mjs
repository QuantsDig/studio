import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import zlib from "node:zlib";
import {
  affectedBy,
  checkAssets,
  checkExceptions,
  checkNpmLock,
  decideNotify,
  evaluateHealth,
  diffLocks,
  exitCodeOf,
  groupHits,
  matchOsv,
  parseAssetTable,
  parseCargoLock,
  parseNpmLock,
  render,
  renderSummary,
  runCheck,
  runCollation,
  scanSecrets,
  statusOf,
  updateState,
  zipEntries,
} from "./supply-chain.mjs";

const NOW = Date.parse("2026-12-26T12:00:00Z");
const policy = () => ({
  npm: {
    registry: "https://registry.npmjs.org/",
    allowedLicenses: ["MIT", "Apache-2.0"],
    allowedLicensesDevOnly: ["MPL-2.0"],
    installScripts: ["fsevents"],
    banned: ["evil-pkg"],
  },
  rust: { allowedSources: ["registry+https://github.com/rust-lang/crates.io-index"], banned: ["openssl-sys"] },
  assets: { extensions: ["png", "html", "csv"], index: "docs/legal/third-party-assets.md" },
  stale: { osvDays: 3, rustsecDays: 7, runHours: 30, successHours: 48 },
  exceptions: [],
});
const exception = (over) => ({ id: "X1", kind: "secret", subject: "a.rs", reason: "a test value", owner: "環境側", expires: "2027-06-30", ...over });

// ------------------------------------------------------------------------------------------ exceptions

test("an exception without a reason, an owner or an expiry, a repeated id and a bad date are findings", () => {
  const p = policy();
  p.exceptions = [exception({ reason: "" }), exception({ id: "X2", owner: "" }), exception({ id: "X3", expires: "soon" }), exception()];
  const found = checkExceptions(p, NOW);
  const text = found.map((f) => `${f.subject}:${f.message}`).join("\n");
  assert.match(text, /X1:the exception has no reason/);
  assert.match(text, /X2:the exception has no owner/);
  assert.match(text, /X3:the expiry is not a date/);
  assert.match(text, /X1:the id is used twice/);
  assert.equal(statusOf(found), "FAIL");
});

test("an expired exception fails, one that ends within 30 days is only told, a good one is silent", () => {
  const p = policy();
  p.exceptions = [exception({ id: "OLD", expires: "2026-12-25" }), exception({ id: "SOON", expires: "2027-01-10" }), exception({ id: "FINE" })];
  const found = checkExceptions(p, NOW);
  assert.deepEqual(found.map((f) => [f.subject, f.level]).sort(), [["OLD", "fail"], ["SOON", "note"]]);
});

test("deny.toml's ignore ids and the register's rustsec exceptions are the same set", () => {
  const deny = `[advisories]\nignore = [\n    { id = "RUSTSEC-2024-0429", reason = "x" },\n    { id = "RUSTSEC-2025-0001", reason = "y" },\n]\n`;
  const p = policy();
  p.exceptions = [exception({ id: "R1", kind: "rustsec", subject: "RUSTSEC-2024-0429" }), exception({ id: "R2", kind: "rustsec", subject: "RUSTSEC-2020-0099" })];
  const found = checkExceptions(p, NOW, deny);
  const text = found.map((f) => `${f.subject}:${f.message}`).join("\n");
  assert.match(text, /RUSTSEC-2025-0001:deny\.toml ignores it, but the register has no exception/);
  assert.match(text, /RUSTSEC-2020-0099:.*no longer ignores/);
  assert.equal(found.filter((f) => f.subject === "RUSTSEC-2024-0429").length, 0);
});

// --------------------------------------------------------------------------------------------- npm locks

const lockOf = (packages) => ({ packages: { "": {}, ...packages } });
const good = (over = {}) => ({ version: "1.0.0", resolved: "https://registry.npmjs.org/x/-/x-1.0.0.tgz", integrity: "sha512-abc", license: "MIT", ...over });

test("a normal npm lock passes, the findings name direct and transitive", () => {
  const lock = lockOf({ "node_modules/react": good(), "node_modules/dev-tool": good({ dev: true, license: "MPL-2.0" }) });
  const found = checkNpmLock({ file: "f/package-lock.json", lock, pkg: { dependencies: { react: "1" } }, policy: policy(), today: NOW });
  assert.deepEqual(found, []);
});

test("an npm lock with a bad licence, another registry, no integrity, an install script or a banned name fails, each once", () => {
  const lock = lockOf({
    "node_modules/gpl": good({ license: "GPL-3.0" }),
    "node_modules/mpl-in-prod": good({ license: "MPL-2.0" }),
    "node_modules/elsewhere": good({ resolved: "https://evil.example/x.tgz" }),
    "node_modules/nohash": good({ integrity: undefined }),
    "node_modules/installs": good({ hasInstallScript: true }),
    "node_modules/fsevents": good({ hasInstallScript: true, dev: true }),
    "node_modules/evil-pkg": good(),
    "node_modules/linked": { version: "1.0.0", link: true },
  });
  const found = checkNpmLock({ file: "l", lock, pkg: { dependencies: { gpl: "1" } }, policy: policy(), today: NOW });
  const by = (name) => found.filter((f) => f.subject.includes(`: ${name}@`)).map((f) => f.message);
  assert.match(by("gpl")[0], /GPL-3\.0.*not in the allowed list/);
  assert.match(found.find((f) => f.subject.includes("gpl@")).subject, /\(direct\)/);
  assert.match(by("mpl-in-prod")[0], /MPL-2\.0.*what is handed out/);
  assert.match(by("elsewhere")[0], /evil\.example/);
  assert.match(by("nohash")[0], /no integrity/);
  assert.match(by("installs")[0], /install script/);
  assert.deepEqual(by("fsevents"), []);
  assert.match(by("evil-pkg")[0], /banned/);
  assert.match(by("linked")[0], /not taken from a registry/);
  assert.equal(statusOf(found), "FAIL");
});

test("an unexpired exception lets a licence or an install script through", () => {
  const p = policy();
  p.exceptions = [exception({ id: "L", kind: "npm-license", subject: "gpl" }), exception({ id: "I", kind: "npm-install-script", subject: "installs" })];
  const lock = lockOf({ "node_modules/gpl": good({ license: "GPL-3.0" }), "node_modules/installs": good({ hasInstallScript: true }) });
  assert.deepEqual(checkNpmLock({ file: "l", lock, pkg: {}, policy: p, today: NOW }), []);
  p.exceptions[0].expires = "2026-12-01";
  assert.equal(checkNpmLock({ file: "l", lock, pkg: {}, policy: p, today: NOW }).length, 1);
});

// ---------------------------------------------------------------------------------------- lock differences

const CARGO = (packages) => packages.map(([n, v, s]) => `[[package]]\nname = "${n}"\nversion = "${v}"\n${s ? `source = "${s}"\n` : ""}`).join("\n");
const CRATES = "registry+https://github.com/rust-lang/crates.io-index";

test("Cargo.lock is read as name@version → source, a path crate has no source", () => {
  const map = parseCargoLock(`# comment\nversion = 4\n\n${CARGO([["a", "1.0.0", CRATES], ["own", "0.1.0"]])}`);
  assert.equal(map.get("a@1.0.0"), CRATES);
  assert.equal(map.get("own@0.1.0"), "(path)");
});

test("a lock difference tells what was added, and fails a source outside the policy, a banned name or a new install script", () => {
  const before = parseCargoLock(CARGO([["a", "1.0.0", CRATES]]));
  const fine = parseCargoLock(CARGO([["a", "1.0.1", CRATES], ["b", "2.0.0", CRATES]]));
  const found = diffLocks({ file: "Cargo.lock", kind: "cargo", before, after: fine, policy: policy() });
  assert.deepEqual(found.map((f) => f.level), ["note"]);
  assert.match(found[0].message, /2 added, 1 removed \(1 new names\): b/);
  const bad = parseCargoLock(CARGO([["a", "1.0.0", CRATES], ["git-dep", "0.1.0", "git+https://example.com/x"], ["openssl-sys", "0.9.0", CRATES]]));
  const failed = diffLocks({ file: "Cargo.lock", kind: "cargo", before, after: bad, policy: policy() });
  assert.deepEqual(failed.filter((f) => f.level === "fail").map((f) => f.message.split(":")[0]).sort(), ["a banned dependency was added", "a source outside the policy"]);
  const npmBefore = parseNpmLock(lockOf({ "node_modules/a": good() }));
  const npmAfter = parseNpmLock(lockOf({ "node_modules/a": good(), "node_modules/n": good({ hasInstallScript: true }), "node_modules/o": good({ resolved: "https://x.example/o.tgz" }) }));
  const npm = diffLocks({ file: "p", kind: "npm", before: npmBefore, after: npmAfter, policy: policy() });
  assert.deepEqual(npm.filter((f) => f.level === "fail").map((f) => f.message.slice(0, 20)).sort(), ["a new install script", "a source outside the"]);
});

test("a crate of this repository whose version moves is not a new source (it has no source: it is our own code)", () => {
  const before = parseCargoLock(CARGO([["own", "0.3.0"], ["a", "1.0.0", CRATES]]));
  const after = parseCargoLock(CARGO([["own", "0.4.0"], ["a", "1.0.0", CRATES]]));
  const found = diffLocks({ file: "Cargo.lock", kind: "cargo", before, after, policy: policy() });
  assert.deepEqual(found.map((f) => f.level), ["note"]);
});

test("an unchanged lock says nothing", () => {
  const same = parseCargoLock(CARGO([["a", "1.0.0", CRATES]]));
  assert.deepEqual(diffLocks({ file: "Cargo.lock", kind: "cargo", before: same, after: same, policy: policy() }), []);
});

// ------------------------------------------------------------------------------------------------ secrets

test("secrets: a key of a known form, a private key and an assigned long value are found, a made-up short one is not; the value is not printed", () => {
  const files = [
    { path: "a.rs", text: `let k = "AKIA${"A".repeat(16)}";\nlet ok = "not-a-secret";` },
    { path: "b.md", text: `${"-----BEGIN RSA "}${"PRIVATE KEY-----"}\nabc` },
    { path: "c.json", text: `{"api_${"key"}": "${"abcdefghijklmnopqrst"}uvwxyz012345"}` },
    { path: "d.ts", text: `const token = "short";` },
    { path: "Cargo.lock", text: `checksum = "AKIA${"B".repeat(16)}"` },
    { path: "e.png", text: `AKIA${"C".repeat(16)}` },
  ];
  const found = scanSecrets(files, policy(), NOW);
  assert.deepEqual(found.map((f) => f.subject), ["a.rs:1", "b.md:1", "c.json:1"]);
  assert.ok(found.every((f) => !f.message.includes("AKIA") && !f.message.includes("abcdefghijkl")));
});

test("secrets: a file with an unexpired exception is skipped, an expired one is not", () => {
  const files = [{ path: "a.rs", text: `let k = "AKIA${"A".repeat(16)}";` }];
  const p = policy();
  p.exceptions = [exception({ subject: "a.rs" })];
  assert.deepEqual(scanSecrets(files, p, NOW), []);
  p.exceptions[0].expires = "2026-01-01";
  assert.equal(scanSecrets(files, p, NOW).length, 1);
});

// ------------------------------------------------------------------------------------- third-party material

const TABLE = (rows) => `# Third-party material\n\nsome text | not a table\n\n| パス | 台帳ID | 項目 | 状態 |\n|---|---|---|---|\n${rows.map((r) => `| ${r.join(" | ")} |`).join("\n")}\n\nafter the table\n| パス | other |\n`;

test("assets: the table of third-party material is read by its columns, with the backticks and the other columns dropped", () => {
  const rows = parseAssetTable(TABLE([["`docs/screens/*.png`", "A5", "screens", "ok"], ["foo.csv", "own", "table", "ok"]]));
  assert.deepEqual(rows, [{ glob: "docs/screens/*.png", id: "A5" }, { glob: "foo.csv", id: "own" }]);
  assert.deepEqual(parseAssetTable("| a | b |\n|---|---|\n| 1 | 2 |"), []);
});

test("assets: a tracked file the table does not cover, a row without an id and a row that covers no tracked file fail; a row may name code", () => {
  const rows = parseAssetTable(TABLE([["docs/screens/*.png", "A5", "", ""], ["old/*.html", "A9", "", ""], ["foo.csv", "", "", ""], ["crates/x/tests/frozen/**", "A23", "", ""], ["src/main.rs", "own", "", ""]]));
  const found = checkAssets(["docs/screens/a.png", "docs/screens/b.png", "new/logo.png", "src/main.rs", "foo.csv", "crates/x/tests/frozen/a/b.py"], rows, policy());
  const text = found.map((f) => `${f.subject}|${f.message}`).join("\n");
  assert.match(text, /new\/logo\.png\|new third-party or own material/);
  assert.match(text, /old\/\*\.html\|the row covers no tracked file/);
  assert.match(text, /foo\.csv\|the row has no ledger id/);
  assert.doesNotMatch(text, /docs\/screens/);
  assert.doesNotMatch(text, /main\.rs/);
  assert.doesNotMatch(text, /frozen/);
  assert.match(checkAssets(["a.png"], [], policy())[0].message, /no table with the columns/);
});

// ------------------------------------------------------------------------------------------ zip and OSV

/** A zip of stored entries, made here: [{name, text}]. */
function makeZip(entries, { deflate = false, zip64 = false } = {}) {
  const local = [];
  const central = [];
  let offset = 0;
  for (const { name, text } of entries) {
    const nameBuffer = Buffer.from(name);
    const raw = Buffer.from(text);
    const data = deflate ? zlib.deflateRawSync(raw) : raw;
    const crc = zlib.crc32(raw);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt16LE(deflate ? 8 : 0, 8);
    head.writeUInt32LE(crc, 14);
    head.writeUInt32LE(data.length, 18);
    head.writeUInt32LE(raw.length, 22);
    head.writeUInt16LE(nameBuffer.length, 26);
    local.push(head, nameBuffer, data);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt16LE(20, 4);
    entry.writeUInt16LE(20, 6);
    entry.writeUInt16LE(deflate ? 8 : 0, 10);
    entry.writeUInt32LE(crc, 16);
    entry.writeUInt32LE(data.length, 20);
    entry.writeUInt32LE(raw.length, 24);
    entry.writeUInt16LE(nameBuffer.length, 28);
    entry.writeUInt32LE(offset, 42);
    central.push(entry, nameBuffer);
    offset += 30 + nameBuffer.length + data.length;
  }
  const centralBuffer = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(zip64 ? 0xffff : entries.length, 8);
  end.writeUInt16LE(zip64 ? 0xffff : entries.length, 10);
  end.writeUInt32LE(centralBuffer.length, 12);
  end.writeUInt32LE(zip64 ? 0xffffffff : offset, 16);
  if (!zip64) return Buffer.concat([...local, centralBuffer, end]);
  const record = Buffer.alloc(56);
  record.writeUInt32LE(0x06064b50, 0);
  record.writeBigUInt64LE(44n, 4);
  record.writeBigUInt64LE(BigInt(entries.length), 24);
  record.writeBigUInt64LE(BigInt(entries.length), 32);
  record.writeBigUInt64LE(BigInt(centralBuffer.length), 40);
  record.writeBigUInt64LE(BigInt(offset), 48);
  const locator = Buffer.alloc(20);
  locator.writeUInt32LE(0x07064b50, 0);
  locator.writeBigUInt64LE(BigInt(offset + centralBuffer.length), 8);
  locator.writeUInt32LE(1, 16);
  return Buffer.concat([...local, centralBuffer, record, locator, end]);
}

const advisory = (id, name, events, over = {}) => JSON.stringify({ id, summary: `${id} in ${name}`, modified: "2026-12-20T00:00:00Z", database_specific: { severity: over.severity ?? "MODERATE" }, affected: [{ package: { ecosystem: "npm", name }, ranges: [{ type: "SEMVER", events }] }], ...over });

test("a zip is read, stored or deflated, and a file that is not a zip is refused", () => {
  for (const deflate of [false, true]) {
    const zip = makeZip([{ name: "a.json", text: '{"a":1}' }, { name: "b/c.json", text: "x".repeat(500) }], { deflate });
    const got = [...zipEntries(zip)].map((e) => [e.name, e.data().length]);
    assert.deepEqual(got, [["a.json", 7], ["b/c.json", 500]]);
  }
  assert.throws(() => [...zipEntries(Buffer.from("not a zip at all, not even close.."))], /not a zip/);
  const big = makeZip([{ name: "a.json", text: "{}" }, { name: "b.json", text: "[1]" }], { zip64: true });
  assert.deepEqual([...zipEntries(big)].map((e) => e.name), ["a.json", "b.json"]);
  assert.equal([...zipEntries(big)][1].data().toString(), "[1]");
});

test("a version inside an introduced-fixed range is affected, the fixed one and a prerelease below are handled, last_affected and an explicit list count", () => {
  const range = (events) => ({ ranges: [{ type: "SEMVER", events }] });
  assert.equal(affectedBy("1.2.3", range([{ introduced: "0" }, { fixed: "1.2.4" }])), true);
  assert.equal(affectedBy("1.2.4", range([{ introduced: "0" }, { fixed: "1.2.4" }])), false);
  assert.equal(affectedBy("1.0.0", range([{ introduced: "1.1.0" }, { fixed: "1.2.0" }])), false);
  assert.equal(affectedBy("1.2.0-beta.1", range([{ introduced: "0" }, { fixed: "1.2.0" }])), true);
  assert.equal(affectedBy("2.0.0", range([{ introduced: "1.0.0" }])), true);
  assert.equal(affectedBy("1.5.0", range([{ introduced: "1.0.0" }, { last_affected: "1.5.0" }])), true);
  assert.equal(affectedBy("1.5.1", range([{ introduced: "1.0.0" }, { last_affected: "1.5.0" }])), false);
  assert.equal(affectedBy("3.1.4", { versions: ["3.1.4"] }), true);
  assert.equal(affectedBy("10.0.0", range([{ introduced: "0" }, { fixed: "9.9.9" }])), false);
});

test("the OSV npm list: a hit, a fixed version, a withdrawn advisory, another ecosystem and another package are told apart", () => {
  const zip = makeZip([
    { name: "GHSA-hit.json", text: advisory("GHSA-hit", "lib", [{ introduced: "0" }, { fixed: "2.0.0" }]) },
    { name: "GHSA-fixed.json", text: advisory("GHSA-fixed", "lib", [{ introduced: "0" }, { fixed: "1.0.0" }]) },
    { name: "GHSA-withdrawn.json", text: advisory("GHSA-withdrawn", "lib", [{ introduced: "0" }], { withdrawn: "2026-12-01T00:00:00Z" }) },
    { name: "GHSA-other.json", text: advisory("GHSA-other", "elsewhere", [{ introduced: "0" }]) },
    { name: "GHSA-pypi.json", text: JSON.stringify({ id: "GHSA-pypi", modified: "2026-12-21T00:00:00Z", affected: [{ package: { ecosystem: "PyPI", name: "lib" }, ranges: [{ type: "SEMVER", events: [{ introduced: "0" }] }] }] }) },
  ]);
  const packages = [{ name: "lib", version: "1.5.0", dev: true, file: "frontend/package-lock.json" }, { name: "lib", version: "1.5.0", dev: true, file: "frontend/package-lock.json" }];
  const { hits, read, newest } = matchOsv(zip, packages);
  assert.equal(read, 5);
  assert.deepEqual(hits.map((h) => [h.id, h.name, h.version, h.dev]), [["GHSA-hit", "lib", "1.5.0", true]]);
  assert.match(newest, /^2026-12-2/);
});

// --------------------------------------------------------------------------------------- the collation

function setup({ zipText, osvAge = 0, rustsecAge = 0, deny = { failures: [] }, withZip = true, fetch = false, fetchError = {} } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "supply-chain-"));
  fs.mkdirSync(path.join(dir, "scripts"));
  fs.mkdirSync(path.join(dir, "frontend"));
  fs.writeFileSync(path.join(dir, "scripts/supply-chain-policy.json"), JSON.stringify(policy()));
  fs.writeFileSync(path.join(dir, "frontend/package-lock.json"), JSON.stringify(lockOf({ "node_modules/lib": good({ dev: true }) })));
  const zipPath = path.join(dir, "osv.zip");
  if (withZip) fs.writeFileSync(zipPath, makeZip([{ name: "a.json", text: zipText ?? advisory("A", "other", [{ introduced: "0" }]) }]));
  const iso = (days) => new Date(NOW - days * 86_400_000).toISOString();
  const options = {
    today: NOW,
    osv: zipPath,
    fetch,
    fetchOsv: async () => {
      if (fetchError.osv) throw new Error(fetchError.osv);
      return { fetched_at: iso(0), bytes: 1, sha256: "x" };
    },
    fetchRustsec: () => {
      if (fetchError.rustsec) throw new Error(fetchError.rustsec);
      return { fetched_at: iso(0), commit: "abc1234567" };
    },
    runDeny: () => deny,
  };
  const state = { lists: { osv_npm: { fetched_at: iso(osvAge) }, rustsec: { fetched_at: iso(rustsecAge), commit: "abc1234567" } } };
  return { dir, options, state };
}
const statuses = (results) => Object.fromEntries(results.map((r) => [r.check, r.status]));

test("collation: with fresh lists and nothing found, both pass and the exit is 0", async () => {
  const { dir, options, state } = setup();
  const { results } = await runCollation(dir, options, state);
  assert.deepEqual(statuses(results), { "advisories-rust": "PASS", "advisories-npm": "PASS" });
  assert.equal(exitCodeOf(results), 0);
});

test("collation: a hit in the npm lock, a finding of cargo deny are FAIL (exit 1), with the package and the id and not a pass", async () => {
  const { dir, options, state } = setup({ zipText: advisory("GHSA-bad", "lib", [{ introduced: "0" }, { fixed: "9.0.0" }]), deny: { failures: [{ subject: "workspace", message: "vulnerability: RUSTSEC-2099-0001" }] } });
  const { results } = await runCollation(dir, options, state);
  assert.deepEqual(statuses(results), { "advisories-rust": "FAIL", "advisories-npm": "FAIL" });
  assert.match(results[1].findings[0].subject, /frontend\/package-lock\.json: lib@1\.0\.0 \(dev\)/);
  assert.match(results[1].findings[0].message, /1 advisories \(MODERATE×1\), fixed in 9\.0\.0: GHSA-bad/);
  assert.equal(exitCodeOf(results), 1);
});

test("collation: a list older than the policy is STALE, not PASS (exit 2); a finding still wins over STALE", async () => {
  const stale = setup({ osvAge: 5, rustsecAge: 8 });
  const { results } = await runCollation(stale.dir, stale.options, stale.state);
  assert.deepEqual(statuses(results), { "advisories-rust": "STALE", "advisories-npm": "STALE" });
  assert.equal(exitCodeOf(results), 2);
  const both = setup({ osvAge: 5, zipText: advisory("GHSA-bad", "lib", [{ introduced: "0" }]) });
  assert.equal(statuses((await runCollation(both.dir, both.options, both.state)).results)["advisories-npm"], "FAIL");
});

test("collation: no list on this machine, a failed fetch and a tool that cannot run are UNABLE (exit 2), never PASS", async () => {
  const none = setup({ withZip: false });
  none.state.lists = {};
  const a = await runCollation(none.dir, none.options, none.state);
  assert.deepEqual(statuses(a.results), { "advisories-rust": "UNABLE", "advisories-npm": "UNABLE" });
  assert.match(a.results[0].detail, /no RustSec db was fetched/);
  const failed = setup({ fetch: true, fetchError: { osv: "HTTP 503", rustsec: "cargo deny fetch db: exit 101" } });
  const b = await runCollation(failed.dir, failed.options, failed.state);
  assert.deepEqual(statuses(b.results), { "advisories-rust": "UNABLE", "advisories-npm": "UNABLE" });
  assert.match(b.results[1].detail, /HTTP 503/);
  const broken = setup({ deny: { unable: "cargo deny: spawn cargo ENOENT" } });
  const c = await runCollation(broken.dir, broken.options, broken.state);
  assert.equal(statuses(c.results)["advisories-rust"], "UNABLE");
  assert.equal(exitCodeOf(c.results), 2);
});

test("collation: a successful fetch refreshes the time of the list and the result passes", async () => {
  const fresh = setup({ osvAge: 9, rustsecAge: 9, fetch: true });
  const { results, lists } = await runCollation(fresh.dir, fresh.options, fresh.state);
  assert.deepEqual(statuses(results), { "advisories-rust": "PASS", "advisories-npm": "PASS" });
  assert.equal(lists.osv_npm.fetched_at, new Date(NOW).toISOString());
});

// ------------------------------------------------------------------------------------------ the report

test("the state keeps the time of the last PASS through a failing run, and the table shows it", () => {
  const first = updateState({}, [{ check: "secrets", status: "PASS", detail: "" }], NOW, {});
  const later = NOW + 86_400_000;
  const second = updateState(first, [{ check: "secrets", status: "FAIL", detail: "" }, { check: "assets", status: "UNABLE", detail: "x" }], later, {});
  assert.equal(second.checks.secrets.last_success, new Date(NOW).toISOString());
  assert.equal(second.checks.secrets.status, "FAIL");
  assert.equal(second.checks.assets.last_success, null);
  const table = render([{ check: "secrets", status: "FAIL", detail: "", findings: [] }, { check: "assets", status: "UNABLE", detail: "x", findings: [] }], second);
  assert.match(table, /secrets +FAIL +2026-12-26T12:00:00\.000Z/);
  assert.match(table, /assets +UNABLE +never/);
});

test("the same warning is told once with a count", () => {
  const findings = ["a", "b", "c"].map((n) => ({ check: "npm-lock", level: "fail", subject: `pkg-${n}@1.0.0`, message: "no integrity hash" }));
  const text = render([{ check: "npm-lock", status: "FAIL", detail: "", findings }], { checks: {} });
  assert.equal(text.split("\n").filter((l) => l.includes("no integrity hash")).length, 1);
  assert.match(text, /3×, e\.g\. pkg-a@1\.0\.0/);
});

test("the exit code: 0 all PASS, 1 any FAIL, 2 a STALE or an UNABLE without a FAIL", () => {
  const r = (...s) => s.map((status) => ({ status }));
  assert.equal(exitCodeOf(r("PASS", "PASS")), 0);
  assert.equal(exitCodeOf(r("PASS", "STALE")), 2);
  assert.equal(exitCodeOf(r("UNABLE", "PASS")), 2);
  assert.equal(exitCodeOf(r("UNABLE", "STALE", "FAIL")), 1);
});

// ---------------------------------------------------------------------------- the offline checks, end to end

test("check on a small repository: clean passes; a new source, a secret, a new file of material and a missing base each show up", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "supply-chain-repo-"));
  const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { encoding: "utf8" });
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  };
  git("init", "-q");
  git("symbolic-ref", "HEAD", "refs/heads/main"); // `init -b` needs git 2.28
  write("scripts/supply-chain-policy.json", JSON.stringify(policy()));
  write("docs/legal/third-party-assets.md", TABLE([["logo/*.png", "A6", "icons", "ok"]]));
  write("logo/a.png", "png");
  write("frontend/package.json", "{}");
  write("frontend/package-lock.json", JSON.stringify(lockOf({ "node_modules/a": good() })));
  write("Cargo.lock", CARGO([["a", "1.0.0", CRATES]]));
  git("add", "-A");
  git("commit", "-q", "-m", "base");
  git("update-ref", "refs/remotes/origin/main", "HEAD");

  const clean = runCheck(dir, { today: NOW });
  assert.deepEqual(statuses(clean), { exceptions: "PASS", "npm-lock": "PASS", secrets: "PASS", assets: "PASS", "lock-diff": "PASS" });
  assert.equal(exitCodeOf(clean), 0);

  write("Cargo.lock", CARGO([["a", "1.0.0", CRATES], ["g", "0.1.0", "git+https://example.invalid/g"]]));
  write("src/secret.rs", `let k = "AKIA${"Q".repeat(16)}";`);
  write("logo/new.html", "<html>");
  git("add", "-A");
  const dirty = runCheck(dir, { today: NOW });
  assert.deepEqual(statuses(dirty), { exceptions: "PASS", "npm-lock": "PASS", secrets: "FAIL", assets: "FAIL", "lock-diff": "FAIL" });
  assert.equal(exitCodeOf(dirty), 1);
  assert.match(dirty.find((r) => r.check === "lock-diff").findings.map((f) => f.message).join("|"), /source outside the policy/);

  const noBase = runCheck(dir, { today: NOW, base: "no-such-ref" });
  assert.equal(statuses(noBase)["lock-diff"], "UNABLE");
  assert.equal(exitCodeOf(noBase.filter((r) => r.check === "lock-diff")), 2);
});

test("the hits of one package are one line: the count, the severities (worst first), the one version that fixes them all, the ids", () => {
  const hit = (id, severity, fixed) => ({ file: "f", name: "vite", version: "8.2.2", dev: true, id, severity, fixed });
  const [vite, other] = groupHits([hit("A", "LOW", "8.2.4"), hit("B", "CRITICAL", "8.2.6"), hit("C", "HIGH", "8.2.4"), { file: "f", name: "x", version: "1.0.0", dev: false, id: "D", severity: "MODERATE", fixed: null }]);
  assert.deepEqual([vite.name, vite.count, vite.severities, vite.fixed, vite.ids], ["vite", 3, "CRITICAL×1, HIGH×1, LOW×1", "8.2.6", "A, B, C"]);
  assert.equal(other.name, "x");
  assert.match(other.fixed, /no fix known/);
});

// ------------------------------------------------------------------------------------- the nightly note

const finding = (message, subject = "frontend/package-lock.json: vite@8.2.2 (dev)") => ({ check: "advisories-npm", level: "fail", subject, message });
const run = (status, findings = [], detail = "") => ({ check: "advisories-npm", status, detail, findings });

test("a night with news says so, the same finding the next night is not news, a worse one is, and one that comes back is", () => {
  const night = (n) => NOW + n * 86_400_000;
  const one = [run("FAIL", [finding("3 advisories (HIGH×3), fixed in 8.2.6: A, B, C")])];
  let state = {};
  assert.equal(decideNotify(state, one, night(0)).send, true);
  state = updateState(state, one, night(0), {});
  assert.equal(decideNotify(state, one, night(1)).send, false);
  const worse = [run("FAIL", [finding("4 advisories (CRITICAL×1, HIGH×3), fixed in 8.2.6: A, B, C, D")])];
  const d = decideNotify(state, worse, night(2));
  assert.equal(d.send, true);
  assert.equal(d.fresh.length, 1);
  state = updateState(state, worse, night(2), {});
  const clean = [run("PASS")];
  assert.equal(decideNotify(state, clean, night(3)).send, false);
  state = updateState(state, clean, night(3), {});
  assert.deepEqual(state.reported, {});
  assert.equal(decideNotify(state, worse, night(4)).send, true);
});

test("a check that could not run or whose list is old is news once a day, not every run", () => {
  let state = {};
  const unable = [run("UNABLE", [], "no OSV npm list")];
  assert.equal(decideNotify(state, unable, NOW).send, true);
  state = updateState(state, unable, NOW, {});
  assert.equal(decideNotify(state, unable, NOW + 3_600_000).send, false);
  assert.equal(decideNotify(state, unable, NOW + 86_400_000).send, true);
  assert.equal(decideNotify(state, [run("STALE", [], "list 5 days old")], NOW + 3_600_000).send, true);
});

test("the note names the new findings (severity, count, fix), what could not be checked, and the last success of each check", () => {
  const results = [run("FAIL", [finding("3 advisories (HIGH×3), fixed in 8.2.6: A, B, C")]), { check: "secrets", status: "PASS", detail: "", findings: [] }, { check: "advisories-rust", status: "UNABLE", detail: "no RustSec db", findings: [] }];
  const notify = decideNotify({}, results, NOW);
  const state = updateState({}, results, NOW, { osv_npm: { fetched_at: "2026-12-26T00:00:00Z" } });
  const text = renderSummary(results, notify, state, NOW);
  assert.match(text, /^# 依存の照合: 要判断 2026-12-26/);
  assert.match(text, /## advisories-npm: FAIL\n\n- frontend\/package-lock\.json: vite@8\.2\.2 \(dev\): 3 advisories \(HIGH×3\), fixed in 8\.2\.6/);
  assert.match(text, /## advisories-rust: UNABLE[\s\S]*検査できなかった: no RustSec db/);
  assert.doesNotMatch(text, /## secrets/);
  assert.match(text, /- secrets: 2026-12-26T12:00:00\.000Z/);
  assert.match(text, /- advisories-npm: なし/);
  assert.match(text, /一覧 osv_npm/);
});

test("daily on a small repository: the first night writes the note and says notify: yes, the second night with the same result says notify: no and leaves the note alone", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "supply-chain-daily-"));
  const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { encoding: "utf8" });
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  };
  git("init", "-q");
  git("symbolic-ref", "HEAD", "refs/heads/main"); // `init -b` needs git 2.28
  write("scripts/supply-chain-policy.json", JSON.stringify(policy()));
  write("docs/legal/third-party-assets.md", TABLE([["logo/*.png", "A6", "icons", "ok"]]));
  write("logo/a.png", "png");
  git("add", "-A");
  git("commit", "-q", "-m", "base");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  const state = path.join(dir, "state.json");
  const summary = path.join(dir, "summary.md");
  const go = () => {
    const r = spawnSync(process.execPath, [path.join(import.meta.dirname, "supply-chain.mjs"), "daily", "--root", dir, "--state", state, "--summary", summary, "--osv", path.join(dir, "none.zip")], { encoding: "utf8" });
    return { code: r.status, out: r.stdout };
  };
  const first = go();
  assert.equal(first.code, 2);
  assert.match(first.out, /advisories-npm +UNABLE/);
  assert.match(first.out, /notify: yes/);
  assert.ok(fs.existsSync(summary));
  fs.writeFileSync(summary, "kept");
  const second = go();
  assert.equal(second.code, 2);
  assert.match(second.out, /notify: no/);
  assert.equal(fs.readFileSync(summary, "utf8"), "kept");
  assert.equal(JSON.parse(fs.readFileSync(state, "utf8")).checks.secrets.status, "PASS");
  const heartbeat = JSON.parse(fs.readFileSync(path.join(dir, "run.json"), "utf8"));
  assert.equal(heartbeat.exit, 2);
  assert.ok(heartbeat.finished_at && heartbeat.started_at);
  assert.equal(heartbeat.statuses["advisories-npm"], "UNABLE");
});

// ------------------------------------------------------------------------------------------ was it run?

test("the nightly run is vouched for only when it ran lately, finished, could check everything, and each check passed lately", () => {
  const hoursAgo = (h) => new Date(NOW - h * 3_600_000).toISOString();
  const run = (over = {}) => ({ started_at: hoursAgo(15), finished_at: hoursAgo(15), exit: 0, statuses: { secrets: "PASS" }, ...over });
  const state = (over = {}) => ({ checks: { secrets: { last_success: hoursAgo(15) }, ...over } });
  const health = (r, st) => evaluateHealth({ run: r, state: st, now: NOW, policy: policy() });
  assert.deepEqual(health(run(), state()), { ok: true, reasons: [] });
  // not registered, or never started
  assert.match(health(null, {}).reasons[0], /never run on this machine/);
  // the machine was asleep or off last night, or the job died before it started
  assert.match(health(run({ started_at: hoursAgo(40), finished_at: hoursAgo(40) }), state()).reasons[0], /did not run last night/);
  // it started and was killed
  assert.match(health(run({ started_at: hoursAgo(5), finished_at: null }), state()).reasons[0], /did not finish: it crashed or was killed/);
  assert.equal(health(run({ started_at: hoursAgo(0.2), finished_at: null }), state()).ok, true);
  // it ran, and could not check (a failed fetch): not a pass
  assert.match(health(run({ statuses: { "advisories-npm": "UNABLE" } }), state()).reasons[0], /could not vouch for advisories-npm: UNABLE/);
  // a check that has not passed for two days, or never
  assert.match(health(run(), state({ "advisories-npm": { last_success: hoursAgo(60) } })).reasons[0], /advisories-npm last passed 60 hours ago/);
  assert.match(health(run(), state({ assets: { last_success: null } })).reasons[0], /assets has never passed/);
});

test("status on a small repository: not OK before any run, OK after a run that could check everything, not OK when the run could not check", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "supply-chain-status-"));
  fs.mkdirSync(path.join(dir, "scripts"));
  fs.writeFileSync(path.join(dir, "scripts/supply-chain-policy.json"), JSON.stringify(policy()));
  const state = path.join(dir, "state.json");
  const status = () => spawnSync(process.execPath, [path.join(import.meta.dirname, "supply-chain.mjs"), "status", "--root", dir, "--state", state], { encoding: "utf8" });
  const before = status();
  assert.equal(before.status, 2);
  assert.match(before.stdout, /NOT OK[\s\S]*never run on this machine/);
  const now = new Date().toISOString();
  fs.writeFileSync(path.join(dir, "run.json"), JSON.stringify({ started_at: now, finished_at: now, exit: 0, statuses: { secrets: "PASS" } }));
  fs.writeFileSync(state, JSON.stringify({ checks: { secrets: { status: "PASS", last_success: now } } }));
  const ok = status();
  assert.equal(ok.status, 0);
  assert.match(ok.stdout, /supply-chain nightly: OK \(last finished /);
  fs.writeFileSync(path.join(dir, "run.json"), JSON.stringify({ started_at: now, finished_at: now, exit: 2, statuses: { "advisories-rust": "UNABLE" } }));
  assert.match(status().stdout, /could not vouch for advisories-rust: UNABLE/);
});

test("a night that did not run is told in the next run's note, and what the last run could not check is not told twice", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "supply-chain-prev-"));
  const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { encoding: "utf8" });
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  };
  git("init", "-q");
  git("symbolic-ref", "HEAD", "refs/heads/main"); // `init -b` needs git 2.28
  write("scripts/supply-chain-policy.json", JSON.stringify(policy()));
  write("docs/legal/third-party-assets.md", TABLE([["logo/*.png", "A6", "icons", "ok"]]));
  write("logo/a.png", "png");
  git("add", "-A");
  git("commit", "-q", "-m", "base");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  const state = path.join(dir, "state.json");
  const summary = path.join(dir, "summary.md");
  const go = () => spawnSync(process.execPath, [path.join(import.meta.dirname, "supply-chain.mjs"), "daily", "--root", dir, "--state", state, "--summary", summary, "--osv", path.join(dir, "none.zip")], { encoding: "utf8" }).stdout;
  const longAgo = new Date(Date.now() - 50 * 3_600_000).toISOString();
  fs.writeFileSync(path.join(dir, "run.json"), JSON.stringify({ started_at: longAgo, finished_at: longAgo, exit: 0, statuses: {} }));
  const out = go();
  assert.match(out, /previous-night +UNABLE .*did not run last night/);
  assert.match(fs.readFileSync(summary, "utf8"), /## previous-night: UNABLE/);
  // the run that just ran is recent and its UNABLE checks were told that night: nothing more to say about "the night before"
  assert.doesNotMatch(go(), /previous-night/);
});
