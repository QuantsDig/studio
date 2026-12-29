# 1. 層(crate と依存の向き)

2026-12-07。2026-12-25 に、2026-12-07 以後の変更(9つ目の crate `qrp-synth-fx`、`qrp-cli` のファイル)を追った。行数の列は外した(数はすぐ古くなり、約束ではない。大きさは `crates/*/src` を数えて見る)。

## 1.1 依存の向き

```mermaid
flowchart BT
  data["qrp-data<br/>保存と読み取り"]
  dsl["qrp-dsl<br/>式"]
  engine["qrp-engine<br/>数量エンジン"]
  feature["qrp-feature<br/>分析指標"]
  strategy["qrp-strategy<br/>Strategy・運用"]
  qql["qrp-qql<br/>検索・試算"]
  provider["qrp-provider<br/>プロバイダーのクライアント"]
  synth["qrp-synth-fx<br/>合成の為替を流すプロバイダー"]
  cli["qrp-cli<br/>Service・CLI・MCP"]
  dsl --> data
  engine --> data
  feature --> data
  feature --> dsl
  strategy --> data
  strategy --> dsl
  strategy --> engine
  strategy --> feature
  qql --> data
  qql --> dsl
  qql --> engine
  qql --> strategy
  cli --> data
  cli --> dsl
  cli --> engine
  cli --> feature
  cli --> strategy
  cli --> qql
  synth --> provider
  cli --> provider
  cli --> synth
```

**事実**(各 crate の `Cargo.toml`、`cargo metadata` の `[dependencies]`): 矢印は「使う」向き。`qrp-data` と `qrp-provider` はほかの crate を使わない。`qrp-synth-fx` は `qrp-provider` だけを使う。`qrp-cli` だけが全部を使う。逆向きの依存は無い。ルートの `Cargo.toml` の `members` は9つで、この図の9つと同じ(試験 `crates/qrp-cli/tests/architecture_docs.rs` が見ている)。

## 1.2 各層の責任と、知らない事

| crate | 責任 | 知らない事 |
| --- | --- | --- |
| `crates/qrp-data` | 取得元の応答の検証と正規化、Data Plane の保存・公開(view)・読み取り、暦、別置きの系列(政策金利・スワップ・ECB の参照レート・CFTC の建玉報告)、為替の足の保存、1プロセスの中の計算の順番(`crates/qrp-data/src/schedule.rs` の `Scheduler`。読み取りの長い処理が安全点で譲るために、いちばん下の層にある) | 式、Strategy、HTTP、プロバイダー |
| `crates/qrp-dsl` | 式の言語 DigScript（2026-12-07 に名付けた。crate の名前は前の呼び名 DSL のまま）の構文解析、型と単位の検査、正規形と digest、評価器、欠損理由、派生 store、母集団判定 | Strategy の役割、注文、保存された定義の置き場 |
| `crates/qrp-engine` | 日ごとの判断から注文・約定・現金・保有・評価を作る数量エンジン(1取引日ずつ `open`・`close`・`decide`・`valuate`) | 式の中身(判断は外から渡される)、ファイル |
| `crates/qrp-feature` | 分析指標の定義の保存、編集支援(解析と Help)、Preview。評価は `qrp-dsl` のものを使い、2つ目の評価器を持たない | Strategy、注文 |
| `crates/qrp-strategy` | Strategy の定義と検査、数量 Preview(役割を評価して数量エンジンを1日ずつ動かす)、Paper・運用・Practice、台帳、スクリプト、口座と注文記録の型 | HTTP、プロバイダーとの通信 |
| `crates/qrp-qql` | QQL(判断日×銘柄の検索・集計)、比べる基準、為替の試算と最適化、チャート、結果の集計、問い合わせの履歴 | HTTP、プロバイダー、注文を出す事 |
| `crates/qrp-provider` | Provider Spec のクライアント: 接続、握手、要求と応答の対応づけ、通知の欠けの検出。会社名で分岐しない | どの会社か、注文の意味、再接続の方針(上の層が `Session` を作り直す) |
| `crates/qrp-synth-fx` | 撮影・動作確認・性能測定のための、合成の為替レートを流す Provider Spec 0.2 のプロバイダー(外へ通信しない。値は時刻の関数で、同じ設定なら同じ時刻に同じ値)。隠しコマンド `quantsdig __provider synth-fx` と `examples/provider-synth-fx` の実行ファイルが呼ぶ | 実在の相場、口座、取得元の契約。注文は持たない(`--perf`・`--venue` のにせの取引先を除く) |
| `crates/qrp-cli` | 実行ファイル: CLI の操作、Service(HTTP API・画面の配信・Queue と Worker・日次の計算)、MCP サーバー、為替の受信・足・判断・注文、プロバイダーの束ね、通知 | 計算の中身(下の層を呼ぶ) |

