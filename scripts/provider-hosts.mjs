#!/usr/bin/env node
// The hosts a bundled provider talks to, and the hosts the program itself talks to, are in the data-handling
// document (docs/legal/privacy.md).
//
//   node scripts/provider-hosts.mjs check [ROOT] [--connectors-dir DIR]
//
// `--connectors-dir DIR` reads the sources of the providers from DIR/provider-<name>/src (the sources of a dist made with
// `make-dist.sh --connectors-dir`); the declarations are always the ones in ROOT/examples.
//
// The providers a dist carries are the `examples/provider-*` directories scripts/make-dist.sh copies. For each,
// the hosts are its declaration's `hosts` and the hosts of the addresses (`https://`, `wss://`) written in its
// source (not the tests, not this machine's own address, not `.test` and example.com, which the tests use).
// A host the document's text does not carry is a gap: the table of destinations says where the program talks
// to, and a person compares it with a network monitor (privacy.md §8). Twice that table was behind the program
// (12-16 the direction of a sentence; 12-23 api.coin.z.com of gmo-coin, 旧PR 1653). Exits 1 on a gap.
//
// The program's own hosts are the addresses written as a top-level `const NAME: &str = "https://host/..."` of
// `crates/*/src/*.rs` (the way fetch.rs, fx_swaps.rs, notify.rs, bench_send.rs ... name where they go; 12-26
// `quantsdig fetch-fx-swaps` to coin.z.com was not in the table). Addresses in a comment, a test or a string
// in a function are not read. A host that is only named, never called, is listed in REFERENCE_ONLY with why.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

/** The providers make-dist.sh bundles (`name="$root/examples/provider-<name>"`). */
export function bundledProviders(root = defaultRoot) {
  const text = fs.readFileSync(path.join(root, "scripts/make-dist.sh"), "utf8");
  return [...text.matchAll(/^\w+="\$root\/examples\/provider-([a-z0-9-]+)"\s*$/gm)].map((m) => m[1]);
}

/**
 * The names make-dist copies a declaration of into `plugins/<name>/` (`$out/plugins/<name>` in make-dist.sh,
 * `plugins\<name>` in make-dist.ps1). They are read apart from the lines above, so that a make-dist whose lines
 * changed their shape cannot make the check pass with fewer providers (`bundledProviders` would be a part of this list).
 */
export function pluginNames(root = defaultRoot, file = "scripts/make-dist.sh") {
  const full = path.join(root, file);
  if (!fs.existsSync(full)) return null;
  const text = fs.readFileSync(full, "utf8");
  const pattern = file.endsWith(".ps1") ? /plugins\\([a-z0-9-]+)/g : /\$out\/plugins\/([a-z0-9-]+)/g;
  return [...new Set([...text.matchAll(pattern)].map((m) => m[1]))];
}

const ADDRESS = /\b(?:https?|wss?):\/\/([A-Za-z0-9.-]+)/g;
const NOT_A_DESTINATION = (host) => host === "localhost" || /^127\./.test(host) || host.endsWith(".test") || host === "example.com";

/** The hosts of a provider: [{host, from}] (from: where it is written). */
export function hostsOf(name, root = defaultRoot, connectorsDir = null) {
  const dir = path.join(root, "examples", `provider-${name}`);
  const sourceDir = connectorsDir ? path.join(connectorsDir, `provider-${name}`) : dir;
  const found = new Map();
  const add = (host, from) => {
    if (host && !NOT_A_DESTINATION(host.toLowerCase()) && !found.has(host.toLowerCase())) found.set(host.toLowerCase(), from);
  };
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, "provider.json"), "utf8"));
  for (const h of manifest.hosts ?? []) add(h, `examples/provider-${name}/provider.json`);
  const src = path.join(sourceDir, "src");
  for (const file of fs.readdirSync(src).sort()) {
    if (!file.endsWith(".rs") || file === "tests.rs") continue;
    const text = fs.readFileSync(path.join(src, file), "utf8");
    for (const m of text.matchAll(ADDRESS)) add(m[1], connectorsDir ? `provider-${name}/src/${file} (connectors-dir)` : `examples/provider-${name}/src/${file}`);
  }
  return [...found].map(([host, from]) => ({ host, from }));
}

