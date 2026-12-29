# 11. 資源の上限・検査・配布物

2026-12-12。上限の数字と完了条件は [AGENTS.md](../../AGENTS.md) 6章・7章と [verification.md](../spec/verification.md) にある。ここは、その上限をコードのどこが守っているか、検査がどこで動くか、配る物がどう作られるかを1か所にまとめる。数字は書かない(定数の名前で書く。値はコードと Spec を見る)。

## 11.1 メモリの考え方

```mermaid
flowchart TB
  L["プロセスの上限<br/>(home の memory-limit-mb、無ければ既定)"] --> J["重い仕事1つが単独で使ってよい量<br/>JOB_BYTES(= 検査の上限)"]
  L --> P["残りの共有の枠<br/>仕事が横に並べる分をここから予約する"]
  J --> W["窓の大きさ・一緒に走らせる本数を<br/>見積もりから決める"]
  P --> W
  W --> R["結果は変えない。<br/>変わるのは同時に走る量だけ"]
```

- **事実**(`crates/qrp-data/src/memory.rs`): 重い仕事1つは、単独で `JOB_BYTES` の中に収まる(検査が測るのはこれ)。プロセスの上限はそれより大きく、動ける重い仕事の全部に `JOB_BYTES` を取った残りが共有の枠で、仕事は「最初の1つの横に並べる分」をそこから予約する(`reserve`)。上限は結果を変えず、同時に走る量だけを変える。
- **事実**: 同時に動ける重い仕事の数(`HEAVY_RUNNING`)と部屋の数は `crates/qrp-data/src/schedule.rs` が持つ([2章](processes.md))。実行の時に空きメモリを見て動きを変えることはしない(同じ問い合わせが機械の調子で違う道を通らないように)。
- **事実**: 測り方は `crates/qrp-data/src/peak_rss.rs`(プロセスの最大の常駐量、macOS は物理の footprint の最大も)。上限の定数 `PEAK_RSS_LIMIT_BYTES` もここ。
- **なぜ**: 「メモリが足りなければ遅くなる」は良いが、「メモリが足りなければ結果が変わる・落ちる」は困る。上限を先に決め、窓や同時の本数を見積もりから逆算する形にすると、足りない機械では同時に走る量が減るだけで済む。

## 11.2 保存した形をそのまま使う

- **事実**: Data Plane のファイルは、読む側がそのまま使える形(圧縮しない列)で持ち、読む時は写像するだけで、メモリに集め直さない([3章](storage.md))。評価の窓は、一度に写像して持つ量の上限(`WINDOW_BYTES`、`View` の `set_window_bytes`)の中で動く([4章](evaluation.md))。
- **事実**: 同じデータをメモリとディスクの両方に持たない。例外は派生 store で、これは「前の窓から次の窓へ渡す途中の状態」をディスクに置く物(4章)。
- **なぜ**: 読むたびに表を作り直す段があると、速さもメモリもそこで決まってしまう。保存の形を読む形に合わせれば、その段が無くなる。

## 11.3 メモリに持つ物の一覧

プロセスが、1回の仕事をまたいで、または仕事の中でまとめて持つ物と、その上限を決めている定数。どれもバイト数で上限を持つ(件数だけの上限にしない)。

