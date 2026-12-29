# 外部照合（構造のみ）: Entry点灯の定義・出力形式・取引の規則・RunSpec

式の関数の値の照合（合成の足だけ、2026-12-08）は9章にある。1〜8章は構造の照合である。

エンジンとは独立に作った照合器（本体のcrateに依存しない別実装）で、同じ入力から「Entryが点灯する（日, 銘柄）の集合」と「全部買いの取引一覧」を作り、エンジンの出力と突き合わせる。**構造だけ**を照合する。価格・費用・税・株数・残高などの数値は照合の対象にせず、各crateの単体テストで固定する（ユーザー決定 2026-11-10）。照合器が正しいとは仮定せず、食い違いは仕様書に照らして人が裁定する。

**実装の範囲**（2026-11-13、A9の6）: この文書は形式と規則を決める。本体側の口はそろっている: RunSpecを返す口（`POST /api/strategies/runspec`、strategy.md 6章）、Data Planeの価格系の書き出し（`qrp export-lake`）、エンジン側の `entry_lit/v1`・`trades/v1` の書き出し（`qrp cross-check-emit`）、差分の要約（`qrp cross-check-diff`）。照合器そのもの（`run --runspec …`）は別の実装である。3章の例（RunSpec・小さな価格データ・手で出した答え）と、その答えを本体の `instruments` が再現することは、`crates/qrp-qql/tests/cross_check.rs`・`crates/qrp-strategy/tests/runspec_examples.rs` が確かめる。

## 1. 画面と操作

画面はない。運用手順は次のとおりである（人またはCIが行う。AIはデータを直接読まない）。

1. RunSpec（3章）を取り出す（`POST /api/strategies/runspec`）。
2. Data Planeの価格系を書き出す（`qrp export-lake`。形は2章）。
3. 照合器を `run --runspec <path> --lake <dir> --out <dir>` で走らせ、`entry_lit/v1` と `trades/v1` を出す。
4. エンジン側の出力と比べ、差分を「照合側のみ」「エンジンのみ」に分けて、件数と先頭N件の（日, 銘柄, どの条件か）を出す。AIに渡るのはこの要約だけである。

エンジン側の出力と比べは本体のコマンドで行う（2026-11-13、A9の6-C）:

- `qrp cross-check-emit --runspec <file> [--instruments <id,id,...>] [--out <dir>]`: RunSpecから `entry_lit.ndjson`（6.1）と `trades.ndjson`（6.2）を書く。`instruments` の経路を**銘柄ごとに**たどる（費用なし・現金なし・枠なし。`trace` を使い、クエリを走らせる経路には何も足していない）。書き出し先の既定は `QRP_HOME/exports/engine-<日付>`（空か存在しないディレクトリだけ）。出力は派生したJ-Quantsのデータなので、書き出しの注意（2章）と同じ。読むのは公開済みのviewだけ。
- `qrp cross-check-diff <照合側のdir> <エンジンのdir> [--limit n]`: 件数、片方だけにある(日, 銘柄)、片方だけにある取引、同じ鍵で売りが違う取引を、先頭n件（既定20）とともにJSONで出す。日付と銘柄は完全一致で比べ、数値は見ない。**AIに見せてよいのはこの要約だけ**。
- 速さ（合成データ、リリースビルド、2026-11-13の測定）: 400銘柄×420営業日で1.6秒・常駐メモリ59MB（【推測】全銘柄約4,000×約1,300日なら桁として分〜十数分、メモリは取引の件数で増える。本番では未測定）。

## 2. 入力: 照合器が読むもの

