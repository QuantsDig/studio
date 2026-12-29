# 式の書き方

<!-- sources: docs/spec/dsl.md, docs/spec/strategy.md, crates/qrp-feature/src/help.rs, frontend/src/scriptSnippets.ts, frontend/src/ruleTypes.ts; verified: 2026-11-25 -->

Strategy の売買の条件も、分析指標の値も、QQL の問い合わせの中の式も、同じ**式の言語**で書きます。この言語の名前は **DigScript**（ディグスクリプト）です。この章は、その書き方の案内です。関数・読めるデータ・書ける文の一覧は [式のリファレンス](14-dsl-reference.md) にあります（画面の Help と同じものです）。

編集欄の操作（保存、例の挿入、色分け、診断の見方）は、Strategy を作る章（03）にあります。

## 書きながら調べる

全部を覚える必要はありません。編集欄が書きながら教えます。

- **補完**: 打ち始めると、関数・データの項目・変数の候補が出ます。Tab で入ります（Enter は改行）。
- **引数のヒント**: 関数の括弧の中にカーソルがあると、編集欄のすぐ下に、その関数の引数と短い説明が1行出ます。いま書いている引数は太字です。
- **Help**: {{ui:書き方の説明を表示}} で、関数とデータの一覧・例・カーソル位置の関数の説明が開きます。
- **リファレンス**: すべての関数・データ・文は [式のリファレンス](14-dsl-reference.md) にあります。

## Strategy の script

Strategy は、1行を1つの文とする短いスクリプトで書きます。`#` から行末まではコメントです（意味には影響しません）。

```qrp-script
$n:20
import primary jquants.equity.daily as s

# 250日高値の95%以上にある銘柄を、直近の上がり方の順位で選ぶ
entry(s.adj_close / rolling_max(s.adj_close, 250) >= 0.95, score = rank(pct_change(s.adj_close, $n)), threshold = 0.8)
exit_held(position.bars_held >= $n, s.close < position.entry_price * 0.93)
```

- `$n:20` は**パラメータ**です。式の中で `$n` と書くと、この値になります。値を変えて試せます。小数（`$th:0.5`）や `true` / `false` も書けます。
- `import primary jquants.equity.daily as s` は、使うデータの宣言です。`primary` は売買の対象になる銘柄の集まりを決め、`s` は式の中でそのデータを呼ぶ名前（別名）です。`s.close` は終値、`s.adj_close` は分割で値段の段差をならした終値です。
- `entry(…)` は買う条件です。カンマで区切った条件は、すべて成り立つ銘柄が候補になります。`score` を書くと、候補の優先順位（0〜1の値）と、そのしきい値 `threshold` を決めます。`score` がなければ、候補はみな同点で、銘柄コードの小さい順に買います。
- `exit(…)` は、市場の様子だけで決まる売る条件です。持っていない銘柄でも同じように判断するので、`entry` の買う条件と同じ日に成り立てば、その日は買いません。`position` は読めません。
- `exit_held(…)` は、持っている銘柄にだけ使う売る条件です。`position`（買った値段、持った日数など、いま持っている銘柄の状態）を読めます。持っていない銘柄では判断しないので、買いを止めることはありません。
- `exit(…)` と `exit_held(…)` のカンマで区切った条件は、どれか1つでも成り立てば売ります。2つを両方書いたときは、どちらかが成り立てば売ります。
- 段階で売るときの `exit1(…)`(続けて `exit2(…)`〜`exit4(…)` で最大4段)、候補を絞る `select(…)`、グラフを描く `chart(…)`、保存した部品を呼ぶ `use` もあります。書けるものの一覧は [式のリファレンス](14-dsl-reference.md) にあります。
- `entry` と、`exit` か `exit_held` のどちらか（両方でもよい）が必要です。

