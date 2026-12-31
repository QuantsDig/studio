# Quants Dig Studio

[English](README.en.md) · [取扱説明書](https://quantsdig.com/docs/) · [Windows 版の案内](https://quantsdig.com/) · [プロバイダーの作り方](docs/provider-guide/README.md)

Quants Dig Studio（コマンド名 `quantsdig`）は、手元のデータで売買ルールをバックテストするツールです。MCP であなたの AI につないで仮説を検証したり、ブラウザから直接ルールを書いて試したりできます。日本株の日足と、為替・暗号資産（GMOコインの BTC・ETH・XRP の対円）の分足を扱います。暗号資産は、市場の取引（全員の取引で、自分の約定ではありません）の記録を始めると、秒の足も見られます（分足の定期の取り込みとは別です。分足は確定した足だけなので、数分遅れます）。

たとえば、日本株のバックテストの成績を銘柄別に見ると、一部の銘柄に損益が偏っていないかを確かめられます。気になった取引は、チャートで売買のタイミングを確かめられます。

このリポジトリはそのソースです。macOS・Linux・Windows で clone または fork して、ローカル版をビルドできます。Windows のインストーラー版（[公式サイト](https://quantsdig.com/)で案内しています）とは、機能が異なる場合があります。

- ライセンス: 無料。自分の資金での検証・研究・売買に使えます（法人も可）。有料での提供、他人のための有償の利用はできません。GitHub の機能によるフォークはできますが、それ以外の再配布はできません。正確な条件は [LICENSE](LICENSE)（日本語が正本。英語の参考訳は [LICENSE.en](LICENSE.en)）をご覧ください。
- 仕様の正本: [docs/spec/README.md](docs/spec/README.md)。設計の地図: [docs/architecture/README.md](docs/architecture/README.md)。用語: [docs/glossary.md](docs/glossary.md)
- 開発に参加する: [CONTRIBUTING.md](CONTRIBUTING.md)（検査の流し方・PR の出し方）、開発規範 [AGENTS.md](AGENTS.md)。脆弱性の報告: [SECURITY.md](SECURITY.md)

## はじめての導入

clone から起動と動作確認まで、上から順にコマンドを打てます。macOS・Linux は bash か zsh、Windows は PowerShell で打ちます。更新・ロールバックは、この節の下の「再起動・更新・ロールバック」です。

### 0. 道具を確かめる

次の4つが入っていることを確かめます。

```
git --version
cargo --version
node --version
npm --version
```

- `cargo` は rustup のものです（入っていなければ https://rustup.rs ）。`node` は v22.12 以上です（Node.js 24 を勧めます。入っていなければ https://nodejs.org ）。
- Rust の版は、clone したフォルダの `rust-toolchain.toml` が決め、初回の `cargo` が自動で入れます（ここでは入っていることだけ確かめます）。Homebrew の `rust` はこのファイルを読みません。`which cargo`（Windows は `Get-Command cargo`）が、rustup の `~/.cargo/bin/cargo` を指すことを確かめてください。
- Windows では、Rust のビルドに C++ のビルドツールも要ります（rustup が案内します）。
- 空きディスクは、配布物を作るだけなら Linux の実測で約3GB です。検査（`scripts/check.sh`）まで流すなら、cargo-nextest・cargo-deny・Python 3.9 以上も要り、約35GB（Windows での実測）使います。検査の道具は [CONTRIBUTING.md](CONTRIBUTING.md) にあります。

### 1. clone して、ビルド・導入・起動・確認まで

```
git clone https://github.com/QuantsDig/studio.git studio
cd studio
```

fork したなら、`git clone` の URL を自分の fork のものに替えます。

すでに `quantsdig` を動かしている環境（既定の home と port 8000）と並べて試すなら、`install` の前に、別の home と空いている port を環境変数で決めます。以後のコマンドは、同じターミナルで打ちます。この README の `8000` は既定の port の例なので、`QUANTSDIG_PORT` を入れたなら、その値に読み替えます。何も入れなければ、既定の home と port 8000 を使います。入れたら、`install` の出力の `installed build … in <home>` の `<home>` が、決めた場所であることを確かめます（`install` の前に確かめるなら、ビルドが済んだ後に `status` を打ちます。`not installed in <QUANTSDIG_HOME の値>` と返れば、その home が使われています）。

macOS・Linux:

```
export QUANTSDIG_HOME="$HOME/quantsdig-try" QUANTSDIG_PORT=18000
```

Windows（PowerShell）:

```
$env:QUANTSDIG_HOME = "$HOME\quantsdig-try"; $env:QUANTSDIG_PORT = "18000"
```

出力先を決めて、ビルド・導入・起動・確認をします。`D` は出力先で、作業ツリーの外の、まだ無い場所です。

macOS・Linux:

```
D="$PWD/../dist-$(git rev-parse --short HEAD)"
scripts/make-dist.sh "$D" &&
  "$D/quantsdig" install "$D" &&
  "$D/quantsdig" start &&
  "$D/quantsdig" doctor
```

Windows（PowerShell）:

```
$D = Join-Path (Split-Path -Parent $PWD.Path) ("dist-" + (git rev-parse --short HEAD))
$Q = Join-Path $D "quantsdig.exe"
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 $D
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
& $Q install $D
if ($LASTEXITCODE -ne 0) { throw "Install failed" }
& $Q start
if ($LASTEXITCODE -ne 0) { throw "Start failed" }
& $Q doctor
if ($LASTEXITCODE -ne 0) { throw "Health check failed" }
```

- 初回のビルドは、Rust と npm の取得を含めて、Linux で約10分（機械による。遅い機械では30分ほど）かかります。Windows の実測は約42分です（4コア、cargo の並列 2、低い優先度で、最初から作った時）。画面のビルドが `✓ built` と出た後も、続きの作業が走ります。`make-dist: <出力先> (build <commit>)` の行が出たらビルドの完了です。待ち時間に制限がある環境では、ビルドだけを先にバックグラウンドで流し、その行を待ってから、`install` 以降を打ってください。macOS・Linux は `scripts/make-dist.sh "$D"` を流します。Windows は、次のようにします。
  ```
  $B = Start-Process powershell -WindowStyle Hidden -PassThru -RedirectStandardOutput "$D.log" -RedirectStandardError "$D.err.log" -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 `"$D`""
  $null = $B.Handle                 # ExitCode を読めるようにする（PowerShell 5.1 は、これが無いと空になる）
  Get-Content "$D.log" -Tail 3      # make-dist: ... (build ...) の行が出たら完了。$B.HasExited が True で、$B.ExitCode が 0 のことも確かめる
  ```
- 変更の入った作業ツリーでは、ビルドが `the working tree is dirty` で止まります。`git status` の変更を片付けてからやり直します。
- 出力先に `quantsdig`（Windows は `quantsdig.exe`。前のコマンド名の `qrp` も入る）・`BUILD_ID`・`web/` ができます。既存の出力先は上書きしません。
- 出力先は、あとで更新・ロールバックに使うので、消さずに置きます。

### 2. 動いたことを確かめる

`doctor` の先頭に `ok` が3行（running・build・data plane）出て、その後に `info` の行が続けば成功です。`info` には、データの置き場の空き（新しい状態は空きが 10GB 以上ある間だけ書く）なども出ます。

続けて次でも確かめられます。

macOS・Linux:

```
curl -s http://127.0.0.1:8000/api/alive
```

`{"build_id":"<コミットの40桁の ID>"}` が返ります。

Windows（PowerShell。`curl` は別のコマンドの別名なので使いません）:

```
Invoke-RestMethod http://127.0.0.1:8000/api/alive      # build_id に、コミットの40桁の ID が出る
```

`start` が出した URL（既定は <http://127.0.0.1:8000>）をブラウザで開くと、画面が出ます。画面の使い方は [取扱説明書](https://quantsdig.com/docs/)（原稿は [docs/handbook/00-intro.md](docs/handbook/00-intro.md)）です。

- **この手順で作った版には、相場データが入っていません。** 画面を試すだけなら、ビルドに `--with-demo`（Windows は `make-dist.ps1 $D -WithDemo`）を付けると、合成データ入りの版ができ、導入した直後から試算できます（何が使えて何が使えないかは [runtime.md](docs/spec/runtime.md) の 1.6）。実データは、画面の「データ設定」で取り込みます（「データと口座をつなぐ」）。
- AI と使う場合は、画面の「データ設定」→「AIにつなぐ（MCP）」に、AI アプリに貼る設定が、この環境の値で出ます。コピーして貼ってください（[AI に頼めること](docs/handbook/16-ai.md)）。つないだら、たとえば次のように頼めます。

> Quants Dig Studio の取説で「銘柄別」を検索して、銘柄別の評価と口座全体のバックテストの違いを教えて。

- 停止するには、同じ端末で、macOS・Linux は `"$D/quantsdig" stop`、Windows は `& $Q stop` を実行します。
- データと設定の保存先（home）は、既定で `~/.qrp-rs`（Windows は `%USERPROFILE%\.qrp-rs`）です。変えるには、`install` の前に環境変数 `QUANTSDIG_HOME` を入れます。別の環境と並べて試すなら、`QUANTSDIG_HOME` に新しい場所、`QUANTSDIG_PORT`（既定は 8000）に空きの port を入れ、以後も同じ値で打ちます。待ち受けは `127.0.0.1` だけです。
- 開発中の名前（QRP）の名残が、保存の場所と互換のために残っています: `.qrp-rs`、前のコマンド `qrp`（`quantsdig` と同じように動く）、前の環境変数 `QRP_HOME`・`QRP_PORT`（`QUANTSDIG_HOME`・`QUANTSDIG_PORT` が空のときだけ読む。両方あって値が違うと止まる）、`crates/qrp-*`。名前を変えると、すでに取り込んだデータ・キーの置き場が変わるため、そのままにしてあります。

**うまくいかないとき**

| 出た物 | 意味と直し方 |
| --- | --- |
| `already installed (build …); use quantsdig update <dist-dir>` | すでに home に導入済みです。「再起動・更新・ロールバック」の `update` を使います |
| `the Service exited during startup … see <home>/logs/service.log` | そのログの最後の行を読みます。`bind 127.0.0.1:8000: Address already in use` なら port が使われています（macOS・Linux は `lsof -i :8000` で相手を確かめる）。止めてよい相手でなければ、`QUANTSDIG_PORT=8101` を入れて `start` します |
| `make-dist: … already exists` | 出力先がすでにあります。別の場所にするか、消してからやり直します |
| `the working tree is dirty` | `git status` の変更を片付けて、ビルドをやり直します |
| `cargo` が見つからない・版が違う | rustup の `~/.cargo/bin` を PATH の先頭に置きます |
| 画面のビルドが止まる | Node.js が 22.12 未満です。`node --version` を確かめます |

## データと口座をつなぐ

| やりたいこと | 始め方 |
| --- | --- |
| 日本株の日足を取得する | 「データ設定」で自分の J-Quants API キーを登録し、データを取得します。日本株の試算の前に、予算と最低単元数も設定してください。取得したデータとキーは他人と共有できません。[取得手順とデータの取り扱い](docs/handbook/02-data.md) |
| ドル円（日次）を取得する | 「データ設定」の「USD/JPY」の行で取得します（日本銀行。キー不要） |
| FX・暗号資産の相場を取得する | 「データ設定」で GMOコインの [FX](examples/provider-gmo-fx/README.md) または [暗号資産](examples/provider-gmo-coin/README.md) のプロバイダーを確認し、承認します。公開相場の取得に API キーは不要です。この2つの接続のソースが木に無いと、ビルドは止まります（接続なしでよければ `--without-connectors`。Windows は `-WithoutConnectors`） |
| 手元のデータを検証に使う | 自分で決めた形の系列（指標・物価など）を、プロバイダーを作って渡します。取り込んだ行は、QQL（`series_rows`）と Strategy の `import alt` で、読める時刻つきで読めます（`import alt` は、この手順で作った版では使えます。`--with-demo` を付けた版では塞がっています）。価格の日足やドル円として、計算が読む道は、まだありません。[日次データを渡す例](examples/provider-series/README.md)・[手引き](docs/provider-guide/README.md) |
| 契約している口座をつなぐ | 下の表のとおり、公開のソースで口座の照会や発注ができるのは、IBKR（ペーパー口座）だけです |

プロバイダーは、本体と標準入出力で JSON をやり取りする独立したプログラムです。好きな言語で書けます。置いて承認するのは、その機械の前にいる本人だけです（画面・API・AI から起動コマンドは書き換えられません）。取り込む前に、データの提供元の規約を自分で確かめてください。[手引き](docs/provider-guide/README.md)・[規格](docs/spec/provider.md)・[読み取り用のひな形](examples/provider-template/README.md)・[動作確認用のモック](examples/provider-mock/README.md)・[AI と作るためのガイド](docs/provider-guide/AI.md)

公開のソースで作れる接続は、次のことができます。

| 接続 | 相場の取得 | 口座の照会 | 発注 |
| --- | --- | --- | --- |
| [provider-gmo-fx](examples/provider-gmo-fx/README.md) | できる（履歴・最新・購読。キー不要） | できない | できない |
| [provider-gmo-coin](examples/provider-gmo-coin/README.md) | できる（キー不要） | できない | できない |
| [provider-ibkr](examples/provider-ibkr/README.md)（Interactive Brokers の IB Gateway につなぐ） | しない | できる（残高・保有・注文・約定） | ペーパー口座とペーパー用ポートだけ。ライブ口座・ライブ用ポートは、既定では接続も発注もしない |

- GMO の口座の照会・発注の部分は、公開のソースに入っていません。GMO の契約や API キーがあっても、公開のソースで作った GMO の接続に、口座や注文の機能は加わりません。
- Windows のインストーラー版には、GMO 外国為替の口座・注文の接続が入っています。使うには、自分の GMO の口座と API キーが要ります（相場の取得にキーは要りません）。口座の接続は、使う人の端末から GMO の API へ、その人のキーで直接つなぎます。
- この接続の注文は、実際のお金の口座にも出ます。道は3つです。画面で本人が確かめて押す手動の注文、口座で許した時だけ（`ai_trading` を true にし、予算を決めた口座）AI が画面の道具から出す注文、本人が印を付けた結び付けの全自動の注文です。口座の段階は、登録した時点では読み取りまでです。手動の注文には、アプリ側に数量の固定の上限がありません（口座に予算を決めていれば、予算が上限です）。AI が出す注文は、1回100通貨まで、損切りが無い時は実効レバレッジ2倍までです。全自動の注文には、アプリ側に数量・回数・損失の上限がありません（GMO に預けた損切りと証拠金が限りです）。誤ると実際のお金が動きます。
- そのほかの会社の口座向けの接続も、公開のソースに入っていません。結びたい会社の接続が無いときは、規格に沿った接続を自分で書きます。最初は読み取りだけで作り、注文は、読み取りが実口座で合っていることを確かめてから足します（[手引き](docs/provider-guide/README.md) の 2.）。注文を出す接続は、誤ると実際のお金が動きます。
- provider-ibkr は、自分で `cargo build --release` で作り、手引きの手順で置いて承認し、画面の「口座」で登録します（IB Gateway にペーパー口座でログインしておきます）。

## ソースを読む

| 関心のある部分 | コードと解説 |
| --- | --- |
| 画面と API | [React の画面](frontend/)・[CLI とサービス](crates/qrp-cli/)・[プロセス構成](docs/architecture/processes.md) |
| データの取得と保存 | [プロバイダーの例](examples/)・[プロバイダーとの通信](crates/qrp-provider/)・[データ処理](crates/qrp-data/)・[保存の仕組み](docs/architecture/storage.md) |
| 売買ルールの検証 | [QQL](crates/qrp-qql/)・[DigScript](crates/qrp-dsl/)・[戦略](crates/qrp-strategy/)・[計算エンジン](crates/qrp-engine/)・[日ごとの処理](docs/architecture/strategy-engine.md) |

[設計の全体像](docs/architecture/README.md) · [仕様](docs/spec/README.md) · [開発とテスト](CONTRIBUTING.md) · [既知の制限](docs/spec/known-limits.md) · [セキュリティ報告](SECURITY.md)

## 再起動・更新・ロールバック

ターミナルを開き直したときは、clone したフォルダ（`studio`）の中で、まず出力先を入れ直します。macOS・Linux は「1.」と同じ式の `D=…` の行（更新の後は、新しい出力先を指します）、Windows は「1.」の先頭2行（`$D`・`$Q`）です。以下の `quantsdig` は、macOS・Linux では `"$D/quantsdig"`、Windows では `& $Q` に読み替えてください。home の既定は `~/.qrp-rs`（Windows は `%USERPROFILE%\.qrp-rs`）で、以下では `<home>` と書きます。

- 再起動するには、`quantsdig stop` の後に `quantsdig start` を実行します。現在の版は `quantsdig status` で確認できます（`current:` が今の版、`previous:` が戻せる版です）。
- 更新するには、clone したフォルダの中で、次を実行します。`git pull` の前に、作業ツリーに変更が無いこと（`git status` が clean）を確かめます。稼働中の Service は、同じ port で新しい版に起動し直されます。実行中のデータ取得はそのとき中断されるので、終わるのを待ってから実行してください。

macOS・Linux:

```
git pull
D="$PWD/../dist-$(git rev-parse --short HEAD)"
scripts/make-dist.sh "$D" &&
  "$D/quantsdig" update "$D" &&
  "$D/quantsdig" doctor
```

Windows（PowerShell）:

```
git pull
$D = Join-Path (Split-Path -Parent $PWD.Path) ("dist-" + (git rev-parse --short HEAD))
$Q = Join-Path $D "quantsdig.exe"
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\make-dist.ps1 $D
if ($LASTEXITCODE -ne 0) { throw "Build failed" }
& $Q update $D
if ($LASTEXITCODE -ne 0) { throw "Update failed" }
& $Q doctor
if ($LASTEXITCODE -ne 0) { throw "Health check failed" }
```

- 戻すには `quantsdig rollback` を実行します。稼働中の Service は、戻した版で起動し直されます。戻せるのは1世代だけで、`status` の `previous:` が `none` のときと、2回目は `no previous build to roll back to` で失敗します。`rollback` は、戻した先より新しい版を `<home>/releases/` から消すので、もう一度新しい版へ進むときは、残しておいた新しい出力先で `update` します。
- `update`・`rollback` は、data root（`<home>/data`。取得したデータ、API キー、Settings、保存した分析指標と Strategy）を変えません。保存形式が変わる版では、その版の説明に従って data root を作り直して再取得します。`quantsdig stop` の後に `<home>/data` を消すと、API キー・Settings・保存した分析指標と Strategy も消えます。更新の前に[変更履歴](CHANGELOG.md)と[データの形式の説明](docs/handbook/02-data.md)をご確認ください。

別の機械やスマホから開く（Tailscale・家庭内LAN・クラウドのセッションからのリモート入口）、ログイン時の自動起動（macOS のみ）、別の home で2つ目の Service を動かす、AI アプリへの MCP の登録の仕組み（Windows の違いを含む）は、[runtime.md](docs/spec/runtime.md) の 1.2・1.3・1.7・1.8 にあります。

## この開発について

このリポジトリは、AI（Claude・ChatGPT・Codex など）を使って開発しています（この製品に MCP でつなぐ AI とは別の話です）。

> 本文・コメントの「旧Issue N」「旧PR N」「旧番号 N」は、このリポジトリを作る前の非公開の追跡の番号です。このリポジトリの同じ番号の Issue・PR を指すものではありません(番号が一致しても、別のものです)。その追跡で未解決だった課題は、公開用に書き直せたものから、このリポジトリの Issue に別の番号で足していきます(番号の対応表は公開しません)。
