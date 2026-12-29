# 検証と資源上限（完了条件）

ここに書く条件を満たさない変更は完了としない。AGENTS.mdの変更クラス表と合わせて使う。

## 1. toolchain gate

全変更で次を実行し、すべて成功しなければならない。

```
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo nextest run
```

testは [cargo-nextest](https://nexte.st/) で流す。nextestはtestを1つずつ別プロセスで、test binaryをまたいで並べて実行するため、test binaryを1つずつ順に実行する `cargo test` より短く終わる（8コアのMac、キャッシュ済みのbuildで各3回、他のbuild・testが動いていない回の比較: `cargo test` 392〜397秒、`cargo nextest run` 223〜261秒。2026-11-03）。nextestが入っていない環境の代わりの経路は置かない。入れ方: macOSは `brew install cargo-nextest`、それ以外は `cargo install --locked cargo-nextest`。

- nextestはdoctestを実行しない。workspaceのdoctestは0件である。doctestは書かない（**既定**。書くなら同じ変更で `scripts/check.sh` に `cargo test --doc` を足す）。
- ブラウザ向け（`wasm32-unknown-unknown`）のbuild（2026-12-18、**既定**）: 式の評価（`qrp-dsl` とそれが使う `qrp-data`）はブラウザ向けにもbuildできる（チャートの線、dsl.md 10章）。`scripts/check.sh` は、流す `rustc` の sysroot（`rustc --print sysroot`）にそのtargetがある機械では `cargo clippy -p qrp-dsl --lib --target wasm32-unknown-unknown -- -D warnings` も流す（入っていない機械では、流さなかったことを1行知らせる。`rust-toolchain.toml` の `targets` に書いてあるので、rustupを通る機械では版を上げても自動で入る。rustupを通らないrustc〔Homebrew〕が先に動く機械では、rustupの側にtargetがあってもそのrustcには無いので、流さない）。ブラウザにはファイルが無いので、`qrp-data` のファイルを読む・書く・写す所と暗号化は、そこでは「使えない」（`Unsupported`・鍵なし）を返す（`fsys.rs`・`sealed_none.rs`）。ほかのtargetの動きは変わらない。
- 配る版のビルドだけで中身が変わるtest（2026-12-26、**既定**）: 配る版は cargo の feature `handed-out` で、`docs/release/shut.json` の機能を塞ぐ（runtime.md 1.11）。この feature を読むtest（`cfg!(feature = "handed-out")`・`shut::HANDED_OUT`）と、塞いだ機能に触れるtest（その `import`・`/api/` の口・assetの名前を本文に持つtest）は、既定の機能のbuildでは塞がないので、片方の分岐しか流れない。`scripts/check.sh` は、既定の `cargo nextest run` のあとに `cargo nextest run -p qrp-cli --features handed-out --bin quantsdig --test setup_api --test strategy_api -E 'test(…) | …'` も流す。全testを2回流すと遅くなるので、名前の一部で選んだtestだけを、それが入る対象（binary自身のtestと2つの `tests/` のfile）だけbuildして流す。HTTPの口を使うfileを丸ごと流す案も測った（Mac、8コア、2026-12-26。`setup_api`・`strategy_api`・`feature_api`・`feature_call_api`・`mcp_strategy` の102本、2回目以降で 約6分、既定の機能で流すのと同じ長さ）ので、目安の「2回目以降で+2分以内」を超え、採らなかった。選ぶ名前の並びから外れて増えたtestに気づけるよう、`crates/qrp-cli/tests/handed_out_tests.rs` が `check.sh` の2回目の行から対象と名前の一部を読み、`crates/qrp-cli/src/` と `tests/` を走査して、feature を読むtestと塞いだ機能に触れるtestが選ばれていなければ落ちる。増える時間はPRの検証に書いた（2回目以降で約15秒）。
- プロセス全体の状態を変えるtest（2026-12-26、**既定**、旧Issue 1902）: 開けるファイルの数の上限（`setrlimit`）やumaskは、1つのプロセスの全threadのものである。`cargo test` はtestをthreadとして1つのプロセスで並べるため、その間に別のtestがファイルを開くと `Too many open files` などで落ちる（nextestはtestごとにプロセスが別なので当たらない）。このようなtestは `crates/qrp-cli/src/alone.rs` の `alone::run`（このtest binaryをそのtest1つだけで子プロセスとして起こす）の中で動かす。今の対象は `open_files` と `home` の1つずつ。panic hookは全体のものなので、testの中で `set_hook` を置かない（失敗の文が消える）。
- peak RSSのgate（3.4）は他のtestと並べて実行する。各testは測る処理を自分の子プロセスで行い、そのプロセスのpeak RSSだけを測るため、並べても値は変わらない（2026-11-03、16GBのMac: 単独の `cargo test` と、全testと並べた `cargo nextest run` で、3つのgateの値の差は1%以内）。

画面を変えた場合は、frontendのlintとtestも実行する（`frontend/` で `npm run lint`、`npm test`、`npm run build`）。

これらは変更した人（またはClaude）が手元で `scripts/check.sh` を実行し（`rust` か `frontend` を渡すとその片方だけ）、結果をPRに書く。失敗したらmergeしない。どの引数でも最初に、大文字小文字だけ違うパスの組と、拡張子を除いた名前が大文字小文字だけ違う ts・tsx・js などの組（`InstrumentsSearch.tsx` と `instrumentsSearch.ts`）が無いことを確かめる（macOS と Windows のファイルシステムは大文字小文字を区別しない。前者は git が1つのファイルに重ね、後者は拡張子を書かない import が取り違えられて tsc が TS1149 で落ちる。2026-12-06 旧番号 1063 で起き、旧番号 1064 で直した）。GitHubのCIでは走らせない（ユーザー決定 2026-10-27: GitHubのCIでなく、ローカルで必要なものだけ走らせる。Actionsの分数を使わない）。GitHubで走るのは、手元に機械がないWindowsだけで、それも手動で起動したときだけである（ユーザー決定 2026-10-28）。workflow `windows`・`desktop` の build・`memory` の Windows の job は、GitHub の標準の Windows 実行機（`windows-latest`）で動く（自前の実行機は使わない。公開側の方針は決め待ち）。`desktop` は、build（dist・検査・installer。ほぼ全部の時間）と、launch（installer を入れて起動して閉じて終了して消す。アプリの窓と 8100 番の Service が要る）の2つの job に分ける。複数のnativeコマンドを並べた段は、途中の失敗で止まるよう終了コードを確かめる。Windowsだけのコード・Windowsのdist・`desktop/` を変えたら、mergeの前に手動で1回流す。例外は週1回のメモリの検査（workflow `memory`、1.1）で、mergeの条件ではない。

空きが足りない時は、試験を始めずに止まる（`scripts/check.sh` の始め、2026-12-26）: 機械の空きが足りないと、試験の `No space left on device`（dist を一時ディレクトリへ写す試験。旧Issue 1568）として現れ、無い不具合を探すことになる（この日2回あった）。そこで `check.sh` は、何かを組む前に、cargo の target を置くボリュームの空きを見て、足りなければ何も流さず「空きが足りない（何GB空き・何GB要る）」と出して終了コード 3 で止まる。要る量は2026-12-26にMac（APFS）で測った値に余裕を足したもの: 空の target での最初の `check.sh rust` は target が 15.4GB になり、ボリュームの空きは最低で 16.1GB 減った（→ 20GB 要る）。組み終わった target での最悪の再実行（いちばん下の crate を変えて全部組み直し、試験を流す）は 1.8GB 増え、空きは最低で 2.1GB 減った（→ 8GB 要る。これは target/debug の 8GB の警告と同じ値）。node のチェック（`frontend`・`handbook`・`deps`）は node_modules 0.1GB とビルドで済むので 2GB。`all` と `rust` は cargo の分を見る。試験は `scripts/check-disk.test.mjs`（偽の `df` と `cargo` を PATH に置き、止まる・進むの両方と終了コードを確かめる）。Windows の自前の runner の `windows`・`desktop` に同じ確認が要るかは 旧Issue 1898 で決める。

依存の検査（`scripts/check.sh deps`、引数なしの `scripts/check.sh` にも入る。2026-11-28、公開前の点検）: [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) で、workspaceと `desktop/src-tauri` の2つの `Cargo.lock` を `deny.toml` に照らす。RustSecの届け出のうち、脆弱性とunsound（依存のどこにあっても）、取り下げられた版（yanked）は1件でもあれば落ちる。保守終了（unmaintained）はQRPが直接使うcrateのときだけ落ちる（他のcrate経由のもの〔arrow経由のchrono、resvg経由のrustybuzz・ttf-parser、Tauri経由のD-Busのcrate〕は移る先の版が無く、止めても直せないため）。例外は理由つきで `ignore` に書く（今は2件: Tauri経由のglib 0.18のunsound。LinuxのGTKだけで、デスクトップ版はWindows向け。もう1件は Tauri の通知・単一起動の部品経由の zbus の RUSTSEC-2026-0724〔D-Bus が止まる〕で、Linux だけ。`desktop/src-tauri` で `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build`（macOS の2つの target も）に zbus が出ないことを 2026-12-27 に確かめた。zbus 5.x に直しは無く〔直しは 6.9.0 以降〕、部品は ^5 を求める。見直す条件は deny.toml の注に書いた）。許諾は `deny.toml` の表にあるもの（どれも寛容な許諾）だけを通し、表にない許諾（コピーレフト・不明）は落ちて、人が決める。例外は理由つきで `deny.toml` に書く（今は `desktop/` の画面部品のMPL-2.0の5つ。crates.ioのものを変えずに使う）。crates.io以外から取る依存も落ちる。届け出のデータベースをネットワークから読むので、つながらない所では `rust`・`frontend`・`handbook` を個別に回す。入れ方: `cargo install --locked cargo-deny`。QRP自身のcrate（`publish = false`）は許諾の欄がまだ無く、検査の対象から外している（公開時の許諾は**未決**）。npmの依存の検査はまだ無い（**未決**）。`examples/` の下で自分の `Cargo.lock` を持つもの（プロバイダーと調べ物の道具。workspaceの外）は、届け出（脆弱性・unsound・yanked・保守終了）だけを同じ `deny.toml` で照らす（2026-12-10。配布物に入る gmo-fx と、持ち主の機械で常駐する ibkr・kabu などに serde_json の届け出と取り下げられた serde_core が残っていたため）。許諾は照らさない（配布物に入るのは gmo-fx だけで、その許諾は配布物の `THIRD-PARTY-NOTICES.txt` に載る）。

同梱の接続の宛先の検査（`scripts/provider-hosts.mjs check` と `provider-hosts.test.mjs`、2026-12-23、失敗の兆し privacy-destination-gap。2026-12-27 に、何を確かめ何を確かめないかを書いた。旧Issue 1505・1921）: `scripts/make-dist.sh` が同梱する各接続（`examples/provider-*`）の宣言 `hosts` と、ソース（`src/*.rs`、`tests.rs` を除く）に文字どおり書かれた `https://`・`wss://` の宛先、本体の宛先（`crates/*/src/*.rs` の最上位の `const … = "https://…"`）が、`docs/legal/privacy.md` の表に載っているかを確かめる。**文書とソースの一致の検査であって、実通信の検査ではない**: 本体は接続の通信先を制限せず（[provider.md](provider.md) §10）、組み立てた URL・設定から読む URL・起動引数 `--base-url`・`--ws-url` の上書きは拾わない。「決めた相手以外へ通信しない」ことの確かめは、次の別の検査（`scripts/provider-egress/check.py`、2026-12-27、旧Issue 1921）が受け持つ。**Linux だけ**で、`scripts/check.sh` には入れていない（接続のビルドと `unshare`・`ip`・`iptables` が要る。Mac・Windows と、それらの無い所では「対象なし」と出して終了コード 2 で終わる。終了コードは `supply-chain.mjs` と同じ: 全部検査して通れば 0、見つかれば 1、検査できなかった物があって見つかった物は無ければ 2〔合格ではない〕）。同梱の各接続を、外へ出られない隔離した場所（`unshare -n -m`。名前の問い合わせは偽の名前サーバーが全部同じ作り物の住所で答えて名前を記録し、外への TCP は全部受け口が取って元の宛先と TLS の相手の名前を記録する）で、テスト用の鍵だけで動かし、読み取りの要求（`hello`・`market.history`・`market.snapshot`・`subscribe`・口座の読み）を1通りずつ出して、問い合わせた名前が `check.py` の `EXPECTED`（決めた宛先。privacy.md の表と宣言の `hosts` との一致も見る）に収まるか、名前でなく住所で直接つないでいないかを見る。実際の取引先・鍵・実データは使わず、何も外へ出ない。`--selftest` は、宣言にない名前と住所への接続を見張りが実際に見つけることを確かめる。**確かめないこと**: 隔離した相手は接続が信頼する証明書を持たないので各経路は最初の接続で止まり、その後に決まる宛先（返事の中身で変わる宛先・リダイレクト）と、要求を出さなかった経路は見えない。本体の通信（privacy.md の別の表）は見ない。実際の宛先を利用者が通信の監視ツールで見る確かめ（privacy.md の「確かめ方」）は残る。`scripts/check.sh` の `handbook`・`frontend`・`all` の node の段に入っていて（`rust`・`deps` には無い）、**workflow は呼ばない**ので、変更した人の手元と、PR を重ねた木のレビュー検査でだけ流れる。接続のソースが無い木（GMO の2つを外した公開側の木）では、宣言の `hosts` だけを見る。流す時期: 接続の宛先を変えた時と、配る版を作る前（[release/README.md](../release/README.md) の手順 6）。接続のソースがある置き場では、`check.sh` が無くても `node scripts/provider-hosts.mjs check` と `node --test scripts/provider-hosts.test.mjs` の2行を手で流す。

依存・秘密情報・第三者素材の検査（`scripts/supply-chain.mjs`、2026-12-26、ソース公開前の点検、旧Issue 1867）: `cargo deny` が見ない物を、`scripts/check.sh deps` の中で `supply-chain.mjs check`（手元だけで動く）が見る。npm の2つの lock（`frontend`・`desktop`）の許諾（配る側は許可の一覧、開発専用は一覧と開発専用の一覧）・取り込み元（`registry.npmjs.org` だけ）・integrity の有無・install script（一覧の外は落ちる）・禁止の依存。lock の差分（`origin/main` との merge base と比べ、新しい名前を知らせ、一覧の外の取り込み元・禁止の依存・新しい install script は落ちる。Rust の lock も取り込み元と禁止の依存）。追跡中のファイルの秘密情報（鍵・トークン・秘密鍵の形。値は表示しない）。追跡中の画像・表・ページ（拡張子は `scripts/supply-chain-policy.json`）が、第三者素材の表（`docs/legal/third-party-assets.md`。列 `パス`〔glob〕と `台帳ID`〔台帳の ID か `own`〕を持つ Markdown の表。どの行も追跡中のファイルに当たること）に行を持つこと。例外の台帳（`scripts/supply-chain-policy.json` の `exceptions`。理由・担当・期限つき、1件ずつ。`deny.toml` の `ignore` の ID は台帳にも要り、期限切れは落ちる）。各検査の結果は4つに分ける: PASS・FAIL（見つけた）・STALE（使った注意情報の一覧が `stale` の日数より古い）・UNABLE（検査できなかった。一覧が無い・取れない・base が無い・道具が動かない）。終了コードは、すべて PASS なら 0、FAIL があれば 1、FAIL が無く STALE か UNABLE があれば 2（合格ではない）。公開の注意情報との照合は `supply-chain.mjs daily`（`weekly` も同じ）: Rust は `cargo deny` の RustSec、npm は OSV の npm の一覧（zip を手元に置く）を手元で照合する（依存の名前・lock は外へ送らない。`--fetch` を付けた時だけ公開の一覧を取る）。結果と、検査ごとの最後に成功した日時（`last_success`）・使った一覧の取得日と版は、`~/.qrp-supply-chain/state.json`（`--state` で変更）と、画面に出す表に残る。リリースの確認表 SEC-03 は、この表と `last_success` を写す。毎晩の実行の形（2026-12-26、オーナーの返事: 夜、就寝前に対応を判断し、朝は結果を確認する）: 機械の daily job が21時ごろに `scripts/supply-chain-daily.sh` を起動する（機械が忙しければ最大15分待ち、`supply-chain.mjs daily --fetch` を動かす。ログは `~/.qrp-supply-chain/last-run.log`）。所要は取得込みで約2分（取得なしの照合は約20秒、実測 2026-12-26）。前回の報告に無い物（新しい違反・件数や重さが増えた違反・その日に STALE か UNABLE になった検査）があれば、判断用の短いまとめ `~/.qrp-supply-chain/summary.md`（深刻度・件数・配る物か開発専用か・直る版。最後に成功した日時と一覧の版つき）を書いて最後の行に `notify: yes` と出し、無い夜は `notify: no` で何も書かない（STALE・UNABLE は同じ日に1回だけ新しい物として数える）。22時までのまとめは、この `summary.md` を見て人が作る。止める・止めないはオーナーが決め、夜のうちの対応・レビュー・入れ替えは普段の決まりに従う。何も書かない夜と、動かなかった夜の見分け: 毎回の実行は、状態ファイルの隣に心拍 `run.json`（開始・終了の時刻、終了コード、検査ごとの状態）を残す。`supply-chain.mjs status` が、心拍と状態を読んで、前回の実行が30時間以内に終わっていること・終わらずに落ちていないこと・検査できない（UNABLE）か古い（STALE）検査がないこと・どの検査も48時間以内に PASS していることを確かめ、どれかが外れれば `NOT OK` と理由（実行されたことがない=登録忘れ、30時間以上前=前の晩に動かなかった〔機械が寝ていた・止まっていた・job が死んだ〕、始まって終わっていない=途中で落ちた、取得に失敗した=検査できない）を出して終了コード 2 になる。リリースの確認表 SEC-03 は、`status` の出力と `last_success` を写す。毎晩の実行は、始める前に前の晩の心拍を見て、前の晩に動かなかった・終わらなかったなら、検査 `previous-night`（UNABLE）としてその晩のまとめに載せる（朝7時に `status` を見る予約は7日で切れるので、切れた時にも気づけるようにするため。前の晩に検査できなかった物は、その晩に知らせ済みなので、ここでは繰り返さない）。毎日の起動（launchd）は、この台本の PR のレビューの後に登録する（登録の前にオーナーへ。2026-11-29 の夜間・週次の登録なしの決定に対し、2026-12-26 にオーナーが毎日の照合を可とした）。合成の違反例と正常例で検出と終了コードを試す試験は `scripts/supply-chain.test.mjs`（`check.sh` に含まれる）。

- workflow `windows`: 手動の起動（workflow_dispatch）だけ（`windows.yml` の `on:`。PR では走らない）。Windows専用のコード（`cfg(windows)`）を持つファイル・`scripts/make-dist.ps1`・toolchainが変わったPRは、マージの前に手で起動する。clippy・testのbuild・配布物の導入から停止までを行う（Windows機の runner で動く。2026-12-04 の初回は冷えた状態で28分、同じ版の2回目は1分39秒。ホスト機では約19分。Windows専用のコードを新しいファイルに書いたら、そのファイルを `paths` に足す。
- workflow `desktop`: 手動の起動だけ（`desktop.yml` の `on:`）。`desktop/` が変わったPRは、マージの前に手で起動して、デスクトップアプリのインストーラを作る（[runtime.md](runtime.md) 1.5）。
- workflow `installer-check`: 手動の起動だけ。workflow `desktop` が作ったインストーラを、GitHubのホスト機の Windows（使い捨て）で、指定したリリースの上と、それ自身の上に入れ、画面の既定のボタンで終わること・データを消す画面が出ないこと・入れる前の Strategy と設定が残ることを確かめる（`scripts/installer-check.ps1`。2026-12-16 の実測で約4分）。mergeの条件ではない。流し方は [配布前の操作確認](../release/README.md#2-操作する)。

### 1.1 メモリの検査（2026-11-25）

- **指示**（2026-11-25、miri・sanitizer・cargo-careful 辺りを回すようにする）。以下の組み方は**既定**。
- `scripts/check-memory.sh`（`careful`・`asan`・`miri` を渡すとその1つだけ）。nightly の toolchain と標準ライブラリの作り直しが要り、数分かかるので、`scripts/check.sh` には入れず、mergeの条件にもしない。夜に回すか、unsafe のあるファイルを変えたPRで手で回す。buildは `target/memory` に分ける（ふつうのbuildを作り直させない）。
  - `careful`（[cargo-careful](https://github.com/RalfJung/cargo-careful)）: 標準ライブラリの debug assertion と、unsafe な関数の前提の検査を入れて、全testを流す。
  - `asan`（AddressSanitizer、cargo-careful 経由）: unsafe を持つクレート（`qrp-data`・`qrp-strategy`・`qrp-provider`・`qrp-cli`）のtestを流す。mmapしたファイルを読む道とOSの呼び出しはここで通る。リークは数えない。Previewのpeak RSSのgate（3.4、`preview_peak_rss`）はここでだけ外す（sanitizer自身のメモリで上限を超えるため。ふつうのtestと `careful` では流す）。macOSでは sanitizer のruntimeがnightlyのtoolchainの側にあり、cargo-careful の作るsysrootに無いので、この段だけリンカーへその場所（`-L native=<nightlyのsysroot>/lib/rustlib/<host>/lib`）を渡す。
  - `miri`: 名前が `miri_` で始まるtestだけを流す。Miri はファイルのmmapとOSの呼び出しを実行できないので、当てられるのは値のバイト列への読み替え（`area.rs` の `le_bytes`）と先読みの番地の計算（`facts.rs` の `prefetch`）だけ。unsafe を足したら、Miri で動かせるものには `miri_…` のtestを足す。
- `QRP_MEMORY_JOBS=<n>` で同時に流すtestの数を絞れる。低い優先度（background QoS）でほかの処理と並べて回す機械では、プロセスを起動して数秒待つtestが負荷だけで時間切れになることがある（2026-11-25、Macの初回で `the_mock_provider_speaks_to_the_client_over_stdio` が6秒で時間切れ、単独では0.2〜0.4秒）。時間切れの上限は延ばさず、数を絞る。
- 準備（1回）: `rustup toolchain install nightly --component miri --component rust-src`、`cargo +nightly install cargo-careful`。nightly は固定しない（検査の道具で、成果物は作らない）。nightly 側の変更で落ちたら、こちらのコードの問題かどうかを見てから直す。
- unsafe の場所（2026-11-25、48か所）: Windowsのファイル権限・メモリ計測・プロセスへのシグナルなどOSの呼び出し、ファイルのmmapとArrowのbufferへの受け渡し、上の2つ。計算のクレート（`qrp-dsl`・`qrp-engine`・`qrp-feature`・`qrp-qql`）は `#![forbid(unsafe_code)]` で、unsafe を書けない。
- 記録（2026-11-25、Linuxのコンテナ、nightly 1.102.0）: `careful` は全1,324本が通過（約3分）。`asan` は745本のうち744本が通過し、落ちた1本は上のpeak RSSのgate（AddressSanitizerの報告は0件。約6分）。`miri` は `miri_` の2本と `qrp-engine` の97本が通過（約1分）。Macでは未実行。
- Windows専用のunsafe（`cfg(windows)`）は、Linux・Macのこの検査では通らない。workflow `memory` のWindowsのjob（Windows機の runner で動く）が、workflow `windows` と同じtest（鍵のファイルのDACL、空きディスク、peak working set、物理メモリ、位置指定の読み書き）を cargo-careful で流す。Serviceの切り離しと停止（`service.rs` の2か所）はtestでは通らず、workflow `windows` のdistの起動・停止で通るだけ。WindowsのAddressSanitizerは試していない。
- GitHubでの定期実行（**指示** ユーザー 2026-11-25、組み方は**既定**）: workflow `memory`（`.github/workflows/memory.yml`）が手動で動く（公開側のリポジトリには定期実行を置かない）。Linuxは（GitHubのホスト機で）`scripts/check-memory.sh` の `careful`・`asan`・`miri` を別々のjobで、Windowsは上のjob（GitHub の Windows 実行機で）。Linuxのjobは最初に、imageに入っていて検査に使わない物（.NET・Android SDK・GHC・CodeQL）を消して空きを作る（2026-12-20、旧Issue 1568: テストが2,006本に増えた回に、`careful` のbuildでホスト機のディスクの空きが49MBになり、distを一時ディレクトリへ写す試験が `No space left on device` で9本落ちた。前の週の1,804本は通っていた。消す前後の空きと終わりの空きは各jobのlogに出る）。mergeの条件にはしない。どれかが落ちると、題「メモリの検査（workflow memory）が落ちた」のissueを開く（開いたままのものがあれば1行足す）。毎晩にしないのはActionsの分数のため（Windowsは2倍で数える）。Macの夜間のメモリ検査は登録していない（ユーザー決定 2026-11-29: リリース前に手で流す）。同じ workflow に、週1回の依存の照合の job `supply-chain`（`ubuntu-latest`、`scripts/supply-chain.mjs weekly --fetch`: 公開の注意情報の一覧〔RustSec・OSV の npm〕をホスト機が取って、そこで照合する。依存の名前や lock は GitHub の外へ出ない。`cargo deny` を入れるだけでワークスペースはビルドしないので、ディスクは 旧Issue 1568 の時のように埋まらない見込み〔実測は初回の実行の後〕）を足した（2026-12-26、旧Issue 1867）。見つけた物・検査できなかった物・一覧が古い物があれば、この job が落ち（終了コード 1 か 2）、report の job が、題「依存の照合（workflow memory の supply-chain）が落ちた」の issue（メモリの検査の issue とは別）を開く。Macの毎晩の照合（`scripts/supply-chain-daily.sh`、21時）とは別の、外からのもう1つの確認である。記録（2026-11-25、1回目、手動、`1e91281b`）: 4つのjobすべて通過。`careful` 13分・`asan` 13分・`miri` 6分・Windows 6分（Windowsは2倍で数えて12分相当）で、1回あたり約44分相当、週1回で月に約190〜220分相当。始めから終わりまでは13分。
- workflow の権限と入力（ソース公開前の点検、2026-12-26・旧Issue 1854）: `.github/workflows/` のどの workflow も、先頭に `permissions:`（段の token が何をしてよいか）を書く。書かないと token はリポジトリの既定の権限（読み書き）になりうる。今は全部 `contents: read`（`installer-check` は読むだけ、`memory` はさらに `issues: write`）。他のリポジトリの Action（`actions/checkout` など）は、そのリポジトリが付け替えられる tag（`@v4`）でなく commit の SHA で指し、版は行末のコメントに書く（`uses: actions/checkout@<40桁>  # v4.4.0`。同じリポジトリの `./.github/actions/…` は除く）。起動した人が選ぶ値（ブランチ名・タグ名 `github.ref_name`・`github.head_ref`、入力 `inputs.*`、`github.event.*`、`github.actor`）は、段のスクリプト（`run:`）の中へ `${{ }}` で貼らず、`env:` で渡して環境変数から読む（名前に引用符が入ると、スクリプトが変わるため）。この3つは `crates/qrp-cli/tests/workflow_rules.rs` が、`.github/workflows/*.yml` を全部読んで確かめる（`cargo nextest run` に含まれ、書き忘れると落ちる）。公開側のリポジトリの設定（Workflow permissions を Read-only、fork からの実行の承認）は、公開の手順書に書く。

### 1.2 先読みしないことの検査と証明（2026-11-27）

- **指示**（2026-11-27、Lean 4 などの検証をやれないか、という要望。金融かつAIなので安心材料は多いほどよい。PIT 保証。進め方は段1から順に3段とも）。以下の組み方は**既定**。
- 言うこと（PIT、point in time）: 式のある足（日）の値は、その足までの入力だけで決まる。それより後の入力をどう変えても変わらない。
- 2つの手段を組にする。証明は式の言語の**決まり**について、検査は動いている**実装**について言う。片方だけでは「証明した模型と実装が違う」「検査した場合の外に穴がある」が残る。
  - 検査（実装）: `crates/qrp-dsl/tests/pit.rs`（為替の足の式）と `pit_days.rs`（日本株の日足の式）。無作為に作った式と合成の値で、後の足・行を切り落としても置き換えても、値と理由が変わらないことを確かめる（[dsl.md](dsl.md)）。`scripts/check.sh` に入っている。
  - 証明（決まり）: `proofs/pit/`（Lean 4）。式の形（`Expr`: field、定数、同じ足の値の関数、その足までの値の関数）を定義し、次を証明している。
    - `Expr.pit`: 先を読む形（`lead`）を含まない式は、入力が足 t まで同じなら、足 t の値が同じ。値の型は何でもよいので、数の丸めに依らない。
    - `Expr.lead_reads_a_later_bar`: `lead` は実際に後の足を読む（上の定理が空でないこと）。
    - `pit_frames`: 長い足を読む式は、終わった長い足だけが同じなら値が同じ（まだ作られている長い足は届かない）。
    - `pit_minutes_engine`: 足を分足から作るところまで下りて、足 t の終わりより前の分足が同じなら、足 t の値が同じ。長い足の「終わった本数」は実装と同じ数え方（`ended`）で書き、仮定は「primaryの足が時刻の順」だけ。
    - `points_pit`・`bar_add_le_of_mem_points`・`pointsOfPast_eq`（山谷、`QrpPit/Swing.lean`）: 「足 c が山かどうか」は後の k 本を読む定義だが、足 t で分かっている点は足 t までの高値・安値だけで決まり、点はその足の k 本あとより前には現れない。確定の規則と交互に残す規則は実装（`Swings::step`）を写したもの。覚えておく点の数の上限と、確定していない先端（`swing_open`）は模型に入れていない。
  - 2つをつなぐ表: `proofs/pit/functions.tsv` が、DigScriptの関数67個それぞれを `Expr` の形に対応させる。test `crates/qrp-dsl/tests/proofs_table.rs` が、行のない関数と、証明の対象でない形を落とす。関数を足すときは、その関数がどの形か（後の足を読まないか）を決めてこの表に書く。
  - 突き合わせ（2026-11-27）: `proofs/pit/QrpPit/Functions.lean` に関数の中身を模型の式として書き（`lag`・`difference`・窓の合計と最小最大・`cumulative_*`・`bars_since`・`value_when`〔nth〕・`min_since`/`max_since`・`swing_price`/`swing_side`/`swing_bars`、入れ子3つ。計20式、`cases_pass`: どれも `Expr.pit` の検査を通る）、Lean がその定義から整数の足160本の値を計算して `proofs/pit/oracle.tsv` に書く。test `crates/qrp-dsl/tests/proofs_oracle.rs`（`scripts/check.sh` に入る）が、同じ足を実装に渡し、値と「分からない」の位置がすべて同じであることを確かめる。整数なので浮動小数点でも厳密に一致する。`oracle.tsv` が今の模型の出力であることは `scripts/check-proofs.sh` が確かめる。
- 言わないこと: 実装が模型と同じであること自体は証明していない（上の検査と表で確かめている）。データが後から直される種類の先読み（訂正された決算など）は、式の外の話で、ここには入らない。成績については何も言わない。
- 回し方: `scripts/check-proofs.sh`（`lake build` のあと、各定理が依っている公理を出し、`sorry` や標準でない公理があれば落とす）。Lean 4 の版は `proofs/pit/lean-toolchain`。`scripts/check.sh` には入れない（証明は `proofs/` を変えたときだけ変わる）。mergeの条件にもしない。GitHubのworkflow `proofs` は手動起動（workflow_dispatch）だけで、自動では動かない（AGENTS.md 6章の決まり「GitHubのCIは手動起動のみ」に合わせる。Leanは公式の配布物をSHA-256で確かめて使う）。`proofs/` を変えたPRは、出す側が `scripts/check-proofs.sh` を回して結果をPRに書く。
- 記録（2026-11-27、Linuxのコンテナ、Lean 4.26.0）: 11の定理すべてが通り、依っている公理は `propext` と `Quot.sound` だけ（Leanの標準）。`sorry` を1つ足すと `scripts/check-proofs.sh` は落ちる。Mathlibは使っていない。

### 1.3 Python を使う試験が、どこで走るか（2026-12-26）

プロバイダー開発キット（`scripts/provider-kit.mjs`）の Python の道具（`conformance.py`・`story_check.py`・`pit_check.py`）と、見本のプロバイダー（`mock_provider.py`・テンプレート・系列の見本）を子プロセスにする試験が、どの環境で走り、どこで走らないか（コードで確かめた）。GitHub の workflow に、プルリクエストや push で自動に走るものは無い（`windows` ほか全部が手動、`memory` だけ週1の定期）。Linux の GitHub 実行は無く、Linux と Mac は手元の `scripts/check.sh`（`cargo nextest run`）が唯一の実行。

| 試験 | 何を走らせるか | Mac・Linux の `check.sh` | workflow `windows`（手動） |
|---|---|---|---|
| `qrp-cli/tests/kit_tools.rs`（6件）・`pit_check.rs`（4件） | キットの道具3つを、mock と見本に対して。検査器が送る版の範囲と本体の `SUPPORTED` の一致、本体がつなぐ提供元（0.1 だけ・0.2 だけ・データだけ・同梱の synth-fx）を落とさないこと、重ならない相手と `rules` の無い注文の提供元を落とすこと（`examples/provider-mock/conformance_peers_test.py`、旧Issue 1838） | 走る | 走る（「run the tests that start a Python」） |
| `qrp-cli/src/fx_live/through_test.rs`（15件） | 偽のプロバイダー（Python）から1分足まで | 走る | 走る（「run the tests that start a Python」） |
| `qrp-cli/src/provider_data/story_test.rs`・`story_restart_test.rs`（計8件） | 系列の見本を、本体の取り込みを通して | 走る | 走る（「run the tests that start a Python」） |
| `qrp-provider/tests/session_stdio.rs`（5件） | mock・テンプレートを標準入出力で、クライアントの側を | 走る | 走る（「run the tests that start a Python」） |
| `qrp-provider/tests/session.rs`（15件）・`manager.rs`（24件） | 試験の中の偽のプロバイダーを Unix ドメインソケットで | 走る | **コンパイルもしない**（`#![cfg(unix)]`。クレートの `Conn::Uds` が `cfg(unix)` のため外せない。Python は使わない） |

- Python を使う上の試験は、探す名前が OS で違う。Mac・Linux は `python3`、Windows は `python`、`py -3`、`python3` の順に `--version` を見て、**3.9 以上**（手引きの下限。AI.md・テンプレートの `needs`）の最初のものを使う。Windows の `python3` は Store の入口で、使えない。
- 3.9 以上の Python を起動できない環境では、これらの試験は**いつも失敗**する（以前は `return` で黙って通っていた）。飛ばす印の環境変数は置かない（緑なのに何も見ていない実行を作れてしまうため）。
- workflow `windows` の先頭の step「Which Python」が、runner の `python`・`py -3` の版を出す。その後の step「find a Python 3.9 or later」が、`python`、`py -3`、決まった置き場（`C:\Python314` など、利用者ごとの導入で PATH に入っていない物）の順に 3.9 以上を探し、見つけた物のフォルダを以降の step の PATH の先頭に足す（無ければこの step が失敗し、試験は飛ばさない）。Python を使う試験は step「run the tests that start a Python」が走らせる。

## 2. 計算結果のtest

計算結果に影響する変更（評価・数量・母集団・取込）は、変えた規則ごとのtestで確かめる。次のユーザー決定は、それぞれ次のtestで確かめる。

- **ユーザー決定 2026-10-22: 保有銘柄のExit入力が欠けた日はExitなしとして保有を続け、欠けた日と銘柄を警告に出す。上場廃止なら持ち続ける**（[quantity-engine.md](quantity-engine.md#46-欠損と停止)）。その日は `unknown_exits` に記録する。testで確かめる: 保有中にExitがNULLの日があっても保有を続けて警告を記録し、後のExitで通常どおり売る。保留注文はその日そのまま持ち越す。その日を最終日とする試算（日次バッチの今日の判断）の判断の行が、長い期間の試算の最終日と一致する。列の日ループと1セルずつの判断が同じ結果になる。
- **ユーザー決定 2026-10-22（1銘柄が計算できない日は、Strategy 全体を止めずに、その銘柄だけ見送る）: 計算できない銘柄はその日は買わず、Exitもしない。件数を警告に出す。rankは分からない銘柄を除いて順位を付ける（`top_n` と同じ、`INCOMPLETE_MEMBERSHIP` で止めない）**（[strategy.md](strategy.md#43-資格と候補)、[dsl.md](dsl.md#6-欠損理由)）。その銘柄は `unknown_cells` に記録する。testで確かめる: 値の動かない銘柄を含むBollinger型の式で試算が止まらず、その銘柄を見送って記録する。1件の値が欠けた日の `rank` が残りの銘柄に順位を付ける。その日を最終日とする当日の判断の行が、長い期間の試算の最終日と一致する。列の日ループと1セルずつの判断が同じ結果になる。

## 3. 資源上限

### 3.1 メモリ（ユーザー決定）

- **1プロセスのpeak RSS ≤ 500MB**。500MBは500×10^6バイトとして判定する（**既定**）。peak RSSはLinuxでは `/proc/self/status` の `VmHWM`、macOSでは peak footprint（`proc_pid_rusage` の `ri_lifetime_max_phys_footprint`。2026-11-14から）、その他のUnixでは `getrusage`、Windowsでは peak working set で測る（`qrp_data::peak_rss`）。
- **macOSでは footprint の peak ≤ 500MB を上限とし、max RSS は調べるきっかけにする**（2026-10-26 ユーザー決定。選んだ案は「footprint 500MB を上限にし、max RSS が 500MB を超えたら調べる」）。max RSS が 500MB を超えても上限超えではないが、そのときは理由を調べて記録する。理由: macOSのRSSは、mallocが解放して「再利用可」とOSに伝えたページも数える。事実: 2026-10-26 Mac実測（s1 の portfolio を1つのServiceで20回流した）で、footprint の peak は 93MB で一定、max RSS は窓を変えると 404MB まで上がった。上がった分は MALLOC_SMALL の空きページ（72→139MB）で、`malloc_zone_pressure_relief` で返せたのは0だった（#99）。
  - 記録（2026-11-06、s-momentum の Feature 18本、max RSS 620MB・footprint 429MB）: 上限超えではない（footprint 429MB ≤ 500MB）。max RSS が上がった理由は上と同じ、mallocの空きページである。Mac実測（`kind: feature`、18特徴〔s-momentum の `SIG`〕、期間2022-11-07〜2024-07-31、5,026銘柄・1,807,000行、本番の写しを `QRP_HOME` にした別Service、binaryは本番の 4a45a82）: 1つのServiceで6回流す（screenあり・なし×horizon 1・5・20）と max RSS 603MB・footprint 429MB（元の620MB・429MBを再現）。終わった直後の `vmmap -summary` は、MALLOC_SMALL（empty）が確保452MBに対し dirty 9MB、DefaultMallocZone が resident 468MB に対し割り当て済み 176KB で、解放されたページが residentに残っているだけだった。footprint の中身は、`explain`（`search` に展開した式）の `held_mb` と窓の分である: 特徴1本 held 30MB→footprint 67MB、9本 107MB→176MB、18本 233MB→404MB、20本 281MB→413MB（1回、20本は18本に `p200`・`h200`・`p240`・`h240` を足した）。held の大半は式の履歴（`lane_states` のセル数×銘柄数×24B。18本は約1,900セル）で、残り（約130〜160MB）は窓の評価の式のbuffer。
  - 測り方（macOS、手動）: 測るコマンドを `/usr/bin/time -l` で起動し、終わったときに出る `peak memory footprint` と `maximum resident set size` を読む。
  - footprint は、2026-11-14から `qrp_data::peak_rss::peak_rss_bytes` が macOS で返す値になった（`proc_pid_rusage` の `ri_lifetime_max_phys_footprint`）。gateのテスト、Serviceの処理ごとのログの `peak_rss_bytes` は、macOSでは footprint の peak である（ユーザー依頼 2026-11-14: 解放済みの分は数えない）。max RSS は自動では測らなくなったので、調べるときは、上の測り方（`/usr/bin/time -l`）で手動で読む。
  - Linuxには footprint がないので、peak RSS ≤ 500MB を上限とする（gateはこれ）。Linux・macOS以外も peak RSS を上限とする。
  - Windowsでは peak working set（`K32GetProcessMemoryInfo` の `PeakWorkingSetSize`、物理メモリに同時に載った量の最大）を peak RSS として測り、≤ 500MB を上限とする（**既定** 2026-10-27。windows-sysはユーザー決定 2026-10-27）。commit charge の peak（`PeakPagefileUsage`）は参考値で、上限には使わない。
- 計測対象: 約4,400銘柄×250営業日のStrategy Preview。その処理を行う全プロセスを個別に測る。
- **為替の試算・値を振る試算は、1実行単位（重い処理の中で動くスレッド1本）が持つメモリ ≤ 512MB**（ユーザー決定 2026-12-17: 1実行ユニットあたり512MB程度）。単位の数を掛けた合計には天井を付けない（8単位なら約4GBまで。搭載メモリの量は読まない）。次の項の process 全体の上限（`memory-limit-mb`）は、日本株の重い処理が同時に流す追加の仕事の予約だけに効き、為替の試算・値を振る試算はその外にある（数えない）。判定の測り方: 部屋を1つにして（`QRP_ROOMS=1`。動くスレッドが1本）その問い合わせを流した時の、プロセスの無名メモリの最大で見る（流す前から持っている分を含む）。数えるのは**無名メモリ**（プログラムが確保した分）で、macOS は footprint、Windows は private（commit）、Linux は `RssAnon` で見る。Data Plane のファイルを mmap したページは数えない（OS がいつでも手放せる。Linux の RSS と Windows の working set には載るので、それらの値は上限の判定に使わない）。**既定**（測る値の選び方）: 実測 2026-12-18、1分足20年の1通りの試算（スレッド1本。上の測り方の例）で、Mac は footprint 375MB に対し RSS 838MB、Windows は private 274MB、Linux は無名 271MB に対しファイルのページ 491MB。コードの見積もりの枠は単位1つにつき 450MB のまま（`fx_search::HELD_BYTES`。見積もりが数えない作業分の余白）で、超える問い合わせは `QQL_TOO_LARGE` で断る。区切って進める値振りは、スレッド1本が区切り1つぶんの列しか持たないので、空いている部屋の数だけスレッドを使う（合計で絞らない）。日本株の重い処理（Strategy Preview・検索）は上の 500MB のまま（測ってから決める）。
- **プロセスのメモリの上限は設定で選ぶ**（ユーザー決定 2026-11-22: ゆるくしてもよい、設定で選べるようにする。2GBは今どきなら軽め）: Serviceのprocess全体の上限は、homeのfile `memory-limit-mb`（MBの整数1行。Serviceの起動時に読む）の値、なければ**既定**で「2,000MBと物理メモリの4分の1の小さい方」（物理メモリが分からない機械〔Linux・macOS・Windows以外〕は下限）とし、下限は 重い処理の同時数3 × 500MB ＝ 1,500MB（`qrp_data::memory`）。**1つの重い処理が単独で持つ上限は500MBのまま**で、gateもこれを測る。上限から 3 × 500MB を引いた残りは、1つの重い処理が同時に流す追加の仕事（QQL `instruments` の `variants` の2つ目以降の案）がprocess全体で予約して使う（**既定**: 予約は見積もりで行い、実行時の空きメモリは見ない。案1つは 銘柄数 × 40KB と見積もる〔Mac実測 2026-11-22、約4,400銘柄で案1つあたり最大約165MB〕）。上限は同時に流す数だけを変え、計算の結果を変えない（testで守る: `crates/qrp-qql/tests/instruments.rs` の `variants_on_free_rooms_give_the_answer_of_one_after_another`）。 gate（`preview_peak_rss` など）は今までどおり、1つの処理を1プロセスで流して500MB以下を確かめる（上限の設定によらない。gateのprocessは追加の仕事を予約しない形の処理だけを測る）。`default_limit`・`reserve` の規則は `crates/qrp-data/src/memory.rs` のtest。
- 並列数の上限は論理CPU数 − 1 とする（2026-11-14に「4」から変更。`QRP_ROOMS` で上書き）。重い処理は同時に3つまで動き、始めて終わっていないものは4つまで（同日、ユーザー決定）。Serviceの最悪（4つが状態を持つ）は、Mac実測のN=4同時（約524MB）を当てると500MBを少し超えうる（**推測**。実測は重い処理を同時に流した値で、1つのServiceの最悪をそのまま測ったものではない）。500MBに根拠がないとのユーザー判断により失格にはせず、上の判定とgateは従来どおり1つのPreviewのprocessを測る。実行時の空きメモリ確認は行わない。詳細は [runtime.md](runtime.md#3-並列数と資源)。
- **既定**: 計測するStrategyは、2.3のRSI系Strategy（250営業日）とする。

参考の事実（2026-10-20時点）: 本番の正規化データはParquetで約40MB（うち `daily_market` 約27MB）。全期間の終値1列をf64で持つと約43MB。

### 3.2 保存容量

- **既定**: 派生データ（Previewの一時領域、その他のcache。派生storeを除く）の合計は、正規化データ（Data Plane）の容量の**2倍以下**とする。現在の規模では約80MB。
  - ユーザー決定（2026-10-22）: 派生store（[data.md](data.md#48-派生store前置状態のartifact)）はバイト数の上限を持たない（それまでの既定〔2026-10-21、P6〕はData Planeの1倍以下）。保存した式から届くノードは大きさに関係なく残し、届かなくなったノードは30日後に消し、data rootの下の空きディスクが下限（既定10GB）を下回ったら新しい状態を書かない。大きさは `status`・`doctor` が示す。記録（2026-10-21）: 4,400銘柄でStrategy 5本の派生storeは、5年（Data Plane 611MB）で46MB、10年（1.22GB）で91MB。
- ログは合計100MBを上限とし、古いものから消す（既定、ユーザー一任 2026-10-20）。

### 3.3 設計の原則

- 保存済みのデータ（Data Plane）は、後段がそのまま扱える形で保存し、後段はそれをそのまま使う。読み込んでメモリ上に集め直す・組み立て直す・別の形へ変換して複製することをしない（ユーザー決定 2026-10-20）。設計・実装のたびに、保存済みデータをそのまま使えないかを確かめる。
- **既定**: 保存形式は、後段がファイルをmemory mapして列をそのまま参照できる形（例: 非圧縮のArrow IPC、銘柄×日の列配列）にする。
  - **既定**: 日次の追加は追記専用のセグメントに書く。Data Planeの銘柄別のrelationは暦月ごとに1つのセグメントとし、月をまたいで結合しない。日付だけのrelationは1 relationあたり20を超えたら1つに結合する（[data.md](data.md#3-出力data-planeのrelation)、2026-10-21）。後段はセグメントをそのまま参照する。
- 同じデータをメモリにもディスクにも二重に持たない。1つの要求の中で同じ列を2回読まない。
- cacheはバイト数で上限を決める。変わり得る銘柄集合や要求ごとの集合をcacheのkeyにしない。
- 生成・Previewは出た分から書き出し、期間全体の中間結果を溜めない。
- **既定**（2026-10-21、P8）: 長い期間のバッチ（DigScript評価、Strategy Previewの日ループ）は暦月の窓ごとに読み（[data.md](data.md#3-出力data-planeのrelation)、[dsl.md](dsl.md#7-評価)）、peak RSSを期間の長さではなく窓の大きさで抑える。窓の大きさはバイトの予算 W（`qrp_data::WINDOW_BYTES`、既定192MiB = 201,326,592バイト）から暦月の単位で決める。
  - 1銘柄・1観測日あたりの費用を128バイト（`WINDOW_BYTES_PER_CELL`。評価と日ループが触れる銘柄別relationの列のページ約40バイト、横断関数の行列とuniverse、日ループのroleと候補資格のblock）、1か月を最大23観測日として、1つの窓の月数を M = max(1, ⌊W ÷ (銘柄数 × 23 × 128)⌋) とする。4,400銘柄ではM = 15か月。
  - 窓は暦月0（0年1月）から数えたMか月ごとの区切りとし、期間の開始日によらない（どの要求でも同じ月の区切りになる。前置状態のArtifactが区切りの日の状態を保存できるように）。期間全体がMか月以内なら区切らずに1つの窓とする（短い期間を区切りで2つに分けない）。
  - Strategy Previewの一時領域のroleと候補資格の列ファイルは、試算の期間をこの規則で分けたblockの並びで書き（評価の窓が期間を別の日で分けても、値はその日のblockの位置に書く。[strategy.md](strategy.md#6-保存とapi既定)）、日ループもblockごとに、そのblockの月のファイルとroleのblockだけをmapして進む。
  - 予算の選び方: 10年×4,400銘柄の `case_b` で予算を変えて測った（P8の途中のbuild、release、Linux x86_64）。96MiB: 18窓・peak RSS 47MB・2.2〜2.5s、192MiB: 8窓・89MB・2.0〜2.1s、384MiB: 5窓・170MB・2.1〜2.2s、768MiB: 3窓・322MB・2.3〜2.7s。予算を小さくすると窓ごとの固定費（ファイルのmapと見出しの読込、universe、状態の受け渡し）が増え、大きくすると触れるページが増えてCPUのcacheに乗りにくくなる。192MiBは所要時間が最も短く、500MBの上限（3.1）に十分な余裕がある。

### 3.4 計測gate

- 3.1と3.2は計測scriptで自動計測し、上限を超えたら失敗とする。失敗はblockingである。
- 計算結果に影響する変更（評価・数量・母集団・取込）と、メモリ・保存の扱いを変える変更で実行する。
- **既定**: 本番データのコピーはリポジトリに置けないため、gateのテストでは約4,400銘柄×600営業日の合成データで計測し、本番のコピーでの計測はmerge前にscriptで行い、結果をPRに記録する。
- 現在のgate（`cargo nextest run` に含む。測るのは peak RSS で、macOSでは peak footprint）: `crates/qrp-data/tests/read_path_peak_rss.rs` が4,400銘柄×250営業日の合成日足を取り込み、別プロセスで全銘柄・全期間の `daily_market` と `daily_adjustment` を読んで `adj_close` まで計算し、そのプロセスのpeak RSSが上限以下であることを確かめる。`crates/qrp-strategy/tests/preview_peak_rss.rs` が4,400銘柄×251営業日の合成日足と毎日の分類行を取り込み、別プロセスで、Entryが `wilder_mean` によるRSI型の式（`rank` を含む）、Exitが前日比のStrategyを250営業日・全銘柄についてPreviewし（一時領域への書き出しを含む）、続けて画面と同じ読み出し（詳細表5種の先頭ページと判断の最終ページ、1銘柄の判断・約定・価格）を行い、そのプロセスのpeak RSSが上限以下であることを確かめる。同じ式の全銘柄・全期間のDigScript評価はこのPreviewに含まれるため、DigScript評価だけの計測は別に持たない（既定）。同じtestが、parameterが違う8つの組の試算（`preview_window_sets`、QQL portfolioのgridの形）を、部屋7のjobの中で、組の日送りを1つずつ流した場合と空き部屋で同時に流した場合の両方で測り、どちらもpeak RSSが上限以下であることを確かめる（組の日送りを同時に流すのは、blockの列の見積もりが128MBに収まる数までで、価格のmapは組の間で共有する。組ごとの結果が1つずつ流した結果と同じことは `crates/qrp-strategy/tests/rolling.rs`。横断面の関数〔`rank`・`top_n`・市場や業種の集計〕の引数の評価と、`rank`・`top_n` の日ごとの順位付けも空き部屋で流し、値が1スレッドのものとbit単位で同じことは `crates/qrp-dsl/tests/eval_many.rs`）。 同じtestが、この4つの試算を、Data Planeを暗号化した形（[data.md 4.14](data.md)）でも流し、peak RSSが上限以下で、約定数・注文数が平文のときと同じことを確かめる（2026-11-28）。
  - 記録（2026-10-20、debug build）: peak RSS 約98MB、Preview 約10秒、約定450件。
  - 記録（2026-10-21、debug build、読み出しを含む）: peak RSS 約98MB（97,652,736バイト）、Preview 約9.2秒、約定450件。
- `crates/qrp-feature/tests/preview_peak_rss.rs` が4,400銘柄×251営業日の合成日足と毎日の分類行を取り込み、別プロセスで画面と同じ順に、Previewの対象候補（銘柄一覧・業種キー・初期銘柄の母集団判定）、`wilder_mean` によるRSIの銘柄Preview（250営業日）、同じRSIの全銘柄の市場平均（`mean`）のPreview、その最終日の選択日の詳細を行い、そのプロセスのpeak RSSが上限以下であることを確かめる（既定。Serviceは同時のFeature Previewを1件ずつ実行するため、1件分の計測でServiceのFeature Previewの上限を確かめる）。
  - 記録（2026-10-20、debug build）: peak RSS 約76MB（75,771,904バイト）、子プロセス 約9.5秒。

### 3.5 速度

**未決**。目標値を決めるまで、速度を完了条件にしない。所要時間は計測して記録だけする。

#### 3.5.1 バッチ性能のbench
`crates/qrp-cli/examples/batch_bench.rs` は、合成Data Planeを取り込み経路（J-Quants形の合成JSONを `Ingest::add_daily_bars`・`add_master` で取り込み、`--publish-every` 営業日ごとにpublish）で作り、次のケースを1つずつ別プロセスで実行して、所要時間とpeak RSSをJSONで標準出力に出す。toolchain gateのtestには含まない。
- `case_b`: Case B相当のStrategy Preview 1回（Entry `linear_score(rolling_mean(100*wilder_mean(stock.close,$Day,start=<暦の初日>),3),30,70)`、閾値0.4、Exit `pct_change(stock.close,1)<-0.02`、`$Day`=2）。
- `feature`: 同じRSIのFeature Preview（1銘柄）。
- `sweep`: `--sets` 個のset（`$Day`=2,5,8,…）を1つの掃引（`qrp_strategy::preview_sets`。Serviceが `parameter_sets` を受けたときと同じ）として試算する。runごとの `ms` はそのsetの開始（日ループの前）から終わりまで、`shared_ms` は最初のsetの開始まで（universe・全setのroleの評価・候補資格）。
- `strategies`: Entryが同じでExitが違うStrategy 5本を順にPreview。
- `strategies_shared`（2026-10-21、P10）: `strategies` の5本を1つの掃引（`preview_sets`）として試算する。Serviceが複数のStrategyを1要求で受けたときの形で、5本のExitは別のノード、Entryは共有になる。
- `floor`（2026-10-21、P10で全体へ広げた）: 設計8章の下限 T_floor を、この合成Data Planeだけを前提にした手書きの1 threadのkernel（`crates/qrp-cli/examples/batch_bench/floor.rs`）で測る。`case_b`・`sweep`・`strategies` の3つの形（1 set、`--sets` 個のset、Exit違いの5本）ごとに、評価の窓（areaのblock）の順に、`read`（全セルの終値を1回、銘柄ごとに並べて読む）・`population`（分類の列と、universe・候補資格の規則をセルごとに1回。`qualification.bin` とEntryのadmissionになる）・`nodes`（正規形の違うノードを1セル1回。Exitの比較と、`$Day` ごとのwilder・`100*`・rolling_mean(3)・linear_scoreを最大8周期ぶん横に並べて銘柄ごとに1回の走査）・`write`（違うroleのファイルと `qualification.bin` を1回、areaの並びで書く。同じroleを持つsetはlink）・`day_loop`（setごとに、blockの全セルの判断byteとscoreを銘柄ごとに1回の走査で日ごとに並べ、日ごとに最小のエンジン: 判断の行の書出し、候補をscoreで並べ替え、保有のExit、翌寄付きの約定〔SELLの後に残りの現金でBUY〕、評価額1回）を別々に計時する。書いたroleのファイルと `qualification.bin` のSHA-256をケースの一時領域と比べ（`floor_same_files`）、下限が製品より少ない仕事をしていないことを確かめる。`floor` と測る対象のケースを一緒に実行すると、summaryの `over_floor` が、ケースごとに 実測/T_floor（1 threadではsetの時間の合計と共有部分、`--lanes` のときは壁時間）と、`QRP_PROFILE` のときは段ごとの比（`read`・`population`・`nodes`・`write`・`day_loop`）を出す。
- `fx_sma`（2026-12-16）: 為替の1分足の移動平均の交差（`rolling_mean(m.close, 20)` と `rolling_mean(m.close, 100)`。上へ抜けたら買い・下へ抜けたら売り、反対へ抜けたら手じまい）を、画面の試算と同じ入口（`qrp_qql::fx_trial::run`、frame `m1`）で何回か流し（回数は [runtime.md](runtime.md) 1。合計およそ2秒ぶん、3〜20回）、最も速い回の `best_ms`、足の本数 `bars`、1秒あたりの本数 `bars_per_second`、下限 `floor_ms`（BIDとASKの始値・終値の4列×8バイトを `mem.copy` の速さで読む時間）、その倍率 `over_floor`、取引の数 `trades`、結果の照合値 `digest`（`summary`・取引の数・月ごとの行・評価した足の数のFNV-1a）を出す。足は `--fx-years`（既定4。365日×年、2016-01-04から、金曜21:00〜日曜21:00 UTCは無し）ぶんの合成の1分足（`crates/qrp-cli/src/bench_fx.rs`。`quantsdig bench` と同じもの）で、値段を0.001の個数の整数で作り（分ごとのハッシュから4つの0〜28の和−56を足す歩み。110.000〜180.000の外では内へ1つ寄せる）、f64へは1回の割り算だけで直す。同じ `--fx-years` なら機械が違っても同じバイトになる作りで、`digest` は同じになる（確認 2026-12-16: Linux x86_64・Windows x86_64・macOS で、30日ぶんを固定した試験 `bench_fx::tests` が同じ値で通過）。ほかのケースのData Planeには書かず、`<root>/bench-fx` に自分のData Planeを持つ（無ければ作る。作る時間は `generate_ms` で、`best_ms` に入らない）。作りものの値で、相場について何も言わない。10年ぶんの1分足は `fx_trial` の持つ量の上限（450MB）に当たり1回では流せなかった（約833MBの見込みで `QQL_TOO_LARGE`）。2026-12-18 から、画面の試算と同じ入口（`fx_trial::run`）は Data Plane の1分足をその場で読み（[qql.md](qql.md) 2.11 の上限の項）、10年（`quantsdig bench --years 10`: 314〜339 ms、`digest` `eb699652d9624d42`）も20年（628 ms、`a3b790104f2fe343`）も流れる。既定の4年は約150万本。`quantsdig bench`（[runtime.md](runtime.md)）は同じ測りを、一時のディレクトリに作った足で流して消す。30日ぶんの本数・取引の数・`digest` は試験（`bench_fx::tests`）で固定してあり、試算の結果か足の作りが変わると落ちる。メモリの内訳（2026-12-16、合成4年=1,503,360本、クラウド4 vCPU。4MB以上の確保を場所ごとに数えた）: mmapで触れたファイル約117MB、足を自前の配列に写した分約164MB（要るのは約114MBで、残りは1本ずつ伸ばした配列の余り）、式の作業用の列約108MB、結果の列を作業用から写した分約54MB、ほか約19MB。同日、1分足の配列を読む行数ぶんだけ確保し（`View::fx_bars_with_tail_until`）、全長の結果の列は写さず渡す（`qrp_dsl` の `evaluate_bars`）ようにして、peak RSS 424MB→368MB、`best_ms` 256〜283ms→201〜230ms、`digest` は同じ（`ff48080bce692037`）。同日、長い読み（ファイルの中で32MBを超える行。`fx_frame.rs` の `APART_BYTES`）は月ごとのファイルを読む間だけ自分で写像し、行を写したら手放すようにした（`View::fx_bars_with_tail_until`。日足などファイルごとに作って持つ足を作る時も同じ）。それまでは、結果の `held`（持っている期間）を出すために日足を作る読みが全部の値段の列をViewの写像から読み、そのページがViewのある間プロセスに残っていた（合成5年=1,879,020本で約114MB）。合成5年の3回流しで最大RSS 437MB→323MB（RssFile 144MB→30MB）、`digest` は同じ（`52d22c4a67d605b0`）、`best_ms` は 256〜264ms で変わらない。短い読み（毎分の判断）はこれまで通りViewの写像を読む。2026-12-17、直近の足だけを読む式は65,536本ずつ区切って計算するようにした（`fx_search::evaluate_in_chunks`、`qrp_dsl::evaluate_frames_window`。足と結果の列は1本で持ち、売買の追いかけは変えていない）。合成の足、3回流しの最大RSS（クラウド4 vCPU、足は先に作ってある）: 3年 160MB、4年 205MB、5年 250MB（上の323MBから）、6年 294MB。`digest` は3年・4年・5年とも前と同じ（`09cb503f0faddfaa`・`ff48080bce692037`・`52d22c4a67d605b0`）、6年は `2bb1652d255dfa48`。この時点の見積もり（足1本あたり150バイト）では7年を約503MBと見て断った。区切りの長さごとの5年の最大RSSと `best_ms`: 区切らない 322MB・263ms、262,144本 298MB、65,536本 250MB・228ms、16,384本 236MB・233ms（時間はこの機械では回ごとに1〜2割ぶれる）。macOS（M1）の実測は 5年 最大RSS 320〜324MB・footprint 299〜304MB、6年 370〜372MB・347〜349MB、Windows（x86_64）の実測は peak working set で 5年 224〜225MB、6年 266〜267MB で、`digest` は3つのOSで同じ（1年あたり macOS 約50MB、Linux 約45MB、Windows 約42MB）。同日、区切って計算する時の見積もりを足1本あたり150バイトから114バイトにした（`fx_search::BAR_BYTES_IN_CHUNKS`。[qql.md](qql.md) 2.11 の上限）。値は変わらず、断る線だけが動く: この交差（式の列4本）は7年（2,628,000本、見積もり約408MB）が通り、Linuxの最大RSSは 338MB（`digest` `7a40f0e2b7ecf56c`、6年は 294MB のまま）、8年（3,003,840本）は見積もり約465MBで断る。7年の macOS と Windows の実測は未確認（1年あたりの増え方からは macOS で約420MBの見込み）。`quantsdig bench` の年数の上限は、macOS と Windows で測ってある6年にした（既定は3年のまま）。足を写さずmmapの列を直接読む形は、月ごとのファイルに分かれていて1本の配列にならないため、区切って順に流す形と一緒に行う（未着手）。
- 途転（2026-12-21、qql.md 2.11 の4b、known-limits R63）で、為替の試算の測りの結果が変わった。移動平均の交差のように決済と逆向きの建てが同じ足で重なる規則は、取引が増える（`fx-sma-1`・`fx-sma-mt-1`・`fx-tick-1` の30日の取引数と `digest`: `fx-sma-1` 214→427件・`dd364d56800aa7c1`→`ebc680e6beac6727`、`fx-sma-mt-1` の64通り 18,561→37,103件・`f8b6d1cc69c30f66`→`6fe52d8cb6979547`、`fx-tick-1` の合図 2→3件・`dc128fa5fbfb234d`→`53df2ecc5ec2de4d`。雲のLinux、3年の `fx-sma-1` は `09cb503f0faddfaa`→`86c632768d339e67`・15,307件）。この日より前の測りの時間（Mac の 137.8ms など）は、同じ仕事の比べではない（途転の前の規則は取引が約半分）。片側だけの規則（`crates/qrp-qql/tests/fx_trial_parity.rs` の18,163件）は変わらない。
- `fx_sma_mt`（2026-12-17）: `quantsdig bench --bench fx-sma-mt-1`。`fx_sma` の足の1年ぶん（375,840本）で、短い平均8通り × 長い平均8通りの64通りを値を振る道（`qrp_qql::fx_trial::briefs`）で同じ決め方の回数だけ流す（[runtime.md](runtime.md) 1）。手元（Linux 4 CPU。2026-12-18、長い窓の和の出し方と区切りごとの計算を変えた版）: 部屋4で最速 約350 ms、取引の合計 232,129、`digest` `55d9147545ec78f8`、最大RSS 約190MB。`QRP_ROOMS=1`・`2` でも `digest` は同じで、約1.07秒・約0.66秒。前の版（2026-12-17）は 609 ms、232,135、`ffff75be21697486`（結果が変わる変更。[qql.md](qql.md) 2.11c の下見の計算）。区切りを16,384本・一緒に計算する列を8MBにする案は、メモリは減るが macOS で遅くなったので採らなかった（2026-12-18、[qql.md](qql.md) 2.11c に測定）。macOSの実測（2026-12-18、区切りを変える前の版、M1 4+4）: 既定の部屋で最速 160 ms・部屋1で 409 ms、`digest` と取引の合計は上と一致、footprint 最大 237MB。Windowsの実測（同じ日、同じ版、Ryzen 5 PRO 3400GE 4C/8T）: 既定の部屋で最速 865 ms・部屋1で 1,868 ms、`digest` と取引の合計は一致、peak working set は測る側 最大185MB（足を作る子プロセスは別に約96MB）。足をその場で読む版（2026-12-18）の手元: 部屋4で最速 278〜304 ms、走り終わりまでの最大 172〜178MB、`digest` は同じ（大きさを振った数字と macOS・Windows の実測は [qql.md](qql.md) 2.11c）。
- メモリの速さの下限（2026-12-15。物差しは「読まない・書かない・動かさない」: 入力を1回読んで同じだけ書くより速い評価はない）: `QRP_PROFILE` を付けた評価（`qrp_dsl::eval::run`）は、段の行に加えて次の3行を出す。`mem.copy` は、その機械が1 threadでメモリからメモリへ写す速さで、64MiBの写しを3回測った最良（`ms` はその1回、`calls` は写したバイト数。プロセスで1回だけ測り、2本のバッファは測った後に手放す）。`eval.input` は式が要る入力の大きさで、`calls` が 入力の列の数（planの `Op::Bar` のノードの数）× Data Planeの銘柄の数 × 評価した日数 × 8 バイト、`ms` がそのバイト数を `mem.copy` の速さで写す時間（下限）。`eval.input.from_output` は同じものを、出力の最初の日からの日数だけで数えたもの（期間より前を計算しない評価が読む量）。倍率は「実測の時間 ÷ `eval.input` の `ms`」で、読む側（bench・本番の測り）が出す。上の `floor`（同じ仕事を手書きした下限）は今の作りの中の無駄を見る数、こちらは読む量・書く量そのものを見る数である。銘柄や日を飛ばす評価では入力の大きさは上からの見積もりになる。記録（合成 4,400銘柄×1,250営業日、Linux 4 vCPU、`instruments_expected`）: `mem.copy` 8.8 GB/秒、入力 264MB（6列）で下限 30ms、実測 2,851ms は 95倍、出力の日からの入力 211MB に対して 119倍。
- 再開しなかった理由（2026-12-15）: `QRP_PROFILE` を付けた評価は、派生storeがあるとき、保存するノードの数 `eval.resume.stored` と、そのうち値を読む最初の日より前に使える区切りがあるものの数 `eval.resume.with_boundary` を `calls` に出し、区切りの無いノードは種類ごとに `eval.resume.without.<種類>`（`Wilder`・`BarsSince` など、`calls` が数）を出す。保存するノードがあるのに保存した状態から再開しなかった評価は、理由を1行 `eval.resume.none.<理由>` で出す: `no_store`（viewに派生storeが無い）、`no_boundary`（どのノードにも使える区切りが無い）、`not_later_than_without`（区切りのあるノードはあるが、区切りの無いノードが入力を暦の先から読むので、始まる日が派生store無しと変わらない）、`state_not_read`（状態のファイルが読めない・別の銘柄の並びのもの）、`group_key_without_state`（期間の業種キーに状態の無いものがある）、`no_boundary_for_a_build`（バッチの再開で区切りの無いノードがある）。理由: 再開しないのは結果が同じで遅くなるだけなので、理由が出ないと気づけない（failure-signals 2026-12-15 derived-store-silently-empty）。
- 評価の始まりを決めているもの（2026-12-16。数だけで、値は出さない）: 同じ評価は、派生storeがあるとき、評価の始まる日（区切りを使った場合の、暦の番号） `eval.resume.first` と出力の最初の日 `eval.resume.first_output` を `calls` に出す。その日から読まれる銘柄の数を、出力の最初の日以後に価格行があるもの `eval.resume.first.lanes.with_rows` と無いもの `.without_rows` に分けて出す（viewに観測の索引が無ければ `eval.resume.first.lanes` だけ）。市場・業種のlaneがその日から読まれるなら `eval.resume.first.other_lanes`。引数をその日から読み、自分はそれより後から読まれる履歴関数・保存するノードを、種類ごとに `eval.resume.first.by.<種類>.rowless`（引数がすべて、価格行のない日は必ず欠損系の理由になる式。dsl.md §7）か `.reads_rows`（それ以外）で数える（同じ引数を別の親が先に遡らせた場合も数えるので、原因の候補である）。
- 銘柄ごとに評価した窓（2026-12-16）: `eval.windows.alone` の `calls` は、laneが共有する値を読まない窓のうち、読まれる銘柄だけを評価した窓の数（dsl.md §7）。`eval.windows.alone.lanes` はそれらの窓で評価した銘柄の数の合計。`eval.days` は評価の始まりからの日数のままなので、1つの銘柄だけが早い日から読まれる評価では、この2行で実際に計算した量を見る。出力の日より前の窓のうち銘柄ごとにしなかった窓は、理由ごとに `eval.windows.whole.shared`（laneが共有する値を読む日に届いた窓）と `eval.windows.whole.many`（読まれる銘柄が多い窓）の `calls` に出る。
- `window`: 最後の `--window` 営業日（既定44）だけのStrategy Preview 1回（Entry `linear_score(pct_change(stock.close,1),-0.02,0.02)`、閾値0.4、Exit `pct_change(stock.close,1)<-0.02`）。短い期間のPreviewが触れるファイルのページを測る。
- `build_derived`（2026-10-21、P6）: `strategies` の5本を項目として派生storeを作る・延ばす（日次のバッチと同じ `qrp_dsl::derived::update`。2026-10-22から5本を1つのplanで評価し、上限はない）。`last_day_derived` の前に1回実行する。答えの `behind`（2026-12-15）は、バッチの後に状態が最新でない項目の名前（`qrp_dsl::derived::standing`）。空でなければ、その項目の `mid_derived`・`last_day_derived` は引き継がずに期間より前を計算している。
- `last_day`・`last_day_derived`（2026-10-21、P6）: `case_b` のStrategyを最後の1営業日だけPreviewする（最後の1日の判断）。`last_day` は派生storeを使わず（`View::set_derived_root(None)`）、`last_day_derived` は使う。
- `mid`・`mid_derived`（2026-10-22）: `case_b` のStrategyを最後の `--window` 営業日だけPreviewする（履歴の途中から始まるPreview。派生storeがなければ `wilder_mean` を `start`〔暦の初日〕から計算する）。`mid` は派生storeを使わず、`mid_derived` は使う。`build_derived` を先に実行する。
- `live`（2026-10-21、P9）: `sweep` と同じ掃引を、scheduler（[runtime.md](runtime.md#31-計算の順番schedulerp9)）の並列数 `--parallel`（既定はこのhostの上限）のbatchのjobとして動かし、その間 `--live-every` ミリ秒（既定100）ごとに `case_b` のStrategyの当日の判断（`qrp_strategy::judge`。派生storeから再開する。`build_derived` を先に実行する）をliveのjobとして出す（2026-10-22から、掃引のsetが終わるまで。最後の領域のhashの間は出さない）。判断の待ちを含む出してから答えまでの時間（`latency_ms`）・計算だけの時間（`compute_ms`。viewを開く時間を含む）・始まるまでの待ち時間（`queued_ms`）のp50・p99・最大、掃引の前に1つだけで5回測った判断の時間、全ての判断が1つだけのときと同じか、掃引の時間（liveなしで同じ掃引を測った `sweep_alone_ms` と、liveありの `sweep_ms`。2026-10-22から、どちらもsetの時間 `wall_ms` で、hashを含まない）・止まっていた時間と各setのdigestを出す。setの一時領域のdigestは掃引のjobの外の1本のthreadでsetの順に取る（Serviceはそれをしないため）。2026-10-22まではsetごとにthreadを立てており、laneで掃引が速くなってからは、続けて終わったsetの領域を最大4本が同時にhashし、並列数の上限（論理CPU数−1）が空けた1 coreを超えて判断の計算とCPUを取り合っていた（下の2026-10-22の記録）。`sweep` と一緒に実行すると、summaryの `live_sweep_same_as_sweep` が、liveの間の掃引の各setの約定数とdigestが `sweep` のものと同じかを示す。
- 一時領域を書くケースは、その全ファイルのSHA-256（`digest`）を出し、Feature PreviewのケースはDebug表示のSHA-256を出す。2つのbuildの間、または派生storeの有無の間で結果が同じことを確かめるために使う。`--root DIR` で再利用したData Planeが系統（[data.md](data.md#46-公開と読み取り)）を持たなければ、暦の最終日の翌日を休日とする暦だけを1回公開して系統を付ける（値は変えない）。

```
cargo run --release -p qrp-cli --example batch_bench -- \
    [--instruments 200] [--sessions 60] [--publish-every 250] [--sets 20] \
    [--cases case_b,feature,sweep,strategies,floor,window,build_derived,last_day,last_day_derived,mid,mid_derived,live] \
    [--window 44] [--parallel N] [--live-every 100] \
    [--root DIR] [--relayout] [--lanes N] [--market-cap]
```
- Windows機で測る（2026-12-09）: workflow `batch-bench`（`.github/workflows/batch-bench.yml`）は、手動で起動すると GitHub の Windows 実行機（`windows-latest`）で `batch_bench` のexeを作り、artifact `qrp-batch-bench-windows`（exe・SHA256.txt・COMMIT.txt）に置く。bench自体は走らせない。実行は手元の Windows 機で手で行い、`--root` にData Planeの複写、暗号化したData Planeなら環境変数 `QRP_BENCH_KEYS` に鍵のfileの置き場を渡す。暗号化のオンとオフの速度の比べ（[data.md](data.md#414-有料データの暗号化2026-11-28ユーザー決定j-quants分だけ作る作っておきたい)）に使う。mergeの条件ではない。
- `--lanes N`（2026-10-21、P10）は、各ケースをN枠のschedulerの `batch`・`heavy` のjobとして動かし、空いた枠をlane（[runtime.md](runtime.md#31-計算の順番schedulerp9)）として使わせる。掃引のケースは壁時間（`wall_ms`。一時領域のdigestは掃引の後に取る）も出す。並列効率は `--lanes 1` と `--lanes 4` の壁時間で T1/(4×T4) として求める。
- この環境（VM）では、プロセスが初めて触る匿名メモリ・page cacheへの書込みが遅く、直前に何を動かしたかで所要時間（特に書出しと下限の `write`）が数十％揺れる。比べる計測は、各実行の直前に2.5GBほどのファイルを書いて消す（ページを温める）ことで揃えた。
- `--market-cap` は、生成するData Planeに時価総額（`daily_valuation`、1銘柄あたり53日に1日なし）を入れる。`portfolio_s1` は時価総額があればそれを、なければ売買代金を大きさに使う（2026-10-25、時価総額を読む式の遡りを測るため）。
- `--relayout` は、ケースの前に `DataPlane::relayout`（[data.md](data.md#3-出力data-planeのrelation)）でData Planeを月ごとのセグメントに並べ直す。以前のbuildで `--root DIR` に作ったData Plane（全期間で1つのセグメント）を、並べ直す前と後で測るために使う。出力の `daily_market_segments` は現在のviewの `daily_market` のセグメント数・最大行数・最初のセグメントの日付範囲を示す。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ。4,400銘柄×500営業日〔2024-01-01〜2025-11-28〕を月で分ける前のbuildで `--publish-every 500` により1つのセグメントに生成し、その複製を `--relayout` で23か月に並べ直した。基準はmain〔#33〕のbuildで1つのセグメントを読んだ値。peak RSSと所要時間の中央値〔case_bとwindowは5回、sweep（`--sets 5`）は3回〕。約定数はすべて同じ）:

  | ケース | 基準（1セグメント） | このbuild・1セグメント | このbuild・月ごと |
  | --- | --- | --- | --- |
  | `case_b`（全期間） | 157.7MB・1,050ms | 147.0MB・1,082ms | 155.3MB・887ms |
  | `sweep`（5 set） | 160.1MB・5,601ms | 149.7MB・5,633ms | 160.6MB・4,475ms |
  | `window` 250営業日 | 137.2MB・683ms | 126.4MB・634ms | 83.8MB・538ms |
  | `window` 44営業日 | 119.4MB・184ms | 108.6MB・167ms | 24.8MB・110ms |

  所要時間はこの環境で1回ごとに±15%ほど揺れる。Apple Siliconのページは16KBで、1ページにより多くの銘柄の行が入るため、月で分ける前の短い期間のPreviewが触れるページの割合はLinuxより大きい。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ。4,400銘柄×1,250営業日〔2024-01-01〜2028-10-13、月ごとの58セグメント〕。Strategy Previewの日ループを、銘柄ごとのcursor（毎セルの二分探索をやめる）と、エンジンの状態によらない8日分の事実（判断byte・終値・Entryの値。銘柄ごとに順に読んで作る。`preview.day_facts`）に変え、日ごとには当日に採用された銘柄と保有・未約定の銘柄だけを触るようにした前後。基準はmain〔#35〕。所要時間・日ループは中央値〔case_b・windowは3回、strategiesは2回、sweep（`--sets 20`）は1回〕。一時領域の全ファイル〔約定・注文・評価額・寄与・判断表など〕のhashと日ごとの進捗は前後で同じ）:

  | ケース | 前: 全体・日ループ・peak RSS | 後: 全体・日ループ・peak RSS |
  | --- | --- | --- |
  | `case_b`（5年） | 1,643ms・767ms・386.9MB | 1,258ms・298ms・387.0MB |
  | `sweep`（20 set） | 35.9s・15.9s・415.6MB | 25.8s・6.1s・415.2MB |
  | `strategies`（5本） | 10.4s・5.3s・407.1MB | 6.9s・1.7s・407.9MB |
  | `window` 250営業日 | 538ms・340ms・88.8MB | 295ms・72ms・89.5MB |
  | `window` 44営業日 | 116ms・63ms・23.4MB | 87ms・16ms・24.2MB |

  日ごとの事実（8日×銘柄数×18バイト、4,400銘柄で約0.6MB）と銘柄ごとのcursor（約0.16MB）の分だけpeak RSSが増える。後の日ループ（5年1 set）の内訳は、事実の作成が約150〜190ms（銘柄ごとに役割fileと価格を読む。ページをまたぐ読み出しが主）、エンジン（寄付きの約定・解放と判断。シグナル1件ごと）が約60ms、購入順の並べ替えが約25ms、判断表の集計が約20ms。20 setの残り（約26s）のうちsetごとに繰り返す部分（universe 3.7s、Exitの評価 5.2s、候補資格 2.3s）はP3（掃引をまとめて評価）の対象。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ。4,400銘柄×1,250営業日〔月ごとの58セグメント〕。掃引を1つのplanで評価する（`preview_sets`。universe・候補資格を1回、全setの全roleを正規形で1つにしたノードで銘柄ごとに1回の走査、同じ出力のroleのファイルはhard link）前後。あわせてノードの計算（単項・二項の演算を関数ごとに展開、rolling系の窓の理由を窓を走査せずに求める）とroleの書出し（1銘柄ずつまとめて書く）を速くした。基準はmain〔#36〕。所要時間・日ループ・peak RSSは中央値〔case_b・windowは3回、sweep（`--sets 20`）・strategies（5本を順に `preview`）は2回〕。各setの一時領域の全ファイルのSHA-256は前後で同じ）:

  | ケース | 前: 全体・日ループ・peak RSS | 後: 全体・日ループ・peak RSS |
  | --- | --- | --- |
  | `case_b`（5年） | 1,284ms・289ms・386.9MB | 1,187ms・278ms・387.1MB |
  | `sweep`（20 set） | 28.1s・6.8s・415.1MB | 13.7s・6.5s・412.4MB |
  | `strategies`（5本） | 7.1s・1.8s・407.6MB | 5.6s・1.6s・408.3MB |
  | `window` 250営業日 | 294ms・79ms・89.7MB | 236ms・74ms・89.7MB |
  | `window` 44営業日 | 77ms・14ms・24.1MB | 83ms・18ms・24.3MB |

  後の `sweep` の内訳: 共有部分（最初のsetの開始まで）3.7〜4.9s = universe 0.2s、全setのroleの評価と書出し 3.4〜4.4s（ノードの計算 Wilder 0.75s・Rolling 0.68s・Bin 0.32s・Linear 0.27s・Bar 0.16s・PctChange 0.09s、書出し 0.9〜1.9s。書出しはpage cacheの書き戻しで揺れる）、候補資格 0.1〜0.2s。setごとの日ループ 6.5s（1 setあたり約0.33s、うち事実の作成 0.19s）。前はsetごとに universe 3.8s・Exitの評価 5.5s・候補資格 2.5s を繰り返していた。8章の下限との比: 下限kernel（`floor`、終値の1回の読込 22ms と20周期のwilder・rolling_mean(3)・linear_score 598ms）に対し、式の部分は約5.5〜7倍。日ループの下限は未計測で、日ループ（全体の約半分）が残りの主な対象。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ。4,400銘柄×1,250営業日〔5年、58か月〕と×2,500営業日〔10年、`--sessions 2500`〕。評価と日ループを窓〔既定の192MiB、4,400銘柄で15か月。5年は4窓、10年は8窓〕ごとに行い、状態を窓の境界で持ち越す（P8）前後。基準はmain〔#37〕。所要時間・日ループ・peak RSSは、基準と交互に4回ずつ実行した中央値〔一時領域のhashを取らない実行〕。別の1回で、全ケース・全setの一時領域の全ファイル〔窓ごとのblockの列ファイルは銘柄ごとの並びに戻し、`area.json` は `blocks` を除く〕のSHA-256と、Feature Preview〔1銘柄のRSI、市場の `mean(pct_change)`、1銘柄の `rank(rolling_mean)`〕の全点が前後で同じことを確かめた）:

  | ケース | 前: 全体・日ループ・peak RSS | 後: 全体・日ループ・peak RSS |
  | --- | --- | --- |
  | `case_b`（10年） | 2,005ms・622ms・768.3MB | 1,761ms・540ms・85.5MB |
  | `case_b`（5年） | 1,024ms・305ms・387.1MB | 956ms・317ms・81.4MB |
  | `sweep`（20 set、5年） | 9.84s・5.99s・412.1MB | 9.41s・5.54s・100.5MB |
  | `strategies`（5本、5年） | 4.97s・1.67s・407.4MB | 4.86s・1.70s・81.4MB |
  | `window` 250営業日 | 194ms・74ms・89.6MB | 201ms・78ms・63.3MB |
  | `window` 44営業日 | 41ms・13ms・24.2MB | 49ms・17ms・18.9MB |
  | `feature`（10年） | 508ms・388.4MB | 352ms・70.6MB |
  | `feature`（5年） | 251ms・197.6MB | 214ms・59.9MB |

  所要時間はこの環境で1回ごとに±15%ほど（`feature` は±30%）揺れる。`window` 44営業日は、別に10回ずつ交互に2組測ると中央値が 42→50ms と 43→42ms で、差は揺れの範囲にある。短い期間でも1つの窓のmapとファイルの見出しの読込（viewを開いたときと別にもう1回）が加わるため、1〜2msは増え得る。日ループのpeak RSSは窓1つ分（役割のblockと月のファイルのページ）で、期間の長さによらない。予算を変えると、10年の `case_b` は 96MiB で約47MB、192MiBで約86MB、384MiBで約170MBになる（3.3）。後の実装で速さを保つために、履歴関数の入力をつなぐ領域・状態の領域・ノードの結果の領域を窓・銘柄の間で使い回し（窓が増えてもallocの回数を増やさない）、`difference`・`pct_change` は区間に理由のない日に理由の合成を省き、セグメントの銘柄索引はviewで1回だけ作る。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ。4,400銘柄×1,250営業日〔5年〕と×2,500営業日〔10年〕。派生store（P6/P7）の前後。基準はmain〔#38〕。所要時間・peak RSSは基準と交互に実行した中央値〔`case_b`・`window` は8回、`sweep`（`--sets 20`）・`strategies` は6回、その他は3回〕。全ケースの一時領域の全ファイルのSHA-256とFeature Previewの全点は前後で同じで、`last_day` と `last_day_derived` も同じ。派生storeは `build_derived` で作った〔5年 46MB・5.3s、10年 91MB・11.0s〕）:

  | ケース | 前: 全体・peak RSS | 後: 全体・peak RSS |
  | --- | --- | --- |
  | `last_day`（5年、派生storeなし） | 428ms・62.9MB | 438ms・63.2MB |
  | `last_day_derived`（5年） | — | 33ms・13.3MB |
  | `last_day`（10年、派生storeなし） | 1,042ms・65.9MB | 886ms・66.3MB |
  | `last_day_derived`（10年） | — | 47ms・15.4MB |
  | `case_b`（10年） | 2,040ms・80.7MB | 2,025ms・81.2MB |
  | `case_b`（5年） | 1,078ms・78.0MB | 1,057ms・78.4MB |
  | `sweep`（20 set、5年） | 12.05s・100.6MB | 12.31s・101.0MB |
  | `strategies`（5本、5年） | 5.48s・78.0MB | 5.59s・78.5MB |
  | `window` 250営業日 | 225ms・60.3MB | 234ms・60.6MB |
  | `window` 44営業日 | 70ms・18.7MB | 63ms・19.2MB |
  | `feature`（10年） | 475ms・63.1MB | 484ms・63.5MB |
  | `feature`（5年） | 231ms・60.0MB | 206ms・60.4MB |

  最後の1日の判断は、派生storeから再開すると期間の長さによらず約30〜50ms（viewを開く時間を含む。評価の再開 `eval.resume` 2〜3ms、評価 7ms）になる。派生storeを使わないケースの差は揺れ（±15%）の範囲にあり、区切りの探索（manifestを読む）は1回の評価あたり0.2〜0.4msである。peak RSSの約0.4MBの増加は、binaryが大きくなった分と区切りの探索の分である。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ・4 vCPU〔並列数の上限は3〕。4,400銘柄×1,250営業日〔5年、58か月〕。schedulerと安全点（P9、[runtime.md](runtime.md#31-計算の順番schedulerp9)）の前後。基準はmain〔#39〕。所要時間・peak RSSは基準と交互に3回ずつ実行した中央値。全ケースの一時領域の全ファイルのSHA-256とFeature Previewの全点、`last_day` と `last_day_derived` の一致は前後で同じ）:

  | ケース | 前: 全体・peak RSS | 後: 全体・peak RSS |
  | --- | --- | --- |
  | `case_b`（5年） | 1,123ms・78.0MB | 1,000ms・78.6MB |
  | `sweep`（20 set、5年） | 12.43s・100.6MB | 12.52s・101.1MB |
  | `strategies`（5本、5年） | 5.30s・78.0MB | 5.48s・78.6MB |
  | `window` 44営業日 | 59ms・18.7MB | 60ms・19.4MB |
  | `feature`（5年） | 216ms・60.0MB | 175ms・60.6MB |
  | `build_derived`（5年） | 2,680ms・39.9MB | 2,646ms・40.7MB |
  | `last_day`（5年） | 421ms・62.8MB | 432ms・63.4MB |
  | `last_day_derived`（5年） | 32ms・12.8MB | 40ms・13.5MB |

  差はすべて揺れ（±15%。`last_day_derived` は前後とも29〜40ms）の範囲にある。安全点は誰も待っていなければ原子変数を1回読むだけである。`live`（20 setの掃引の間の当日の判断。判断の計算だけは1つだけのとき約20〜35ms）は次のとおり（各3回、`--parallel 3` の `--live-every 100` は6回。p50・p99は回ごとの値の中央値、最大は全回の最大）:

  | 並列数・間隔 | 待ちを含む時間 p50・p99・最大 | 掃引: liveなし → liveあり（止まっていた時間） |
  | --- | --- | --- |
  | 3（既定）・100ms | 38.6ms・54.8ms・71.5ms | 9.57s → 10.08s（0s） |
  | 3（既定）・1,000ms | 39.3ms・50.0ms・50.8ms | 9.22s → 10.19s（0s） |
  | 1（必ず止める）・100ms | 37.7ms・70.3ms・152ms | 9.52s → 13.90s（3.82s） |
  | 1（必ず止める）・1,000ms | 35.9ms・58.2ms・129ms | 9.65s → 9.93s（0.34s） |

  既定の並列数では、liveは掃引を止めずに空いた枠で動き、待ちは0である。掃引の時間の増加（0.3〜1.0s、約5%）は、同時に動く判断の計算と、benchが別threadで取る一時領域のSHA-256とのCPU・メモリ帯域の取り合いである。並列数1では掃引が安全点で止まり、掃引の時間は止まっていた時間（判断の計算の合計）だけ延び、止まっていない時間は変わらない。全ての判断は1つだけのときと同じで、liveの間の掃引の全setのdigestは `sweep` と同じだった。並列数1の最大（129〜152ms）は各回0〜1件で、安全点の間（最長約20〜40ms）より長い待ちである。原因は特定していない（窓の境界でのファイルの読込とpage cacheの書き戻しを疑う）。peak RSSは `live` のprocess全体（liveなしの掃引・liveありの掃引・判断）で173〜188MB。
- 記録（2026-10-21、release build、Linux x86_64・4KBページ・4 vCPU〔並列数の上限は3〕。4,400銘柄×1,250営業日〔5年、58か月〕。設計8章の下限を全体へ広げ（`floor`）、差の大きいところを削り、掃引のsetと複数のStrategyと評価の銘柄をlane（P10、[runtime.md](runtime.md#31-計算の順番schedulerp9)）へ配った前後。基準はmain〔#40〕。各実行の直前にページを温め、基準と交互に3回ずつ実行した中央値。T_floor は `floor` の3回の中央値〔`case_b` 315ms = read 38・population 109・nodes 63・write 25・day_loop 81、`sweep`（20 set）2,180ms = 36・120・433・286・1,312、`strategies`（5本）784ms = 32・113・195・76・374〕で、`floor_same_files` は全て真。実測は1 threadではsetの時間の合計と共有部分〔一時領域のhashを除く〕）:

  | ケース | 前: 実測・peak RSS・実測/T_floor | 後: 実測・peak RSS・実測/T_floor |
  | --- | --- | --- |
  | `case_b`（5年） | 893ms・78.4MB・2.84 | 723ms・79.2MB・2.30 |
  | `sweep`（20 set） | 9.64s・101.0MB・4.42 | 6.57s・138.7MB・3.01 |
  | `strategies`（5本を順に） | 4.44s・78.5MB・5.67 | 3.58s・79.2MB・4.56 |
  | `strategies_shared`（5本を1つの掃引） | — | 2.34s・80.2MB・2.98 |
  | `feature`（5年） | 192ms・60.3MB | 169ms・60.7MB |
  | `window` 44営業日 | 71ms・19.1MB | 56ms・19.5MB |
  | `build_derived`（5年） | 2,758ms・40.5MB | 2,651ms・40.9MB |
  | `last_day`（5年） | 458ms・63.2MB | 473ms・63.7MB |
  | `last_day_derived`（5年） | 32ms・13.2MB | 30ms・13.8MB |

  `last_day` は別に6回ずつ交互に測ると中央値が 455→423ms で、差は揺れ（±15%）の範囲にある。`last_day_derived` の前は、同じ日に基準のbuildで作った派生storeで測った値（派生storeの印〔`code`〕は評価のソースのhashなので、buildごとに作り直す）。`sweep` のpeak RSSの増加（約38MB）は、同じExitのsetが共有する日ごとの事実（blockごとに1回作る）と、roleの書出しの大きいバッファの分である。

  1 threadの段ごとの比（`QRP_PROFILE` で測った1回。計時の分だけ実測は数％大きい）: `case_b` は read 2.2・population 1.8・nodes 2.6・write 2.1・day_loop 3.5、`sweep` は 2.7・1.7・5.1・1.9・2.9、`strategies_shared` は 2.4・1.5・1.5・1.7・3.6。

  並列（`--lanes 1` と `--lanes 4` の壁時間、各3回の中央値）:

  | ケース | T1 | T4 | 並列効率 T1/(4×T4) | T4/T_floor | peak RSS（4） |
  | --- | --- | --- | --- | --- | --- |
  | `case_b` | 694ms | 434ms | 0.40 | 1.38 | 80MB |
  | `sweep`（20 set） | 6.56s | 2.04s | 0.81 | 0.93 | 270MB |
  | `strategies_shared`（5本） | 2.05s | 0.85s | 0.60 | 1.09 | 246MB |

  参考に、同じ1 threadの `sweep` を4プロセス同時に動かすと各プロセスは 6.43s → 8.78s になり、このVMのメモリと書込みの帯域で決まる上限は約0.73（スループットの比）である。`strategies_shared` は5本を4本のlaneで回すので2巡目が1本だけになり、上限は 5/(4×2) ≈ 0.63。`case_b` は1 setで、並列になるのは評価（銘柄のchunk・universe）だけで、日ループ（全体の約4割）は1 threadのまま。`live`（scheduler 3枠、`--live-every 100`、`sweep`・`build_derived` と一緒に3回）: 待ちを含む時間 p50 36〜41ms・p99 54〜83ms（基準は1 threadの掃引で p99 63ms）、掃引はliveなし 6.4〜6.9s（jobの外なので1 thread）→ liveあり3枠 3.4〜5.1s（止まっていた時間 0.2〜0.3s）、全ての判断が1つだけのときと同じ、liveの間の掃引の各setのdigestは `sweep` と同じ、processのpeak RSS 207〜255MB。

  変更: 下限kernelを読込・母集団・全ノード・書出し・日ループへ広げた。roleの書出しはlaneの値をそのまま大きいバッファへ書く。母集団の規則4〜6は辞書キーごとに1回判定する。評価のノードは結果の領域の初期化をやめ、入力が全て既知の点ごと・窓の演算は値と仕上げを1回の走査で出し、`wilder_mean` は種まき後に理由のない区間は漸化式だけを回す。同じExitのsetは日ループの事実（価格行・母集団・Exit・最高値）をblockごとに1回だけ作り、setごとにはFilterとEntryだけを当てる。寄付きの未約定注文は1回の走査で分け、現金の判定は浮動小数の比較で決まるものをその場で決める。並列は、評価の銘柄を32本のchunkにして空いたlaneでも計算し（Strategyのroleのファイルへはchunkのthreadが位置を指定して直接書く）、universeを銘柄の区間で分け、掃引・複数Strategyの日ループはまだ取られていないsetをlaneと順に渡すthreadの両方が回す。全ケース・全setの一時領域の全ファイルのSHA-256、Feature Previewの全点、`last_day` と `last_day_derived` は基準と同じ。派生store（`build_derived`）の全ファイルも、ファイル名の一意な部分・`code`・各ファイル末尾のSHA-256を除いて基準と同じ。

  8章の基準との残り: 4並列の効率は `sweep` で0.81（基準を満たす）、`strategies_shared` 0.60と `case_b` 0.40は満たさない（setの数と日ループが1 threadであることによる）。1 threadの 実測/T_floor は 2.3〜3.0（`strategies` を順に回すと4.6）で、1.5に届かない。差の大きい段は、掃引のノード（5.1倍。下限は `$Day` の違う同じ形の式を最大8本横に並べて1回の走査で計算するが、評価はノードごとに銘柄の列を作る）と日ループ（2.9〜3.6倍。エンジンの寄付き〔シグナルごとの価格の参照と現金の判定〕、判断表の集計、日ごとの事実の作成）で、どちらも評価・エンジンの作りを変える（同じ形のノードの融合、日ループの列ごとの処理）必要がある。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU。4,400銘柄×1,250営業日〔5年、58か月〕。同じ形のノード〔入力とlaneが同じで周期・窓だけが違う `wilder_mean`・`rolling_*`〕を兄弟の組として入力1回でまとめて評価し、`wilder_mean` は漸化式を最大8本横に並べて1回の走査で回し、点ごと・窓の演算は理由のある最後のセルまでとその後の分岐なしの走査に分けた前後。あわせて市場・業種キーのlaneの状態も派生storeに保存する。基準はmain〔#44〕。各実行の直前にページを温め、基準と交互に3回ずつ実行した中央値。この計測の間、同じVMで別の作業〔1 coreを常に使う〕が動いており、同じコードの `floor` が回ごとに5.3〜7.8sと揺れた。全ケースの一時領域の全ファイルのSHA-256は `--lanes 1`・`--lanes 4` とも基準と同じ〔`build_derived` の容量だけが状態ファイルの見出しの分、約10KB増える〕）:

  1 threadの段ごとの 実測/T_floor（`QRP_PROFILE`、3回の中央値。`nodes` は評価のlaneの時間から価格の読出しを除いたもの）:

  | ケース | 前: 全体・nodes | 後: 全体・nodes |
  | --- | --- | --- |
  | `case_b` | 2.35・1.99（137/65ms） | 1.22・1.27（87/68ms） |
  | `sweep`（20 set） | 2.01・4.53（1,710/377ms） | 1.17・2.02（792/391ms） |
  | `strategies`（5本を順に） | 4.78・3.70（653/187ms） | 4.06・2.30（451/193ms） |
  | `strategies_shared`（5本を1つの掃引） | 2.77・1.24（233/187ms） | 2.59・0.95（182/193ms） |

  掃引の評価のノードの時間（前→後）: Wilder 423→187ms、Rolling 505→189ms、Bin 226→118ms、Linear 214→140ms、Bar 82→51ms。`day_loop`（触っていない）も同じ回で 前 3.8〜8.7・後 2.8〜3.6 と揺れたので、全体の比の差の一部は揺れである。

  | ケース | 前: 実測（1）・（4）・並列効率 | 後: 実測（1）・（4）・並列効率 |
  | --- | --- | --- |
  | `case_b` | 870ms・799ms・0.27 | 748ms・610ms・0.31 |
  | `sweep`（20 set） | 6.67s・3.80s・0.44 | 5.51s・1.89s・0.73 |
  | `strategies`（5本） | 3.93s・3.33s | 3.65s・2.98s |
  | `strategies_shared` | 2.02s・1.01s・0.50 | 2.02s・0.88s・0.57 |
  | `feature` | 195ms・110ms | 176ms・81ms |
  | `window` 44営業日 | 58ms・49ms | 52ms・50ms |
  | `last_day` | 342ms・254ms | 271ms・185ms |
  | `last_day_derived`（8回交互） | 29.6ms・13.6MB | 28.7ms・14.6MB |

  4並列の効率は、1 coreを別の作業が使っている間の値で、4 laneが3 coreを分け合うので上限は約0.75である。peak RSSは `sweep`（4）が272.6→292.3MB、ほかは+1〜2MB。`live`（既定の並列数3、`--live-every 100`、交互に4回）: 待ちを含む時間のp99は 前 75〜151ms（中央値100ms）・後 73〜96ms（中央値90ms）、peak RSSは最大318MB、全ての判断は1つだけのときと同じ。

  市場・業種キーのlaneに状態を持つ式の最後の1日（全銘柄、7回の中央値。前は `NOT_STORABLE` で保存されない）: `pct_change(c.close,1) - wilder_mean(mean(pct_change(c.close,1)),14,start)` 395→5ms、市場の `cumulative_sum(mean(pct_change(c.close,1)),start)` 289→3ms、`pct_change(c.close,1) - lag(wilder_mean(group_mean(pct_change(c.close,1),s),14,start),1)` 1,179→139ms。業種キーを読む式は再開しても業種キーの一覧（暦の全期間の分類）を読む時間が残る。`rolling_mean(c.close - group_mean(c.close,s),20)`（状態は銘柄のlaneのrollingだけ）は前後とも約150msで、同じ理由による。値と理由は派生storeの有無で同じ。

  8章の基準との残り: 掃引のノードは T_floor の2.0倍で1.5倍に届かない。下限は `wilder` から `linear_score` までの鎖を1つの走査で計算するが、評価は鎖の各ノード（`100*`・rolling_mean(3)・linear_score・閾値）をノードごとに銘柄の列として作る（兄弟の組でまとめるのは同じ関数の周期・窓違いだけ）。rolling_* の窓違いは入力を1回だけ評価し、走査は窓ごとに行う。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU。4,400銘柄×1,250営業日〔5年、58か月〕。Strategy Previewの日ループを列ごとの処理にした前後。基準はmain〔#43〕。各実行の直前にページを温め、基準と交互に3回ずつ実行した中央値〔`QRP_PROFILE` あり。同じVMで別の作業のbuildとbenchが時々動いていた〕。下限は同じ実行の `floor` の中央値〔日ループ: `case_b` 91ms・`sweep` 1,545ms・`strategies` 377ms〕。全ケース〔`live` を含む〕の一時領域の全ファイルのSHA-256、Feature Previewの全点、`last_day` と `last_day_derived` は、`--lanes 1` と `--lanes 4` のそれぞれで基準と同じ。`floor_same_files` は全て真）:

  | ケース | 前: 全体・日ループ・peak RSS・日ループ/下限 | 後: 全体・日ループ・peak RSS・日ループ/下限 |
  | --- | --- | --- |
  | `case_b`（5年） | 758ms・308ms・78.8MB・3.4 | 624ms・181ms・81.3MB・2.0 |
  | `sweep`（20 set） | 6.87s・4.06s・138.1MB・2.6 | 5.89s・3.04s・138.9MB・2.0 |
  | `strategies`（5本を順に） | 3.88s・1.56s・78.8MB・4.1 | 3.27s・0.97s・81.4MB・2.6 |
  | `strategies_shared`（5本を1つの掃引） | 2.31s・1.55s・79.8MB・4.1 | 1.69s・0.95s・81.4MB・2.5 |
  | `feature`（5年） | 179ms・60.3MB | 169ms・60.8MB |
  | `window` 44営業日 | 66ms・15ms・19.2MB | 63ms・15ms・22.1MB |
  | `build_derived`（5年、作成済みを延ばす） | 33ms・30.7MB | 34ms・31.2MB |
  | `last_day`（5年） | 355ms・63.2MB | 364ms・63.7MB |
  | `last_day_derived`（5年） | 38ms・13.5MB | 37ms・14.0MB |

  `last_day`・`last_day_derived`・`build_derived` の差は揺れ（±15%。`last_day` は前後とも348〜408ms）の範囲にある。`window` のpeak RSSの増加（約3MB）は、32日のグループの事実（4,400銘柄で1グループ約1.3MB）を先に作る分のバッファである。`case_b` の日ループの内訳（1 thread）: 事実の作成 177→100ms、それ以外（寄付き・判断・評価額・判断表の集計と書出し）約110→約65ms、roleのblockの読込 約8ms。

  並列（`--lanes 1` と `--lanes 4` の壁時間、各3回の中央値）:

  | ケース | 前: T1・T4・効率 T1/(4×T4)・peak RSS（4） | 後: T1・T4・効率・peak RSS（4） |
  | --- | --- | --- |
  | `case_b` | 758ms・531ms・0.36・79.4MB | 624ms・336ms・0.46・92.7MB |
  | `sweep`（20 set） | 6.87s・2.19s・0.78・263.6MB | 5.89s・1.85s・0.80・271.3MB |
  | `strategies_shared`（5本） | 2.31s・0.91s・0.63・243.6MB | 1.69s・0.65s・0.65・262.2MB |

  `--lanes 4` の `case_b` の日ループは 307→113ms（下限の1.2倍）で、事実の作成は空いた3本のlaneで先に進み、日ループのthreadが事実を待つのは約25〜30ms（窓の最初のグループと、4 threadが同時に動くとlaneの作成が1 threadより遅くなる分）。`case_b` の効率が0.46に留まるのは、日ループ以外（評価の読込・universe・候補資格・書出し）と日ループのエンジンが1 threadのままだからである。`live`（scheduler 3枠、`--live-every 100`、`build_derived`・`sweep` と一緒に、基準と交互に）: `--lanes` なし各3回で待ちを含む時間 p50 41〜46ms→43〜54ms・p99 67・84・107ms→88・88・118ms（回ごとの判断は20〜40件で、p99はほぼ最大値）、`--lanes 4` 各2回で p99 98・111ms→106・108ms。止まっていた時間（0.1〜0.9s）と、全ての判断が1つだけのときと同じこと、liveの間の掃引の各setのdigestが `sweep` と同じことは前後で同じ。processのpeak RSS 224〜303MB→285〜328MB。

  変更: 日ループの事実（判断byte・候補資格の終値・最高値・候補とその購入順・日ごとの合計）を32日のグループごとに、銘柄ごとの1回の分岐なしの走査で作り、64銘柄のタイルにためてから日ごとの行へ写す。走査は4銘柄先のrole・候補資格・価格行のcache lineを先に求める（lane-majorの列は銘柄ごとに離れていて、読みの待ちが主だった）。グループは独立なので、空いたlaneが先のグループを作り（最大3つ先）、日ループのthreadは順にグループを受け取ってエンジンを回す。どのthreadが作っても結果は同じで、laneは取る前に安全点を通る。日ごとには行のコピー、現金で買えない終値の1回の走査、候補と保有・未約定の銘柄だけを触り、判断表は4表の度数で数える。エンジンの未約定はinstrument順のVecにし、寄付きは期日の注文を使い回しの一覧に分け、BUYは優先度の位置の順に回す。セグメントの銘柄の開始行は前の銘柄の行数で終わりを当ててから探し、日の行は全日に行がある銘柄での日の位置を先に試す。同じExitのsetがFilterとEntryを当てるところも先読みし、Filterのないsetの通常のセルは表と分岐なしで決める。1セルずつ判断する経路（`decide_cell_by_cell`、テスト用）と結果・日ごとの進捗・一時領域の全ファイルが同じことを、Filterの有無・共有の掃引・窓の数・lane・途中の取消しについて `tests/dayloop.rs` で確かめる。

  8章の基準との残り: 日ループの 実測/下限 は1 threadで2.0〜2.6（目標1.5に届かない）、`--lanes 4` では `case_b` で1.1。1 threadの残りは、事実の作成（`case_b` で下限の日ループ全体とほぼ同じ約100ms。下限は判断byteとscoreだけを並べ、価格行の照合・終値の正規化・候補のmaskを持たない）と、エンジンの寄付き（未約定のBUYごとの価格行の参照）・判断表の書出し・注文と約定の行の書式化である。4並列の効率は `sweep` 0.80（基準を満たす）、`strategies_shared` 0.65（5本を4本で回す上限は約0.63〜0.73）、`case_b` 0.46で、`case_b` は日ループの外の1 threadの段（評価の読込・候補資格・書出し）を並列にしないと0.8に届かない。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU。4,400銘柄×1,250営業日〔5年、58か月〕。1つのノードだけが読む点ごと・窓の演算の鎖〔出力・兄弟の組・横断計算の引数・他のrootと共有のノードは切れ目〕を、途中の列を作らずにlaneと窓ごとに1回の走査で計算した（`eval/fuse.rs`）前後。掃引の `100*wilder_mean` から `linear_score` と閾値までは、setごとに兄弟の組の `wilder_mean` の後の1本の鎖になる。基準はmain〔#47〕。各実行の直前にページを温め、基準と交互に実行した中央値〔`QRP_PROFILE` ありは3回、なしの `--lanes 1` は4回、`--lanes 4` は4回（`case_b` は8回、`sweep` は10回）〕。全ケース〔`live` を含む〕の一時領域の全ファイルのSHA-256、Feature Previewの全点、`last_day` と `last_day_derived` は `--lanes 1` と `--lanes 4` のそれぞれで基準と同じ。鎖ありとノードごとの評価の値と理由が同じことは、月の窓・lane数（なし・2・4）・欠けた値と理由・0の除数と定義域外・非有限の途中値・兄弟の組・派生storeからの再開について `tests/chains.rs` で確かめる）:

  1 threadの `nodes`（評価のlaneの時間から価格の読出しを除いたもの）の 実測/T_floor（`QRP_PROFILE`、3回の中央値。T_floor の `nodes` は同じ実行の `floor` で `case_b` 64〜67ms・`sweep` 428〜454ms・`strategies` 196ms）:

  | ケース | 前: nodes・比 | 後: nodes・比 |
  | --- | --- | --- |
  | `case_b` | 90ms・1.34 | 67ms・1.02 |
  | `sweep`（20 set） | 789ms・1.86 | 603ms・1.32 |
  | `strategies`（5本を順に） | 446ms・2.27 | 336ms・1.70 |
  | `strategies_shared`（5本を1つの掃引） | 176ms・0.88 | 167ms・0.85 |

  掃引の評価のノードの時間（前→後）: Rolling 196・Linear 149・Bin 126・PctChange 29ms → 鎖（`eval.node.Chain`）351ms、Wilder 186→191ms、Bar 55→51ms。

  | ケース | 前: 実測（1）・peak RSS | 後: 実測（1）・peak RSS |
  | --- | --- | --- |
  | `case_b` | 547ms・81.0MB | 527ms・81.5MB |
  | `sweep`（20 set） | 4.63s・136.1MB | 4.48s・136.3MB |
  | `strategies`（5本） | 2.82s・81.0MB | 2.72s・81.5MB |
  | `strategies_shared` | 1.56s・82.1MB | 1.56s・82.6MB |
  | `feature` | 189ms・62.1MB | 184ms・62.6MB |
  | `window` 44営業日（10回交互） | 32.2ms・22.1MB | 31.2ms・22.5MB |
  | `build_derived`（作り直し） | 2,370ms・41.6MB | 2,258ms・42.2MB |
  | `last_day` | 274ms・64.1MB | 250ms・64.6MB |
  | `last_day_derived` | 17.9ms・14.2MB | 16.9ms・14.7MB |

  `strategies_shared` は10回交互に測っても全体の中央値は 1,679→1,697ms と揺れ（±10%）の範囲で、そのうち評価（`shared_ms`）は 535→520ms である。`build_derived` は窓が約7日で窓ごとの呼び出しが多く、鎖の1回あたりの準備（約900命令）と `wilder_mean` の兄弟の確保が初めは基準より遅かった（+7%）ので、兄弟の有限性の印を固定長にして確保をなくした。派生storeの印（`code`）は評価のソースのhashなので、`last_day_derived`・`live` はそれぞれのbuildで `build_derived` を実行した後に測る。

  並列（`--lanes 1` と `--lanes 4` の壁時間の中央値）:

  | ケース | 前: T1・T4・効率 T1/(4×T4)・peak RSS（4） | 後: T1・T4・効率・peak RSS（4） |
  | --- | --- | --- |
  | `case_b` | 547ms・309ms・0.44・92.5MB | 527ms・302ms・0.44・92.9MB |
  | `sweep`（20 set） | 4.63s・1.43s・0.81・300.5MB | 4.48s・1.43s・0.78・302.6MB |
  | `strategies_shared`（5本） | 1.56s・0.58s・0.67・264.9MB | 1.56s・0.58s・0.67・263.5MB |

  `sweep` の `--lanes 4` の評価（`shared_ms`）は 534→490ms で、壁時間の残り（setごとの日ループ。触っていない）は揺れの範囲で同じ。効率が0.81→0.78になったのは1 threadの評価だけが速くなった分で、評価だけの効率は前後とも0.71である（`--lanes 4` ではlaneのchunkがroleのファイルへ直接書く時間が主になる）。`live`（scheduler 3枠、`--live-every 100`、`build_derived` と一緒に交互に30回ずつ）: 待ちを含む時間 p50 49.4→48.0ms、p99（回ごとの判断は15〜18件で、ほぼ最大値）の中央値 108.2→107.4ms、100msを超えた回 16→21回（前後とも72〜147ms）、判断の計算のp50 38.5→37.2ms。全ての判断は1つだけのときと同じ。processのpeak RSS 中央値 312.9→316.8MB（最大345.9MB）。

  変更: planを作るときに、出力でも兄弟の組の一員でもなく、ちょうど1つのノードだけが同じlaneで読む点ごとの演算（単項・二項・`clip`・`between`・`digital`・`linear_score`・`normal_score`・`bin`）と `rolling_mean`・`rolling_sum`・`lag`・`difference`・`pct_change` を、読む側の鎖に入れる。鎖はlaneと窓ごとに、全ノードが確かに既知になる日（葉の理由のある最後のセルの次、窓関数はその後に窓の長さだけ進めた日。持ち越した履歴が既知ならその分だけ早い）を求め、それより前は各ノードのカーネルでその日までだけ計算し、その日からは各カーネルと同じ式で値だけを並べる（途中の列はscratchに置き、窓関数は前の窓の履歴か先頭の部分を前に足す）。途中のノードで非有限値・0の除数・定義域外が出るか、先頭の部分の窓関数の入力に理由があると、そのlaneと窓はノードごとに計算し直す。窓関数の状態は入力の最後のセルとして同じに書くので、派生storeの状態も同じになる。`wilder_mean` の兄弟は有限な値が始まる日から先の仕上げを省き、その日を鎖へ渡す。universeの適用は写したセルの上で行う。計時は鎖ごとに `eval.node.Chain` へ入る（葉は各ノード）。

  8章の基準との残り: 1 threadの `nodes` は `case_b`・`sweep`・`strategies_shared` で 実測/T_floor ≤1.5 を満たす。`strategies`（1.70）は5本を別々のPreviewで回すのでEntryを5回評価する（下限は違うノードを1回だけ数える）ためで、1つの掃引にした `strategies_shared` は0.85。`sweep` の残りは、`wilder_mean` の兄弟を作ってから鎖が読む（下限は `wilder` から `linear_score` までを1回の走査で回す）ことと、鎖の除算の多い走査（`pct_change`・`linear_score`。このVMのSSE2のbuildでは除算の流量で決まる）である。4並列の効率は `sweep` 0.78・`strategies_shared` 0.67・`case_b` 0.44で、評価の外（日ループ・書出し・候補資格）が1 threadのままなので0.8に届かない。`live` のp99は前後とも約108msで、100ms以下は基準でも満たさない（掃引と同時の判断の計算がCPUとメモリ帯域を取り合う回の値）。
- 既定は小さい（200銘柄×60営業日、数秒）。設計の数字（合成5年・4,400銘柄）は `--instruments 4400 --sessions 1250` で測る。10年のケース（P8の目標: 1 setのpeak RSS ≤ 500MB）は `--instruments 4400 --sessions 2500`（Data Plane約1.2GB）で測る。`--root DIR` で生成したData Planeを残し、次回からは再利用する（生成を省く）。環境変数 `QRP_WINDOW_BYTES` を設定すると、ケースが開くviewの窓の予算をそのバイト数にする（既定以外の予算を測るため）。
- 環境変数 `QRP_PROFILE` を設定すると、DigScript評価とStrategy Previewが区間ごとの時間を標準エラーに `QRP_PROFILE phase=<区間> ms=<ミリ秒> calls=<回数>` の1行ずつで出し、benchはそれを区間ごとに合計してケースの `phases` に入れる。区間は `eval.plan_grid`・`eval.history`（格子の先頭より前の状態と業種キーの一覧を月ごとに読む時間）・`eval.read`（窓のファイルのmapとchunkの選択）・`eval.qualification`（窓のuniverse）・`eval.cross`（日ごとの横断計算。引数の評価を含む）・`eval.lanes`（銘柄ごとの評価。書出しを除く）・`eval.sink`（書出し。laneのchunkがroleのファイルへ直接書くときはchunkのthreadで行い、`eval.sink` には入らない。`eval.lanes` は親threadの壁時間なので、その待ちとして入る）・`eval.node.<種類>`（ノード種類ごと。引数を除く。1つの走査にまとめた鎖は `eval.node.Chain` に入り、鎖の葉は各ノードに入る）・`preview.roles`（全setの全roleを1つのplanで評価し、一時領域に書く時間。universe・候補資格・書出しを含む）・`preview.role.<role>`（共有の評価が拒否され、setを1つずつ評価し直したときだけ）・`preview.qualification`（候補資格。規則3・8。掃引でも窓ごとに1回）・`preview.meta`（setごとの判断表の前提の書出しとroleのファイルを開く時間）・`preview.day_loop`・`preview.day_facts`（日ループのうち、エンジンの状態によらない日ごとの事実を32日のグループごとに作る時間。laneが先に作ったグループの時間も足すので、laneがあると `preview.day_loop` を超えることがある。回数は作ったグループの数）・`preview.finish`。`eval.read`〜`eval.sink` と `preview.qualification` は窓ごとの合計で、回数は窓の数（`eval.lanes` は窓の数×グループ数）。P8でuniverseは評価の窓ごとに作るようにしたため、`preview.universe` はなくなった（`eval.qualification` に入る）。設定しないときは何も出さず、計時もしない。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU〔並列数の上限は3〕。4,400銘柄×1,250営業日〔5年、58か月〕。`live`（3枠、`--live-every 100`）の待ちを含む時間のp99が、#40の約55msから、mainで回により70〜150msに伸びた原因の調査。各実行の直前にページを温め、commitを交互に実行した。p50・p99は回ごとの値の中央値、範囲は回ごとのp99の最小〜最大。1回の判断は20〜40件で、p99はほぼその回の最大値）:

  | commit | 前のbench（setごとにhashのthread）: p50・p99〔範囲〕 | 始まるまで p99・計算 p50・p99 | 1本のhashのthread: p50・p99〔範囲〕 | 始まるまで p99・計算 p50・p99 |
  | --- | --- | --- | --- | --- |
  | #40（3dd56eb、各10回） | 39.2・56.9ms〔54〜374〕 | 0.0・32.1・48.3ms | 39.0・60.8ms〔52〜76〕（※） | 0.0・31.6・49.9ms |
  | #42（cf1f302、各10回） | 42.0・95.0ms〔74〜203〕 | 5.7・32.3・81.4ms | 40.0・61.8ms〔52〜75〕 | 2.0・32.6・48.9ms |
  | #45（f6da77f、各10回） | 45.9・84.5ms〔63〜279〕 | 1.2・35.1・71.6ms | 42.5・62.5ms〔52〜84〕 | 2.6・33.5・54.1ms |
  | #46（4c09fb9、各10回） | 47.8・82.4ms〔73〜322〕 | 4.3・36.6・68.5ms | 43.5・59.2ms〔53〜68〕 | 5.0・34.5・46.6ms |
  | main（4d2641b、各25回） | 43.4・85.1ms〔55〜133〕 | 4.2・34.5・68.4ms | 44.0・61.3ms〔48〜76〕 | 4.1・34.5・50.5ms |

  ※ #40は前のbenchのままの別の10回（掃引が1 threadでsetが約0.5sごとに終わるので、hashのthreadは同時に1本まで）。#42〜mainは同じbenchのファイルなので、新しいbenchを各commitで作った。

  #40の掃引は1 thread（約10s）で、liveは空いた枠で待たずに動く。#42からは掃引が3枠を全てlaneで使い（liveなしでも約2.2〜3.5s）、liveは最初に安全点に来たthreadで始まる。始まるまでの待ちはどのcommitでもp99 約2〜6ms・最大約30msで、伸びたのは始まった後の計算（判断の計算だけは1つだけのとき約25〜30ms）である。原因はbenchが各setの一時領域のhash（1 setあたり約105〜190ms）をsetごとに新しいthreadで取っていたことで、laneで回したsetは続けて終わるため、最大4本のhashが同時に動き、掃引の3本と判断を合わせて4 vCPUを超えた。判断を出した時点で動いていたhashのthreadの数と判断の計算の時間は、0〜1本で27〜47ms、3本で28〜64ms、4本で53〜71msだった。hashを1本のthreadでsetの順に取ると、どのcommitもp99は約60ms（#40と同じ）、mainの25回で最大76msになり、100msを超える回はない（前のbenchでは25回中7回）。p50の約5msの伸び（#40→main）は、判断の間も掃引の2本が動く分のCPU・メモリ帯域の取り合いである。

  安全点の間（thread1本ごと、jobの最初の安全点から）: `--parallel 1` で最長約32ms（日ループのblockの境目: 窓のファイル・roleのblock・候補資格の読込と事実の作成）と約30ms（評価の窓の中）、そのとき判断が始まるまでの待ちは最大14ms。3枠では、掃引の共有の評価（`evaluate_shared`）の中に約200msの間が1回あった（`--parallel 1` にはなく、手伝いのlaneの結果を待つ間と見られる）が、そのjobのほかのthreadが先に安全点に来るので待ちにならない。事実の先読み（#46のPipeline）は、掃引ではlaneが全てsetに使われているため日ループの中でlaneを借りられず、待ちにも計算の伸びにも効いていない。

  試して採らなかった変更（mainのコード、1本のhashのthreadのbench、各12回交互）: 自分より高い優先度のjobが動いている間はlaneを全て止める案は、p99 59.1→57.7ms・計算のp99 48.2→43.5ms、jobのthreadを1本だけ残して止める案は 56.6ms・46.1msで、どちらも回ごとの揺れ（48〜66ms）の範囲に留まり、liveの間の掃引は 2.10s→2.21・2.26sに遅くなった。setごとにhashのthreadを立てたままでも p99 81→85・80ms（各10回）で、効かなかった。

  変更: benchの `live` は、一時領域のhashを掃引のjobの外の1本のthreadでsetの順に取り（並列数の上限が空けた1 coreに収まる）、判断は掃引のsetが終わるまで出し（最後の領域のhashの間は出さない）、`sweep_alone_ms`・`sweep_ms` はsetの時間（`wall_ms`）にした。製品のコードは変えていない。`--lanes` なし・`--lanes 1`・`--lanes 4` のそれぞれで全ケースを基準と交互に2回ずつ実行し、全ケースの一時領域の全ファイルのSHA-256、Feature Previewの全点、`last_day` と `last_day_derived`、全ての判断が1つだけのときと同じこと、`live_sweep_same_as_sweep` は基準と同じだった。所要時間は揺れの範囲（`sweep` 6.80→6.96s・`--lanes 4` 3.56→3.68s、`case_b` 707→675ms・451→444ms、`strategies_shared` 2.08→2.06s・1.14→1.17s）で、`live` の全体の時間はhashを1本で取る分だけ延びる（`--lanes 4` で4.9→6.5s。setの時間は変わらない）。peak RSSは `live` のprocess全体で最大360MB（前後とも）、ほかのケースは前後で同じ。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU〔並列数の上限は3〕。4,400銘柄×1,250営業日〔5年、58か月〕。日ループのエンジンの寄付き・判断と判断表の作り方を変え、Strategyの候補資格の表を空いた部屋でも作った前後。基準はmain〔#49〕。各実行の直前にページを温め、基準と交互〔ABBA〕に4回ずつ実行した中央値〔`QRP_PROFILE` あり〕。下限は同じ実行の `floor` の中央値〔日ループ: `case_b` 92〜102ms・`sweep` 1,572〜1,627ms・`strategies` 393〜402ms〕。全ケース〔`live` を含む〕の一時領域の全ファイルのSHA-256、Feature Previewの全点、`last_day` と `last_day_derived`、liveの全ての判断が1つだけのときと同じこと、`live_sweep_same_as_sweep` は `--lanes 1` と `--lanes 4` のそれぞれで基準と同じ）:

  | ケース | 前: 全体・日ループ・peak RSS・日ループ/下限 | 後: 全体・日ループ・peak RSS・日ループ/下限 |
  | --- | --- | --- |
  | `case_b`（5年） | 567ms・203ms・85.1MB・2.1 | 534ms・175ms・85.9MB・1.9 |
  | `sweep`（20 set） | 5.45s・3.87s・138.3MB・2.4 | 4.87s・3.17s・138.4MB・2.0 |
  | `strategies`（5本を順に） | 2.75s・1.07s・85.1MB・2.6 | 2.72s・0.94s・86.2MB・2.4 |
  | `strategies_shared`（5本を1つの掃引） | 1.56s・1.02s・86.2MB・2.6 | 1.56s・0.99s・86.5MB・2.4 |
  | `feature`（5年） | 173ms・62.5MB | 173ms・62.6MB |
  | `window` 44営業日（10回交互） | 68.8ms・22.9MB | 61.9ms・23.9MB |
  | `build_derived`（作り直しの回） | 2,792ms・42.1MB | 2,763ms・36.9MB |
  | `last_day` | 305ms・64.4MB | 308ms・64.5MB |
  | `last_day_derived` | 48.7ms・14.8MB | 37.4ms・14.8MB |

  日ループは `preview.meta`・`preview.day_loop`・`preview.finish` の合計（`over_floor`）。`window`（前後とも51〜176ms）・`last_day`（268〜343ms）・`last_day_derived` の差は揺れの範囲にある。`build_derived` は同じData Planeの派生storeを交互のbuildで使うため、回により作り直し（約2.7s）と延ばすだけ（36〜62ms）になり、作り直しの回だけを比べた。`case_b` の日ループの内訳（1 thread）: 事実の作成 109→102ms、エンジン（寄付き・判断・評価額）と判断表 約90→約70ms（寄付き 約16→10ms、判断 約6→2ms）。

  並列（`--lanes 1` と `--lanes 4` の壁時間、各4回の中央値）:

  | ケース | 前: T1・T4・効率 T1/(4×T4)・peak RSS（4） | 後: T1・T4・効率・peak RSS（4） |
  | --- | --- | --- |
  | `case_b` | 567ms・318ms・0.45・96.7MB | 534ms・273ms・0.49・97.7MB |
  | `sweep`（20 set） | 5.45s・1.63s・0.83・317.9MB | 4.87s・1.47s・0.83・303.6MB |
  | `strategies_shared`（5本） | 1.56s・0.65s・0.60・268.0MB | 1.56s・0.55s・0.71・281.7MB |

  `--lanes 4` の `case_b` は、候補資格（`preview.qualification`）47→22ms、日ループ 128→107ms。`live`（scheduler 3枠、`--live-every 100`、`build_derived` の後に `--lanes 1` で交互に12回ずつ）: 待ちを含む時間 p50 47.0→47.4ms、p99（回ごとの判断は14〜18件で、ほぼ最大値）の中央値 162→142ms〔前 99〜241・後 95〜220ms〕、判断の計算のp99 149→127ms、始まるまでのp99 3.3→7.3ms。全ての判断は1つだけのときと同じ。processのpeak RSS 中央値 314.6→304.9MB（最大 347.9→327.1MB）。この日のVMでは基準も#49の記録（p99 約61ms）より大きく揺れ（`sweep` を先に実行した6回ずつでは 92→114ms、`--lanes` なしの8回ずつでは 184→128ms）、前後の差は揺れの範囲で、100ms以下は前後とも満たさない。

  変更: エンジンの寄付きは、期日の未約定の銘柄の始値を `Quotes::opens` でまとめて引き（Previewは日の行を2回の詰まった走査で引く。1セルずつ判断する経路では1件ずつ）、判断はcursorで前の未約定と保有を銘柄順に突き合わせて使い回しの一覧へ直接並べる（注文の番号は同じ）。日ループの判断表の行は、事実の行の写し・現金で買えない終値の印・4表の度数への数えを1回の走査で行う（`decision_row`）。事実の候補はscoreと銘柄とExitが既知かを1つの整数に詰めて並べ、日ループは購入の順位を分岐なしで付け、保有との突き合わせをbitの列で行う。提出した注文の翌営業日の価格行を判断の後に先にcacheへ求める。Strategyの候補資格の表（`candidate_matrix`）は、universeの表と同じく256銘柄以上でジョブの空いた部屋に銘柄の連なりを分けて作る（安全点は銘柄ごと）。1セルずつ判断する経路と結果・日ごとの進捗・一時領域の全ファイルが同じことを `tests/dayloop.rs`（Filterの有無・共有の掃引・lane なし・2・4・途中の取消し）で、`decision_row` と旧来の写し・印・数えの3段が同じこと、購入の並べ方が `total_cmp` の並べ替えと同じこと、別の表で数えたbyteを変えても度数の合計が同じことを `facts.rs` の単体テストで、候補資格の表が部屋なし・1・2・4で同じで1日ずつの `qualify_day` とも同じことを `qrp-dsl/tests/population.rs`（300銘柄）で確かめる。

  8章の基準との残り: 日ループの 実測/下限 は1 threadで1.9〜2.4（目標1.5に届かない）。`case_b` の残りは、事実の作成（約100ms、下限の日ループ全体とほぼ同じ。下限は判断byteとscoreだけを並べ、価格行の照合・終値の正規化・候補のmaskを持たない）と、エンジンの約70ms（BUYの約定ごとの価格行の参照、評価額、注文と約定の行の書式化）である。`sweep` は同じExitのsetの事実（`Group::apply`、setあたり約56ms）がメモリ帯域で決まる。4並列の効率は `sweep` 0.83（基準を満たす）、`strategies_shared` 0.71、`case_b` 0.49で、`case_b` は日ループのエンジン（約50〜65ms）と評価のlane（`eval.lanes`）の外の1 threadの段が残り、Amdahlの上限で0.8に届かない。`strategies`（5本を別々のPreview）はEntryを5回評価するが、Previewをまたいでroleの結果を共有するには要求をまたぐ一時領域のcacheと鍵（ノードのhash・窓・universe）が要るため入れず、同じ要求で受けた場合は `strategies_shared` が1回だけ評価する。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU。4,400銘柄×1,250営業日〔5年、58か月〕。派生storeのバッチを全項目で1つのplanにし、保持を生きているノードと30日に変えた前後。基準はmain〔#51〕。`build_derived`（5本、Entryは共有）を、派生storeを消してから基準と交互に5回ずつ実行した中央値。この計測の間、同じVMで別の作業が動いていることがあった）:

  | ケース | 前 | 後 |
  | --- | --- | --- |
  | `build_derived`（作り直し） | 2,518ms・42.2MB | 1,370ms・43.9MB |
  | `build_derived`（作成済み。全項目 `UP_TO_DATE`） | 21.5ms・31.9MB | 15.9ms・31.6MB |

  前は5本を順に評価し、Entryを共有する項目のうち状態を持つノードがすべて前の項目で作られた2本は `UP_TO_DATE`、3本は暦の最初から評価していた（各約0.7〜0.9s）。後は5本を1つのplanで1回評価する（1.1〜1.6s）。派生storeの大きさは 46,304,001→46,304,034バイト（manifestの `live_at` の分）。`last_day`・`last_day_derived` の一時領域の全ファイルのSHA-256は前後で同じで、派生storeの有無でも同じ。1日の追記で延ばす場合（日次のバッチ）は、このbenchに日を足す操作がないため測っていない。
- 記録（2026-10-22、release build、Linux x86_64・4KBページ・4 vCPU。4,400銘柄×500営業日〔2024-01-01〜2025-11-28、23か月、Data Plane 252MB〕。派生storeに履歴関数の状態を保存しないようにした前後〔ユーザー決定、[data.md](data.md#48-派生store前置状態のartifact)。利用者の指摘（何か再利用されていないようだ）から〕。基準はmain〔#52、f017a2d〕に同じbenchのファイル〔`mid`・`mid_derived` を足したもの〕を置いたbuild。派生storeを消してから `--window 120 --cases build_derived,last_day,last_day_derived,mid,mid_derived` を3回ずつ実行した中央値。時間・peak RSS）:

  | ケース | 前 | 後 |
  | --- | --- | --- |
  | `build_derived`（作り直し） | 453ms・27.0MB | 352ms・27.1MB |
  | 派生storeの大きさ（5本） | 18,836,252バイト・5ノード | 3,809,495バイト・1ノード |
  | `last_day` | 114ms・50.3MB | 109ms・50.4MB |
  | `last_day_derived` | 17.5ms・15.1MB | 22.0ms・17.0MB |
  | `mid`（最後の120営業日） | 144ms・50.3MB | 133ms・50.4MB |
  | `mid_derived` | 59.7ms・38.8MB | 66.0ms・39.8MB |

  5本のノードは `wilder_mean`（保存する）と `rolling_mean(…,3)`・`pct_change`・`difference`（前は保存した）。`last_day`・`last_day_derived`・`mid`・`mid_derived` の一時領域の全ファイルのSHA-256は前後で同じで、派生storeの有無でも同じ。`last_day_derived` と `mid_derived` は、Entryの `rolling_mean(…,3)` が `wilder_mean` の2日前からの値を読むので、`wilder_mean` は月の最初の営業日の区切りから再開し、その月の日を計算し直す（前は前日の区切りから1日）。

  benchの5本は窓が短く、本番の派生store（1,695MB）の大半を占めた長い窓の状態を含まない。そこで同じData Planeで、窓の長い式を含むFeature 12個（`rolling_mean(c.close,120)`、`ema(c.close,60)`、`rci(c.close,9)`・`rci(c.close,26)`、`pct_change(c.close,20)`、`rolling_std(pct_change(c.close,1),60)`、`rolling_mean(c.volume,20)`、`difference(c.close,5)`、`lag(wilder_mean(c.close,14,start),5)`、`cumulative_sum(log(1+pct_change(c.close,1)),start)`、`c.close/cumulative_max(c.close,start)` と、`rolling_mean(c.close,120)+ema(c.close,60)+c.close*rci(lag(wilder_mean(c.close,14,start),5),9)`）を項目にした派生storeを、commitしない一時の計測program（`qrp_dsl::derived::update` と `qrp_dsl::evaluate`）で測った。最後の式を全銘柄の最後の120営業日で評価する時間は5回の中央値:

  | 項目 | 前 | 後 |
  | --- | --- | --- |
  | 派生storeの大きさ | 456,817,509バイト・14ノード | 8,049,248バイト・3ノード |
  | 作成（作り直し） | 9,064ms（1回） | 2,045ms（3回の中央値） |
  | 履歴の途中の評価（派生storeあり） | 299ms（2025-05-30の後から） | 586ms（2024-07-15の後から） |
  | 履歴の途中の評価（派生storeなし） | 752ms | 800ms |

  値と理由のhashは4つとも同じ。後の派生storeは `wilder_mean`・`cumulative_sum`・`cumulative_max` の3ノードだけで、履歴の途中の評価は `ema(c.close,60)` の窓（240観測）の分さかのぼってData Planeから読み直すため、前（前の区切りの窓の状態から再開）より遅いが、派生storeなし（`start` から計算）よりは速い。前の形式の派生storeの上で後のbuildのバッチを実行すると、コードの識別が違う14ノードのうち再び保存する3ノードは作り直され、残りの11ノードは消された（`removed_nodes` 11。大きさは作り直したときと同じ8,049,248バイト）。

#### 3.5.2 性能の基準（守る数字と、構造を確かめるtest）

ユーザーの方針（2026-11-14）: 同系統のエンジンの中で上位の速さになってきたので、この速さを落とさない。ここは「守る数字」を1か所に置き、**速度を完了条件にはしない**（3.5の「未決」は変えない）が、同じ仕事で遅くなる変更は、理由をPRに書く。

**規則（常設、ユーザー決定）**: 性能に関わる変更（評価・日ループ・QQLの通し・scheduler・保存形式）は、**同じ仕事でmain以下**であることを示す。命令数（callgrind）や所要時間の±0.1%はノイズとして扱う。メモリは peak RSS ではなく macOS の footprint で測る（mmapのページはfootprintに入らない）。並列の部屋数は論理CPU−1（`QRP_ROOMS` で上書き）、重いjobの同時数は3（`HEAVY_RUNNING`、[runtime.md](runtime.md#31-計算の順番schedulerp9)）。

**releaseのprofileと、rustcの版**（2026-11-15、ユーザーの依頼: codegen-units=1 と LTO を試す。揃えると、メモリとビルドは増えるがメリットはありそう）: `[profile.release]` は `codegen-units = 1`・`lto = "thin"`（Cargo.toml）、rustcは `rust-toolchain.toml` の **1.98.0**（本番のMacのHomebrewの版に揃えた。以前の固定1.97.0はMacでは効いていなかった〔Homebrewのrustcはrustupを通らない〕）。ビルドはクリーンで約1.5倍、差分で約2.3倍、ビルド中のメモリが約2.3倍かかる（下）。

**合成データの基準表**（本番のMac、Apple Silicon 8コア、rustc 1.98.0、2000銘柄×600営業日、`QRP_SIGNALS=off`、7回の中央値。測定は非公開の `mac-measure.sh`(このリポジトリには置いていない)。「命令数」は `/usr/bin/time -l` の instructions retired）:

| ケース | 命令数 既定 → cgu1+thin | peak footprint 既定 → cgu1+thin |
| --- | --- | --- |
| `case_b` | 1.173e9 → 1.172e9（−0.1%） | 13.9 → 13.7MB |
| `instruments_topk` | 5.884e9 → 5.335e9（**−9.3%**） | 80.6 → 80.3MB |
| `strategies`（Exit違い5本） | 5.490e9 → 5.491e9（0.0%） | 15.4 → 15.3MB |
| `sweep`（20 set） | 1.022e10 → 1.037e10（+1.5%） | 49.7 → 49.8MB |
| `trace` | 3.625e9 → 3.594e9（−0.9%） | 30.0 → 29.8MB |
| `window` | 2.408e8 → 2.355e8（−2.2%） | 9.2 → 9.1MB |

結果（digest）は全ケースで一致。時間は0.01秒刻みで差が見えない（`instruments_topk` が0.22→0.21秒）。ビルド（Mac）: クリーン 98 → 150秒、差分（`qrp-dsl` の `eval.rs` を触る）50 → 115秒、ビルド中のmax RSS 0.92 → 2.1GB、`qrp` 23.5 → 18.9MB。**以後の「同じ仕事でmain以下」の比較は、この表（cgu1+thin、1.98.0）を基準にする**。同じ仕事で、`sweep` は既定より1.5%多い命令数になる（受け入れた）。Linux x86_64（rustc 1.97.0）の同じ測定では、命令数が平均2%少なく、変更が足す増分の幅が小さくなった（0.42pt → 0.22pt）が、Macでは広い改善は出なかった。

**基準の表**（本番のMac、本番データ、main `7a3e3421`、2026-11-14。数字は、別の担当から受け取った本番の実測を写したもので、このリポジトリのbenchの出力ではない。再測定の手順と日付が付くまで「その日の値」であり、閾値ではない）:

| 問い合わせ | 所要時間 |
| --- | --- |
| `instruments` の `top_k` + 乱数の種8 | 4.1秒 |
| `trade_stats` | 1.5秒 |
| `instruments` の2案（`variants`） | 2.9秒 |
| 口座の試算（148窓） | 4.1秒 |
| 5分位の `search` | 1.1秒 |

重い問い合わせN本の同時実行（Mac、部屋7、QQL）: footprint 148 / 283 / 430 / 524MB、各本の所要時間 2.6 / 3.4 / 4.3 / 13.4秒（N=1〜4。2026-11-14。N=4で13.4秒に跳ねるのは、部屋とメモリの取り合い〔**推測**〕）。

**構造のtest**（時間は機械の揺れに隠れるので、速さの理由になっている構造そのものを確かめる）:
- `crates/qrp-qql/tests/instruments.rs` の `a_top_k_with_seeds_evaluates_the_roots_once_on_free_rooms`: `top_k` に種8を付けた問い合わせは、部屋が空いていれば式の評価の通し（`stream` の呼び出し）が**1回**で、9本のrun（最良のcutと8つの種）は評価された日を共有して追う。空き部屋がなければ、種ごとに別の通しで9回になる（対比で、数え方が効いていることを確かめる）。評価がもう1回増える変更（共有が壊れる、seedごとに評価し直す）はここで落ちる。
- `crates/qrp-data/src/schedule.rs` の `the_hosts_scheduler_has_the_cpus_minus_one_rooms`: Serviceが使う `Scheduler::for_host()` の部屋数が論理CPU−1（`QRP_ROOMS` 未設定のとき）で、jobは自分の1つを除く全部屋をlaneとして借りられる。部屋数が固定の定数に戻る変更はここで落ちる。

限界（**事実**）: 構造のtestは「評価が1回」「部屋がCPU−1」を守るが、1回の評価そのものの遅さ（式の数、取引の数の走査）は守らない。それは上の表と、PRごとの同じ仕事の比較で見る。

## 4. 入れ替えたあとの画面の検査（2026-11-21）

画面を変えたPRを本番へ入れ替えたあとは、配備した画面を実ブラウザで開いて、あるはずの見出しが出ていることを確かめる。jsdomのtestとService側の検査（保存版のPreviewとid/digest）は、本番のビルドが画面を出していることを見ないため（きっかけ: Strategy詳細の「銘柄別の確認」が見えないとユーザーが言った。調べると、折りたたみが閉じていただけで、外した変更はなかった。入れ替えの検査に、画面を見る手順がなかった）。

- 手順: `node scripts/smoke-screens.mjs [--base http://127.0.0.1:8000] [--strategy s29] [--version 1]`（読み取りだけ）。携帯幅で Strategy詳細（`/strategies/<id>/<版>`）を開き、「数量Preview」「銘柄別の確認」「保存した定義」の見出しと、定義を開いたときの「対象と使うもの」、「銘柄別の確認」を開いたときの全銘柄の評価（「買った銘柄」）が出ることを確かめる。出ないものがあれば終了コード1で、その見出しの名前を出す。
- 要る物: playwright（リポジトリの依存ではない）。入っていなければ、その旨を言って終わる（終了コード2）。そのときは、同じ見出しを手で開いて確かめる。
- 範囲: 見出しと全銘柄の評価の表示だけ。数字は見ない（数字は§2）。見出しを増やしたPRは、このスクリプトの検査も同じPRで足す。
