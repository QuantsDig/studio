# QRP Current Spec

ここを現行仕様の正本とする。仕様は**画面と利用者の操作**から書き起こす。各ファイルは「画面と操作 → 入力 → 出力 → 規則 → 完了条件」の順に書く。

## ラベル

| ラベル | 意味 |
| --- | --- |
| （無印） | 決まった振る舞い（ユーザー決定を含む）。守る |
| **既定** | ユーザーが判断をClaudeに一任した（2026-10-20）ため、Claudeが選んだ値。実装根拠にしてよい。ユーザーが変えたら従う |
| **未決** | 決まっていない。決まるまで実装しない、または仮の値を置かない |

## 対象範囲（v1）

流れ: **日次取得 → Data Plane → 母集団判定 → Feature評価 → Strategy Preview → Paper Trading**（＋画面API、CLI / MCP）。

| 画面 / 入口 | 主な操作 | 正本 | 実装状態 |
| --- | --- | --- | --- |
| データ設定 | 資格情報、取得の計画・確定・進捗、日次取得、取得範囲、Settings、ドル円（日本銀行） | [data.md](data.md) | 一部実装（受領済み応答の検証・正規化、Data Planeの保存・公開・読み取り〔銘柄別のrelationは暦月ごとのセグメント、`qrp relayout-data-plane` で並べ直し〕、派生store〔前置状態のArtifact。日次取得の後のバッチと `qrp build-derived-store` が書き、Previewが読んで評価を再開する〕、`adj_*` の計算、取得（HTTP）、画面（`frontend/`）とHTTP API〔資格情報、接続確認、計画・Confirm・進捗・中断・再開、日次取得、取得済みデータの表示、Settings、ドル円（日本銀行）〕。取得対象のcode一覧は未決） |
| 分析指標 | 一覧・版・非表示、式の編集支援、保存、Preview、選択日の詳細 | [feature.md](feature.md) | 一部実装（`crates/qrp-feature`: 定義の保存・一覧・非表示、解析と関数Help、Preview・選択日の詳細。HTTP API `/api/features*` と画面（`/features`）） |
| （共通）画面のデザイン | 色・文字・余白・部品・アイコン・スプラッシュ・文言 | [ui-design.md](ui-design.md) | 一部実装（2026-11-27: `frontend/src/styles.css` のトークン・ヘッダー・ボタン・ホームの入口、`desktop/ui/index.html`、アイコン。ページのCSSの直書きの色は移行中） |
| （共通）DigScript | 文法、型、関数、欠損理由 | [dsl.md](dsl.md) | 一部実装（`crates/qrp-dsl`: 構文解析・型と単位の検査・診断、正規形とdigest、32関数の評価器と欠損理由。解析API・関数Helpは `crates/qrp-feature`（Feature用）。式editorは分析指標とStrategyの画面で共通） |
| （共通）時間の扱い | 取引日・判断日・約定日の数え方、暦日を使う値、複数市場の予定 | [time.md](time.md) | 方針の記載（実装は各仕様。複数市場・先の取引日は予定） |
| （共通）母集団判定 | 観測日S・判断時刻Dごとの適格／理由 | [population.md](population.md) | 一部実装（観測日Sの候補資格と理由・事実。判断時刻Dの注文資格は未実装） |
| Strategy | 一覧、編集支援、保存、数量Preview、詳細、銘柄 | [strategy.md](strategy.md) | 一部実装（`crates/qrp-strategy`: 定義の検査〔共有宣言、roleの型、Entryの0..1証明、閾値〕と数量Preview〔roleの評価、日ごとの数量計算と途中経過、一時領域への書き出しと読み出し、要約・注文・約定・資産曲線・保有・途切れた保有・寄与〕。保存・一覧、判断の詳細表と銘柄表示、NDJSON streamのAPIと画面。詳細は [strategy.md](strategy.md#7-実装状態)） |
| QQL（下の層の検索） | 日付×銘柄の検索（let・where・measure・group_by・agg）、先読みの拒否、履歴 | [qql.md](qql.md) | 一部実装（2026-10-25、`crates/qrp-qql`: `search` の検査と実行、`POST /api/qql/run`、MCP `qql_run`、履歴の追記、比べる相手の累積指数〔派生store、日次の追記〕と `mkt_return` などのmeasure。出口のリターン `exit_return`、同じ日の無作為 `sample_matched`、1回の評価で複数の表 `tables`、上の層のテンプレート `feature`・`condition`。上の層の `portfolio` の初版〔窓×初期資金の分布と分かれ目、2026-10-25〕。`portfolio` の grid・seeds・split、`rerun`・`compare`。結果の画面 `frontend/src/QqlResult.tsx`（`/qql/<id>`）あり。その後の拡張〔`instruments`・`variants`・`top_k`・`grade` など〕は本文 qql.md が正） |
| Paper Trading | 一覧、作成、詳細（翌営業日の注文・保有・資産曲線・日ごとの記録）、停止 | [trading.md](trading.md) | 一部実装（2026-10-24、`crates/qrp-strategy/src/trading.rs`・`crates/qrp-cli/src/tradings.rs`・以前の画面 Tradings.tsx〔2026-11-12に画面は `frontend/src/Operations.tsx`（`/operations`）へ置き換え、旧画面は撤去。この行のAPI・保存の記述は運用APIの実装で書き換える〕: 保存版の作成、作成時と日次取得の後のバッチの前進〔全期間の流し直し〕、追記だけの記録と食い違いの表示、翌営業日の注文の推定、停止。前日の状態からの再開・MCPのtoolは未実装） |
| 運用（Operations） | 仮想口座の運用の作成・一覧・詳細・設定・停止・削除、日次の前進、停止と縮退の通知 | [operations.md](operations.md) | 一部実装（2026-11-13、`crates/qrp-strategy/src/operation.rs`・`notice.rs`・`crates/qrp-cli/src/operations.rs`: 仮想口座だけ。実口座・台帳・別帳簿・予算の変更は未実装。Paper Tradingの後継で、Paperは本番入替①で外す） |
| Provider Spec（口座・相場のプロバイダの規格） | 版（0.x）、stdioの1行1JSON、能力宣言 `spec`、口座の読み取り・注文・約定、通知、規約の宣言、適合検査 | [provider.md](provider.md) | 0.1 Draft（2026-11-19。文書と第三者向けの見本 `examples/provider-mock/` のみ。QRP側のクライアントは未実装） |
| Provider Spec, English edition (2026-12-27) | The parts you need to add a new data source and run the conformance check: versions, `spec`, history, series, failures, terms, placement, the conformance check. The rest says "not yet translated" | [provider.en.md](provider.en.md) | English edition of provider.md (the Japanese is the original; `node scripts/i18n-sync.mjs check` finds an English text older than its original) |
| Live（土台） | 口座登録、買付余力、注文、約定の取り込み | [live.md](live.md) | 段階1（2026-11-01、`crates/qrp-strategy/src/live.rs`: Broker trait、買える金額の上限、口座と注文記録の保存。`crates/qrp-cli/src/accounts.rs`・`frontend/src/Accounts.tsx`: 口座登録とmoomooの読み取り専用の確認〔実口座は未接続〕。発注・約定の取り込みは未実装） |
| （共通）数量エンジン | 約定・資金・分割・評価・要約指標、注文の形 | [quantity-engine.md](quantity-engine.md) | 一部実装（`crates/qrp-engine`: 注文と状態、NEXT_BAR_OPENの約定、現金・費用・単元、分割・併合、途切れた保有、資産評価。Live brokerの注文の形は未決） |
| CLI / MCP、Queue、data root | install / update / start / stop / status / doctor / rollback | [runtime.md](runtime.md) | 一部実装（`crates/qrp-cli`: 7操作のCLI、配布物〔binary・`BUILD_ID`・画面のbuild〕の配置と1世代のrollback、Serviceの起動・停止と `flock` による生存判定、HTTP API〔`/api/health`、データ設定の `/api/setup/*`、分析指標の `/api/features*`、Strategyの `/api/strategies*`〕と画面の配信、MCP（`qrp mcp`、stdio。7操作と、Strategy Previewによるparameter探索のtool4つと、Strategyの版を保存する `strategy_save`）、QueueとWorker、日次取得の起動） |
| Practice（人が買い判断に介入する練習） | 候補の「買う／見送る」、しばらく入らない、影の保有、全自動との比較 | [practice.md](practice.md) | 段階1a・1b（2026-11-03、エンジンのゲートと `HUMAN_*` の結果コード、`qrp_strategy::practice`、`practices/` の保存と `/api/practices*`）。画面 `frontend/src/Practices.tsx`（`/practices`）あり。全自動との比較の範囲は practice.md が正） |
| （共通）シグナル・注文案・結果の3段 | シグナル（Entry・Exit）と、注文案・約定・資金・台帳を別の段にする。約定後の状態は約定の台帳から作る。約定しなかった結果も台帳に残す | [signal-order-fill.md](signal-order-fill.md) | 文書のみ（2026-11-11。段階Aの仕様。実装は未着手で、段階B以降と保存形式の追加はユーザーの確認待ち） |
| （共通）外部照合 | 構造だけの照合（Entry点灯の集合・全部買いの取引一覧）の定義、RunSpec、手で出した答えの例3本 | [cross-check.md](cross-check.md) | 文書と例のみ（2026-11-10。出力の口・RunSpecを返す口・書き出しは未実装） |
| （共通）既知の近似と規約 | 結果が現実とずれる点（近似）と、決めざるを得ない取り決め（規約）の一覧。読み取りのみ | [known-limits.md](known-limits.md) | 文書が正本で、`GET /api/rules`（runtime.md）が返し、画面「前提とルール」（`/rules`、メインナビ右端）が読む（2026-11-10）。画面は一覧・種別／状態／対象の絞り込み・並び（IDの順／測った日が新しい順）・行を開いて偏りの向き／測定／出典／参照している警告を見る・`/rules#K1` で行を開く。文は作り替えず、【事実】【推測】【未確認】だけを札にし、出典のパスはリンクにしない。警告の文末へ「（前提とルール K3・R13）」を付ける `RuleLink` は、警告名から行を逆引きし、`（予定）` の名前と、どの行にもない名前には何も出さない（置き場は試算結果・QQL・Paperの順に追加予定） |
| 完了条件 | 計算結果のtest、資源上限、toolchain gate | [verification.md](verification.md) | 一部実装（toolchain gate〔手元で実行、GitHubはWindowsだけ〕、peak RSS計測とData Plane読み取り・Strategy Preview〔DigScript評価を含む〕・Feature Previewのgate。保存容量gateは未実装） |

ホーム画面（`/`）はStrategy一覧と分析指標一覧への入口だけを持つ。データ設定が済むまでは、データ設定への案内も出す（[runtime.md](runtime.md#11-配布物と配置) の既定、ペルソナ13周目）。

## 対象外（v1）

ユーザー決定により、次はv1で作らない。

- Trial、口座（Paper trading本体は2026-10-24に対象へ入れた。[trading.md](trading.md)）。Backtest・Paper・Liveは同じエンジンで、違いは開始日と実発注の有無だけとする（[注文の形](quantity-engine.md#6-注文の形未決)）。
- 保持・削除台帳、Migration Inventory、Raw再構築、研究入力、Selection（`top_n`等）。
- 取得元データの改訂・公表遅延の扱い。日足のLakeは日ごとの追記だけで、過去を書き換えない。基本は読み取り専用である。例外として、再受領で値が違えば止めずに置き換え、変更ログに残す（[data.md](data.md)）。
- 日足以外の足種、J-Quants日足と日本銀行 FXERD04（ドル円）以外の取得元。

## 守る境界

外から観測できるものだけを契約とする。内部のデータ構造・保存形式・計算順・DB schema・digestは自由に設計する。ただし資源上限と設計の原則（[verification.md](verification.md)）には従う。

| 境界 | 守るもの |
| --- | --- |
| 画面 | 各Specの「画面と操作」「出力」に書いた表示と操作。HTTP APIのpathと形は画面と同時に変えてよい（**既定**: APIの形は [runtime.md](runtime.md#12-http-api既定)） |
| 取得元の入力 | J-Quants V2 `equities/master`、`equities/bars/daily`、`markets/calendar` の応答JSON。日本銀行 時系列統計データ `getDataCode`（FM08 FXERD04） |
| 計算結果 | Feature Previewの値と欠損理由、母集団判定の結果と理由、Strategy Previewの約定・現金・資産曲線・保有・要約指標 |
| 保存する定義 | Feature・Strategyの式（source）・parameter宣言・名前・説明 |
| 運用 | CLI / MCPの操作と成功条件 |

## 画面の実装

画面はTypeScript / Reactで `frontend/` に置く。

作り方（**既定**、ユーザー一任 2026-10-20）:

- `frontend/` には、実装した画面とapp shell（header・ナビゲーション・ホーム）に要るものだけを置く。まだない画面はナビゲーションにもホームのリンクにも出さず、その画面を作る変更で加える。
- 構成はVite、React、TypeScript、vitest＋Testing Library、jsdom。lintは `tsc --noEmit`（`npm run lint`）、testは `npm test`。依存は `package-lock.json` で固定し、`npm ci` で入れる。
- 画面のbuild（`npm run build` の `frontend/dist/`）は配布物の `web/` に入れ、Serviceが同じportで配信する（[runtime.md](runtime.md#11-配布物と配置)）。binaryには埋め込まない（`cargo build` / `cargo nextest run` にnodeを要しないため）。
- 開発時は `npm run dev`（127.0.0.1:5173）が `/api` を `qrp start` したService（127.0.0.1:8000）へ転送する。

## 手入れ

ユーザー依頼 2026-12-09（取説のように、仕様書・設計ドキュメントのメンテナンスもサイクルに入れる。まずは最新化から）。

- 変更のたび: 約束・**既定**・上限・名前を変えるPRは、該当する節を同じPRで直す（`AGENTS.md` 8章）。中の作り（層・プロセス・保存の場所・最短経路）を変えるPRは [docs/architecture/](../architecture/README.md) の章も直す。
- 毎回の検査: この文書群・docs/architecture/・`AGENTS.md` がバッククォートで書く道、リンクの先、crate名から書いた名前は、実在するかを試験（`crates/qrp-cli/tests/architecture_docs.rs`）が確かめる。エラーコードなどの名前だけの語は確かめない（以前の名前を経緯として書く所があるため）。
- 週1回の点検: 前の点検の後にmainへ入ったPRのうち、PR説明の「仕様・設計」が「変更なし」の物を見て、Specの節と食い違う変更が無いかを確かめる。食い違いは、文が古いならその場で直し、実装が約束と違うなら一覧にしてユーザーへ見せる（どちらを正とするかは目的の判断のため）。1ファイルずつの通しの突き合わせは、下の表の順に回す。

| ファイル | 通しで突き合わせた日 |
| --- | --- |
| [time.md](time.md) | 2026-12-14 |
