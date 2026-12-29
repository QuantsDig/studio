#!/usr/bin/env node
// What a dist carries of the shipped providers (gmo-fx, gmo-coin), written down and checked (docs/spec/runtime.md §1.1).
//
//   node scripts/dist-check.mjs record <dist> --host-build <sha> --connectors-dir <dir>
//                                      [--sources <connector-sources.json>]
//   node scripts/dist-check.mjs check  <dist> [--require gmo-fx,gmo-coin] [--expect gmo-fx@0.6.6,...]
//                                      [--build-id <sha>] [--connectors-commit <sha>] [--hello] [--require-sources]
//                                      [--ledger <file> --kind <kind> --os <os> [--host-tree <sha> [--repo <dir>]] [--artifact ...]...]
//   node scripts/dist-check.mjs entry  <dist> --kind <kind> --os <os> [--host-tree <sha> [--repo <dir>]]
//                                      [--artifact <kind>=<file>]... [--artifact-sha256 <kind>=<name>=<sha256>]...
//
// `record` writes `<dist>/connectors.json` (make-dist.sh --connectors-dir does it): for each connector in the dist,
// its version and protocol (from its declaration), the sha256 of its program and of its declaration, the sha256 of its
// Cargo.lock, and the commit of the connectors' checkout (`none` when `<dir>` is not a git checkout), beside the commit
// of the host that the dist is built from. The file says which connectors, in which version, built from which source, a
// dist carries; the host's commit is the dist's `BUILD_ID`.
//
// `check` looks at a dist (the one make-dist made, or the one the installer placed) and exits 1 on a finding:
//   - a dist made without the connectors (`connectors-not-included.txt`) while some are required, or both marks at once;
//   - a required connector without its program (`qrp-provider-<name>`, `.exe` on Windows), or without its declaration
//     `plugins/<name>/provider.json` (readable, its `name` the directory's name, a `version`, a `protocol`);
//   - with `connectors.json`: a name it lists that the dist does not carry (or the other way), a hash that does not match,
//     a version that is not the declaration's, a host build that is not `BUILD_ID`;
//   - `--expect`: a version or a name that the caller's list (a release's lock) does not say; `--build-id`: a `BUILD_ID`
//     that is not that commit; `--connectors-commit`: a source commit that is not that commit;
//   - `--ledger`: a dist whose (BUILD_ID, kind, OS) is already in the ledger of what was handed out, with other connectors
//     (a name, a version or a source commit that is not the ledger's), or with another source of them (`none`: made without
//     them, `in-tree`: built from the host's own tree, `external`: built from `--connectors-dir`; a dist that says none of
//     the three is stopped, so that no row says `none` by default), or with a connector whose source commit is not known
//     (`none`). `--os` and `--kind` are the caller's words, so what the dist itself shows is held to them: the executable
//     format of `quantsdig` (ELF: linux, PE: windows, Mach-O: macos) must be the `--os`, a dist with `demo/` (made with
//     `--with-demo`, which is for other people) must be kind `handed-out`, and kind `web` carries no connectors. The same
//     connectors under the same commits and versions but another program (`program_sha256`) are not stopped (a build again
//     of the same source need not be the same bytes), and the difference is always printed as a note. The same BUILD_ID is the same build for `update` (it refuses it as "already current", and the desktop app
//     does nothing then), so other connectors under it would never reach a home that has the first ones. A BUILD_ID the
//     ledger does not have, or the same one with the same connectors, passes. `entry` prints the ledger's line for a dist
//     (JSON, one line): what the process that hands a dist out appends once it has.
//   - `--host-tree` (`entry`, and `check --ledger`): the git tree of the host's commit, i.e. what
//     `git rev-parse <BUILD_ID>^{tree}` prints (40 digits). The line then carries `host_tree`; a dist whose BUILD_ID the
//     ledger has with another tree is stopped (the same name for another tree). A row without `host_tree` (a line written
//     before this) is read as it is, and not compared. The value is the caller's word, so it is held to git when git can
//     tell: if `--repo <dir>` (default: the current directory) is a git checkout that has the BUILD_ID's commit and its
//     tree is another one, `entry` prints nothing and `check` stops; if there is no such checkout or commit, a note says
//     that the value was not checked against git (it does not stop: a dist is often looked at where the clone is not).
//   - `--artifact <kind>=<file>` / `--artifact-sha256 <kind>=<name>=<sha256>` (`entry`, and `check --ledger`): the things that are handed out
//     besides the dist (the installer, the image of the Web build: its digest, not a file), each with its sha256, in the
//     line's `artifacts`. Another sha256 under the same BUILD_ID, kind and name is shown (a note) and does not stop: the
//     same sources need not give the same bytes, as for the connectors' programs.
//   - `--ledger` also stops a BUILD_ID that is not a 40-digit commit (a label such as `rehearsal` is for trying a build, not for
//     what is handed out).
//   - `--hello`: a program that, started and sent `hello`, does not answer with its declaration's name and version, or
//     whose protocol is not one the declaration names. Nothing else is sent: no request to any server. A declaration that
//     names secret parameters (gmo-fx with the account part: the key is optional) gets made-up values for them in `hello`
//     (`dist-check`, a key that no server knows), because such a program declares its account features only when it is
//     given a key; the program must not use them for a request at `hello`.
// A dist without `connectors.json` (made from the sources in the tree itself) is checked for the first two only.
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";


