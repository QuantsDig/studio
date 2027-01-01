# 自分のプロバイダーを作る

QuantsDig は、証券会社・取引所・相場の提供元とのやりとりを、**プロバイダー**という別のプログラムに任せています。プロバイダーは決まった形の JSON を話すだけの小さなプログラムで、利用者が自分で作って足せます。この文書は、その作り方の入口です。

- 規格の全文: [docs/spec/provider.md](../spec/provider.md)（Provider Spec。この文書と食い違ったら規格が正）
- AI（Claude Code、ChatGPT など）に作らせるときに渡す文書: [AI.md](AI.md)
- ひな形（読み取りだけ）: [examples/provider-template/](../../examples/provider-template/README.md)
- 注文まで話す模擬の見本と検査の道具: [examples/provider-mock/](../../examples/provider-mock/README.md)

## 1. しくみ

```
QuantsDig（Service）  ⇄  プロバイダー（あなたのプログラム）  ⇄  証券会社の API・ゲートウェイ
        1行に1つの JSON（標準入出力）
```

- QuantsDig がプロバイダーを子プロセスとして起動し、標準入力へ要求を書き、標準出力から答えを読みます。言語は自由です。
- QuantsDig は会社の名前で動きを変えません。プロバイダーが `spec` で宣言した「できること」だけを見ます。
- 鍵やログインは、プロバイダーと会社のあいだのものです。QuantsDig が鍵を預かるのは、宣言で `kind: "secret"` とした欄を本人が画面で入れたときだけで、その値は `hello` のときにそのプロバイダーへ渡すだけです。

## 2. 段階を決める

最初は**読み取りだけ**で作ってください。注文は、読み取りが実口座で合っていることを確かめてから足します。

| 段階 | できること | 要るもの |
| --- | --- | --- |
| 読み取り | 口座の一覧、残高、保有、注文・約定の一覧 | ひな形の3つの関数 |
| 相場 | 今の値（`market.snapshot`・`market.quote`）、履歴（`market.history`） | 規格 §3.2・§3.3・§4.4・§4.5・§7、規約の宣言 §9 |
| 市場に属さないデータ | 自分で決めた形の系列（`data.datasets` の宣言と `data.read`）。鍵・期間・値の型を宣言すると、本体がその形の置き場を作って取り込む | 規格 §3.4・§4.8、規約の宣言 §9、見本は [examples/provider-series/](../../examples/provider-series/README.md)（読み取りだけ。公表の遅れ・訂正を含む。作ったプロバイダーの出力に未来の情報が混ざっていないかは [pit_check.py](../../examples/provider-series/pit_check.py) で外から検査できる）と `mock` の `mock.series.d1`。書き忘れやすい3点は、見本の README に書いてある |
| 日足の形の系列 | 銘柄コード・日・4本値・出来高・調整係数を、上の「市場に属さないデータ」の道で渡す | 見本は [examples/provider-synth-bars/](../../examples/provider-synth-bars/README.md)（読み取りだけ。架空の銘柄・架空の値。公表の遅れ・訂正・価格を言わない日・出来高だけを言う日を含む）。作ったら上と同じ適合検査を流す |
| 1日1つの為替レートの系列 | 通貨ペア・日・円/ドルを、上の「市場に属さないデータ」の道で渡す。値の無い日（休み）は空の `fields` の行で渡す | 見本は [examples/provider-synth-usdjpy/](../../examples/provider-synth-usdjpy/README.md)（読み取りだけ。架空の値。公表の遅れ・訂正・休みの日・同じ値の言い直しを含む）。作ったら上と同じ適合検査を流す |
| 注文 | `orders.place`・`orders.cancel` | 規格 §4.3・§4.6・§5、冪等（同じ `client_id` を2回出さない） |

注文を出すプロバイダーは、誤ると実際のお金が動きます。模擬（`mock`）と検査の道具で形を確かめ、会社のデモ口座やペーパー口座があれば先にそこで試してください。

### 手元のファイル（CSV など）を系列として渡す時: 公表時刻のこと

自分で持っているファイル（CSV・表計算の書き出しなど）を系列にして渡すなら、**行ごとの公表時刻 `published_at`（取得元がその値を公表した時刻）が分かるか**で、QuantsDig がその行をいつから読ませるかが決まります（規格 [data.md](../spec/data.md) 4.23）。

