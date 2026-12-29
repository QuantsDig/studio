#!/usr/bin/env node
// What the dependencies, the secrets and the third-party material of the source are checked against,
// and the daily / weekly collation with the public lists of known problems (docs/spec/verification.md §1,
// "依存・秘密情報・第三者素材の検査"; 旧Issue 1867 and 1856).
//
//   node scripts/supply-chain.mjs check  [--base REF] [--state FILE]
//       What `scripts/check.sh deps` runs. Offline. The rules of the npm locks, the difference of the locks from
//       the base (REF, default the merge base with origin/main), secrets in the tracked files, tracked material
//       that is not in the index of third-party material, the register of exceptions.
//   node scripts/supply-chain.mjs daily|weekly  [--fetch] [--osv ZIP] [--state FILE] [--summary FILE]
//       `check`, and the collation with the lists of known problems: RustSec (cargo deny) for the Rust locks,
//       OSV's npm list (a zip kept on this machine) for the npm locks. With --fetch it takes both lists first
//       (public lists; nothing of this repository is sent). Without a list, or when it is old, the result is
//       UNABLE or STALE, never PASS.
//   node scripts/supply-chain.mjs status  [--state FILE]
//       Whether the nightly run ran: reads the heartbeat (run.json beside the state file) and the state, says OK or
//       why it can not vouch (never ran, started and did not finish, last finished too long ago, a check without a
//       recent success, the last run could not check). A quiet night writes nothing else, so this is how a night
//       that did not run is told from a night with nothing to say. Exit 0 OK, 2 not OK. For the release table's SEC-03.
//
// Each check ends in one of four states, kept apart on purpose: PASS, FAIL (a finding), STALE (the list it
// used is older than policy.stale), UNABLE (it could not be run: no list, no base, a tool missing, a fetch
// failed). A run with news (a finding, a check that became STALE or UNABLE, that the last report did not hold) writes
// a short note for the person who decides (--summary, default ~/.qrp-supply-chain/summary.md) and ends with
// `notify: yes`; a night with nothing new ends with `notify: no`. Exit code: 0 all PASS, 1 any FAIL, 2 no FAIL but a STALE or an UNABLE. The state file
// (default ~/.qrp-supply-chain/state.json) keeps, per check, the time of the last PASS (`last_success`), and
// the version of each list used; the release table's SEC-03 copies the table printed at the end and that file.
import { execFileSync, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");
export const OSV_NPM_URL = "https://osv-vulnerabilities.storage.googleapis.com/npm/all.zip";
const DAY = 86_400_000;

// ---------------------------------------------------------------------------------------------- findings

/** A finding of a check: `fail` stops, `note` is told (a new dependency to look at). */
const fail = (check, subject, message) => ({ check, level: "fail", subject, message });
const note = (check, subject, message) => ({ check, level: "note", subject, message });

/** PASS when no finding fails (notes are kept in the detail). */
export function statusOf(findings) {
  return findings.some((f) => f.level === "fail") ? "FAIL" : "PASS";
}

// ----------------------------------------------------------------------------------------- exceptions

/**
 * The register of exceptions: each has a reason, an owner and an expiry (a date), and is used for one
 * thing. An expired one is a finding. `denyToml` (the text of deny.toml): every `ignore` id must be in the
 * register as a `rustsec` exception, and every `rustsec` exception must be in deny.toml (a left-over).
 */
export function checkExceptions(policy, today, denyToml) {
  const found = [];
  const seen = new Set();
  for (const e of policy.exceptions ?? []) {
    for (const key of ["id", "kind", "subject", "reason", "owner", "expires"]) {
      if (!e[key]) found.push(fail("exceptions", e.id ?? "(no id)", `the exception has no ${key}`));
    }
    if (seen.has(e.id)) found.push(fail("exceptions", e.id, "the id is used twice"));
    seen.add(e.id);
    const end = Date.parse(`${e.expires}T23:59:59Z`);
    if (Number.isNaN(end)) found.push(fail("exceptions", e.id, `the expiry is not a date: ${e.expires}`));
    else if (end < today) found.push(fail("exceptions", e.id, `expired on ${e.expires} (owner ${e.owner}): ${e.reason}`));
    else if (end - today < 30 * DAY) found.push(note("exceptions", e.id, `expires on ${e.expires} (owner ${e.owner})`));
  }
  if (denyToml !== undefined) {
    const block = denyToml.match(/\[advisories\][\s\S]*?\nignore\s*=\s*\[([\s\S]*?)\n\]/)?.[1] ?? "";
    const ignored = [...block.matchAll(/id\s*=\s*"(RUSTSEC-\d+-\d+)"/g)].map((m) => m[1]);
    const registered = new Set((policy.exceptions ?? []).filter((e) => e.kind === "rustsec").map((e) => e.subject));
    for (const id of ignored) {
      if (!registered.has(id)) found.push(fail("exceptions", id, "deny.toml ignores it, but the register has no exception (reason, owner, expiry) for it"));
    }
    for (const id of registered) {
      if (!ignored.includes(id)) found.push(fail("exceptions", id, "the register has a rustsec exception that deny.toml no longer ignores; take it out"));
    }
  }
  return found;
}

const hasException = (policy, kind, subject, today) =>
  (policy.exceptions ?? []).some(
    (e) => e.kind === kind && e.subject.split(",").includes(subject) && Date.parse(`${e.expires}T23:59:59Z`) >= today,
  );

// ------------------------------------------------------------------------------------------- npm locks

const nameOf = (key, p) => p.name ?? key.split("node_modules/").pop();

/** The licence expression of a package of an npm lock ("" when it has none). */
const licenseOf = (p) => (typeof p.license === "string" ? p.license : "");

/**
 * The rules of an npm lock: a package of what is handed out (not `dev`) has a licence of the allowed list,
 * a development-only one has one of the allowed or the dev-only list; every package comes from the registry
 * of the policy and has an integrity hash; an install script only where the policy lists the package; no
 * banned package. `direct` names what package.json asks for itself.
 */
export function checkNpmLock({ file, lock, pkg, policy, today }) {
  const rules = policy.npm;
  const direct = new Set([...Object.keys(pkg?.dependencies ?? {}), ...Object.keys(pkg?.devDependencies ?? {})]);
  const found = [];
  for (const [key, p] of Object.entries(lock.packages ?? {})) {
    if (key === "") continue;
    const name = nameOf(key, p);
    const subject = `${file}: ${name}@${p.version}${direct.has(name) ? " (direct)" : " (transitive)"}`;
    if (rules.banned.includes(name)) found.push(fail("npm-lock", subject, "a banned dependency"));
    if (p.link || !p.resolved) found.push(fail("npm-lock", subject, "not taken from a registry (a link or no `resolved`)"));
    else if (!p.resolved.startsWith(rules.registry)) found.push(fail("npm-lock", subject, `comes from ${p.resolved.split("/").slice(0, 3).join("/")}, not ${rules.registry}`));
    if (!p.integrity) found.push(fail("npm-lock", subject, "no integrity hash"));
    const license = licenseOf(p);
    const allowed = p.dev ? [...rules.allowedLicenses, ...rules.allowedLicensesDevOnly] : rules.allowedLicenses;
    if (!allowed.includes(license) && !hasException(policy, "npm-license", name, today)) {
      found.push(fail("npm-lock", subject, `licence "${license || "(none)"}" is not in the allowed list for ${p.dev ? "development" : "what is handed out"}`));
    }
    if (p.hasInstallScript && !rules.installScripts.includes(name) && !hasException(policy, "npm-install-script", name, today)) {
      found.push(fail("npm-lock", subject, "has an install script; not in the policy's list"));
    }
  }
  return found;
}

// ---------------------------------------------------------------------------------------- lock differences

/** `name@version → source` of a Cargo.lock. */
export function parseCargoLock(text) {
  const map = new Map();
  for (const block of text.split(/^\[\[package\]\]\n/m).slice(1)) {
    const name = block.match(/^name = "([^"]+)"/m)?.[1];
    const version = block.match(/^version = "([^"]+)"/m)?.[1];
    if (name && version) map.set(`${name}@${version}`, block.match(/^source = "([^"]+)"/m)?.[1] ?? "(path)");
  }
  return map;
}

