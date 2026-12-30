// scripts/place-check.mjs on made-up files: the record is made from the installer file itself, and the check stops on each
// way the things to be put can disagree (another version's checksum file, a file at the top, an update notice of another
// version, a record that says another size). Nothing is read from or sent anywhere.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { tmpDir } from "./test-tmp.mjs";

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), "place-check.mjs");
const node = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
const sha = (b) => createHash("sha256").update(b).digest("hex");
const HOST = "https://dl.quantsdig.com";
const V = "2099.1.1.2";
const PREV = "2099.1.1.1";
const nameOf = (v) => `QuantsDig-Setup-${v}.exe`;
const appOf = (v) => v.replace(/\.(\d+)$/, "+$1");

// A fixture: the tree to be put, the ledger's line, the update notice; `record` makes the record from the installer.
function fixture(mutate) {
  const dir = tmpDir("place-check-");
  const exe = Buffer.from(`made-up installer bytes of ${V}`);
  const prevExe = Buffer.from(`made-up installer bytes of ${PREV}`);
  const place = path.join(dir, "place");
  fs.mkdirSync(path.join(place, V), { recursive: true });
  fs.writeFileSync(path.join(place, V, nameOf(V)), exe);
  fs.writeFileSync(path.join(place, V, "SHA256SUMS.txt"), `${sha(exe)}  ${nameOf(V)}\n`);
  const f = {
    dir,
    place,
    exe,
    prevSums: `${sha(prevExe)}  ${nameOf(PREV)}\n`,
    entry: { kind: "handed-out", artifacts: [{ kind: "installer", name: nameOf(V), sha256: sha(exe) }] },
    latest: { version: appOf(V), notes: "made up", pub_date: "2099-01-01T00:00:00Z", platforms: { "windows-x86_64": { signature: "text", url: `${HOST}/${V}/${nameOf(V)}` } }, download_page: "https://quantsdig.com/download" },
  };
  const made = node("record", "--place", place, "--version", V, "--published", "2099-01-01");
  assert.equal(made.status, 0, made.stderr);
  f.release = JSON.parse(made.stdout);
  mutate?.(f);
  const write = (name, value) => fs.writeFileSync(path.join(dir, name), JSON.stringify(value));
  write("release.json", f.release);
  write("ledger-entry.json", f.entry);
  write("latest.json", f.latest);
  f.check = (extra = []) => node("check", "--place", place, "--release", path.join(dir, "release.json"), "--entry", path.join(dir, "ledger-entry.json"), "--latest", path.join(dir, "latest.json"), "--previous", PREV, ...extra);
  return f;
}
const failing = (r, ...ids) => {
  assert.equal(r.status, 1, r.stdout + r.stderr);
  for (const id of ids) assert.match(r.stdout, new RegExp(`\\[FAIL\\] ${id} `), r.stdout);
  assert.match(r.stdout, /place-check: FAIL \(do not put\)/);
};

test("the record takes the size and the SHA-256 from the installer file, and the version's two addresses from the host", () => {
  const f = fixture();
  assert.deepEqual(Object.keys(f.release), ["schema", "version", "app_version", "file", "bytes", "sha256", "published", "url", "sums_url"]);
  assert.equal(f.release.bytes, f.exe.length);
  assert.equal(f.release.sha256, sha(f.exe));
  assert.equal(f.release.app_version, "2099.1.1+2");
  assert.equal(f.release.file, nameOf(V));
  assert.equal(f.release.url, `${HOST}/${V}/${nameOf(V)}`);
  assert.equal(f.release.sums_url, `${HOST}/${V}/SHA256SUMS.txt`);
  // Another host is a spelling of the same record; a trailing slash is not part of it.
  const other = node("record", "--place", f.place, "--version", V, "--published", "2099-01-01", "--host", "https://example.test/");
  assert.equal(JSON.parse(other.stdout).url, `https://example.test/${V}/${nameOf(V)}`);
});

