# AI に渡す文書: QuantsDig のプロバイダーを作る

この文書は、利用者が AI（Claude Code、ChatGPT など）にそのまま渡して、自分用のプロバイダーを作らせるためのものです。**あなた（AI）への作業の指示**として読んでください。規格の全文は `docs/spec/provider.md`、ひな形は `examples/provider-template/provider.py`、検査の道具は `examples/provider-mock/conformance.py` です。どれも QuantsDig の配布物の `provider-kit` のフォルダにあります（場所は README.md §8）。読めなければ、利用者に同じフォルダの `provider-kit.md` を添付してもらってください。

## 0. 先に利用者へ聞くこと

**手元のファイル（CSV など）だけを系列として渡す場合**は、下の 1〜4 の代わりに、ファイルの場所、各列の意味、行ごとの公表時刻が分かるか、取得元の条件で保存が認められているかを確認する。下の 5. の OS と言語も聞く。口座や API は不要。§1 の注意を守り、§5 冒頭の `examples/provider-series/` を使う。

**外部の API につなぐ場合**は、次を確認してから書き始める。

1. つなぐ先（会社と API の名前）と、その API の公式の説明書の場所。**説明書に無いエンドポイントを推測で呼ばない。**
2. 何をしたいか: 読み取りだけか、相場も要るか、注文も出すか。**最初は読み取りだけを作る。**注文は、読み取りが合っていると利用者が確かめたあと、利用者がはっきり頼んだときだけ足す。
3. デモ口座・ペーパー口座があるか。あれば先にそこへつなぐ。
4. その会社の利用規約が、API の利用と自作のプログラムを許しているか。利用者が読んで確かめる。あなたが「大丈夫」と請け合わない。
5. 動かす OS と言語（決まっていなければ Python 3.9 以上、標準ライブラリだけ）。

## 1. してはいけないこと

- **鍵・パスワード・トークン・口座番号を、コード・宣言・ログ・例・会話に書かない。**利用者に貼らせない。鍵は宣言の `params` で `kind: "secret"` と宣言し、利用者が QuantsDig の画面で入れる。プロバイダーは `hello.params.secrets` で受け取る。
- 実口座に、利用者の明示の承認なしでつながない。検査（`conformance.py`）は `--readonly` を付ける（`orders.place`・`orders.cancel` を一度も送らない）。付けない検査は注文を送るので、実口座につながるプロバイダーに**決して**流さない。注文の機能を足したプロバイダーは `--readonly` では検査できない（落ちる）ので、会社のデモ口座か模擬につないだ時だけ、付けない検査を流す。
- 相場の値・残高・保有を、ログや外のサービスへ出さない。プロバイダーが通信してよい相手は、その会社の API だけ。利用状況の送信・自動更新・別のサーバーへの転送を入れない。
- 標準出力に JSON のメッセージ以外を書かない（`print` のデバッグを残さない）。
- 宣言（`spec`）に、作っていない機能を書かない。

## 2. やりとりの形

QuantsDig がプロバイダーを子プロセスとして起動する。標準入力に要求、標準出力に答え。**1行に1つの JSON（UTF-8）**、書いたらすぐ flush する。標準入力が閉じたら（EOF）終わる。

```
要求   {"id": 7, "method": "account.balance", "params": {…}}
答え   {"id": 7, "result": {…}}
失敗   {"id": 7, "error": {"code": "CONNECT", "message": "…", "retryable": true, "needs_human": false}}
```

- 同じ `id` で1回だけ答える。知らないメソッドは `METHOD_NOT_FOUND`。知らない欄は無視する。
- 金額・数量・価格は**10進の文字列**（`"1234.5"`）。JSON の数にしない。浮動小数点で計算した値を文字列にしない（会社の答えの文字列をそのまま、または10進の型で扱う）。
- 時刻は UTC の RFC 3339（`"2026-12-05T01:02:03Z"`）。日付は `YYYY-MM-DD`。
- 銘柄は `{"market": "JP", "symbol": "7203"}`。
- 取れなかった欄は**省く**。`null`・`0`・空文字で埋めない。省いた理由を同じ行の `unavailable`（`{"buying_power": "NOT_SUPPORTED"}`）に書く。
- 失敗の `retryable` と `needs_human` は必ず真偽値で書く。QuantsDig は `code` でなく、この2つで次の動きを決める。

