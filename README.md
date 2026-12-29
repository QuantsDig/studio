# Quants Dig Studio

Quants Dig Studio（コマンド名 `quantsdig`）。日本株の日足と為替の分足で売買の考え方を書き、過去の期間で試算（Preview）して確かめるための研究基盤である。QRP（Quant Research Platform）は開発中に使っている内部の名前で、home の `~/.qrp-rs`・前のコマンド名 `qrp` などに残っている。

**どこから読むか**: キーも実データも無しで試すなら、「はじめての導入（Mac）」の 1.1（`--with-demo` で配布物を作る）と 2.（導入して起動する）のあと、すぐ合成データで試算できる。J-Quants の実データで使うなら、1.・2. のあと 3.（画面でデータを取得して試算する）へ進む。

- 仕様の正本: [docs/spec/README.md](docs/spec/README.md)
- 開発規範: [AGENTS.md](AGENTS.md)
- 用語: [docs/glossary.md](docs/glossary.md)
- 開発に参加する: [CONTRIBUTING.md](CONTRIBUTING.md)（検査の流し方・画面だけ変える時の手順・PR の出し方）
- ライセンス: 無料。自分の資金での検証・研究・売買に使えます（法人も可）。有料での提供、他人のための有償の利用はできません。GitHub の機能によるフォークはできますが、それ以外の再配布はできません。正確な条件は [LICENSE](LICENSE)（日本語が正本。英語の参考訳は [LICENSE.en](LICENSE.en)）をご覧ください。

## ソースだけで使える機能と、別に要る物

下の表の「入っているか」は、cloneした作業ツリー（木）に、その部品のソースがあるかである。木に無い部品が要る機能は、その木では使えない。

| 使いたいこと | 要る物 | このソースに入っているか | 無い時 |
| --- | --- | --- | --- |
| 合成データのデモ | 無し（キー・契約・口座・接続の部品のどれも要らない） | 入っている。配布物を作るときに `--with-demo` を付ける（1.1） | 付けないと合成データは置かれず、データ設定で実データを取る形になる。合成データの間は、Paper（運用）・練習・QQLの実行は断られる |
| 日本株の実データ | J-QuantsのAPIキー（各自が契約する。取得したデータとキーは他人と共有できない。契約をやめた時は取得したデータを、プランを下げた時は上位のプランでなければ取れなかった分を、写しと、元のデータを復元できる派生物とあわせて自分で消す。時期とアドオンの場合は、J-Quantsの使い方の頁の「解約・プラン変更を行う場合」の表で確かめる） | 取得のコードは入っている（組み込みの取得元）。キーとデータは入っていない | キーを保存して取得するまで、日本株の実データは無い（3.）。Freeプランは直近12週が取れず、毎日の判断には使えない |
| 日本銀行のドル円（日次） | 無し（キー不要） | 取得のコードは入っている（組み込みの取得元） | データ設定の「USD/JPY」の行で取得するまで、値は無い（3.の5） |
| 為替・暗号資産の実データ（1分足） | 為替・暗号資産とも、GMOコインの公開の相場を読むだけなら、キーも口座も要らない。取り込む接続の部品 | 接続のソース（`examples/provider-gmo-fx`・`examples/provider-gmo-coin`）が木にある時だけ入る。配布物に入るかどうかは、各社の条件の確認後に決まる（認証が要らないことと、データを配ってよいことは別） | 木に無いと `scripts/make-dist.sh` は止まる。`--without-connectors` で接続なしの配布物は作れるが、為替と暗号資産の1分足は取れない（組み込みの取得元に無い。合成データの間の合成の足は除く） |
| Paper（仮想口座の運用） | 日本株の実データ（J-Quants）。証券の口座は要らない | 入っている | 合成データの間は断られる（1.1） |
| 口座に結んだ注文 | その口座を扱う接続の部品と、その会社の口座。公開しているソースの GMO の接続には、口座と注文の部分は入っていない。相場だけを、キーなしで読める。GMOの外国為替FXの口座を読むには、その部分が入った接続と、APIキー（資産の照会の権限）が、為替の注文を出すには、注文の権限を付けたAPIキーが要る | 接続の候補はGMOの為替・暗号資産の2つで、配布物に入るかどうかは各社の条件の確認後に決まる。ソースが木にある時だけ入る（暗号資産の接続は口座の読み取り・注文を持たない）。株の注文の送り先になる接続は、配布物に入っていない | 接続が無い口座は、注文案が出ても送る先が無い |

