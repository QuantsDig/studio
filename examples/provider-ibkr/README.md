# IBKR プロバイダ(Provider Spec 0.1、読み取り+ペーパーでの発注)

Interactive Brokers の IB Gateway(TWS API)につなぐ、[Provider Spec 0.1](../../docs/spec/provider.md) のプロバイダです。Rust で書いてあり、`examples/provider-mock/` の `mock` と同じく標準入出力で1行1JSONを話します。QRP本体のワークスペースには入っていません(`examples/` の独立したパッケージ)。

**発注できるのは、ペーパー口座(`DU…`)とペーパー用ポート(4002・7497)だけです。** ライブ口座・ライブ用ポートは、`--allow-live` が無い限り接続も発注もしません(ポートは起動時、口座は接続のたびと発注のたびに検査します)。実口座に触れる工程は毎回ユーザーの明示承認が要ります(Provider Spec §11)。

## できること

| メソッド | 中身 |
| --- | --- |
| `hello` `spec` `ping` `shutdown` | 仕様どおり。`stage` は保持し、`orders.place`・`orders.cancel` は段階2未満なら `READ_ONLY_STAGE`、読み取りは段階1未満なら `STAGE_TOO_LOW` |
| `account.balance` | **購読で持っているメモリの値**を即返す(会社へ問い合わせない)。通貨ごとに1行(現金 `cash` は `$LEDGER-CashBalance`)、基準通貨の行だけ `buying_power`・`net_liquidation`・`x-total_cash_value`(全通貨を基準通貨に換算した現金)を持つ。`as_of` は**会社の値をこのプロバイダーが受け取った時刻**(下記)。任意の `refresh: true` は、最後の取り直しから `--refresh-min-secs`(既定5)を過ぎていれば購読を張り直して受け取り直し、内側なら `as_of` 不変で返す。`x-source: "push"`、`x-stale`・`x-stale_reasons`(`LINK_DOWN`・`RESYNCING`・`ORDER_ACTIVITY`) |
| `accounts.list` | 管理している口座の一覧(`account`・`env`・`currencies`・`base_currency`・`identified`、仕様 §4.2)。口座IDが `DU` で始まるものは `env: PAPER`、ほかは `UNKNOWN`。段階1以上 |
| `account.positions` | 保有。数量0は出さない。株式は平均取得単価 `avg_price` つき |
| `orders.list` | 未約定(all open orders)と当日の完了(completed orders)を、`perm_id` で1つにして返す |
| `fills.list` | 当日の約定(executions)と手数料(commission report)を `execution_id` で結ぶ。手数料の通貨は `x-fee_currency`、約定した場所(`TSEJ`=東証、`JPNNEXT`=PTS など)は `x-venue`(0.6.3) |
| `x-ibkr.orders.whatif` | 発注せずに、IBKR に手数料と証拠金(初期・維持・貸付価値)の変化を計算させて返す(段階1以上)。仕様にない拡張(`x-`)。承認フローの前に見せるための値 |
| `orders.place` | 指値(`LIMIT`×`REGULAR`×`DAY`)と、寄付きの成行(`MARKET`×`OPEN`×`DAY`、0.6.0)。寄付きの成行は、IBKRに寄付き前の成行・当日(MKT DAY)として出す。日本時間の平日 8:00〜8:19 にだけ受け付け、それ以外は `CUTOFF`(祝日は見ない。0.6.3 で 8:58 から縮めた)。`client_id` を IBKR の `orderRef` に写して冪等にする(同じ `client_id` が既にあれば出さずにその記録を返す。確かめられなければ出さない)。IBKR へ渡した後に接続が切れたら、`CONNECT` ではなく `state: UNKNOWN` の記録を返す(0.6.2、`x-connection_lost_after_handoff: true`)。`CONNECT`(retryable)は、何も渡していないことが確かなときだけ。段階2以上 |
| `orders.cancel` | `client_id` で、この接続が出した未完了の注文を取り消す。段階2以上 |
| 通知 `session` | 層2(プロバイダ↔Gateway)の UP/DOWN、層3(Gateway↔IBKR)。切れたは 1100/2110、戻ったは 1101/1102・切れている間のデータファームの OK(2104/2106/2158)・切れる前からの購読に口座の値が届いたこと(0.5.2)。新しいセッションには切れたままの層3を知らせ直す。再接続・データ欠けで `epoch` が変わる |
| 通知 `account` | `subscribe` したときだけ。`account.balance` の結果と同じ形(`balances`・`as_of`、`account` を添える)を、更新が届いたら流す。`--account-notify-min-secs`(既定10)で間引く(間隔の内側の更新は、次の間隔の最初にまとまる)。切断・再同期・注文の更新による stale の変化も流れる |
| 通知 `orders` | `subscribe` したときだけ。発注・取消のあとの記録と、再接続のあとの未完了注文のスナップショット(`snapshot: true`) |

