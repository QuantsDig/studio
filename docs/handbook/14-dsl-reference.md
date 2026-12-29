# 式のリファレンス（参照用）

式の言語 **DigScript** の、関数・読めるデータ・書ける文の一覧です。

<!-- sources: docs/spec/dsl.md, docs/spec/strategy.md, crates/qrp-feature/src/help.rs, crates/qrp-strategy/src/script.rs, crates/qrp-strategy/src/script_reference.rs, crates/qrp-dsl/src/functions.rs, crates/qrp-dsl/src/reason.rs; verified: 2026-11-23 -->

Strategy の script と式に書けるものの一覧です。この章の表と例は、Quants Dig Studio が script を読み取るときに使う表からそのまま作っています（手で写していません）。そのため、いまの版の画面で書けるものと、この章は一致します。例の script は、どれも実際に読み取れることを確かめてあります。

書き方の考え方と、売買ルールの型は [式の書き方](04-dsl.md) にあります。

AI（Claude など）から使うときは、MCP の `strategy_check` を `help: true` で呼ぶと、この章と同じ一覧が返ります。

## script の形

script は、1行を1つの文として、上から次の順に書きます。

1. パラメータ（`$名前: 値`）
2. 使うデータ（`import …`）と、呼ぶ部品（`use …`）
3. 対象の銘柄の絞り込み（`universe(…)`。書かなければ全銘柄）
4. 変数（`名前 = 式`）と、保有中に残す値（`snapshot`・`track`）
5. 売買の条件（`entry(…)` と、`exit(…)` か `exit_held(…)` のどちらか、または両方）
6. グラフ（`chart(…)`。売買の判断には使いません）

## 売買の条件とグラフ（呼び出しの文）

`名前(条件, …, 名前付きの引数 = 値)` の形で書きます。括弧が開いている間は、次の行へ続けられます。

{{gen:statements}}

## そのほかの行

{{gen:script-lines}}

## universe の項

`universe(…)` の引数は、次の決まった項か、ふつうの条件の式（例: `s.volume > 100000`）です。カンマで区切った項をすべて満たす銘柄だけが、対象の銘柄の集まりになります。順位や平均を求める関数（`rank`・`mean` など）も、この集まりの中で数えます。

{{gen:universe-terms}}

## 読めるデータ

{{gen:inputs}}

`position` は `exit_held(…)` と `exit1(…)` の中でだけ読めます。`snapshot`・`track` で残した値は `position.snap.名前`・`position.track.名前` で読みます。

## 演算子

結び付きの弱い順に並べています（`|` がいちばん弱く、`*` `/` がいちばん強い）。比較は連鎖できません（`a < b < c` は書けません）。

{{gen:operators}}

## 関数

引数の `window`・`periods` は、暦の日数ではなく、値のある日の数です。`start` には日付（`start="2024-01-04T00:00:00Z"`）か、データの先頭を表す `first`（`start=first`）を書きます。

{{gen:functions}}

## 後から分かる値を読む関数（chart だけ）

{{gen:hindsight}}

## 値が分からない理由

値が分からないとき、QuantsDig は 0 や前の日の値で埋めず、理由を1つ付けて「分からない」のまま計算を進めます。画面の診断や判断の詳細には、次の名前で出ます。

{{gen:reasons}}

## 予約語

次の語は、データの宣言などに使うので、別名や変数の名前にできません。関数の名前、`entry`・`exit` などの文の名前、その名前付きの引数（`score`・`threshold` など）、`position` も同じです。

{{gen:keywords}}
