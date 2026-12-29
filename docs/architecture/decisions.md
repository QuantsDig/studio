# 付録: 決定の索引

2026-12-12。「なぜこうなっているか」を探す時の入口。決定そのものの文と理由は Spec([docs/spec/](../spec/README.md))と [AGENTS.md](../../AGENTS.md) の、その節にある。ここは主題から節へ行くための表で、中身を写さない(写すと2か所が食い違う)。日付は、その節に書いてある決定・許可・指示の日(JST)。

- 拾い方: Spec と AGENTS.md の中の「決定」「ユーザー決定」「ユーザー許可」「ユーザー指示」「ユーザー方針」に日付が付いた所を、節ごとにまとめた(2026-12-12 の main、約150節)。日付の無い**既定**(担当が決めた技術の選択)は、この表に出ていない。
- 保ち方: 節に決定を足した PR は、主題の行が無ければ足す。週1回の文書の点検([docs/spec/README.md](../spec/README.md) の「手入れ」)で、節の番号がずれていないかを見る。
- 設計の文書(各章)の「なぜ」は、ここから探さず、その章を読む。

## A. データの取り込みと保存([data.md](../spec/data.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 日次の取得、取得元の形式、取得の実装 | 1.1、2、2.1 | 2026-10-21 〜 2026-11-05 |
| Data Plane の relation(出力の形) | 3 | 2026-10-13 |
| 日足の受け入れ、調整係数 | 4.2、4.3 | 2026-10-18、2026-10-20 |
| ドル円(日本銀行) | 4.7 | 2026-10-25 |
| 派生 store | 4.8 | 2026-10-22 |
| 決算短信、決算発表予定日 | 4.10、4.12 | 2026-10-27、2026-11-05、2026-11-08 |
| 上場廃止の通知 | 4.11 | 2026-10-29 〜 2026-11-10 |
| 為替の1分足 | 4.13 | 2026-11-23 |
| 有料データの暗号化、秘密のファイルを機械の鍵で包む | 4.14、4.15 | 2026-11-28、2026-12-02、2026-12-09 |
| 別置きの系列(政策金利、スワップ、ECB の参照レート、CFTC の建玉報告) | 4.16、4.18、4.20、4.21 | 2026-12-06、2026-12-07 |
| 信用取引残高・空売り・指数 | 4.17、4.19 | 2026-12-06 |
| 暗号資産の1分足 | 4.22 | 2026-12-10 |
| プロバイダーが宣言した relation | 4.23([provider.md](../spec/provider.md) 3.4・4.8) | 2026-12-12 |

## B. 式と母集団([dsl.md](../spec/dsl.md)、[population.md](../spec/population.md)、[feature.md](../spec/feature.md)、[time.md](../spec/time.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 言語の名前(DigScript) | dsl.md の冒頭 | 2026-12-07 |
| 分割調整の field、売買代金と時価総額、TOPIX100 相当、貸借銘柄 | dsl.md の各 field の節 | 2026-10-20 〜 2026-10-25 |
| 決算短信の field、決算発表予定日 | dsl.md の各 field の節 | 2026-10-27、2026-11-05、2026-11-08 |
| 母集団の書き方(`universe(…)`)と絞り込み(市場区分、業種・規模、価格帯) | dsl.md の各節 | 2026-11-09 〜 2026-11-18 |
| 保有の状態(`position`) | dsl.md の節 | 2026-10-24 |
| 型、関数、欠損理由、評価 | dsl.md 4、5、6、7 | 2026-10-21 〜 2026-10-25 |
| 保存した分析指標の呼び出し | dsl.md 9、feature.md 4 | 2026-10-21、2026-11-03、2026-11-09 |
| 母集団の判定と規則 | population.md の冒頭、4 | 2026-10-21 〜 2026-11-17 |
| 足(時間軸) | time.md 7 | 2026-11-17 |

## C. 売買の計算([quantity-engine.md](../spec/quantity-engine.md)、[strategy.md](../spec/strategy.md)、[costs.md](../spec/costs.md)、[signal-order-fill.md](../spec/signal-order-fill.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 判断と注文 | quantity-engine.md 4.1 | 2026-10-24、2026-10-30、2026-11-03 |
| 約定できない日(制限値幅)と出来高の上限 | quantity-engine.md 4.2a | 2026-11-10 |
| 分割・併合 | quantity-engine.md 4.5 | 2026-10-20、2026-10-24 |
| 欠損と停止、買いを出さない日、上場廃止の精算 | quantity-engine.md 4.6、4.6b、4.6a | 2026-10-22 〜 2026-11-13 |
| 配分(保有銘柄数の上限)、保有のルール、別ロットの買い増し | quantity-engine.md 4.8、4.9、4.9a | 2026-10-24、2026-11-14 |
| 評価と要約の指標 | quantity-engine.md 5 | 2026-10-24 |
| 式の型と範囲の証明、資格と候補、上場廃止の通知、保有を読む売却 | strategy.md 4.1、4.3、4.3a、4.5 | 2026-10-21 〜 2026-11-16 |
| 費用(共通) | costs.md 4.1 | 2026-10-28 |
| 合図・注文・約定の3段の責務 | signal-order-fill.md 3 | 2026-11-11 |
| 外の検査器との突き合わせ | [cross-check.md](../spec/cross-check.md) の冒頭、5 | 2026-11-10 |

