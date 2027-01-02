# Provider Spec（口座・相場のプロバイダの規格）

版: **0.4（Draft）**（この文書が書いている決まりの版。履歴の `datasets`・`market.history` が 0.2、`position_effect`・`orders.amend` が 0.3、系列 `data.datasets`・`data.read` が 0.4。経緯は §0.1・§13）。**`hello` で交わす版の範囲は 0.1〜0.2 のまま**で、0.3・0.4 の機能は `hello` の版ではなく `spec` の宣言（`features`・`data`）で読む（§0）。この文書だけで、第三者が証券会社や相場の提供元につなぐ**プロバイダ**を作れることを目標にする。参照実装は `mock`（決定的な模擬プロバイダ。§12）。

作り方の入口は [docs/provider-guide/README.md](../provider-guide/README.md)（人向けの手順）、AI に作らせるときに渡す文書は [docs/provider-guide/AI.md](../provider-guide/AI.md)、読み取りだけのひな形は [examples/provider-template/](../../examples/provider-template/README.md)（2026-12-05）。この文書は決まりの全部と、決めた日付を持つ。

ラベルは [README](README.md) と同じ（無印=決まった振る舞い、**既定**、**未決**）。このほか、この文書では **【提案】**=案として書いたが、実機で確かめるまで変わりうるもの、**【予約】**=名前だけ決めて形は決めないもの、を使う。

> **キット(配る版の `provider-kit/`)の中で読む時**: 文中の `crates/`・`scripts/` の道、`examples/provider-synth-fx`、本文のリンクの先のうち `data.md`・`live.md`・`qql.md`・`runtime.md` など、この文書と手引き・ひな形・系列・模擬のほかの文書は、**QuantsDig 本体のソース(リポジトリ)にある物**です。キットには入っていないので、キットだけでは開けません。

## 0. 位置づけと版

- プロバイダは、QRPの外で動く**常駐のプロセス**で、QRPのServiceが1つずつ接続を持つ。寿命の持ち方は2つ: **spawn**=QRPが子プロセスとして起動する、**attach**=すでに動いているプロバイダへQRPが接続しに行く（常時接続の主経路。QRPを入れ替えても購読・窓・ゲートウェイのログインが切れない）。残高・保有・注文・約定のやりとり（口座系）と、将来の相場の取得（相場系）を、**同じメッセージ**で行う。QRPは会社名で分岐せず、プロバイダの宣言（`spec`、§3）の欄だけを見る。
- **版は `MAJOR.MINOR`**（PATCHは持たない）。仕様書の誤記・文言の直しは版を上げず、末尾の変更履歴（§13）に残す。QRPのリリース版（`vYYYY.MM.DD.N`）とは別に数え、リリースノートに「Provider Spec x.y に対応」と書く。
  - **MINOR**: 任意の欄・機能名・理由コード・注文の種類を**足すだけ**。受け手は知らない欄と `x-` で始まる名前を**無視**する。
  - **MAJOR**: 既存の欄の意味、必須の欄、メッセージ名、冪等と段階の強制の規則を変える・消す。
  - **0.x の間は MINOR でも壊してよい**（実口座で確かめていないため）。**1.0 は、実口座の読み取りと少額の発注の確認が済み、適合検査（§12）が通った版にする**。
