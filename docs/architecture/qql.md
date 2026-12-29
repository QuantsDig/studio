# 6. QQL(問い合わせの実行)

2026-12-12。問い合わせの書き方・種類ごとの約束・上限の数字は [qql.md](../spec/qql.md) にある。ここは `crates/qrp-qql/` と入口 `crates/qrp-cli/src/qql.rs` の中の作りと、なぜそうしたかを書く。数字は書かない(定数の名前だけを書く)。式の評価そのものは [4章](evaluation.md)、Strategy の計算は [5章](strategy-engine.md)、画面・MCP からの届き方は [10章](surfaces.md)。

## 6.1 全体

```mermaid
flowchart LR
  S["画面"] --> A
  M["MCP の qql_run<br/>(crates/qrp-cli/src/explore.rs)"] --> A
  C["CLI"] --> A
  A["POST /api/qql/run<br/>crates/qrp-cli/src/qql.rs"] --> K{"kind"}
  K --> Q1["search・feature・condition<br/>query.rs・run.rs・template.rs"]
  K --> Q2["portfolio・instruments・account<br/>(Strategy を読む)"]
  K --> Q3["fx_bars・fx_search・fx_shapes"]
  K --> Q4["fx_trial・fx_trial_pairs・fx_trial_vary"]
  Q1 --> E["式の評価(4章)"]
  Q2 --> P["Preview と同じ計算(5章)"]
  Q3 --> E
  Q4 --> E
  A --> H[("qql/history.jsonl<br/>(足すだけ)")]
  A --> T[("qql/tried.jsonl<br/>(試した数の帳面)")]
  D[("Data Plane の view")] --> E
  D --> P
```

- **事実**: 問い合わせの入口は1つ(`POST /api/qql/run`)。画面も AI(MCP の道具は HTTP の客)も CLI も同じ実装を通る(`crates/qrp-cli/src/qql.rs` の先頭の説明)。呼び手の名前(`caller`)は履歴に書く事実で、動きは変えない。
- **なぜ**: 入口が複数あると、片方だけ履歴に残らない・片方だけ上限が違う、という食い違いが起きる。問い合わせは読むだけなので、誰が呼んでも同じ規則にできる(保存・注文は QQL に無い)。
- **事実**: `crates/qrp-qql/` は HTTP も data root の木も知らない。受け取るのは view・Settings・検査済みの問い合わせ、返すのは JSON の値と `QqlError`(決まった文字列の code)。履歴・帳面のファイルの読み書きは、行の形を `crates/qrp-qql/src/history.rs`・`crates/qrp-qql/src/tried.rs` が決め、置き場は `crates/qrp-cli/src/qql.rs` が決める。

## 6.2 1回の実行

`run`(`crates/qrp-cli/src/qql.rs`)の順:

1. 合成の見本データを表示している間は断る(`crates/qrp-cli/src/demo.rs`)。
2. Settings と view を開く。実行に使った「コードの版・view の番号・Settings・保存済みの分析指標の指紋」を1組にして持つ(`Ran`)。
3. `explain` なら、走らせずに「走らせたらどれだけかかるか」の計画だけを返して終わる(`explain`)。
4. 種類ごとに「検査して組み立てる」(`compile`)。ここで断られた問い合わせは何も読まない。
5. 重い計算の枠で実行する(6.3)。
6. 結果の digest を取り、履歴に1行足す(断られた実行も1行)。試した数を数える種類なら帳面にも1行足す(`record`)。

- **事実**: 検査と実行は分かれている。`compile` は問い合わせの JSON を、正規形(同じ意味なら同じ文字列)と id、評価する式の根、後の値を読む列(measure)に直す(`crates/qrp-qql/src/query.rs`)。同じ意味の問い合わせは同じ id になり、履歴で同じ物として引ける。
- **事実**: 先読みの守りは検査の段にある。判断日より後の値(measure)は集計だけが読め、条件や行の式からは読めない。違反は評価の前に断る(約束は qql.md 2.2、作りは `crates/qrp-qql/src/expr.rs` と `crates/qrp-qql/src/query.rs`)。式の中の先読みの守りは4章。
- **なぜ**: 守りを実行の途中に置くと、重い評価の後で初めて断ることになり、断り方も種類ごとに揃わない。

## 6.3 重い計算の枠と順番