### 東証の銘柄(価格データには依存しない)

- 契約・売買単位・呼値は、銘柄ごとに Gateway から実行時に引く(`reqContractDetails` は購読なしで取れる)。conId や売買単位をコードに持たない。売買単位は `sizeIncrement`(なければ `minSize`)で、通常株は100、ETFは10のことがある。**売買単位が取れない銘柄は出さない**(100で埋めない)。
- 価格は呼び出し側が指定する(東証の相場はペーパーで取れない: 162)。呼値(`reqMarketRule`)に合わない価格は、**丸めずに `ORDER_NOT_ALLOWED` で断る**(利用者の入れた値は動かさない)。断りの文に、最も近い呼値の価格(下・上)を書く。what-if も同じ。
- 経路は `SMART`(主市場 `TSEJ`)。`TSEJ` への直接ルーティングは IBKR の API 予備設定で拒否される(error 10311)ので使わない。
- 寄付き(`OPG`)は東証で IBKR が拒否する(error 201)ので、`MARKET`×`OPEN` は出さない。出せるのは `LIMIT`×`REGULAR`×`DAY` だけで、それ以外は `ORDER_NOT_ALLOWED`。
- 注文時に IBKR が返す警告(例: 次の取引日まで取引所に出ない。code 399)は、拒否ではなく `x-notices` に載せて受け付ける。拒否は `BROKER_REJECTED`(`detail.ib_code` に IBKR のコード)。Gateway の「読み取り専用API」がオンで注文が拒否されたときは `READ_ONLY_GATEWAY`(人の操作が要る)。

### 残高の持ち方(購読を張りっぱなし)

- 接続がつながっている間、**口座要約の購読を1本**張りっぱなしにし(同時購読数の上限は未確認なので増やさない)、口座・通貨ごとの最新値をプロバイダーのメモリに持ちます。値は IBKR が変化を流すたびに更新されます(手元のペーパーでは、変化のあった行が約1〜2分おきに届いた〔2026-11-21、純資産の行〕。この間隔は IBKR の都合で、保証ではありません)。
- **`as_of` の意味**: 以前の版(0.2.0以前)は呼ばれた時刻を返していました。この版では「IBKR の値をプロバイダーが受け取った時刻」で、使った欄のうち最も古いものです。呼ばれた時刻ではありません。消費側は `as_of` が古いほど値が古いと読めます。
- **古くなった印**(`x-stale`)。`LINK_DOWN`: 切断中(最後の値を、`as_of` を古いまま返す)。`RESYNCING`: 再接続や取り直しのあと、最初の一括が終わるまで。`ORDER_ACTIVITY`: 自分の発注・取消、または注文の更新(約定を含む)を受けて、実数が古くなっている。約定ごとには読まず、最初の更新から `--order-debounce-secs`(既定3)待って、購読を張り直して**1回にまとめて**取り直し、印を消す。
- 再接続(`epoch` の更新)では、購読を張り直します。切断中の `account.balance` は、値があれば `LINK_DOWN` の印つきで返し(`NOT_READY` にしない)、一度も受け取っていなければ `NOT_READY`。ほかのメソッド(注文など)は切断中 `NOT_READY` のままです。
- 通貨別の行の `account` 欄は口座IDでない(実機で確認)ため、**管理口座が1つのときだけ**その口座の行とみなします。複数口座のときは通貨別の現金は持ちません。

### attach(UDS): 常駐して、QRP を入れ替えても購読が切れない

仕様 §2.1 の attach。既定は stdio(QRP が子プロセスとして起動)で、`--attach` を付けると、常駐してソケットで待ち受けます(Unix だけ)。

```
qrp-provider-ibkr --attach [--socket ~/.qrp-rs/providers/ibkr.sock] [--session-idle-secs 60]
```

