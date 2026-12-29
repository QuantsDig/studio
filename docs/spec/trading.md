# Trading（Paper Trading画面・日々の前進・記録）

保存したStrategyの版を、決めた開始日から毎日動かし続けて、前向きの成績を記録する。Backtest・Paper・Liveは同じエンジンで、違いは開始日と実発注の有無だけとする（ユーザー決定、[quantity-engine.md](quantity-engine.md)）。この章はPaper（実発注なし）だけを扱う。

**既定**（2026-10-24、依頼（日バッチの上に Paper を載せて前向きに検証する）による。ユーザーが変えたら従う）: 以下の形はすべて既定とする。

## 1. 画面と操作

> **画面（2026-11-12）**: Paper Trading の画面（`/tradings*`、ナビゲーション「Paper」、Strategy画面の「Paperで動かす」、一覧上のレポート表示）は撤去し、「運用」（`/operations`、`/operations/new/{strategy_id}/{version}`、`/operations/{id}`）に置き換えた（ユーザー決定: 既存Paperは消し、新しい運用管理方式のみにする）。画面の仕様は に従う。以下の一覧・作成・詳細・レポートの画面の記述は旧画面のもので、バックエンドの実装と合わせて書き換える。

- 一覧（`/tradings`、ナビゲーション「Paper」）: 作ったTradingを作った順に出す。各行は名前（Strategyの版の名前）・版・開始日・最後に記録した日・その日の資産と初期資金からの増減・保有銘柄数・翌営業日の注文数・状態（稼働中／停止）。最後の行が記録との食い違い（4.2）を持てば「過去の記録と違う日あり」を出す。
- 作成（Strategy画面の保存版の「Paperで動かす」→ `/tradings/new/{strategy_id}/{version}`）: 開始日（既定はデータの最後の日）・初期資金・手数料率・slippage・各parameterを入れる。「作成内容を確認」で内容（Strategyの版、条件、作成時のSettings〔買付対象の予算と最低単元数。最低単元数はStrategyの値、値のない版はSettingsの値〕を固定すること、実発注しないこと）を出し、「作成する」で作る。確認の前には作らない。
- 詳細（`/tradings/{trading_id}`）: 「停止する」「削除する」を置く。削除は確認（Tradingの名前と稼働中かどうか）を出してから行い、一覧へ戻る（ファイルは残る。画面からは戻せない）。
  - 「翌営業日の寄付きの注文（Sの判断）」: 最後の日Sの判断で出た、次の始値で執行される注文（売買・理由・銘柄・順位・推定数量・推定価格）。買いの株数はSの判断で決まり（Sの現金で、制限値幅の上限で買っても収まる数。4.3・4.4）、価格は次の日の始値で決まる。表の価格はSの終値を始値とみなした推定だと表に書く（4.3）。
  - 「保有（Sの終値）」: 現金・資産と、銘柄ごとの数量・終値・評価額・保有日数・取得価格・取得後の高値・段階。
  - 資産曲線: 開始日からSまで。作成日に縦の線を引き、その前は作成時の流し直し（過去）、後は前向きの記録だと分かるようにする。
  - 「日ごとの記録（新しい順）」: 記録の1行ずつ（日・資産・現金・保有数・その日の約定・翌日の注文・記録時刻とbuild）。
  - 記録と今回の流し直しが違う日があれば、警告（`role=alert`）で「Dの記録と、今回の流し直しの結果が違います」と出す。
  - Strategy画面と同じ詳細表と銘柄表示（`trading_id` で最新の結果を読む）。
  - 「停止する」: 確認の後に止める。止めたTradingは進めない。記録と最新の結果は残る。

## 2. 入力

