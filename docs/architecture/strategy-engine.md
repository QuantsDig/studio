# 5. Strategy の1日ごとの流れと数量エンジン

2026-12-09。約束は [strategy.md](../spec/strategy.md)、[quantity-engine.md](../spec/quantity-engine.md)、[trading.md](../spec/trading.md)、[operations.md](../spec/operations.md)、[practice.md](../spec/practice.md) にある。ここは日本株の Strategy が「式の値」から「注文・約定・現金・保有」になるまでの中の作りと、その理由を書く。式そのものの評価は [evaluation.md](evaluation.md)、為替の Strategy の動かし方は [fx-live.md](fx-live.md) と qql.md(これから)に書く。数字の約束はここに書き写さない。

## 5.1 全体の形

```mermaid
flowchart LR
  script["Strategy script<br/>(保存する文)"] --> lower["script::lower<br/>役割の式へ"]
  lower --> checked["Strategy<br/>(役割ごとに検査済みの式)"]
  checked --> roles["役割の評価<br/>(qrp-dsl、期間ぶん1回)"]
  roles --> area[("一時領域<br/>役割のファイル・資格")]
  area --> facts["日の事実<br/>(エンジンに頼らない分)"]
  facts --> loop["日のループ"]
  loop <--> engine["数量エンジン<br/>(現金・保有・待ちの合図)"]
  loop --> records[("記録の流れ<br/>注文・約定・評価・保有")]
  records --> summary["summary.json<br/>(最後に書く)"]
```

- **事実**: 計算は2つの段に分かれる。前の段は役割(Filter・Entry・Exit・exit1・Selection と、保有を読む式の下にある相場の部分)を、全銘柄・全期間ぶん1回だけ評価してファイルに書く。後ろの段は1日ずつ数量エンジンを進める(`crates/qrp-strategy/src/preview.rs` の先頭の説明)。
- **理由**: 役割の値は現金や保有に頼らないので、先に全部作れて、組(パラメータの値の違い)や窓の間で同じ物を使い回せる。現金と保有に頼る部分だけが日の順にしか進められない。分けると、重い前の段は並べて速くでき、後ろの段は1本の筋で読みやすいまま残る。
- **事実**: 期間ぶんの値はメモリに持たない。役割の値は一時領域のファイルへそのまま書き、日のループはそれを写像して読む。メモリに残るのはエンジンの状態(現金、保有、待ちの合図)と、積み上げ中の合計だけ。

## 5.2 crate と持ち場