| 場面 | `code` の例 | `retryable` | `needs_human` |
| --- | --- | --- | --- |
| つながらない・時間切れ・混んでいる | `CONNECT`・`TIMEOUT`・`RATE_LIMITED`・`NOT_READY` | true | false |
| 引数や規則で断る | `INVALID_PARAMS`・`ORDER_NOT_ALLOWED`・`READ_ONLY_STAGE`・`ACCOUNT_AMBIGUOUS` | false | false |
| 人の操作が要る（ログインし直しなど） | `AUTH_REQUIRED`・`TRADE_LOCK`・`TERMS_ACCEPT_REQUIRED` | false | true |
| 中の誤り | `INTERNAL` | false | false |

## 3. 読み取りのプロバイダーが答えるメソッド

| メソッド | 答え |
| --- | --- |
| `hello` `{"protocol": {"min","max"}, "client": {…}, "stage": 0〜4, "secrets"?: {名前: 値}}` | `{"protocol": "0.2", "provider": {"name","version"}, "epoch": "…", "instance"?: {"id","started_at"}, "now"?: "…"}`。両方が話せるいちばん新しい版を返す。重ならなければ失敗 `PROTOCOL_MISMATCH`、`detail: {"provider": {"min","max"}}` |
| `spec` `{}` | 能力の宣言（下の 4.） |
| `ping` `{}` | `{"at": "…"}` |
| `shutdown` `{}` | `{}` を返して終わる |
| `accounts.list` `{}` | `{"accounts": [{"account": "…", "label"?: "…", "env": "REAL｜PAPER｜SIMULATED｜UNKNOWN", "currencies": ["JPY"], "base_currency": "JPY"}], "as_of": "…"}` |
| `account.balance` `{"account"?: "…"}` | `{"balances": [{"currency": "JPY", "cash": "…", "buying_power"?: "…", "net_liquidation"?: "…", "unavailable"?: {…}}], "as_of": "…", "method": "auto"}` |
| `account.positions` `{"account"?: "…"}` | `{"positions": [{"instrument": {"market","symbol"}, "quantity": "…", "avg_price"?: "…", "market_value"?: "…", "currency": "JPY"}], "as_of": "…"}` |
| `orders.list` `{"day"?, "client_id"?}` | `{"orders": […], "as_of": "…"}`（注文を扱わないなら空） |
| `fills.list` `{"cursor"?, "day"?}` | `{"fills": […], "next_cursor"?: "…"}`（同上） |
| `orders.place`・`orders.cancel` | 読み取りだけのプロバイダーは、いつも失敗 `READ_ONLY_STAGE` |

- `hello.provider.version` は、宣言ファイル `provider.json` の `version` と**必ず同じ文字列**にする。違うと QuantsDig はつながない。`name` も同じにする。
- `hello` には、会社とつながるのを待たずにすぐ答える。会社とまだつながっていない間の要求は `NOT_READY`（`retryable: true`）で断る。
- `account` を省かれたら、口座が1つならその口座、複数なら `ACCOUNT_AMBIGUOUS`。
- `env` は事実だけ。本番の口座は `REAL`、会社のデモは `PAPER`、分からなければ `UNKNOWN`。
- `as_of` は、会社から値を受け取った時刻。
- `hello.stage` が 0・1 の接続では、注文を出せるプロバイダーも `orders.place`・`orders.cancel` を `READ_ONLY_STAGE` で断る。

## 4. 宣言

### `spec` の答え（最小）

