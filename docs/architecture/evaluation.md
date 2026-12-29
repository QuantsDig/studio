# 4. 式の評価(解析から値まで)

2026-12-09。式(DigScript)の文法・関数・欠損理由の約束は [dsl.md](../spec/dsl.md)、分析指標は [feature.md](../spec/feature.md)、母集団は [population.md](../spec/population.md) にある。ここは `crates/qrp-dsl/` の中の段と、速さ・メモリ・先読みをどう守っているかを書く。

## 4.1 段

```mermaid
flowchart LR
  T["文<br/>(パラメータ・入力の宣言・式)"] --> X["保存した分析指標の呼び出しを開く<br/>expand.rs"]
  X --> P["解析<br/>syntax.rs"]
  P --> C["パラメータの値を当て、型と単位を検査<br/>check.rs → Program"]
  C --> N["正規形と digest<br/>canonical.rs"]
  C --> L["計画(Plan): 同じ部分式を1つにした DAG<br/>eval.rs"]
  L --> E["評価: 月の窓ごと、銘柄(lane)ごと<br/>eval.rs・eval/fuse.rs"]
  D[("Data Plane の view")] --> E
  S[("派生 store")] -. "途中の状態" .-> E
  E --> O["値と、分からない理由"]
```

| 段 | ファイル | 何を決めるか |
| --- | --- | --- |
| 呼び出しを開く | `crates/qrp-dsl/src/expand.rs` | 保存した分析指標の呼び出しを、その式の文に置き換える。解析より前に文の上で行うので、呼び出しと手で書いた同じ式は同じプログラムになる |
| 解析 | `crates/qrp-dsl/src/syntax.rs` | 宣言と式の木。最初の文法の間違いで止まる |
| 検査 | `crates/qrp-dsl/src/check.rs` | 値の種類・単位・範囲(`crates/qrp-dsl/src/types.rs`)。関数は閉じた表(`crates/qrp-dsl/src/functions.rs`)にある物だけ。結果は `Program`(1組のパラメータの値の下で全部の節に型が付いた物) |
| 正規形 | `crates/qrp-dsl/src/canonical.rs` | 書き方の違い(空白、引数の省略、別名)を消した形と、その digest。パラメータは参照のまま残すので、値を変えても digest は変わらない |
| 計画 | `crates/qrp-dsl/src/eval.rs`(`Plan`) | いくつかの式を1つの DAG にする。同じ部分式は、式の中でも式をまたいでも1つの節 |
| 評価 | `crates/qrp-dsl/src/eval.rs`、`crates/qrp-dsl/src/eval/fuse.rs`、`crates/qrp-dsl/src/eval/bars.rs` | 4.2〜4.4 |

- **事実**: 診断(エラー)は決まった文字列のコードと、文の中の場所を持つ(`crates/qrp-dsl/src/diagnostic.rs`)。コードの一覧は dsl.md。
- **事実**: 計画の節は「演算、当てはめた定数、読む入力(別名でなく種類)、子の節」で見分ける。パラメータの名前や別名だけが違う2つの式は全部の節を分け合い、パラメータの値が違えば別の節になる(`Plan` の説明)。値を振る実行で、変わらない部分式を1回しか計算しないのはこのため。

## 4.2 日本株の日足: 月の窓と lane

**事実**(`crates/qrp-dsl/src/eval.rs` の先頭の説明)。

