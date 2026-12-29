# 母集団判定（qualification）

観測日Sと判断時刻Dごとに、銘柄が売買の候補になれるか（適格）を判定する。判定は2つに分かれる（ユーザー決定 2026-10-21）。

- **universe（式の母集団）**: 規則1・2・4〜6だけで決まる集合。Settingsにも単元規則の期間にも依存しない。Featureの式とStrategyの式（Filter・Entry・Exit）のprimary入力の母集団であり、`rank`・`mean`・`group_*` などの横断関数はこの集合を数える。同じ式はFeatureとStrategyで同じ値になる。ただし Strategy のprimaryのimportに `markets` を書いたとき（規則4b、ユーザー決定 2026-11-09）は、母集団がその市場区分だけに絞られ、`price` を書いたとき（規則7b、ユーザー決定 2026-11-12）は、判断日の調整前の終値がその価格帯の銘柄だけに絞られ、横断関数も市場の平均（`mkt_return` など）も絞った集合で数える。Featureは全市場のままである。universeに入らない銘柄・日の値は `OUTSIDE_PRIMARY_MEMBERSHIP` である（[dsl.md](dsl.md#6-欠損理由)）。
- **候補資格**: universeに、買付についての規則3（単元規則の適用期間）と規則8（予算）を加えたもの。Strategyの日ごとの採否（候補にするか）にだけ使い、式の評価には使わない（[strategy.md](strategy.md#43-資格と候補)）。

- **既定**（ユーザー一任 2026-10-21）: 画面・Serviceのmessage・MCPの説明では、Settingsとこの判定を「買付対象の条件」と呼ぶ（[Glossary](../glossary.md)）。本書の「母集団判定」「候補資格」はSpecとcodeの語である。

## 1. 画面と操作

専用の画面はない。次の画面の結果として現れる。

| 画面 | 現れ方 |
| --- | --- |
| データ設定 | Settings（`target_gross_budget_jpy`、`minimum_purchasable_lots`）を保存する |
| 分析指標 Preview | 初期銘柄の候補（最新出力日でuniverseに入る銘柄）。入らない銘柄の値は `OUTSIDE_PRIMARY_MEMBERSHIP`。Settingsは使わない |
| Strategy Preview | 候補資格（S）と注文資格（D）の表示、理由。Filter・Entry・Exitの値はuniverseで計算したもの（予算を超える銘柄にも値がある） |

## 2. 入力

- 観測日S、判断時刻D、Settings（評価ごとに1つのsnapshot）。
- Data Planeの `daily_market`（Sの終値）と `classification`（Sの日付の分類行）。

## 3. 出力

銘柄ごとに: 適格かどうか、理由code、確認できた事実（価格、価格の観測日、code、`product_category`、分類日、必要予算 `required_gross_jpy`、単元〔その銘柄の売買単位。既定は100〕）。

## 4. 規則

判定は上から順に行い、最初に当たった理由を返す。universeは規則3・8を飛ばして同じ順で判定し、規則6まで通れば適格とする。候補資格はuniverseの結果に規則3・8を順の位置どおりに加えたものであり、理由は従来の1回の判定と同じになる。

| 順 | 条件 | 理由 |
| --- | --- | --- |
| 0 | Strategyのprimaryに `codes` があり、Sがその名指しに入らない（最初に判定し、その銘柄の列は読まない。`codes` が無ければこの規則は無い） | `MARKET_NOT_SELECTED` |
| 1 | Sの分類行がない | `CLASSIFICATION_COVERAGE_UNAVAILABLE` |
| 2 | Sの分類行が2件以上 | `CLASSIFICATION_AMBIGUOUS` |
| 3 | Sが単元規則の適用期間（2018-10-01〜）の外 | `UNIT_RULE_OUTSIDE_APPLICABILITY` |
| 4 | 市場がJPXでない、codeが `^[0-9A-Z]{4}0$` でない、`product_category` が `"011"` でない（Strategyのprimaryの `codes` が名指しした銘柄では、`product_category` の条件を見ない。2026-12-13、[dsl.md](dsl.md#母集団を銘柄の名指しで決めるcodes)） | `UNSUPPORTED_CLASSIFICATION_UNIT_RULE` |
| 5 | `"JP_" + code先頭4文字` が `instrument_id` と違う | `CLASSIFICATION_CODE_BINDING_MISMATCH` |
| 4b | 規則4・5まで通り（価格の規則6より前に判定する）、Strategyのprimaryの `markets` が選んだ市場区分（111・112・113）に、Sの分類行の `market_code` が入らない（空・数でない値も入らない）。`markets` を書かない・3つとも書くときは判定しない。**universeの規則**（候補資格にも効く）。ユーザー決定 2026-11-09 | `MARKET_NOT_SELECTED`（適格でない・`eligible` はfalse） |
| 4c | 規則4b まで通り、Strategyのprimaryの `sectors` が選んだ業種（東証33業種のコード）に、Sの分類行の `sector33_code` が入らない（空・表にないコードも入らない）。`sectors` を書かない・33業種すべてを書くときは判定しない。**universeの規則**（候補資格にも効く）。ユーザー決定 2026-11-17 | `MARKET_NOT_SELECTED`（4bと同じ理由。適格でない・`eligible` はfalse） |
| 4d | 規則4bまで通り、Strategyのprimaryの `scales` が選んだ規模区分（`TOPIX Core30`・`TOPIX Large70`・`TOPIX Mid400`・`TOPIX Small 1`・`TOPIX Small 2`）に、Sの分類行の `scale_category` が入らない（空・表にない値も入らない）。`scales` を書かない・5区分すべてを書くときは判定しない。**universeの規則**。ユーザー決定 2026-11-17 | `MARKET_NOT_SELECTED`（4bと同じ理由） |
| 6 | Sの価格がNULL・非有限・0以下 | `PRICE_COVERAGE_UNAVAILABLE` |
| 7 | 価格の通貨がJPYでない、市場がJPXでない | `PRICE_UNIT_CONTRACT_UNAVAILABLE` |
| 7b | 規則7まで通り、Strategyのprimaryの `price` の帯（下限以上・上限以下。片側だけも書ける）に、Sの調整前の終値が入らない。`price` を書かないときは判定しない。**universeの規則**（候補資格にも効く）。ユーザー決定 2026-11-12 | `PRICE_OUTSIDE_BAND`（適格でない・`eligible` はfalse） |
| 8 | `price × 100 × minimum_purchasable_lots <= target_gross_budget_jpy`（10進で計算）。Settingsの `budget_follows_cash` がtrueの試算・Paper・QQLの実行では、予算に上限がなく（`NO_BUDGET_CAP`）、この規則は価格で外さない（下の注） | 満たせば `QUALIFIED`（適格）、満たさなければ `INSUFFICIENT_GROSS_BUDGET` |
| 9 | 規則8まで適格で、`delisting_notices` の通知がSの判断に使える（`usable_from` ≤ S、最新の行が有効）。**候補資格だけ**（universeには掛けない） | `DELISTING_ANNOUNCED` |
| 10 | 規則9まで適格で、Sに監理銘柄（確認中・審査中）に指定されている（`supervision_events` の `usable_from` ≤ S の最新の事象が指定で、有効）。**候補資格だけ**（universeには掛けない） | `SUPERVISION_DESIGNATED` |

**上場廃止の通知**（ユーザー決定 2026-11-03）: 規則9は買付についての規則で、新規・追加の購入と未約定の買い注文の候補にしない。保有は売る（[strategy.md](strategy.md#43a-上場廃止の通知)）。通知が使えるのは `usable_from` の判断日からで、それより前の判断日は後から分かった通知で除外しない。ほかの理由で不適格な銘柄は、その理由のままにする（`DELISTING_ANNOUNCED` は適格だった銘柄だけに付く）。universeは変えないので、`rank`・`mean`・`group_*` とFeatureの値は従来どおり。QQL `search` の `in_budget` にも同じ規則を掛ける。Feature Previewと `all` は掛けない。

**監理銘柄**（ユーザー決定 2026-11-10: 整理銘柄は取り込む。買うのは止め売るのは整理銘柄の指定まで待つ合意）: 規則10は買付についての規則で、新規・追加の購入と未約定の買い注文の候補にしない。保有は監理銘柄の指定では売らない（売るのは整理銘柄に指定されたとき。[strategy.md](strategy.md#43a-上場廃止の通知)）。指定・解除が使えるのは各事象の `usable_from` の判断日からで、それより前の判断日は後から分かった指定で除外しない。規則9が先に当たる（整理銘柄の指定で通知が使える銘柄は `DELISTING_ANNOUNCED`）。ほかの理由で不適格な銘柄は、その理由のままにする。universeは変えないので、`rank`・`mean`・`group_*` とFeatureの値は従来どおり。QQL `search` の `in_budget` にも同じ規則を掛ける（市場の比較相手の予算内の既定のfileは掛けない。規則9と同じ）。Feature Previewと `all` は掛けない。履歴は2022年以降の指定だけ取れる（[known-limits.md](known-limits.md) K5）。

**予算の追従**（`budget_follows_cash`。ユーザー決定 2026-10-29: ストラテジー自身の成績で積み上げた残余は使ってよい（期中に200万まで増えたなら予算は200万）。実口座のほかのお金は使わない）: オンのとき、実行（Strategy Preview・Paper・QQL）の購入候補の価格上限は固定の予算ではなく、そのStrategyの現金（初期資金と、成績・費用・税による増減）で決まる。判断日の現金で最低単元数ぶんを買えない銘柄は、事前選択（[strategy.md](strategy.md#43-資格と候補)）が外す。これで、初期資金が予算より小さいときも、増えたときも、候補は現金で買える範囲になる。Settingsの保存は固定の予算と最低単元数を持ち続け、オフのとき（Settingsに項目がない保存を含む）は今までの規則8のとおり。Paperは作成時のSettingsの値を写す（項目のない既存のPaperはオフ。結果は変わらない）。画面の結果には、予算を「資金に追従」と出す。今日の判断（`POST /api/strategies/today`）も同じ規則で候補を絞り、その日の現金には保存した固定の予算を使う（保有なし・予算ぶんの現金で判断する、今までの意味のまま）。

**明示的な価格帯との違い**（2026-11-12、ユーザーの要望: 銘柄別では区分と価格帯を使う（500〜5000のような）。区分は外に出しているので、そこに合わせる）: 規則8は、Settingsの予算（`budget_follows_cash` のときはStrategyの現金）から決まる価格の**上限**で、候補資格にだけ効き、式の評価には使わない。Strategyが自分で決める価格帯（例 500〜5000円）とは別のもので、後者はprimaryのimportの `price 500..5000`（規則7b。市場区分の規則4bと同じく**universeを絞る**）に書く。判定は判断日の調整前の終値で（規則6・8が見る価格と同じ観測）、両端を含み、下限だけ・上限だけも書ける。価格帯は定義に含まれて版で決まる（規則8はSettingsで変わる）。条件の1つとして書くだけなら、Filterに調整前の `s.close` で書く道も残る（`s.adj_close` は0以外の数と比べられない。`DSL_ADJUSTED_SCALE_LITERAL`。[dsl.md](dsl.md) 3章）が、Filterはuniverseを絞らないので、`rank` などは帯の外の銘柄も数える。`instruments` の直接経路は予算を実質なしにして規則1〜7（7bを含む）だけを通すので、規則8は効かず、価格帯は `price` の帯とFilterで決まる（`settings` を与えるエンジン経路では、与えた予算で規則8も効く）。

- 単元は既定で100株。売買単位の表（[data.md](data.md) §4.25）に行のある銘柄は、その単位で数える（2026-12-13。規則8の必要額は 価格×その銘柄の単元×最低単元数）。Strategy の実行では、期間の最後の観測市場日に効いている単位を期間の全部に当てる。行が無ければ今までどおり100株で、結果は変わらない。規則3（単元規則の期間）は表のある銘柄にも同じに掛ける。QQL `search` の `in_budget` と予算内の市場指数は、まだ100株で数える（既知の限界）。
- 規則8の `minimum_purchasable_lots` は、Strategyの実行（Preview・当日の判断・運用・QQL `portfolio`）では、その実行の値（Previewの要求・運用の作成時・`portfolio` の `settings`。予算 `target_gross_budget_jpy`・`budget_follows_cash` も同じ）を使い、Settingsの値は代わりに使わない（Previewの要求・当日の判断・Paper・練習・運用の作成・MCP `strategy_preview`・`portfolio` の `settings` はどれも省略できない。最低単元数と予算はStrategyの項目ではない。2026-11-15、[strategy.md](strategy.md#21-保存する定義)）。Strategyを持たない判定のうち、Feature Previewは買付規則を飛ばすのでSettingsを読まない。QQL `search` の `in_budget` と予算内の市場指数 `budget_*`、予算内の市場指数の既定のfile（日次バッチが先に作るキャッシュ）はSettingsの値を使う〔この預け方は で検討中〕。
- 1〜7に当たった銘柄はUNKNOWN（不明）であり、候補に含めない。falseや0に補完しない。
- 価格はSの観測そのものを使い、Sより後の値やDの値へ読み替えない。
- **候補資格（S）と注文資格（D）は別の判定**である。Strategyでは、Sの値による候補資格と、Dまでに分かった最新価格・Dの分類による注文資格を、一方を他方へ流用せずに判定する（[strategy.md](strategy.md)）。
- 暖機期間（表示開始より前の日）の資格は、値の計算に使う過去の行を削るために使わない。
- 単元規則の期間の始まりは、東証で全銘柄の売買単位が100株にそろった2018-10-01とする（ユーザー決定 2026-10-25: 規則3を外す）。Data Planeは2021-10-25からなので、今のデータでは規則3に当たる日はない。終わりは持たず、変更が分かったらSpecを更新する（既定、ユーザー一任 2026-10-20）。
- 「Sの分類行」は `effective_from` がSと一致する `classification` 行である。Sより前の行を流用しない。
- 上の継続により、規則3に当たるのはSが2018-10-01より前の場合だけである。
- 10進計算では、価格をその最短の往復10進表記として正確に掛け、予算と比べる。`required_gross_jpy` はその積を小数点以下1桁以上の10進文字列で返す（例 `"100000.0"`）。
- 現在のData PlaneはJPXの円建て株式だけを持ち、`classification` は銘柄・日ごとに1行で、`instrument_id` はcodeから作る。そのため規則2・5・7は取込を通したデータでは起きないが、判定は規則どおりに残す。
- **既定**: universeは日×銘柄の列としてまとめて計算し、要求ごとに1回だけ作る。Strategy Previewでは、Filter・Entry・Exitのどの評価にも足りる期間（暖機と `start` を含む）で1回作って共有し、候補資格はその上に期間の日だけ規則3・8を掛けて作る。規則8は2進の浮動小数で比べ、予算との差が相対1e-9以内のときだけ上の10進計算で決める（10進計算と同じ結果になる）。母集団の事前生成（Artifact）は持たない（派生store〔[data.md](data.md#48-派生store前置状態のartifact)〕もuniverseは保存しない）。資源上限を満たせない場合は、そのときに保存の要否を決める（準備はv1で作らない。[strategy.md](strategy.md#準備)）。

## 5. 完了条件

- 1日分の全銘柄で、各理由に当たる銘柄を最低1つずつ含み、予算境界ちょうどの価格を含むtestが通る（適格・理由・必要予算）。