const sha256 = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");

/** The program of `name` in `dist` (`.exe` or not: a dist made on the other platform is read as it is), or null. */
function programOf(dist, name) {
  for (const file of [`qrp-provider-${name}`, `qrp-provider-${name}.exe`]) {
    const full = path.join(dist, file);
    if (fs.existsSync(full)) return full;
  }
  return null;
}

function readDeclaration(dist, name, problems) {
  const file = path.join(dist, "plugins", name, "provider.json");
  if (!fs.existsSync(file)) {
    problems.push(`${name}: the declaration plugins/${name}/provider.json is not in the dist`);
    return null;
  }
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (error) {
    problems.push(`${name}: plugins/${name}/provider.json is not JSON (${error.message})`);
    return null;
  }
  if (manifest.name !== name) problems.push(`${name}: plugins/${name}/provider.json names ${JSON.stringify(manifest.name)}`);
  if (typeof manifest.version !== "string" || !manifest.version) problems.push(`${name}: its declaration has no version`);
  if (!manifest.protocol || typeof manifest.protocol.min !== "string" || typeof manifest.protocol.max !== "string") {
    problems.push(`${name}: its declaration has no protocol {min, max}`);
  }
  return { file, manifest };
}

function git(dir, ...args) {
  const r = spawnSync("git", ["-C", dir, ...args], { encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : null;
}

/** The commit of the checkout `dir` is in, and whether it has changes (a directory outside any checkout: commit "none"). */
export function sourceOf(dir) {
  const top = git(dir, "rev-parse", "--show-toplevel");
  if (top === null) return { commit: "none", dirty: false };
  const commit = git(dir, "rev-parse", "HEAD");
  const status = git(dir, "status", "--porcelain", "--", ".");
  return { commit: commit ?? "none", dirty: status !== null && status !== "" };
}

/**
 * `--host-tree` is the caller's word: held to git where git can tell. `ok`, `mismatch` (with `actual`: the tree git has for
 * the commit), `unknown` (with `why`: no checkout at `repo`, or the commit is not in it), or `skipped` (no tree given, or a
 * BUILD_ID that is not a 40-digit commit, which has no tree to ask for).
 */
export function hostTreeCheck(buildId, hostTree, repo) {
  if (hostTree === undefined || !HEX40.test(buildId ?? "")) return { state: "skipped" };
  const dir = repo ?? process.cwd();
  if (git(dir, "rev-parse", "--git-dir") === null) return { state: "unknown", why: `${dir} is not in a git checkout` };
  const actual = git(dir, "rev-parse", "--verify", "--quiet", `${buildId}^{tree}`);
  if (actual === null) return { state: "unknown", why: `the commit ${buildId} is not in the checkout at ${dir}` };
  return actual === hostTree ? { state: "ok" } : { state: "mismatch", actual };
}

/** The names of the connectors a dist carries a declaration of. */
function carried(dist) {
  const dir = path.join(dist, "plugins");
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir).filter((n) => fs.existsSync(path.join(dir, n, "provider.json"))).sort();
}

/** The file name the ledger of where the connectors' sources come from has in a dist (`connectors.json` says its hash). */
export const SOURCES_FILE = "connector-sources.json";

const HEX40 = /^[0-9a-f]{40}$/;
const HEX64 = /^[0-9a-f]{64}$/;

/**
 * What a ledger of sources (`connector-sources.json`) has to be: the repositories the connectors were taken from, so that a dist
 * can be traced to them when the sources are in more than one (the public part in one, the account part in another) and the
 * directory they were put together in has a commit of its own. `{ assembled_in: { kind, commit }, studio_commit?, connectors: [
 * { name, parts: [{ part, repo, commit, tree_sha256 }] }] }`. Returns the problems (none: it is good) and the parsed ledger.
 */
export function readSources(file) {
  const problems = [];
  let ledger = null;
  try {
    // A ledger saved by a Windows editor can start with a byte order mark (U+FEFF); JSON.parse refuses it, so it is skipped.
    ledger = JSON.parse(fs.readFileSync(file, "utf8").replace(/^\uFEFF/, ""));
  } catch (error) {
    return { problems: [`${SOURCES_FILE}: ${error.message}`], ledger: null };
  }
  if (typeof ledger !== "object" || ledger === null || Array.isArray(ledger)) return { problems: [`${SOURCES_FILE} is not an object`], ledger: null };
  if (typeof ledger.assembled_in?.commit !== "string" || ledger.assembled_in.commit === "") problems.push(`${SOURCES_FILE}: assembled_in.commit is missing`);
  if (ledger.studio_commit != null && !HEX40.test(ledger.studio_commit)) problems.push(`${SOURCES_FILE}: studio_commit is not a 40-digit commit`);
  if (!Array.isArray(ledger.connectors) || ledger.connectors.length === 0) {
    problems.push(`${SOURCES_FILE}: connectors is not a list with a connector in it`);
    return { problems, ledger };
  }
  const seen = new Set();
  for (const c of ledger.connectors) {
    const name = c?.name;
    if (typeof name !== "string" || name === "") {
      problems.push(`${SOURCES_FILE}: a connector without a name`);
      continue;
    }
    if (seen.has(name)) problems.push(`${SOURCES_FILE}: ${name} is listed twice`);
    seen.add(name);
    if (!Array.isArray(c.parts) || c.parts.length === 0) problems.push(`${SOURCES_FILE}: ${name} has no part`);
    for (const part of c.parts ?? []) {
      const where = `${SOURCES_FILE}: ${name}/${part?.part ?? "?"}`;
      if (typeof part?.part !== "string" || part.part === "") problems.push(`${where}: no part name`);
      if (typeof part?.repo !== "string" || part.repo === "") problems.push(`${where}: no repository`);
      if (!HEX40.test(part?.commit ?? "")) problems.push(`${where}: commit is not a 40-digit commit`);
      if (!HEX64.test(part?.tree_sha256 ?? "")) problems.push(`${where}: tree_sha256 is not a SHA-256`);
    }
  }
  return { problems, ledger };
}

/**
 * Writes `<dist>/connectors.json`. A connector is built from `<connectorsDir>/provider-<name>` unless `fromTree` (name → the
 * directory it was built in) says it was built from the host's own tree: then its source is the host's commit (`hostBuild`,
 * `origin: "host-tree"`), and `overlay` (name → a directory) adds the checkout laid over it (`overlay`: that directory's commit),
 * as the account part of gmo-fx is laid over the tree's public part.
 */
export function record(dist, { hostBuild, connectorsDir, fromTree = {}, overlay = {}, sources }) {
  const entries = [];
  for (const name of carried(dist)) {
    const problems = [];
    const declaration = readDeclaration(dist, name, problems);
    const program = programOf(dist, name);
    const treeDir = fromTree[name];
    const lock = path.join(treeDir ?? path.join(connectorsDir, `provider-${name}`), "Cargo.lock");
    if (!program) problems.push(`${name}: the program is not in the dist`);
    if (!fs.existsSync(lock)) problems.push(`${name}: ${lock} is not there`);
    if (overlay[name] && !treeDir) problems.push(`${name}: an overlay is laid over the host's tree, and this one is not built from it`);
    if (problems.length) throw new Error(problems.join("; "));
    const entry = {
      name,
      version: declaration.manifest.version,
      protocol: declaration.manifest.protocol,
      program: path.basename(program),
      program_sha256: sha256(program),
      declaration_sha256: sha256(declaration.file),
      cargo_lock_sha256: sha256(lock),
      source: treeDir ? { commit: hostBuild, dirty: false, origin: "host-tree" } : sourceOf(path.join(connectorsDir, `provider-${name}`)),
    };
    if (overlay[name]) entry.overlay = sourceOf(overlay[name]);
    entries.push(entry);
  }
  let sourcesRecord;
  if (sources !== undefined) {
    // The ledger of where the sources come from: a connector that is not built from the host's tree alone has to be in it.
    const { problems, ledger } = readSources(sources);
    // A ledger that could not be read says so once; it is not also reported as missing every connector.
    if (ledger === null) throw new Error(problems.join("; "));
    const listed = new Set((ledger?.connectors ?? []).map((c) => c?.name));
    for (const e of entries) {
      const own = e.source.origin === "host-tree" && !e.overlay;
      if (!own && !listed.has(e.name)) problems.push(`${SOURCES_FILE}: ${e.name} is built from the connectors' sources and is not in it`);
    }
    if (problems.length) throw new Error(problems.join("; "));
    fs.copyFileSync(sources, path.join(dist, SOURCES_FILE));
    sourcesRecord = { file: SOURCES_FILE, sha256: sha256(path.join(dist, SOURCES_FILE)) };
  }
  const text = `${JSON.stringify({ host_build: hostBuild, ...(sourcesRecord ? { sources: sourcesRecord } : {}), connectors: entries }, null, 2)}\n`;
  fs.writeFileSync(path.join(dist, "connectors.json"), text);
  return entries;
}

/** The format of an executable by its first bytes: "linux" (ELF), "windows" (PE), "macos" (Mach-O), or null. */
export function executableOs(file) {
  let head;
  try {
    const fd = fs.openSync(file, "r");
    head = Buffer.alloc(4);
    const n = fs.readSync(fd, head, 0, 4, 0);
    fs.closeSync(fd);
    if (n < 4) return null;
  } catch {
    return null;
  }
  if (head[0] === 0x7f && head[1] === 0x45 && head[2] === 0x4c && head[3] === 0x46) return "linux";
  if (head[0] === 0x4d && head[1] === 0x5a) return "windows";
  const word = head.readUInt32BE(0);
  if ([0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe, 0xcafebabe].includes(word)) return "macos";
  return null;
}

/** The program of the host in a dist (`quantsdig`, `.exe` on Windows), or null. */
const hostProgram = (dist) => ["quantsdig", "quantsdig.exe", "qrp", "qrp.exe"].map((n) => path.join(dist, n)).find((f) => fs.existsSync(f)) ?? null;

/** What makes the source of one recorded connector: its commit, `host-tree` (built from the host's own tree), `host-tree+<commit>` (with a checkout laid over it). */
function sourceCommitOf(c) {
  if (c.source?.origin !== "host-tree") return c.source?.commit ?? "none";
  return c.overlay ? `host-tree+${c.overlay.commit ?? "none"}` : "host-tree";
}

/**
 * The ledger's line of a dist: what makes one build of the connectors, under the BUILD_ID of the host.
 * `connectors_source` says where they come from: `none` (the mark `connectors-not-included.txt`), `in-tree` (declarations
 * and no `connectors.json`: built from the host's own tree, so the host's commit is their commit), `external` (a
 * `connectors.json`), or `unknown` (none of these, or marks that contradict each other).
 */
export function ledgerEntry(dist, { kind, os, hostTree, artifacts }) {
  const buildIdFile = path.join(dist, "BUILD_ID");
  const buildId = fs.existsSync(buildIdFile) ? fs.readFileSync(buildIdFile, "utf8").trim() : null;
  const recordFile = path.join(dist, "connectors.json");
  const declared = carried(dist);
  const without = fs.existsSync(path.join(dist, "connectors-not-included.txt"));
  let connectorsSource = "unknown";
  let connectors = [];
  if (without && declared.length === 0 && !fs.existsSync(recordFile)) connectorsSource = "none";
  else if (!without && fs.existsSync(recordFile)) {
    connectorsSource = "external";
    const recorded = JSON.parse(fs.readFileSync(recordFile, "utf8"));
    connectors = (recorded.connectors ?? []).map((c) => ({
      name: c.name,
      version: c.version,
      source_commit: sourceCommitOf(c),
      program_sha256: c.program_sha256,
    }));
  } else if (!without && declared.length > 0) {
    connectorsSource = "in-tree";
    connectors = declared.map((name) => {
      const manifest = JSON.parse(fs.readFileSync(path.join(dist, "plugins", name, "provider.json"), "utf8"));
      const program = programOf(dist, name);
      return { name, version: manifest.version, source_commit: "in-tree", program_sha256: program ? sha256(program) : undefined };
    });
  }
  connectors.sort((a, b) => a.name.localeCompare(b.name));
  const entry = { build_id: buildId, kind, os, connectors_source: connectorsSource, connectors };
  // Both are only in the line when given: a line written without them stays as it was.
  if (hostTree !== undefined) {
    if (!HEX40.test(hostTree)) throw new Error(`--host-tree ${hostTree} is not a 40-digit git tree`);
    entry.host_tree = hostTree;
  }
  if (artifacts?.length) {
    for (const a of artifacts) {
      if (typeof a?.kind !== "string" || a.kind === "" || typeof a?.name !== "string" || a.name === "" || !HEX64.test(a?.sha256 ?? "")) {
        throw new Error(`an artifact is {kind, name, sha256 (64 digits)}: ${JSON.stringify(a)}`);
      }
    }
    entry.artifacts = artifacts.map(({ kind: k, name, sha256: h }) => ({ kind: k, name, sha256: h })).sort((a, b) => a.kind.localeCompare(b.kind) || a.name.localeCompare(b.name));
  }
  return entry;
}

const describe = (entry) =>
  `${entry.connectors_source ?? "unknown"}: ${(entry.connectors ?? []).map((c) => `${c.name}@${c.version}(${c.source_commit})`).join(", ") || "no connectors"}`;

/**
 * What the ledger says against this dist (empty: it may be handed out as it is). `notes` (an array) gets what is to be
 * shown and does not stop: the same sources with another program.
 */
export function checkLedger(dist, ledgerFile, { kind, os, hostTree, artifacts, repo }, notes = []) {
  const problems = [];
  let ledger;
  try {
    ledger = JSON.parse(fs.readFileSync(ledgerFile, "utf8"));
  } catch (error) {
    return [`the ledger ${ledgerFile} cannot be read (${error.message})`];
  }
  let entry;
  try {
    entry = ledgerEntry(dist, { kind, os, hostTree, artifacts });
  } catch (error) {
    return [error.message];
  }
  if (!entry.build_id) return ["the dist has no BUILD_ID"];
  const held = hostTreeCheck(entry.build_id, hostTree, repo);
  if (held.state === "mismatch") problems.push(`--host-tree is ${hostTree}, and git has the tree ${held.actual} for the commit ${entry.build_id} (the value to give is \`git rev-parse ${entry.build_id}^{tree}\`)`);
  else if (held.state === "unknown") notes.push(`--host-tree was not checked against git: ${held.why}`);
  // What is handed out is told apart by its BUILD_ID: a label (`rehearsal`, `unknown`) is for trying a build.
  if (!HEX40.test(entry.build_id)) problems.push(`BUILD_ID ${JSON.stringify(entry.build_id)} is not a 40-digit commit: a dist that is handed out says which commit it is`);
  if (entry.connectors_source === "unknown") {
    problems.push("the dist says neither that it carries the connectors (connectors.json, or their declarations) nor that it does not (connectors-not-included.txt), or says both: what it carries is not known");
  }
  // What the dist shows, against what the caller says.
  const program = hostProgram(dist);
  const format = program ? executableOs(program) : null;
  if (format === null) notes.push(`${program ? path.basename(program) : "quantsdig"}: the executable format is not one of ELF, PE, Mach-O: --os ${os} was not checked against it`);
  else if (format !== os) problems.push(`--os is ${os}, and ${path.basename(program)} in the dist is a ${format} executable`);
  if (fs.existsSync(path.join(dist, "demo")) && kind !== "handed-out") problems.push(`the dist has demo/ (made with --with-demo, which is for other people): its kind is handed-out, not ${kind}`);
  if (kind === "web" && entry.connectors_source !== "none") problems.push("kind web carries no connectors, and this dist does");
  for (const c of entry.connectors) {
    if (c.source_commit === "none") problems.push(`${c.name}: the commit its source was built from is not known, so it cannot be told from another build`);
  }
  for (const past of ledger.releases ?? []) {
    if (past.build_id !== entry.build_id || past.kind !== entry.kind || past.os !== entry.os) continue;
    // The tree of the host: the same BUILD_ID from another tree is another build under one name. A row without host_tree is not compared.
    if (past.host_tree !== undefined) {
      if (entry.host_tree === undefined) notes.push(`BUILD_ID ${entry.build_id} (${kind}, ${os}) is in the ledger with the tree ${past.host_tree.slice(0, 12)}; --host-tree was not given, so the tree was not compared`);
      else if (past.host_tree !== entry.host_tree) {
        problems.push(
          `BUILD_ID ${entry.build_id} (${kind}, ${os}) was handed out from the tree ${past.host_tree}; this dist is from the tree ${entry.host_tree}. ` +
            "The same BUILD_ID is the same build for `update`: make the dist from the commit the BUILD_ID names, or give it the BUILD_ID of the commit it is made from.",
        );
      }
    }
    for (const a of entry.artifacts ?? []) {
      const was = (past.artifacts ?? []).find((b) => b.kind === a.kind && b.name === a.name);
      if (was?.sha256 && was.sha256 !== a.sha256) {
        notes.push(`${a.kind} ${a.name} was handed out under BUILD_ID ${entry.build_id} (${kind}, ${os}) with the sha256 ${was.sha256.slice(0, 12)}; this one is ${a.sha256.slice(0, 12)}. The same sources need not give the same bytes, so this does not stop: is it the same build again?`);
      }
    }
    const before = { ...past, connectors: [...(past.connectors ?? [])].sort((a, b) => a.name.localeCompare(b.name)) };
    if (describe(before) !== describe(entry)) {
      problems.push(
        `BUILD_ID ${entry.build_id} (${kind}, ${os}) was handed out with connectors ${describe(before)}; this dist has ${describe(entry)}. ` +
          "An update to the same BUILD_ID is refused as already current, so a home that has the first would keep it: raise the connector's version in its Cargo.toml and its declaration, commit that to the host's tree, and make the dist again (a new BUILD_ID)",
      );
      continue;
    }
    for (const c of entry.connectors) {
      const was = before.connectors.find((b) => b.name === c.name);
      if (was?.program_sha256 && c.program_sha256 && was.program_sha256 !== c.program_sha256) {
        notes.push(
          `${c.name}@${c.version} (${c.source_commit}) was handed out under BUILD_ID ${entry.build_id} (${kind}, ${os}) with the program ${was.program_sha256.slice(0, 12)}; this dist has ${c.program_sha256.slice(0, 12)}. ` +
            "The same sources need not give the same bytes, so this does not stop; but a home that has the first keeps it (update says already current): is it the same build again?",
        );
      }
    }
  }
  return problems;
}

/** Starts the program, sends `hello` and `spec`, and returns what it answers to them (an error text when it does not). */
function hello(program, protocol, secretNames = []) {
  const params = { protocol, client: { name: "dist-check", version: "dist-check" }, stage: 1 };
  if (secretNames.length) params.secrets = Object.fromEntries(secretNames.map((n) => [n, "dist-check"]));
  const input = [
    { id: 1, method: "hello", params },
    { id: 2, method: "spec", params: {} },
    { id: 3, method: "shutdown", params: {} },
  ]
    .map((m) => `${JSON.stringify(m)}\n`)
    .join("");
  const r = spawnSync(program, [], { input, encoding: "utf8", timeout: 20000 });
  if (r.error) return { error: r.error.message };
  const lines = (r.stdout ?? "").split("\n").filter((line) => line.trim());
  if (!lines.length) return { error: `no answer (exit ${r.status})` };
  const parsed = lines.map((line) => {
    try {
      return JSON.parse(line);
    } catch {
      return null;
    }
  });
  if (!parsed[0]) return { error: "the first line it wrote is not JSON" };
  return { reply: parsed[0], spec: parsed.find((v) => v?.id === 2)?.result };
}

const cmp = (a, b) => {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number));
  return x[0] - y[0] || x[1] - y[1];
};