- 評価は、暦の観測日の格子の上で行う。格子は、式の助走(窓の長さ)の分だけ前から始める。
- 格子を**月の窓**に分けて順に評価する。窓は自分の月のファイルだけを mmap し、終わったら外す。状態を持つ節は、状態(`crates/qrp-dsl/src/state.rs`)を次の窓へ渡す。値は格子全体を1回で通した時と同じで、メモリは期間でなく窓の大きさで決まる。
- 窓の中では、**銘柄(lane)ごと**に、その銘柄の続いた列の一切れを読む([storage.md](storage.md) 3.3)。持つのは lane 1つ分の置き場だけ。
- **銘柄をまたぐ関数**(`rank`、`group_rank`、集計)は、引数を全銘柄について窓の「日×銘柄」の表に書き、日ごとに計算する。lane をまたいで残るのはその結果だけ。
- **鎖**(`crates/qrp-dsl/src/eval/fuse.rs`): 1つの節だけが読む点ごとの関数と短い窓の関数は、節ごとの列を作らず、まとめて1回のループで計算する。
- **兄弟**: 同じ入力の同じ関数で、窓の長さだけが違う節(`rolling_mean(x, n)` をいくつかの n で)は、入力を1回読んで全部を計算する(`Plan` の説明)。

**理由**: 「保存した物をそのまま読み、メモリに集め直さない」(`AGENTS.md` 6節)を評価の側で守る形。期間を伸ばしてもメモリが増えず、lane を部屋へ分ければ([processes.md](processes.md) 2.4)コアの数だけ速くなる。

## 4.3 為替の足: 1本の系列

**事実**(`crates/qrp-dsl/src/eval/bars.rs`)。為替は、1つのペアの1つの足の長さの系列を評価する。計画と計算の核は日本株と同じで、運び方が違う。

- lane は1つ(ペア)。母集団も窓も、保存した状態も無い。系列全体を1回で通し、節は列で持ち、最後の読み手の後で手放す。
- 観測は足1本。中に1分足が無い足は系列に無いので、履歴の関数は「ある足」を数える。
- 長い足(`d1.close` など)は、その足の系列を別に持ち、**終わった足のうち最後の物**を読む(4.5)。
- 続きの判断(足が1本足された時)は `evaluate_frames_from` で、足された足だけを計算する。始まりから読む関数(山谷、`wilder_mean` など)は、`evaluate_frames_from` では毎回全部の足を読む([fx-live.md](fx-live.md) 7章の案 B)。
- 事実(2026-12-12): 見張りの判断は `evaluate_frames_carried` を通る。始まりから読む関数のうち `wilder_mean`・`ema`・`cumulative_max`・`cumulative_sum`・`bars_since`・山谷(`swing_*`)は、前の判断が計算を始めた足での状態(`qrp_dsl::Carried`)から続ける。条件は、その関数を「全部の足で計算する節」が読んでいない事と、入力のその足より前のセルが前と1セルずつ同じ事(値はビットで比べる)。合わなければ最初の足からたどり直す。関数の入力そのものは今も全部の足で計算する。
- なぜ: 状態が正しいかを、足や式の出どころから推し量らず、関数が実際に読んだ入力のセルを持って比べる。過去の足が書き換わった時(取り込んだ足がリアルタイムの足に置き換わる時など)も、同じ値を返す事が比べるだけで決まる。持つのは入力のセル(1本・1入力あたり9バイト)と、関数ごとの小さな状態。

## 4.4 分からない値と、その理由

**事実**(`crates/qrp-dsl/src/reason.rs`、dsl.md 6章)。値は「数」か「分からない(理由つき)」で、理由は閉じた一覧(`Reason`)。計算の結果が有限の数でなければ、その事を理由にした「分からない」にする(NaN や無限大を値として流さない)。

- 理由は演算を通って運ばれる。どの理由を残すかの規則は dsl.md 6章。
- **理由**: 「なぜ買わなかったか」を画面で言えるようにするため(行が無い、窓が足りない、母集団の外、0で割った、を区別する)。合図や順位が「分からない」を黙って0や最下位にしない。

## 4.5 先読みをしない仕組み

約束は `AGENTS.md` 5節と各 Spec。守りは4枚ある(**事実**)。