接続ごとの要る物は、[examples/provider-gmo-fx/README.md](examples/provider-gmo-fx/README.md)・[examples/provider-gmo-coin/README.md](examples/provider-gmo-coin/README.md) にある。自分で接続を書く道は [docs/provider-guide/README.md](docs/provider-guide/README.md)。

## はじめての導入（Mac）

この節だけで、cloneから試算と更新・戻しまでを行える。操作の仕様は [runtime.md](docs/spec/runtime.md)、画面の仕様は [data.md](docs/spec/data.md)・[strategy.md](docs/spec/strategy.md) にある。

**前提**: git、Rust（rustup）、Node.js と npm。

| 道具 | 版・入れ方 | 要る場面 |
| --- | --- | --- |
| Rust | rustup で入れる。版は `rust-toolchain.toml` が指定し（rustfmt・clippy・`wasm32-unknown-unknown` の target も同じfileが入れる）、初回の `cargo` が自動で入れる。`cargo` が PATH にないと、cargo を呼ぶ試験が失敗する。Homebrewの `rust` はこのfileを読まない。PATH でHomebrewの `cargo` が先にあると、そちらが使われる（版が同じなら動くが、違うと合わない）。`which cargo` が `~/.cargo/bin/cargo`（rustup）を指し、`cargo --version` の版が `rust-toolchain.toml` の `channel` と同じか見る。違う時は、`~/.cargo/bin` を PATH の先頭にする（例: `export PATH="$HOME/.cargo/bin:$PATH"`） | 配布物を作る・検査 |
| Node.js と npm | Node.js 24（GitHubの workflow と同じ）。画面のbuildには22.12以上が要る | 配布物を作る・検査 |
| cargo-nextest | `cargo install --locked cargo-nextest`（macOSは `brew install cargo-nextest` でもよい） | 検査（`scripts/check.sh` の `rust`） |
| cargo-deny | `cargo install --locked cargo-deny` | 検査（`scripts/check.sh` の `deps`。引数なしの全部にも入る） |
| Python | **3.9 以上**。Rustの試験の一部が、見本のプロバイダー（`examples/`）と Python の道具を起動する。Mac・Linux は `python3`、Windows は `python`・`py -3`・`python3` の順に探す。3.9 以上が見つからないと、その試験は「どの名前がどの版と答えたか」を言って**失敗する**（Windows の PATH に 3.8 が先にあると、Python を使う試験が失敗する。3.9 以上を PATH の先頭に置く） | 検査 |