- ソケットは `~/.qrp-rs/providers/ibkr.sock`(`--socket` で変えられる)。置き場のディレクトリは新しく作るときに本人だけ(0700)、ソケットのファイルも本人だけ(0600。本人だけの一時の置き場で作って権限を決めてから移すので、0600 になる前の姿は置き場に現れない)。誰かが待ち受けているソケットには入らない(終了コード2)。落ちたあとに残ったソケットのファイルは、次の起動で置き換える。
- **二重起動の防止(ロックとソケットの関係)**: 起動時に、ソケットと同じ場所・同じ名前の `.lock`(`~/.qrp-rs/providers/ibkr.lock`)の排他ロック(`flock`)を取り、プロセスが生きている間は持つ(落ちたときは OS が外す)。取れなければ(同じ名前のプロバイダが動いている)自分で終了する(終了コード2)。ロックのファイルには動いている側の pid を書く(読む人のための情報で、排他はロックで決まる。取れなかった側は書き換えない)。ロックを取れた=自分がこの名前の唯一のプロバイダ、なので、ソケットのファイルが残っていれば残骸のはずだが、ロックを知らない古い版(0.5.0 まで)や別物が同じパスで待ち受けているかもしれないので、消す前に**接続を試す**: つながれば入らない(終了コード2)。**接続を拒否された〔誰も聞いていない〕ときだけ**消して作り直す。ソケットでないファイルが同じパスにある、拒否以外の理由で確かめられない、のときは消さずに失敗する(終了コード2)。
- **セッションは同時に1つ**。2つ目の接続は、最初の要求(`hello`)に `SESSION_BUSY`(`retryable: true`)を返して閉じる。無通信が `--session-idle-secs`(既定60。`limits.session_idle_s` に宣言)続いたら、プロバイダが自分からセッションを閉じる(QRP は `ping` で保つ)。
- `shutdown` は「このセッションを閉じる」で、プロバイダは終わらない。QRP が切れても、Gateway への接続と口座要約の購読は続く(QRP が来る前、起動した時点から始める)。次のセッションは**新しい `epoch`** で始まり、`hello.instance.id` は**同じ**(QRP を入れ替えても動き続けていたと分かる)。
- セッションが替わると、段階(`stage`)と購読のトピックは捨てる(仕様 §7: 購読は接続ごと)。つながっているなら、セッションの最初の通知として `session` の `UP` を流す。古いセッションに向けた遅れた応答は、新しいセッションには流さず捨てる。
- 終了は SIGTERM/SIGINT で(ソケットのファイルは消さない。上のとおり次の起動で置き換わる)。launchd などで常駐させるときの宣言ファイルは `attach/provider.json`(§10。接続先のポート・client id は、このプロバイダの起動引数に持つので、QRP 側の `params` は要らない)。

### 接続

起動して `hello` に答えたあと Gateway へ1本つなぎ、**つなぎっぱなし**にします。最初に Gateway が起きていないときは、待ち間隔を倍にしながら(上限60秒)つなぎ直します。つながったあとに切れたら、ibapi が間隔を延ばしながら(上限30秒)再接続し続けます(`reconnect_forever`)。切れている間の要求は `NOT_READY`(再試行可)で返し、黙って溜めません。再接続したら、`epoch` を進め、口座がペーパーのままか再検査し、`orders` を購読していれば未完了注文のスナップショットを流します。

口座の検査で断られたとき、止まって人の操作を待つのは `LIVE_NOT_ALLOWED`(ライブ口座が見える)と `ACCOUNT_MISMATCH`(想定した口座が無い)だけです。ほかの断り(Gateway のログイン直後で口座の一覧がまだ届かない `NOT_READY`、時間切れ、切断)では、接続を捨てて最初からつなぎ直し続けます。ibapi のつなぎ直しが120秒たっても戻らないときも、接続を作り直します(0.6.6。それより前は、つなぎ直しの直後の検査がどの理由で断られても接続係が止まり、Gateway が戻っても Service を再起動するまで `NOT_READY` のままでした)。接続係の stderr の行には UTC の時刻を付けます(0.6.6)。

紙口座の Gateway を最初から起動した時に出る注意書き(「This is not a brokerage account」)が開いたままだと、Gateway は接続の途中で 10141(Paper trading disclaimer must first be accepted for API connection.)を1通だけ返して、接続を切ります。本番では 2026-12-15 21:56 に実測しました。ibapi はこの1通を接続の失敗と一緒に捨てます。

そこで 0.6.7 は、接続に失敗した時に、素のソケットでつなぎ始め(ハンドシェイクと START_API。要求は送らない)だけを送り、最初の断りの番号を読みます。10141 なら次のように知らせます。

- その間の要求の断りは `TERMS_ACCEPT_REQUIRED`(人の操作待ち。`retryable: false`、`needs_human: true`)で返します。
- 通知 `session` は、層2 を `DOWN`・`PAPER_DISCLAIMER_NOT_ACCEPTED`・`needs_human: true` にし、`attention` も出します。同意されるまでの間に1度だけです。
- つなぎ直しは続け、つながったら元に戻ります。

注意書きにはプロバイダは同意しません。同意するのは Gateway の画面での人の操作か、IBC の `AcceptNonBrokerageAccountWarning=yes` で、どちらにするかは持ち主が決めます。

未確認: 確かめのつなぎ始めは古い文字の形の版(v100..151)で話します。注意書きが開いた実の Gateway がこの版にも同じ 10141 を返すかは、まだ確かめていません。確かめ方は、同じバイト列を送る小さな script を別の client id で走らせることです。

