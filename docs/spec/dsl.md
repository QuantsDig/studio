# DigScript（式の文法・型・関数・欠損理由）

DigScriptはFeature（[feature.md](feature.md)）とStrategy（[strategy.md](strategy.md)）が共有する式言語である。

**名前**（ユーザー決定 2026-12-07）: この言語の正式な名前は **DigScript**（配布名 Quants Dig Studio の Dig から）。短い呼び名は `dig`。それまでは名前がなく「DSL」「式の言語」と呼んでいた。画面・取説・MCPの説明・この仕様は DigScript と書く。中の識別子と保存の形は変えない: crate `qrp-dsl`、このファイルの名前 `dsl.md`、診断のcode `DSL_…`、保存したStrategy・分析指標の形はそのまま（codeはHTTP APIとMCPの形の一部で、名前を付けただけでは変えない）。DigScriptのファイルの拡張子は今は無い（scriptはStrategyの定義の中に保存する）。拡張子 `.dig` は、ワークフローエンジン Digdag の定義ファイルが同じ拡張子を使う（エディタが Digdag の YAML として開く）ので、ファイルに書き出す口を作る時に改めて決める（**未決**）。
ユーザーが「Feature DSL v3」と呼ぶものを、このDigScript（Featureの `input` 宣言、Strategyの `import` 宣言、`$` parameter）として扱う（**未決**: この対応で正しいかの確認）。

## 1. 画面と操作

DigScriptそのものの画面はない。分析指標画面とStrategy画面の式editorで、次を行う。

| 操作 | 入力 | 出力 |
| --- | --- | --- |
| 入力しながらの診断 | source | 診断の一覧（code、日本語message、source上の位置span） |
| 補完・関数Help | なし、または入力途中のsource | 使える入力interfaceとfield、保有の状態 `position` のfield、関数の一覧（日本語の説明・引数・短い例）。候補の元はチェッカーの表から作る: 関数は `Function::ALL`、`equity_bar` のfieldは `EQUITY_BAR_FIELDS`（チェッカーもこの表を引く）、`position` のfieldは `PositionField::NAMES`。Helpに無い・表に無い名前が出ないよう、テストで一致を確かめる（ユーザー要望 2026-11-07: 入力補完の候補に漏れがないように） |
| 解析 | source | 診断、出力の型、parameter宣言の一覧、名前・説明の下書き、式のoutline（node種別・関数・引数とspan） |

- 意味の正本はbackendの解析である。画面側のparserは入力補助にだけ使う。
- **既定**: `draft` / `validate` / `explain` / `inspect` / `resolve` は1つの「解析」APIにまとめる。

## 2. 文法

```text
source         := parameter_line* (input_line+ | import_line+) carry_line* expression EOF
carry_line     := "carry" identifier "=" expression "from" expression NEWLINE   (FXの足の式だけ。3章「FXの足」)
parameter_line := "$" identifier ":" scalar_literal NEWLINE
input_line     := "input" ["primary"] alias ":" interface_id NEWLINE   (Feature)
import_line    := "import" ["primary"] asset_id "as" alias [restriction] NEWLINE     (Strategy)
restriction    := (markets | sectors | scales | price)+                 (各1回まで・順不同。primaryだけ。Featureのinputは QQL の `inputs` だけ)
markets        := "markets" market_code ("," market_code)*
sectors        := "sectors" sector33_code ("," sector33_code)*
scales         := "scales" scale_word ("," scale_word)*
price          := "price" [number] ".." [number]                        (円。下限・上限のどちらかは書く)
market_code    := "111" | "112" | "113"
sector33_code  := 東証33業種コード（4桁。"0050" … "9050"）
scale_word     := "core30" | "large70" | "mid400" | "small1" | "small2"
data_field     := alias "." identifier
parameter_ref  := "$" identifier
identifier     := [A-Za-z_][A-Za-z0-9_]*
```

- Featureで `import` を書けば `DSL_FEATURE_IMPORT_NOT_ALLOWED`、Strategyで `input` を書けば `DSL_INPUT_NOT_ALLOWED`。
- 演算子の優先順位（弱い順）: `|` < `&` < 比較（`< <= > >= == !=`、連鎖不可） < `+ -` < `* /` < 単項 `- !`。`!a > b` は `DSL_NOT_PRECEDENCE` で拒否し、`!(a > b)` と書くよう案内する。
- 関数引数は位置またはnamed。重複・未知・順序不正は拒否する。関数名と引数名（直後が `=`）はalias参照ではない。
- 括弧・引数の入れ子は64段まで、ASTの深さは256段まで。超えたら `DSL_NESTING_TOO_DEEP`。
- `$Day:20` は `Int`、`$th:0.5`（小数・指数表記）は `Number`、`true` / `false` は `Bool` の宣言になる。未宣言・重複・未使用・型違い・非有限値は拒否する。値を与えるとき、`Number` の宣言には整数も渡せる（`Number` に上げる。JSONの書き手は `2.0` を `2` と書くため）。逆の、`Int` の宣言に小数を渡すのは型違い（`Int` に上げたいときは宣言を `$k:2.0` と書く）。Preview・Trading・QQL `portfolio` の `parameters` と `grid` で同じ。**Boolのparameterと `true` / `false` は定数のCondition**（2026-11-20、要望: 条件を色々入れておいて parameter で選べる Strategy にしたい。系列のscopeを持たず、`!`・`&`・`|`・`if`・`entry(…)` の引数にConditionとして書ける。例: `!$f | c.close > 100`、`if($f, a, b)`）。定数どうしの比較（`$k == 1`）と、定数のConditionの `!`・`&`・`|` は定数に畳む（値は0か1）。式の出力そのものは系列でなければならない（定数だけの式は `DSL_TYPE_MISMATCH`）。数値はConditionにならない（`!1`、`$k | c`）。
- 開始引数（`start=`）には `first` も書ける（ユーザー要望 2026-11-03: 取得データの先頭などを、メンテし続けるのは厳しい）。データの暦の先頭から、関数の入力が読める最初の営業日を1観測目とする（`wilder_mean(difference(c.close, 1), 14, start=first)` なら2営業日目）。データの開始が違う環境でも同じ定義で動く。データの最終日を指す指定は置かない（日が進むと過去の値が変わり、先読みになるため）。データより前の日付を黙って先頭に丸めることもしない（書いた起点と違う値になるため。`DSL_INVALID_START` のまま）。
- 開始引数（`start=`）に限り、日付literal（例 `start="2025-01-06"`。その日の00:00 UTC）またはoffset必須のISO timestamp literal（例 `start="2025-01-06T00:00:00Z"`）を使える。timezoneを省いたtimestampは拒否する。それ以外の文字列literalは使えない。日付だけの形は2026-10-24に足した（それまでは拒否。日付と00:00 UTCのtimestampは同じ正規形・digestになる）。
- 任意コード・ループ・I/O・ファイルパス・コメントは書けない。
- 診断codeは次の名前を使う（`DSL_UNRECOGNIZED_TOKEN`、`DSL_UNEXPECTED_TOKEN`、`DSL_EXPECTED_TOKEN`、`DSL_EXPECTED_EXPRESSION`、`DSL_EMPTY_EXPRESSION`、`DSL_INVALID_NUMERIC_LITERAL`、`DSL_NONFINITE_LITERAL`、`DSL_DUPLICATE_PARAMETER`、`DSL_INVALID_PARAMETER_DECLARATION`、`DSL_PARAMETER_TYPE`、`DSL_PARAMETER_NONFINITE`、`DSL_UNDECLARED_PARAMETER`、`DSL_UNUSED_PARAMETER`、`DSL_INVALID_PARAMETER_REFERENCE`、`DSL_MALFORMED_INPUT`、`DSL_MALFORMED_IMPORT`、`DSL_INPUT_REQUIRED`、`DSL_IMPORT_REQUIRED`、`DSL_MULTIPLE_PRIMARY`、`DSL_PRIMARY_REQUIRED`、`DSL_DUPLICATE_IMPORT_ALIAS`、`DSL_IMPORT_ALIAS_COLLISION`、`DSL_UNKNOWN_INTERFACE`、`DSL_UNKNOWN_ASSET`、`DSL_UNUSED_IMPORT`、`DSL_UNKNOWN_NAME`、`DSL_UNKNOWN_ASSET_FIELD`、`DSL_BARE_RECORD_ASSET`、`DSL_UNKNOWN_FUNCTION`、`DSL_DUPLICATE_ARGUMENT`、`DSL_ARGUMENT_ORDER`、`DSL_INVALID_ARGUMENTS`、`DSL_TYPE_MISMATCH`、`DSL_UNIT_MISMATCH`、`DSL_SCOPE_MISMATCH`、`DSL_INVALID_WINDOW`、`DSL_NEGATIVE_LAG`、`DSL_INVALID_BOUNDS`、`DSL_INVALID_PARAMETER`、`DSL_NONFINITE_CONSTANT`、`DSL_INVALID_START` ほか本書に挙げたもの）。
- **既定**: 式の先頭が `名前 = ...`（名前付きの途中式）なら `DSL_NAMED_EXPRESSION`「名前付きの途中式（`名前 = ...`）は書けません。式に直接書いてください」とする。途中式の名前付けは作らない。
- **後知恵の関数**（2026-11-19）: 名前が `hindsight_` で始まる関数は判断日より後の値を読む。DigScriptの関数はすべて因果的で、これは持たない。`chart(…)` の文が式の最も外側から外して処理する（strategy.md §2.2）。それ以外の式（役割・Feature・QQL）に書くと `DSL_HINDSIGHT_NOT_ALLOWED`（`DSL_UNKNOWN_FUNCTION` ではなく、売買に使えるのは確定版〔確認遅れ k の谷・山〕と案内する）。
- **既定**: `DSL_UNKNOWN_FUNCTION` のmessageには、編集距離（隣接の入れ替えを1とする）が2以下の関数名があれば最も近い1つを「`名前` のことですか」と添える。
- **既定**（2026-12-18、検証のAI目線の評価の実例 `pct_chg`・`s.nonexistent`）: 編集距離2以下の関数が無いとき、書いた名前（4文字以上）が、ちょうど1つの関数の名前を縮めたもの（その文字が順に並んでいる。`pct_chg` と `pct_change`）なら、その関数を「のことですか」と添える（2つ以上に当たる名前には添えない）。どちらよりも先に、ほかの道具での呼び名を見る（2026-12-18、同じ評価の実例 `rolling_avg`。名前まるごと: `sma`・`rma`・`stdev`・`highest`・`lowest`・`shift`・`diff`・`change`・`roc`・`cumsum`・`cummax`・`barssince`・`valuewhen`・`zscore`。`_` で区切った語: `avg`・`average`→`mean`、`stdev`・`stddev`・`sd`→`std`、`highest`→`max`、`lowest`→`min`、`correlation`→`corr`、`cum`→`cumulative`、`moving`→`rolling`。`syntax.rs` の `NAMED_ELSEWHERE`・`WORDS_ELSEWHERE`。`sma` は綴りでは `wma` に近いが `rolling_mean` を添える）。綴りの近さで見る編集距離は名前の長さで決める（2文字までは0、3〜4文字は1、5文字以上は2。`sd` に `if` を添えていたため。`sd`・`std` は呼び名の表で `rolling_std`）。候補が無く、名前が数字で終わる時（`ema_20`・`ma25`）は「期間などの数は名前に付けず引数に書きます」と、数字の前の名前が指す関数（`ema`、呼び名の表で `rolling_mean`）を添え、指す関数が無ければ保存した分析指標の呼び方の形を添える。よく知られた指標の名前で、ここの関数でないもの（`rsi`・`atr`・`macd`・`adx`・`dmi`・`cci`・`stoch`・`bb`・`bbands`・`obv`・`mfi`・`vwap`。`syntax.rs` の `INDICATORS`）には、綴りの近い関数を添えず（`rsi` に `rci` を添えていた）、「組み込みの関数ではありません。保存した分析指標にあれば `rsi(入力, 引数名=値)` で呼べます（無ければ式で書きます）」と言う（`rsi14` も同じ）。同じ名前の分析指標が保存してあれば、呼び出しは先に展開されるのでこの診断にならない。`equity_bar` の知らないfield（`DSL_UNKNOWN_ASSET_FIELD`）のmessageには、編集距離2以下のfield（近い順に5つまで）を「近い名前: 」と添え、末尾に使えるfieldの名前を全部並べる（`fx_bar` は前から全部並べている）。画面が読む診断（`/api/strategies/analyze`・Previewの誤り・`/api/features/analyze`）は、この並びをmessageから外して `known_fields`（名前の配列）に入れる（2026-12-18: 約100個の名前が並ぶと、他の診断が画面の外へ押し出されるため。`Diagnostic::known_fields`）。MCPの `strategy_check` は、近い名前がある診断からは `known_fields` を外す（全部の名前は `help` にある。画面が読むAPIは変えない）。QQLの誤りは文だけなので、近い名前が無い時は並びを文に残し、近い名前がある時は並びを外す（2026-12-18、同じ評価「知らないfieldのたびに全部の名前が返って長い」。近い名前が手がかりで、全部の名前は `strategy_check` の `help` にある。`qrp_dsl::brief_of_fields`、`QqlError::new`）。QQLの `agg` の式で知らない列を読んだ時（`QQL_INVALID_EXPRESSION`「列 … はありません」）は、その問い合わせの列（`let` と `measure`。為替は足の式の列と測る列）の名前を並べる。
- **既定**: 診断は1つ目で止めず、source全体の診断を集めて返す。型が決まらなかった部分式から派生する診断は重ねて出さない。spanは文字（Unicode scalar）単位の `[start, end)`。
- **既定**: 定数だけの部分式（literalとparameter）は解析時に計算する。非有限になれば `DSL_NONFINITE_CONSTANT`。定数と系列の加減算・比較では、定数は相手の単位を持つ（`c.close > 0` は可）。
- **既定**: 式の出力（root）は数値またはConditionの系列でなければならない（定数だけの式、業種キーそのものは `DSL_TYPE_MISMATCH`）。

## 3. 入力

| Feature interface | Strategy asset | field |
| --- | --- | --- |
| `equity_bar` | `jquants.equity.daily` | `open`、`high`、`low`、`close`（`Price<JPY>`）、`volume`（`Volume`）、`adj_open`、`adj_high`、`adj_low`、`adj_close`（`AdjustedPrice<JPY>`）、`adj_volume`（`AdjustedVolume`）、`adjustment_factor`（`Ratio`）、`turnover`（売買代金、円）、`market_cap`（時価総額、円）（ともに `Price<JPY>·Volume`）、`topix100`・`loanable`（Condition）、決算短信の `sales`・`op`・`np`・`f_sales`・`f_op`・`f_np`（円、`Price<JPY>·Volume`）、`eps`・`f_eps`・`bps`・`div`・`f_div`（`Price<JPY>`）、`eq`・`ta`・`cfo`・`cfi`・`cff`・`cash_eq`（円、`Price<JPY>·Volume`）、`accounting_standard`・`consolidated`・`restated`（`Ratio`。上の「決算短信の自己紹介」）、`roe`・`sales_yoy`・`op_yoy`・`np_yoy`・`op_vs_forecast`・`np_vs_forecast`・`f_op_rev`・`f_np_rev`（`Ratio`）、`disclosed`（Condition）、`earnings_in`（`Ratio`。次の決算発表予定日までの日数）、`earnings_in_sessions`（`Ratio`。同じ予定日までの営業日数）、`earnings_in_1q`・`earnings_in_2q`・`earnings_in_3q`・`earnings_in_fy`（`Ratio`。その区分の予定日までの日数）、`next_period`（`Ratio`。次の予定日が何Qか。1〜3は1Q〜3Q、4は本決算）、`last_period`（`Ratio`。直近に公表された決算が何Qか。同じ符号）、`margin_short`・`margin_long` ほか信用取引残高の12個（株は `Volume`、金額は円）と `margin_age`（`Ratio`。下の「信用取引残高」）、日々公表信用取引残高の `alert_short`・`alert_long` ほか数値15個、公表理由の6個（`Condition`）、`alert_regulation`・`alert_age`（`Ratio`。下の「日々公表信用取引残高」）、空売り残高報告の `short_pos_ratio`・`short_pos_holders`・`short_pos_age`（`Ratio`）・`short_pos_shares`（`Volume`。下の「空売り残高報告」）、指数の `topix_open`・`topix_high`・`topix_low`・`topix_close` と `sector_index_open`・`sector_index_high`・`sector_index_low`・`sector_index_close`（`Ratio`。下の「指数」）、`sector_code`（`Ratio`。33業種のコード）と業種別空売りの `sector_sell_ex_short`・`sector_short_restricted`・`sector_short_other`（円）・`sector_short_age`（`Ratio`。下の「業種別空売り」）、`market_code`（`Ratio`。市場区分のコード） |
| `sector33` | `jquants.classification.sector33` | `value`（業種キー。bare aliasで参照できる） |
| `usdjpy` | `boj.fx.usdjpy` | `rate`（ドル円、`JPY/USD`。市場scope） |
| `fx_session` | （なし。QQLの `search` の `inputs` だけ） | `open`（9:00のドル円）、`close`（東証の引けの時刻のドル円）（ともに `JPY/USD`、市場scope） |

- `primary` はちょうど1件必須（例外は下の集約Featureと、`usdjpy` だけを読むFeature）。primaryの銘柄集合が出力の対象になる。
- primaryを持たないFeatureは、Group／Marketの集約（`sum`、`count`、`mean`、`group_*`）を少なくとも1つ含む場合だけ認める。
- 未知のinterface・asset・alias・fieldと、未参照の宣言は拒否する。
- 分類（業種キー）は、観測日を含む有効期間の行で銘柄ごとに一意に決める。

