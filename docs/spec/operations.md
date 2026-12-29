# 運用（Operations: 仮想口座の運用の画面API・日次の前進・停止の通知）

保存したStrategyの版を、決めた開始日から、その運用専用の仮想口座で毎日動かし続けて記録する（2026-11-24 から、QRPの口座に結び付けた運用もある。作成の検査・台帳・夜の注文案は [live.md](live.md) 3章）。Paper Trading（[trading.md](trading.md)）の後継で、前進の中身は同じ `advance_run`（同じ定義なら記録はビットで一致する）。この章は**いま実装した範囲**（仮想口座・API・日次の前進・停止の通知）を書く。実口座・台帳（order/fill/void）・口座の別帳簿・予算の変更は未実装で が行き先を決めている。

## 1. 入力と保存

`operations/o<n>/` に置く（追記だけ。番号は再使用しない）。

- `1.json`: 作成時の定義（書き換えない）。`operation_id`、`name`（任意）、`strategy_id`、`version`、`parameters`、`from`、`account`（`kind: virtual`、`initial_cash`）、`commission_rate`・`slippage_bps`・`provider`・`settings`（[trading.md](trading.md) §2 と同じ）（作成の本文に `add_buy`（`forbid`/`merge`/`lots`）・`reserve_ratio`（0以上1未満）を足すと、`settings` に同名の項目が入り、その運用は上限を持たない保有ルールで動く。ないものは従来どおり。[quantity-engine.md](quantity-engine.md#49-運用の保有ルールadd_buyreserve_ratio2026-11-14) §4.9）、`budget_jpy`（初期資金と同じ）、`reinvest`（true）、`priority`（1）、`created_at`。
- `settings.ndjson`: 設定の変更の履歴。1行 `{n, at, effective_from, changes: {field: [前, 後]}, source, memo}`。`source` は `manual`（頼まれた変更）か `created`（運用の作成時に書く変更。いまは `follow` だけ）。**効力日は次の判断日**（記録済みの日へ遡らない。`created` の効力日は運用の開始日）。
- `stopped` / `deleted`: 停止・削除の時刻。停止は一方通行（仮想口座は再開できない）。削除は印だけでファイルは残る。
- `versions.ndjson`（2026-11-14、運用がStrategyの最新に追従するための土台。追記だけ。1行 `{n, from, version, source, saved_at?, wanted_version?, code?, message?, at, build_id}`）: 判断日 `from` からその `version` で動く、という再実行の入力。日の版 = `from` がその日以前の最後の行、行がなければ `1.json` の `version`。**ないファイルは「全日、定義の版」と読む**ので、これより前に作った運用は何も書き換えない。`source` は `created`・`follow`・`fallback`（新しい版が動かず直前の版で続けた）・`migration`。**前進は日ごとの版で回る**: 前進（`advance_operation`）は版の一覧（最初の行が運用の初日より後なら、その前は定義の版）を `preview_versions` に渡し、各日をその日の版で決める（役割とExit・exit1・trackの保有側）。版が1つの運用は従来の試算と同じ結果（ビット一致）。**構造が同じ版どうしだけ**切り替えられる（列・snapshot・track・Exit/exit1の項数・配分・市場限定。**Entryしきい値は版ごとに違ってよい**で、各日はその日の版のしきい値で決める。違うと `STRATEGY_VERSION_STRUCTURE_DIFFERS` で前進せず、記録も増えない）。売り理由の文字列は最後の版のもの。**追従の規則**（2026-11-19）: `settings.ndjson` の `follow`（効力日以後の判断日。`changes: {follow: [前, 後]}`）がオンの運用だけ、前進のとき、まだ記録していない判断日を古い順に見て、その日の版 = 「その日の18:00 JST（= 09:00 UTC）より前に保存した版のうち番号が最大のもの」（hiddenは無視、`saved_at` だけで決まる）がいま効いている版より新しければ、その日を走らせる**前に**行を足す（途中で止まっても行は入力として残る）。動くなら `follow`（`saved_at` つき）、動かない（script・Featureの展開・parameterの束縛・構造のどれか）なら `fallback`（いま効いている版のまま、`wanted_version`・`code`・`message`）で、同じ版を同じ原因で待つ間は1回だけ書く。最新の行が `fallback` のあいだ、一覧の `wanted_version` にその版が出る。**使っている値が外れる切り替えは待つ**（2026-11-22、ユーザーの懸念: パラメータの入れ替えは気をつけないといけない）: いま効いている版が宣言していて新しい版が宣言しない名前の値を運用が持つとき（parameter の改名・削除。改名は古い名前の値が使われなくなり新しい名前に既定値が入る）、追従は切り替えず `fallback`（`code: OPERATION_PARAMETER_DROPPED`、`message` に名前）で待つ。いま効いている版がすでに読まない値（前の切り替えで外れた値）は妨げない。人が対応を確かめて切り替える（`POST /api/operations/{id}/switch`）と、効力日から最新の版の行 `source: "manual"` を足す（追従のオン・オフによらない。外れる値は履歴に残り、その日から使われない）。**追従の入口**（ユーザー決定 2026-11-22: 基本は変えたい（最新に追従させたい）。調整は意図的にやる。運用の登録し直しは手順が重い）: 運用の作成の既定は追従（`POST /api/operations` の `follow`、省略は true。作成時に `source: "created"` の変更を開始日の効力で書く）。作った後は `POST /api/operations/{id}/settings` の `follow` で切り替える（オフは、いま効いている版のまま続ける。オンに戻すと、効力日以後のまだ記録していない判断日から上の規則で決める）。CLIは `qrp operation status`・`qrp operation follow <id,id,…|all> <on|off> [--from <日>] --yes`・`qrp operation check <id,id,…|all>`・`qrp operation switch <id> [名前=値 …] --yes`（Serviceの同じAPIを呼ぶ。`all` は停止していない運用）。追従は新しい版への切り替えだけで、いま効いている版より古い版へは戻さない（作成時に選んだ版より前に保存した版には切り替わらない）。2026-11-22 より前に作った運用には `follow` の変更がないので、切り替えるまで「全日、定義の版」のまま（何も書き換えない）。保存形式は 2026-11-19 のまま（`settings.ndjson` の `follow` と `versions.ndjson`。足したのは入口と、文字列の値 `settings.ndjson` の `source: "created"`・`versions.ndjson` の `source: "manual"`・`code: OPERATION_PARAMETER_DROPPED` だけ）。
- `journal.ndjson` / `area/`: 前進の記録と最新の結果（[trading.md](trading.md) §3）。`degraded.ndjson`: 判断が止まって「買いを出さない日」にした日（[quantity-engine.md](quantity-engine.md) 4.6b）。`status.json`: 最後の前進の終わり方（`ok`／`stopped`、止まった日・コード）。

## 2. HTTP API

書き込みは `human_confirmed: true` が要る（なければ400 `HUMAN_CONFIRMATION_REQUIRED`）。金額は文字列の10進数（`journal` だけは [trading.md](trading.md) §3.2 どおり数値）。判定の語・ラベル・しきい値は返さない。

- `GET /api/operations`: `{operations: [行…]}`（番号順、削除済みは出さない）。
- `GET /api/operations/{id}`: 行＋`journal`（古い順）・`restated`・`latest`（[trading.md](trading.md) §6 の詳細と同じ）・`settings_history`・`versions`（版が変わった日の一覧 `[{n, from, version, source, …}]`。記録がなければ作成時の版の1行 `created`）。注文・保有・取引・寄与の表は Strategy の詳細API（`/api/strategies/preview/details` と `/instrument`）に `preview_id` の代わりに `operation_id` を渡して読む（なければ404 `OPERATION_NOT_FOUND`、まだ前進していなければ409 `OPERATION_NOT_ADVANCED`）。`trading_id` の入口はPaper撤去で消える。
- `POST /api/operations` `{strategy_id, version?, follow?, parameters, from, name?, account: {kind: "virtual", initial_cash}, budget_jpy?, reinvest?, batch_enabled?, commission_rate, slippage_bps, provider?, withholding_tax?, target_gross_budget_jpy, minimum_purchasable_lots, budget_follows_cash, max_positions, position_budget}`: `version` を省略するとそのStrategyの最新の版（番号が最大の版。hiddenを含む、追従の規則と同じ）。`follow`（省略は true）がtrueなら開始日からStrategyの最新に追従し、falseなら `version` のまま動く（真偽値でなければ400 `INVALID_OPERATION`）。検査は Preview と同じ（`from` から最後の日まで、`target_gross_budget_jpy`・`minimum_purchasable_lots`・`budget_follows_cash`・`max_positions`（保有銘柄数の上限。1以上の整数か `null`=上限なし。2026-11-19にStrategyから移した）は必須で、省略は400 `RUN_CONDITIONS_REQUIRED`。`max_positions` は設定の記録 `settings.max_positions` に持つ。`position_budget`（1銘柄あたりの予算、円。1以上の整数か `null`=なし。[quantity-engine.md](quantity-engine.md) §4.8b、2026-11-24）も必須で、キーがなければ400 `RUN_CONDITIONS_REQUIRED`（`null` と省略を区別する）。数のときだけ `settings.position_budget` に持ち、`add_buy`・`reserve_ratio` と一緒には指定できない（400 `RUN_POSITION_BUDGET_WITH_HOLDING_RULE`）。作ったあとは変えられない。保有ルール `add_buy`・`reserve_ratio` と一緒には指定できない〔400 `RUN_MAX_POSITIONS_WITH_HOLDING_RULE`〕、合成データ中は409 `DEMO_ACTIVE`）。作って最後の日まで前進（interactive・heavy）し、詳細を返す。`account.kind: "real"` は409 `REAL_ACCOUNT_NOT_READY`。いまの段階では予算は口座の初期資金と同じ額・利益は再投資だけなので、`budget_jpy` が違う、`reinvest: false`、`batch_enabled: false` は400 `OPERATION_SETTING_NOT_SUPPORTED`。
- `POST /api/operations/{id}/switch/check` `{parameters?}`: 最新の保存（番号が最大の版）へ切り替えたときの parameter の対応を返す。何も書かない。`{operation_id, version, latest_version, saved_at, newer, runnable, code, message, carried, dropped, filled, needs_approval}`: `newer` はいま効いている版より新しい保存があるか（なければ以下は空）、`runnable` は新しい版が動くか（動かなければ `code`・`message`。構造の違い・束縛の失敗など）、`carried`（そのまま引き継ぐ値）・`dropped`（いま効いている版が使っていて新しい版が宣言しない値）・`filled`（新しく宣言された名前と宣言の既定値）は `[{name, value}]`、`needs_approval` は `dropped` が空でない（追従だけでは切り替わらない）。`parameters`（`{名前: 値}`）は新しい版の名前に入れる値で、新しい版が宣言しない名前は400 `OPERATION_PARAMETER_REJECTED`。
- `POST /api/operations/{id}/switch` `{parameters?, human_confirmed: true}`: 最新の保存へ、次の判断日から切り替える（上の確認を見た人の操作）。`parameters` の値と、与えなかった新しい名前の既定値を設定の履歴（`source: "manual"`）に足し、`versions.ndjson` に `source: "manual"` の行を足す。新しい保存がない・停止済みは409 `OPERATION_SWITCH_REFUSED`、新しい版が動かなければその `code` で400（何も書かない）。詳細を返す。
- `POST /api/operations/{id}/settings` `{budget_jpy?, reinvest?, batch_enabled?, priority?, parameters?, follow?, effective_from?, memo?}`: 指定した欄だけを変えて履歴に足す。`follow` は追従のオン・オフ（§1 `versions.ndjson` の追従の入口）。`effective_from`（`YYYY-MM-DD`）は効力日を次の判断日より後の日にするときだけ指定する（次の判断日より前は400 `OPERATION_SETTING_INVALID`、日付でなければ400 `INVALID_OPERATION`。省略は次の判断日）。`parameters` は `{名前: 値}` で変える名前だけ（効力日は次の判断日）。いま効いている版が宣言する名前で、その値で版が束縛できなければ400 `OPERATION_PARAMETER_REJECTED`（理由つき、何も足さない）。`batch_enabled: false` は停止、停止済みへの `true` は409 `CANNOT_RESUME_VIRTUAL`。予算・再投資の変更は400 `OPERATION_SETTING_NOT_SUPPORTED`（実行がまだ読まないため）。変えるものがなければ何も足さない。
- `POST /api/operations/{id}/stop`: `batch_enabled: false` と同じ動作。記録と最新の結果は残る。
- `POST /api/operations/{id}/delete`: 一覧・前進から外す。日バッチの対象（未停止）は409 `OPERATION_ACTIVE`。

- Strategyの削除（`POST /api/strategies/{id}/delete`）は、日バッチの対象（未停止）の運用があるあいだは409 `STRATEGY_IN_USE`（応答に `operations: [{operation_id, name, account_kind, batch_enabled}]`）。運用は連鎖で削除しない。停止した運用は削除を妨げず、元の版を読める（削除済みのStrategyの版は読める）。

行の項目: `operation_id`、`created_at`、`name`、`strategy_id`、`version`（いま効いている版。追従の行がなければ作成時の版）、`wanted_version`（動かなかった新しい版。追従がオンで、最新の版の行が `fallback` のときだけ、それ以外はnull）、`follow`（Strategyの最新に追従するか。いまの設定）、`strategy_name`、`parameters`、`from`、`account`（`kind`、`account_id: null`、`label`、`initial_cash`）、`batch_enabled`、`stopped_at`、`can_resume`（常にfalse）、`budget_jpy`、`reinvest`、`priority`、`settings_version`、`provider`、`commission_rate`、`slippage_bps`、`settings`、`effective`、`book`、`last`、`state`、`notice`。

- `state`: `STOPPED`（停止済み）、`WAITING`（記録がまだない）、`RUNNING`。**前進の失敗は `state` に混ぜない**（`notice` が持つ）。
- 詳細画面の停止後の表示（画面。2026-11-18、停止後も翌営業日の注文が停止前のまま残る、という指摘）: 停止した運用（`batch_enabled` が偽）は、日バッチの対象外で夕方のレポートにも出ない。画面は、最後の記録の注文を「翌営業日の寄付きの注文」でなく「停止時点の注文案（日付 の判断）」の見出しで残し、「この運用は停止しているため、更新されません。」を1行添える。実効予算の見出しにも「・停止中」を添える。記録の中身は変えない。
- `effective`・`book`: 記録の最後の行から。`effective` は式の材料（`operation_cash`、`held_cost`〔取得価格×株数の近似。費用は含まない〕、`usable`、`account_available`〔仮想口座は台帳の現金〕、`earlier_in_order`、`effective`、`smaller_side`）で、記録がなければnull。どちらが小さいかは事実であって判定ではない。
- `notice`: §4。なければnull。

## 3. 日次の前進

日次計算の「Paperの前進」の段の次に、`batch_enabled`（未停止）の運用を1つずつ最後の日まで進める（batch・heavy）。1つが止まっても他は進める。ログは1運用1行の JSON（`event: operation_advance`、`outcome`、`day`、`recorded`、`elapsed_ms`、止まったら `error`）。前進は `operations/advance.lock`（`flock`）で、Serviceと別processのCLIも含めて1つずつ。

## 4. 停止の通知（A9-7）

前進が最後の日まで届かなかったとき、その事実を画面の注意欄と朝のレポートに**そのまま**出す。`notice` は `{operation_id, stop, degraded}`:

- `stop`: `{day, code, message, in_decision, last_success_day, at, next_check}`。`day` は止まった観測日、`last_success_day` は記録の最後の日、`next_check` はコードごとの固定の1行（手で何を確かめるか。未知のコードは `/rules` とログを指す）。
- `degraded`: 判断が止まって買いを出さずに先へ進んだ日の一覧（古い順）`{day, code, message}`。

保有の係数の行が欠けた日は、係数1として続けず、前進を止める（ユーザー決定 2026-11-13、[known-limits.md](known-limits.md) K14）。止めた日と原因を、ここで見せる。

## 5. 夕方のレポート

夕方のレポート（[trading.md](trading.md) §8.1）は、Paperの代わりに、日バッチの対象の運用（未停止）を読む。順位・約定・翌営業日の注文は運用の `operation_id` で出す。「注意」には、§4 の `notice` をそのまま足す: 前進が止まった日・コード・メッセージ・直前の記録の日・手で確かめる1行と、買いを出さずに進めた日の件数・期間・最後の原因。判定の語は付けない。レポートの作成と送信を止めるのは本番入替①のとき（Paperの撤去と同時）で、それまでは続く。

- **レポート画面 `/report`**（2026-11-20、ユーザー要望: ライブの注文予定が見える。そこにグラフもつけたい。画面だけで、APIと保存形式は変えない）: 日バッチの対象の運用（`batch_enabled` が真で停止していない）ごとに、最後の記録の日の判断による「次の営業日の寄付きの注文」（運用詳細と同じ表）と、注文のある銘柄のチャートを出す。チャートは `POST /api/strategies/preview/instrument`（`operation_id`）の価格から、分割調整済みのローソク足の直近120営業日、この運用の約定の印、注文の概算価格の破線。各銘柄は注文の行（売買・株数・理由・概算価格）を添える。1つの運用で最初の8銘柄を出し、残りは押すと出す。判定の語は付けない。上部ナビとホームから入る。
  - 決算発表の予定日の節（`POST /api/earnings-calendar`。直近（向こう一月位）の短信予定日と銘柄も欲しい、という要望）: 運用の最後の記録の注文・保有の銘柄の予定日を日付順の表（予定日・銘柄・決算〔第1〜第3四半期・本決算〕・最後の日からの営業日・「注文あり／保有中」）で出し、期間に予定日のない銘柄は名前だけ並べる。「全銘柄の予定日」は折りたたみで、開いたときに初めて読む（200件ずつ）。基準の1行（予定日は <データの最後の日> までに公表されたもの〔今日の○日前〕）を常に添える。判定の語は付けない。読みに失敗したらその節にだけ理由を出す。
- **レポートの読み口 `GET /api/live-report`**（2026-12-07、依頼（運用リポートのてこ入れ）の段1。**既定**。読むだけで、保存の形は変えない）: 画面が運用ごと・口座ごとにAPIを何本も呼んで組んでいた内容を、1回の読み取りで返す。夜の前進が残した記録（journal の最後の行）と台帳を読むだけで、判断は計算し直さない（`POST /api/strategies/today` は保有と現金を知らないので株数が出ないため）。
  - `frame`: `data_last_day`（日足の最後の日）、`today`（日本の今日）、`calendar_days_behind`（その差の暦日）、`generated_at`（UTC）。
  - `accounts`: 対象の運用が結んでいる口座ごとの注文案。`GET /api/accounts/{id}/proposals` と同じ形（[live.md](live.md)）。
  - `operations`: 日バッチの対象で止めていない運用（`/report` と同じ）ごとに `operation_id`・`name`・`strategy_id`・`strategy_name`・`account`（`kind`・`account_id`・`label`）・`decision_day`（最後の記録の日）・`current`（その日が `data_last_day` と同じか）・`execution`・`buys`・`sells`・`holdings`・`book`・`notice`。記録がまだ無い運用は `decision_day` 以下が null。
    - `execution`: `{"kind": "OPEN_MARKET", "session": {"day", "estimated": true}}`。注文は今は次の営業日の寄付きの成行だけ。その日は規則の暦（`jp_is_session`）で数えた次の営業日で、取引所の暦はデータの最後の日より先を持たないので `estimated` を付ける（画面の文に埋めず、値で返す）。
    - `buys`・`sells`: 記録の `next_orders` を向きで分けたもの（`order_id`・`instrument_id`・`rank`・`estimated_quantity`・`estimated_price`・`reason`）。`holdings`: `instrument_id`・`quantity`・`bars_held`・`entry_price`・`price`。 ロットを分けて買い増す運用（`add_buy: lots`）の SELL は、エンジンが売るロットごとに1注文に分けて約定させるので、見込みの株数は売る全部のロットの合計、価格は1つ（同じ始値）とする（2026-12-08、点検の直し。前は最初のロットの株数だけを出していた）。記録した日の次の営業日は、暦がまだ届いていなければ、平日のうち12月31日〜1月3日を除いた最初の日とする（known-limits R17 と同じ規則。前は土日だけを除いていたので、年の最後の日に 12-31 を次の営業日と見て、受渡日の年を取り違えた）。
    - `book`: 口座に結んだ運用だけ。台帳の約定だけで数えた `held`・`cash`・`fills`（運用詳細の `ledger_book` と同じ）。仮想口座は null。
    - `notice`: 運用の一覧と同じ（前進が止まった日・買いを出さなかった日）。
  - `notices`: 見ておく事実の列。`kind` は `DATA_BEHIND`（`data_last_day` が今日より前。`calendar_days` と、規則の暦で数えた営業日 `sessions`〔今日を含む。夕方の取り込みの前は1になる〕）、`OPERATION_STOPPED`、`OPERATION_DEGRADED`（買いを出さずに進めた日の数と最初・最後の日）、`OPERATION_NOT_CURRENT`（最後の記録の日が `data_last_day` でない、または記録が無い）、`ORDER_WITHOUT_ESTIMATE`（概算の株数か価格の無い注文）。事実だけで、良し悪しの語と閾値は付けない。
  - 入れていないもの: 決算の予定日（`POST /api/earnings-calendar` のまま。重いので分ける）、口座の実数（プロバイダーへ読みに行くので別の読み）、監理・廃止予定の銘柄の注意（今のデータからの引き方が未確認）。夕方の本文（`reports/`）と通知は変えない。
  - LAN端末からは使えない（口座の注文案を含むため。`lan.rs` の許す道に入れない）。
- 画面に「第N版」を出さない（strategy.md の方針に合わせる。2026-11-18）: 運用の一覧・詳細は Strategy のID と「作成時の内容」、運用を始める画面は保存日時の「内容」と呼ぶ。リンク先の版は変わらない。
- 運用の一覧の「翌営業日の注文」列は、停止した運用では件数を出さず「—」と「停止中」を出す（詳細の「停止時点の注文案」と同じ考え方）。
- **詳細の見せ方**（2026-11-18）: 運用詳細のヘッダー1行は ID・Strategy・開始日・口座・状態までにし、予算・再投資・優先順位・費用・買付対象の条件・最低単元は折りたたみ「作成時の条件」に置く。実効予算は1行（金額と小さい側）を常時出し、式の表は折りたたみ「計算の内訳」に置く。
- **表示の言葉**（2026-11-19。表示だけで、保存形式とAPIは変えない）: 銘柄は内部ID（JP_9831）ではなく証券コード（9831）と名前で出し、IDはマウスを乗せたときの表示に残す。2026-11-20の横断チェックで、運用以外の画面（練習の候補・結果・記録、QQLの結果、Previewの注意欄、銘柄別評価の候補・銘柄名の選択、分析指標のPreview）に残っていた `JP_` の表示も同じ表記にそろえた。詳細表の「銘柄」の絞り込み入力は、証券コード（例 7203）を打つとIDに直して絞る（IDを打っても同じ）。式の用語は変えず、文中では日本語を添える（「一部売り（exit1）」「Condition（買う前提の条件）」）。判断の内訳は件数の多い上位3項目だけを常時出し、残りは「すべての内訳」に折りたたむ。運用詳細で、証券会社の料金表は「手数料の計算は 0円（売買手数料なし）」と書く（口座の名前ではない）。開始日が作成日より前のときは「開始日 …（作成 …。作成前は過去を流した分）」と出す。

## 6. データの最後の日と今日の差（Free・実注文の入口）

- **既定**（2026-11-19、フリープランの場合に、システム全体が2週遅れで動いてくれたら、もっと実際に近づくのか、という問いへの答え）: 運用の前進、日次の計算、Paper、夕方のレポート、練習の判断日は、**時計の今日ではなくData Planeの最後の日 D を基準に動く**。FreeはData Planeの最後の日が契約期間の終わり（今日の12週間前）で、期間の終わりが毎日進み日次取得が1日ずつ取り込むので、システム全体が「今日の12週間前」を今日として毎日1日ずつ進む。新しい動作モードは持たない。判断日Dの判断はDまでのデータしか読まないので、未来情報の原則は変わらない（Lakeの外の日は存在しないのと同じ）。時計の今日を見るのは日次取得の予定管理（期待日。Freeの遅れは `UP_TO_DATE` 扱いで従来どおり）、接続確認、data-checkの窓だけ。
- 画面に出す事実: data-check（[strategy.md](strategy.md#6-保存とapi既定)）が `data_last_day`（日足のLakeの最後の日）と `days_before_today`（今日からの暦日数。Freeなら約84）を返す。画面は「データの最後の日 YYYY-MM-DD（今日の○日前）」を1行で出す。判定ラベルも閾値も付けない。運用の作成の `from` の既定がData Planeの最後の日であることと合わせて、最後の日より後を指した運用は `WAITING`（trading.md）のまま、というのは変えない。
- **実注文の入口**（実口座〔`account.kind: "real"`〕と証券APIへの発注。**いまは未実装**で、`REAL_ACCOUNT_NOT_READY` が拒否している）: 発注の元になる判断日が、取引所の暦の期待日（日次取得の `expected_day`）より古いとき、その注文を出さずに拒否する。理由: Freeでは判断が12週間前のもので、実際に買える日ではない。拒否の応答には判断日と期待日をそのまま返し、閾値は持たない（古いかどうかは「期待日より前」の1つだけ）。実口座を作る時に実装し、テストで固定する。それまでFreeのData Planeは、練習・研究・家族用の運用の試算に使う（実注文には回らない）。
- **未確認**: Freeの実キーでの動き（キーが届く時刻、当日の取り込み、封印された項目の応答）は確かめていない（確かめる予定だった家族用の Service は 2026-12-09 にやめた）。運用を今作った場合の最初の12週分は、世の中ではもう起きた相場なので、記録は前向きの手順を通るが、人が結果を知らない状態の事前検証ではない。

- 携帯幅の表（2026-11-21）: 運用の一覧は携帯幅では主な列（運用・資産・増減・注文・状態）だけを出し、口座・開始日・最後の記録・保有・実効予算は出さない（運用の詳細で見られる。一覧の「過去の記録と違う日あり」の注記も詳細の記録で見る）。名前の行は折り返し、表は枠に収まる。
- 画面の追従の並べ方（2026-11-22）: 詳細の「新しい内容に切り替える」は追従しない運用だけに出す（追従する運用は人の操作なしに切り替わる）。追従していて最新の行が `fallback` のときは、上に1行「新しく保存した内容に切り替えられず、いまの内容のまま動いています。」を出し、理由は閉じた「理由」に入れる。`OPERATION_PARAMETER_DROPPED` のときだけ、その行に「対応を確かめて切り替える」を置く（同じ確認の画面を開く）。設定の変更履歴は `changes.parameters`（名前ごとの `[前, 後]`）を名前ごとに「$名前: 前 → 後」で出し、知らない形の値でも落とさない。サーバーの理由に版番号（「第N版」）は書かず、記録済みの理由の「第N版は第M版と」「第N版は」も画面では「新しく保存した内容は、いま動いている内容と」「いま動いている内容は」と読み替える（記録は書き換えない）。作成画面と設定の画面では「Strategyの最新に追従する」を先頭に置き、「予算を現金に追従させる」と並べない。
