#!/usr/bin/env node
// Builds the handbook (docs/handbook/*.md) into static HTML for the screen's `web/` (docs/handbook/README.md).
//
//   node scripts/build-handbook.mjs [--check] [--out DIR] [--data FILE] [--site VERSION | --app]
//
// --check   validate only (nothing is written); exit 1 with the problems found
// --out     the output directory (default frontend/dist/handbook)
// --site    the pages for https://quantsdig.com/docs/ (one fixed address, always the latest; VERSION is the tag's `2026.12.13.1`
//           the pages say they match): the header links to the site's top
// --app     the app's own copy: only the glossary (12-glossary.html), which the screen's 「?」 reads in place. The app opens
//           the rest on the site (frontend/src/handbookWeb.ts)
// --data    the JSON of `qrp handbook-data` (default: run `cargo run -q -p qrp-cli -- handbook-data`, only when a
//           chapter uses a `{{gen:…}}`; QRP_HANDBOOK_CMD replaces that command, e.g. a built `qrp handbook-data`)
//
// Checked on every run: a `{{ui:文言}}` (a label of the screen the handbook quotes) exists in
// frontend/src (not in a test); the links between chapters and the images exist; a `{{gen:…}}`
// names a generated part (functions, inputs, keywords, qql-examples, statements, script-lines, universe-terms, hindsight, operators, reasons). HTML is never taken from the Markdown.
// A passage of a feature the handed-out build keeps shut (docs/release/shut.json) is written between the lines
// `{{only:NAME}}` and `{{/only}}` and is left out; a word of such a feature outside its passages is a problem.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const defaultRoot = path.resolve(here, "..");

const escapeHtml = s => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const slug = s => s.trim().replace(/[\s　]+/g, "-").replace(/[<>"'`]/g, "");

function walk(dir, found = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) { if (entry.name !== "node_modules") walk(p, found); }
    else if (/\.(ts|tsx)$/.test(entry.name) && !/\.test\.(ts|tsx)$/.test(entry.name)) found.push(p);
  }
  return found;
}

