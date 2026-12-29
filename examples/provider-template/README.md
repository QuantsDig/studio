# 自分のプロバイダーを作るひな形（読み取りだけ）

証券会社や取引所につなぐ**プロバイダー**を自分で作るための、いちばん小さい出発点です。作り方の全体は [docs/provider-guide/README.md](../../docs/provider-guide/README.md)、AI に作らせるときに渡す文書は [docs/provider-guide/AI.md](../../docs/provider-guide/AI.md) です。

- `provider.py`: Python の標準ライブラリだけで動く読み取り専用のプロバイダー。そのまま動かすと、空の口座を1つ返します。`★ここを書く` の3つの関数を、自分の会社の API を呼ぶ処理に置き換えます。
- `provider.json`: QuantsDig に置く宣言。`command` の `<…>` を自分の環境の絶対パスに直します（`python3` 自体も絶対パスで。`which python3`、Windows は `where python` で分かります。相対パスは使えません）。

## 確かめる

```
python3 examples/provider-mock/conformance.py --readonly -- python3 examples/provider-template/provider.py
```

Windows では、手引きの `python3` を `python` か `py -3` に読み替えてください(`python3` が Microsoft Store の入口で、動かないことがあります)。Python が複数ある Windows では、`py -3` が最新の版とは限りません(古い版を指して「3.9 以上が要る」で止まることがあります)。`py -0` で一覧を見て、`py -3.14` のように版を指してください。

検査の道具(`conformance.py`・`story_check.py`・`pit_check.py`)の出力は UTF-8 です。画面に出す分はそのままで読めます。**ファイルへ流す時**: PowerShell 5.1 では、先に `[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)` を打ってから流してください(打たないと、日本語が文字化けします)。cmd の `>` はそのままでよい(UTF-8 のバイトで書かれます)。

「適合: 落ちた検査なし」と出れば、やりとりの形は合っています。`--readonly` は、注文（`orders.place`・`orders.cancel`）を一度も送りません。

注文も出すプロバイダーの見本は [examples/provider-mock/](../provider-mock/README.md)（模擬）です。実口座につなぐものに、`--readonly` なしの検査を流さないでください。
