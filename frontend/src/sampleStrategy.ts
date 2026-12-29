/**
 * The shortest sample Strategy, opened from the home's first step ("サンプルを開く", `/strategies/new/sample`).
 * A copy of `samples/strategies/00-simple-ma-cross.json` (the desktop app saves the same file);
 * sampleStrategy.test.ts fails when the two differ. The web build bundles no file of that folder, so the content is kept here.
 */
export const SAMPLE_STRATEGY = {
  "name": "[サンプル] 25日平均の上抜けで買う（最短の例）",
  "description": "操作を覚えるための最短の例です。成績の良し悪しの見本ではありません。\n買い: 終値が25日平均を上に抜けた日（前日は25日平均以下）。売り: 終値が25日平均を下回った日。保有上限は試算の条件で決めます（5銘柄にすると、資金100万円なら1枠20万円）。\n式は3行だけなので、試算の結果と、銘柄ごとの確認のグラフ（買い・売りの印）を見比べて、どの日にどう判断したかを読むのに向いています。",
  "script": "import primary jquants.equity.daily as s\nentry(s.adj_close > rolling_mean(s.adj_close, 25) & lag(s.adj_close, 1) <= lag(rolling_mean(s.adj_close, 25), 1))\nexit(s.adj_close < rolling_mean(s.adj_close, 25))\n"
};
