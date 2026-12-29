# 3. 保存の場所と、書き込みの約束

2026-12-09。約束は [data.md](../spec/data.md) と [runtime.md](../spec/runtime.md) 4章にある。ここは「どこに何があり、誰が書き、壊れない理由は何か」を書く。数字(上限、保存の量)は Spec を見る。

## 3.1 home と data root

**事実**(`crates/qrp-cli/src/home.rs` の先頭の説明)。

```text
<home>/
  releases/<build-id>/   入れた版(バイナリ、BUILD_ID、画面の web/)
  current, previous      今の版と、戻せる1つ前の版の名前(名前の付け替えで置き換える)
  run/ops.lock           操作(install・update・rollback・start・stop)が1つずつになる鍵
  run/service.lock       Service が生きている間ずっと持つ鍵
  run/service.pid        Service の PID と port
  logs/service.log       Service の出力(start のたびに頭から)
  keys/                  データと秘密の鍵(Windows は DPAPI、ほかは持ち主だけ読めるファイル。macOS は置かずにログインキーチェーン)
  data/                  data root
```

- **事実**: 版の入れ替えは `current` の名前の付け替えで、data root には触らない。戻す時も同じ。
- **事実**: 設定のうち「届く端末」に関わる物(LAN、遠隔の入口、為替の注文の持ち主、メモリの上限)は home の直下のファイルで、Service の起動時に読む(`crates/qrp-cli/src/home.rs` の `…_file`)。画面から書ける設定は data root の中にある。
- **理由**: 鍵を data root の外に置くのは、data root だけを写しても読めないようにするため(data.md 4.14・4.15、`crates/qrp-cli/src/data_keys.rs`)。

## 3.2 data root の木

**事実**(コードが `data_root` から作る道を引いた結果。中の形式は各 Spec の節)。

| 場所 | 中身 | 書く人 | 消してよいか |
| --- | --- | --- | --- |
| `data-plane/` | 取得したデータの正本(3.3) | Worker(取得の task)と保守のコマンド | 消すと取り直し |
| `derived/` | 派生 store(式の途中の状態) | 日次の計算、`build-derived-store` | よい。結果は変わらず、作り直す(data.md 4.8) |
| `derived/fx-frames/` | 為替の長い足(5分・15分・1時間)を前もって作った物 | 1分足の公開の後(新しい月から約1秒ぶんずつ。読みは書かない) | よい。結果は変わらず、作り直す(data.md 4.13) |
| `series/*.csv` | Data Plane の外に置く系列(政策金利、スワップ、ECB の参照レート、COT とその公表日) | それぞれの取り込みのコマンド | 消すと取り直し |
| `features/`・`strategies/`・`parts/` | 定義(版ごとに1ファイル、足すだけ) | 画面と MCP の保存 | 消さない |
| `tradings/`・`operations/`・`accounts/`・`reports/`・`practices/` | Paper、運用、口座、レポート、練習の記録 | Service | 消さない |
| `fx/` | 為替: 結び付け(`watch.json`)、足から作った記録、合図の呼び出し、注文の台帳、ログ | Service(為替のスレッド) | 消さない(ログを除く) |
| `qql/` | QQL の履歴(`history.jsonl`)、試した数の帳面(`tried.jsonl`)、一時領域 | Service(QQL の実行) | 帳面は履歴から作り直せる(`quantsdig qql-tried rebuild`) |
| `providers/` | 置かれたプロバイダーと、その承認・接続先・状態 | 人(置く)と Service(承認の記録) | 消すと承認し直し |
| `credentials/` | API キーなどの秘密(持ち主だけ読め、機械の鍵で包む) | 画面の設定 | 消すと入れ直し |
| `updates/` | 更新の確認の設定と状態 | Service | 設定が既定に戻る |
| `agent/` | 2026-12-19 までの画面の AI の設定と会話(今は読まない、消さない。runtime.md 1.4) | なし | 何も起きない |
| `previews/`・`live/` | Preview と運用の一時領域 | Service | よい(起動時に消す。`strategies::clear_areas`・`clear_live_areas`) |
| `demo/`・`synth-fx/` | 合成データ。それぞれが**別の Data Plane**(形式の番号あり、3.3a) | Service(`install` が `demo/` を置く。`synth-fx/` は印を置く) | 使われている間は残す。使われなくなると起動時に消す(`demo::remove_unused`・`fx_synthetic::remove_unused`) |
| `settings.json`・`daily.json`・`queue.json` | 計算条件の既定、日次の時刻と実行の記録、取得の列 | 画面、Service | 消さない |

