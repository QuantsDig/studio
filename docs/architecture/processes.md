# 2. プロセス、スレッドと枠、起動と停止

2026-12-09。為替の最短経路から見た同じ話は [fx-live.md](fx-live.md) 2〜3章にある。ここは為替に限らない全体を書く。約束と数字は [runtime.md](../spec/runtime.md) と `AGENTS.md` 6節にあり、ここには書き写さない。

## 2.1 プロセスの一覧

**事実**(出どころは各行)。

| プロセス | 何から始まるか | 寿命 | 出どころ |
| --- | --- | --- | --- |
| CLI の1回の操作(`quantsdig install`・`update`・`start`・`stop` など) | 人、デスクトップアプリ、MCP の道具 | 操作が終わるまで | `crates/qrp-cli/src/main.rs`(`OPERATIONS`) |
| Service | `quantsdig start` が現在の版のバイナリを子として起こす | `stop` か機械の停止まで | `crates/qrp-cli/src/service.rs` |
| MCP サーバー(`quantsdig mcp`) | AI クライアントが標準入出力でつなぐ子として起こす | クライアントが閉じるまで | `crates/qrp-cli/src/mcp.rs` |
| プロバイダー(会社ごと) | Service の中の接続管理が、承認済みの起動コマンドで起こす(または動いている物につなぐ) | 接続が切れるか Service が止まるまで | `crates/qrp-provider/src/manager.rs`、`crates/qrp-provider/src/session.rs` |
| デスクトップアプリ | 人 | アプリを終えるまで(窓を閉じてもトレイに残る) | `desktop/src-tauri/src/main.rs`、`desktop/src-tauri/src/service.rs` |
| 保守のコマンド(`upgrade-data-plane`・`seal-data-plane`・`qql-tried` など) | 人 | 終わるまで | `crates/qrp-cli/src/main.rs`(`…_ARG` の定数) |

```mermaid
flowchart TB
  Person["人"] --> App["デスクトップアプリ"]
  Person --> CLI["quantsdig の操作"]
  App -- "install / update / start / stop" --> CLI
  CLI -- "子として起こす" --> Service
  AI["AI クライアント"] -- "標準入出力" --> MCP["quantsdig mcp"]
  MCP -- "操作は CLI と同じ道、探索は HTTP" --> Service
  Service -- "承認済みの起動コマンド" --> Provider["プロバイダー(会社ごと)"]
  Browser["ブラウザ"] -- "HTTP" --> Service
  App -- "窓(WebView)で HTTP" --> Service
```

- **事実**: Service は1つの home に1つだけ動く。生きている印は `run/service.lock`(Service が生きている間ずっと持つ排他の鍵)で、PID のファイルは鍵を取った後に書く(`crates/qrp-cli/src/home.rs`)。操作どうしは `run/ops.lock` で1つずつになる。
- **事実**: MCP サーバーは Service とは別のプロセスで、データを自分では読まない。7つの操作は CLI と同じ関数を呼び、探索の道具は Service の HTTP を呼ぶ。`qql_run` の `evidence` だけは MCP のプロセスが呼び出し側のディレクトリへ書く(`crates/qrp-cli/src/mcp.rs`)。
- **事実**: プロバイダーの管理は1プロバイダーにつき専用のスレッド1本で、日次の計算とは別に動く(`crates/qrp-provider/src/manager.rs`)。プロバイダーの故障は計算を止めない。
- **事実**: デスクトップアプリは同梱の dist を自分の home へ入れ、空いている port で Service を起こし、終了で止める(`desktop/src-tauri/src/service.rs`)。アプリ自身は計算をしない。

## 2.2 Service の起動の順

**事実**(`crates/qrp-cli/src/service.rs` の `serve`)。上から順に行い、どれかが失敗すると起動しない。

1. `run/service.lock` を取る(ほかの Service が持っていれば止まる)。
2. 版の印 `BUILD_ID` を読む。近似と慣行の台帳(`crates/qrp-cli/src/rules.rs`)の形を確かめる。
3. プロバイダー、通知、更新の確認の設定を読む。
4. 届く端末の設定(公開の origin、為替の注文の持ち主、LAN、遠隔の入口、為替の毎分の取り込み)を home のファイルから読む。書き間違いは「オフ」と取り違えないよう、起動を止める。
5. port を開く(LAN を開いていなければ 127.0.0.1 だけ)。遠隔の入口の port もここで開く。
6. 平文で残っている秘密のファイルを機械の鍵で包む。Preview と当日の判断の一時領域、使っていない合成データを消す。
7. 前の Service が `RUNNING` のまま残した取得の task を `FAILED`(`WORKER_LOST`)にする。
8. 計算の順番(`Scheduler::for_host`)を作り、メモリの上限を読む。
9. 裏のスレッドを起こす(2.3)。
10. PID のファイルを書き、接続を受け始める。

`quantsdig start` は、起こした子が「現在の版で、鍵を持っているのがその子」と答えるまで待つ(`crates/qrp-cli/src/service.rs` の `start`)。別のプロセスが同じ port にいても取り違えない。

## 2.3 Service の中のスレッド

**事実**(スレッドを起こしている所を `thread::spawn`・`thread::Builder` で引いた結果)。

