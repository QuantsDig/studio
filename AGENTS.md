# QRP 開発規範

QRPは日本株日足の実データで仮説を検証する研究基盤である。中身は列指向・Rustらしい形で設計する。

## 1. 優先順位と事実・規範の分離

- 優先順位は `user direction / canonical issue > AGENTS.md > Current Spec（docs/spec） > plan・設計メモ・PR説明` とする。下位の文書は上位を上書きしない。
- 「現状の事実」はコード、test、計測、画面などのEvidenceで判定する。「正しさの規範」はuser direction、canonical issue、本書、Current Specで判定する。両者が食い違えば、どちらかを勝手に正としない。違反として記録し、実装か規範を直す。
- Specに書く事項は、決まった事項（ユーザー決定を含む）・**既定**・**未決**のどれかを明示する。既定はユーザーが一任した事項でClaudeが選んだ値で、実装根拠にしてよい。未決は実装根拠にしない。決まったらラベルを外す。
- 意図と権限が明確な日常の実装判断では、Human確認を増やさず修正・検証・レビュー引き渡しまで進める。ただし削除・公開・本番更新等の権限は広げない。

## 2. 規範は判定可能に書く

- MUST・禁止・例外・完了条件は、別の担当が同じEvidenceから同じ判定を再現できる形で書く。
- 「必要に応じて」「原則として」「適切に」「安全なら」等、実行者の自己判断で例外が成立する表現を規範条件に使わない。
- 例外は、発行できる主体・対象・成立条件・終了条件を書く。
- 新しい規範語は [Glossary](docs/glossary.md) に定義する。複数の解釈で実装・検証結果が変わる規則は未完成として扱う。

## 3. 画面か運用手順がない機能は作らない

- 機能を仕様化・実装する前に、それを使う**画面の操作**または**運用手順**（CLI / MCPの操作、日次バッチ）を特定する。どちらもない機能は作らない。
- 迷ったら落とす。足りなければ後で作る。足りないことは許容し、不要なものがあることは許容しない。
- 「将来使うかもしれない」汎用化（未使用の足種・provider・scope・関数・設定項目）を入れない。

## 4. Canonicalは一つにする

- 同じ責務やデータを新旧2経路で提供しない。alias、shim、wrapper、fallback、version分岐、feature flag、互換用の再exportを置かない。
- 外から観測できるcontract（画面、HTTP API、CLI / MCPの操作）を変える変更では、同じ変更の中で全consumer（画面を含む）を追従させ、旧形を消す。
- 例外（ユーザー決定 2026-11-30、発行できるのはユーザーだけ）: 配布名の改名の間、コマンドの前の名前 `qrp`、環境変数の前の名前 `QRP_HOME`・`QRP_PORT`、改名より前の版への `rollback` を残す。対象・理由・終了条件は `docs/spec/runtime.md` 0節。終了条件（前の名前を使う環境が全部、改名後の版を1回通った次の版。遅くとも公開配布の最初の版より前）で外し、この行も消す。この例外を他の名前・他の互換に広げない。

## 5. QRP invariants