配布物を作って使うだけなら、上の3行（git・Rust・Node.js）で足りる。検査を流すときだけ、下の3行も要る。ディスクの空きは、組み立てと検査で約35GB使う（Windows での実測）ので、50GB 以上あると安心である。検査はJ-QuantsのAPIキーも実データも要らず、合成データだけで回る。検査が使うネットワークは、cargoとnpmの取得と、cargo-denyがRustSecの届け出を読むときだけである（入れ方の根拠は [verification.md](docs/spec/verification.md#1-toolchain-gate)）。

**homeとport**: QRPは home `~/.qrp-rs`（`QUANTSDIG_HOME` で変える。前の名前 `QRP_HOME` も読む）と port 8000（`QUANTSDIG_PORT` で変える。前の名前 `QRP_PORT` も読む）だけを使い、bind先は `127.0.0.1` だけである。別のportで並べて試すときは `QUANTSDIG_PORT=8101 quantsdig start` のようにする。

### 1. 配布物を作る

cloneした作業ツリーの最上位で（変更のないcleanな状態で）実行する。出力先は作業ツリーの外の、まだないディレクトリにする。

```
scripts/make-dist.sh ~/qrp-dist/$(git rev-parse --short HEAD)
```

`make-dist: <出力先> (build <commit>)` で終われば、出力先に `quantsdig`（と前の名前の `qrp`）・`BUILD_ID`・`web/` ができている。`the working tree is dirty` なら `git status` の変更を片付けてからやり直す。初回はRustとnpmの取得を含めて、4コアの Linux で約10分かかる（機械による）。GMO の接続（`examples/provider-gmo-fx`・`provider-gmo-coin`）のソースが木に無い時は、ここで止まる。接続を持たない配布物でよい時は、`--without-connectors`（Windows は `-WithoutConnectors`）を付けて作る（一覧に GMO が出ないだけで、ほかは同じように動く。出来た物は、入っていない接続の名前を最後の1行で言う）。

Windowsでは PowerShell で `powershell -ExecutionPolicy Bypass -File scripts\make-dist.ps1 <出力先>` を実行する。出力先には `quantsdig.exe`（と `qrp.exe`）・`BUILD_ID`・`web\` ができ、homeの既定は `%USERPROFILE%\.qrp-rs` である。Windows対応は途中で、配布物を作り、導入・起動・停止・キーの保存（本人だけが読めるACL）ができる。全testをWindowsで通すのはこれからである。

### 1.1 キーも実データも無しで試す（合成データのデモ）

J-QuantsのAPIキーが無くても、合成データで画面と試算を試せる。配布物を作るときに `--with-demo` を付ける（合成データを入れ、他の人へ渡す配布物と同じ形になる）。

```
scripts/make-dist.sh ~/qrp-dist/$(git rev-parse --short HEAD) --with-demo
```

`quantsdig install` が、合成データをdata rootの `demo/` に置く（すでにdata rootにデータがあれば置かない）。Windowsでは、1.の `make-dist.ps1` のコマンドに `-WithDemo` を付ける（`--with-demo` と同じ）。そのまま次の2.の手順で起動すれば、3.のキーの保存なしで画面を開いて試算できる。Web で開く合成だけのデモをコンテナで動かしたい時は、[deploy/web-demo/README.md](deploy/web-demo/README.md)。合成データの間は、Paper・練習・QQLの実行は断られ、為替の試算と値を振る試算は記録を残さずに流せる（実データに切り替えた後の試した数にも入らない）。何が使えて何が使えないか、実データへの切り替え方は [runtime.md](docs/spec/runtime.md) の1.6にある。合成データの値は作りもので、どの銘柄の成績でもない。

### 2. 導入して起動する

```
D=~/qrp-dist/<1.で作ったディレクトリ名>
$D/quantsdig install $D        # installed build <commit> in ~/.qrp-rs
alias quantsdig='${QUANTSDIG_HOME:-$HOME/.qrp-rs}/releases/$(cat ${QUANTSDIG_HOME:-$HOME/.qrp-rs}/current)/quantsdig'   # 導入した版の quantsdig を呼ぶ（~/.zshrc に書いておく。`QUANTSDIG_HOME` を替えて導入したときは、その home を指す）
quantsdig start                # started build <commit> (pid …, http://127.0.0.1:8000)
quantsdig doctor               # ok が3行なら使える（その後に info の行が続くことがある）
```

Windows（PowerShell）では、導入した版の `quantsdig.exe` は `<home>\releases\<build>\quantsdig.exe` にある（`<build>` は `<home>\current` の1行。home の既定は `%USERPROFILE%\.qrp-rs`）。home や port を替えるときは、導入の前に環境変数を入れる。窓を閉じると消えるので、開き直したときは同じ値を入れ直す。

```
$env:QUANTSDIG_HOME = "D:\qrp-home"      # 省略すると %USERPROFILE%\.qrp-rs
$env:QUANTSDIG_PORT = "8101"             # 省略すると 8000
$D = "$env:USERPROFILE\qrp-dist\<1.で作ったディレクトリ名>"
& "$D\quantsdig.exe" install $D          # installed build <commit> in <home>
$H = if ($env:QUANTSDIG_HOME) { $env:QUANTSDIG_HOME } else { "$env:USERPROFILE\.qrp-rs" }
$Q = "$H\releases\$((Get-Content "$H\current").Trim())\quantsdig.exe"   # 導入した版の quantsdig.exe
& $Q start                               # started build <commit> (pid …, http://127.0.0.1:8101)
& $Q doctor                              # ok が3行なら使える
```

以降の `quantsdig status`・`quantsdig stop` などは、Windowsでは `& $Q status`・`& $Q stop` と読み替える。

- `already installed (build …); use quantsdig update <dist-dir>` と出たら、既に `~/.qrp-rs` に導入済みである。4.の `update` を使う。
- `quantsdig start` が `the Service exited during startup … see ~/.qrp-rs/logs/service.log` で終わったら、そのlogの最後の行を読む。`bind 127.0.0.1:8000: Address already in use` ならportが使われている（`lsof -i :8000` で相手を確かめる）。止めてよい相手でなければ `QUANTSDIG_PORT=8101 quantsdig start` のように別のportで起動する（`update`・`rollback` はそのportで起動し直す）。
- Serviceは手で `quantsdig start` したときだけ動く。Macの再起動・logoutの後は `quantsdig start` をもう一度実行する（`quantsdig status` の `service: stopped` で分かる）。ログインのたびに自動で起動したいときは `quantsdig autostart on` を一度実行する（止めるときは `quantsdig autostart off`。`quantsdig stop` で止めたServiceは次のログインまで止まったまま。macOSだけ）。

`quantsdig start` が出したURL（`http://127.0.0.1:8000`）をブラウザで開く。1.1 の `--with-demo` で作った配布物なら、3.のキーの保存なしで、次の順で試算できる。

1. 画面を英語にしたい時だけ、データ設定（`/setup`）の「言語 / Language」で English を選ぶ（この端末に保存される。まだ日本語のままの画面もある）。
2. ホーム（`/`）の案内（合成データで動いている間に出る）の「サンプルを開く」を押す。「Strategy」（`/strategies`）にも、保存した Strategy が無い間は「サンプルを開いて」というリンクがある（ページは `/strategies/new/sample`）。自分の Strategy で試す時は、「Strategy」で作るか選ぶ。
3. 試算条件を確かめる。最初から入っているのは、期間（直近1年）・初期資金100万円・手数料率0・slippage 10bps。「保有上限」だけは空で、数を入れるか「上限なしにする」を押す。
4. 「試算する」を押す。結果は同じ画面に出る。

### 3. 画面でデータを取得して試算する

`quantsdig start` が出したURL（`http://127.0.0.1:8000`）をブラウザで開き、上の「データ設定」（`/setup`）へ進む。

1. 表の「日本株」の行の「設定」を開き、J-Quantsのマイページで発行したAPIキーを保存する。続けて「1分あたりの要求数の上限」に契約プランの上限（Free 5、Light 60、Standard 120、Premium 500）を保存する。既定は5で、数年分の取得に数時間かかる。
2. 「接続を確認」を押し、契約で取得できる期間が出ることを確かめる（キーの保存だけでは通信しない）。
3. 期間を入れて「計画を確認」を押す。計画に要求数と所要時間の目安が出る。毎日続けて取るなら「日次取得を有効にする」を付ける。指標は過去の観測を使う（例: 52週高値は250観測）ので、試算したい期間より前の分も含めて取る。
4. 「Confirm — この内容で取得開始」を押すと取得が始まる。確定は取得の受付であり、完了ではない。表の「取得」の列に進捗が出て、終われば「取得済みの期間」に最初と最後の日と銘柄数が出る。画面を閉じても取得は続く。
5. 「USD/JPY」の行の「設定」で「日本銀行への接続を確認」→「USD/JPYの取得計画を確認」→「Confirm — USD/JPYを取得」と進む（キー不要。式の入力 `usdjpy` 用。取得後はJ-Quantsの日次取得が一緒に取る）。
6. 上の「予算（買付対象の条件）」の「変更」で、予算と最低単元数を保存する。保存するまでStrategyの試算はできない。

**J-QuantsのFreeプランで試す**: Freeでも過去の期間のバックテスト（Preview）はできる。取れるのは「2年12週間前〜12週間前」の日足・銘柄一覧・時価総額・取引カレンダーで、TOPIXの四本値は取れない（[J-Quantsのプラン別の提供範囲](https://jpx-jquants.com/ja/spec/data-spec)。QRPはTOPIXがなくても取得を続け、Previewも使わない）。

- 「1分あたりの要求数の上限」は5のままにする。初回の2年分は取引日約490日×3要求で約1,470要求、12秒おきなので**約5時間**かかる（計画の目安は祝日も数えるので約5.2時間と出る）。画面を閉じても、Macがスリープしない限り続く。途中で止まったら、データ設定の表から再開する。
- 契約の期間は毎日1日ずつ先へ進む。期間の始まりより前の日を含む取得（接続確認の翌日以後に確定した計画や、日をまたいだ再開）は、契約の期間に縮めて取り、取得taskの行にそう示す。ただし、取得済みのデータの後に取れない日が挟まる（約2年取得を止めていた）ときは、穴を作らずに止める。
- 52週高値のように250観測を使う指標は、データの始まりから約1年は値が出ない。2年分では、Previewで売買が始まるのは後半の約1年になる。
- 直近12週は取れないため、毎日の判断（当日の候補・Paper）には使えない。日次取得は有効にしてもよいが、1日に取れるのは12週前の日である。
- まずFreeで研究し、良さそうなStrategyが見つかったらLight（5年分・遅れなし）で長い期間を確かめ、Paperへ進む。
- J-Quantsの利用規約（第8条）により、取得したデータとAPIキーは他人と共有できない。使う人がそれぞれ契約する。
- 契約をやめた時は取得したデータを、プランを下げた時は上位のプランでなければ取れなかった分（アドオンだけをやめた時は、そのアドオンの分）を、その写しと、元のデータを復元できる派生物（復元できない派生物は手元に残してよいが、外へ配ったり公開したりはできない）とあわせて自分で消す。下のプランでも取れる分まで消す、という意味ではない。時期とアドオンの場合は、J-Quants の使い方の頁の「解約・プラン変更を行う場合」の表で確かめる。取得したデータと結果は、契約した本人だけが見られる状態で使う（家族など、ほかの人に見せてよいかは、J-Quants の個人利用の項目を自分で確かめる）。法人としての利用は、J-Quants の規約で認められていない。消し方と、確かめた J-Quants の頁は、取説の「契約をやめた時」と「データを見てよい人」（[`docs/handbook/02-data.md`](docs/handbook/02-data.md)）にある。

日次取得は毎日19:00 JST以後に、Serviceが動いていれば1回、取得済みの日の翌日から取得できる最新日までを取る。動いたかは画面の表か、端末の `quantsdig status` の `last fetch jquants: … (daily)` で分かる。

取得が失敗・中断したときは、`quantsdig status` の `failed #… ; resume on http://127.0.0.1:8000/setup` の行のとおり、データ設定の表から理由を読んで再開する。

### 4. 新しい版へ更新する、戻す

```
git pull                                        # 作業ツリーはcleanのまま
scripts/make-dist.sh ~/qrp-dist/$(git rev-parse --short HEAD)
quantsdig update ~/qrp-dist/<新しいディレクトリ名>     # updated build <旧> -> <新>
quantsdig status                                      # current: <新>、previous: <旧>
quantsdig doctor
```

- 動いているServiceは同じportで新しい版に起動し直される（`restarted the Service …`）。実行中の取得はそのとき中断になり、出力の行に再開の場所が出る。
- 戻すときは `quantsdig rollback`（`rolled back build <新> -> <旧>`）。戻せるのは1世代だけで、2回目は `no previous build to roll back to` で失敗する。`rollback` は戻した先より新しい版を `~/.qrp-rs/releases/` から消すので、もう一度新しい版へ進むときは、残しておいた配布物で `quantsdig update` する（`~/qrp-dist/` の配布物は消さずに置く）。
- `update`・`rollback` はdata root（`~/.qrp-rs/data`。取得したデータ、APIキー、Settings、保存した分析指標とStrategy）を変えない。保存形式が変わる版では、その版の説明に従ってdata rootを作り直して再取得する。`quantsdig stop` の後に `~/.qrp-rs/data` を消すと、APIキー・Settings・保存した分析指標とStrategyも消える。

## 続き: 別の機械・AI から使う（任意）

ここから先は、自分の機械の外（iPhone・家庭内のiPad・クラウドのセッション）や AI のアプリから使いたい時だけ読む。上の 1〜4 で、試算までは足りる。

### iPhoneなど別の機械から開く（Tailscale）

Serviceは `127.0.0.1` だけで待ち受ける。tailnet内の別の機械から開くときは、`tailscale serve` でHTTPSの入口を作り、そのURLを `~/.qrp-rs/public-origin` に書いて起動し直す。

```
tailscale serve --bg 8000                       # https://<機械名>.<tailnet>.ts.net → 127.0.0.1:8000（tailnet内だけ）
echo https://<機械名>.<tailnet>.ts.net > ~/.qrp-rs/public-origin
quantsdig stop && quantsdig start
quantsdig status                                      # public: https://… (read at start)
```

MacのTailscale.appでは `tailscale` コマンドは `/Applications/Tailscale.app/Contents/MacOS/Tailscale` にある。URLは `tailscale serve status` で分かる。fileを消して起動し直すとloopbackだけに戻る。`tailscale funnel`（インターネットへの公開）は使わない。

### 家庭内LANのiPadなどから開く

既定はMac本体だけ（`127.0.0.1`）。同じWi-FiのiPadなどから見たいときだけ、LANの範囲を `~/.qrp-rs/lan-access` に書いて起動し直す。認証のない `http` なので、LAN内の端末に許すのは画面での閲覧・試算・**保存・削除**まで（資格情報・予算などの設定・データ取得・Live口座・通知先はMac本体の画面だけ）。同じ範囲の端末なら誰でも保存・削除ができる点に注意する。

```
ipconfig getifaddr en0                         # MacのLAN内のIPv4（例 192.168.1.23）。Wi-Fiでない接続は en1 など
echo 192.168.1.0/24 > ~/.qrp-rs/lan-access      # 自宅LANの範囲（私的アドレスだけ。例は /24）
quantsdig stop && quantsdig start
quantsdig status                                      # lan: 192.168.1.0/24 (read at start; view, try, save and delete)
```

iPadのSafariで `http://192.168.1.23:8000`（または `http://<Macの名前>.local:8000`）を開く。初回はmacOSが「受信接続を許可しますか」と聞くことがあるので許可する。範囲はルーターの設定で決まる（多くは `192.168.0.0/24` か `192.168.1.0/24`）。fileを消して起動し直すと `127.0.0.1` だけに戻る。来客用Wi-Fiが同じ範囲にあるルーターでは、その端末にも見える点に注意する。

### クラウドのセッションからQQLを回す・Strategyを登録する（リモート入口）

tailnet内の別の機械（クラウドのセッションなど）に許すのは、QQLの実行と結果の取得・Strategyの一覧と登録・ルールの取得だけ。資格情報・設定・データ取得・本番の入替・Strategyの削除・運用や口座・AIチャットは、Mac本体の画面（`127.0.0.1`）だけに残る。Serviceに2つ目の待ち受け（`127.0.0.1` の別port）を開き、`tailscale serve` の別のHTTPS portをそこへ向ける。TailscaleのACLで、クラウド用のタグには「Macのそのport」だけを許す（画面の443には届かせない）。tokenはなく、ACLが制限になる。

J-Quants のデータを読ませる時は、取説の「データを見てよい人」（[`docs/handbook/02-data.md`](docs/handbook/02-data.md)）と、AI に渡す時の4つの決まり（[`docs/handbook/16-ai.md`](docs/handbook/16-ai.md)）にしたがう。

```
echo '8801 https://<機械名>.<tailnet>.ts.net:8443' > ~/.qrp-rs/remote-entry
quantsdig stop && quantsdig start
tailscale serve --bg --https=8443 http://127.0.0.1:8801
quantsdig status          # remote: 127.0.0.1:8801 for https://… (read at start; …)
```

`tailscale serve` の書き方はTailscaleの版で変わるので、`tailscale serve --help` で確かめる。要求は `~/.qrp-rs/logs/remote.log`（時刻・メソッド・path・ステータス）に残る。fileを消して起動し直すと2つ目の待ち受けはなくなる。

### AIのアプリからMCPで使う

`quantsdig mcp` はMCPのserverをstdioで開く（URLはない）。AIには `quantsdig mcp --read-only` を登録する。これは `status`・`doctor` と、保存しないStrategyのtool（`strategy_list`・`strategy_check`・`strategy_preview`・`strategy_details`・`qql_run`・`qql_examples`）だけを出し、`install`・`update`・`rollback`・`start`・`stop`・`strategy_save` は出さず、名前で呼ばれても実行しない。Strategyのtoolは動いているService（`quantsdig start`）を使う。`--read-only` なしの `quantsdig mcp` も `install`・`update` は出さない（渡されたディレクトリのbinaryを実行するため）。AIからこの2つを使うときだけ `quantsdig mcp --with-install` を登録する。

登録するcommandは、`update` で版が替わっても同じものを指すよう、`current` から引く形にする（`releases/<版>/quantsdig` を直接書くと、その版が消えたときに起動しなくなる）。ChatGPTのデスクトップアプリ（とCodex）では、設定の「MCP servers」で「STDIO」を選んで同じcommandを入れるか、`~/.codex/config.toml` に次を書く（`<user>` は自分のユーザー名）。

```toml
[mcp_servers.qrp]
command = "/bin/sh"
args = ["-c", "exec \"$QUANTSDIG_HOME/releases/$(cat \"$QUANTSDIG_HOME/current\")/quantsdig\" mcp --read-only"]
env = { QUANTSDIG_HOME = "/Users/<user>/.qrp-rs" }
```

上のTOMLの例は、macOSとLinux向け（`/bin/sh` と `$QUANTSDIG_HOME/current` を使う）。Windowsでは、この例は使えない。Windowsでは、`current` から引く形にならず、その時の版の `releases\<版>\quantsdig.exe` を直接指す設定になるので、`update` で版が替わったら、画面（データ設定→AIにつなぐ（MCP））の設定をコピーし直す。

画面の「データ設定」→「AIにつなぐ（MCP）」に、この環境の値を入れた設定（JSONとTOML）があり、コピーして貼れる。`QUANTSDIG_PORT` は要らない（portは `QUANTSDIG_HOME` の `run/service.pid` から引く）。Claude Desktopなら `claude_desktop_config.json` の `mcpServers` に同じ `command`・`args`・`env` を書く。

## 実装の構成

**この開発について**: このリポジトリは、AI（Claude・ChatGPT・Codex など）を使って開発している（この製品に MCP でつなぐ AI とは別の話で、後者は取説の「AI に頼む」に書いてある）。企画・優先順位・公開の可否・リリースの希望の時期は、オーナー（このプロジェクトを決める人）が決める。設計・実装・レビュー・検証は、役割を分けた AI が受け持つ。変更は、検査（`scripts/check.sh`）と、出した人とは別の担当のレビューを通してから取り込み、配る版には、さらに検証担当の確認を行う。文書の「レビュー担当」「検証担当」「開発担当」「計画担当」は、その役割を指し、「ユーザー」はオーナーを指す。仕様の正本は `docs/spec/` で、オーナーが決めた物には「ユーザー決定」「ユーザー指示」などと日付を添え、オーナーが判断を AI に任せて AI が選んだ値は「既定」と書く（[docs/spec/README.md](docs/spec/README.md)）。規範は `AGENTS.md`。本文の「旧Issue N」などの番号は、このファイルの末尾の注のとおり、公開前の非公開の記録の番号である。

実装はCargo workspaceで、`crates/qrp-data`（受領済み応答の取込、Data Planeの保存・公開・読み取り）、`crates/qrp-dsl`（DigScriptの解析・検査・正規形、評価器、母集団判定）、`crates/qrp-engine`（数量エンジン）、`crates/qrp-strategy`（Strategyの定義の検査と数量Preview）、`crates/qrp-cli`（運用のCLI、Service〔HTTP API・画面の配信・Worker〕。コマンド名は `quantsdig` で、前の名前 `qrp` も同じように動く。配布物は `scripts/make-dist.sh` で作る）がある。画面はTypeScript / Reactで `frontend/` にある。実装状態は [docs/spec/README.md](docs/spec/README.md) を参照する。

## 開発時の検査

門は `scripts/check.sh` である（手元で流し、結果をPRに書く。GitHubのCIでは流さない。[verification.md](docs/spec/verification.md#1-toolchain-gate)）。上の前提の道具が入っていれば、cloneしたままで流れる。

```
scripts/check.sh              # 全部。最初に失敗した所で止まる
scripts/check.sh rust         # cargoだけ
scripts/check.sh deps         # 依存の検査だけ（cargo-deny）
scripts/check.sh frontend     # cargoと依存の検査を除く全部（画面・取説・node の検査）
scripts/check.sh handbook     # 取説（docs/handbook/）とリリースノート（docs/release/）の検査だけ
```

どの引数でも最初に、大文字小文字だけ違うパスの組が無いことを確かめる。中身は次のとおり。

- `rust`: `cargo fmt --check`、`cargo clippy --all-targets --all-features -- -D warnings`、配布物と同じ作り（`direct-read` なし）の `cargo clippy -p qrp-cli --all-targets -- -D warnings`、ブラウザ向け（`wasm32-unknown-unknown`）の `qrp-dsl` の clippy（rustc にそのtargetが無い機械では、流さなかったと1行出して進む）、`cargo nextest run`、`--features direct-read` の試験（`accounts::direct::`）。
- `deps`: `cargo deny check`（workspace）と、`desktop/src-tauri`・`examples/*` の各 `Cargo.lock`。cargo-denyが無いと、入れ方を出して失敗する。届け出のデータベースをネットワークから読む。
- `frontend`（と全部）: `frontend/` で、`npm ci`（`node_modules` が無いとき）、`npm run lint`、`npm test`、`npm run build`（取説のbuildを含む）、`npm run handbook`、続けて `scripts/` のnodeの検査（リリースノート、第三者の通知、プロバイダーのkit、利用規約・データの扱いの文書、AIの言葉、合成データの測り）。
- `handbook`: `npm run handbook` とnodeの検査だけ（lint・test・buildは流さない）。

画面だけ、または文書だけを変えたときは、該当の引数だけでもよい。Rust・画面・文書を横断する変更と、PRを出す前は、引数なしで流す。

> 本文・コメントの「旧Issue N」「旧PR N」「旧番号 N」は、このリポジトリを作る前の非公開の追跡の番号です。このリポジトリの同じ番号の Issue・PR を指すものではありません(番号が一致しても、別のものです)。その追跡で未解決だった課題は、公開用に書き直せたものから、このリポジトリの Issue に別の番号で足していきます(番号の対応表は公開しません)。
