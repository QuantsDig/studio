// The links of the provider kit (scripts/provider-kit.mjs).
//
// The texts of the kit are written in the repository, where `[data.md](data.md)` opens the other specification.
// A user who has only the kit (`provider-kit/`, and `provider-kit.md` in one file) has none of those files, and the
// repository's own check (`node scripts/i18n-sync.mjs check`) is not theirs to run. The build of the kit
// therefore writes the texts again, in memory, before it writes them out; the files of the repository are not
// changed:
//
// - a link to a file of the kit stays a link (its heading is checked); in provider-kit.md, where there are no
//   files beside each other, it becomes words that name the file;
// - a link to a file outside the kit becomes the address of that file in the public repository at the commit of
//   a commit that the person who builds names as published (`--public-commit`; it must be HEAD, the tree must be
//   clean, and the file and the heading must be in that commit: read from the local git, nothing is fetched). Without
//   it (the default: a candidate, a build from a branch, a clone with no git, the source of the kit alone) it
//   becomes words that give the repository's name and the path, and no address and no commit leave the
//   repository; the tags are not looked at;
// - a sentence that names the repository's own check of the English editions is cut;
// - a link whose file or heading is not there, in either form, stops the build (nothing is written).
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/** The public repository the kit's outside links go to when they are made into addresses. */
export const PUBLIC_REPO = "https://github.com/QuantsDig/studio";