| crate・ファイル | 持ち場 |
| --- | --- |
| `crates/qrp-engine/src/lib.rs` | 数量エンジン。1日の判断から注文・約定・現金・保有・評価を作る。式もファイルも知らない |
| `crates/qrp-engine/src/money.rs` | 金額の十進の計算と、分割・併合の比 |
| `crates/qrp-strategy/src/script.rs` | Strategy script を役割の式へ下ろす。診断を script の場所へ戻す |
| `crates/qrp-strategy/src/definition.rs` | 定義の検査。役割ごとに1つの検査済みの式にする |
| `crates/qrp-strategy/src/preview.rs` | Preview の入口。役割の評価、組と窓の回し方 |
| `crates/qrp-strategy/src/facts.rs` | エンジンに頼らない日の事実を、列ごとに先に作る |
| `crates/qrp-strategy/src/day_loop.rs` | 日のループ。エンジンを1日ずつ進め、記録を書く |
| `crates/qrp-strategy/src/position.rs` | 保有を読む Exit・exit1 を、相場の部分と保有の部分に分ける |
| `crates/qrp-strategy/src/area.rs` | 一時領域の形と、詳細の表が読む口 |
| `crates/qrp-strategy/src/report.rs`・`periods.rs` | 記録の流れと積み上げの合計、ドローダウンの期間と年ごとの表 |
| `crates/qrp-strategy/src/ledger.rs` | 台帳の不変条件(約定などから作り直した現金・株数が、エンジンの評価と合うか) |
| `crates/qrp-strategy/src/trading.rs`・`operation.rs` | Paper と運用。Preview を日ごとに進めて記録を足す |
| `crates/qrp-strategy/src/bound.rs`・`replay.rs` | 口座に結び付けた運用の注文の案と、同じ口座の現金を分け合う過去の再現 |
| `crates/qrp-strategy/src/judge.rs` | 今日の判断(最後の観測日1日だけの Preview) |
| `crates/qrp-strategy/src/practice.rs`・`practice_store.rs` | 練習(人が買う候補を選ぶ) |
| `crates/qrp-strategy/src/store.rs` | 保存した Strategy(版ごとに1ファイル、足すだけ) |
| `crates/qrp-strategy/src/fx_script.rs` | 為替の Strategy の script を読む。意味は QQL の `fx_trial` が持つ |
| `crates/qrp-strategy/src/exit_rule.rs` | Exit と exit1 だけを、エンジンを動かさずに1つの建玉について判定する(QQL の `exit_return` が使う)。Preview と同じ検査と、期間ぶん評価する相場の部分・保有を読む部分の分け方 |
| `crates/qrp-strategy/src/dead_branch.rs` | 売りの条件のうち、`exit_return` が追う建玉(1回だけ買い、1段目は半分)では成り立ち得ない枝を見つける(5.13) |
| `crates/qrp-strategy/src/providers.rs` | 取引先ごとの規則(買いの前に注文を出した時に買付余力のどこまでを使うか)。Preview は取引先の Live の注文と同じ数量になる |
| `crates/qrp-strategy/src/run_params.rs` | Paper・練習・QQL が共有する、実行の設定(Settings の記録)とパラメータの値の受け取り |
| `crates/qrp-strategy/src/notice.rs` | 運用が止まった日・買いのなかった日を、運用の記録だけから人に知らせる(判定の語は付けない) |
| `crates/qrp-strategy/src/ndjson.rs` | 1行1JSONの足すだけの記録ファイル。途中で切れた最後の行は、記録されなかったものとして読み飛ばす |
| `crates/qrp-strategy/src/live.rs` | Live の土台(口座の置き場、取引先の能力、買える上限)。取引先は接続しない |
| `crates/qrp-strategy/src/instrument_view.rs`・`crates/qrp-strategy/src/script_reference.rs` | 表示専用の読み取り(銘柄の見出し・検索・前後の終値)、script の説明の表(取説と道具の説明がここから作られる) |

- **事実**: 数量エンジンは別の crate で、式の crate にも Strategy の crate にも頼らない。銘柄は呼び出し側が付けた番号で、その並びが銘柄 ID の並びと同じであることが約束になっている(同点の順と、記録の順を決める)。
- **事実**: 数量エンジンは `#![forbid(unsafe_code)]` で、金額は十進(`Decimal`)で計算する。Data Plane の浮動小数は「往復して同じになる最短の十進」に直してから使う(`crates/qrp-engine/src/money.rs`)。
- **理由**: エンジンを小さく独立させておくと、手計算の例と別の実装との照らし合わせがエンジンだけでできる(verification.md)。

## 5.3 数量エンジンの1日

**事実**(`crates/qrp-engine/src/lib.rs` の先頭の説明)。エンジンは観測した市場の日(session)ごとに、決まった順で4回呼ばれる。

| 順 | 呼び出し | する事 |
| --- | --- | --- |
| 1 | `Engine::open` | 分割・併合を保有に映す。持っていない買いの合図の失効。寄りで売り、次に買いを約定させる |
| 2 | `Engine::close` | その日の終値が分かる |
| 3 | `Engine::decide` | その日の判断(D = その日の 18:00 JST)。次の寄りへ出す注文を決める |
| 4 | `Engine::valuate` | 現金と保有を評価する |

- **事実**: エンジンが持ち続けるのは現金、保有、待ちの合図だけ。保有には判断が読む物(約定の値段、持った日数、持ってからの高値、2段の Exit の段、買った時に取った snapshot)が付く。事実(注文、約定、精算、評価)は作った時にその場で呼び出し側へ返し、エンジンには残さない。
- **理由**: 売りを先、買いを後にするのは、売って空いた現金をその日の買いに回すため。判断を終値の後に置き、約定を次の寄りに置くことで、判断がその日より後の値段を読めない形になる(time.md、signal-order-fill.md)。
- **事実**: 配分(保有の数の上限、1銘柄あたりの予算、買い増し、手元に残す割合)、手数料と税、出来高の上限、買いを出さない日、練習の人の選択は、エンジンを作る時に渡す設定で入る(`Engine::with_allocation`、`Engine::with_fees`、`Engine::with_halted_buys`、`Engine::with_gate` など)。日のループの順は設定で変わらない。