export function check(dist, options = {}) {
  const problems = [];
  const require = options.require ?? [];
  if (!fs.existsSync(dist)) return [`${dist} is not a directory`];
  const without = fs.existsSync(path.join(dist, "connectors-not-included.txt"));
  const names = carried(dist);
  if (without && names.length) problems.push("the dist has connectors-not-included.txt and also carries a connector declaration");
  if (without && require.length) problems.push(`the dist was made without the connectors (connectors-not-included.txt); ${require.join(", ")} are required`);
  const decls = new Map();
  for (const name of require) {
    if (without) break;
    if (!programOf(dist, name)) problems.push(`${name}: the program qrp-provider-${name} is not in the dist`);
    else if (fs.statSync(programOf(dist, name)).size === 0) problems.push(`${name}: the program is empty`);
    const d = readDeclaration(dist, name, problems);
    if (d) decls.set(name, d);
  }
  const buildIdFile = path.join(dist, "BUILD_ID");
  const buildId = fs.existsSync(buildIdFile) ? fs.readFileSync(buildIdFile, "utf8").trim() : null;
  if (options.buildId !== undefined && buildId !== options.buildId) problems.push(`BUILD_ID is ${buildId ?? "missing"}, not ${options.buildId}`);

  const recordFile = path.join(dist, "connectors.json");
  if (fs.existsSync(recordFile)) {
    let recorded;
    try {
      recorded = JSON.parse(fs.readFileSync(recordFile, "utf8"));
    } catch (error) {
      problems.push(`connectors.json is not JSON (${error.message})`);
      recorded = null;
    }
    if (recorded) {
      const listed = (recorded.connectors ?? []).map((c) => c.name).sort();
      if (listed.join(",") !== names.join(",")) problems.push(`connectors.json lists ${listed.join(", ") || "none"}; the dist carries ${names.join(", ") || "none"}`);
      if (buildId !== null && recorded.host_build !== buildId) problems.push(`connectors.json says the host build is ${recorded.host_build}; BUILD_ID is ${buildId}`);
      if (recorded.sources !== undefined) {
        const file = path.join(dist, SOURCES_FILE);
        if (recorded.sources?.file !== SOURCES_FILE) problems.push(`connectors.json names ${recorded.sources?.file} as the ledger of sources; it is ${SOURCES_FILE}`);
        else if (!fs.existsSync(file)) problems.push(`connectors.json records the ledger of sources and ${SOURCES_FILE} is not in the dist`);
        else if (sha256(file) !== recorded.sources.sha256) problems.push(`${SOURCES_FILE} is not the one recorded (sha256)`);
        else {
          const read = readSources(file);
          problems.push(...read.problems);
          const listedInLedger = new Set((read.ledger?.connectors ?? []).map((c) => c?.name));
          for (const c of recorded.connectors ?? []) {
            const own = c.source?.origin === "host-tree" && !c.overlay;
            if (read.ledger !== null && !own && !listedInLedger.has(c.name)) problems.push(`${c.name}: is not in ${SOURCES_FILE}`);
          }
        }
      } else if (fs.existsSync(path.join(dist, SOURCES_FILE))) {
        problems.push(`${SOURCES_FILE} is in the dist and connectors.json does not record it`);
      } else if (options.requireSources) {
        problems.push("connectors.json does not record where the sources of the connectors come from (the ledger of sources)");
      }
      for (const c of recorded.connectors ?? []) {
        const program = programOf(dist, c.name);
        const declFile = path.join(dist, "plugins", c.name, "provider.json");
        if (program && c.program_sha256 !== sha256(program)) problems.push(`${c.name}: the program is not the one recorded (sha256)`);
        if (fs.existsSync(declFile)) {
          if (c.declaration_sha256 !== sha256(declFile)) problems.push(`${c.name}: the declaration is not the one recorded (sha256)`);
          try {
            const version = JSON.parse(fs.readFileSync(declFile, "utf8")).version;
            if (c.version !== version) problems.push(`${c.name}: connectors.json says ${c.version}; the declaration says ${version}`);
          } catch {
            /* readDeclaration reports it for the required ones */
          }
        }
        // A connector built from the host's own tree is the host's commit (BUILD_ID); the commit asked for is the one of the
        // connectors' checkout: the connector's own, or the one laid over the host's tree.
        const fromHost = c.source?.origin === "host-tree";
        const connectorsCheckout = fromHost ? c.overlay : c.source;
        if (options.connectorsCommit !== undefined && (!fromHost || c.overlay) && connectorsCheckout?.commit !== options.connectorsCommit) {
          problems.push(`${c.name}: built from ${connectorsCheckout?.commit}, not ${options.connectorsCommit}`);
        }
        if (c.source?.dirty || c.overlay?.dirty) problems.push(`${c.name}: built from a checkout with changes`);
      }
    }
  } else if (options.connectorsCommit !== undefined && names.length) {
    problems.push("connectors.json is missing: the commit the connectors were built from is not known");
  }
  for (const [name, version] of options.expect ?? []) {
    const d = decls.get(name) ?? (names.includes(name) ? readDeclaration(dist, name, []) : null);
    if (!d) problems.push(`${name}@${version} is expected and the dist does not carry it`);
    else if (d.manifest.version !== version) problems.push(`${name}: the dist carries ${d.manifest.version}, ${version} is expected`);
  }
  if (options.expect) {
    const expected = new Set(options.expect.map(([n]) => n));
    for (const name of names) if (!expected.has(name)) problems.push(`${name}: the dist carries it and it is not in the expected list`);
  }
  if (options.hello) {
    for (const [name, d] of decls) {
      const program = programOf(dist, name);
      if (!program) continue;
      const secretNames = (d.manifest.params ?? []).filter((p) => p.kind === "secret").map((p) => p.name);
      const answer = hello(program, d.manifest.protocol, secretNames);
      if (answer.error) {
        problems.push(`${name}: hello: ${answer.error}`);
        continue;
      }
      const provider = answer.reply?.result?.provider;
      const protocol = answer.reply?.result?.protocol;
      if (!provider) problems.push(`${name}: hello was answered with ${JSON.stringify(answer.reply?.error ?? answer.reply)}`);
      else {
        if (provider.name !== name) problems.push(`${name}: the program says it is ${provider.name}`);
        if (provider.version !== d.manifest.version) problems.push(`${name}: the program is ${provider.version}, its declaration says ${d.manifest.version}`);
        if (typeof protocol !== "string" || cmp(protocol, d.manifest.protocol.min) < 0 || cmp(protocol, d.manifest.protocol.max) > 0) {
          problems.push(`${name}: the program speaks ${protocol}, outside its declaration's ${d.manifest.protocol.min}–${d.manifest.protocol.max}`);
        }
        // gmo-fx is two builds (the public part, and the one with the account part). The program and the declaration have to be
        // the same one: a declaration that has the key parameters (optional ones: the market needs no key) is the one with the
        // account part, and only that program declares the account features once it is given a key (`hello` above gave it one).
        // Otherwise the dist would hand out accounts without a way to ask for the key, or the reverse.
        if (name === "gmo-fx" && answer.spec) {
          const keyed = (d.manifest.params ?? []).some((p) => p.kind === "secret");
          const withAccount = Boolean(answer.spec.features && "accounts.list" in answer.spec.features);
          if (keyed !== withAccount) {
            problems.push(
              `${name}: the program ${withAccount ? "has" : "does not have"} the account part but its declaration ${keyed ? "asks for" : "does not ask for"} the key: they are not the same build`,
            );
          }
        }
      }
    }
  }
  return problems;
}