- **事実**: 定義の保存は「版ごとに1ファイル、書き直さない」形で、同じ版を2人が取らないよう、一時の名前で書いてから硬いリンクで置く(`crates/qrp-data/src/versions.rs`)。消す操作は印のファイルを置くだけで、ディスクからは取り除かない。
- **事実**: 秘密のファイルは応答とログに出さない。平文で残っている物は Service の起動時に機械の鍵で包み直す(`crates/qrp-cli/src/secret_file.rs`)。

## 3.3 Data Plane

**事実**(`crates/qrp-data/src/store.rs` の先頭の説明、`crates/qrp-data/src/relation.rs`)。

```text
data-plane/
  CURRENT              公開している view の番号(名前の付け替えで置き換える)
  views/<n>.json       view n の目録(relation ごとのファイル、銘柄の辞書、変更ログの確定した長さ)
  files/*.arrow        書いたら変えないファイル(圧縮なしの Arrow IPC、1ファイル1 record batch)
  change-log.jsonl     足すだけの変更ログ
  read.lock, write.lock, readers/<n>.lock
```

```mermaid
flowchart LR
  W["Worker(取得の task)"] -- "新しいファイルを書く" --> F["files/*.arrow"]
  W -- "目録を書く" --> V["views/n+1.json"]
  W -- "名前の付け替え" --> C["CURRENT"]
  R["読む側(Preview・QQL・判断)"] -- "CURRENT を読み、目録のファイルを mmap" --> F
  G["片付け"] -- "今の view が指さず、誰も開いていないファイルを消す" --> F
```

- **読む側はメモリに集め直さない**。銘柄を鍵にする relation は「銘柄、日付」の順に並べてあり、1銘柄のある期間はどの列でも続いた一切れになる(`crates/qrp-data/src/relation.rs`)。読む側はファイルを mmap して、その一切れをそのまま使う。`AGENTS.md` 6節の「保存済みデータは後段がそのまま扱える形で持つ」の実体がこれ。
- **公開は1回の名前の付け替え**。新しい view は、ファイルと目録を全部書き終えてから `CURRENT` を替える。読む側は開いた時の view を最後まで読み、途中で中身が変わらない。
- **片付けは読む側を待つ**。view を開いている間は `readers/<n>.lock` を共有で持ち、片付けはその鍵を取れない古い view のファイルを残す。置き換えられたファイルが消えるのは、次の取得の公開の後(`DataPlane::relayout` は残す)。
- **書く側は1つ**。取得の書き込みは Worker が1つずつ動かし、取得のあいだ `write.lock` を持つ。
- **観測の索引**(`crates/qrp-data/src/observed.rs`): 公開のたびに、銘柄ごとの最初と最後の行と、その間の「観測でない日」を書く。評価は行を読まずに「直近 n 個の観測がどこまで遡るか」を知る。
- **長い足は保存しない**(`crates/qrp-data/src/fx_frame.rs`): 為替の上位足は1分足から読む時に作る。足の決まり(長さ、1日の始まり)を変えても、保存したデータを書き直さずに済む。
- **暗号化**(`crates/qrp-data/src/sealed.rs`、data.md 4.14): 有料の取得元の relation は、列ごとに別々に暗号化したファイルにできる。読む側は読む列だけ復号する。mmap をそのまま使う平文と違い、復号した列はメモリに持つ(上限は data.md 4.14)。暗号化したファイルは view が開いている間ずっと開いたまま持つ(列を後から読むため)ので、view が持つファイルの数は暗号化したセグメントの数だけある。平文は写した後に閉じる。プロセスは起動時に、開けるファイルの数の上限を上げる(runtime.md 3章、`crates/qrp-cli/src/open_files.rs`)。
- **プロバイダーが宣言した relation**(`crates/qrp-data/src/declared.rs`、data.md 4.23、2026-12-12): 名前と列がコードに決まっていない relation。列は宣言から作り、宣言の写しは `files/` の JSON で、目録には relation と同じ並びに載る。目録は relation を名前で持ち、知らない名前は読まずに次の view へ引き継ぐので、これを知らないビルドへ戻しても形式の番号は同じまま読める。行は足すだけで、月ごとのセグメントの中は「鍵、読めるようになった時刻」の順。1つの鍵の行は続いた一切れで、読む側は今の relation と同じく mmap をそのまま使う。なぜ Data Plane の中か: 別の置き場にすると、公開・暗号化・読みの仕組みがもう1組要り、読むたびに表を作り直す段が入るため。
- 形式の番号と、古い形式からの上げ方は data.md と `quantsdig upgrade-data-plane`。形式ごとの違いは `crates/qrp-data/src/store.rs` の `FORMAT` の説明が正本で、今は 13(暗号化した並びは 14、`SEALED_FORMAT`)。2: `daily_market.turnover` ほか、4: `fins`、5〜6: `fins` の列と日程、7: `fx_bar_m1`、9: `margin_interest`・`short_ratio`、11: `fins` のキャッシュ・フロー4列、13(2026-12-22): `fins` の会計基準・連結・修正・番号の4列。偶数は暗号化した並び。2 以降は `OLDEST_UPGRADABLE_FORMAT` から上げられる。
- **形式の番号を上げない足し方**: relation の追加は、目録が relation を名前で持ち、知らない名前は読まずに次の view へ引き継ぐので、番号を変えない(`short_positions`・`margin_alert`・`index_bars`・`crypto_bar_m1`)。適時開示(`jquants.disclosures.v1`、`crates/qrp-data/src/disclosures.rs`、data.md 4.27)は宣言された relation として足されており、形式は変わらない。ある時刻の判断が読めるのは、その時刻までに取得した行だけ(取得元が過去の開示の履歴を持たないため、取得の日ごとに書き留める)。