## 5.4 日のループと「日の事実」

**事実**(`crates/qrp-strategy/src/day_loop.rs` の `run_days`、`crates/qrp-strategy/src/facts.rs` の先頭の説明)。

- 期間の日は、役割を最初に評価した時の窓ごとの「ブロック」に分かれる。ブロックの Data Plane のファイルと役割の値は、そのブロックの日を決めている間だけ写像する。
- ブロックの中は `FACT_DAYS` 日ごとの組に分け、組ごとに「エンジンに頼らない事実」を銘柄ごとの1回の読みで作る。中身は、持っても待ってもいない銘柄の判断の1バイト、値段の印、現金の確かめに使う資格のある終値、その日の候補と買う順(Entry の点の高い順、同点は銘柄の順)、その日の合計。
- 日のループは、その日の行を写し、現金と終値を1回なぞって確かめ、1つずつ触るのは候補と、持っている銘柄・待っている銘柄だけ。
- 組どうしは互いに頼らないので、job の空いている枠が次の組を先に作り、日のループのスレッドは今の組でエンジンを進める(`Pipeline`)。

**理由**: 全銘柄×全日のうち、エンジンの状態で答えが変わるのは持っている銘柄・待っている銘柄と、現金が足りない日の候補だけで、ごく一部になる。残りは列のまま先に決めてしまうと、日のループが1日に触る銘柄が少なくなる。先に作った事実とエンジンの状態で答えが食い違わないよう、現金が足りるかどうかがはっきりしない日だけ、エンジンの十進の計算で確かめ直す(`Engine::clearly_affordable`、`Engine::affordable`)。

**事実**: 保有を読む式(`position.*` を読む Exit・exit1)は、保有の欄より下の相場の部分を他の役割と同じく期間ぶん評価して一時領域の列にし、その上の1点ごとの計算だけを、持っている銘柄について日のループの中で行う(`crates/qrp-strategy/src/position.rs`)。QQL の `exit_return` はエンジンを回さずに同じ分け方を使う(`crates/qrp-strategy/src/exit_rule.rs`)。

## 5.5 一時領域

**事実**(`crates/qrp-strategy/src/area.rs`)。Preview は自分だけの置き場(ディレクトリ)へ、できた順に書く。

- 記録の流れは NDJSON で足していく(注文、約定、分割・併合の映し、出来高の上限、評価の推移、保有、寄与、保有を読んだ判断)。
- 役割の値と候補の資格は、日のブロックごとのバイナリのファイル。ブロックの中は銘柄の列が先(lane-major)。
- `summary.json` は最後に書く。これが無い置き場は「途中」で、詳細の表は開かない。
- 詳細の表(注文、約定、判断、保有、銘柄ごとの合計)は、終わった置き場のファイルを読むだけで、計算し直さない。

**理由**: 途中で止まった Preview と終わった Preview をファイル1つで見分けられる。画面と API は同じ置き場の同じ値を読むので、表ごとに数字がずれない。

## 5.6 組と窓(値を振る実行)

**事実**(`crates/qrp-strategy/src/preview.rs` の `preview_sets`・`preview_windows`・`preview_window_sets`)。

- 組が複数ある時、対象の銘柄と候補の資格は1回だけ作る。役割は全部の組を1回の通しで評価し、パラメータを値に置き換えた正規形が同じ式の節は1回だけ計算する。他の組がもう書いた役割のファイルは、書き直さずにリンクで置く。
- 窓が複数ある時、役割は期間ぶん1回書き、窓ごとの日のループがそれを読む。
- 組ごとの日のループ(保有、判断、約定)は組の物で、他の組の結果に頼らない。だから1つだけで動かした時と同じ結果になる。
- 一緒の評価ができない時(断られる役割がある、暦が決まらない)は、組を1つずつ動かす。それぞれが、1つだけで動かした時と同じ断り方になる。
- メモリの上限は2つある。同時に動く日のループが読むブロックの大きさの合計(`SET_LOOP_BYTES`)と、1回の通しの評価が銘柄ごとに持ち越す状態の大きさ(`PASS_STATE_BYTES`)。どちらも超える分は、同時の本数を減らすか通しを分けることで収め、値は変えない。