## 動かす

```
cd examples/provider-ibkr
cargo build --release
# 手で試す(標準入力に1行ずつ):
target/release/qrp-provider-ibkr --port 4002
{"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "me", "version": "0"}, "stage": 1}}
{"id": 2, "method": "account.balance", "params": {}}
```

引数: `--host`(既定 127.0.0.1。loopback だけ)、`--port`(既定 4002 = ペーパー)、`--client-id`(既定 100)、`--allow-live`、`--expect-account`(0.6.4)、`--accounts-file`(0.6.5)、`--attach`、`--socket`、`--session-idle-secs`(既定60)、`--startup-wait-secs`(既定8)、`--max-open-orders`(既定10)、`--refresh-min-secs`(既定5)、`--account-notify-min-secs`(既定10)、`--order-debounce-secs`(既定3)。**ペーパー用でないポート(4002・7497 以外)は `--allow-live` が無い限り起動しません。** 宣言ファイルの例は、spawn が `provider.json`(接続先は `params` の `host`・`port`・`client_id` に出して、`command` の `{host}`・`{port}`・`{client_id}` で置き換える。`port` と `client_id` には既定を置かない〔設定するまで起動しない〕)、attach が `attach/provider.json`(`transport: {kind: uds, path: ~/.qrp-rs/providers/ibkr.sock}`。`command` も `params` も書かない)。

### 口座を覚えて照合する(0.6.5)

`--expect-account` を書かなくても、初めてつながった Gateway の口座を覚え、以後はそれと照らします。覚えた口座が見えない Gateway(同じ機械の別の人の Gateway、ポートの取り違え)には、何も読まず何も送らずに切ります(`ACCOUNT_MISMATCH`、人の操作待ち)。

- 覚える場所: `~/.qrp-rs/providers/ibkr-accounts.json`(`--accounts-file` で変えられる)。本人だけが読める(0600)。口座番号はそのまま書かず、ファイルごとの salt をつけた SHA-256 で持ちます。口座番号は桁が少ないので、ファイルを持つ人が総当たりすれば戻せます。目的は番号を画面・ログ・ファイルにそのまま出さないことで、秘密を守ることではありません。
- ペーパー(`DU…`)と実口座は別々に覚えます(同じ人でも番号が違う)。それぞれ、初めて見たときに覚えます。実口座は `--allow-live` が無ければ、覚える前に断ります。
- 覚えた口座が1つでも見えていれば通します(口座が増えても止めない)。新しく見えた口座は覚え足しません。
- 覚え直し(口座を変えたとき): ファイルを消す(ペーパーだけなら `paper` の欄を消す)→ プロバイダを起動し直す。ユーザーの操作です。
- `--expect-account` を付けたときは、そちらだけで照らします(覚えたものは使わない)。
- 覚える場所が無い(`HOME` が無い spawn など)・ファイルが壊れているときは照合しません(ログに1回出す)。

### 想定した口座の照合(0.6.4)

`--expect-account <口座番号か、その末尾4桁以上>` を付けると、つながった Gateway の口座一覧にその口座が無いとき、何も読まず何も送らずに切ります(`ACCOUNT_MISMATCH`。層2 DOWN と attention、人の操作待ち。再接続のたびにも照合)。同じ機械で複数の人が IB Gateway を動かしたとき、別の人の Service や設定違いのポートから、本人の口座の値を読んだり本人の口座へ注文を届けたりしないためです。付けなければ今までどおり(照合しない)。口座番号はメッセージ・ログに出しません。宣言ファイル(`provider.json`)は変えていないので、使うときは常駐の起動引数(launchd の `ProgramArguments`)に足します。

### 前提(ユーザーの手が要る部分)

1. IB Gateway を起動し、ログイン画面で **IB API** を選び、ペーパーでログインする(資格情報はこのプロバイダに渡さない)。
2. Gateway の設定(Configure → Settings → API → Settings)で、ソケットクライアントが有効、「ローカルホストからのみ接続を許可」がオン、ポートが `--port` と同じ。**発注するときは「読み取り専用API(Read-Only API)」をオフ**にする(オンのままだと Gateway 自体が注文を拒否する。読み取りだけなら、オンのままでよい)。

読み取り専用APIは、このプロバイダのコードによる拒否とは**別の鍵**です。プロバイダはこの設定を読みも変えもしません(変える呼び出しがコードに無い)。

## 常駐(launchd)の雛形

`launchd/com.qrp.provider-ibkr.plist` は、attach のプロバイダを、ログイン中のユーザーの LaunchAgent として常駐させる**雛形**です(このリポジトリは置くだけで、Mac には入れません。入れ方の手順は持ちます)。

