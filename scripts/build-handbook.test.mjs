// node --test scripts/build-handbook.test.mjs
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { GUIDE, build, loadHandbookData } from "./build-handbook.mjs";
import { tmpDir } from "./test-tmp.mjs";

const realRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

/** A throwaway repo root: the given chapters, a screen source holding 「試算する」, markdown-it from the real frontend. */
function fixture(chapters, extra = {}) {
  const root = tmpDir("handbook-");
  fs.mkdirSync(path.join(root, "docs", "handbook", "screens"), { recursive: true });
  fs.mkdirSync(path.join(root, "frontend", "src"), { recursive: true });
  fs.mkdirSync(path.join(root, "desktop", "logo"), { recursive: true });
  fs.copyFileSync(path.join(realRoot, "desktop", "logo", "mark.svg"), path.join(root, "desktop", "logo", "mark.svg")); // the site's header draws the product's mark
  fs.writeFileSync(path.join(root, "frontend", "package.json"), "{}");
  fs.symlinkSync(path.join(realRoot, "frontend", "node_modules"), path.join(root, "frontend", "node_modules"), "junction"); // a junction needs no privilege on Windows (a symlink does)
  fs.writeFileSync(path.join(root, "frontend", "src", "S.tsx"), `export const x = <button>試算する</button>;`);
  fs.writeFileSync(path.join(root, "frontend", "src", "S.test.tsx"), `// 試験だけにある文言`);
  fs.writeFileSync(path.join(root, "frontend", "src", "brand.ts"), `export const PRODUCT_NAME = "Quants Dig Studio";\nexport const SHORT_NAME = "QuantsDig";\n`);
  fs.writeFileSync(path.join(root, "docs", "handbook", "handbook.css"), "body{}");
  fs.writeFileSync(path.join(root, "docs", "handbook", "site.css"), "body{}");
  fs.mkdirSync(path.join(root, "docs", "spec"));
  fs.writeFileSync(path.join(root, "docs", "spec", "a.md"), "# a");
  for (const [name, text] of Object.entries(chapters)) fs.writeFileSync(path.join(root, "docs", "handbook", name), text);
  for (const [name, bytes] of Object.entries(extra)) fs.writeFileSync(path.join(root, "docs", "handbook", name), bytes);
  return root;
}
const run = (root, options = {}) => build({ root, out: path.join(root, "out"), ...options });

test("builds the chapters, the index and the pager, and quotes a label of the screen", () => {
  const root = fixture({
    "00-a.md": "# 最初\n\n押すのは {{ui:試算する}} です。[次へ](01-b.md#x) と [仕様](../spec/a.md)。\n\n## 小見出し\n",
    "01-b.md": "# 次\n\n本文\n\n## x\n",
  });
  const { errors } = run(root);
  assert.deepEqual(errors, []);
  const a = fs.readFileSync(path.join(root, "out", "00-a.html"), "utf8");
  assert.match(a, /「試算する」/);
  assert.match(a, /href="01-b\.html#x"/);
  assert.match(a, /\(<code>docs\/spec\/a\.md<\/code>\)|（<code>docs\/spec\/a\.md<\/code>）/);
  assert.match(a, /<h2 id="小見出し">/);
  assert.match(fs.readFileSync(path.join(root, "out", "index.html"), "utf8"), /01-b\.html/);
  assert.match(fs.readFileSync(path.join(root, "out", "01-b.html"), "utf8"), /← 最初/);
});

test("stops on a label that is not in the screen's source (a test file does not count)", () => {
  const root = fixture({ "00-a.md": "# a\n\n{{ui:消えたボタン}} と {{ui:試験だけにある文言}}\n" });
  const { errors } = run(root);
  assert.equal(errors.length, 2);
  assert.match(errors[0], /消えたボタン/);
  assert.equal(fs.existsSync(path.join(root, "out")), false);
});

test("names the product from the screen's constant, and quotes a label that reads it as the screen shows it", () => {
  const root = fixture({ "00-a.md": "# a\n\n{{ui:QuantsDigの口座を作る}} を開きます。\n" });
  fs.writeFileSync(path.join(root, "frontend", "src", "P.tsx"), "export const h = <h2>{SHORT_NAME}の口座を作る</h2>;");
  assert.deepEqual(run(root).errors, []);
  const index = fs.readFileSync(path.join(root, "out", "index.html"), "utf8");
  assert.match(index, /<h1>Quants Dig Studio 取説<\/h1>/);
  assert.match(index, /<title>目次｜Quants Dig Studio 取説<\/title>/);
  assert.match(fs.readFileSync(path.join(root, "out", "00-a.html"), "utf8"), /「QuantsDigの口座を作る」/);
  fs.rmSync(path.join(root, "frontend", "src", "brand.ts"));
  assert.match(run(root).errors.join("\n"), /brand\.ts/);
});