/** `name@version → {source, license, dev, install}` of an npm lock. */
export function parseNpmLock(lock) {
  const map = new Map();
  for (const [key, p] of Object.entries(lock.packages ?? {})) {
    if (key === "") continue;
    map.set(`${nameOf(key, p)}@${p.version}`, { source: p.resolved ?? "(none)", license: licenseOf(p), dev: !!p.dev, install: !!p.hasInstallScript });
  }
  return map;
}

/** What a lock gained and lost against the base. A new source outside the policy, or a banned name, fails. */
export function diffLocks({ file, kind, before, after, policy }) {
  const found = [];
  const added = [...after.keys()].filter((k) => !before.has(k));
  const removed = [...before.keys()].filter((k) => !after.has(k));
  const names = (keys) => new Set(keys.map((k) => k.slice(0, k.lastIndexOf("@"))));
  const lost = names(removed);
  const gained = names(added);
  const brandNew = [...gained].filter((n) => !lost.has(n));
  if (added.length || removed.length) {
    found.push(note("lock-diff", file, `${added.length} added, ${removed.length} removed (${brandNew.length} new names)${brandNew.length ? `: ${brandNew.slice(0, 12).join(", ")}${brandNew.length > 12 ? ", …" : ""}` : ""}`));
  }
  const banned = kind === "cargo" ? policy.rust.banned : policy.npm.banned;
  for (const k of added) {
    const name = k.slice(0, k.lastIndexOf("@"));
    const value = after.get(k);
    const source = kind === "cargo" ? value : value.source;
    if (banned.includes(name)) found.push(fail("lock-diff", `${file}: ${k}`, "a banned dependency was added"));
    // a crate of this repository (a path package, no source: its version moves with a release) is our own code, not a dependency taken in
    if (kind === "cargo" && source !== "(path)" && !policy.rust.allowedSources.includes(source)) found.push(fail("lock-diff", `${file}: ${k}`, `a source outside the policy: ${source}`));
    if (kind === "npm" && !source.startsWith(policy.npm.registry)) found.push(fail("lock-diff", `${file}: ${k}`, `a source outside the policy: ${source}`));
    if (kind === "npm" && value.install && !policy.npm.installScripts.includes(name)) found.push(fail("lock-diff", `${file}: ${k}`, "a new install script"));
  }
  return found;
}

// ------------------------------------------------------------------------------------------------ secrets