const GENERATED = ["functions", "inputs", "keywords", "qql-examples", "statements", "script-lines", "universe-terms", "hindsight", "operators", "reasons"];
const cell = text => String(text ?? "").replace(/\|/g, "\\|").replace(/\n/g, " ");
const code = text => "`" + String(text).replace(/`/g, "'") + "`";
const table = (head, rows) => [`| ${head.join(" | ")} |`, `|${head.map(() => "---").join("|")}|`, ...rows.map(r => `| ${r.map(cell).join(" | ")} |`)].join("\n");

/** The Markdown of each `{{gen:NAME}}`, from the JSON of `qrp handbook-data` (schema 2). */
export function generatedParts(data) {
  if (data?.schema !== 2) throw new Error(`handbook-data の schema が 2 ではありません（${data?.schema}）`);
  const { help, script, qql_examples: qql } = data;
  const fence = text => "```qrp-script\n" + text + "\n```";
  const field = f => [code(f.name), f.label, code(f.unit)];
  const inputs = [
    ...help.interfaces.map(i => `### ${i.label}（${code(i.asset_id)}）\n\n${table(["field", "意味", "単位"], i.fields.map(field))}`),
    `### 保有の状態（Exit で読む ${code("position.*")}）\n\n${table(["field", "意味", "単位"], help.position.map(field))}`,
  ].join("\n\n");
  const firstOfEach = [];
  for (const kind of ["feature", "condition", "portfolio"]) {
    const example = qql.examples.find(e => e.kind === kind);
    if (example) firstOfEach.push(example);
  }
  return {
    functions: table(["関数", "引数（既定値）", "意味", "例"], help.functions.map(f =>
      [code(f.name), f.params.map(p => (p.default === null || p.default === undefined ? p.name : `${p.name}=${p.default}`)).join(", "), f.summary, f.example ? code(f.example) : ""])),
    inputs,
    keywords: table(["キーワード", "使う場所", "意味"], help.keywords.map(k => [code(k.name), k.place, k.detail])),
    statements: script.statements.map(s =>
      `### ${code(s.name + "(…)")}\n\n${s.detail}` + (s.args.length ? `\n\n${table(["名前付きの引数", "意味"], s.args.map(a => [code(a.name + " = …"), a.detail]))}` : "")).join("\n\n"),
    "script-lines": script.lines.map(l => `### ${code(l.form)}\n\n${l.detail}\n\n${fence(l.example)}`).join("\n\n"),
    "universe-terms": table(["項", "意味", "例"], script.universe_terms.map(t => [code(t.form), t.detail, code(`universe(${t.example})`)])),
    hindsight: `${script.hindsight.note}\n\n${table(["関数", "意味"], script.hindsight.functions.map(h => [code(h.form), h.detail]))}`,
    operators: table(["演算子", "置き方", "意味"], help.operators.map(o => [code(o.symbol), o.place === "unary" ? "前に置く" : "2つの値の間", o.detail])),
    reasons: table(["理由", "意味"], help.reasons.map(r => [code(r.code), r.detail])),
    "qql-examples": firstOfEach.map(e => `**${e.name}**（${e.kind}）: ${e.purpose}\n\n\`\`\`json\n${JSON.stringify(e.query, null, 2)}\n\`\`\``).join("\n\n"),
  };
}

/** The JSON of `qrp handbook-data`: from a file, or from the command (cargo run, or QRP_HANDBOOK_CMD). */
export function loadHandbookData(root, file) {
  if (file) return JSON.parse(fs.readFileSync(file, "utf8"));
  const [cmd, ...args] = process.env.QRP_HANDBOOK_CMD ? process.env.QRP_HANDBOOK_CMD.split(/\s+/) : ["cargo", "run", "-q", "-p", "qrp-cli", "--", "handbook-data"];
  return JSON.parse(execFileSync(cmd, args, { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
}

/** The features the handed-out build keeps shut (docs/release/shut.json): `[{feature, words}]`; none when the file is not there. */
export function loadShut(root) {
  const file = path.join(root, "docs", "release", "shut.json");
  if (!fs.existsSync(file)) return [];
  const { shut } = JSON.parse(fs.readFileSync(file, "utf8"));
  if (!Array.isArray(shut) || shut.some(s => !/^[a-z][a-z0-9-]*$/.test(s?.feature ?? "") || !Array.isArray(s.words) || s.words.some(w => typeof w !== "string" || !w))) {
    throw new Error(`${file}: {"shut": [{"feature": "name", "words": ["…"]}]} の形で書きます`);
  }
  return shut;
}

/**
 * The text without the passages of the shut features. A passage of a feature is written between a line `{{only:NAME}}` and a
 * line `{{/only}}`; of a feature that is not shut only the two lines go. A marker left over (not on a line of its own, not
 * closed, one inside another) and a word of a shut feature outside its passages are problems.
 */
export function withoutShut(text, shut, fail) {
  const out = [];
  let inside = null;
  for (const line of text.split("\n")) {
    const open = /^\{\{only:([a-z][a-z0-9-]*)\}\}\s*$/.exec(line);
    if (open) {
      if (inside !== null) fail(`{{only:${open[1]}}} が {{only:${inside}}} の中にあります（入れ子にはできません）`);
      inside = open[1];
    } else if (/^\{\{\/only\}\}\s*$/.test(line)) {
      if (inside === null) fail("{{/only}} に対応する {{only:…}} がありません");
      inside = null;
    } else if (/\{\{\/?only\b/.test(line)) {
      fail(`{{only:…}} と {{/only}} は、それだけの行に書きます: ${line.trim().slice(0, 40)}`);
    } else if (inside === null || !shut.some(s => s.feature === inside)) {
      out.push(line);
    }
  }
  if (inside !== null) fail(`{{only:${inside}}} が閉じていません`);
  const kept = out.join("\n");
  for (const { feature, words } of shut) {
    for (const word of words) {
      if (kept.includes(word)) fail(`塞いだ機能 ${feature} の語「${word}」が {{only:${feature}}} の外にあります（docs/release/shut.json）`);
    }
  }
  return kept;
}

/** The chapters: `NN-name.md`, in the order of NN. The title is the first `# ` line; the sources/verified comment is optional. */
export function loadChapters(handbookDir) {
  return fs.readdirSync(handbookDir).filter(f => /^\d\d-.+\.md$/.test(f)).sort().map(file => {
    const text = fs.readFileSync(path.join(handbookDir, file), "utf8");
    const title = /^# (.+)$/m.exec(text)?.[1].trim();
    const meta = /<!--\s*sources:\s*(.*?);\s*verified:\s*(\S+)\s*-->/.exec(text);
    return { file, name: file.replace(/\.md$/, ""), text, title, sources: meta ? meta[1].split(",").map(s => s.trim()).filter(Boolean) : [], verified: meta?.[2] };
  });
}

function buildId(root) {
  const id = process.env.QRP_BUILD_ID;
  if (id) return { id: id.slice(0, 8), date: process.env.QRP_BUILD_DATE ?? "" };
  try {
    const run = (...a) => execFileSync("git", ["-C", root, ...a], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
    return { id: run("rev-parse", "--short=8", "HEAD"), date: run("log", "-1", "--format=%cs") };
  } catch { return { id: "dev", date: "" }; }
}

/** The product's names from the screen's one constant (frontend/src/brand.ts), so that the handbook and the screen say the same. */
function brandOf(srcDir, errors) {
  const file = path.join(srcDir, "brand.ts");
  const text = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
  const name = key => new RegExp(`export const ${key} = "([^"]+)"`).exec(text)?.[1];
  const brand = { PRODUCT_NAME: name("PRODUCT_NAME"), SHORT_NAME: name("SHORT_NAME") };
  if (!brand.PRODUCT_NAME || !brand.SHORT_NAME) errors.push("frontend/src/brand.ts に PRODUCT_NAME と SHORT_NAME がありません");
  return brand;
}

/** Where to start for what one wants to do: the chapters in the order to read them (the index's first part). */
export const GUIDE = [
  { goal: "株や為替の売買がはじめて", chapters: ["15-basics", "00-intro"] },
  { goal: "まず動かしてみる（データを入れて試算まで）", chapters: ["00-intro", "01-install", "02-data", "03-strategy", "06-backtest"] },
  { goal: "売買の規則を自分で書く", chapters: ["03-strategy", "04-dsl", "05-instrument", "14-dsl-reference"] },
  { goal: "試算の数字を正しく読む", chapters: ["06-backtest", "11-rules", "12-glossary"] },
  { goal: "今日買う候補（次の営業日の注文）を見る", chapters: ["07-operations"] },
  { goal: "毎日動かす・練習する・口座につなぐ", chapters: ["07-operations"] },
  { goal: "為替の足を見て試す", chapters: ["09-chart", "08-qql"] },
  { goal: "AI に頼む・AI や QQL で調べる", chapters: ["16-ai", "08-qql"] },
  { goal: "うまく動かないとき", chapters: ["13-trouble"] },
];

/** Builds (or, with `check`, only validates). Returns `{ errors, chapters }`; writes nothing when there are errors. */
export const SITE = "https://quantsdig.com/docs/";
/** The pages the app keeps (the rest is read on the site): the glossary, for the 「?」 beside a word of the screen. */
export const APP_PAGES = ["12-glossary"];

export function build({ root = defaultRoot, out, check = false, data, site, app = false } = {}) {
  if (site !== undefined && !/^\d{4}\.\d{2}\.\d{2}\.\d+$/.test(site)) throw new Error(`--site は配る版のタグの形(2026.12.13.1)です: ${site}`);
  const handbookDir = path.join(root, "docs", "handbook");
  const srcDir = path.join(root, "frontend", "src");
  const outDir = out ?? path.join(root, "frontend", "dist", "handbook");
  const errors = [];
  const chapters = loadChapters(handbookDir);
  const shut = loadShut(root);
  const MarkdownIt = createRequire(path.join(root, "frontend", "package.json"))("markdown-it");
  const brand = brandOf(srcDir, errors);
  // A label that names the product reads the constant (`{SHORT_NAME}の口座を作る`): it is quoted as the screen shows it.
  const sourceText = walk(srcDir).map(f => fs.readFileSync(f, "utf8")).join("\n")
    .replace(/\$?\{(PRODUCT_NAME|SHORT_NAME)\}/g, (_, key) => brand[key] ?? "");
  const names = new Set(chapters.map(c => c.name));
  const images = new Set();
  const rendered = [];
  const headings = new Map(); // chapter name → the ids of its headings
  const anchors = []; // links to a heading of a chapter: checked once every chapter is parsed
  // The generated parts are read only when a chapter uses one (running the command takes a build).
  let parts;
  const part = name => {
    parts ??= generatedParts(typeof data === "function" ? data() : data);
    return parts[name];
  };

  for (const chapter of chapters) {
    const fail = message => errors.push(`${chapter.file}: ${message}`);
    if (!chapter.title) fail("先頭に `# 見出し` がありません");
    for (const s of chapter.sources) if (!fs.existsSync(path.join(root, s))) fail(`sources の ${s} が存在しません`);
    let text = chapter.text.replace(/<!--[\s\S]*?-->/g, "");
    // Labels of the screen: they must exist in the screen's source, so that a renamed button breaks the handbook here.
    text = text.replace(/\{\{ui:([^}]+)\}\}/g, (_, label) => {
      if (!sourceText.includes(label)) fail(`画面の文言「${label}」が frontend/src にありません（画面で名前が変わった可能性）`);
      return `「${label}」`;
    });
    text = text.replace(/\{\{gen:([^}]+)\}\}/g, (_, name) => {
      if (!GENERATED.includes(name)) { fail(`{{gen:${name}}} は生成する部分の名前ではありません（${GENERATED.join("・")}）`); return ""; }
      return part(name);
    });
    // The passages of the features kept shut go, once their labels were checked as the others'.
    text = withoutShut(text, shut, fail);
    // A link to the specs / sources reads as a path (the reader has no docs/): the target must exist.
    text = text.replace(/\[([^\]]+)\]\((\.\.\/[^)\s#]+)(#[^)\s]*)?\)/g, (_, label, href) => {
      const target = path.normalize(path.join(handbookDir, href));
      if (!fs.existsSync(target)) fail(`リンク先 ${href} が存在しません`);
      // shown with "/" on every OS (path.relative gives "\\" on Windows)
      return `${label}（\`${path.relative(root, target).split(path.sep).join("/")}\`）`;
    });
    const md = new MarkdownIt({ html: false, linkify: false, typographer: false });
    const env = {};
    const tokens = md.parse(text, env);
    const ids = new Set();
    headings.set(chapter.name, ids);
    for (const [i, t] of tokens.entries()) {
      if (t.type === "heading_open") {
        const id = slug(tokens[i + 1].content);
        if (ids.has(id)) fail(`見出し「${id}」が2つあります（リンクの飛び先が決まりません）`);
        ids.add(id);
        t.attrSet("id", id);
      }
      for (const child of t.children ?? []) {
        if (child.type === "image") {
          const src = child.attrGet("src");
          if (!/^screens\/[\w.-]+\.png$/.test(src)) fail(`画像 ${src} は screens/名前.png の形で書きます`);
          else if (!fs.existsSync(path.join(handbookDir, src))) fail(`画像 ${src} が存在しません`);
          else images.add(src);
        }
        if (child.type === "link_open") {
          const href = child.attrGet("href");
          const m = /^(\d\d-[^#]+)\.md(#.*)?$/.exec(href);
          if (m) {
            if (!names.has(m[1])) fail(`章へのリンク ${href} が存在しません`);
            else if (m[2]) anchors.push({ fail, name: m[1], id: decodeURIComponent(m[2].slice(1)), href: decodeURIComponent(href) });
            child.attrSet("href", `${m[1]}.html${m[2] ?? ""}`);
          } else if (/^https?:\/\//.test(href)) { child.attrSet("rel", "noopener"); child.attrSet("target", "_blank"); }
          else if (!href.startsWith("#") && !href.startsWith("/")) fail(`リンク ${href} は 章(NN-名前.md)・https・画面の /パス・# のどれかで書きます`);
        }
      }
    }
    rendered.push({ chapter, html: md.renderer.render(tokens, md.options, env) });
  }
  for (const a of anchors) if (!headings.get(a.name)?.has(a.id)) a.fail(`リンク ${a.href} の見出しがありません`);
  if (errors.length > 0 || check) return { errors, chapters };

  const { id, date } = buildId(root);
  // On the site the pages wear the site's top page's (quantsdig.com) dark look: its header, nav and footer (site.css).
  const footer = site
    ? `<footer class="site"><p>画面は撮影用の合成データで、実在の銘柄・値段・成績ではありません。</p><p>${escapeHtml(brand.PRODUCT_NAME)} ・ <a href="/">トップ</a> ・ <a href="/faq/">よくある質問</a> ・ <a href="mailto:contact@quantsdig.com">contact@quantsdig.com</a> ・ <a href="https://x.com/QuantsDig" rel="noopener">X @QuantsDig</a> ・ <a href="https://note.com/ai_collab_note" rel="noopener">note 開発日誌</a></p></footer>`
    : `<footer>この取説は ${escapeHtml(id)}${date ? `（${escapeHtml(date)}）` : ""} の版の画面に合わせています。</footer>`;
  // On the site (one fixed address, always the latest), a page says which version of the app it matches; the header goes to the
  // site's top, not to a screen.
  const versionNote = () => !site ? "" : `<p class="version-note">アプリ v${escapeHtml(site)} に合わせた取説です。前の版のアプリでは、画面が少し違うことがあります。</p>`;
  // The site's header has no a.to-app: handbook.js closes a tab opened with no page before it on that link (the app opens the
  // site in the default browser, so the tab would close instead of going to the site's top).
  // The product's mark (desktop/logo/mark.svg), drawn on the light plate by site.css; the site's pages are dark.
  const markSvg = !site ? "" : (() => { const t = fs.readFileSync(path.join(root, "desktop", "logo", "mark.svg"), "utf8"); return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">${t.slice(t.indexOf("<path"), t.lastIndexOf("</svg>"))}</svg>`; })();
  const siteHeader = `<header class="top"><div class="wrap"><a class="brand" href="/"><span class="mark" aria-hidden="true">${markSvg}</span>${escapeHtml(brand.PRODUCT_NAME)}</a><nav aria-label="サイト"><a href="index.html">取説の目次</a><a href="/faq/">よくある質問</a><a class="nav-cta" href="/#follow">お知らせ</a></nav></div></header>`;
  const page = (title, body, nav = "", file = "index.html") => `<!doctype html>
<html lang="ja"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtml(title)}｜${escapeHtml(brand.PRODUCT_NAME)} 取説</title>${site ? `<link rel="canonical" href="${SITE}${file === "index.html" ? "" : file.replace(/\.html$/, "")}">` : ""}<link rel="stylesheet" href="handbook.css">${site ? `<link rel="stylesheet" href="site.css"><meta name="color-scheme" content="dark"><meta name="theme-color" content="#08090a"><link rel="icon" href="/favicon.svg" type="image/svg+xml"><link rel="icon" href="/favicon.ico" sizes="32x32">` : ""}<script src="handbook.js" defer></script></head>
<body>${site ? siteHeader : `<header><a href="index.html">${escapeHtml(brand.SHORT_NAME)} 取説</a><a href="/" class="to-app">画面へ戻る</a></header>`}${versionNote(file)}<main>${body}</main>${nav}${footer}</body></html>
`;
  // On the site a picture of a screen (light, on the dark page) says what it shows under it: its alt text as a caption.
  const captioned = html => html.replace(/<p><img src="([^"]+)" alt="([^"]*)"><\/p>/g, (_, src, alt) => `<figure><img src="${src}" alt="${alt}"><figcaption>${alt}</figcaption></figure>`);
  const kept = name => !app || APP_PAGES.includes(name);
  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(app ? outDir : path.join(outDir, "screens"), { recursive: true });
  fs.copyFileSync(path.join(handbookDir, "handbook.css"), path.join(outDir, "handbook.css"));
  if (site) fs.copyFileSync(path.join(handbookDir, "site.css"), path.join(outDir, "site.css"));
  // The pages' one script (docs/handbook/handbook.js; the screen's CSP allows scripts from the same place only, not inline ones).
  if (fs.existsSync(path.join(handbookDir, "handbook.js"))) fs.copyFileSync(path.join(handbookDir, "handbook.js"), path.join(outDir, "handbook.js"));
  if (!app) for (const src of images) fs.copyFileSync(path.join(handbookDir, src), path.join(outDir, src));
  rendered.forEach(({ chapter, html }, i) => {
    if (!kept(chapter.name)) return;
    const prev = rendered[i - 1]?.chapter, next = rendered[i + 1]?.chapter;
    const nav = app ? "" : `<nav class="pager">${prev ? `<a href="${prev.name}.html">← ${escapeHtml(prev.title)}</a>` : "<span></span>"}<a href="index.html">目次</a>${next ? `<a href="${next.name}.html">${escapeHtml(next.title)} →</a>` : "<span></span>"}</nav>`;
    fs.writeFileSync(path.join(outDir, `${chapter.name}.html`), page(chapter.title, site ? captioned(html) : html, nav, `${chapter.name}.html`));
  });
  if (app) return { errors, chapters };
  const titled = name => chapters.find(c => c.name === name);
  // The table of contents says where to start for what one wants to do. A guide line names only chapters
  // there are (a test checks that the real handbook has all of them; a handbook of a test has few chapters).
  const lines = GUIDE.filter(g => g.chapters.every(titled));
  const guide = lines.length === 0 ? "" : `<h2>したいことから読む</h2><dl class="guide">${lines.map(g => `<dt>${escapeHtml(g.goal)}</dt><dd>${g.chapters.map(n => `<a href="${n}.html">${escapeHtml(titled(n).title)}</a>`).join(" → ")}</dd>`).join("")}</dl><h2>章の一覧</h2>`;
  const toc = `<h1>${escapeHtml(brand.PRODUCT_NAME)} 取説</h1>${guide}<ol class="toc">${chapters.map(c => `<li><a href="${c.name}.html">${escapeHtml(c.title)}</a></li>`).join("")}</ol>`;
  fs.writeFileSync(path.join(outDir, "index.html"), page("目次", toc));
  return { errors, chapters };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const value = flag => { const i = args.indexOf(flag); return i >= 0 ? args[i + 1] : undefined; };
  const dataFile = value("--data");
  const { errors, chapters } = build({
    out: value("--out") && path.resolve(value("--out")),
    check: args.includes("--check"),
    site: value("--site"),
    app: args.includes("--app"),
    data: () => loadHandbookData(defaultRoot, dataFile),
  });
  if (errors.length > 0) {
    console.error(`handbook: ${errors.length}件の問題\n${errors.map(e => `  ${e}`).join("\n")}`);
    process.exit(1);
  }
  console.error(`handbook: ok（${chapters.length}章${args.includes("--check") ? "、検査のみ" : ""}）`);
}
