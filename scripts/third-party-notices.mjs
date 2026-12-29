#!/usr/bin/env node
// The notices of the third-party software a dist carries (docs/spec/runtime.md §1.1): every
// crate linked into the binaries and every package bundled into the screen, with its licence
// and the licence texts found in its own source.
//
//   node scripts/third-party-notices.mjs --out FILE [--desktop] [--without-connectors | --connectors-dir DIR [--connector-source name=dir]...]
//
// --without-connectors leaves out the two bundled providers (a dist made without them, scripts/make-dist.sh).
// --connectors-dir DIR reads their crates from DIR/provider-gmo-fx and DIR/provider-gmo-coin (the sources of a dist made with
// `make-dist.sh --connectors-dir`) instead of examples/.
//
// The crates are those `cargo metadata --locked` resolves as normal dependencies (not dev, not
// build) of the command (`qrp-cli`), of the bundled providers (examples/provider-gmo-fx and provider-gmo-coin) and,
// with --desktop, of the desktop app (desktop/src-tauri), for every platform. The packages of
// the screen are the non-dev packages of frontend/package-lock.json, read from
// frontend/node_modules (so `npm ci` comes first, as in make-dist). The licence texts are the
// files a crate or a package ships (LICENSE*, COPYING*, NOTICE*, UNLICENSE*); the same text is
// written once, with the names of all that carry it.
//
// Exits 1 when a component has neither a licence expression nor a licence file.
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

const TEXT_FILE = /^(licen[sc]e|copying|notice|unlicense|copyright)/i;

/** The ids of the packages `metadata` links into `root` (a package name; the manifest's own root when null). */
export function linked(metadata, root) {
  const start = root
    ? metadata.packages.find((p) => p.name === root && p.source === null)?.id
    : metadata.resolve.root;
  if (!start) throw new Error(`no package ${root ?? "(root)"} in the metadata`);
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set([start]);
  const queue = [start];
  while (queue.length) {
    for (const dep of nodes.get(queue.pop()).deps) {
      // A dependency of several kinds is linked when one of them is the normal kind.
      if (!dep.dep_kinds.some((k) => k.kind === null) || seen.has(dep.pkg)) continue;
      seen.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }
  return seen;
}

/** The licence texts in a directory: `[{file, text}]`, in the order of the names. */
export function textsIn(dir, also) {
  let names = [];
  try {
    names = fs.readdirSync(dir).filter((name) => TEXT_FILE.test(name));
  } catch {
    return [];
  }
  if (also && !names.includes(also)) names.push(also);
  return names
    .sort()
    .map((file) => path.join(dir, file))
    .filter((full) => fs.existsSync(full) && fs.statSync(full).isFile())
    .map((full) => ({ file: path.basename(full), text: fs.readFileSync(full, "utf8") }));
}

function crates(root, manifest, name) {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--manifest-path", manifest], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 1 << 28,
    }),
  );
  const ids = linked(metadata, name);
  return metadata.packages
    .filter((p) => ids.has(p.id) && p.source !== null)
    .map((p) => ({
      kind: "crate",
      name: p.name,
      version: p.version,
      license: p.license ?? null,
      where: p.repository ?? `https://crates.io/crates/${p.name}`,
      source: `https://crates.io/crates/${p.name}/${p.version}`,
      texts: textsIn(path.dirname(p.manifest_path), p.license_file),
    }));
}

function packages(root) {
  const lock = JSON.parse(fs.readFileSync(path.join(root, "frontend/package-lock.json"), "utf8"));
  return Object.entries(lock.packages)
    .filter(([key, p]) => key.startsWith("node_modules/") && !p.dev)
    .map(([key, p]) => {
      const dir = path.join(root, "frontend", key);
      const own = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8"));
      const name = key.slice(key.lastIndexOf("node_modules/") + "node_modules/".length);
      const repository = typeof own.repository === "string" ? own.repository : own.repository?.url;
      return {
        kind: "npm",
        name,
        version: p.version,
        license: p.license ?? own.license ?? null,
        where: repository ?? `https://www.npmjs.com/package/${name}`,
        source: `https://www.npmjs.com/package/${name}/v/${p.version}`,
        texts: textsIn(dir),
      };
    });
}