### ドル円（`usdjpy`）
- 値はData Planeの `fx_usdjpy`（日本銀行 FXERD04、東京市場 ドル・円 スポット 17時時点。[data.md](data.md#47-ドル円日本銀行-fxerd04)）。市場で1つの値で、銘柄の式に使うとすべての銘柄に同じ値を配る（`c.close / fx.rate`）。
- **見える日（先読みの規則）**: 判断日Dの式が読むのは、暦（[data.md](data.md#44-暦)）でDの2営業日前の値（`USDJPY_DELAY_SESSIONS = 2`、`crates/qrp-dsl/src/eval.rs`）。理由: 17時の値は判断（終値の後）より遅く、日本銀行の公表はおよそ2営業日後のため、当日や前日の値は日次の判断の時点で手元にない（2026-10-23の観察で21日まで）。**既定**（2026-10-25、案。未決で、「当日の値」に決まれば0にする）。
- 2営業日前の日が暦の先頭より前なら `MISSING_ROW`、その日の行がない（未取得・未公表）なら `MISSING_ROW`、日本銀行の休日（値がnull）なら `MISSING_VALUE`。補完しない。履歴関数は他の欠損日と同じく飛ばす。
- primaryにできない（`DSL_INVALID_PRIMARY`）。`usdjpy` だけを読むFeatureはprimaryなしで認める（市場scopeの出力）。fieldは `rate` だけ（他は `DSL_UNKNOWN_ASSET_FIELD`）。単位 `JPY/USD` は価格と足し引きできない（`DSL_UNIT_MISMATCH`）。
- この入力は母集団を絞らない（どの銘柄もその日に観測されたとみなす）。
- **未決**（2026-10-25）: 公表が3営業日以上遅れた日。今の作りでは、その日の日次（Trading・派生storeのバッチ）は `MISSING_ROW` で判断し、後で全期間を流し直すと値が入るため、日次と全期間の結果が一致しない。案は「日次の時点で無かった値は、その判断日には欠損として固定する」と「遅れを3営業日にする」。Macで実際の公表時刻を確かめてからユーザーが決める。
- 既知の制約: 履歴関数の遡り（§7）は市場のlaneでは営業日、銘柄のlaneでは日足の行で数え、ドル円の欠けた日を数えない。期間の初めの近くでドル円の休日が窓に入ると、その日の値が `INCOMPLETE_WINDOW` になることがある。[推測] 日本銀行と東証の休日はほぼ重なるため、まれ。

### 日中2点のドル円（`fx_session`、2026-11-24）
- 目的: 東証が開いている間の為替の動きを、日本株の検索の軸（`regime`・条件）に使う（依頼）。日本銀行の17時の値（`usdjpy`）は2営業日遅れで、当日の動きを表せない。
- 値: 判断日Dごとに2点。`open` は D の9:00（日本時間）、`close` は D の東証の引けの時刻（2024-11-01までは15:00、2024-11-05からは15:30。`CLOSE_1530_FROM`、`crates/qrp-dsl/src/eval.rs`）のドル円。Data Planeの1分足（`fx_bar_m1` の `USD_JPY`。[data.md](data.md#413-fxの1分足fx_bar_m1)）から読むときに作り、保存しない。
- 1点の決め方（`View::fx_levels`）: その時刻に始まる1分足があれば、その始値のBIDとASKの中値。なければ、その時刻の前5分以内に始まる最後の足の終値の中値。それもなければ `MISSING_ROW`（補完しない）。その時刻より後の足は読まない。高値・安値・ニューヨークの終値は持たない。
- **見える日**: どちらもDの引けまでに決まる値なので、Dの日足と同じくDの判断で読める（遅らせない）。
- 使える場所: QQLの `search` の式（`let`・`where`・`group_by` など、問い合わせの `inputs` で書く式。`Program::compile_query`）だけ。Feature・Strategy・`instruments`・`portfolio` など他の式に書くと `DSL_FX_SESSION_ELSEWHERE`。理由: 1分足は出どころの規約で外に出さない運用で（[qql.md](qql.md) 2.9）、保存したFeatureやStrategyに入ると、派生store・運用・LAN の入口に値が流れるため。この入力を書いた問い合わせは、FXの足と同じ入口だけが受ける（qql.md 2.9）。
- primaryにできない（`DSL_INVALID_PRIMARY`）。fieldは `open` と `close` だけで、aliasだけでは読めない（`DSL_UNKNOWN_ASSET_FIELD`）。単位は `JPY/USD` で、株価と足し引きできない（`DSL_UNIT_MISMATCH`）。比（`fx.close / fx.open - 1`）や過去との比較（`pct_change(fx.close, 1)`）は書ける。この入力は母集団を絞らない。
- 通貨ペアは `USD_JPY` だけ（**既定**。他のペアは依頼が出たら足す）。規約と近似は known-limits の R35。

### FXの足（`fx_bar`、2026-11-24）
- 通貨ペア1つの足の列（1本の系列）を読む入力。使えるのはQQLの `fx_search`（[qql.md](qql.md#210-fxの足の式と条件fx_search2026-11-24)）だけで、宣言は `input primary m: fx_bar` に固定する（`fx_search` が付ける）。Feature・Strategy・`search` などの日本株の式では宣言できない（`DSL_FX_BAR_ELSEWHERE`）。日本株の式から為替を読む道は、次の段（為替を日次に畳んで市場の値として読む）で別に作る。
- field（`crates/qrp-dsl/src/check.rs` の `FX_BAR_FIELDS`）: `open`・`high`・`low`・`close`（中値。`open`・`close` はBIDとASKの平均（BIDとASKが 1e-7 の格子の10進なら、その10進の平均に最も近い値。2026-12-25。それまでは `(bid + ask) / 2` の足し算で、4分の1ほどの組で1 ulp違い、`m.close > 150.124` のような定数との比べが丸めで決まった。指値の基準 `from = mid`・`fx_bars` の `mid_close`・形の `last_close` も同じ値）。`high`・`low` は、スプレッドだけが広がった分を除いた中値の高値・安値で、`fx_shapes`・画面の中値の足と同じ出し方〔`FxBars::middle`、[qql.md](qql.md) 2.11b、known-limits K21〕。2026-11-29から。それまではBIDとASKの高値〔安値〕どうしの平均で、同じ式でもスプレッドの広がる足のまわりで値が変わる）、`bid_open`・`bid_high`・`bid_low`・`bid_close`、`ask_open`・`ask_high`・`ask_low`・`ask_close`、`spread`（終値の ASK − BID）。ここまでの単位は `Price<FX>`（通貨ペアの値。円の価格 `Price<JPY>` とは足し引きできない）。`minutes`（その足を作った1分足の本数）、`weekday`（1＝月〜7＝日）、`hour`（0〜23）、`minute_of_day`（0〜1439）、`london_hour`・`london_minute_of_day`・`new_york_hour`・`new_york_minute_of_day`（下）は整数、`gotobi`・`month_end`・`jp_business_day` は条件。時刻と日付は足の始まりの日本時間で、`gotobi`・`month_end` の定義は qql.md 2.9（祝日を見ない。known-limits R32）。`jp_business_day`（2026-11-24、要望。仲値のない日を標本から外す用途）は、足の始まりの日本時間の日が、Data Planeの暦（[data.md](data.md#44-暦)。東証の営業日、半日立会の日を含む）で営業日なら true、休業日なら false。暦にない日（暦の最初の日より前、取得した最後の日より後）は `MISSING_ROW` で、休業日とはしない。Data Planeに暦が1行も無い時（日本株を取得していない人。2026-12-08）は、東証の営業日の規則（土日・祝日・年末年始、[time.md](time.md) 6章。2000〜2099年）で答える。暦が1行でもあれば規則では補わない（暦のある人の値は変わらない）。規則の暦は臨時の休場（システム障害の日など）と、規則の外の営業・休業を知らないので、その日は実際と違う答えになる（known-limits R32）。祝日を見た5・10日は `m.gotobi & m.jp_business_day` と書く（5の倍数の日が祝日のときに前の営業日へ繰り上げることはしない。R32）。東証の暦なので、銀行の営業日とは12月31日（東証は休み、銀行は営業）だけ違う。`base_rate`・`quote_rate`（2026-12-06）は、その入力の通貨ペアの2つの通貨（`USD_JPY` なら base が USD、quote が JPY。`eurusd.base_rate` は EUR）の中央銀行の政策金利（年率%、単位のない数）で、足の始まりの日（UTC）に読める値（[data.md 4.16](data.md)。行の `known` の日から読み、次の行まで前の値が続く）。金利差は `m.base_rate - m.quote_rate`。金利のファイルが無い・その日に読める行が無い・政策金利が無い期間は `MISSING_ROW`。スワップ（取引会社が付ける額）ではない（known-limits R39）。`swap_buy`・`swap_sell`・`swap_days`（2026-12-06）は、GMOコインがその通貨ペアに出すスワップ（買い建玉・売り建玉それぞれの額と付与日数。額は1万通貨あたり、単位のない数として読む）で、足の始まりの**日本時間の日付**の行を、足の始まりの日（UTC）までに `known` になったものだけ読む（[data.md 4.18](data.md)）。スワップのファイルが無い・その日付の行が無い・まだ `known` でない足は `MISSING_ROW`（前の日の値で埋めない）。額が `swap_days` 日分の合計か1日分かは確かめていない。試算の損益にスワップは入らない（known-limits R34・R41）。`base_cot_<列>`・`quote_cot_<列>`・`base_cot_prev_<列>`・`quote_cot_prev_<列>`・`base_cot_age`・`quote_cot_age`（2026-12-07）は、CFTC の建玉報告（Commitments of Traders、先物だけ、枚数。[data.md 4.21](data.md)）で、その入力の通貨ペアの基準通貨・相手通貨それぞれの先物の報告を読む（米ドルはドル指数 `DXY` の報告。`USD_JPY` なら base が DXY、quote が円の先物）。`<列>` は `open_interest`（総建玉）、`noncomm_long`・`noncomm_short`・`comm_long`・`comm_short`（Legacy の非商業・商業）、`dealer_long`・`dealer_short`・`asset_long`・`asset_short`・`lev_long`・`lev_short`（TFF のディーラー・アセットマネージャー・レバレッジドファンド）。読むのは、足の始まりの日（UTC）までに `known` になった行のうち**基準日が最も新しい報告**（その時点で最後に言われた値）で、次の報告が `known` になるまで同じ値が続く。`…_cot_age` はその報告の基準日から足の日（UTC）までの日数（整数）。`base_cot_prev_<列>`・`quote_cot_prev_<列>` は**その1つ前の報告**（足の日までに `known` になった行のうち、いま読んでいる報告より基準日が前で最も新しいもの。報告が1つしか `known` でない間は不明）の同じ列で、前の報告からの変化は `m.quote_cot_lev_long - m.quote_cot_prev_lev_long`。週が抜けていれば1つ前は2週以上前の報告になる。差し引きは `m.quote_cot_lev_long - m.quote_cot_lev_short`、建玉に対する割合は `/ m.quote_cot_open_interest` と書く。通貨の先物は「その通貨の買い・売り」なので、ペアの向きと逆のことがある（円の先物の買い越しは、ドル円では下向きの建玉）。ファイルが無い・その通貨の銘柄を持たない（9銘柄のほか）・まだ `known` の報告が無い・その列が言われていない（TFF の列は 2006-06 より前は無い）足は `MISSING_ROW`。過去分は基準日の7日後から読む置き方（known-limits R44）。
- ロンドン・ニューヨークの現地時刻（2026-11-27、ロンドンの現地時刻（夏時間）を式で読めるようにする要望で足した）: `london_hour`・`london_minute_of_day`、`new_york_hour`・`new_york_minute_of_day` は、足の始まりをその都市の時計で読んだ時（0〜23）と1日の分（0〜1439）。夏時間は規則で計算する（**既定**。時刻帯の表は読まない）: ロンドンは3月の最終日曜 01:00 UTC から10月の最終日曜 01:00 UTC まで UTC+1、ほかは UTC+0（1996年からの規則）。ニューヨークは3月の第2日曜の現地 02:00 から11月の第1日曜の現地 02:00 まで UTC−4、ほかは UTC−5（2007年からの規則）。それより前の年も同じ規則で読むので、当時の実際の時刻とは合わない年がある（FXの足は2023年以降）。規則が変わったら実装を直す。現地の日付・曜日・祝日は読めない（`weekday` などは日本時間のまま）。例: ロンドンの朝8時台は `m.london_hour == 8`。test `crates/qrp-data/src/fx_frame.rs` の `a_centres_clock_moves_with_its_daylight_saving_time`。
- 評価（`qrp_dsl::evaluate_bars`）: 関数の計算の中身は日本株の式と同じもの（同じ値の列を与えれば、結果は1ビットも違わない。test `crates/qrp-dsl/tests/bars.rs`）を、1本の列に対して呼ぶ。履歴関数の窓は**足の本数**で数える（`rolling_mean(m.close, 20)` は20本。足のない時間〔週末など〕はまたぐ）。`start=first` は列の最初の足、`start="…"` はその時刻以後の最初の足から。`weekday()`・`week_index()`・`month_index()`・`month_start(x)` は足の始まりの日本時間の日付で決まる。 **価格の2つの平均の交差**（`rolling_mean(m.close, 5) > rolling_mean(m.close, 50) & lag(…, 1) <= lag(…, 1)` と `<`・`>` だけの形。`m.close`・`bid_close`・`ask_close` などの価格を、窓2〜2048本で）は、価格がすべて 1e-7 の格子の10進なら、列を式の評価器でなく整数で作る（2026-12-27。価格の個数の接頭和と、2つの窓の和を相手の長さに掛けた大小で決める。平均の厳密な値〔上の `rolling_mean`〕の大小と同じ決め方で、値も理由も1ビットも変わらない。速さだけの変更で、`crates/qrp-dsl/src/eval/mean_cross.rs`、test `crates/qrp-dsl/tests/mean_cross.rs`）。ほかの形の規則が1つでも混ざる時、格子外・非数の価格、窓の和が0、窓が2より短い・2048より長い、長さと価格の積が 2^50 以上、足が最長の窓より少ない時は、今までどおり評価器で作る（`qrp_dsl::cross_stats()` が使った回数と、使わなかった理由別の回数を数え、`quantsdig bench` の結果の `integer_cross` に出る。`--evaluator-only` で評価器だけの時間を測れる）。 **価格の2つの指数平均の交差**（`ema(m.close, 12, start=first) > ema(m.close, 26, start=first) & lag(…, 1) <= lag(…, 1)` と `<`・`>` だけの形。2本の `start` が同じで、第1足から全部の足を読む時）も、列を評価器でなく専用の道で作る（2026-12-29。指数平均は評価器と同じ漸化式〔`wilder_many`〕で（価格, 幅, start）ごとに1回だけ算出し、2本の差の符号から列を作る。値も理由も1ビットも変わらない。速さだけの変更で、`crates/qrp-dsl/src/eval/ema_cross.rs`、test `crates/qrp-dsl/tests/ema_cross.rs`）。ほかの形の規則が1つでも混ざる時、途中の足から列を求める時、価格や平均が有限でない時、足が最初の平均が決まる足数より少ない時は、今までどおり評価器で作る（`qrp_dsl::ema_stats()` が使った回数と戻った理由別の回数を数える）。
- 長い足を読む（2026-11-27）: primary のほかに、時間足の名前を別名にした `fx_bar` を宣言でき（`input h1: fx_bar`、`input d1: fx_bar` など。名前は m5・m15・h1・h4・d1）、`d1.close` のように読む。field は primary と同じ。QQL は、式がその名前を読むときだけ宣言を付ける（読まない式のプログラムはこれまでと同じ）。
  - 窓はその足の本数: `rolling_mean(d1.close, 20)` は日足20本。1つの足だけを読む式は、その足の列の上で計算してから primary の足へ運ぶ。
  - 運び方（先読みなし）: primary の足 t が読むのは、**t の終わりまでに終わった最後の足**の値。足は「始まり＋足の長さ」で終わるものとし、含む1分足の数は見ない。作りかけの足は読まない（リアルタイムの足を足しても、確定した足の値は変わらない）。まだ1本も終わっていなければ分からない値（`MISSING_ROW`）。
  - `is_new`（2026-11-27、要望: 上位足の出来事が下位足で最初に見えた足だけ真にする）: `d1.is_new` は、primary のその足が、新しく終わった `d1` の足を初めて読む足なら true（1つ前の primary の足は、それより前の足を読んでいたか、まだ何も読んでいなかった）。上位足の出来事は、次の上位足が終わるまで primary のどの足でも同じ値に見えるので、1回だけ読むには `swing_event(d1.high, d1.low, 3) != 0 & d1.is_new` と書く。週末や足の欠けをまたぐときは、上位足が終わった後で最初に実在する primary の足で true。欠けの間に上位足が2本以上終わったら、読めるのは最後の1本（その足の値だけが見える）。primary 自身の `m.is_new` は常に true。
  - 作りかけの上位足（2026-12-20、ユーザー指示。足の完成を待たずに判断したい）: 上位足の値は終わった足だけを読む（先読みなし）ので、**作りかけの1本は、primary をより細かい足（為替なら `m1`）にして、始まりからの値として自分で作る**。上位足 `h1` の今の足の高値は `max_since(lag(h1.is_new, 1), m.high, start=first)`、安値は `min_since(lag(h1.is_new, 1), m.low, start=first)`（`h1.is_new` はその上位足が終わった最後の primary の足で true なので、`lag` でその次の足＝新しい上位足の最初の足から数える）。上位足の最後の primary の足では、終わった足の値（`h1.high`）と同じ値になる。新しい関数・文は足さない。試算も運用も同じ式を同じ1分足の格子で評価する（known-limits R60）。
  - 違う足を混ぜた式（`m.close > h1.close`、`rolling_mean(m.close - h4.close, 5)`）: それぞれを primary の足へ運んでから計算する。その上の履歴関数の窓は primary の足の本数。
  - 評価は `qrp_dsl::evaluate_frames`（primary の足と、読む足それぞれの列を渡す）。渡されていない足を読む式は `DSL_FX_FRAME_MISSING`。`BarProgram::frames` が読む足を返す。test `crates/qrp-dsl/tests/bars.rs`（`a_longer_frame_is_read_at_its_last_bar_that_has_ended`）。
- ほかの通貨ペアの足を読む（2026-11-28、依頼: 複数ペアの変化率から通貨ごとの強弱を作りたい）: 通貨ペアの名前を小文字・区切りなしで別名にした `fx_bar` を宣言でき（`input eurusd: fx_bar`。名前は `qrp_data::FX_PAIRS` の14ペア: usdjpy・eurjpy・gbpjpy・audjpy・nzdjpy・cadjpy・chfjpy・eurusd・gbpusd・audusd・nzdusd・usdcad・usdchf・eurgbp）、`eurusd.close` のように読む。field は primary と同じ。QQL は、式がその名前を読むときだけ宣言を付ける。
  - 足は primary と同じ時間足（**既定**。ほかのペアの長い足を直接読む書き方はまだない。**未決**）。窓はそのペアの足の本数: `lag(eurusd.close, 4)` は EUR/USD の足で4本前。
  - 運び方は長い足と同じ規則（先読みなし）: primary の足 t が読むのは、t の終わりまでに終わったそのペアの最後の足。同じ時間足なので、同じ時刻に始まる足があればその足（どちらも同じ時に終わる）、その時刻の足がなければそれより前の最後の足（古さの上限はない。**既定**）、まだ1本もなければ `MISSING_ROW`。`eurusd.is_new` は、primary のその足が新しい足を初めて読むなら true なので、同じ時刻の足があるときだけ使うには `& eurusd.is_new` と書く。
  - 違うペアを混ぜた式（`m.close / lag(m.close, 4) - eurusd.close / lag(eurusd.close, 4)`）は、それぞれを primary の足へ運んでから計算する。値の単位はどのペアも `Price<FX>` なので、違うペアの値段の足し引きも型では止めない（意味があるのは変化率や比）。primary と同じペアを名前で読むこともでき、値は `m` と同じ。
  - 評価は `evaluate_frames` に `FrameBars { pair: Some("EUR_USD"), frame: primary の足, bars }` を渡す。渡されていなければ `DSL_FX_FRAME_MISSING`。`BarProgram::pairs` が読むペアを返す。test `crates/qrp-dsl/tests/bars.rs`（`another_pair_is_read_at_its_last_bar_that_has_ended`）、先読みの検査 `tests/pit.rs` の式にも `eurusd.` を入れた（ペアの足は primary と違う時刻に欠ける）。
- 通貨の役で読む `rate(x, y)`（2026-11-30、`fx_trial` とFXのStrategyの規則だけ。依頼: 通貨の強弱の逆張りを1本のStrategyにしたい）: 「x を1つ買うのに要る y」の中値の終値。`x`・`y` は通貨の名前（`FX_PAIRS` に出る aud・cad・chf・eur・gbp・jpy・nzd・usd）か、役の名前 `base`（売買するペアの左の通貨）・`quote`（右の通貨）。
  - **DigScriptの関数ではなく書き方**（`crates/qrp-qql/src/fx_rate.rs`）: 売買するペアが決まった時に、式の文字を書き下してからコンパイルする。x/y が売買するペアなら `m.close`、ほかのペアなら `<xy>.close`（上の「ほかの通貨ペアの足を読む」そのもの）、x と y が同じ通貨なら `(m.close / m.close)`（足のある所で1）。評価・先読みなしの規則・読むペアの待ち方は、書き下した式のものがそのまま当たる（新しい評価はない。`proofs/pit/functions.tsv` に行は要らない）。
  - x/y のペアが `FX_PAIRS` に無ければ `FX_RATE_NO_PAIR`（文に「逆向きがあるなら `1 / rate(y, x)` と書きます」）。逆数や2つのペアの掛け合わせを自動では作らない（**既定**。作った値は売買できる値と少し違う近似になるため、書く人が式に書く）。
  - 引数は名前2つだけ（式は書けない）。形が違えば `QQL_INVALID_EXPRESSION`。`rate` で終わる・始まる別の名前（`growth_rate` など）と、呼び出しでない `rate` は触らない。文字列literal（`start="…"`）の中も触らない。式の誤りは、FXの式では位置を返さず（`let` の名前や `long.entry` のような場所と文だけ）、書き下しでずれる位置はない。文の中に出る入力の名前は、書き下したあとの名前（`eurjpy` など）になることがある。
  - `fx_search` と日本株の式では使えない（**未決**: `fx_search` に要るか）。

- 山と谷の列（`swing_*`、2026-11-27。ユーザー要望: ダウ理論などで現在の値動きの形状を把握したい。SH/SL がもとになる）: 高値の列 `high`・安値の列 `low` と確定の遅れ `k`（1以上の整数の定数）から、交互にそろえた山・谷の点を読む。**FXの足の式だけ**で使える（日本株の式は `DSL_SWING_ELSEWHERE`。営業日の評価は途中の状態を保存するので、保存形式に種類を足す許可が要る）。
  - 山: 足 c の高値が、前の `k` 本のどれよりも高く、後の `k` 本のどれ以上でもある。分かるのは足 c+k が終わったときで、それより前の足は読めない（先読みなし）。同じ高値が並べば最初の足だけ。谷は安値で逆。窓に分からない値があれば点にしない。
  - 交互: 最後の点と同じ種類の点が確定したら、より極端（高い山・安い谷）なら最後の点と入れ替え、そうでなければ捨てる（同値は前の点を残す）。変わるのは最後の点だけで、それより前の点は後から変わらない。同じ足が谷と山の両方なら、谷、山の順に入れる。
  - `swing_price(high, low, k, n)`: 直近から `n` 番目（1〜8、既定1）の点の値。`swing_side(…, n)`: 山なら1、谷なら−1（`Int`）。`swing_bars(…, n)`: その点の足から何本たったか（`Int`。`k` 以上）。点が `n` 個に満たなければ `NO_EVENT`。
  - `swing_event(high, low, k)`: その足で起きたこと（`Int`）。0 なし、1 新しい点、2 最後の点の入れ替え、3 捨てた。同じ足で谷と山の両方が確定したときは山の方。
  - `swing_open(high, low, k)`: 仮の点。最後の点が谷ならその後の足の最高値、山なら最安値（その足まで）。点がまだなければ `NO_EVENT`。
  - 列の最初の足から数える（`start` はない）。長い足の列（`d1.high, d1.low`）を渡せば、その足の点を、終わった足で読む。同じ `high`・`low`・`k` の関数を複数書いても（`n` や読む物が違っても）、点をたどるのは1回で、値はそれぞれを単独で書いた時と同じ（2026-12-08、ユーザー指示: TICK から注文までの改善を続ける。それまでは関数ごとにたどり直していた。合成の1時間足 19,151本・山谷を8回読む式5本で、最後の足だけの計算が 7.0ms→2.8ms〔Linux〕。test `the_readings_of_the_same_swing_points_are_those_of_each_alone`）。
  - test `crates/qrp-dsl/tests/bars.rs`（`the_swing_points_alternate_and_are_known_k_bars_late`: その足までの値だけで作った手計算と全足で一致）、`crates/qrp-qql/tests/fx_search.rs`。
- 2本の帯を追う線（`supertrend_line`・`supertrend_side`、2026-12-19。Pine の例を数えた結果で「前の足の自分の値を読む計算」が移せない理由の上位だったため）: 上の帯 `upper`・下の帯 `lower`・終値 `close`（どれも同じ単位の数値の系列）から、帯を追う線を読む。規則は Pine の `ta.supertrend` と同じで、帯そのもの（ATR の何倍か、どの値段から測るか）は式で書いて渡す。**FXの足の式だけ**で使える（日本株の式は `DSL_SUPERTREND_ELSEWHERE`。理由は `swing_*` と同じで、営業日の評価が保存する途中の状態に形を足さないため）。
  - 帯: 下の帯は、渡された値が前の足の帯より高いか、前の足の終値が前の足の帯を下回っていた時に渡された値へ移り、そうでなければ前の足の帯のまま（上がるだけ）。上の帯は逆（下がるだけ）。
  - 向き: 3つが初めてそろった足は上の帯にいる（下向き）。上の帯にいる間は、終値がその足の上の帯を上回ったら下の帯へ移る。下の帯にいる間は、終値がその足の下の帯を下回ったら上の帯へ移る。
  - `supertrend_line(upper, lower, close)`: いまいる帯の値（単位は `upper` と同じ）。`supertrend_side(upper, lower, close)`: 下の帯にいる（終値が線の上）なら 1、上の帯にいるなら −1（`Int`）。Pine の `direction` とは符号が逆（Pine は上向きが −1）。
  - 3つのどれかが分からない足は線の足に数えない（その足の値は、分からない入力の理由で利用不可。帯と向きはそのまま次の足へ）。列の最初の足から数える（`start` はない）。読むのはその足までの値だけ（証明の表では `past3`）。
  - 例（ATR 10本の3倍、高値と安値の真ん中から測る）: `tr = max(m.high - m.low, max(abs(m.high - lag(m.close, 1)), abs(m.low - lag(m.close, 1))))`、`atr = wilder_mean(tr, 10, start=first)`、`side = supertrend_side((m.high + m.low) / 2 + 3 * atr, (m.high + m.low) / 2 - 3 * atr, m.close)`。上向きに変わった足は `side == 1 & lag(side, 1) == -1`。
  - 前の判断の状態から続ける道（`evaluate_frames_carried`）でも、全部の足で計算した時と同じ値（帯2本・前の終値・向きを持つ。メモリは `swing_*` と同じ `Carried` の上限の中）。値の違い: 向きが変わる足を「前の足の帯」と比べる書き方（公開の Pine に多い）とは、帯がその足で動いた時に1本ずれることがある。
  - 元に戻す方法: 関数2つを `Function` から外す（保存された物の形は変わっていない）。
  - test `crates/qrp-dsl/tests/bars.rs`（`the_line_that_follows_two_bands_is_pines_rule_over_them`: Pine の規則をそのまま書いた手計算と全足で一致、`a_judgement_from_the_states_kept_is_that_of_every_bar`）、`crates/qrp-dsl/tests/pit.rs`。
- 足ごとに持ち越す行（`carry`、2026-12-19。。Pine の例を数えた結果、移せない理由の1位が「`var` と `:=` で前の足の自分の値を読む変数」で、形がばらばらなため関数を1つずつ足すのではなく一般形にした）: 入力の行の後、式の前に `carry 名前 = 式 from 初めの式` の行を並べると、その名前は足ごとに計算して次の足へ持ち越す値になる。**FXの足の式だけ**で書ける（日本株の式は `DSL_CARRY_ELSEWHERE`。理由は `swing_*`・`supertrend_*` と同じで、営業日の評価が保存する途中の状態に形を足さないため）。
  - 読み方: 行の式の中で、`prev.名前` は1本前の足でのその行の値、`prev(名前, k)` は k 本前（k は 1〜8 の数字をそのまま書く）。自分の行もほかの行も読める。名前だけを書くと同じ足でのその行の値で、行の中では自分より上の行だけ（下の行・自分は `DSL_CARRY_ORDER`。前の足の値なら `prev.`）、行の後の式ではどの行も読める。`prev` を行の外に書くと `DSL_PREV_ELSEWHERE`（行の外では `lag(名前, 1)`）。
  - 初めの式: その本数だけ前の足がまだ無い足で、`prev` が代わりに読む値（その足で読む。`from m.close` なら最初の足の終値）。行も `prev` も読めない（`DSL_CARRY_FROM`）。数だけ（`from 0`）なら行の式の単位の数として読む。
  - 計算の順: 列の最初の足から、足ごとに上の行から順に計算し、全部の行を計算し終えてから次の足へ進む（`start` はない）。同じ足の中で下の行の新しい値を上の行が読むことはない。
  - 分からない足: 行の値が分からない足は、理由つきで分からないまま持ち越す（`prev` は、前の足が分かるかどうかに関わらず前の足を読む）。分からない足で前の値を保ちたい時は `if(is_known(x), x, prev.名前)` のように書く。助走のある値を条件に書く時の注意: `lag(m.close, 1)` は最初の足で分からないので、`if(lag(m.close, 1) > prev.up, …)` と書いた行は最初の足で分からず、`prev.up` を読み続ける限り分からないままになる。前の足の終値は `carry last = m.close from m.close` と置いて `prev.last` で読む。
  - 行の中で書ける計算: `prev` やほかの行の値に頼る部分は、同じ足の値だけの演算（四則、比較、`&`・`|`・`!`、`if`、`max`・`min`、`abs`、`clip`、`is_known` など）に限る。過去の足を読む関数（`rolling_*`・`ema`・`lag` など）にその値を渡すと `DSL_CARRY_HISTORY`。持ち越す値に頼らない部分は行の中にふつうに書ける（`if(m.close > rolling_max(lag(m.high, 1), 10), true, prev.on)`）。行の後の式では、行の名前はふつうの系列で、どの関数にも渡せる（`rolling_max(n, 5)`、`side == 1 & lag(side, 1) == -1`）。
  - 型: 行の式と初めの式は同じ種類（数値どうしなら同じ単位、または条件どうし）。違えば `DSL_CARRY_TYPE`。行の名前は、入力の別名・関数の名前・ほかの行の名前と重ねられず、`prev`・`first`・`from`・`carry` も使えない（`DSL_CARRY_NAME`）。`carry`・`prev`・`from` は式の中の予約語にはしていない（入力の別名に使っている式はそのまま読める）。行の形が崩れていれば `DSL_CARRY_SYNTAX`、`prev` の名前や本数が違えば `DSL_PREV_NAME`・`DSL_PREV_BACK`。
  - 正準形: 行は `carry 名前 = 式 from 初めの式` の行のまま、式の前に出る。行を書かない式の正準形・ダイジェスト・値は変わらない。
  - 例（続けて陽線だった本数）: `carry n = if(m.close > m.open, prev.n + 1, 0) from 0`、式は `n >= 3`。例（上げている間だけ切り上がる線と向き）: `carry floor = if(prev.side == 1, max(m.low - 0.05, prev.floor), m.low - 0.05) from m.low - 0.05`、`carry side = if(m.close < floor, -1, if(m.close > prev.floor + 0.1, 1, prev.side)) from 1`。
  - 未来を読まない: 行の値は、前の足の行の値と、その足までの値だけで決まる式で作られるので、その足までの値だけで決まる（test `a_later_bar_changes_no_earlier_cell`: 後ろの足を極端な値に替えても、それより前の足の値はビットまで同じ）。
  - 前の判断の状態から続ける道（`evaluate_frames_carried`）でも、途中の足からの計算でも、全部の足で計算した時と同じ値（行ごとに直近8本の値と、数えた足の本数を持つ。行1つにつき約130バイトで、`Carried` の上限に数える）。同じ行の組を読む式が複数あっても、足をたどるのは1回。
  - 速さ（実測、Linux の雲 4コア、合成の5分足 200万本、5回の最小）: 行1つの数え上げ `if(…, prev.n + 1, 0)` が1本あたり 56ナノ秒、`max(prev.top, m.high)` が 37ナノ秒、3行で互いを読む帯と向きの組（演算 約14個）が 256ナノ秒。同じ時の `supertrend_line` は 55ナノ秒、`ema` は 20ナノ秒。式の木を足ごとにたどるので、同じ規則の専用の関数より数倍遅い（Mac・Windows は未実測）。
  - 元に戻す方法: `carry` の行と `prev` を文法から外す（保存された物の形は変わっていない）。
  - test `crates/qrp-dsl/tests/carry.rs`（`the_small_cases_give_the_values_of_the_specification`: 手計算の値、`an_unknown_bar_is_a_bar_and_a_value_is_held_only_where_written`、`a_row_that_reads_no_carried_value_is_its_expression`: 持ち越す値を読まない行は式そのものの列とビットまで同じ、`every_bar_from_a_bar_on_and_bar_by_bar_give_the_same_cells`: 全部の足・途中から・1本ずつが同じ、`what_a_group_cannot_say_is_refused_with_the_reason`）。
- 足の式の段取り（2026-12-19、**既定**。ユーザー依頼: ただの計算なので、できれば数msecに抑えたい）: 足の式をまとめて評価する時、同じ節を1つにまとめて計算の順を決めた物（`Plan`）を、評価のたびに作り直さず、その組の最初の式（`BarProgram`）と一緒に持つ（`eval/bars.rs` の `KeptPlan`・`plan_of`。式の clone は同じ物を共有する）。持つのは式1つにつき最後に作った1つで、同じ式の組（同じ物かどうかで見る。文字が同じでも別に作った式は別）で評価した時だけ使い、違う組なら作り直して入れ替える。式を手放せば一緒に無くなる。段取りは式だけで決まるので、持っている物は作り直した物と同じで、値は変わらない。為替の合図の判断は毎分同じ式を評価し、段取りを作り直す時間が式の計算の半分を超えていた（開発機〔Linux 4 CPU〕、1時間足 18,794本、本番の Strategy と同じ形の作りものの式〔山谷9回・`wilder_mean`・240本の平均・`max` 80回ほか、節 約130〕: 式の計算 2.2 ms → 0.8 ms、ティックから合図までの中央値 3.0 ms → 1.5 ms。macOS・Windows は**未確認**）。試算で値を振る時も、同じ式を共有する通りは作り直さない。test `crates/qrp-dsl/tests/bars.rs` の `expressions_evaluated_again_and_with_others_give_what_fresh_ones_give`。
- 形の近い過去の足（`knn_*`、2026-12-04。類似局面の検索は、あってもよい、という弱めの要望で足した）: 列 `s` の今の形に近い過去の足を探し、その足の後に列 `x` がどう動いたかを読む。**FXの足の式だけ**で使える（ほかで書けば `DSL_KNN_ELSEWHERE`）。`let` に書けば `fx_search`・`fx_trial`・`fx_trial_vary` でそのまま使える。
  - 書き方: `knn_embed(s, x, m, step, h, k, lookback, gap)`。`s`・`x` は数の列、ほかは整数の定数。`m` 2〜16、`step` 1〜64、`h` 1〜1024、`k` 1〜64、`lookback` 2〜5000、`gap` 0〜5000（省けば0）。範囲の外は `DSL_INVALID_PARAMETER`。
  - 形: 足 t の形は `s[t], s[t−step], …, s[t−(m−1)·step]` の m 個。1つでも分からなければ、その足は形を持たない（答えも近傍の候補にもならない）。
  - 候補: 足 u のうち、`u + h < t`（u の結果が t より前に終わっている）、`u ≥ t − lookback`、形がそろっていて、`x[u+h] / x[u] − 1` が計算できるもの。**t 以後の足は読まない**。
  - 選び方: 形の差の2乗の合計が小さい順（同じなら古い足が先）に、すでに選んだ足から `gap` 本未満の足を飛ばしながら `k` 個まで取る。`gap` が0なら `h` を使う（結果の区間が重ならない間隔。**既定**）。重みはどの成分も同じ。`s` の標準化は書く人が式でする（`rolling_zscore(m.close, 24)` など、その足までの値だけの関数で）。
  - 値: `knn_embed` は選んだ足の `x[u+h] / x[u] − 1` の平均。`knn_count` は選べた足の数（`Int`。`k` より少ないことがある）。`knn_distance` は距離（差の2乗の合計の平方根）の平均。1つも選べなければ分からない（`INCOMPLETE_WINDOW`）。
  - 重さ: 足の数 × `lookback` × `m` 回の計算と、足ごとの並べ替え。上限は上の範囲で決まる（h1 の約1.9万本、`lookback` 5000、`m` 16 で約15億回）。途中でほかのジョブに譲る点がある。同じ引数の3つの関数を書くと、それぞれが探し直す（共有はまだしていない）。
  - まだ無いもの: 条件の特徴をもう1本足すこと、ほかのペアの過去から探すこと、成分ごとの重みと学習。
  - 証明の表では `past2`（今と過去の `s`・`x` だけ）。test `crates/qrp-dsl/tests/bars.rs`（`the_nearest_shapes_are_bars_whose_outcome_is_over_before_the_bar`: その足までの値だけで作った手計算と全足で一致）、`crates/qrp-dsl/tests/pit.rs`（無作為の式に入る）。
- 先読みしないことの検査（2026-11-27、test `crates/qrp-dsl/tests/pit.rs`）: 無作為に作った式（足の式で書ける関数すべて、入れ子、すべてのfield、`h1.`・`h4.` を含む）と合成の足で、ある足の値と理由が、それより後の足を切り落としても、別の値に置き換えても、1ビットも変わらないことを確かめる。長い足は毎回primaryの足から作り直すので、まだ終わっていない長い足も「変わるもの」に入る。関数やfieldを足したら、このtestの生成器にも足す（足の式で書ける関数が1つでも式に現れなければtestは落ちる）。日本株の日足の式の同じ検査は `crates/qrp-dsl/tests/pit_days.rs`（銘柄をまたぐ関数・業種の関数・調整後の値を含む。ある日より後の行〔値段、行のない日、分割〕が違うData Planeでも、評価をその日で終えても後の日まで続けても、その日までの値と理由は同じ）。
- 書けないもの（`DSL_FX_UNSUPPORTED`）: 銘柄をまたぐ関数（`rank`・`top_n` など。系列が1本なので意味を持たない）、`random`、`fx_bar` 以外の入力、時間足の名前でない別名の2つめ以降の入力。primaryがなければ `DSL_PRIMARY_REQUIRED`。

### 売買代金と時価総額（`turnover`、`market_cap`）

- ユーザー決定 2026-10-21（J-Quants取得データの棚卸しで、売買代金と時価総額をData Planeに入れ、Strategyの式からも読む）。
- `turnover` はその日の売買代金（J-Quants `Va`、立会内、円）。`market_cap` はその日の時価総額（J-Quants `equities/valuation` の `MktCap`、自己株式を除いた株式数×終値）を円にした値（保存は百万円、読むときに1,000,000倍する）。
- 単位は `close * volume` と同じ `Price<JPY>·Volume` で、`c.turnover / (c.close * c.volume)` のように比べられる。分割で水準が変わらないので、調整fieldの制限はない。
- 値がない日は、行がなければ `MISSING_ROW`、行の値がNULLなら `MISSING_VALUE`。`market_cap` はETF等と、新規上場後最初の決算短信の前はNULL（取得元の仕様）。
- 判断時刻Dに使うのはDの値。取得元は決算の内容を翌営業日の値から反映し、Dの値は16:30頃に更新されるため、先読みにならない（取得元の仕様、2026-10-21確認）。

### TOPIX100相当（`topix100`）

- ユーザー決定 2026-10-22（比べる基準。TOPIX100相当の基準を作る）。その日に有効な分類行（`effective_from` がその日以前で最新の行）の規模区分（J-Quants `ScaleCat`）が `TOPIX Core30` か `TOPIX Large70` なら true、それ以外の区分なら false。行がなければ `MISSING_ROW`、区分がNULLなら `MISSING_VALUE`。公式の指数構成銘柄リストは使わない（データにない）。

### 貸借銘柄（`loanable`）

- ユーザー指示（2026-10-25、空売りできる銘柄に絞って売りシグナルを測る）。その日に有効な分類行（`effective_from` がその日以前で最新の行）の貸借信用区分（J-Quants `Mrgn`）が `2`（貸借）なら true、`1`（信用）・`3`（その他）なら false。行がなければ `MISSING_ROW`、区分がNULLなら `MISSING_VALUE`。
- 売り禁・増担保などの日々の規制や、証券会社の一般信用の売り在庫は表さない（データにない）。

### 決算短信（`sales`・`np_yoy`・`f_np_rev`・`disclosed` など）

- ユーザー決定（2026-10-27、案A。PEADや決算後の動きを測る）。その日に効いている `fins` の行（`session_date` がその日以前で最新の行。[data.md](data.md#410-決算短信fins)）の値。大引け（15:30、2024-11-05より前は15:00）以降・時刻なし・休日の開示は次の取引日から効くので、判断時刻Dに使うのはDの判断で使える開示だけで、先読みにならない。
- 決算: `sales`（売上高）・`op`（営業利益）・`np`（当期純利益）は円、`eps` は円/株（分割調整しない）。四半期は期首からの累計。`sales_yoy`・`op_yoy`・`np_yoy` は前年同期（同じ期間の種類で、期末が約1年前）に対する変化率（0.1 = +10%）。`op_vs_forecast`・`np_vs_forecast` は本決算だけ、直前の会社予想に対する変化率（本決算の後もその値が続く）。
- 会社予想: `f_sales`・`f_op`・`f_np`（円、通期）・`f_eps`（円/株）は最新の予想（本決算の後は翌期の予想）。`f_op_rev`・`f_np_rev` は、同じ期の前の予想に対する修正率（予想が出た日からその値が続く。同じ期の前の予想がなければ不明）。コンセンサス（市場予想）は持たない（データにない）。
- 財務状態と配当（ユーザー決定 2026-11-05）: `eq`（自己資本、円。J-Quants の `ShEq`）・`ta`（総資産、円）・`bps`（1株当たり純資産、円/株）・`div`（実績の年間配当、円/株）は直近に書かれた値（`bps`・`div` は書いた最新の短信から、四半期の短信が書かなければ前の値のまま。`eq` と `ta` は一対で、どちらかを書く最新の短信から取る=総資産だけ書く短信では `eq` は不明になる。[data.md](data.md#410-決算短信fins)）、`f_div` は最新の会社予想の年間配当（円/株）。`roe` は直近の本決算の純利益÷同じ短信の期末自己資本（`Ratio`、0.1 = 10%。期中平均の自己資本ではない）。最初の本決算の短信より前の日は `MISSING_VALUE`。自己資本が極小の企業では、大きな外れ値になる（実測した範囲の数字は公開版に載せない）。欠損にはしないので、`rank`・`clip` などと組む。`bps`・`div`・`f_div`・`eps` は分割を調整しない（分割調整前の `close` と組む。調整後の `adj_close` とは組まない）。
- キャッシュ・フロー（2026-12-13）: `cfo`（営業活動）・`cfi`（投資活動）・`cff`（財務活動）・`cash_eq`（期末の現金及び現金同等物）は、直近の本決算の短信の値（円。[data.md](data.md#410-決算短信fins)）。四半期の短信では変わらず、次の本決算で置き換わる。本決算の短信が書いていない欄と、最初の本決算より前の日は `MISSING_VALUE`。`np`・`op` は直近の短信の累計（四半期で置き換わる）なので、`c.cfo` と期間をそろえて組むときは `c.last_period == 4` の日だけを使う（例: `(c.np - c.cfo) / c.ta` は本決算の後、次の四半期の短信までが同じ期間の値）。
- 決算短信の自己紹介（2026-12-22）: `accounting_standard`（直近の決算短信の会計基準。1 `JP`・2 `US`・3 `JMIS`・4 `IFRS`・5 `Foreign`・6 `REIT`）、`consolidated`（連結なら1、単体なら0）、`restated`（同じ期間・同じ決算期末の短信が最初の1通のあとに何通続いたか。0は最初のまま。訂正の通数）は `Ratio`。書類の種類が言わない・決算短信がまだない日・形式を上げる前の行は `MISSING_VALUE`（前の行がない日は `MISSING_ROW`）。例: `c.accounting_standard == 4`（IFRS の会社だけ）、`c.restated == 0`（訂正の出ていない決算）。`np_yoy` などは訂正後の値で、訂正の前の値は読めない（[data.md](data.md#410-決算短信fins)）。
- `disclosed`: その日に新しい行が効き始めた（決算短信・予想修正などが使えるようになった）なら true、そうでなければ false。`bars_since(c.disclosed, start=...)` で開示からの日数を数える。

### 市場区分（`market_code`）

- **既定**（2026-11-08。プライム・グロースで絞れるか、という問いに Claude が選んだ形。ユーザー決定ではない）。コードの値を数で返すだけで、区分名への読み替えは持たない。名前で引く形（`c.market == "prime"` など）にするかは未決（実装根拠にしない）。
- `market_code` は、判断日に有効な `classification` の行（`effective_from` がその日以前で最新の行）の `market_code`（JPXの市場区分コード `Mkt`。`0111` は 111）を数で返す。プライムは 111、スタンダードは 112、グロースは 113（2022-04の市場再編後）。例: プライムだけに絞る条件は `c.market_code == 111`、プライムとスタンダードは `c.market_code == 111 | c.market_code == 112`。
- 先読みはしない（`topix100`・`loanable` と同じ。値の新しい行はその行の `effective_from` から効く）。分類の行がまだなければ `MISSING_ROW`、行の値が空か数でないときは `MISSING_VALUE`。単位は `Ratio`。
- 2022-04の再編より前の日は、その日の分類の行にある旧区分のコード（例〔推測。取得元の仕様で未確認〕: 東証一部 101、東証二部 102、マザーズ 104）が返る。本番の測定（2026-11-08）で、再編前の旧コード（101〜107）が日ごとに入っていて、2022-04の月初に新コードへ切り替わることを確かめた（事実）。105は再編後にも少し残る（意味は未確認）。再編をまたぐ期間で「プライム」を選んでも、再編前の行は111にならない。期間の前半は旧区分のコードで絞る必要がある（旧区分のコードの意味は取得元の仕様による。取り込んだ値をそのまま返し、読み替えはしない）。

### Strategy のスクリプトの母集団（`universe(…)`）

- **ユーザー決定 2026-11-18**（entry や exit と並べて関数にしたい。今日時点の業種内ランク top50 のようなものはできないか、という要望）。Strategy のスクリプトでは、母集団を `entry(…)`・`exit(…)` と並ぶ役割 `universe(…)` に書く。引数は `,` で区切り、すべて満たす銘柄が母集団になる（順序に意味はない）。書かなければ全銘柄。`import primary` の行の後ろに `markets`・`sectors`・`scales`・`price` の節はスクリプトには書けない（`STRATEGY_UNIVERSE_CLAUSE`）。
- **静的な項**（属性。**既定**）: `code_in(1570,1357)`、`market_in(111,112)`、`sector_in(3050,3100)`、`scale_in(core30,large70)`、`price_min(500)`、`price_max(5000)`（各1回まで）。意味は下の `codes`・`markets`・`sectors`・`scales`・`price` の節と同じ。スクリプトを読み込むとき、これらの項は primary の import の絞り（`Restriction`）に下ろされ、digest・`query_id`・結果は節で書いた場合と同じになる（固定経路。性能は変わらない）。
- **静的な項に `$parameter` を書く**（2026-11-20、要望: 条件を色々入れておいて parameter で選ぶ。既定）: `market_in($m)`（`$m` は111〜113を値にするInt）、`market_in(111, $m)`、`price_min($lo)`、`price_max($hi)`（Number）。節の形は読み込み時に決まり、parameterの値は実行時に決まるので、節にはせず、同じ意味の動的な項に下ろす（`s.market_code == $m`〔複数は `|` で結ぶ〕、`s.close >= $lo`、`s.close <= $hi`。`s` はprimaryのalias）。意味は静的な項と同じ（市場は判断日の `classification` の `market_code`、価格は判断日の調整前の終値。合成データで、リテラルの節と同じ銘柄が買われることを確かめた）。違い: 固定経路ではないので動的な項の費用がかかる（下の性能）。`market_in`・`price_min`・`price_max` は1回までで、リテラルと parameter の併用は `market_in` の引数の中だけ（`market_in(111), market_in($m)` は `STRATEGY_UNIVERSE_TERM`）。`sector_in`・`scale_in` に parameter は書けない。市場を切り替える別の書き方として、Boolのparameterを動的な項に置ける: `universe($all | s.market_code == 113)`（`$all` がtrueなら全市場、falseならグロースだけ）。
- **動的な項**（ユーザー決定 2026-11-18。例: `universe(market_in(111), rolling_mean(s.turnover, 20) >= 1e8, group_top_n(s.market_cap, g, 50))` と、`import jquants.classification.sector33 as g`）: 上の5つ以外の引数は、銘柄ごとのConditionの式で、横断関数（`top_n`・`group_top_n`・`rank`・`sum`・`mean`・`count` とその `group_*`）も履歴の関数（`lag`・`rolling_*`）も `market_cap`・`turnover` も書ける。変数も使える（展開して書く）。1つの項は1行に書く。引数は `,` で結ばれ、すべて満たす銘柄が母集団になる。保存済みの Feature の呼び出しと `position` は書けない。
- **2段の母集団**: 段1は、静的な項と規則1・2・4〜6に、横断関数を含まない項（その銘柄の当日の値と自分の履歴だけで決まる項）を掛けたもの。段2は、段1の銘柄だけで、横断関数を含む項を数える（件数・順位・平均）。段2の項が複数あれば、どれも同じ段1の母集団で数え、結果を `&` で結ぶ（順序に依らない。「上位100のうちの上位50」のような入れ子は書けない）。母集団は段1かつ段2のすべての項。entry・filter・exit の横断関数は、この母集団の銘柄だけで数える（今の `markets` と同じ意味）。条件が算出できない日（履歴不足・欠損）の銘柄はその日の母集団の外。`universe` の式は他の役割も自分の結果も読まないので循環しない。
- 先読み: `universe` の式の値も、判断日の 18:00 JST までに分かる値だけ（各値の available_time の規則は他の式と同じ）。判断日 S の母集団で、S+1 の始値の買いを決める。保有中に母集団から外れても、保有は続き、Exit が売り時を決める（Exit の横断関数を含む項は、外れた銘柄では母集団に自分がいないので分からない → 保有銘柄のExitが分からない日はExitなしとして保有を続け `unknown_cells` に記録する。AGENTS §5）。
- 内部の形: 動的な項は、宣言の `universe <条件>` の行（1行1項）として下ろされる。式の評価は、役割の式の前に、段1・段2を別の式として評価した銘柄×日の真偽の表を作り（1段につき1パス）、その日の母集団に重ねる。表は銘柄×日の1バイトで、4,400銘柄×250営業日で約1.1MB。動的な項のある式のノードは、動的な項のない式とは別のノードになる（派生storeの状態も別）。
- 性能（合成データ4,400銘柄×250営業日のStrategy Preview、release、Linux。**Macの本番データでは未測定**）: 動的な項なしは main と同じ（preview 157〜270ms 対 172〜186ms、ピークRSS 105.9MB の同じ。ノイズの範囲）。段1と段2を1本ずつ足すと preview が約350〜500ms（+170〜320ms）、ピークRSS 125.4MB（+19.5MB）。軽い式での値で、1段の費用は式の重さに比例する。
- 診断（未実装）: 同じ変数を `universe(…)` の内と外で使うと、横断関数の数える母集団が違う（内は段1、外は universe）ので値が違う。この情報の診断は今は出さない。

- 保存済みの版に節が残る場合は `qrp universe-strategy-clauses`（`--check` で確認だけ）が `universe(…)` に書き直す（元のスクリプトは `strategies/universe_clauses.ndjson` に残る。結果は変わらない）。内部の宣言（下ろしたあとの `declarations`）とQQLの `inputs` は、これまでどおり節の形で書く。

### 母集団を銘柄の名指しで決める（`codes`）

- ユーザーの要望 2026-12-12（日経レバレッジの ETF〔1570〕とダブルインバース〔1357〕のように、銘柄を固定した Strategy を書きたい））。primary の import の後ろに `codes 1357,1570`、スクリプトでは `universe(code_in(1570, 1357))` と書くと、母集団は名指しした銘柄だけになる。
- 書き方: 銘柄コードの4文字（`instrument_id` の `JP_` の後ろ。数字と英大文字。`130A` も書ける）をコンマで区切って、1〜64個（`CodeSet::MAX`。上限は、絞りを固定の大きさの値として持つため）。並べ替えて重複を除いた物が正規形で、節の順は `codes`→`markets`→`sectors`→`scales`→`price`。`code_in(…)` は1回まで、`$parameter` は書けない（銘柄の組を値で振る用途は今は無い）。書き方が違えば、節は `DSL_INVALID_RESTRICTION`、スクリプトの項は `STRATEGY_UNIVERSE_TERM`。
- **名指しした銘柄は、普通株でなくても母集団に入る**（population.md 規則4 の `product_category` が `"011"` の条件を、名指しした銘柄にだけ外す。ETF〔`014`〕など）。code の形（`^[0-9A-Z]{4}0$`）、分類行の有無・重複（規則1・2・5）、価格（規則6）は今までどおり見る。名指ししていない銘柄・日は `OUTSIDE_PRIMARY_MEMBERSHIP`（候補資格の理由は `MARKET_NOT_SELECTED`）で、その銘柄の列は読まない。
- ほかの節とは AND（`codes 1301,1570 markets 111` は、名指しした中でプライムの物）。データに無いコードは、何も名指ししない（エラーにしない。母集団が空になる）。横断関数（順位・平均）は名指しした銘柄の中で数える。
- 何も書かなければ今までと同じ（正規形・digest・`query_id`・結果は不変）。`codes` を書いた計算は別の計算（id も別）。保有している銘柄が名指しから外れる事は無い（名指しは日で変わらない）。
- ベンチマークの名前: 名指しが8個までは `market@i1357-1570`、それより多い時は個数と正規形の SHA-256（`market@i9x<64桁>`。名前がファイル名になるため）。
- **数量の単位**: 売買単位が1株・10株の ETF は、売買単位の表（[data.md](data.md) §4.25、`quantsdig import-lot-sizes`）に入れた単位で数える。入れていなければ100株ずつ。
- **今の限界**: 式が読めるのは自分の銘柄の列と今ある指数だけで、名指しした別の銘柄の値を式から読む書き方（`of <コード>`）はまだ無い。

### 母集団を市場区分で絞る（`markets`）

- **ユーザー決定 2026-11-09**（ストラテジー自体にどの市場向けかのフィルターが欲しい、という要望で、母集団を絞る形にし、平均も連動させる）。primaryのimportの後ろに `markets 111,112` と書くと、その市場区分（判断日に有効な `classification` の `market_code`。111 プライム・112 スタンダード・113 グロース）の銘柄だけが母集団（universe）になる。Entryの条件ではなく母集団の規則なので、`rank`・`mean`・`group_*` などの横断関数はその市場の銘柄だけを数える（`c.market_code == 111` を条件に書くのとは違い、順位や平均の相手が絞られる）。
- 書けるのは 111・112・113 だけ。3つとも書いた場合と、`markets` を書かない場合は同じ（全市場。正規形・digest・`query_id` は書かない場合と同じ）。コードは並べ替えて重複を除いた正規形（`markets 111,112`）にする。コンマの前後の空白は自由。0件、他の数、`import primary` でないimportの `markets` は拒否する（`DSL_INVALID_MARKETS`、`DSL_RESTRICTION_NOT_PRIMARY`）。保存するFeatureには書けない（`DSL_RESTRICTION_IN_FEATURE`。Featureは全市場で計算する）。QQLの `inputs` だけ `input primary s: equity_bar markets 111` の形で書ける（[qql.md](qql.md)）。
- 選んだ市場の外の銘柄・日は `OUTSIDE_PRIMARY_MEMBERSHIP`（候補資格の理由は `MARKET_NOT_SELECTED`。population.md 規則4b）。分類の行がない日は選べない（規則1・2が先）。`market_code` が空または読めない銘柄は、絞ったときはどの市場にも入らない。市場区分は日ごとに決まるので、市場の変更（例: 2022-04の再編）は変わった日から効く。**事実**: 2022-04の再編より前は旧コード（101〜107）が入っているので、111〜113に絞ると再編前の日は母集団が空になる（データの先頭は2021-10-25）。旧コードを新コードへ読み替えることはしない（1対1に対応しないため）。
- 保有している銘柄が選んだ市場の外になっても、Exitは評価する（strategy.md 4.3。Exitの出力はuniverseの外でも `OUTSIDE_PRIMARY_MEMBERSHIP` にしない）。1つの評価に別々の `markets` を持つ式は混ぜられない（`DSL_RESTRICTION_MIXED`。母集団は評価ごとに1つ）。
- 絞ると式の値が変わるので、`markets` の違う2つは別の計算（計算のidも別）である。保存したFeatureを式に展開して使うときも、横断関数はStrategyの母集団で数える（Feature画面の値は全市場のまま）。

### 母集団を業種・規模区分で絞る（`sectors`・`scales`）

- **ユーザー決定 2026-11-17**（3つとも推奨どおり。S1）。primaryのimportの後ろに `sectors 3050,3100`（東証33業種のコード。判断日に有効な `classification` の `sector33_code`）と `scales core30,large70`（TOPIXの規模区分。`scale_category` の `TOPIX Core30`・`TOPIX Large70`・`TOPIX Mid400`・`TOPIX Small 1`・`TOPIX Small 2` を `core30`・`large70`・`mid400`・`small1`・`small2` と書く）を書ける。`markets`・`price` と一緒に書け、書いた軸は**全部を満たす**銘柄（AND）が母集団になる。1つの軸の中の複数の値はどれか（OR）。横断関数（`rank`・`mean`・`group_*`）の扱い、分類行の日付、保有中の銘柄のExit、`DSL_RESTRICTION_MIXED`、Featureに書けないこと、QQLの `inputs` に書けることは `markets` と同じ。
- 全部の値を書いた場合（33業種すべて、5区分すべて）は、書かない場合と同じ（正規形・digest・`query_id` も同じ）。値は並べ替えて重複を除き、正規形は `markets`→`sectors`→`scales`→`price` の順。書けない値・空の項は `DSL_INVALID_SECTORS`・`DSL_INVALID_SCALES`、同じ節を2回書くと `DSL_INVALID_RESTRICTION`。
- 外れた銘柄・日は `OUTSIDE_PRIMARY_MEMBERSHIP`。候補資格の理由は `MARKET_NOT_SELECTED`（市場区分・業種・規模区分のどれで外れたかは分けない。population.md 規則4b〜4d）。[known-limits.md](known-limits.md) R28。

### 母集団を価格帯で絞る（`price`）

- **ユーザー決定 2026-11-12**（銘柄別では区分と価格帯で絞る（500〜5000のような）。区分は外に出しているので、そこに合わせる）。primaryのimportの後ろに `price 500..5000` と書くと、その日の**調整前の終値**が下限以上かつ上限以下（両端を含む）の銘柄だけが母集団（universe）になる。`markets` と同じ形の母集団の規則で、`rank`・`mean`・`group_*` などの横断関数は帯の中の銘柄だけを数える。`markets` と一緒に書くときは両方を満たす銘柄だけが母集団になる（順序は自由。正規形は `markets` が先、`price` が後: `markets 111,112 price 500..5000`）。
- 書き方（**設計判断**、設計者の決定）: 数は円で、0より大きい有限の数。`500..` は下限だけ、`..5000` は上限だけで、片側だけの帯も書ける。両方を省く（`..`）、下限が上限より大きい、0以下、数でない、`..` がない、同じ節を2回書く、は拒否する（`DSL_INVALID_PRICE_BAND`、同じ節の2回は `DSL_INVALID_RESTRICTION`）。`import primary` でないimportと保存するFeatureには書けない（`markets` と同じ。`DSL_RESTRICTION_NOT_PRIMARY`、`DSL_RESTRICTION_IN_FEATURE`）。QQLの `inputs` だけ `input primary s: equity_bar price 500..5000` の形で書ける。書かない場合は帯なし（正規形・digest・`query_id` は今までと同じ）。
- 判定はその判断日の調整前の終値（`close`。当日の実売買価格で、population.md 規則6・8が見る価格と同じ観測）。調整後の価格では判定しない（水準に意味がないため）。帯の外の銘柄・日は `OUTSIDE_PRIMARY_MEMBERSHIP`（候補資格の理由は `PRICE_OUTSIDE_BAND`。population.md 規則7b）。終値がない・0以下の日は帯の判定より先に規則6が外す。
- **帯の端を出入りする銘柄**: 銘柄は日ごとに帯の中・外を行き来する。外に出た日は、その銘柄の値は `OUTSIDE_PRIMARY_MEMBERSHIP` になり、`instruments` の再エントリー（qql.md）では「外」として連続を切り、帯に戻った日に点灯していれば新たに買う（端で買い直しが増えうる。ユーザー受け入れ済み）。保有している銘柄が帯の外になっても、Exitは評価する（`markets` と同じ）。
- 履歴を引く関数（`lag` など）は、その銘柄自身の過去の値を読む。過去の日が帯の外でも切らない（`markets` と同じ。母集団の判定は判断日の1日だけ）。横断関数は判断日の帯の中だけを数える。
- 絞ると式の値が変わるので、帯の違う2つは別の計算（計算のidも別）である。1つの評価に別々の帯を持つ式は混ぜられない（`DSL_RESTRICTION_MIXED`）。市場の平均（`mkt_return` など）は、帯と市場区分の両方で絞った集合で数える。

### 信用取引残高（`margin_*`、2026-12-06）

- `margin_interest`（[data.md 4.17](data.md)。J-Quants の Standard 以上で取り込んだ分）の行のうち、取引日 D より前の日に公表された最新のもの（`published` < D）を読む。公表は引けの後なので、公表された日そのものの判断では読まず、次の取引日から読む。次の行が公表されるまで同じ行が続く（週次だった頃は約1週間、日次になってからは1日）。
- field: `margin_short`・`margin_long`（売り残・買い残の合計）、`margin_short_negotiable`・`margin_long_negotiable`（一般信用）、`margin_short_standardized`・`margin_long_standardized`（制度信用）は株（`Volume`。分割調整なし。行が続く間に分割があっても数は変えない）。同じ6つに `_value` を付けた名前は金額（円、`turnover` と同じ単位。取得元が金額を出す日の分だけ）。`margin_age` は、読んでいる行の残高の日（申込日）からその取引日までの暦日（`Ratio`）。
- 銘柄にまだ読める行が無ければ `MISSING_ROW`、行はあるがその数が書かれていなければ `MISSING_VALUE`（前の行の値で埋めない）。信用倍率は `c.margin_long / c.margin_short`、出来高に対する買い残は `c.margin_long / c.volume`。
- 週次だった頃の行は取得元が公表日を言わないので、申込日の2つ後の取引日に公表されたとみなす（known-limits R42）。
- 実装: `crates/qrp-dsl/src/eval.rs` の `Lane::margin`。窓をまたぐ行は `InstrumentState::margin` で持ち越す。試験 `crates/qrp-dsl/tests/margin.rs`・`windows.rs`。

### 日々公表信用取引残高（`alert_*`、2026-12-07）

- `margin_alert`（[data.md 4.19](data.md)。J-Quants の Standard 以上で取り込んだ分）の行のうち、取引日 D より前の日に公表された最新のもの（`published` < D）を読む。公表は引けの後とみなし、公表された日そのものの判断では読まず、次の取引日から読む。同じ日に公表された行が複数あれば、残高の日（申込日）が最も新しい行。訂正は同じ申込日で公表日の新しい行なので、訂正が公表された次の取引日から訂正後を読む。
- 取引所が日々公表をやめた後は行が出ないので、**最後の行を読み続ける**。いま日々公表の対象かどうかは `c.alert_age`（残高の日からの暦日）で見る（たとえば `c.alert_age <= 4`）。一度も対象になっていない銘柄は `MISSING_ROW`。
- field（数値。`qrp_data::MARGIN_ALERT_NUMBERS` に `alert_` を付けた名前）: `alert_short`・`alert_long`（売り残・買い残の合計）、`alert_short_negotiable`・`alert_short_standardized`・`alert_long_negotiable`・`alert_long_standardized`（一般・制度）と、それぞれに `_change` を付けた前日比は株（`Volume`。分割調整なし。前日比は負のことがある）。`alert_short_ratio`・`alert_long_ratio`（上場株数に対する比、%）、`alert_short_long_ratio`（取組比率、%）は `Ratio` で、取得元の値のまま。
- field（公表理由、`Condition`）: `alert_restricted`（東証の規制措置）、`alert_daily_publication`（日々公表）、`alert_monitoring`（特別注意）、`alert_restricted_by_jsf`（日証金の貸株申込制限）、`alert_precaution_by_jsf`（日証金の貸株注意喚起）、`alert_unclear`（不明確な情報等による注意喚起）。
- field: `alert_regulation` は東証の規制区分の3桁を数として読んだもの（`002` は 2。書かれていなければ `MISSING_VALUE`）、`alert_age` は読んでいる行の残高の日からその取引日までの暦日（ともに `Ratio`）。
- 行はあるがその数が書かれていなければ `MISSING_VALUE`（取得元の `-`・`*` を含む。前の行の値で埋めない）。
- known-limits R45。実装: `crates/qrp-dsl/src/eval.rs` の `Lane::alert`。窓をまたぐ行は `InstrumentState::alert` で持ち越す。試験 `crates/qrp-dsl/tests/alert.rs`・`windows.rs`。

### 空売り残高報告（`short_pos_*`、2026-12-07）

- `short_positions`（[data.md 4.19](data.md)。J-Quants の Standard 以上で取り込んだ分）の報告のうち、取引日 D より前の日に公表されたもの（`published` < D）を読む。公表された日そのものの判断では読まず、次の取引日から読む。
- 数え方: 報告者（`reporter_key`。報告者・委託者・ファンドの名前の組）ごとに、**最後に公表された報告**（同じ日なら計算日の新しい方）をその報告者のいまの残高とみなす。その残高割合が 0.5%（`qrp_data::SHORT_POSITION_PUBLIC_FROM` = 0.005）以上の報告者だけを数える。0.5% 未満に下がった報告が公表されたら、その報告者は数えなくなる。割合の書かれていない報告は何も変えない。
- field: `short_pos_ratio` は数える報告の残高割合の合計（取得元の値のまま足した小数の割合。0.012 は 1.2%）、`short_pos_shares` はその株数の合計（`Volume`。分割調整なし。株数の書かれていない報告が1つでもあれば `MISSING_VALUE`）、`short_pos_holders` は数える報告者の数、`short_pos_age` はその銘柄の報告が最後に公表された日から取引日までの暦日（数えない報告も含む）。
- 銘柄の報告がまだ1件も公表されていなければ `MISSING_ROW`。報告があって、数える報告者がいなくなれば `short_pos_ratio`・`short_pos_shares`・`short_pos_holders` は 0。
- 公表されるのは 0.5% 以上の残高（と、そこから 0.5% 未満に下がったときの報告）だけなので、合計は空売り全体ではなく「公表されている大口の残高」の合計。割合の単位、下がったときの報告が取得元に載るか、取り込みを始める前から残っていた残高の扱いは known-limits R46。
- 実装: `crates/qrp-dsl/src/eval.rs` の `Lane::short_positions`。窓をまたぐ残高は `InstrumentState::short_positions`（`ShortPositionsHeld`）で持ち越す。試験 `crates/qrp-dsl/tests/short_positions.rs`・`windows.rs`。

### 指数（`topix_*`・`sector_index_*`、2026-12-07）

- `topix_open`・`topix_high`・`topix_low`・`topix_close` は TOPIX（`index_topix`。[data.md](data.md)）の、**その取引日の足**の四本値。どの銘柄でも同じ値。銘柄の `close` がその日の終値であるのと同じに、その日の値をその日に読む（前の日の値は `lag(c.topix_close, 1)`）。
- `sector_index_open`・`sector_index_high`・`sector_index_low`・`sector_index_close` は、その銘柄の東証33業種の業種別指数（`index_bars`。[data.md 4.19](data.md)。J-Quants の Standard 以上で取り込んだ分）の、その取引日の足。業種はその日に有効な分類（`sector_code` と同じ）で、指数のコードは `0040`（水産・農林業）から `0060`（サービス業）まで業種コードの順（`crates/qrp-dsl/src/eval.rs` の `sector_index`）。
- 単位は `Ratio`（指数の値。円ではない）。銘柄との比べ方は、たとえば `pct_change(c.adj_close, 20) - (c.sector_index_close / lag(c.sector_index_close, 20) - 1)`。
- その日の足が無い（取り込んでいない、指数が出ていない日）、分類の行が無い、業種が33業種のどれでもない（`9999` など）ときは `MISSING_ROW`。足はあるがその値が書かれていない（終値だけの指数・期間）ときは `MISSING_VALUE`。前の日の値で埋めない。
- 33業種以外の指数（規模別、配当込みなど）を選んで読む口は無い。known-limits R47。実装: `Lane::index`・`Indices`。試験 `crates/qrp-dsl/tests/index.rs`・`windows.rs`。

### 業種別空売り（`sector_*`、2026-12-06）

- `sector_code` は、その取引日に有効な分類行の東証33業種のコードを数にしたもの（`3700` は輸送用機器。`market_code` と同じ読み方で、行が無ければ `MISSING_ROW`、行にコードが無ければ `MISSING_VALUE`）。
- `short_ratio`（[data.md 4.17](data.md)。J-Quants の Standard 以上で取り込んだ分）は、日と33業種ごとの売りの売買代金（円）。取引日 D の銘柄は、D より前で `short_ratio` に行がある最後の日の、**D に有効な業種**の行を読む（その日の数字は引けの後に出るので、当日の判断では読まない）。
- field: `sector_sell_ex_short`（空売りでない売り）、`sector_short_restricted`（価格規制ありの空売り）、`sector_short_other`（価格規制なしの空売り）は円（`turnover` と同じ単位）。`sector_short_age` は、読んでいる日からその取引日までの暦日（`Ratio`）。空売り比率は `(c.sector_short_restricted + c.sector_short_other) / (c.sector_sell_ex_short + c.sector_short_restricted + c.sector_short_other)`。
- D より前に行のある日が無い・その日にその業種の行が無いときは `MISSING_ROW`（もっと前の日の行で埋めない）。行にその値が無ければ `MISSING_VALUE`。業種の値なので、同じ業種の銘柄は同じ日に同じ値になる。
- 実装: `crates/qrp-dsl/src/eval.rs` の `Lane::sector_shorts`・`SectorShorts`（評価の初めに最後の日までを1度読む）。業種のコードは `InstrumentState::sector_code` で窓を持ち越す。試験 `crates/qrp-dsl/tests/short_ratio.rs`・`windows.rs`。known-limits R43。

### 決算発表予定日（`earnings_in`）

- ユーザー決定（2026-11-08）。その日の判断時点で公表されている決算発表の予定日のうち、**今日以降で最も近いもの**までの日数（暦日。今日が予定日なら0）。`fins` の行の決算区分ごとの予定日（[data.md](data.md#412-決算発表予定日fins-の予定日の列)）から引く。J-Quantsが公表した日（休日は次の取引日）より前の日は、その予定を知らない扱い（先読みにならない）。予定日の変更・延期は公表された日から効く。
- 単位は `Ratio`（日数。`c.earnings_in <= 7` のように数と比べる）。予定日が1つも公表されていない・未定・すでに過ぎた予定だけのときは `MISSING_VALUE`（不明。0や前の値では埋めない）。銘柄に `fins` の行がまだなければ `MISSING_ROW`。「予定日がない」と「予定日を取れなかった期間（データ先頭の5年窓の端）」は区別できない。
- 区分ごと（2026-11-09）: `earnings_in_1q`・`earnings_in_2q`・`earnings_in_3q`・`earnings_in_fy` は、その区分で最後に公表された予定日までの暦日（今日が予定日なら0。その区分の予定が不明・未定・過ぎていれば `MISSING_VALUE`）。`next_period` は `earnings_in` が数えている予定日（今日以降で最も近いもの）が何Qか（1・2・3・4、4は本決算。同じ日に2つあれば早いほう。`earnings_in` が不明なら不明）。保存済みの `sched_*` を読むだけで、データ形式は変わらない。`last_period`（2026-11-09、要望: 決算またぎを区分別に測る）は、その日に効いている `fins` 行の `period`（`1Q`・`2Q`・`3Q`・`FY` を 1・2・3・4。それ以外・決算がまだなければ不明）で、保存済みの列を読むだけでデータ形式は変わらない。次の決算の区分は `next_period`、直前の区分は `last_period`。例: 次が本決算で直前が3Qの日 `next_period == 4 & last_period == 3`。
- 営業日数（2026-11-19、要望: 連休をまたぐと暦日の `earnings_in` では「あと何営業日」が分からず、決算の前に手じまいできない）: `earnings_in_sessions` は、`earnings_in` と同じ予定日（今日以降で最も近いもの）までの**東証の営業日数**（今日が予定日なら0。予定日が休業日なら、その次の営業日までの数）。休業日は暦（[time.md](time.md#6-先の取引日が要る値予定)）の規則で数える: 土日、国民の祝日（法の規則と2019年・2020年・2021年の例外）、年末年始（12/31・1/1〜1/3）。**規則だけで決まる関数**なので、バックテストと日次の判断で同じ日は同じ値になり、先の祝日も同じ規則で数える（J-Quantsの暦は取得できる最新日までしか持たない）。予定が不明・未定の日は `earnings_in` と同じく不明。2000〜2099年の外は不明。単位は `Ratio`。例: 決算の前の最後の営業日に売る `c.earnings_in_sessions <= 1`。**限界**: 取引所が規則の外で休む・開く日（臨時の休場、法の改正）は反映されない。Lakeの暦と食い違う日があれば、その日の前後の値が1ずれる。
- 例: 決算の7日以内を避けるEntryの条件は `c.earnings_in > 7`（予定日が不明の日は条件もunknownになり、その銘柄・日は見送りになって `unknown_cells` に記録される。予定日のない銘柄と、データの先頭の窓の端が丸ごと見送りになる）。不明の日も通すなら `c.earnings_in > 7 | !is_known(c.earnings_in)`。決算前に売るExitは `c.earnings_in <= 1`。
- 注意: `earnings_in` に `lag`・`difference`・`rolling_*` を掛けて「前の日の予定日」を読むことはできない（予定日が過ぎた日は不明で、履歴関数は不明の日を飛ばして数え、その日の出力は不明のまま〔§6〕。決算当日にはたいてい予定日が過ぎているため、`lag(c.earnings_in, 1)` も不明になる）。前の時点で分かっていた予定日を読むには、`value_when(is_known(c.earnings_in), c.earnings_in, start=first)`（最後に予定日が分かっていた日の値）と `bars_since(is_known(c.earnings_in), start=first)`（その日からの観測数）を使う。これらは一度分かれば毎日値を持つので、`lag(…, n)` で読める（2026-11-08、本番の決算更新日60,218件の測定で使用。予定日が当日か前取引日 91.7%、5取引日前に先の予定日が分かっていた 97.5%）。
- `disclosed` は決算短信・予想修正などの開示が使えるようになった日だけで、予定日の公表・変更では真にならない。
- 前回の開示（決算）からの日数は `bars_since(c.disclosed, start=first)`（**営業日数**。`disclosed` が真になった日が0）。`disclosed` は予定日の公表・変更だけの日には真にならないので、この日数は「予定日が更新されてから」ではなく「直近の決算短信・予想修正が効き始めてから」を数える（暦日の日数は出せない。相対的な位置を見るには営業日数で足りる）。前回の開示の時点で分かっていた次の予定日は `value_when(c.disclosed, c.earnings_in, start=first)`、予定日が最後に分かっていた日の値は上の `value_when(is_known(c.earnings_in), …)`。

- 値がない日は、銘柄に行がまだなければ `MISSING_ROW`（`disclosed` も同じ）、行の値がNULL（開示に書いていない、比べる前の値がない、比べる前の値が0以下）なら `MISSING_VALUE`。
- 例: `c.close / c.eps`（PER。単位は `Ratio`）、`c.market_cap / c.eq`（PBR。分割に影響されない）、`c.eq / c.ta`（自己資本比率）、`c.f_div / c.close`（予想配当利回り）、`c.roe >= 0.08`（ROEが8%以上）、`c.np_yoy > 0.3 & bars_since(c.disclosed, start="...") <= 20`。

### 分割調整field（`adj_*`）

- `adj_*` の価格は調整前の値を累積係数 `C_t` で割った値、`adj_volume` は出来高に `C_t` を掛けた値。`C_t` はその銘柄の当日までの `adjustment_factor` の積で、t以降の係数を使わない。係数がNULLまたは欠けた日は係数1（分割なし）として扱い、`adj_*` は調整前と同じ値の比率で続ける（ユーザー決定 2026-10-20）。その日と銘柄は取込の変更ログに記録する。
- 水準に意味がないため、次を拒否する。式の出力単位に含める（`DSL_ADJUSTED_SCALE_OUTPUT`。Feature保存とStrategyのroleに適用）、0以外の定数との比較・加減算（`DSL_ADJUSTED_SCALE_LITERAL`）、銘柄をまたぐ関数の値引数（`DSL_ADJUSTED_SCALE_CROSS_SECTION`）、`Price` との比較・加減算（単位不一致）。
- 価格の水準で絞りたいときは import 行の `price 500..5000`（下の節）。母集団の外に出す絞りでなく、その日の条件の1つとして書くなら調整前の `s.close` を使う（当日の実売買価格。`s.close >= 500 & s.close <= 5000`）。`adj_*` で書く道は上の拒否で塞いである（水準に意味がないため）。市場区分で絞るのは import 行の `markets`（2章の文法）。

### 別置きの系列（`import alt`、2026-12-26。Strategy のスクリプトだけ）

- 書き方: `import alt <relation> [key <entity> | by jp_code] max_age <n>d|none as <alias>`（`by jp_code` は下の「銘柄ごとの系列」、`max_age` は下の「古さの上限」）。**`max_age` は必ず書く**（書かなければ `DSL_ALT_MAX_AGE_REQUIRED`。何を書けばよいかを添えて断る。見えない既定を作らないため、2026-12-26）。`<relation>` は取り込んだ提供元の系列の名前（`<provider>.<dataset>.v<n>`、[data.md](data.md#423-プロバイダーが宣言したrelation既定2026-12-12)）。`key` は系列の中の対象（`entity`）で、書かなければ市場全体の `*`。`primary` にはならない（`import primary alt …` は `DSL_ALT_NOT_PRIMARY`）。`key` の後に何も無い・alias が無い・語が多い・`max_age` の置き場所の違い（`key`・`by jp_code` の後、`as` の前）・日数に `d` が無い／負／小数／36500 より大きい／`NONE` のような綴りの違いは `DSL_MALFORMED_IMPORT`。保存する Feature・QQL の `inputs` にはまだ書けない（後の段）。
- 読む: `alias.<field>`。field は系列の宣言の項目名で、**数**（整数・小数）の項目だけ。単位は `Ratio`、市場 scope（`usdjpy` と同じ。銘柄ごとの値ではない）。alias だけ（`f`）の参照は `DSL_BARE_RECORD_ASSET`。Strategy の役割は銘柄 scope でなければならないので、`if(c.close > 0, f.x, 0)` のように primary の項目と組み合わせて書く（`DSL_OUTPUT_SCOPE_MISMATCH`）。
- 観測日 S の値: S の判断の時刻 D（`availability = instant` は S の 18:00 JST、`next_day`（既定）は S の前の日の終わり）に**読める行**（`usable_from <= D`、[data.md](data.md#423-プロバイダーが宣言したrelation既定2026-12-12)）のうち、**期間 `period` が最も新しい行**の値。期間が同じ行が複数あれば、読めるようになった順で後のもの（訂正）。D より後に読めるようになる行（遅れて届いた訂正を含む）は S の値に入らない。保留された行（公表の時刻が無い行）は読まない。`usable_from` の決め方は変えていない。
- **古さの上限（`max_age`、2026-12-26）**: 読む行の期間 `period` が、その日（観測日 S。日本の日付）の何**暦日**前までなら読むかを、import の行に書く。`max_age 3d`＝S の3暦日前の期間の行まで読み、4日前より古い行しか無い日は `MISSING_FRESH_ROW`（値なし。理由コードは `MISSING_ROW` とは別で、欠損系の理由。履歴関数は欠損日として飛ばす）。`max_age 0d` はその日の期間の行だけ。`max_age none` は上限なし（最新の行を、どんなに古くても読む。**書いて選ぶ**）。暦日にしたのは、提供元の営業日の暦を QDS が知らないため（金曜の行を月曜に読むと3日で、週末をまたぐ系列は `3d` 以上が要る）。期間が S より後の行（先の期間を言う行）は古くない（古さは負）。読める行がまだ1つも無い日は `MISSING_FRESH_ROW` でなく `MISSING_ROW`（古い行が無い）。値が NULL でも、行が古ければ `MISSING_FRESH_ROW`（古さの判定が先）。`MISSING_FRESH_ROW` は欠損系なので、`lag`・`rolling_*` などの履歴関数は古い日を飛ばして前の観測につなぐ（売買停止の日と同じ決定、§6）。窓の中に古い日を混ぜたくない式は、その日の古さ `alias._age` を条件に書く（`_age` を `rolling_max(f._age, 5) <= 1` のように窓で読めば、窓の中の古さを縛れる）。
- **古さを読む（`alias._age`）**: `alias._age` はその日に読む行の古さ（S の日付 − 期間の日付。日数、単位は `Ratio`）。`max_age` に関わらず読め（`max_age 2d` で5日の行の日も 5 を返す）、行がまだ無い日は `MISSING_ROW`。式で `f._age <= 1` のように、日ごとの別の決まりを書ける。系列に `_age` という名の項目があっても、`alias._age` は古さを指す。
- 欠損: 読める行がまだ無い日は `MISSING_ROW`、古さの上限を超える日は `MISSING_FRESH_ROW`、行はあるが値が NULL なら `MISSING_VALUE`（0や前の値では埋めない。伝播は下の §6 のとおり）。
- 評価が止まる（式を評価しない）場合: 期間が時刻の系列（分足など。`period.kind` が `time`）を読む（`DSL_ALT_PERIOD_TIME`。日足の Strategy は1日に1回、18:00 JST の判断で読むので、時刻を指す書き方が無い。2026-12-26、以前は「その日の最後の足」が以後の全日に持ち越されていた）、系列がデータに無い（`DSL_ALT_RELATION_MISSING`）、項目が宣言に無い（`DSL_UNKNOWN_ASSET_FIELD`）、項目が数でない（`DSL_ALT_FIELD_NOT_NUMBER`）、対象の種類（`entity`）が銘柄（`instrument`）の系列を `by jp_code` なしで読む・銘柄でない系列を `by jp_code` で読む（`DSL_ALT_INSTRUMENT_SERIES`）。
- **銘柄ごとの系列**（`import alt <relation> by jp_code max_age <n>d|none as <alias>`、日本株）: 対象の種類が `instrument` の系列を、銘柄ごとの値（銘柄 scope）として読む。`alias.<field>` は `c.close` と同じく、その銘柄のその日の値。【決定（技術判断）】保存した行・取り込みの形は変えず、読む時に鍵を銘柄 id に直す（鍵の体系は行に残っていないので、式の行に `jp_code` と書いて読み方を決める）。
  - 銘柄 `JP_<4文字>` は、鍵 `<4文字>`（`7203`、`285A`）か `<4文字>0`（`72030`。J-Quants の普通株の形）の行を読む。**両方の鍵に行がある銘柄は読まない**（どちらか分からない。その日は `MISSING_ROW`）。どちらも無い銘柄も `MISSING_ROW`。
  - 鍵が「4文字（数字と英大文字）」または「それと `0`」の形でないもの（優先株の `72031`、`ZZ` など）は、どの銘柄にも読まれない。黙って捨てずに、評価の結果（`Evaluation.alt_keys`）に **鍵の数・形が違う鍵の数・両方の鍵がある銘柄の数・読めた銘柄の数** を返す（画面・結果 JSON に出すのは G5）。【未確認】5桁コードの実データの形（優先株などの扱い）は、実データを見てから決める。
  - 読む行の選び方（最新の期間・`usable_from <= D`）は市場全体の系列と同じ。
  - 【事実・測定】合成の値（1,000銘柄×2,550営業日、各銘柄に1日1行、Linux release）の最終日1日の評価が約150 ms（銘柄ごとに系列を作り直す。普通の式は約1 ms）。約4,400銘柄なら線形で約0.7秒【推測】。
- 正規形・digest: 宣言の行は `import alt <relation> key <entity> max_age <n>d|none as <alias>`（`key` が無ければ `key` も書かず、`by jp_code` はそのまま書く。`max_age` は書いたとおり。上限の違う式は別の式で、digest も別）。式から読む系列の名前と対象は式の digest に入る。**その日の系列の版（どの時点の追加までを読んだか）は digest に入らない**（取り込みで行が増えれば同じ式でも値が変わりうる。条件の記録に入れるのは後の段）。
- 派生 store（§7、data.md §4.8）: 系列を読む式の状態は store に**置かない**（毎回、最初の日から計算する。値は store あり・なしで同じ）。【事実】系列への公開は「書き直した日」を記録せず、過去の期間の行が過去の日から読める行として後から届くので、置いた状態は後から届いた行を取りこぼす（この試験で、2月末に置いた状態を3月に届いた2月27日の行の後でも使い、値が古いままだった。`crates/qrp-dsl/tests/alt.rs`）。【事実・測定】状態を使えない分の遅さ（合成の値、500銘柄×2,550営業日、Linux、release）: 銘柄ごとの `cumulative_sum` の最終日の評価が、状態を使える式で約2〜3 ms、使えない式（系列を読む式）で約65〜68 ms（状態を置かない同じ式の約76〜87 ms と同じ程度）。市場全体の状態だけ（`cumulative_max(f.x)` など）の式は、銘柄ごとの計算がなければ差は小さい【推測】。
- **配る版では書けない**（2026-12-26 G5 が済むまで。結果に「どの系列のどの時点の値で計算したか」を残す形がまだ無いため）: [runtime.md](runtime.md) §1.11 の `alt-series`。HTTP の口で本文を見るほか、式を読む所（`import alt` の宣言の読み）でも `DSL_FEATURE_SHUT` で断る（保存済みの Strategy・運用・夜の計算）。
- **運用に結べる、記録に系列の印が残る**（2026-12-26、オーナーの決定: 系列の印を足す）: `import alt` を持つ Strategy の版は、運用（と Paper Trading）に結べる（以前の `OPERATION_ALT_SERIES` の断りは外した）。前進のたびに足す journal の行に、任意の欄 `data_series`（QQL の結果の `data_series` と同じ形。読んだ系列ごとに relation・read・max_age・held・rows・last_fetched_at・last_batch・files・fingerprint・stale_days・keys）を、**その前進の view で系列が持っていた物**として残す。系列を読まない版の行には欄がない（今までと同じ）。1回の前進で足す複数日の行には同じ印が付く。記録は追記のみ（書き直さない）で、旧い行は欄なしで読める。後の前進で `restated`（記録と流し直しの食い違い）が出たら、その行の印と今の系列を比べて、原因が系列への行の追加（過去分の公表の行・訂正）かを切り分けられる。判断の規則（`usable_from` で読む）は変えない。形式番号は無く、旧い build は欄を読み飛ばす。配る版では `alt-series` の塞ぎ（上）が先に効くので、`import alt` の式自体が読めず、運用にも結べない。
- 試験・例は合成の値だけ。

### 保有の状態（`position`。StrategyのExit・exit1だけ）

- **ユーザー決定 2026-10-24**（2段Exit・損切り・利確）: StrategyのExitとexit1は、予約名 `position` で保有の状態を読める（`position.bars_held`、`entry_price`、`first_entry_price`、`high_since_entry`、`low_since_entry`、`lots`、`stage`、`snap.<名前>`。意味と単位は [strategy.md](strategy.md#45-保有を読む売却2段exit損切り利確)）。Scopeは銘柄。
- 他のrole・Featureで書けば `DSL_POSITION_CONTEXT_ROLE`。`position` だけ（fieldなし）は `DSL_BARE_RECORD_ASSET`、知らないfield・宣言していないsnapshotは `DSL_UNKNOWN_ASSET_FIELD`。
- `position` を含む値は点ごとの演算（四則・比較・`&`・`|`・`!` と `abs`・`log`・`sqrt`・`max`・`min`・`if`・`clip`・`between`・`is_finite`・`is_known`・`digital_score`・`linear_score`・`normal_score`）にだけ使える。他の関数の入力にすれば `DSL_POSITION_TIME_OPERATOR`（日をまたぐ演算は保有の前の日を読めないため）。
- 評価器は `position` を読まない。Strategyが式を市場の部分式と点演算に分け、日ループで組む（[strategy.md](strategy.md#45-保有を読む売却2段exit損切り利確)）。

## 4. 型

| 値の種類 | 意味 |
| --- | --- |
| `Scalar<T>` | literalまたはparameter |
| `Series<Scope,T>` | 日×対象の値。Scopeは Instrument（銘柄）、Market（日ごとの集約）、Group（業種キーごと） |
| `Condition<Scope>` | 三値（true / false / unknown）の条件 |

- 単位: `Ratio`、`PercentileRank`、`Price<JPY>`、`Volume`、`AdjustedPrice<JPY>`、`AdjustedVolume`、`Int`。
- 加減算と比較は同じ単位を要求する。乗除は単位を合成する。
- **既定**（2026-12-27。AIの要望）: 単位の拒否（`DSL_UNIT_MISMATCH`。加減算・比較・`max`/`min`・`if` の `then`/`else`・`log`/`sqrt`）のmessageは、単位の名前のあとに直し方と通る例を1つ言う（`close` と `adj_close` は別の単位、円・株数と比は割り算で比にする、同じ種類どうし。例はaliasを `s` として書く）。例が通ることは試験（`a_unit_refusal_gives_an_example_that_compiles`）が確かめる。codeと診断の欄は変えない。`clip` の境界・`swing_*`・`supertrend_*` の単位の拒否はまだ名前だけ。
- **既定**（2026-10-22）: Condition と数値の積は、true の日はその数値、false の日は0（単位は数値の単位）。unknownはunknownのまま。重みを構成銘柄だけに絞るのに使う（`lag(c.market_cap, 1) * c.topix100`）。
- **既定**（2026-10-22）: 2項演算と `rolling_corr` / `rolling_beta` で Scope が違うときは、細かい方の Scope に配る。Market の値はその日の全銘柄・全業種キーに同じ値を配る（`pct_change(c.adj_close) - mean(pct_change(c.adj_close))` は銘柄ごとの超過リターン）。Group の値は、その日の銘柄の業種キー（Group の alias の `sector33` 入力）の値を配り、キーが分からない日はキーの理由でunknownとする。違う alias の Group 同士は `DSL_SCOPE_MISMATCH`。配る関数名（`broadcast`）は作らない。
- 0除算・非有限の結果は理由つきのunknownであり、0にしない。
- `&`、`|`、`!` は三値論理（Kleene。SQLの AND・OR・NOT と同じ）。**ユーザー決定 2026-10-25**: 結果を決める既知の側があれば、もう一方がunknownでも決める（`true | unknown` はtrue、`false & unknown` はfalse）。それ以外でunknownが絡めばunknown（`false | unknown`、`true & unknown`、`!unknown`）。unknownをfalseとして扱うことはない。結果が決まったセルにはreasonが付かない（unknownだった側のreasonは残らない）。両方unknownのときのreasonは算術と同じ合成（左側、ただし右側だけが致命的なら右側）。それまでは片方がunknownなら常にunknownで、snapshotの分からない保有で `… | position.bars_held >= 19` の時間切れが効かなかった。算術・比較は今どおりunknownが伝わる。
- 負のlag・窓は検証エラー。窓は完全窓を要求し、不足を短い窓で代用しない。

## 5. 関数

**既定**: 関数は次の67個とする（2026-12-20に `rolling_median`・`alma` を、2026-12-19に `supertrend_line`・`supertrend_side` を、2026-12-04に `knn_embed`・`knn_count`・`knn_distance` を、2026-11-27に `swing_price`・`swing_side`・`swing_bars`・`swing_event`・`swing_open` を、2026-11-22に `wma` を、2026-11-18に `rolling_mean_abs_dev` を、2026-11-17に `week_index`・`month_index` を、2026-11-09に `if` を、2026-11-08に `min_since`・`max_since`・`mean_since` を、2026-11-06に `sign` を、2026-11-03に `weekday` を、2026-10-29に `random`、2引数の `max`・`min` を足した。2026-10-24に `value_when`、2026-10-28に `rolling_corr_when`・`rolling_beta_when`・`rolling_rank` を足した。下の表）。本番登録案（2026-10-18）で使われた20個と、Strategyで使う関数から選んだ32個に、比べる基準のための `rolling_corr`・`rolling_beta`・`cumulative_sum`・`month_start`・`top_n`・`group_top_n` を足した（ユーザー要望 2026-10-22: 基準をStrategyでも使い、値動きとの相関・逆相関とその遅延、基準の水準に重ねる指標を見たい）。`rolling_cov`、`filter`、`quantile`、`group_zscore`、`broadcast` / `group_broadcast`、`annualize`、`weighted_mean` 系は作らない。

| 関数 | 意味 |
| --- | --- |
| `abs(x)`、`log(x)`、`sqrt(x)` | 点演算。`log` は0以下、`sqrt` は負の入力で利用不可（`DOMAIN_ERROR`）。`log`・`sqrt` は無次元のRatioを要り、単位のある値（円・株数など）は `DSL_UNIT_MISMATCH`。整数（`sqrt(5)`、`log(2)`、`sqrt(252)` のliteral）は単位を持たないので受け入れ、結果はRatio（2026-11-03、ユーザー要望: 分散比 `rolling_std(pct_change(c,5),60) / (sqrt(5) * rolling_std(pct_change(c,1),60))`、年率換算） |
| `sign(x)` | 符号: 正なら1、0なら0、負なら-1（点演算。`f64::signum` と違い0は0）。結果は単位のない数（Ratio）で、`x` の単位は問わない。`position` を含む式にも使える。値が分からなければ分からない（2026-11-06、ユーザー要望で足した持ち越し） |
| `clip(x, lower, upper)` | 境界は有限で `lower <= upper` |
| `random(seed)` | 0以上1未満の乱数（Instrumentの点演算の葉。2026-10-29、ユーザー要望: 同日の無作為銘柄、乱数での検証）。`seed` は0以上の整数literalまたは整数の$parameter。値は (seed, 銘柄ID, 日) だけから決まる固定のハッシュで、窓・再開・日バッチ/全期間・対象銘柄の取り方に依らずbit一致する。式: `mix(x)` を splitmix64 の1回（`z = x + 0x9e3779b97f4a7c15`、`z = (z ^ z>>30) * 0xbf58476d1ce4e5b9`、`z = (z ^ z>>27) * 0x94d049bb133111eb`、`z ^ z>>31`、すべて2^64を法とする）、`name` を銘柄IDのUTF-8のFNV-1a 64bit（初期値 `0xcbf29ce484222325`、素数 `0x100000001b3`）、`day` を日番号（1970-01-01からの日数）をu32にした値として、`h = mix(mix(mix(seed) ^ name) ^ day)`、値は `(h >> 11) / 2^53`。primaryの入力が必要で（式にfieldがなくても、そのimportは使われたものとして扱う）、常に既知で、universeの外の日は他の関数と同じ規則で `OUTSIDE_PRIMARY_MEMBERSHIP`。seedは式の一部としてdigestに入る。Entryの区間解析では[0,1)（`random(1)` は有効なEntry）。同じ値になる確率は日ごと・銘柄の組ごとに2^-53ほどで、`rank(random(s))` の同順位は `rank` の規則（平均順位）、`top_n` は銘柄コードの小さい順。seedを `$parameter` にして portfolio の `grid` の軸にできる（例: `qql_examples` の `portfolio_random_entry_seeds`）。例: `random(1) < 0.02`（約2%の無作為な銘柄・日）、`top_n(random(1), 1)`（毎日の無作為1銘柄。同値は銘柄コードの小さい順）。銘柄ごとに固定の版と、値の中から選ぶ関数は作らない（選ぶのは `if(r < 0.5, a, b)`） |
| `weekday()` | 判断日の曜日（月=1〜金=5）。引数なしの市場の値（全銘柄に同じ値、`Int`）で、先読みはない（2026-11-03、ユーザー要望: 金曜の信号で月曜に買う回を避けたい）。例: `weekday() != 5 & c.close > 0`。曜日は暦の日だけから決まり、暖機はない |
| `week_index()`、`month_index()` | 判断日の暦週・暦月の通し番号（週は月曜始まりで1970-01-05の週が0、月は1970-01が0）。引数なしの市場の値（全銘柄に同じ値、`Int`）で、日付だけから決まる（暖機はない。データの先頭日に依らない）。週・月の境界は `week_index() != lag(week_index(), 1)` のように書く（2026-11-17、上位足の準備〔time.md §7〕。週足・月足を `max_since`・`min_since`・`value_when` で作るための暦の区切り）。例: 今週の高値（週の初日から） `max_since(week_index() != lag(week_index(), 1), c.adj_high, start=first)` |
| `if(condition, then, else)` | 条件で値を選ぶ（点演算。2026-11-09、要望: 成長済みなら損切り幅を3σ、そうでなければ1.5σにする `if(grown, 3, 1.5) * sd`、出来高が大きい日だけ閾値を広げる、など）。`condition` はCondition。`then`・`else` は同じ単位の数値（定数は他方の単位をとる、`max` と同じ）か、どちらもCondition。条件がtrueの日は `then`、falseの日は `else` の値を、その理由ごとそのまま返す。**選ばれない側がunknownでも結果に影響しない**（`&` `\|` の三値論理と同じ向き。`max`・`+` のように理由を合わせない）。条件がunknownの日は条件の理由でunknown（`then`・`else` が同じ既知の値でもunknown。決めるのは条件だけ）。Scopeは3つの引数のうち細かい方（四則と同じ規則）。条件がデータを読むときは `then`・`else` が両方評価される（片方の履歴関数の状態も進む）。**条件がリテラルとparameterだけで決まるとき**（`if($k == 1, a, b)`、`if($f, a, b)`、`if(!$f, a, b)`。2026-11-20、測定: 使わない枝も計算すると順位を切り替える式が約18%遅くなった）は定数に畳み、選ばれた枝だけを計画して計算する（もう一方は評価も状態も持たない。型は両方の枝で検査する）。`position` を含む式にも使える。結果は `then`・`else` の単位（Conditionならば Condition）。Entryの区間解析では `then`・`else` の区間の和。データを読む条件の畳み込みはしない。条件に数値は書けない（`DSL_TYPE_MISMATCH`。`c != 0` と書く）。`digital_score`・`sign`・`clip` は境界が定数のリテラルに限られるのに対し、`if` は境界や値に系列を使える。QQLの `agg` の `if(c, x)`（falseでunknown）とは別物で、QQLの行式の `if` は今までどおり2引数 |
| `max(a, b)`、`min(a, b)` | 2つの値の大きい方・小さい方（点演算。2026-10-29、ユーザー要望: 真のATR `max(high - low, abs(high - lag(close, 1)))` を書く）。a・b は同じ単位の数値で、Scopeは四則と同じ規則で配る。どちらかがunknownなら理由を合わせてunknown（`+` と同じ。決める側が既知でも他方に引きずられる、`&` `\|` の三値論理とは違う）。定数どうしは畳み込まれ、clipの境界にできる。`position` を含む式にも使える。Strategyの `track name = max(...)` の `max(` は集約で、2引数の `max` を保有中の最大にするには `track name = max(max(a, b))` と二重に書く |
| `is_finite(x)`、`is_known(x)` | Condition。unknownの入力に対し `is_finite` はunknown、`is_known` はfalse |
| `between(x, lower, upper)` | 両端を含む。unknownの入力はunknown |
| `digital_score(x, lower, upper)` | 区間内（両端含む）で1、外で0 |
| `linear_score(x, lower, upper)` | `(x-lower)/(upper-lower)` を[0,1]に制限。`lower < upper` |
| `normal_score(x, center, width)` | `exp(-0.5*((x-center)/width)^2)`。`width > 0`（標準偏差） |
| `lag(x, n)` | n観測前（暦日ではない。欠損日は飛ばして数える。§6）。`n >= 0` |
| `difference(x, n=1)`、`pct_change(x, n=1)` | `x(t)-x(t-n)`、`x(t)/x(t-n)-1`（t−nはn観測前）。`n >= 1` |
| `rolling_mean`、`rolling_sum`、`rolling_min`、`rolling_max(x, w)` | 現在を含む直近w観測の完全窓（欠損日は飛ばして詰める。§6）。`rolling_mean` は、窓の値がすべて同じ（ビットまで同じ）なら、ちょうどその値（2026-12-19、旧番号 1521。それまでは和を割った値で、150.123 が10個並ぶ窓の平均は 150.123 と下の桁が違った。`x - rolling_mean(x, w)` が0にならず、それで割る式が `ZERO_DENOMINATOR` ではなく値を返していた。`rolling_zscore` の 2026-12-08 の直しと同じ型）。同じ値でない窓の値は変わらない。同じ値の窓は和を取らないので、和が溢れる大きさの値でもその値を返す（`wma`・`mean_since`・`ema` の seed も同じ）。窓の値がすべて 1e-7 の格子の10進（10進の文字から読んだ価格。`150.123`・`0.0123`。読んで戻して元とビットで同じ値）なら、`rolling_mean` は厳密な平均（窓の値の10進の和を本数で割った値）に最も近い値を返す（2026-12-25、旧番号 1384。それまでは和を足し順に丸めたので、2つの平均が数学的に同じ数になる足で大小が丸めで決まり、建て・手じまいが1本前後することがあった。同じ値の窓の規則は、この規則の特別な場合）。窓に格子へ戻せない値（調整後の価格、`m.close * 1.0001`・`m.close - lag(m.close, 1)` のような式の途中の値）が1つでもある時、本数が2048を超える時、窓の和（価格×1e7×本数）が 2^53 以上の時（1.5e7円の価格で約60本）、平均が0の時は、従来どおり足し順の和を本数で割った値（厳密な値と数 ulp 違うことがある）。`rolling_sum`・`ema`・`wma`・`rolling_zscore` は従来どおり。為替の足の中値（`m.close` など）は、bid と ask が格子の10進なら、その平均に最も近い値。計算の始める足・区切り・並列の切り方によらず、窓の値だけで決まる（known-limits K31・K38） |
| `rolling_median(x, w)` | 現在を含む直近w観測の完全窓の中央値（2026-12-20、Pine の `ta.median` の移植の要望〔旧Issue 1503 の数え直し〕。窓の扱いは `rolling_min` と同じで、欠損日は飛ばして詰める。§6）。wが偶数なら中の2つの平均 `下 + (上 - 下) / 2`（同じ値の2つはちょうどその値）。窓の値がすべて同じ（ビットまで同じ）なら、ちょうどその値。`w >= 1`。単位は `x` と同じ。先を読まない（`proofs/pit/functions.tsv` で `past1`）。値の並び替えは窓ごとに行い、1回の窓で64個までは割り当てない |
| `alma(x, w, offset, sigma)` | 現在を含む直近w観測の完全窓のガウス重みの平均（2026-12-20、Pine の `ta.alma` の移植〔旧Issue 1503 の数え直し〕。窓の扱いは `rolling_mean` と同じで、欠損日は飛ばして詰める。§6）。重みは古い方から `i = 0 … w-1` に `exp(-(i - m)² / (2 s²))`、`m = offset · (w - 1)`、`s = w / sigma`、`Σ 重み·x / Σ 重み`。`offset`（0以上1以下。1で一番新しい日が最も重い）と `sigma`（正。大きいほど山が細い）は数の定数で、省略できない（Pine の既定は 0.85 と 6 だが、ここでは書く）。窓の値がすべて同じ（ビットまで同じ）なら、ちょうどその値。単位は `x` と同じ。先を読まない（`proofs/pit/functions.tsv` で `past1`）。Pine の `floor`（`m` を切り捨てる）は持たない。重みの式は Pine の基準のコードを書き写した物で、TradingView の実機の値とは照らしていない |
| `wma(x, w)` | 加重移動平均（2026-11-22、要望。既定）。現在を含む直近w観測の完全窓で、重みは新しい日から w, w−1, …, 1、`Σ 重み·x / (w(w+1)/2)`。窓の扱いは `rolling_mean` と同じ（先頭のw−1観測は `INCOMPLETE_WINDOW`。欠損日はその日だけ値を出さず、窓はその前の観測につなぐ〔§6〕。2026-12-08 に文を直した。それまでの「窓に欠損のある日は値を出さない」は§6と読みが割れた。値は変わらない）。`w` は整数（`$parameter` にできる）。`ema` の `start` のような起点はない。窓の値がすべて同じ（ビットまで同じ）なら、ちょうどその値（2026-12-19、`rolling_mean` と同じ理由） |
| `rolling_std(x, w, ddof=1)` | 標本標準偏差（ddof=1、n−1 で割る）。`ddof=0` と書くと母標準偏差（n で割る。2026-12-19、チャートソフトのボリンジャーバンドや Pine の `ta.stdev` の既定と同じ割り方。旧Issue 1503）。`ddof` は整数の定数 0 か 1（ほかは `DSL_INVALID_PARAMETER`）で、書かなければ 1（今までの式の値・正準形・ダイジェストは変わらない。書かない `ddof` は正準形に出ない）。`w >= 2`（`ddof=0` でも同じ）。窓の値がすべて同じなら、ちょうど0（2026-12-08。それまでは窓の平均の丸めで1e-17ほどの値になることがあった） |
| `rolling_mean_abs_dev(x, w)` | 直近w観測の完全窓での平均絶対偏差 `Σ|x_i − 窓の平均| / w`（窓の平均は今の窓のもの。日ごとの平均を使う `rolling_mean(abs(x - rolling_mean(x, w)), w)` とは別。2026-11-18、ユーザー許可〔CCIの分母。`(TP - rolling_mean(TP, n)) / (0.015 * rolling_mean_abs_dev(TP, n))`〕）。`w >= 1`、`x` と同じ単位。`rolling_std` と同じく幅（価格の水準ではない）として扱う。窓の値がすべて同じなら、ちょうど0（2026-12-08、`rolling_std` と同じ理由） |
| `rolling_zscore(x, w)` | `(x-窓平均)/標本標準偏差`。標準偏差0は `ZERO_STANDARD_DEVIATION`。窓の値がすべて同じなら標準偏差は0として扱う（2026-12-08。それまでは窓の平均の丸めが分母に残り、0.002が20個並ぶ窓で約−0.97のような値を返していた） |
| `rolling_rank(x, w)` | 直近w観測の完全窓の中での当日の x の百分位順位 `(平均順位-1)/(w-1)`（`rank` と同じ定義を窓の中で使う。同値は平均順位）。値域[0,1]、単位は `rank` と同じ。`w >= 2`（2026-10-28、要望。例: `rolling_rank(m, 60) <= 0.05` で直近60日の下位5%の日） |
| `ema(x, span, start)` | 指数移動平均（再帰）。`start` を1観測目とし、span観測目に最初のspan個の単純平均をseedとし、以後 `(1-α)·前回 + α·x`、α=2/(span+1)。それより前は `INCOMPLETE_PREFIX`。`span >= 1`。pandasの `ewm(span, adjust=False)` を、span観測目をseedに置き換えた列に当てたものと同じ。`start` が違えば値もわずかに違う。**ユーザー決定 2026-10-24**（5年のうち1年しか使えないのでは困るため）: それまでの打ち切り版 `ema(x, span)`（直近 `4·span` 観測の完全窓、重みを合計1に正規化）を置き換えた。2引数の `ema` は `DSL_INVALID_ARGUMENTS`。**同じ値が続く時**（2026-12-19、旧番号 1521）: seed にする最初のspan個の和が、span個目の値をspan回足した和とビットまで同じなら（span個がすべて同じ値ならそうなる。同じ値でなくても和が同じなら、平均は丸めの範囲でその値）、seed はその値そのもの。seed の後は、前回の値が `x` とビットまで同じなら、その `x`（`(1-α)·前回 + α·x` の2つの項の和は、元の値と下の桁が違うことがある）。それまでは、同じ値の列でも `x - ema(x, span, start)` が0にならなかった。持ち越す状態（観測数・和・平均）の形と意味は変わらない（seed の判定は和だけから出す） |
| `rolling_corr(x, y, w)`、`rolling_beta(x, y, w)` | 現在を含む直近w観測の完全窓での x と y の相関係数（[-1,1]に制限）と、y に対する x の回帰係数 `cov(x,y)/var(y)`。`w >= 2`。x と y のScopeが違えば上の規則で配る。窓ごとに x と y の平均を引いてから、偏差の2乗と積を足す（2026-12-08。それまでは `mean(v²)-mean(v)²` の形で、水準に比べて動きの小さい系列で下の桁を失っていた）。偏差の2乗の和が0なら `ZERO_DENOMINATOR`。x・y どちらかが欠けた日は両方で飛ばし、窓はその前の観測につなぐ（下の「履歴関数の窓」）。出力の単位は corr が `Ratio`、beta が x の単位÷y の単位。窓のxかyの値がすべて同じなら、その分散は0として扱う（`rolling_corr` はどちらか、`rolling_beta` はyが同じ値だけなら `ZERO_DENOMINATOR`。2026-12-08）。計算の手間は1日あたり窓の長さに比例する |
| `rolling_corr_when(condition, x, y, w)`、`rolling_beta_when(condition, x, y, w)` | `rolling_corr` / `rolling_beta` を、直近w観測の完全窓のうち `condition` がtrueの日だけで求める（2026-10-28、要望。例: 市場が下げた日だけのβ）。x・y・condition のどれかが欠けた日は3つとも飛ばし、窓はその前の観測につなぐ（`rolling_beta` と同じ。condition が欠損系の理由〔`MISSING_*`、`INCOMPLETE_*`〕でunknownの日も欠けた日と同じ）。condition が致命的な理由（`ZERO_DENOMINATOR`・`DOMAIN_ERROR` など）でunknownの日は飛ばさずに窓に残し、x・y の致命的な理由と同じく窓の最も新しい致命的な理由を出す（condition がfalseの日の x・y の致命的な理由も窓に残す）。2026-12-14、ユーザー決定（値の照合 A4。それまでの文は「condition がunknownの日も欠けた日と同じ」で、実装の振る舞いと読みが割れていた。値は変わらない）。窓のtrueの日が2日未満なら `ZERO_DENOMINATOR`（日数を数えて決める）。平均と偏差は `condition` がtrueの日だけで作る（`rolling_corr` と同じ核）。Scopeと単位は `rolling_corr` / `rolling_beta` と同じ。`condition` がtrueの日の値がすべて同じ窓も、その分散は0として扱う（2026-12-08、`rolling_corr` と同じ） |
| `wilder_mean(x, period, start)` | `start` を1観測目とし、period観測目に最初のperiod個の単純平均をseedとし、以後 `(前回·(period-1)+x)/period`（α=1/periodの `ema`）。それより前は `INCOMPLETE_PREFIX`。欠損日・理由のある日の扱いは§6。同じ値が続く時の seed とその後の扱いは `ema` と同じ（2026-12-19） |
| `cumulative_max(x, start)` | `start` からの累積最大。最初の観測より前は `INCOMPLETE_PREFIX` |
| `cumulative_sum(x, start)` | `start` からの累積和（日の順に足す）。最初の観測より前は `INCOMPLETE_PREFIX`。例: 基準の水準 `cumulative_sum(log(1 + r), start)`。上場からの日数の代わりに `cumulative_sum(c.close * 0 + 1, start)`（start 以後の観測数。start より後に上場した銘柄では上場からの日数。J-Quants の銘柄情報は上場日・上場廃止日を出さないため〔[公式](https://jpx-jquants.com/en/spec/eq-master)、2026-10-28 確認〕、start 以前からある銘柄は start からの数になる。専用の関数は作らない: 2026-10-28） |
| `month_start(x)` | その日を含む暦月の最初の観測市場日の前日（前月最後の観測市場日）の x。月の間は同じ値で、月の最初の日に変わる。前月の値しか使わないので先読みにならない。例: 月初に重みを決める月次リバランス `month_start(c.market_cap)`。暖機は23観測（東証の1か月の観測市場日は23日以下） |
| `bars_since(cond, start)` | 最初のtrueより前は `NO_EVENT`、trueで0、以後のfalseで1ずつ増え、次のtrueで0。`Int` |
| `value_when(cond, x, start, nth)` | D以前で `cond` が最後にtrueだった日の `x`（その日の `x` が分からなければその理由）。最初のtrueより前は `NO_EVENT`。`nth`（整数の定数、1〜8、既定1。2026-11-14、ユーザー許可、要望）を書くと、直近から数えて `nth` 番目にtrueだった日の `x`（`nth` 回に満たなければ `NO_EVENT`）。`nth=2` は `value_when(cond, lag(value_when(cond, x, start), 1), start)` と同じ値で、`nth` を書かない式の正規形・値は変わらない（正規形は省略した `nth` を書かない）。持ち越しの状態は `nth` が2以上のときだけ別の型（直近 `nth` 個の値と理由）で、派生storeでは別のタグ（15）を持つ。`cond` の欠けは `bars_since` と同じくその日だけの理由とし、以後に持ち越さない（§6）。単位とScopeは `x`。例: 抵抗線 `value_when(lag(c.adj_close,3) == rolling_max(c.adj_close,7), lag(c.adj_close,3), start)`（2026-10-24） |
| `min_since(cond, x, start)` / `max_since(cond, x, start)` / `mean_since(cond, x, start)` | D以前で `cond` が最後にtrueだった日からDまで（その日とDを含む）の `x` の最小・最大・平均（2026-11-08、要望: 向きが変わったら打ち切る関数。研究の例: MACDが負から正に変わった日からの最安値）。窓の長さの上限はない。`cond` がまたtrueになるとその日から数え直す（区間は直近のtrueで切れる）。最初のtrueより前は `NO_EVENT`。単位とScopeは `x`。**既定**（2026-11-08、実装者の案）: 区間のうち `cond` か `x` が分からない日（`MISSING_ROW` 以外）があれば、次に `cond` がtrueになるまでその理由を出す（最初のtrueより前に `cond` が分からない日があるときも同じで、その日が最初のtrueだったかもしれないので、後の `cond` がfalseの日も `NO_EVENT` ではなくその理由〔最初の理由〕を出す。`cond` が分かる日だけでtrueがなければ `NO_EVENT`）（最小・最大・平均は、分からない日を飛ばした値が実際と違うため）。行のない日（`MISSING_ROW`）は飛ばして区間は続く（窓が行のない日を数えないのと同じ）。`value_when` などのprefix関数が分からない日を飛ばすのとは違う。`x` の理由はイベント日にも効く（イベント日の `x` が分からなければ区間は分からない）。例: `min_since(c.close > rolling_mean(c.close, 25), c.adj_low, start)`。`mean_since` は、区間の最小と最大がビットまで同じ（区間の値がすべて同じ）なら、ちょうどその値（2026-12-19、`rolling_mean` と同じ理由） |
| `rci(x, w)` | 順位相関指数。`6/(n(n²-1))·Σ_{g=1}^{n-1} g·rolling_sum(sign(x-lag(x,g)), n-g)`（n=w）。同値は0として数え、値域は[-1,1]。`w >= 2` |
| `rank(x)`、`group_rank(x, key)` | 当日の母集団（グループ内）の百分位順位 `(平均順位-1)/(件数-1)`。件数・順位は x（`group_rank` は業種キーも）が分かる銘柄だけで数え、1件なら0.5。分からない銘柄はその理由でunknown（`top_n` と同じ。ユーザー決定 2026-10-22。それまでは1件でも分からない銘柄があれば全員 `INCOMPLETE_MEMBERSHIP`） |
| `top_n(x, n)`、`group_top_n(x, key, n)` | 当日の母集団（グループ内）で x の大きい方から n 件なら true の Condition。`n >= 1`。同値は銘柄コード（`instrument_id`）の小さい順。x（`group_top_n` は業種キーも）が分からない銘柄は数えず、その銘柄はその理由でunknown。分からない銘柄がいても他の銘柄の値は決める（`rank` も同じ。ユーザー決定 2026-10-22）。例: 前日売買代金の上位100 `top_n(lag(c.turnover, 1), 100)` |
| `sum(x)`、`count(x)`、`mean(x)`、`group_sum`、`group_count`、`group_mean(x, key)` | 当日の母集団のうち必要値が既知の構成員だけで集計し、採用件数・除外件数を返す。全員除外・空集合はNULL（`EMPTY_AVERAGE_MEMBERSHIP`）。除外対象は理由が `MISSING_ROW`、`MISSING_VALUE`、`INCOMPLETE_WINDOW`、`INCOMPLETE_PREFIX` の値だけ |

- **谷・山と、その1つ前**（2026-10-28、要望16。新しい関数は足さず、`lag`・`rolling_min`・`rolling_max`・`value_when` で書く。QQLの `qql_examples` の `search_bullish_divergence` と、`tests/search.rs` の総当たりとの照合で確かめた）:
  - 谷（確認遅れ `k`）: `valley = lag(x, k) < lag(rolling_min(x, k), k+1) & lag(x, k) <= rolling_min(x, k)`。D の `k` 営業日前の値が、その前の `k` 日より小さく、後の `k` 日（D まで）より大きくない。D の時点で分かる値だけなので先読みはない（谷は `k` 日遅れて分かる）。**左を厳密にする**のは、底が平ら（同じ最安値が窓に2回）のとき谷が続けて立ち、「1つ前の谷」が同じ底になるのを防ぐため（`lag(x, k) == rolling_min(x, 2*k+1)` の形だとそうなる。testで両方確かめた）。山は `rolling_max` と不等号を逆にする。
  - 最後の谷の値: `low = value_when(valley, lag(x, k), start)`。
  - 1つ前の谷の値: `low_before = value_when(valley, lag(low, 1), start)`（谷の日の前日の `low` が、その1つ前の谷の値。2つ前以降は同じ形を重ねる。または `value_when(valley, lag(x, k), start, nth=2)`、2026-11-14）。
  - 強気のダイバージェンス（価格は安値を切り下げ、オシレーターは切り上げ）: `low < low_before & osc_at > osc_before`（`osc_at`・`osc_before` は `x` を価格、オシレーターを `osc` として同じ形で作る）。直近の谷だけに絞るなら `bars_since(valley, start) <= n`。弱気は `rolling_max` と不等号を逆にする。

- **一目均衡表**（2026-11-27、要望: 一目均衡表の追加。新しい関数は足さず、`rolling_max`・`rolling_min`・`lag` で書く。期間 9・26・52 は書く人が変えられる。test `crates/qrp-qql/tests/fx_search.rs` の `the_ichimoku_lines_are_written_with_the_window_functions` で手計算と照合）:
  - 転換線 `tenkan = (rolling_max(high, 9) + rolling_min(low, 9)) / 2`、基準線 `kijun = (rolling_max(high, 26) + rolling_min(low, 26)) / 2`。
  - 先行スパン1 `lag((tenkan + kijun) / 2, 25)`、先行スパン2 `lag((rolling_max(high, 52) + rolling_min(low, 52)) / 2, 25)`。**既定**: 式が返すのは「その足の位置に描かれている雲」（25本前に計算した値。当日を1本目として26本先に描く慣行に合わせ、ずらしは 26−1 本）。先の足は読まない。チャートが雲を右へ描くときは、ずらす前の値（`lag` の中身）を25本先の位置に置く。
  - 遅行スパンは今の終値を25本前の位置に描く線で、式では `close - lag(close, 25)`（今の終値と25本前の終値の上下）として読む。25本前の足から見た遅行スパンは未来の値なので、判断には使えない（`QQL_LOOKAHEAD` になる形でしか書けない）。

- 横断関数の「当日の母集団」は、primary入力ならuniverse（[population.md](population.md)の規則1・2・4〜6。予算と単元規則の期間を使わない）に入る銘柄、primaryでない入力ならその日に観測された全銘柄とする。FeatureでもStrategy（Filter・Entry・Exit）でも同じであり、Strategyの `rank`・`mean`・`group_*` は予算で買えない銘柄も数える（ユーザー決定 2026-10-21）。表示する対象を絞っても計算の母集団は減らさない。
- `start` はその日以後の最初の営業日を1観測目とする（**既定** 2026-10-24、案。それまでは営業日の00:00 UTCに一致しなければ拒否）。`first` は過去方向にデータを取り足すと後ろの値も変わる（日次の追記では変わらない）。派生storeはmanifestの `first_day` が暦の先頭と違えば使わない（[data.md](data.md#48-派生store前置状態のartifact)）。値は `start` とそれ以降のprefixだけで決まり、表示期間で変わらない。銘柄の上場が `start` より後なら、その銘柄の最初の観測から数える。
- **既定**: parameterの値域宣言、`let`、行コメントは入れない。
- 引数名: 値は `x`（`bars_since` は `condition`、`value_when`・`min_since`・`max_since`・`mean_since` は `condition` と `x`、`value_when` の `start` の次は `nth`。`rolling_std` の窓の次は `ddof`。`rolling_corr` / `rolling_beta` の2つ目は `y`、`rolling_corr_when` / `rolling_beta_when` は `condition`・`x`・`y`）、`lower` / `upper`、`center` / `width`、`lag` / `difference` / `pct_change` は `periods`、窓は `window`、`ema` は `span`、`wilder_mean` は `period`、開始点は `start`、業種キーは `key`。
- **既定**: `group_*` の `key` は `sector33` 入力（bare aliasまたは `.value`）だけを受ける。Group同士の演算は同じaliasのキーを要求する（違えば `DSL_SCOPE_MISMATCH`）。
- **既定**: primaryでない入力の「その日に観測された銘柄」は、`equity_bar` ならその日の日足行がある銘柄、`sector33` ならその日に有効な分類行がある銘柄とする。値が複数の入力を使う場合は、その値が参照する入力すべてで観測された銘柄とする。
- **既定**: 業種キーは観測日に有効な分類行（`effective_from` がその日以前で最新の行）の `sector33_code` とする。母集団判定の「Sの日付の分類行」（[population.md](population.md)）とは別の規則である。
- **既定**: 集計関数（`sum`、`count`、`mean` と `group_*`）はどれも、採用者0件でNULL・`EMPTY_AVERAGE_MEMBERSHIP` とする。業種キーが分からない銘柄は `group_*` の集計に含めない。`group_rank` は業種キーが分からない銘柄を数えない（上の `rank` のユーザー決定 2026-10-22。それまでは、当日の適格な母集団に業種キーが分からない銘柄が1件でもあればその日の全銘柄を `UNKNOWN_GROUP_KEY` とした）。

## 6. 欠損理由

値がunknownのときは理由codeを1つ持つ。画面に出るので、codeは完全一致で守る。

| code | 意味 |
| --- | --- |
| `MISSING_ROW` | その日の行がない |
| `MISSING_VALUE` | 行はあるが値がNULL |
| `INCOMPLETE_WINDOW` | 完全窓に足りない |
| `INCOMPLETE_PREFIX` | 開始点からのprefixが欠けた、またはseed前 |
| `NO_EVENT` | `bars_since`・`value_when`・`min_since`・`max_since`・`mean_since` で最初のtrueがまだない |
| `NON_FINITE_RESULT` | 演算結果が非有限 |
| `ZERO_DENOMINATOR` | 0除算 |
| `ZERO_STANDARD_DEVIATION` | 標準偏差が0 |
| `DOMAIN_ERROR` | 定義域外（`log` の0以下など） |
| `UNKNOWN_GROUP_KEY` | 業種キーが分からない |
| `EMPTY_AVERAGE_MEMBERSHIP` | 集計で採用者が0（欠損系の理由。下の伝播の規則） |
| `OUTSIDE_PRIMARY_MEMBERSHIP` | universe（[population.md](population.md)の規則1・2・4〜6）に入らない銘柄。予算・単元規則の期間では付かない |
| `FILTERED_OUT` | 出力の対象外 |
| `MISSING_FRESH_ROW` | `import alt` の系列で、読む行の期間が行の `max_age` より古い（§3 別置きの系列。欠損系の理由で、履歴関数は欠損日として飛ばす）。「行が無い」（`MISSING_ROW`）とは別 |

伝播の規則:

- 演算の入力に「致命的な理由」（`MISSING_ROW`、`MISSING_VALUE`、`INCOMPLETE_*`、`EMPTY_AVERAGE_MEMBERSHIP`、`MISSING_FRESH_ROW` 以外）があればそれを使い、なければ最初のオペランドの理由を使う。
  - `EMPTY_AVERAGE_MEMBERSHIP` は欠損系に数える（**ユーザー決定** 2026-12-15）: 市場・業種の集計に採用者が1件もない日は、その集計の値の「欠損日」で、履歴関数とprefix関数は銘柄の欠損日と同じに飛ばして前の観測につなぐ。理由: 取引所が終日売買を止めた取引日（2020-10-01。東証の売買システムの障害による終日停止。暦は営業日で、どの銘柄にも行がない。[known-limits.md](known-limits.md) K37）は、どの集計も採用者0件になる。それまでは致命的な理由として窓に残り、その日を含む窓（250日の窓なら約1年）の `rolling_*`・`rolling_corr`・`rolling_beta` が全銘柄で不明になっていた（2026-12-15、探索側の報告）。その日の集計そのものは今までどおり `EMPTY_AVERAGE_MEMBERSHIP`。銘柄の出力では、その日に母集団に入らない銘柄は下の規則で `OUTSIDE_PRIMARY_MEMBERSHIP` になる。
- 窓では、窓内で最も新しい致命的な理由をオペランド順に探す。致命的な理由がなく観測が足りなければ `INCOMPLETE_WINDOW`。
- `ZERO_DENOMINATOR`・`DOMAIN_ERROR` は欠損系の理由（`MISSING_*`、`INCOMPLETE_*`）より優先する。入力に既にある理由だけでなく、その演算で生じる理由も含む（例: 分子が `INCOMPLETE_PREFIX`、分母が既知の0なら `ZERO_DENOMINATOR`。2026-12-14、値の照合 A3 で読みを確かめて書き足した。値は変わらない）。`difference` / `pct_change` は区間内の全観測の理由を合わせ、`lag` はn観測前の観測の理由をそのまま渡す。
- `&` と `|` はKleeneの三値論理（§4。**ユーザー決定 2026-10-25**）: 結果を決める既知の側があれば、もう一方がunknownでも決まり（`false & unknown` はfalse、`true | unknown` はtrue）、理由を持たない。それ以外でunknownが絡めばunknownで、理由は算術と同じ合成（左側、ただし右側だけが致命的なら右側）。それまでは、どちらかがunknownなら結果もunknownだった。`is_known` は理由を持たない。
- prefix関数（`wilder_mean`、`ema`、`cumulative_max`、`cumulative_sum`、`bars_since`、`value_when`）は、入力に理由のある日はその日だけその理由を出し、状態を進めない（その日は観測に数えない）。次の日からは前の状態の続きで計算する（`min_since`・`max_since`・`mean_since` は例外で、`MISSING_ROW` 以外の理由は区間を次のイベントまで分からなくする。上の表）（下の「欠損日」の決定。**既定** 2026-10-24、案: 致命的な理由もその日だけとし、以後に持ち越さない。それまでは致命的な理由を以後すべてに持ち越し、欠損系なら以後 `INCOMPLETE_PREFIX` とした）。
- primary入力を持つ式の銘柄出力は、その日にuniverseに入らない銘柄について、値が分かるか欠損系の理由なら `OUTSIDE_PRIMARY_MEMBERSHIP` とする。例外としてStrategyのExitの出力はこの置き換えをしない（[strategy.md](strategy.md#43-資格と候補)）。
- 横断関数は、universeに入らない銘柄の値を `OUTSIDE_PRIMARY_MEMBERSHIP` とする。`rank` / `group_rank` は同順位を平均順位で数える。**ユーザー決定 2026-10-22**（1銘柄が計算できない日に Strategy 全体を止めるかどうかは、その銘柄だけ見送ると決めた。rankは分からない銘柄を除いて順位を付ける。`top_n` と同じ）: 値（`group_rank` は業種キーも）の分からない銘柄は数えずに自分の理由（キーが分からなければキーの理由）を持ち、他の銘柄は値の分かる銘柄の中で順位を付ける。分母は値の分かる件数−1。それまでは、母集団のうち値が分かる件数が全件数と違えば全員 `INCOMPLETE_MEMBERSHIP` とし、`group_rank` は業種キーの分からない銘柄が1件でもあれば全員 `UNKNOWN_GROUP_KEY` とした。このため `INCOMPLETE_MEMBERSHIP` は出なくなり、欠損理由から削除した。
- 集計は、適格な構成員の値に致命的な理由が1件でもあれば最初のその理由でunknownとする。
- **ユーザー決定 2026-10-24**（欠損日は「飛ばして詰める」）: 格子は暦の営業日（`HolDiv` 1・2）× 銘柄のままとし、履歴関数とprefix関数は、入力が欠損系の理由（`MISSING_*`、`INCOMPLETE_*`、`MISSING_FRESH_ROW`）の日を「欠損日」として飛ばす。欠損日の出力はその入力の理由とする。それ以外の日（値が分かる日と、致命的な理由の日）が観測である。
  - 履歴関数（`lag`、`difference`、`pct_change`、`rolling_*`、`rci`、`rolling_corr` / `rolling_beta`）の窓は、その日までの直近の観測で作る（売買停止の日をまたいで前の観測につなぐ）。欠損日には、`x` 自身の助走の `INCOMPLETE_*` も数える（2026-12-19。`&`・`|`・`if` は片方の枝が分からなくても答えが決まる足があるので、助走の長さが違う枝を入れた式は、分かる足の後に分からない足が来る。例: `x` が「不明、偽、不明、偽、偽」のとき `lag(x, 1)` は「不明、不明、不明、偽、偽」で、1本ずらした「不明、不明、偽、不明、偽」ではない。違うのは助走の中の足だけで、助走の後は1本ずらしと同じ。Pine の `x[1]` は分からない足も1本と数えるので、この頭の数本は Pine と違う。値は変えていない。試験 `crates/qrp-dsl/tests/lag_skips_unknown.rs`）。`rolling_corr` / `rolling_beta` は x と y のどちらかが欠損日の日を両方で飛ばす。
  - 窓が遡る範囲に上限はない（2026-10-24。仕様案どおり。2倍の営業日までとする案はとらない）。窓はその銘柄の直近のn観測（`lag`・`difference`・`pct_change` はn、`rolling_*`・`rci` はn−1を前に持つ）で作り、上場から観測がそれより少ない間だけ `INCOMPLETE_WINDOW` とする。日の値は評価を始めた日で変わらない: 評価は銘柄ごとに、Data Planeの行から数えて要る観測の日まで遡って始める（§7）。例: 5観測の窓は、15日の停止の直後も停止前の観測とつなぐ。
  - prefix関数は欠損日（と致命的な理由の日。上の伝播の規則）の状態を進めず、次の観測で前の状態の続きから計算する（`wilder_mean` / `ema` の観測数もその日を数えない）。
  - 銘柄の上場前の日も欠損日である。`start` より後に上場した銘柄のprefixは最初の観測から数える。

## 7. 評価

- 評価は要求（期間、表示する対象、Settings）ごとに、Data Planeのviewの列を直接読んで行う。保存値をまとめ直した表を作らない。銘柄ごとに連続した列をループし、中間値の領域は1銘柄分（横断関数の引数と結果は日×銘柄の1枚）に限る。
- 共通の部分式は1回だけ計算する。
- **既定**（2026-10-21、P8）: 評価は格子を暦月の窓（[data.md](data.md#3-出力data-planeのrelation)、大きさは[verification.md](verification.md#33-設計の原則)）に分けて日付順に行い、窓ごとにその月のファイルだけをmapする。値と理由は、格子全体を1回で評価したときとbit単位で同じ。窓の境界をまたぐ状態は、次の明示した型（`qrp_dsl::state`。serdeで直列化できる）で次の窓へ持ち越す。
  - 銘柄ごとの履歴関数（`NodeState` の `Lag`・`Difference`・`PctChange`・`Rolling`・`Rci`。型 `History`）: その評価で見た観測の数（評価の最初の日から数える。2026-10-22）と、最後の観測の値・理由、それらが続いた格子の日に並ぶときはその最初の日（2026-10-24。欠損日は飛ばすため。日を観測ごとには持たない）。数は `lag`・`difference`・`pct_change` がn、`rolling_*`・`rci` がn−1。この観測は銘柄ごと・関数ごとに1つだけ持つ（2026-12-16。窓の評価は、その窓で増えた観測と数だけを書き、窓が終わったら持ち越しの観測の古いものを落として後ろに足す。それまでは窓の前の状態と後の状態に同じ観測を2つ持ち、長い窓の関数が多い計画でメモリの山になった。合成 4,400銘柄で250観測の窓が20個のとき、派生storeの作り直しの peak 656MB→323MB）。持ち越した観測が窓の直前の日に1日1つずつ並び、窓に欠損日がなければ（ほとんどの銘柄）、窓の最初のその数の日だけ持ち越した値と窓の値をつないで計算し、残りの日は窓の値だけで計算する。それ以外は観測を集めてから計算する。
  - prefix関数（`Wilder`・`Ema`・`CumulativeMax`・`CumulativeSum`・`BarsSince`・`ValueWhen`）: `wilder_mean` と `ema` は `start` からの観測数・seedまでの和・平均（型は同じ `WilderState`）、`cumulative_max` は最大値、`cumulative_sum` は和、`bars_since` は最後のtrueからの観測数、`value_when` は最後のtrueの日の `x` の値と理由、`min_since`・`max_since`・`mean_since`（`Since`）は最後のtrueの日からの区間の観測数・和・最小・最大と最初に分からなくなった理由。2026-10-24に欠けと致命的な理由の印（`PrefixFlags`）をやめた（§6）。
  - `month_start`（`MonthStart`）: 最後に見た日の暦月、その月の値（月の最初の日の前日の値と理由）、最後に見た日の値と理由。
  - `rolling_corr` / `rolling_beta` と `_when` は、引数を並べた1つの履歴関数として計画する（2026-12-08）。x と y（`_when` は condition も）がそろった日だけを観測とし、直近 `w-1` 観測ぶんの組を窓の状態として持ち越す（持つ量は `rolling_mean` の2倍、`_when` は3倍）。
  - 銘柄ごとの読み出し（`InstrumentState`）: `adj_*` の、窓より前の `adjustment_factor` の積。業種キー（`sector33`）の、窓より前に有効な `classification` 行のcode。窓より前に `classification` 行があるか（非primaryの `sector33` の母集団）。格子の先頭より前の分は、評価の初めに先頭より前の月を1か月ずつmapして求める（業種キーの一覧も同じ走査で、期間の最終日までの全行から作る）。
  - 単純な演算は状態を持たない。横断関数（`rank`、`group_rank`、集計）は日ごとに閉じるので窓の中だけで計算し、universeも窓ごとに作る。
  - prefix関数と `month_start` の型は、派生store（[data.md](data.md#48-派生store前置状態のartifact)）が区切りの日の状態として保存し、そこから評価を再開するためのものでもある（以下「保存するノード」）。ユーザー決定（2026-10-22。再利用されていないのではないか、という利用者の指摘から）: 履歴関数の `History` は保存しない（Data Planeにある入力の値の写しであるため）。再開する評価は履歴関数の窓をData Planeから読み直して計算する。
- **既定**（2026-10-21、P6/P7。2026-10-22に窓の状態をやめて改めた）: 評価の再開。viewに派生storeがあれば、次の規則で再開の日を決める。
  - rootから下へ、各ノードの値が要る最初の日（暦の番号）を、銘柄のノードは銘柄ごとに決める（2026-10-24）。rootは出力の最初の日。履歴関数の入力は、その日からn観測前の日（§6の窓の観測の数）。銘柄はData Planeの行（式が出来高・売買代金・時価総額を読むならその値もある行）から数えるので、欠損日の多い銘柄ほど前になる（上場前までは遡らない）。その日以後に価格行が1つもない銘柄（その日より前に上場をやめた銘柄など）は、履歴関数の入力が「価格行のない日は必ず欠損系の理由になる式」なら、その日から要る（2026-12-15。その銘柄の読まれる日はすべて履歴関数が飛ばす日で、値は入力の理由なので、前の観測を読まない。それまでは最後の行からn観測前まで遡り、上場をやめた銘柄が1つあるだけで評価の始まりがその銘柄の行のある日まで戻って、派生storeから再開しなかった）。そういう式は、価格・出来高・売買代金の列（`daily_market` の行から読む列）と、それだけを引数にする四則・比較・`max`・`min`（定数は混ぜてよい。0の定数で割る式は除く）・単項の関数・履歴関数・prefix関数（`value_when`・`*_since` は除く）。`is_known`・`if`・`&`・`|`、ほかのrelationの列（時価総額・決算・信用など。価格行のない日にも値がある）、市場・業種の値を含む式は、今までどおり行から数える。式が時価総額を読むときは、価格の行だけから数えた日とも比べて早い方をとる（2026-10-25。時価総額のない日・銘柄で価格の窓が短くならないように。それまでは時価総額のある行だけから数え、時価総額が全期間にない銘柄の価格の窓は出力の最初の日から始まって `INCOMPLETE_WINDOW` になった）。市場・業種のlaneは毎日が観測なので、n営業日前（暦の先頭で止める）。横断関数の入力は全laneで最も早い日。`DSL_INSUFFICIENT_HISTORY` と使える最初の開始日は、これと別に窓の幅だけで決める。履歴関数は、親や出力が読む最初の日より前の日の値を計算しない。保存するノードは、その日以前の最も新しい使える区切り（暦の最初からb個の営業日の後）を選び、入力はbから要る。区切りを選ばない保存するノードの入力は、再開しないときと同じく、prefix関数は `start` から（`start` が期間の最終日より後なら要らない）、`month_start` は23観測前から要る。他のノードの入力は同じ日から要る。2つ以上の親を持つノードは最も早い日をとる。
  - 遡る日の数え方（性能）: viewに観測の索引（[data.md](data.md#49-観測の索引)）があり、式が時価総額を読まなければ、索引だけで決める（Data Planeの行を読まない。2026-10-24）。索引がなければ、履歴関数ごとに、近い日（要る最初の日のうち最も遅いものからn営業日前以降）の月だけを全銘柄でmapし、そこで数え切れた銘柄はそれで決める（欠損日のない銘柄はすべてここで決まる）。数え切れない銘柄だけ、全期間の月をmapして数える。どちらのmapも数え終えたら外す。
  - 評価は全ノード・全laneの要る最初の日のうち最も早い日から始める。横断関数のない計画では、銘柄のlaneは、その銘柄の要る最初の日を含む窓まで評価しない（その前の窓では価格を読まず、`adj_*` の調整係数の積と、業種キー・規模区分の行だけを進める）。延ばした分の日は延ばす前の格子の窓より前の別の窓とし（その窓は、式が業種キー・規模区分・非primaryの `sector33` を読まなければ `classification` をmapしない）、延ばす前の日の窓の区切りは変えない（欠損日のない銘柄は延ばす前と同じ窓で評価する）。universeは、横断関数がなければ出力日のある窓だけで作る。横断関数があれば、laneが共有する値（横断関数、市場・業種のlaneのノード）が読まれる最初の日を含む窓から、すべての銘柄を評価する（横断関数がその日の全銘柄を読むため）。それより前の窓は、読まれる銘柄が64未満なら（2026-12-16。helperに分けない数）、その銘柄だけを、状態を持つ関数（履歴関数・prefix関数・`month_start`）のうちその窓で引数が読まれるものだけ評価する（出力・横断関数・universeは作らない。ほかの銘柄は横断関数のない計画と同じく読み出しの状態だけを進める）。64以上なら、それまでどおり全銘柄を評価する。それまでは最初の日から全銘柄を評価していたので、行の長く途切れた銘柄が1つあるだけで、全銘柄を暦の先頭から計算していた。派生storeのバッチはすべての銘柄を評価する。
  - Previewは、区切りがそのノードの再開しないときの入力の最初の日（prefix関数は `start`、`month_start` は23観測前の日）より後のときだけ使う。派生storeのバッチは、保存するノードのすべてに区切りがあるときだけ再開する（1つでもなければ暦の最初から）。
  - 評価は全ノードの要る最初の日のうち最も早い日gから始める。1つ以上の区切りを使い、laneの要る最初の日のうち最も遅い日が必要な最初の日（暖機・`start` を含む）より後なら再開する（2026-12-16。それまではgがその日より後のときだけで、1つの銘柄が暦の先頭から読まれると再開しなかった。バッチはgが1以上なら）。履歴関数はgで空の状態から始める（再開しないときの最初の日と同じで、`seen` はgから数える）。区切りを選んだ保存するノードは、bの日の窓の前で持ち越しの状態をその区切りの状態に置き換える（b=gなら初めから）。bより前のそのノードの値は、そのノードの要る最初の日より前なので、どのノードも出力も読まない。バッチは、bより後の区切りの状態だけを保存する。銘柄の読み出しの状態（`InstrumentState`）はgより前の月から求める。窓は通常の月の窓をgと各bで切ったものとする。
  - 値・理由・出力の日と順序は、再開しないときとbit単位で同じ（`warmup_sessions` も同じ値を返す）。`Evaluation.resumed_after` は評価を始めた日の前日（暦のg−1番目。再開しなければなし）。
  - 業種キーのlaneの保存するノードは、評価する期間に現れる業種キーの状態をすべて持つ区切りだけを使う（1つでも欠ければ再開しない。[data.md](data.md#48-派生store前置状態のartifact)）。
  - プロファイルの区間 `eval.resume` は区切りの探索と読み込みの時間。
- **既定**（2026-10-21、P8）: 評価の出力は窓ごとに出す（`LaneOutput` の `first_day` は出力日の通し番号。窓は日付順、窓の中は対象の順）。呼び出し元は窓のuniverseと出力日を窓ごとに受け取る（`WindowOutput`。Strategyの候補資格に使う）。Data Planeのファイルを開けない・mapできないときは `DATA_PLANE_UNAVAILABLE`。
- **既定**: 評価の失敗code。「暦」はviewの暦（`daily_market` に価格行がある最初の日から。[data.md](data.md#44-暦)）とする。暦の先頭から期間の最終日まで暦日が欠けなく揃っていない、または格子内の営業日でない日に日足行がある場合は `DSL_UNRESOLVED_CALENDAR`。出力scopeと要求した対象の種類（銘柄・業種キー・市場）が違えば `DSL_OUTPUT_SCOPE_MISMATCH`、要求した銘柄がviewにない場合は `DSL_UNKNOWN_TARGET`。暖機または `start` の前の履歴が暦の先頭より前に要る場合は `DSL_INSUFFICIENT_HISTORY` で拒否する（`incomplete_prefix_seed` の値は返さない）。**既定**（9周目）: 期間の開始日だけが早すぎる（`start` は暦に収まる）ときは、messageに開始日の前に要る観測数と、使える最初の開始日を書く（「暦の先頭より前の履歴が必要な式です（開始日の前に21観測が必要）。開始日を2023-02-02以後にしてください」）。`start` が暦の先頭より前の履歴を要るときは開始日を動かしても直らないため、従来の「期間または `start` を後ろに」のmessageとする。画面はcodeに対応した案内を出す（変えない）。**既定**（2026-10-22）: この「使える最初の開始日」は、評価の格子と同じ計算で拒否の前にも求められる（`qrp_dsl::earliest_from`。複数の式を一緒に評価するときは最も長い暖機）。Strategy画面の期間のボタン（「全期間」など）がこれを開始日の下限にする（[strategy.md](strategy.md#1-画面と操作strategy-strategies)）。
- **既定**（2026-10-24、案）: `start` は暦の範囲内のある日の00:00 UTCに一致するtimestampでなければ `DSL_INVALID_START`。営業日でない日（土日・祝日）は次の営業日と同じ値になる。
- **既定**: 正規形とdigest。正規形は、parameter宣言（`$名前:値`、宣言順）、入力宣言（`input [primary] alias: interface` または `import [primary] asset as alias`、宣言順）、式の行からなる。式は二項演算をすべて括弧で囲み、単項は `-(x)` / `!(x)`、関数引数は位置引数にそろえて省略した既定値を補い、業種キーのbare aliasは `alias.value`、timestampはUTCの `"YYYY-MM-DDTHH:MM:SSZ"`、数値は最短の往復表記にする。parameter参照は値に置き換えない（実行時の値はdigestに入らない）。digestは正規形のUTF-8のSHA-256（16進小文字）。
- 解析（outline、名前・説明の下書き）と関数Helpの説明文はFeature用に `crates/qrp-feature` が持つ（[feature.md](feature.md#6-保存とapi既定)）。Strategyの式editor向けはまだない。

## 8. 完了条件

- 2〜6の規則ごとに単体testがある。
- 9の規則ごとに単体testがあり、呼び出しを使った式と、呼び出しを展開した式を手で書いた式は、同じ正規形・digest・結果になる（`crates/qrp-dsl/tests/expand.rs`、`crates/qrp-strategy/tests/expand.rs`、`crates/qrp-cli/tests/feature_call_api.rs`）。

## 9. 保存したFeatureの呼び出し

- **指示**（ユーザー 2026-11-03: Feature を DSL の上で使えるようにする。実行前に展開するなどして、パフォーマンスが変わらない形にする。Feature が式のサンプルだけでは使いにくいため。版は、省略時は最新とし、版の指定もできるようにする。基本的に変えることはないはずなので、常に最新でよい）: StrategyとQQLの式から、保存したFeatureを名前で呼べるようにする。
- **既定**: 呼び出しは実行前の文字列の展開で、評価・型検査・派生storeの経路は変えない。展開した式は手で書いた式と同じASTになるため、計画・派生storeのnode・結果・速度は同じである（`code_tag` を構成するファイルを変えない。派生storeは作り直さない）。展開は `qrp-dsl` の `expand` が、構文解析の前に行う。

```text
call      := name ["@" version] "(" [argument ("," argument)*] ")"
argument  := alias | param "=" value            (aliasが先、paramは後)
value     := int | number | bool | "-" literal | "$" identifier
name      := Featureの名前 (identifier形のもの)
```

- **名前**: 呼び名はFeatureの `name`。識別子形（`[A-Za-z_][A-Za-z0-9_]*`）の名前だけが呼べる。保存のとき、識別子形の名前が組込み関数の名前、または別のFeatureの名前と同じなら `FEATURE_NAME_TAKEN` で拒否する（同じFeatureの新しい版は同じ名前でよい）。識別子形でない名前のFeatureは保存できるが、式から呼べない。名前が未知で `@` もなければ、組込み関数として `DSL_UNKNOWN_FUNCTION` になる。
- **版**: 省略すると、そのFeatureの隠していない最新の版を読む（保存で版が増えれば、省略した呼び出しの意味も変わる。ユーザー決定 2026-11-03。Strategyの保存時に版へ固定しない）。`名前@2(…)` で版を指定でき、隠した版も呼べる。指定した版がなければ `DSL_FEATURE_NOT_FOUND`。同じ名前のFeatureが複数あれば `DSL_FEATURE_AMBIGUOUS`。
- **入力**: aliasは、呼ぶ側の宣言（`import`）のaliasを、Featureの `input` 宣言の順に位置で渡す。数が合わない・interfaceが違うと `DSL_FEATURE_INPUT_MISMATCH`、未知のaliasは `DSL_UNKNOWN_NAME`。Featureのprimaryの入力には呼ぶ側のprimaryを渡す（そうでなければ `DSL_FEATURE_PRIMARY_MISMATCH`。横断関数の母集団がprimaryか否かで決まるため）。
- **parameter**: Featureの `$` parameterは名前だけで渡す（`Period=14`。綴りは宣言のとおり）。値はliteral（負数を含む）か、呼ぶ側の `$parameter`（種類が一致するもの）。省略すると、Featureに保存した初期値。`Number` のparameterに `Int` のliteralを渡すと `N.0` になる。種類違い・未知・重複は `DSL_FEATURE_ARGUMENT`（既存のcodeの `DSL_PARAMETER_TYPE`、`DSL_UNDECLARED_PARAMETER`、`DSL_DUPLICATE_ARGUMENT`、`DSL_ARGUMENT_ORDER` も使う）。
- **展開**: 呼び出しをFeatureの式の括弧書きに置き換える。Featureのaliasは呼ぶ側のaliasに、`$` parameterは渡した値に置き換える。Featureは別のFeatureを呼べる。循環は `DSL_FEATURE_CYCLE`、入れ子が8段（`MAX_CALL_DEPTH`）を超えれば `DSL_FEATURE_TOO_DEEP`、展開後が20,000文字（`MAX_EXPANDED_CHARS`）を超えれば `DSL_FEATURE_TOO_LARGE`（いずれも暫定値）。保存済みのFeatureが現在の型検査を通らなければ `FEATURE_DEFINITION_INVALID`。
- **診断の位置**: 展開した式の中の診断は、書いた式の呼び出しの位置にまとめ、messageの先頭に「`名前@版` の中:」を付ける。式のoutlineも、呼び出しを1つのnodeとして書いた式のspanで返す。解析は `calls`（名前・`feature_id`・解決した版・span・展開後の式）も返し、画面は「展開後の式を見る」に使う。
- **保存**: StrategyとQQLの履歴は、呼び出しを書いたまま保存する（保存形式は変えない）。QQLの `query_id` の正規形も呼び出しのままで、結果の `features` に解決した版を書く。
- **対象**: Strategyの Filter・Entry・Exit・exit1・exit_signal、QQLの `let`・`where`・`measure`・`group_by` などの式、Featureの式。Strategyの `snapshot <名前> = <式>` の式と、`track <名前> = max(<式>) [when <条件>]` の式・条件でも呼べる（行ごとに展開し、展開後の行を共有宣言に戻す。診断が展開した呼び出しの中なら、その式全体を指す。呼び出しの一覧 `calls` には載せない）。QQLの `portfolio` の `strategy.definition` は上のStrategyの式として展開し、`instruments` の式は未対応。
- **Paper**: 日を進めるたびに今のLibraryの最新で展開する。Featureの版が増えて結果が変わると、Paperの再計算の検出（[trading.md](trading.md)）が知らせる。
- **画面**: Strategy・分析指標の式editorは、保存したFeatureの名前を補完し、HelpにFeatureの呼び方（入力の並びとparameter）を出す。分析指標の詳細は「式から呼ぶ」にその書き方を示す。「Strategy用に式をコピー」は置かない（呼べるようになったため）。
- **部品（Strategy の script）**: Strategy の script の断片を保存して `use 部品[@版](…) as 別名` で呼ぶ仕組みは、この呼び出しの上に作る（公開された式は `部品名__名前` という名前の Feature のように解決される。入れ子なし、保有を読む式は Exit だけ）。書き方・規則は [strategy.md](strategy.md#22a-部品useユーザー決定-2026-11-20-部品として作る版を省略したときは最新に解決する部品の追加はしてよい入れ子はなくてよいのちの拡張は視野に入れる) 。

## 10. チャートの線の式（2026-12-18）

- **指示**（ユーザー 2026-12-18: 同じロジックを回せるようにする）: チャートに重ねる線（指標）の定義を、足の式（`input primary m: fx_bar`）として1か所に書く。（段1）。
- **既定**: 表は `qrp_dsl::chart_lines(id, 引数)`（`crates/qrp-dsl/src/chart.rs`）。`id` と引数の並びは画面の `INDICATORS`（`frontend/src/indicators.ts`）と同じ。式を持つのは17種（`CHART_INDICATORS`）: `sma`・`sma2`・`ema`・`wma`・`bb`・`env`・`kc`・`dc`・`ichimoku`・`macd`・`rsi`・`stoch`・`wr`・`cci`・`roc`・`atr`・`adx`。本数は1以上の整数（`bb` は2以上）、帯の幅は数。`bb` の引数は4つ（本数・σ・σ2本目・σ3本目。2本目・3本目は0以上で、0は線なし、σ と同じ値・同じ値の2つ目は線にしない。線は狭い方から `upper2`・`lower2`、`upper3`・`lower3`）。合わない引数・式の無い名前は `None`。
- 式は今ある関数だけで書く（関数は足していない。既存の関数の値も変えていない）。主なもの:
  - `bb` の幅は母標準偏差（n で割る）: `σ * sqrt((n-1)/n) * rolling_std(m.close, n)`（`rolling_std` は標本。2026-12-19 から `rolling_std(m.close, n, ddof=0)` とも書けるが、線の式は値の下の桁を変えないためそのまま）。
  - 真の値幅は `max(m.high - m.low, max(abs(m.high - lag(m.close, 1)), abs(m.low - lag(m.close, 1))))`。最初の足には前の終値が無いので値幅も無い（Wilder の始め方）。`atr`・`kc`・`adx` は `wilder_mean(…, n, start=first)`。
  - `rsi` は `wilder_mean` の上げ・下げから。下げが0なら100（上げも0なら50）。`stoch`・`wr` は高値と安値が同じなら50・−50、`cci` は平均偏差が0なら0。
  - `ichimoku` は計算した足の位置の値（転換・基準・先行1・先行2・終値）。先行を基準−1本先へ、遅行を基準−1本前へ描くのは画面の仕事。
- ブラウザ向けのbuild（2026-12-18、段2の1つ目）: `qrp-dsl` は `wasm32-unknown-unknown` でもbuildできる（verification.md 1章）。遡る本数の上限（`LOOKBACK_CAP`）は64bitでは今までどおり 2^40、32bitでは 2^30。画面から呼ぶ入口は続きの段で足す。
- 式を持たないもの: `fib`（見えている範囲から引く表示）、`spread`（データそのもの `m.spread`）、`psar`・`pivot`・`swing`（今の関数では書けないか、形が違う。続きの段で足す）。
- 突き合わせ（test）: `crates/qrp-dsl/tests/chart_lines.rs` が、合成の足160本（うち20本は動かない足）で17種の全部の線を評価し、`frontend/src/indicators.same.json`（足・式・値）と同じであることを見る（書き直しは `QRP_CHART_LINES_WRITE=1`）。画面の `frontend/src/indicators.same.test.ts` が、同じ足で画面の計算（`linesOf`）をそのファイルの値と足ごとに比べる（差は値の 1e-9 倍まで）。
- 突き合わせで分かった差（2026-12-18、合成の足）: 13種は全部の足で一致。差は `atr`・`kc`・`cci`・`bb` の4種で、どれも画面の側の計算の癖（うち `cci` は直した）。
  - `atr`・`kc`: 画面は最初の足の高値−安値を真の値幅に数える。式は数えない。差は1本ごとに (1 − 1/n) 倍に小さくなる（testは150本目から比べる）。
  - `cci`: n本とも同じ値段の足が続くと、式はちょうど0、画面は ±66.67 だった（画面の平均が累積和で、値段とごくわずかにずれるため）。画面を直した（窓の中で平均を取り直す）ので、今は全部の足で一致する。
  - `bb`: 同じ値段が続く足で、式の幅はちょうど0、画面は 1e-6 ほど（testの `bb` の許す差は 1e-5）。
- 画面はまだ自分の計算で描く（[known-limits.md](known-limits.md) K18）。画面が式の値で描くのは続きの段。