test("stops on a broken chapter link, a missing image, a bad link form and a missing generated part", () => {
  const root = fixture({ "00-a.md": "# a\n\n[x](09-none.md) ![p](screens/none.png) [y](other.html) {{gen:nonsense}}\n" });
  const { errors } = run(root);
  assert.equal(errors.length, 4);
});

test("a link to a heading of a chapter needs that heading, and a chapter has no two headings of the same id", () => {
  const ok = fixture({
    "00-a.md": "# a\n\n[滑り](01-b.md#スリッページ) [両方](01-b.md#BID・ASK)\n",
    "01-b.md": "# b\n\n### スリッページ\n\n### BID・ASK\n",
  });
  assert.deepEqual(run(ok).errors, []);
  assert.match(fs.readFileSync(path.join(ok, "out", "01-b.html"), "utf8"), /<h3 id="BID・ASK">/);
  const bad = fixture({
    "00-a.md": "# a\n\n[x](01-b.md#無い見出し)\n",
    "01-b.md": "# b\n\n## 同じ\n\n### 同じ\n",
  });
  const { errors } = run(bad);
  assert.equal(errors.length, 2);
  assert.match(errors.join("\n"), /無い見出し/);
  assert.match(errors.join("\n"), /「同じ」が2つ/);
});

test("fills a generated part from the data, copies a used image, and does not take raw HTML", () => {
  const root = fixture({ "00-a.md": "# a\n\n{{gen:functions}}\n\n![p](screens/p.png)\n\n<script>alert(1)</script>\n" }, {});
  fs.writeFileSync(path.join(root, "docs", "handbook", "screens", "p.png"), "png");
  const data = { schema: 2, help: { functions: [{ name: "sma", params: [{ name: "x", default: null }, { name: "n", default: 5 }], summary: "単純平均 | 窓", example: "sma(c.close, 5)" }], interfaces: [], position: [], keywords: [], operators: [], reasons: [] }, script: { statements: [], lines: [], universe_terms: [], hindsight: { note: "", functions: [] } }, qql_examples: { examples: [] } };
  const { errors } = run(root, { data });
  assert.deepEqual(errors, []);
  const html = fs.readFileSync(path.join(root, "out", "00-a.html"), "utf8");
  assert.match(html, /<td><code>sma<\/code><\/td>/);
  assert.match(html, /<td>x, n=5<\/td>/);
  assert.match(html, /単純平均 \| 窓/);
  assert.ok(fs.existsSync(path.join(root, "out", "screens", "p.png")));
  assert.doesNotMatch(html, /<script>alert/);
});

test("--check writes nothing, and a sources path that is gone is a problem", () => {
  const root = fixture({ "00-a.md": "# a\n\n<!-- sources: docs/spec/a.md, docs/spec/gone.md; verified: 2026-11-15 -->\n" });
  const { errors } = run(root, { check: true });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /gone\.md/);
  assert.equal(fs.existsSync(path.join(root, "out")), false);
});

test("the real handbook builds", () => {
  // The chapters that use a `{{gen:…}}` take their parts from `qrp handbook-data` (cargo run, or QRP_HANDBOOK_CMD).
  const { errors } = build({ check: true, data: () => loadHandbookData(realRoot) });
  assert.deepEqual(errors, []);
});

