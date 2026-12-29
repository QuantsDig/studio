# Provider Spec 0.2 の見本: `mock` と適合検査

[docs/spec/provider.md](../../docs/spec/provider.md) を読んだ人が、自分のプロバイダ(証券会社や相場の提供元につなぐ子プロセス)を作るときのお手本です。

- `mock_provider.py`: 決定的な模擬プロバイダ。Python の標準ライブラリだけで、外部のSDKも通信も使いません(**言語は仕様の指定ではありません**。標準入出力で1行1JSONを話せれば、どの言語でも作れます)。コメントは日本語で、起動コマンドと `hello` の例を冒頭に置いてあります。
- 模擬の漁獲 `mock.catch.d1`(`mock_provider.py` の `CATCH_STORY`): 公表の遅れ・訂正・同じ時刻の2行・言い直しを含む、架空の港の日次の漁獲量の物語。`x-mock.catch_at` で取得元の「今」を進めると、その時刻までに公表した行だけを `data.read` が返します。`conformance.py --mock` の項目13が、日ごとの取り込みで「読める時刻」の見え方を手で書いた表と比べます(第三者のプロバイダには掛けません)。
- 合成の相場(Tick の受け渡しの試験用): `subscribe` で `market.quote`・`market.ticks` を受け、`x-mock.tick` で流します(下の「合成の相場」)。**この通知の形は provider.md §7 の「仮の形」(2026-11-25・12-15、版の約束にはまだしていません)** で、mock はそれをそのまま写しているだけです。形が変わることがあります。
- `conformance.py`: 適合検査の実行器。検査したいプロバイダを子プロセスとして起動し、標準入出力のJSONだけで試します。プロバイダの言語に依りません。

## 動かす

Python 3.9 以上が要ります(標準ライブラリだけ)。

```
python3 examples/provider-mock/mock_provider.py          # 手で試す(標準入力に1行ずつJSONを貼る)
python3 examples/provider-mock/conformance.py --mock -- python3 examples/provider-mock/mock_provider.py
```

自分のプロバイダを検査するときは `--mock` を付けずに、`--` の後ろに起動コマンドを書きます。読み取りだけのプロバイダは `--readonly` を付けます(`orders.place`・`orders.cancel` を一度も送りません。ひな形は [../provider-template/](../provider-template/README.md))。約定・時間切れ・通知の検査は、`x-mock.advance` と `x-mock.scenario`(`x-` で始まる拡張)を話す実装にだけ使えます。**実口座につなぐプロバイダには使わないでください**(書き込みの検査を含みます)。

## 手で試す

```
{"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "me", "version": "0"}, "stage": 2}}
{"id": 2, "method": "spec", "params": {}}
{"id": 3, "method": "orders.place", "params": {"client_id": "c1", "instrument": {"market": "JP", "symbol": "1301"}, "side": "BUY", "quantity": "100", "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"}, "decision_day": "2026-01-05"}}
{"id": 4, "method": "x-mock.advance", "params": {}}
{"id": 5, "method": "fills.list", "params": {}}
```

## 合成の相場(`market.quote`・`market.ticks`)

値は全部合成で、実在の相場ではありません。鍵もネットワークも要りません。通知の `data` に `"x-synthetic": true` が付き、`spec` の `markets.FX["market.subscribe"]` にも `x-synthetic` を書いています。

```
{"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "me", "version": "0"}, "stage": 1}}
{"id": 2, "method": "subscribe", "params": {"topics": [{"topic": "market.quote", "keys": ["USD_JPY"]}, {"topic": "market.ticks", "keys": ["USD_JPY"]}]}}
{"id": 3, "method": "x-mock.tick", "params": {"count": 2}}
```

- 購読: 鍵は通貨ペア `USD_JPY`・`EUR_USD`(言わなければ両方)。`stage` が 0 なら `READ_ONLY_STAGE`、知らない鍵・トピックは `denied`。答えの `granted` は `{"topic", "keys"}` の形(`orders` などは今までどおり名前だけ)。
- 流す: mock は時計を持たず、自分では流しません。`x-mock.tick`(`{"count": 1〜50}`、既定 1)で、購読された通貨ペアごとに、1本ごとに `market.quote`(`{symbol, bid, ask, t}`)と `market.ticks`(`{symbol, price, side, size, t}`)を、購読したものだけ1行ずつ流します。`price`・`bid`・`ask` は10進の文字列、`side` は取った側、`t` は UTC のミリ秒まで。
- 同じ列: 値と `t` は、種・通貨ペア・何本目かだけで決まります(整数の計算で、機械によらず同じ)。`x-mock.tick_seed`(`{"seed": 0 以上の整数}`、既定 1)で種を決め、何本目かを 0 に戻します。同じ種からは同じ列が最初から出ます。`t` は固定の起点(2026-01-05T00:00:00Z)から 250ms ずつです。
- 欠けの試験(provider.md §7): `x-mock.scenario` の `skip_seq`(次の通知の `seq` を1つ飛ばす = 落とした通知)と `new_epoch`(`epoch` が変わり `seq` が 1 に戻る)。受け手は `seq` の穴・`epoch` の変化でそのトピックを欠けとして扱います。
- **この mock の通知の検査は、適合検査(`conformance.py`)に入れていません。** 適合検査に通知(購読・`epoch`・`seq`・1行ずつの flush)の検査を足すかは規格の話なので、別に決めます。

## 状態

