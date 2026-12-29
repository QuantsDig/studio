# 合成だけの Web デモのコンテナ

架空のペア DIG/JPY(`XTS_JPY`、docs/spec/runtime.md 1.6.2)だけを動かす Service を、Linux/amd64 のコンテナにする。実データ・キー・本物のプロバイダーは入れない。起動のたびに home を作り直し、何も残さない。

## 前提

`build.sh` は、コンテナの外で実行ファイルと画面を作ってからイメージに入れる(README の「はじめての導入」と同じ道具を使う)。

- **作る機械**: Linux/amd64(glibc 2.39 以上。Ubuntu 24.04 相当)。macOS・arm64 では確かめていない(作る実行ファイルがその機械の物になり、linux/amd64 のイメージに入らない。`sed -i` も GNU 版の書き方で、macOS の `sed` では通らない見込み)。
- **道具**: docker(`docker build` が使えること)、git、Rust(rustup。版は `rust-toolchain.toml` が決め、初回の `cargo` が自動で入れる)、Node.js 22.12 以上と npm、C のコンパイラとリンカ(build-essential 相当)。動かして確かめる 3. の `check.mjs` にも Node が要る。
- **時間と容量**: 空の cargo-home・target から約 10 分(2026-12-26、4 コアの Linux で 9 分 36 秒。docker build まで含む。rustup の toolchain の入れ込みは含まない)。cargo の target に約 2.6GB、イメージは約 177MB。余裕を見て空き 10GB 以上。
- **ネットワーク(作る時だけ)**: crates.io・npm・rustup(`static.rust-lang.org`)、Docker Hub(`ubuntu:24.04`)、Ubuntu の apt のミラー(`archive.ubuntu.com`・`security.ubuntu.com`。tini を入れる。http)。**動かす時は外へつながない**: `docker run --network none` で起動し、`check.mjs`・分析指標の試算・画面の読み込みが通り、サーバーの `connect()` は 0 回だった(2026-12-26、`strace` で起動から確認。ブラウザの要求は `127.0.0.1:8080` だけ)。

## 作り方

```sh
# 1. dist(この下の dist/ に quantsdig・web/・BUILD_ID・demo/・samples/features/ だけ)とイメージを作る。Linux/amd64 で
deploy/web-demo/build.sh qd-web-demo:local
# 2. 手元で動かす(Cloud Run と同じ 512MiB・1 vCPU)
docker run --rm --memory 512m --cpus 1 -p 127.0.0.1:8080:8080 qd-web-demo:local
# 3. 外から確かめる(起動中の 503、表の外の 403、保存しない試算が同じ答え)
node deploy/web-demo/check.mjs http://127.0.0.1:8080
# 置く物の確認では、作った commit を渡す(`/api/alive` の build_id が違えば失敗)。
node deploy/web-demo/check.mjs http://127.0.0.1:8080 --expect-build-id <40桁の commit>
```

`build.sh` が使う環境変数(どれも任意):
- `QDS_BUILD_ID`: `dist/BUILD_ID` に書く値。無ければ、この木が自分の git リポジトリの根の時だけ `git rev-parse HEAD`(別のリポジトリの中に展開した木は、外側の commit を使わない)。どちらでもなければ、`unknown` で続けずに止まる(展開しただけのソースから作る時は必ず付ける)。イメージの名前の既定は、この値の先頭12字。**40桁の commit(小文字の16進)でない値**(`rehearsal`・木の番号・短い commit など)は、「試す作りの印」として受け、1行の知らせを出して続ける(止めない)。ただし配る物・置く物の検査(`dist-check check --ledger`、`check.mjs --expect-build-id`)は、その値を受けない。空白・`/`・引用符など1語として書けない値と、65字以上は、作る前に止まる。
- `QDS_NO_DOCKER=1`: `dist/` を作って止まる(docker は呼ばない)。`dist/quantsdig serve-demo` をそのまま動かして `check.mjs` に掛けられる。
- `CARGO_TARGET_DIR`: cargo の出力先(`target/` 以外にしている時)。

- ベースは ubuntu:24.04。リリースのビルドが glibc 2.39 を要るため。
- 開いた時の動き(`entrypoint.sh`):
  - 起動のたびに home(`/tmp/quantsdig-demo`)を消して作り直す。
  - `QUANTSDIG_PORT=$PORT`(Cloud Run の既定 8080)で `quantsdig serve-demo` を前で動かす。install はしない(`/opt/quantsdig` の実行ファイルの横の `web/`・`BUILD_ID` を読む)。
  - serve-demo が `public-demo` の印を置き、0.0.0.0 で受け、DIG/JPY を入れ、dist の `demo/`(合成の日本株30銘柄、為替の合成レートは起こさない)を `STOCKS_ONLY` の印つきで置き、`samples/features/` の分析指標を保存する(来た人は保存できない)。取得・更新の確認・日次の計算は起こさない(docs/spec/runtime.md 1.6.3)。
  - 30日の足の取り込みが終わるまで(手元で約5〜6秒)、表の口は 503 `PUBLIC_DEMO_STARTING`(`Retry-After: 2`)、`health` も。表に無い口は 403 `PUBLIC_DEMO_NOT_ALLOWED`。
- build.sh は `web/index.html` の `<head>` に `<meta name="qrp-public-demo" content="1">` を書き足す。画面は最初の呼び出しの前に公開デモだと分かり、表に無い口(更新の確認・プロバイダー・暗号資産)を呼ばない。
- PID 1 は tini。docker stop・Cloud Run の SIGTERM が Service に届く。root でなく `demo` で動く。
- 置いたプロバイダーは、同梱の synth-fx だけ。gmo-fx などの宣言・資格情報は置かない。

## 載せ方・切り替え・止める・前段の確認

このディレクトリは作り方(dist とイメージを作り、手元で動かし、`check.mjs` で確かめる所)だけです。クラウドへの載せ方・切り替え・戻す・止める・前段(サインイン)の確認は、このリポジトリの外の運用側の手順です。