## 3.3a 置き場ごとの Data Plane と起動時の形式上げ

**事実**(`crates/qrp-cli/src/service.rs` の `serve`、`crates/qrp-cli/src/demo.rs`、`crates/qrp-cli/src/fx_synthetic.rs`、2026-12-23〜)。

- Data Plane の置き場は、data root の `data-plane/`(実データ)のほかに、**合成データの別の置き場**が2つある。`demo/`(インストールに同梱の合成の日本株など。印 `ACTIVE`。公開デモでは日本株だけ、印 `STOCKS_ONLY`)と、`synth-fx/`(架空のペア DIG/JPY、`fx_synthetic`。自分の Data Plane・派生・プロバイダーの宣言と承認を持つ)。実データの `upgrade-data-plane` は、この2つの中を上げない。
- そのため、形式を上げた版では、前の形式の `demo/`・`synth-fx/` が `DATA_PLANE_FORMAT_OUTDATED` で読めなくなる。直し(2026-12-23): `demo::bring_up_to_format` と `fx_synthetic::bring_up_to_format` が、**取得元に聞かずに上げられる形式はその場で上げ**(行は残す)、そうでなければ、`demo/` は印を消して実データへ切り替え(ファイルは次の起動で消える)、`synth-fx/` は作り直す(中身は時刻だけから作る架空の行)。**上げられる形式の `demo/` の上げが一時の理由(ディスクの誤り・空きなど)で失敗した時は、`demo/` を手放さず**(`bring_up_to_format` は `"retry"` を返し、印もファイルもそのまま、画面は前の 409 のまま)、次の起動でやり直す(2026-12-26)。形式そのものが上げられない(`Outdated`)時と、取得元に聞く形式だけが上の「実データへ切り替え」になる。
- 呼ばれる所: 「data root の下で自分の Data Plane を持つ置き場」の一覧は `crates/qrp-cli/src/places.rs` の `PLACES`(今は `demo/`・`synth-fx/` の2つ)に1か所だけあり、Service の起動(`serve`)と `quantsdig upgrade-data-plane`(`main.rs`)は、どちらも `places::bring_all_up`(一覧の順に各置き場の `bring_up_to_format` を呼ぶ)を通る。Service の起動では、どの Data Plane も開く前にこれを呼び、続けて `demo::remove_unused` → `fx_synthetic::remove_unused`。`fx_synthetic::bring_up_to_format` は、架空のペアの hub を開く関数(`fx_synthetic::open`)も、hub を接続する前にもう一度呼ぶ(2回目は何もしない)。`update` の `demo::refresh` は `demo/` だけを新しい dist の物に置き換え、`synth-fx/` は次の起動に任せる。置き場を足す時は `PLACES` に足す。試験 `every_place_that_opens_a_data_plane_is_listed` が、一覧にない置き場を joined path で開くファイルを見つけると落ちる。
- 理由: `home.add_release` は配る版の `releases/<id>/` から `demo/` を除く(`install` が data root へ置くため)。`update` の `demo::refresh` は**前の版の実行ファイル**が走らせるので、形式の上げ方を知らない版が置き場に触る。置き換え元の `demo/` も無い。そのため新しい版が、起動の時に自分で上げる。
- 公開デモ(`serve-demo`)は `demo/` を日本株だけで置き(`install_stocks_only`)、`features::place_samples` で足りない分析指標だけを保存し、`fx_synthetic::turn_on` で架空のペアを出す。2つの合成デモ(インストール同梱の `demo/` と公開デモ)は同時に使わず、重なれば起動を断る。同じ home で Service を再起動した時は、すでにある `demo/` の日本株を置き直さない(分析指標は起動のたびに、保存済みでない分だけを保存する)。
- **確かめ方**: `crates/qrp-cli/src/demo.rs` の単位試験 `a_demo_of_an_earlier_format_is_upgraded_at_the_start_and_the_real_data_is_not_touched`、`a_failed_upgrade_of_a_format_that_can_be_moved_is_tried_again_at_the_next_start`、`crates/qrp-cli/src/fx_synthetic.rs` の単位試験(`bring_up_to_format` が upgraded・made_again を返し、2回目は何もしない)、`crates/qrp-cli/src/places.rs` の単位試験(`one_call_brings_every_listed_place_up`: 前の形式の2つの置き場を1回の呼びで上げ、2回目は何もしない)。