/** The id GitHub gives a heading: lower case, only letters, numbers, `_` and `-`, a space is `-`. */
export function headingSlug(raw) {
  const text = raw.replace(/`/g, "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").trim().toLowerCase();
  let out = "";
  for (const ch of text) out += /[\p{L}\p{N}\p{M}_-]/u.test(ch) ? ch : ch === " " ? "-" : "";
  return out;
}

/** The headings of a Markdown text: id → the heading as it reads (the second of a name is `name-1`, as GitHub does). */
export function headingsOf(text) {
  const found = new Map();
  const seen = new Map();
  let fence = false;
  for (const line of text.split("\n")) {
    if (/^```/.test(line)) fence = !fence;
    const match = !fence && line.match(/^#{1,6}\s+(.*?)(?:\s+#+)?\s*$/);
    if (!match) continue;
    const id = headingSlug(match[1]);
    const n = seen.get(id) ?? 0;
    seen.set(id, n + 1);
    found.set(n ? `${id}-${n}` : id, match[1].replace(/`/g, "").replace(/\*\*/g, ""));
  }
  return found;
}

// A code span (kept as it is) or a link; the label of a link may hold code (`[`name`](x.md)`), and a link written inside a code span is not one.
const SPAN_OR_LINK = /(`[^`\n]*`)|\[((?:[^\]\n`]|`[^`\n]*`)*)\]\(([^)\s#]*)(?:#([^)\s]*))?\)/g;
const EXTERNAL = /^[a-z][a-z0-9+.-]*:/i;

/** The Markdown links of `text` that are outside code (a fence or an inline code), each given to `visit({ all, label, target, frag, line })` that returns its text. */
function mapLinks(text, visit) {
  let fence = false;
  return text
    .split("\n")
    .map((line, i) => {
      if (/^\s*```/.test(line)) {
        fence = !fence;
        return line;
      }
      if (fence) return line;
      return line.replace(SPAN_OR_LINK, (all, code, label, target, frag) => (code ? all : visit({ all, label, target, frag, line: i + 1 })));
    })
    .join("\n");
}

const english = (file) => /\.en\.md$/.test(file);

/** The words that stand in for a link whose target the reader cannot open from where they are. `where` is "repository" or "here". */
function words(file, label, to, heading, where) {
  // A label that is the path itself is not said twice.
  const same = label.replace(/`/g, "") === to;
  if (english(file)) {
    const place = where === "here" ? "in this document" : "in the QuantsDig Studio repository";
    return `${label} (${same ? place : `${to} ${place}`}${heading ? `, section "${heading}"` : ""})`;
  }
  const place = where === "here" ? "この文書の中" : "QuantsDig Studio のリポジトリ";
  return `${label}（${same ? place : `${place}の ${to}`}${heading ? `、「${heading}」の節` : ""}）`;
}

/** The repository's own sentences about its check of the English editions: not the kit reader's to run. */
const MAINTENANCE = [
  [/\(the Japanese text is the original; `node scripts\/i18n-sync\.mjs check` reports when it changed after this text was written\)/g, "(the Japanese text is the original)"],
  [/; `node scripts\/i18n-sync\.mjs check` reports when the Japanese changed after this text was written\./g, "."],
  [/ `node scripts\/i18n-sync\.mjs check` reports when the Japanese changed after this text was written\./g, ""],
];

/**
 * The texts of the kit written for a reader who has the kit and not the repository.
 *
 * `texts`: [name, text] of the kit's files. `readRepo(path)`: the text of a file of the repository (null when it is not
 * there). `pin`: null for words, or `{ sha, base }` (the address `base` + `blob/` + `sha` + `/` + path).
 * `combined`: the texts are for provider-kit.md (no file lies beside another).
 * Returns `{ texts, problems, outside }`: the new texts, a line for each link or sentence that cannot be written
 * (the build stops on any), and the files outside the kit that were linked.
 */
export function writeLinks(texts, readRepo, pin, combined = false) {
  const own = new Map(texts.map(([name, text]) => [name, text]));
  const problems = [];
  const outside = new Set();
  const headingCache = new Map();
  const headingsFor = (file, text) => {
    if (!headingCache.has(file)) headingCache.set(file, headingsOf(text));
    return headingCache.get(file);
  };
  const out = texts.map(([name, text]) => {
    if (!name.endsWith(".md")) return [name, text];
    let body = mapLinks(text, ({ all, label, target, frag, line }) => {
      if (EXTERNAL.test(target)) return all;
      const to = target ? path.posix.normalize(path.posix.join(path.posix.dirname(name), target)) : name;
      const where = `${name}:${line} ${target}${frag ? "#" + frag : ""}`;
      const inKit = own.has(to);
      const source = inKit ? own.get(to) : readRepo(to);
      if (source === null || source === undefined) {
        problems.push(`${where}: no such file (${to})`);
        return all;
      }
      let heading = "";
      if (frag) {
        if (!to.endsWith(".md")) {
          problems.push(`${where}: a heading of a file that has none (${to})`);
          return all;
        }
        const known = headingsFor(inKit ? to : "repo:" + to, source);
        if (!known.has(frag)) {
          problems.push(`${where}: ${to} has no heading #${frag}`);
          return all;
        }
        heading = known.get(frag);
      }
      if (inKit) return combined ? words(name, label, to, heading, "here") : all;
      outside.add(to);
      return pin ? `[${label}](${pin.base}${to}${frag ? "#" + frag : ""})` : words(name, label, to, heading, "repository");
    });
    if (english(name)) for (const [from, to] of MAINTENANCE) body = body.replace(from, to);
    if (/i18n-sync\.mjs/.test(body)) problems.push(`${name}: still names the repository's check of the English editions (scripts/i18n-sync.mjs)`);
    return [name, body];
  });
  return { texts: out, problems, outside: [...outside].sort() };
}

/**
 * What is wrong with the links of the written texts, read again from the texts alone: a relative link whose file
 * is not among them or whose heading is not in it; in provider-kit.md (`combined`) any relative link at all.
 * One line each.
 */
export function brokenLinks(texts, combined = false) {
  const own = new Map(texts.map(([name, text]) => [name, text]));
  const found = [];
  for (const [name, text] of texts) {
    if (!name.endsWith(".md")) continue;
    mapLinks(text, ({ all, target, frag, line }) => {
      if (EXTERNAL.test(target)) return all;
      const where = `${name}:${line} ${target}${frag ? "#" + frag : ""}`;
      if (combined) {
        found.push(`${where}: a relative link in provider-kit.md`);
        return all;
      }
      const to = target ? path.posix.normalize(path.posix.join(path.posix.dirname(name), target)) : name;
      if (!own.has(to)) found.push(`${where}: ${to} is not in the kit`);
      else if (frag && !headingsOf(own.get(to)).has(frag)) found.push(`${where}: ${to} has no heading #${frag}`);
      return all;
    });
    if (/i18n-sync\.mjs/.test(text)) found.push(`${name}: names scripts/i18n-sync.mjs`);
  }
  return found;
}

const run = (root, args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();

/**
 * Whether this build writes the outside links as addresses: only when the builder names a commit as published.
 *
 * `publicCommit`: undefined (the default: words) or the 40 hex digits of a commit that is in the public repository.
 * Whether it is there is for the release procedure to make sure (docs/release/README.md); here nothing is fetched and no
 * remote or tag is looked at, so a build offline, a clone with no remote and a build in an environment with no network
 * come out the same, and the same commit and the same naming give the same bytes whether or not a tag is on it.
 * What is checked, from the local git alone: it is written in full, it is HEAD, and the tree has no changes (the
 * texts that are written are the texts of that commit). When one is not so, the build stops with the reason; it never
 * goes on as words. Returns null (words) or `{ sha, base }`.
 */
export function releasePin(root, publicCommit, repo = PUBLIC_REPO) {
  if (publicCommit === undefined) return null;
  if (!/^[0-9a-f]{40}$/.test(publicCommit)) throw new Error(`--public-commit is the 40 hex digits (lower case) of a commit, not "${publicCommit}"`);
  let head;
  try {
    head = run(root, ["rev-parse", "HEAD"]);
  } catch {
    throw new Error("--public-commit: not a git checkout, so HEAD is not known");
  }
  if (head !== publicCommit) throw new Error(`--public-commit ${publicCommit} is not HEAD (${head}): the links would point at texts that are not these`);
  if (run(root, ["status", "--porcelain"]) !== "") throw new Error(`--public-commit ${publicCommit}: the tree has changes, so the texts are not those of the commit (commit or stash them)`);
  return { sha: publicCommit, base: `${repo}/blob/${publicCommit}/` };
}

/** Whether `path` is in the commit `pin.sha` (a link at the address would open). */
export function inCommit(root, sha, file) {
  try {
    execFileSync("git", ["-C", root, "cat-file", "-e", `${sha}:${file}`], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

/** `readRepo` for `writeLinks`: the files of `root`; with a `pin`, only those the commit also has. */
export function repoReader(root, pin) {
  return (file) => {
    const at = path.join(root, file);
    if (!fs.existsSync(at) || !fs.statSync(at).isFile()) return null;
    if (pin && !inCommit(root, pin.sha, file)) return null;
    return fs.readFileSync(at, "utf8");
  };
}