- **事実**: どの種類も Service の計算の枠(`Previews` の `run`、[2章](processes.md))の1つの重い仕事として走る。画面で人が待っている問い合わせは `Priority::Interactive`、値を振って何通りも試す掃引(`fx_trial_vary`)だけは `Priority::Batch` で、人が待つ仕事と為替の判断の後ろに並ぶ(`vary_rows` の注記)。
- **事実**: 掃引は走っている間、一覧(`GOING`)に載る。`GET /api/qql/jobs` が進み(済んだ数)を返し、`cancel` は止め、`finish` は「絞り込みの段があるなら、済んだ段までで結果にする」。止める合図は原子的な旗で、試算の1本ごとに見る。
- **事実**: `stream` を付けた掃引は、進みの行を少しずつ返す(間隔は `STREAM_EVERY`)。結果は `stream` なしと同じ物で、履歴にも同じ1行が残る。
- **なぜ**: 掃引は長く、途中の様子(今いちばん良い所)を見ながら止めたい。一方で為替の合図の判断は遅らせられないので、掃引は必ず後ろに並べる。

## 6.4 search(日×銘柄の表)

- **事実**(`crates/qrp-qql/src/run.rs`): 式の根は期間を通して1回だけ評価する(同じ部分式は1つ。4章の計画)。評価は月の窓ごとに進み、日は「その日の measure が読む先の日まで評価が済んだ」順に確定して、確定した日の行が明細か集計の組に入る。メモリに持つのは、評価中の窓と、measure がまだ待っている日だけ。
- **事実**: 窓の大きさは、根の数に合わせて view の予算から決める(`run` の説明。1マスあたりのバイト数の定数は `crates/qrp-data/` と `crates/qrp-qql/src/run.rs` にある)。走っている間に持つ量(待っている日、窓をまたいで持つ履歴、中央値や分位が持つ値)は走らせる前に見積もり、上限を超える問い合わせは走らせる前に断る。集計の組の数にも上限がある(`MAX_GROUPS`)。
- **事実**: `feature`・`condition`(上の段のひな形)は、下の段の `search` 1本に書き直してから走る(`crates/qrp-qql/src/template.rs`)。書き直した問い合わせは結果と一緒に返す。
- **事実**: 比べる相手の指数(母集団と予算の4本)は派生 store に日ごとに足してあり、無い日だけその場で同じ関数で計算する(`crates/qrp-qql/src/benchmark.rs`)。ファイルが有っても無くても値は同じ。
- **なぜ**: 期間全体の表を作ってから集計すると、銘柄数×日数×列数のメモリが要る。日を確定順に流して集計に入れれば、持つ量は窓と待ちの分で頭打ちになる。

## 6.5 Strategy を読む種類

| 種類 | ファイル | 何をするか |
| --- | --- | --- |
| `portfolio` | `crates/qrp-qql/src/portfolio.rs` | Strategy を、期間の中の窓ごとに口座として走らせる。`vary` の軸の組み合わせが試す1本ずつ。役割の式は全部まとめて1回評価する |
| `instruments` | `crates/qrp-qql/src/instruments.rs`、`crates/qrp-qql/src/grade.rs`、`crates/qrp-qql/src/trade_stats.rs` | 同じ Entry・Exit を銘柄ごとに単独で走らせ、銘柄の選び方と合図を分けて見る。Entry だけ・Exit だけの測り方と、売買の分け方の表 |
| `account` | `crates/qrp-qql/src/account.rs` | 複数の運用を1つの口座の現金で並べる。1本ずつの Preview(双子)の約定を、結び付けた運用の規則で1つの口座に流し直す |
| `exit_return` | `crates/qrp-qql/src/exit.rs`、`crates/qrp-qql/src/exit_notes.rs`(Strategy 側は `crates/qrp-strategy/src/exit_rule.rs`・`crates/qrp-strategy/src/dead_branch.rs`) | search の measure の1つ。行ごとに1つの建玉を、その問い合わせの Exit で売った時の戻り。成り立たない枝は断るか `exit_notes` に載せる(strategy-engine.md 5.13) |