## 3.4 壊れない理由(書き込みの型)

**事実**。保存する物は、次の3つの型のどれかで書く。

| 型 | 使う所 | 途中で止まった時 |
| --- | --- | --- |
| 書いたら変えないファイル+名前の付け替えで公開 | Data Plane、定義の版、`queue.json`、設定の JSON(`crates/qrp-cli/src/home.rs` の `replace_file`) | 前の物がそのまま残る。書きかけは公開されない |
| 足すだけのログ(1行1件) | 変更ログ、QQL の履歴と帳面、為替の記録と台帳とログ | 最後の行が切れうる。読む側は読めない行を数えて飛ばす(QQL の帳面は `unreadable` の行として数え方を保つ) |
| 作り直せる物 | 派生 store、一時領域、帳面、メモリの cache | 消して作り直す。結果は変わらない |

- **理由**: 止め方を選ばずに済ませるため。`stop` は終了の合図を送るだけで、片付けの手順を持たない([processes.md](processes.md) 2.5)。
- **事実**: Unix と Windows で呼び方が違うファイルの操作(位置を指定した読み書き、ディレクトリの同期)は `crates/qrp-data/src/fsys.rs` に寄せてある。
- **未確認**: 足すだけのログのうち、どれが書くたびにディスクへ同期しているかの一覧(遅れに効くため、為替の台帳は [fx-live.md](fx-live.md) に実測がある)。

## 3.5 Data Plane の外に置く系列(別置き)

**事実**(data.md 4.16・4.18・4.20・4.21)。政策金利、GMO のスワップ、ECB の参照レート、COT は `series/*.csv` に置き、Data Plane の view には入れない。

- **理由**: 行数が少なく(日ごと・週ごとで、銘柄の軸が無いか小さい)、取得元ごとに形が違い、Data Plane の形式を上げずに足せるため。読む側は式の入力として日付で合わせる。
- **事実**(data.md 4.24、2026-12-12): 政策金利・ECB の参照レート・COT とその公表日は、同じ行を Data Plane の宣言された relation(`bis.policy_rate.v1` など)にも写せる。写すのは `quantsdig move-series` で、view はファイルの長さが記録(`series/declared.json`)と同じ間だけ写しを読む。メモリ上の形はどちらから作っても同じ。出どころは `crates/qrp-data/src/series_declared.rs` の `sync` と `view_policy_rates` など。
- **なぜ**: 元をファイルに残したまま写しを足すと、結果を変えずに置き場を移せ、戻す時に何も消さずに済む。写しがファイルと違う間は読まれない。
- **注意**: 別置きの系列は view の番号と一緒に固まらない。公表日を持つ系列(COT)は、公表日の列(`series/cot_released.csv`)で「その日に知りえた値」を選ぶ。公表日の無い系列をそのまま日付で合わせると先読みになる(2026-12-07 の COT の直しの教訓)。

## 3.6 出どころ

`crates/qrp-cli/src/home.rs`、`crates/qrp-data/src/store.rs`、`crates/qrp-data/src/relation.rs`、`crates/qrp-data/src/declared.rs`、`crates/qrp-data/src/ingest.rs`、`crates/qrp-data/src/versions.rs`、`crates/qrp-data/src/observed.rs`、`crates/qrp-data/src/sealed.rs`、`crates/qrp-cli/src/secret_file.rs`、`crates/qrp-cli/src/data_keys.rs`、`crates/qrp-cli/src/queue.rs`、`crates/qrp-qql/src/tried.rs`。