**理由**: 組の数でメモリが増えない形にしないと、値を多く振る実行が重い job の上限(`AGENTS.md` 6節)を超える。分け方を変えても値が同じであることは、上限を小さくして動かす試験で確かめる(`crates/qrp-strategy/tests/sweep.rs`、`crates/qrp-strategy/tests/rolling.rs`)。

## 5.7 Preview・Paper・運用・今日の判断は同じ計算

| 入口 | 中の作り | 出どころ |
| --- | --- | --- |
| Preview | 期間ぶんの役割の評価と日のループ | `crates/qrp-strategy/src/preview.rs` |
| Paper | 開始日からその日までの Preview を進めるたびに行い、新しい日ごとに記録へ1行足す | `crates/qrp-strategy/src/trading.rs` |
| 運用(仮の口座) | Paper と同じ進め方を、運用の記録と置き場に対して行う | `crates/qrp-strategy/src/operation.rs` |
| 今日の判断 | 最後の観測日1日だけの Preview。役割は派生 store の状態から続きを計算する | `crates/qrp-strategy/src/judge.rs` |
| 練習 | 人の選択を入力にした Preview。答えの無い日で止まる | `crates/qrp-strategy/src/practice.rs` |

- **事実**: Paper と運用は別の計算を持たない。進めるたびに同じ `preview` を開始日から動かすので、同じ条件のバックテストとビットまで同じ結果になる。記録(`journal.ndjson`)は足すだけで書き直さない。後の実行が、記録済みの日を同じに再現しなくなった時(取り直した日、別の版)は、新しい行がそれを言う(trading.md 4.2)。
- **理由**: 「試算では良かったが運用の計算は別物だった」を作りで起こせなくするため。運用の専用の経路を速さのために足すと、この保証が試験頼みになる。
- **事実**: 進める処理はプロセスをまたいで1つずつ(`tradings/advance.lock`、`operations/advance.lock`)。最新の置き場の入れ替えは名前の付け替え2回で、間で止まった時は次の時に戻す(`crates/qrp-strategy/src/trading.rs` の `keep_area`)。
- **事実**: Strategy に従う運用は、判断の日ごとにどの版で動くかを先に記録(`versions.ndjson`)してからその日を動かす(`crates/qrp-strategy/src/follow.rs`)。版が替わっても、保有・まだ約定していない注文・エンジンの状態はそのまま渡る(`preview_versions`)。版どうしは同じ構造でなければ断る。
- **事実**: 設定の変更は足すだけの記録(`settings.ndjson`)で、次の判断の日から効き、過去へは戻らない。

## 5.8 口座に結び付けた運用

**事実**(`crates/qrp-strategy/src/bound.rs`、`crates/qrp-strategy/src/replay.rs`)。

- 計算が先で、口座が後に付いていく。毎日、運用の定義をそのまま動かした結果(双子)が次の寄りに出す注文を示し、実際に出す案は、それを「本当に持っている物(約定の台帳)」と「本当に使える現金」で直した物になる。
- 売りは本当に持っている分だけ。買いは双子の買いそのままで、その日に約定しなかった買いを後から追わない。双子が持っていて本当は持っていない物は「差」として残るだけ。
- 人が保留した買いは次の日にもう一度案に出る。見送った買いは出ない。
- 同じ口座の現金を複数の運用が分け合う場合の過去の再現は、運用ごとの双子(それぞれの割り当てからの Preview)を先に作り、日ごとに売りは全部、買いは優先の順に現金の範囲で通す。

**理由**: 口座の実際の約定で計算の側を書き換えると、同じ条件のバックテストと比べられなくなる。計算は条件だけで決まる物として残し、口座との違いは差として見せる。