出どころ: 各 crate の `src/lib.rs`(`crates/qrp-cli` は `crates/qrp-cli/src/main.rs`)の先頭の説明。

**ブラウザ向けのビルド**(**事実**、2026-12-18、`docs/spec/verification.md` 1章): 式の評価(`qrp-dsl` とそれが使う `qrp-data`)は `wasm32-unknown-unknown` でもビルドできる(チャートの線をブラウザで引くため)。ブラウザにはファイルが無いので、`qrp-data` のファイルを読む・書く・写す所(`crates/qrp-data/src/fsys.rs`)と暗号化(`crates/qrp-data/src/sealed_none.rs`。`sealed.rs` と同じ名前を持ち、鍵なし・「使えない」を返す)は、そこでは動かない。`memmap2`・`ring` は wasm32 では依存に入らない(`crates/qrp-data/Cargo.toml`)。ほかの target の動きは変わらない。

## 1.3 この分け方の理由

- **評価器は1つ**(**事実**: `crates/qrp-feature/src/lib.rs` の説明「adds no second evaluator」)。分析指標の Preview、Strategy の役割、QQL の列は同じ `qrp-dsl` の評価器を通る。同じ式が入口によって違う値にならないようにするため(`AGENTS.md` 4節「Canonical は一つにする」)。
- **数量エンジンは式を知らない**(**事実**: `crates/qrp-engine/src/lib.rs` の説明)。判断を外から受け取り、起きた事実を呼び手に返すだけにして、Preview・Paper・運用が同じ道を通れるようにしている([quantity-engine.md](../spec/quantity-engine.md))。
- **プロバイダーのクライアントは会社を知らない**(**事実**: `crates/qrp-provider/src/lib.rs` の説明)。会社ごとの違いはプロバイダーの側(別プロセス)と、能力の宣言に置く([provider.md](../spec/provider.md))。
- **`qrp-cli` が大きい理由**(**推測**): 為替のリアルタイムの道(受信・足・判断・注文・台帳)が、Service の中の時計・スレッド・ファイルと強く結び付いていて、下の層に分けていないため。為替に関わるファイルだけで `crates/qrp-cli/src/fx_live.rs`・`crates/qrp-cli/src/fx_watch.rs`・`crates/qrp-cli/src/fx_orders.rs`・`crates/qrp-cli/src/fx_auto.rs`・`crates/qrp-cli/src/fx_follow.rs`・`crates/qrp-cli/src/fx_view.rs`・`crates/qrp-cli/src/fx_ticks.rs`・`crates/qrp-cli/src/fx_book.rs`・`crates/qrp-cli/src/fx_daily.rs`・`crates/qrp-cli/src/fx_slippage.rs`・`crates/qrp-cli/src/fx_swaps.rs` がある。日本株のティック執行を足す時に、市場によらない部分をどこへ分けるかは決めていない(**未確認**)。

## 1.4 `qrp-cli` の中の区分け

**事実**(`crates/qrp-cli/src/` のファイルの名前と先頭の説明から。細かい中身は各章で書く)。