- **事実**: 売買の計算は Preview と同じ関数を呼ぶ(5章の「Preview・Paper・運用が同じ計算」)。QQL の側に別の約定の規則は無い。例外は `instruments` の速い道で、手数料・税・Settings が無い時はエンジンを通さずに評価済みの列から銘柄ごとに追う(売買は同じ。ただし一部だけ売る exit1 は、エンジンが単元で丸める所を、ちょうどの割合で売る。モジュールの説明)。
- **事実**: `portfolio` の結果の1つの窓は、`POST /api/qql/window` で Preview として走らせ直せる(`window`)。結果の行とその Preview は同じ計算なので、同じ値になる。
- **事実**: 試した数の補正(`deflate`)は、今回の問い合わせの中の本数に、同じ保存済み Strategy を以前に試した本数を足して数える。以前の本数は帳面(`qql/tried.jsonl`)から読む(`prior_trials`、`crates/qrp-qql/src/multiple_testing.rs`)。帳面は履歴から作り直せて、どちらから数えても同じ数になる(`crates/qrp-qql/src/tried.rs` の説明)。
- **事実**: 外の検査器との突き合わせ(`crates/qrp-qql/src/cross_check.rs`)は、`instruments` の `follow_all`(全銘柄を1回の走りで追う道)を使う。取引は1銘柄ずつの `trace` と同じになる作りで、全銘柄を一度に評価する分だけ速い(`follow_all` の説明)。問い合わせを走らせる道には何も足していない。
- **事実**: Strategy の成績を出す道は4つあり、同じ Strategy でも使う道で走り方が違う。

| 道 | どの時 | エンジンを通るか | 他の道との違い(事実のみ) |
| --- | --- | --- | --- |
| `portfolio` | いつも | 通る(窓ごとに口座) | パラメータは明示する(省略は断る) |
| `instruments` のエンジン道 | `settings` を渡した時、または手数料・税・Settings がある時 | 通る | Preview と同じ。保有の併合の端数は現金にする |
| `instruments` の速い道 | `settings` なし(画面の概況・トレース) | 通らない(評価済みの列から銘柄ごとに追う) | 一部だけ売る exit1 をちょうどの割合で売る。併合の端数は現金にしない(約0.1%)。`position.lots` は1000単元(エンジンは予算の単元数)。後の2つは 旧Issue 1699 |
| `exit_return` | search の measure | 通らない(行ごとに1つの建玉) | 買いは1回(買い増さない)、1段目だけ。Preview の既定は買い増す |

  - 売りの条件が算出不能の日(0除算・標準偏差0・定義域外など。`carried_as_null` になる理由以外)は、両方の道が買いを見送る(2026-12-25 に速い道を直した)。値が足りない理由(行・値・窓の欠け、主な構成銘柄の外)の日は、両方の道が買える。
  - 終日売買が止まった日の持ち越す売りの取り消しは、エンジン・速い道・`exit_return` の3つが同じ判定(`View::market_days`)で行う(strategy-engine.md 5.14)。
  - `instruments` は、script に書いたパラメータの値を指定しなかった時、宣言した既定値で走る(どの道でも。保存の形は書いた通りに残る)。`portfolio` は明示を求める。
  - 道どうしが同じ結果になることを見る試験(2026-12-25 の main にあるもの): `crates/qrp-qql/tests/instruments.rs` の `the_trades_followed_alone_are_the_engines`(速い道とエンジン道)、`crates/qrp-qql/tests/portfolio.rs` の `every_window_is_the_preview_of_its_days`(窓と Preview)、`crates/qrp-qql/tests/exit.rs` の `exit_return_is_the_previews_round_trip`(`exit_return` と Preview の往復)。生成した式で道を比べる試験と、規則を読む道の一覧の試験は、別の PRが main に入った後に、この表へ足す。

- **なぜ**: QQL に独自の売買の計算を持つと、試算と Preview と運用で数字がずれる。同じ関数を呼ぶ形にして、QQL が持つのは「何本を、どの窓で、どう並べて見せるか」だけにした。

## 6.6 為替の種類