雛形がしていること:
- `ProgramArguments` は `<YOUR_BINARY_PATH> --attach`。`--socket` を書かないので、ソケットは既定の `~/.qrp-rs/providers/ibkr.sock`。接続先のポートと client id も省略(既定の 4002 と 100)。変えるときは引数に足す。
- `RunAtLoad` で、ログイン時に起動する。
- `KeepAlive` は `SuccessfulExit: false`: 異常終了(クラッシュ・シグナル・終了コードが 0 以外)したら起動し直し、正常終了(0)では起こさない。`ThrottleInterval` は 30 秒。attach のプロバイダが終了コード 2 で終わるのは、**別のプロバイダが同じ名前で動いている**〔ロックが取れない、またはソケットにつながる〕とき(手で動かしている、二重に読み込んだ)と引数の誤りで、どちらも直るまで繰り返しても意味がない。launchd の既定(10 秒)だと 1 日に約 8,600 回起動し直してログに積むので、30 秒に空ける(手で動かしていた別のプロバイダが終わったときは、30 秒以内に引き継ぐ)。launchd は終了コードで再起動を使い分けられないので、「繰り返さない」のでなく「間隔を空ける」にした。
- `EnvironmentVariables` は `HOME` だけ(既定のソケットの場所を決める)。QRP の鍵・IBKR の資格情報は渡さない。
- `StandardOutPath`・`StandardErrorPath` は `~/.qrp-rs/logs/` の下。ログに口座番号・金額・相場の値は書かない設計だが、ローテーションはしない(大きくなりうる)。

書き換える箇所(plist は `~` や `$HOME` を展開しない):
1. `<YOUR_BINARY_PATH>`(1 か所): `qrp-provider-ibkr` の絶対パス。launchd は `PATH` を探さない。
2. `<YOUR_HOME>`(3 か所: `HOME` とログ 2 つ): 自分のホームディレクトリの絶対パス。
3. ログの置き場 `<YOUR_HOME>/.qrp-rs/logs` は、先に作っておく(launchd はディレクトリを作らない)。
4. 書き換えたあとは `plutil -lint` で形を確かめる(雛形そのものは通る)。

運用上の注意:
- **IB Gateway 自体は、ログイン項目に入れる**(このプロバイダは Gateway を起動しない。Gateway が落ちている間は、プロバイダは `NOT_READY`〔再試行可〕を返しながら、つなぎ直しを試み続ける)。
- **日次の再起動・再ログインは、人の操作が残る**。Gateway は毎日(設定した時刻に)再起動し、週に一度ほどログインのやり直しが要る(IBKR の説明に基づく理解で、手元では未確認)。ログインし直すまで、プロバイダは `LINK_DOWN` の印つきで最後の値を返す。
- 残骸のソケットは次の起動で置き換わる(落ちたあとに消さなくてよい)。

## 試験

```
cargo test                                                  # Gateway なしで動く試験(単体・標準入出力・禁止呼び出しの検査)
QRP_IBKR_PAPER=1 cargo test --test paper_gateway -- --ignored --test-threads=1 --nocapture   # ペーパー実機
```

実機の試験は、(1) 口座・保有・約定の読み取り、what-if、指値DAYの発注、同じ `client_id` の再送が増えないこと、OPGの拒否、取消、(2) 手元のTCP中継(127.0.0.1:7497)を切って Gateway への接続断を作り、`NOT_READY` → 自動再接続 → `epoch` の更新 → 未完了注文のスナップショット → 取消、までを通します。発注の指値は **約定しない安い買い**(`QRP_IBKR_TEST_PRICE`、既定 1000円、銘柄は `QRP_IBKR_TEST_SYMBOL`、既定 7203)にしてください。

## 適合検査(読み取り)

```
python3 conformance_readonly.py -- target/release/qrp-provider-ibkr --port 4002
```

`../provider-mock/conformance.py` の検査のうち、読み取りで成り立つ項目(1 hello、2 spec、4 段階、9 値の形、7+10 終了・出力)だけを実行します。3 冪等・5 約定・6 時間切れ・8 通知は、発注するか `mock` のシナリオが要るので当てはまりません。4 と 9 は残高を読むので **Gateway がログイン済みのペーパーが要ります**(Gateway なしでは `NOT_READY` で落ちるのが正しい動きです)。

## 既知の限り(known limits)