| 区分け | 主なファイル |
| --- | --- |
| CLI の操作と配布物 | `crates/qrp-cli/src/main.rs`、`crates/qrp-cli/src/home.rs`、`crates/qrp-cli/src/updates.rs`、`crates/qrp-cli/src/autostart.rs` |
| Service の土台 | `crates/qrp-cli/src/service.rs`、`crates/qrp-cli/src/http.rs`、`crates/qrp-cli/src/api.rs`、`crates/qrp-cli/src/queue.rs`(取得の task の列)、`crates/qrp-cli/src/worker.rs`(task を1つずつ動かすスレッド) |
| 届く端末の区別 | `crates/qrp-cli/src/lan.rs`(家の LAN へ画面を開く)、`crates/qrp-cli/src/remote.rs`(tailnet 越しの狭い入口)、`crates/qrp-cli/src/public_demo.rs`(誰でも開く公開デモの通す口の表) |
| 鍵のファイル | `crates/qrp-cli/src/private.rs`(持ち主だけが読めるファイル)、`crates/qrp-cli/src/secret_file.rs` |
| 取得と日次 | `crates/qrp-cli/src/setup.rs`、`crates/qrp-cli/src/fetch.rs`、`crates/qrp-cli/src/daily.rs`、`crates/qrp-cli/src/compute.rs`(日次の計算)、`crates/qrp-cli/src/derived.rs`(派生 store を書く) |
| 分析指標・Strategy・QQL の口 | `crates/qrp-cli/src/features.rs`、`crates/qrp-cli/src/strategies.rs`、`crates/qrp-cli/src/qql.rs`、`crates/qrp-cli/src/rules.rs` |
| Paper・運用・レポート | `crates/qrp-cli/src/tradings.rs`、`crates/qrp-cli/src/operations.rs`、`crates/qrp-cli/src/proposals.rs`、`crates/qrp-cli/src/live_report.rs`、`crates/qrp-cli/src/practices.rs` |
| 口座とプロバイダー | `crates/qrp-cli/src/accounts.rs`、`crates/qrp-cli/src/provider_hub.rs`、`crates/qrp-cli/src/provider_install.rs`、`crates/qrp-cli/src/provider_history.rs`、`crates/qrp-cli/src/provider_cli.rs` |
| 為替 | 1.3 に挙げたファイル |
| MCP | `crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/explore.rs`、`crates/qrp-cli/src/mcp_skills.rs` |
| 通知・取説 | `crates/qrp-cli/src/notify.rs`、`crates/qrp-cli/src/handbook.rs`、`crates/qrp-cli/src/mcp_handbook.rs`(取説を AI が引く形の文にする) |
| 暗号資産(2026-12-17〜) | `crates/qrp-cli/src/crypto_ticks.rs`、`crates/qrp-cli/src/crypto_view.rs`(画面の見え方。為替の `fx_view.rs` と同じ形)、`crates/qrp-cli/src/crypto_watch.rs`(結び付けた Strategy の合図。注文は出さない。再開の点は [fx-live.md](fx-live.md)) |
| 速さの測り(2026-12-16〜) | `crates/qrp-cli/src/bench.rs`(`quantsdig bench`)、`crates/qrp-cli/src/bench_fx.rs`(為替の試算)、`crates/qrp-cli/src/bench_tick.rs`(レートから合図まで)、`crates/qrp-cli/src/bench_send.rs`(結果を外へ送る唯一の口。人が押した時だけ) |
| 合成データ | `crates/qrp-cli/src/demo.rs`、`crates/qrp-cli/src/demo_synth.rs`(デモの合成の為替レート。同梱の `qrp-synth-fx` を呼ぶ)、`crates/qrp-cli/src/fx_synthetic.rs`(架空のペア `XTS_JPY`、画面の表示は `DIG/JPY`) |
| 配る版・公開デモ | `crates/qrp-cli/src/shut.rs`(配る版が塞ぐ機能の一覧 `docs/release/shut.json` を読む)、`crates/qrp-cli/src/public_demo.rs`(上の「届く端末の区別」) |
| 日次の補助の取り込み・読み取り | `crates/qrp-cli/src/delisting.rs`(上場廃止・指定履歴)、`crates/qrp-cli/src/earnings_calendar.rs`(決算の予定。読むだけ)、`crates/qrp-cli/src/calendar_check.rs`(取引所の暦と Data Plane の暦の突き合わせ)、`crates/qrp-cli/src/data_check.rs`(Strategy の文が読むデータと持っているデータの突き合わせ)、`crates/qrp-cli/src/lot_sizes.rs`(銘柄ごとの売買単位) |
| 部品・Paper と運用の共通の準備・夜の報告 | `crates/qrp-cli/src/parts.rs`(Strategy の部品)、`crates/qrp-cli/src/run_setup.rs`(Paper・Practice・運用が共有する、実行に要る設定の受け取り)、`crates/qrp-cli/src/report.rs`(夕方の報告) |
| 名前・画像・時計 | `crates/qrp-cli/src/alias.rs`(旧名 `qrp` で呼ばれた時に `quantsdig` を同じ引数で動かす)、`crates/qrp-cli/src/brand.rs`(画面に出る名前)、`crates/qrp-cli/src/chart_png.rs`(会話に添える図の PNG)、`crates/qrp-cli/src/tick_bars.rs`(書き留めたティックから数秒足を作る)、`crates/qrp-cli/src/clock.rs` |
