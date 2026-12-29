# Feature（分析指標画面）

Featureは、データinterface（`equity_bar`、`sector33`）の上の名前付き・版付きの式である。式の文法と関数は [dsl.md](dsl.md) に従う。StrategyとQQLの式からは、保存したFeatureを名前で呼べる（[dsl.md](dsl.md#9-保存したfeatureの呼び出し)。実行前に式へ展開するため、手で書いた式と同じ計算になる）。

## 1. 画面と操作（分析指標 `/features`）

| 操作 | 入力 | 出力 |
| --- | --- | --- |
| 一覧を見る | 「非表示にした版も表示」の切替 | Featureの一覧（名前・説明・式・最新版） |
| 詳細を開く・版を切り替える | Feature、版 | 保存した式・説明と、同じPreviewのグラフ |
| 新規入力・編集 | 「計算式と使うデータ」（`input` 宣言と式） | 入力中の診断・補完・Help（[dsl.md](dsl.md#1-画面と操作)） |
| 保存 | 保存確認ダイアログで名前・説明・用途・式を確認 | `feature_id`、`version` |
| 非表示（retire） | 削除確認ダイアログ（対象名と影響を表示） | 一覧から外れる |
| Preview | 対象（銘柄、業種キー、または市場）、期間、parameter | 日ごとの値・欠損理由のグラフ、元系列、出力範囲、集計の採用・除外件数 |
| 選択日の詳細 | グラフ上の日付1つ（「当日観測された対象を確認」を開く） | その日のmember、業種キー、採用・除外件数 |
| 式からの呼び方を見る | 詳細の「式から呼ぶ」 | `名前(alias, Param=初期値)`（最新の版）と `名前@版(…)` の書き方 |

- 画面の遷移: 編集 → 詳細 → 一覧の順に戻る。保存確認・削除確認はEscape・閉じる・キャンセルで要求を送らず、入力を保つ。
- 非表示は物理削除ではない。画面でも「削除」を物理削除と説明しない。
- 通常の表示に内部IDを出さない。
- 画面はPreviewの直前の条件と結果1件だけを画面のメモリに持つ。条件を変えたら捨てる（A→B→AでAは復活しない）。保存・cacheはしない。
- 条件を変えた後に届いた古い応答は表示しない。選択日の詳細は、日付・条件の変更と画面終了で中止する。

## 2. 入力

### 2.1 保存する定義

| 項目 | 内容 |
| --- | --- |
| `feature_id` | 識別子。版をまたいで変わらない（作り方は内部扱い） |
| `version` | 正の整数。保存のたびに増える |
| source | parameter宣言、`input` 宣言、式 |
| 名前、説明、用途 | 利用者の入力 |
| 非表示 | 真偽値 |

- 保存は追記のみ。既存の版を書き換えない。
- 保存は利用者の確認（`human_confirmed`）を要求する。
- 実行時のparameter値は保存しない。Previewで省略したparameterは宣言の初期値を使う。
- **既定**: 同一性の確認に使うdigestは式の正規形のhash 1つにする。
- **既定**: 保存済みの版を評価するとき、保存したsourceを現在の型検査に通し、通らなければ `FEATURE_DEFINITION_INVALID` で拒否する（code名は提案）。

### 2.2 入力の束縛

- interfaceを実装するassetは1つずつ（`equity_bar` → `jquants.equity.daily`、`sector33` → `jquants.classification.sector33`）であり、自動で束縛する。
- 0件なら `DSL_INPUT_BINDING_UNAVAILABLE`、複数なら `DSL_INPUT_BINDING_AMBIGUOUS`（v1では起きない）。

### 2.3 Preview要求

式（または保存済みの `feature_id` / `version`）、parameter、期間（最初と最後の観測日）、表示する対象。

## 3. 出力

| 出力scope | 表示 |
| --- | --- |
| Instrument | 指定銘柄の日ごとの値と欠損理由 |
| Group | 指定した業種キーの日ごとの値。選択日の詳細でその日のmember |
| Market | 日ごとの観測母集団の集計値 |

- 集計関数（`sum`、`count`、`mean`、`group_*`）がrootのときは、日ごとに `admitted_count`（採用件数）と `excluded_count`（除外件数）を返す。全員除外はNULLと採用0件を表示する。
- `preview_output_range_hint`: 最も早い出力観測日と `warmup_observations`。暦の先頭より前の履歴が要る場合は `incomplete_prefix_seed=true` を返す。
- 元系列（`close` 等）は表示専用で、Featureの計算には使わない。
- 出力の `available_time` は各日の `decision_time` と等しい。
- 初期銘柄: 最新出力日のSでuniverse（[population.md](population.md#4-規則)）に入る銘柄から、`instrument_id` 順に選ぶ。利用者が選んだ銘柄は上書きしない。

## 4. 規則

- Previewは一時評価であり、定義・Queue・Data Planeに何も書かない。
- 同じ式・parameter・期間・Data Planeのviewからは、同じ値と欠損理由が出る。Feature PreviewとStrategy Previewは同じ評価器を使う。
- 判断時刻Dの評価に使うのは、D以前に観測された行だけである（look-ahead禁止）。読込範囲をD以前に限ることで構造的に保証し、行ごとの照合はしない。
- 必要範囲: literalとparameterは行を要しない。`lag(x,n)` はn観測前、`difference` / `pct_change(x,n)` はn+1観測、窓wはw観測、横断演算は当日の全member。例: `rolling_mean(pct_change(close,1),20)` は21観測。
- Preview開始日より前の入力は暖機として読む。暖機を表示開始に加えない。`start` を持つ関数は明示した開始点から表示する。
- 暦の先頭より前の履歴が要る評価は `DSL_INSUFFICIENT_HISTORY`、データの暦より前の日付の `start` と観測時刻に一致しない `start` は `DSL_INVALID_START`（`start=first` は暦に合わせて決まるので拒否されない） で拒否し、codeに対応した日本語の案内を表示する。
- 欠測をforward-fillで埋めない。暦の欠落は実行前のfailureとする。
- primaryの銘柄のうち、universe（[population.md](population.md#4-規則)。買付の規則3・8を使わない）に入らない日は値をNULL・`OUTSIDE_PRIMARY_MEMBERSHIP` にする。Strategyの式も同じuniverseで計算するため、同じ式はFeatureとStrategyで同じ値になる。表示する対象を減らしても計算の母集団は減らさない。例外（ユーザー決定 2026-11-09）: Strategyのprimaryのimportに `markets` を書いたとき、Strategyの式の母集団はその市場区分に絞られるので、横断関数（`rank`・`mean`・`group_*` など）を含む式はFeatureの画面の値と変わる（Featureは全市場で、`markets` を書けない。[dsl.md](dsl.md#母集団を市場区分で絞るmarkets)）。
- Featureの値はSettings（買付対象の条件）に依存しない（ユーザー決定 2026-10-21）。予算で銘柄を絞るのはStrategyの候補資格（日ごとの採否）だけである。理由: 1単元を買えるかどうかで分析指標の値が見えなくなると、高い銘柄を分析できないため。また値が予算に依存しなければ、予算の違うStrategyの間で同じ計算を共有できる。
- 選択日の詳細は、その日1日のmember・業種キー・採用・除外件数だけを返す。

## 5. 完了条件

- 配備した状態で、新規入力 → Preview → 保存 → 再訪 → 保存済みのPreview → 非表示、を画面で完走できる。

## 6. 保存とAPI（既定）

以下はすべて**既定**（ユーザー一任 2026-10-20）とする。HTTP APIの形は [runtime.md](runtime.md#12-http-api既定)。

- 保存先: `data_root/features/<feature_id>/<version>.json`（1版1ファイル。書き換えない）。非表示は同じ場所の空ファイル `<version>.hidden` で表し、版のファイルは残す。版は一時ファイルをhard linkで置くため、同時の保存が同じ版番号を取らない。
- `feature_id` は `f1`、`f2`… の連番（内部扱い。画面には出さない。URLの `/features/<feature_id>/<version>` にだけ現れる）。
- 非表示は版ごとに付ける。一覧の既定は、Featureごとに非表示でない最新版を1行出す。「非表示にした版も表示」では全版を版ごとに出す。全版が非表示のFeatureは既定の一覧に出ない。
- 用途は自由記述の1行とする。
- 保存はsourceの診断と `DSL_ADJUSTED_SCALE_OUTPUT` がないことを要求する。digestは保存時に計算して版に記録する。
- 解析の「名前・説明の下書き」: 名前はrootが関数なら `関数名（使うfield）`、それ以外は `使うfieldの計算`。説明は使うfield・出力scope・単位・parameterの既定値。画面は利用者が手で直した欄を下書きで上書きしない。
- 解析の `warmup_observations` は式の値が読む過去の観測数で、prefix関数の `start` より前に要る履歴を含まない。**既定**: 解析の `reads_from_start` は、`start` を指定したprefix関数があるかを示し、画面は「計算に必要な過去の観測」にその日からの観測も使うことを添える。画面の既定の期間は、暦の観測市場日（最後の日足の日まで）のうち最後の250日、ただし暖機が暦に収まる日から、とする。
- 初期銘柄: 最新の日足の日Sでuniverseに入る銘柄のうち `instrument_id` 順の先頭。入る銘柄がなければ初期銘柄はなく、画面は銘柄一覧の先頭を表示する。
- FeatureのPreviewはSettingsを読まない。Settingsが未設定でもPreviewできる。
- 元系列は表示する銘柄の調整前の終値（`close`）だけを返す。画面は終値と分析指標を別の段に描き、1つの段に2つの縦軸を置かない。
- **既定**（ユーザー一任 2026-10-21）: Previewのグラフは、Strategyのグラフと同じく表示する幅（px）をそのまま描画の幅にする（幅560px未満は縦軸の数値を短い形、目盛り12px。[strategy.md](strategy.md#1-画面と操作strategy-strategies) 1章）。表示した期間のすべての日で分析指標の値が分からないときは、分析指標の段に目盛りを描かず「値が出た日はありません」と書き、グラフの下に「表示したN日のすべてで値が分かりません（理由）」と見直す点（関数に渡す値の範囲、0で割る日、必要な過去の観測の長さ、銘柄・期間）を出す。
- **既定**（ユーザー一任 2026-10-21）: 編集画面の保存する情報の後に「Helpを飛ばしてPreviewへ移動」（focusしたときだけ表示）を置き、キーボードで関数Helpの挿入ボタンを経ずにPreviewへ進めるようにする（Strategyの編集画面の「Helpを飛ばして数量Previewへ移動」と同じ。[strategy.md](strategy.md#1-画面と操作strategy-strategies)）。
- **既定**: 新しい分析指標の画面で、`input` の行だけで式がまだないときは、`DSL_EMPTY_EXPRESSION` を欄の誤りとして出さず、「次の行に計算式を書いてください」の案内を出す（保存とPreviewはこれまでどおり無効）。
- 選択日の詳細のmemberは、primaryを持つ式ではその日のuniverseに入る銘柄、持たない式ではその日に宣言したすべての入力で観測された銘柄（[dsl.md](dsl.md#5-関数)）。業種キーは観測日に有効な分類行の `sector33_code`。Group出力では選んだ業種キーのmemberだけを返す。採用・除外件数と値は、その日1日を出力日としたPreviewの値である。画面は出力scopeがGroupとMarketのときに「当日観測された対象を確認」を出す。
- PreviewはService processの中で、Serviceのscheduler（[runtime.md](runtime.md#31-計算の順番schedulerp9)）のinteractiveのjobとして実行する（Strategy Previewと同じ優先度。同時の要求は順に待つ。当日の判断はこれより先に通り、掃引はこれのために止まる。**既定**、2026-10-21、P9）。動いている重い計算は3つまで（2026-11-14に1から変更。[runtime.md](runtime.md#31-計算の順番schedulerp9)）で、Serviceのpeak RSSは窓の予算と合わせて抑える。Previewと選択日の詳細はそれぞれServiceのlogへ `{"event", "outcome", "elapsed_ms", "priority", "queued_ms", "paused_ms", "pauses", "peak_rss_bytes"}` の1行を出す。
- 編集支援の補完は画面側で `input` 行と `$` 行と入力途中の語だけを読み、候補（入力interface、宣言したaliasのfield、関数、parameter）を出す。StrategyのExitとexit1の欄では `position` とそのfield（Helpの `position`）、共通宣言の `snapshot` `track` の名前（`position.snap.<名前>`・`position.track.<名前>`）も出し、共通宣言の行頭では `import`・`snapshot`・`track` を出す（2026-11-07）。意味の判定はしない。候補はTab（またはタップ・クリック）で受け付け、Enterは改行のまま（iPhoneのキーボードにはTabがなく、Enterが唯一の改行のため。VS Codeの `acceptSuggestionOnEnter: off` と同じ。ユーザー要望 2026-10-31）。Enterで候補は閉じ、矢印で候補を選び、Escapeで閉じる。

## 7. 実装状態

- 実装済み（`crates/qrp-feature`、`crates/qrp-cli` の `/api/features*`、`frontend/src/Features.tsx` ほか）: 一覧・版の切替・非表示、編集（診断・補完・Help・名前と説明の下書き）、保存確認と保存、Preview（銘柄・業種キー・市場、期間、parameter、グラフと元系列、出力範囲、採用・除外件数）、選択日の詳細。PreviewとStrategy Previewは同じ評価器（`qrp_dsl::evaluate`）を使う。
- 確認: Rustのunit / integration test（`crates/qrp-feature/tests/preview.rs`、`crates/qrp-cli/tests/feature_api.rs`）、画面のvitest、資源上限gate（[verification.md](verification.md#34-計測gate)）。