保存する定義（作成時に1回だけ書き、変えない）: `trading_id`（`t1`, `t2`, …）、`strategy_id`、`version`、`parameters`（宣言した全parameterの値）、`from`（開始の観測日）、`initial_cash`（円、10進の文字列）、`commission_rate`（`provider` が `RATE` のときだけ使う。ほかは0）、`slippage_bps`、`provider`（[costs.md](costs.md) 3章のID。この項目のない定義は `RATE` と読み、結果は変わらない）、`settings`（作成時のSettingsの写し。`minimum_purchasable_lots` はStrategyの版の値、値のない版はSettingsの値（[strategy.md](strategy.md#21-保存する定義)）。`withholding_tax`（[costs.md](costs.md)）と `budget_follows_cash`（[population.md](population.md) 規則8）を含む。この項目のない定義は、どちらも false と読む。`max_positions`（保有銘柄数の上限。2026-11-19にStrategyの版から移した。ない定義は上限なし）も含む）、`created_at`（UTC）。

- Settingsを写すのは、後でSettingsを変えても、動いているTradingの買付対象の条件が変わらないようにするため。
- 作成の拒否はPreviewの開始前と同じ（[strategy.md](strategy.md#6-保存とapi既定)。期間は `from` からデータの最後の日まで）。買付対象の条件の4項目（`target_gross_budget_jpy`・`minimum_purchasable_lots`・`budget_follows_cash`・`max_positions`〔`null` は上限なし〕）は必須で、省略は400 `RUN_CONDITIONS_REQUIRED`。`from` がデータの最後の日より後でも作れ、データが届くまで `WAITING` になる。

## 3. 出力

### 3.1 最新の結果

前進（4.1）が作ったPreviewの一時領域。要約・資産曲線・詳細表・銘柄表示はStrategy Previewと同じ形で読める。要約は次の2つを足す（Strategy Previewの一時領域の要約にも入るが、streamの `complete` には出さない）。

- `open_orders`: 最後の日の判断で出て、まだ執行されていない注文（`order_id`、`instrument_id`、`decision_time`、`direction`、`reason`、`rank`、`estimated_quantity`、`estimated_price`）。
- `open_holdings`: 最後の日の終値での保有（`instrument_id`、`quantity`、`price`、`market_value`、`bars_held`、`entry_price`、`first_entry_price`、`high_since_entry`、`stage`）。

### 3.2 記録（journal）

前進のたびに、記録の最後の行より後の営業日ごとに1行を足す（4.1）。行は `day`（S）、`recorded_at`、`build_id`、`view`（Data Planeの版）、`cash`、`equity`、`holdings`（3.1の `open_holdings` と同じ形）、`fills`（Sの始値の約定）、`next_orders`（3.1の `open_orders`）、`restated`（4.2）。

- 記録は追記だけで、書き換えない。前向きの検証の証拠だからである。
- 任意の欄 `data_series`（2026-12-26。提供元の系列を読む `import alt` の版の前進だけ）: その前進の view で読んだ系列が持っていた物（relation・rows・last_fetched_at・last_batch・fingerprint など。QQL の結果の `data_series` と同じ形、dsl.md §3）。欄のない行は今までどおり読める。
- 最後の行が改行で終わっていなければ、書いている途中で止まった行（記録されていない）として読み飛ばし、次の追記の前に切り落とす。それより前の行が読めなければ、そのTradingは読めない（壊れている）とする。

## 4. 規則

### 4.1 前進（advance）

- 前進は、`from` からData Planeの最後の日までのStrategy Previewを、保存した条件で流し直すことである。Previewと同じ関数を通るので、同じ条件のBacktestとビットで一致する（Backtestと日バッチを分けない、ユーザー方針 2026-10-22）。
- 結果は新しい一時領域に書き、書き終えてから最新の結果と置き換える。途中で失敗しても前の結果が残る。置き換えは、前の結果を消してから置くのではなく、横（`area.old`）へ移してから新しい結果を置き、置けなければ戻す。移すのと置くのの2回のrenameの間に止まった場合は、次の前進の最初に `area.old` を戻す（ディレクトリの入れ替えを全platformで一度にする方法がないため、この2回の間だけは最新の結果がない。2026-11-05、外部レビューの指摘: それまでは消してから置いていた）。
- 最後の日が記録の最後の日より後なら、その間の営業日（記録の最後の日の翌営業日から最後の日まで）ごとに、`from` からその日までの流し直しで1行ずつ古い順に足す（`RECORDED`。足した行数を返す）。バッチが止まった日や、1回の取得で複数日が届いた日の記録も抜けない。記録が空なら最後の日の1行だけを足す（作成前の日々はBacktestであって前向きの記録ではないため）。同じなら最新の結果だけを作り直す（`UP_TO_DATE`）。追いつく日数だけ流し直しが増える。`from` が最後の日より後なら何もしない（`WAITING`）。停止したTradingは進めない（`STOPPED`）。
- 前進は、Serviceと別processのCLIも含めて1つずつ行う（`tradings/advance.lock` の `flock`）。
- 前進するのは、作成の直後（画面の要求。schedulerのinteractive・heavy）と、日次の計算（[data.md](data.md#11-日次取得既定)。派生storeの後。batch・heavy。[runtime.md](runtime.md#2-queueとworker)）である。
- 性能（**既定**）: 毎日の流し直しは期間が延びるほど遅くなる。いまは正しさの定義として全期間の流し直しを使う。前日の状態から再開する作りは次の段で入れ、全期間の流し直しとビット一致することをtestで守る。parameterが既定値でないTradingは派生storeを使えず、評価が遅い。

### 4.2 記録との食い違い（restated）

- 前進のたびに（追いつく日では、その日の流し直しごとに、それより前の行と）、記録の各行の日Sについて、今回の結果のSの資産・現金（完全一致）と保有（銘柄と株数。銘柄順に並べて比べる）を比べる。最初に違った日を、足す行の `restated`（`day`、`recorded_equity`、`recorded_cash`、`equity`、`cash`、`holdings_differ`）に書く。今回の結果にその日がなければ `equity`・`cash` はnull。
- 記録の最後の日と同じ日までの流し直し（`UP_TO_DATE`）は行を足さないので、書く行がない。画面・一覧・夕方のレポートが見る `restated` は、行に書かれた値ではなく、**最新の結果と記録の各行をいま比べた**最初の食い違い（`TradingStore::restated_now`。最新の結果がなければなし）とする。最新の流し直しが記録を再現していれば消える。行の `restated` は、その行を足した流し直しの記録として日ごとの表に残る（2026-11-05、外部レビューの指摘: それまでは同じ最終日の再計算で食い違いを見つけても、ログにしか出なかった）。
- 起こりうる理由: 再受領で値が変わった日（[data.md](data.md)）、計算を変えたbuild。古い行は直さない。

### 4.3 翌営業日の注文の推定

- 最後の日Sの判断で出た注文の買いの株数はSで決まり（4.4）、価格は次の始値で決まる（[quantity-engine.md](quantity-engine.md#44-失効と期末)）。画面に出すため、エンジンの写しで、Sの終値を翌営業日（暦の次の営業日。暦がまだ届いていなければ次の平日）の始値とみなして寄付きを1回動かし、その数量・価格（slippage込み）を推定として出す。本物のエンジンの状態は変えず、結果・記録の他の値に影響しない。
- 現金が足りず1単元も買えない候補は、推定でも注文に出ない（飛ばす。[quantity-engine.md](quantity-engine.md#48-配分保有銘柄数の上限2026-10-24)）。
- 推定と実際の差（寄付きの気配、ギャップ）は、次の行の `fills` で分かる。

### 4.4 brokerの規則（provider）

- 結果を変えるbrokerの規則は、brokerごとの定義（provider）に置く。数量エンジンが持つのは「数量をDで決める」ことと「1単元の拘束額」の計算だけで、どの額を拘束するかはproviderが決める（ユーザー指摘 2026-10-24: 拘束額は provider 側で決める）。試算・Paper・当日の判断は、Liveで使うproviderの規則で数量を決める。
- 立花証券 e支店（`crates/qrp-strategy/src/providers.rs`。provider一覧は [costs.md](costs.md) 3章）: 成行の買いは「制限値幅の上限 × 株数 ＋ 手数料・消費税」を現物買付可能額から拘束する（[取引ルール](https://www.e-shiten.jp/TorihikiRule/rule/order-op.html)）。手数料は、providerが `RATE` なら `commission_rate` で近似し（消費税は別に数えない）、`TACHIBANA` なら1注文の約定代金による段階表（税込）で数える。
- **未確認**: 寄付前に出した売り注文の見込み代金が、買付可能額に入るか。確認できるまでは入らないものとし、Dの現金だけで数量を決める。

## 5. 保存（既定）

- data rootの `tradings/advance.lock`（前進の排他）と、`tradings/t<n>/` に、定義 `1.json`（作成時に1回だけ書く）、`stopped`（停止の時刻。1回だけ書く）、`journal.ndjson`（追記してfsync）、`area/`（最新の結果）を置く。
- 消さない。消すときはユーザーの承認による。例外として、Strategyの削除（[strategy.md](strategy.md#6-保存とapi既定)、ユーザー決定 2026-10-29）はそのStrategyを指すTradingも一緒に消す: Paper1本の削除（6章の `POST /api/tradings/{id}/delete`）と同じ `tradings/t<n>/deleted`（時刻）の印を置き、定義・記録・最新の結果はディスクに残す。削除したTradingは一覧に出ず、`GET /api/tradings/{id}` は404 `TRADING_NOT_FOUND`、日次取得の後の前進もしない。印を外す操作はない（物理削除と同じく、ユーザーの許可を取って行う）。

## 6. HTTP API（既定）

| method と path | 入力 | 応答 | 規則 |
| --- | --- | --- | --- |
| `GET /api/tradings` | なし | `{"tradings": [定義 + "name" + "stopped_at" + "last"]}` | `last` は記録の最後の行の要約（`day`、`equity`、`cash`、`holdings`・`next_orders` の件数）と、最新の流し直しが記録と食い違う最初の日 `restated`（4.2。行に書かれた `restated` ではない） |
| `POST /api/tradings/{id}/delete` | `{"human_confirmed": true}` | `{"deleted": id}` | `human_confirmed: true` がなければ400 `HUMAN_CONFIRMATION_REQUIRED`。Tradingがない（削除済みを含む）と404 `TRADING_NOT_FOUND`。Tradingのdirectoryに `deleted`（時刻）を置く（保存は追記のまま。ファイルは消さず、番号も使い回さない）。一覧・詳細・日次の前進・レポートから外れる（2026-10-29、ユーザー報告: ペーパーの削除ができない） |
| `POST /api/tradings` | `{"strategy_id", "version", "parameters"?, "from", "initial_cash", "commission_rate", "provider"?, "slippage_bps", "account_spec"?, "human_confirmed": true}` | 詳細 | `account_spec`（任意。口座の仕様。`{"proceeds": "same_morning"}` で売りの代金を同じ朝の買いに使う。`{"kind": "margin", "interest_rate": 0.028}` で信用の買い建ての口座（[quantity-engine.md §4.1b](quantity-engine.md#41b-信用の買い建ての口座account_speckind-margin2026-12-13)）。`{"margin": true, "max_leverage": 2.0}` のように書くと、率と金利を取引先（`provider`、または `from`。`from` には承認済みのプロバイダーの名前も書け、その `spec` の `account_rules` から取る）の宣言から取る（quantity-engine.md §4.1c）。省略は今までの口座。`settings.account_spec` に保存し、既定のときは書かない。[quantity-engine.md §4.1a](quantity-engine.md#41a-口座の仕様account_spec2026-12-13)。知らない項目・値は400 `INVALID_TRADING`）。`human_confirmed: true` がなければ400 `HUMAN_CONFIRMATION_REQUIRED`。版がなければ404 `STRATEGY_NOT_FOUND`。作ってから前進する。前進の失敗はTradingを消さず、詳細の `latest` がnullになる 合成データの間は409 `DEMO_ACTIVE`（[runtime.md](runtime.md#16-合成データのデモ)） |
| `GET /api/tradings/{id}` | なし | 定義 + `journal`（古い順）+ `restated`（最新の流し直しが記録と食い違う最初の日。なければnull。4.2）+ `latest`（3.1の要約、資産曲線、`open_orders`、`open_holdings`、`trades`〔取引の集計。[strategy.md](strategy.md) 3.2。2026-11-19〕。まだなければnull） | なければ404 `TRADING_NOT_FOUND` |
| `POST /api/tradings/{id}/stop` | `{"human_confirmed": true}` | 詳細 | 2回目は最初の時刻を保つ |

- 詳細表と銘柄表示は `POST /api/strategies/preview/details` と `/instrument` に `preview_id` の代わりに `trading_id` を渡す。なければ404 `TRADING_NOT_FOUND`、まだ前進していなければ409 `TRADING_NOT_ADVANCED`。

## 7. 完了条件

- 前進の結果が、同じ条件のPreviewと一致する（要約・資産曲線・注文）。
- 新しい営業日ごとに記録が1行ずつ増え、同じ日では増えない。何日か止まった後の前進は、毎日進めたときと同じ行を足す。
- 書きかけで切れた最後の行は読み飛ばされ、次の追記で切り落とされる。
- 記録した日の値が変わると、次の行が `restated` を持ち、古い行は変わらない。
- 停止・未着（`WAITING`）は進めない。
- 日次の計算がTradingを最後の日まで進める。
- 日次の計算がDの夕方のレポートを1つだけ作り、設定した送り先に送る。資格情報は応答に出ない（8）。
- 確認: `crates/qrp-strategy/tests/trading.rs`、`crates/qrp-cli/tests/strategy_api.rs`（作成から停止まで）、`crates/qrp-cli/src/worker.rs` のtest（日次の計算による前進）、`frontend/src/Operations.test.tsx`、`crates/qrp-cli/src/notify.rs` のtest（LINEのpush・SMTP・資格情報）、`frontend/src/Setup.test.tsx`（通知の設定）。

## 8. 日次レポートと通知

- **指示**（ユーザー 2026-10-27）: 朝夕にリポートが欲しい。朝は口座残高、昨日の注文内容、今日の注文内容、Live の成績表サマリー、ペーパーの順位表サマリーあたり。Line、メールの通知もつけたい。
- いまはLiveがないので、Paperの夕方のレポートだけを作る。朝のレポート（口座残高・前日の約定・当日の注文と、発注までの取り消し・変更）はLiveと一緒に作る（9）。
- 以下この節は**既定**（2026-10-27）。

### 8.1 夕方のレポート

- 日次の計算で、Tradingの前進（4.1）の後に、Data Planeの最後の日Dのレポートを1つ作る。同じDのレポートがすでにあれば作らず、送らない（同じ日に2回通知しない）。
- 中身（textだけ。LINEとメールで同じ文。スマートフォンの1画面に収まる行数を目安にする）:
  - 見出し: Dと曜日、比べる相手のDの1日の騰落（`market` の等加重〔市場〕と、Settingsの予算の等加重〔予算内〕。[qql.md](qql.md#21-測る側の列measure) のbenchmarkと同じ値）。
  - 順位: 稼働中のTradingを、初期資金からの増減率の大きい順に並べる。各行は順位・`trading_id`・名前と版・初期資金・Dの資産・前日比（記録の1つ前の行との比。1行目なら初期資金との比）・初期資金からの増減・保有銘柄数。
  - Dの約定と、翌営業日の注文: Tradingごとに、売買・銘柄コードと名前・株数（注文は推定の株数）。なければ「なし」。
  - 注意: 記録の最後の行が `restated` を持つTrading、記録の最後の日がDより前のTrading（前進の失敗・`WAITING`）、Dの保有に `unquoted_holdings` があるTrading。なければ「なし」。
- 保存: data rootの `reports/<D>.json`（`day`、`created_at`、`text`、`sent`〔通知の結果、8.2〕）。消さない。
- 画面: Paper一覧（`/tradings`）の上に、最新のレポートの本文と通知の結果を出す。
- 画面（2026-11-18、ユーザー指示: 叩き台として、今作っている通知が見られる口だけ）: Paper一覧の撤去（2026-11-12）のあとは、データ設定（`/setup`）の「通知」の項に「最新のレポートを見る」を置き、`GET /api/reports/latest` の本文・作成の時刻・送信の結果（LINE・メール。`sent` が空なら「送信の記録はまだありません」）を読み取り専用で出す。過去日の切り替えと、LANへの公開はしない。日次レポート画面（`/api/live-report`）ができたら置き換える。

### 8.2 通知（LINE・メール）

- 作ったレポートを、設定してある送り先すべてに送る。設定していない送り先は `NOT_CONFIGURED`、送れたら `SENT`、失敗はerror code（`LINE_HTTP_<status>`、`LINE_UNREACHABLE`、`MAIL_FAILED`）を `sent` に書く。送るのは日ごとに多くて1回（at-most-once）: レポートは送る前に保存し、保存したDは作り直しも送り直しもしない。そのため送信の途中でServiceが止まった日や、送れなかった日は届かない（翌日のレポートで続ける。失敗はServiceのログと画面の結果に出る）。送信は計算の枠（[runtime.md](runtime.md#3-並列数と資源)）の外で行い、遅い送り先が計算を待たせない。
- LINE: Messaging APIのpush（`POST https://api.line.me/v2/bot/message/push`、textの1通。5,000文字を超えたら切って、切ったことを書く）。LINE Notifyは2025-03-31に終わったので使わない。資格情報は `credentials/line`（`channel_access_token` と送り先の `to`〔ユーザーID〕のJSON）。
- メール: SMTP（port 465はTLS、それ以外はSTARTTLS。どちらも暗号化しない接続では送らない）。資格情報は `credentials/mail`（`host`、`port`、`username`、`password`、`from`、`to` のJSON）。件名は「QRP <D> 夕方のレポート」。
- 資格情報は他の鍵と同じく本人だけが読めるfileに置き（[runtime.md](runtime.md#4-data-root)）、画面・応答・ログに出さない。
- 画面: データ設定（`/setup`）の「通知」で、LINEとメールの資格情報を入れ、設定の状態（`CONFIGURED` / `MISSING` / `NOT_PRIVATE`）を見て、「テスト送信」で1通送る。
- HTTP API:

| method と path | 入力 | 応答 | 規則 |
| --- | --- | --- | --- |
| `GET /api/reports/latest` | なし | `{"report": {"day", "created_at", "text", "sent"} \| null}` | |
| `GET /api/notify` | なし | `{"line": 状態, "mail": 状態}` | 資格情報は返さない |
| `PUT /api/notify/line` | `{"channel_access_token", "to"}` | `GET /api/notify` と同じ | 空・空白や制御文字を含む値は400 `INVALID_NOTIFY_LINE` |
| `PUT /api/notify/mail` | `{"host", "port", "username", "password", "from", "to"}` | 同上 | 欠け・不正なアドレスは400 `INVALID_NOTIFY_MAIL`。パスワードの半角空白は取り除く（Gmailのアプリパスワードは4文字ずつ空白で区切って表示されるため） |
| `POST /api/notify/test` | `{"channel": "line" \| "mail"}` | `{"outcome": "SENT"}` | 未設定は409 `NOTIFY_NOT_CONFIGURED`、送れなければ502でerror code |

- testだけの差し替え: Serviceの起動時に環境変数 `QRP_TEST_LINE_BASE`（`http://127.0.0.1:<port>/` だけ）でLINEのbase URLを、`QRP_TEST_SMTP`（`127.0.0.1:<port>` だけ）でメールの送り先を、暗号化しない手元のserverに置き換える。
- 未確認: 実際のLINE・SMTPに対する動作（利用者の資格情報で初回に確かめる）。

## 9. まだ作らないもの

- 前日の状態からの再開（4.1の性能）。
- MCPの読み取りtool（Tradingの一覧・記録）。
- 場中の逆指値・場中データ、Live（broker接続・実発注）。
- 口座の実残高との突き合わせ。
- 朝のレポート（Liveと一緒に作る）。
