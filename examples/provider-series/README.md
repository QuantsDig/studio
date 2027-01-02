# 系列を渡すプロバイダーの見本（読み取りだけ）

自分で決めた形の**系列**（鍵・日付・値のならび。たとえば日次の漁獲量、来店数、物価の指数）を QuantsDig に渡すプロバイダーの見本です。[ひな形](../provider-template/README.md)の骨組みに、`spec.data` の宣言1つと `data.read` だけを足してあります。口座・注文の部分はひな形のままで、注文は受けません。作り方の全体は [docs/provider-guide/README.md](../../docs/provider-guide/README.md) です。

渡す値は、**架空の港の日次の漁獲量**です（実在の港・実データではない）。取得元の側で起きる4つの場面を含めてあります。

- 公表が遅れる（観測の日の値が、次の日に公表される）
- 訂正される（公表済みの値が、あとで直される）
- 同じ値を言い直す（何も新しく言っていない行）
- 過去分に公表の時刻が分からない行がある（時刻を推し量って入れない）

## ファイル

- `provider.py`: プロバイダー本体。`SOURCE` の10行が取得元の側の物語で、自分の系列にするときは、ここを取得元の API を呼ぶ処理に置き換えます。
- `provider.json`: QuantsDig に置く宣言（ひな形と同じ。`command` の `<…>` を絶対パスに直す）。名前は `my_series_provider`。`-` ではなく `_` なのは、取り込み先の名前に `-` があると、Strategy の `import alt` に書けないためです。複写して自分の名前にする時にそろえる所は、手引き（[README.md](../../docs/provider-guide/README.md) §3）にあります。名前に `-` があると、`pit_check.py` が出力の最後に知らせます（合否・終了コードは変わりません）。
- `story.json`: 手で書いた期待値の表。各時刻に見える値と、その値から決めた判断。QuantsDig の試験（本体のソースにある `crates/qrp-qql/tests/series_pit_table.rs`。キットには入っていません）と同じ物語・同じ値です。
- `story_check.py`: `provider.py` を日ごとに取り込み、読める時刻の決まり（本体のソースの [docs/spec/data.md](../../docs/spec/data.md) 4.23。キットには入っていません）で見え方を出して、`story.json` と比べる小さな検査です。QuantsDig 本体の読み方の写しで、あなたのプロバイダーが守ることを確かめる道具ではありません。決まりを読んで、自分の実装と比べるための物です。

