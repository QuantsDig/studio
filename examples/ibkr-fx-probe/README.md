# ibkr-fx-probe

IBKR のペーパー口座で、為替(IDEALPRO)の気配が届く間隔と遅れを数える計測用の道具です。**注文はしません。**
ibkr プロバイダー(`examples/provider-ibkr`)とは別のクレートで、プロバイダーの「相場を取らない」約束は変えていません。
本番の Service・プロバイダーを入れ替えないので、承認のし直しは要りません。

## 何を数えるか
- `mkt`: reqMktData(トップの気配)。IBKR の文書では FX は 5ms ごとのまとめ。Bid・Ask は別々に届き、取引元の時刻は付かない。
- `tbt`: reqTickByTickData の BidAsk(1件ずつ)。取引元の時刻が付く(秒の単位かは `src_subsec_share` で分かる)。
- ペアごと・受け方ごとに: 件数、毎秒の件数、届く間隔(ms の分位)、値が変わらなかった割合、スプレッド(pips)、tbt は「受けた時刻 − 取引元の時刻」(ms)。
- 気配の値そのものは出力にもファイルにも書きません(IBKR のデータは本人の手元だけ)。

## 守り
- つなぐ先はこの機械のペーパー用ポート(4002・7497)だけ。口座が全部 `DU…` でなければ何も受けずに終わる。
- client id は既定 77(本番のプロバイダーと別)。

## 使い方(Mac、Gateway が動いている時)
```
cargo build --release
./target/release/ibkr-fx-probe --seconds 600 --pairs USD.JPY,EUR.JPY,GBP.JPY --out ~/qrp-notes/fx-tick/ibkr-YYYYMMDD.ndjson > ~/qrp-notes/fx-tick/ibkr-YYYYMMDD-summary.json
```
GMO の同じ時間のティック(本番の記録)と、間隔・変わらなかった割合を並べて比べます。