- **RunSpec**（3章）。
- **Lakeの書き出し**（価格系だけ）。Data Planeの relation（[data.md](data.md#3-出力data-planeのrelation)）の列名と意味のまま、1行1JSONで出す（NDJSON）。照合器が読むのは `daily_market`・`daily_adjustment`・`calendar`・`classification` の4つ（例4だけは `delisting_notices` を、例5だけは `supervision_events` を加える）で、調整・欠損の計算は照合器がやる。書き出しは行を並べるだけにする。例は `docs/spec/cross-check/fixture/` にある。
- 日付は観測市場日（`YYYY-MM-DD`）。`instrument_id` は `"JP_" + code先頭4文字`。
- **書き出しコマンド**（2026-11-13、`qrp export-lake [--to <日付>] [--instruments <id,id,...>] [--out <dir>]`）: 公開済みのviewを読むだけで、Data Planeには何も書かない。`--to` までの全行（既定は全部。照合器は期間より前の暖機の行を要るので期間の初めでは切らない）を、1行ずつ書く（メモリは行数で増えない）。`daily_market` は価格のある日だけ、`daily_adjustment` は係数の行（価格のない日も含む）、`calendar` はデータのある最初の日から、`classification` は列を全部、`delisting_notices`・`supervision_events` は列を全部（ない版では空）。fixtureと同じ列名・値で、fixtureにない列（`turnover`・`scale_category`・`margin_code`・`reason`）が付くことがある。書き出し先の既定は `QRP_HOME/exports/lake-<日付>`（空か存在しないディレクトリだけ。あるものは上書きしない）。**書き出したファイルはJ-Quantsのデータの複製**で、私的利用に限り、リポジトリ・共有フォルダ・クラウドに置かず、J-Quantsを解約したら削除する（書き出し先の `README.txt` に同じ文を書く）。人またはCIが実行し、AIには照合器の差分の要約だけを見せる（AIがデータを直接読まない）。

## 3. RunSpec（`runspec/v1`）

1回の実行を再現するのに必要なものを1枚のJSONにまとめる。形式は次のとおりである。

| 項目 | 内容 |
| --- | --- |
| `format` | `"runspec/v1"` |
| `strategy` | `{"id", "version"}`（Strategyの版） |
| `build_id` | 本体のbuild id |
| `settings` | 期間 `from`・`to`、`markets`（import文の `markets` と同じ）、`price_band`（import文の `price` の帯 `{min, max}`〔円。片側が開いていればその側はnull〕。帯がなければnull。例の4本は帯がないので省いてあり、省かれていればnullと読む）、`parameters`、`max_positions`（保有銘柄数の上限。1以上の整数、`null` は上限なし。**省略できない**。2026-11-19に定義から移した）。`markets`・`price_band` が `definition.declarations` のimport文と食い違えばRunSpecの誤り |
| `before` | 展開前: `script`（Strategy script）と、呼ぶFeatureの `features`（名前・版・ソース） |
| `definition` | **展開後の定義**。照合器が読むのはここだけ: `declarations`・`filter`・`entry`・`selection`・`exit`・`exit1`・`exit_signal`・`exit_threshold`・`entry_threshold`・`exit1_ratio`（[strategy.md](strategy.md)の `Definition`。2026-11-15まで `minimum_purchasable_lots`、2026-11-19まで `max_positions`・`max_position_ratio` もあった。runspec にそれらの項目が残っていても読み飛ばす。保有銘柄数の上限は `settings.max_positions`） |

`before` は人が読むための参考で、照合器は使わない。`definition` が `before` を展開した結果と一致することは、`runspec_examples` のテストが確かめる。`entry` が空文字のときは、点数を書かないEntryである（`entry_threshold` は1。strategy.md 4.1）。

### 3.1 例（5本）

4本とも `docs/spec/cross-check/runspec/` にあり、同じ小さなデータ（4章）を使う。期間は 2024-06-03〜2024-06-24、`markets` は111、`parameters` は `{"w": 3}`、`build_id` は `"example"`。

**例1: フラットなExit**（保有状態を読まないExit。**最初に照合する対象**）

```
$w: 3
import primary jquants.equity.daily as s
universe(market_in(111))
entry(s.close < rolling_mean(s.close, $w) * 0.98)
exit(s.close > rolling_mean(s.close, $w))
```

展開後: `filter` = `s.close < rolling_mean(s.close, $w) * 0.98`、`entry` = ``（空）、`exit` = `s.close > rolling_mean(s.close, $w)`、`entry_threshold` = 1。（点数を書かない `entry(...)` の条件は `filter` になる。）

**例2: 変数・Featureの呼び出し・parameter**

```
$w: 3
import primary jquants.equity.daily as s
universe(market_in(111))
weak = dip(s, N=$w)
entry(weak)
exit(rebound(s, N=3))
```

Feature `dip` は `s.close < rolling_mean(s.close, $N) * 0.98`、`rebound` は `s.close > rolling_mean(s.close, $N)`（どちらも `$N` の既定は3）。展開後: `filter` = `(s.close < rolling_mean(s.close, $w) * 0.98)`、`exit` = `(s.close > rolling_mean(s.close, 3))`。変数 `weak` は使う場所に置き換わり、Featureの呼び出しは本文を括弧で包んで展開され、引数 `N=$w` はStrategyの `$w` に、`N=3` は3になる。**例1と同じ答えになる**（展開が正しいことの確認に使える）。

**例3: `if` を含む**

```
$w: 3
import primary jquants.equity.daily as s
universe(market_in(111))
avg = rolling_mean(s.close, $w)
entry(s.close < avg, score = if(s.close < avg * 0.95, 0.9, 0.6), threshold = 0.5)
exit(s.close > if(avg > s.close, avg * 1.02, avg * 1.01))
```

展開後（変数 `avg` は括弧つきで置き換わる）: `filter` = `s.close < (rolling_mean(s.close, $w))`、`entry` = `if(s.close < (rolling_mean(s.close, $w)) * 0.95, 0.9, 0.6)`、`exit` = `s.close > if((rolling_mean(s.close, $w)) > s.close, (rolling_mean(s.close, $w)) * 1.02, (rolling_mean(s.close, $w)) * 1.01)`、`entry_threshold` = 0.5。

**例4: 上場廃止の通知**（例1と同じ定義。入力に `delisting_notices` を加える）

定義は例1と同じ。`JP_1301` に、2024-06-14 から使える通知（決定日 06-13、廃止日 06-28）がある。点灯の集合は例1と同じで、取引だけが変わる（7章9）。

**例5: 監理銘柄**（例1と同じ定義。入力に `supervision_events` を加える）

定義は例1と同じ。`JP_1301` に、2024-06-07 から使える監理銘柄（確認中）の指定と、2024-06-18 から使える解除がある（`fixture/supervision_events.ndjson`）。点灯の集合は例1と同じで、取引だけが変わる（7章10）: 06-13 の点灯では買わず、06-14 の買いがなくなる。06-07 に買った保有は監理の間も売られず、Exitで 06-11 に売る。06-21 の点灯は解除後なので 06-24 に買う。

## 4. 小さな合成データと手で出した答え

`docs/spec/cross-check/fixture/` に3銘柄・16営業日（2024-06-03〜06-24）がある。

| 銘柄 | 市場 | 含まれるもの |
| --- | --- | --- |
| `JP_1301` | 111 | 普通の値動き。一字の日・欠けた日なし |
| `JP_1302` | 111 | 2024-06-07 の価格行がない（買いの約定日に始値がない）。06-11 は一字の日で、始値=高値=安値=終値=235 が制限値幅の上限（基準値段 185 の幅 50）に張り付く（買いの約定日が一字）。06-19 は一字で 150 が下限（基準値段 230 の幅 80）に張り付く（売りの約定日が一字） |
| `JP_1303` | 113 | `markets 111` に入らない。例1・2・3のどれでも点灯・取引が出ない |

日ごとの終値は fixture の `daily_market.ndjson` にある。4つの例の答えは `docs/spec/cross-check/expected/` にある（`<例>.entry_lit.ndjson`、`<例>.trades.ndjson`）。答えは、エンジンとは別の素朴な手順書き（日ごとに「開き→保有のExit判定→閉じ→点灯の判定」）で出し、`crates/qrp-qql/tests/cross_check.rs` で本体の `instruments` の出力と一致することを確かめてある。

答えの読み方の例（例1）:

- `JP_1301` は 06-06 に点灯し、06-07 の始値で買い、06-10 の終値でExitが真になり、06-11 の始値で売る。06-13 に点灯して 06-14 に買い、06-18 に売る。06-21 に点灯して 06-24 に買い、期間の終わりまで保有する（`open: true`）。
- `JP_1302` は 06-06 に点灯するが、06-07 に価格行がないので買いは**取り消され**、保留されない。06-10 に点灯するが、06-11 が上限の一字の日なので買いは**取り消される**（4.2a）。06-13 に点灯して 06-14 に買う。06-18 のExitの売りは、06-19 が下限の一字の日なので**約定せず**、その日の終値でExitを判断し直すと偽になり、売りは取り消される。次に06-21 のExitで 06-24 に売る。

## 5. Entry点灯の定義

銘柄 i と判断日 D（`from` ≤ D ≤ `to`）について、次の3つがすべて真のとき、(D, i) は **Entry点灯** とする。

1. **母集団**: D の universe（[population.md](population.md)の規則1・2・4・4b・5・6〔と7〕）に i が入る。価格（D の終値）が有限で正である。
2. **Filter**: 書いていなければ真。書いていれば、D のFilterの値が有限で0でない（true）。値が算出不能（unknown）のときは真としない。
3. **Entry**: D のEntryの値（score）が有限で、Strategyの閾値以上。点数を書かないStrategyは score が常に1、閾値1なので、母集団（とFilter）を通る全ての日が点灯する。算出不能のときは真としない。

点灯の条件に**含めないもの**（ユーザー決定 2026-11-10: 保有中も除外しない）: 保有中か・未約定の買いがあるか、Exitの成否（Exitが真の日も点灯する）、選別（Selection）、順位、枠（`max_positions`）、予算・最低単元数（規則8）、現金、上場廃止の通知（規則9）・監理銘柄（規則10）（どちらも候補資格だけの規則。点灯の集合は通知・指定で変わらず、取引だけが変わる。7章9・10）。

- 点灯の日付は**判断日 D**（約定日 D+1 ではない）。期間の最終日 D が点灯していても、期間内に約定日がないので取引は作られない。点灯の集合には入る。`from` より前の暖機の日は集合に入れない。
- 「点灯」は買いの候補（strategy.md 4.3）とは別の概念である。候補は、点灯に加えて、候補資格（規則8・9）・Exitがtrueでないこと・選別・事前選択を要する。
- 廃止の規則は `instruments` に入った（2026-11-10）。点灯は母集団・Filter・Entryだけで決め、通知・監理銘柄の指定は点灯に含めない（取引の規則は7章9・10）。

## 6. 出力形式

### 6.1 点灯の集合 `entry_lit/v1`

NDJSON（1行1JSON）。要求したときだけ作る。1行目はヘッダ:

```
{"format": "entry_lit/v1", "strategy": {"id", "version"}, "parameters": {…}, "from": "YYYY-MM-DD", "to": "YYYY-MM-DD", "threshold": number, "build_id": "…", "view": …}
```

2行目以降: 期間の**観測市場日ごとに1行**（点灯がない日も書く）、`{"date": "YYYY-MM-DD", "universe": 件数, "lit": ["JP_1301", …]}`。`lit` は `instrument_id` の昇順、`universe` はその日の母集団の銘柄数（診断用。比べるのは `lit`）、日付の昇順。

比べ方: (date, instrument_id) の集合として完全一致。照合器は、診断のために母集団・Filter・Entryの3条件の真偽を別に出せるようにする（比較には使わない）。

### 6.2 全部買いの取引一覧 `trades/v1`

NDJSON。1行が1取引: `{"instrument_id": "JP_1301", "buy_date": "YYYY-MM-DD", "sells": [{"date": "YYYY-MM-DD", "all": true}], "open": false}`。

- `buy_date`: 買いの約定日（判断日の次の観測市場日）。`sells`: 売りの約定日。exit1（1段目）があれば `all: false` の行を先に、最後の全数売りを `all: true` とする。未売却は `sells` に `all: true` がなく、`open: true`。
- 並びは `instrument_id`、`buy_date` の昇順。取引の鍵は (`instrument_id`, `buy_date`)。
- 比べ方: 鍵の集合の一致と、各鍵の `sells`（日付と `all` の列）と `open` の一致。数値は見ない。

## 7. 全部買い（`instruments`）の取引の規則

照合器が従う、現行動作の記述である（根拠は各仕様）。

1. **1銘柄に同時に持つポジションは1つ**。保有中、または買い約定待ちの銘柄の点灯は買いにならない。追加買いはない。
2. **買いの約定**: 判断日 D に、保有も買い待ちもない銘柄が点灯していれば、D の次の観測市場日の始値で買う。その日に始値がない（価格行がない・始値が0以下か有限でない）ときは、**買いは取り消され、保留されない**。銘柄は次の判断日からまた点灯の対象になる。
3. **売りの約定**: Exit（または exit1）が真になった判断日 D の次の観測市場日の始値で売る。その日に始値がなければ、**売りは保留され、始値のある次の日に約定する**。
4. **一字の日**（[quantity-engine.md](quantity-engine.md#42a-約定できない日制限値幅の張り付きと出来高の上限) 4.2a）: 約定日の足が一字（始値=高値=安値=終値）で、買いは始値が制限値幅の上限以上、売りは下限以下のとき、その日は約定しない。**買い**は2と同じく取り消され、保留されない。**売り**は保留を外し、その日の終値でExitを判断し直す（真なら次の日の始値で売り、偽なら売りは取り消される）。基準値段は、買い=判断日の（調整前の）終値、売り=保有の最新の既知終値。**分割・併合のある約定日には換算が要る**: `instruments` が持つ価格は調整後なので、基準値段は `最新の既知の調整後終値 × (約定日の未調整の始値 ÷ 約定日の調整後の始値)` とする（買いも売りも同じ式。調整後の始値に対する未調整の始値の比は、約定日の累積の調整係数の逆数である。実装は instruments.rs の `stuck_at_limit`。quantity-engine.md 4.2a）。係数が1の日は調整後終値のまま。この文書の合成データの係数はすべて1なので、換算を要する例は含まない。値幅はJPXの表（quantity-engine.md 4.2a の表）による。出来高の上限は `instruments` の直接の経路に掛けないので、取引一覧に影響しない。
5. **同日の売りと買い**: 売りの約定日の朝に銘柄は未保有に戻る。その日（売りの約定日）の終値で点灯していれば、次の観測市場日に買う。再エントリーの最短は、売りの約定日の翌営業日の始値。同じ始値で売って買い直すことはない。
6. **Exit が真の日に未保有の銘柄**: Exit が保有状態を読まない（フラットな）とき、Exit が真の判断日には買わない（strategy.md 4.3）。保有状態を読むExitのときの扱いは、2つの経路を並べて確かめていないので、**最初の照合はフラットなExitに限る**。
7. **exit1**: 1段目の売り（`all: false`）では保有は残り、その後も1銘柄1ポジションのまま。
8. **期間の終わり**: 期間末に保有しているポジションは `open: true`。売りが保留中のままでも同じ。上場廃止・長い停止で価格行が途切れた保有も、売りを作らず `open` のまま（通知のある廃止は9で売るか、売れなかったものは9(c)で精算する）。

9. **上場廃止の通知**（規則9。2026-11-10〜。通知の形は [data.md](data.md#411-上場廃止の通知delisting_notices) の `delisting_notices`）: 銘柄 i の通知が判断日 D に使える（`usable_from` ≤ D で、その時点の最新の行が有効）とき、(a) D の点灯は買いにならない（新規の買いは作らない。点灯の集合には入る）、(b) 保有中で D に価格行がある銘柄は、D の終値で全数売りに決め、D の次の観測市場日の始値で売る（Exit が同じ D に真なら Exit の売りで同じ日になる）。保有に D の価格行がなければ決めず、価格行のある最初の日に決める。売りが一字の日（4）で約定しなければ、翌日の判断で通知がまだ使えるのでまた売りに決める。例4（`runspec/4-delisting-notice.json`）は、`JP_1301` に 2024-06-14 から使える通知がある: 06-14 に買った保有は 06-14 の終値で売りに決まり、06-17 の始値で売る（通知がなければ 06-18）。06-21 の点灯では買わない。入力に `delisting_notices`（`fixture/delisting_notices.ndjson`）を加えるのは例4だけで、例1〜3の入力には含めない。 (c) **精算**（2026-11-10〜。quantity-engine.md 4.6a）: 保有している銘柄 i に D の価格行がなく、D に使える通知が廃止日を持ち、廃止日が D 以前のとき、保有は D に最後の既知の終値で全数売れたものとして取引を閉じる（売りの日は D、価格は最後の既知の終値。手数料・slippageなし。取引の損益は、同じ保有を期末まで持ち越したときの評価と同じ）。閉じた取引は `open: false`。廃止日が期間の終わりより後、または廃止日の分からない（通知のない）保有は、従来どおり `open` のまま。【未確認】この規則の外部照合の例はまだない（9(a)(b)の例4と、本体の単体test〔`crates/qrp-qql/tests/instruments.rs`〕が見ている）。
10. **監理銘柄**（規則10。2026-11-10〜。指定・解除の形は [data.md](data.md#411-上場廃止の通知delisting_notices) の `supervision_events`）: 銘柄 i が判断日 D に監理銘柄（確認中・審査中）に指定されている（`usable_from` ≤ D の最新の事象が指定で、解除でない）とき、D の点灯は買いにならない（点灯の集合には入る）。**保有は売らない**（売るのは整理銘柄の指定。9）。規則9が先に当たるので、通知が使える日は9のとおり。例5（`runspec/5-supervision.json`）は、`JP_1301` に 2024-06-07 から使える指定と 2024-06-18 から使える解除がある: 06-13 の点灯では買わず（例1の 06-14 の買いがなくなる）、06-07 に買った保有は 06-11 にExitで売り、06-21 の点灯は解除後なので 06-24 に買う。入力に `supervision_events`（`fixture/supervision_events.ndjson`）を加えるのは例5だけ。

## 8. 未決

1. （実装済み: `qrp cross-check-emit`。評価の途中に口は足さず、`trace` を銘柄ごとに回すので、通常の実行の速さは変わらない。）
2. （実装済み: RunSpecを返す口 `POST /api/strategies/runspec`、Data Planeの価格系の書き出し `qrp export-lake`。）
3. 保有状態を読むExitの未保有の扱い（7章6）。
4. 出来高の上限（食い違い: 出来高が1単元未満の日の買いだけ、直接の経路とエンジンを通す経路で食い違う。quantity-engine.md 4.2a）。

## 9. 値の照合（式の関数の値）

- **指示**（ユーザー 2026-12-08: テストのプランを作り、Codex に書かせて比較する形にする。一気には無理でも少しずつ進める。同梱したい feature は、やっておきたいと思う。きっかけは、同じ値だけが並ぶ窓で `rolling_zscore` などが丸めの残りを返していた件）: 1〜8章の照合は構造だけを比べる。この章は、式（[dsl.md](dsl.md)）の関数の**値**を、エンジンとは独立に書いた照合器の答えと比べる。対象は合成の足だけで、実データは使わない。試算・約定・費用の数値は、これまでどおり各crateの単体テストの範疇である。

### 9.1 置き場と持ち主

`docs/spec/cross-check/values/` に置く。

| ファイル | 持ち主 | 中身 |
|---|---|---|
| `fixture/daily_market.ndjson`・`daily_adjustment.ndjson`・`calendar.ndjson`・`classification.ndjson` | エンジン側の試験が作る | 2章と同じ形の合成の足。8銘柄（`JP_1301`〜`JP_1308`）、80観測市場日。価格は10進1桁までの数 |
| `cases.json` | 人が書く | `[{"name", "source"}]`。`source` は分析指標の式の全文。許容を広げる case だけ `tolerance`（1e-9 以上 1e-6 以下）と `reason`（広げる理由）を持つ（9.3 の3） |
| `engine.ndjson` | エンジン側の試験が作る | エンジンの答え（9.2） |
| `checker.ndjson` | 照合器が書く | 照合器の答え（同じ形。数の書き方は違ってよい） |

- **既定**: エンジン側の試験は `crates/qrp-dsl/tests/values_cross_check.rs`（`scripts/check.sh` に入る）。合成の足を作ってData Planeに取り込み、`export_cross_check` の書き出しが `fixture/` と、`cases.json` の式を評価した答えが `engine.ndjson` と、1バイトも違わないことを確かめる。関数の値が変われば `engine.ndjson` の差分として見える。作り直すときは `QRP_CROSS_CHECK_WRITE=1` を付けてこの試験を回す。
- **既定**: 同じ試験が `checker.ndjson` を9.3の決まりで `engine.ndjson` と比べ、食い違いが0であることを確かめる（2026-12-08 から `checker.ndjson` は必ずある）。`cases.json` か `fixture/` を変えたら、照合器を走らせて `checker.ndjson` を作り直す（照合器が古いままだと、行かセルの数が合わずに試験が落ちる）。照合器を走らせるのは答えを作り直すときだけで、普段の検査は照合器なしで回る（`proofs/pit/oracle.tsv` と同じ持ち方）。
- 合成の足の並び（銘柄ごと）: 毎日動く／全日同じ値（2進数で割り切れない値）／同じ値が続いて1日だけ動き、後で段が上がる。出来高0の日がある／価格の行がない日がある／途中から始まる／途中で終わる／1:2の分割と同じ終値の繰り返し／大きな値（約10万円）に小さな段（0.1円）と長い同じ値。
- 値の水準は約10万円までにする（2026-12-08）。水準が段の1億倍（約1,000万円に0.1円の段）になると、`ema(x, 12) - ema(x, 26)` のような式そのものが倍精度で9桁を保てず、9.3の幅を本体の誤りでなくても超えるためである。
- 期間は31番目の観測市場日から最後まで（その前の30日は窓が読む履歴）。

### 9.2 答えの形（`values/v1`）

1行が1つの式×1銘柄。行の順は `cases.json` の順、その中で `instrument_id` の昇順。

```json
{"case": "rolling_std_20", "instrument_id": "JP_1302", "cells": [0.0, 0.0, "INCOMPLETE_WINDOW"]}
```

`cells` は期間の観測市場日の順で、値が分かる日は数、分からない日は理由コード（dsl.md 6節の表の名前）の文字列。

### 9.3 比べの決まり

1. 行の有無と `cells` の長さは一致する。
2. 「分かる／分からない」の位置は完全に一致する。
3. 両方で分かるセルの値は `|a − b| <= 1e-9 × max(1, |a|, |b|)`。case が `tolerance` を持つ時は、その case のセルだけ 1e-9 の代わりにその値を使う（`reason` が要る。2026-12-21、検証担当とオーナーの決定: `feature_wt1`・`feature_wt2` を 1e-7。割る式 `(tp−ema)/ema(|tp−ema|)` が分母の小さい足で入力の丸めを約1e3倍にし、JP_1308 〔約98,765円・刻み0.1円〕で相対 3.7e-8 まで出る。本体は素朴な f64 の計算とビットまで一致し、分数で厳密に計算した値との誤差は本体が最大 3.1e-8、照合器が 5.2e-10。fixture は変えず、ほかの case は 1e-9 のまま）。
4. 両方で分からないセルの理由コードも一致する（2026-12-08 から。最初の照合で理由の食い違いが0だったので、数えるだけの扱いから上げた）。
5. 出すのは件数と、食い違ったセルの（式、銘柄、日の位置、両方の値）だけ。良し悪しのラベルは付けない。

### 9.4 照合器の作り方（独立性）

- 照合器に渡すのは、仕様書の固定した版の写し（dsl.md・data.md・time.md・population.md・この文書）、`fixture/`、`cases.json` だけ。エンジンのソースと `engine.ndjson` は渡さない。
- 本体のcrateに依存しない別のcrateとして、本体のリポジトリの外で書く。
- **既定**（2026-12-08）: 入力の数は、fixtureの10進の文字をまず倍精度（binary64）に読み、その値をそのまま分数にする（Data Planeの列は倍精度で持つ。10進のまま分数にすると、`9876543.2 − 9876543.3` のような差がエンジンと 1e-9 ほど食い違う。エンジンの誤りではなく入力の表し方の差である）。
- **既定**（2026-12-08）: 数は分数（分子・分母とも任意の桁の整数）で厳密に計算し、平方根・対数・指数だけ最後に浮動小数で取る。素直に浮動小数で書いた別実装はエンジンと同じ丸めの癖を持ち、「窓の値がすべて同じなら分散は0」のような性質の間違いを見逃すためである。速さは求めない。
- 仕様が曖昧な所は推測で埋めず、照合器の `ambiguities.md` に書く。食い違いは仕様に照らして人が裁定し、照合器をエンジンに合わせにいかない。

### 9.5 範囲と未決

- 今の `cases.json`（134式。2026-12-08 の58式に、2026-12-14 に A3・A4・A7・A8 を狙う17式〔`a3_*`〜`a8_*`〕、2026-12-21 に同梱の分析指標〔`samples/features/`〕72本のうち59本を `feature_*` として足した）: 関数の58式は 点演算、`lag`・`difference`・`pct_change`、窓の関数（`rolling_mean`・`rolling_sum`・`rolling_min`・`rolling_max`・`wma`・`rolling_std`・`rolling_mean_abs_dev`・`rolling_zscore`・`rolling_rank`・`rci`）、`rolling_corr`・`rolling_beta` と `_when`、`ema`・`wilder_mean`、`cumulative_*`、`bars_since`・`value_when`・`min_since`・`max_since`・`mean_since`、`if`、三値の論理。
- まだ入れていない: 銘柄をまたぐ関数（`rank`・`mean`・`group_*`・`top_n`）、`adj_*` の欄、`swing_*`（Lean の模型との突き合わせが [verification.md](verification.md) にある）、`knn_*`、`random`、決算・信用などの欄、為替の足、同梱する分析指標のうち13本（出力が市場の `bm_*` 7本と `market_cap_return20`: 照合の口が銘柄ごとの出力だけのため。期間の前に30観測より長い履歴が要る `momentum_skip`・`beta_vs_market`・`corr_vs_market_lag`・`near_52w_rank`・`volatility60_rank`）。fixture に `turnover`・`market_cap` が無いので、`feature_turnover_mean`・`feature_turnover_surge`・`feature_amihud`・`feature_market_cap_rank` は理由コードだけの照合になる。
- 照合器（2026-12-08）: Codex が書いた Rust の別crate（std だけ、分数で計算）。渡したのは9.4の物だけ。23,200セルで、分かる／分からない・値・理由コードの食い違いは0。ソースは本体のリポジトリの外に置く。全件に約39分かかった（分数の桁が伸びるため。2026-12-09 の速度直しの後は約11秒）。2026-12-19 に117式で作り直した（46,800セル）。2026-12-19 の照合で `feature_wt1`・`feature_wt2` が食い違い、同じ値が続く足は本体を直し、JP_1308 の悪条件の丸めは9.3の3の許容で扱う。
- そこまでの経過: 最初の答えは212セルが食い違った。内訳は、照合器が入力を10進のまま読んだ差（9.4の決まりを足した）、合成の足の水準が倍精度の桁を超えていた分（9.1で約10万円に下げた）、`rolling_corr`・`rolling_beta` の桁落ち（エンジンの誤り。`mean(v²)−mean(v)²` の形をやめて直した、dsl.md 5節）。
- 照合器が挙げた仕様の曖昧さ（`ambiguities.md` A1〜A8）と扱い。照合器はどれもエンジンを見ずに読みを決め、その読みで食い違いが0だった。

| 番号 | 曖昧だった所 | 照合器の読み | 扱い |
|---|---|---|---|
| A1 | `wma` の「窓に欠損のある日は値を出さない」と6節の「欠損日は飛ばして詰める」 | 6節に従う | dsl.md の `wma` の行を直した |
| A2 | 平方根などの後に続く四則 | 平方根の結果の倍精度の値を分数に戻して続ける | 照合器の作り方の話。9.4のまま |
| A3 | `ZERO_DENOMINATOR`・`DOMAIN_ERROR` の優先は、入力に既にある理由だけか、その場で生じる理由もか | 入力の理由を先に合わせ、入力が分かる時だけ新しい理由を判定する | 2026-12-14 に `a3_*` の式を足して照合。照合器の読みと食い違い（7セル）、エンジンの読み（その場で生じる理由も優先）に文を合わせた（dsl.md 6節） |
| A4 | `_when` の condition が致命的な理由で分からない日 | 理由を問わず飛ばす。condition が false でも x・y に致命的な理由がある観測は窓に残す | 2026-12-14 に `a4_*` の式を足して照合。condition が致命的な理由の日で食い違い（86セル）。ユーザー決定でエンジンの読み（窓に残す）に文を合わせた（dsl.md 5節）。condition false の日の x・y は食い違い0 |
| A5 | zscore・相関の平方根の位置 | 同値な式を分数で作り最後に平方根 | 照合器の作り方の話 |
| A6 | `value_when` で true の日の x が分からない時 | その理由を次の true まで持つ | 文は5節のとおり。追記なし |
| A7 | `start` より前のイベント関数の理由 | `start` の前は `INCOMPLETE_PREFIX`、後でイベントが無ければ `NO_EVENT` | 2026-12-14 に `start` を期間の途中に置いた `a7_*` の式で照合、食い違い0 |
| A8 | `*_since` の区間の中の欠損日 | 行のない日は `MISSING_ROW`、戻った日に持っていた理由 | 2026-12-14 に `a8_*` の式で照合、食い違い0 |

- 2026-12-14（第2回、75式・30,000セル）: A3・A4・A7・A8 を狙う17式を足した。A3・A4 の食い違いは文を直した後、照合器を作り直して0にする。照合器は新たに A10〜A13 を挙げた。