| 持つ物 | どこ | 上限の定数 | 超えそうな時 |
| --- | --- | --- | --- |
| 評価の窓(写像した列と作業用の列) | `crates/qrp-data/src/store.rs` | `WINDOW_BYTES` | 窓を小さく切る |
| 暗号化した列を復号した物(最後に使った列、何度も読まれる列、使い回す写像) | `crates/qrp-data/src/sealed.rs` | `RECENT_BYTES`・`REPEATED_BYTES`・`SPARE_BYTES` | 古い物から手放す。読まれない列は時間で手放す |
| 為替の、1分足から作って持っておく足 | `crates/qrp-data/src/fx_frame.rs` | `KEPT_BYTES` | 長く読まれていない物から手放す |
| Strategy の組が同時に読むブロック | `crates/qrp-strategy/src/preview.rs` | `SET_LOOP_BYTES` | 同時に走る組を減らす |
| 1回の評価が窓から窓へ運ぶ状態 | `crates/qrp-strategy/src/preview.rs` | `PASS_STATE_BYTES` | 評価を何回かに分ける |
| 窓どうしで使い回す、写像したブロック | `crates/qrp-strategy/src/blocks.rs` | `WINDOW_BLOCKS_BYTES` | 読んでいないブロックの写像を外す |
| search が走る間に持つ物(待っている日、中央値や分位の値) | `crates/qrp-qql/src/run.rs` | `HELD_BYTES` | 走らせる前に断る |
| search の明細 | `crates/qrp-qql/src/query.rs` | `MAX_DETAIL_BYTES` | 走らせる前に断る |
| 為替の足の表が持つ列 | `crates/qrp-qql/src/fx_search.rs` | `HELD_BYTES` | 走らせる前に断る |
| 値を振る試算が一緒に計算する列 | `crates/qrp-qql/src/fx_trial.rs` | `TOGETHER_BYTES` | 組を小さく分ける |
| 最近走らせた問い合わせの結果 | `crates/qrp-cli/src/qql.rs` | `LIVE_BYTES`(と件数 `LIVE_ENTRIES`) | 古い物から手放す([6章](qql.md)) |
| 為替の注文の台帳の、読んだ行 | `crates/qrp-cli/src/fx_orders.rs` | `KEPT_BYTES_MOST` | 長く読んでいない台帳から手放す |
| 為替の山谷の候補で返す幅広い区間(`wide`) | `crates/qrp-qql/src/fx_shapes.rs` | `MAX_SEGMENTS`(200 本。バイトではなく本数の上限) | 新しい方の 200 本を先に切ってから、その分だけ JSON の行を作る(旧番号 1617。答えは同じ。2.8百万本の1分足で 71 MB 減)。足は 65,536 本ずつの窓で読み(`WINDOW_BARS`)、持つのは足ごとの時刻・中値の高値・安値の 24 バイトだけ(`MIDDLE_BYTES`)で、持つ分が 450MB を超えると `QQL_TOO_LARGE`(1分足で約 1,875 万本)。値は全部の足を一度に読んだ時と1ビットも変わらない(旧番号 1610。数字・条件は spec qql.md 2.11b「上限」。旧番号 1690 の表の「2.12」は誤りだった) |
| プロバイダーとの1行 | `crates/qrp-provider/src/protocol.rs` | `MAX_LINE_BYTES` | 接続を閉じる([9章](providers.md)) |

ディスクの側で上限を持つ物: ティックの書き留め(為替は `crates/qrp-cli/src/fx_ticks.rs`、暗号資産の約定は `crates/qrp-cli/src/crypto_ticks.rs` の `MAX_BYTES` と `KEEP_DAYS` で、どちらも上限を超えた古い日と保つ日数より古い日を消す。器は `crates/qrp-cli/src/tick_capture.rs`)、プロバイダーの準備で複写するファイル(`crates/qrp-cli/src/provider_install.rs` の `MAX_BYTES`)。

- **事実**: 置き場の鍵に、変わりうる銘柄の集まりなどを使わない(AGENTS.md 6章)。鍵は「コードの版・view の番号・式の正規形」のように、中身が同じなら同じになる物にする。
- **なぜ一覧にするか**: 上限は1つずつは小さくても、足すとプロセスの上限に近づく。新しく持つ物を足す時に、この表に行を足し、合計を見直すため。
- **未確認**: この表は定数の名前から拾った物で、プロセスの中の全部の持ち物を尽くしている保証は無い(上限の定数を持たずに持っている物があれば、ここに出ていない)。

## 11.4 検査がどこで動くか

