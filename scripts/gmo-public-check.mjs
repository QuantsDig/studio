#!/usr/bin/env node
// The public part of a GMO provider has no account part in it.
//
//   node scripts/gmo-public-check.mjs check [ROOT]
//
// `examples/provider-gmo-coin` is public as a whole (it has no account part at all, so every file of it is read).
// `examples/provider-gmo-fx` is two parts: the public part (this tree: market data from GMO's public API, no key) and the
// account part (`account/`: reads the account, places orders, signs requests; it is not in the public tree and only
// the author's build takes it in, with the Cargo feature `account`). This check reads every file of the public part
// (not `account/`, not `target/`, not the test files, which name what they look for) and fails when it finds a
// mark of the account part: a private path, the signing headers, a key or secret parameter, the signature, the gate
// that asks for a key, an order or account path.
//
// It also fails when the account part is reachable without the feature: the `account` module must be behind
// `#[cfg(feature = "account")]` and `ring` must be optional.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

/** The providers whose public part is checked (directories under examples/). */
export const PUBLIC_PARTS = ["provider-gmo-fx", "provider-gmo-coin"];

/** What the public part must not carry. `why` is what the mark would mean. */
export const MARKS = [
  { re: /\/private\b/i, why: "a private API path" },
  { re: /API-(?:KEY|SIGN|TIMESTAMP)/i, why: "a signing header" },
  { re: /\bapi_(?:key|secret)\b/i, why: "a key or secret parameter" },
  { re: /hmac/i, why: "a signature" },
  { re: /ensure_access|verify_key|private_(?:get|post)/, why: "the key gate or the signed calls" },
  {
    re: /\/v1\/(?:account|order|ifdOrder|ifoOrder|closeOrder|cancelOrders|changeOrder|changeOcoOrder|changeIfdOrder|changeIfoOrder|activeOrders|executions|latestExecutions|openPositions)\b/,
    why: "an account or order path",
  },
];

const SKIP_DIRS = new Set(["account", "target", ".git", "node_modules"]);
/** Test files name what they look for (the recorder asserts "no /private"), so they are not read for marks. */
const isTestFile = (name) => /^tests?\.rs$/.test(name);

/** The files of the public part: everything but `account/`, `target/` and the test files. */
export function filesOf(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!SKIP_DIRS.has(entry.name)) out.push(...filesOf(path.join(dir, entry.name)));
    } else if (!isTestFile(entry.name) && !entry.name.endsWith(".lock")) {
      out.push(path.join(dir, entry.name));
    }
  }
  return out;
}

/** The problems of one public part: [{file, line, mark}] and structural ones as {file, problem}. */
export function problemsOf(dir) {
  const problems = [];
  for (const file of filesOf(dir)) {
    const lines = fs.readFileSync(file, "utf8").split("\n");
    lines.forEach((text, i) => {
      for (const { re, why } of MARKS) {
        if (re.test(text)) problems.push({ file, line: i + 1, problem: `${why}: ${text.trim().slice(0, 100)}` });
      }
    });
  }
  const main = path.join(dir, "src/main.rs");
  if (fs.existsSync(main)) {
    const text = fs.readFileSync(main, "utf8");
    const at = text.indexOf('#[path = "../account/mod.rs"]');
    if (at >= 0) {
      const before = text.slice(Math.max(0, at - 60), at);
      if (!/#\[cfg\(feature = "account"\)\]\s*$/.test(before)) {
        problems.push({ file: main, line: 0, problem: "the account module is not behind #[cfg(feature = \"account\")]" });
      }
    }
  }
  const cargo = path.join(dir, "Cargo.toml");
  if (fs.existsSync(cargo)) {
    const text = fs.readFileSync(cargo, "utf8");
    if (/^ring\s*=\s*"/m.test(text) || (/^ring\s*=/m.test(text) && !/^ring\s*=.*optional\s*=\s*true/m.test(text))) {
      problems.push({ file: cargo, line: 0, problem: "ring is not optional (only the account part signs)" });
    }
  }
  const decl = path.join(dir, "provider.json");
  if (fs.existsSync(decl)) {
    const v = JSON.parse(fs.readFileSync(decl, "utf8"));
    if (v.params !== undefined) problems.push({ file: decl, line: 0, problem: "the declaration asks for parameters (a key)" });
  }
  return problems;
}

function main(argv) {
  const [command, rootArg] = argv;
  if (command !== "check") {
    console.error("usage: gmo-public-check.mjs check [ROOT]");
    return 2;
  }
  const root = rootArg ? path.resolve(rootArg) : defaultRoot;
  let failed = 0;
  for (const name of PUBLIC_PARTS) {
    const dir = path.join(root, "examples", name);
    if (!fs.existsSync(dir)) {
      console.error(`gmo-public-check: examples/${name} is not in this tree`);
      failed++;
      continue;
    }
    const problems = problemsOf(dir);
    for (const p of problems) console.error(`gmo-public-check: ${path.relative(root, p.file)}:${p.line}: ${p.problem}`);
    failed += problems.length;
    if (problems.length === 0) console.log(`gmo-public-check: ok (${name}: ${filesOf(dir).length} files)`);
  }
  return failed === 0 ? 0 : 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exit(main(process.argv.slice(2)));
}