/** Written in the program as an address that it does not call (a source it shows), so the table has no row for it. */
export const REFERENCE_ONLY = new Map([
  ["jpx-jquants.com", "crates/qrp-cli/src/data_check.rs PLAN_TABLE_SOURCE: the page the plan table was read from, shown as `source`, never fetched"],
]);

const TOP_LEVEL_CONST = /^(?:pub(?:\([a-z]+\))?\s+)?const\s+\w+\s*:\s*&(?:'static\s+)?str\s*=\s*"((?:https?|wss?):\/\/([A-Za-z0-9.-]+))/gm;

/** The hosts the program itself talks to: [{host, from}] (from: where it is written). */
export function programHosts(root = defaultRoot) {
  const found = new Map();
  const crates = path.join(root, "crates");
  if (!fs.existsSync(crates)) return [];
  for (const crate of fs.readdirSync(crates).sort()) {
    const src = path.join(crates, crate, "src");
    if (!fs.existsSync(src)) continue;
    for (const file of fs.readdirSync(src).sort()) {
      if (!file.endsWith(".rs") || file === "tests.rs") continue;
      const text = fs.readFileSync(path.join(src, file), "utf8");
      for (const m of text.matchAll(TOP_LEVEL_CONST)) {
        const host = m[2].toLowerCase();
        if (!NOT_A_DESTINATION(host) && !REFERENCE_ONLY.has(host) && !found.has(host)) found.set(host, `crates/${crate}/src/${file}`);
      }
    }
  }
  return [...found].map(([host, from]) => ({ host, from }));
}

/** Whether the text has the host as a name of its own (`api.coin.z.com` is not in `forex-api.coin.z.com`). */
export function carries(text, host) {
  const escaped = host.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`(?<![A-Za-z0-9.-])${escaped}(?!\\.?[A-Za-z0-9-])`).test(text);
}

/** The gaps: a host of a bundled provider or of the program that the privacy text does not carry (or no bundled provider found). */
export function checkHosts(root = defaultRoot, connectorsDir = null) {
  const problems = [];
  const names = bundledProviders(root);
  if (names.length === 0) problems.push("scripts/make-dist.sh から同梱のプロバイダーが読めません");
  // The two readings of make-dist (the variable lines, the `plugins/<name>` lines) and the .ps1 name the same providers.
  for (const file of ["scripts/make-dist.sh", "scripts/make-dist.ps1"]) {
    const plugins = pluginNames(root, file);
    if (plugins === null) continue;
    if ([...plugins].sort().join(",") !== [...names].sort().join(",")) {
      problems.push(`${file} の plugins/ の行(${plugins.join(", ") || "なし"})と、同梱として読めたプロバイダー(${names.join(", ") || "なし"})が違います。make-dist の行の形が変わって、検査が一部を拾えなくなっていないか見てください`);
    }
  }
  const privacy = fs.readFileSync(path.join(root, "docs/legal/privacy.md"), "utf8").toLowerCase();
  for (const name of names) {
    for (const { host, from } of hostsOf(name, root, connectorsDir)) {
      if (!carries(privacy, host)) problems.push(`同梱の ${name} が通信する ${host}(${from})が docs/legal/privacy.md に書かれていません`);
    }
  }
  for (const { host, from } of programHosts(root)) {
    if (!carries(privacy, host)) problems.push(`本体が通信する ${host}(${from})が docs/legal/privacy.md に書かれていません`);
  }
  return problems;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const dirAt = args.indexOf("--connectors-dir");
  const connectorsDir = dirAt >= 0 && args[dirAt + 1] ? path.resolve(args[dirAt + 1]) : null;
  if (dirAt >= 0) args.splice(dirAt, 2);
  const [cmd, root] = args;
  if (cmd !== "check" || (dirAt >= 0 && !connectorsDir)) {
    console.error("usage: node scripts/provider-hosts.mjs check [ROOT] [--connectors-dir DIR]");
    process.exit(2);
  }
  const problems = checkHosts(root ? path.resolve(root) : defaultRoot, connectorsDir);
  for (const p of problems) console.error(`provider-hosts: ${p}`);
  if (problems.length) process.exit(1);
  console.error(`provider-hosts: ok (${bundledProviders(root ? path.resolve(root) : defaultRoot).join(", ")})`);
}
