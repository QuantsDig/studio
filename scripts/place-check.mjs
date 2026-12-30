#!/usr/bin/env node
// The check before the installer is put where people download it, and the record the download page reads.
//
//   node scripts/place-check.mjs record --place <dir> --version <YYYY.M.D.N> --published <YYYY-MM-DD> [--host https://dl.quantsdig.com]
//       Prints release.json (docs/release/README.md, "Before the installer is put"): the size and the SHA-256 are taken from the
//       installer file itself, never typed. The download page and `check` read this one file.
//   node scripts/place-check.mjs check --place <dir> --release <release.json> --entry <ledger-entry.json> --latest <latest.json> --previous <YYYY.M.D.N>
//       Holds what is about to be put, the ledger's line, the update notice and the record to each other. Reads files only.
//       A check that is not given what it needs does not pass: leaving out --entry, --latest or --previous is a FAIL, unless it is
//       left out on purpose with --skip-entry, --skip-latest or --skip-previous (the first version has no previous), which prints a [SKIP] line.
//       Exit 0: all agree. Exit 1: something disagrees (do not put). Exit 2: it could not read what it was given.
//
// <dir> is the tree of what is put: `<version>/QuantsDig-Setup-<version>.exe` and `<version>/SHA256SUMS.txt`, and nothing else.
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const VERSION = /^20\d{2}\.(?:[1-9]|1[0-2])\.(?:[1-9]|[12]\d|3[01])\.[1-9]\d{0,2}$/;
const FIELDS = ["schema", "version", "app_version", "file", "bytes", "sha256", "published", "url", "sums_url"];
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const fileName = (version) => `QuantsDig-Setup-${version}.exe`;
// The app's own form of the version (what Windows lists, and what the update notice carries): the day, then `+N`.
const appVersion = (version) => version.replace(/\.(\d+)$/, "+$1");
// Both spellings read as the same four numbers (the Service reads `2026.12.10+2` and `2026.12.10.2` alike).
const numbers = (v) => String(v).replace(/^v/, "").replace("+", ".").split(".").map(Number);
const compare = (x, y) => {
  for (let i = 0; i < 4; i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d) return Math.sign(d);
  }
  return 0;
};

const FLAGS = ["skip-entry", "skip-latest", "skip-previous"];
function args(list) {
  const out = {};
  for (let i = 0; i < list.length; ) {
    const k = list[i]?.slice(2);
    if (!list[i].startsWith("--")) throw new Error(`unexpected argument: ${list[i]}`);
    if (FLAGS.includes(k)) {
      out[k] = true;
      i += 1;
    } else {
      if (list[i + 1] === undefined) throw new Error(`${list[i]} needs a value`);
      out[k] = list[i + 1];
      i += 2;
    }
  }
  return out;
}
const need = (a, ...names) => {
  for (const n of names) if (!a[n]) throw new Error(`--${n} is missing`);
};
function tree(dir) {
  const found = [];
  const walk = (d, rel) => {
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      if (e.isDirectory()) walk(path.join(d, e.name), `${rel}${e.name}/`);
      else found.push(`${rel}${e.name}`);
    }
  };
  walk(dir, "");
  return found.sort();
}
const readJson = (file, what) => {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (e) {
    throw new Error(`${what} (${file}) is not readable JSON: ${e.message}`);
  }
};
const isDate = (s) => typeof s === "string" && /^\d{4}-\d{2}-\d{2}$/.test(s) && new Date(`${s}T00:00:00Z`).toISOString().startsWith(s);

function record(a) {
  need(a, "place", "version", "published");
  if (!VERSION.test(a.version)) throw new Error(`--version ${a.version} is not YYYY.M.D.N`);
  if (!isDate(a.published)) throw new Error(`--published ${a.published} is not a date YYYY-MM-DD`);
  const host = (a.host ?? "https://dl.quantsdig.com").replace(/\/+$/, "");
  const exe = path.join(a.place, a.version, fileName(a.version));
  if (!fs.existsSync(exe)) throw new Error(`no installer at ${exe}`);
  const bytes = fs.readFileSync(exe);
  const rec = {
    schema: 1,
    version: a.version,
    app_version: appVersion(a.version),
    file: fileName(a.version),
    bytes: bytes.length,
    sha256: sha256(bytes),
    published: a.published,
    url: `${host}/${a.version}/${fileName(a.version)}`,
    sums_url: `${host}/${a.version}/SHA256SUMS.txt`,
  };
  console.log(JSON.stringify(rec, null, 2));
  return 0;
}