/** Flags that may be given more than once (`name=dir`): their values are collected in a list. */
const REPEATED = new Set(["--from-tree", "--overlay", "--artifact", "--artifact-sha256"]);

function flags(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--hello") out.hello = true;
    else if (a === "--require-sources") out.requireSources = true;
    else if (a.startsWith("--")) {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`);
      const value = argv[++i];
      if (REPEATED.has(a)) (out[a.slice(2)] ??= []).push(value);
      else out[a.slice(2)] = value;
    } else out._.push(a);
  }
  return out;
}

/** `--artifact <kind>=<file>` (the sha256 of the file, named by its file name) and `--artifact-sha256 <kind>=<name>=<sha256>`. */
function artifactsOf(f) {
  const out = [];
  for (const v of f.artifact ?? []) {
    const at = v.indexOf("=");
    if (at < 1 || at === v.length - 1) throw new Error(`--artifact ${v}: this is kind=file`);
    const file = path.resolve(v.slice(at + 1));
    if (!fs.existsSync(file) || !fs.statSync(file).isFile()) throw new Error(`--artifact ${v}: ${file} is not a file`);
    out.push({ kind: v.slice(0, at), name: path.basename(file), sha256: sha256(file) });
  }
  for (const v of f["artifact-sha256"] ?? []) {
    const m = /^([^=]+)=([^=]+)=(?:sha256:)?([0-9a-f]{64})$/.exec(v);
    if (!m) throw new Error(`--artifact-sha256 ${v}: this is kind=name=<64 hex digits>`);
    out.push({ kind: m[1], name: m[2], sha256: m[3] });
  }
  return out;
}

function main(argv) {
  const [command, ...rest] = argv;
  let f;
  try {
    f = flags(rest);
  } catch (error) {
    console.error(`dist-check: ${error.message}`);
    return 2;
  }
  const dist = f._[0];
  if (!["record", "check", "entry"].includes(command) || !dist) {
    console.error("usage: dist-check.mjs record <dist> --host-build <sha> --connectors-dir <dir> [--from-tree name=dir]... [--overlay name=dir]... [--sources file] | check <dist> [--require a,b] [--expect a@v,b@v] [--build-id sha] [--connectors-commit sha] [--hello] [--require-sources] [--ledger file --kind k --os o] | entry <dist> --kind k --os o [--host-tree sha [--repo dir]]");
    return 2;
  }
  if (command === "entry") {
    if (!f.kind || !f.os) {
      console.error("dist-check: entry needs --kind and --os");
      return 2;
    }
    try {
      const line = ledgerEntry(path.resolve(dist), { kind: f.kind, os: f.os, hostTree: f["host-tree"], artifacts: artifactsOf(f) });
      const held = hostTreeCheck(line.build_id, f["host-tree"], f.repo);
      if (held.state === "mismatch") {
        console.error(`dist-check: --host-tree is ${f["host-tree"]}, and git has the tree ${held.actual} for the commit ${line.build_id} (the value to give is \`git rev-parse ${line.build_id}^{tree}\`)`);
        return 2;
      }
      if (held.state === "unknown") console.error(`dist-check: note: --host-tree was not checked against git: ${held.why}`);
      console.log(JSON.stringify(line));
    } catch (error) {
      console.error(`dist-check: ${error.message}`);
      return 2;
    }
    return 0;
  }
  if (command === "record") {
    if (!f["host-build"] || !f["connectors-dir"]) {
      console.error("dist-check: record needs --host-build and --connectors-dir");
      return 2;
    }
    try {
      const pairs = (list) => Object.fromEntries((list ?? []).map((p) => {
        const at = p.indexOf("=");
        if (at < 1 || at === p.length - 1) throw new Error(`${p}: this is name=directory`);
        return [p.slice(0, at), path.resolve(p.slice(at + 1))];
      }));
      const entries = record(path.resolve(dist), {
        hostBuild: f["host-build"],
        connectorsDir: path.resolve(f["connectors-dir"]),
        fromTree: pairs(f["from-tree"]),
        overlay: pairs(f.overlay),
        sources: f.sources === undefined ? undefined : path.resolve(f.sources),
      });
      console.error(`dist-check: connectors.json (${entries.map((e) => `${e.name} ${e.version}`).join(", ")})`);
      return 0;
    } catch (error) {
      console.error(`dist-check: ${error.message}`);
      return 1;
    }
  }
  const list = (text) => (text ? text.split(",").map((s) => s.trim()).filter(Boolean) : []);
  const options = {
    require: list(f.require),
    expect: f.expect ? list(f.expect).map((s) => s.split("@")) : undefined,
    buildId: f["build-id"],
    connectorsCommit: f["connectors-commit"],
    hello: f.hello === true,
    requireSources: f.requireSources === true,
  };
  if (options.expect?.some((p) => p.length !== 2 || !p[1])) {
    console.error("dist-check: --expect is name@version,name@version");
    return 2;
  }
  const problems = check(path.resolve(dist), options);
  if (f.ledger !== undefined) {
    if (!f.kind || !f.os) {
      console.error("dist-check: --ledger needs --kind and --os");
      return 2;
    }
    const notes = [];
    let artifacts;
    try {
      artifacts = artifactsOf(f);
    } catch (error) {
      console.error(`dist-check: ${error.message}`);
      return 2;
    }
    problems.push(...checkLedger(path.resolve(dist), path.resolve(f.ledger), { kind: f.kind, os: f.os, hostTree: f["host-tree"], artifacts, repo: f.repo }, notes));
    for (const n of notes) console.error(`dist-check: note: ${n}`);
  }
  for (const p of problems) console.error(`dist-check: ${p}`);
  if (problems.length) return 1;
  console.error(`dist-check: ok (${carried(path.resolve(dist)).join(", ") || "no connectors"}${fs.existsSync(path.join(dist, "connectors.json")) ? ", connectors.json" : ""})`);
  return 0;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) process.exit(main(process.argv.slice(2)));