const SECRET_RULES = [
  ["private-key", /-----BEGIN [A-Z ]*PRIVATE KEY-----/],
  ["aws-key", /\bAKIA[0-9A-Z]{16}\b/],
  ["github-token", /\bgh[pousr]_[A-Za-z0-9]{30,}\b/],
  ["github-pat", /\bgithub_pat_[A-Za-z0-9_]{30,}\b/],
  ["slack-token", /\bxox[abprs]-[A-Za-z0-9-]{10,}\b/],
  ["secret-key", /\bsk-[A-Za-z0-9]{20,}\b/],
  ["google-key", /\bAIza[0-9A-Za-z_-]{35}\b/],
  ["jwt", /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/],
  ["assigned-secret", /\b(?:api[_-]?key|api[_-]?secret|secret|token|password|passwd)\b["']?\s*[:=]\s*["'][A-Za-z0-9+/_-]{16,}["']/i],
  ["bearer", /\bbearer\s+[A-Za-z0-9._-]{24,}/i],
];
// What a screen reads as text; the rest (images, locks of hashes) is not scanned.
const TEXT = /\.(rs|ts|tsx|js|mjs|json|toml|yml|yaml|md|sh|ps1|py|nsi|nsh|html|css|txt|tsv|csv|plist)$/i;

/** The rules above over `files` ([{path, text}]); a file with an unexpired `secret` exception is skipped. Values are never printed. */
export function scanSecrets(files, policy, today) {
  const found = [];
  for (const { path: file, text } of files) {
    if (!TEXT.test(file) || file.endsWith("package-lock.json") || file.endsWith("Cargo.lock")) continue;
    const excepted = hasException(policy, "secret", file, today);
    const lines = text.split("\n");
    for (let i = 0; i < lines.length; i++) {
      for (const [rule, rx] of SECRET_RULES) {
        if (rx.test(lines[i]) && !excepted) found.push(fail("secrets", `${file}:${i + 1}`, `looks like a secret (${rule}); the value is not printed`));
      }
    }
  }
  return found;
}

// ------------------------------------------------------------------------------------ third-party material

/**
 * The table of third-party material (docs/legal/third-party-assets.md): the Markdown table whose first two columns
 * are `パス` (a glob from the root of the repository, `*` and `**` allowed, one row may stand for many files) and
 * `台帳ID` (a ledger id, or `own` for our own). Other columns are free.
 */