| ファイルの行 | すること | 読めるようになる時 |
| --- | --- | --- |
| 公表時刻が分かる（ファイルにある・取得元の文書で決まっている） | UTC の RFC 3339（`2026-03-03T08:30:00Z`）にして `published_at` に入れる。日本時間で書かれていたら UTC に直す | その時刻から（過去分でも、ふだんの取り込みでも）。時点を指定した読みに出る |
| 公表時刻が分からない | **推し量って入れない**（観測日の終わり、毎日 17:30、など）。`published_at` を省く（規格 [provider.md](../spec/provider.md) 4.8）。推し量った疑いは `pit_check.py` の C6 が注意として出します | 下のとおり。過去分は、時点を指定した読みに出ない |

公表時刻の無い行の読まれ方（事実。QuantsDig の今の動き）:

- **過去分として取り込む場合**（その dataset の取り込みが一度最後まで届く前の行、期間を指定して読み直した行）: 保存はされますが、**時点を指定した読み**（QQL の `series_rows` の `as_of`、Strategy の `import alt`）には出ません。時点を書かない `series_rows` は、持っている行を全部返します。
- **これから続けて取る分**（取り込みが一度最後まで届いた後の、ふだんの取り込み）: 取り込んだ時刻から読めます。取り込んだ時刻より前の時点の試算には出ません。
- **続きの印（`next_cursor`）を返す提供元**は、次の取り込みで続きだけを頼まれます。前の取り込みで保存した「公表時刻の無い」行は、もう来ないので、読めないままです。**返さない提供元**（ファイルを毎回全部読んで返す、など）は、次の取り込みで、前に取った最後の期から頼み直されます（`period_from`。それより前の期を返すと、その答えを含む取り込みの1まとまりが `PROVIDER_BAD_ANSWER` で断られるので、頼まれた期から先だけを返してください）。頼み直された期の公表時刻の無い行は、新しい行として足され、**その取り込みで受け取った時刻から**読めます（受け取る前の時点には出ません）。同じ値をもう一度返しても行は増えず、違う値は、受け取った新しい時刻から読めます。続きの印を返すと、前の期を頼み直されず、同じ行が重なりません。
- 公表時刻の無い過去分を、公表日の記録や `publication.lag` で読めるようにする道は、今はありません（規格に「今は表示だけ。選ぶ口は未実装」）。**過去の試算に使いたいなら、今は、行に公表時刻を入れるしかありません**。分からないなら、過去の試算には使えない行として扱ってください。

`pit_check.py` は、最後に「過去の試算で使えるか」を、検査の合否とは**別に**出します。「失敗なし」は、先読みの疑いが見つからなかったことで、その行が過去の試算で読めることではありません。公表時刻つきの行の数と無い行の数、無い行がどう読まれるかが出ます（合否・終了コードは変わりません）。

見本から作る時は、`examples/provider-series/provider.py` の `SOURCE`（10行）を、自分のファイルを読む処理に替えます。ファイルの場所を環境変数で決めるなら、QuantsDig は `PATH` しか渡さないので、`provider.json` の `env_pass` に名前を書き、`pit_check.py` にも `--env-pass 名前`（または `--provider-json`）を付けます。

### 系列のデータを、QuantsDig が使わない時・断る時

`data.datasets` で宣言した系列は、**宣言か答えの形が QuantsDig の受け入れる範囲に入らないと、取り込まれません**。何が起きるかは、宣言の問題と答えの問題で違います(どちらも、本体の判定を[判定表](../../crates/qrp-cli/tests/golden/provider_data_verdicts.json)に固定し、本体の試験とキットの試験が同じ表を読んでいます)。

**宣言が合わない時: その dataset は「使わない」(取り込みの要求は `409` とコードで断る。何も取り込まない)**

| コード | 使わない物 |
|---|---|
| `SHAPE_NOT_USED` | `shape` が `series` 以外 |
| `ENTITY_NOT_USED` | `entity.kind` が `instrument`・`fx_pair`・`currency`・`market`・`custom` 以外(`equity` などは使わない) |
| `PERIOD_NOT_USED` | `period.kind` が `date`・`time` 以外 |
| `FIELD_TYPE_NOT_USED` | `fields` が空、または `type` が `decimal`・`integer`・`string`・`boolean` 以外(`float`・`number`・`x-…` は使わない。`name` か `type` が文字列でない項目は、数えない) |
| `AVAILABILITY_NOT_USED` | `publication.availability` が `next_day`・`instant` 以外(省略は `next_day`) |
| `NAME_NOT_USED` | プロバイダー名が英小文字・数字・`-`・`_` 以外、または `jquants`・`jpx`・`boj`・`ecb`・`cftc`・`bis`(QuantsDig が自分で読む取得元の名前)。dataset の `id` が英小文字・数字・`.`・`_` 以外(先頭・末尾の `.` も不可)。`schema_version` が 0。`fields` の `name` が英小文字・数字・`_` 以外、重なる、QuantsDig が付ける列の名前(`entity`・`usable_from`・`period`・`period_end`・`published_at`・`fetched_at`・`batch`)と同じ |
| `ACCESS_NOT_GRANTED` | `access` が `GRANTED` でない(dataset に無ければ `spec.data` の `access`) |