## D. Strategy の保存・画面・運用([strategy.md](../spec/strategy.md)、[trading.md](../spec/trading.md)、[operations.md](../spec/operations.md)、[practice.md](../spec/practice.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 画面と操作 | strategy.md 1 | 2026-10-22 〜 2026-11-15 |
| 保存する定義、Strategy script、部品(`use`) | strategy.md 2.1、2.2、2.2a | 2026-10-31 〜 2026-11-20 |
| 最終結果、停止 | strategy.md 3.2、3.5 | 2026-10-22、2026-10-24 |
| 保存と API | strategy.md 6 | 2026-10-21 〜 2026-11-16 |
| Paper の前進と保存 | trading.md 4.1、5 | 2026-10-22、2026-10-29 |
| 運用の入力と保存、停止の通知 | operations.md 1、4 | 2026-11-13、2026-11-22 |
| 練習(しばらく入らない) | practice.md 4.4 | 2026-11-03 |

## E. 問い合わせ([qql.md](../spec/qql.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 位置づけ(下の層の検索とテンプレート) | 冒頭 | 2026-10-25 |
| 入力、測る側の列、比べる相手の指数 | 2、2.1 | 2026-10-25 〜 2026-11-17 |
| 口座の試算(portfolio) | 2.7 | 2026-11-02、2026-11-08 |
| 銘柄ごとの通し(instruments) | 2.8 | 2026-11-28 |
| 為替の足、画面の為替ビュー | 2.9、2.9a | 2026-11-25、2026-11-27 |
| 履歴(足すだけ) | 5 | 2026-11-02 |

## F. 口座・注文・プロバイダー([live.md](../spec/live.md)、[provider.md](../spec/provider.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 口座に結び付けた運用の実装の状態 | live.md 2 | 2026-11-24、2026-11-27 |
| 為替の手動注文 | live.md 4 | 2026-11-27 |
| 為替の運用の3つの形と Exit の持ち場 | live.md 5 | 2026-11-28、2026-12-05 |
| 為替の合図から注文を出す(自動) | live.md 6 | 2026-12-04、2026-12-05、2026-12-07 |
| 規格の位置づけ、履歴で取れるもの | provider.md 0、3.3 | 2026-11-23 |
| 新規と決済・預ける注文、預けた注文の値を変える | provider.md 4.6、4.7 | 2026-11-27、2026-11-28 |
| 本体が約束すること | provider.md 8 | 2026-11-25 |
| 市場に属さないデータ | provider.md 3.4 | 2026-12-12 |

## G. 動かし方・配る物・画面の AI([runtime.md](../spec/runtime.md)、[ui-design.md](../spec/ui-design.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 名前 | runtime.md 0 | 2026-11-30 |
| 操作(CLI・MCP)、MCP の Strategy 探索 | runtime.md 1、1.3 | 2026-10-21 〜 2026-11-03 |
| 配布物と配置 | runtime.md 1.1 | 2026-10-21、2026-11-22 |
| HTTP API(届く端末、リモートの入口を含む) | runtime.md 1.2 | 2026-10-21 〜 2026-12-12 |
| 画面の AI(2026-12-19 に外した) | runtime.md 1.4 | 2026-10-27 〜 2026-12-19 |
| デスクトップのアプリ | runtime.md 1.5 | 2026-10-26、2026-10-28、2026-11-24 |
| 合成データのデモ | runtime.md 1.6 | 2026-11-02 |
| 利用条件への同意 | runtime.md 1.10 | 2026-12-09 |
| 並列数と資源 | runtime.md 3 | 2026-10-20、2026-11-22、2026-11-25 |
| 画面のデザインの未決と移行 | ui-design.md 10 | 2026-11-27 |

## H. 資源・検査・進め方([verification.md](../spec/verification.md)、[AGENTS.md](../../AGENTS.md))

| 主題 | 節 | 日付 |
| --- | --- | --- |
| 入れる前の検査(手元の script、GitHub は手動) | verification.md 1 | 2026-10-27、2026-10-28、2026-12-04 |
| 計算結果の試験 | verification.md 2 | 2026-10-22 |
| メモリ、保存容量、設計の原則 | verification.md 3.1、3.2、3.3 | 2026-10-20 〜 2026-11-22 |
| Canonical は1つ | AGENTS.md 4 | 2026-11-30 |
| 不変条件 | AGENTS.md 5 | 2026-10-22 〜 2026-11-10 |
| 資源の上限(完了条件) | AGENTS.md 6 | 2026-10-20 〜 2026-11-30 |
| 変更は必要十分に(取説・既知の近似・設計文書・Spec を同じ PR で直す) | AGENTS.md 8 | 2026-11-10 〜 2026-12-09 |

## I. 既知の近似と規約([known-limits.md](../spec/known-limits.md))

近似(K の行)と規約(R の行)は、行ごとに決定の日と出どころの節を持つ。数字を読む前提を探す時は、主題の表でなくこの文書の行を直接引く。2026-12-12 の main で、決定の日が付いた行は K が9、R が30 ある。

## 出どころ

`docs/spec/README.md`、`docs/spec/data.md`、`docs/spec/dsl.md`、`docs/spec/population.md`、`docs/spec/feature.md`、`docs/spec/time.md`、`docs/spec/quantity-engine.md`、`docs/spec/strategy.md`、`docs/spec/costs.md`、`docs/spec/signal-order-fill.md`、`docs/spec/cross-check.md`、`docs/spec/trading.md`、`docs/spec/operations.md`、`docs/spec/practice.md`、`docs/spec/qql.md`、`docs/spec/live.md`、`docs/spec/provider.md`、`docs/spec/runtime.md`、`docs/spec/ui-design.md`、`docs/spec/verification.md`、`docs/spec/known-limits.md`、`AGENTS.md`。