- Look-aheadを禁止する。判断に使える値は `available_time <= decision_time` を満たすものだけ。
- 約定は `NEXT_BAR_OPEN`。約定足は `observation_time > decision_time` を満たす最初の観測市場日の始値。
- unknown・未観測・算出不能を0・false・前回値・短い窓で埋めない。理由つきの欠損として運ぶか、fail-closedで止める。例外はSpecに明記したものだけとする。現在の例外は6つ: NULLの分割係数を1とする（ユーザー決定、[dsl.md](docs/spec/dsl.md)）。価格行が途切れた保有を最新の既知終値で評価し、`unquoted_holdings` に記録する（[quantity-engine.md](docs/spec/quantity-engine.md)）。Strategyの判断で値が分からない銘柄はその日だけ見送る: 保有銘柄のExitが分からない日はExitなしとして保有を続け、Filter・Entry・Exitの値を算出できない（欠損理由がroot入力の欠損〔`MISSING_*`・`INCOMPLETE_*`〕と `OUTSIDE_PRIMARY_MEMBERSHIP` 以外の）銘柄はその日は買わず売りもせず、どちらも `unknown_cells` に記録して試算を続ける（ユーザー決定 2026-10-22、[strategy.md](docs/spec/strategy.md#43-資格と候補)・[quantity-engine.md](docs/spec/quantity-engine.md#46-欠損と停止)）。分割・併合で保有株数が端数になれば、切り捨てて端数を換算後の前日終値で現金にし（実際の精算額は観測しない）、`fractional_adjustments` に記録して試算を続ける（ユーザー決定 2026-10-24、[quantity-engine.md](docs/spec/quantity-engine.md#45-分割併合)）。QQLの `fwd_max_return(h)` は区間の途中で価格行のない日（取引のない日・停止。OHLCの一部だけNULLの日もData Planeは価格行にしない）を飛ばして残りの日の高値で測り、区間の最終日に取引がなくても後に価格行があれば価格が続いたとみなし、最後の価格行が最終日より前（上場廃止）ならunknownとする（ユーザー決定 2026-10-26、[qql.md](docs/spec/qql.md#21-測る側の列measure)）。上場廃止の通知つきで廃止日が来た保有（価格行・factor行がない）は、換金額がデータにないので、最後の既知終値で現金にして枠と現金を空け、`settlements` に記録する（ユーザー決定 2026-11-10、[quantity-engine.md](docs/spec/quantity-engine.md#46a-上場廃止の精算2026-11-10)・[known-limits.md](docs/spec/known-limits.md) K17）。
- 合成データのデモ（[runtime.md](docs/spec/runtime.md#16-合成データのデモ)）は、配布するアプリで実データの取得を待つ間に画面を試すためだけのものである。常に合成だと表示し、実データと混ぜず、その結果を検証の根拠にしない（ユーザー決定 2026-11-02）。
- Previewは読み取り専用。Data Plane・保存定義・Queueへ書かない。
- StrategyはRaw（取得元の応答）を直接読まない。正規化済みのData Planeだけを共通の評価器を通して読む。
- Resultの事実（約定・現金・保有）と、Evaluationの判断（要約指標・表示）を分ける。

## 6. 資源の上限（完了条件）

次の値は完了条件であり、超えたら未完了とする。詳細は [検証と資源上限](docs/spec/verification.md)。

- **1プロセスのpeak RSS ≤ 500MB**。計測対象は、約4,400銘柄×250営業日のStrategy Preview。macOSでは footprint の peak ≤ 500MB を上限とし、max RSS が500MBを超えたら調べる（[verification.md](docs/spec/verification.md) 3.1）。
- **為替の試算・値を振る試算は、1実行単位（重い処理の中で動くスレッド1本）が持つメモリ ≤ 512MB**（ユーザー決定 2026-12-17: 1実行ユニットあたり512MB程度）。単位の数を掛けた合計には天井を付けない（8単位なら約4GBまで。搭載メモリの量は読まない）。次の項の process 全体の上限（`memory-limit-mb`）は、日本株の重い処理が同時に流す追加の仕事の予約だけに効き、為替の試算・値を振る試算はその外にある（数えない）。判定の測り方: 部屋を1つにして（`QRP_ROOMS=1`。動くスレッドが1本）その問い合わせを流した時の、プロセスの無名メモリの最大で見る（流す前から持っている分を含む）。数えるのは**無名メモリ**（プログラムが確保した分）で、macOS は footprint、Windows は private（commit）、Linux は `RssAnon` で見る。Data Plane のファイルを mmap したページは数えない（OS がいつでも手放せる。Linux の RSS と Windows の working set には載るので、それらの値は上限の判定に使わない）。**既定**（測る値の選び方）: 実測 2026-12-18、1分足20年の1通りの試算（スレッド1本。上の測り方の例）で、Mac は footprint 375MB に対し RSS 838MB、Windows は private 274MB、Linux は無名 271MB に対しファイルのページ 491MB。コードの見積もりの枠は単位1つにつき 450MB のまま（`fx_search::HELD_BYTES`。見積もりが数えない作業分の余白）で、超える問い合わせは `QQL_TOO_LARGE` で断る。区切って進める値振りは、スレッド1本が区切り1つぶんの列しか持たないので、空いている部屋の数だけスレッドを使う（合計で絞らない）。日本株の重い処理（Strategy Preview・検索）は上の 500MB のまま（測ってから決める）。
- **プロセスのメモリの上限は設定で選ぶ**（ユーザー決定 2026-11-22: ゆるくしてもよい、設定で選べるようにする。2GBは今どきなら軽め）: Serviceのprocess全体の上限は、homeのfile `memory-limit-mb`（MBの整数1行。Serviceの起動時に読む）の値、なければ**既定**で「2,000MBと物理メモリの4分の1の小さい方」（物理メモリが分からない機械〔Linux・macOS・Windows以外〕は下限）とし、下限は 重い処理の同時数3 × 500MB ＝ 1,500MB（`qrp_data::memory`）。**1つの重い処理が単独で持つ上限は500MBのまま**で、gateもこれを測る。上限から 3 × 500MB を引いた残りは、1つの重い処理が同時に流す追加の仕事（QQL `instruments` の `variants` の2つ目以降の案）がprocess全体で予約して使う（**既定**: 予約は見積もりで行い、実行時の空きメモリは見ない。案1つは 銘柄数 × 40KB と見積もる〔Mac実測 2026-11-22、約4,400銘柄で案1つあたり最大約165MB〕）。上限は同時に流す数だけを変え、計算の結果を変えない（testで守る: `crates/qrp-qql/tests/instruments.rs` の `variants_on_free_rooms_give_the_answer_of_one_after_another`）。
- 並列数の上限（部屋の数）は「論理CPU数 − 1」とし、環境変数 `QRP_ROOMS` で上書きできる。重い処理の同時数は、動けるのが3つ、始めて終わっていないのが4つまで（動く3つと止まっている1つ。`HEAVY_RUNNING`・`HEAVY_STARTED`、ユーザー決定 2026-11-14: 提示された案をすべて許容）。実行時の空きメモリ確認は行わない（ユーザー決定 2026-10-20）。2026-10-20 の「上限4（4並列で約2GB）」は、2026-11-14 のユーザー指示（スペックを上げたときに性能が伸びる構造にする。並列化の阻害要因をなるべく取り除く）で変更した。メモリの根拠は Mac の測定（2026-11-14）で、`instruments` の `top_k` 種8の1本あたり footprint が約148MB、3本同時で約430MB（部屋7）、4本同時で約524MB。**Serviceの最悪（重い4つが状態を持つ）は約524MBで、上の500MBを少し超えうる**（Mac実測のN本同時の値を1つのServiceの最悪に当てた**推測**。止まっている4つ目は動かないので、動くのは3つ〔約430MB〕まで）。500MBに根拠がないとのユーザー判断（2026-11-14）により、これを失格にはしない。上の500MBの判定とgateは、従来どおり1つのStrategy Previewの1プロセス（約4,400銘柄×250営業日）を測る。Service全体の最大は、重い処理が実際に重なったときのlogの `peak_rss_bytes` で見る。
- 足が届いて回る為替の合図の判断は、重い処理の同時数に数えない。為替の判断どうしの順番（同時6本、`LIVE_JUDGEMENTS`）を取り、`light` として部屋に入る（ユーザー方針 2026-11-30: TICK受信・判断・注文は最小化が必須。細目は `docs/spec/runtime.md` 3.1）。ボタン・まとめての判断は重い処理のまま。これでServiceの最悪は、重い3本の約430MBに合図の判断6本の約0.75GB（1本 約125MB、Mac の1分ごとの波のRSSから割った**推測**）が重なる約1.2GBになりうる（**推測**。1本あたりの実測は無い）。これに、為替の上位足をメモリに持つcache（上限128MB、`docs/spec/data.md` 4.13）が足され、約1.3GBになりうる（**推測**）。さらに、為替の注文の台帳の読んだ行をメモリに持つ分（ファイルの4MB分まで・メモリで最大約50MB、`docs/spec/live.md` §4）が足される。リアルタイムの足の日ごとのファイルの読んだ行をメモリに持つ分（上限8MB、`docs/spec/runtime.md` 3.1）も足される。失格にはせず、実際の最大は上と同じく log の `peak_rss_bytes` で見る。
- 保存容量の上限は正規化データの容量に対する倍率で決める（正規化データの2倍以下。派生storeを除く。[verification.md](docs/spec/verification.md)）。
- ティックの書き留め（Data Plane の外、人が始めた時だけ）はバイト数で上限を持つ: 為替 `fx/ticks/` と暗号資産の約定 `crypto/ticks/` は、それぞれ10GB で、為替は183日・暗号資産は365日のローリング（ユーザー決定 2026-12-15: 為替も暗号資産と同じローリングにそろえる。為替の183日(約半年)は 2026-12-18 に決めた。超えた分とその日数より古い日を日ごとに消す。消すのは表のペア・銘柄の本物のフォルダの日付の名前のファイルだけ。為替は約17MB/平日〔本番 12-13・14〕、暗号資産の約5MB/日は90秒の実測から割った**推測**。[qql.md](docs/spec/qql.md) 2.9f・2.9h）。書く側の待ちの行は両方とも4,096行まで。架空のペアのレート（`synth-fx/fx/ticks/`、入っている間）は同じ器で、7日・256MBまで（`fx_ticks::MADE_UP_KEEP_DAYS`・`MADE_UP_MAX_BYTES`）、待ちの行も4,096行まで。
- 保存済みデータは後段がそのまま扱える形で持ち、後段はメモリ上に集め直さずにそのまま使う。設計・実装のたびに、そのまま使えないかを確かめる（ユーザー決定 2026-10-20）。
- 同じデータをメモリにもディスクにも二重に持たない。cacheは**バイト数で上限**を決め、変わり得る銘柄集合などをkeyにしない。例外は派生store（[data.md](docs/spec/data.md#48-派生store前置状態のartifact)）で、バイト数の上限を持たない。保存した式から届くノードの状態は大きさに関係なく残し、どの式からも届かなくなったノードは30日後に消し、data rootの下の空きディスクが下限を下回ったら新しい状態を書かない（ユーザー決定 2026-10-22）。
- 暗号化したData Planeの復号した列をメモリに持つ分は、プロセスに1つで合わせて 208MiB まで（最後に復号した列 48MiB、何度も復号し直される列 128MiB〔60秒読まれなければ手放す〕、使い回す写像 32MiB。`qrp_data::sealed`、`docs/spec/data.md` 4.14）。
- 為替の合図の判断が次の判断のために持つ「始まりから読む関数の状態」（`qrp_cli::fx_watch` の `CARRIED`、`qrp_dsl::Carried`）は、結び付け1つあたり 2MiB、合わせて 32MiB まで（超える時は、いちばん前に判断した結び付けの分から手放す。`docs/spec/qql.md` の `fx_signals` の項）。
- 為替の合図の判断が開いたまま持つ view（`qrp_cli::fx_watch` の `VIEW`）は2つまで（Service の data root の分と、架空のペアの置き場の分。持つのは manifest で、足は map したファイル。3分読まれなければ手放す）。
- 区切りごとの為替の式の計算が区切りの間で使い回す列（`qrp_dsl::with_buffers_kept`）は、スレッドごとに「区切りの幅 × 1セル × 2 ×（式の数＋4）」バイトまでで、その通りの組の計算が終われば手放す（`docs/spec/qql.md` 2.11c）。
- 為替の式の組み立てたプログラムの置き場（`qrp_qql::fx_search::Compiled`）は 64MiB まで（ソースとプログラムのおよそのバイト数で数え、超えたら全部手放す。`docs/spec/qql.md` 2.11c）。
- 上記は手元のscript（`scripts/check.sh`。資源上限のgateは `cargo nextest run` に含まれる）で自動計測し、失敗したらmergeしない。GitHubのCIはWindowsだけで、手動で起動したときだけ走る（ユーザー決定 2026-10-27・10-28）。例外: 手動で起動するメモリの検査（workflow `memory`、verification.md 1.1、ユーザー指示 2026-11-25）。ほかに、手動で起動する Linux の workflow `proofs`（Lean の証明の検査、verification.md 1.2、ユーザー指示 2026-11-27）がある。mergeの条件ではない。Windowsだけのコード・Windowsのdist・desktop/ を変えたら、mergeの前に手動で1回流す。速度の目標は未決であり、数値を勝手に決めない。

## 7. 完了は利用可能性で判断する

test greenだけを完了根拠にしない。変更クラスごとに最低限のEvidenceを揃える。複数に当たれば和集合とする。

| 変更クラス | merge前に必要な最低Evidence |
| --- | --- |
| docsのみ | 文書の自己レビュー。リンク切れがないこと |
| 内部実装（公開contract不変） | toolchain gate＋影響testと最寄りのintegration test |
| 画面（API不変） | toolchain gate＋frontendのlint / test＋影響する画面操作を開始から結果確認まで実行 |
| 公開contract変更（HTTP API・CLI / MCP） | 上記すべて＋全consumerのintegration＋配備した状態での画面操作 |
| 計算結果に影響する変更（評価・数量・母集団・取込） | 上記＋変えた規則ごとのtest＋資源上限gate |

### toolchain gate（Rustのコードを含む全変更で必須、非ゼロはblocking）

```
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo nextest run
```

testは [cargo-nextest](https://nexte.st/) で流す（入れ方は [verification.md](docs/spec/verification.md#1-toolchain-gate)）。warningやlintのbaseline・allowlist・追跡文書は置かない。

## 8. 変更は必要十分にする

- 観測した問題と原因を閉じる変更に集中し、先行設計・過剰な抽象化・無関係な改善を混ぜない。
- 影響consumerの追従を「別Issue」にして残さない。
- 調査はtargeted searchから始め、全文読解へ無条件に広げない。
- 利用者に見える画面・挙動を変えるPRは、[取説](docs/handbook/README.md)（docs/handbook/）の該当する章を同じPRで直すか、PR説明に「取説は変更なし」と理由を書く（ユーザー許可 2026-11-15）。取説が引く画面の文言（`{{ui:…}}`）は `scripts/check.sh handbook` が画面のソースと照合する。
- 次のどれかに当たるPRは、[known-limits.md](docs/spec/known-limits.md) の該当する行（なければ新しい行）を同じPRで足す・更新し、PR説明に行IDを書く（ユーザー決定 2026-11-10）。①約定・数量・費用・税・母集団・データの取込のいずれかで、結果の数字を変える簡略化・近似を新しく入れた。②現実とずれる扱いに気づいた（調査・レビューを含む）。③[Glossary](docs/glossary.md) の「規約」に当たる取り決めを新しく決めた、または変えた。該当しないPRは、PR説明に「known-limits: 該当なし」と書く。行の項目は known-limits.md の冒頭の列（種別、状態、対象、エンジンの扱い、現実、偏りの向き、測定、出典、参照する警告）に従い、数字は日付と条件を付け、測っていなければ「未測定」と書く。行は消さず、状態で表す。
- crateの依存の向き、プロセス、保存の場所、為替の最短経路（レート→判断→注文）を変えるPRは、[内部アーキテクチャ](docs/architecture/README.md)（docs/architecture/）の該当する章を同じPRで直す（ユーザー依頼 2026-12-07: 内部アーキテクチャの仕様もまとめておきたい。文書は説明で、決まりはSpecとこの文書にある）。
- Spec（docs/spec/）に書いてある約束・**既定**・上限・名前を変えるPRは、該当する節を同じPRで直し、PR説明の「仕様・設計」に直した節を書く。どちらも変えていなければ「仕様・設計は変更なし」と書く（ユーザー依頼 2026-12-09: 取説と同じように、仕様書・設計ドキュメントの手入れも開発の周期に入れたい）。Spec・docs/architecture/・この文書がバッククォートで書く道、リンクの先、crate名から書いた名前（`qrp_data::memory` の形）は、実在するかを試験（`crates/qrp-cli/tests/architecture_docs.rs`）が毎回確かめる。週1回の点検の手順は [docs/spec/README.md](docs/spec/README.md) の「手入れ」。
- PR説明は [PRテンプレート](.github/pull_request_template.md) の節（利用者向けの変更・データ形式・移行・結果が変わる・known-limits・取説・仕様・設計・検証）を埋め、リリース用のラベル（`release:user`・`release:internal`・`release:data`・`release:result-change` のうち1つ以上）を付ける。リリースノートはこの節とラベルから集める（[docs/release/README.md](docs/release/README.md)、ユーザー了承 2026-11-19）。
- PRのレビューの結果は、**必ず対象のGitHub PRに書いてから**担当へ返す（レビュー機能が使えなければPRコメントでよい）。書くのは、確認したcommit・判定・確認の範囲。差し戻す時は、**必須の修正**と**任意の提案**を分け、理由と再確認の条件を書く。担当にはそのコメントへのリンクを渡し、修正後の再判定も同じPRに残す（ユーザー方針 2026-12-25）。

## 9. 言語とdelivery

- Issue、PR本文、Spec、設計・運用文書など人間向けの成果物は日本語で書く。コード識別子と既存の技術用語は訳さない。test名・コードコメントはrepoの流儀に合わせる。
- 利用者に見える名前は「Quants Dig Studio」（略すときだけ「QuantsDig」）。表記と、変える名前・変えない名前は `docs/spec/runtime.md` 0節。この文書とSpec・コードの「QRP」は内部の呼び名で、画面の文言・取説・リリースノートには書かない。
- merge後は、依頼範囲に応じてmain反映・Issue状態・branchの整理まで行う。dirty・未push・未mergeの領域は消さない。