| 種類 | ファイル | 何をするか |
| --- | --- | --- |
| `fx_bars` | `crates/qrp-qql/src/fx.rs` | 1分足から作った足を読む。日本時間の事実(曜日、五十日、月末)とその絞り込み |
| `series_catalog`・`series_rows` | `crates/qrp-qql/src/series.rs` | 宣言された relation の目録と、1つの鍵の行(持っているまま、またはある時点で読めた形)。読むだけで、軽い仕事として走る |
| `fx_search` | `crates/qrp-qql/src/fx_search.rs` | 足の表。列は足の上の式、条件で絞り、後の値動きは集計だけが読む |
| `fx_shapes` | `crates/qrp-qql/src/fx_shapes.rs`、`crates/qrp-qql/src/fx_segments.rs` | 山谷と、いま育ちつつある形の候補。最後の足より後は読まない。候補を選ばず、名前も付けない |
| `fx_trial` | `crates/qrp-qql/src/fx_trial.rs`、`crates/qrp-qql/src/fx_rate.rs` | 規則で入って出たらどうなったか。足の終値で決め、次の足の始値で約定(買いは ASK、売りは BID) |
| 建玉の台帳(`fx_trial` の中身) | `crates/qrp-qql/src/fx_book.rs` | ロット(1回の約定で建てた部分)・明細・取引の台帳。積み増し(`add`)と部分決済(`scale_out`)を持つ。ロット1つを全部決済する取引は、台帳の前の1建玉と値がビットまで同じ(qql.md 2.11d)。同時に持つロットは最大8 |
| 足の途中の判断(`intrabar`) | `crates/qrp-qql/src/fx_forming.rs` | 長い足の途中を、その足の始まりからそのminuteまでの分足でできた作りかけの足として、1分ごとに式を計算する。最後のminuteの値は、足が終わってから計算した値とビットまで同じ(qql.md 2.11e、R61) |
| `fx_trial_pairs` | `crates/qrp-qql/src/fx_trial_pairs.rs` | 同じ規則を複数のペアで。ペアごとの試算を並べ、合計から正確に言える事だけを言う |
| `fx_trial_vary` | `crates/qrp-qql/src/fx_trial_vary.rs` ほか(6.7) | 規則が読む名前の値を振って、何通りも試算する |

- **事実**: `fx_search`・`fx_trial` の式は、view が持つ足の全部の上で評価する。値は頼んだ期間に依らず、行だけが期間の中の足になる(`crates/qrp-qql/src/fx_search.rs` の説明)。
- **事実**: `rate(x, y)` は関数でなく書き方で、試算するペアが決まった時に終値の参照へ書き直してから式を組む(`crates/qrp-qql/src/fx_rate.rs`)。ペアを名指ししない Strategy を、どのペアにも結び付けられるようにするため。
- **事実**: 為替の合図(`crates/qrp-cli/src/fx_watch.rs`)と日足の合図の記録(`crates/qrp-cli/src/fx_daily.rs`)は、試算と同じ `fx_trial` の組み立て(`fx_trial_query`)を使う。合図と問い合わせの試算は同じ式から出る。最短経路は [7章](fx-live.md)。

## 6.7 値を振る(fx_trial_vary)の段

```mermaid
flowchart LR
  Q["問い合わせ"] --> AU["auto: 何も指定しない時、<br/>規則の数字を名前と範囲に書き出す<br/>fx_trial_auto.rs"]
  AU --> SA["sample: 範囲に散らした点"]
  Q --> GR["格子(vary の全部の組)"]
  SA --> NA["narrow: 良かった場所の周りを<br/>段ごとに狭く<br/>fx_trial_narrow.rs"]
  GR --> RW["1本ごとの行(Rows)"]
  NA --> RW
  RW --> EF["effects: 名前ごと・2つ組の効き<br/>fx_trial_effects.rs"]
  RW --> RO["roll: 前の日々で選んだ値が<br/>後の日々でどうだったか<br/>fx_trial_roll.rs"]
  RW --> CH["chance: 偶然だけでどこまで言えるか<br/>fx_trial_chance.rs"]
```

- **事実**(`vary_rows`、`crates/qrp-qql/src/fx_trial_vary.rs`): 試す本数には上限(`MAX_RUNS`)がある。試算は塊(`BLOCK`)ずつ組み立てて走らせ、済んだら捨てる。同じ足を読む試算は足を1回だけ読む(`briefs`)。1本の試算から残すのは要約の1行(と、`roll`・`chance` が要る時は日ごとの小さな表)だけで、売買の一覧は作らない。
- **事実**: 掃引の中の試算は下見で、長い窓の合計を累積和で求める(`with_running_sums`)。速いが末尾の桁が本番の試算と同じとは限らない。選んだ1本は、単独の `fx_trial` としてもう一度計算する(約束は qql.md 2.11c)。
- **事実**: `roll` と `chance` は、1本ごとの「日ごとの表」から足し算だけで作る。試算をやり直さない。`chance` は全部の試算に同じ日の引き直しを使う(似た売買をする試算は似たまま)。
- **事実**: `effects`・`roll`・`chance` は数字を並べるだけで、良い・悪いの札も閾値も付けない。
- **なぜ**: 本数×売買の一覧を持つとメモリが本数に比例して膨らむ(実測の経緯は qql.md と PR の記録)。1本=1行にして、後の段が要る物だけを日ごとの表で持つ形にした。下見と本番を分けたのは、掃引は場所を探すのが目的で、最後の桁は選んだ後に1回だけ正しく出せば足りるため。