test("everything agrees: ok; CRLF in the checksum file does not matter", () => {
  const f = fixture();
  const r = f.check();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /place-check: ok/);
  assert.ok(!/FAIL/.test(r.stdout));
  fs.writeFileSync(path.join(f.place, V, "SHA256SUMS.txt"), `${sha(f.exe)}  ${nameOf(V)}\r\n`);
  assert.equal(f.check().status, 0);
});

test("what is not given is not a pass: no --entry, --latest or --previous is a FAIL; leaving it out on purpose prints [SKIP]", () => {
  const f = fixture();
  const base = ["check", "--place", f.place, "--release", path.join(f.dir, "release.json")];
  const entry = ["--entry", path.join(f.dir, "ledger-entry.json")];
  const latest = ["--latest", path.join(f.dir, "latest.json")];
  const bare = node(...base);
  failing(bare, "L1", "U1");
  assert.match(bare.stdout, /--skip-entry/);
  assert.match(bare.stdout, /--skip-latest/);
  failing(node(...base, ...latest, "--skip-entry"), "U2");
  failing(node(...base, ...entry), "U1");
  // On purpose: each is a [SKIP] line and the run is ok.
  const skipped = node(...base, "--skip-entry", "--skip-latest");
  assert.equal(skipped.status, 0, skipped.stdout);
  assert.match(skipped.stdout, /\[SKIP\] L1 /);
  assert.match(skipped.stdout, /\[SKIP\] U1 /);
  assert.match(skipped.stdout, /place-check: ok \(2 left out/);
  // The previous version: required with --latest; the first version has none.
  const noPrevious = node(...base, ...entry, ...latest);
  failing(noPrevious, "U2");
  const first = node(...base, ...entry, ...latest, "--skip-previous");
  assert.equal(first.status, 0, first.stdout);
  assert.match(first.stdout, /\[SKIP\] U2 /);
  // A flag with no value, or a stray word, is a mistake of the command (2), not a pass.
  assert.equal(node(...base, "--entry").status, 2);
  assert.equal(node(...base, "skip-entry").status, 2);
});

test("an update notice as the app reads it today (no platforms): the installer address is [SKIP]ped, download_page is always held", () => {
  const plain = fixture((f) => { delete f.latest.platforms; });
  const ok = plain.check();
  assert.equal(ok.status, 0, ok.stdout);
  assert.match(ok.stdout, /\[SKIP\] U3 /);
  assert.match(ok.stdout, /\[PASS\] U4 /);
  const noPage = fixture((f) => { delete f.latest.platforms; delete f.latest.download_page; });
  failing(noPage.check(), "U4");
  assert.match(noPage.check().stdout, /download_page is missing/);
  failing(fixture((f) => { delete f.latest.platforms; f.latest.download_page = "https://example.test/x"; }).check(), "U4");
  // With platforms, the address is held to the record as before.
  failing(fixture((f) => { f.latest.platforms["windows-x86_64"].url = `${HOST}/${nameOf(V)}`; }).check(), "U3");
});

test("the checksum file of another version, or of two versions, stops", () => {
  const f = fixture();
  fs.writeFileSync(path.join(f.place, V, "SHA256SUMS.txt"), f.prevSums);
  failing(f.check(), "P4");
  assert.match(f.check().stdout, new RegExp(`names ${nameOf(PREV)}`));
  fs.writeFileSync(path.join(f.place, V, "SHA256SUMS.txt"), f.prevSums + `${sha(f.exe)}  ${nameOf(V)}\n`);
  failing(f.check(), "P4");
  assert.match(f.check().stdout, /2 lines/);
  // The right name with another SHA-256.
  fs.writeFileSync(path.join(f.place, V, "SHA256SUMS.txt"), `${"0".repeat(64)}  ${nameOf(V)}\n`);
  failing(f.check(), "P4");
  fs.writeFileSync(path.join(f.place, V, "SHA256SUMS.txt"), "");
  failing(f.check(), "P4");
});

test("a file at the top (the old fixed path), another version's folder, or a flat installer in the tree stops", () => {
  for (const [rel, text] of [["SHA256SUMS.txt", "x"], [nameOf(V), "x"], [`${PREV}/${nameOf(PREV)}`, "x"], [`${V}/latest.json`, "{}"]]) {
    const f = fixture();
    fs.mkdirSync(path.dirname(path.join(f.place, rel)), { recursive: true });
    fs.writeFileSync(path.join(f.place, rel), text);
    failing(f.check(), "P1");
  }
  const f = fixture();
  fs.rmSync(path.join(f.place, V, "SHA256SUMS.txt"));
  failing(f.check(), "P1", "P4");
});

test("the record disagrees with the installer (size, SHA-256, name, version, addresses) or is not in the table's form", () => {
  const cases = [
    ["P2", (r) => { r.bytes += 1; }],
    ["P3", (r) => { r.sha256 = "0".repeat(64); }],
    ["R3", (r) => { r.file = "QuantsDig-Setup.exe"; }],
    ["R2", (r) => { r.app_version = "2099.1.1+1"; }],
    ["R4", (r) => { r.published = "2099-02-30"; }],
    ["R0", (r) => { r.extra = 1; }],
    ["R0", (r) => { delete r.published; }],
    ["P5", (r) => { r.sums_url = `${HOST}/SHA256SUMS.txt`; }],
    ["P5", (r) => { r.url = `${HOST}/${nameOf(V)}`; }],
    ["P5", (r) => { r.url = `http://dl.quantsdig.com/${V}/${nameOf(V)}`; }],
    ["P5", (r) => { r.url = `${HOST}/${V}/${nameOf(V)}?x=1`; }],
    ["P5", (r) => { r.sums_url = `https://other.test/${V}/SHA256SUMS.txt`; }],
  ];
  for (const [id, change] of cases) failing(fixture((f) => change(f.release)).check(), id);
});

test("the ledger's line without this installer, or with another SHA-256, stops", () => {
  failing(fixture((f) => { f.entry.artifacts = []; }).check(), "L1");
  failing(fixture((f) => { f.entry.artifacts[0].sha256 = "1".repeat(64); }).check(), "L1");
  failing(fixture((f) => { f.entry.artifacts[0].name = nameOf(PREV); }).check(), "L1");
  failing(fixture((f) => { f.entry.artifacts.push({ ...f.entry.artifacts[0] }); }).check(), "L1");
});

test("an update notice of the previous version, or only its version, or an address of the other layout, stops; both spellings of a version read alike", () => {
  failing(fixture((f) => { f.latest.version = appOf(PREV); f.latest.platforms["windows-x86_64"].url = `${HOST}/${PREV}/${nameOf(PREV)}`; }).check(), "U1", "U2", "U3");
  failing(fixture((f) => { f.latest.version = appOf(PREV); }).check(), "U1", "U2");
  failing(fixture((f) => { f.latest.platforms["windows-x86_64"].url = `${HOST}/${nameOf(V)}`; }).check(), "U3");
  failing(fixture((f) => { f.latest.download_page = "https://example.test/download"; }).check(), "U4");
  failing(fixture((f) => { delete f.latest.version; }).check(), "U1");
  // The dotted spelling is the same version; a version that is not newer than the previous one stops.
  assert.equal(fixture((f) => { f.latest.version = V; }).check().status, 0);
  const same = fixture();
  failing(same.check(["--previous", V]), "U2");
});

test("what cannot be read stops with 2, not with a pass", () => {
  const f = fixture();
  assert.equal(node("check", "--place", f.place).status, 2);
  assert.equal(node("check", "--place", f.place, "--release", path.join(f.dir, "nope.json")).status, 2);
  fs.writeFileSync(path.join(f.dir, "bad.json"), "{");
  assert.equal(node("check", "--place", f.place, "--release", path.join(f.dir, "bad.json")).status, 2);
  assert.equal(node("record", "--place", f.place, "--version", "2099.1.1", "--published", "2099-01-01").status, 2);
  assert.equal(node("record", "--place", f.place, "--version", "2099.1.1.3", "--published", "2099-01-01").status, 2);
  assert.equal(node("record", "--place", f.place, "--version", V, "--published", "yesterday").status, 2);
  assert.equal(node("nothing").status, 2);
});