| スレッド | 数 | 起こす所 | 何をする |
| --- | --- | --- | --- |
| 接続 | 接続ごとに1 | `crates/qrp-cli/src/service.rs` | 要求を1つ読み、答えて終わる。スレッドを作れない時は接続を落とす(Service は落とさない) |
| 遠隔の入口の接続 | 接続ごとに1 | 同上(`serve_remote`) | 狭い入口の要求。1要求1行を `logs/remote.log` に書く(本文とヘッダーは書かない) |
| Worker | 1 | `crates/qrp-cli/src/worker.rs` | 取得の task を1つずつ動かす。Data Plane への書き込みが1つずつになる |
| 日次の取得 | 1 | `crates/qrp-cli/src/daily.rs` | 時刻を見て、取得の task を列に入れる |
| 日次の計算 | 1 | `crates/qrp-cli/src/compute.rs` | 派生 store、Paper の前進、レポート。計算の順番に並ぶ |
| 更新の確認 | 1 | `crates/qrp-cli/src/updates.rs` | 版とお知らせの小さいファイルを読む |
| 為替の毎分の取り込み | 1 | `crates/qrp-cli/src/fx_follow.rs` | 確定した1分足を取得元から取り、足す |
| 暗号資産の毎分の取り込み | 1 | `crates/qrp-cli/src/fx_follow.rs` | 同じ仕組みを `crypto-follow` の銘柄で回す(設定が無ければ何もしない) |
| 手動注文の続き `fx-orders` | 1 | `crates/qrp-cli/src/service.rs` | 待っている手順を毎秒見る |
| 自動売買 `fx-auto` | 1 | 同上 | 書かれた呼び出しはすぐ、開いている物は毎秒見る。起動後の最初の1回は、止まった時に開いていた物を引き取る |
| プロバイダーの管理と読み取り | プロバイダーごと | `crates/qrp-provider/src/manager.rs`、`crates/qrp-provider/src/session.rs` | 接続の状態、再接続、心拍。読みは別スレッドで読み切る |
| 足が確定した時の判断 | 確定ごとに1 | `crates/qrp-cli/src/fx_watch.rs` | [fx-live.md](fx-live.md) 4章 |
| 計算の助っ人(lane) | 空いている部屋の数まで | `crates/qrp-data/src/schedule.rs`(`lanes`) | 1つの計算が自分の仕事を分ける |
| 暗号化した列の見張り `sealed-repeated` | 0か1 | `crates/qrp-data/src/sealed.rs` | 読み直される列を持っている間だけ動き、読まれなくなったら手放して終わる |

- **事実**: `fx-orders` と `fx-auto` の1回の見回りが panic しても、輪は終わらない(`looked`)。次の見回りは台帳から続ける。
- **事実**: 非同期の実行系(async runtime)は使っていない。待つ所はスレッドが止まって待つ。**理由**(推測を含む): 計算の順番が「スレッドを安全点で止める」形で(2.4)、止まっている間の状態をそのまま持てる事を使っているため。

## 2.4 計算の順番(部屋と枠)

約束は [runtime.md](../spec/runtime.md) 3.1、上限の数字は `AGENTS.md` 6節。中の作りは `crates/qrp-data/src/schedule.rs` にある。

- **事実**: 計算は `Scheduler` に優先度(`Priority`)と重さ(`Weight`)を言って順番を取る。同時に動く数(部屋)、重い処理が同時に動く数(`HEAVY_RUNNING`)、始めて終わっていない数(`HEAVY_STARTED`)の3つで抑える。
- **事実**: 長い計算は安全点で `checkpoint` を呼ぶ。もっと高い優先度が待っていて、止まれば始められる時だけ、そこで止まる。止まっている間はスレッドが状態を持ったまま待つので、計算の結果は1ビットも変わらない。
- **事実**: 1つの計算が仕事を分ける時は `lanes` で空いている部屋を借りる。借りられなければ待たずに自分だけで進む。lane は重い処理の数に数えない(同じ計算のデータの上で働くため)。
- **事実**: 計算の外(試験、ベンチ、CLI)では `checkpoint` は何もしない。同じコードが Service の外でも動く。
- **理由**(決定の記録は runtime.md 3.1): 当日の判断のために部屋を空けておく形にせず、「高い優先度が来たら長い計算が安全点で譲る」形にした。部屋を使い切れる事と、譲る遅れが安全点の間隔で決まる事の両方を取るため。

## 2.5 止める時

**事実**(`crates/qrp-cli/src/service.rs` の `stop`)。

- `quantsdig stop` は鍵の持ち主の PID へ終了の合図を送り(Windows は `taskkill /F`)、鍵が離されるのを待ち、Worker が動かしていた task を `FAILED`(`INTERRUPTED`)にする。自動では取り直さない(画面のデータ設定から続ける)。
- 止め方に関係なく、次の起動で続きが分かるように作ってある物: 取得の task(列のファイル)、為替の注文(台帳)、自動売買の開いている物(起動後の最初の見回りが引き取る)、Paper(日ごとの記録)。メモリだけに持つ物(Preview の一時領域、最近の QQL の結果、cache)は消える前提。
- **未確認**: Windows の `taskkill /F` で止めた時に、書きかけのファイルが残る場面の洗い出し(書き込みは「一時ファイルへ書いて名前を替える」形なので、公開済みの物は壊れない見込み=**推測**。[storage.md](storage.md) 3.4)。

## 2.6 出どころ

`crates/qrp-cli/src/service.rs`、`crates/qrp-cli/src/home.rs`、`crates/qrp-cli/src/main.rs`、`crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/worker.rs`、`crates/qrp-cli/src/queue.rs`、`crates/qrp-cli/src/daily.rs`、`crates/qrp-cli/src/compute.rs`、`crates/qrp-data/src/schedule.rs`、`crates/qrp-provider/src/manager.rs`、`desktop/src-tauri/src/main.rs`。