**注意**: ここが作るのは注文の「案」まで。実際の注文は人が画面で押した時だけ出る(orders.md、これから)。

## 5.9 台帳の不変条件

**事実**(`crates/qrp-strategy/src/ledger.rs`)。終わった置き場について、約定・分割や併合の映し・上場廃止の精算だけから日ごとの現金と株数を作り直し、エンジンが評価した値(評価の推移と保有の記録)と合うかを確かめる。ファイルを1行ずつ1回読むだけで、メモリは持っている銘柄の数に比例する。Preview・Paper・運用のどの置き場にも使える。

**理由**: エンジンの中の状態と、外に出した記録が別々にずれる不具合を、エンジンとは別の短い計算で見つけるため。

## 5.10 壊れ方と止まり方

- **事実**: 役割の値が分からない時の扱い(買わない、止める、Null として持ち越す)は欠損の理由ごとに決まっていて、日の事実を作る時に1バイトへ畳む(`crates/qrp-strategy/src/facts.rs` の `carried_as_null`)。理由の一覧は evaluation.md。
- **事実**: 止める要求は日の境で効く。止まった Preview の置き場には `summary.json` が無い。
- **事実**: 縮退した日(買いを出さない日)は呼び出し側が日付を渡す。その日は売りはいつもどおり決め、買いの役割の値は読まず、待ちの買いは取り消す。日ごとの実行と期間ぶんの実行に同じ日付を渡せば、結果はビットまで同じ(`preview_halted`)。

## 5.11 確かめ方

| 見る事 | 試験 |
| --- | --- |
| エンジンの規則(約定、手数料と税、張り付き、精算、別ロット) | `crates/qrp-engine/tests/engine.rs`、`tax.rs`、`limit_day.rs`、`settlement.rs`、`lots.rs`(同じディレクトリ) |
| 日の事実を先に作る道と、1点ずつ決める道が同じ結果か | `crates/qrp-strategy/tests/dayloop.rs`(`qrp_strategy::decide_cell_by_cell` で切り替える) |
| 組・窓の分け方で値が変わらないか | `crates/qrp-strategy/tests/sweep.rs`、`crates/qrp-strategy/tests/rolling.rs`、`crates/qrp-strategy/tests/windows.rs` |
| Paper・運用が Preview と同じか | `crates/qrp-strategy/tests/trading.rs`、`crates/qrp-strategy/tests/operation.rs` |
| 台帳の不変条件 | `crates/qrp-strategy/tests/ledger.rs` |
| メモリの山 | `crates/qrp-strategy/tests/preview_peak_rss.rs` |

## 5.13 段のある Exit(`exit1`〜`exit4`)と別ロット

**事実**(`crates/qrp-engine/src/lib.rs` の `Allocation`、`stage_lots`・`first_stage_lots`、[known-limits.md](../spec/known-limits.md) R55・R56・R57、2026-12-20)。

- 段は最大4つ(`exit_stages`)。`position.stage` は売った段の数で、エンジンは次の段だけをその日に判定し、1日に売る段は1つ。各段の売る単元数は「最初の買いの単元数 × その段の割合(`exit1_ratio`・`exit_more_ratios`、省略は半分)」の切り捨てで、保有の単元数 − 1 が上限。0 になる段は発火せず、その段で止まる。
- 買い増しを別のロットにする実行(`AddBuy::Lots`、売り切るまでに最大 `MAX_LOTS` = 64 ロット)でも、1段目(exit1)は保有に1つで、古いロットから売る(R56)。Exit はロットごとの `position.*` で判定し、同じ日は Exit > 上場廃止 > exit1 > 買い の順。取引の数え方は、保有を始めてから売り切るまでを1つ(R55)。
- script の `exit2`〜`exit4` は、各段の条件を `position.stage == k` で守った**1つの `exit1` の式**へ下ろされる(`crates/qrp-strategy/src/script.rs`、`crates/qrp-strategy/src/definition.rs` の `exit_more_ratios`)。前の段を書かずに次の段を書くと `STRATEGY_EXIT_STAGE_ORDER` で断る。
- **`exit_return` は1段目だけを追う**(qql.md の `exit_return`、6.5)。2段目以降は売らないので、2段目以降のある Strategy を `exits.<名前>.strategy` に渡すと `QQL_INVALID_QUERY` で断る。式を直接書いた出口・1段の Strategy では、`position.stage` は exit1 を売る前が 0、売った後が 1 にしかならない。`dead_branch.rs` は、この世界で成り立つ段の無い条件(例: exit1 の中の `position.stage >= 1`)を見つけ、`crates/qrp-qql/src/exit_notes.rs` が「断る」ものと、値を変えず応答の `exit_notes` に載せるもの(`position.bars_held` が最後の判定日より後、`position.lots`、`position.entry_price` と `position.first_entry_price`、`position.snap.<名前>` の不明件数)を分ける(R57)。
- **確かめ方**: `crates/qrp-engine/tests/engine.rs`・`lots.rs`、`crates/qrp-strategy/tests/stages.rs`・`lots.rs`・`stage_golden.rs`、`crates/qrp-qql/tests/exit_direct_stage.rs`・`exit_notes.rs`。