- **寄付きの成行**(ペーパー、2026-11-25): 08:15 に試験の道具から 9432 を100株、MKT・DAY・outsideRth=false で出すと、拒否も警告もなく受付になり、09:00:00 に TSEJ で100株が1件で約定した。このプロバイダ経由(0.6.0)の発注は未確認。
- **実機で確かめた範囲**(ペーパーの Gateway、2026-11-19、東証の営業時間外): 残高・保有・注文一覧・約定一覧の読み取り、what-if(手数料・証拠金の変化)、指値DAYの発注(状態 `PENDING`、IBKR の警告 code 399 を `x-notices` に載せて受付)、同じ `client_id` の再送が増えないこと、取消(`CANCELLED`)、OPGの拒否、ネットワーク断(TCP中継を切る)からの自動再接続・`epoch` の更新・未完了注文のスナップショット。詳細と実行結果は PR に書いた。
- **未確認**: **実際の約定**(東証が開いていない時間にしか確かめていない。約定の `fill_id` の結び付け・手数料の結び付け・約定時刻の形(`parse_exec_time`)は、ユニットテストの合成データだけ)。部分約定。ライブ口座(このプロバイダは拒否する)。Gateway 自体の再起動(ログイン画面を伴う)。ETFなど売買単位が100でない銘柄の実発注(単位は contractDetails から取る作りだが、1306 では未実行)。
- 発注の価格は呼び出し側が指定する。相場を取れない(ペーパーの東証: 162)ので、**約定しやすさ・値幅制限・呼値以外の価格の妥当性は検査しない**。値幅制限を外れた価格は IBKR が拒否し、`BROKER_REJECTED` で返る。
- 同じ `client_id` で銘柄・売買・数量・指値が違う注文が来たら、前の記録を返さずに `ORDER_NOT_ALLOWED` で断る(同じ中身は、これまでどおり前の記録を返して送り直さない)。0.6.8 から。
- 注文・取消を Gateway へ渡した**後**に、接続が切れた・読めないなどの誤りが来た時は、断りにしない。注文は一覧で確かめて、載っていればその記録、確かめられなければ状態 `UNKNOWN` の記録で返す。取消も、一覧で取消済みなら成功、そうでなければ `TIMEOUT`(結果不明)で返す(`CONNECT` と返すと「出していない・取り消していない」と読まれる)。断りと言い切るのは、IB の公式の番号表(<https://interactivebrokers.github.io/tws-api/message_codes.html>)で、その操作が断られたとはっきり書いてある番号だけ: 発注は 201(Order rejected)、取消は 135・161(取消が通らない)、発注・取消とも 321 で文面に `Read-Only` とある物(Gateway 自身の「読み取り専用APIなので受けない」。`READ_ONLY_GATEWAY` で人に設定を促す)。399・21xx の警告・文面のない 321・202(発注の流れでは取り消された知らせ)・知らない番号は、断りにせず結果不明として一覧で確かめる(通知の文は記録の `x-notices` に残す)。発注の結果が分からない時の仮の記録(状態 `UNKNOWN`)にも `filled_quantity` は付けず、`x-filled_quantity_unknown: true` を付ける。注文の記録の約定数量が読めない時(有効な注文の一覧で、状態の知らせが無く、注文の欄が 0 の時など)は、0 と書かず、`filled_quantity` を付けずに `x-filled_quantity_unknown: true` を付ける。完了した注文の一覧では、TWS が送るのは「まだ約定していない数量」なので、出した数量は残り+約定で書く(ibapi 5.7.0 の文書による。実 Gateway では未確認)。取消の確認(状態 Cancelled か通知 202)が届いた後に、一覧の読み直しだけが失敗した時は、エラーにせず、取消済みの記録に `x-read_failed` を付けて返す。
- 価格は呼値に合うものだけを出す。合わなければ丸めずに断る(以前は買いを切り下げ・売りを切り上げて出し、`x-price_adjusted` で知らせていた。値を動かして出すことはしなくなった)。
- 取り消せるのは、この接続(`--client-id`)が出した注文だけ。別のクライアント(TWS画面など)が出した注文は IBKR が取消を受け付けない。
- 買付余力・純資産は基準通貨の行だけ(2026-11-21 のペーパーは JPY。2026-11-19 の夜には USD だった。口座の設定で変わる)。通貨別の行は現金だけ。
- `fills.list` は当日分(TWS の既定)で、`cursor` を持たない(`"cursor": "none"`)。毎回当日の全件を返し、消費側が `fill_id` で冪等に取り込む。
- IBKR の `Inactive` は「拒否」と「取消」を区別できないため `REJECTED`(`reason` に注記)とした。
- QRP以外(手動やTWS画面)で出した注文は `client_id` が `null`(`order_ref` が空)。仕様 §4.3 は `client_id` を持たない注文を定めていない。
- `orders` の通知は、発注・取消の直後と再接続のスナップショットだけ。IBKR 側での約定・失効の変化は通知せず、消費側は `orders.list` / `fills.list` で取り直す(仕様 §7 の取り戻し)。
- 層1(QRP↔プロバイダ)の切れ目の検出は QRP 側(監督役)の仕事で、QRP側のクライアントは未実装(仕様 §11)。
- `terms` は事実を書いた宣言で、`storable` などの多くは `UNKNOWN`。GFIS 補足の英語原本・主契約は未読。相場を取得する版で見直す。`ai_use` はユーザー判断(2026-11-19)を条件として書いた。
- `planned_cuts` は空。Gateway の日次再起動の時刻は Gateway の設定で、宣言には持たない。`reauth.weekly: true` は IBKR の説明に基づく理解で、手元では未確認。
- **ibapi(Rust、MIT)の由来**: ibapi は IBKR の TWS API の `.proto` から生成したコードを含む。その由来とライセンス(IBKR の TWS API ライセンス、インストーラに出る GPLv3 らしき本文との関係)は **未確認**。配布物に入れる前に確認する。このPRは配布物ではなく `examples/` のソースだけ。
- 同じ `client-id` で他のクライアント(TWS 画面、別スクリプト)が接続していると `CLIENT_ID_IN_USE`(`attention` つき)。`--client-id` を変える。

## 仕様との差分(Provider Spec 0.1 Draft、2026-11-21 改訂〔〕に対して)

この見本が、仕様に無い・仕様と違う形で決めたところ。仕様は変えていない。設計資料 `account-binding-and-balance.md`・`always-on.md` はこのMacに無く未参照で、`docs/spec/provider.md` だけを根拠にした。

1. **拡張(`x-`、判断には使わない事実)**: `account.balance` の `x-source: "push"`・`x-stale`・`x-stale_reasons`(`LINK_DOWN`・`RESYNCING`・`ORDER_ACTIVITY`)・`x-total_cash_value`(全通貨を基準通貨に換算した現金)、`spec` の `x-` の `note`。QRP側は今は読まない。
2. **切断中の `account.balance`**: 仕様は触れていない。メモリの値があれば `x-stale` の印つきで返し(`NOT_READY` にしない)、一度も受け取っていなければ `NOT_READY`。ほかのメソッド(注文など)は切断中 `NOT_READY`。消費側は `x-stale` を見ないと古い値を新しい値と読む。
3. **`accounts.list`**: 仕様の形どおり。`env` は口座IDが `DU` で始まれば `PAPER`、それ以外は `UNKNOWN`(`--allow-live` のときも実口座と宣言しない)。根拠は `spec` の `features.accounts.list.note`(IBKR のペーパー口座の番号体系という理解で、手元のペーパー口座で `DU` を確認)。`identified` は常に true(IBKR は口座IDを返す)。`currencies`・`base_currency` は口座要約の最初の一括のあとに取れる(それまでは省いて `unavailable` に `NOT_READY`。起動直後の呼び出しは猶予のあいだ待つ)。`label`・`trade_access`・`kind`・`sub_accounts`・`account_settings` は任意の欄で、実装していないので省く(取れなかったのではなく、宣言していない)。
4. **`limits`**: `open_orders: 10` は**このプロバイダが守る上限**(`--max-open-orders`、超えると `ORDER_NOT_ALLOWED`)で、IBKR が公表する値ではない〔IBKR の上限は未確認〕。`session_idle_s: 60` は attach のセッションにだけ効く(stdio の spawn は閉じない)。`events_per_s: 50` は上限の宣言で、この見本は数えていない(通知は `account` が既定10秒に1回など、これよりずっと少ない)。
5. **`hello`**: `instance.id` は `i-<pid の16進><起動時刻ナノ秒の16進>` で、プロセスごとに新しい。`now` はプロバイダの時計(UTC)。
6. **起動直後**: `hello` は接続を待たず即返す(4〜12 ms。新しく作ったバイナリの初回起動で 1.4 秒)。接続前の呼び出しは、起動から `--startup-wait-secs`(既定8)のあいだだけ接続と最初の一括を待つ。猶予後の `NOT_READY` は待たず、`detail.retry_after_ms: 1000` を添える(仕様に `retry_after_ms` は無い。`detail` は任意の欄)。
7. **`rules.ruleset`**: の `IBKR_JP_FIXED` は costs.md に無いIDだったので、`IB_FIXED` に直した。注文の種類の `rules` も `IB_FIXED`、`venue` は `EXCHANGE`(SMART 経路で取引所に出る)。
8. **`connection.reauth`**: `{"every": "weekly", "human": true}`。IBKR の説明に基づく理解で、手元の Gateway では未確認(その変更から変わらず)。
9. **適合検査**: 読み取りの実行器 `conformance_readonly.py` が 1・2・4・9・7+10 を通る(ペーパーGatewayつき、2026-11-21)。3 冪等・5 約定・6 時間切れ・8 通知は、発注するか `mock` のシナリオが要るので対象外で、冪等・取消は `tests/paper_gateway.rs` が通す。

## attach の仕様との差分

1. 起動の引数(`--attach`・`--socket`・`--session-idle-secs`)と既定のソケットの場所は、仕様 §2.1 に書かれた範囲(`~/.qrp-rs/providers/<名前>.sock`、0600、同時1セッション、`SESSION_BUSY`、`session_idle_s`)で決めた。仕様に無いのは、置き場のディレクトリを新しく作るときの 0700、残骸のソケットを置き換える/生きたソケットには入らない(終了コード2)取り決め、`SESSION_BUSY` を返した接続を閉じること。
2. `SESSION_BUSY` は、2つ目の接続が最初に送る要求(`hello` を想定)への応答として返す。`hello` 以外の要求が先に来ても、同じ応答を返して閉じる。
3. **ソケットの相手の確認は、ファイルの権限(0600、置き場 0700)だけ**。相手のユーザーIDは確かめない(同じユーザーの別プロセスは入れる)。
4. 古い接続の遅れた応答を捨てる仕組み(世代)は、1つのセッションが閉じて次が始まるまでの間にだけ働く。同じセッションの中の応答の順序は仕様どおり(要求の順序と同じでなくてよい)。
5. Windows は対象外(UDS が無い)。
6. **二重起動のロックの場所**: `~/.qrp-rs/providers/<名前>.lock`(ソケットと同じ場所)。`provider.md` §10.1 の「書く場所」は QRP が書く場所(`<data root>/providers/<名前>/`)の定めで、プロバイダ自身のロックは対象外と読んだ〔は未マージ〕。
7. **`hello` の即返し**: 接続のハンドシェイクが終わらない Gateway(受け付けるだけで返事をしない待ち受け)でも、attach・spawn の両方で `hello`〔1秒未満〕と `ping` が即返ることを `tests/attach.rs`・`tests/stdio.rs` が測る。新しく作ったバイナリの初回起動の遅さ(手元で約1.4秒)は、プロセスの起動の話で `hello` の応答ではない。
6. **宣言ファイルの書式**: main の `docs/spec/provider.md` §10 は `params` を `[{"name", "default"?}]` と書くが、QRP 側の読み込み(`crates/qrp-provider/src/manifest.rs`)は `kind`(`text`・`host`・`port`・`int`・`choice`)・`label`・`choices` も読むので、`kind` と `label` を付けた。§10 の文言の追記が要る。`transport.path` の `~/` は、読み取りが(未マージ)に入るまで、QRP 側は展開しない。

## Provider Spec への申し送り(仕様は変えていない)

1. 段階が足りないときの読み取りの拒否の `code`(`STAGE_TOO_LOW` を使った。標準の一覧に無い)。
2. `fills.list` の `cursor` を持たない会社の宣言(`"cursor": "none"` と書いた)。
3. QRP外で出された注文の `client_id`(`null` にした)。
4. 東証のIBKRでは `OPG` が拒否されるので、`MARKET`×`OPEN` は寄付き前に出す MKT DAY で表す(0.6.0)。寄付き前に出せなかった分(8:20以降)は出さない。8:20 には JapanNext PTS の昼の取引が始まり(松井証券の案内。SBI の案内は 9:00 で食い違う)、SMART の成行が東証の板寄せより先に PTS で約定しうるため(ペーパーで連続取引中の SMART が JPNNEXT へ回ったのは確認済。8:20〜8:59 に出した成行が PTS で約定するかは未確認)。注文の記録の `session` は IBKR の tif(DAY)から `REGULAR` と出る(寄付きの成行として出したかは `client_id` で見分ける)。ペーパーの約定の模擬が本番の東証と同じかは未確認。仕様側に指値の `limit_price` の欄と、what-if(`x-ibkr.orders.whatif`)の正式な名前・形が要る。
5. 銘柄ごとの売買単位は `min_unit`(整数1つ)で表せない(ETFは10)。0.6.1 から `markets.JP["orders.place"].min_unit` に東証の株の100を宣言し(QRP の朝の送信がこれで数量を確かめる)、銘柄ごとの単位は発注のときに IBKR の contractDetails で確かめる。100の倍数でない単位の銘柄(ETFなど)は、QRP の朝の送信では出ない。銘柄ごとの宣言の形が要る。
6. `orders.list` は `day` を見ない。返すのは Gateway が持っている未完了の注文と完了した注文(`completed_orders`)で、毎日の自動再起動(このMacでは23:45)のあとに前の日の完了した注文が残るかは未確認。`fills.list` も `day`・カーソルを見ず、Gateway が返す約定(当日分の見込み)を一度に返す。約定の照合は、寄付きの日の引け後から自動再起動の前までに行う。
6. 通知 `session` の層3を、Gateway の通知コード(1100/1101/1102/2110)から作った。層3の理由コードの標準化。
