# synth-cfd(同じ原資産の現物と CFD を分けて持つ形を試す、合成の提供元)

**案を試すための物です。Provider Spec の決まりではありません**(仕様の確定・保存形式の変更・実際の接続はしません)。値・条件・銘柄はすべて作りもの(実在の商品・実データではない)で、銘柄コードは英字で始まる形(`ZZ010` など。証券コードの割り当てに無い形)です。

## 試している形

- 現物 = `instrument: {"market": "JP", "symbol": "ZZ010"}`、CFD = `{"market": "JPCFD", "symbol": "ZZ010"}`。symbol は原資産のコードのまま。区別は `market` の値で行い、`instrument` に任意の欄を足しません(知らない相手が読み飛ばして現物の注文にするため)。
- CFD を扱う提供元は `spec.markets.JPCFD` に書く。**書いていない提供元へ、CFD の注文を送らない**(送る側の門)。
- 条件(最低数量・刻み・倍率・売建の可否など)は銘柄ごと・時点ごとに違うので、読むだけのメソッド `products.terms` で渡す。各行に `effective_from`(効き始める日)・`effective_to`(任意)・`known_at`(提供元がその条件を知った時刻)。`history` が `CURRENT_ONLY` の銘柄は、今の条件しか言えない。
- 分からない項目は行から省く。書いていない条件を補わない。条件が無い・古い・知らない時は、現物へ置き換えず断る。
- 知らない市場コード・知らない欄を持つ注文は、読み飛ばさず `ORDER_NOT_ALLOWED`。
- 保有・約定の戻りは、商品の市場コードを付ける。種類が分からない行は、現物に足さず「種類不明」で止める。

## 試験

```
python3 examples/provider-synth-cfd/cfd_scenarios_test.py
```

24の試験で、次を確かめます: 現物・CFD・数量の下限と刻み・条件が無い・判明時刻(判断の時刻ちょうど/1秒後・時刻の書き方=小数秒や時差つきは使わない)・効き始める前・取扱終了・旧い提供元・旧い本体・知らない市場コード・同じコードの現物と CFD の同時保有と売り・取り消し・今の条件しか言えない銘柄・条件が日ごとに変わること・戻りの種類なし/知らない商品番号/約定の instrument の食い違い/client_id の無い約定・提供元の強制決済・後からの訂正。**送る前の門**は試験の中の `Gate`(本体がやるべき確認の参照で、本体の実装ではありません)。旧い提供元の代わりに `examples/provider-mock` を使います。

## 環境変数(試験のための入口)

- `SYNTH_CFD_TODAY`(YYYY-MM-DD): 今日の日付。
- `SYNTH_CFD_LEGACY_RETURN=1`: CFD の保有を市場コード `JP` のまま `x-sec_type: "CFD"` で返す(旧い作りの見え方)。
- `SYNTH_CFD_ODD_RETURN=1`: 知らない商品番号・知らない市場コードの行も返す。
- `SYNTH_CFD_MISMATCH_FILL=1`: 約定の `instrument` を現物で返す。`SYNTH_CFD_EXTERNAL_FILLS=1`: `client_id` の無い約定と強制決済の約定を足す。`SYNTH_CFD_LIQUIDATED=1`: CFD の保有が消えて戻る。
- `SYNTH_CFD_RAW_TERMS=1`: 条件を時点で絞らず全部返す(受け取る側が自分で絞る提供元)。
- メソッド `x-synth.fill`: 注文を約定させる。

これは適合検査(`conformance.py`)の対象ではなく、キット(`provider-kit`)にも入れません。