## 5.14 終日売買が止まった日(2020-10-01、K37)

**事実**([known-limits.md](../spec/known-limits.md) K37)。取引所が終日売買を止めた日(2020-10-01 の1日だけが知られている)は、全銘柄に価格行が無く、その後に行がある営業日として暦にだけ残る。東証は、売買停止までに受け付けた注文を翌日以降の売買へ引き継がなかった(K37 の【事実】、東証の発表)。

- **エンジン**: 日のループが、全銘柄に価格行が無く、あとに行がある営業日を、日の事実(`facts.totals`)と、行のある最後の日(`rows_through`)から判定して `SessionQuotes::with_halt` に渡す(`crates/qrp-strategy/src/day_loop.rs`)。エンジンは `Quotes::market_halted` が真の日に、その日より前に出した保有銘柄の売り・買い増しを始値で取り消し(`cancelled`)、次の判断は次の営業日の終値で出す(`crates/qrp-engine/src/lib.rs`)。持っていない銘柄の買いは行が無いので、そのまま失効する。
- **エンジンを通らない道**: `instruments` の速い道(`crates/qrp-qql/src/instruments.rs`)と `exit_return`(`crates/qrp-qql/src/exit.rs`)は、`View::market_days`(日足に行のある日を一度だけ数える。`crates/qrp-data/src/store.rs`)で同じ判定をして、持ち越す売りを捨てる。
- **確かめ方**: `crates/qrp-strategy/tests/preview.rs` の `a_sell_decided_before_a_day_nobody_traded_is_not_carried_over_it`、`crates/qrp-qql/tests/instruments.rs` の `a_sale_decided_before_a_session_nobody_traded_on_is_not_carried_alike_by_both_paths`、`crates/qrp-qql/tests/exit.rs` の `exit_return_over_a_session_nobody_traded_on_is_the_previews_round_trip`。

## 5.12 出どころ

`crates/qrp-engine/src/lib.rs`、`crates/qrp-engine/src/money.rs`、`crates/qrp-strategy/src/lib.rs`、`crates/qrp-strategy/src/preview.rs`、`crates/qrp-strategy/src/day_loop.rs`、`crates/qrp-strategy/src/facts.rs`、`crates/qrp-strategy/src/blocks.rs`、`crates/qrp-strategy/src/area.rs`、`crates/qrp-strategy/src/position.rs`、`crates/qrp-strategy/src/exit_rule.rs`、`crates/qrp-strategy/src/dead_branch.rs`、`crates/qrp-strategy/src/exit_rule.rs`、`crates/qrp-strategy/src/trading.rs`、`crates/qrp-strategy/src/operation.rs`、`crates/qrp-strategy/src/follow.rs`、`crates/qrp-strategy/src/bound.rs`、`crates/qrp-strategy/src/replay.rs`、`crates/qrp-strategy/src/judge.rs`、`crates/qrp-strategy/src/ledger.rs`、`crates/qrp-strategy/src/practice.rs`、`crates/qrp-strategy/src/store.rs`、`crates/qrp-strategy/src/script.rs`、`crates/qrp-strategy/src/fx_script.rs`。