/** The notices as text. `components`: `[{kind, name, version, license, where, source, texts}]`. */
export function render(components) {
  const unique = new Map();
  for (const c of components) unique.set(`${c.kind}:${c.name}@${c.version}`, c);
  const all = [...unique.values()].sort(
    (a, b) => a.name.localeCompare(b.name, "en") || a.version.localeCompare(b.version, "en"),
  );
  const label = (c) => `${c.name} ${c.version}${c.kind === "npm" ? " (npm)" : ""}`;
  const lines = [
    "Quants Dig Studio — third-party notices",
    "",
    "この配布物には、次の第三者のソフトウェアが含まれています。それぞれのライセンスと、",
    "各ソフトウェアが同梱しているライセンスの本文を、この下に載せます。",
    "This distribution contains the third-party software listed below, each under its own",
    "licence. The licence texts shipped with each of them follow the list.",
    "",
    "The Rust standard library (MIT OR Apache-2.0, https://www.rust-lang.org) is linked into",
    "the binaries as well. Where a licence reads \"A OR B\", the software is used under one of",
    "them.",
    "",
    `Components (${all.length})`,
    "=".repeat(60),
    "",
  ];
  for (const c of all) {
    lines.push(`${label(c)} — ${c.license ?? "see the licence text below"} — ${c.where}`);
  }
  const mpl = all.filter((c) => /\bMPL-2\.0\b/.test(c.license ?? ""));
  if (mpl.length) {
    lines.push(
      "",
      "Mozilla Public License 2.0",
      "=".repeat(60),
      "",
      "次のソフトウェアは Mozilla Public License 2.0 のもとにあります。変更せずに使っています。",
      "ソースコードは、それぞれ次の場所から入手できます。",
      "The following are under the Mozilla Public License 2.0 and are used unmodified. Their",
      "source code is available at:",
      "",
      ...mpl.map((c) => `${label(c)} — ${c.source}`),
    );
  }
  // The same text once, whatever the line ends and the trailing blanks.
  const texts = new Map();
  const none = [];
  for (const c of all) {
    if (!c.texts.length) none.push(c);
    for (const { file, text } of c.texts) {
      const body = text.replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").trim();
      const key = crypto.createHash("sha256").update(body).digest("hex");
      if (!texts.has(key)) texts.set(key, { body, of: [] });
      texts.get(key).of.push(`${label(c)} (${file})`);
    }
  }
  lines.push("", "Licence texts", "=".repeat(60));
  for (const { body, of } of [...texts.values()].sort((a, b) => a.of[0].localeCompare(b.of[0], "en"))) {
    lines.push("", "-".repeat(60), ...of, "-".repeat(60), "", body);
  }
  if (none.length) {
    lines.push(
      "",
      "-".repeat(60),
      "The following ship no licence text of their own. Their licence is the one named in the",
      "list above; its standard text is among the texts above (as shipped by other components)",
      "and at https://spdx.org/licenses/ :",
      "-".repeat(60),
      "",
      ...none.map((c) => `${label(c)} — ${c.license}`),
    );
  }
  return `${lines.join("\n")}\n`;
}

function main(argv) {
  const out = argv.includes("--out") ? argv[argv.indexOf("--out") + 1] : null;
  if (!out) {
    console.error("usage: third-party-notices.mjs --out FILE [--desktop] [--without-connectors | --connectors-dir DIR [--connector-source name=dir]...]");
    return 2;
  }
  const dirAt = argv.indexOf("--connectors-dir");
  const connectorsDir = dirAt >= 0 ? argv[dirAt + 1] : null;
  if (dirAt >= 0 && (!connectorsDir || connectorsDir.startsWith("--") || argv.includes("--without-connectors"))) {
    console.error("usage: third-party-notices.mjs --out FILE [--desktop] [--without-connectors | --connectors-dir DIR [--connector-source name=dir]...]");
    return 2;
  }
  const root = defaultRoot;
  // `--connector-source name=dir`: the directory this connector's crates are read from, where it is not DIR/provider-<name>
  // (a connector built from the host's own tree while the others come from DIR).
  const sources = {};
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] !== "--connector-source") continue;
    const [name, dir] = String(argv[i + 1] ?? "").split(/=(.*)/s);
    if (!name || !dir || !connectorsDir) {
      console.error("usage: third-party-notices.mjs … --connectors-dir DIR --connector-source name=dir");
      return 2;
    }
    sources[name] = path.resolve(dir);
  }
  const connectorManifest = (name) =>
    sources[name] ? path.join(sources[name], "Cargo.toml")
      : connectorsDir ? path.join(path.resolve(connectorsDir), `provider-${name}`, "Cargo.toml")
      : `examples/provider-${name}/Cargo.toml`;
  const components = [
    ...crates(root, "Cargo.toml", "qrp-cli"),
    ...(argv.includes("--without-connectors")
      ? []
      : [
          ...crates(root, connectorManifest("gmo-fx"), null),
          ...crates(root, connectorManifest("gmo-coin"), null),
        ]),
    ...(argv.includes("--desktop") ? crates(root, "desktop/src-tauri/Cargo.toml", null) : []),
    ...packages(root),
  ];
  const unknown = components.filter((c) => !c.license && !c.texts.length);
  if (unknown.length) {
    for (const c of unknown) console.error(`no licence known: ${c.name} ${c.version}`);
    return 1;
  }
  fs.writeFileSync(out, render(components));
  const bare = components.filter((c) => !c.texts.length).length;
  console.error(`third-party-notices: ${out} (${components.length} components, ${bare} without a text of their own)`);
  return 0;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exit(main(process.argv.slice(2)));
}