```json
{"provider": {"name": "my-provider", "version": "0.1.0"},
 "protocol": {"min": "0.1", "max": "0.2"},
 "kind": "external",
 "execution": "API",
 "features": {"accounts.list": {}, "account.balance": {"fields": ["cash"], "source": "auto"},
              "account.positions": {"source": "auto"}, "orders.list": {}, "fills.list": {"cursor": "opaque"}},
 "markets": {},
 "rules": {"ruleset": "RATE"},
 "terms": {"compute_ok": "UNKNOWN", "storable": "UNKNOWN", "redistribute": "NO", "source": []}}
```

`provider.name`・`protocol`・`kind`（外のプログラムは必ず `"external"`）・`execution`・`features` が無いと、QuantsDig は `SPEC_INVALID` でつながない。作った機能だけを `features` に書く。

### `provider.json`（QuantsDig に置くファイル）

```json
{"name": "my-provider",
 "version": "0.1.0",
 "protocol": {"min": "0.1", "max": "0.2"},
 "command": {"windows": ["python", "C:\\…\\provider.py"], "unix": ["python3", "/…/provider.py"]},
 "params": [{"name": "api_key", "kind": "secret", "label": "API キー"}],
 "needs": ["この会社の口座と、照会の権限だけの API キー"],
 "hosts": ["api.example.com"]}
```