function check(a) {
  need(a, "place", "release");
  const out = [];
  const pass = (id, m) => out.push(["PASS", id, m]);
  const fail = (id, m) => out.push(["FAIL", id, m]);
  const skip = (id, m) => out.push(["SKIP", id, m]);
  const must = (cond, id, good, bad) => (cond ? pass(id, good) : fail(id, bad));
  const rel = readJson(a.release, "the release record");
  const extra = Object.keys(rel).filter((k) => !FIELDS.includes(k));
  const missing = FIELDS.filter((k) => rel[k] === undefined);
  must(!extra.length && !missing.length && rel.schema === 1, "R0", "the record has the fields of the table, schema 1", `the record's fields do not match the table (missing: ${missing.join(", ") || "none"}; unknown: ${extra.join(", ") || "none"}; schema ${rel.schema})`);
  const version = String(rel.version);
  const name = fileName(version);
  must(VERSION.test(version), "R1", `version ${version} is YYYY.M.D.N`, `version ${version} is not YYYY.M.D.N`);
  must(rel.app_version === appVersion(version), "R2", `app_version ${rel.app_version} is the same version`, `app_version ${rel.app_version} is not ${appVersion(version)}`);
  must(rel.file === name, "R3", `file is ${name}`, `file ${rel.file} is not ${name}`);
  must(isDate(rel.published), "R4", `published ${rel.published} is a date`, `published ${rel.published} is not a date YYYY-MM-DD`);

  // What is put: these two files, and nothing else (no other version, no file at the top: the old fixed paths are not among them).
  const want = [`${version}/${name}`, `${version}/SHA256SUMS.txt`].sort();
  const have = tree(a.place);
  must(JSON.stringify(have) === JSON.stringify(want), "P1", `the tree holds ${want.join(" and ")} and nothing else`, `the tree is not just the two files. Has: ${have.join(", ") || "(nothing)"}. Wants: ${want.join(", ")}`);
  const exePath = path.join(a.place, version, name);
  const sumsPath = path.join(a.place, version, "SHA256SUMS.txt");
  const exe = fs.existsSync(exePath) ? fs.readFileSync(exePath) : null;
  const exeSha = exe && sha256(exe);

  // The size and the SHA-256 are the installer file's own; the record, the checksum file and the ledger are held to them.
  if (exe) {
    must(rel.bytes === exe.length, "P2", `the record's size ${rel.bytes} is the installer's`, `the record says ${rel.bytes} bytes, the installer is ${exe.length}`);
    must(rel.sha256 === exeSha, "P3", "the record's SHA-256 is the installer's", "the record's SHA-256 is not the installer's");
  } else fail("P2", `no installer at ${version}/${name}`);
  if (exe && fs.existsSync(sumsPath)) {
    const lines = fs.readFileSync(sumsPath, "utf8").split(/\r?\n/).filter((l) => l.trim() !== "");
    const m = lines.length === 1 ? /^([0-9a-f]{64}) {2}(\S+)$/.exec(lines[0]) : null;
    if (lines.length !== 1) fail("P4", `SHA256SUMS.txt has ${lines.length} lines; it has the one line of this version (${lines.map((l) => l.slice(66)).join(", ")})`);
    else if (!m) fail("P4", "SHA256SUMS.txt's line is not '<sha256>  <name>'");
    else if (m[2] !== name) fail("P4", `SHA256SUMS.txt names ${m[2]}, this version is ${name}`);
    else if (m[1] !== exeSha) fail("P4", "SHA256SUMS.txt's SHA-256 is not the installer's");
    else pass("P4", "SHA256SUMS.txt is the one line: this name and the installer's SHA-256");
  } else fail("P4", "SHA256SUMS.txt or the installer is missing");

  // The two addresses of the record: https, the same host, the version's folder, no query.
  const where = (value, tail) => {
    try {
      const u = new URL(value);
      return { ok: u.protocol === "https:" && !u.username && !u.search && !u.hash && u.pathname === `/${version}/${tail}`, host: u.host };
    } catch {
      return { ok: false, host: "" };
    }
  };
  const w1 = where(rel.url, name);
  const w2 = where(rel.sums_url, "SHA256SUMS.txt");
  must(w1.ok && w2.ok && w1.host === w2.host, "P5", `url and sums_url are https, on one host, under /${version}/`, `url (${rel.url}) and sums_url (${rel.sums_url}) must be https, on one host, at /${version}/${name} and /${version}/SHA256SUMS.txt`);

  if (a["skip-entry"]) skip("L1", "the ledger's line is not checked (--skip-entry)");
  else if (!a.entry) fail("L1", "the ledger's line is not given: pass --entry <ledger-entry.json>, or --skip-entry to leave it out on purpose");
  else {
    const entry = readJson(a.entry, "the ledger's line");
    const hits = (entry.artifacts ?? []).filter((x) => x.kind === "installer");
    must(hits.length === 1 && hits[0].name === name && hits[0].sha256 === exeSha, "L1", "the ledger's line has this installer: same name, same SHA-256", `the ledger's line does not have this installer: ${JSON.stringify(hits)}`);
  }
  if (a["skip-latest"]) skip("U1", "the update notice is not checked (--skip-latest)");
  else if (!a.latest) fail("U1", "the update notice is not given: pass --latest <latest.json>, or --skip-latest to leave it out on purpose");
  else {
    const latest = readJson(a.latest, "the update notice");
    must(latest.version !== undefined && compare(numbers(latest.version), numbers(version)) === 0, "U1", `the notice's version ${latest.version} is this version`, `the notice's version is ${latest.version}, this version is ${version}`);
    if (a["skip-previous"]) skip("U2", "newer than the previous version is not checked (--skip-previous)");
    else if (!a.previous) fail("U2", "the previous version is not given: pass --previous <YYYY.M.D.N>, or --skip-previous (the first version has none)");
    else {
      if (!VERSION.test(a.previous)) throw new Error(`--previous ${a.previous} is not YYYY.M.D.N`);
      must(compare(numbers(version), numbers(a.previous)) > 0 && compare(numbers(latest.version), numbers(a.previous)) > 0, "U2", `this version and the notice are newer than ${a.previous}`, `this version or the notice is not newer than the previous ${a.previous}`);
    }
    // The file the app reads today has no `platforms` (the installer's address is for the updater that is not built yet): then there is nothing to hold.
    const url = latest.platforms?.["windows-x86_64"]?.url;
    if (url) must(rel.url === url, "U3", "the notice's installer address is the record's url", `the notice's installer address (${url}) is not the record's url (${rel.url})`);
    else skip("U3", "the notice has no installer address (platforms), as the app reads it today: nothing to hold to the record's url");
    // The address the notice sends people to is always held: it must be there, and on the site.
    must(latest.download_page !== undefined && /^https:\/\/(?:dl\.)?quantsdig\.com(?:\/|$)/.test(String(latest.download_page)), "U4", "download_page is on the site", `download_page ${latest.download_page === undefined ? "is missing" : `${latest.download_page} is not on the site`}`);
  }

  for (const [t, id, m] of out) console.log(`[${t}] ${id} ${m}`);
  const failed = out.some(([t]) => t === "FAIL");
  const skipped = out.filter(([t]) => t === "SKIP").length;
  console.log(failed ? "place-check: FAIL (do not put)" : `place-check: ok${skipped ? ` (${skipped} left out, see [SKIP])` : ""}`);
  return failed ? 1 : 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const [cmd, ...rest] = process.argv.slice(2);
    const a = args(rest);
    if (cmd === "record") process.exitCode = record(a);
    else if (cmd === "check") process.exitCode = check(a);
    else throw new Error("usage: place-check.mjs record|check ... (see the head of this file)");
  } catch (e) {
    console.error(`place-check: ${e.message}`);
    process.exitCode = 2;
  }
}