## 6.8 履歴・帳面・結果の持ち方

- **事実**: 結果そのものは保存しない。履歴の1行が問い合わせ・Settings・view・コードの版・結果の digest を持ち、ページ・図・画像が読みに来た時は、その行からもう一度走らせる(`crates/qrp-qql/src/results.rs` の説明、`live_result`)。走らせ直した digest が履歴と同じかを結果に出す。
- **事実**: 1つのページは結果・図の一覧・画像と何度か読みに来るので、最近走らせた結果だけをメモリに持つ(`LIVE`)。件数とバイト数の両方に上限があり(`LIVE_ENTRIES`・`LIVE_BYTES`)、JSON の文字列のまま持つ(解析した値は文字列の数倍になり、上限が持っている量を表さなくなるため)。鍵は「実行の id・コードの版・view の番号・保存済みの分析指標と別置きの系列のファイルの指紋」で、版やデータが替われば走らせ直す。
- **事実**: 図は結果から1回だけ定義を作り、ページと会話の画像が同じ定義を描く(`crates/qrp-qql/src/charts.rs`、`crates/qrp-qql/src/chart_svg.rs`)。
- **事実**: 履歴は足すだけで書き換えない(`crates/qrp-qql/src/history.rs`)。帳面は「数える物」だけの小さな行で、問い合わせの文も結果も持たない。壊れた行は読めない行として数え、数え方を保つ。
- **なぜ**: 結果を保存すると、コードやデータが替わった後に古い数字が正しい顔で出る。行から走らせ直せば、出る数字はいつも今のコードと今のデータの物で、digest が同じかどうかで「前と同じか」も分かる。

## 6.9 ぶつかりうる所と、未確認

- 履歴は足すだけなので、長く使うと大きくなる。数える用途は帳面に移してあるが、履歴そのものを畳む仕組みは無い(消すのは物理削除で、人の操作)。
- 結果を持つ置き場(`LIVE`)はプロセスの中だけにある。Service を入れ替えた直後のページは走らせ直しになる。
- 掃引は `Priority::Batch` で並ぶが、走り始めた1本の試算の途中では譲らない。譲るのは試算と試算の間。
- 未確認: 掃引の途中で view が新しくなった時の扱いを、この章を書く時に読み切っていない(掃引は始めに開いた view を最後まで使う作りに見える。推測)。
- プロバイダーが宣言したデータ(data.md 4.23)を問い合わせから読む口は、まだ無い。

## 6.10 出どころ

`crates/qrp-cli/src/qql.rs`、`crates/qrp-cli/src/explore.rs`、`crates/qrp-qql/src/lib.rs`、`crates/qrp-qql/src/query.rs`、`crates/qrp-qql/src/expr.rs`、`crates/qrp-qql/src/run.rs`、`crates/qrp-qql/src/template.rs`、`crates/qrp-qql/src/benchmark.rs`、`crates/qrp-qql/src/portfolio.rs`、`crates/qrp-qql/src/instruments.rs`、`crates/qrp-qql/src/account.rs`、`crates/qrp-qql/src/exit.rs`、`crates/qrp-qql/src/multiple_testing.rs`、`crates/qrp-qql/src/cross_check.rs`、`crates/qrp-qql/src/fx.rs`、`crates/qrp-qql/src/fx_search.rs`、`crates/qrp-qql/src/fx_shapes.rs`、`crates/qrp-qql/src/fx_trial.rs`、`crates/qrp-qql/src/fx_trial_vary.rs`、`crates/qrp-qql/src/fx_trial_auto.rs`、`crates/qrp-qql/src/fx_trial_narrow.rs`、`crates/qrp-qql/src/fx_trial_effects.rs`、`crates/qrp-qql/src/fx_trial_roll.rs`、`crates/qrp-qql/src/fx_trial_chance.rs`、`crates/qrp-qql/src/history.rs`、`crates/qrp-qql/src/tried.rs`、`crates/qrp-qql/src/results.rs`、`crates/qrp-qql/src/charts.rs`、`crates/qrp-qql/src/chart_svg.rs`。