- `name` は半角の小文字・数字・`-`・`_` で1〜32文字。置くフォルダの名前も同じにする。**Strategy の `import alt` で読ませる系列を渡すなら、`-` を使わず `_` にする**（取り込み先の名前 `<名前>.<dataset の id>.v<schema_version>` の `-` を `import alt` の書き方が受けない。QQL の `series_rows` は読める）。
- `command` は、動かすプログラム（`python3` など）も自分のファイルも絶対パス。子プロセスに渡るのは `PATH` と（Windows の）`SystemRoot` だけで、作業フォルダは決まっていない。利用者の機械で `which python3`（Windows は `where python`）の結果を聞いて書く（Mac の自動起動では `/opt/homebrew/bin` が `PATH` に無い。Windows の `python` はストアの案内用の偽物のことがある）。プログラムの中でファイルを相対パスで開かない。シェルは通らない（引数の配列がそのまま起動される）。`command` の中の `{名前}` は `params` の値に置き換わる（`secret` は置き換えに使えない）。
- `params` の `kind`: `text`・`host`・`port`・`int`・`choice`（`choices` が要る）・`secret`。`default` が無い欄は、利用者が入れるまで起動しない。
- 環境変数は `PATH` 以外渡らない。要るものは `"env_pass": ["HOME"]` のように名指しする。
- `needs` は、承認する人が読む文。要る権限（照会だけ、など）を事実で書く。
- `hosts` は、このプログラムが通信する相手のホスト名の全部（`["api.example.com"]`。小文字のホスト名だけで、URL・ポート・パス・`*` は書けない。16個まで）。外へ出ないなら `[]`。承認の画面にそのまま出る。QuantsDig は通信を絞らないので、書いた相手以外と通信しないことは、あなたのコードが守る。
- 置く場所は、配る版（Windows のアプリ）なら `%LOCALAPPDATA%\io.github.quantsdig.studio\home\data\providers\<名前>\provider.json`（前の名前のころに入れたままなら、`%LOCALAPPDATA%` の中の、`io.github.` で始まり `.quantsdig` か `.qrp` で終わる名前のフォルダの `home\data\providers\<名前>\provider.json`。どれかは利用者に聞く）。コマンドで動かす QuantsDig なら `~/.qrp-rs/data/providers/<名前>/provider.json`（Windows は `%USERPROFILE%\.qrp-rs\data\providers\<名前>\`。利用者が環境変数 `QUANTSDIG_HOME` を決めていれば `~/.qrp-rs` の代わりにそこ。アプリはこの変数を見ない）。**置くのと、画面で承認するのは利用者**。あなたが代わりに承認しない。書き換えると未承認に戻ることを伝える。

## 5. 作る順

**利用者がデータ（系列）だけを渡したいなら、口座の雛形ではなく `examples/provider-series/` から始める**（`provider.py` の `SOURCE`（10行）を、利用者のデータを読む処理に替える。検査は、下の 4. の `conformance.py --readonly` に加えて `pit_check.py`）。**行ごとに、取得元が公表した時刻が分かるなら `published_at`（UTC の RFC 3339）に入れ、分からないなら推し量って入れない**（省く）。公表時刻の無い過去分は、保存されても、時点を指定した読みには出ない。これを利用者に伝える（[手引き](README.md) §2「手元のファイル」）。見本の名前は `my_series_provider`。複写して利用者の名前（例 `my_daily`、`-` は使わない）にする時は、`provider.json` の `name`・`provider.py` の `NAME`・置くフォルダの名前・`provider.json` の `command` のパス・取り込み先の名前 `my_daily.<dataset の id>.v1`（QQL の `relation` と `import alt my_daily.<dataset の id>.v1 key <鍵> max_age none as f` で同じ文字）を同じ名前にそろえる（[手引き](README.md) §3）。系列だけなら、下の 1.・2.・6. は省く。3. では架空の行で変換を試す。4. の検査は口座の呼び出しも送るが、`provider-series` の見本は作り物の口座（`demo-0001`、残高 0、保有なし）を返すだけで、利用者の口座は読まない（見本の口座の部分を変えない間は、「口座を読みます」の断りは要らない）。

1. `examples/provider-template/provider.py` を出発点にする（別の言語なら、同じ動きを写す）。
2. `read_accounts`・`read_balance`・`read_positions` を、会社の API を呼ぶ処理に置き換える。公式の説明書にある呼び出しだけを使い、会社の上限（呼び出しの回数）をプロバイダーの中で守る（QuantsDig は会社ごとの上限を知らない）。
3. 会社の API を呼ばない試験を書く。会社の答えの見本（値は作り物）を置いて、答えの形に直す関数だけを確かめる。
4. 検査を流す。

   ```
   python3 examples/provider-mock/conformance.py --readonly -- <起動コマンド>
   ```

   「適合: 落ちた検査なし」が出るまで直す。口座を読む機能がある場合は、この検査で実際に口座を読むので、**流す前に利用者へ「口座を読みます。注文は送りません」と伝えて、よいと言われてから**流す。
   利用者が英語で読むなら、検査の道具に `--lang en` を付ける（`conformance.py --lang en --readonly -- <起動コマンド>`。文は英語になり、行の並びと終了コードは同じ。既定は日本語）。
5. `provider.json` を書き、置く場所と承認の手順（`docs/provider-guide/README.md` の 4.）を利用者へ伝える。
6. つながったあと、QuantsDig の画面の残高・保有が、会社の画面と同じかを利用者に見比べてもらう。

## 6. 渡す前に自分で確かめること

- [ ] 検査（`--readonly`）で、流した検査に失敗が無い（「適合: 落ちた検査なし」）。ただし「全部確かめた」ではない: `PART`（宣言の形だけ確認。取得した行の検査は未実行）と `SKIP`（流さなかった）と最後の「ただし実データの検査は未実行」の範囲は、確かめていない。出力をそのまま利用者に見せ、その確かめていない範囲を添えて伝えた。
- [ ] コード・宣言・ログ・試験に、鍵・口座番号・実際の残高や相場の値が無い。
- [ ] 通信の相手は会社の API だけで、そのホスト名を全部 `hosts` に書いた。
- [ ] 標準出力に JSON 以外を書く行が無い。標準入力の EOF で終わる。
- [ ] 例外が起きても `INTERNAL` の失敗を返し、例外の文（鍵や値が混じりうる）をログに出さない。
- [ ] `spec` と `provider.json` の `name`・`version`・`protocol` が合っている。
- [ ] 分からなかったこと・確かめていないこと（例: 口座が複数あるときの動き）を、利用者にそのまま伝えた。
- [ ] 系列で、公表時刻が分からない行に `published_at` を推し量って入れていない。`pit_check.py` の最後の「過去の試算で使えるか」の、公表時刻の無い行の数を利用者に伝えた（「失敗なし」は、過去の試算で読めるという意味ではない）。
- [ ] 系列（`data.datasets`）を宣言したなら、`conformance.py --readonly`（行は読まないので答えの間違いは見えない）に加えて `pit_check.py` も流し（環境変数で動きが変わるなら `--env-pass`）、12 と C0 に失敗が無い。この2つが落とすのは、QuantsDig が使わない・断る物（`FIELD_TYPE_NOT_USED`・`ENTITY_NOT_USED`・`NAME_NOT_USED`、値が JSON の数、宣言していない欄、など。[手引き](README.md) の「系列のデータを、QuantsDig が使わない時・断る時」）だけ。落ちなかったことは、QuantsDig が取り込むと確かめたことではない（前に取り込んだ宣言との食い違い・保存の条件の確認・実際の値は、キットでは見えない）。`terms.storable` が `UNKNOWN` のままなら取り込まれないことも、利用者に伝えた。

## 7. 相場や注文を足すとき

読み取りが済んでから、規格の次の節を読んで足す。ここに書いた最小の形だけで作らない。

- 1回のログインで接続を1つしか許さない会社、ログインに人の操作が要る会社は、動かし続けるプログラムへ QuantsDig がつなぎに行く形（attach。規格 §2.1・§10.1）を利用者に案内する。
- 今の値・購読: 規格 §3.2・§4.4・§7。断られた購読（`denied`）を見て頼み直す。相場が黙ったら会社へつなぎ直す。履歴: §3.3・§4.5。**相場を配るなら、会社の規約の条項を利用者と読み、`terms` に書く（§9）。**
- 系列（市場に属さないデータ。`data.datasets` の宣言と `data.read`）: 規格 §3.4・§4.8、見本は `examples/provider-series/`（読み取りだけ）。次の3つを書き忘れない。①宣言に `access: "GRANTED"` を書く（書かないと使われない）。②最初に `complete: true` を返すと、そこで過去分が終わる（取得元の履歴を複数ページで渡すなら、最後のページまで `complete: false`）。③`publication.availability` は、日中に随時公表され時刻が正確なら `instant`、日ごとにまとめて公表されるなら `next_day`（迷ったら `next_day`）。公表の時刻が分からない行に `published_at` を付けない（推し量らない）。作ったら `examples/provider-series/pit_check.py` で、行に未来の情報が混ざっていないかを外から検査できる（Python の標準ライブラリだけ。`--provider "<起動コマンド>"`、使い方は `examples/provider-series/README.md`）。検査器が合格でも「先読みが無い」の証明ではない。
- 日足の形の系列（銘柄コード・日・4本値・出来高・調整係数）: 見本は `examples/provider-synth-bars/`（読み取りだけ。架空の銘柄・架空の値。公表の遅れ・訂正・価格を言わない日・出来高だけを言う日を含む）。作り方は上の系列と同じで、適合検査も同じ（`examples/provider-mock/conformance.py --readonly`）。
- 1日1つの為替レートの系列（通貨ペア・日・円/ドル）: 見本は `examples/provider-synth-usdjpy/`（読み取りだけ。架空の値。公表の遅れ・訂正・値を言わない休みの日・同じ値の言い直しを含む）。値を言わない日は、その欄を省いた（空の `fields` の）行で渡し、0 や前の値で埋めない。作り方も適合検査も上の系列と同じ。
- 注文: §4.3・§4.6・§5。同じ `client_id` の注文を2回出さない仕組み（冪等）を、会社のどの機構に写すかを先に決める。写せなければ `idempotency: "none"` と宣言し、`client_id` と会社の注文番号の対応を消えない場所に残す。結果が分からない注文を黙って出し直さない。注文を会社へ渡したあとで切れたら、失敗 `CONNECT` でなく注文の `state: "UNKNOWN"` で答える（`CONNECT` は、会社へ何も渡していないと確かなときだけ）。再起動しても、会社の注文の一覧から記録を組み直せるようにする（組になった注文は親の注文の全部の行から）。会社が期限で消す注文は `expires_at` に書く。**実口座へのテストの注文を、あなたが出さない。最初の注文は利用者が自分で出す。**模擬（`examples/provider-mock/`）で `conformance.py --mock` の検査の形を読んでから作る。