対象の銘柄は `universe(…)` で絞ります（書かなければ全銘柄です）。カンマで区切った条件をすべて満たす銘柄だけが、その日の母集団になります。例: `universe(market_in(111,112), price_min(500), price_max(5000))` は、プライム（111）とスタンダード（112）で、判断日の終値が500円以上5000円以下の銘柄です。業種・規模・順位などの項は [式のリファレンス](14-dsl-reference.md#universe-の項) にあります。毎日その日の値で決め直し、持っている銘柄が母集団から外れても、売る条件が成り立つまで持ち続けます。

決まった銘柄だけを相手にする時は、`universe(code_in(1570, 1357))` のように銘柄コードで名指しします。母集団は名指しした銘柄だけになり、ETF のような普通株以外の銘柄も、名指しすれば入ります(名指ししなければ、今までどおり普通株だけです)。名指しは Strategy の `universe` の機能で、QQL の `search` の `codes`(通常の母集団の行を絞るだけ)とは別の物です。入口ごとの違いは下の [ETF などを名指しするとき](#ETF-などを名指しするとき) にまとめてあります。数量は、何もしなければ100株単位です。ETF のように1株や10株で売り買いする銘柄は、試算の結果の「売買単位（名指しした銘柄）」の欄で、その銘柄の1単元の株数を入れて保存すると、次の試算からその単位で数量と予算を数えます(期間のすべての日に、今の単位を当てます。この欄は、家のネットワーク（LAN）の端末からは使えません（この機械の画面か、Tailscale 経由で開いた画面で使えます）)。まとめて入れる時は CSV でも入れられます。CSV は1行目を `code,from,shares` にして、銘柄コード・その単位が始まる日・1単位の株数を並べます(例: `1570,2021-01-04,1`)。証券会社や取引所の一覧を見て自分で書き、`quantsdig import-lot-sizes ファイル名` で入れます。入れた内容は `quantsdig import-lot-sizes --list` で見られます。入れていない銘柄は100株のままなので、今までの結果は変わりません。

### ETF などを名指しするとき

ETF・ETN・REIT など内国株の普通株でない銘柄は、入口によって扱いが違います。同じ言葉で並べると、次のとおりです(通常の母集団とは、名指しをしない時の、内国株の普通株だけの母集団です)。

| 入口 | ETF など | 売買単位 |
| --- | --- | --- |
| Strategy の `universe(code_in(1570, 1357))` | 名指しした銘柄は母集団に入り、式の値も売買も出ます | 売買単位の表の単位で数えます(行がなければ100株) |
| 通常の母集団(名指しなし) | 入りません。式の値も売買も出ません | (普通株は、表に行がなければ100株) |
| QQL `search` の `codes`(第8章) | 名指しではありません。通常の母集団の行を、その銘柄だけに絞ります。ETF などは行が出ず、結果の `codes_not_stocks` に並びます | 行を絞るだけで、売買はしません |
| QQL `search` の `universe: "in_budget"`(第8章) | 通常の母集団に買付の条件を足したものなので、ETF などは入りません | 表を読まず100株で数えます |
| QQL `portfolio`(第8章) | Strategy を流すので、Strategy が名指ししていれば、試算と同じに入ります | 試算と同じ |

- **売買単位は、期間の最後の日の単位を、期間のすべての日に当てます**(前提とルールの K33)。たとえば表に、銘柄Aを1株、銘柄Bを10株と書いた時、A は1株、B は10株、表に行のない銘柄は100株の整数倍で買います。期間の途中で単位が変わった銘柄(たとえば100株から10株へ変わった)は、変わる前の日にも新しい単位が当たります。結果として、変わる前の日に実際より細かく買えたことになります(逆に大きい単位へ変わった銘柄は、前の日に実際より買いにくくなります)。
- **名指しした銘柄の点数が同じ時は、銘柄コードの若い方が先に現金を使います**。現金が足りないと、あとの銘柄は買えない日があります(購入の順は、点数の高い順で、同点は銘柄コードの順です)。
- **信用取引の口座で試算する時**(`account_spec` の `kind: margin`)、保証金の率 `margin_rate` は実行に1つで、銘柄ごとには持ちません。レバレッジ型・ダブルインバース型の ETF・ETN(JPX の率は60%以上)を含む実行は、利用者が `margin_rate` に 0.60 と書きます(省くと30%で数えます)。決まりと近似は前提とルールの K36 にあります。
- 通常の母集団の銘柄(普通株)の扱いは、これまでと変わりません。ETF・REIT も取得はされます(第2章)が、名指しするまで式や売買の対象にはなりません。

### 変数

`名前 = 式` で式に名前を付けられます。名前を書いた場所に、その式を書いたのと同じ意味になります。

```qrp-script
import primary jquants.equity.daily as s
universe(market_in(111,112))

ma25 = rolling_mean(s.adj_close, 25)
ma75 = rolling_mean(s.adj_close, 75)
trend_up = ma25 > ma75

entry(trend_up, s.volume > 100000)
exit(s.adj_close < ma25)
```

- 名前は英数字と `_` です。定義より前の行で使うこと、同じ名前を2回定義することはできません。`entry`・`exit`・`exit_held`・`first` などのキーワードは名前にできません。

## 入力

よく使うのは、日足の `s.close`（終値）・`s.adj_close`（分割をならした終値）・`s.high`・`s.low`・`s.volume`（出来高）です。読めるデータの全部（決算・業種・為替など）は [式のリファレンス](14-dsl-reference.md#読めるデータ) にあります。

保有の状態 `position` の項目は、`exit_held` と `exit1` の中でだけ読めます（`exit` は持っていない銘柄の買いも止める市場の条件なので、`position` は読めません）。`position` を含む式で使える関数は、四則・比較・`&`・`|`・`!` と、`abs`・`max`・`min`・`if`・`clip` など、日をまたがない計算に限ります。

## 型と単位

- 値は、**数**（円、株数、割合など単位を持つもの）、**条件**（成り立つ・成り立たない・分からない）、**整数**に分かれます。`$n:20` は整数、`$th:0.5` は小数のパラメータです。
- 足し算・引き算・比較は、同じ単位どうしでだけできます。`s.close > 1000` のように、数字を直接書いたときは、相手の単位になります。
- 掛け算・割り算は単位を合成します。`s.adj_close / rolling_max(s.adj_close, 250)` は単位のない割合です。
- 条件と数を掛けると、成り立つ日はその数、成り立たない日は0になります（分からない日は分からないまま）。
- 銘柄ごとの値のほかに、その日の全銘柄で1つになる値（`rank`・`mean` など）や、業種ごとの値（`group_*`）があります。これらは、銘柄ごとの値と組み合わせて使えます。合計・件数・平均（`sum`・`count`・`mean` と `group_sum`・`group_count`・`group_mean`）は、値が欠けている銘柄（行がない、値がない、窓の日数が足りない）を除いて数えます。それ以外の理由で分からない銘柄（0で割った、まだ一度も条件が立っていない、など）が1つでもあると、その日のその集計は「分からない」になります。
- 比較は連鎖できません（`a < b < c` は書けません）。`!a > b` は `!(a > b)` と書きます。演算の強さは、弱い順に `|`、`&`、比較、`+ -`、`* /` です。

## 分からない値

値が分からないとき、Quants Dig Studio は 0 や前の日の値で埋めません。**分からない**という状態のまま計算が進み、理由が1つ付きます。

- 条件の `&`（かつ）と `|`（または）は、結果を決められる側があれば、もう一方が分からなくても決まります。`false & 分からない` は成り立たない、`true | 分からない` は成り立つです。それ以外で分からない値が混ざると、結果も分からないままです。
- 買う条件（`entry`）が分からない銘柄は、その日は買いません。売る条件（`exit`・`exit_held`）が分からない日は、売らずに持ち続けます。見送った件数は結果に出ます（`unknown_cells`）。
- `is_known(x)` は x が分かるかを、`is_finite(x)` は有限の数かを返します。分からない値を、自分で別の値に置き換えたいときの入り口です。

理由の一覧は [式のリファレンス](14-dsl-reference.md#値が分からない理由) にあります。画面の診断や判断の詳細に、その名前で出ます。

窓の数え方も覚えておいてください。`rolling_mean(x, 25)` や `lag(x, 5)` の「25」「5」は、暦の日ではなく、**値のある日の数**です。値のない日（売買停止など）は飛ばして、前の値のある日につなぎます（前提とルールの章（10）の R3）。

## 関数

使い分けの目安です。引数と説明は [式のリファレンス](14-dsl-reference.md#関数) の表と、編集欄の引数のヒントにあります。

- 点ごとの計算: `abs`、`log`、`sqrt`、`sign`、`clip`、`max`、`min`、`if`。
- 前の日との比べ方: `lag`、`difference`、`pct_change`。
- 直近の窓の統計: `rolling_mean`、`wma`（加重移動平均。新しい日ほど重い）、`rolling_sum`、`rolling_min`、`rolling_max`、`rolling_median`（中央値。偶数本なら中の2つの平均）、`alma(x, 9, 0.85, 6)`（ガウス重みの移動平均。重みの山の位置 offset と細さ sigma は数で書く）、`rolling_std`（n−1 で割る標本の標準偏差。`rolling_std(x, 20, ddof=0)` と書くと、チャートソフトのボリンジャーバンドと同じ n で割る値）、`rolling_mean_abs_dev`（平均絶対偏差。CCIの分母）、`rolling_zscore`、`rolling_rank`、`rolling_corr`、`rolling_beta`。
- 開始点からの再帰: `ema`、`wilder_mean`、`cumulative_max`、`cumulative_sum`。`start=first` と書くと、データの先頭から数えます。
- 出来事を覚える: `bars_since`、`value_when`、`min_since`、`max_since`、`mean_since`。
- その日の全銘柄の中での位置: `rank`、`top_n`、`group_rank`、`group_top_n`、`sum`、`count`、`mean`。
- 条件の値付け: `is_finite`、`is_known`、`between`、`digital_score`、`linear_score`、`normal_score`。
- 日付: `weekday`（判断日の曜日。月曜が1）。

## 売買ルールの型

何を書けばいいか分からないときの出発点です。Strategy を追加する画面の「型から始める」で選ぶと、次のスクリプトが入ります（書き換えて試算できます）。どれも考え方の例で、成績の良し悪しの見本ではありません。各型の用途（何のための型か）と、買う条件・売る条件のことばは、画面の説明と同じです。試算の結果の先頭には、型そのままのスクリプトなら型の名前と買う・売るのことば（と、型は書き方の例で成績の見本ではないこと）が、それ以外のスクリプトなら書いた式の全文（折りたたみ）が出ます。

### 平均の上抜け

用途: 上向きの流れに乗る（順張り）。買う: 終値が25日平均を、下から上に抜けた日。売る: 終値が25日平均を下回った日。いちばん短い型です。

```qrp-script
import primary jquants.equity.daily as s
entry(s.adj_close > rolling_mean(s.adj_close, 25) & lag(s.adj_close, 1) <= lag(rolling_mean(s.adj_close, 25), 1))
exit(s.adj_close < rolling_mean(s.adj_close, 25))
```

### 上り調子の銘柄

用途: 上向きの流れに乗る（順張り）。買う: 25日平均が75日平均より上にあり、出来高が10万株を超える銘柄（プライム・スタンダード）。売る: 終値が25日平均を下回った日。変数と `universe(…)` の使い方の例です。

```qrp-script
import primary jquants.equity.daily as s
universe(market_in(111,112))

ma25 = rolling_mean(s.adj_close, 25)
ma75 = rolling_mean(s.adj_close, 75)
trend_up = ma25 > ma75

entry(trend_up, s.volume > 100000)
exit(s.adj_close < ma25)
```

### 高値圏の勢い

用途: 上向きの流れに乗る（順張り）。買う: 250日高値の95%以上にある銘柄を、直近20日の上がり方の順位で選ぶ。売る: 20日持ったとき、または買値から7%下がったとき。パラメータ（`$n`）と順位（`score`）の使い方の例です。

```qrp-script
$n:20
import primary jquants.equity.daily as s

# 250日高値の95%以上にある銘柄を、直近の上がり方の順位で選ぶ
entry(s.adj_close / rolling_max(s.adj_close, 250) >= 0.95, score = rank(pct_change(s.adj_close, $n)), threshold = 0.8)
exit_held(position.bars_held >= $n, s.close < position.entry_price * 0.93)
```

### 底の切り上げ

用途: 下げ止まりを見て入る（反転）。買う: 直近の底（谷）が、1つ前の底より高いとき。売る: 終値が直近の底を下回ったとき。「出来事を覚える」関数（`value_when`）の使い方の例です。谷は5日たってから確かめられるので、`lag(…, 5)` で5日前の値を読みます。`value_when(条件, 値, start=first, nth=2)` は、条件が成り立った日を新しい順に数えて2番目の日の値です。

```qrp-script
import primary jquants.equity.daily as s

valley = lag(s.adj_close, 5) < lag(rolling_min(s.adj_close, 5), 6) & lag(s.adj_close, 5) <= rolling_min(s.adj_close, 5)
low = value_when(valley, lag(s.adj_close, 5), start=first)
low_before = value_when(valley, lag(s.adj_close, 5), start=first, nth=2)

entry(valley, low > low_before)
exit(s.adj_close < low)
```

### 相場の勢いで損切り幅を変える

用途: 売り方を決める（損切り幅）。買う: 出来高が10万株を超える銘柄（条件は例）。売る: 買値から、ATR（値幅の平均）の倍数だけ下がったとき。25日平均が75日平均より上のときは3倍、そうでなければ1.5倍です。持っている銘柄の状態（`position`）を読む `exit_held(…)` の例です。

```qrp-script
import primary jquants.equity.daily as s

true_range = max(s.high - s.low, max(abs(s.high - lag(s.close, 1)), abs(s.low - lag(s.close, 1))))
atr = wilder_mean(true_range, 14, start=first)
grown = rolling_mean(s.adj_close, 25) > rolling_mean(s.adj_close, 75)
width = if(grown, 3, 1.5)

entry(s.volume > 100000)
exit_held(s.close < position.entry_price - width * atr)
```

## 書き方の例

### グラフに描く

`chart(…)` の文は、銘柄ごとの確認のグラフに線を描きます。売買の判断には使われません。

```qrp-script
import primary jquants.equity.daily as s

ma25 = rolling_mean(s.adj_close, 25)
@label "25日平均"
ma25_line = ma25

entry(s.adj_close > ma25)
exit(s.adj_close < ma25)
chart(ma25_line)
```

## 診断の読み方

編集欄は、書きながら誤りを教えます。診断には名前（`DSL_…`）、日本語の説明、場所が付きます。よくあるものです。

- 関数名の打ち間違いは、近い名前を「〜のことですか」と添えます。
- 窓が負の数、定数だけの式、数と条件を取り違えた式は、型の誤りとして止まります。
- 単位の違うものを足したり比べたりしたときは、単位の誤りとして止まります。