export function parseAssetTable(markdown) {
  const cells = (line) => line.trim().replace(/^\||\|$/g, "").split("|").map((c) => c.trim().replace(/`/g, ""));
  const lines = markdown.split("\n");
  const rows = [];
  for (let i = 0; i < lines.length - 1; i++) {
    const head = cells(lines[i]);
    if (!lines[i].trim().startsWith("|") || head[0] !== "パス" || head[1] !== "台帳ID") continue;
    for (let k = i + 2; k < lines.length && lines[k].trim().startsWith("|"); k++) {
      const row = cells(lines[k]);
      rows.push({ glob: row[0], id: row[1] ?? "" });
    }
    break;
  }
  return rows;
}

/**
 * Every tracked file of the policy's extensions is covered by a row of the table (a ledger id, or `own`), every row has
 * an id, and every row covers a tracked file (of any kind: a row may name code or a fixture). A file that is not covered
 * is new material: the ledger has to be told (and a row added).
 */
export function checkAssets(tracked, rows, policy) {
  const extensions = new Set(policy.assets.extensions);
  const material = tracked.filter((f) => extensions.has(f.split(".").pop().toLowerCase()));
  const found = [];
  if (!rows.length) return [fail("assets", policy.assets.index, "no table with the columns `パス` and `台帳ID` was found")];
  for (const file of material) {
    if (!rows.some((r) => path.posix.matchesGlob(file, r.glob))) {
      found.push(fail("assets", file, `new third-party or own material not in ${policy.assets.index}: say where it comes from (a ledger id, or "own") in a row`));
    }
  }
  for (const r of rows) {
    if (!r.id) found.push(fail("assets", r.glob, "the row has no ledger id"));
    if (!tracked.some((f) => path.posix.matchesGlob(f, r.glob))) found.push(fail("assets", r.glob, "the row covers no tracked file; take it out"));
  }
  return found;
}

// ------------------------------------------------------------------------------------------ zip and OSV

/** The entries of a zip (stored or deflate), read with no library: [{name, data()}]. */
export function* zipEntries(buffer) {
  let eocd = buffer.length - 22;
  while (eocd >= 0 && buffer.readUInt32LE(eocd) !== 0x06054b50) eocd--;
  if (eocd < 0) throw new Error("not a zip: no end of central directory");
  let count = buffer.readUInt16LE(eocd + 10);
  let offset = buffer.readUInt32LE(eocd + 16);
  if (count === 0xffff || offset === 0xffffffff) {
    // zip64 (more than 65,535 entries, as the OSV list has): the sizes of an entry stay under 4 GiB.
    if (eocd < 20 || buffer.readUInt32LE(eocd - 20) !== 0x07064b50) throw new Error("zip64 without its locator");
    const record = Number(buffer.readBigUInt64LE(eocd - 20 + 8));
    if (buffer.readUInt32LE(record) !== 0x06064b50) throw new Error("bad zip64 end of central directory");
    count = Number(buffer.readBigUInt64LE(record + 32));
    offset = Number(buffer.readBigUInt64LE(record + 48));
  }
  while (count-- > 0) {
    if (buffer.readUInt32LE(offset) !== 0x02014b50) throw new Error("bad central directory");
    const method = buffer.readUInt16LE(offset + 10);
    const size = buffer.readUInt32LE(offset + 20);
    if (size === 0xffffffff) throw new Error("a zip64 entry size is not supported");
    const nameLength = buffer.readUInt16LE(offset + 28);
    const extraLength = buffer.readUInt16LE(offset + 30);
    const commentLength = buffer.readUInt16LE(offset + 32);
    const local = buffer.readUInt32LE(offset + 42);
    const name = buffer.toString("utf8", offset + 46, offset + 46 + nameLength);
    yield {
      name,
      data: () => {
        const start = local + 30 + buffer.readUInt16LE(local + 26) + buffer.readUInt16LE(local + 28);
        const raw = buffer.subarray(start, start + size);
        return method === 0 ? raw : zlib.inflateRawSync(raw);
      },
    };
    offset += 46 + nameLength + extraLength + commentLength;
  }
}

/** A semver compared as [numbers, release (no prerelease sorts below), prerelease]. */
function compareVersions(a, b) {
  const parse = (v) => {
    const [core, ...pre] = v.split("+")[0].split("-");
    const nums = core.split(".").map((x) => (/^\d+$/.test(x) ? Number(x) : 0));
    while (nums.length < 3) nums.push(0);
    return { nums, pre: pre.join("-") };
  };
  const x = parse(a);
  const y = parse(b);
  for (let i = 0; i < 3; i++) if (x.nums[i] !== y.nums[i]) return x.nums[i] < y.nums[i] ? -1 : 1;
  if (x.pre === y.pre) return 0;
  if (!x.pre) return 1;
  if (!y.pre) return -1;
  return x.pre < y.pre ? -1 : 1;
}

/**
 * The range of one `affected` entry of an OSV advisory that holds `version` (its `versions` list, or a SEMVER/ECOSYSTEM
 * range): `{fixed}` (the version that fixes it, or null when none is known), or null when the version is not affected.
 */
export function affectedRange(version, affected) {
  if ((affected.versions ?? []).includes(version)) return { fixed: null };
  for (const range of affected.ranges ?? []) {
    if (range.type !== "SEMVER" && range.type !== "ECOSYSTEM") continue;
    let inside = false;
    for (const event of range.events ?? []) {
      if ("introduced" in event) inside = event.introduced === "0" || compareVersions(version, event.introduced) >= 0;
      else if ("fixed" in event) {
        if (inside && compareVersions(version, event.fixed) < 0) return { fixed: event.fixed };
        inside = false;
      } else if ("last_affected" in event) {
        if (inside && compareVersions(version, event.last_affected) <= 0) return { fixed: null };
        inside = false;
      }
    }
    if (inside) return { fixed: null };
  }
  return null;
}

export const affectedBy = (version, affected) => affectedRange(version, affected) !== null;

/**
 * The advisories of the OSV npm list (a zip buffer) that hit `packages` ([{name, version, dev, file}]).
 * Returns {hits, read, newest}: a withdrawn advisory is not a hit.
 */
export function matchOsv(zipBuffer, packages) {
  const wanted = new Map();
  for (const p of packages) {
    if (!wanted.has(p.name)) wanted.set(p.name, []);
    wanted.get(p.name).push(p);
  }
  const hits = [];
  let read = 0;
  let newest = "";
  for (const entry of zipEntries(zipBuffer)) {
    if (!entry.name.endsWith(".json")) continue;
    read++;
    const text = entry.data().toString("utf8");
    let advisory = null;
    for (const name of wanted.keys()) {
      if (text.includes(`"${name}"`)) {
        advisory ??= JSON.parse(text);
        break;
      }
    }
    if (!advisory || advisory.withdrawn) continue;
    newest = advisory.modified > newest ? advisory.modified : newest;
    for (const affected of advisory.affected ?? []) {
      if (affected.package?.ecosystem !== "npm") continue;
      for (const p of wanted.get(affected.package.name) ?? []) {
        const range = affectedRange(p.version, affected);
        if (range) {
          hits.push({ id: advisory.id, name: p.name, version: p.version, dev: p.dev, file: p.file, summary: (advisory.summary ?? "").slice(0, 80), severity: advisory.database_specific?.severity ?? "UNKNOWN", fixed: range.fixed });
        }
      }
    }
  }
  const unique = new Map(hits.map((h) => [`${h.id}|${h.name}|${h.version}|${h.file}`, h]));
  return { hits: [...unique.values()], read, newest };
}

// ---------------------------------------------------------------------------------------------- the runs

const git = (root, ...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", maxBuffer: 1 << 28 });
const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));

const NPM_LOCKS = ["frontend", "desktop"];

function rustLocks(root) {
  const locks = ["Cargo.lock", "desktop/src-tauri/Cargo.lock"];
  const examples = path.join(root, "examples");
  if (fs.existsSync(examples)) for (const d of fs.readdirSync(examples)) if (fs.existsSync(path.join(examples, d, "Cargo.lock"))) locks.push(`examples/${d}/Cargo.lock`);
  return locks.filter((l) => fs.existsSync(path.join(root, l)));
}

/** The offline checks. Returns [{check, status, detail, findings}]. */
export function runCheck(root, options = {}) {
  const policy = readJson(path.join(root, "scripts/supply-chain-policy.json"));
  const today = options.today ?? Date.now();
  const results = [];
  const add = (check, findings, detail = "") => results.push({ check, status: statusOf(findings), detail, findings });
  const unable = (check, detail) => results.push({ check, status: "UNABLE", detail, findings: [] });

  const denyPath = path.join(root, "deny.toml");
  add("exceptions", checkExceptions(policy, today, fs.existsSync(denyPath) ? fs.readFileSync(denyPath, "utf8") : undefined));

  const npmFindings = [];
  for (const dir of NPM_LOCKS) {
    const lockPath = path.join(root, dir, "package-lock.json");
    if (!fs.existsSync(lockPath)) continue;
    npmFindings.push(...checkNpmLock({ file: `${dir}/package-lock.json`, lock: readJson(lockPath), pkg: readJson(path.join(root, dir, "package.json")), policy, today }));
  }
  add("npm-lock", npmFindings);

  let tracked = [];
  try {
    tracked = git(root, "ls-files", "-z").split("\0").filter(Boolean);
  } catch (error) {
    unable("secrets", `git ls-files failed: ${error.message.split("\n")[0]}`);
    unable("assets", "git ls-files failed");
  }
  if (tracked.length) {
    const files = tracked.filter((f) => TEXT.test(f) && fs.existsSync(path.join(root, f))).map((f) => ({ path: f, text: fs.readFileSync(path.join(root, f), "utf8") }));
    add("secrets", scanSecrets(files, policy, today), `${files.length} text files`);
    const index = path.join(root, policy.assets.index);
    if (!fs.existsSync(index)) unable("assets", `${policy.assets.index} is missing`);
    else add("assets", checkAssets(tracked, parseAssetTable(fs.readFileSync(index, "utf8")), policy));
  }

  // The locks against the base: what a change adds (a name, a source, an install script, a licence).
  const baseRef = options.base ?? "origin/main";
  let base = null;
  try {
    base = git(root, "merge-base", "HEAD", baseRef).trim();
  } catch {
    base = null;
  }
  if (!base) unable("lock-diff", `no merge base with ${baseRef} (fetch it, or pass --base REF)`);
  else {
    const found = [];
    const atBase = (file) => {
      try {
        return git(root, "show", `${base}:${file}`);
      } catch {
        return null;
      }
    };
    for (const file of rustLocks(root)) {
      const before = atBase(file);
      found.push(...diffLocks({ file, kind: "cargo", before: before === null ? new Map() : parseCargoLock(before), after: parseCargoLock(fs.readFileSync(path.join(root, file), "utf8")), policy }));
    }
    for (const dir of NPM_LOCKS) {
      const file = `${dir}/package-lock.json`;
      if (!fs.existsSync(path.join(root, file))) continue;
      const before = atBase(file);
      found.push(...diffLocks({ file, kind: "npm", before: before === null ? new Map() : parseNpmLock(JSON.parse(before)), after: parseNpmLock(readJson(path.join(root, file))), policy }));
    }
    add("lock-diff", found, `against ${base.slice(0, 8)}`);
  }
  return results;
}

const SEVERITY_ORDER = ["CRITICAL", "HIGH", "MODERATE", "LOW", "UNKNOWN"];

/** The hits of one package (one version in one lock) as one line: how many, how severe, the version that fixes them all, the ids. */
export function groupHits(hits) {
  const groups = new Map();
  for (const h of hits) {
    const key = `${h.file}|${h.name}|${h.version}`;
    if (!groups.has(key)) groups.set(key, { file: h.file, name: h.name, version: h.version, dev: h.dev, hits: [] });
    groups.get(key).hits.push(h);
  }
  return [...groups.values()]
    .map((g) => {
      const counts = new Map();
      for (const h of g.hits) counts.set(h.severity, (counts.get(h.severity) ?? 0) + 1);
      const severities = [...counts.entries()].sort((a, b) => SEVERITY_ORDER.indexOf(a[0]) - SEVERITY_ORDER.indexOf(b[0])).map(([k, v]) => `${k}×${v}`).join(", ");
      const fixes = g.hits.map((h) => h.fixed).filter(Boolean);
      // the highest of the fixing versions fixes them all (when every hit names one)
      const fixed = fixes.length === g.hits.length ? fixes.reduce((a, b) => (compareVersions(a, b) >= 0 ? a : b)) : "no fix known for some";
      const ids = g.hits.map((h) => h.id).sort().slice(0, 6).join(", ") + (g.hits.length > 6 ? ", …" : "");
      return { file: g.file, name: g.name, version: g.version, dev: g.dev, count: g.hits.length, severities, fixed, ids, top: SEVERITY_ORDER.indexOf(counts.size ? [...counts.keys()].sort((a, b) => SEVERITY_ORDER.indexOf(a) - SEVERITY_ORDER.indexOf(b))[0] : "UNKNOWN") };
    })
    .sort((a, b) => a.top - b.top || b.count - a.count);
}

/** Days since an ISO time, or Infinity. */
const ageDays = (iso, now) => (iso ? (now - Date.parse(iso)) / DAY : Infinity);

/**
 * The collation with the public lists. `state` is the previous state file (for the times of the lists);
 * `fetchList(name)` takes a list and returns its record, or throws (-> UNABLE).
 */
export async function runCollation(root, options, state) {
  const policy = readJson(path.join(root, "scripts/supply-chain-policy.json"));
  const now = options.today ?? Date.now();
  const results = [];
  const lists = { ...(state.lists ?? {}) };
  const fetchErrors = {};

  if (options.fetch) {
    try {
      lists.osv_npm = await options.fetchOsv(options.osv);
    } catch (error) {
      fetchErrors.osv_npm = error.message;
    }
    try {
      lists.rustsec = options.fetchRustsec(root);
    } catch (error) {
      fetchErrors.rustsec = error.message;
    }
  }

  // Rust: RustSec through cargo deny, with the db as it is (the fetch is above).
  {
    const check = "advisories-rust";
    if (fetchErrors.rustsec) results.push({ check, status: "UNABLE", detail: `the fetch of the RustSec db failed: ${fetchErrors.rustsec}`, findings: [] });
    else if (!lists.rustsec) results.push({ check, status: "UNABLE", detail: "no RustSec db was fetched on this machine (run with --fetch)", findings: [] });
    else {
      const run = options.runDeny(root);
      if (run.unable) results.push({ check, status: "UNABLE", detail: run.unable, findings: [] });
      else {
        const findings = run.failures.map((f) => fail(check, f.subject, f.message));
        const stale = ageDays(lists.rustsec.fetched_at, now) > policy.stale.rustsecDays;
        results.push({ check, status: findings.length ? "FAIL" : stale ? "STALE" : "PASS", detail: `db ${lists.rustsec.commit?.slice(0, 8) ?? "?"} fetched ${lists.rustsec.fetched_at}`, findings });
      }
    }
  }

  // npm: OSV's list, matched here, offline.
  {
    const check = "advisories-npm";
    const zipPath = options.osv;
    if (fetchErrors.osv_npm) results.push({ check, status: "UNABLE", detail: `the fetch of the OSV npm list failed: ${fetchErrors.osv_npm}`, findings: [] });
    else if (!fs.existsSync(zipPath)) results.push({ check, status: "UNABLE", detail: `no OSV npm list at ${zipPath} (run with --fetch)`, findings: [] });
    else {
      const packages = [];
      for (const dir of NPM_LOCKS) {
        const lockPath = path.join(root, dir, "package-lock.json");
        if (!fs.existsSync(lockPath)) continue;
        for (const [key, p] of Object.entries(readJson(lockPath).packages ?? {})) if (key) packages.push({ name: nameOf(key, p), version: p.version, dev: !!p.dev, file: `${dir}/package-lock.json` });
      }
      const matched = matchOsv(fs.readFileSync(zipPath), packages);
      const findings = groupHits(matched.hits.filter((h) => !hasException(policy, "osv", h.id, now))).map((g) =>
        fail(check, `${g.file}: ${g.name}@${g.version}${g.dev ? " (dev)" : ""}`, `${g.count} advisories (${g.severities}), fixed in ${g.fixed}: ${g.ids}`),
      );
      const stat = fs.statSync(zipPath);
      const fetchedAt = lists.osv_npm?.fetched_at ?? stat.mtime.toISOString();
      const stale = ageDays(fetchedAt, now) > policy.stale.osvDays;
      results.push({ check, status: findings.length ? "FAIL" : stale ? "STALE" : "PASS", detail: `${matched.read} advisories read, list fetched ${fetchedAt}, newest matched ${matched.newest || "-"}`, findings });
    }
  }
  return { results, lists };
}

// -------------------------------------------------------------------------------------------- the report

/** The keys of what this run found: a finding by its check, subject and words (a count or a fix that changes is a new key), and a check that was STALE or UNABLE by the day. */
export function reportKeys(results, now) {
  const day = new Date(now).toISOString().slice(0, 10);
  const keys = [];
  for (const r of results) {
    for (const f of r.findings ?? []) if (f.level === "fail") keys.push(`${r.check}|${f.subject}|${f.message}`);
    if (r.status === "STALE" || r.status === "UNABLE") keys.push(`${r.check}|${r.status}|${day}`);
  }
  return keys;
}

/**
 * Whether the run has news: a finding (or a worse one, or a check that has become STALE or UNABLE today) that the last
 * report did not hold. A night with nothing new says nothing; the state still records the run.
 */
export function decideNotify(state, results, now) {
  const before = state.reported ?? {};
  const fresh = reportKeys(results, now).filter((k) => !(k in before));
  return { send: fresh.length > 0, fresh };
}

/** Merges the results into the state (the time of the last PASS stays when a run does not pass; the keys last reported are replaced by this run's). */
export function updateState(state, results, now, lists) {
  const next = { checks: { ...(state.checks ?? {}) }, lists: lists ?? state.lists ?? {}, reported: {} };
  const before = state.reported ?? {};
  const at = new Date(now).toISOString();
  for (const key of reportKeys(results, now)) next.reported[key] = before[key] ?? at;
  for (const r of results) {
    const old = next.checks[r.check] ?? {};
    next.checks[r.check] = { status: r.status, at, last_success: r.status === "PASS" ? at : old.last_success ?? null, detail: r.detail };
  }
  return next;
}

/** The short note for the person who decides (what is new, how bad, what fixes it); written only on a night with news. */
export function renderSummary(results, notify, state, now) {
  const counts = {};
  for (const r of results) counts[r.status] = (counts[r.status] ?? 0) + 1;
  const lines = [`# 依存の照合: 要判断 ${new Date(now).toISOString().slice(0, 10)}`, "", `検査 ${results.length} 件: ${Object.entries(counts).map(([k, v]) => `${k} ${v}`).join("、")}。新しい物: ${notify.fresh.length} 件。`, ""];
  for (const r of results) {
    const mine = r.findings.filter((f) => f.level === "fail" && notify.fresh.includes(`${r.check}|${f.subject}|${f.message}`));
    if (r.status === "PASS" || (!mine.length && !notify.fresh.some((k) => k.startsWith(`${r.check}|${r.status}|`)))) continue;
    lines.push(`## ${r.check}: ${r.status}`, "");
    for (const f of mine) lines.push(`- ${f.subject}: ${f.message}`);
    if (r.status === "UNABLE" || r.status === "STALE") lines.push(`- ${r.status === "UNABLE" ? "検査できなかった" : "使った一覧が古い"}: ${r.detail}`);
    lines.push("");
  }
  lines.push("## 最後に成功した日時と、使った一覧");
  for (const r of results) lines.push(`- ${r.check}: ${state.checks?.[r.check]?.last_success ?? "なし"}`);
  for (const [name, list] of Object.entries(state.lists ?? {})) lines.push(`- 一覧 ${name}: ${JSON.stringify(list)}`);
  return lines.join("\n") + "\n";
}

export function render(results, state, withLists = true) {
  const lines = ["check              status  last_success             detail"];
  for (const r of results) {
    const last = state.checks?.[r.check]?.last_success ?? "never";
    lines.push(`${r.check.padEnd(18)} ${r.status.padEnd(7)} ${last.padEnd(24)} ${r.detail}`);
  }
  for (const r of results) {
    const grouped = new Map();
    for (const f of r.findings) {
      const key = `${f.level}|${f.message.replace(/\d+/g, "N")}`;
      if (!grouped.has(key)) grouped.set(key, []);
      grouped.get(key).push(f);
    }
    for (const group of grouped.values()) {
      const head = group[0];
      const where = group.length > 1 ? `${group.length}×, e.g. ${group[0].subject}` : head.subject;
      lines.push(`  [${head.level}] ${r.check}: ${where}: ${head.message}`);
    }
  }
  if (withLists) for (const [name, list] of Object.entries(state.lists ?? {})) lines.push(`list ${name}: ${JSON.stringify(list)}`);
  return lines.join("\n");
}

export function exitCodeOf(results) {
  if (results.some((r) => r.status === "FAIL")) return 1;
  if (results.some((r) => r.status === "STALE" || r.status === "UNABLE")) return 2;
  return 0;
}

// ------------------------------------------------------------------------------------- real list fetches

async function fetchOsv(zipPath) {
  fs.mkdirSync(path.dirname(zipPath), { recursive: true });
  const response = await fetch(OSV_NPM_URL);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const buffer = Buffer.from(await response.arrayBuffer());
  zipEntries(buffer).next(); // a zip, at least
  fs.writeFileSync(`${zipPath}.part`, buffer);
  fs.renameSync(`${zipPath}.part`, zipPath);
  return { url: OSV_NPM_URL, fetched_at: new Date().toISOString(), bytes: buffer.length, sha256: crypto.createHash("sha256").update(buffer).digest("hex") };
}

function fetchRustsec(root) {
  const run = spawnSync("cargo", ["deny", "fetch", "db"], { cwd: root, encoding: "utf8" });
  if (run.error) throw new Error(`cargo deny: ${run.error.message}`);
  if (run.status !== 0) throw new Error(`cargo deny fetch db: exit ${run.status}: ${(run.stderr || "").trim().split("\n").pop()}`);
  const db = path.join(os.homedir(), ".cargo", "advisory-dbs");
  let commit = null;
  try {
    const dir = fs.readdirSync(db).map((d) => path.join(db, d)).find((d) => fs.existsSync(path.join(d, ".git")));
    if (dir) commit = git(dir, "rev-parse", "HEAD").trim();
  } catch {
    commit = null;
  }
  return { fetched_at: new Date().toISOString(), commit };
}

function runDeny(root) {
  const manifests = [["workspace", []], ["desktop", ["--manifest-path", "desktop/src-tauri/Cargo.toml"]]];
  const examples = path.join(root, "examples");
  if (fs.existsSync(examples)) for (const d of fs.readdirSync(examples)) if (fs.existsSync(path.join(examples, d, "Cargo.lock"))) manifests.push([`examples/${d}`, ["--manifest-path", `examples/${d}/Cargo.toml`, "--config", path.join(root, "deny.toml")]]);
  const failures = [];
  for (const [name, args] of manifests) {
    const run = spawnSync("cargo", ["deny", "--offline", "--format", "json", ...args, "check", "advisories"], { cwd: root, encoding: "utf8", maxBuffer: 1 << 28 });
    if (run.error) return { unable: `cargo deny: ${run.error.message}` };
    for (const line of (run.stderr || "").split("\n")) {
      if (!line.startsWith("{")) continue;
      let entry;
      try {
        entry = JSON.parse(line);
      } catch {
        continue;
      }
      if (entry.type === "diagnostic" && entry.fields?.severity === "error") failures.push({ subject: name, message: `${entry.fields.code ?? "advisory"}: ${(entry.fields.message ?? "").slice(0, 100)}` });
    }
    if (run.status !== 0 && !failures.some((f) => f.subject === name)) return { unable: `cargo deny check advisories failed for ${name} without a diagnostic (exit ${run.status}): ${(run.stderr || "").trim().split("\n").pop()}` };
  }
  return { failures };
}

// ---------------------------------------------------------------------------------------------- health

/**
 * Whether the nightly run can be vouched for: it ran and finished lately (policy.stale.runHours), each of its checks
 * passed lately (policy.stale.successHours), and the last run could check everything. `run` is the heartbeat
 * (started_at, finished_at, exit, statuses), `state` the state file.
 */
export function evaluateHealth({ run, state, now, policy, heartbeatOnly = false }) {
  const hours = (iso) => (now - Date.parse(iso)) / 3_600_000;
  const reasons = [];
  if (!run) return { ok: false, reasons: ["the nightly run has never run on this machine (no heartbeat): not registered, or never started"] };
  if (!run.finished_at) {
    if (hours(run.started_at) > 1) reasons.push(`a run started ${hours(run.started_at).toFixed(1)} hours ago (${run.started_at}) and did not finish: it crashed or was killed`);
  } else if (hours(run.finished_at) > policy.stale.runHours) {
    reasons.push(`the last run finished ${hours(run.finished_at).toFixed(0)} hours ago (${run.finished_at}): it did not run last night (not registered, the machine was asleep or off, or the job died)`);
  }
  for (const [name, status] of heartbeatOnly ? [] : Object.entries(run.statuses ?? {})) {
    if (status === "UNABLE" || status === "STALE") reasons.push(`the last run could not vouch for ${name}: ${status}`);
  }
  for (const [name, check] of heartbeatOnly ? [] : Object.entries(state.checks ?? {})) {
    if (!check.last_success) reasons.push(`${name} has never passed`);
    else if (hours(check.last_success) > policy.stale.successHours) reasons.push(`${name} last passed ${hours(check.last_success).toFixed(0)} hours ago (${check.last_success})`);
  }
  return { ok: reasons.length === 0, reasons };
}

// ------------------------------------------------------------------------------------------------ main

function parseArgs(argv) {
  const options = { command: argv[0], fetch: false };
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--fetch") options.fetch = true;
    else if (a === "--base") options.base = argv[++i];
    else if (a === "--state") options.state = argv[++i];
    else if (a === "--osv") options.osv = argv[++i];
    else if (a === "--summary") options.summary = argv[++i];
    else if (a === "--root") options.root = argv[++i];
    else throw new Error(`unknown option ${a}`);
  }
  return options;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (!["check", "daily", "weekly", "status"].includes(options.command)) {
    console.error("usage: supply-chain.mjs check|daily|weekly|status [--base REF] [--fetch] [--osv ZIP] [--state FILE] [--summary FILE] [--root DIR]");
    process.exit(64);
  }
  const root = path.resolve(options.root ?? defaultRoot);
  const home = path.join(os.homedir(), ".qrp-supply-chain");
  const stateFile = options.state ?? path.join(home, "state.json");
  const state = fs.existsSync(stateFile) ? readJson(stateFile) : {};
  const now = Date.now();
  const runFile = path.join(path.dirname(stateFile), "run.json");
  if (options.command === "status") {
    const policy = readJson(path.join(root, "scripts/supply-chain-policy.json"));
    const health = evaluateHealth({ run: fs.existsSync(runFile) ? readJson(runFile) : null, state, now, policy });
    if (health.ok) {
      const lasts = Object.values(state.checks ?? {}).map((c) => c.last_success).sort();
      console.log(`supply-chain nightly: OK (last finished ${readJson(runFile).finished_at}; oldest last_success among the checks ${lasts[0]})`);
    } else {
      console.log("supply-chain nightly: NOT OK");
      for (const reason of health.reasons) console.log(`  - ${reason}`);
    }
    process.exit(health.ok ? 0 : 2);
  }
  // The night before, looked at before this run replaces its heartbeat: a night that did not run, or did not finish, is
  // told in tonight's note (the 7:00 look at `status` may be missing: its booking lasts 7 days). What the last run could
  // not check was told that night, so it is not told again here.
  let previousNight = null;
  if (options.command !== "check" && fs.existsSync(runFile)) {
    const policyForHealth = readJson(path.join(root, "scripts/supply-chain-policy.json"));
    const health = evaluateHealth({ run: readJson(runFile), state, now, policy: policyForHealth, heartbeatOnly: true });
    if (!health.ok) previousNight = { check: "previous-night", status: "UNABLE", detail: health.reasons.join("; "), findings: [] };
  }
  const heartbeat = options.command === "check" ? null : { command: options.command, started_at: new Date(now).toISOString(), finished_at: null };
  const writeRun = (value) => {
    fs.mkdirSync(path.dirname(runFile), { recursive: true });
    fs.writeFileSync(runFile, `${JSON.stringify(value, null, 2)}\n`);
  };
  if (heartbeat) writeRun(heartbeat);
  let results = runCheck(root, { base: options.base, today: now });
  let lists = state.lists;
  if (options.command !== "check") {
    const collated = await runCollation(root, { ...options, today: now, osv: options.osv ?? path.join(home, "osv-npm-all.zip"), fetchOsv: fetchOsv, fetchRustsec, runDeny }, state);
    results = [...results, ...collated.results, ...(previousNight ? [previousNight] : [])];
    lists = collated.lists;
  }
  const next = updateState(state, results, now, lists);
  const notify = options.command === "check" ? null : decideNotify(state, results, now);
  if (options.command !== "check" || options.state) {
    fs.mkdirSync(path.dirname(stateFile), { recursive: true });
    fs.writeFileSync(stateFile, `${JSON.stringify(next, null, 2)}\n`);
  }
  console.log(render(results, next, options.command !== "check"));
  if (notify) {
    const summaryFile = options.summary ?? path.join(home, "summary.md");
    if (notify.send) fs.writeFileSync(summaryFile, renderSummary(results, notify, next, now));
    console.log(notify.send ? `notify: yes (${notify.fresh.length} new) -> ${summaryFile}` : "notify: no (nothing new since the last report)");
  }
  if (heartbeat) writeRun({ ...heartbeat, finished_at: new Date().toISOString(), exit: exitCodeOf(results), notify: !!notify?.send, statuses: Object.fromEntries(results.map((r) => [r.check, r.status])) });
  process.exit(exitCodeOf(results));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(error);
    process.exit(70);
  });
}
