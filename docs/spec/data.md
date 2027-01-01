# Data（データ設定画面・取込・Data Plane）

対象データはJ-Quants日足（`jp_daily`。日足・銘柄一覧・暦・時価総額・TOPIX）と日本銀行のドル円（`fx`。東京市場 ドル・円 スポット17時時点）の2つだけである。ドル円は2026-10-25にFRED DEXJPUSから日本銀行に替えた（ユーザー決定。FREDは公表が約1週間遅れ、日本銀行は約2営業日遅れで鍵も要らないため）。

## 1. 画面と操作（データ設定 `/setup`）

| 操作 | 入力 | 出力（画面に出るもの） | API（既定、[runtime.md](runtime.md#12-http-api既定)） |
| --- | --- | --- | --- |
| J-Quants資格情報の保存と接続確認 | APIキー | 接続可否、取得できる最新日 | `PUT /api/setup/credentials/jquants`、`PUT /api/setup/jquants/rate-limit`、`POST /api/setup/jquants/check` |
| 日本株データの取得: 計画 → 確認 → 進捗 | 期間、対象（全銘柄またはcode一覧）、日次取得の有効／無効 | 計画（期間・対象・日次取得の有無、J-Quantsは要求数と所要時間の目安）、確認後のtask状態と進捗 | `POST /api/setup/plans`、`POST /api/setup/plans/{plan_id}/confirm`、`GET /api/setup`、`PUT /api/setup/jquants/daily`（無効にする） |
| 中断した取得の再開 | task | 再開後の進捗 | `POST /api/setup/tasks/{id}/resume`（取得の中断は `POST /api/setup/tasks/{id}/cancel`） |
| 取得済みデータの表示 | なし | 期間（最初と最後の観測日）、銘柄数、最終取得日 | `GET /api/setup` の `coverage` |
| Settingsの保存 | `target_gross_budget_jpy`、`minimum_purchasable_lots`、`withholding_tax`（省略はtrue。[costs.md](costs.md)）、`budget_follows_cash`（省略はfalse。[population.md](population.md) 規則8） | 保存した値 | `PUT /api/setup/settings` |
| ドル円の接続確認と取得（計画 → 確認 → 進捗。APIキーなし） | 期間 | 接続可否、task状態 | `POST /api/setup/boj/check`、`POST /api/setup/plans`、`POST /api/setup/plans/{plan_id}/confirm` |

- 取得はHuman確認（Confirm）の後にだけQueueへ積む。task受理を取得成功と表示しない。
- 画面を閉じてもWorkerは取得を続ける。
- Settingsは母集団判定（[population.md](population.md)）の参照予算と最低購入単元数であり、Strategy Previewの初期資金とは別の項目である。
- **既定**: 取得taskの種別は「取得」1つにし、初回の全期間取得と日次追記はその期間の違いとして扱う。
- **既定**: 取得済みデータの表示は期間・銘柄数・最終取得日だけにする。
- 日次取得は毎日19:00 JSTに起動する（既定、ユーザー一任 2026-10-20）。
- **既定**: 画面は、基本条件の行、データ対象の表、対象ごとの設定dialogで構成する。表は日本株とUSD/JPYの2行で、列は取得元（キーの有無。ドル円は「APIキー不要」）、取得済みの期間（日本株は銘柄数も）、取得（最新taskの状態、最終取得日、日次取得の有無、実行中なら進捗）。Research期間・Warmup、データサイズ、削除・影響分析、Raw / Normalizedの境界表示は持たない。状態は2秒ごとに読み直す。
- **既定**: 「最終取得日」は、その取得元で最後に `COMPLETED` になったtaskの終了時刻（JSTで表示）とする。最後の観測日は「期間」に出す。画面では「最後に取得を終えた日時」と書く（「最終取得日」では、取得したデータの最後の日と読めるため。7周目）。
- **既定**: 基本条件の行は「予算（買付対象の条件）」と書き、その下に「終値×100株×最低単元数がこの予算以下の銘柄を購入候補にする。Strategyの試算の初期資金とは別の値で、初期資金は試算のたびに入力する」ことを1行で出す。
- **既定**: 計画には成功した接続確認が要り、J-Quantsの期間は確認で得た契約の期間の中とする。計画の確定（Confirm）は計画を1回だけtaskにする。確定前はQueueに何も積まない。
- **既定**: 取得は画面から中断できる。待機中のtaskはすぐに、実行中のtaskは次の区切り（J-Quantsは1日、日本銀行は1要求）で `FAILED`（`INTERRUPTED`）になる。中断・失敗したtaskの「再開」は、期間の最初から連続して公開できた最後の日（`completed_through`）の翌日から元の期間の終わりまでを新しいtaskとして積む。1つのtaskの再開は1回だけとする。
- **既定**（ユーザー一任 2026-10-21）: 画面は失敗したtaskの理由codeを日本語の短い説明とcodeで示す（例「失敗: 取得元のサーバが応答できませんでした（JQUANTS_HTTP_500）」）。`INTERRUPTED` は「中断」と示す。再開前のtaskには、次にすること（例: 429は1分あたりの上限を下げてから、401・403はキーを確認してから、5xxは時間をおいて）と、`completed_through` までが取得済みで再開が翌日から期間の終わりまでを取ることを添える。
- **未決**: 取得の対象をcode一覧にすること。code一覧にしても銘柄情報（`equities/master`）は取引日ごとに全銘柄分が要るため、要求数は全銘柄の取得より減らない。また、一部の銘柄だけを取得したData Planeでの母集団判定・Previewの扱いが決まっていない。決まるまで、画面とAPIは全銘柄だけを扱う。

### 1.1 日次取得（既定）

- 有効にするのは計画のConfirmだけで（計画の「日次取得を有効にする」）、無効にする操作は単独でもできる。有効にした計画の開始日を記録する。
- Serviceの中のthreadが30秒ごとに時計を見て、日次取得が有効で、JSTの19時以降で、その日（JST）の実行がまだなら、1回実行する。J-Quantsのtaskが `QUEUED` / `RUNNING` の間は実行せず、終わってから実行する。
- ユーザー決定（2026-11-05、日次バッチの工程と時刻の設計。Macを起こす仕組みは今は作らない）: 時刻は設定（`daily.json` の `hour_jst`、0〜23。無ければ19。`PUT /api/setup/jquants/daily` `{"hour_jst": n}`）で、実行はServiceがその時刻に起きていたことに頼らない。
  - **枠**: 時刻を過ぎた最新のJST日を枠とし、その枠の実行がまだなら、次のtickで実行する（実行を一度も記録していない間は最初の時刻まで待つ）。19時を過ぎて起動・復帰したMacが翌朝に追いつく。実行はその枠の日で記録する。
  - **期待日**: 枠の日が平日ならその日、週末なら直前の金曜（祝日は分からない。まだ取っていない日の暦はData Planeにないため。祝日は公開待ちの表示になるが、次の枠で止まる）。
  - **公開待ち**: 接続確認の最新日が期待日より1営業日だけ手前（取得済み日以上）なら、`UP_TO_DATE` ではなく `NOT_PUBLISHED` とし、30分後（`retry_at`）に接続確認だけをやり直す。期待日の翌日の03:00 JSTを過ぎたら止める（次の枠が拾う）。日本銀行・JPXの分は最初の実行のものを引き継ぐ。2営業日以上手前（Freeの遅延、障害）は従来どおり `UP_TO_DATE`。
  - **追いつき**: Serviceの最初のtickと、tickの間が5分を超えたあとの最初のtick（Macのスリープ明け）は、取得済み日が期待日より手前なら、時刻の前でも実行する。この実行は接続確認だけで（日本銀行・JPXの分は枠の最初の実行のものを引き継ぐ。ただし、次の「接続の失敗の再試行」の対象になった分はやり直す）、直前の実行から30分以内なら行わない（祝日にふたを開けるたびに確認しない）。
  - 失敗の通知は別のPR。
- **接続の失敗の再試行**（2026-11-07、観察: 土曜19:07の実行で日本銀行・JPXが `*_NETWORK_ERROR`）: 日次の実行の接続確認（J-Quants）・日本銀行の確認・JPXの各ページが、5xx（`*_HTTP_5xx`）か応答なし（`*_NETWORK_ERROR`）で失敗したら、その実行の `retry_at` を、1分後・5分後・15分後・30分後と待ちを伸ばしながら置き（以降は30分おき。ユーザー要望 2026-11-07: 短い間隔から伸ばしていく。`daily.json` の `last_run.retries` が、同じ枠で何回目の実行かを持つ）、その日（枠の日）の翌日の03:00 JSTまでやり直す。翌日の枠まで待たない。`NOT_PUBLISHED`（公開待ち）の再確認は、接続の失敗でなく公開を待つので、30分おきのまま。同じ実行が `NOT_PUBLISHED` で、かつ接続の失敗の再試行の対象もあるときは、短いほうの待ちを置く。やり直しでは、J-Quantsの確認は常に、日本銀行・JPXは失敗した分だけを行う（期限の03:00を過ぎてからの追いつきは、確認だけで、日本銀行・JPXの分を余分にやり直さない）。429はこの再試行に入れない（要求の中で待って再送した後の失敗で、取得taskの再試行〔下〕とは別）。JPXの最初の実行（年ごとのページを1回だけ読む。4.11）で5xx・応答なしが起きたときは、何も公開せず、やり直しがまた最初の実行になる（公開すると、読めなかった年のページが二度と読まれない）。それ以外の失敗（401・403・404・形式不一致・資格情報）は、これまでどおり翌日の枠まで再試行しない。週末の枠（期待日が金曜）も同じ（03:00は枠の日の翌日）。`NOT_PUBLISHED` の再試行も、期限を枠の日で数える。
- **取得の失敗の再試行**（ユーザー一任 2026-11-06。設計メモの表）: 日次取得（`origin` が `DAILY`）のtask（J-Quants・日本銀行とも）が `FAILED` になったとき、理由のcodeが次のものなら自動で再試行する。5xx（`*_HTTP_5xx`）、応答を読めなかった（`*_NETWORK_ERROR`。タイムアウト・接続不可）、429の再送（2.1）を使い切った（`*_HTTP_429`）。401・403・資格情報・応答が形式に合わない（`*_INVALID_*`）・`INTERRUPTED`・`WORKER_LOST`・`JQUANTS_DAILY_NOT_AVAILABLE` などは再試行しない（codeの記録のみ）。
  - 失敗した時刻から5分・15分・30分・60分後に、`completed_through` の翌日から元の期間の終わりまでを新しいtask（`origin` `DAILY`、`attempt` が1つ増える）として積む（画面の再開と同じ範囲）。4回目の再試行が失敗したら止め、`retry_at` は付けない（次の日の枠の実行が拾う）。
  - 失敗したtaskには `retry_at`（再試行の時刻、UTC）が付き、再試行するか、画面の再開で別に再開されると、そのtaskの `resumed_by` が新しいtaskを指す。画面の再開によるtask（`origin` `RESUME`）は自動では再試行しない。
  - 再試行を待つ間（`retry_at` があり `resumed_by` がない失敗がある間）は、その取得元の枠の実行・追いつきを行わない（同じ期間を二重に積まないため）。再試行の時刻はtickごとに見るので、Serviceが止まっていた分は起動後の最初のtickが積む。
- **日次の計算**（ユーザー決定 2026-11-05、着手の了承 2026-11-06）: 派生store・Paper Trading・レポートは、取得のtaskの終了に連動させず、Serviceのthreadが30秒ごとに時計とData Planeを見て、次を全て満たすとき1回だけ行う（`crates/qrp-cli/src/compute.rs`）。取得は19:00に取り込みだけを行い、計算は確報（24:30頃）の後に寄せる。
  - 日次取得が有効で、J-Quants・日本銀行のtaskが `QUEUED` / `RUNNING` でない。
  - Data Planeの最後の日 D（`daily_market` の最後の価格行の日）が、`daily.json` の `compute.day`（前に計算を終えた日）より新しい。
  - 時刻が、Dの計算の開始時刻以降である。開始時刻は、`compute_hour_jst`（0〜23。無ければ1。`PUT /api/setup/jquants/daily` `{"compute_hour_jst": n}`。`hour_jst` と一緒にも送れる）時のうち、Dの `hour_jst` 時より後（同じ時刻は含まない）で最初のもの（既定の19時取得・1時計算なら、Dの翌暦日の1:00 JST。計算を19時にすれば、Dの翌暦日の19:00）。確報はDの24:30頃に出るので、既定の計算は確報を取った後になる。**確報を取り直す工程はない**: Dの確報に当たる開示は、翌取引日のfinsの取得が行に入れる（[4.10](旧番号 410-決算短信fins)）ので、この時刻は確報の公開を待つ目安であって、確報の取得を保証しない。測定（2026-11-06分の `fins/summary` を21:37〜翌06:59に6回取得し、DiscNoで比べた）では、既存の290行は値の変更も消えた行もなく、増えたのは遅れて出た開示1行（DiscTime 18:05。23:49になく00:44にあった）だけだった（推測: 確報は値の訂正ではなく18:00以降の開示の追加。観測は1日分で、訂正開示の日は未観測）。引け後の開示は翌取引日から効く（4.10）ので、この1行はD+1の行に入り、Dの行と計算の結果は変わらない。したがって、計算をDの翌01:00以降に待つ理由は、確報の値の訂正を取るためではなく、重い計算を夜に寄せること（ユーザー決定 2026-11-05）であり、遅い開示の漏れは翌取引日の取得の作り直し（4.10）が拾う。
  - 計算の途中でData Planeの最後の日が動いた（日次取得が次の日を公開した）か、J-Quants・日本銀行のtaskがまた積まれたときは、その段の前に気づいて残りの段を行わず、記録もしない（`event` `compute`、`outcome` `DATA_MOVED` をlogに出す）。次の日の計算が、その日の開始時刻から行う。各段は開始のときのData Planeの最後の日を読むので、段の間の確認で、Dと次の日が混ざった結果の記録を防ぐ（確認と段の開始の間の短い隙間は残る）。
  - 順に、派生store（バッチ・heavyのjob）、停止していないPaper Tradingの前進、Dのレポートの作成と送信（[trading.md](trading.md#8-日次レポートと通知)）。実行はServiceが時刻に起きていたことに頼らない: 起動・復帰した最初のtickが、時刻を過ぎて未計算なら行う。同じ日に2回は行わない。
  - 派生storeが失敗した計算は、`compute.outcome` を `DERIVED_FAILED` として、30分後（`retry_at`）に同じ日をやり直す。1つの日につき3回まで（`compute.attempts`）。3回失敗したら止め、次の日のDが拾う。Paperの前進・レポートの失敗は、これまでどおりlogだけで、計算の結果に入れない。
  - 記録は `daily.json` の `compute`（`day`・`at`・`outcome`〔`DONE` / `DERIVED_FAILED`〕・`attempts`・`retry_at`）。同じ最後の日のまま取り直した（日足の再受領）ときは、この判定では再計算しない（次の日の計算か、保守コマンド `qrp build-derived-store` が派生storeを作り直す）。
- 実行はJ-Quantsの接続確認（2.1）で取得できる最新日を求め、取得済み日の翌日（取得済み日がなければ記録した開始日）から最新日までのtask（`origin` `DAILY`）を積む。取得済み日が最新日以上なら何も積まない（`UP_TO_DATE`）。接続確認の失敗はその日の実行の結果として記録し、翌日に再び行う。
- ユーザー指示（2026-10-25、日バッチから FRED が漏れていないか、という指摘。同日、取得元を日本銀行に替えた）: 同じ実行でドル円も取る。J-Quantsの分の前に、日本銀行の接続確認（2.1）で値のある最新の日を求め、取得済みのドル円（`fx_usdjpy`）の最後の日の翌日（未取得なら日次取得の開始日の31日前。式が最初の営業日から2営業日前の値を読めるように）から最新日までの日本銀行のtask（`origin` `DAILY`）を積む。最後の日が最新日以上なら積まない（`UP_TO_DATE`）。日本銀行のtaskが `QUEUED` / `RUNNING` なら積まず `BOJ_TASK_ACTIVE` とする（次の日の実行が残りを取る）。接続確認の失敗はそのerror codeを、Data Plane・Queueの読み書きの失敗は `BOJ_DAILY_FAILED` を結果とし（中身はServiceのlogへ）、どちらでもJ-Quantsの分は続けて記録する。J-Quantsの分より先に積むのは、Workerが古い順にtaskを実行し、日次の計算（派生storeとPaper Tradingの日次〔[trading.md](trading.md)〕）がその日のドル円を読めるようにするため（計算は両方のtaskが終わるまで待つ）。日次取得の有効・無効はJ-Quantsの計画で決め、ドル円に別の設定は持たない。
- 実行の結果（日、時刻、`QUEUED` とtask番号、`UP_TO_DATE`、`NOT_PUBLISHED`〔`retry_at` つき〕、またはerror code。ドル円の分は `boj` に同じ形で）を `data_root/daily.json` に記録し、画面に出す。画面は `NOT_PUBLISHED` を失敗でなく「当日分の公開待ち（次の確認の時刻）」と示し、日次の計算の状態（`compute`。前回の日・完了か失敗・次の再試行の時刻）を日次取得の欄に出す。`status`・MCPの `status` も計算の行と自動再試行の時刻を出す（[runtime.md](runtime.md#1-操作cli--mcp)）。FREDのころの記録（`fred`）は読まない。
- 公開できなかった日（`JQUANTS_DAILY_NOT_AVAILABLE`）が取得済み日より後にあれば、次回の実行がその日から取り直す。取得済み日より前に挟まった日は、売買のなかった取引日として扱う（4.2。2026-12-14 から。taskは `FAILED` にならない）。

## 2. 入力（取得元の形式）

| 取得元 | エンドポイント | 使うfield |
| --- | --- | --- |
| J-Quants V2（`https://api.jquants.com/v2/`） | `equities/bars/daily` | `Code`、`Date`、`O`、`H`、`L`、`C`、`Vo`、`Va`、`AdjFactor` |
| 同上 | `markets/calendar` | `Date`、`HolDiv` |
| 同上 | `equities/master` | `Code`、`Date`、`CoName`、`S33`、`S33Nm`、`Mkt`、`ProdCat`、`ScaleCat`、`Mrgn` |
| 同上 | `equities/valuation` | `Code`、`Date`、`MktCap` |
| 同上（Light以上） | `indices/bars/daily/topix` | `Date`、`O`、`H`、`L`、`C` |
| 同上 | `fins/summary` | `Code`、`DiscDate`、`DiscTime`、`DiscNo`、`DocType`、`CurPerType`、`CurFYEn`、`NxtFYEn`、`Sales`、`OP`、`NP`、`EPS`、`FSales`、`FOP`、`FNP`、`FEPS`、`NxFSales`、`NxFOP`、`NxFNp`、`NxFEPS`、`ShEq`、`TA`、`BPS`、`DivAnn`、`FDivAnn`、`NxFDivAnn` |
| 同上 | `fins/earnings-date` | `Code`、`PubDate`、`SchDate`、`FQName`（`FYE`・社名は使わない） |
| 日本銀行 時系列統計データ（`https://www.stat-search.boj.or.jp/api/v1/`） | `getDataCode`（`db=FM08`、`code=FXERD04`） | `RESULTSET[].VALUES` の `SURVEY_DATES`（`YYYYMMDD`）と `VALUES`（null可） |

- J-Quantsへの要求は、契約プランの1分あたりの上限（取得元の公式の上限: Free 5、Light 60、Standard 120、Premium 500 request/分）から決めた間隔（60秒 ÷ 上限）以上をあける。上限の値は資格情報と同じ場所に置き、プラン名は持たない（**既定**、ユーザー一任 2026-10-21。ユーザーがLightへの移行を予定しているため）。日本銀行の間隔は次の項。
- 契約プランが取れる範囲（2026-11-19、公式 https://jpx-jquants.com/ja/spec/data-spec の写し、読んだ日 2026-11-19。提供側が変えうる）: Freeは「12週間前〜2年12週間前まで」（窓の終わりが今日の12週間前で、始まりがその2年前）、Light・Standard・Premiumは最新日から5・10・20年前まで。上場銘柄一覧・株価四本値・バリュエーション・財務情報（`fins/summary`）・決算発表予定日（`fins/earnings-date`）・取引カレンダーはFreeから取れ、TOPIX四本値（`indices/bars/daily/topix`）はLightから（Freeは「-」。応答が400・403のとき取らずに続ける、上の取得task）。分足・ティックは別のアドオン。1分あたりの上限はFree 5・Light 60・Standard 120・Premium 500（`fins/summary` は別に60）。**未確認**: 提供しない出どころ（表で「-」）をAPIで叩いたときの応答（400か403か空か）は実機で見ていない。Strategyが読む出どころと今のLake、プランの表を並べて返すAPIは [strategy.md](strategy.md) の `POST /api/strategies/data-check`。
- J-Quantsの429は待ってから同じ要求を再送し、回数の上限を超えたら取得taskを `FAILED`（`JQUANTS_HTTP_429`）にする（**既定**、ユーザー一任 2026-10-21）。日次取得のtaskは、この失敗も含めて自動で再試行する（[1.1](#11-日次取得既定)）。それ以外のerror（日本銀行の429を含む）は固定のerror codeにして自動再試行しない。日本銀行への要求は2秒以上あける（利用規約は「短時間の高頻度アクセス」を禁じ、数値を示さない。**既定** 2026-10-25）。
- APIキーは応答・ログ・error messageに出さない。
- `AdjC` 等の取得元の調整済み値は、受領時点より先の分割を含むため使わない。
- **既定**: `equities/master` の他のfield（英名、17業種）は使う画面がないため保存しない。規模区分 `ScaleCat`（TOPIX Core30・Large70 等）は比べる基準（上位N銘柄系）のために保存する（ユーザー決定 2026-10-21）。
- ユーザー指示（2026-10-25、信用取引で少額から攻める設計）: 貸借信用区分 `Mrgn`（`1` 信用、`2` 貸借、`3` その他。名称の `MrgnNm` は保存しない）を `classification.margin_code` に保存する。使い道は、空売りできる銘柄（制度信用の売りは貸借銘柄だけ）に絞って売りシグナルをQQLで測ること（DigScriptの `loanable`、[dsl.md](dsl.md#貸借銘柄loanable)）。日ごとの `equities/master` から取るので、過去の日もその日の区分になる。
- ユーザー決定（2026-10-27、米国株を日本株と混ぜて分析する検討。PEADや決算後の動きを見たい）: 決算短信 `fins/summary` を取り込み、その日の判断で使える決算・会社予想を `fins` に持つ（[4.10](旧番号 410-決算短信fins)）。開示時刻の扱いは案A（大引け以降・時刻なしの開示は翌営業日の判断から）。設計Doc https://claude.ai/artifact/STDYxaqPtbC8qS7RgxZWbZ 。決算発表予定日 `fins/earnings-date` は2026-11-08に足した（[4.12](旧番号 412-決算発表予定日fins-の予定日の列)）。連結の値だけを読み、非連結（`NC*`）・CFの項目は使う画面がないため保存しない（**既定**）。2026-11-05に、ROE・PBR・自己資本比率・配当利回りをスコアにするため、自己資本・総資産・BPS・配当を足した（ユーザー決定 2026-11-05: ROE を入れる。[4.10](旧番号 410-決算短信fins)）。
- 日足の `MktCap` は取得元が「このAPIから削除予定」としているため使わず、`equities/valuation` の `MktCap` を使う（ユーザー決定 2026-10-21）。valuationの他の指標（PER・PBR・EPS等）は使う画面がないため保存しない。
- 棚卸し（何を入れ、何を落としたか）は非公開の設計メモにあり、このリポジトリには置いていない。
- **未決**: 受領した応答JSONを保存するか。**既定**: 保存しない。正規化をやり直す場合は再取得する。

### 2.1 取得の実装（既定）

実装は `crates/qrp-cli`（`fetch.rs`、Worker）。以下はすべて**既定**とする。

- 資格情報は `data_root/credentials/jquants` に、APIキーを1行で置く（日本銀行は鍵が要らない。FREDのころの `credentials/fred` は読まない）。groupまたはothersの権限ビットが1つでも立っていれば使わず `JQUANTS_CREDENTIAL_NOT_PRIVATE`、ないか空なら `JQUANTS_CREDENTIAL_MISSING` で取得taskを失敗にする。書き込むのはデータ設定画面であり、ファイルをmode 0600、`credentials/` をmode 0700で作り、renameで置き換える（一時ファイルとfsyncは [runtime.md](runtime.md#12-http-api既定)）。Windowsでは（**指示** ユーザー決定 2026-10-27: windows-sys を足す、**既定** 同日）、mode の代わりにファイルのDACLを、今のユーザーだけにすべてを許し、ディレクトリから継承しない（protected）ものにしてから中身を書く（Windows APIは `windows-sys` で呼ぶ）。読むときは、DACLが今のユーザーの許可と拒否のACEだけのときに限って使い、それ以外（継承したDACL、DACLなし、他のSIDへの許可）は `JQUANTS_CREDENTIAL_NOT_PRIVATE` とする。画面のAIのキー（[runtime.md](runtime.md) 1.4）も同じ。
- Settingsは `data_root/settings.json` に置く。保存前は「未設定」とする（既定値を置かない）。
- J-Quantsの1分あたりの上限は `data_root/credentials/jquants-rate-limit` に正の整数で置く（画面で保存する）。ないときは5（最も低いプランの上限）とする。正の整数でなければ `JQUANTS_RATE_LIMIT_INVALID` で失敗にする。Service起動後の最初の要求もこの間隔だけ待つ（前のServiceの最後の要求との間隔を守るため）。取得task、画面の接続確認、日次取得の要求は同じ間隔を共有する。
- 429の再送は60秒（上限の1区間）待ってから行い、3回までとする。
- 取得taskの要求が429の再送を待つ間は、taskの `progress` に `rate_limit_wait`（`{"retry", "retries", "seconds"}`。何回目の再送を待つか・上限回数・待つ秒数）を書き、待ち終えたら消す。終わったtaskには残さない。画面は取得中の進捗の下に「J-Quantsの回数制限で60秒待っています（再試行 1/3）」と示す（ユーザー指示 2026-10-21、文言と項目は**既定**）。待っている間に中断を要求されたら、再送せずに `INTERRUPTED` で止める。画面の接続確認の要求は取得taskでないので、待ちを示さない。
- J-Quantsのキーは `x-api-key` headerで送る。proxyとredirectは使わない。HTTPの200以外は `JQUANTS_HTTP_<status>` / `BOJ_HTTP_<status>`、応答を読めなければ `JQUANTS_NETWORK_ERROR` / `BOJ_NETWORK_ERROR` とする。error messageは固定のcodeだけにし、キー・URLを含めない。
- J-Quantsの取得task（期間 `from..=to`、全銘柄）: `markets/calendar?from&to` と `indices/bars/daily/topix?from&to` を取り込んで公開し、その期間の東証の取引日（`HolDiv` 1・2）ごとに `equities/bars/daily?date=D`、続けて `equities/master?date=D`、`equities/valuation?date=D` を取り、1日を1つのviewとして公開する。TOPIXは契約プランにない（Free）ため、その応答が400・403なら取らずに続ける（**既定**）。取引日Dごとに、続けて `fins/summary?date=X` と `fins/earnings-date?date=X` を、Dの2つ前の取引日からDまでの暦日Xのうちそのtaskでまだ取っていない日について取り、Dの前の取引日とDの `fins` の行を作り直して、日足と同じviewで公開する（[4.10](旧番号 410-決算短信fins)。taskの最初の取引日の前の2つの取引日はData Planeの暦から読む）。その日のどれかの `fins/summary` が400・403なら（契約プランが出さない日）、そのDの `fins` は作らずに続け、Serviceのlogに1回書く。`fins/earnings-date` の400・403の日は予定日なしとして続ける（**既定**）。計画の要求数の目安は 2＋5×平日数 とする（週末の分も含めてほぼ暦日数）。`pagination_key` のある応答は続きのページを取り、全ページを1つの応答として取込へ渡す。有効な価格行のない日はその日を公開せず次の日へ進み、後の取引日に価格行が無いときだけ、最後にtaskを `FAILED`（`JQUANTS_DAILY_NOT_AVAILABLE`）にする（4.2）。取引カレンダーの要求が契約の期間の形の400（接続確認と同じ `Your subscription covers the following dates: <start> ~ <end>`）で断られたら、期間を契約の期間との重なりに縮めて取り直す。縮めた期間はtaskの `progress.narrowed`（`{"from", "to"}`。taskが終わっても残す）とServiceのlogに書き、画面は取得taskの行に「<期間>のうち、契約の期間外の日は取れないため <縮めた期間> を取得しました」と示す。重なりがなければ `FAILED`（`JQUANTS_PERIOD_OUTSIDE_SUBSCRIPTION`）にする。読めない400と、縮めた期間への400は `JQUANTS_HTTP_400` とする。始まりを縮めたとき、Data Planeの取得済みの日（日足の最後の日）がすべて縮めた始まりより前で、その間に平日があれば（その間の取引日は契約の期間外で、もう取れない）、どの日も取らずに `FAILED`（`JQUANTS_PERIOD_GAP`）にし、穴の最初と最後の平日を `progress.narrowed.gap` に書く（祝日も平日として数える。その日のカレンダーも取れないため）。画面はその範囲と、穴を残してよければ縮めた始まりからの計画で取ること、残さないには取得済みのデータを消して取り直すことを示し、この2つの失敗には再開を出さない（再開しても同じ理由で失敗するため）。理由: Data Planeは追加のみで、日次取得の積み重ねと全期間の取得が同じになるよう、黙って穴を作らない（レビュー 2026-10-26。止めて知らせる方を選んだ）（**既定** 2026-10-26。契約の期間の始まりは毎日1日ずつ進むため、接続確認の翌日以後に確定した計画や、日をまたいだ再開が、期間の最初の日の400で止まり、再開しても同じ要求で止まり続けた。取れない日はどのプランでも取れないため、取れる日だけを取る）。
  - **TOPIX の取り直し**（2026-12-07、本番で 2026-11-24 の行だけ無かったため）: TOPIX は取得taskごとに期間 `from..=to` を1回聞くだけなので、取得元がその日の TOPIX をまだ出していないうちに取り込むと、その日の行は入らず、後の task も聞かない。これを埋めるため、task は始めに、`from` より前の直近20取引日（Data Plane の暦）のうち `index_topix` に行が無い最初の日を探し、あればその日から `to` までを聞く（要求は1回のまま。その長い期間が 400・403 で断られたら、元の期間で聞き直す）。その20日のどの日にも TOPIX が無いとき（TOPIX が出ないプラン）は探さない。聞き直したときは Service のログに1行出す。20取引日より前の欠けは、その日を含む期間の取得taskを流せば入る。なぜ取得元がその日を出していなかったかは【未確認】。
- 日本銀行の取得task（期間 `from..=to`）: 暦年ごとに1回、`getDataCode?format=json&lang=jp&db=FM08&startDate=YYYYMM&endDate=YYYYMM&code=FXERD04` を要求し、期間のうちその年の日を取り込んで、最後にまとめて公開する（進捗の `total` は年の数）。`startDate` はその年の最初の日の40日前の月とする（公表前の日だけの月を要求しても値のある日が答えに入るように）。`NEXTPOSITION` が null でなければ（続きのページ。1系列では起きない想定）`BOJ_INVALID_RESPONSE` とする。
- J-Quantsの接続確認: `equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01` に対する400応答の `message` の `Your subscription covers the following dates: <start> ~ <end>` から契約の期間を読み、`end` を取得できる最新日とする。200と400以外は `JQUANTS_HTTP_<status>`。200と、400でこの形がない応答のときは、`equities/bars/daily?code=72030`（期間の指定なし、契約の全期間）の最初の日と最後の日を契約の期間とし、応答のstatusと `message` の先頭200文字をServiceのlogに書く。行がなければ `JQUANTS_COVERAGE_NOT_VERIFIED`（2026-10-24: Lightへの変更の後、この形で読めなくなったため。Lightの応答の形は未確認）。
- 日本銀行の接続確認: 今日（JST）の40日前の月から今日の月までを1回要求し、値のある最後の日を最新の日とする。
- J-Quantsの取得taskは、取引日1日を1つの区切りとし、区切りごとに進捗と `completed_through` を記録し、画面からの中断の要求を読む（[runtime.md](runtime.md#2-queueとworker)）。
- 取得の対象をcode一覧にすることは未決（1の未決）。
- 日足の取り込みの口（2026-12-27）: J-Quantsの `equities/bars/daily` の応答は `Ingest::add_daily_bars` が読み（欄の型・重複・負の値の検査）、読んだ行 `DailyRecord`（銘柄ID・日・四本値〔どれかがnullなら無し〕・調整係数）を `Ingest::stage_daily` が積む。積む側は、どの取得元の行でも同じ決めを持つ: 銘柄IDはこの市場の形（`JP_` と4〜5字）、価格・出来高・売買代金・調整係数は有限の数で出来高と売買代金は負でなく調整係数は0より大きい（拒否の `code` はJ-Quantsの応答と同じ）、銘柄と日で1行、価格の行が1つも無い応答は未公表（`JQUANTS_DAILY_NOT_AVAILABLE`）、価格の無い行は `source_null_ohlc`、調整係数は `daily_adjustment`。割る前と書くファイルは1バイトも変わらない（試験 `crates/qrp-data/tests/daily_stage.rs`）。保存形式は変えない。
- 為替（ドル円）の取り込みの口（2026-12-27）: 日本銀行の `getDataCode` の応答は `Ingest::add_boj_usdjpy` が読み（`boj_usdjpy`。応答の形・状態・1ページだけ・系列コード・日と値の型・値は0より大きい有限の数・日は1回だけ・範囲外の日と、最後の値より後の null は積まない）、読んだ行（日と円/ドル。値の無い日は `None`）を `Ingest::stage_usdjpy` が積む。積む側は、どの取得元の行でも同じ決めを持つ: 値は0より大きい有限の数、1日は1回だけ（拒否の `code` は応答を読む時と同じ `BOJ_INVALID_RESPONSE`）、値の無い日は null のまま `fx_usdjpy` に積む。割る前と書くファイルは1バイトも変わらない（試験 `crates/qrp-data/tests/usdjpy_stage.rs`）。保存形式は変えない。

### 2.2 読む欄名の確かめ（2026-12-06、ユーザー依頼: 正しく取れているかの試験を足す）

経緯: `fins/summary` の翌期純利益予想の欄は `NxFNp` なのに、読む側・仕様・試験・合成データがそろって `NxFNP` と書いていて、本決算の日の `f_np` が欠けたまま気づけなかった（2026-12-06、探索の実測で発見）。欄が無いことは「書かれていない」と同じ扱いになり、どの拒否にもかからない。同じ種類の誤りを、次の2つで見つける。

- **読む欄名はコードから取り出す**（`qrp_data::jquants_read_fields(endpoint)`）。答えの行を読み込む型が求める欄名そのものなので、手で写した表と食い違うことがない。対象は `qrp_data::JQUANTS_ENDPOINTS` の13（`equities/bars/daily`・`equities/master`・`equities/valuation`・`indices/bars/daily/topix`・`markets/calendar`・`fins/summary`・`fins/earnings-date`・`markets/margin-interest`・`markets/short-ratio`、2026-12-06に足した `markets/short-sale-report`・`markets/margin-alert`・`indices/bars/daily`、2026-12-13に足した `equities/investor-types`）。エンドポイントを足したらここに足す（足し忘れは下の試験では見つからない）。
- **読む欄名の定義と試験（公開の木で走る）**: このリポジトリが各エンドポイントで読む欄名は、`crates/qrp-data/tests/fixtures/jquants/synthetic-answers.json`（エンドポイントごとの合成の答えが1つ、1行に読む欄をすべて持つ。値は null で、欄名はこのプロジェクトが書いた物）に定義する。試験（`crates/qrp-data/src/source_fields.rs`）は、(1) 読む側が求める欄名とこの定義が両方向で一致すること（欄を1つ失う・綴りを変える（`NxFNP` を `NxFNp` で読む型の誤り、2026-12-06）と、どちらの側に余りがあるかを名指しして落ちる）、(2) 合成の答えを数えると「読む欄が無い」が1つも出ないこと、(3) 答えから欄を1つ抜く・綴りを変えると、その欄だけが「無い」と出ること、(4) 欄が答えに無い行は「述べていない」（`None`）と読み、0 や空の文字にしないこと（`jquants.rs` の試験。日足・マスタ・valuation・TOPIX。ほかのエンドポイントは読み方の定義（型）で同じだが、試験は個別には無い）、を確かめる。欄を足す・直す時は、定義も同じ変更で直す（わざと直す）。公式の仕様に有ることの確認は下の非公開側。
- **公式仕様との突き合わせ（非公開側）**: 公式 data-spec（V2、`jpx-jquants.com/ja/spec/`）の各ページの「データ項目」の表の1列目を人が取り直した欄名の一覧（2026-12-06。応答例の JSON のキーと一致を確認済み。値は含まない）は、公開の木に置かない。非公開側の `private-checks/jquants-official/`（一覧と `check.mjs`）が、上の定義の欄名がすべて公式の一覧にあること、13のエンドポイントがすべて一覧にあること、`NxFNp` が有り `NxFNP` が無いことを確かめる（照合の範囲は変えていない）。この検査は公式ページを読みに行かず、一覧は人が取り直して更新する。非公開側を持たない木では、`scripts/check.sh` が「対象なし・照合は走っていない」を1行出して通る（通ったという表示とは別の文）。非公開側が git か `origin/main` にあるのに消えた時は、`scripts/check.sh` が止まる。
- **取込のたびの確かめ（実際の答え）**: J-Quants の答えを受け取るたびに、読む欄ごとに「その欄のキーを持つ行の数」を数える（値が null でもキーがあれば数える）。取込の終わりに、`data_root/jquants-fields.json` に、エンドポイントごとの `fetched_to`（その取込の期間の最後の日）・`rows`・`present`（欄名→行数）を書く（行を1つも受け取らなかったエンドポイントは、前の取込の記録を残す）。**読む欄が、受け取った行のどれにも無い**ときは、Service のログに1行出し、`quantsdig doctor` が `warn` の行で出す（検査の失敗にはしない。閾値は無く、0行かどうかだけ）。このファイルは見るためだけのもので、どの計算も読まない。消しても次の取込で作り直される。
  - 限界: 取得元が「値が無いときはキーごと省く」欄があれば、誤りでなくても出る（その場合は事実としてそう出る）。欄名は合っているが意味や単位を取り違えている誤りは見つからない。1行も返らない日（開示の無い日の `fins/summary` など）は何も分からない。
  - 【未確認】実際の答えでは未確認（このクラウドに実データが無い）。本番の最初の取込の後に `quantsdig doctor` の出力で確かめる。

### 2.3 組み込みの取得元の宣言

**既定**（2026-12-08、ユーザー決定: 段Aを進めつつ、速度低下がないことと、のちの拡張ができることを守る。今のプロバイダーと同じレベルにはしない）。J-Quants は、アプリが自分で読みに行く取得元の1つとして宣言する。日本銀行・JPX・人が取り込むファイル（ECB・CFTC・BIS）と同じ並びで、キーを入れなければ取らない。取得元ごとの宣言は `qrp_data::BUILTIN_SOURCES`（`crates/qrp-data/src/sources.rs`）にある。

| 欄 | 意味 |
| --- | --- |
| `id`・`name` | 変えない名前と、人が読む名前 |
| `kind` | `DATA`（データだけ。口座の機能は持たない） |
| `markets` | そのデータが使われる市場（`JP`・`FX`） |
| `needs_key` | 取得に本人のキーが要るか |
| `arrival` | `FETCHED`（Service が取得する）か `IMPORTED`（人がファイルを取り込む） |
| `relations`・`series` | 埋める Data Plane の relation と、`series/` のファイル |

- 1つの relation・ファイルは1つの取得元に属する。view が覆いを答える relation（`View::relation_coverage`）は、どれかの取得元に宣言されている（試験で確かめる。relation を足したら宣言も足す）。プロバイダーのプロセスが埋める物（`fx_bar_m1`・`series/fx_swap.csv`）は、ここには宣言しない。
- **外のプロバイダー（別プログラム、[provider.md](provider.md)）と同じ扱いにはしない。** 取り込みが Data Plane の書き込み（1回の公開・暗号化・欄名の確かめ・決算の取り直し）と一体で、式が読む欄とも結び付いているため。承認の手続きは持たない。
- **速さ**: 宣言を読むのは `GET /api/setup` だけ。式の評価・試算・取り込みの道は宣言を読まない。答えは manifest の範囲とファイルの有無から作り、行は読まない。
- **のちの拡張**: 別の市場（例: 米国株）を足す時は、その市場の群の relation を持つ取得元をこの表に足し、`markets` と `data_kinds` に値を足す。今の relation の名前とファイルは変えない（保存の形の変更はユーザーの許可が要る）。
- `GET /api/setup` は `sources`（宣言の各欄と、`holds`〔その取得元の行かファイルが1つでもあるか〕、`relations[]` の `{relation, rows, first, last}`、`series[]` の `{file, kept}`）と、`data_kinds`（実データとして持っている種類。`jp_equity`=日本株の日足がある、`fx`=為替の1分足がある。合成データのデモの足は数えない）を返す。画面は、どの画面を出すかをプロバイダーの名前でなく `data_kinds` と宣言で決める。

## 3. 出力（Data Planeのrelation）

保存形式（ファイル形式、分割単位、manifest）は内部扱いとする。意味として次の列を持つ。

| relation | 列 | key |
| --- | --- | --- |
| `daily_market` | `instrument_id`、`session_date`、`open`、`high`、`low`、`close`、`volume`（null可） | `instrument_id`＋`session_date` |
| `daily_adjustment` | `instrument_id`、`session_date`、`adjustment_factor`（null可） | 同上 |
| `source_null_ohlc` | `instrument_id`、`session_date` | 同上 |
| `calendar` | `session_date`、`division` | `session_date` |
| `classification` | `instrument_id`、`code`、`effective_from`、`name`、`sector33_code`、`sector33_name`、`market_code`、`product_category` | `instrument_id`＋`effective_from` |
| `fx_usdjpy` | `date`、`value`（null可。円/ドル） | `date` |
| `daily_market`（追加列） | `turnover`（`Va`、円、null可） | |
| `classification`（追加列） | `scale_category`（null可） | |
| `daily_valuation` | `instrument_id`、`session_date`、`market_cap`（`MktCap`、百万円、null可） | `instrument_id`＋`session_date` |
| `index_topix` | `session_date`、`open`、`high`、`low`、`close`（それぞれnull可） | `session_date` |
| `fins` | `instrument_id`、`session_date`（その行が使えるようになる取引日）、`period`（`CurPerType`、null可）、`fy_end`（null可）、`forecast_fy_end`（null可）、`sales`・`op`・`np`・`eps`、`sales_yoy`・`op_yoy`・`np_yoy`、`op_vs_forecast`・`np_vs_forecast`、`f_sales`・`f_op`・`f_np`・`f_eps`、`f_op_rev`・`f_np_rev`、`eq`・`ta`・`bps`・`roe`・`div`・`f_div`、`sched_1q`・`sched_2q`・`sched_3q`・`sched_fy`（決算区分ごとの発表予定日。日付〔1970-01-01からの日数〕、2026-11-08）、`disclosure_row`（決算短信などの開示が効く行なら1、予定日の変更だけの行なら0）、`cfo`・`cfi`・`cff`・`cash_eq`（直近の本決算のキャッシュ・フローと期末の現金及び現金同等物。円、2026-12-13）、`accounting_standard`・`consolidated`・`restated`・`statement_no`（直近の決算短信の会計基準・連結の別・訂正の通数・開示番号。2026-12-22）（数値はすべてnull可） | `instrument_id`＋`session_date` |
| `delisting_notices` | `instrument_id`、`usable_from`（その行を判断に使える最初の取引日）、`delisting_date`（null可）、`announced_on`（決定日。null可）、`announced_precision`（0 不明・1 日）、`source`（0 指定履歴・1 上場廃止一覧・2 一覧のバックナンバー）、`status`（0 有効・1 取消。今は常に0）、`reason`（null可） | `instrument_id`＋`usable_from` |
| `delisting_fetches` | `date`（取得した日）、`list_rows`・`history_rows`（そのページの行数。取れなかった・拒否したページはnull） | `date` |
| `supervision_events` | `instrument_id`、`usable_from`（その行を判断に使える最初の取引日）、`event_date`（指定または解除の日）、`event`（0 確認中指定・1 審査中指定・2 解除）、`source`（0 当年のページ・1 年別のページ）、`status`（0 有効・1 取消。今は常に0） | `instrument_id`＋`usable_from` |
| `fx_bar_m1` | `pair`（通貨ペア。`USD_JPY`）、`open_time`（その1分の始まり。UTC）、`bid_open`・`bid_high`・`bid_low`・`bid_close`、`ask_open`・`ask_high`・`ask_low`・`ask_close`（[4.13](旧番号 413-fxの1分足fx_bar_m1)、2026-11-23） | `pair`＋`open_time` |
| `fx_instrument` | `registered_on`（登録した日）、`code`（ペア番号。15 から）、`provider`・`key`・`display`・`base`・`quote`・`price_digits`・`tick`・`pip`・`synthetic`（[4.13](旧番号 413-fxの1分足fx_bar_m1)、2026-12-29。追加のみ） | `registered_on`＋`code` |
| `crypto_bar_m1` | `symbol`（暗号資産の銘柄。`BTC_JPY`）、`open_time`（その1分の始まり。UTC）、`open`・`high`・`low`・`close`（約定値）、`volume`（その1分の出来高）（[4.22](旧番号 422-暗号資産の1分足crypto_bar_m12026-12-10)、2026-12-10） | `symbol`＋`open_time` |
| `margin_interest` | `instrument_id`、`published`（公表日。この日より後の取引日の判断で読める）、`date`（申込日＝残高の時点）、`told`（公表日を取得元が言っていれば1）、`issue_type`、`short`・`long`・`short_negotiable`・`long_negotiable`・`short_standardized`・`long_standardized`（株数）、同じ6つの `…_value`（円）（数値はすべてnull可。[4.17](旧番号 417-信用取引残高と業種別空売り比率margin_interestshort_ratio2026-12-06)） | `instrument_id`＋`published` |
| `short_ratio` | `date`（売買の日）、`sector33`（33業種コードの数値。`0050` は50）、`sell_ex_short`・`short_restricted`・`short_other`（円、null可。4.17） | `date`＋`sector33` |
| `short_positions` | `instrument_id`、`published`（公表日）、`reporter_key`（報告者を表す数。4.19）、`calculated`（計算日＝残高の時点）、`ratio`・`shares`・`units`、`previous`・`previous_ratio`（直近の報告の計算日と割合）、`reporter`・`principal`・`fund`・`notes`（どれもnull可。4.19） | `instrument_id`＋`published`＋`reporter_key`＋`calculated` |
| `margin_alert` | `instrument_id`、`published`（公表日）、`date`（申込日＝残高の時点）、`reasons`（公表の理由のビット）、`regulation`（規制区分の3桁の文字列、null可）、数値15個（null可。4.19） | `instrument_id`＋`published`＋`date` |
| `index_bars` | `date`、`index`（指数コードを16進の数として読んだ値。`002A` は42）、`open`・`high`・`low`・`close`（null可。4.19） | `date`＋`index` |

市場はJPX、通貨はJPYに固定する（取得元が日本株日足だけのため）。`fx_bar_m1` だけは別で、為替の通貨ペアの値をそのまま持つ（4.13）。

保存形式（**既定**、[verification.md](verification.md#33-設計の原則)の「そのまま使える形」に従う。実装は `crates/qrp-data`）:

- `data_root/data-plane/` に、relationごとの非圧縮Arrow IPCファイル（1ファイル1 record batch）を置く。読む側はファイルをmemory mapし、列をコピーせずに参照する。
- **既定**（2026-10-21）: ファイルのfooterとmessageの見出しはmapを通さず `pread` で読み、viewを開くだけではmapのページに触れない。Linuxでは、1つのファイルの列のバッファを1つおきに別のmap領域にする（`madvise(MADV_DONTDUMP)`。core dumpから外すだけの指定）。Linuxはfault時に前後64KBのcache済みページもまとめてmapする（fault-around）が、領域はまたがないため、読んだ列の隣の列のページが常駐しない。
- **既定**（2026-10-21）: 銘柄別のrelationの読み出し（`View::daily_market` 等）は、銘柄ごとのchunkの一覧を作らず、選んだ範囲（`Selection`）を返す。銘柄の行は、必要になったときに各セグメントの「銘柄ごとの最初の行」の索引（viewがセグメントごとに1回作る。少数の銘柄だけなら二分探索）から求める。1日の全銘柄の行は、その日のセグメントを日付で1回選んでから引く（`Selection::on_day`）。セグメントの数（月の数）が増えても、読み出しのメモリは増えない。
- **既定**（2026-10-21、P8）: 長い期間を読むバッチ（DigScript評価、Strategy Previewの日ループ）は、期間を暦月の窓に分けて順に読む。窓（`View::window`）は、その日付範囲に重なる月のセグメントのファイルを、要るrelation（`Relations`）の分だけ改めてmemory mapし、窓を閉じるとunmapする。viewを開いたときのmapには触れない。理由: macOSは `madvise` ではファイルのページを手放さず、unmapでだけ手放すため、期間全体のmapを読み進めると読んだページがすべて常駐する（10年×4,400銘柄の `case_b` で約770MB）。セグメントの「銘柄ごとの最初の行」の索引はviewのものを使い、窓をいくつ開いても1回だけ作る。1つの窓の月数は窓の予算（`View::set_window_bytes`、既定 `WINDOW_BYTES` = 192MiB）から決め、窓は暦月0（0年1月）から数えたその月数ごとの区切りとする（`window_span`、`month_windows`。期間全体がその月数以内なら区切らない。規則は[verification.md](verification.md#33-設計の原則)）。
- 銘柄別のrelation（`daily_market`、`daily_adjustment`、`source_null_ohlc`、`classification`）は、`instrument_id` の代わりに銘柄辞書（view内の追記専用の一覧）の位置を持ち、銘柄×日の順に並べる。1銘柄の期間は各列の連続した範囲になる。行ごとの `source`・`lineage` 等の文字列列は持たない。`classification` の文字列列は辞書符号化する。
- 追加は追記専用のセグメント（ファイル）として書く。既存セグメントの日付範囲に入る行（再受領・過去の追加）は、そのセグメントを書き直す。
- **既定**（2026-10-21）: 銘柄別のrelation（`daily_market`、`daily_adjustment`、`source_null_ohlc`、`classification`、`daily_valuation`、2026-10-27から `fins`）のセグメントは、日付列（`session_date`・`effective_from`。UTCの暦日）の暦月で分け、1か月を1つのセグメントにする。取込は、受け取った行の日付範囲に重なるセグメントと、その範囲の最初と最後の月にある1か月だけのセグメントを、月ごとに1つのセグメントへ書き直す（日次の追加はその月のセグメントを書き直す）。月をまたいで結合しない。セグメントの数は月の数で決まるため、20での結合は使わない。理由: 行が銘柄×日の順に並ぶため、全期間が1つのファイルだと、期間を限ったPreviewでも全銘柄を読めばファイルの大半のページに触れる（1ページに複数銘柄の行が入る）。本番（macOS）では250日×全銘柄のStrategy PreviewのRSS約125MBのうち約100MBがファイルのページで、44日でも約100MBだった。macOSは `madvise(DONTNEED)` ではファイルのページを手放さない。月で分ければ、読む月のファイルにだけ触れる。
- **既定**: 日付だけをkeyとするrelation（`calendar`、`fx_usdjpy`、`index_topix`）は1日1行で日付順に並ぶため、期間の読み出しはもとから連続した範囲になる。月で分けず、1つのrelationのセグメントが20を超えたら1つに結合する（従来どおり）。
- **既定**: 月で分ける前に書いた、月をまたぐセグメントもそのまま読む。取込の日付がそのセグメントの日付範囲に入ったときだけ、それを月ごとに分けて書き直す（範囲より後の日の追加では書き直さない）。`qrp relayout-data-plane`（[runtime.md](runtime.md#1-操作cli--mcp)）は、現在のviewを月ごとのセグメントに並べ直した新しいviewとして公開する（`DataPlane::relayout`）。値・変更ログ・銘柄辞書は変えない。置き換えたファイルと前のviewのmanifestはこのとき消さず、次の取込のpublishが、現在のviewが参照しないものとして消す（従来の掃除）。読み方が変わらないため、保存形式の版 `format` は変えない。
- `division` は `HolDiv` の数値（0〜3）として持つ。
- manifestは保存形式の版 `format` を持つ（**既定**。2026-10-21の列追加で2、2026-10-25の `classification.margin_code` で3、2026-10-27の `fins` で4、2026-11-05の `fins.eq`・`ta`・`bps`・`roe`・`div`・`f_div` で5、2026-11-08の `fins.sched_*`・`disclosure_row` で6、2026-11-23のrelation `fx_bar_m1` で7、2026-12-06のrelation `margin_interest`・`short_ratio` で9、2026-12-13の `fins.cfo`・`cfi`・`cff`・`cash_eq` で11、2026-12-22の `fins.accounting_standard`・`consolidated`・`restated`・`statement_no` で13）。有料データを暗号化したview（[4.14](旧番号 414-有料データの暗号化2026-11-28ユーザー決定j-quants分だけ作る作っておきたい)）だけは14で、並びは13と同じ（2026-11-28。形式7のときは8、形式9のときは10、形式11のときは12）。別の版のviewは開かずに `DATA_PLANE_FORMAT_OUTDATED` とする。HTTP APIでは、Data Planeを開く要求は500 `INTERNAL` ではなく409 `DATA_PLANE_FORMAT_OUTDATED`（データ設定画面〔`/setup`〕での取り直しと `qrp upgrade-data-plane` を案内する文つき）を返し、`GET /api/setup` は200で `data_plane_format_outdated: true`（`coverage` はnull）を返す（画面が開けて、取り直しの案内を出せる）。古い定義のデータは捨ててよい（ユーザー決定 2026-10-13）ため、移行は原則として持たず、`data_root/data-plane/` を消して取り直す。**例外**（2026-10-25）: 2から3へは `qrp upgrade-data-plane`（[runtime.md](runtime.md#1-操作cli--mcp)、`DataPlane::upgrade`）で移す。`classification` の日ごとに `equities/master` を1回要求し（5年で約1,200要求。全部の取り直しは約3,700要求）、`classification` の月のセグメントを、銘柄と `effective_from` で引いた `margin_code` の列を足して書き直す。ほかのrelationのファイル・変更ログ・銘柄辞書・lineageは変えず、どの日も書き直したことにしない（前の版の値は変わらないため、派生storeの状態はそのまま使える）。答えにあって `classification` にない行は足さず数だけ報告し、答えにない行の `margin_code` はNULLとする。契約の期間（J-Quantsの接続確認の `start`。日ごとに先頭が進む）より前の日は要求せず（J-Quantsが400で断るため）、その日の行の `margin_code` はNULLとし、日数を報告する（2026-10-26、本番の移行が2021-10-25の要求で `JQUANTS_HTTP_400` になったため。その後の日の値で埋めない）。すべての日の答えがそろうまで公開しない（途中で失敗すればviewは2のまま）。理由: 全部の取り直しは1時間以上かかり（写しで184分）、要求の約3分の2は変わらない日足・時価総額である。3から4へも同じコマンドで移す（2026-10-27）: `calendar` の最初の日から最後の取引日までの暦日ごとに `fins/summary?date=X` を1回要求し（5年で約1,830要求。Lightの60/分で約30分）、日次取得と同じ規則（[4.10](旧番号 410-決算短信fins)）で全取引日の `fins` の行を作って月ごとのセグメントに書く。前の取引日がない最初の取引日には、その日までのすべての開示が効く。400・403の日は開示なしとして数だけ報告する（契約の期間より前の日は要求しない）。答えにあってData Planeにない銘柄の開示は保存せず数だけ報告する。2のviewは2→3と3→4を続けて行い、1回で公開する。ほかのrelationのファイル・変更ログ・銘柄辞書・lineageは変えず、どの日も書き直したことにしない（前の版の式は `fins` を読まないため、派生storeの状態はそのまま使える）。4から5へも同じコマンドで移す（2026-11-05）: 3から4と同じ要求（暦日ごとに `fins/summary` を1回）で `fins` の全行を作り直し、現在の `fins` のセグメントを置き換える（古いセグメントのファイルは参照されなくなる）。作り直しの規則は日次取得と同じで、前の列（`sales` など）の値は、J-Quantsが同じ日に前と同じ答えを返す限り変わらない。前の版の式は新しい列を読まないため、派生storeの状態は（評価器のコードの識別が変わらない限り）そのまま使える。答えにあってData Planeにない銘柄の開示は保存せず数だけ報告する。**窓の外の日**（Mac実測 2026-11-05）: 4のviewを5へ移すとき、J-Quantsの契約の期間の始まりより前の日は答えが得られない（その始まりは毎日1日ずつ進む）。そのため `fins` を答えだけから作り直すと、前の版が持っていたその期間の開示が消える（実測: 2021-10-25〜11-04の11日で、2021-11〜2022-02の `np` の欠損が増えた）。これを避けるため、最初に答えが得られた日（`from`）以後の最初の取引日 `P` までの `fins` の行は、4のviewの行をそのまま残し（新しい6列は不明〔NULL〕）、`P` より後の取引日を、残した行から続けて、`from` 以後の開示で作る。答えが1日もないときは4のviewの行をすべて残す。残した行の数をupgradeの報告に出す。4のviewがない（2または3から上げる）ときは、前の版に開示がないので今までどおり答えだけから作る。5のviewでは何もしない。 5から6へも同じコマンドで移す（2026-11-08）: 暦日ごとに `fins/summary?date=X` と `fins/earnings-date?date=X` を1回ずつ要求し（5年で約3,660要求、Lightの60/分で約1時間）、`fins` の全行を日次取得と同じ規則（[4.10](旧番号 410-決算短信fins)・[4.12](旧番号 412-決算発表予定日fins-の予定日の列)）で作り直す。`fins/summary` を取れない日より前の行は5の値のまま残し（予定日の列はNULL、`disclosure_row` は1）、`fins/earnings-date` を取れない日は予定日なしとして数だけ報告する。形式が変わるので派生storeの状態は使えず、作り直される。 6から7へも同じコマンドで移す（2026-11-23、ユーザーが設計案どおりに許可）: 足すのは空のrelation `fx_bar_m1` だけなので、取得元には何も要求せず（J-Quantsの鍵も接続も要らない）、relationのファイルは1つも書き直さない。新しいviewのmanifestは、同じファイルを新しい `format` で並べる（観測の索引だけは公開のたびに作るので新しいファイルになる）。変更ログ・銘柄辞書・lineageは変えず、どの日も書き直したことにしない。派生storeの状態は、形式の番号が変わるので次の計算で作り直される（値は同じ）。**戻し方**: この公開だけは前のview（6）のmanifestとファイルを消さないので、次の公開（次の取込）までは、`data_root/data-plane/CURRENT` に前のview番号を書き戻し、前のbuildへ戻せば元の状態で読める。次の公開の後は、前のviewが参照していたファイルが消えうるので、upgrade前に取った `data_root/data-plane/` の写しから戻す。 9から11（暗号化したviewは10から12）へも同じコマンドと画面のボタンで移す（2026-12-13、ユーザー許可（両方足す））: `fins` に `cfo`・`cfi`・`cff`・`cash_eq` の4列が増える。取得元には何も要求せず、`fins` のセグメントだけを、行とその順はそのまま、新しい4列を不明（NULL）として書き直す（暗号化したviewでは暗号化したまま。6・7・8のviewも同じ）。ほかのrelationのファイル・変更ログ・銘柄辞書・lineageは変えず、どの日も書き直したことにしない。派生storeの状態は、形式の番号が変わるので次の計算で作り直される（前からある列の値は同じ）。4列の値は、その後の `quantsdig refetch-fins`（[4.10](旧番号 410-決算短信fins)）で保存済みの行に入り、日次の取込では新しく届いた本決算から入る。戻し方は6から7と同じ（次の公開までは `CURRENT` に前のview番号を書き戻して前のbuildへ。その後は写しから）。前のbuild（配布済みのベータ版を含む）は11・12のviewを読めず `DATA_PLANE_FORMAT_OUTDATED` を返すので、移した後に前のbuildへ戻るときは戻し方の手順が要る。 11から13（暗号化したviewは12から14）へも同じコマンドと画面のボタンで移す（2026-12-22）: `fins` に `accounting_standard`・`consolidated`・`restated`・`statement_no` の4列（[4.10](旧番号 410-決算短信fins)）が増える。移し方は9から11と同じ（取得元には何も要求せず、`fins` のセグメントだけを、行とその順はそのまま、新しい4列を不明〔NULL〕として書き直す。ほかのrelationのファイル・変更ログ・銘柄辞書・lineageは変えない）。9以前のviewは、1回の移しで13（14）まで上がる。4列の値は `quantsdig refetch-fins` で入る。前のbuildは13・14のviewを読めず `DATA_PLANE_FORMAT_OUTDATED` を返す。

## 4. 規則

### 4.1 銘柄IDとcode

- `Code` は `^[0-9A-Z]{4}[0-9]$` でなければ `JQUANTS_INVALID_INSTRUMENT_CODE` で拒否する。
- `instrument_id` は、5桁目が `0` なら `"JP_" + 先頭4文字`、それ以外は `"JP_" + Code` とする。

### 4.2 日足の受入

- OHLCがすべてNULLの取得元行は価格行にせず、`source_null_ohlc` に入れる。
- 有効な価格行が1件もない日の応答は、その日を公開しない。その日が**取得元がまだ出していない日**か**売買のなかった取引日**かは、後の取引日で分ける（**既定** 2026-12-14）。
  - 後の取引日に価格行がある（同じtaskの後の日で取れた、または Data Plane がその期間より後の価格行をすでに持つ）なら、売買のなかった取引日として扱い、taskは止めず、その日まで取得済み（`completed_through`）に数える。その日は「暦にあるが価格行のない営業日」で、評価では欠損である（4.4）。Serviceのlogに1行書く。
  - 後の取引日に価格行が無ければ（期間の最後の日々）、取得不可（`JQUANTS_DAILY_NOT_AVAILABLE`）としてtaskを `FAILED` にし、次回の取得で再試行する。
  - 理由: 2020-10-01 は東証がシステム障害で終日売買を止めた日で、暦は営業日だが価格行が1件もない。それまでは期間の途中でも `FAILED` にしていたので、この日を含む期間は何度再開しても終わらなかった（本番の過去10年ぶんの取得で起きた）。取得元は日を順に出すので、後の日が出ていれば、その日だけ後から出ることは待っても起きない。後から値が出たときは、その日の計画を流せば取り込まれる。
  - 売買のなかった取引日は、その日の銘柄情報・時価総額・Standardの系列・全NULLの行（`source_null_ohlc`）・調整係数も取り込まない（[known-limits.md](known-limits.md) K37。2020-10-01 に係数のある銘柄があったかは未確認）。その日の決算短信は、次の取引日の `fins` の作り直しに入る（4.10）。
- `Va` は非負またはnullで、違反は `JQUANTS_INVALID_TURNOVER`。valuationの `MktCap` は非負またはnull（数値の文字列と `""` も受け付ける。応答の形を実物で未確認のため）で、違反は `JQUANTS_INVALID_MARKET_CAP`。TOPIXの四本値は正またはnullで、違反は `JQUANTS_INVALID_PRICE`（**既定**）。
- OHLCが真偽値・非有限なら `JQUANTS_INVALID_PRICE` で拒否する。一部がNULLの行でも、NULLでない値が真偽値・文字列なら拒否する（**既定**）。volumeは非負またはnullで、違反は `JQUANTS_INVALID_VOLUME` で拒否する（**既定**）。
- **既定**: 応答の形の違反（JSONでない、`data` がない、`Date` が `YYYY-MM-DD` でない、同じ銘柄・日の行が重複する、`pagination_key` が残っている＝ページが揃っていない応答）は `JQUANTS_INVALID_RESPONSE` で拒否する。`equities/master` の文字列fieldが文字列・null以外の場合も同じ。拒否した応答は1行も取り込まない。
- OHLCの一部だけがNULLの行は、全NULLと同じく `source_null_ohlc` へ分け、取込は止めない（既定、ユーザー一任 2026-10-20）。
- 公開済みの日の価格を異なる値で再受領しても、取込は止めない（ユーザー決定 2026-10-20）。新しい値を採用し、置き換えた旧い行と差分を変更ログ（`data_root` 内の追記専用ファイル）に残す。同じ値の再受領は何も記録しない。
- **既定**: 価格行だった銘柄・日をOHLCのNULLで再受領した場合（またはその逆）は、行を `daily_market` と `source_null_ohlc` の間で移し、消えた側の旧い行を変更ログに残す。再受領した応答に含まれない銘柄・日は変えない。
- **既定**: 同じ規則（異なる値は置き換えて変更ログに残す、同じ値は何も記録しない）を `calendar`、`classification`、`fx_usdjpy` にも適用する。
- **既定**: 変更ログは `data_root/data-plane/change-log.jsonl`（JSON Lines）とする。1行が1件で、`view`（公開したviewの番号）、`kind`、`relation`、`key` を持つ。`kind` は `replaced`（`old`＝旧い行、`new`＝新しい行または削除ならnull、`changed`＝値が変わった列）と `adjustment_factor_null`（NULLのAdjFactorを保存した）の2つ。viewは記録済みのログの長さを持ち、公開前に失敗した取込が書いた末尾は次の取込の開始時に切り捨てる。
- 置き換えた値は、それより前の判断時刻のPreviewでも使われる。日足では取得元の改訂・公表遅延を対象外とするため（ユーザー決定 2026-10-18）、これを先読みとして扱わない。`classification` の `effective_from` も同じ理由で、取得時刻を持たない。

### 4.3 調整係数（AdjFactor）

- 調整前のOHLCVは変えず、`AdjFactor` を `daily_adjustment` に別に持つ。OHLCが全NULLの日の係数も保存する。
- `AdjFactor` がNULLの値はNULLのまま保存し、取込の変更ログに記録する（`adjustment_factor_null`。同じ値の再受領では記録しない）。`adj_*` の計算では1として扱う（[dsl.md](dsl.md)、ユーザー決定 2026-10-20）。0以下・非有限・真偽値・文字列は `JQUANTS_INVALID_ADJUSTMENT_FACTOR` で拒否する。
- 同じkeyの係数を異なる値（NULLと値の違いを含む）で再受領しても、取込は止めない（ユーザー決定 2026-10-20、価格と同じ扱い）。新しい値を採用し、旧い値を変更ログに残す。同じ値の再受領は何も記録しない。

### 4.4 暦

- `HolDiv` は `0`〜`3` のいずれか。要求した期間の全日が揃い、日の重複がないこと。違反は `JQUANTS_CALENDAR_INVALID`、欠けは `JQUANTS_CALENDAR_PARTIAL`。
- 東証の取引日は `HolDiv` が `1` または `2` の日とする（`3` は東証株式の取引日ではない）。
- **既定**（2026-10-22）: viewの暦（`View::calendar`）は、`daily_market` に価格行がある最初の日から始める。それより前の暦の日は、保存はするが読み出さない（`daily_market` が空なら暦も空）。理由: 取得taskは暦を期間の初めから公開するが、その期間の最初の日々の日足が取れない（`JQUANTS_DAILY_NOT_AVAILABLE`、契約の期間の外など）と、暦の先頭に価格行の1つもない営業日が残る。その日は観測していない日であり、暦の先頭とすると、評価の暖機（`DSL_INSUFFICIENT_HISTORY` が示す開始日）と派生storeの区切りがその日から数えられ、示した開始日から始めても最初の日の窓が欠ける（本番で暦が2024-06-24、日足が2024-06-25から始まっていた）。暦を使う全ての読み手（評価の格子、派生store、Strategy・FeatureのPreview）がこの暦を使う。期間の途中の価格行のない営業日は対象外で、従来どおり欠損として扱う。
- **既定**（2026-12-14）: 手持ちの暦の最初の日より前で終わる期間を取るとき（過去へ延ばす取得）、取得taskは、期間の終わりの翌日から手持ちの暦の最初の日の前日までの暦も `markets/calendar` に聞いて保存する。理由: 暦は期間の日だけを保存するので、間の日（期間が金曜で終わり、手持ちが月曜から始まるときの土日など）が抜けると、暦の先頭から暦日が欠けなく揃わず、どの評価も `DSL_UNRESOLVED_CALENDAR` で止まる（[dsl.md](dsl.md)。本番で 2021-10-23・24 が抜けて起きた）。間に営業日があれば、その日は価格行のない営業日として欠損で扱う（上の既定の「期間の途中」と同じ）。
- 暦は先の日を含むので、「取得済み日」の判定に使わない。**取得済み日**は `daily_market` に価格行がある最後の観測日とする。日次取得はその翌日から取得できる最新日までを取る。

### 4.5 時刻

- 観測日S（`session_date`）の値の `available_time` はSの18:00 JST（同日09:00 UTC）とする。これは判断時刻Dと同じ値である（[Glossary](../glossary.md)）。
- **既定**: この規則は定数とし、設定ファイルを持たない。契約プランによる配信遅延は「取得できる最新日」にだけ効き、Dへ加算しない。
- 取得した実時刻を、過去の `available_time` や `decision_time` へ代入しない。

### 4.6 公開と読み取り

- 取込は全relationを検証してから、1つの新しいviewとして原子的に公開する。失敗したら旧viewをそのまま残す。
- 検証は公開時に1回だけ行う。読む側は公開済みのviewを信じ、要求のたびに全行を検査しない。
- 1つの要求（Previewなど）は開始時に読んだ1つのviewで完走する。途中で新しいviewが公開されても、その要求の結果を拒否しない。
- **既定**: 公開はmanifest（`views/<番号>.json`）を書いてから `CURRENT` をrenameで置き換える。読む側はviewを開く間（全ファイルをmemory mapするまで）だけ共有ロックを持ち、公開後の不要ファイルの削除は排他ロックで待つ。同じ値だけの取込では新しいviewを公開しない。
- **既定**（2026-10-21、P8）: 開いたviewは、閉じるまで `readers/<view番号>.lock` を共有ロックで持つ（`read.lock` を放す前に取る）。公開後の掃除は、そのロックを取れない古いview（どこかで開いている）のmanifestと、それが参照するファイルを消さずに残し、閉じた後の掃除で消す。理由: 窓（3章）は読み進めるたびにviewのファイルを改めて開くため、要求の途中で新しいviewが公開されても、開いているviewのファイルは消えてはならない。取込自身が読む前のviewはこのロックを持たない。
- 1つの要求は、必要な期間×列を1回だけ読む。母集団判定・Feature評価・約定で同じ読込結果を共有し、同じデータを別々に読み直さない。
- **既定**（2026-10-21、P6）: 公開は、そのpublishが書き換えた最も早い日（`rewritten_from`）を報告する（`Publication::Published`）。書き換えとは、公開前のviewの `daily_market` の最終日以前の日について、銘柄別・日付だけのrelation（`index_topix` を除く。`fx_usdjpy` は式が読むので含める〔2026-10-25〕）の行を置き換え・削除・追加したことをいう。最終日より後の日の追加（日次の追記）は書き換えではない。manifestは、Data Planeの系統（`lineage`。最初の公開で付ける識別子）と、直近256回分の書き換え（`rewrites`: 公開したview番号と `rewritten_from`）を持つ。派生store（4.8）はこれで、自分が作られた後に書き換えられた最も早い日を知る（`View::rewritten_since`）。

### 4.7 ドル円（日本銀行 FXERD04）

- ユーザー決定（2026-10-25）: 取得元はFRED DEXJPUSから日本銀行の東京市場 ドル・円 スポット17時時点（`FM08` `FXERD04`、円/ドル、1998-01-05〜）に替えた。用途はFeature・Strategyの式（[dsl.md](dsl.md#3-入力) の `usdjpy`）。Strategy Preview結果の背景表示はやめた（必須ではないので、なくしてよいという判断）。
- 日本銀行は日の値を約2営業日後の朝（原則8:50頃）に公表する（2026-10-25に実機で確認した1回: 10-23〔金〕の更新で10-21〔水〕の値まで）。判断日に式へ見せる値は [dsl.md](dsl.md#3-入力) で決める。
- 取得元のnull（日本銀行の休日）はnullとして保存し、補完しない。応答の最後の値のある日より後のnullは保存しない（公表前の日かもしれないため。次の取得が読み直す）。
- 値は正の有限数（数値、または数値の文字列）、日付は `YYYYMMDD`（数値または文字列）でなければならない。違反、`SURVEY_DATES` と `VALUES` の長さの違い、同じ日の重複、`STATUS` が200でない応答、`FXERD04` のない応答は `BOJ_INVALID_RESPONSE` で拒否する（**既定**）。
- 新しい定義が正（常設）のため、FREDのころの `fx_dexjpus` は読まない（Data Planeに残っても使わない）。Queueに残るFREDのtask（`source` `fred`）は読めるが、再開できず、待機中なら `SOURCE_RETIRED` で失敗にする。
- vintage・改訂履歴は扱わない。日本銀行が過去の値を直したときは、取り直した値で置き換える（4.3の規則）。
- 利用規約: 公開するサービスで使うときは日本銀行への連絡とクレジット表示が要る。QRPは個人の運用で公開しないため、どちらも持たない（推測による判断。公開するなら改める）。

### 4.8 派生store（前置状態のArtifact）

（ほかに、QQLの比べる相手の累積指数 `benchmarks/` を置く。[qql.md](qql.md#比べる相手の累積指数既定-2026-10-25)。`nodes/` の外なので、ノードの保持と消去の対象ではない。）

保存したStrategy・Featureの式について、開始点からの全ての日に依るノード（[dsl.md](dsl.md#7-評価)のprefix関数と `month_start`。以下「保存するノード」）の、決まった日の後の状態を保存し、評価をその近くから再開する。期間の長さによらず、最後の1日の判断を一定の時間で出すためのものである（P6/P7）。

- ユーザー決定（2026-10-22）: 履歴関数（`lag`・`difference`・`pct_change`・`rolling_*`・`ema`・`rci`）の状態は保存しない。再利用されていないのではないか、という利用者の指摘を受けて本番の派生storeを読むと1,695MB（51ノード×27の月の区切り）で、その大半は履歴関数の状態（銘柄ごとに入力の直近のn−1個・`ema` は4·span−1個の値と理由）だった。これはData Planeにある入力の値（または計算し直せる値）の写しで、重なる区切りの間と、同じ入力で窓だけ違うノードの間で重複していた。保存するのは、開始点からの全ての日に依るprefix関数（`wilder_mean`・`cumulative_max`・`cumulative_sum`・`bars_since`）と `month_start` の状態（laneごとに数個の数）だけとし、履歴関数の窓は、再開する評価がData Planeから読み直して計算する（下の再開の規則、[dsl.md](dsl.md#7-評価)）。保存形式を `QRPSTAT3` に変えた（それより前の区切りは、評価器のコードの識別と形式が違うので使わず、次のバッチが消す）。
- 2026-10-24: `ema` を `start` からの再帰（prefix関数）に変えたので、`ema` の状態も保存する（`wilder_mean` と同じ型、種類の番号13）。欠損日を飛ばす変更（[dsl.md](dsl.md#6-欠損理由)）でprefix関数の欠けの印をやめ、保存形式を `QRPSTAT4` に変えた（前の形式の区切りは使わず、次のバッチが消す）。

- **既定**（2026-10-21）: 派生storeに書くのは、日次の計算（[1.1](#11-日次取得既定)。確報の後の夜に1回）と、保守コマンド `qrp build-derived-store`（[runtime.md](runtime.md#1-操作cli--mcp)）だけである。Preview（Strategy・Feature、掃引）は読むだけで書かない。
- **既定**: 派生storeは結果に必要ない。使える状態がなければ、Previewはこれまでどおり暦の先頭（必要な最初の日）から計算する。使っても使わなくても、値・理由・一時領域の全ファイル（`area.json` を含む）はbit単位で同じ。
- **既定**: 置き場所と形式。`<data_root>/derived/`（`qrp_data::DERIVED_DIR`）に次を置く。
  - `write.lock`: 書き手（バッチと保守コマンド）が `flock` の排他で持つ。読み手はロックを取らない。
  - `nodes/<計算id>/manifest.json`: 1つのArtifact（1つのノード）。計算idはノードの正規形（演算・宣言・lane・子ノードの計算id）のSHA-256（16進小文字）で、同じ形のノードはどのStrategy・Featureからでも同じArtifactを使う。manifestは、計算したコードの識別（`code`: 評価器のsourceのSHA-256）、Data Planeの保存形式（`data_format`）と系統（`lineage`）、計算したview番号（`view`）、暦の最初の営業日（`first_day`）、状態の最後の日（`valid_through`）、そのノードが生きていた最後のバッチの時刻（`live_at`、Unix秒。下の保持と消去）、区切りの一覧（`boundaries`）を持つ。
  - `nodes/<計算id>/<seen>.<一意名>.state`: 区切り。暦の最初からseen個の営業日を見た後の、保存するノードの全laneの状態。laneは、銘柄のノードなら各銘柄（銘柄idが名前）、市場の集計の後のノードなら市場の1本（名前 `market`）、業種キーの集計の後のノードならその期間に現れた各業種キー（キーが名前）である。区切りは毎暦月の最初の営業日の前（月の窓の境界、[verification.md](verification.md#33-設計の原則)）と、`valid_through` の前日・当日の後に置く。2進の形式（`QRPSTAT3`、計算id・seen・laneの種類・viewの銘柄idの並びのSHA-256・laneの名前と状態）で、末尾32バイトは残りのSHA-256。
  - universe（母集団）は保存しない（日ごとに閉じるので、再開する日から作れば足りる）。
- **既定**: 使える条件。区切りは、manifestの `code`・`data_format`・`lineage`・`first_day` が今のコードとviewに一致し、暦のseen−1番目の営業日がその区切りの最後の日（`last_day`）と一致し、manifestのview以後の公開が書き換えた最も早い日（4.6）がその日より後（または書き換えがない）のときだけ使う。manifestのview以後の書き換えの記録が残っていないとき（その後に書き換えのある公開が256回を超えた）は使わない。ファイルが読めない・壊れている・形式が違う・hashが合わない区切り、銘柄の並びのSHA-256が今のviewと違う区切り（銘柄が増えた・減った。市場・業種キーの状態はその銘柄の上で計算したものなので、銘柄のノードと同じく使わない）、laneの名前の組が今と違う銘柄・市場の区切りは使わない。業種キーのノードは、評価する期間に現れる業種キーの状態をすべて持つ区切りだけを使う（業種の付け替えで新しいキーが現れたら、次の作り直しまでその式は暦の最初から計算する）。どれも、使わずに計算するだけで失敗にしない。
- **既定**（2026-10-22）: バッチは、計算する項目（`UP_TO_DATE`・拒否・`LOW_DISK` でない項目）の全ての式を1つのplanにして評価する（出力の範囲〔銘柄・市場・業種キー〕が違う式も一緒にし、各式はその範囲の全laneで評価する。`Targets::Every`）。同じ正規形のノードは1回だけ日ごとに計算し、状態も1回だけ保存する。評価はPreviewと同じ評価器（`qrp_dsl::eval::run`）で行う。評価の暦（暖機・`start`）を拒否する項目（`DSL_INVALID_START`・`DSL_INSUFFICIENT_HISTORY` など）は、評価の前に同じ検査（`check_build`）で除き、その理由を報告する。保存するノードのすべてに使える区切りがある項目は1つのplanで再開し、他の項目（新しく保存した定義など）は1つのplanで暦の最初から計算する（2026-10-22の窓の状態をやめた変更から。それまでは再開する区切りごとに1つのplan。日次では全項目が再開するので1つになる）。保存するノードを持たない項目（履歴関数だけの式）は `NO_STATE` とし計算しない。両方のplanにあるノードは両方で計算し、状態は同じになる。項目の `ms` は、その項目を計算したplanの評価の時間である。記録された状態は、項目ごとに評価したときとbit単位で同じ（`crates/qrp-dsl/tests/derived.rs`）。
- **既定**（2026-12-15）: 1つのplanにするのは母集団が同じ項目だけである。母集団は式の `universe(…)` の動的な項と、primary の import の絞り（`markets`・`sectors`・`scales`・`price`・銘柄コード）で、評価ごとに1つなので（dsl.md の `DSL_RESTRICTION_MIXED`）、母集団の違う項目は母集団ごとに別のplanで評価する（再開するか・暦の最初からかの分け方は母集団ごとに同じ）。1つの項目の中で式の母集団が違う項目はその項目だけのplanにする（評価が断ればその項目だけが `DSL_RESTRICTION_MIXED`）。それまでは計算する全項目を1つのplanにしていたので、絞りの違う定義が2つ保存されていると、計算する項目の全部が `DSL_RESTRICTION_MIXED` になり、状態が1つも保存されなかった。保存される状態は項目ごとに評価したときとbit単位で同じ（`crates/qrp-dsl/tests/derived.rs` の `items_of_different_populations_are_each_stored`）。
- **既定**（2026-10-22、窓の状態をやめた変更から）: 再開。保存するノードごとに、そのノードの値が要る最初の日（出力の最初の日から、上にある履歴関数の窓の幅だけさかのぼった日）以前の最も新しい使える区切りを選ぶ。評価は、選んだ区切りの日と、それらのノードの下や他の枝の履歴関数が窓を読み始める日のうち最も早い日から始め、履歴関数は空の状態から計算し直し、保存するノードは自分の区切りの日にその状態を入れる（規則の詳細は[dsl.md](dsl.md#7-評価)）。それまでは、状態を持つ全ノードが持つ同じ区切りのうち、必要な最初の日より後で出力の最初の日以前の最も新しいものから再開していた。市場・業種キーの集計の後にある保存するノード、業種キーを読む式、業種キーごとの出力の式も、銘柄の式と同じ規則で保存し、再開する（2026-10-22。それまでは `NOT_STORABLE` として保存しなかった）。
- **既定**: 無効化と追記。
  - 日次の追記（最終日より後の日の追加）は、それまでの区切りをすべて残し、上の再開の規則で選んだ区切りから（履歴関数の窓の分さかのぼって）計算して延ばす（`EXTENDED`）。その間の区切り（月の最初の営業日の前）は計算し直して同じ状態を別名で書き、manifestを置き換える。
  - 過去の日の再受領で値が変わった公開は、その最も早い日を報告し、その日以後を含む区切りを捨てて（切り戻し）、残った最も新しい区切りから計算し直す。残らなければ暦の最初から作り直す（`BUILT`）。
  - コード・保存形式・系統が変わったArtifactは全体を作り直す。
- **既定**: 書き込みは一時ファイルに書いてrenameで置き換える（manifestも区切りも）。区切りのファイルは一度書いたら書き換えない。読み手は古いmanifestか新しいmanifestのどちらかを読む。
- **既定**: 消すもの。派生storeが消すのは `derived/nodes/<64桁の16進小文字>` のディレクトリの中の、manifestが参照しない区切り（置き換えた・切り戻した区切り、中断した書き込みの一時ファイル）と、下の保持と消去で消すArtifactだけである。それ以外のファイルとData Plane・定義・Settings・一時領域には触れない。
- ユーザー決定（2026-10-22）: 保持と消去。サイズ制限は外す。アクティブなものはずっと生かす必要があり、使っていないものは消してよい。これにより、それまでの容量の上限（Data Planeの1倍以下）と保存する対象の件数の上限（32件）をやめる。
  - 生きているノードは、保存した各Strategyの最新版と、隠していない各Featureの最新版の、保存する全ノードである（定義の検査に通らない版は含めず、バッチの報告に理由を出す）。parameterは宣言した値で計算する（宣言と違う値の掃引のsetは保存した状態を使わない）。生きているノードの状態は、派生storeの大きさに関係なく残す。
  - **既定**: バッチ（日次のバッチと保守コマンド）は、生きているノードのmanifestの `live_at` をそのバッチの時刻にする。生きていないノードは、`live_at` から30日（`GRACE_SECS`、2,592,000秒）を過ぎた後のバッチがArtifactごと消す。30日以内は残し、Preview（古い版・隠したFeatureの式など）はこれまでどおり使える。もう一度生きているノードになれば、そのときから数え直す。
  - **既定**: manifestが読めない、または `code`・`data_format`・`lineage`・`first_day` が今のコードとviewに一致しないArtifactは、生きているかどうかによらずバッチが消す（今のコードは使えないため。生きているノードは同じバッチで作り直す）。
  - 未実装: Trading（有効なもの）を作るときは、その式のノードも生きているノードに加える（`crates/qrp-cli/src/derived.rs` の `items` に注記）。
- **既定**（2026-10-22。下限の値はユーザー決定）: 空きディスクの下限。バッチの始めに、data rootがあるfile systemの空き（一般のprocessが使える分、`statvfs` の `f_bavail × f_frsize`。Windowsでは `GetDiskFreeSpaceExW` の今のユーザーが使える分）を測り、下限（既定10GB = 10×10^9バイト。環境変数 `QRP_DERIVED_MIN_FREE_GB` に10進の整数のGBを書くと変える。CLI・Serviceの起動時の環境から読む）を下回ったら、新しい状態を計算も保存もしない。その項目の `outcome` は `LOW_DISK` とし、バッチは失敗にしない（報告の `warning` に空きと下限を出す）。消去と `live_at` の更新は行う。`UP_TO_DATE` の項目はそのまま報告する。`QRP_DERIVED_MIN_FREE_GB` が整数のGBでなければバッチを失敗にする。`status` と `doctor` は派生storeの大きさと空き・下限を1行で出す（[runtime.md](runtime.md#1-操作cli--mcp)）。
  - 記録（2026-10-21、Linux x86_64。4,400銘柄の合成Data Plane）: 5年（1,250営業日、Data Plane 611MB）でStrategy 5本の派生storeは46MB・作成5.3秒、10年（2,500営業日、1.22GB）で91MB・11.0秒。
  - 記録（2026-10-22、窓の状態をやめた変更。4,400銘柄×500営業日〔23か月、Data Plane 252MB〕）: Strategy 5本は18.8MB・5ノード→3.8MB・1ノード（`wilder_mean` だけ）。窓の長い式を含むFeature 12個（`rolling_mean(c.close,120)`・`ema(c.close,60)`・`rci`・`lag(wilder_mean(…),5)` など）は457MB・14ノード→8.0MB・3ノード、作成9.1秒→2.0秒。詳細は[verification.md](verification.md#351-バッチ性能のbench)。
- **既定**: 系統（`lineage`）を持たない古いData Plane（この版より前に公開したもの）では派生storeを使わない。次の公開（日次取得など）で系統が付き、その後のバッチから使える。

#### シグナルstore（削除、2026-11-19）

QQL `instruments` の `top_k` の `random_seeds`（種ごとの通しで評価rootを共有するため）のためだけにあった `derived/signals/` の読み書きは、`random_seeds` と一緒にコードから削除した。すでにディスクにある `<data_root>/derived/signals/` は誰も読まず、掃除する書き手もないので残ったままになる。消すのは物理削除なので、ユーザーの明示許可のあとに行う（それまでは害はなく、空きディスクを使うだけ）。

### 4.9 観測の索引

- **既定**（2026-10-24。依頼: 取込時に銘柄ごとの欠損日の索引を持たせる）: 公開のたびに、`daily_market` と暦から観測の索引を作り、viewのファイル `observations` としてmanifest（`observations`）に書く。銘柄ごとに、最初と最後の価格行の日、その間の営業日（暦の `HolDiv` 1・2）のうち価格行がない日、出来高だけ・売買代金だけ・両方がNULLの行の日を持つ（列は `instrument`・`kind`・`session_date`、銘柄・種類・日付の順）。行のない銘柄は載せない。
- 用途は評価が履歴関数の窓の入力をどこまで遡るか（[dsl.md](dsl.md#7-評価)の要る最初の日）を、行を読まずに決めることだけである。
- 時価総額（2026-10-25: 時価総額を読む式は行から数えていて、実データのs1の1年1窓で0.8秒かかり、窓が後ろにあるほど遅かった）: 価格行のうち時価総額が分からない日（`daily_valuation` の行がない、またはNULL）も、出来高・売買代金のNULLの組み合わせ別に持つ。時価総額のある行のほうが少ない銘柄（1日もない銘柄を含む）は、その旨の1行と、時価総額のある行の日を持つ（ない日を全部並べると、時価総額の取得より前の期間がある銘柄で索引が膨らむため）。式が時価総額を読むときの遡りは、時価総額のある価格行で数えた日と価格行だけで数えた日の早い方とする（行から数えるときと同じ）。manifestの `observation_caps` がtrueの索引だけがこれを持つ。
- 作り方: 各segmentは銘柄・日付の順に並んでいるので、銘柄ごとに全segmentを日付順に読み進め、行を1回ずつ読む（日付の重なるsegment〔書き直し前の、同じ月の複数のsegment〕では銘柄の行が日付順にならないので、そのときだけ並べ直す）。出来高・売買代金・時価総額はNULLかどうかだけを見る（値のページを読まない）。合成4,400銘柄×1,221営業日（時価総額は1銘柄あたり53日に1日なし）の1日分の公開で、155ms・136MB から 112ms・115MB になった。
- 索引を持たない古いview（この版より前に公開したもの）は行から数える。時価総額を読む式は、`observation_caps` がない索引のviewでも行から数える。次の公開で新しい索引が付く。debugのbuildでは、索引で決めた日を行から数えた日と毎回突き合わせる。
- 記録（2026-10-24、Linux x86_64。4,400銘柄×1,250営業日、2%の銘柄に3〜300営業日の停止、10%は途中上場の合成Data Plane）: 索引は16,374行・155KB。

### 4.10 決算短信（fins）

- ユーザー決定（2026-10-27、案A）: 開示はその取引日の判断（引け後）から使う。開示日が取引日で、時刻がその日の大引けより前ならその日、大引け以降・時刻なし・休日の開示は次の取引日から使う。大引けは2024-11-05から15:30、それより前は15:00とする（レビュー 2026-10-27: 終値から終値の評価で、15:00〜15:29の開示がその日の終値に効いたことにしないため）。15:30は開示の多くがこの時刻に集中する（J-Quants公式: 15時台が56%、そのうち77%が15:30〜39）。J-Quantsは速報を18:00頃、確報を24:30頃に出すため、19:00の日次取得で引け後の開示が出そろっていても、使うのは翌取引日からとする。理由: 日次取得と全期間の取得（upgrade）が必ず同じ行になる。案B（18:00までならその日）は取りこぼしの記録を1シーズン取ってから検討する。
- 行: 銘柄ごとに、開示が使えるようになる取引日に1行を置き、その時点で分かっていることをすべて持つ（前の行の決算・予想を引き継ぎ、新しい開示の分だけ置き換える）。読む側（DigScript）は分類と同じく「その日に効いている行」を読むだけでよい。同じ取引日に効く開示が複数あれば、日付・時刻（なしは最後）・`DiscNo` の順に並べ、決算は最後の決算短信、予想は最後に予想を述べた開示を使う。
- 決算: `DocType` に `FinancialStatements` を含み、`CurPerType` と `CurFYEn` のある開示。`period`・`fy_end`・`sales`・`op`・`np`・`eps` を置き換える（四半期は期首からの累計。J-Quantsの値のまま）。`*_yoy` は、前の行のうち `period` が同じで `fy_end` が350〜380日前のものに対する変化率（`今/前 − 1`、前が0以下・不明ならnull）。`*_vs_forecast` は本決算（`FY`）だけ、直前の行の予想が同じ `fy_end` のときその予想に対する変化率。
- 予想: `NxF*`（翌期。本決算の短信が書く）のどれかがあり `NxtFYEn` があればそれを、なければ `F*` と `CurFYEn`。`forecast_fy_end`・`f_*` を置き換える。`f_op_rev`・`f_np_rev` は、直前の行の予想が同じ `fy_end` のとき、それに対する変化率（同じ取引日の中の前の開示とは比べない）。
- 財務状態と配当（ユーザー決定 2026-11-05。ROE・PBR・自己資本比率・配当利回りを使うため）: 決算短信（`DocType` に `FinancialStatements` を含む開示）の `ShEq`（親会社の所有者に帰属する自己資本）・`TA`（総資産）を `eq`・`ta`（円）、`BPS` を `bps`（円/株）、`DivAnn`（実績の年間配当）を `div`（円/株）に置く。どれも**直近に書かれた値**を持ち続ける（その短信が書かなければ前の値のまま。四半期の短信が書かないときに、本決算の値を空にしない）。`eq` と `ta` は同じ開示から一対で置き換える（どちらかを書く最新の短信。自己資本比率 `eq / ta` を別の時点の値で作らないため）。`bps`・`div` は1項目ずつ、書いた最新の開示で置き換える。`f_div`（会社予想の年間配当）は、`NxFDivAnn`（翌期。本決算の短信が書く）があればそれを、なければ `FDivAnn` を、**どの種類の開示でも**、書いた最新の開示で置き換える（配当予想の修正は配当だけを述べ、決算予想を伴わない。決算予想の `f_*` は変えない）。予想を「未定」にした開示は空文字で、J-Quantsはそれを「前から変わらない」とも「撤回した」とも区別しないので、`f_div` は前の予想のまま残る（限界）。
- `Eq` ではなく `ShEq` を読む理由（Mac実測 2026-11-05。行数・割合は公開版に載せない）: J-Quantsの `Eq` は純資産（非支配株主持分・新株予約権を含む）とみられ（**推測**。公式に定義の記載はない）、`Eq ÷ (TA × EqAR)` が1%を超えてずれる行が多く、大きくずれる行もある。`ShEq` は `TA × EqAR` とほとんどの行で1%以内、`BPS × (ShOutFY − TrShFY)` ともほとんどの行で一致した（**事実**）。`EqAR` と `ROE` は比率（0.1 = 10%）、`BPS` は円/株。欠損: 連結の短信で `ShEq`・`TA`・`NP` が空の行はなかった。`BPS` は本決算ではすべて書くが、四半期の短信では一部しか書かない。`DivAnn` は本決算だけ、四半期の `FDivAnn` は多くの短信が書く。
- `roe`: 直近の**本決算**（`CurPerType` が `FY`）の `np ÷ eq`（同じ短信の純利益と自己資本、期末の自己資本で割る。0.1 = 10%）。J-Quantsの `ROE` は期中平均の自己資本基準で、本PRの値とは定義が違うので差が出る（実測した差の数字は公開版に載せない）。四半期の短信は `roe` を変えない（本決算の値のまま）。本決算の短信が `np` か `eq` を書かない、または `eq` が0以下なら、前の本決算の値を残さずnullにする。年換算・直近12か月・平均自己資本は使わない（**既定**。決算期と季節性で年換算がぶれる。直近12か月は初年に前年同期の行がなく、必要になれば別の列として足す）。Data Planeの最初の本決算の短信より前（本番の最初は2021-10-25からの取得なので、3月期の会社は2022-05まで）は、`roe` はnull（unknown）である。
- キャッシュ・フロー（2026-12-13、ユーザー許可（両方足す）。アクルーアルなどの規則に使うため）: 決算短信の `CFO`（営業活動によるキャッシュ・フロー）・`CFI`（投資活動）・`CFF`（財務活動）・`CashEq`（現金及び現金同等物の期末残高）を `cfo`・`cfi`・`cff`・`cash_eq`（円）に置く。読むのは**直近の本決算**（`CurPerType` が `FY`）の短信の値だけで、`roe` と同じ持ち方をする: 四半期の短信はこの4列を変えず（四半期の短信がこの欄を書いていても読まない。累計の期間が本決算と違うため）、本決算の短信が書いていない欄は、前の本決算の値を残さずnullにする。4つは同じ短信から一度に置き換える。訂正の短信（新しい `DiscNo` の本決算）はその値で置き換える。**事実**: 決算短信の様式では、キャッシュ・フローの欄は通期のサマリーにある（この4欄は読む欄の定義にあり、公式の一覧にあることは非公開側の照合で確かめる）。**未確認**: 四半期・中間の短信がこの欄を埋める割合、IFRS・米国基準の会社での埋まり方。年換算・直近12か月は作らない（`roe` と同じ理由）。形式を上げる前から保存されていた行ではnullで、`quantsdig refetch-fins` が入れる。
- 決算短信の自己紹介の4列（2026-12-22、ユーザー許可（おすすめどおり））: 直近の決算（`period`・`fy_end` を決めた短信）が、自分について言っていることを `accounting_standard`・`consolidated`・`restated`・`statement_no` に置く。①`accounting_standard` は `DocType` の最後の部分: 1 `JP`、2 `US`、3 `JMIS`、4 `IFRS`、5 `Foreign`、6 `REIT`（`FYFinancialStatements_Consolidated_REIT`）。②`consolidated` は `DocType` の真ん中の部分: `Consolidated` が1、`NonConsolidated` が0。①②とも、書類の種類がどちらも言わない文字（上の表にない）なら不明（推測で埋めない）。③`restated` は、同じ `period` と同じ `fy_end` の決算短信が、最初の1通のあとに何通続いたか（最初の1通は0）。J-Quants は訂正の印を持たず、訂正は新しい `DiscNo` の短信として届くので、「同じ期間・同じ決算期末の短信がもう1通来た」ことを訂正と数える（**規約**。known-limits R65）。数えるのは、その行に効く短信の並び（TDnet の日時と `DiscNo` の順）で、1回の取り込みで2通以上が同じ営業日に効く時も全部数える。別の期間・別の決算期末の短信が来たら0から数え直す。④`statement_no` は、その短信の `DiscNo`（14桁の数字。f64で正確に持てる）。**式には出さない**（`accounting_standard`・`consolidated`・`restated` だけ読める）。予想の修正（`*ForecastRevision`）は決算でないので、4列を変えない。形式を上げる前から保存されていた行では4列とも不明で、`restated` は不明の行から数え始めても不明のままにする（数え始めの0を推測で置かない）。`quantsdig refetch-fins` が4列を入れ直す。
- 限界（**既定**）: `bps`・`div`・`f_div`・`eps` は分割・併合を調整しない（終値と同じく受け取った日の値）。分割があった年は、終値÷`bps` などの比が分割の比だけずれる。J-Quantsも配当に遡及調整を掛けず、開示会社の書き方（開示時点か権利確定日か）は統一されていないと書いている（公式 fin-summary）。分割に影響されない比は `c.market_cap / c.eq`（PBR）と `roe` である。
- 値: J-Quantsの文字列の数値。空文字は「書いていない」としてnull。数値として読めない値は `JQUANTS_INVALID_FINANCIALS` で応答ごと拒否する。同じ応答に同じ `DiscNo` が2つあれば `JQUANTS_INVALID_RESPONSE`。訂正は新しい `DiscNo` で届き、その開示として扱う。EPSは分割調整しない（終値と同じく受け取った日の値）。
- 日次の作り直し: 取引日Dの取得では、Dの前の取引日Pの行も、Pの前の取引日からDまでの開示で作り直す（Pの確報〔24:30頃〕を取り込むため）。作り直した行が前と違えばその日の書き直し（`rewritten_from`）になり、派生storeはその日から作り直す。作り直した日に開示がなくなった銘柄の行は消す。
- 作り直した日に開示がなくなった行の削除は、日足の再受領と同じく変更ログに `replaced`（`new` なし）として残す。Lakeは追加のみ（受け取った記録を消さない）という方針は変わらず、Data Planeの行は「その日の判断で使える状態」を表すため、受け取り直した内容に合わせて置き換える。
- 全期間の取り直し（`quantsdig refetch-fins`、2026-12-06。ユーザー決定: 決算データは取り直す）: 答えの読み方を直したとき（同日、翌期の純利益予想の欄名）に、保存済みの行を直すための口。
  - 要求: 契約の最初の日と暦の最初の取引日の遅いほうから、暦の最後の取引日まで、暦日ごとに `fins/summary` と `fins/earnings-date` を1回ずつ（5年で約3,650要求。上限の間隔で送る）。ほかのrelationは要求も書き直しもしない。保存形式は変わらない。
  - 作り方: 日次と同じ（前の取引日からその取引日までの開示と、その前に効いていた行から作る）。前の取引日からその取引日までの暦日がすべて答えられた取引日だけを作り直す。どちらかの要求が 400・403 だった日を含む取引日と、暦の最初の取引日の行は、保存済みのまま（黙って消さない）。作り直す最初の取引日の「その前に効いていた行」は保存済みの行なので、契約の窓より前の開示に由来する欠けは、その銘柄の次の開示まで残る。
  - 公開: 保存済みと違う行だけを置き換える1回の公開（変更ログに残る）。違いが無ければ何も公開しない。変わった最初の日から、派生storeの状態は切り戻される（4.6）。変わった行を読む式の結果は変わる。
  - 要求は `write.lock` を取る前に済ませるので、要求の間（上限 60/分 で約1時間）も取込は動ける。Serviceが動いていても使える。
  - 戻し方: 実行の前に取った `data_root/data-plane/` の控えから戻す（公開は前のviewを掃除する）。
- 限界（**既定**）:
  - (a) 作り直すのは前の取引日までなので、2日以上遅れて届いた開示はその日の行に入らない（全期間の作り直し〔upgrade〕では入る）。途中の期間だけを取り直したとき、その後の日の行は作り直さない。
  - (b) 日次の取得では、Data Planeの最初の取引日より前の非取引日（その前の週末・休日）の開示は取らない（前の取引日がないため、その日の分だけを取る）。upgradeは `calendar` の最初の日から取り、最初の取引日までの開示をその日に効かせる。
  - (c) 開示を取り込む時点で銘柄辞書にない銘柄（日足がまだない銘柄）の開示は保存せず、数だけ返す。後で銘柄が増えても、その開示は戻らない（upgradeで全期間を作り直せば入る）。

### 4.11 上場廃止の通知（delisting_notices）

- ユーザー決定（2026-10-29・30）: 廃止の決定日はJPXの整理銘柄指定履歴だけを使い（「14日前」の逆算はしない。取れない決定日は不明のまま）、決定日と「判断に使える日」を分けて持つ。取得元・精度を持ち、「取っていない」と「通知がない」を区別する。Lakeは追加のみ。
- 取得元（Mac実測 2026-10-30）: 上場廃止銘柄一覧 `https://www.jpx.co.jp/listing/stocks/delisted/`（現行〔当年と、決定済みの将来の廃止〕）と年別 `archives-NN.html`（01 が前年、09 が2017年）、監理・整理銘柄の指定履歴 `https://www.jpx.co.jp/listing/market-alerts/supervision/01.html`（当年分）と、過去年のバックナンバー `01-archives-01.html`（前年）〜`01-archives-04.html`（2022年。05 以降はない。Mac実測 2026-11-03: 2022〜2026年が公開されている。2021年以前の決定日は取れない）。HTMLの1つの表を読み、見出し・列数・日付・コードが違えば `JPX_INVALID_PAGE` で拒否する（`qrp_data::jpx_delisted`・`jpx_supervision`）。
- 行（キー: 銘柄＋`usable_from`）:
  - 指定履歴の「上場廃止の決定・整理銘柄指定」の行: `announced_on` = 指定年月日、`announced_precision` = 日、`usable_from` = その翌取引日（公表の時刻が分からないので、その日の判断には使わない）、`source` = 指定履歴。同じコードの上場廃止一覧の行（`announced_on` 以後で最も早い上場廃止日）があれば `delisting_date` と `reason` を置く。監理銘柄（確認中・審査中）の行は `delisting_notices` には入れず、`supervision_events`（下）に置く。
  - 上場廃止一覧だけにある行（指定履歴にない）: すでに廃止された日（取得日以前）は `usable_from` = 上場廃止日、まだ来ていない日は `usable_from` = 初めて見えた取得日の翌取引日。`announced_on` は空、精度は不明。バックナンバーのページから入れた行は `source` = 一覧のバックナンバー。
  - 同じ（銘柄、上場廃止日）の行がすでにあれば、一覧の行は足し直さない（毎日取り直しても1回だけ見える）。決定の行が後から来て `delisting_date` を持てば、別のキー（`usable_from` が違う）の行として足される。
  - 銘柄辞書にない銘柄の行は保存せず、数だけ返す。
- 過去の決定の補正（ユーザー決定 2026-11-03: 日次の中には置かず、一度だけ手で流す）: 指定履歴のバックナンバーは、最初の取得（`delisting_fetches` が空の最初の日次）と、保守コマンド `qrp backfill-delisting-history` だけが読む。日次の毎日の経路には入れない。コマンドは、データ面に今年の初めより前の `announced_on` を持つ決定の行が1つでもあれば何も読まず終わる（読み直さない）。なければ、`01-archives-01.html` から無いページ（404）に当たるまで指定履歴を、上場廃止一覧の年別ページと当年のページを読み、廃止日・理由を付けて決定の行を足す。足すのは追加のみ（既存の行は変えない。同じ廃止日の一覧だけの行〔`announced_on` なし〕はそのまま残り、決定の行が別のキー〔`usable_from` が決定の翌取引日〕で加わる）。指定履歴の年別ページが1つでも404以外で読めなければ、何も足さずエラーで終える。バックナンバーに載らない廃止（合併・株式交換など）と2021年以前は決定日が不明のままで、未解消保有として区別して見える。既存のデータ面は、更新のあとにこのコマンドを1回流す。
- 取得の記録 `delisting_fetches`: 取得した日ごとに、各ページの行数を置く（取れなかったページはnull）。ある日の判断で「通知なし」と言えるのは、その日までに成功した取得があるときだけで、記録のない日は未取得（読む側が区別する）。
- 監理銘柄の事象 `supervision_events`（ユーザー許可 2026-11-10: 新しいrelationの追記のみ。既存のファイルは変えない・物理削除なし）: 指定履歴の「監理銘柄（確認中）指定」「監理銘柄（審査中）指定」の行を、指定の事象（`event` 0・1、`event_date` = 指定年月日）として、解除年月日があればその日の解除の事象（`event` 2）として置く。どちらも `usable_from` = その日の翌取引日（公表の時刻が分からないので、その日の判断には使わない）。キー（銘柄＋`usable_from`）がすでにあれば足し直さない。同じ銘柄で指定と解除が同じ `usable_from` になる（確認中が解除されて審査中に移る日など）ときは、指定を事象にする（監理のままとみなす）。ある判断日に監理中とは、`usable_from` がその日以前の事象のうち最新が指定（解除でなく、有効）であること（`qrp_data::SupervisionGate`）。「上場廃止の決定・整理銘柄指定」の行は事象にしない（`delisting_notices` のもの）。銘柄辞書にない銘柄の行は保存しない。日次の取得は、毎日の指定履歴のページの行を足し、最初の取得は年別のページも足す。すでに動いているデータ面には、保守コマンド `qrp backfill-supervision-history` を1回流す（年別のページ 01-archives-NN と当年のページを読み、1つでも読めなければ何も足さずエラー。再実行しても新しい事象は足されない）。取れる範囲は2022年以降の指定で、**2021年以前の指定は取れない**（データの先頭は2021-10-25。2021年に指定され2022年以降に解除された銘柄は、解除だけが事象になる）。【事実】解除年月日の書かれ方（Macで実データ845行を数えた。2026-11-10）: 解除年月日は、その確認中・審査中の指定が実際に外れた日にしか入らず、残りは「-」。確認中は436行のうち49行、審査中は19行のうち6行に入り、整理銘柄指定の390行はすべて「-」。確認中から審査中へ直接移った例はなく（審査中は確認中を経ず単独で出るのが普通。前に確認中があった2コードも、その確認中はずっと前に解除されていた）、確認中から整理銘柄へ移った例が361件あり、うち352件は確認中の解除年月日が「-」のまま。したがって確認中が続いているかは解除年月日が「-」かどうかで分かり、ほかの指定へ移ったことは次の種類の行の指定日でしか分からない（上の同日の扱いは、確認中が解除されて審査中に移る場合の備えで、この845行には当たる例がない）。【未確認】解除年月日が「-」のまま、整理銘柄の指定もなく古くなった指定の件数（その銘柄は監理のままとみなされ、買われない）。このrelationを使う規則（買い除外）は [population.md](population.md) 規則10。
- 形式の版は変えない: relationが無いviewは「事象なし」として読める（追記のみ）。派生storeと評価（DigScriptの式）は読まないので、`rewritten_from` に数えない。
- 取得（日次、毎日19:00 JST の実行の中。docs/spec/data.md §1 の日次取得の一部で、J-Quantsの取得と独立に失敗する）: 上場廃止一覧と指定履歴の2ページを1日1回、3秒あけて、User-Agentを名乗って取る。最初の実行以外は、前年の指定履歴のページ（`01-archives-01`）も取り、監理銘柄の事象だけを足す（前年の指定の解除年月日は年が改まってから書かれることがあり、当年のページだけでは年またぎ以降の解除を取り込めないため。ユーザー許可 2026-11-10 の範囲の取得元の追加で、新しいrelationや形式の変更ではない）。`delisting_fetches` が空の最初の実行だけ、年別ページ `archives-01` から、無いページに当たるまで取る。取れない・読めないページは日次の実行の記録（`daily.json` の `jpx`: `outcome`〔`OK`・`JPX_PARTIAL`・`JPX_FAILED`〕と `failures`）に残し、実行の残りは止めない。`next_session` は `calendar` の取引日で、`calendar` が持つ範囲の外では次の平日。
- 使い方（ユーザー決定 2026-11-03）: 売買の可否と保有の処理が読む。ある判断日で使える通知は、`usable_from` がその日以前の行のうち最新の有効な行で、後から分かった行で前の判断日の購入を除外しない。使い方は [strategy.md](strategy.md#43a-上場廃止の通知)・[population.md](population.md) 規則9。式（DigScript）が通知を読む入り口は作らない。
- 派生storeと評価（DigScriptの式）は読まない。そのため、この2つの変更は `rewritten_from` に数えない（過去の日の行を足しても、派生storeを切り戻さない）。
- 形式の版は変えない: relationが無いviewは「行なし・取得なし」として読める（追加のみ）。
- `status`（取消）は列だけ置き、今は常に有効。ページから消えた決定を取消として記録するのは別のPR。

### 4.12 決算発表予定日（fins の予定日の列）

- ユーザー決定（2026-11-08、予定日の7日前以内は買わない・決算前に売る、を試すために決めた）。J-Quants `fins/earnings-date`（Lightで5年。公表日 `PubDate` 基準）を取り込み、DigScriptの `c.earnings_in`（[dsl.md](dsl.md#決算発表予定日earnings_in)）で、その日の判断時点で公表済みの次回予定日までの日数を読めるようにする。
- 取得: `fins/earnings-date?date=X`（`X` は公表日）を `fins/summary` と同じ暦日・同じ回数で取る（初回と upgrade は暦日ごとに1回、日次は取引日Dの2つ前の取引日からDまで）。行は `Code`・`PubDate`・`SchDate`・`FQName`。`FQName` は `1Q`・`2Q`・`3Q`・`FY` のどれかで、それ以外、`PubDate`・`SchDate` が日付でない行は応答ごと `JQUANTS_INVALID_RESPONSE` で拒否する。`SchDate` が空文字列は「未定」。`SchDate` の欠落・null・日付でない値は未定と読まず、応答ごと `JQUANTS_INVALID_RESPONSE` で拒否する（既存の予定日を黙って消さないため）。
- 保存: `fins` の行（銘柄ごとに、効き始める取引日に「その時点で分かっていることをすべて」持つ。[4.10](旧番号 410-決算短信fins)）の `sched_1q`・`sched_2q`・`sched_3q`・`sched_fy` に、その決算区分で最後に公表された予定日を置く。区分の予定日が未定として公表されたら、その区分の列をNULLにする。公表の履歴そのものは持たず、行が持つのは各区分の最新の予定日だけ。予定日が公表・変更された取引日に行を置く（開示がなくても置く）。`disclosure_row` は、その行の取引日に決算短信などの開示が効き始めたなら1、予定日の変更だけなら0（`disclosed` はこれが1の行だけ真）。
- 使える日（先読みなし）: 公表日が取引日なら**その日の判断から**、休日なら次の取引日から使う。J-Quantsの更新は日次の10:05頃（公式の目安で確約はない）で大引けよりずっと前なので、公表日のDの引け後の判断には使える（**既定**。決算短信の「大引け以降は翌営業日から」とは別の規則）。同じ取引日に効く行は日付・区分・予定日の順に並べて最後のものを使う（同じ日の同じ区分に2行あれば、予定日が遅いほう。未定は最も早い扱い）。
- 日次の作り直しと upgrade は `fins/summary` と同じ（4.10）。日次の取得で `fins/earnings-date` が400・403の日は予定日なしとして続け、`fins` の行は予定日の変更を含まずに作る（全期間の upgrade では、取れる日の予定日が入る）。
- 読むAPI（2026-11-19、運用レポートに来月の決算予定を出したい、という要望）: `POST /api/earnings-calendar` `{from?, to?, instruments?}` → `{today, data_last_day, days_before_today, from, to, events: [{instrument_id, code, name, quarter, date, sessions_until, listed_on_last_day}], unknown_instruments}`。**読むだけ**で、判定のラベルも閾値も持たない。予定日は、日足のLakeの最後の日 `D` の時点で効いている各銘柄の最新の `fins` 行の `sched_1q`・`sched_2q`・`sched_3q`・`sched_fy` で、`D` までに公表された日だけ（`D` より後に公表された予定日は、時計の今日が過ぎていても入らない。システムはData Planeの最後の日を基準に動く、[operations.md](operations.md#6-データの最後の日と今日の差free実注文の入口)）。`from`・`to`（YYYY-MM-DD）の既定は `D` と `D` の31日後、幅は366日未満。`instruments` は銘柄ID（`JP_7203`）か証券コード（`7203`・`72030`）の配列で、省くと全銘柄（Lakeにない指定は `unknown_instruments`）。`quarter` は `1q`・`2q`・`3q`・`fy`、`sessions_until` は `D` からその日までの営業日数（規則の暦〔time.md §6〕。`D` の翌営業日が1、休業日の予定日はその次の営業日まで数える。暦の範囲2000〜2099の外はnull）、`listed_on_last_day` は `D` に日足がある銘柄か（廃止・停止の見分けは画面側）。並びは日付、証券コード順。予定日が未定（発表側が空にした）・一度も公表されていない銘柄は出ない。LANの端末には許さない（`lan.rs` の許可表にない）。
- 限界（**既定**）:
  - (a) Lightの5年窓の端: データの先頭（2021-10-25）の近くは、公表日がそれより前の予定日が取れない。窓は毎日進むので、最初のupgradeより前の日は取り直せない。その期間の予定日はNULLで、「予定日なし」と「予定日を取れなかった」は読む側では区別できない。
  - (b) 事前に予定日がない決算がある（ある1日（2026-11-06）の実測では、決算短信の大半は予定日を持っていたが、持たないものもあった。実測は1日のみ。数字は公開版に載せない）。予定日が実際の開示より前で延期後の予定日が公表されない例もある。全期間の一致率とずれの分布は、取り込み後にQQLで測る。
  - (c) 日付の数値は暦日で、予定日は未来の暦日を指す。営業日数は持たない（カレンダーは取得済みの日までしかないため）。

### 4.13 FXの1分足（fx_bar_m1）

- ユーザー決定（2026-11-23。為替はその線で進める。GMOコインで取ってGMOコインで売買するのは分かりやすい。保存形式の追加は同日に、設計案どおりに許可）。この節は**置き場と読み出し**だけを定める。取得（providerとの接続）、DigScriptの入力、足のまとめ（resample）、売買の試算は別の段で足す。
- 行: 通貨ペア `pair` の、`open_time` に始まる1分の、BIDの4本値とASKの4本値。`open_time` はUTCの瞬間（1970-01-01からのマイクロ秒、Arrowの `Timestamp(Microsecond, "UTC")`）で、分の始まりちょうどでなければならない。出来高は持たない（取得元にない）。その1分の値が判断に使えるのは `open_time` の1分後から（足が確定してから）で、この時刻は列に持たず、読む側が `open_time` から求める。
- `pair` は通貨ペアの番号で持つ（`qrp_data::FX_PAIRS` の位置。`USD_JPY` が0で、2026-11-23に主要通貨と円の組を足して14個）。この一覧は追記専用で、番号を動かさず、使い回さない（保存した行が番号を持つため）。知らない名前は `FX_UNKNOWN_PAIR` で断る。
- 宣言された通貨ペアの登録簿（2026-12-29、オーナーの許可。**追加のみ**）: 提供元が宣言したペア(架空のペアを含む)を、新しい relation `fx_instrument` に1ペア1行で持つ（`provider`・`key`・`display`・`base`・`quote`・`price_digits`・`tick`・`pip`・`synthetic`、`registered_on` の日と `code` が key。暗号化の対象外=1分足と同じ。公開しても `rewritten_from` に数えない）。番号は 15 から、**今の 0〜14 と保存した行は動かさず**、形式の版（13、封印 14）も変えない。払い出し: 同じ宣言の中は `(provider, key)` の順、前の番号は「登録簿の最大+1 と公開済みの足の最大+1 の大きい方」から（登録が消えた足の番号を別のペアに使い回さないため）。同じ (provider, key) を同じ内容で宣言し直せば同じ番号・何も変わらず、内容が違えば `FX_INSTRUMENT_CONFLICT`、形が正しくない（key は `A-Z 0-9 _` の1〜16字、provider は `a-z 0-9 -`、tick は 10^-桁数 の倍数、pip は tick の倍数、合成が実在の表の名前を取る）なら `FX_INSTRUMENT_INVALID`。1つの宣言は全部か何もしないか。読み: `View::fx_code_of(名前)`(表の名前、なければ登録した key か `提供元:key`)。**この build より前の build が開いても壊れない**: 知らない relation は読まずにそのまま次の view へ持ち越し（`a_relation_this_build_does_not_know_is_kept_across_a_publish`）、表の14ペアの読みと答えは同じで、番号15以上の行は表のどの名前としても読まれない（`fx_registry.rs`）。QQL・CLI・画面がこの名前を読む形は別の段。
- 値のない分は行を作らない（週末・メンテナンス・取得元にない分）。片側（BIDだけ・ASKだけ）の行は作らない。「値が動かなかった分」を前の値で埋めることもしない（埋めるかどうかは読む側の規則）。
- 取り込みの道（2026-11-23）: プロバイダの宣言（`market.history` の `datasets`）から、1分足でBIDとASKの両方を持つものを取り込む（[provider.md](provider.md#33-履歴で取れるものmarkethistory-の-datasets02)。`qrp provider history`）。会社名では決めない。通貨ペアは `FX_PAIRS` の14個（主要通貨と円の組）。
- 受入（`Ingest::add_fx_bars`。1回の呼び出しは1つの通貨ペアの足の並び）: 次のどれかがあれば、その呼び出しの全部を `FX_INVALID_BAR` で断り、何も取り込まない。`open_time` が分の始まりでない、同じ `open_time` が2回ある、8つの値のどれかが正の有限数でない、BIDまたはASKの高値が安値より低い。終値でASKがBIDより低い足は、取得元の述べたとおりに保存し、数だけ返す（実データで件数を見てから扱いを決める。**既定**）。
- 再受領は日足と同じ（4.2）: 同じ値は何も記録せず、違う値は置き換えて変更ログに残す（keyは `pair` の名前と `open_time`）。新しい行の追加は変更ログに書かない。
- セグメントは `open_time` のUTCの暦月で分け、1か月を1つにする（中は通貨ペア、時刻の順）。日ごとの追加はその月のセグメントだけを書き直し、前の月のファイルには触れない。「1日」の境界（NYの17時など）は保存の単位にしない（市場の性質の側で決める）。
- 書き換えにしない: このrelationの公開は `rewritten_from` に数えない（4.6）。日本株の評価はこのrelationを読まず、UTCの日は取引日でもないため。FXの足を読む評価を足す段で、その評価の状態をどこから作り直すかを決める。
- 架空のペア `XTS_JPY`（**指示**、ユーザー 2026-12-19: 合成データを仮想通貨ペアにする案。切り替えなくても共存できるようにする）: ペアの番号の表（`FX_PAIRS`。保存する行が番号で持つ。足すだけで、今ある番号は動かさない）の15番目に `XTS_JPY` を足した。値は作りもので、画面の表示は `DIG/JPY`。XTS は ISO 4217 が試験用に取ってある通貨コードで、実在の通貨と重ならない。**既定**: 本物の市場のペアを読む・受ける口（asset の名前 `gmo.fx.…`・`ecb.fx.…`、式の `eurusd.close` の形、通貨の一覧、取引先から届く銘柄、注文、合図、ティックの記録、為替の画面の一覧）は14の実在のペア（`FX_REAL_PAIRS`）だけを通し、`XTS_JPY` は通さない。この番号を持つ行は合成の為替の置き場にだけ書き、data root 自身の Data Plane には書かない（置き場と読む口は次の段で足す）。test `qrp-qql` の `fx::tests::the_made_up_pair_has_a_code_of_its_own_and_no_asset_of_a_real_market`。
- 読み出し: `View::fx_bars_m1(pair, from, to)` が、`from <= open_time < to` の行を時刻順に、列をコピーせずに返す（`FxBarColumns`）。`View::fx_bar_m1_coverage` は行数と最初・最後のUTCの日（manifestから）。
- 上位足（2026-11-24）: 5分・15分・1時間・4時間・日の足は Data Plane には保存せず、読むときに1分足から作る（`View::fx_bars(pair, frame, from, to, day_start)`、`FxFrame`）。足の境目は「1日の始まり（`day_start`、UTCの0:00からのマイクロ秒）」から足の長さごとに数える。始値は最初の1分足、高値は最大、安値は最小、終値は最後の1分足で、1分足が1本もない足は作らない。期間（`from <= 足の始まり < to`）に始まる足を、足ごと全部返す。1日の始まりは読む側（問い合わせ・市場の性質）が渡し、保存したデータには焼き込まない（[qql.md](qql.md#29-fxの足fx_bars2026-11-24)）。
  - 前もって作る足（2026-12-18、**既定**。ユーザー方針: 長い足はサイズが必ず小さくなるので、取得時に作っておく。置き場は、派生の物として外に置く）: 5分・15分・1時間の足は、1分足のセグメントのファイル1つにつき足の長さごとに1つ、そのファイルが持つ全部の通貨ペアの足を、Data Plane の外の `<data_root>/derived/fx-frames/<セグメントのファイル名>.<m5|m15|h1>` に置く（`crate::fx_frames`）。Data Plane の形式は変わらない。**派生の物**で、同じ1分足から同じ規則（読むときに作るのと同じ `FxBars::add_rows`）で作り、無ければ・読めなければ作り直す。ディレクトリごと消しても何も失わない。暗号化の対象外（1分足と同じ）。作る時: 1分足を公開した直後だけ（`Ingest::publish`。足りない・読めないファイルだけ作る。公開が済んでから作るので、作れなくても公開は成り立つ）。**読みは書かない**: ファイルが無い・読めない時は今までどおり1分足から作ってメモリに持つ（書く所はディスクを待つので、読みの道に置かない。macOS の実測で、読みが作る形は約3.9年ぶんの最初の読みが合計約10秒になった）。1回の公開で作るのは新しい月から順に約1秒ぶんまで（`MAKE_FOR`。始めたセグメントの分は書き切る）で、残りは次の公開が続ける。前の版から入れ替えた home は、公開のたびに新しい月から順に埋まる。使う時: `day_start` が足の長さで割り切れる読み（1時間単位の `day_start` は全部そう。境目が同じなので同じ足になる）で、セグメントの持つそのペアの分を全部読む時（今までメモリに持った足を使っていた所）。それ以外（割り切れない `day_start`、4時間足・日足、`until` で月の途中まで読む時、lineage を持たない古い Data Plane）は今までどおり1分足から作る。ファイルは書き直さない: 一時の名前で書いて改名し、先頭に `QDSFXFR3`（2026-12-29: `QDSFXFR2` は組を固定の表の長さで数えていた。組の数を行の番号から数える形に上げた。派生の物なので、古い印のファイルは合わないものとして作り直す）・足の分数・セグメントの行数・Data Plane の lineage を持つ（取り直した Data Plane は同じファイル名で別の中身になり得るため。合わなければ作り直す）。長さが見出しと合わないファイルも次の公開が作り直す。ファイルの中は、ペアごとにそのペアの足の列（開始時刻・BID 4本・ASK 4本・中の分の数）を続けて置く（1つのペアの読みがファイルの1か所で済む。macOS の実測で、列ごとにペアを並べた形は mmap の最初の読みが遅かった〔原因は推測〕）。消すもの: 公開の後に、今の view が持たないセグメント（書き直された月の古いファイル）の分の `derived/fx-frames/` のファイルと、書いている途中で止まったプロセスが残した一時の名前（`.` で始まり `.tmp` で終わる。ほかのプロセスが今書いている物を消さないよう、1時間より古い物だけ。test `a_name_a_write_that_never_ended_was_under_is_removed_after_an_hour`）を消す（Data Plane が置き換えたセグメントを次の公開で消すのと同じ扱い。ほかの物には触れない）。古い view を読んでいる読みは、消された分を1分足から作る（結果は同じ）。メモリに持つ足（下の項）はそのまま残り、起動して最初の読みがファイルから来る。写さない読み（2026-12-18）: `View::fx_bars_made_ahead(pair, frame, day_start)` は、全部のセグメントのファイルが揃っていて読める時に、ファイルを mmap して（view が持ち、view の間そのまま。セグメントのファイルと同じく、ファイルのページなので OS が手放せる）そのペアの足をファイルごとの列のまま渡す。1つでも無い・読めない時、`day_start` が割り切れない時は `None`（呼び手は写す読みに戻る）。試算がこれを使う（[qql.md](qql.md) 2.11 上限の項）。Windows では mmap 中のファイルを消せないことがあり（**未確認**。消せなかった分は黙って残す）、その時は古い月の分の片付けが、読んでいる view が閉じた後の公開まで残る（結果には関わらない）。結果は変わらない（test `fx_bars_made_ahead_are_the_bars_a_read_makes`: 3つのペア・全部の足・3通りの `day_start` で置き場なしの読みと同じ、切れたファイル・別の lineage のファイル・消したファイルは読みが1分足から作って書かず、次の公開が作り直す、月を書き直すと古い分が消える）。大きさと速さ（合成の値、2026-12-18、開発機〔クラウドの Linux 4 CPU〕、1ペア10年=約375万行）: 1分足のファイル 272MB に対して足のファイル 77MB（約28%）。起動して最初の読みは、1時間足 39〜57 ms→5〜6 ms、15分足 47〜62 ms→21〜25 ms、5分足 78〜109 ms→57〜71 ms（残りは足を作業用の入れ物へ写す時間で、メモリに持った足の読みでも 1.4〜2.3 ms・11〜14 ms・29〜39 ms かかる。写さない読みは次の段）。10年ぶんを1年ずつ公開する合成の作り（足のファイルを作る時間を含む）は 1.6〜1.8 秒。macOS と Windows では**未測定**。
  - 作った足の持ち方（2026-11-30、ユーザー方針: TICK受信・判断・注文は最小化が必須）: 保存はしないが、月のセグメントのファイルごとに、そのファイルが持つ1つの通貨ペアの全部の分から作った足（足の長さ・`day_start` ごと）を、Service のメモリに持って使い回す。セグメントのファイルは書き直されない（書き直す月は新しい名前のファイルになる）ので、持っている足は読み直して作る足と同じで、結果は変わらない（月をまたぐ足は、前の月の最後の足に次の月の最初の足を足して作る。テスト `fx_bars_kept_by_segment_are_the_bars_made_of_the_rows_one_by_one`）。期間や `until` がファイルの途中で切る読み方と、1分足そのもの（行と同じ本数）は持たずに毎回作る。今の view に無いファイルの分と、別の Data Plane（置き場か lineage が違う。取り直し・移行の前のもの）の分は、次に読んだ時にまとめて捨てる。プロセスが終われば消える。**既定**: 持つ足の合計は128MBまで（`KEPT_BYTES`。1本を76バイト＝時刻・8つの値・分の数で数える）。超える時は最後に読んでから一番古いものから捨て、1つで上限を超えるものは持たない。大きさの見積もり（**推測**）: 1時間足3年で1ペア 約1.5MB（14ペアで約20MB）、5分足3年で1ペア 約17MB。上限は、合図が1時間足・15分足を全ペアで使う分（合わせて約100MB）が入る値として置いた。Service の最悪のメモリにはこの128MBを足す（AGENTS.md 6節）。理由は、売買の合図が毎分・全ペアで全期間の足を作り直していて、それが判断の時間の最大の部分だったこと（本番の実測 2026-11-30: 足の読み込みが中央値38ms・99% 552ms、1回の判断で19,023本）。
- 外に出さない（規約による運用の約束）: このrelationの値は、取得元の約款が再配信と目的外の利用を禁じるため、本人以外の画面・配布物・公開物・リポジトリに出さない。検算用の書き出し（`export_cross_check`）にも入れない。テストと測定は合成の値だけで行う。
- 大きさと速さ（合成の値、2026-11-23、Linuxのコンテナ。Macは未測定）: 平日1,440本×約3年（115万行）で、ファイルは38個・86MB（1か月 約2.5MB、1行80バイト）。月ごとに公開して全体で0.5秒、1日分（1,440行）の追加は0.009秒、全期間の終値を読むのは0.004秒、プロセスの最大常駐は51MB。

### 4.14 有料データの暗号化（2026-11-28、ユーザー決定: J-Quants の分だけ作る。作っておきたい）

目的は再配布の抑止。データフォルダ（data root）を丸ごと別の機械や別のユーザーへコピーしても、鍵が付いてこないので読めない、という形にする。

- **守れないもの**（決定の前提としてユーザーに伝えた）: 同じ機械で本人の権限で動くプログラム（鍵を取れる）、本人のAPIキーによる取得元からの直接取得、QRPの出口（画面・QQLの結果・書き出し・MCP・LANの入口）。暗号化は「コピーしただけでは読めない」までで、本人による持ち出しそのものは止めない。
- 対象のrelation: `daily_market`・`daily_adjustment`・`classification`・`daily_valuation`・`fins`（J-Quantsの有料プランの値が入る5つ）と、2026-12-06に足した `margin_interest`・`short_ratio`・`short_positions`・`margin_alert`・`index_bars`。**対象外で平文のまま**: ほかのrelation（`index_topix`・`calendar`・`source_null_ohlc`・`fx_bar_m1` など）、銘柄辞書、観測の索引、変更ログ（置き換えた行の前の値を持つ）、派生store（[4.8](#48-派生store前置状態のartifact)）、試算・QQLの結果の置き場、ログ。`index_topix` と変更ログ・派生storeを対象に入れるかは **未決**。
- オンとオフはData Planeごと。`data-plane/key-id`（鍵の名前、16進）があればオン。`key-id` のないData Planeは、鍵置き場のあるプロセスが書いても平文のまま。
- **既定はオン**（ユーザー決定 2026-12-09: 入れる形にする。配る版の全員が同じ形になり、作る側も同じ形で動かして不具合に気づけるようにする）: Serviceは起動のたびに、平文のData PlaneをWorkerの最初の仕事としてオンにする（下の「切り替え」と同じ。取得元には何も要求しない。実データ5年分の写しで6〜13秒、2026-12-09 Windowsの実測）。まだ何も公開していないData Planeは `key-id` だけを作り、最初の公開から暗号化して書く。始める前に `qrp worker: sealing the paid relations of the Data Plane`、終わったら `sealed the paid relations of the Data Plane (view <N>, <ms> ms, peak <MB> MB)` を `logs/service.log` に書く（途中でServiceが終わっても、どこまで進んでいたかがログに残る）。オンにできないとき（鍵置き場が使えない、viewが前の形式で `upgrade-data-plane` が先に要る）は平文のまま動き、理由を `logs/service.log` に1行書いて、次の起動でまた試す。
- 手でオフにする `qrp seal-data-plane off`（[runtime.md](runtime.md#1-操作cli--mcp)）は、暗号化を読めない前の版へ戻す前に使うためのもので、この版のServiceを次に起こすとまたオンになる。オフのままにする設定は置かない（2026-12-09 の決定で、オフのまま設定で選べる形は採らなかった）。
- 切り替え（`DataPlane::seal`）: 対象のrelationのセグメントのうち、まだそうなっていないものを書き直して新しいviewを公開する。取得元には何も要求せず、行は変わらず、どの日も書き直したことにしない（派生storeの状態はそのまま使える）。最初の公開の前にオンにすると、最初の公開から暗号化して書く。オフにすると `key-id` を消す（鍵そのものは鍵置き場に残る）。置き換えたファイルは次の取込の公開まで残る（その間、対象のrelationの分だけディスクを余分に使う。実データ5年分で約700MB、2026-12-09 Windowsの実測）。書き直すセグメントは1つずつ開き直して読み、書いたら手放す（2026-12-15。それまではviewが持つセグメントを読んでいたので、読んだ平文のファイルの写像〔オフにする時は復号した列〕が切り替えの終わりまで残り、peakがData Planeの大きさに比例した。Windowsの平文5.4GBで2,272MB。合成の平文591MB〔4,400銘柄×1,250営業日〕では、オンにする時 756MB→150MB、オフにする時 664MB→132MB。**未確認**: 実データでの値）。
- 保存形式: オンのviewのmanifestは `format` 10、オフは9のまま（中身の並びは9と同じ。`SEALED_FORMAT`・`FORMAT`）。暗号化を知らない前のbuildは10を `DATA_PLANE_FORMAT_OUTDATED` で断る。前のbuildへ戻すときは先にオフにする。
- 暗号化したファイル: 先頭が `QRPSEAL1`。列ごとに、その列だけのArrow IPCファイルをAES-256-GCMで暗号化して並べる（64KBごとにタグ）。ファイルの鍵は、Data Planeの鍵とファイルごとの乱数（16バイト）からHKDF-SHA256で作る。区切りの位置・列の長さ・行数・列数を一緒に認証し、ヘッダにも認証のタグを持つ（開いた時点で、鍵が合うかとヘッダが変わっていないかが分かる）。
- 読み方: 列は最初に読まれたときにだけ復号し、復号した列は専用の無名の写像に置く。手放した写像は32MiBまで次の列の復号先として取っておき（**既定**。写像を新しく取ると、暗号文を読み込むページごとにページフォールトがかかり、復号そのものの数倍の時間になるため）、それを超える分はOSへ返る。平文のファイルのmmapと違い、列の一部だけを読んでも列を丸ごと持つ。同じプロセスの中では、誰かが持っている列は復号し直さず、別のthreadが復号している最中の列は、その復号が終わるのを待って分け合い（値を振る実行の案が同じブロックを同時に読むとき、案の数だけ同じ列を同時に復号していた。合成〔4,400銘柄×1,250営業日〕・案20・4レーンで復号量 6.2GB→1.85GB、時間 5.4→4.7秒、peak 640→450MB、全案のdigestは同一）、最後に復号した列を48MiBまで残す（**既定**。試算は同じ月を何度も読むため）。何度も復号し直される列は、これとは別に128MiBまで持つ（**既定**）: 同じ列の3回目の復号からその列を持ち、枠が埋まったら足さない（押し出さない。値を振る実行は同じrelationを案の数だけ頭から読み直し、同じ列の次の読みは数百MB先になる。古い順に手放す持ち方ではその読み直しに1つも当たらず、入った分を持ち続ければ入った割合だけ当たる）。持っている列のどれも60秒読まれなければ、数えた回数ごと全部手放す（プロセスの中の見張りのthreadが15秒おきに見る）。回数を数える列は65,536本までで、超えたら数え直す。3つを合わせた上限は208MiBで、プロセスに1つ（**既定**、2026-12-09。暗号化したときに実行のpeakへ乗るのはこの分までなので、平文でのpeakが290MBまでの実行は500MBに収まる。はじめは96MiB・192MiB・32MiBの320MiBだったが、Windowsの実データで値を振る実行のpeakが平文150MBに対して466MBになり、余裕が作りで保証されなかった。合成〔4,400銘柄×1,250営業日〕で測ると、320MiB→208MiBでportfolioの値振りは466〜484MB→368MB、時間は平文比1.02→1.09倍、Strategyの値振りは412MB→321MB、1.2→1.3倍）。プロセスをまたいでは分け合わない。取込（月の作り直し・観測の索引）は対象のセグメントを復号して読む。
- 鍵: Data Planeごとに32バイトの乱数。data rootの外に置く。macOSはログインキーチェーンの汎用パスワード（サービス名 `qrp-data-key`、`/usr/bin/security` 経由、利用者のどのプログラムからも確認なしで読める設定〔版を入れ替えるたびに確認が出るとServiceが止まるため〕）、Windowsは `<home>/keys/<名前>` にDPAPI（そのユーザー）で保護したファイル、ほかは `<home>/keys/<名前>` の本人だけが読めるファイル。`QRP_DATA_KEYS=file` を付けるとどのOSでも最後の形にする（テスト用）。鍵置き場から読んだ鍵は、そのプロセスが終わるまでメモリに持つ（**既定**、2026-12-09。64本まで、超えたら読み直す。セグメントを開くたびに鍵が要り、macOSの鍵置き場の読みは子プロセスで、Serviceから呼ぶと1回 約5秒かかった=撮影用のMacの実測、原因は**未確認**）。名前のある鍵は置き換えないので、持った鍵が古くなることはない。鍵置き場に無い名前は毎回聞き直す。読みに1秒以上かかったら `logs/service.log` に1行書く。実機: Windows（DPAPI）は同じユーザーで開け、鍵の無い別のhomeは `DATA_KEY_MISSING`（2026-12-09）。macOSは撮影用のServiceでオン・オフ・オンを行い、結果のdigestは同じ（2026-12-09）。**未確認**: 別のOSユーザーからの分離。
- **暗号化したファイルは開いたまま持たない**（2026-12-31、**既定**）: viewを開く時は、各ファイルのヘッダーを読んで鍵で確かめ、長さとヘッダーの認証タグを覚えて閉じる。列は、最初に読む時にファイルを開き直し、長さとタグが覚えた物と同じ事を確かめてから復号して読む（読んだ列は今までどおり持つ）。理由: viewが封をした分割ごとにファイルを1つ持ち続け（10年ぶんの日足で数千本）、同時に開くviewの数に比例して、プロセスのファイルの上限（macOS `launchd` の256など）に当たったため（Linux・合成の36か月の封つきData Planeで、`open_view` 1回が73個を持ち、閉じるまで返さなかった。変更後は0個）。守り: 開いたviewは `readers/<n>.lock` を持ち、公開後の掃除はそのviewのファイルを消さない（窓〔3章〕が、読み進めるたびにviewのファイルを改めて開くのも、同じ前提）。開けない（ファイルが無い・権限・ファイルの数の不足）・別の物に替わっている（長さかタグが違う）時は、空の列や欠けた行で進めず、ファイル名つきの誤りにする（`View` の読みは値を返す形なので、今までの「鍵が合わない」と同じに panic。上限の不足は約100ミリ秒まで6回試す）。列を読むたびに開く費用は、列は1回しか復号しない（持つ）ので、列ごとに1回の `open`・`fstat`・16バイトの読みが増えるだけ。保存の形・値は変えない。
- 鍵がないとき（別の機械・別のユーザーへコピーしたdata root、鍵置き場のないプロセス）: Data Planeを開く要求は409 `DATA_KEY_MISSING`（取り直しの案内つき）、`GET /api/setup` は200で `data_key_missing: true`（`coverage` はnull）。`GET /api/setup` は `data_sealed`（オンかどうか）も返す。画面は `data_key_missing` のとき、ホームの知らせとデータ設定の「取得済みの期間」に「この機械（このユーザー）の鍵では開けません」と理由を出し、「未取得」とは書かない（2026-12-13、Windowsの確認で理由が出ていなかった）。鍵を無くしたら取り直す（ユーザーに伝えた前提）。取り直し方（2026-12-13。それまでは、取得が今のviewを土台に開こうとして `DATA_KEY_MISSING` で止まり、製品の中に抜ける手段が無かった。Windowsの確認）: 人がデータ設定で取得計画を確認した時（`POST /api/setup/plans/{id}/confirm`）、Data Planeがこの機械の鍵で開けなければ（viewが `KeyMissing`・`KeyMismatch`、または `key-id` の名指す鍵が無い）、`data-plane/` を丸ごと隣の `data-plane.unreadable-<UTCの日時>/` へ名前を替えてよけ（`DataPlane::set_aside_unreadable`。**消さない**）、新しいData Planeにこの機械の鍵を作ってから取得のtaskを積む。答えの `set_aside` によけた先のフォルダ名（よけなければnull）。名前を替えられなかったとき（2026-12-13、Windowsの確認: ほかのプログラムが `data-plane/` の中のファイルを開いていると替えられない）は、409 `DATA_NOT_SET_ASIDE` で理由（ほかのプログラムを閉じてもう一度）を返し、taskは積まず、計画は残す（同じ計画をもう一度確定できる）。データはそのまま。画面は確認の前に「消さずによける」事を書き、確認の後によけた先を書く。暗号化していないrelation（為替の足、宣言されたrelationなど）も一緒によける（viewは1つで、暗号化したファイル抜きでは読めないため。**今の限界**: よけた中の平文のrelationを新しいData Planeへ戻す手段は無い）。日次の取得など人が確認しない取得はよけず、今までどおり失敗する。開けるData Planeは動かさない。よけたフォルダを消すのは人。バックアップ（`data_root/data-plane/` の写し）は同じ機械・同じユーザーでだけ戻せる。
- 重さ（合成、4,400銘柄×250営業日の試算、Linux x86_64、2026-11-28。[verification.md](verification.md) のpeak RSSの検査に暗号化ありの組を足した）: 試算1本のpeakは107MB→166MB、時間は0.20秒→0.36秒。8組を同時は295MB→341MB、0.62秒→0.81秒。結果（約定数・注文数）は同じ。**未確認**: 実データ5年分での値。

### 4.15 秘密のファイルを機械の鍵で包む（2026-12-02、ユーザー許可）
- きっかけ: ユーザーの質問。API キーなどを保持するが、平文ではないはずだ、という確認。それまで、data root の秘密は平文のファイルで、守りは本人だけが読める権限（Unix は 0600、Windows は DACL）だけだった。 files）。
- 対象（data root の下）:
  - `credentials/` の直下のファイル全部。ただし秘密でない2つ（`anthropic.provided.json`〔誰のキーか・最後の日〕、`jquants-rate-limit`）は除き、平文のまま読む。今あるのは `jquants`（J-Quants の API キー）、`anthropic`（2026-12-19 までの画面のAIのキー。今はどの版も読まないが、キーが残っているので包んだまま置く。[runtime.md](runtime.md) 1.4）、`line`・`mail`（通知）。どの版も読まなくなったファイル（2026-10 までの `fred`）も、キーが残っているので包む（指摘 2026-12-02。消すのは人）。`credentials/` に秘密でないファイルを足すときは、除く名前（`secret_file::NOT_SECRET`）に足す。
  - `providers/<名前>/secrets.json`（プロバイダーの秘密）。
- 形: `"QDSECRT1" | salt（16バイト）| 暗号文 | tag（16バイト）`。AES-256-GCM で、ファイルごとの鍵は「機械の鍵」と salt の HKDF-SHA256（`qrp_data::sealed::wrap_secret`）。ファイルの名前と権限は前と同じ。
- 機械の鍵: 32バイト、この機械のこのユーザーに1本。最初に秘密を書くときに作り、4.14 と同じ鍵置き場に名前 `secrets` で置く（macOS はログインキーチェーン、Windows は DPAPI で包んだ `<home>/keys/secrets`、ほかは本人だけが読める `<home>/keys/secrets`。`QRP_DATA_KEYS=file` も同じ）。data root の外なので、data root の写し・バックアップは秘密を開けない。
- 書く: 鍵置き場のあるプロセスは包んで書く。鍵置き場のないプロセス（単体の試験）は平文で書く。鍵置き場が読めない・書けないときは、保存を失敗にする（黙って平文にしない）。起動時の包み直しは、そのときは何もせず平文のまま残す（Service は動き続け、ログに1行）。cargo から動かすプロセス（試験・`cargo run`）は `.cargo/config.toml` で `QRP_DATA_KEYS=file` にし、動かした人のキーチェーン・DPAPI に触らない。
- 読む: 包んだものは開き、平文（前の版が書いたもの）はそのまま読む。Service は起動のたびに、平文で残っている対象のファイルを同じ名前で包み直す（平文の控えは残さない。ユーザー許可 2026-12-02）。本人以外も読めるファイルは使わず、包み直しもしない（前と同じ）。
- 開けないとき（別の機械・別のユーザーから持ってきた data root、鍵置き場が読めない）: その秘密は使えず、取得・turn・通知・接続は「未設定」のときと同じcodeで断る（`JQUANTS_CREDENTIAL_MISSING`・`AGENT_KEY_MISSING`・通知の未設定・プロバイダーの秘密なし）。状態を返すAPIは「未設定」と分けて答える: `GET /api/setup` の `jquants.credential`、`GET /api/agent` の `credential`、`GET /api/notify` の各チャンネルは `LOCKED`、プロバイダーは `secrets_locked: true`。画面はそれぞれの欄に「このPCでは開けません（別のPCで保存したキーです）。入れ直してください」と出す。入れ直せば、その機械の鍵で包んで置き換わる。Service のログに、どのファイルが開けなかったかを1行書く。
- 本人だけが読める権限でないとき（2026-12-06。Windows機で、控えの `secrets.json` を入れ直した後の空のフォルダへ手で戻したら、フォルダの権限を継承して SYSTEM・Administrators も読めるファイルになり、キーが「未入力」に見えた）: その秘密は今までどおり使わない。プロバイダーは `secrets_not_private: true` を返し、画面は「このPCのほかの利用者や管理者からも読める状態なので、使っていません。上の欄に入れ直すと、本人だけが読める形で保存し直します」と出す（`secrets_locked` とは別。中身と鍵が合っていても、権限で使わない）。入れ直せば本人だけの権限で書き直す。`credentials/` の下の秘密（J-Quants・画面のAI・通知）は、同じ場合にまだ「未設定」と同じに見える（未対応）。
- 守れないもの: 同じユーザーで動くプログラムは鍵置き場を開ける（4.14 と同じ）。プロバイダーへは今までどおり `hello` で平文を渡す（[provider.md](provider.md)）。
- 戻し方: 前の版は包んだファイルを読めない（未設定に見える）。前の版へ戻すときは秘密を入れ直す。自動で平文へ戻す道は作らない。
- **未確認**: Windows 実機での DPAPI と DACL の効き、Mac 本番のキーチェーン（確認表に入れる）。

### 4.16 中央銀行の政策金利（`series/policy_rate.csv`。Data Planeの外、2026-12-06）

- ユーザー決定（2026-12-06。取り込む。集めやすいデータで戦略向上に役立つ案は、どんどん提案する）。用途は、金利差を読む為替の規則（数週間持つ形）の試算。
- 置き場: `data_root/series/policy_rate.csv`。Data Planeのrelationではなく、manifestの `format` は変わらない（**既定**。理由: 小さな公開の系列で、保存形式を上げずに足せて、ファイルを消せば元に戻る）。ファイルが無ければ金利は無い（エラーではない）。読めないファイルはエラー（`QQL_POLICY_RATES`）。
- 行: `date,currency,percent,known`（見出し1行）。`currency` は `FX_PAIRS` の8通貨（USD・JPY・EUR・GBP・AUD・NZD・CAD・CHF）。`date` からその通貨の政策金利が `percent`（年率%）だった、という行で、`percent` が空の行は「その日から政策金利が無い」。`known` はその行を読んでよい最初の日（UTC）。
- 読み方（`qrp_data::PolicyRates::at`）: ある日（UTC）に読める値は、`known` がその日以前の行のうち `date` が最も新しい行の値。次の行が来るまで前の値が続く（最後の行より後も最後の値のまま）。読める行が無い・政策金利が無い期間は不明。
- 行は足すだけで、消さず書き換えない。同じ `date` の値が後から直されたら、新しい `known` の行が足される。したがって、過去のある日に読めた値は、後の取り込みで変わらない（試算の再現）。
- 取り込み（保守コマンド `quantsdig import-policy-rates <file.csv> [--history]`。取得はしない。人が落としたファイルを読む）:
  - 読める形は、BIS の `WS_CBPOL` の CSV（列 `REF_AREA`・`TIME_PERIOD`・`OBS_VALUE`。`FREQ` が `D` の行、`REF_AREA` が US・JP・XM〔ユーロ圏=EUR〕・GB・AU・NZ・CA・CH の行だけ読む）と、上の形（`known` の列は省ける）。
  - すでにファイルが同じ値を言っている行は足さない。「言っている」とは、その行の `known` の日と、それより後に `known` になるどの行の日に読んでも、その `date` に続いている値が同じこと（2026-12-15 に直した。それまでは全部の行を読めるものとして比べていたので、後で `known` になる前の日付の訂正と値が同じ行が落ち、訂正が読めるようになる前の日は古い値を読んだ）。日次の系列は変わった日だけが行になり、同じ CSV を流し直しても増えない。ただし通貨ごとに、渡された最後の日付の行は値が同じでも1行足す（どの日付まで取り込んだかがファイルから分かるように。`fx_trial` の `notes` がその日付を書く）。
  - `known`: `--history` なし（ふだんの取り込み）では、新しい行は**取り込んだ日の翌日（UTC）**から（`date` の翌日がそれより後ならその日）。BIS の公開は週1回ほどで各国2〜10日遅れる（2026-12-06、確認）ので、この機械が持っていなかった値を過去の日の判断に使わないため。`--history`（過去分の最初の取り込み）では各行の `date` の翌日から。過去の公表日は残っていないため、「中央銀行は変更を、遅くとも効力の日までに公表している」とみなす（known-limits R39）。 ファイルの `known` の列に日が書いてあっても、この日より前にはならない（後の日ならその日。2026-12-15。それまでは書いてある日がそのまま通り、取り込んだ日より前から読める行を作れた）。このファイル自身を別の home へ入れ直す時は `--history` で渡すと、行の `known` はそのまま残る（どれも `date` の翌日以後なので）。
  - BIS の日次の系列は、土日・祝日の行が無い（前の値が続く）。14日を超えて行が無い所は「政策金利の無い期間」とみなし、最後の行の翌日から不明にする（日本の 2013-04〜2016-09。【推測】BIS がこの期間を行なしで出しているという報告に合わせた扱い）。値が空・`NaN` の行（`OBS_STATUS` が `M`。週末・祝日をこの形で出す通貨がある: 2026-12-06 実ファイルで確認、NZ・CA・GB・XM）は行が無いのと同じに読み、前の値が続く（それが14日を超えて続けば上の扱いで不明）。自前の形の CSV では、`percent` が空の行は「その日から政策金利が無い」。
- 取り方（2026-12-06、確認）: `https://stats.bis.org/api/v2/data/dataflow/BIS/WS_CBPOL/1.0/D.US+JP+XM+GB+AU+NZ+CA+CH?format=csv&startPeriod=YYYY-MM-DD`（鍵なし。全期間は重いので、過去分は https://data.bis.org/bulkdownload の `WS_CBPOL_csv_col.zip` か、`startPeriod` で区切る）。
- 出典と条件（https://data.bis.org/help/legal 、2026-12-06 確認）: 利用は自由。見せるときは出典「Source: BIS, Central bank policy rates (WS_CBPOL)」を書き、BIS の承認・提携を思わせない。無保証。配布物に入れるかは別に決める（今は入れていない。各自が取り込む）。
- 読む口: FXの足の式の `base_rate`・`quote_rate`（[dsl.md](dsl.md)「FXの足」）。日本株の式からは読まない。

### 4.17 信用取引残高と業種別空売り比率（`margin_interest`・`short_ratio`、2026-12-06）

- ユーザー決定（2026-12-06。Standard にする。ただし先に設計と実装を進めておいて、そのあとでよい。保存形式7→9は同日に、ユーザーが案どおりに許可した）。J-Quants V2 の仕様の読み取り（API は叩いていない）は。どちらも J-Quants の Standard 以上で取れるデータで、Light の鍵では取れない。
- **取得**（2026-12-06、`crates/qrp-cli/src/fetch.rs` の `StandardPlan`）: J-Quants の取込は、取引日ごとに、日足・銘柄・時価総額の後で次の要求をし、同じ公開に入れる（下の3つと、4.19 の3つで、取引日あたり6要求）。`markets/margin-interest?date=D`（D に申し込まれた分。過去分の取込で週次だった頃の行を拾う）、`markets/margin-interest?published_date=D`（D に公表された分。ふだんの取込はこれで前の取引日の申込分を受け取る）、`markets/short-ratio?date=D`。同じ行を2つの要求で受け取っても、行は1つ（再受領）。
  - プランを見分ける設定は持たない。取込1回の中で、要求が最初に 400・403 で断られたら、そのプランでは出ないものとして、その取込ではもう要求しない（Free・Light では取込1回につき6要求が余分にかかる）。一度答えが来た後の日に断られたら、その日だけ飛ばして数える。答えが決まりに合わず拒否されたら（4.17・4.19 の行の決まり。たとえば指数のコードが 0〜9・A〜F の4文字でない）、その要求のその日だけを飛ばして数え、最初の1回は拒否の符号をログに出す。拒否が5取引日続いたら、答えの形が読む形と違うものとして、その要求をその取込では止める（2026-12-07、レビューの注文「拒否をログに出し、日次全体は止めない」。それまでは最初の拒否で止めていた）。
  - どの場合も取込は失敗にせず、その日の日足などの公開も止めない（これらのrelationが無くても、どの計算も変わらないため）。断られた・拒否された・受け取った行数は Service のログ（標準エラー）に1行ずつ出す。画面の進み具合には出さない。
  - 取込の計画の見積もり（要求数）には、この6つを数えていない（Standard では取引日あたり6要求、空売り残高報告が複数ページの日はその分多くかかる）。
  - 【未確認】実際の API ではまだ確かめていない（Light の鍵では取れない）。`published_date` で週次だった頃の行が返るか、範囲の外の日がどの状態で断られるかは、Standard に上げてから確かめる。
- **契約を上げる前に取り込んだ日の分**（保守コマンド `quantsdig fetch-standard [--from <日>] [--to <日>]`、2026-12-06）: 日次の取込は、すでに取り込んだ日を取り直さないので、Standard に上げる前の日の `margin_interest`・`short_ratio`・`short_positions`・`margin_alert`・`index_bars` は空のまま残る。このコマンドは、Data Plane の暦にある取引日（`--from` と契約の最初の日の遅い方から `--to` まで。既定は全部）について上の6つだけを要求し、暦月ごとに古い月から公開する。終わりに、時間の行き先を件数と秒だけで出す（2026-12-13）: 429 の答えの数とその後に送り直すまで待った秒、要求の間隔を守るために待った秒、送ってから答えを読み終えるまでの秒、読み込みと公開の秒、それに要求の道ごとの同じ内訳（`fetch::Provider::take_spent`。答えの中身は出さない。数える道は32まで、それを超えた道は1つにまとめる）。
  - 要求数は 取引日×6 と契約の確認1回（5年で約7,300。空売り残高報告が複数ページの日はその分増える。`credentials/jquants-rate-limit` の速さで送る。Standard は120要求/分なので、120 にしてあれば約61分【推測: 計算上】）。日足・銘柄・決算などは要求も書き込みもしない。
  - 断られ方は日次の取込と同じ: 最初から 400・403 ならその要求は以後しない（6つとも断られたら次の月へ進まず終わる。Free・Light で流しても6要求で終わる）。答えが来た後の日に断られた・答えが拒否された日はその日だけ飛ばす。出力は要求ごとに1行（行数、断られた日数、拒否された日数）。
  - 途中で止まったら、もう一度流す（すでにある行は何も公開しない）。1か月分を要求している間は Data Plane の書き込みの錠を持つので、同じ時間の取込はその月が終わるまで待つ。
  - 行が足された最初の公表日から「書き換えの始まり」になる（`margin_*`・`sector_*` を読む結果はそこから変わり、派生storeはそこから作り直される）。
  - 出力は1行: 聞いた取引日の数・公開した view の数・要求数・秒数と、3つの要求それぞれの行数・断られた日数（値は出さない）。読んだ欄の有無は日次の取込と同じに `jquants-fields.json` に残り、`quantsdig doctor` が欠けた欄を知らせる（2.2）。
- 式から読む口: `margin_interest` は日本株の式の `margin_*`（[dsl.md](dsl.md)「信用取引残高」、2026-12-06）。この relation の行が変わる公開は、日足などと同じに、変わった最初の公表日を「書き換えの始まり」として知らせる（派生storeはその日から作り直す。過去分を初めて取り込む公開では、その最初の日まで戻る）。`short_ratio` は日本株の式の `sector_*`（[dsl.md](dsl.md)「業種別空売り」、2026-12-06）。こちらも、行が変わる公開は変わった最初の日を「書き換えの始まり」として知らせる。
- 形式の上げ方: `quantsdig upgrade-data-plane`。7から9（暗号化したviewは8から10）は、空のrelationを2つ足すだけなので、取得元には何も要求せず（鍵も接続も要らない）、relationのファイルは1つも書き直さない。新しいviewのmanifestは、同じファイルを新しい `format` で並べる。変更ログ・銘柄辞書・lineageは変えない。派生storeの状態は、形式の番号が変わるので次の計算で作り直される（値は同じ）。**戻し方**（6から7と同じ）: この公開だけは前のviewのmanifestとファイルを消さないので、次の公開（次の取込）までは、`data_root/data-plane/CURRENT` に前のview番号を書き戻し、前のbuildへ戻せば元の状態で読める。次の公開の後は、upgrade前に取った `data_root/data-plane/` の写しから戻す。
- `margin_interest`（J-Quants `GET /v2/markets/margin-interest`）:
  - 行: 銘柄の、申込日 `date` 時点の信用取引の残高。`short`・`long` は売り・買いの合計（`ShrtVol`・`LongVol`、株）、`…_negotiable` は一般信用（`ShrtNegVol`・`LongNegVol`）、`…_standardized` は制度信用（`ShrtStdVol`・`LongStdVol`）。`…_value` は同じ6つの金額（`ShrtVal` など、円。取得元が言う日の分だけ）。`issue_type` は `IssType`（1 信用・2 貸借・3 その他、言われなければ0）。数値は0以上の有限の数・数の文字列・無し（null・空文字・項目なし）で、それ以外は応答ごと拒否する。同じ銘柄・申込日が2回あれば拒否する。
  - キーの日 `published` は**公表日**。取得元が `PubDate` を言っていればその日（`told` = 1。【事実】仕様では2026-09-25の申込分から日次になり `PubDate` が付く）。言っていなければ、申込日の2つ後の取引日（`told` = 0。東証の規則の暦〔[time.md](time.md) 6節〕で数える）。【推測】週次だった頃（週末の残高）は「翌週の第2営業日の夕方に公表」という取引所の決まりによる置き方で、J-Quants の仕様には過去分の公表日が無い（未確認）。`PubDate` が申込日より前なら拒否する。
  - 読み方（式の口を足すときの決まり）: 公表は引けの後（16:00頃）なので、取引日 D の判断は `published` < D の行のうち最新を読む。
- `short_ratio`（J-Quants `GET /v2/markets/short-ratio`）:
  - 行: 売買の日 `date` の、33業種 `sector33` ごとの売りの売買代金（円）。`sell_ex_short` は実注文の売り（`SellExShortVa`）、`short_restricted` は価格規制ありの空売り（`ShrtWithResVa`）、`short_other` は価格規制なしの空売り（`ShrtNoResVa`）。空売り比率は（`short_restricted` + `short_other`）÷ 3つの合計。業種コードは数字の文字列でなければ拒否し、数値で持つ。同じ日・業種が2回あれば拒否する。
  - 読み方（同上）: 公表は引けの後（17:00頃）なので、取引日 D の判断は `date` < D の行を読む。
- どちらも有料データの暗号化（4.14）の対象に入れる。月で分けるのは `margin_interest`（銘柄別）だけで、`short_ratio` は日付順の1本（1日に34行ほど）。
- 再受領: 同じ行をもう一度受け取っても何も公開しない。値が違えば置き換えて変更ログに残す（ほかのrelationと同じ）。J-Quants は訂正の履歴を出さない（仕様に明記）ので、取り直すと過去の行が黙って変わりうる。
- この2つは今はどの式も読まないので、行が変わっても「書き直した日」には数えない（派生storeの状態を捨てない）。式の口を足すときに数えるようにする。


### 4.18 GMOコイン外国為替FXのスワップ（`series/fx_swap.csv`。Data Planeの外、2026-12-06）

- ユーザー決定（2026-12-06、貯めることにした。GMOから取れるようになるかは、見ておく対象とする。ユーザーの言葉は人づての引用）。用途は探索側の金利差（キャリー）の評価で、政策金利（4.16）と違い、取引会社が実際に付ける額を見る。
- 取得元: GMO の公開ページ「スワップポイントカレンダー」の裏で読まれている JSON（`https://coin.z.com/api/v1/fx/master/getAllSwapListByDate?date=YYYYMMDD`、鍵なし）。**文書に無い口**で、GMO の外国為替FX の API（fxdocs）にはスワップの口が無い（【事実】2026-12-06、確認）。公開 API に口が増えたらそちらへ移す。
- 置き場: `data_root/series/fx_swap.csv`。Data Planeのrelationではなく、manifestの `format` は変わらない（4.16と同じ理由）。ファイルが無ければスワップは無い（エラーではない）。見出しが違う・読めない行があるファイルは、全体をエラーにする（`View::fx_swaps`）。
- 行: `date,pair,sell,buy,days,known`（見出し1行）。
  - `date`: スワップの日（JSON の `swapDate`、**日本時間の日付**）。付与日か受渡日かは【未確認】。
  - `pair`: `USD_JPY` の形（`FX_PAIRS` と同じ綴り）。GMO の21ペア（`qrp_data::GMO_FX_PRODUCTS`、JSON の `productId` からの変換表。2026-12-06 にページのスクリプトから取った）を全部持ち、読む側で絞る。表に無い `productId` は行にせず数だけ出す（値は出さない）。
  - `sell`・`buy`: 売り・買いの建玉のスワップ。取得元の文字列をそのまま数として持つ。【事実】JSON の値は全ペア同じ単位で、ページは TRY・ZAR・MXN・HUF・SEK・NOK/SEK だけ10倍して「10万通貨あたり」と見せ、ほかを「1万通貨あたり」と見せる。したがって値は**1万通貨あたり**（換算はしない）。`days` 日分の合計か1日分かは【未確認】。通貨は円【推測】（GMO の外国為替FX は円で受け渡す）。
  - `days`: 付与日数（JSON の `swapDays`。0 の日も行にする）。
  - `known`: その行を読んでよい最初の日（**UTC**）。
- 読み方（`qrp_data::FxSwaps::at(pair, date, day)`）: ある日（UTC）に読める、ある `date`・`pair` の値は、その `date`・`pair` の行のうち `known` がその日以前で最も後のもの。無ければ不明。
- 行は足すだけ。GMO は先の日のスワップを「付与前の予定額で、変わることがある」として前もって出す（【事実】ページの注記。12-06 には 12-07 の行が出ていた）。同じ `date`・`pair` で `sell`・`buy`・`days` が、その日の最後の行と同じなら足さず、違えば新しい `known` の行を足す。過去のある日に読めた値は後の取得で変わらない。
- 取得（保守コマンド `quantsdig fetch-fx-swaps [--from <日>] [--to <日>] [--history]`）: 日ごとに1要求、1秒に1要求以下。既定は今日（日本時間）から3日先まで。`known` はふだん取得した日の翌日（UTC）、先の日の予定額の行も同じ。`--history`（過去分の取得）では各行の `date` の**前日**（2026-12-06 に翌日から直した。GMO は翌日分の予定額を前日から出すので、当時も遅くとも前日には読めたとみなす。翌日にすると、その日付の足〔日本時間〕から一度も読めない。残っているのは付与済みの値で、当時の予定額そのものではない、known-limits R41）。`--history` が足すのは、その `date`・`pair` に前日までに読める行がまだ無い日だけで、当時に取得した行があればそれを読み続ける。翌日で入れた古い行は残り、同じ日付に前日の行が足される（もう一度 `--history` を流せば足りる。消さない）。答えが期待した形でない日（つながらない・200以外・JSONでない・`status` が0でない・項目が読めない）は飛ばして数え、取得全体は失敗にしない。【事実】2023-06 には11ペア、2023-10 から14ペア、2026-12 は21ペアが答えられ、2023-04 より前は空（最初の日は日単位では未確認）。
- 決まり: GMO の値は本人の研究用（GMO コインとの取引のため）にだけ使い、見せない・配らない・公開しない。ファイルは data_root の外に出さず、`export-lake` にも入れない。ログ・出力には日付と件数だけを出し、値は出さない。試験は合成値だけ。配布物には入れない。【事実】外国為替FX取引約款（2025-02-08 改定）に情報の保存・利用を禁じる条は無く、禁止行為（第21条3項）は API の再配信・商業利用など。サイトの方針は個人的な利用のための保存を認める。「GMOコインサービス基本約款」は未読。
- 読む口: `View::fx_swaps` と、FXの足の式の `swap_buy`・`swap_sell`・`swap_days`（[dsl.md](dsl.md)「FXの足」、2026-12-06）。足の始まりの**日本時間の日付**を `date` として、足の始まりの日（UTC）までに `known` になった行を読む（`FxSwaps::at`）。その日付の行が無い・まだ `known` でない足は不明で、前の日の値で埋めない。QQL の結果キャッシュの鍵に、このファイルがどれか（取得で置き換わる）を入れる。試算の損益にスワップを入れるかは別に決める（今は入れない、known-limits R34・R41）。日本株の式からは読まない。

### 4.19 空売り残高報告・日々公表信用取引残高・指数四本値（`short_positions`・`margin_alert`・`index_bars`、2026-12-06）

- ユーザー決定（2026-12-06 23:40 JST、ユーザーが段B と段C をまとめて許可）。値の形（J-Quants の公開の仕様ページを読んだもの。API は呼んでいない）は。3つとも J-Quants の Standard 以上で取れるデータ。
- **取込**（2026-12-07）: 日次の取込と `quantsdig fetch-standard` が、取引日ごとに `markets/short-sale-report?disc_date=D`（D に公表された報告。全銘柄、複数ページ）、`markets/margin-alert?date=D`（D に公表された分。全銘柄）、`indices/bars/daily?date=D`（D の全指数）を要求する。断られ方・拒否の扱いは 4.17 の「取得」と同じ。Standard の契約で、この3つの要求のうち出ないものがあれば（Premium だけの指数の扱いなど【未確認】）、その要求だけが止まる。
- **式から読む口**: `margin_alert` は日本株の式の `alert_*`（[dsl.md](dsl.md)「日々公表信用取引残高」、2026-12-07）。この relation の行が変わる公開は、変わった最初の公表日を「書き換えの始まり」として知らせる（派生storeはその日から作り直す）。`short_positions` は日本株の式の `short_pos_*`（[dsl.md](dsl.md)「空売り残高報告」、2026-12-07。行が変わる公開は同じく「書き換えの始まり」を知らせる）。`index_bars` は日本株の式の `sector_index_*`（[dsl.md](dsl.md)「指数」、2026-12-07。33業種の指数 `0040`〜`0060` だけを読む。行が変わる公開は同じく「書き換えの始まり」を知らせる）。ほかの指数の行は、足されてもどの結果も変わらない。
- 保存形式の番号は変えない（平文9・暗号化10のまま）。manifest は relation を名前で持ち、名前が無ければ空として読むので、`upgrade-data-plane` も取り直しも要らない。既存の relation のファイルは書き直さない。
  - この3つを知らない前の build（同じ形式9・10）も、3つの入った view を開ける。公開のときは、知らない名前の relation のセグメントを次の view にそのまま引き継ぎ、ファイルも消さない（試験 `a_relation_this_build_does_not_know_is_kept_across_a_publish`）。前の build へ戻しても、この3つの行は残る（読まれないだけ）。
  - 取り消し方: 3つの行を消す口は無い。行があっても、読む式が無い間はどの結果にも影響しない（`margin_alert` は `alert_*`、`short_positions` は `short_pos_*`、`index_bars` は `sector_index_*` を読む式の結果だけに影響する）。物理的に無くすなら、取り込む前の控えへ戻す（Data Plane の入れ替えの手順）。
- 3つとも有料データの暗号化（4.14）の対象。月で分けるのは銘柄別の `short_positions`・`margin_alert` で、`index_bars` は日付順の1本。
- 再受領: 同じ行をもう一度受け取っても何も公開しない。値が違えば置き換えて変更ログに残す。3つとも、行が変わると「書き直した日」に数える（2026-12-07、式の口を足したとき。それまでは数えていなかった）。`index_topix` も、`topix_*` を足した 2026-12-07 から数える。
- `short_positions`（J-Quants `GET /v2/markets/short-sale-report`、`Ingest::add_short_sale_report`、`View::short_positions`）:
  - 行: 銘柄の空売りの残高の報告1件。`published` は公表日（`DiscDate`）、`calculated` は計算日（`CalcDate`）。`ratio` は残高割合（`ShrtPosToSO`）、`shares` は数量（`ShrtPosShares`）、`units` は売買単位数（`ShrtPosUnits`）、`previous`・`previous_ratio` は直近の報告の計算日と割合（`PrevRptDate`・`PrevRptRatio`）。`reporter`・`principal`・`fund`・`notes` は報告者の名前（`SSName`）・委託者や投資一任の相手の名前（`DICName`）・ファンドの名前（`FundName`）・備考（`Notes`）を、取得元が言ったとおりに持つ。住所（`SSAddr`・`DICAddr`）は持たない。
  - 【推測】`ratio` は小数の割合（0.0053 は 0.53%）。収録の条件が「残高割合0.5%以上」で、仕様の例の値がその下限のすぐ上にあるため。仕様に単位の明記は無い。値は取得元のまま持ち、直さない。
  - キー: 取得元は一意のキーを出さない（【事実】仕様に明記。すべての項目が同じ行がまれに重複して来る）。ここでは 銘柄＋公表日＋報告者＋計算日 をキーにする。報告者 `reporter_key` は、`SSName`・`DICName`・`FundName` の3つの文字列（無ければ空）を、それぞれ0のバイトで区切って FNV-1a（64ビット）にかけた数（`qrp_data::short_reporter`。式は変えない）。同じキーの行が何度来ても1行で、値が違えば最後に読んだものが残る。
  - 受け入れ: 日付は `YYYY-MM-DD`。`PrevRptDate` と文字列の欄は、null・空文字・欄なしを「無し」として読む。`PrevRptDate` と `PrevRptRatio` の `"-"` も「無し」として読む（2026-12-13、**既定**。Standard の実物で `disc_date` の答えが毎日 `JQUANTS_INVALID_RESPONSE` で断られたため。どの欄が合わなかったかは実物で未確認で、同じ取得元の `markets/margin-alert` が「前が無い」を `"-"` と書く事からの見立て）。断った時は、どの欄がどう書かれていたか（例 `PrevRptDate is a string of 8 digits`。値そのものは出さない）を標準エラーの拒否の行に添える（`qrp_data::short_sale_report_refusal`）。数値は0以上の有限の数・数の文字列・無し。計算日が公表日より後なら応答ごと拒否する。
  - 【事実】0.5%未満の残高は載らない。行が無いことは「残高ゼロ」ではない。
- `margin_alert`（J-Quants `GET /v2/markets/margin-alert`、`Ingest::add_margin_alert`、`View::margin_alert`）:
  - 行: 東証または日証金が日々の公表を要すると認めた銘柄の、申込日 `date`（`AppDate`）時点の信用取引の残高。`published` は公表日（`PubDate`）。
  - 数値15個（`qrp_data::MARGIN_ALERT_NUMBERS` の順）: `short`・`long`（売り・買いの合計、`ShrtOut`・`LongOut`、株）、`short_change`・`long_change`（前日比、`…Chg`）、`short_ratio`・`long_ratio`（上場株数に対する比、%、`…Ratio`）、`short_long_ratio`（取組比率、%、`SLRatio`）、`short_negotiable`・`short_standardized`・`long_negotiable`・`long_standardized`（一般・制度の内訳）とそれぞれの `…_change`。`"-"`（前日に公表が無い）と `"*"`（ETF などで出ない）は無しとして読む。前日比は負でもよく、ほかは0以上。それ以外の文字列は応答ごと拒否する。
  - `reasons`: `PubReason` の6つのキーを、下の順に下位のビットから持つ（`qrp_data::MARGIN_ALERT_REASONS`）。`Restricted`（東証の規制措置）、`DailyPublication`（日々公表）、`Monitoring`（特別注意）、`RestrictedByJSF`（日証金の貸株申込制限）、`PrecautionByJSF`（日証金の貸株注意喚起）、`UnclearOrSecOnAlert`（不明確情報等による注意喚起）。値は `"1"`・`1` が立ち、`"0"`・`0`・欄なしは立たない（【事実】仕様のページによって文字列と数の両方の例がある）。ほかの値は拒否する。
  - `regulation`: `TSEMrgnRegCls`（3桁の文字列。`001` 日証金の注意喚起・申込制限、`002` 日々公表、`003`〜`006` 規制〔1〜4次〕、`101` 規制解除、`102` 監理）を文字列のまま持つ。
  - キーは 銘柄＋公表日＋申込日。【事実】訂正は、訂正前と訂正後の両方が出る（同じ申込日で公表日の新しい行が訂正後）。なので同じ銘柄・申込日の行が2つあるのは正しい形で、両方持つ。同じ銘柄・公表日・申込日が1つの応答に2回あれば拒否する。申込日が公表日より後でも拒否する。
  - 【事実】コーポレートアクションがあっても過去の株数は調整されない。
- `index_bars`（J-Quants `GET /v2/indices/bars/daily`、`Ingest::add_index_bars`、`View::index_bars`）:
  - 行: 指数の日足。`open`・`high`・`low`・`close`（`O`・`H`・`L`・`C`）。終値だけを出す指数（配当込みなど）と、終値だけの期間は、`open`・`high`・`low` が無し。値は正の有限の数・数の文字列・無しで、それ以外は拒否する。売買高・売買代金は無い。
  - `index`: 指数コードは4文字（数字と英大文字 A〜F。`0000` TOPIX、`0028` Core30、`002A` TOPIX100、`0040`〜`0060` 33業種、`0080`〜`0090` TOPIX-17、`6000` 配当込みTOPIX など）。4文字を16進の数として読んだ値で持つ（`qrp_data::index_code`。`{:04X}` で元の4文字に戻る）。この形でないコードは拒否する。同じ日・指数が2回あれば拒否する。
  - TOPIX は `index_topix`（`indices/bars/daily/topix`）にも入る。式の `topix_*`（2026-12-07）は `index_topix` を読み、この relation の `0000` は読まない。2つの値が同じかは【未確認】。
  - 【事実】2020-10-01（システム障害の日）は、取得元が前営業日の終値を四本値に入れている。直さずそのまま持つ。
- 【未確認】3つとも実際の API では確かめていない（Light の鍵では取れない）。欄名は、読む欄の定義との一致を公開の木の試験で、公式の仕様の一覧との一致を非公開側の照合で確かめる（2.2）。

### 4.20 ECB のユーロ参照レート（`series/fx_ref_ecb.csv`。Data Planeの外、2026-12-07）

- ユーザー決定（2026-12-07）。用途は、GMOコインの分足（2023-10〜）より長い期間で為替の規則を試すための、1999年からの日足。取得元の調べは。
- 置き場: `data_root/series/fx_ref_ecb.csv`。Data Planeのrelationではなく、manifestの `format` は変わらない（**既定**。4.16 の政策金利と同じ理由: 小さな公開の系列で、保存形式を上げずに足せて、ファイルを消せば元に戻る）。ファイルが無ければ参照レートは無い（エラーではない）。
- 行: `date,known,<通貨>,<通貨>,…`（見出し1行。通貨は3文字のコードで、取り込んだファイルにあった列を全部持つ）。値は**1ユーロあたりのその通貨の量**（ECB の出し方のまま）。空は「その日は言われていない」。`known` はその行を読んでよい最初の日（UTC）。
- 【事実】（ECB の枠組み文書、確認）値は毎営業日 14:10 CET 頃に決まる1日1つの値で、16:00 CET 頃に公表される。土日と TARGET の休業日は行が無い。同じ通貨の次の営業日のレートが出た後は訂正されない。「情報提供のため」の値で、その値で取引できたわけではない。
- 通貨ペアの値（`qrp_data::FxReference::pair`）: 相手通貨の値 ÷ 基準通貨の値（USD/JPY = JPY ÷ USD。EUR は1）。両方の値がある日だけ。同じ時点の2つの値の比であり、誰かが取引した値ではない。
- 読み方（`per_eur`・`pair`）: ある日（UTC）に読めるのは、`known` がその日以前の行。同じ `date` の行が2つ以上あれば、`known` が最も新しいもの。
- 行は足すだけで、消さず書き換えない。同じ `date` の値が後から違って言われたら、新しい `known` の行が足される（過去のある日に読めた値は変わらない）。
- 取り込み（保守コマンド `quantsdig import-fx-ref <file.csv> [--history]`。取得はしない。人が落としたファイルを読む）:
  - 読める形は、ECB の `eurofxref-hist.csv`（`https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.zip` の中身。見出し `Date,USD,JPY,…`、行の終わりに余分なカンマ、新しい日が先、欠けは `N/A`）、1日分の `eurofxref.csv`（日付が `5 December 2026` の形）、上の形（`known` の列つき）。値は正の有限の数か、無し（空・`N/A`）。それ以外・同じ日付が2行・通貨でない見出しは、ファイルごと断る。
  - 比べるのは渡されたファイルにある通貨だけ。ファイルに無い通貨の列は、前に言われた値のまま。値が全部同じ日付は足さない（同じファイルを流し直しても増えない）。
  - `known`: `--history` なしでは、新しい行は**取り込んだ日の翌日（UTC）**から（`date` の翌日がそれより後ならその日）。`--history`（過去分の最初の取り込み）では各行の `date` の翌日から（公表は同じ UTC の日のうちなので）。すでにある日付の行を言い直す行は、前の行の `known` より前にはならない。ファイルの `known` の列の日は、この日より後の時だけ通る（政策金利と同じ、2026-12-15）。
  - 出力は件数・通貨の数・最後の日付だけ（値は出さない）。
- 出典と条件（ECB の Disclaimer & copyright、2026-12-07 確認）: 利用は自由。見せるときは出典「Source: ECB」を書き、加工した値（比で作ったペア、変化率など）はそう明記する。配布物には入れない（各自が取り込む）。
- 読む口（2026-12-07）: QQL の `fx_bars`・`fx_search`・`fx_trial`・`fx_trial_vary` の `asset` `ecb.fx.<通貨ペア>.d1`（[qql.md 2.9](qql.md)。`spread_pips` が必須、known-limits K32）。`gmo.fx` の asset を読む結果には影響しない。

### 4.21 CFTC の建玉報告（Commitments of Traders、`series/cot.csv`。Data Planeの外、2026-12-07）

- ユーザー決定（2026-12-07。4.20 と同じ決定）。用途は、為替の規則を長い期間で試すときの、投機筋などの建玉の傾き（探索側の希望: Legacy の非商業・商業、TFF のレバレッジドファンド、総建玉）。取得元の調べは。
- 置き場: `data_root/series/cot.csv`。Data Planeのrelationではなく、manifestの `format` は変わらない（**既定**。4.16・4.20 と同じ理由）。ファイルが無ければ建玉報告は無い（エラーではない）。
- 行: `date,market,known,open_interest,noncomm_long,noncomm_short,comm_long,comm_short,dealer_long,dealer_short,asset_long,asset_short,lev_long,lev_short`（見出し1行）。
  - `date` は報告の基準日（ふつうは火曜）。`market` は `EUR`・`JPY`・`GBP`・`AUD`・`CAD`・`CHF`・`NZD`・`MXN`・`DXY`（ドル指数、ICE）のどれか。CFTC の銘柄コード（`qrp_data::COT_MARKETS`。099741・097741・096742・232741・090741・092741・112741・095741・098662）で見分ける（名前は時代で変わるが、コードは続く）。099741 の 1999-01-01 より前の行（欧州通貨単位）は持たない。
  - 値は枚数（先物だけ。オプションを合わせた報告は読まない）。`open_interest` は総建玉。`noncomm_*`・`comm_*` は Legacy 報告の非商業・商業、`dealer_*`・`asset_*`・`lev_*` は Traders in Financial Futures（TFF）報告のディーラー・アセットマネージャー・レバレッジドファンドの買い・売り。空は「言われていない」（TFF は 2006-06 から、Legacy は 1986 から【事実: 公開 API で確認】なので、古い行は TFF の列が空）。
  - 1枚あたりの通貨の量、建玉に対する割合、差し引き（買い−売り）は持たない（読む側で作る）。
  - `known` はその行を読んでよい最初の日（UTC）。
- 公表日の記録（`data_root/series/cot_released.csv`、2026-12-07。ユーザー決定: 公表日の記録を別ファイルで足す。きっかけはユーザーの指摘: 2025年9月30日分はQuantsDig上では10月7日から使えることになっていたが、実際の公表は11月19日で、43日ずれていた。公表日を照合できた行だけを使う）:
  - 行: `date,released,source`（見出し1行）。`date` は報告の基準日、`released` はその報告が公表された日（CFTC の時刻=米東部時間の日付）、`source` はその記録の場所（CFTC の Release Schedule や Press Release のURL。取り込みが初めて見た報告は `observed <見た日>`）。基準日1つに1行。行は足すだけ。
  - 効き方（`qrp_data::Cot::open`）: 報告は `released` の翌日（UTC）から読む。`cot.csv` の `known` が何日であってもこの日からで、同じ基準日・銘柄の2つ目以降の行は、その行の `known` が最初の行の `known` より後のとき（後から違って言われた行）だけ、その行の `known` と `released` の翌日の遅いほうから読む。最初の行と同じ `known` の行（同じ取り込みで続けて入れたもう一方の報告のファイル。Legacy の後に TFF を入れると TFF の列を足した2つ目の行ができる）は、最初の行と同じく `released` の翌日から読む（2026-12-07 に直した。探索側の報告: それまで TFF の列だけが基準日の7日後まで読めず、その間の日は TFF の列が欠けていた）。`--history` で入れた行はどれも `known` が基準日の7日後なので、過去分の言い直しが実際にいつ出たかは区別できず、公表の時から読める扱いになる。**記録に基準日が無い報告は読まない**（ファイルが無ければ、どの報告も読まない）。`cot.csv` の行は書き換えない。
  - 取り込み（保守コマンド `quantsdig import-cot-released <file.csv>`）: 上の形のファイルの、まだ記録に無い基準日を足す。同じ日で記録済みの基準日は数えるだけ。違う日で記録済みの基準日、`released` が基準日より前の行、`source` が空の行があれば、ファイルごと断る（直すときは人が `cot_released.csv` の行を直す）。
  - `import-cot`（`--history` なし）が足した報告のうち記録に無い基準日は、`observed <今日>` として今日を `released` に記録する（翌日から読む。これまでの「取り込んだ日の翌日」と同じ）。`--history` は記録を足さないので、過去分は記録が入るまで読まれない。
  - 取り消し方: 版を戻すと `cot_released.csv` は読まれず、`cot.csv` の `known` だけで読む元の動きに戻る（ファイルは残してよい）。
- 読み方（`qrp_data::Cot::reports`）: ある日（UTC）に読めるのは、`known` がその日以前の行。同じ `date`・`market` の行が2つ以上あれば、`known` が最も新しいもの。
- 行は足すだけで、消さず書き換えない。同じ `date`・`market` の値が後から違って言われたら、またはもう片方の報告の列で埋まったら、新しい `known` の行が足される（過去のある日に読めた値は変わらない）。
- 取り込み（保守コマンド `quantsdig import-cot <file> [--history]`。取得はしない。人が落としたファイルを読む）:
  - 読める形は、CFTC の年ごとのテキスト（Legacy 先物だけ `deacot<年>.zip` の中身、TFF 先物だけ `fut_fin_txt_<年>.zip` の中身）、公開サイト（publicreporting.cftc.gov）の CSV（Legacy 先物だけ・TFF 先物だけ）、上の形。列は見出しで探す（大文字小文字と、空白・括弧・ハイフン・下線の違いは見ない。`Noncommercial Positions-Long (All)`・`noncomm_positions_long_all`・`Lev_Money_Positions_Long_All`・`lev_money_positions_long`）。値はダブルクォートで囲まれていてもよい。報告の日は `Report_Date_as_YYYY-MM-DD`・`As of Date in Form YYYY-MM-DD` の列（`2024-01-09`）か、古い TFF のファイル（年ごとの 2010〜2012 と、まとめの `fin_fut_txt_2006_2016.zip`）の `Report_Date_as_MM_DD_YYYY` の列（月・日・年の順の `12/27/2016`。後ろに `12:00:00 AM` のような時刻が付いていてもよい）で読む。両方ある行は年が先の列を読む。
  - ほかの銘柄の行は読み飛ばして数える。値が負・数でない、同じ基準日と銘柄が2行（CFTC のファイルの場合。上の形では後の行を読む）、`FutOnly_or_Combined` の列があって `FutOnly` でない行、報告の日と銘柄コードの見出しが無い・建玉の列が1つも無いファイルは、ファイルごと断る。
  - 比べるのは渡されたファイルにある列だけ。ファイルに無い列は、前に言われた値のまま（Legacy と TFF を順に取り込むと、同じ基準日の行が1つにまとまる）。値が全部同じ行は足さない（同じファイルを流し直しても増えない）。
  - `known`: `--history` なしでは、新しい行は**取り込んだ日の翌日（UTC）**から。`--history`（過去分の最初の取り込み）では各行の**基準日の7日後**から。すでにある行を言い直す・埋める行は、前の行の `known` より前にはならない。上の形の `known` の列の日は、この日より後の時だけ通る（2026-12-15）。 この `known` は `cot.csv` に書く値で、読める日は上の公表日の記録が決める（`known` は、後から違って言われた行を読み始める日にだけ効く）。
  - 【事実】（CFTC の Release Schedule、確認）公表はふつう金曜 15:30 米東部時間で、中身はその週の火曜時点。連邦の祝日で1〜2日遅れる。基準日ごとの公表日を1本で出す公式の一覧は取得元に無く、遅れの告知（Historical Special Announcements、2008年以降）とプレスリリースで照合する。【事実】公表が何週も止まった時期（政府閉鎖など）は、7日後でも当時まだ出ていなかった値だった（2025-09-30 分の公表は 2025-11-19）。そのため読める日は `known` ではなく上の公表日の記録が決める（2026-12-07。known-limits R44）。`cot_released.csv` が読めない形のときは、建玉報告を読む式の問い合わせだけが `QQL_COT` で断られる（読まない問い合わせはファイルを開かない）。
  - 出力は件数と最後の基準日だけ（値は出さない）。
- 出典と条件（CFTC Web Policy、2026-12-07 確認）: 政府の情報で public domain。見せるときは出典「Source: CFTC Commitments of Traders」を書く。配布物には入れない（各自が取り込む）。
- 【未確認】実際のファイルでの取り込み（クラウドから CFTC に届かない）。見出しの綴りは調べ（一部の列）からで、買い・売りの残りの列は同じ並びと推測している。合わない列は「言われていない」になる（断らない）ので、最初の取り込みの後で列ごとの行数を見る。
- 読む口（2026-12-07）: 為替の式の field `base_cot_<列>`・`quote_cot_<列>`・`base_cot_prev_<列>`・`quote_cot_prev_<列>`・`base_cot_age`・`quote_cot_age`（[dsl.md](dsl.md) の `fx_bar` の field。`qrp_data::Cot::at` が、ある日までに `known` になった行のうち基準日が最も新しい報告を、`Cot::before` がその1つ前の基準日の報告を返す。米ドルは `DXY`）。この field を読まない式の結果には影響しない。結果の持ち回り（キャッシュ）の鍵にファイルの同一性を入れてあるので、取り込みで替わったら作り直す。known-limits R44。

### 4.22 暗号資産の1分足（crypto_bar_m1、2026-12-10）

- ユーザー決定（2026-12-10 21:53 JST、レバレッジ3銘柄を足す）。この節は**置き場と読み出し**だけを定める（4.13 の為替の1分足と同じ分け方）。取得（プロバイダーとの接続）、式の入力、試算、画面は別の段で足す。
- 行: 銘柄 `symbol` の、`open_time` に始まる1分の、約定値の4本値と出来高。`open_time` は 4.13 と同じ（UTCの瞬間、分の始まりちょうど）。取得元（GMOコインの過去の1分足）はその1分の BID・ASK を言わないので、持たない。`fx_bar_m1` に約定値を BID と ASK の両方として入れることはしない（スプレッドが0の足になり、試算が実際より良く出るため）。
- `symbol` は銘柄の番号で持つ（`qrp_data::CRYPTO_SYMBOLS` の位置。`BTC_JPY` が0、`ETH_JPY` が1、`XRP_JPY` が2。取引所のレバレッジ取引の銘柄で、名前は取得元の書き方）。一覧は追記専用で、番号を動かさず、使い回さない。知らない名前（現物の `BTC` も）は `CRYPTO_UNKNOWN_SYMBOL` で断る。為替の `FX_PAIRS` とは別の一覧で、番号を混ぜない。
- 値のない分は行を作らない（定期メンテナンス、取得元にない分）。前の値で埋めない。暗号資産は土日も開いているので、土日の分も行になる。
- 受入（`Ingest::add_crypto_bars`。1回の呼び出しは1つの銘柄の足の並び）: 次のどれかがあれば、その呼び出しの全部を `CRYPTO_INVALID_BAR` で断り、何も取り込まない。`open_time` が分の始まりでない、同じ `open_time` が2回ある、4本値のどれかが正の有限数でない、高値が安値より低い、始値か終値が高値と安値の間にない、出来高が0以上の有限数でない。出来高が0の足（約定のない分を取得元が足として言った場合）は、取得元の述べたとおりに保存し、数だけ返す（**既定**。実データで件数を見てから扱いを決める）。
- 再受領・セグメント（UTCの暦月ごと、中は銘柄・時刻の順）・書き換えにしない（`rewritten_from` に数えない）は 4.13 と同じ。
- 読み出し: `View::crypto_bars_m1(symbol, from, to)` が、`from <= open_time < to` の行を時刻順に、列をコピーせずに返す（`CryptoBarColumns`）。`View::crypto_bar_m1_coverage` は行数と最初・最後のUTCの日。`View::crypto_bars_as_quotes(symbol, frame, (from, to), day_start, spread_ratio)`（2026-12-13）は、その1分足から `frame` の足を為替の足と同じ形（`FxBars`）で作る。BID は 約定の値 ×（1 − `spread_ratio`÷2）、ASK は 約定の値 ×（1 + 同じ）で、足の区切りと作り方は 4.13 の上位足と同じ。`spread_ratio` が 0以上1未満でなければ足を返さない。保存はしない（読むたびに作る）。使うのは QQL（[qql.md 2.9](qql.md)）。
- 取り込みの道（2026-12-10）: プロバイダの宣言（`market.history` の `datasets`）から、1分足で `class` が `CRYPTO`、側が約定（`TRADE`）、出来高 `volume` を持つものを取り込む（[provider.md](provider.md#33-履歴で取れるものmarkethistory-の-datasets02)）。会社名・dataset名では決めない。操作と保存の条件は為替の1分足と同じ口（`POST /api/providers/{名前}/history`、127.0.0.1 だけ、人の確認つき）。取得元へつなぐプロバイダーのプロセスは別に作る。
- 保存形式の番号は変えない（平文9・暗号化10のまま。4.19 と同じ理由）。この relation を知らない前の build も、行の入った view を開け、公開のときにセグメントを次の view へそのまま引き継ぐ。`upgrade-data-plane` は要らない。
  - 取り消し方: 行を消す口は無い。読む式・試算が無い間はどの結果にも影響しない。物理的に無くすなら、取り込む前の控えへ戻す。
- 有料データの暗号化（4.14）の対象外（為替の1分足と同じ）。値を取る先は公開の API で、値を取るのにキーは要らない。プロバイダ gmo-coin は、0.3.x（2026-12-22〜）の間は、GMOコインの口座の API キーを入れた人だけが使える形だった（キーは口座の確かめにだけ使った）が、0.4.0（2026-12-28）でキーの確かめを外した。公式は Public API を認証不要としており（api.coin.z.com/docs の「認証」）、このプロバイダのコードに私的 API の道・認証の見出しは無い（試験が、受けた要求の全部に `/private/` が0件であることを確かめる）。宣言から `params` が消えるため、同梱版でも承認の引き継ぎは起きず、再承認が1回要る。
- 外に出さない（規約による運用の約束）: 取得元の約款が API の商業利用と再配信を禁じるため、この relation の値は為替の1分足と同じ扱いにする。LAN の端末・preview・公開物・配布物・リポジトリ・文書に出さない。検算用の書き出しにも入れない。テストと測定は合成の値だけで行う。
- 大きさの見込み【推測】: 1行は52バイト（番号4・時刻8・値40）。3銘柄を2021-04-15から貯めると約890万行で、平文で約460MB。実測は取り込みの段で行う。

### 4.23 プロバイダーが宣言したrelation（**既定**、2026-12-12）

決定（2026-12-12、Data Plane に足す形で進める）: プロバイダーが宣言したデータ（[provider.md](provider.md) 3.4）を、Data Planeのrelationとして持つ。置き場・読み手・公開・暗号化を別に作らず、今のrelationと同じ仕組みに乗せる。狙いは、式と問い合わせからの読みを今のrelationと同じ速さにすること、後で組み込みの取得元（J-Quants）も同じ宣言の形で書けるようにすること、日次の取り込みの回で一緒に公開できること。

実装の状態（2026-12-12）: Data Planeの側（`crates/qrp-data/src/declared.rs`。書き込み `Ingest::add_declared`、読み `View::declared`、暗号化）は**実装**。プロバイダーから取る口と `usable_from` を決める所（`crates/qrp-cli/src/provider_data.rs`。操作は `POST /api/providers/{名前}/data` と `qrp provider data`、provider.md 4.8）も**実装**。日次の取り込みの回・画面・式と問い合わせから読む口は未実装。

- **名前**: `<プロバイダー名>.<dataset の id>.v<schema_version>`。`.` を含む名前は宣言されたrelationで、組み込みのrelation（§3）の名前とは重ならない。
- **列**: `entity`（文字列。プロバイダーが書いたままの鍵）、`usable_from`、`period`（日付か時刻）、`period_end`、`published_at`、`fetched_at`、`batch`、宣言された `fields`（`decimal` は64ビットの浮動小数、`integer` は64ビットの整数、`string` は文字列、`boolean` は真偽。言われていない値は不明のまま持つ）。時刻はUTCのマイクロ秒。鍵を辞書の番号にせず文字列で持つのは、ファイルだけで中身が分かるようにするため（外の道具で読む時にも辞書が要らない）。
- **並べ方**: セグメントは `usable_from`（読まない行は `fetched_at`）のUTCの暦月ごとに1つ。中は（鍵、その時刻、`period`、`batch`）の順。1つの鍵の行はどの列でも連続した範囲で、セグメントを月の順にたどれば読めるようになった順に並ぶ。読み手は鍵の範囲を二分探索で見つけ、mmapした範囲を前から1回なぞる（§4.6・§4.10 の `fins` と同じ考え方）。取り込みは、行が入る月のセグメントだけを書き直す。
- **足すだけ**: 行は消さず書き換えない。同じ鍵・`period` の言い直しは新しい行。何も新しく言っていない行は足さず、足す行が無い取り込みは何も公開しない（§4.6）。
  - 「何も新しく言っていない」とは、その行が読めるようになる時刻の見え方（下の「時点の見え方」）が、もうその行と同じ値を言っていること。比べる相手は、その時刻までに読めるようになった行のうち最後のもの。後の時刻から読める行や、読まない行（`usable_from` の無い行）とは比べない（2026-12-19 に直した。それまでは「最後に受け取った行」と比べていたので、公表時刻の無い過去分〔読まない行〕と同じ値をふだんの取り込みが言い直すと足されず、その `period` はいつまでも読めなかった。先の時刻から読める行と同じ値の言い直しも落ち、その時刻までは前の値か値なしを見せた）。
  - 足さないのは、後から受け取る行がその2行の間に入り得ない時だけ: その行が自分の取得の時刻から読める時（ふだんの取り込みで後から受け取る行は、もっと後から読める）と、比べた相手と同じ時刻から読める時（同じ言い直しをもう一度受け取った）。取得と違う時刻から読める行（公表時刻を言う過去分、先の日付の公表）は、同じ値の言い直しでも足す。過去分は公表の順に届くとは限らず、取得元が A・B・A と言い直した履歴の後ろの A を落とすと、B を見せ続けるため。
  - 残る限界: ふだんの取り込みで落とした言い直し（自分の取得の時刻から読める行）の前に、後から過去分の読み直しが別の値の行を入れると、落とした言い直しは見えない（その `period` は、次に取得元が違う値を言うまで、入れた行の値を見せる）。過去分を読み直す操作は、公開済みの日を書き換える取り込みとして扱う（下）。
- **時点の見え方**（定義、2026-12-19 にここへまとめた）: 行は4つの時刻を別々に持つ。観測（`period`・`period_end`）、取得元の公表（`published_at`）、この機械の取得（`fetched_at`）、読んでよい最初の時（`usable_from`）。時刻 T の見え方は、`usable_from` が T 以前の行だけを見て、鍵と `period` ごとに、最後に読めるようになった1行（同じ時刻から読める行が2つあれば、後から受け取った方）。問い合わせの `as_of`（qql.md §2.13）と、後で足す式からの読みは、この見え方を読む。守ることは次のとおりで、test（`crates/qrp-qql/tests/series_pit.rs`、合成の値。言い直し・訂正・遅れた公表・先の日付の公表・過去分・読まない行を混ぜた取得の列を作り、全部の時刻で確かめる）が見る。
  - ふだんの取り込みの行は、取得より前のどの時刻の見え方にも現れない（公表時刻の申告が取得より古くても）。
  - 公表時刻の無い過去分は、どの時刻の見え方にも現れない。
  - 速報の後に訂正が来ても、訂正が読めるようになる前の時刻の見え方は速報の値のまま。ふだんの取り込みは、過去の時刻の見え方を変えない。
  - 1回ずつ取り込んでも、まとめて取り込んでも、どの時刻の見え方も同じ。足さなかった行は、どの時刻の見え方も変えない（上の「残る限界」の順を除く）。
- **読んでよい最初の時 `usable_from`** は、QRPが行ごとに決めて行と一緒に書く（後から変えない）。入れるのは**時刻そのもの**（UTCのマイクロ秒）で、区切り（翌日など）は入れない。

| 行の入り方 | `usable_from` |
| --- | --- |
| ふだんの取り込み | `published_at` と `fetched_at` の遅いほう（`published_at` が無ければ `fetched_at`） |
| 過去分の取り込みで、`published_at` がある行 | `published_at` |
| 過去分の取り込みで、`published_at` が無い行 | 読まない（行は持つ。下のどちらかで読めるようになる） |

  - 過去分は、そのdatasetの取り込みが一度最後（`complete`）まで届く前の行と、期間を言って読み直した行。ふだんの取り込みは、届いた後の続き（provider.md 4.8）。
  - 区切りは読む側が当てる。宣言の `publication.availability`（`next_day`=`usable_from` の翌日から、`instant`=その時刻から）を宣言の写しに持ち、式や問い合わせの評価が自分の市場の時計で「翌日」を決める（2026-12-12 の技術の選択。理由: 同じ行を、時計の違う市場の規則からも日中の規則からも読める。取り込みの側に時間帯の表を持たずに済む。区切りを焼き込むと後から直せない）。`availability` を変える宣言は、過去に読めた値が変わるので断る（`DECLARED_SCHEMA_CHANGED`。形の版を上げる）。
  - 公表時刻の無い過去分を読めるようにする道は2つ: 人が公表日の記録を足す（§4.21 の建玉報告と同じ）、または宣言の `publication.lag` を使うと人が選ぶ。後者で読める行には「公表時刻は見込み」の印を持ち、読んだ試算の条件に出す（事実の表示）。
  - 理由: 取得元の申告だけで読める日を決めると、実際の公表が遅れた時に先読みになる（§4.21 の教訓）。
  - ふだんの取り込みは、過去のある時点に読めた値を変えない。過去分の取り込みは過去の日に行を足す。今は宣言されたrelationを読む計算が無いので、公開済みの日を書き換えた公開（`rewritten_from`、§4.6）には数えない。式から読む口を足す時に、数えるようにする。
  - 進みが残らなかった時（2026-12-26）: 取り込みの進み（`cursor`・`period_through`・`caught_up`）は、行を公開した後に `state.json` へ書く。公開の後で進みが残らない（止まった、書けない）ことがある。進みが何も無いのに行がすでにある取り込みでは、公表の時刻のある新しい行を、ふだんの取り込みの行として読む（取り込んだ時刻と公表の遅い方から）。すでにある行は足し直さず、公表の時刻の無い行は過去分と同じく保留のまま。理由: 終わりまで届いた取り込みの後だったなら、過去分として読むと、この機械が持つ前の公表の時刻から読めてしまう（先読み）。そうでなかった時（過去分の最初の1回のやり直し）は、読める時刻が遅くなる側にだけ外れる。`cursor` か `period_through` が残っている時は、前の取り込みの続きで、過去分のまま。 当たる操作の例: プロバイダーの入れ直しなどで `state.json` だけが消え、行が残った時。その次の取り込みで、まだ持っていない本当の過去分（前より古い始まりの日など）の行が来ると、それも「取り込んだ時刻から」読めるので、過去の試算には出ない（遅く見える側。先読みにはならない）。直すには、その系列の行を消して取り直す（物理削除なので、個別の許可が要る）。
  - 同じ行を告げ直された時（2026-12-26）: 取り込みの1回で、ある銘柄・期間について公表の時刻のある行が先頭から順に、すでに保存された最後の文（公表の時刻と値・期間の終わり）と1つずつ同じなら、それらは足さない（`same` に数える）。ただし、足さないのは、その行の読める時刻に、すでに保存された同じ文が見えている時だけ。期間を指定した過去分（公表の時刻から読む）が、ふだんの取り込みで取った同じ行より早い時刻から読める時は、約束どおり足す。進みが残らず同じページを読み直した時に、行が重ならないため。比べるのは最後に告げられた文で、同じ公表の時刻に値だけ違う文（A、B、そしてA）が続いた時は、最後のAは新しい文として足す。公表の時刻の無い行は、これまでの規則（読める時刻が同じ行との比較）のまま。保存の形は変えない。直す前の版で重なった行は消さない。
- **外から見える約束**: 名前・鍵・4つの時刻・足すだけの決めと、別のプロバイダーの同名の系列・直読する外の読み手・有効なviewの約束は 4.28 にまとめた。
- **形式番号は変えない**: viewの目録はrelationを名前で持ち、知らない名前のrelationを古いビルドは読まずに次のviewへ引き継ぐ（§4.6 の今の作り）。**宣言の写し**（プロバイダー名、datasetのid、形の版、鍵の種類、期間の種類、fieldの名前・型・単位、`availability`、`sealed`）は `files/` のJSONファイル1つで、目録の `relations` に「relationの名前に `#declaration` を付けた名前」の要素として載せる。古いビルドは目録の知らない欄を落とすが、`relations` の要素は名前を知らなくても引き継ぎ、そのファイルも消さないため。写しを読めないビルド（後の版が足した型など）は、そのrelationを読まずに引き継ぐ。
- **暗号化**: 宣言の `storage.sealed` が真のrelationは、§4.14 と同じ形のファイルで書く。Data Planeの暗号化がオフなら取り込まない（`SEALING_OFF`）。暗号化をオフにする操作（`seal-data-plane off`）は、このrelationも平文に書き直し、オンに戻すと暗号化し直す。§4.14 の固定の一覧（J-Quantsの有料のrelation）の対象と動きは変えない。
- **宣言を変える時**: fieldを末尾に足すだけなら同じ版のまま受け、前からある行の新しいfieldは不明として全部の月を書き直す。型・単位・鍵の種類・期間の種類・`availability` の変更、fieldの並べ替えや削除は断る（`DECLARED_SCHEMA_CHANGED`。形の版を上げた別のrelationにする）。宣言や行が形に合わない時は、その呼び出しの何も入れない（`DECLARED_INVALID_DECLARATION`・`DECLARED_INVALID_ROW`）。
- **日次の取り込み**: 宣言の `schedule.daily` があり、人が画面でオンにしたdatasetは、日次取得（§1.1）の回で `data.read` を前回の `cursor` の続きから呼び、ほかのrelationと一緒に1回で公開する。1つのdatasetの失敗は理由つきで記録し、ほかの公開を止めない（そのrelationは前のviewのまま）。
  - 今の作り（2026-12-26、ユーザー許可: 自動の取り込みも可）: 「人が画面でオンにした」の印は home 直下の file `provider-data-follow`（`<プロバイダー> <dataset の id>` を1行ずつ。`at <時>` で毎日の取り込みを始める時刻〔JST、3〜23、書かなければ20〕）。Service が起動時に読み、書き方が違えば起動しない。file がなければ何も自動で取らず、配る版でも同じ（配る版で勝手に動かない）。1日1回、画面と同じ呼び出し（`POST /api/providers/<名>/data` の `fetch`）を `done` まで繰り返す。最初の取り込みを人が最後まで終えた（`caught_up`）datasetだけを取り、終えていない・規約の確認が済んでいない・宣言が合わない時は取らずに記録する（その日は繰り返さない）。提供元や接続の失敗は5・15・30分後、その後1時間おきに、翌朝3時（JST）まで繰り返す。起動し直すと、その日の分をもう一度取りに行くが、取り込み済みの行は足されない（上の「同じ行を告げ直された時」）。記録は `provider_data_follow` の1行（状態・回数・行数。値は載せない）。保存の形は変えない。
- **持ち回り**: 新しいメモリの持ち回りは作らない（mmapの読みと、§4.14 の上限つきの置き場だけ）。取り込みのメモリは1回に渡す行の数と書き直す月の行の数に比例するので、過去分は呼び手がページに分けて渡す（プロバイダーから取る口は1回分を10万行までで切る）。
- **数字**（2026-12-12、合成の値。4,400の鍵×250日=110万行、値3つ。クラウドのLinux、リリースビルド、`crates/qrp-data/examples/declared_bench.rs`）: 過去分（20日ずつのページ）の取り込み1.4秒、1日分（4,400行）の取り込みと公開52ms（暗号化57ms）、同じ1日分をもう一度（何も足さない）32ms（36ms）、全部の鍵の行を読む12ms（暗号化は最初の読みが20ms、次が13ms）、ピークRSS 113MB（暗号化183MB）、ファイル約80MB。
- **消すこと**: datasetを外すのは取り込みを止めることで、行は残る。行を消すのは物理削除で、人の操作に限る。
- 問い合わせから読む口は QQL の `series_catalog`・`series_rows`（[qql.md](qql.md) §2.13）。式から読む口（`import alt`、Strategy のスクリプトの市場全体・名指しの対象の数の項目。[dsl.md](dsl.md) §3「別置きの系列」。銘柄ごとの系列は `by jp_code`、保存する Feature・QQL の `inputs` は後の段）と、外へ書き出す口（Parquet）は、後の段で別に決める。
- 試験と計測は合成の値だけで行う。

### 4.24 別置きの系列の写しを、宣言されたrelationに持つ（**既定**、2026-12-12）

きっかけ: ユーザーの方針（2026-12-12、今ある外からの系列を §4.23 の仕組みに乗せる。速さを最も重く見る）。進め方の全体は案（段 M1）。この節は最初の段で、置き場の写しと、読む時の選び方だけを決める。式の名前、欄の名前、結果は変えない。

- **対象**: `series/policy_rate.csv`（§4.16）、`series/fx_ref_ecb.csv`（§4.20）、`series/cot.csv` と `series/cot_released.csv`（§4.21）。`series/fx_swap.csv`（§4.18）は対象にしない。
- **写しの名前と形**（ファイルの1行が、relationの1行）:

| ファイル | relation | 鍵（entity） | 日付（period） | 欄 |
|---|---|---|---|---|
| `policy_rate.csv` | `bis.policy_rate.v1` | 通貨 | 行の `date` | `percent` |
| `fx_ref_ecb.csv` | `ecb.fx_ref.v1` | `EUR` の1つ | 行の `date` | ファイルの通貨の列を、その順に小文字で（通貨が増えたら末尾に欄を足す） |
| `cot.csv` | `cftc.cot.v1` | 市場 | 報告の基準日 | §4.21 の列を、その順に |
| `cot_released.csv` | `cftc.cot_released.v1` | `reports` の1つ | 報告の基準日 | `released`（公表日、1970-01-01からの日数）、`source` |

- **読んでよい時**: 行の `known`（読んでよい最初の日、UTC）を、その日の最初の瞬間として `usable_from` に持つ。区切りは `instant`（その瞬間から読む）。意味はファイルと同じ。
- **ファイルが元**: 取り込み（`import-policy-rates` など）はファイルに書く。記録（`series/declared.json`）に系列が1つでも載っているdata root（`move-series` をして、その後 `--back` をしていない所）では、取り込みはファイルに書いた後に同じ足し方で写しにも足し、足した行数と、写しを読む系列の数を言う（2026-12-12）。写しに足せなかった時も取り込みは成功で、その旨を言い、viewはファイルを読む。写しは `quantsdig move-series` が作る: ファイルにあって写しに無い行を足し、1回で公開し、写しを読み戻して、メモリ上の形（ファイルから作った物と写しから作った物）が同じである事を確かめる。同じだった系列だけ、その時のファイルの長さと中身の SHA-256 を `series/declared.json` に記録する。写しに、ファイルに無い行があれば何も足さず、エラーにする。
- **viewがどちらを読むか**: ファイルの長さと中身の SHA-256 が記録と同じで、viewに写しのrelationがあれば写しから、そうでなければファイルから、メモリ上の形を作る（中身も比べるのは 2026-12-15 から。それまでは長さだけを比べていたので、人がファイルを同じ長さの別の中身に置き換えると、次の `move-series` まで写しの古い値を読んだ。取り込みは行を足すだけで長さが必ず伸びるので、取り込みでは起きなかった）。viewは系列を最初に読む時に1回、ファイルを読んで照合する。取り込みでファイルが伸びた後は、次の `move-series` までファイルを読む。COTは、報告と公表日の記録の両方が同じ時だけ写しを読む。式の評価が見るメモリ上の形は、どちらから作っても同じ。
- **戻す**: `quantsdig move-series --back` は記録を空にする。viewはファイルを読む。その後の取り込みは写しに触らず、次に人が `move-series` を動かすまでファイル読みのまま（取り込みで勝手に写し読みへ戻らない）。写しの行は消さない（残るが読まれない）。ファイルは `move-series` では変えない。
- **下見**: `quantsdig move-series --dry-run` は、系列ごとの行数と、足す行数だけを言う。値は出さない（どの形でも出さない）。
- **形式**: Data Plane の形式番号は変わらない（§4.23 のrelationが4つ増える）。`series/declared.json` は系列のファイル名から `{"length", "sha256"}` への対応で、無ければ全部ファイルを読む（2026-12-15 に `sha256` を足した、ユーザー決定。それまでは長さの数だけだった。長さだけの古い記録は「写しに足し続けるdata root」としては読むが、どのファイルも記録どおりとはみなさず、次の取り込みか `move-series` が記録を書き直すまでファイルを読む。この形を書いた後で前の版に戻すと、前の版は記録を読めず、記録が無いのと同じに全部ファイルを読み、取り込みは写しに足さない。もう一度 `move-series` を動かせば前の版の形で記録し直す）。古いビルドは写しを知らずに引き継ぎ、ファイルを読む。
- **暗号化**: 4つとも公開の系列で、暗号化しない。
- **数字**（2026-12-12、合成の値。参照レート7,000日×30通貨、報告1,040週×9市場、政策金利3,200行。クラウドのLinux、リリースビルド、`crates/qrp-data/examples/series_bench.rs`）: viewが最初に読む時間の中央値は、参照レートがファイル 9.1ms・写し 1.4ms、報告が 5.9ms・5.0ms、政策金利が 0.5ms・0.5ms。`move-series` は最初の1回が約0.3秒、足す行が無い時が約0.1秒。ピーク 約40MB。
- 取り込みが写しへ直に足す形、写しを式・問い合わせから汎用の口で読む形、取得元を入れ替えられる形は、後の段で別に決める。

### 4.25 銘柄ごとの売買単位（**既定**、2026-12-13）

決定（2026-12-13、ユーザーの提案: 売買単位を入れる）: 100株単位でない銘柄（ETF など）の売買単位を、銘柄ごとのデータとして Data Plane に持つ。銘柄を名指しする Strategy（[population.md](population.md) 規則0）が ETF を相手にする時に、数量と予算を実際の単位で数えるため。

- **置き場**: §4.23 の宣言されたrelation `jpx.lot_size.v1`（鍵は銘柄コード4文字、`period` はその単位が始まる日、field は `shares`〔1単位の株数、整数〕）。暗号化しない（人が書いた値で、取得元の有料データではない）。Data Plane の形式番号は変わらない。
- **入れる口**: `quantsdig import-lot-sizes <file.csv>`（保守。MCPのtoolにしない）。1行目は `code,from,shares`。`shares` は 1〜1,000,000 の整数で、空は「その日から既定（100株）に戻す」。1つのファイルは20,000行まで、同じ銘柄・日は1回だけ。読めない行があればその呼び出しは何も入れない（行番号を言う）。`--list` は持っている内容を同じ形で出す。**取得はしない**: 取引所・証券会社の一覧を見て人がファイルを書く（東証のサイトは売買単位を PDF でだけ載せており、サイトの利用条件が二次利用を認めていないので、自動で取りに行かない。2026-12-13 の調べ）。
- **画面の口**（2026-12-13。銘柄単位の csv を用意するのは厳しすぎる、というユーザーの指摘。単位が要るのは Strategy が名指しした、普通株でない数銘柄だけなので、その場で1つずつ入れられるようにする）:
  - `GET /api/lot-sizes` → `{"relation": "jpx.lot_size.v1", "usual": 100, "rows": [{"code", "from", "shares": 整数 | null}]}`（持っている行の全部、銘柄・日の順）。LAN の表に載せない。
  - `POST /api/lot-sizes` `{"rows": [{"code", "shares", "from"?}]}`（1〜64行）: `shares` の `null` は既定（100株）に戻す。`from` を省くと `1970-01-01`（最初から。人は今の単位を知っていて履歴を知らないので、どの期間の実行にも当たる日にする）。行の検査は CSV と同じ（同じ読み手を通す）で、合わなければ 400 `INVALID_LOT_SIZE`、1行でも合わなければ何も入れない。LAN の端末からは 403、MCP の tool にしない（単位は以後の全部の実行の数量を変えるので、人が押す）。合成データの間は 409 `DEMO_ACTIVE`。答えは `{"added", "same", "rows"}`（`rows` は入れた後に持っている全部）。
  - 試算（`POST /api/strategies/preview` の1回の実行）の `complete` の `echo` に、銘柄を名指しする Strategy の時だけ `named_units: [{"code", "shares", "source"}]`（名指しした銘柄ごとの、その実行が数えた単位。`source` は `person`〔表に行がある。既定に戻した行も〕、`bundled`〔人の行が無く、同梱の表に行がある〕、`usual`〔どちらにも無く100株〕）。名指しの無い Strategy の `echo` は変わらない。値を振る実行（`parameter_sets`）の `echo` にはまだ出さない。
- **足すだけ**: 行は消さず書き換えない。同じ銘柄・日を違う値で言い直すと新しい行になり、以後はその行を読む。同じ値は足さない。全部を既定に戻すには、各行を `shares` 空で言い直す。
- **同梱の表**（2026-12-13。ユーザー: 同梱でよい気がしてきた。手入れは要るが、このアプリの外で蓄積して手入れする流れを入れる）: 版は、100株でない銘柄の表 `reference/lot-sizes.csv`（リポジトリの根。欄は CSV の口と同じ `code,from,shares`）を持つ。`qrp-data` がビルドの時に読み込んで実行ファイルに入れ（`bundled_lot_sizes`）、Data Plane には書かない。理由: 版を入れ替えれば表も入れ替わる（前の版へ戻せば表も戻る）、利用者の保存データに配った値が混ざらない、配布物の置き場やインストールの手順が増えない。
  - **重なり**: 銘柄ごとに、人が入れた行（relation。その日までに始まる行が1つでもあれば、既定に戻した行でも）が同梱の表より強い。人の行が無い銘柄は、同梱の表のその日までに始まる一番新しい行を読む。どちらも無ければ100株（`lot_units_on`。出どころは `LotSource::{Person, Bundled}`）。
  - **表の手入れは QDS の外**: 値・出典・確かめた日を行ごとに持つ表を別の場所で手入れし、版を作る時に出来上がった値だけを `reference/lot-sizes.csv` に写す。載せてよいのは出典を1行ずつ確かめた値だけで、取引所の一覧の丸写し、証券会社の API の値、J-Quants の値は載せない（`reference/README.md`）。**いまの表は見出しだけで行が無い**（出どころを決めてから入れる）ので、この層を足しても結果は変わらない。行を足す・直す変更は、載った銘柄を名指しした試算の数量を変える（その PR に `release:result-change`）。
  - 画面の口: `GET /api/lot-sizes` の答えに `bundled: [{"code", "from", "shares"}]`（同梱の表の全部）、`named_units` と単位の `source` に `bundled`。
  - 読めない表（欄の形が違うなど）は何も持たないのと同じに読む。そうならないことを試験 `the_table_the_build_carries_reads` が確かめる。メモリは20,000行まで、読むのは1回。
- **読み方**: ある日の単位は、その日までに始まる行のうち一番新しい日の行（`lot_sizes_on`）。行の無い銘柄と、既定に戻した銘柄は100株。**行が1つも無い Data Plane は、足す前と同じ結果になる**（読む側は relation が無ければ何もしない）。
- **使う所**: Strategy の実行（試算・運用・練習・Paper・QQL `portfolio`。エンジンを作る所は1か所。[quantity-engine.md](quantity-engine.md) 2章。1単元の金額、BUYの数量、2段Exit、出来高の上限）と、母集団の規則8（予算。[population.md](population.md)）。**1回の実行では銘柄ごとに1つの単位**を使う: 実行の期間の最後の観測市場日に効いている単位を、期間の全部に当てる（既知の限界 [known-limits.md](known-limits.md) K33: 期間の途中で単位が変わった銘柄は、変わる前の日も新しい単位で数える。日ごとの切り替えは、保有中に単位が変わる時の端数の扱いを決めてから）。`qualify_day`（1日の資格）はその日の単位を使う。
- **まだ使わない所**（既知の限界）: QQL のうち Strategy の試算を通らない経路（`search` の `in_budget`、予算内の市場指数、`instruments` の数量を持つ直接の通し）は100株で数える。売買単位が1でない値で先読みになる事は無い（単位は式の入力ではない）が、過去のある日に読めた単位を記録しているわけではないので、単位の表を言い直すと過去の試算の数量も変わる。
- **メモリ**: 読む時に持つのは、行の数に比例する表（20,000行で数MB未満）と、単位が違う銘柄がある実行だけ銘柄数ぶんの単位（8バイト×銘柄数）。持ち回りは作らない。
- 試験は合成の値だけ（`crates/qrp-data/src/lot_size.rs`、`crates/qrp-strategy/tests/lot_sizes.rs`、`crates/qrp-cli/tests/cli.rs` の `import_lot_sizes_adds_the_units_of_a_file_and_lists_them`、画面の口は `crates/qrp-cli/src/lot_sizes.rs` と `api.rs` の `a_trading_unit_is_told_at_the_screen_and_not_by_a_lan_peer`）。

### 4.26 投資部門別売買状況（`jquants.investor_types.v1`、2026-12-13）

決定（2026-12-13、ユーザー決定）: J-Quants の投資部門別売買状況（週次。市場区分ごとに、海外投資家・個人・信託銀行などの売り・買いの金額）を取り込み、問い合わせから読めるようにする。きっかけは要望（海外投資家のフローの規則を試す）。

- **置き場**: §4.23 の宣言されたrelation `jquants.investor_types.v1`。鍵（`entity`）は市場区分（取得元の `Section` のまま。`TSEPrime`・`TSEStandard`・`TSEGrowth`・`TokyoNagoya` など）、`period`〜`period_end` は週の最初の日と最後の日（`StDate`・`EnDate`）、`published_at` は公表日（`PubDate`）の 16:30 JST（取得元は日だけを言う）。fieldは `qrp_data::INVESTOR_TYPES_FIELDS` の52個: 13部門（`proprietary` 自己、`brokerage` 委託、`total` 総計、`individuals` 個人、`foreigners` 海外投資家、`securities_cos` 証券会社、`investment_trusts` 投資信託、`business_cos` 事業法人、`other_cos` その他法人、`insurance_cos` 生保・損保、`banks` 都銀・地銀等、`trust_banks` 信託銀行、`other_financials` その他金融機関）それぞれの `_sell`・`_buy`・`_total`・`_balance`（取得元の `Sell`・`Buy`・`Tot`・`Bal`）。単位は取得元のまま千円（宣言の `unit` は `thousand_jpy`）。
- **形式番号は変わらない**（§4.23 の作り）。有料データなので暗号化の対象（宣言の `sealed` が真）。**Data Planeの暗号化がオフの間は取り込まない**（平文で持たないため、要求もしない）。
- **取込**: 日次の取り込みと、人が確認した期間の取り込み（J-Quants の task）の最初に、`equities/investor-types?from=<期間の最初>&to=<期間の最後>`（公表日で絞る）を1回要求する。relationがまだ無い間は `from` を省き、契約が出す全部の週を `to` まで1回で取る（過去分のための別の操作は無い）。400・403（契約が出さない。Free）は飛ばす。答えの形が合わない時は、その回の行を入れずに取り込みを続け、標準エラーに1行出す。
- **受け入れ**: `Section` は英数字、日付は `YYYY-MM-DD`、`StDate` ≦ `EnDate` ≦ `PubDate`。金額は有限の数・数の文字列・無し（差し引きは負でもよい）。合わない行が1つでもあれば、その答えの全部を入れない。
- **読んでよい最初の時**: 公表日が取り込みの日（JST）より前の行は公表の時刻、当日以降の行は公表の時刻と受け取った時刻の遅い方。区切りは「翌日から」（`availability: next_day`）。
- **訂正**: 同じ区分・週が別の公表日で出た行は別の行（§4.23「足すだけ」）。その日に読めた値は変わらない。2023-04-03 より前の訂正は取得元が訂正後だけを返す（known-limits R48）。
- **読む口**: QQL の `series_catalog`・`series_rows`（[qql.md](qql.md) §2.13。`relation` は `jquants.investor_types.v1`、`entity` は市場区分）。式（Strategy・分析指標）から読む口はまだ無い。
- **メモリ**: 全期間でも数千行（区分×週）で、取り込みは1回の答えの行に比例する。持ち回りは作らない。
- 試験は合成の値だけ（`crates/qrp-cli/src/worker.rs` の `the_weekly_trading_by_type_of_investor_is_fetched_whole_once_then_by_period`、`crates/qrp-data/src/jquants.rs` の `a_week_by_type_of_investor_is_read_in_the_order_of_its_fields`）。実物の答えは未確認。

### 4.27 適時開示の一覧（`jquants.disclosures.v1`、2026-12-22）

きっかけ: オーナーの要望（自社株買い・優待・分割などの開示を、日時・コード・表題・種類で扱いたい）と、「当時の見え方を後から再現できる形」。承認: 2026-12-22（おすすめどおり。人づてに受けた。実装・試験・PR まで。取得元の契約・本番の取り込み・本番の形式変更は含まない）。

- **置き場**: §4.23 の宣言されたrelation `jquants.disclosures.v1`（`qrp_data::disclosures_declaration()`）。**Data Plane の形式番号は変わらない**。有料のデータなので暗号化の対象（`sealed` が真。Data Planeの暗号化がオフの間は `SEALING_OFF` で取り込まない）。
- **鍵と期間**: 鍵（`entity`）は銘柄の id（`JP_7203` のような、Data Plane の銘柄 id）。`period`（時刻）は、**開示の分（JST。時刻が無い行は JST のその日の始まり）に、開示番号 `DiscNo` を1分のマイクロ秒数で割った余りを足した値**。1つの銘柄が同じ分に複数の開示を出す（決算短信と業績予想の修正など）ことがあり、同じ `period` の別の行は「言い直し」になって先の行が見えなくなるので、開示ごとに `period` を分け、同じ開示の内容違い（訂正）は同じ `period` に載せるための鍵である。**時刻ではない**（読む時刻は `published_at`）。並びは、公表の分の順。**同じ銘柄の別の開示番号が同じ `period` になる場合（同じ分で、番号の差が 60,000,000 の倍数）は、その答えの全部を断る**（`DISCLOSURE_KEY_COLLISION`。答えの中・すでに入っている行・同じ取り込みで前に足した行のどれとでも見る。黙って片方が隠れないため。同じ開示番号の言い直しは衝突に数えない）。番号が「日付＋連番」の形なら起きない見込みだが、取得元の実際の形は未確認（【推測】）。
- **欄**（`DISCLOSURES_FIELDS` の順）: `disc_no`（開示番号）、`rev_no`（改訂番号 1〜99。無ければ不明）、`status`（`new`・`revision`・`delete`）、`title`（表題）、`items`（公開項目コードを `,` でつないだ文字）、`docs`（添付の種類を `,` でつないだ文字）。全て取得元のとおり。種類（自社株買いなど）は `items` と `title` から読む（コード表は未確認）。
- **足すだけ**: 同じ開示番号の内容が変わって届く（訂正・削除。取得元は上書きし、訂正前を残さない）と**新しい行**を足し、前の行は残る。削除は `status` が `delete` の行。同じ内容をもう一度受け取っても足さない（§4.23）。
- **読んでよい最初の時 `usable_from`**（§4.23 の表のとおり）: ふだんの取り込み（`Intake::Daily`）は開示の日時（JST、秒は常に 00）と受け取った時刻の**遅い方**。時刻の無い行は受け取った時刻から（推定で埋めない）。過去分の取り込み（`Intake::History`）は開示の日時から、時刻の無い行は読まない（行は持つ）。区切りは `instant`（その時刻から。読み手が自分の市場の時計で当てる）。
- **取り込みの口**: `Ingest::add_disclosures(body, fetched_at, intake)`。答えの形は取得元の公式の項目名（`DiscNo`・`Code`・`DiscDate`・`DiscTime`・`Title`・`DiscStatus`・`RevNo`・`DiscItems`・`Docs`）を読み、合わない行が1つでもあればその答えの全部を入れない。**日次の取り込みの回・画面・実際の取得は組み込んでいない**（取得元の契約〔J-Quants のアドオン、または JPX の TDnet API〕が未決で、項目の実際の形〔特に `DiscItems`・`Docs`・時刻の書き方〕は未確認。オーナーの判断の後に、接続・環境の担当と決める）。
- **読む口**: QQL の `series_catalog`・`series_rows`（qql.md 2.13。`relation` は `jquants.disclosures.v1`、`entity` は銘柄の id、`as_of` で当時の見え方）。式（DigScript）から読む口はまだ無い（`import alt` 段2）。
- **fins との違い**: `fins`（§4.10）は開示の時刻で効き、後から届いた開示は「公開済みの日の書き直し」になる。この一覧は取得した時刻も見る（遅い方）ので、当時の判断を後から同じに再生できる（`crates/qrp-qql/tests/disclosures.rs`）。同じ開示について、fins と一覧の見え方がずれる日がある（遅れて届いた日は、fins は開示の日から、一覧は届いた時から）。ずれは known-limits R64。
- **メモリ**: 取り込みは1回の答えの行に比例（持ち回りは作らない）。
- 試験は合成の値だけ（`crates/qrp-data/src/jquants.rs` の `a_list_of_timely_disclosures_is_read_row_by_row`、`crates/qrp-qql/tests/disclosures.rs`）。

### 4.28 外から見える約束（最初の版で固定する物、**既定**、2026-12-29）

決定（2026-12-29、「今後の形」の1枚を出し、ユーザーの返事で進めた）: 後から変えると、外の道具・外の作者・公開した履歴に残る物だけを、最初の版で固定する。残りは後から足せる形にし、**全部の実装を公開の条件にしない**。この節は約束と、対応していない時の動きだけを定める（実装の状態は各行に書く）。

- **固定する物**: relation の名前（`<プロバイダー名>.<dataset の id>.v<schema_version>`）、鍵はプロバイダーが書いたままの文字列、4つの時刻（観測・公表・取得・読んでよい最初の時）、行は足すだけで消さず書き換えない（4.23）。意味・型・単位を変える時は `schema_version` を上げて別の relation にし、前の行は残す。足すだけ（`extends`）は同じ版のまま。外の道具は辞書なしでファイルだけを読めることを前提にしてよい。
- **同じ銘柄・時間足を別のプロバイダーが出す時**: 系列の同一性は（プロバイダー、キー）とする。**今の動き**（実装）: 組み込みの足（`fx_bar_m1`・`crypto_bar_m1`）には取得元の印が無く、同じキーなら同じ値は何も記録せず、違う値は置き換えて変更ログに旧・新を残す（4.13。後から来た値が勝ち、系列を選ぶ手段は無い）。**約束**（未実装）: 別のプロバイダーが出す同名のペア・銘柄は、別の系列として分けて持ち、混ぜない。どの系列を使うかを選ぶ層は別に決める。
- **直読する外の読み手**: viewを開くには `qrp-data` を通すか、同じロック（`readers/<view番号>.lock` の共有ロック。4.6）を取る。ロックはアドバイザリなので、ロックを取らずにファイルを直接開く道具が読んでいる間の古い世代は、掃除で消えることがあり、守らない。Windows の実機でのロックの動きは**未確認**。
- **直読の版**: manifest の `format` は内部の保存の版で、外の読み手との約束の版ではない（3章）。公開した直読の契約（配置・単位・欠損・世代の固定）が無い間は、別の版番号を持たない。その契約を文書にして公開する日に、直読の版を `format` とは別に数え始める。
- **有効なview**: `CURRENT` が指すviewだけが有効（4.6）。公開の途中で止まった新しいviewは捨て、途中からは再開せず最初からやり直す（一部だけ公開した混ざった世代を残さない）。古いビルドは新しい形式のviewを開く所で断るので、書く前に止まる。知らない名前のrelationは古いビルドが名前のまま引き継ぎ、失わない（4.23）。
- **今は決めない物**（後から足せる）: 更新の前の確認・控え・別の場所で変換して切り替える流れ（実装は保存形式の変更なので、日ごとにユーザーの許可を取る。`upgrade-data-plane` の今の動きは変えない）、プロバイダーの撤去と再導入の操作、適合検査の項目の追加。

### 4.29 データの持ち主の表（**既定**、2026-12-29）

「どのデータを誰が持ち、どう変えるか」を1か所に置く。新しいデータを足す時は、この表に行を足す。

| データ | 持ち主（書く・変換する） | 版の持ち方 | 変える時 |
| --- | --- | --- | --- |
| J-Quants など組み込みのrelation（3章の表） | 本体 | manifest の `format`（暗号化したviewは+1） | 列を足すたびに形式を上げ、`upgrade-data-plane` が本体の持つ段で上げる（runtime.md §1） |
| `fx_bar_m1`・`crypto_bar_m1` | 本体（取り込みの道は宣言の `market.history`） | `format`。通貨ペアの番号の表は追記専用 | 番号を動かさず使い回さない（4.13） |
| プロバイダーが宣言したrelation（4.23） | 本体が書く（形はプロバイダーが宣言） | 名前の `v<schema_version>` と宣言の写し | 足すだけ=同じ版、意味・型・単位=別のrelation。縮める・並べ替えは断る（`DECLARED_SCHEMA_CHANGED`） |
| プロバイダーが自分でためる物（例: 取得元の原本の置き場） | プロバイダーだけ | 規格に決まりは無い。宣言が無い接続は「管理の対象が不明」とし、ためていないと決めつけない。任意の `state` の宣言は名前だけ予約（provider.md 0.1） | プロバイダーだけが変換する。本体は中身を読まない |
| プロバイダーの承認・cursor・`caught_up`（`providers/<名前>/state.json`） | 本体 | なし（置き場の中のファイル） | 撤去の操作は無く、置き場ごと消すと消える。relation の行は残る（4.23） |
| Data Plane の外の系列（`series/*.csv`、4.16・4.18・4.20・4.21） | 本体 | ファイルの列 | 4.16 以降の各節のとおり |
| 派生store（4.8） | 本体 | 作り直せる写し | 捨てて作り直す |

## 5. 完了条件

- 画面から資格情報の保存 → 接続確認 → 取得の計画 → 確認 → 完了 → 取得済みデータの表示までを、配備した状態で完走できる。
- 日次取得を有効にすると、無人で取得済み日の翌日から最新日までが追加される。失敗した日は次回に再試行される。
- 取込の規則（全NULL行、AdjFactor NULL、同じ値・異なる値の再受領）をtestで確かめる（[verification.md](verification.md)）。