## 確かめる

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-series/provider.py
python3 examples/provider-series/story_check.py
```

Windows では、手引きの `python3` を `python` か `py -3` に読み替えてください(`python3` が Microsoft Store の入口で、動かないことがあります)。Python が複数ある Windows では、`py -3` が最新の版とは限りません(古い版を指して「3.9 以上が要る」で止まることがあります)。`py -0` で一覧を見て、`py -3.14` のように版を指してください。

1つ目は、やりとりの形（宣言の形を含む）を確かめます。系列を実際に取る検査（12）は、実際の取得元へ要求を出すので、第三者のプロバイダーには掛けません（`--mock` の模擬だけ）。2つ目は `全部合格` と出れば、この物語で見える値と判断が表と合っています。`--mutate 1`〜`3`（決まりを1つ壊した読み手）は、表と食い違うと出ます。

## 自分のプロバイダーが未来の情報を混ぜていないかを確かめる(`pit_check.py`)

`story_check.py` は QuantsDig の読み方の写しで、あなたのプロバイダーを検査する道具ではありません。`pit_check.py` は逆に、**プロバイダーが返す行**を標準入出力だけで外から検査します(Python の標準ライブラリだけ。QuantsDig 本体・Rust・実データは要りません)。見るのは、読み方に依らない次の性質です。

| | 性質 | 破れると |
|---|---|---|
| C0 | 宣言が QuantsDig の使う形で、読んだ答えの形も QuantsDig が受け入れる(QuantsDig が使わない・断る物だけを落とす。terms.storable が取り込めない値・期間の外の行を返す実装は、落ちにせず注意で言う) | QuantsDig が dataset を使わない(`FIELD_TYPE_NOT_USED` など)・答えを含む取り込みのまとまりを断る(`502 PROVIDER_BAD_ANSWER`)。[手引き](../../docs/provider-guide/README.md) |
| C1 | どの行の公表時刻も、その呼び出しの時点(取得元の「今」)より後ではない | 将来の公表を先に返している |
| C2 | `period_from`・`period_to` を変えて頼んでも、同じ観測の行は変わらない | 全期間の最大で割る・後の値で前を埋めるなど、頼んだ範囲で値が変わる |
| C3 | `entities` を絞っても、残る鍵の行は変わらない | 鍵の間の標準化・順位に、頼んでいない鍵を使っている |
| C4 | 取得元の「今」を進めても、前に見えた行は消えず変わらず、新しく現れた行の公表時刻は前の「今」より後 | 訂正を新しい行にせず書き換えている・公表済みのはずの行を後から足している |
| C5 | cursor の続きは、その間に増えた行だけ。期間で頼んだ行は cursor で取れる行の部分で、同じ観測の最新の値が同じ | cursor の道と期間の道のどちらかにだけ、先の情報が入っている |
| C6 | (注意だけ。合否にしない)公表時刻が観測の期間の始めから全部同じ差、または期間が始まる前 | 公表時刻を推し量って入れた疑い(§4.8 は、分からない公表時刻は入れないと決めています) |

```
python3 examples/provider-series/pit_check.py                 # この見本を、物語の時刻で検査する
python3 examples/provider-series/pit_check.py --self-test     # 見本をわざと壊して、検査器が見逃さないことを見る
python3 examples/provider-series/pit_check.py --dry-run --provider "python3 mine/provider.py" --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z
```

検査の道具(`conformance.py`・`story_check.py`・`pit_check.py`)の出力は UTF-8 です。画面に出す分はそのままで読めます。**ファイルへ流す時**: PowerShell 5.1 では、先に `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` を打ってから流してください(打たないと、日本語が文字化けします)。cmd の `>` はそのままでよい(UTF-8 のバイトで書かれます)。

この見本そのものは、鍵が1つなので C3 が未検査になり、**終了コード 2**(`結果: 失敗なし。ただし未検査 1 件`)で終わります。失敗ではありません。

自分のプロバイダーには `--provider "起動コマンド"` を付けます。取得元の「今」を環境変数で決める入口(上の節)があれば、`--now-env 名前` と、時刻の順に2つ以上の `--now`(UTC の RFC 3339)を付けると、C1〜C5 を全部見ます。入口が無いときは実時計で C1・C2・C3・C5 の一部だけを見て、C4 は `--live-wait 秒`(時間をあけた2回の読み)を付けた時だけ見ます。

空白・日本語・引用符を含むパスは、コマンド全体を1つの文字列にして、中のパスを引用符で囲みます(このキット自身を空白のある場所に置いた時の、`python3`・`python` のパスも同じです)。macOS・Linux の例(パスの空白を `'…'` で囲む):

```
python3 examples/provider-series/pit_check.py --provider "python3 '/home/me/my provider/provider.py'"
```

PowerShell の例:

```
python .\pit_check.py --provider '"C:\Program Files\My Provider\provider.exe" --readonly' --now-env MY_SOURCE_NOW --now 2026-03-02T00:00:00Z --now 2026-03-05T00:00:00Z --provider-json "C:\Program Files\My Provider\provider.json"
```

`period_from`・`period_to`・`entities` は任意の引数(provider.md 4.8)です。見ないプロバイダーは、頼んだ範囲の外の行も返すので、C2・C3 は失敗にせず「未検査」と出します。

**呼ぶ回数・間隔**: 頼み方を変えて何度も `data.read` を呼びます。実行前に「少なくとも・多くて何回ほど」を出し(`--dry-run` は出すだけで呼びません)、`--max-calls`(既定 100。超えたら止めます)と `--interval` 秒(呼び出しの間隔)で、取得元の API の制限や費用に合わせます。ページが多い取得元では見積もりを超えることがあります。

**環境変数**: プロバイダーには、環境を空にして、`PATH`(Windows は `SystemRoot` も)と、`--provider-json` の `env_pass` に書いた変数、`--env-pass 名前` で名指しした変数だけを渡します(QuantsDig 本体がプロバイダーを起動する時と同じ形)。値は表示しません。名前だけを出します。

**出力に行の値は出しません**: 出すのは、検査の名前・行数・鍵(`entity`)・観測の期間(`period`)・時刻・落ちた性質だけです。出力を貼っても、取得元のデータ(`fields` の値)は含まれません。

**期間の端**: `period_from <= period < period_to` は**観測の期間(`period`)**で切ります(provider.md 4.8)。公表時刻(`published_at`)では切りません。C2 は観測の期間の端を何か所かで変え、同じ観測の行(鍵・`period`・値・`published_at`)が、全期間で頼んだ答えの同じ範囲と一致することを見ます。

**終わりの表示と終了コード**(「全部合格」と「未検査あり」は別です。なお `pit_check.py` のファイルが見つからない時も、Python 自身が終了コード 2 で終わります。コードだけで見ず、**最後の `結果:` の行が出ているか**で見分けてください。出ていなければ検査は走っていません):

| 終了コード | 終わりの表示 | 意味 |
|---|---|---|
| 0 | `結果: 全部合格` | 見た性質は全部合格し、未検査が無い |
| 2 | `結果: 失敗なし。ただし未検査 n 件` | 失敗は無いが、入口が無くて確かめていない性質がある(失敗ではない。「未来の情報を見ていない」とは言えない)。`--strict` を付けると 1 にする |
| 1 | `結果: 失敗 n 件` | 破れた性質がある |
| 3 | (標準エラーに理由) | 検査を始められない・呼ぶ回数の上限で止めた |

合格でも、先読みが無いことの証明ではありません。ここで見た6つの範囲です。式の先読みなしの確かめは別の層です。

**`結果:` の行の前に出る「過去の試算で使えるか」**は、上の合否とは**別の事実の表示**です(合否・終了コードは変わりません)。「失敗なし」は、先読みの疑いが見つからなかったことで、行が過去の試算で読めることではありません。最後に全期間を読んだ答えの、公表時刻つきの行の数と無い行の数が出ます。公表時刻の無い行は、過去分として取り込むと、保存されても時点を指定した読み(QQL の `as_of`、Strategy の `import alt`)には出ません。取り込みが一度最後まで届いた後に続けて取る行は、取り込んだ時刻から読めます(手引き [README.md](../../docs/provider-guide/README.md) §2「手元のファイル」)。

**提供元が起動できなかった時**(終了コード 3)は、提供元の標準エラーの最後の数行を出します。鍵が混ざりうる行(`password`・`secret`・`api key`・`token`・`Authorization`・`Bearer`・`Cookie` などの語の後に値らしい並びが続く行[「token expired」のように語だけの行は出します]、URL の中の `user:pass@` を含む行、`--env-pass` で渡した環境変数の値を含む行。12文字以上の鍵らしい値は、先頭と末尾の6文字だけでも)は、行の中身を出しません。ほかの行にも秘密が残りうるので、出力を AI や Issue に貼る前に、自分で見てください。環境変数を要る提供元で `--env-pass` を忘れた時の理由は、ここに出ます。

## 系列を足すときに気を付ける3点

次の3つは、書き忘れやすく、書き忘れても「動かない」とだけ見えます。

1. **宣言に `access: "GRANTED"` を書く。** 書かない dataset は、許可に数えられず使われません（`ACCESS_NOT_GRANTED`）。`rate_limit` も書くと、QuantsDig は書いた回数で呼びます（無ければ秒1回）。
2. **最初に `complete: true` を返すと、そこで過去分が終わる。** QuantsDig は、最初の `complete: true` の答えまでの行を過去分、その後の続きをふだんの取り込みとして扱います。過去分は、行の公表の時刻から読めます（公表の時刻が無い行は読みません）。ふだんの取り込みは、公表の時刻と受け取った時刻の遅いほうから読めます。取得元の履歴を複数ページで渡すときは、最後のページまで `complete: false` にしてください。
3. **`publication.availability` は、公表した値をいつから読んでよいかの宣言。** `instant` はその時刻から、`next_day`（書かないときの既定）は公表の翌日からです。決めるのはプロバイダーの作り手で、目安は取得元の公表の実際です。日中に随時公表され、公表の時刻が正確な系列は `instant`。日ごとにまとめて公表され、時刻が日の単位でしか分からない系列は `next_day`。迷ったら `next_day`（読める時刻が遅くなる側）にします。後から変えると、過去に読めた値が変わるので、宣言の変更は断られます（形の版を上げて、別の系列にする）。

## 取得元の「今」を決める入口を用意する

公表が遅れる・訂正される取得元の動きは、本物の取得元では再現できません。この見本は、環境変数 `STORY_NOW`（UTC の RFC 3339）で取得元の「今」を決めます。自分のプロバイダーでも、取得元の API をまねた入れ物に「今」を渡せる入口を1つ作っておくと、公表の遅れと訂正を、いつでも同じに試験できます。模擬（[provider-mock](../provider-mock/README.md)）は、同じ目的の拡張メソッド `x-mock.catch_at` を持っています。

この入口は、プロバイダーを自分で起動する試験（`story_check.py`）のためです。QuantsDig が起動する子プロセスには、`PATH`（Windows は `SystemRoot` も）と、承認済みの `provider.json` の `env_pass` で名指しした変数だけが渡るので、QuantsDig 越しに `STORY_NOW` を渡すことはしません。

## 限界

- QuantsDig の取り込みに、取り込みの時刻を渡す入口はありません。`fetched_at` は本当の今になるため、2026年3月の物語を QuantsDig の本体でそのまま再現することはできません。この見本の `story_check.py` は、読める時刻の決まりを小さく写した物で、本体の通しではありません。
- 取り込んだ系列を読む口と日次の取り込みは、本体のソースにあります(2026-12-26)。問い合わせからは QQL の `series_catalog`・`series_rows`（本体のソースの [docs/spec/qql.md](../../docs/spec/qql.md) §2.13）、Strategy のスクリプトからは `import alt <relation> max_age … as <別名>`（本体のソースの [docs/spec/dsl.md](../../docs/spec/dsl.md) §3「別置きの系列」）で読みます。ただし `import alt` は、配る版では塞いである間があります。`GET /api/health` の `shut` に `alt-series` が出ている版では、書くと断られます（本体のソースの [docs/spec/runtime.md](../../docs/spec/runtime.md) §1.11）。日次の自動の取り込みは、home 直下の file `provider-data-follow` に本人が書いたデータセットだけで、file が無ければ何も自動で取りません（本体のソースの [docs/spec/data.md](../../docs/spec/data.md) 4.23）。画面からオンにする口は、まだありません。
- 取り込みは、`quantsdig provider data` か `POST /api/providers/{名前}/data` で人が手でも行えます。Windows のアプリ版は、`quantsdig` とだけ打っても見つからないので、フルパスで呼びます([手引き](../../docs/provider-guide/README.md)の手順 6)。
