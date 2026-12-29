# 開発に参加する

このリポジトリの開発で使っている手順です。規範は [AGENTS.md](AGENTS.md)、仕様は [docs/spec/README.md](docs/spec/README.md) にあります。

**外からの連絡は、当初は Issue で受け付けます。** 不具合・要望・質問は Issue に書いてください。Issue に書いた内容を作者が改善に使うことと、PR などの貢献を当面受け付けないことは、[LICENSE](LICENSE) の 7 に書いてあります（日本語が正本）。PR は、いまは開発の内部の人だけが出します(外からの PR の受け付けは、決まったらここに書きます)。以下は、その内部の手順を、そのまま公開している物です。

## 1. 環境を用意する
README の「はじめての導入」の「0. 道具を確かめる」のとおり、git・Rust(rustup)・Node.js と npm を入れ、検査には `cargo-nextest`・`cargo-deny`・Python 3.9 以上も要ります(`cargo install --locked cargo-nextest cargo-deny`)。検査は J-Quants の API キーも実データも要りません。合成データだけで流れます。

空きディスクは、`scripts/check.sh` が始める前に見ます。Rust の検査は、空の target で 20GB、built 済みの target で 8GB を要り、足りなければ何も流さずに終了コード 3 で止まります。

## 2. 木の受け取り方
`scripts/check.sh` は git の作業ツリーを前提にします(`git ls-files` と、`all` の依存の検査が `origin/main` との差を使います)。clone した木では、そのまま使えます。

tar などで `.git` の無い木だけを受け取った時は、先にこうします。

```
git init && git add -A && git commit -m base
git update-ref refs/remotes/origin/main HEAD    # scripts/check.sh all を流す時だけ
```

## 3. 試験を 1 件だけ流す
```
cargo nextest run -p <crate> --test <試験のファイル名> <試験名の一部>
# 例: cargo nextest run -p qrp-dsl --test pit_days no_expression_reads_a_day_after_its_own
```
crate を絞ってよいかは、変更の範囲で決めます。PR の前には、下の「5.」の全体の検査を流します。

## 4. 画面だけ変える時
画面(`frontend/`)の文言や見た目だけを変える時は、配布物を作り直さずに、dev サーバーで見ながら直せます。
1. 合成データ入りの配布物を作り、導入して起動します(README の「はじめての導入」。ビルドに `--with-demo` を付けます)。Service は既定で `127.0.0.1:8000` に立ちます。
2. `cd frontend && npm ci && npm run dev` を流し、`http://127.0.0.1:5173` を開きます。`/api` は、起動した Service へ転送されます(Service の port を変えている時は、同じ値を `QUANTSDIG_PORT=<port> npm run dev` のように付けて流します。付けなければ 8000 です)。
3. 直す場所は、画面の文言から `frontend/src` を grep して探します。取説(`docs/handbook/`)が `{{ui:…}}` で引いている文言を変えた時は、同じ PR で取説の同じ文言も直します(`scripts/check.sh handbook` が、どの文言かを教えます)。
4. 画面の試験を 1 件だけ流すには `cd frontend && npx vitest run src/<ファイル名>.test.tsx`。PR の前には、下の「5.」の `scripts/check.sh frontend`(約 3 分)を流します。

## 5. 手元の検査
変更の種類ごとの最低限は [AGENTS.md](AGENTS.md) 7 章の表にあります。流し方は `scripts/check.sh` の頭に書いてあります。

| 変えた物 | 流す物 |
| --- | --- |
| Rust | `cargo fmt --check`・`cargo clippy --all-targets --all-features -- -D warnings`・`cargo nextest run`(または `scripts/check.sh rust`) |
| 画面 | `scripts/check.sh frontend`(lint・test・build・取説・`scripts/` の node の検査) |
| 取説・リリースノートの文書だけ | `scripts/check.sh handbook` |
| 依存 | `scripts/check.sh deps` |
| PR の前・横断する変更 | `scripts/check.sh`(引数なし。全部) |

## 6. PR とレビュー(内部の手順)
- PR の本文は [.github/pull_request_template.md](.github/pull_request_template.md) の節を埋め、リリース用のラベルを 1 つ以上付けます(`release:user`・`release:internal`・`release:data`・`release:result-change`。[docs/release/README.md](docs/release/README.md))。
- レビューは、PR を出した人とは別の人が行います。GitHub の「Reviewers」で頼みます。
- レビューの結果は、対象の PR に書きます([AGENTS.md](AGENTS.md) 8 章)。確認した commit・判定・確認の範囲を書き、差し戻す時は「必須の修正」と「任意の提案」を分けて、理由と再確認の条件を添えます。