`id` か `shape` が文字列でない項目は、そもそも dataset と数えません(`404 DATASET_NOT_FOUND`)。また、`terms.storable` が `YES` か `CONDITIONAL` でないと(宣言が無い・`UNKNOWN`・`NO`)、取り込みは `409 TERMS_NOT_STORABLE` で断ります。`UNKNOWN` は正しい宣言ですが、規約を読んで分かった事実に書き換えるまで、QuantsDig は保存しません。

**答えが合わない時: その答えを含む取り込みの1まとまりは、1行も取り込まない(`502 PROVIDER_BAD_ANSWER`)**

`data.read` の1回の答えの、どの1行でも次に当たると、**その答えを含む取り込みの1まとまり(1回の取り込みで最大20回の `data.read`)の行は、全部捨てられます**(前のまとまりまでに取り込んだ行はそのままです)。`rows` が配列でない。`entity` が空か 200 バイト超。`period` が宣言の種類(`date` は `YYYY-MM-DD`、`time` は UTC の RFC 3339 で `Z` 終わり)でない。頼んだ期間(`period_from` 以上・`period_to` 未満)の外の `period`。`period_end` が `period` より前。`published_at` が UTC の RFC 3339 でない。`fields` が宣言していない欄を持つ。`decimal` が `-?数字(.数字)` の**文字列**でない(JSON の数・`1e5`・`NaN`・`.5` は不可)。`integer` が `-?数字` の文字列でない(64 ビットの範囲)。`string` が文字列でない。`boolean` が真偽値でない。`next_cursor` が文字列でない(空・4096 バイト超も不可)。`complete` が真偽値でない。`complete` が偽なのに `next_cursor` が無い。値が無いこと(欄を省く・`null`)は受け入れます。期間の外の行を断るのは、QuantsDig が期間を付けて頼む時(手での読み直し、cursor を返さないプロバイダーの続き)だけで、期間を付けない取り込みは通ります。

**キットは何を止めて、何を止めないか**

- **`conformance.py --readonly` だけでは、答えの間違いは見えません**(行を読むのは `--mock` の相手だけ。`PART` の行がそう言います)。値を JSON の数で渡す・宣言していない欄を持つ・`period` や `published_at` の形が違う、そして取り込めない `terms.storable`(`UNKNOWN` など)は、`--readonly` だけだと合格になります。**系列を作ったら `pit_check.py` も流してください**。C0 は、答えの形が QuantsDig に断られる形なら**失敗**にします。一方、`terms.storable` が取り込めない値(宣言なし・`UNKNOWN`・`NO`)の時は、失敗にならず**「注意」の行が出るだけ**で、QuantsDig はそのままでは取り込みません。失敗が無くても、C0 の「注意」の行を読んでください。
- `pit_check.py` は、プロバイダーに環境変数を `PATH`(Windows は `SystemRoot` も)しか渡しません(QuantsDig の起動と同じ)。環境変数で動きを変える・鍵を読む実装は、`--env-pass 名前`(複数可)か `--provider-json provider.json`(`env_pass` の名前を渡す)を付けないと、本来と違う動きを検査します(`--env-pass` が無いと「合格」でも、QuantsDig が渡す環境での動きとは限りません)。
- 適合検査 `conformance.py` の 12(宣言。行は `--mock` の相手だけ)と、`pit_check.py` の C0(宣言と、読んだ答えの形)は、**上の「使わない」「断る」に当たる物だけ**を落とします。QuantsDig が受け入れる物を、キットが落とすことはありません。キットが落とす時は、メッセージに QuantsDig のコード(`FIELD_TYPE_NOT_USED` など)が付きます。
- `terms.storable` が取り込めない値の時は、`pit_check.py` が C0 の「注意」で言います(落ちにはしません。`UNKNOWN` は正しい宣言のことがあるからです)。期間の外の行を返す実装も、C0 の「注意」です。
- **検査の出力（提供元の標準エラーの行を含む）を、AI や Issue に貼る前に、秘密（鍵・パスワード・Cookie・URL に埋めた `user:pass@`）が残っていないか自分で見てください。** 検査が伏せる（`conformance.py` は落とす）のは、`password`・`secret`・`api key`・`token`・`Authorization`・`Bearer`・`Cookie` などの語の**後に値らしい並びが続く**行（「token expired」のように語だけの行は対象にしません）、URL の中の `user:pass@`、渡した環境変数の値（12文字以上で鍵らしい値は先頭と末尾の6文字も）を含む行だけです。`conformance.py` は、起動するコマンドの隣の `provider.json` が `kind: "secret"` の `params` を宣言していれば、hello に作り物の鍵を渡し、その値（か先頭・末尾の6文字）が標準エラーに出たら落とします（外へつなぎに行く作りなら `--no-secret-probe` で渡さない）。形の変わった鍵（途中で切れた・分けて書かれた・英小文字だけの値を空白だけで続けた）は見逃しえます。
- キットでは**見えない**物: 前に取り込んだ宣言と食い違う変更(`fields` の並び・型・`entity.kind` を、`schema_version` を上げずに変える。`DECLARED_SCHEMA_CHANGED` で断られる。何を取り込み済みかは QuantsDig の保存の側にしかありません)、暗号化の設定が合わないこと(`SEALING_OFF`)、取り込みの頻度(`rate_limit`)、取得元の実際の値と、人が画面で確かめる保存の条件の確認。
- わざと間違えた20通り(宣言14・答え6)で、QuantsDig が何をして、キットが何を言うかの表は、[examples/provider-mock/README.md](../../examples/provider-mock/README.md) の「わざと間違えた時」にあります。