Provider Spec が 0.x(Draft)の間の見本です。0.2 で、履歴で取れるものの宣言(`datasets`)と模擬の1分足(`market.history`)を足しました。0.4 の、市場に属さないデータの宣言(`data.datasets`)と模擬の日次の系列(`data.read`、`mock.series.d1`)も話します(値は鍵と日付だけで決まる合成の値です)。仕様が変わったら一緒に直します。QRP本体はまだこの規格のクライアントを持ちません(docs/spec/provider.md §11)。

**`protocol` が 0.1〜0.2 の範囲なのに 0.4 の `spec.data` を宣言している理由**: QRP が `hello` で話す版の範囲は今 0.2 までですが、`spec.data` は**版の番号によらず**読みます([provider.md](../../docs/spec/provider.md) §11)。なので、`mock` が `protocol` の最大を 0.2 のまま `data` を宣言しても、QRP は一覧に出して読めます。逆に、`spec.data` を持たない古いプロバイダは一覧が空になり、QRP から `data.read` を送られません。`data` を使わないプロバイダは、何も宣言しなくてかまいません。

## わざと間違えた時(`mistakes_provider.py`)

`mistakes_provider.py` は、系列を1つ宣言するだけの試験用のプロバイダーで、環境変数 `MISTAKE=<名前>` で宣言か答えを1か所だけ壊します(キットには入れません)。同じ表を、QuantsDig 本体の関数に実際に流す試験(`crates/qrp-cli/src/provider_data/mistakes_test.rs`)と、このキットの検査に流す試験(`service_verdicts_test.py`)が読んでいます([表](../../crates/qrp-cli/tests/golden/provider_mistakes.json))。検査は **QuantsDig が使わない・断る物だけ**を落とします。本体が取り込む物(`unit`・`rate_limit`・`period.frequency`・`description` の書き方の自由)は落としません。

| 名前 | 間違い | QuantsDig は | `conformance.py --readonly` の 12 | `pit_check.py` |
|---|---|---|---|---|
| `noaccess` | `access` を書かない | 使わない `ACCESS_NOT_GRANTED` | 落とす | 落とさない |
| `upper` | fields の name に大文字(`Open`) | 使わない `NAME_NOT_USED` | 落とす | 落とす(C0) |
| `float` | fields の type が `float` | 使わない `FIELD_TYPE_NOT_USED` | 落とす | 落とす(C0) |
| `entitykind` | `entity.kind` が `equity` | 使わない `ENTITY_NOT_USED` | 落とす | 落とす(C0) |
| `avail` | `publication.availability` が `daily` | 使わない `AVAILABILITY_NOT_USED` | 落とす | 落とす(C0) |
| `unit` | `unit` が自由な文(`yen!!`) | 取り込む | 落とさない | 落とさない |
| `noid` | dataset に `id` が無い | dataset と数えない(`404 DATASET_NOT_FOUND`) | 落とす | 検査を始められない(終了コード 3) |
| `idupper` | dataset の `id` に大文字(`Bars.D1`) | 使わない `NAME_NOT_USED` | 落とす | 落とす(C0) |
| `norate` | `rate_limit` を書かない | 取り込む | 落とさない | 落とさない |
| `freq` | `period.frequency` が自由な文(`daily`) | 取り込む | 落とさない | 落とさない |
| `dupfield` | fields の name が2つ重なる | 使わない `NAME_NOT_USED` | 落とす | 落とす(C0) |
| `fieldcol` | fields の name が `period`(QuantsDig が付ける列の名前) | 使わない `NAME_NOT_USED` | 落とす | 落とす(C0) |
| `nodescr` | fields の `description` を書かない | 取り込む | 落とさない | 落とさない |
| `terms` | `terms.storable` が `UNKNOWN` | 取り込みを断る `TERMS_NOT_STORABLE` | 落とさない | 注意(C0。落ちにはしない) |
| `numvalue` | `decimal` の値を JSON の数で渡す | その答えを含むまとまりを断る(`502 PROVIDER_BAD_ANSWER`) | 落とさない | 落とす(C0) |
| `badperiod` | `period` が `2026/03/02` | その答えを含むまとまりを断る(`502 PROVIDER_BAD_ANSWER`) | 落とさない | 落とす(C0) |
| `badpub` | `published_at` が `2026-03-02 17:00` | その答えを含むまとまりを断る(`502 PROVIDER_BAD_ANSWER`) | 落とさない | 落とす(C0) |
| `undeclared` | 宣言していない欄を行が持つ | その答えを含むまとまりを断る(`502 PROVIDER_BAD_ANSWER`) | 落とさない | 落とす(C0) |
| `nullfield` | 値が `null` | 取り込む | 落とさない | 落とさない |
| `ignoreperiod` | `period_from`・`period_to` を見ず、期間の外の行も返す | 期間を付けない取り込みは通す。期間を付けて読むと断る(`502 PROVIDER_BAD_ANSWER`) | 落とさない | 注意(C0。落ちにはしない) |

- `conformance.py` は行を読むのが `--mock` の相手だけなので、行の間違い(`numvalue` から)は `--readonly` では見えません(`PART` の行が、そのことを言います)。行の間違いは `pit_check.py` の C0 が見ます。
- `noid`(`id` が無い dataset)を `conformance.py` が落とすのは、仕様(§3.4)が `id` を必須にしているからです。QuantsDig は、その項目をただ無視します。`noaccess`・`avail`・`upper`・`idupper`・`dupfield` も、仕様の側の検査が先に落とします。`float`・`entitykind`・`fieldcol` と行の間違いは、QuantsDig が断る物として足した検査が落とします。
- 「落とさない」のうち、`terms` と `ignoreperiod` は QuantsDig が断る場面があるので、`pit_check.py` が C0 の注意で言います。