| 守り | 場所 | 中身 |
| --- | --- | --- |
| 先を読む関数が無い | `crates/qrp-dsl/src/functions.rs` | 関数は閉じた表だけ。足 t より後を読む形(`lead`)は表に無い |
| 分割の調整は、その日までの係数だけ | `crates/qrp-data/src/adjust.rs` | `adj_*` は読む時に計算し、保存しない。日 t の値には t までの係数の積だけを使う。そのため `adj_*` の水準を定数や銘柄どうしで比べる式は検査で断る(後の分割で水準が変わるため) |
| 長い足は終わった物だけ | `crates/qrp-dsl/src/eval/bars.rs`、`crates/qrp-data/src/fx_frame.rs` | 足 t の値は、t の終わりより前の分足だけで決まる |
| 公表日のある値は、公表日で合わせる | data.md(決算、COT など) | 値の日付でなく、知りえた日で読む([storage.md](storage.md) 3.5 の注意) |

確かめ方(**事実**):

- **証明**(`proofs/pit/`、Lean 4): 先を読む形を含まない式は、入力が足 t まで同じなら足 t の値が同じ。長い足と山谷の点についても同じ。関数ごとに「模型のどの形か」の表(`proofs/pit/functions.tsv`)があり、関数を足して行を足さないと試験が落ちる。
- **実装の試験**: 無作為に作った式で、後ろの入力を変えても前の値が変わらない事を確かめる(`crates/qrp-dsl/tests/pit.rs`、`crates/qrp-dsl/tests/pit_days.rs`)。証明の模型と実装の値の一致は `crates/qrp-dsl/tests/proofs_oracle.rs`。
- **別実装との照合**([cross-check.md](../spec/cross-check.md) 9章): 仕様書だけから別に書いた照合器(分数で厳密に計算)と、合成の足の上で値と「分からない」の位置を突き合わせる。
- **言えない事**: 実装が模型と同じである事そのものは証明していない(上の2つの試験で確かめているだけ)。

## 4.6 派生 store(途中の状態を持っておく)

**事実**(`crates/qrp-dsl/src/derived.rs`、`crates/qrp-cli/src/derived.rs`、data.md 4.8)。

- 始まりから全部の日に依る節(接頭の関数、`month_start`)の状態を、決まった日ごとに保存する。出力の最初の日がその後なら、最初の日からやり直さず、近い日から始める。
- 鍵は節の計算の id(正規形と子の id の SHA-256)。式の書き方や名前が違っても、同じ計算なら同じ状態を使う。
- 履歴の関数の状態(入力の最後の何個か)は保存しない。続きから始める評価は、窓の分だけ Data Plane から読み直す。
- 書くのは日次の計算と保守のコマンドだけ。Preview は読むだけ。消しても結果は変わらず、次に作り直す。

## 4.7 分析指標と母集団

- **分析指標**(`crates/qrp-feature/`): 保存、版、部品、Preview、手引き。式の評価そのものは `crates/qrp-dsl/` を呼ぶ。
- **母集団**(`crates/qrp-dsl/src/population.rs`): 観測日 S に銘柄が候補になれるかを、S の分類の行と S の終値から、要求のたびに決める。前もって作った一覧は持たない。**理由**: 変わりうる銘柄の集合を保存や cache の鍵にしない(`AGENTS.md` 6節)。

## 4.8 出どころ

`crates/qrp-dsl/src/lib.rs`、`crates/qrp-dsl/src/expand.rs`、`crates/qrp-dsl/src/syntax.rs`、`crates/qrp-dsl/src/check.rs`、`crates/qrp-dsl/src/canonical.rs`、`crates/qrp-dsl/src/eval.rs`、`crates/qrp-dsl/src/eval/fuse.rs`、`crates/qrp-dsl/src/eval/bars.rs`、`crates/qrp-dsl/src/state.rs`、`crates/qrp-dsl/src/derived.rs`、`crates/qrp-dsl/src/reason.rs`、`crates/qrp-dsl/src/population.rs`、`crates/qrp-data/src/adjust.rs`、`proofs/pit/README.md`。