**取り込んだ行の行き先**: 宣言した名前の系列(`<プロバイダー名>.<dataset の id>.v<schema_version>`)に入り、QQL の `series_catalog`・`series_rows` で読めます。Strategy の式からは `import alt` で読めます(配る版では塞いであります)。**価格(日足)や為替レート(ドル円)として計算が読む道には、まだつながっていません**。日足・ドル円の系列を渡しても、QuantsDig 内蔵の取り込みは置き換わりません。


## 3. 作る手順（読み取り）

**データ（系列）だけを渡すなら、`provider-series` から始めてください**（口座を読む雛形から始めません）。`examples/provider-series/` を自分の作業場所へ複写し、`provider.py` の `SOURCE`（10行）を自分のデータを読む処理に替えます。検査は下の 3. の `conformance.py --readonly` に加えて、`pit_check.py` も流します（§2「手元のファイル」）。

見本の名前は `my_series_provider` です（`-` ではなく `_`。上のとおり、`-` のある名前は `import alt` に書けないため）。複写して自分の名前（例 `my_daily`）にする時は、次の所を同じ名前にそろえます。①`provider.json` の `name`。②`provider.py` の `NAME`（`hello` と `spec` の `provider.name` で名乗る名前。`provider.json` と食い違うと適合検査が指摘します）。③置くフォルダの名前（`…\providers\my_daily\`）。④`provider.json` の `command` の、自分のファイルへのパス（`…/providers/my_daily/provider.py`）。⑤取り込み先の名前 `my_daily.<dataset の id>.v1`（QQL の `"relation"` と、Strategy の `import alt my_daily.<dataset の id>.v1 key <鍵> max_age none as f` で、同じ文字を書く）。`quantsdig provider data my_daily …` と `provider-data-follow` の行も、この名前です。日足の形・為替レートの形は、§2 の表の見本から始めます。下の 1.〜2. は、口座を読むプロバイダーの手順です。

1. `examples/provider-template/` を自分の作業場所へ複写する。
2. `provider.py` の `★ここを書く` の3つの関数（`read_accounts`・`read_balance`・`read_positions`）を、会社の API を呼ぶ処理に置き換える。`NAME` と `VERSION` を決める。
3. 検査を流す。「適合: 落ちた検査なし」になるまで直す。出力の「対象なし」は、宣言していない機能(口座・注文など)の検査を流さなかったこと。`PART` と最後の「ただし実データの検査は未実行」は、宣言の形だけ確認して、取得した行を見ていないこと(行の検査は `--mock` の相手でだけ流せる)です。どちらも失敗ではありませんが、取得した値が正しいことの確認ではありません。終了コードは、`conformance.py` は `PART` があっても 0(落ちた時だけ 1)、`pit_check.py` は「未検査」があると 2(`--strict` で 1)で、決まりが違います。`pit_check.py` を引数なしで流すと(同梱の見本が相手。鍵が1つなので C3 が未検査になり)終了コードは 2 です。失敗ではありません。

   ```
   python3 examples/provider-mock/conformance.py --readonly -- python3 <あなたの provider.py>
   ```

   英語の出力が要る時は、検査の道具(`conformance.py`・`story_check.py`・`pit_check.py`)に `--lang en` を付けます(例: `python3 examples/provider-mock/conformance.py --lang en --readonly -- python3 <あなたの provider.py>`)。文は英語になり、行の並びと終了コードは同じです(既定は日本語)。

   Windows では、手引きの `python3` を `python` か `py -3` に読み替えてください(`python3` が Microsoft Store の入口で、動かないことがあります)。Python が複数ある Windows では、`py -3` が最新の版とは限りません(古い版を指して「3.9 以上が要る」で止まることがあります)。`py -0` で一覧を見て、`py -3.14` のように版を指してください。

   検査の道具(`conformance.py`・`story_check.py`・`pit_check.py`)の出力は UTF-8 です。画面に出す分はそのままで読めます。**ファイルへ流す時**: PowerShell 5.1 では、先に `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` を打ってから流してください(打たないと、日本語が文字化けします)。cmd の `>` はそのままでよい(UTF-8 のバイトで書かれます)。

   この検査は、あなたのプロバイダーを実際に起動して口座を読みます。`--readonly` を付けた検査は、注文（`orders.place`・`orders.cancel`）を一度も送りません。注文の機能を宣言したプロバイダーは `--readonly` の検査で落ちます（注文を出すものを実口座につないだまま検査しないため）。
4. QuantsDig に置く（下の 4.。**QuantsDig 本体が要る**。キットだけでは進めません）。

## 4. QuantsDig に置く（QuantsDig 本体が要ります。キットだけでは進めません）

1. 置く場所を作る。配る版（Windows のアプリ）は `%LOCALAPPDATA%\io.github.quantsdig.studio\home\data\providers\<名前>\`（前の名前のころに入れたままなら、`%LOCALAPPDATA%` の中の、`io.github.` で始まり `.quantsdig` か `.qrp` で終わる名前のフォルダの `home\data\providers\<名前>\`）。コマンドで動かす QuantsDig は `~/.qrp-rs/data/providers/<名前>/`（Windows は `%USERPROFILE%\.qrp-rs\data\providers\<名前>\`。環境変数 `QUANTSDIG_HOME` を決めているなら `~/.qrp-rs` の代わりにそこ。アプリはこの変数を見ない）。フォルダの名前は `provider.json` の `name` と同じにする。`name` は半角の小文字・数字・`-`・`_` で1〜32文字。**Strategy の `import alt` で読ませる系列を渡すなら、名前に `-` を使わず `_` にします**（取り込み先の名前 `<名前>.<dataset の id>.v<schema_version>` の `-` を、`import alt` の書き方が受けないため。QQL の `series_rows` は `-` のある名前でも読めます。名前を変えると取り込み先の名前も変わります）。
2. そこへ `provider.json` と自分のプログラムを置く。`provider.json` の `command` は、動かすプログラム（`python3` など）も自分のファイルも**絶対パス**で書く。QuantsDig が起動する子プロセスには `PATH` と（Windows の）`SystemRoot` しか渡らず、作業フォルダも決まっていません。ログイン時に自動で始まった QuantsDig の `PATH` は、ターミナルのものより短いことがあります（Mac で Homebrew から入れた Python は `/opt/homebrew/bin` にあり、そこは入らない。Windows では `python` がストアの案内用の偽物に当たることがある）。プログラムの中でも、ファイルを相対パスで開かない。`version` は、プログラムが `hello` で答えるものと必ず同じ文字列にする（違うとつながりません）。`name` も同じにする。
3. QuantsDig の画面の「データ設定」→「プロバイダーを見る」を開く。プロバイダーの欄は「データ設定」のページの下のほうにあります（上の目次の「プロバイダー」から飛べます）。QuantsDig を開いたままフォルダを置いたときは、置いただけでは「置かれたプロバイダー」の数に入りません。窓の「再読み込み」を押すと数に入ります。順番は「プロバイダーを見る」→「再読み込み」→一覧の「詳しく」です。英語表示にしても、この窓の中（状態の「承認済み」「未承認」「接続中」と、「再読み込み」「詳しく」「読んで承認する」「接続確認」）は日本語のままです（窓の外の件数の行は英語で出ます）。一覧には、同梱のプロバイダー（gmo-fx など）も、承認するまでは「未承認」で並びます。自分のものを選び、起動コマンドと指紋を読んで**承認**する。承認は、その `provider.json` のバイト列に対するものです。あとで書き換えると未承認に戻ります。
4. 接続先や鍵の欄があれば入れて保存する。「接続確認」のボタンは、承認するまで出ません（未承認の詳細にあるのは「読んで承認する」だけです）。承認すると出るので、押して結果（`hello` が通ったか、`spec` を読めたか）を見る。未承認の時にも見える「状態を調べる」は別の表示で、今の状態の事実の一覧です。コマンドなら `quantsdig provider status <名前>`・`quantsdig provider doctor <名前>`。詳細に「実口座で確かめたか: いいえ（ペーパーのみ）」と出ますが、これは QuantsDig の側にそのプロバイダーを実口座で確かめた記録が無いという表示で、今はどのプロバイダーでもこう出ます。あなたのプロバイダーがどの口座につながっているかは、口座の一覧の `env` に出ます。
5. 「口座」の画面で、そのプロバイダーの口座を QuantsDig の口座として登録する。登録までに「読む前の確認」の窓を2回通ります（口座の一覧を読む前と、残高の見本を読む前）。登録の時の段階は 1（読み取り）に固定で、変えるのは登録のあとです。ひな形のままだと、口座は「ひな形の口座」に [模擬] と付いて出ます（`env` が `SIMULATED` のため）。自分の口座につないだら、`env` を事実（本番は `REAL`、会社のデモは `PAPER`）に直してください。ひな形は現金だけを返し、買付余力と純資産は返しません（返すなら `read_balance` に足します）。

6. **系列を渡すプロバイダーは、5. の口座の登録の代わりに、系列を取り込む。** QuantsDig を動かしたまま（`quantsdig start`）、承認して接続できた提供元に対して、次の順で打ちます。画面には、系列を取り込む口はありません。
   ```
   quantsdig provider data <名前>
   quantsdig provider data <名前> <dataset の id>
   quantsdig provider data <名前> <dataset の id> --yes
   ```
   1行目は、提供元が宣言した dataset の一覧（取り込み先の名前 `<名前>.<dataset の id>.v<schema_version>` と欄。QuantsDig が使わない宣言なら、その理由）です。2行目は、取り込みの計画だけを出します（提供元には何も頼まず、何も保存しません。保存の条件、取り込み済みの行数など）。3行目が実際の取り込みで、終わると「取り込んだ: 取り込み先 要求 N 回 足した行 N 同じ値で足さなかった行 N 公表時刻が無く読まない行 N」と出ます。最後の数が、上の「手元のファイル」で言う、時点を指定した読みに出ない行です。`--yes` は、計画を見たあとにだけ付けます。`terms.storable` が `CONDITIONAL` の dataset は、条件を読んだあとで `--terms-ok` も付けます。期間を決めて読み直すなら `--period-from`・`--period-to` を付けます。API は `POST /api/providers/<名前>/data` で、同じ検査を通ります。
   - **Windows のアプリ版は、`quantsdig` とだけ打っても見つかりません**(インストーラは PATH に足しません)。アプリを開いたまま(アプリが Service を動かしています)、PowerShell に次をそのまま貼ります。その窓だけ `QUANTSDIG_HOME` をアプリの home に合わせ、フルパスで呼びます。コマンドは、home の中の Service の記録から接続先の port を探すので、home が違うと「QuantsDig の home が見つかりません」と出ます。`stop`・`start`・`status` など、ほかのコマンドも同じです。環境変数を足さずに打つと `not installed` などと出て、アプリの Service は止まりません(`stop` が「動いていない」と答えるときも、見た home の場所を一緒に出します)。アプリの Service を止めるには、通知領域のアイコンのメニューの「終了」を使うか、この窓で `QUANTSDIG_HOME` を合わせてから `stop` を打ちます。アプリの home とは別の home が増えるので、`quantsdig install` は打たないでください。最後の行は、取り込み元の状態を出すだけです。
     ```
     $app = "$env:LOCALAPPDATA\io.github.quantsdig.studio"
     $mark = "$app\home-in-place"
     $env:QUANTSDIG_HOME = if (Test-Path "$app\home") { "$app\home" } elseif (Test-Path $mark) { "$env:LOCALAPPDATA\$((Get-Content $mark -Raw).Trim())\home" } else { "$app\home" }
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider status
     ```
     home の場所は 1. と同じで、アプリが選ぶ順と同じに選んでいます。①アプリの場所(`…\io.github.quantsdig.studio\home`)に home があれば必ずそれ、②無くて、前の名前の置き場に home があるときだけ、その置き場の home、③どちらも無ければ①の場所。②のために、アプリは `home-in-place` にその置き場のフォルダ名を書いておき(アプリが起動するたびに書き直すか消します)、3行目がそれを読みます。前の名前を自分で書かずに済みます。②の `home-in-place` の読みは、更新した Windows の実機で確かめました。新しく入れた機械の `…\io.github.quantsdig.studio\home` は、まだ実機で確かめていません。
     続けて、上の3つのコマンドを**同じ窓で**打つ時は、`quantsdig` の所をフルパスに替えます。`my-provider` と `my-dataset` は、自分の取り込み元の名前と dataset の id に替えます。順に、一覧を見る、計画だけを見る、実際に取り込む、です。1行ずつ打ちます。
     ```
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider my-dataset
     & "$env:LOCALAPPDATA\Quants Dig Studio\dist\quantsdig.exe" provider data my-provider my-dataset --yes
     ```
   - **ファイルの前の期間の値を直した時**: 続きの印(`next_cursor`)を返さない提供元(ファイルを読んで返す見本など)は、ふだんの取り込み(3行目)で、前に取った最後の期から先だけを頼まれるので、それより前の期の値を直しても読み直されません。取り込みの答えの「足した行 0」は、直していないのか、前の期を聞いていないのか、これだけでは分かりません(答えの「確かめた範囲: ○○ 以降だけ」が、聞いた所の始まりです)。確かめて読み直すには、次の順に打ちます。
     ```
     quantsdig provider data my-provider my-dataset --check --yes --period-from 2026-03-03 --period-to 2026-03-04
     quantsdig provider data my-provider my-dataset --yes --from-now --period-from 2026-03-03 --period-to 2026-03-04
     ```
     `my-provider` と `my-dataset` は自分の取り込み元の名前と dataset の id に、日付は直した期間(`--period-to` は、その期を含まないので、最後の期の次の日)に替えます。**Windows のアプリ版では、上の Windows の項のとおり、`quantsdig` をフルパスに替えて打ちます**。
     1行目は照合です。提供元に聞いて、今の値と取り込み済みの値を鍵ごとに突き合わせ、「同じ・値が違う・手元に無い」の数と例を出します。**何も保存せず、取り込みの進み具合も動かしません**。期間を付けると、その期間だけ読みます。**付けないと全範囲を読み**、約2000行ごとに要求1回で、目安は10万行で約1分、20万行で約2分10秒です(合成の値で測った数。提供元の速さで変わります)。違いがあると、答えの最後に、読み直す期間(`--period-to` はその期を含まないので、最後の期の次の日)を入れた2行目の形が出ます。2行目の `--from-now` を付けると、読み直した値は取り込みの時刻から読まれるので、**過去の時点の答えは変わりません**。付けない読み直しは、値が公表時刻から読まれるので、その期間の過去の時点の答えが変わります。読み直したあと、もう一度1行目を打つと「値が違う 0・手元に無い 0」になります。提供元で消した行は、この照合では見つかりません(取り込み済みの値として残ります)。
   - 毎日自動で取り込むなら、QuantsDig のホームの `provider-data-follow` というファイルに、`<名前> <dataset の id>` を1行ずつ書きます。最初の取り込みを手で最後まで流したあとの分だけ、自動で取ります（規格 [data.md](../spec/data.md) 4.23）。
   - **読む先は QQL です**: `{"kind": "series_catalog"}` で名前と欄を見て、`{"kind": "series_rows", "relation": "<取り込み先>", "entity": "<鍵>", "as_of": "<日付>"}` で、その時点で読めた行を見ます（MCP の `qql_run`、HTTP の `POST /api/qql/run`。書き方は取説 `docs/handbook/08-qql.md` の「足したデータの目録と行を見る」）。Strategy の式からは `import alt` で読みます（配る版では塞いであります）。
   - 1回の `data.read` の返事は、30 秒で時間切れになります。大きなファイルや遅い API は、途中で区切って `next_cursor` で続きを返してください（規格 provider.md 4.8）。

起動コマンドを画面・API・AI から書き換える道はありません。置くのも承認するのも、その機械の前にいる本人です。

## 5. 守ること

破ると、つながらないか、あなた自身の情報が漏れます。

- 標準出力には JSON のメッセージだけ。ログは標準エラーへ。
- **鍵・パスワード・口座番号・相場の値をログに書かない。**
- 標準入力が閉じたら自分で終わる。
- 金額・数量・価格は10進の文字列（`"1234.5"`）。時刻は UTC の RFC 3339（`"2026-12-05T01:02:03Z"`）。
- 取れなかった欄は省く。`null` や `0` で埋めない。理由は `unavailable` に書く。
- 失敗は `{"code", "message", "retryable", "needs_human"}`。`retryable`（待てば直る）と `needs_human`（人の操作が要る）は必ず書く。
- 宣言（`spec`）には事実だけを書く。できないことを「できる」と書かない。口座の `env`（`REAL`・`PAPER`・`SIMULATED`・`UNKNOWN`）は推測で書かない。
- `hello` には、会社とつながるのを待たずにすぐ答える。まだつながっていない間の要求は `NOT_READY`（`retryable: true`）で断る。
- 会社の呼び出しの上限（1秒・1分あたりの回数）は、プロバイダーが自分で守る。
- 注文は、同じ `client_id` なら新しく出さない。結果が分からないときに、黙って出し直さない。
- 注文を会社へ渡したあとで切れたら、失敗 `CONNECT` でなく、注文の `state: "UNKNOWN"` で答える。`CONNECT` は「会社へ何も渡していない」と確かなときだけ。
- プロバイダーが再起動しても、会社の注文の一覧から注文の記録を組み直せるようにする（組になった注文は、親の注文の全部の行から）。会社が期限で消す注文は `expires_at` に書く。
- **実口座の最初の注文は、利用者が自分で出す。**AI にテストの注文を出させない。
- 会社の利用規約を読む。API の利用条件、取った相場の保存・共有の可否は会社ごとに違い、相場を配るプロバイダーは読んだ条項を `terms` に書きます（規格 §9）。第三者が作ったプログラムの利用を禁じている会社もあります。その場合、作ったものを人に配れません。

## 6. QuantsDig の側が約束していること

規格 §8・§10 の要点です。

- プロバイダーの起動には、環境変数を空にして `PATH` と宣言が名指ししたものだけを渡します。QuantsDig が持つ別の鍵（J-Quants など）は渡しません。
- 口座番号は画面に末尾だけ出し、ログ・LAN・リモートの入口・MCP（AI）には出しません。
- 注文は、本人が画面で確かめたものだけを送ります。AI（MCP）に注文の機能はありません。
- プロバイダーが落ちても、日次の計算・バックテストの結果は変わりません。

## 7. 知っておくこと

- 1回のログインで接続を1つしか許さない会社や、ログインに人の操作が要る会社は、QuantsDig が起動する子プロセスの形（stdio）より、動かし続けるプログラムへ QuantsDig がつなぎに行く形（attach。規格 §2.1・§10.1）が向きます。先に stdio で読み取りを作り、要るときに移してください。
- 相場を購読で配るときは、断られた購読を見て頼み直すこと、相場が黙ったらつなぎ直すことが要ります（規格 §7）。
- 規格は 0.x（Draft）です。1.0 までは形が変わることがあり、変わったら規格の末尾の変更履歴に残ります。
- プロバイダーはあなたの機械で、あなたの権限で動く普通のプログラムです。**QuantsDig は、プロバイダーがどこと通信するかを制限していません。**人からもらったプロバイダーは、中身を読んでから承認してください。宣言 `provider.json` の `hosts`（通信する相手のホスト名）は承認の画面に出ますが、書き手の申告で、守らせる仕組みではありません。自分で作るときは、通信する相手を全部 `hosts` に書きます（外へ出ないなら `[]`）。
- うまくつながらないときは、`quantsdig provider doctor <名前>` と、画面のプロバイダーの詳細に出る理由（`VERSION_MISMATCH`・`SPEC_INVALID` など）を見ます。プロバイダーが標準エラーに書いた最後の数行も、起動に失敗したときに出ます。

## 8. 手元にある写し（provider-kit）

この文書・AI に渡す文書・規格・ひな形・模擬と検査の道具は、QuantsDig の配布物にも入っています。リポジトリを見られなくても作れます。

- 置き場所: Windows のアプリ版は `%LOCALAPPDATA%\Quants Dig Studio\dist\provider-kit\`。どの入れ方でも、QuantsDig の版のフォルダ（`<home>/releases/<版>/provider-kit/`）にあります。
- 中のファイルの並びはリポジトリと同じです（`docs/provider-guide/AI.md`、`docs/spec/provider.md`、`examples/provider-template/`、`examples/provider-mock/`）。この文書の中のコマンドは、`provider-kit` のフォルダで打てばそのまま動きます。
- `provider-kit.md` は、同じ中身を1つのファイルにまとめたものです。ファイルを読めない AI（ブラウザで使う ChatGPT など）には、これを添付して渡します。
- MCP で QuantsDig をつないだ AI は、スキル `provider-build` からこの写しを探せます。
- 版を入れ替えると、写しも置き換わります。作業は、写しの外の自分のフォルダへ複写してから始めてください。