| 検査 | 何を見るか | どこで | 止めるか |
| --- | --- | --- | --- |
| `scripts/check.sh`(rust) | 整形、lint(警告は全部エラー)、全部の試験 | 手元 | 落ちたら入れない |
| 資源の上限の試験 | 重い仕事の最大のメモリ | 上の試験の中(`crates/qrp-strategy/tests/preview_peak_rss.rs`、`crates/qrp-feature/tests/preview_peak_rss.rs`、`crates/qrp-data/tests/read_path_peak_rss.rs`) | 同上 |
| 先読みしない事の検査 | 無作為の式で、後の足を変えても値が変わらない | 上の試験の中(`crates/qrp-dsl/tests/pit.rs`、`crates/qrp-dsl/tests/pit_days.rs`) | 同上 |
| 証明と関数の表の突き合わせ | 式の関数の全部に、証明の形の行がある | 上の試験の中(`crates/qrp-dsl/tests/proofs_table.rs`) | 同上 |
| 文書に書いた道と名前の実在 | この文書と Spec が指すファイル・名前がある | 上の試験の中(`crates/qrp-cli/tests/architecture_docs.rs`) | 同上 |
| `scripts/check.sh`(frontend) | 画面の lint・試験・ビルド | 手元 | 同上 |
| `scripts/check.sh`(handbook) | 取説が引く画面の文言、リリースノート、配る規格の文書、利用条件の写し | 手元 | 同上 |
| `scripts/check.sh`(deps) | 依存の既知の脆弱性とライセンス | 手元(網が要る) | 同上 |
| `scripts/check-proofs.sh` | 先読みしない事の証明(Lean)が `sorry` 無しで通る | 手元か、手で起動する workflow | `proofs/` か式の関数を変えた時 |
| `scripts/check-memory.sh` | 未定義の動作・メモリの誤り(夜間の道具で試験を流し直す) | 手で起動する workflow と手 | 入れる条件ではない |
| Windows の検査・デスクトップのビルド | Windows での試験、配る物のビルド | 手で起動する workflow(自前の機械) | 配る前 |
| `quantsdig bench` | この機械の速さ(為替の移動平均の試算を、合成の足で。`fx-sma-1`・`fx-sma-mt-1`、レートを受信口に渡してから、その足の合図を書き終えるまでの `fx-tick-1`)。結果の digest は機械によらず同じ(足は整数だけで作る) | 手で。結果を送るのは、人がこの機械の画面で中身を見て押した時だけ(`crates/qrp-cli/src/bench_send.rs`) | 試験ではない。入れる条件ではない |
| `scripts/smoke-screens.mjs` | 入れ替えた後、画面に出るはずの見出しが出る | 入れ替えの後、本番で1回 | 入れ替えの確認 |

- **事実**: lint と警告に、許す一覧・基準線・追跡の文書を置かない(AGENTS.md 7章)。直すか、コードの形を変える。
- **事実**: GitHub の側で自動に走る workflow は無く、すべて手で起動する(`.github/workflows/` の `memory.yml`、`windows.yml`、`desktop.yml`、`proofs.yml` ほか)。入れる前の検査は手元の `scripts/check.sh` が受け持つ。
- **事実**: 検査が言う事と言わない事は分けてある。先読みについて、証明は式の言語の決まりについて言い、検査は動いている実装について言う。実装が模型と同じである事そのものは証明していない(verification.md 1.2)。
- **なぜ**: 入れる前の検査を手元の1本の script にまとめると、誰が(人でも AI でも)流しても同じ物が同じ順で走る。GitHub の側を手動にしているのは、自前の機械が1台で、同時に1本しか走らないため。

## 11.5 配る物