- 交換は `hello`（§2.2）。プロバイダは自分が話せる版の範囲を、QRPは自分の範囲（0.2 から: 置かれた宣言 `provider.json` の `protocol` との重なり。宣言より新しい版を話すプロバイダも、承認された宣言の範囲で話す）を出し、**同じMAJORの中で共通する最大のMINOR**を使う。重なりがなければ、そのプロバイダは `ATTENTION`（理由 `PROTOCOL_MISMATCH`、双方の範囲）にして機能を有効にしない。
- 規則セット（手数料・拘束の規則。[costs.md](costs.md)・[trading.md](trading.md#44-brokerの規則provider)）は QRP のデータで、**プロバイダには属さない**（接続のないBacktestが使うため）。プロバイダは `rules.ruleset` でIDを名乗るだけ。規則セットの版（`ID@版`）、プロバイダの版（`provider.version`）、この規格の版は**別の軸**として混ぜない。
- 版の数字は3か所で使う。**混ぜない**: ①この文書の版（先頭の行。決まりを足した順の番号。0.4）、②`hello` で交わす版（上の交換。QRP が今話せるのは 0.1〜0.2。`SUPPORTED`）、③適合検査の実行器が確かめる範囲（§12。`conformance.py` の題の「0.1」は書き出しの版の名残で、検査は 0.2・0.4 の項目も含む）。①が ② より先に進んでいても、足した機能は任意なので、②で話す版を上げなくても旧い提供元はそのまま動く。
- 判定ラベル・「安全」「推奨」の語を、宣言にも応答にも入れない。宣言は事実だけを書く。
- データ層（Data Planeへ書く側）: 0.2 で、プロバイダの履歴（`market.history`）をQRPがData Planeへ取り込む道を足した（§3.3・§4.5）。**QRPが取り込むのは、宣言された事実から使えると分かるものだけ**で、今は1分足のBID・ASK（`fx_bar_m1`）。日本株の日足・財務などは組み込みの取得元（J-Quants）のままで、プロバイダの日足は取り込まない（決定 2026-11-23）。

### 0.1 版の約束（何が安定で、何が仮か）

この文書の各部分が、今どの状態か。**今ある約束を1か所に並べ直した表**で、新しい約束は足していません（根拠は右の欄の節）。ラベルは上のとおり（無印=決まった振る舞い、**既定**、**未決**、【予約】、【提案】）。

| 部分 | 状態 | 根拠 |
|---|---|---|
| 輸送（標準入出力の1行1JSON）、メッセージの形、`hello`・`spec`、エラーの形、冪等、段階の強制 | 決まった振る舞い（0.1 から） | §2・§5 |
| 口座系（`accounts.list`・`account.balance`・`account.positions`・`orders.*`・`fills.list`）と、能力宣言（`features`・`markets`） | 決まった振る舞い（0.1 から） | §3.1・§3.2・§4.2・§4.3 |
| 新規・決済・預ける注文（`position_effect`・`close.positions`・預ける注文）と `orders.amend` | **既定**（0.3 で任意に足した） | §4.6・§4.7・§13 |
| 履歴 `market.history` と `datasets` | 決まった振る舞い（0.2 から） | §3.3・§4.5 |
| 系列 `data.datasets`・`data.read` | **既定**（0.4、2026-12-12）。`hello` で話す版の範囲は 0.1〜0.2 のままで、`spec.data` は版の番号によらず読む | §3.4・§4.8・§11・§13 |
| 口座の決まり `account_rules` | 任意。書かなくてよい | §3.5 |
| 通知の枠（`session`・`attention`・`spec.changed`・`account`・`orders`・`fills`、`epoch`・`seq`・欠けの検出） | 決まった振る舞い（0.1 から） | §7 |
| **相場の通知と現在値**（`market.quote`・`market.ticks`・`market.snapshot` の形） | **仮の形**。QRP が今読む形を書いてあるだけで、**版の約束にはまだしない**。形が変わりうる | §4.4・§7 |
| `market.depth`・`market.bars.minute` | 名前だけ【予約】。形は決めていない | §3.2・§7 |
| 規約の宣言 `terms` | 決まった振る舞い（提供元の規約を事実として宣言する。QRP は宣言を検査しない） | §9 |
| 配置と起動（`install`・`launch`、宣言ファイルの置き方、承認） | **既定**（同梱のプロバイダーの承認を新しい版へ引き継ぐ決まりだけ **決定**、2026-12-01） | §10・§10.1 |
| WebSocket・HTTP の輸送 | 定めない【予約】 | §2.1 |

- **0.x の間は MINOR でも壊してよい**（§0 の上の規則。実口座で確かめていないため）。仕様書・適合検査の実行器・`mock` は**同じ版でそろえて**配る（検査は §12、配る物の中身は §10 の `provider-kit/`）。
- 「仮の形」を使うプロバイダーを作る人へ: 受け手は知らない欄と `x-` で始まる名前を無視するので、足す側（`x-` の欄）は安全です。形そのもの（欄の名前・型・単位・順序・重複の扱い）には依存しすぎないでください。
- 【提案】仮の形を版の約束に入れる条件の案: 実口座で確かめ、形・単位・順序・重複の規則を確定した版（`1.0` の条件と同じ「実口座の読み取り・少額の発注の確認、適合検査が通る」に合わせるか、相場の通知だけ先に決めるかは**未決**）。決めるまでは、上の表のとおり仮の形のままです。

### 0.2 版の数え方（6つの軸、**既定**、2026-12-29）

版は6つの軸に分け、名前と上げる規則を最初の版で固定する。**軸を混ぜない**（0.1 の上の「版の数字は3か所」の続き。今ある約束を並べ直したもので、動きは変えない）。

| 軸 | 何の版 | どこに書く | 上げる時 |
|---|---|---|---|
| ① 通信規格 | `hello` で交わす版（`MAJOR.MINOR`） | §0・§2.2 | §0 の規則（MINOR=足すだけ、MAJOR=意味・必須・名前を変える） |
| ② 接続の版 | プロバイダーの版（宣言 `provider.json` の `version`、`spec` の `provider.version`） | §3・§10 | 宣言や動きが変わる時。宣言が変われば承認し直し（§10） |
| ③ データの意味の版 | dataset の `schema_version`（Data Plane の relation 名の `v<N>`） | §3.4・[data.md 4.23](data.md#423-プロバイダーが宣言したrelation既定2026-12-12) | 意味・型・単位を変える時。別の relation になり前の行は残る。列を足すだけ（`extends`）は上げない |
| ④ 直読の形 | 外の読み手が解釈する配置・単位・欠損・世代の固定の約束の版 | [data.md 4.28](data.md) | 公開した約束が無い間は番号を持たない |
| ⑤ 内部の保存 | Data Plane の manifest `format` | [data.md 3章](data.md#3-出力data-planeのrelation) | 本体が列を足す時。②③とは別に数える |
| ⑥ 配る版 | リリース版（`vYYYY.MM.DD.N`）と、配る物の `BUILD_ID`（更新の同一性） | リリースノート | 配る時。リリースノートに「Provider Spec x.y に対応」と書く（§0） |

- **互換の原則**: 古い側が、知らない欄を**安全に無視できる**時だけ、互換（足すだけ）とする。欄を縮める・並べ替える・意味や型や単位を変えるのは互換ではなく、版を上げる（①は MAJOR、③は別の relation）。無視してはいけない機能（知らないまま動くと値や安全が変わる物）は、**開始の前に断る**べきで、その印の名前を §3.6 に予約した（今は働かない）。
- **今の QRP の動き**（事実）: 受け手は `spec` の知らない欄と `x-` で始まる名前を無視する（§0）。宣言ファイル `provider.json` は知らない欄を断る（足した欄 `hosts`・`synthetic` は、足した版の QRP だけが受ける）。

## 1. 用語

| 語 | 意味 |
| --- | --- |
| プロバイダ | この規格を話す子プロセス。会社のAPIやゲートウェイ（OpenD、IB Gateway/TWSなど）へのつなぎ |
| ゲートウェイ | 会社が配るログイン済みの常駐アプリ。ログイン（暗証番号・2要素）はここが持つ |
| 消費側 | QRPの中で、プロバイダの口座・相場を使う部分（台帳、画面、レポート） |
| 段階 | 口座ごとにQRPが持つ「どこまで書いてよいか」（0 コードのみ / 1 読み取り / 2 手動承認で少額 / 3 注文案を確認後に発注 / 4 自動）。段階を上げるのは毎回ユーザーの明示承認 |

## 2. 輸送とメッセージ

### 2.1 輸送

メッセージ（§2.2）は、どの輸送でも**1行に1つのJSON**（UTF-8、改行区切り、1行の上限 1 MiB）で、中身は輸送に依らない。標準入出力の文字コードは機械の既定に任せず、プロバイダーが自分でUTF-8にする（Pythonは端末でない標準入出力を機械の既定で開く。日本語のWindowsではcp932になり、日本語を含む行が読めず接続できない。`examples/` の2つは起動の最初に `utf8_stdio()` で決める）。

| 輸送 | 寿命 | 使うとき |
| --- | --- | --- |
| **stdio** | spawn | QRPが子プロセスを起動し、標準入力にQRP→プロバイダ、標準出力にプロバイダ→QRPを流す。標準エラーは人が読むログ専用で、**秘密と相場の値を書かない**。標準出力にはメッセージ以外を書かない。mock・適合検査・開発・日バッチだけの読み取り向け |
| **UDS**（Unixドメインソケット） | attach | 同じPC。ソケットのファイルは本人だけが読み書きできる（0600）。QRPから接続する。Windowsでは使えない |
| **TCP+TLS** | attach | 別のPC（Windows専用のkabuステーションのつなぎなど）。QRPから接続する。サーバー証明書の sha256 指紋をQRPの設定に固定し（ピン留め）、認証は `hello.params.auth.token` に載せる。【QRP側は未実装】 |

- WebSocket・HTTP は定めない【予約】。ssh越しの標準入出力は採らない（プロバイダの寿命がQRPに結ばれるため。`launch: spawn` の `command` に書けば使えるが、常時接続には向かない）。
- **spawn の子プロセスは、標準入力がEOFになったら自分で終わる**（QRPが落ちたときに孤児を残さない）。必須。**attach のプロバイダは、接続が切れても終わらない**（`shutdown` は「このセッションを閉じる」で、プロバイダは終わらない）。
- spawn の起動は、環境変数を空にして必要なものだけ渡す（`PATH` などの探索に要るものと、宣言ファイルが名指しした `env_pass`）。QRPのJ-Quants・AIの鍵などはプロバイダへ渡さない。QRPはプロバイダに秘密を渡さない。
- **セッションは1プロバイダにつき同時に1つ**。2つ目の接続は、`hello` に `SESSION_BUSY`（`retryable: true`）で断る。無通信が `limits.session_idle_s` 続いたら、プロバイダは自分からセッションを閉じてよい（QRPは `ping` で保つ）。

### 2.2 メッセージの形（JSON-RPC風）

```
要求   {"id": 7, "method": "orders.place", "params": {…}}
応答   {"id": 7, "result": {…}}
失敗   {"id": 7, "error": {"code": "BROKER_REJECTED", "message": "…", "retryable": false, "needs_human": false, "detail": {…}}}
通知   {"event": "orders", "epoch": "e3", "seq": 12, "at": "2026-11-19T01:02:03Z", "data": {…}}
```

- `id`: QRPが付ける整数（接続内で一意）。プロバイダは同じ `id` で1回だけ応答する。応答の順序は要求の順序と同じでなくてよい。
- 要求はQRP→プロバイダ。通知（`event`）はプロバイダ→QRP。**プロバイダがQRPへ要求を送ることはない**。
- 時刻は UTC の RFC 3339（`Z`）。日付は `YYYY-MM-DD`（東京の暦。市場が違えばその市場の暦）。
- **金額・数量・価格は10進の文字列**（`"1234567.5"`）。JSONの数に載せない（丸めを避ける）。株数は整数の文字列。通貨は ISO 4217（`"JPY"`）。
- 銘柄は `{"market": "JP", "symbol": "9831"}`。`market` は `JP`・`US` など。QRP内部の銘柄ID（`JP_9831`）との対応はQRPが持つ。
- 未知のメソッドには `error.code = "METHOD_NOT_FOUND"`。未知の欄は無視する。

### 2.3 `hello` と `spec`

```
→ {"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.2"},
     "client": {"name": "qrp", "version": "vYYYY.MM.DD.N"}, "stage": 1}}
← {"id": 1, "result": {"protocol": "0.1", "provider": {"name": "mock", "version": "0.1.0"}, "epoch": "e1",
     "instance": {"id": "i-7f3a", "started_at": "2026-11-20T00:00:00Z"}, "now": "2026-11-20T01:02:03Z"}}
→ {"id": 2, "method": "spec", "params": {}}
← {"id": 2, "result": { …宣言（§3）… }}
```

- **秘密の値**（2026-11-26）: 宣言の `params` に `kind: "secret"` があり、その値が設定されていれば、QRPは `hello.params.secrets`（`{名前: 値}`）に載せる。設定されたものだけを載せ、宣言がなければ欄ごと出さない。秘密は `hello` 以外（`command`・環境変数・ログ・状態の表示）には出さない。
- `hello` は接続のたびに最初に1回。`stage` はQRPがこの接続で許す最大の段階（0〜4）。**プロバイダは自分の資格情報が許す以上の機能を宣言しない**。QRPは `stage` を超える書き込みを呼ばない。
- 版が合わなければ `error.code = "PROTOCOL_MISMATCH"`、`detail: {"provider": {"min", "max"}}`。
- **`hello.provider.version` は、置かれた宣言 `provider.json` の `version` と同じ文字列でなければならない**（2026-11-24）。違えばQRPはつながず、`ATTENTION`（理由 `VERSION_MISMATCH`、`needs_human`）にする。メッセージに両方の版を出す。設定か承認が変わる、または `start` し直すまで再試行しない。理由: 承認の対象は宣言ファイルで、版を置き直したあとに前の版の常駐が残っていると、承認していない版につながってしまうため（本番で、置き直す前の版の常駐に再接続した）。
- `epoch` は**通知の `seq` が続いていることを保証できる範囲**の識別子で、セッションごとに新しくなる。セッションの途中でも、プロバイダが自分の見ているものを作り直したとき（ゲートウェイへの再接続など）は新しい `epoch` を出し、以後の通知はその `epoch` で数え直す。受け手は `epoch` の変更を「状態を問い合わせで取り直す」合図にする（§7）。
- `instance` は**プロバイダのプロセス**の識別（`id` はプロセスごとに新しい、`started_at` はその起動時刻）。attach で、QRPを入れ替えてもプロバイダが動き続けていたかを見分ける事実。`now` はプロバイダの時計（QRPは差を `clock_skew` として出す）。どちらも任意だが、attach のプロバイダは返す。
- `spec` は何度呼んでもよい。宣言が変わったら通知 `spec.changed` を出す（§7）。

## 3. 能力宣言（`spec`）

```
{ "provider": {"name": "…", "version": "…"},
  "protocol": {"min": "0.1", "max": "0.1"},
  "kind": "manual | virtual | external",
  "execution": "HUMAN | SIMULATED | API",
  "connection": {"always_on": true,
                 "planned_cuts": [{"name": "daily_restart", "at": "03:30", "tz": "Asia/Tokyo", "duration_min": 10}],
                 "reauth": {"every": "weekly", "human": true}},
  "limits": {"subscribe_lines": 100, "rate_limit": "10/s", "open_orders": 5, "session_idle_s": 60, "events_per_s": 50},
  "features": { … §3.1 … },
  "markets": { … §3.2 … },
  "rules": {"ruleset": "RATE"},
  "account_rules": { … §3.5 … },
  "terms": { … §9 … } }
```

- `kind`: `external`=会社のAPIにつなぐ、`virtual`=QRPのエンジンが日足から約定を作る仮想口座、`manual`=人が会社の画面で取引してQRPに申告する。`virtual` と `manual` は**QRPが組み込みで持つ**（外部プロセスにしない。仮想口座の約定はBacktestとビット一致でなければならないため）。外部プロセスの `kind` は `external` だけ。
- `execution`: 注文を誰が実行するか（`HUMAN`・`SIMULATED`・`API`）。
- `connection.planned_cuts`: **予定された切れ目**（毎日の再起動、閉局、定時ログアウト）。QRPは切断がこの中なら `planned` として見せる（事実の表示）。
- `connection.reauth`: 会社の都合でログインのやり直しが要る周期（`every`: `daily`/`weekly`/…）と、人の操作が要るか（`human`）。QRPは周期を事実として出し、人の操作が要るときは `attention` を待つ。
- `limits`: 購読の枠（銘柄・ライン数）、呼び出しの上限（`rate_limit`）、同時に出せる未約定の注文の数（`open_orders`）、無通信でセッションを閉じるまでの秒（`session_idle_s`）、通知を押し出す秒あたりの上限（`events_per_s`）。QRPも同じ上限を守る。

### 3.1 `features`（口座系）

無い機能は書かない（QRPは隠すか、理由つきで無効にする。黙って代替しない）。

```
"features": {
  "accounts.list":     {},
  "account.balance":   {"fields": ["cash", "buying_power", "net_liquidation"], "source": "auto | declared"},
  "account.positions": {"source": "auto"},
  "orders.list": {}, "fills.list": {"cursor": "opaque"}, "orders.cancel": {},
  "orders.place": {
    "order_types": [{"kind": "MARKET", "session": "OPEN", "valid": ["DAY"], "venue": "BROKER | EXCHANGE", "rules": "RATE"}],
    "amend": false,
    "idempotency": "client_id | sequence | remark | order_ref | none",
    "min_unit": 100, "odd_lot": false, "partial_fills": true,
    "cutoffs": {"MARKET_OPEN": {"time": "08:55", "tz": "Asia/Tokyo", "kind": "BROKER_DEADLINE | ADVISORY"}} },
  "events": {"topics": ["session", "orders", "fills", "account"]} }
```

- `order_types` は**種別×時間帯×有効期間の組の開いた一覧**。QRPが**実装して発注に使う**のは `MARKET`×`OPEN`（寄付き成行）だけ。ほかの種類は、バックテストでの再現ルールを決めてから使う。宣言してあっても QRP は送らない。
- `order_types[].venue`: その注文がどこで執行されるか（`BROKER`=会社が預かる〔逆指値など〕、`EXCHANGE`=取引所へ出す）。`rules`: その種類の手数料・拘束の規則セットのID（注文の種類ごとに違う会社がある。§0 の `rules.ruleset` は口座全体の既定で、これが上書きする）。
- `idempotency`: 同じ `client_id` の再送で二重に出ない仕組みを、会社のどの機構に写したか。写せない会社は `none` と書き、QRPは再送せず `orders.list` で確かめる（§5.3）。**`none` のプロバイダは、`client_id` と会社の注文番号の対応表を永続化する**（プロセスが再起動しても、`orders.list` で `client_id` を探せるように）。
- `cutoffs.kind`: `BROKER_DEADLINE`=会社の締め切り（過ぎたら出さない）、`ADVISORY`=目安。
- `source: declared` は、会社から機械で取れず、人が申告する値（`manual`）。

### 3.2 `markets`（市場ごとの機能、相場系を含む）

市場に依る機能は `markets.<JP|US|…>` に置く。

```
"markets": {"JP": {
  "universe":         {"access": "GRANTED", "fields": ["lot_size", "listed_on", "delisted_flag"], "includes_delisted": "UNKNOWN"},
  "market.snapshot":  {"access": "DENIED", "reason": "NO_QUOTE_RIGHT", "fixable_by_user": "UNKNOWN"},
  "market.history":   {"access": "GRANTED",
      "granularity": {"DAY": {"depth_days": 7300, "max_bars_per_call": 5000}, "MIN1": {"depth_days": 7, "max_bars_per_call": 1000}},
      "adjust": ["NONE", "FORWARD"], "includes_delisted": "NO",
      "quota": {"unit": "instrument_per_window", "window_days": 7, "limit": 100}, "rate_limit": "10/30s",
      "terms": { … §9 … }},
  "market.subscribe": {"access": "GRANTED",
      "kinds": {"quote": {"access": "GRANTED", "throttle_ms": 400}, "bars.minute": {"access": "UNTESTED"},
                "depth": {"access": "GRANTED", "levels": 10}, "ticks": {"access": "DENIED", "reason": "NOT_SUPPORTED"}},
      "consumes": ["subscribe_lines"], "quotas": {"subscribe_lines": 50}},
  "orders.place":     {"access": "UNTESTED", "order_types": [ … ], "min_unit": 100, "odd_lot": false} }}
```

- `access`: `GRANTED` / `DENIED`（`reason` つき）/ `UNTESTED`（宣言だけで実機未確認）。**黙って「使える」と見せない**。QRPは `UNTESTED`・`DENIED`・`UNKNOWN` を満たした条件に数えない（書き込み系は特に）。
- `reason` は開いた一覧（例: `NO_QUOTE_RIGHT`・`NOT_SUPPORTED`・`NOT_LOGGED_IN`）。`fixable_by_user` は購入や再ログインで直るかの**事実**（`YES`/`NO`/`UNKNOWN`）。「直る」とは書かない。
- 共有の枠（購読ライン、履歴枠）は `consumes`（使う枠の名前）と `quotas`（枠の大きさ）で表す。
- 相場の**データの形**: 履歴の足（`bar`）は 0.2 で決めた（§3.3・§4.5）。現在値・板・購読の足の形は決めない【予約】。`market.snapshot`・`market.history`・`market.subscribe` の宣言（誰が何を持つか）は 0.1 から有効で、メソッドの中身は §4.4。

### 3.3 履歴で取れるもの（`market.history` の `datasets`、0.2）

決定（2026-11-23）: プロバイダは利用者が作るので、**規格を想定した会社で決め打ちにしない**。プロバイダは「取れるもの・取れないもの」を事実として宣言し、QRPはその事実から、使えるものを最大限使い、使えないものは理由つきで出す。

```
"market.history": {"access": "GRANTED", "rate_limit": "1/s", "terms": { …§9… },
  "datasets": [
    {"id": "fx.m1", "shape": "bar", "class": "FX", "symbols": ["USD_JPY"],
     "granularity": {"MIN1": {"from": "2023-10-28", "max_span_s": 86400}},
     "sides": ["BID", "ASK"], "fields": [],
     "access": "GRANTED", "rate_limit": "1/s", "terms": { … } } ] }
```

| 欄 | 意味 | 書かないとき |
| --- | --- | --- |
| `id` | プロバイダが付ける、変えない名前。`market.history` の `dataset` に渡す | datasetとして数えない |
| `shape` | 行の形。0.2 が決めるのは `bar`（足）だけ。ほかは `x-` で始まる名前 | datasetとして数えない |
| `class` | 何の値か（`FX`・`EQUITY`・`INDEX`・`CRYPTO`…。開いた一覧）。約定の足の取り込み先を決めるのに `CRYPTO` だけを使う（下）。ほかは事実の表示用 | 表示しない |
| `symbols` | 取れる銘柄の一覧。FXの通貨ペアは `基準通貨_相手通貨`（ISO 4217。`USD_JPY`） | 一覧なし（銘柄を名指しで頼む） |
| `granularity.<足>` | 取れる足（`MIN1`・`DAY`…）。`from`=取れる最初の日または時刻（UTC）、`max_span_s`=1回の要求で頼める最長の幅（秒） | `from` なし=最初は分からない、`max_span_s` なし=要求の数は分からない |
| `sides` | 1行が持つ側。`TRADE`（約定）・`BID`・`ASK` | 側なし（`bar` では使えない） |
| `fields` | 4本値のほかに持つ値（`volume`・`turnover`…） | なし |
| `access`・`rate_limit`・`terms` | dataset ごとの値。なければ `market.history` の値、`terms` はさらに `spec.terms`（§9の上書きの順と同じ） | `access` なしは許可に数えない。`rate_limit` なしは QRP が秒1回で呼ぶ |

- **書いていないことを、QRPは補わない**（要求の数・所要時間は「不明」と出し、保存の可否は許可に数えない）。
- **QRPが今使うもの**（事実からの判定。会社名・dataset名では決めない）: `shape` が `bar`、`granularity` に `MIN1`、`sides` に `BID` と `ASK` の両方、`access` が `GRANTED`、銘柄がQRPの通貨ペアの表（`qrp_data::FX_PAIRS`）にあるもの → [`fx_bar_m1`](data.md#413-fxの1分足fx_bar_m1) へ取り込む。余分な側・足・値があっても構わない（使わないだけ）。
- **約定の足**（2026-12-10、ユーザー許可: 足す（レバレッジ3銘柄））: `shape` が `bar`、`granularity` に `MIN1`、`class` が `CRYPTO`、`sides` に `TRADE`、`fields` に `volume`、`access` が `GRANTED`、銘柄がQRPの暗号資産の銘柄の表（`qrp_data::CRYPTO_SYMBOLS`）にあるもの → [`crypto_bar_m1`](data.md#422-暗号資産の1分足crypto_bar_m12026-12-10) へ取り込む。`BID` と `ASK` の両方を持つ dataset は、`class` が何であっても上の `fx_bar_m1` の道のままにする（前からの判定を変えない）。
- **使わないものは理由つきで出す**（`not_used.code` と事実の文）: `SHAPE_NOT_USED`、`GRANULARITY_NOT_USED`（1分足を宣言していない。日足だけなど）、`SIDES_NOT_USED`（BID・ASKの片方しかない。約定の足だけで、`class` が `CRYPTO` でないか出来高 `volume` を宣言していない）、`ACCESS_NOT_GRANTED`、銘柄ごとに `SYMBOL_NOT_DECLARED`・`SYMBOL_NOT_HELD`（取り込み先のrelationの銘柄の表にない）。使う形を足すのはQRPの版上げで、そのとき同じ宣言がそのまま使えるようになる。
- **保存の条件**（§9の突き合わせを、この機能で有効にする）: `terms.storable` が `YES` なら取り込む。`CONDITIONAL` なら、条件をユーザーが確かめた記録（いつ・どの条件。`providers/<名前>/state.json` の `history`）があるときだけ取り込み、条件の文が変われば確かめ直す。`NO`・`UNKNOWN`・宣言なしは取り込まない（`TERMS_NOT_STORABLE`）。
- **線引き**（決定 2026-11-23）: `market.history` で取った**確定した足**だけがバックテストの入力になる。購読（`market.subscribe`）で届く足をQRPが貯めること（リアルタイムの蓄積）は別の置き場・別の段で扱い、履歴の置き場に混ぜない【予約】。履歴を持たないプロバイダのデータは、蓄積の段ができるまでバックテストに使えない。

### 3.4 市場に属さないデータ（`data.datasets`、0.4）

決定（2026-12-12）: 利用者がプロバイダーから任意のデータ（オルタナティブデータ）を足せるようにする。足や口座と違って市場に属さないものがあるので、`markets` の外の `spec.data` に宣言する。QRPは宣言された事実から列を作り、Data Planeのrelationとして持つ（[data.md](data.md) 4.23）。

実装の状態（2026-12-12。下の最後の文は2026-12-26 に直した）: 宣言を読む所（`crates/qrp-provider` の `data`）と、宣言から取り込み先を決めて `data.read` をData Planeへ入れる所（`crates/qrp-cli` の `provider_data`、操作は §4.8）は**実装**。日次の取り込みの回（home 直下の file `provider-data-follow` に本人が書いた dataset だけ。[data.md](data.md) 4.23）、問い合わせから読む口（QQL の `series_catalog`・`series_rows`）、式から読む口（`import alt`。配る版では塞いである間がある。[dsl.md](dsl.md) §3）は2026-12-26 に**実装**。画面からオンにする口は未実装。下の表の「今は表示だけ」は、宣言として読んで一覧に出すが、まだ動きに使っていない欄。

```
"data": {"datasets": [
  {"id": "retail.footfall.d1", "shape": "series", "schema_version": 1,
   "title": "…", "description": "…",
   "entity": {"kind": "instrument", "class": "EQUITY", "scheme": "JP_CODE"},
   "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
   "fields": [{"name": "visits", "type": "decimal", "unit": "count", "description": "…"}],
   "publication": {"stamped": true, "lag": null, "availability": "next_day"},
   "storage": {"sealed": true}, "schedule": {"daily": true},
   "history_from": "2019-01-01",
   "access": "GRANTED", "rate_limit": "1/s", "terms": { …§9… } } ]}
```

| 欄 | 意味 | 書かないとき |
| --- | --- | --- |
| `id` | プロバイダが付ける、変えない名前。英小文字・数字・`.`・`_`。`data.read` の `dataset` に渡す | datasetとして数えない |
| `shape` | 行の形。0.4 が決めるのは `series`（観測の行。§4.8）だけ。ほかは `x-` で始まる名前 | datasetとして数えない |
| `schema_version` | 形の版（1以上の整数）。`fields` を足すだけなら同じ版。意味・型・単位を変えるなら上げる（QRPは別のrelationとして持ち、前の版の行は残る） | 1 |
| `title`・`description` | 人が読む名前と説明（事実だけ） | 表示しない |
| `entity.kind` | 行が何に結び付くか。`instrument`（銘柄。`scheme` が番号の体系、`class` は §3.3 と同じ）・`fx_pair`（`基準通貨_相手通貨`）・`currency`（ISO 4217）・`market`（全体に1つの値。行の `entity` は `*`）・`custom`（プロバイダが決める自由な鍵）。開いた一覧 | 使わない（`ENTITY_NOT_USED`） |
| `period.kind` | 行の `period` が日付（`date`）か時刻（`time`。UTC、RFC 3339）か | 使わない（`PERIOD_NOT_USED`） |
| `period.zone` | 日付の系列で、その日付がどの地域の日か（IANAの名前）。今は表示だけ | UTC |
| `period.frequency` | 値の間隔。ISO 8601 の幅（`PT1S`〜`P1Y`）か `irregular`（不定期の出来事） | 不明と出す |
| `fields[]` | 行が持つ値。`name`（英小文字・数字・`_`）、`type`（`decimal`・`integer`・`string`・`boolean`）、`unit`（単位の名前。開いた一覧）、`description` | `fields` が空なら使わない |
| `publication.stamped` | 行に公表時刻 `published_at` を付けるか | 付けないとみなす |
| `publication.lag` | 「ふつうは `period` のこの幅だけ後に公表する」という取得元の決まり（ISO 8601 の幅）。行に公表時刻が無い過去分を読めるようにする材料で、人が使うと選んだ時だけ使う。今は表示だけ（選ぶ口は未実装） | 無い |
| `publication.availability` | 公表された値を読んでよい最初の時。`next_day`（公表の翌日から）・`instant`（公表の時刻から）。QRPは宣言の写しと一緒に持ち、読む側が自分の市場の時計で当てる（§4.8）。ほかの値は使わない（`AVAILABILITY_NOT_USED`） | `next_day` |
| `storage.sealed` | 保存するファイルを暗号化するか（[data.md](data.md) 4.14 と同じ仕組み） | `terms.storable` が `CONDITIONAL` なら暗号化、`YES` なら平文 |
| `schedule.daily` | 日次の取り込みの回で取ってよいか。実際に取るのは、人が画面でオンにしたものだけ。今は表示だけ | 手で取る時だけ |
| `history_from` | 取れる最初の `period`。今は表示だけ | 最初は分からない |
| `access`・`rate_limit`・`terms` | §3.3 と同じ（なければ `spec.data` の値、`terms` はさらに `spec.terms`） | §3.3 と同じ |

- **書いていないことを、QRPは補わない**（§3.3 と同じ）。知らない `entity.kind`・`shape`・`type` のdatasetは、理由つきで「使わない」と出す（`SHAPE_NOT_USED`・`ENTITY_NOT_USED`・`PERIOD_NOT_USED`・`FIELD_TYPE_NOT_USED`・`AVAILABILITY_NOT_USED`・`ACCESS_NOT_GRANTED`）。`id`・`fields` の `name`・プロバイダーの名前がrelationや列の名前にできない時（使える字でない、重なる、QRPが付ける列 `entity`・`usable_from`・`period`・`period_end`・`published_at`・`fetched_at`・`batch` と同じ）は `NAME_NOT_USED`。プロバイダーの名前が、QRPが自分で読む取得元の名前（`jquants`・`jpx`・`boj`・`ecb`・`cftc`・`bis`）と同じ時も `NAME_NOT_USED`（その名前のrelationはQRPが持つ。[data.md](data.md) §4.24）。
- **用途を決め打ちにしない**: 頻度は秒から年・不定期まで、対象は銘柄・通貨・ペア・全体・自由な鍵まで、同じ形で宣言する。日足や特定の市場を前提にしない。
- **保存の条件**は §3.3 と同じ突き合わせ（`terms.storable`）。`storage.sealed` が真のdatasetは、Data Planeの暗号化がオフの機械では取り込まない（`SEALING_OFF`）。
- **読んでよい時刻はQRPが決める**（§4.8）。プロバイダの申告（`published_at`・`lag`）は材料で、取得した時刻はQRPが付ける。

### 3.5 口座の決まり（`account_rules`、任意。2026-12-13）

会社が口座に課す決まりのうち、試算と Paper の数量に効くものを、プロバイダーが分かる範囲で宣言する。書かなくてよい（書かないプロバイダーは今までどおり）。

```
"account_rules": {
  "proceeds": "next_decision | same_morning",
  "margin": {"margin_rate": 0.30, "margin_rate_leveraged": 0.60, "min_margin_jpy": 300000,
             "maintenance_rate": 0.20, "interest_rate": 0.028, "term_months": 6},
  "as_of": "2026-12-13" }
```

| 項目 | 意味 |
|---|---|
| `proceeds` | 約定前の売りの見込み代金を、同じ朝の買いの余力に数える（`same_morning`）か、数えない（`next_decision`）か |
| `margin.margin_rate` | 信用の買い建ての委託保証金率（0 より大きく 1 以下の数） |
| `margin.margin_rate_leveraged` | レバレッジ型・インバース型の ETF・ETN の委託保証金率 |
| `margin.min_margin_jpy` | 最低保証金（円、整数） |
| `margin.maintenance_rate` | 最低保証金維持率 |
| `margin.interest_rate` | 買い方金利（年率） |
| `margin.term_months` | 返済の期限（月） |
| `as_of` | 会社の決まりを読んだ日（`YYYY-MM-DD`） |

- **分からない項目は省く**。`null` や既定の数で埋めない。QRP は省かれた項目を作らない（利用者が要求に書くか、[quantity-engine.md 4.1b](quantity-engine.md) の省略時の値になり、金利はどちらにも無ければ実行を断る）。
- 数は JSON の数で書く（口座の残高のような金額の文字列ではない）。知らない項目があれば、その宣言全体を読めないものとして扱い、実行を断る（一部だけ使うことはしない）。
- 使い方（[quantity-engine.md 4.1c](quantity-engine.md)）: 試算・Paper の要求の `account_spec.from` にプロバイダーの名前を書くと、Service は**承認済み**のそのプロバイダーの、いま持っている `spec`（接続中のもの、切れていれば最後に見たもの）からこの宣言を読む。そのためにプロバイダーを呼ぶことはしない。承認していない・一度もつながっていないプロバイダーは400。取った値は実行に写しとして残るので、後で宣言が変わっても作った実行の結果は変わらない。
- 宣言は事実の申告で、QRP は会社のページと突き合わせない。値の出どころと日付（`as_of`）はプロバイダーの責任で、QRP は実行に `from`（プロバイダーの名前）と `as_of` を記録する。
- 口座ごとに決まりが違う会社（口座の種類で率が違うなど）は今の形では宣言できない【未着手】。空売りの決まり（逆日歩・貸株料）は持たない。

### 3.6 予約した欄（`state`・`requires`、**予約・未実装**、2026-12-29）

名前だけを予約する。**書いただけでは何も働かない**。

- `state`（`spec` の任意の欄。`{"version": …, "min_readable": …}`）: プロバイダーが**自分でためる物**（例: 取得元の原本の置き場。Data Plane の外）の版と、読める最小の版を、**接続ごとに独立して**宣言する欄の名前。**今の QRP はこの欄を読まず、書いても版の検査も更新の前の確認も書く前の断りも働かない**（無視する）。この欄を知らない QRP・SDK・適合検査も無視し、誤りにはしない。欄を読む版の QRP が入った時に初めて働き、その時は `state` の無い旧い接続を「管理の対象が不明」（ためていないとは決めつけない）として扱い、新しすぎて読めない・読めても安全に書けない `state` は、何も書かずに断る。形と振る舞いは、その版の仕様で決める。
- `requires`（`spec` の任意の欄。機能名の配列）: 知らない受け手が**開始を断る**ための印の名前。**今の QRP はこの欄を読まず、知らない機能があっても開始する**。書いただけで守られるとは読まない。
- 置き場は `spec` だけ。`provider.json` には置かない（宣言ファイルは知らない欄を断るため、今の QRP では承認の前に読めなくなる）。
- 予約の理由: 外の作者が SDK の公開後に別の名前の欄を使い始めると、後から直せないため。

## 4. メソッド

「許す段階」は、QRPがその段階未満ではそのメソッドを呼ばないことを表す。**プロバイダは段階を信用せず、自分でも資格情報の範囲外を拒否する**（二重の鍵）。

| メソッド | 許す段階 | 要る機能 |
| --- | --- | --- |
| `hello`・`spec`・`ping`・`shutdown` | 0 | — |
| `accounts.list`・`account.balance`・`account.positions`・`orders.list`・`fills.list` | 1 | 同名の `features` |
| `subscribe`・`unsubscribe` | 1 | `events` |
| `orders.place`・`orders.cancel` | 2〜 | 同名の `features` |
| `orders.amend`（§4.7、任意） | 2〜 | `orders.place` の `amend` |
| `market.snapshot`・`market.history` | 1 | `markets.<市場>` の同名の機能 |

### 4.1 `ping`・`shutdown`

- `ping` → `{"at": "…"}`。QRPは一定間隔で呼び、連続して返らなければ切断として扱う（spawn はプロセスの、attach は接続の）。**長い読み（`data.read`・`market.history`。提供元が自分の時間で切り、続きを cursor で返す呼び）の返事を待っている間は、その呼びの待ち時間の範囲で、`ping` を送らず、返らなくても数えない**（1つの要求ずつ処理する提供元は、長い読みの間は `ping` に答えられない。それを切断としない）。ほかの呼び（注文・取消・照会・購読）は何も免除しない。注文が出ている間は、読みがあっても免除しない。免除は、提供元が答えを返していない最も古い呼びの待ち時間(30 秒)で打ち切る。提供元が途中で通知を送り続けても、延びない(返事の行だけがそれを動かす)。呼びが重なって続いても、延びない。一度 `ping` が返らなかった後は、免除しない。読みが時間内に返らなければタイムアウトで、そのあとは `ping` が1回返らないだけで切断として扱う。固まった提供元が見つかるまでは、最大で次のとおり(`ping` 10 秒ごと・返事 5 秒・呼び 30 秒の既定)。呼びが無い時は約 15〜25 秒(今までどおり)。注文・取消・照会・購読の最中も同じ。長い読みを待っている最中に固まれば、約 45 秒以内(読みの待ち 30 秒＋次の `ping` まで最大 10 秒＋返事 5 秒)。固まった後 10 秒以内(次の `ping` の前)に長い読みが来た時だけ、約 55 秒以内。`ping` に返事を返し続ける提供元は、生きているものとして扱う(今までと同じ)。
- `shutdown` → 応答を返してから終了する。応答しなくてもEOFで終わる。

### 4.2 口座の読み取り

- `accounts.list` `{}` → `{"accounts": [{"account": "…", "label"?: "…", "env": "REAL | PAPER | SIMULATED | UNKNOWN", "currencies": ["USD", "JPY"], "base_currency": "USD", "trade_access"?: {"JP": "GRANTED", "US": "DENIED"}, "kind"?: "…", "sub_accounts"?: […], "identified"?: true, "account_settings"?: {…}, "unavailable"?: {"<欄>": "<理由コード>"}}], "as_of": "…"}`。プロバイダが**見える口座**の一覧（QRPが口座を知る入口）。
  - `account` は不透明な文字列（口座番号を含みうる）。以後の `account.balance` などの `account` 引数にそのまま渡す。画面は末尾だけ出し、ログ・LAN・リモート入口・MCPには出さない。
  - `env` は**プロバイダが宣言する事実**で、QRPは推測しない（根拠はプロバイダの `spec` の `note` に書く）。`UNKNOWN` を実口座とみなして先へ進めない。`SIMULATED` はプロバイダ内の模擬口座。画面は判定語（「安全」「本番」）で言い換えない。
  - `trade_access` の値は `GRANTED | DENIED | UNKNOWN`。`identified: false` は、口座番号が取れず「ログイン中の口座」としか言えない場合（既定は `true`）。`account_settings` は口座ごとの設定の宣言（例: 最低単元の違い）。
  - **取れない欄は省く**。`null` や `0` で埋めない（AGENTS.md §5）。省いた欄の理由は、その行の `unavailable`（`{"buying_power": "NOT_READY"}` のように理由コードつき）に添える。これで「宣言していない」「読めなかった」「値が 0 / なし」の3つが区別できる。
- `account.balance` `{"account"?: "…", "refresh"?: true}` → `{"balances": [{"currency": "JPY", "cash": "…", "buying_power"?: "…", "net_liquidation"?: "…", "unavailable"?: {…}}], "as_of": "…", "method": "auto | declared"}`。
  - **`as_of` は、会社の値をプロバイダが受け取った時刻**（問い合わせた時刻ではない）。購読で最新値を持つプロバイダは、問い合わせのたびに会社へ聞かず、持っている値と `as_of` を返してよい。使った欄のうち最も古い受け取り時刻を `as_of` にする。
  - `refresh: true` は「最新を取り直してから返す」任意の依頼。プロバイダは会社の上限（最小間隔）の内側なら取り直さず、`as_of` は変わらない。
  - 通貨ごとに行を分ける。QRPは**円換算しない**。基準通貨の行だけが持つ欄（買付余力など）は、他の通貨の行から省く。
  - 通知 `account` の `data` は、この応答と同じ形（`balances`・`as_of`・`method`、複数口座なら `account` を添える）。更新が届いたら流してよい（間引きの間隔はプロバイダの設定で、規格には入れない）。状態の正は問い合わせ。
- `account.positions` `{"account"?: "…"}` → `{"positions": [{"instrument": {…}, "quantity": "…", "avg_price": "…"?, "market_value"?: "…", "currency": "JPY"}], "as_of": "…"}`。信用建玉・現物の別を持つ会社は `kind` を足してよい（任意）。`market_value` は任意（返せないときは、宣言の相場の機能から読む）。
- `account` は複数口座をもつ会社の口座の指定（`accounts.list` が返した値）。省略は既定の1つ。複数あって指定がなければ `ACCOUNT_AMBIGUOUS`（`retryable: false`）。`accounts.list` を宣言しないプロバイダは、既定の1口座だけを扱う。

### 4.3 注文

注文は `client_id`（QRPが決定的に付ける）で識別する。

- `orders.place` `{"client_id": "…", "account"?: "…", "instrument": {…}, "side": "BUY | SELL", "quantity": "100", "order_type": {"kind": "MARKET", "session": "OPEN", "valid": "DAY"}, "decision_day": "YYYY-MM-DD"}` → 注文の記録（下）。
  - **冪等**: 同じ `client_id` なら新しく出さず、既存の記録を返す。会社の機構に写せなければ（`idempotency: none`）、`orders.list` で同じ `client_id` を探せるようにする。QRP は、台帳に「送った」と書いてから初めて送る注文に `x-first_send: true` を付ける（その `client_id` は二度と送らない）。プロバイダーは、そのとき会社での重複の照会を省いてよい。同じプロセスが送った `client_id` の確認は残す（受け手は知らなければ無視してよい）。
  - 宣言していない `order_type`、`min_unit` の倍数でない数量などは `error.code = "ORDER_NOT_ALLOWED"`（`retryable: false`）。QRPも事前に同じ検査をする。
- `orders.cancel` `{"client_id": "…"}` → 注文の記録。取消できない状態は `error.code = "CANCEL_NOT_ALLOWED"`。
- `orders.list` `{"day"?: "YYYY-MM-DD", "client_id"?: "…"}` → `{"orders": [記録…], "as_of": "…"}`。**正は問い合わせ**: 状態が不明になったとき（送信の時間切れ、再接続）は、QRPはこれで確かめ、盲目的に再送しない。`day` は日本時間の暦日（0:00 に変わる）。QRP は `day` を付けた時も付けない時も、日本時間の日付で渡す。
- **注文の記録**: `{"client_id", "broker_order_id"?, "instrument", "side", "quantity", "order_type", "state", "filled_quantity", "avg_price"?, "reason"?, "updated_at"}`。
  - `expires_at`（任意、**既定**、2026-12-04。長期の運用でも期限を見落とさないため）: かかっている注文を、会社が自分の期限で取り消しうる最も早い時刻（UTC の RFC3339）。会社に期限がない・分からないなら書かない。IFD・IFDOCO は、脚ごとに `x-legs[].expires_at`。会社の元の値は `x-` の欄に残してよい（gmo-fx は `x-expiry_raw`）。QRP は会社ごとの日数を持たず、この値だけを読む（[live.md](live.md) §4）。会社の期限が日付だけなら、早い側の時刻に寄せる（GMOコインは、その日の 06:00 日本時間。IFD・IFDOCO の決済の注文は新規の約定から30日、ほかの注文は出してから30日で取り消される〔GMOコインの FAQ、2026-12-04 に確認〕）。
- `state`: `PENDING`（受付済み・未約定）/ `PARTIALLY_FILLED` / `FILLED` / `CANCELLED` / `REJECTED`（`reason` に会社の理由）/ `EXPIRED`（失効）/ `UNKNOWN`（送信したが結果が分からない）。`UNKNOWN` はプロバイダが決めてよいが、QRPは送信の時間切れを自分でも `UNKNOWN` として扱う。

### 4.4 約定と相場

- `fills.list` `{"cursor"?: "…", "day"?: "YYYY-MM-DD"}` → `{"fills": [{"fill_id", "broker_order_id", "client_id"?, "instrument", "side", "quantity", "price", "fee"?: "…", "at"}], "next_cursor"?: "…"}`。`cursor` は**不透明**（プロバイダだけが解釈する）。なし（`null`）は当日分の全件。`fill_id` は会社内で一意で、同じ約定を何度返しても同じ（消費側が冪等に取り込む）。部分約定・複数約定・失効・未約定を持てる。
- `market.snapshot`（`{"keys": […]}`、`max_keys` を超えない）の**形は決めない**【予約】。宣言（§3.2）の `access` と `terms` だけが有効で、メソッドは `METHOD_NOT_FOUND` を返してよい。
  - **仮の形**（2026-11-25、QRPが今読む形。版の約束にはまだしない）: `{"keys"?: [銘柄]}` → `{"quotes": [{"symbol", "bid", "ask", "t"}], "as_of"}`。`bid`・`ask` は10進の文字列、`t` はそのレートの時刻（RFC 3339 UTC、小数秒可）。`keys` がなければ宣言した銘柄の全部。QRPは為替（`markets.FX`）でこれを読み、`GET /api/fx/ticker` で画面へ出す（保存しない。[qql.md](qql.md) 2.9d）。この形の見本は `mock` にはまだない（`mock` は `market.snapshot` を DENIED と宣言する）。話すのは同梱の為替プロバイダー（gmo-fx 0.2.0 で実装）で、そのソースを読めるとは限らない。この節の文だけが規格です。`market.history` は 0.2 で決めた（§4.5）。

### 4.5 `market.history`（0.2）

```
→ {"method": "market.history", "params": {"dataset": "fx.m1", "symbol": "USD_JPY", "granularity": "MIN1",
     "from": "2026-11-20T00:00:00Z", "to": "2026-11-21T00:00:00Z"}}
← {"result": {"rows": [{"t": "2026-11-20T00:00:00Z",
                        "bid": ["154.321", "154.330", "154.318", "154.325"],
                        "ask": ["154.323", "154.332", "154.320", "154.327"]}, …],
              "next_from": "2026-11-20T12:00:00Z", "final_through": "2026-11-20T21:00:00Z"}}
```

- `from <= t < to` の足を、`t` の昇順で重複なく返す。`t` は**足の始まり**（UTC、RFC 3339）。足の終わりで持つ会社のデータは、プロバイダが始まりに直す。日の区切りが会社ごとに違っても（例: 日本時間6時）、プロバイダがUTCの時刻に直して返す。
- 1行は、宣言した `sides` の側を小文字の名前で持つ（`trade`・`bid`・`ask`）。各側は `[始値, 高値, 安値, 終値]` で、値は**10進の文字列**（JSONの数にしない）。`fields` に宣言した値（`volume` など）は同じ名前の欄に10進の文字列で入れる。
- **値のない足は行を作らない**（週末・休止・取得元にない足）。前の値で埋めない。宣言した側の片方だけの行も作らない。
- 1回で返しきれないとき（`max_span_s` を超える、会社の上限など）は、返したところまでの続きを `next_from`（`from < next_from <= to`）で知らせる。`next_from` がなければ `to` まで答えたことになる。
- `final_through`（任意）: この時刻より前に始まる足は**もう変わらない**。QRPは確定した足だけを保存し、確定していない足の手前で止めて、次の取得でそこから頼み直す。書かなければ、QRPは「その1分が終わっていれば確定」とみなす。
- 失敗は §5.1 の形。期間や名前の誤りは `INVALID_PARAMS`、宣言していない dataset・足は `NOT_SUPPORTED`、会社の回数制限は `RATE_LIMITED`（`retryable: true`）。
- QRPは `rate_limit` の間隔を空けて呼ぶ（宣言がなければ秒1回）。プロバイダも自分で上限を守る（二重の鍵）。
- **QRP側の操作**（127.0.0.1 だけ。LAN・リモート・MCPには出さない）: `POST /api/providers/{名前}/history`。本文なし（`{}`）=datasets の一覧（宣言の事実と、取り込み先 `relation` または `not_used`）。`{market, id, symbol, from?, to?}`=計画（読むだけ: 期間・要求の数・所要時間・保存済みの最後の足・保存の条件）。さらに `fetch: true` と `human_confirmed: true`（条件つきの保存で未確認なら `terms_confirmed: true` も）=1回分の取り込み（最大20要求または10秒）で、`done` が真になるまで呼び手が繰り返す。期間の始まりは、`from` があればそれ、なければ前回の取り込みが届いた時刻（`state.json` の `history.<市場/id/銘柄/足>.through`）、それもなければ宣言の `from`。終わりは `to`、なければ今。1回分は1つのviewとして公開する（同じ値の再受領は何も変えない。[data.md](data.md#413-fxの1分足fx_bar_m1)）。答えの `untraded` は、約定の足（`crypto_bar_m1`）のうち出来高が0だった足の数（足は言われたとおり保存する。[data.md](data.md#422-暗号資産の1分足crypto_bar_m12026-12-10)。為替の取り込みでは0）。約定の足で、行に `trade` か `volume` が無いときも `PROVIDER_BAD_ANSWER`。答えが規格に合わない（期間の外の行・順序・10進でない値・宣言した側の欠け）ときは、その回の何も保存せず `PROVIDER_BAD_ANSWER`。コマンドは `qrp provider history <名前>`（一覧）、`qrp provider history <名前> <市場> <id> <銘柄> [--from 時刻] [--to 時刻]`（計画）、`--yes`（取り込み。条件つきは `--terms-ok`）。

### 4.6 新規と決済、建玉の指定、預ける注文（0.3、**既定**）

2026-11-27。為替の手動注文（損切りの注文を預ける・追加の注文・半分の決済）のために足す項目。**どれも任意**で、宣言しないプロバイダ（日本株の現物）は 0.2 のまま動く。`mock` は宣言しない（0.2 のまま動く）。この項目を話すのは同梱の為替プロバイダー（gmo-fx 0.5.0 で実装）で、そのソースを読めるとは限らない。この節の文だけが規格です。

- **既定**: この節の項目の名前・値・意味（下に **未決** と書いた行を除く）。GMO の API 文書と突き合わせて決めた形。プロバイダはこの形で実装してよい。
- 実装の状態（事実、2026-11-27）: QRPの側は、為替の手動注文（[live.md](live.md) §4）でだけ、この節の項目を読み、送る（`position_effects`・`order_types[].position_effect` の宣言、`position_effect`・`close.positions`・`bound`・`price`・`stop_price`・`limit_price`、建玉の `position_id`・`opened_at`・`side`、約定の `position_effect`・`position_id`・`realized_pnl`）。`close_order`・`client_id` の宣言・`attach` はまだ読まない（QRPは必ず建玉を指定し、`client_id` は半角英数36文字以内で作り、付ける注文は約定を見てから送る）。`hello` で話す版は 0.2 のまま。
  - **未決**: 話す版を 0.3 に上げる時期（足した項目は任意なので、0.2 のままでも動く）。

宣言（`features`）に足すもの:

```
"orders.place": {
  "position_effects": ["OPEN", "CLOSE"],
  "close_order": "FIFO | UNSPECIFIED",
  "client_id": {"charset": "ALNUM", "max_len": 36, "reuse_after_s": 86400},
  "order_types": [
    {"kind": "MARKET", "position_effect": "OPEN",  "bound": true, "attach": "NONE",       "venue": "BROKER"},
    {"kind": "MARKET", "position_effect": "CLOSE", "attach": "NONE",       "venue": "BROKER"},
    {"kind": "LIMIT",  "position_effect": "CLOSE", "attach": "AFTER_FILL", "venue": "BROKER"},
    {"kind": "STOP",   "position_effect": "CLOSE", "attach": "AFTER_FILL", "venue": "BROKER"},
    {"kind": "OCO",    "position_effect": "CLOSE", "attach": "AFTER_FILL", "venue": "BROKER"} ] }
```

- `position_effects`: 新規と決済を区別する市場（為替、信用）が書く。書いたプロバイダへの `orders.place` は `position_effect` が必須（なければ `INVALID_PARAMS`）。理由: 向き（`BUY`・`SELL`）だけでは、買いの建玉があるときの `SELL` が決済か新規の売り（両建て）かを会社が決めてしまうので、送る側が書く。
  - 手動の注文で、反対の向きの建玉があるときの `OPEN` をQRPが断るかは、口座の設定（`hedging`）で決まる（決定 2026-11-27、[live.md](live.md) §3・§4）。Strategy と試算は両建てなしのまま（[qql.md](qql.md) 2.11、[strategy.md](strategy.md)）。規格の項目は同じ。
- `close_order`: 建玉を指定しない決済が、どの建玉から減るか。分からなければ `UNSPECIFIED`（QRPは必ず建玉を指定して送る）。
- `client_id`: 会社の機構に写すときの制約。`charset` は `ALNUM`（半角英数だけ）か `ANY`、`max_len` は長さの上限、`reuse_after_s` はこの秒数より新しい ID を使い回さない約束（QRPは使い回さないので、プロバイダが重複を探す範囲の宣言）。書かなければ今までどおり（制約なし）。
- `order_types[].position_effect`: その種類を新規・決済のどちらに使えるか。`order_types[].attach`: 建玉を守る注文（損切り・利確）として、いつ付けられるか。`AT_ENTRY`=建てる注文と同時、`AFTER_FILL`=約定を見てから、`NONE`=守る注文には使わない。`bound: true` は、成行に成立してよい値の端を付けられること。
- `kind` に足すもの: `LIMIT`（`price`）、`STOP`（`stop_price`。届いたら成行）、`OCO`（`limit_price` と `stop_price`。片方が約定したらもう片方は消える。**1つの注文**として扱い、`client_id` は1つ。会社が2本の脚で持っていても、記録は1つにまとめる: 約定した脚があればその状態、なければ最初の脚の状態）。値は10進の文字列。

メッセージに足すもの:

- `orders.place` の引数: `"position_effect": "OPEN | CLOSE"`、`"close": {"positions": [{"id": "…", "quantity": "…"}]}`（`CLOSE` のときだけ。なければ数量だけの決済）、`order_type` の `price`・`stop_price`・`limit_price`、成行の `"bound": "154.350"`（買いはこの値以下、売りはこの値以上でだけ成立。外れたら `EXPIRED`、`reason` に会社の理由）。
- 注文の記録: `position_effect` と、送った `close` をそのまま持つ。
- `account.positions` の行: `"position_id"`、`"opened_at"`（RFC 3339 UTC）、`"side"`（`BUY | SELL`。建玉の向き）。建玉ごとに1行（まとめない）。
- `fills.list` の行: `"position_effect"`、`"position_id"`、`"realized_pnl"`（決済の確定損益。10進の文字列、口座の通貨）。

入れないもの: 注文どうしの親子の結び付き。`AFTER_FILL` の形では、どの注文がどの建玉を守っているかはQRPの台帳が持つ。建てる注文と同時に付ける形（`AT_ENTRY`、会社の IFD・IFDOCO）を使う段で足す。

- **未決**（適合検査 §12 に足すか）: `position_effects` を宣言したプロバイダは、`position_effect` のない `orders.place` を `INVALID_PARAMS` で断る。`CLOSE` で `close.positions` の建玉がなければ `ORDER_NOT_ALLOWED`。`OCO` の記録は `client_id` につき1つ。

### 4.7 預けてある注文の値を変える（`orders.amend`、0.3 への追記、2026-11-28）

決定（2026-11-28）: 損切りの値をQRPが動かすのは Strategy の運用で使い、手動の注文では動かさない（[live.md](live.md) §5）。そのために足す任意のメソッド。宣言しないプロバイダはこれまでどおり動く。

- 実装の状態（事実、2026-11-28）: QRPの側も同梱の為替プロバイダー（gmo-fx）も未実装。GMO の為替の API にトレール注文はなく、注文の変更はある（API 文書で確かめた）。
- 宣言（**既定**）: `features."orders.place".amend` を、変えられる注文の種類と欄の一覧にする。`"amend": false`（これまでの形）は変えられないの意味のまま。
  ```
  "amend": {"kinds": [{"kind": "STOP", "fields": ["stop_price"]}, {"kind": "OCO", "fields": ["stop_price", "limit_price"]}], "replaces_id": false}
  ```
  `replaces_id`: 変えると会社の注文番号が変わるか（変わっても `client_id` は同じまま。QRPは答えの記録の `broker_order_id` をそのまま使う）。分からなければ書かない。
- メソッド（**既定**）: `orders.amend` `{"client_id": "…", "price"?: "…", "stop_price"?: "…", "limit_price"?: "…", "protect"?: {"stop_price"?: "…", "limit_price"?: "…"}}` → 注文の記録（§4.3。`order_type` の値が変わったもの）。許す段階は `orders.place` と同じ。
  - 外側の値はその注文自身の値（建てる注文と同時に守る注文を置いた注文なら、建てる側の値）。`protect` の中は、同時に置いた守る注文の値（下）。
  - 変えるのは値だけ。数量・向き・建玉は変えない。値は10進の文字列。書かなかった欄はそのまま。
  - **取り消して出し直す形で実装してはならない**（守る注文のない間ができるため）。会社が値の変更を持たない種類は、宣言に書かない。
  - 変えられない状態（約定済み・取消済み・失効）は `error.code = "AMEND_NOT_ALLOWED"`（`retryable: false`）。宣言していない種類・欄は `ORDER_NOT_ALLOWED`。値が今と同じなら、何も送らず今の記録を返してよい。
  - 会社が1つの注文に変更の回数の上限を持ち、それに達したときは `error.code = "AMEND_LIMIT"`（`retryable: false`）。QRPは取り消して出し直さず（守る注文のない間ができる）、前の値のまま止めて画面に出す。値が会社の範囲の外は `ORDER_NOT_ALLOWED`（`reason` に会社の理由）。変更の処理中で受けられないときは `retryable: true` の誤り。
  - 冪等: 同じ `client_id` に同じ値をもう一度送っても結果は同じ。答えが分からないとき（時間切れ）、QRPは再送せず `orders.list` で今の値を確かめる（§5.3）。断られた・分からないとき、前の値の注文は生きているものとして扱う。
- QRPが約束すること: 動かすのは損を減らす向きだけ（買いの建玉を守る損切りは上げるだけ、売りの建玉は下げるだけ）。プロバイダはこれを検査しない（向きを知るのはQRPの台帳）。
- GMO の為替で分かっていること（API 文書を読んだ結果、2026-11-28）: 【事実】変えられるのは値段だけ。OCO・IFDOCO は損切り・利確の片方だけを渡せる。同じ値・範囲外・変更中や約定済みは断られる。1つの注文に変更の回数の上限がある（値は記載なし）。変更後に約定した分も API 手数料の対象。【記載なし】変更で注文番号が変わるか（応答の例では同じ）、建てる注文が約定したあとの IFDOCO の片方だけの変更。本物での確認は、入口が開いたあと（[live.md](live.md) §5）。
- 建てる注文と同時に守る注文を置く形（**既定**、2026-11-28。会社の IFD・IFDOCO）: `orders.place` の `order_type` の外に `"protect": {"kind": "OCO", "limit_price": "…", "stop_price": "…"}` か `{"kind": "STOP", "stop_price": "…"}` を書く。宣言は、それができる `OPEN` の種類に `"attach": "AT_ENTRY"` と `"protect": ["STOP", "OCO"]` を付ける。`client_id` は建てる注文の1つだけで、守る側に別の ID は持たせない。記録は1つ（脚の状態は `x-legs`）。値を変えるときは同じ `client_id` に `orders.amend` を送り、守る側の値は `protect` の中に書く。変えられる欄の宣言は建てる側の `kind` で言う（例: `{"kind": "LIMIT", "fields": ["price", "protect.stop_price", "protect.limit_price"]}`）。
  - `x-from_memory`（任意、**既定**。記録に付ける真偽）: 提供元が取引先から読み直さず、覚えていた記録に `true` を付ける。覚えた `x-legs` は、取引先の画面で脚が取り消された後も古いまま残りうるので、QRP は印のある記録の `x-legs` を「脚が待っている」と数えない（為替の手動の損切り・利確を付ける前の確かめと、記録を作り直す確認の `guards`）。印を付けない提供元の `x-legs` は、書いてあるとおりに数える。印を付けてよいのは、その記録の脚が待っていても、取引先から読み直した別の行（脚の行）にも出ている時か、待つ脚が無いと分かっている時だけです。脚をこの記録でしか言わない時に印を付けると、待っている脚が数えられません。
  - QRPの主の経路は、成行で建てて約定を見てから守る注文を付ける形（`AFTER_FILL`、§4.6）のまま。試算の入りは次の足の始値の成行で、GMO の IFD 系は建てる側が指値か逆指値だけのため（API 文書で確かめた）。
- **未決**: 適合検査（§12）に足す項目。すぐ約定する値の指値で建てる形を使うか（本物で確かめてから）。

### 4.8 `data.read`（0.4）

```
→ {"method": "data.read", "params": {"dataset": "retail.footfall.d1", "entities": ["7203"]?,
     "period_from": "2026-12-01"?, "period_to": "2026-12-11"?, "cursor": "…"?}}
← {"result": {"rows": [{"entity": "7203", "period": "2026-12-10", "fields": {"visits": "1234"},
                        "published_at": "2026-12-11T06:00:00Z", "source_ref": "…"}, …],
              "next_cursor": "…", "complete": true}}
```

- 1行は**観測**: 何の（`entity`）、いつの分の（`period`。幅のある値は始まり、終わりは任意の `period_end`）、値（`fields`）。`fields` の値は宣言した型で、`decimal`・`integer` は**10進の文字列**、`string` は文字列、`boolean` はJSONの真偽。**言われていない値は入れない**（0や前の値で埋めない。欄ごと省く）。
- `published_at`（任意、UTC）は取得元が「この時に公表した」と言う時刻。分からなければ入れない（推し量って入れない）。`source_ref`（任意）はその行の出どころ（文書の番号など）。
- **言い直しは新しい行**: 同じ `entity`・`period` の値が取得元で直されたら、直された値の行を返す。QRPは前の行を残したまま足す。何も新しく言っていない行は足さない（何と比べるかは data.md §4.23「足すだけ」）。
- **`cursor`**（不透明な文字列）: 前回の答えの `next_cursor` を渡すと、その後に取得元で公表・言い直しされた行だけを返す。`complete` が真なら、今ある分は全部返した。偽なら `next_cursor` で続きを頼む。`cursor` を持てない取得元は `next_cursor` を返さず、QRPは `period_from`・`period_to`（`period_from <= period < period_to`）で頼む。
- 行の順は、`cursor` で頼んだ時は取得元で公表された順、期間で頼んだ時は `period` の昇順。同じ答えの中に同じ `entity`・`period` が2度あれば、後のほうが新しい。
- 失敗・回数制限・二重の鍵は §4.5 と同じ（宣言していない dataset は `NOT_SUPPORTED`、期間や名前の誤りは `INVALID_PARAMS`）。
- **QRPが付けるもの**（プロバイダは付けられない）: 受け取った時刻 `fetched_at`、取り込みの番号 `batch`、読んでよい最初の時 `usable_from`。決まりは [data.md](data.md) 4.23。
- **QRP側の操作**（**実装**、2026-12-12。127.0.0.1 だけ。LAN・リモート・MCPには出さない）: `POST /api/providers/{名前}/data`。§4.5 の履歴の口と同じ流儀。
  - 本文なし（`{}`）= datasets の一覧（宣言の事実と、取り込み先 `relation` または `not_used`）。
  - `{id}` = 計画（読むだけ: 取り込み先、保存済みの行数、前回の続きがあるか `continues`、保存の条件と確認済みか、暗号化がオフで取り込めないか `sealing_off`）。要求の数は取得元が答えるまで分からないので、見積もらない。
  - さらに `fetch: true` と `human_confirmed: true`（条件つきの保存で未確認なら `terms_confirmed: true` も）= 1回分の取り込み（最大20要求・10秒・10万行のどれか早いほう）。`done` が真になるまで呼び手が繰り返す。1回分は1つのviewとして公開し、足す行が無ければ公開しない。答えは数だけ（`calls`・受け取った行 `received`・足した行 `rows`・同じ値で足さなかった行 `same`・公表時刻の無い行 `unstamped`・そのうち読まない行 `held`・`view`・`done`）で、値は返さない。
  - **続きの持ち方**: 取得元の `next_cursor` を `state.json` の `data.<id>/v<版>.cursor` に持ち、次の取り込みはそこから頼む。`next_cursor` を返さない取得元には、前に受け取った最後の `period` を `period_from` にして頼む（その `period` をもう一度受け取り、同じ値は足さない）。
  - **過去分とふだんの取り込み**: そのdatasetの取り込みが一度 `complete` まで届く前の行と、期間を言って読み直した行は過去分。届いた後の続きはふだんの取り込み（`state.json` の `caught_up`）。`usable_from` の決め方がこの2つで違う（data.md 4.23）。
  - **期間を言って読み直す**: `period_from`・`period_to`（どちらかでよい。日付の系列は `YYYY-MM-DD`、時刻の系列はUTCのRFC 3339）を付けると、その期間を頼む。持っている続きは動かさない。1回分で終わらなければ答えの `next_cursor` を `cursor` に付けて同じ期間でもう一度呼ぶ。
  - QRPは今は `entities` を付けない（datasetの全部の鍵を頼む）。
  - 断る時: 宣言から使わないdatasetは 409 とその理由の code、保存できない宣言は `TERMS_NOT_STORABLE`、条件の確認が要る時は `TERMS_CONFIRMATION_REQUIRED`、暗号化すると宣言されたdatasetで暗号化がオフなら `SEALING_OFF`（取得元へは頼まない）。答えが規格に合わない（宣言していない値・型の違う値・期間の外の行・進まない `cursor`）ときは、その回の何も保存せず 502 `PROVIDER_BAD_ANSWER`。宣言が前に保存した形と合わない時は 409 `DECLARED_SCHEMA_CHANGED`。
  - コマンドは `qrp provider data <名前>`（一覧）、`qrp provider data <名前> <id> [--period-from 期間] [--period-to 期間]`（計画）、`--yes`（取り込み。条件つきは `--terms-ok`）。
  - log は1回分ごとに1行 `provider_data`（数と時間だけ。値は書かない）。

## 5. 失敗と冪等

### 5.1 エラーの形

`error` は `{"code", "message", "retryable", "needs_human", "detail"?}`。`code` は開いた一覧（大文字・数字・下線）。**`retryable` と `needs_human` はプロバイダが必ず書く**（QRPは `code` を解釈せず、この2つで次の動きを決める）。

| 分類 | `retryable` | `needs_human` | 例 `code` |
| --- | --- | --- | --- |
| 一時的（接続・時間切れ・混雑） | true | false | `CONNECT`・`TIMEOUT`・`RATE_LIMITED`・`NOT_READY`・`SESSION_BUSY` |
| 拒否（規則・単元・資格） | false | false | `ORDER_NOT_ALLOWED`・`BROKER_REJECTED`・`READ_ONLY_STAGE`・`ACCOUNT_AMBIGUOUS` |
| 人の操作待ち | false | true | `AUTH_REQUIRED`・`TRADE_LOCK`・`TERMS_ACCEPT_REQUIRED` |

- `NOT_READY`: プロバイダが接続中などで書き込みを受けられない。**黙って溜めない**。QRPは注文案を未発注のまま画面に残す。
- 最初の標準の `code`（0.1）: `PROTOCOL_MISMATCH`・`SESSION_BUSY`・`METHOD_NOT_FOUND`・`INVALID_PARAMS`・`NOT_READY`・`CONNECT`・`TIMEOUT`・`RATE_LIMITED`・`READ_ONLY_STAGE`・`ACCOUNT_AMBIGUOUS`・`ORDER_NOT_ALLOWED`・`CANCEL_NOT_ALLOWED`・`BROKER_REJECTED`・`AUTH_REQUIRED`・`TRADE_LOCK`・`TERMS_ACCEPT_REQUIRED`・`INTERNAL`。足すのは MINOR。

### 5.2 段階の強制

- 段階の上限は**QRPが持つ**。プロバイダの自己申告では上がらない。`hello.stage` 未満の資格情報（読み取り専用のAPI権限など）で起動できなければならず、書き込みは `READ_ONLY_STAGE` で拒否する。
- 次はQRPが送る前に必ず検査する（プロバイダも自分で拒否してよい）: 承認済みの注文案にある注文だけ、1注文・1日の上限額、`MARKET_OPEN` 以外は送らない、`min_unit` の倍数、`cutoffs` を過ぎたら送らない、運用の停止の印があれば何も送らない、判断日が取引所の期待日より古ければ送らない（[operations.md](operations.md#6-データの最後の日と今日の差free実注文の入口)）。
- すべての注文・約定は、QRPの**運用の台帳**に追記される（出どころ `provider:<名前>`）。台帳の行は直さず、取消し+入れ直し。

### 5.3 送信の時間切れ

`orders.place` が時間切れ・切断で結果不明のとき、QRPは注文を `UNKNOWN` として扱い、**再送せずに** `orders.list`（`client_id`）で確かめる。会社の機構に冪等を写せない（`none`）プロバイダは、一覧で確かめられるよう `client_id` を会社側の備考などに残す責任を持つ。

## 6. 状態（QRP側の見え方）

QRPはプロバイダごとに状態を持ち、画面・レポートに事実として出す。

| 状態 | 意味 |
| --- | --- |
| `DISABLED` | 設定で有効にしていない |
| `STARTING` | 子プロセスを起動 |
| `HANDSHAKING` | `hello`・`spec` を交換 |
| `READY` | 使える |
| `RECONNECTING` | 切れて、待ち間隔を空けて再試行中（予定された切れ目の中なら `planned`） |
| `ATTENTION` | 人の操作が要る（取引ロックの解除、再認証、規約への同意、版の不一致） |
| `FAILED` | 再起動の予算を使い切った、起動できない。自動では続けない |
| `STOPPED` | ユーザーが止めた |

- 切断は3つに分けて通知する: ①QRP↔プロバイダ、②プロバイダ↔ゲートウェイ、③ゲートウェイ↔会社（ログイン切れ・2FA・日次の再起動）。通知 `session` の `data` は `{"layer": 1|2|3, "state": "UP|DOWN", "since", "reason", "needs_human", "retryable", "planned", "next_retry_at"?}`。
- 再接続の待ち間隔は指数的に延ばして上限を置く。一定時間内の再起動の回数（予算）を超えたら `FAILED`。数値はQRPの運用の設定で、規格には入れない。**Macのsleep明け**（時刻の飛び）は再接続→取り戻し（§7）。
- **プロバイダの故障は、日次の計算・日バッチを止めない**（QRPは隔離する）。判断（Strategy・エンジン）はプロバイダに依存せず、同じ入力から同じ結果になる。

## 7. 通知（イベント）と取り戻し

- 購読: `subscribe` `{"topics": [{"topic": "orders", "keys"?: […]}]}` → `{"granted": […], "denied": [{"topic", "reason"}]}`。`session`・`attention`・`spec.changed` は購読なしで常に届く。購読は**接続ごと**で保存せず、起動のたびに消費側が要求する。
- トピック（0.1）: `session`・`attention`・`spec.changed`・`account`・`orders`・`fills`。相場系（`market.quote`・`market.depth`・`market.bars.minute`・`market.ticks`）は名前だけ【予約】。
  - **仮の形**（2026-11-25、QRPが今読む形。版の約束にはまだしない）: `market.quote` の `data` は `{"symbol", "bid", "ask", "t"}`（10進の文字列と、そのレートの時刻 RFC 3339 UTC）。購読は `{"topic": "market.quote", "keys": [銘柄]}`。QRPは為替でこれを受けて1分足を作る（[qql.md](qql.md) 2.9e）。見本は `mock`（`x-mock.tick` で合成の値を流す。[examples/provider-mock/](../../examples/provider-mock/README.md)）。同梱の為替プロバイダー（gmo-fx 0.3.0 で実装）も同じ形を話すが、そのソースを読めるとは限らない。
    - 日本株(2026-12-07 の追記): 銘柄は `symbol` の代わりに `{"instrument": {"market": "JP", "symbol": "7203", "x-exchange"?: 1}}` で書いてよい(複数市場の一般形)。QRPは `instrument` があればそれを、無ければ `symbol` を読む。日本株の `data` は `{"instrument", "bid", "ask", "bid_size"?, "ask_size"?, "t", "last"?, "last_at"?, "open"?, "high"?, "low"?, "prev_close"?, "volume"?, "turnover"?, "vwap"?, "x-status"?}`。`t` は気配の時刻(最良気配の買い・売りの時刻の新しい方、RFC 3339 UTC、ミリ秒まで)、`last_at` は最終約定の時刻。受け取った時刻はプロバイダが付けず、QRPが付ける(取引元の時計と混ぜない)。`x-status` は会社の値をそのまま(kabu では `{"bid_sign", "ask_sign", "last_status"}`)。日本株のこの形の見本は `mock` にない（kabu は私用のプロバイダーで、配布物にも写しにも入らない）。
    - 約定(2026-12-15 の追記): `market.ticks` の `data` は `{"symbol", "price", "side", "size", "t"}`。`price`・`size` は同じプロバイダの `market.quote` の `bid`・`ask` と同じ型(10進の文字列)。`side` は取った側(taker)の `BUY`・`SELL`。`t` は約定の時刻(RFC 3339 UTC、ミリ秒まで)。同じ `t` の約定は届いた順のまま。取引元が約定の番号を出さない会社では、つなぎ直しの前後の重複・抜けを QRP は見分けられない(つなぎ直しは `epoch` の変化で知らせる)。購読は `{"topic": "market.ticks", "keys": [銘柄]}`。見本は `mock`(`market.ticks` を合成の値で流す。`x-mock.tick`)。同梱の暗号資産プロバイダー(gmo-coin 0.2.0 で実装)も同じ形を話すが、そのソースを読めるとは限らない(暗号資産の `market.quote` の `t` は取引元の文書で最終約定の時刻なので `x-t_is: "LAST_TRADE"` を付ける)。
- 通知: `{"event": <topic>, "epoch", "seq", "at", "data"}`。`seq` は `epoch` の中で単調に増える。`at` はプロバイダ側の時刻。**順序の保証は、1接続・同じトピック内の到着順だけ**。トピックをまたぐ順序には依存しない。重複はありうる（再接続で当日分の全再送をする会社がある）ので、受け手は冪等（約定は `fill_id`、注文は `client_id`+状態）。
- **落とした通知は `seq` を飛ばして表す**（プロバイダが送れず落としたら、その番号を使わずに次へ進む）。受け取りの確認（ack）は入れない。
- **欠けの検出**: `epoch` が変わった、または `seq` に穴がある場合、QRPはそのトピックを `stale` にして、**問い合わせで状態を取り直す**（`fills.list`・`orders.list`・`account.balance`・`account.positions`）。取り直す間に届いた通知は一度ためて、取り直した結果に含まれる分を `fill_id` で除いてから適用する。
- `attention` の `data`: `{"reason", "scope"?: {"market", "feature"}, "needs_human", "retryable", "fixable_by_user"}`。取引ロック・再認証・規約の同意はプロバイダ全体の注意、相場権限なしはその市場・機能だけの注意。
- **背圧**: プロバイダは標準出力に、`limits` で宣言した秒あたりの上限を超えて押し出さない。QRPは標準出力を別スレッドで読み切り、上限を超えたら切断して `FAILED` にする。状態のトピック（`account`・`orders`・`fills`）は欠けさせない（溢れたら `stale` にして取り直す）。相場のトピックは欠けてよく、銘柄ごとに最新へまとめる。落とした件数は画面に出る。
- **溜めずに渡す**（2026-11-28、受信から判断までの遅れを最短にするため）: QRPは、通知を読んだら、接続の見回りの刻み（既定200ms）を待たずに受け手（足を作る側・判断する側）へ渡す。刻みは、通知のないときの見回り（心拍・受け手の `tick`）の間隔のまま。プロバイダは通知を1行ずつ書いてすぐ flush し、溜めない。遅れの実測は、分足ログ `fx_live` の `relay`・`source`（[qql.md](qql.md) 2.9e）。
- **READY になったときの取り直しの順**（再接続・QRPの入れ替えのあと）: ①`spec` を取り直す ②`subscribe` ③状態のトピックを一覧で取り直す（`account.balance`・`account.positions`・`orders.list`・`fills.list`）。相場のトピックは取り戻さない。
- `market.*` は**取り戻さない**（失われうる）。欠けた区間は `gap`（いつからいつまで）としてQRP内の消費側へ渡る。

## 8. QRPが約束すること（プロバイダを書く人向け）

- 会社名で分岐しない。画面・突き合わせは `spec` の欄だけで決める。
- 発注は承認済みの注文案だけ。AI（MCP）には注文系の機能を出さない（プロバイダをAIクライアントに登録しない前提）。
- 相場は永続化しない（メモリの窓だけ。窓の外は捨てる）。例外: 為替の `market.quote` から作った1分足は、保存の条件を人が確かめたプロバイダーのものだけ `fx/live/` に貯める（決定 2026-11-25。[qql.md](qql.md) 2.9e）。暗号資産の `market.ticks`（約定）は、保存の条件を人が確かめたプロバイダーのものだけ、人が始めた時に `crypto/ticks/` に貯める（決定 2026-12-15、365日のローリング。[qql.md](qql.md) 2.9h）。ログに相場の値を出さない。他人が見られる形（配布版を含む）にも出さない。
- 資格情報を保存・中継しない。ゲートウェイがログインを持つ会社は、プロバイダが持つのは接続先（ホスト・ポート・口座の指定）だけ。鍵が要る会社は、プロバイダが自分の専用ディレクトリに本人だけが読める形で置く。
- 子プロセスの故障を理由に、日次計算・Backtest・Paperの結果は変わらない。

## 9. 規約の宣言（`terms`）

相場の保存・派生・AIへの入力・共有に関する提供元の規約を、**事実として**宣言する。QRPは**宣言を検査しない**（書き手の責任）。画面に出し、保存・派生・AI入力・共有の操作が有効になる条件として突き合わせる（突き合わせの有効化は、その機能ができたとき）。値は三値 `YES`/`NO`/`UNKNOWN` と、条件つき `CONDITIONAL`。`UNKNOWN` は満たしたことにしない。

```
"terms": {
  "compute_ok":     "YES",              // 保存なしの指標計算・画面表示
  "storable":       "UNKNOWN",          // 受け取った相場をディスクに保存してよいか
  "retention_days": null,               // 保存を許す期間の上限(日)。定めなし=null、定めがあるのに不明=UNKNOWN
  "derived_storable": {"aggregate_bars": "UNKNOWN", "statistics": "UNKNOWN"},
  "delete_on_cancel": "UNKNOWN",        // ALL_COPIES / RECONSTRUCTABLE_ONLY / NONE / UNKNOWN
  "redistribute":   "NO",               // 第三者・家族・知人への共有
  "ai_use":         {"value": "CONDITIONAL", "conditions": ["自分の分析目的", "AIの学習に使われない設定"]},
  "source": [{"clause": "利用規約 第8条1項", "document": "…", "version": "2026-01-19", "read_on": "2026-11-11",
              "read_by": "…", "level": "TEXT | SUMMARY | NOT_READ", "basis": "QUOTE | READER_INFERENCE", "note": "…"}] }
```

- 全欄で `{"value": "CONDITIONAL", "conditions": […]}` の形を許す（上の `ai_use`）。条件なしの値は文字列の略記でよい。
- 口座全体の既定は `spec.terms`、機能ごとの欄（`markets.<市場>.<機能>.terms`）が上書きする。
- `source` は必須の事実欄（条項・版・読んだ日・読んだ人・どこまで確かな読みか・引用か推測か）。評価は添えない。規約の改定は通知 `spec.changed`。
- `CONDITIONAL` の条件が満たされているかは、QRPが検証できない環境の事実なので、**ユーザーが確認した記録**（いつ・何を）をQRPが持つ。QRPが自動で満たしたと判定しない。

## 10. 配置と起動（プロバイダの届け方）

- **既定**（2026-12-10）: 配布物は、この規格・作り方の手引き（docs/provider-guide/）・ひな形・模擬と適合検査の道具の写しを `provider-kit/` に持つ（`scripts/provider-kit.mjs`。リポジトリと同じ並びと、全部を1つにした `provider-kit.md`）。MCP の skill `provider-build`（[runtime.md](runtime.md) §1.3）がその場所を AI に教える。この規格と手引きは配布物として利用者に渡るので、決めた人・発言の引用・作業の担当・設計メモの道を書かない（`scripts/provider-kit.mjs check` が `scripts/check.sh handbook` で確かめる）。決めた事項は「決定（日付）」と書く。理由: リポジトリを見られない利用者と、その AI が、自分のプロバイダーを作れるようにするため。kabu など、会社の規定で第三者のプログラムが禁じられている参照実装は写しに入れない。
- プロバイダの宣言ファイル（起動コマンドを含む）は、**ユーザーがdata rootの設定領域に自分で置く**。HTTP API・画面・AIからは起動コマンドを設定できない（任意のコマンドの実行になるため）。画面は登録済みのプロバイダの `spec` を**見せる**だけ。
- 宣言ファイル（`provider.json`）の最小: `{"name", "version", "protocol": {"min", "max"}, "command": ["…"], "needs": ["…"]}`。`command` はOSごとに書き分けてよい。接続先（ホスト・ポート・口座の指定）は別の設定に書き、**秘密を含めない**。【提案】
  - **既定**（2026-11-21、QRP側のクライアントの実装）: 追加の欄は `transport`（`{"kind": "stdio"}`=QRPが子プロセスを起動する〔省略時〕/ `{"kind": "uds", "path": "…"}`=常駐するプロバイダへ同じPCでQRPから接続する。相対パスは宣言ファイルのあるディレクトリから、`~/` で始まるパスは利用者のホーム〔`HOME`、Windows は `USERPROFILE`。2026-12-03、Windows の検査で `HOME` が無く宣言を読めなかったため〕の下。uds には `command` を書かない）、`params`（`[{"name", "label"?, "kind"?, "default"?, "choices"?, "optional"?}]`=接続先の名前の宣言。`kind` は `text`（省略時）・`host`・`port`・`int`・`choice`（`choices` が要る）・`secret`（2026-11-26。APIキーなど。`default`・`choices` は書けず、`command`・`launch.command` の `{名前}` にも書けない。値は空白を含まない1語）で、値の形をQRPが検査する。`default` も `optional` もなければ値が要る〔設定するまで起動しない〕。`optional: true`（2026-12-28。`secret` だけに書ける）は、値がなくても起動する印で、gmo-fx のように、キーがなくても使える部分があり、キーがある時だけ機能が足される提供元のためにある。`label` は画面の表示名。`command` の中の `{名前}` を設定の値で置き換える。値は承認の対象外で、値も既定もなければ起動しない）、`env_pass`（子プロセスへ渡す環境変数の名前。ほかは渡さない。実行ファイルの探索に要る `PATH`〔Windowsは `SystemRoot` も〕だけは常に渡す）。`command` は `[…]` か `{"windows": […], "unix": […]}`。知らない欄は読み込みで拒否する（綴りの誤りを黙って見過ごさない）。承認の対象は宣言ファイルのバイト列のsha256で、1バイトでも変われば未承認に戻る。
  - **既定**（2026-12-05、通信の点検から）: 追加の欄 `hosts`（任意）は、プロバイダが通信する相手のホスト名の配列（`["api.example.com"]`）。小文字・数字・`-`・`.` だけのホスト名で、URL・ポート・パス・`*` は書けない（書けば宣言を読み込まない）。16個まで。欄が無いのは「書いていない」、`[]` は「外へ出ない」の宣言。**QRP はこの欄で通信を絞らない**（プロバイダは利用者の権限で動く別のプログラムで、絞る仕組みを持たない）。一覧 `GET /api/providers` の `hosts`（無ければ null）と承認の画面に、書き手の宣言として出すだけ。承認する人が読む材料で、欄を足す・変えると指紋が変わり未承認に戻る（同梱のプロバイダーの承認の引き継ぎでも、`hosts` は比べる対象）。同梱の宣言には、版を上げて人が承認し直す機会にまとめて足す（この欄だけを足して承認を外さない）。この欄を知らない前の版の QRP は、`hosts` のある宣言を読み込まない（知らない欄を断るため）。取り消し方: 欄を読まなくする（`manifest.rs` の `hosts`）。
  - **既定**（2026-12-11、撮影用の画面で為替を動かすため）: 追加の欄 `synthetic`（任意、真偽。無ければ偽）は、流す値が作りもの（合成）だという書き手の宣言。真のプロバイダに、QRP は**撮影用の合成データの data root（印 `SHOWCASE`。[runtime.md](runtime.md#161-人に見せる画面用の合成データ2026-11-25)）と、インストール時の合成データの置き場（印のある `demo/` をdata rootとするhub。2026-12-16、[runtime.md](runtime.md#16-合成データのデモ)）でだけ**つなぐ。ほかの data root では、承認しても起動の時も始めず、`start` は409 `PROVIDER_SYNTHETIC`。流れた値はリアルタイムの足やティックの記録としてファイルに残るので、実在の相場の値の横に並べないための守り。一覧の `synthetic` と `connectable`（この data root でつなげるか）に出す。宣言は書き手の申告で、QRP は値が合成かどうかを確かめない。見本は `examples/provider-synth-fx/`。
  - **既定**（2026-11-26）: 秘密（`kind: "secret"`）の値は `state.json` に書かず、`<data root>/providers/<名前>/secrets.json` に本人だけが読める形（unix は 0600、Windows は本人だけのACL）で置く。本人だけでないファイルは読まない（値がないものとして扱う）。秘密は配布物にも宣言にも入れず、各PCで本人が入れる。一覧の項目は値を出さず `secrets`（`{名前: 入っているか}`）だけを出し、`values` にも載せない。`POST /api/providers/{名前}/settings` の `values` で、秘密の名前を省けば今の値を保つ、`null` なら消す（必須なら 400 `PROVIDER_PARAM_INVALID`）、文字列なら置き換える。
  - **既定**（2026-11-26）: 同梱の宣言（`plugins/`）では、`command`・`launch.command` の先頭が `/` などの区切りを含まない名前で、QRPの実行ファイルと同じディレクトリにその名前のファイルがあれば、そこにあるものを起動する。なければ `PATH` から探す。配布物に同梱したプロバイダ（`qrp-provider-gmo-fx` など）を、`PATH` を変えずに起動するため。利用者が置いた宣言は、書いたとおり `PATH` から探す。
  - **既定**（2026-11-26）: 同梱と利用者が置いたもので名前が重なれば、**利用者が置いたものを使い**、同梱のものは読み込まずに `issues` へ出す。手で置いて動いているプロバイダを、配布物の更新で黙って置き換えない（同梱の新しい版は承認もキーもないため、置き換わると止まる）。同梱のものに移るときは、利用者が置いた宣言を外して探し直す。
- **既定**（2026-11-21、QRP側の接続管理の実装）: 置き場所は、リリースに同梱するもの=バイナリの隣の `plugins/<名前>/provider.json`、ユーザーが置くもの=`<data root>/providers/<ディレクトリ>/provider.json`。名前（`name`）は一意で、重なったものは読み込まずに一覧の `issues` へ出す（同梱と利用者のものが重なれば利用者のものを使う。下）。承認と接続先の値は `<data root>/providers/<名前>/state.json`（`approved`={指紋, 時刻}、`values`）に残り、消せば未承認に戻る。承認の状態は 未承認 / 内容が変わりました（承認した指紋と今の指紋が違う）/ 承認済み の3つで、**接続の状態（§6）とは別の軸**。承認済み、かつ必須の接続先がそろったものだけ、Service の起動時と承認・保存のときに起動または接続する。起動コマンドを書き換えるAPIはない。
- **既定**: 画面のAPI（127.0.0.1 だけ。LAN・リモート入口・MCPからは呼べない）: `GET /api/providers`（一覧。`issues` つき）、`POST /api/providers/rescan`（ファイルを探し直すだけ。新しい名前を `found_new` で返す）、`POST /api/providers/{名前}/approve`（`{fingerprint, human_confirmed: true}`。画面に見せた指紋と今の指紋が違えば 409 `PROVIDER_FINGERPRINT_STALE`）、`POST /api/providers/{名前}/settings`（`{values}`。検証の誤りは 400 `PROVIDER_PARAM_INVALID` と `details.param`。承認前は 409 `PROVIDER_NOT_APPROVED`。保存すると接続し直す）、`POST /api/providers/{名前}/install|start|stop|doctor`（§10.1。`install`・`start` は `{human_confirmed: true}` が要る。承認前は 409 `PROVIDER_NOT_APPROVED`、`install` を宣言していなければ 409 `PROVIDER_NO_INSTALL`、準備が済んでいない `start` は 409 `PROVIDER_NOT_PREPARED`）、`POST /api/providers/{名前}/check`（接続確認。つながっていればその接続で `ping` と `spec` の取り直し、つながっていなければ一時的に開いて閉じる。結果は `last_check`）。一覧の各項目: `approval`・`fingerprint`・`launch`{`mode`: spawn|attach, `command`|`endpoint`}・`prepared`（`install` を宣言していれば、承認した宣言で準備が済んでいるか。していなければ `null`）・`install`（最後の準備の記録: 宣言のsha256・時刻・手順ごとの `kind`/`ok`/`detail`）・`plan`{`install`（手順ごとの事実。`venv` は取得する物の名前・版・sha256・`size_bytes`・index）・`auto_start`{`command`, `wait_s`}}（宣言した `launch`/`install` がなければ `null`）・`spec`（つながったことのある宣言の要約）・`params`・`values`・`missing_params`・`connection`{`state`, `since`, `last_rx_at`, `reason`, `needs_human`, `retryable`, `instance`, `clock_skew_s`, `layers`}。取れない欄は省く（null で埋めない）。
- **決定**（2026-12-01）: 同梱のプロバイダーは、宣言 `provider.json` が承認した時のものと**版の番号（`version`）だけ**違うとき、承認を新しい版へ引き継ぐ。比べるのは、宣言から最上位の `version` を除き、キーを名前順に並べ直した JSON の sha256（`qrp_provider::manifest::scope`。空白やキーの順の違いは同じとみなす）。`protocol`・`transport`・`command`・`env_pass`・`params`・`needs`・`launch`・`install` のどれかが違えば引き継がず、今までどおり `CHANGED` で人の承認を待つ（依存物の版・ハッシュが変わる時も止まる）。利用者が置いたプロバイダーは引き継がない（宣言のバイト列全部が承認の対象のまま）。引き継ぐのは Service がプロバイダーを読み込む時で、状態 `state.json` の `approved` に、新しい指紋・新しい版・元の承認の時刻と、`carried`（`from_version`・`from_fingerprint`・引き継いだ時刻）を書き、log に `provider_approval_carried` を1行出す。一覧 `GET /api/providers` は `approval_carried`（`{from_version, at}`、人が承認したものは null）を返す。承認の記録に `scope` が無いもの（2026-12-01 より前の承認）は引き継がないので、最初の1回は今までどおり本体の画面で承認する。承認のAPIが 127.0.0.1 だけであることは変えない（LAN からの承認は採らない）。理由: Windows で同梱の gmo-fx の版が上がるたび（0.4.0→0.4.1→0.6.0→0.6.2）に承認が外れてレートの受信が止まった。同梱の実行ファイルは配布物の一部で、宣言はその中身のハッシュを持たないので、承認が守っているのは「何を許すか」であり、それが同じなら人が見直すものが無い。戻し方: 古い版の QRP は `scope`・`carried` を読み飛ばし、指紋が今の宣言と同じなので承認済みのまま。
- **既定**（2026-12-01、上の引き継ぎの決まり）: 同梱のプロバイダーの版を上げる時、宣言 `provider.json` は、許す範囲が実際に変わらない限り `version` だけを変える。`needs` の文や `params` の `label`・`help` の言い直しだけの変更は、版上げに混ぜない（混ぜると承認が外れて受信が止まる）。`needs` は「このプロバイダーが何を要るか」（APIキーの権限など）を人に示す欄で、承認する人が読む中身なので、比べる対象から外さない。変えた時に止まるのが正しい。版ごとに書き換える人向けの説明（設定欄の `x-note` など）は宣言でなく `spec` の答えに置く。そこは承認の対象でないので、書き換えても承認は外れない。事実: gmo-fx の宣言は 0.6.0→0.6.1→0.6.2→0.6.3 と 0.4.0→0.4.1 で `version` だけが変わっていて引き継がれる。0.4.1→0.6.0 は `needs` の文、0.3.1→0.4.0 は `params` の追加と `needs` が変わっていて、引き継がれない。gmo-coin の 0.2.0→0.3.0（2026-12-22。口座の API キーの `params` を足し、同梱に加えた）も同じで、引き継がれず、人の承認を待つ。
- **既定**（画面。2026-11-21、UI/UX）: 「データ設定」(`/setup`)に区画「プロバイダー」（置かれた数・承認済み/未承認・接続中・要確認）と、その「プロバイダーを見る」の窓を置く。窓は一覧（名前・出どころ・版・**承認と接続は別の列**・最終受信。開いている間は5秒ごとに取り直し、見えないタブでは止める）→詳細（宣言の事実・起動コマンドまたは接続先を**読むだけ**・指紋・接続先の入力と保存・接続確認の結果を1行の事実で）→承認（起動コマンドまたは接続先の全文と指紋を見せ、チェックを入れるまで押せない。送る指紋は見せた指紋）。未承認・内容が変わったものは「接続」を「—」にして、つながない。接続先の入力は `params` が宣言した欄だけ（秘密の欄〔`kind: "secret"`〕は伏せ字の入力にし、入っているか〔`secrets`〕だけを見せる。空のまま保存すれば今の値を保ち、「消す」で消す〔必須の欄には出さない〕。2026-11-26）。「口座」(`/accounts`)の「QRPの口座を作る」で、接続中のプロバイダーだけ選べる。**口座の一覧と、残高の見本の読みは、それぞれ確認（チェック）の後だけ**呼び、登録するまで何も保存しない。登録（[live.md](live.md) §2）した口座の読みは、一覧の確認が同意を兼ねるので、画面を開いたときと取り直しのときに確認なしで読む（読んだ数は保存しない）。環境（実口座/ペーパー/模擬/環境 不明）は必ず出し、ペーパーを選んだ状態にはしない。空欄は「このプロバイダーは返しません」「読めませんでした: 理由」「0」を言い分け、通貨は円換算しない。判定の語は付けない。
- **既定**（接続管理）: プロバイダごとに専用スレッドが状態（§6）を持つ。続けて失敗したときの待ち間隔は 1秒から倍々で上限 60秒。spawn は起動の失敗が続けて5回で `FAILED`（自動では続けない）、attach は上限なく待つ（常駐側があとから起動されても拾う）。READY の間は 10秒ごとに `ping`、続けて2回返らなければ切れたものとして再接続する（長い読みの返事を待っている間は送らず、数えない。§4.1）。QRP が接続を閉じる時（`ping` の不達・つなぎ直し・停止）、途中の呼びには「`closed by QuantsDig: <理由>`」を返し、「提供元が接続を閉じた（EOF）」とは言わない。人の操作が要る理由（`needs_human`）は、設定か承認が変わるまで、または待ち間隔の上限で再試行を続ける。版の不一致（規格の版 `PROTOCOL_MISMATCH`、プロバイダの版 `VERSION_MISMATCH`）・`spec` の必須欄の不足は設定が変わるまで再試行しない。
- 依存（各社のSDK）は、宣言ファイルの `install`（§10.1）に書いたものだけをQRPが**承認のあとに**プロバイダごとの専用の場所へ入れる（承認していないものは何も入れない。QRPは起動時に黙って入れない）。`install` を書かないプロバイダ（kabuなど、ユーザーが自作して自分で動かすもの）は、これまでどおり利用者が自分で入れる。**SDK・ゲートウェイをこの規格と一緒に配ることは前提にしない**（SDKは同梱せず、利用者のPCで取得する）。

### 10.1 準備と起動をQRPが受け持つ（`install`・`launch`。**既定**、2026-11-21、利用者が QRP だけを立ち上げれば済むように）

利用者の手作業を「証券会社アプリへのログイン」と「画面での承認」だけにするため、**プロセスは分けたまま**、準備（置く・入れる）と起動をQRPが受け持つ。範囲は自前のIBKRとmoomoo。kabuは `install` を作らず、利用者が自作したプロバイダが `attach`（UDS、またはTCP+TLS）で接続できる線だけを保つ（起動と寿命の管理は利用者側。Windowsのタスクなど）。立花は見送り。

- **宣言の追加の欄**（0.1 Draft の中での追加。知らない欄を拒否する規則は変えない）:
  - `launch`: `{"command": […] か {"windows": […], "unix": […]}, "wait_s"?: 1以上の整数}`。`transport.kind = "uds"` のときだけ書ける（stdio には `command` がある）。常駐するプロバイダが**いないとき**にQRPが起動するコマンド。`{名前}` は `params` の値、`{app}`・`{venv}` はQRPが置く場所（下）。`wait_s`（既定10）は起動してからソケットができるまで待つ秒数。**実口座を許す引数は書けない**（`--allow-real`・`--real`・`--live` を含む引数は読み込みで拒否する。実口座は利用者が自分で起動した常駐だけが持つ）。
  - `install`: 手順の配列。**書ける種類は3つだけで、任意のシェルは書けない**（配られた宣言が任意のコード実行にならないように）。
    - `{"kind": "files", "from": "…", "to": "…"}`: 宣言ファイルのあるディレクトリの下の `from` を、`<data root>/providers/<名前>/app/` の下の `to` へ複写する。どちらも相対パスで、`..` と絶対パスは拒否する。
    - `{"kind": "venv", "python": "3.12", "index": "https://…", "requirements": [{"name", "version", "sha256": ["…"], "size_bytes"?, "source"?: true}]}`: `<data root>/providers/<名前>/venv/` に専用の環境を作り、`requirements` を入れる。`python` は必要な最低の版。QRPは次の順に探し、この版以上の最初の1つを使う(なければ、見つけた物とその版を挙げて、何も作らずに止まる): 環境変数 `QRP_PYTHON` のパス、`python3`、`python3.<版>`〜(低い版から)。探す場所は `PATH`、`~/.local/bin`、`/opt/homebrew/bin`、`/usr/local/bin`、uv が置く `~/.local/share/uv/python/*/bin`(ログイン時に起動した Service の `PATH` にはこれらが入らないため)。`venv/` がシンボリックリンク、または venv でないディレクトリ(`pyvenv.cfg` が無い)のときは、中の Python の版に関わらず何も入れずに止まる(利用者の別の環境に入れないため。片付けるのは利用者)。QRPが組み立てる固定の呼び出しは `python3 -m venv`(環境が既にあれば作り直さない)と、その環境の `python -m pip install --isolated --disable-pip-version-check --no-input --no-deps --only-binary=:all: --require-hashes --index-url <index> -r <一覧>` だけ(`--only-binary` で配布元のビルド手順〔setup.py〕を走らせない。`--isolated` で利用者の pip の設定と `PIP_*` の環境変数を使わない)。**`requirements` は推移的な依存も含めてすべて書く**(`--no-deps`)。各項目は版を固定し、`sha256` が1つ以上要る。取得元は `index` に宣言したものだけ。一覧は `providers/<名前>/venv-requirements.txt` に残る。
      - **`"source": true`**(ビルド済み〔wheel〕を配っていない配布物だけに使う): その項目は、版と `sha256`(その sdist の1つだけ)を固定したソース配布物から入れる。ビルド済みを入れ終えたあとに、同じ固定の呼び出しに `--no-build-isolation --no-binary <その名前>` を足した2回目の呼び出しで、**その環境の中で**ビルドする(一覧は `venv-source-requirements.txt`)。ビルド用の道具(`setuptools` など)は同じ `requirements` にビルド済みとして書く(版とハッシュを固定。ビルドのために固定していない物を取りに行かない)。このときだけ配布元の setup.py がこのPCで走る(ハッシュで固定した中身。承認画面の一覧に `source: true` と出る)。`source` だけの一覧は書けない。
    - `{"kind": "check"}`: 読み取りの適合検査（§12 の読み取りの項目）を、起動した相手に流す。書き込みは流さない。宣言に `launch` があれば、接続を始めて（いなければ `launch` で起動して）つながるのを待ってから流す（2026-11-22。準備の途中はまだ誰も起動していないので、起動せずに確かめると必ずつながらず、`launch` と `check` を併せた宣言が準備済みにならなかった）。つながらなければ手順は失敗で、理由（`LAUNCH` など）を記録して接続を止める（起動したプロセスは止めない）。成功すればその接続のまま使う。`launch` のない宣言は今までどおり（stdio は一時的に起動して閉じ、attach は1回だけ接続を試す）。
  - 宣言の `command` / `launch` / `install` を変えれば宣言ファイルのバイト列が変わり、**未承認に戻る**（承認の対象は今までどおり宣言ファイルのsha256）。
- **承認画面に出すもの**（事実だけ。判定の語は付けない）: 取得する物の一覧（名前・版・取得元〔index〕・sha256・`size_bytes` を宣言していればその大きさ、なければ「不明（取得時に分かる）」）、置く場所、`launch` のコマンド。**承認は、その一覧のダウンロードの許可を兼ねる**（承認していない宣言の `install` は走らない）。
- **起動の規則（「いなければ起動」）**: 起動は不在のときだけ。接続の失敗を理由に kill や再起動はしない（終わらせるのは利用者の `stop` だけ。下）。合図は接続係の再接続の失敗（UDSがない、または拒否された）。`setsid` で切り離して起動する（標準入力は閉じ、出力は `providers/<名前>/provider.log` へ追記。環境変数は `env_pass` だけ）。**対象は同じPCのUDSだけ**（Windowsは未対応）。二重起動の防止は両側で持つ: QRP側はソケットに接続できれば起動しない。プロバイダ側は起動時にpidファイルの `flock` が取れなければ自分で終了する。ソケットのファイルだけ残っているときは、接続を試して**拒否されたときだけ**消して作り直す。起動したプロセスが動いている間は起動し直さない（ソケットができない・接続できないときも kill せず、失敗として数える。待つ長さは `launch.wait_s`）。起動したプロセスが終わったときは、終了の状態と `provider.log` の場所を理由に出す。起動の連続失敗は接続係のバックオフ（1秒から倍々、上限60秒）に乗せ、5回続けて失敗すれば `FAILED`。ログアウトやMacの再起動で子が消えたら、次にQRPが立ち上がったとき、再接続の失敗から戻る。
- **コマンドと画面は同じ処理を呼ぶ**（履歴の取り込み `qrp provider history` は §4.5）: `qrp provider status|doctor|install|start|stop <名前>` と `POST /api/providers/{名前}/install|doctor|start|stop`（127.0.0.1 だけ。LAN・リモート・MCPには出さない）。`install`・`start` は承認済みで `human_confirmed` が要る。やり直しても結果は同じ（冪等。入れ済みで宣言が同じなら何もしない）。記録は `providers/<名前>/state.json` の `install`（入れたときの宣言のsha256・日時・手順ごとの結果）で、**今の承認と同じsha256のときだけ「準備済み」**。`stop` は接続を閉じ（`shutdown`）、**QRPが `launch` で起動した常駐プロセスを終わらせる**（2026-11-24。それまでは「`shutdown` を送るだけ（kill しない）」で、attach の `shutdown` はセッションを閉じるだけなので常駐が残り、版を置き直しても前の版に再接続した）。終了を頼み（SIGTERM。相手は `setsid` で切り離したプロセスグループ）、5秒待っても残れば強制終了（SIGKILL）する。それでも残れば `STOPPED` の理由に `STOP_FAILED` を出す。対象は、今のServiceが起動した子と、前のServiceが起動して `providers/<名前>/launched.json`（pid と開始時刻。起動のときに書き、終わったら消す）に残るもの。控えの開始時刻が今のそのpidのプロセスと合わなければ（pidが別のプロセスに使い回された）触らない。**利用者が自分で起動した常駐（実口座を許して手で起動したものなど）は終わらせない**（接続を閉じるだけ）。準備の `check` の失敗で接続を止めるときも、起動したプロセスは終わらせない。`doctor` は1項目ずつ「見つかった/見つからない/分からない」と**見つけた事実**を出す（例「ポート4002に接続できません」）。QRP側の項目（承認・準備済み・Python・ソケット・`hello`・`spec`）と、プロバイダが返す `attention`・`unavailable` の理由を、そのまま並べる。
- **書く場所**: `<data root>/providers/<名前>/` の下だけ（`app/`・`venv/`・`state.json`・pidファイル・ログ）。LaunchAgent・`~/.zshrc`・システムの設定は書かない（必要なら案内文だけ出す）。取り外し（`providers/<名前>/app`・`venv` を片付ける）は利用者の操作で行い、確認を経る。
- **実装の順**: (1) 宣言の `launch`/`install` の読み込みと検査、承認画面用の一覧（`GET /api/providers` の各項目の `plan`。宣言がなければ `null`）。(2) 「いなければ起動」（接続係。**実装済み**）と、プロバイダ側のpidファイルのロック（IBKR例。プロバイダ側の実装）。(3) `qrp provider status|doctor|install|start|stop`、`install`（`files`・`check`）と `state.json` の `install` の読み書き（**実装済み**。`install` は `files` を `providers/<名前>/app/` の下へ複写〔通常ファイルとディレクトリだけ。シンボリックリンクは断る。2,000個・64MiBまで。複写先が複写元の中なら断る〕し、`check` は接続確認。手順は宣言の順に走り、失敗した手順で止めて記録する。準備が済むまで接続は始めない〔理由 `NOT_PREPARED`〕。`stop` はセッションを閉じて `start` まで再接続しない）、IBKRの同梱宣言（未実装。配布版に含めるかは配布の判断待ち）。(4) `venv`（**実装済み**。moomoo の宣言が使う。moomoo-api は同梱せず、利用者のPCが PyPI から取る〔`source`〕）。

## 11. 実装状態

0.2 Draft（履歴の取り込みは `crates/qrp-provider` の `history` と `qrp-cli` の `provider_history` に**実装**。0.4 の `data.datasets`・`data.read` は `crates/qrp-provider` の `data` と `qrp-cli` の `provider_data` に**実装**。`hello` で話す版の範囲は 0.1〜0.2 のままで、`spec.data` は版の番号によらず読む）。QRP側のクライアントは `crates/qrp-provider`（メッセージ・版の交渉・`provider.json` の読み込みと指紋・stdio/UDSの接続・`hello`/`spec` の握手と必須の欄の検査・要求と応答の対応づけ・通知の欠け検出）まで**実装**。接続管理（状態機械・再接続・心拍。`Manager`）と、Serviceへの組み込み・画面のAPI（`/api/providers*`、§10）は**実装**。画面と、口座の読み取り（`accounts.list`・`account.balance`・`account.positions` の呼び出し）は**未実装**。実装があるのは、第三者向けの見本だけ（[examples/provider-mock/](../../examples/provider-mock/README.md)）: Python標準ライブラリだけの `mock`（`mock_provider.py`）と、言語に依らない適合検査の実行器（`conformance.py`）。`mock` は §12 の検査を全部通る。言語は仕様の指定ではない（標準入出力で1行1JSONを話せればよい）。本体に同梱する標準プラグインの言語・内容は未決（ライセンスの確認後）。実口座には一度も書き込んでいない。**実口座に触れる工程（読み取りを含む）は、毎回ユーザーの明示承認**。

## 12. 適合検査（`mock` が相手）

仕様の版ごとに、同じ一式の検査を持つ。組み込みでないプロバイダ（QRPの標準もユーザーのも）は、これが通ることを自分で確かめられる。

- **`mock`**: 決定的な模擬プロバイダ。時刻と約定規則（寄付き成行は次の寄付きの価格で約定する、など）を `spec` に宣言し、シナリオ（約定・部分約定・拒否・失効・切断・再接続・`epoch` の変更・重複通知・送信の時間切れ後の `UNKNOWN`）を再現する。**作り方の見本**を兼ねる。
- 検査の項目（0.1）:
  1. `hello`: 版の範囲が重なるときは共通の最大MINORを返す。重ならなければ `PROTOCOL_MISMATCH`。
  2. `spec`: 必須の欄、`access` の三値、`order_types` が開いた一覧、`cutoffs` の形。
  3. 冪等: 同じ `client_id` の `orders.place` を2回送っても注文は1つ（`idempotency: none` は一覧で確かめられる）。
  4. 段階: `stage` 0・1 の接続で `orders.place` は `READ_ONLY_STAGE`。
  5. 約定: `fills.list` は同じ `fill_id` を何度返しても同じ。`cursor` は不透明。
  6. 時間切れ: 応答を返さない注文の後、`orders.list` で状態が確かめられる。
  7. 切断: 標準入力のEOFで終わる。`ping` が返る。
  8. 通知: `epoch` 内で `seq` が単調。再接続で `epoch` が変わる。重複は `fill_id` で除ける。
  9. 値の形: 金額・数量・価格は10進の文字列。時刻はUTCのRFC 3339。
  10. 標準出力にメッセージ以外がなく、標準エラーに秘密・相場の値がない。
  11. 履歴（0.2）: `datasets` の各要素に `id`・`shape`・`granularity` があり、`bar` は `sides` を持つ。`market.history` の行は `t` が頼んだ期間の中で昇順、各側は4つの10進文字列、幅を超える期間は `next_from` で続き、`from >= to` は `INVALID_PARAMS`（行の検査は `mock` だけ。実際の取得元へは要求を出さない）。
  12. データ（0.4）: `data.datasets` の各要素に `id`・`shape` があり、`series` は `entity.kind`・`period.kind`（`date` か `time`）・`fields`（重ならない `name` と `type`）を持つ。`data.read` の行は `entity`・宣言した種類の `period`・宣言した `fields` だけを持ち、`decimal`・`integer` は10進の文字列。`complete` が偽の答えは `next_cursor` を持ち、たどると終わる。全部返した後の `next_cursor` で頼むと行は空。期間で頼んだ行は期間の中で `period` の昇順。宣言していない dataset は `NOT_SUPPORTED`（行の検査は `mock` だけ）。
  13. 公表の遅れ・訂正（0.4、**`mock` だけ**。第三者のプロバイダには課さない）: 模擬の漁獲 `mock.catch.d1` を、`x-mock.catch_at` で取得元の「今」を進めながら日ごとに取り込み、読める時刻の決まり（[data.md](data.md) 4.23）を当てた各時刻の見え方が、手で書いた表（公表が遅れた行・訂正・同じ時刻の2行・受け取りが遅れた行・後からの訂正）と合う。取得元の側の約束（`published_at` は答えを返す時より先でない、分からない行には付けない、`cursor` では公表の順、`fetched_at`・`usable_from` を付けない）も `mock` の答えで確かめる。
- 適合検査の実行器は [examples/provider-mock/conformance.py](../../examples/provider-mock/conformance.py)（`--mock` で約定・時間切れ・通知の検査を足す。書き込みを含むので実口座には使わない。`--readonly` は読み取りだけのプロバイダ用で、`orders.place`・`orders.cancel` を一度も送らない: 注文を送る検査 3・5・6・8 を流さず、4 は `spec` が注文の機能を宣言していないことの確認に替える。2026-12-05）。仕様書・実行器・`mock` は**同じ版でそろえて**配る。JSON Schema は【未実装】。
- **適合検査の線**（**既定**、2026-12-26、旧Issue 1838）: 本体がつなぐ提供元を、検査が落とさない。①検査が `hello` で送る版の範囲は、本体の範囲（`crates/qrp-provider/src/session.rs` の `SUPPORTED`、0.1〜0.2）と同じにする（実行器の `PROTOCOL_MIN`・`PROTOCOL_MAX`。2か所がずれたら `crates/qrp-cli/tests/kit_tools.rs` が落ちる）。0.2 だけを話す提供元は 0.2 で通り、`hello` の答えは「検査が送った最大と、`spec.protocol.max` の小さい方」でなければならない。0.4 の `data.*` は版を上げずに読む（§3.4）ので、後ろの検査も同じ範囲で話し合う。②口座・注文の欄は、**宣言した機能の分だけ**検査する（「無い機能は書かない」§3.1）。日次だけ・配信だけの提供元は、`account.balance`・`account.positions` を宣言していなければ呼ばれず、`rules.ruleset` は `orders.place` を宣言する提供元だけが名乗る。流さなかった分は出力に「対象なし」と出る。③`--readonly` で、`market.history`・`data.read` の取得した行と cursor は流さない（実際の取得元へ要求を出すため。`--mock` の相手でだけ流す）。宣言の形だけ確認した検査は `PASS` でなく `PART` と出て、最後に「ただし実データの検査は未実行: 番号」と出る。失敗ではなく、終了コードは変えない（0 のまま）が、「全部合格」と読まない。範囲外: 本体が `kind`（`external`）・`execution` を必須にしている件（方針待ち。実行器はこの2つを今までどおり見る）。

## 13. 変更履歴

- **追記、2026-12-29（版の数え方・予約欄。版は上げない）**: §0.2「版の数え方（6つの軸）」と §3.6「予約した欄（`state`・`requires`）」を足した。今ある約束の並べ直しと、名前だけの予約で、受け手の動きは変えない（予約した欄は今の QRP が読まず、書いても働かない）。データ側の約束は [data.md 4.28・4.29](data.md)。
- **文言の直し、2026-12-26（版は上げない、版の数字の食い違い）**: 先頭の「版」を 0.2 から 0.4 に直し（中身はすでに 0.3・0.4 を既定として書いていた）、`hello` の範囲が 0.1〜0.2 のままであること、文書の版・`hello` の版・適合検査の範囲の3つの数字を混ぜないことを §0 に書いた。決まりは変えていない（設計 §9.4 の V2・V3）。
- **文言の直し、2026-12-26（版は上げない）**: ①§0.1「版の約束」を足した（今ある約束を1か所に並べ直しただけで、新しい約束は足していない。相場の通知と現在値は仮の形のまま）。②「参照は gmo-fx・gmo-coin・kabu」の書き方を、読める見本（`mock`）と「同梱のプロバイダー（ソースを読めるとは限らない）」に直した。`mock` に合成の相場（`market.quote`・`market.ticks`、`x-mock.tick`）を足した。
- **追記、2026-12-05（`hosts`）**: 宣言 `provider.json` に、通信する相手のホスト名の欄 `hosts` を足した（§10）。承認の画面に出す事実の欄で、QRP は通信を絞らない。プロトコルのメッセージは変えないので版は上げない。
- **追記、2026-12-11（`synthetic`）**: 宣言 `provider.json` に、値が合成だという欄 `synthetic` を足した（§10）。真のプロバイダには撮影用の data root でだけつなぐ。プロトコルのメッセージは変えないので版は上げない。

- **0.4（既定、2026-12-12）**: 市場に属さないデータの宣言（`spec.data.datasets`、§3.4）と、観測の行を取るメソッド `data.read`（§4.8）。足すだけで、任意。0.3 までのプロバイダはそのまま動く。QRP側の読む実装と取り込みの操作（`/api/providers/{名前}/data`、`qrp provider data`）を入れた（2026-12-12）。`hello` で話す版の範囲は変えていない（`spec.data` は版の番号によらず読む）。`mock` は模擬の日次の系列（`mock.series.d1`）を宣言して返し、適合検査に項目12を足した。決定（2026-12-12）: 保存はData Planeのrelation（宣言から列を作る）、暗号化するかはdatasetの宣言（`storage.sealed`）、読んでよい時刻はQRPが決める。

- **0.3 への追記、2026-11-28（`orders.amend`）**: 預けてある注文の値だけを変える任意のメソッドと、`amend` の宣言の形（§4.7）。`"amend": false` の意味は変えていない。QRPもプロバイダも未実装。

- **0.3（既定、2026-11-27。QRPの側は為替の手動注文でだけ実装、§4.6）**: 新規と決済の区別（`position_effect`）、決済する建玉の指定（`close.positions`）、預ける注文（`LIMIT`・`STOP`・`OCO`、`attach`）、成行の `bound`、`client_id` の制約の宣言（§4.6）。足すだけで、任意。QRPが話す版は、読む・送る実装を入れたときに上げる。

- **0.2（Draft、2026-11-23）**: 履歴で取れるものの宣言（`market.history.datasets`、§3.3）と `market.history` の形（§4.5）を足した。足すだけなので 0.1 のプロバイダはそのまま動く（QRPは 0.1〜0.2 を話す）。QRP側に、宣言から計画して `fx_bar_m1` へ取り込む操作（`/api/providers/{名前}/history`、`qrp provider history`）を足した。`mock` は 0.1〜0.2 を話し、模擬の1分足を返す。決定（2026-11-23）: 想定した会社で決め打ちにしない、日足は組み込みの取得元のまま、履歴（バックテスト）と購読の蓄積は分ける。

- **追記、2026-11-24（`stop` と版の確かめ）**: `stop` は、QRPが起動した常駐プロセスを終わらせる（§10.1）。`hello.provider.version` が宣言の `version` と違えば `VERSION_MISMATCH` でつながない（§2.3）。プロトコルのメッセージは変えない（QRP側の規則だけ）。宣言と `hello` の版が違うプロバイダは、どちらかを直す必要がある（同梱・私用のプロバイダーも同じ）。

- **0.1（Draft）への追記、2026-11-21（準備と起動）**: 宣言に `launch`（uds のときだけ）と `install`（`files`・`venv`・`check`）を足した（§10.1）。プロトコルのメッセージは変えない（宣言ファイルとQRP側の規則だけ）ので、0.2 にしない。「依存はQRPが自動で入れない」を、「宣言に書き、承認したものだけを入れる」に改めた。

- **0.1（Draft）への追記、2026-11-21**: 実装したクライアントがまだなく、見本の `mock`・`ibkr` だけが話していたため、0.2 にせず 0.1 Draft の中で足した。寿命の2種（spawn / attach）と輸送の3種（stdio / UDS / TCP+TLS）、セッション規則（同時1つ・`SESSION_BUSY`・`limits.session_idle_s`・`epoch` の意味）、`hello` の `instance`・`now`、落とした通知は `seq` を飛ばす、`accounts.list`、`as_of` の意味と `refresh`、`account` 通知の形、取れない欄は省き `unavailable` で理由を添える、`connection.reauth` の `every`/`human`、`limits.open_orders`・`events_per_s`、注文の種類ごとの `venue`・`rules`、`idempotency: none` の対応表の永続化、READY のときの取り直しの順。

- **0.1（Draft、2026-11-19）**: 最初の版。設計書（口座とプロバイダの規格化、2026-11-12〜15）の能力宣言・機能の必要条件・規約の宣言を、版つきの仕様に書き直した。`market.*` のデータの形、データ層の提供元、HTTP/TCPの輸送は【予約】。