test("the generated parts come from the JSON of qrp handbook-data, and a schema it does not know stops the build", async () => {
  const { generatedParts } = await import("./build-handbook.mjs");
  const data = {
    schema: 2,
    script: { statements: [{ name: "entry", detail: "買う条件", args: [{ name: "score", detail: "順位の式" }] }], lines: [{ name: "variable", form: "名前 = 式", detail: "式に名前を付ける", example: "a = 1" }], universe_terms: [{ name: "market_in", form: "market_in(区分, …)", detail: "市場区分", example: "market_in(111)" }], hindsight: { note: "後から分かる値", functions: [{ name: "hindsight_min", form: "hindsight_min(式, k)", detail: "窓の最小" }] } },
    help: {
      operators: [{ symbol: "|", place: "binary", detail: "または" }, { symbol: "!", place: "unary", detail: "否定" }], reasons: [{ code: "NO_EVENT", detail: "まだない" }],
      functions: [], position: [{ name: "bars_held", label: "保有日数", unit: "Int" }], keywords: [{ name: "input", place: "feature_declaration", detail: "使うデータの宣言" }],
      interfaces: [{ asset_id: "jquants.equity.daily", label: "日足", fields: [{ name: "close", label: "終値", unit: "Price<JPY>" }] }],
    },
    qql_examples: { examples: [{ kind: "search", name: "s", purpose: "p", query: {} }, { kind: "feature", name: "f", purpose: "効き", query: { kind: "feature" } }] },
  };
  const parts = generatedParts(data);
  assert.match(parts.inputs, /### 日足（`jquants\.equity\.daily`）/);
  assert.match(parts.inputs, /\| `bars_held` \| 保有日数 \| `Int` \|/);
  assert.match(parts.keywords, /\| `input` \| feature_declaration \| 使うデータの宣言 \|/);
  assert.match(parts["qql-examples"], /\*\*f\*\*（feature）: 効き/);
  assert.doesNotMatch(parts["qql-examples"], /\*\*s\*\*/);
  assert.match(parts.statements, /### `entry\(…\)`\n\n買う条件\n\n[\s\S]*\| `score = …` \| 順位の式 \|/);
  assert.match(parts["script-lines"], /### `名前 = 式`\n\n式に名前を付ける\n\n```qrp-script\na = 1\n```/);
  assert.match(parts["universe-terms"], /\| `market_in\(区分, …\)` \| 市場区分 \| `universe\(market_in\(111\)\)` \|/);
  assert.match(parts.hindsight, /^後から分かる値\n\n[\s\S]*\| `hindsight_min\(式, k\)` \| 窓の最小 \|/);
  assert.match(parts.operators, /\| `\\\|` \| 2つの値の間 \| または \|\n\| `!` \| 前に置く \| 否定 \|/);
  assert.match(parts.reasons, /\| `NO_EVENT` \| まだない \|/);
  assert.throws(() => generatedParts({ schema: 1 }), /schema/);
});

test("the index's guide names only chapters the real handbook has", () => {
  const names = new Set(fs.readdirSync(path.join(realRoot, "docs/handbook")).filter(f => /^\d\d-.*\.md$/.test(f)).map(f => f.replace(/\.md$/, "")));
  for (const g of GUIDE) for (const name of g.chapters) assert.ok(names.has(name), `${g.goal}: ${name}`);
});

test("the site's pages sit at one fixed address and name the app version they match; the app keeps only the glossary", () => {
  const root = fixture({ "00-a.md": "# 最初\n\n本文。\n", "01-b.md": "# 次\n\n![Xの画面](screens/x.png)\n", "12-glossary.md": "# 用語集\n\n### 約定\n\n注文が成立すること。\n" });
  fs.writeFileSync(path.join(root, "docs", "handbook", "screens", "x.png"), "");
  const site = build({ root, out: path.join(root, "site"), site: "2026.12.11.1" });
  assert.deepEqual(site.errors, []);
  const page = fs.readFileSync(path.join(root, "site", "00-a.html"), "utf8");
  // One fixed address (no version, no "latest"): the page names the app version it matches.
  assert.match(page, /アプリ v2026\.12\.11\.1 に合わせた取説です。/);
  assert.doesNotMatch(page, /docs\/latest|docs\/v2026/);
  assert.match(page, /<link rel="canonical" href="https:\/\/quantsdig\.com\/docs\/00-a">/);
  assert.doesNotMatch(page, /画面へ戻る/);
  // The site's look (site.css) and header; no a.to-app there, which handbook.js closes a lone tab on.
  assert.match(page, /<link rel="stylesheet" href="site\.css">/);
  assert.match(page, /<header class="top">.*<a class="brand" href="\/">/);
  assert.match(page, /<span class="mark" aria-hidden="true"><svg [^>]*viewBox="0 0 16 16"><path fill="#122B40"[^>]*\/><path fill="#009985"[^>]*\/><\/svg><\/span>/);
  assert.doesNotMatch(page, /to-app/);
  assert.ok(fs.existsSync(path.join(root, "site", "site.css")));
  // A picture of a screen gets its alt text as a caption on the site.
  assert.match(fs.readFileSync(path.join(root, "site", "01-b.html"), "utf8"), /<figure><img src="screens\/x\.png" alt="Xの画面"><figcaption>Xの画面<\/figcaption><\/figure>/);
  assert.ok(!fs.existsSync(path.join(root, "app", "site.css")));
  assert.match(fs.readFileSync(path.join(root, "site", "index.html"), "utf8"), /v2026\.12\.11\.1/);
  const app = build({ root, out: path.join(root, "app"), app: true });
  assert.deepEqual(app.errors, []);
  assert.deepEqual(fs.readdirSync(path.join(root, "app")).filter(f => f.endsWith(".html")), ["12-glossary.html"]);
  assert.match(fs.readFileSync(path.join(root, "app", "12-glossary.html"), "utf8"), /<h3 id="約定">/);
  assert.throws(() => build({ root, out: path.join(root, "x"), site: "1e1ae027" }), /タグの形/);
  assert.throws(() => build({ root, out: path.join(root, "y"), site: "latest" }), /タグの形/);
});

test("a passage of a feature kept shut is left out, one of an open feature stays, and a shut word outside is a problem", () => {
  const chapter = "# a\n\n前\n\n{{only:crypto}}\n## 暗号資産の節\n\n{{ui:試算する}} で暗号資産を見ます。\n{{/only}}\n\n{{only:other}}\n開いている機能の文\n{{/only}}\n\n後\n";
  const shut = { shut: [{ feature: "crypto", words: ["暗号資産"] }] };
  const withList = (chapters, list = shut) => {
    const root = fixture(chapters);
    fs.mkdirSync(path.join(root, "docs", "release"));
    fs.writeFileSync(path.join(root, "docs", "release", "shut.json"), JSON.stringify(list));
    return root;
  };
  const root = withList({ "00-a.md": chapter });
  assert.deepEqual(run(root).errors, []);
  const html = fs.readFileSync(path.join(root, "out", "00-a.html"), "utf8");
  assert.doesNotMatch(html, /暗号資産|only/);
  assert.match(html, /前[\s\S]*開いている機能の文[\s\S]*後/);
  // Without the list nothing is shut: the passage stays and only the marker lines go.
  const open = fixture({ "00-a.md": chapter });
  assert.deepEqual(run(open).errors, []);
  assert.match(fs.readFileSync(path.join(open, "out", "00-a.html"), "utf8"), /暗号資産の節/);
  assert.doesNotMatch(fs.readFileSync(path.join(open, "out", "00-a.html"), "utf8"), /only/);
  // A label inside a shut passage is still checked against the screen.
  const label = withList({ "00-a.md": "# a\n\n{{only:crypto}}\n{{ui:消えたボタン}}\n{{/only}}\n" });
  assert.match(run(label).errors.join("\n"), /消えたボタン/);
  const outside = withList({ "00-a.md": "# a\n\n暗号資産も見られます。\n" });
  assert.match(run(outside).errors.join("\n"), /塞いだ機能 crypto の語「暗号資産」/);
  for (const [text, problem] of [
    ["# a\n\n{{only:crypto}}\n文\n", /閉じていません/],
    ["# a\n\n文\n{{/only}}\n", /対応する/],
    ["# a\n\n{{only:crypto}}\n{{only:other}}\n文\n{{/only}}\n{{/only}}\n", /入れ子/],
    ["# a\n\n文 {{only:crypto}} 文\n", /それだけの行/],
  ]) assert.match(run(withList({ "00-a.md": text })).errors.join("\n"), problem);
  assert.throws(() => run(withList({ "00-a.md": "# a\n" }, { shut: [{ feature: "Crypto" }] })), /shut\.json/);
});

test("the real handbook says nothing of a feature the handed-out build keeps shut", () => {
  const { shut } = JSON.parse(fs.readFileSync(path.join(realRoot, "docs", "release", "shut.json"), "utf8"));
  const out = tmpDir("handbook-shut-");
  const { errors } = build({ root: realRoot, out, data: () => loadHandbookData(realRoot) });
  assert.deepEqual(errors, []);
  for (const file of fs.readdirSync(out).filter(f => f.endsWith(".html"))) {
    const html = fs.readFileSync(path.join(out, file), "utf8");
    for (const { words } of shut) for (const word of words) assert.ok(!html.includes(word), `${file}: ${word}`);
  }
});