```mermaid
flowchart LR
  SRC["きれいな checkout"] --> MD["scripts/make-dist.sh<br/>(Windows は make-dist.ps1)"]
  MD --> BIN["本体のコマンドと BUILD_ID"]
  MD --> WEB["ビルドした画面(web/)"]
  MD --> DOC["CHANGELOG・利用条件・取り扱いの説明"]
  MD --> TPN["第三者のソフトの表示"]
  MD --> KIT["プロバイダーを書くための一式"]
  MD --> PRV["同梱のプロバイダーと、その宣言"]
  BIN --> APP["デスクトップのアプリ(Tauri)が丸ごと包む"]
  WEB --> APP
  DOC --> APP
```

- **事実**(`scripts/make-dist.sh`): 配る物は、きれいな checkout から1本の script で作る。入るのは、本体のコマンド、ビルドの印(`BUILD_ID`)、ビルドした画面、リリースノートから作った CHANGELOG、利用条件と取り扱いの説明、第三者のソフトの表示、プロバイダーを書くための一式、同梱のプロバイダーとその宣言。
- **事実**: 利用条件と取り扱いの説明は、リポジトリの元の文(`docs/legal/`)と1バイトも違わない写しである事を検査する(`scripts/legal-docs.mjs`)。第三者のソフトの表示は、実際に組み込まれる crate と画面の部品から作る(`scripts/third-party-notices.mjs`)。
- **事実**: プロバイダーを書くための一式は、リポジトリ無しで読めるように規格・手引き・ひな形・見本を同じ道の並びで入れ、渡してよい文になっているかを検査する(`scripts/provider-kit.mjs`)。
- **事実**: 配る物に入れないと決めてある物(特定の会社の SDK、合成の為替を出す撮影用のプロバイダーなど)は、script の側で入れていない。入れる・入れないの決まりは [runtime.md](../spec/runtime.md)。
- **事実**: 動いている版は `BUILD_ID` で言える。問い合わせの履歴も、結果の置き場の鍵も、この版を持つ([6章](qql.md))。
- **なぜ**: 配る物を手で組むと、「入れてはいけない物が入った」「文が古い」を後から見つける事になる。作る道を1本にし、入る物ごとに検査を付けておくと、作った時点で分かる。

## 11.6 ぶつかりうる所と、未確認

- 11.3 の表は手で保つ。持つ物を足した PR がこの表を直さなければ、表は古くなる(検査は、書いてある道と名前が実在する事までしか見ない)。
- 資源の上限の試験は合成のデータで測る。実際のデータでの最大は、本番の機械で人が測る物で、この試験が代わりにはならない。
- GitHub の側の検査は手で起動するので、Windows だけで落ちる変更は、起動するまで分からない。
- 未確認: 各上限の合計が、既定のプロセスの上限の中に収まる事を、この章を書く時に足し算で確かめていない(個々の上限と、重い仕事の上限の検査はある)。

## 11.7 出どころ

`AGENTS.md`、`crates/qrp-data/src/memory.rs`、`crates/qrp-data/src/peak_rss.rs`、`crates/qrp-data/src/schedule.rs`、`crates/qrp-data/src/store.rs`、`crates/qrp-data/src/sealed.rs`、`crates/qrp-data/src/fx_frame.rs`、`crates/qrp-strategy/src/preview.rs`、`crates/qrp-strategy/src/blocks.rs`、`crates/qrp-qql/src/run.rs`、`crates/qrp-qql/src/query.rs`、`crates/qrp-qql/src/fx_search.rs`、`crates/qrp-qql/src/fx_trial.rs`、`crates/qrp-cli/src/qql.rs`、`crates/qrp-cli/src/fx_orders.rs`、`crates/qrp-cli/src/fx_ticks.rs`、`crates/qrp-cli/src/provider_install.rs`、`crates/qrp-provider/src/protocol.rs`、`scripts/check.sh`、`scripts/check-proofs.sh`、`scripts/check-memory.sh`、`scripts/smoke-screens.mjs`、`scripts/make-dist.sh`、`scripts/legal-docs.mjs`、`scripts/third-party-notices.mjs`、`scripts/provider-kit.mjs`。
