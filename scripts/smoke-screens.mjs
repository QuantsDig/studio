#!/usr/bin/env node
// 入れ替えたあとの画面の検査: 配備した QRP を実ブラウザで開き、Strategy詳細に出るはずの見出しが出ることを確かめる（読み取りだけ）。
// 使い方: node scripts/smoke-screens.mjs [--base http://127.0.0.1:8000] [--strategy s29] [--version 1]
// 必要: playwright（リポジトリの依存ではない。入っていなければ、その旨を言って終わる）。終了コード 0 = すべて出た、1 = 出ないものがある、2 = 実行できなかった。
// 画面の変更があるPRの入れ替えのあと、本番で1回流す（docs/spec/verification.md §4）。
const arg = (name, fallback) => { const i = process.argv.indexOf(`--${name}`); return i > 0 ? process.argv[i + 1] : fallback; };
const base = arg("base", "http://127.0.0.1:8000").replace(/\/$/, "");

import { createRequire } from "node:module";
let chromium;
try {
  try { ({ chromium } = createRequire(import.meta.url)("playwright")); } // グローバルに入れた playwright（NODE_PATH）も見つける
  catch { ({ chromium } = await import("playwright")); }
} catch { console.error("playwright が入っていません（npm i -D playwright を別の場所で入れるか、手で画面を開いて確認してください）。"); process.exit(2); }

const listed = await fetch(`${base}/api/strategies`).then(r => r.json()).catch(e => { console.error(`${base} に届きません: ${e.message}`); process.exit(2); });
const strategy = arg("strategy", listed.strategies?.[0]?.strategy_id);
if (!strategy) { console.error("Strategy が1つもありません。"); process.exit(2); }
const versions = listed.strategies.find(s => s.strategy_id === strategy)?.versions ?? [];
const version = arg("version", String(versions.at(-1)?.version ?? 1));

const results = [];
const check = async (label, action) => {
  try { await action(); results.push([label, true]); } catch (e) { results.push([label, false, String(e.message).split("\n")[0]]); }
};

const browser = await chromium.launch();
// 携帯幅: 開いただけでは試算が走らない。見出しが出ることと、銘柄別の確認を開いたときの全銘柄の評価（読み取りだけ）を見る。
const page = await (await browser.newContext({ viewport: { width: 390, height: 900 } })).newPage();
await page.goto(`${base}/strategies/${encodeURIComponent(strategy)}/${version}`);
const seen = name => page.getByRole("region", { name }).first().waitFor({ timeout: 20000 });
await check("数量Preview", () => seen("数量Preview"));
await check("銘柄別の確認", () => seen("銘柄別の確認"));
await check("保存した定義", () => seen("保存した定義"));
await check("対象と使うもの（定義を開く）", async () => {
  await page.locator(".strategy-saved-definition > summary").click();
  await seen("対象と使うもの");
});
await check("銘柄別の確認を開くと全銘柄の評価が出る", async () => {
  await page.locator(".strategy-trace-fold > summary").click();
  await page.getByRole("region", { name: "銘柄別評価" }).waitFor({ timeout: 90000 });
  await page.getByText("買った銘柄").first().waitFor({ timeout: 90000 });
});
await browser.close();

console.log(`${base}/strategies/${strategy}/${version}`);
for (const [label, ok, why] of results) console.log(`${ok ? "ok  " : "NG  "}${label}${ok ? "" : `（${why}）`}`);
process.exit(results.every(r => r[1]) ? 0 : 1);
