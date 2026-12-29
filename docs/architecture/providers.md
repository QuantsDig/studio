# 9. プロバイダー(外の会社や取得元につなぐ別プロセス)

2026-12-12。QuantsDig の側のクライアントの作りと、「なぜ別プロセスか」「なぜ会社名で分けないか」を書く。約束の全部は [provider.md](../spec/provider.md) にあり、作り方は [docs/provider-guide/README.md](../provider-guide/README.md)。注文の流れは 8章(orders.md、これから)、為替の受信からの最短経路は [fx-live.md](fx-live.md)。

## 9.1 全体

**事実**(`crates/qrp-provider/src/lib.rs`、`crates/qrp-cli/src/provider_hub.rs`)。

```mermaid
flowchart LR
  subgraph S["Service"]
    HUB["窓口(provider_hub)<br/>一覧・承認・設定・起動と停止"]
    MGR["接続の管理(Manager)<br/>プロバイダーごとに1スレッド"]
    SES["1回の接続(Session)<br/>hello・spec・要求と応答"]
    USE["使う側<br/>口座、為替の受信と注文、履歴の取り込み"]
  end
  FILE["provider.json<br/>(同梱 plugins/、利用者が置く providers/)"]
  P["プロバイダーのプロセス"]
  X["会社・取得元"]
  FILE --> HUB --> MGR --> SES
  SES -- "1行1 JSON(stdio か同じ機械のソケット)" --> P --> X
  USE --> MGR
```

- プロバイダーは、会社や取得元ごとの**別プロセス**で、Service と「1行に1つの JSON」で話す。言語は問わない。
- Service の側は3段。届け方と承認(`crates/qrp-provider/src/manifest.rs`、`crates/qrp-cli/src/provider_hub.rs`)、接続の管理(`crates/qrp-provider/src/manager.rs`)、1回の接続(`crates/qrp-provider/src/session.rs`)。メッセージの形と版は `crates/qrp-provider/src/protocol.rs`。
- **なぜ別プロセスか**: 会社ごとの SDK・認証・再接続の癖を Service の外に出すため。プロバイダーが落ちても、日次の計算や画面は止まらない。配布できない SDK(利用者が自分で入れる物)を本体に入れずに済む。
- **なぜ会社名で分けないか**: プロバイダーは利用者が作れる物なので、本体が知っている会社で決め打ちにすると、新しい相手のたびに本体を直すことになる。本体は宣言(`spec`)の欄だけを見て、使える物を使い、使えない物は理由つきで出す。

## 9.2 届け方と承認

**事実**(`crates/qrp-provider/src/manifest.rs`、`crates/qrp-cli/src/provider_hub.rs`、`crates/qrp-cli/src/provider_install.rs`)。

- 宣言ファイル `provider.json` は、配布物に同梱した物(実行ファイルの隣の `plugins/`)か、利用者が data root の `providers/` に自分で置いた物。**起動のコマンドは、利用者が置くファイルにだけ書ける**。画面・API・AI からは書き換えられない(任意のコマンドの実行になるため)。
- **承認は指紋に付く**。指紋は宣言ファイルのバイト列の sha256 で、承認した後にファイルが変わったプロバイダーは起動しない。同梱の物は、版の番号だけが違う時に限り承認を引き継ぐ(比べ方は provider.md 10)。
- 接続先(ホスト、port、口座の指定)は宣言に名前だけ書き、値は設定に持つ(承認の対象外)。秘密の値は、本人だけが読めるファイルに置き、宣言にも配布物にも入れない。
- 準備(`install`)は、利用者が宣言の隣に置いた物を data root の中へ写すだけで、何も消さず、何度やっても同じ結果になる(`crates/qrp-cli/src/provider_install.rs`)。
- これらの口(`/api/providers` の下)は、この機械の画面だけ。LAN・リモートの入口・MCP の表には載せない([surfaces.md](surfaces.md))。コマンドの口は `crates/qrp-cli/src/provider_cli.rs` で、同じ API を呼ぶ。

## 9.3 接続の管理

**事実**(`crates/qrp-provider/src/manager.rs`、`crates/qrp-provider/src/session.rs`)。

- 寿命は2つ。Service が子プロセスとして起動する形と、すでに動いている常駐のプロバイダーへつなぎに行く形。後者は、Service を入れ替えても、プロバイダーの側の購読やゲートウェイのログインが切れない。
- `Session` は1回の接続で、作る時に起動(または接続)から `hello`・`spec` の交換までを済ませる。切れたら使えなくなり、作り直すのは `Manager`。読みは別スレッドで読み切り、相手の標準出力を詰まらせない。
- `Manager` はプロバイダーごとに専用のスレッドを1本持ち、状態(provider.md 6 の表)、再接続(待ち間隔を延ばす)、心拍を回す。日次の計算や取り込みとは別に動くので、プロバイダーの故障が計算を止めない。
- 版は `hello` で交換し、同じ MAJOR の中で共通する最大の MINOR を使う。重ならなければ、人の操作が要る状態にして機能を有効にしない。
- 通知には番号が付き、欠けを見つけたら取り戻す(provider.md 7)。

## 9.4 宣言から使う物を決める

**事実**(`crates/qrp-provider/src/history.rs`、`crates/qrp-cli/src/provider_history.rs`)。

- `crates/qrp-provider/src/history.rs` は、宣言された履歴(`datasets`)を「述べられた事実」として読むだけで、会社も Data Plane の relation も知らない。何に使うかは、使う側(`crates/qrp-cli/src/provider_history.rs`)が事実から決める。たとえば「1分足で、BID と ASK の両方がある通貨ペア」なら為替の1分足の relation へ取り込む。
- 使わない dataset は、理由の符号と事実の文を付けて一覧に出す。使える形を足すのは本体の版上げで、その時に同じ宣言がそのまま使えるようになる。
- 保存してよいかは規約の宣言(`terms`)と突き合わせる。条件つきの物は、人が条件を確かめた記録がある時だけ取り込む。
- 取り込みは1回分ずつ(要求の数と時間に上限)行い、1回分を1つの view として公開する([storage.md](storage.md))。答えが規格に合わない時は、その回の何も保存しない。
- **市場に属さないデータ**(provider.md 3.4・4.8、2026-12-12): 同じ分け方で、`crates/qrp-provider/src/data.rs` が `spec.data.datasets` と `data.read` の答えを事実として読み、`crates/qrp-cli/src/provider_data.rs` が宣言から取り込み先(宣言から列を作る relation、`crates/qrp-data/src/declared.rs`、data.md 4.23)を決めて取り込む。使わない dataset は理由の code つきで一覧に出す。受け取った時刻・取り込みの番号・読んでよい最初の時刻は `provider_data` が付け、プロバイダーは付けられない。読んでよい時刻は時刻そのものを入れ、翌日などの区切りは読む側が当てる(取り込みの側に時間帯の表を持たないため)。続きの場所(取得元の cursor)と保存の条件の確認は、履歴と同じく `providers/<名前>/state.json` に持つ。日次の取り込みの回・画面・式から読む口はまだ無い。

## 9.5 使う側

**事実**(`crates/qrp-cli/src/accounts.rs`、`crates/qrp-cli/src/fx_live.rs`、`crates/qrp-cli/src/fx_orders.rs`)。

- **口座**: QuantsDig の口座は、プロバイダーの実口座1つを1つの通貨で結び付け、割り当てた予算を持つ。実口座の値は見せるだけで保存しない(`crates/qrp-cli/src/accounts.rs`)。
- **為替の受信**: 購読を許す宣言のプロバイダーからレートを受け、足を作る(`crates/qrp-cli/src/fx_live.rs`、[fx-live.md](fx-live.md))。規約の条件を人が確かめたプロバイダーだけを聞く。
- **注文**: 人が画面で押した注文と、印を付けた結び付けの合図からの注文(`crates/qrp-cli/src/fx_orders.rs`、`crates/qrp-cli/src/fx_auto.rs`)。誰が押せるかは [surfaces.md](surfaces.md) 10.2。
- 規則の集まり(手数料、拘束)はプロバイダーに属さず、本体のデータとして持つ。接続の無いバックテストが同じ規則を使うため。

## 9.6 見本と適合検査

**事実**(`examples/provider-mock/README.md`、`examples/provider-template/README.md`)。

- `examples/provider-mock/` は、決まった答えを返す模擬のプロバイダーと、言語に依らない適合検査の実行器。規格の版ごとに同じ一式の検査を持ち、自作のプロバイダーが通るかを自分で確かめられる。
- `examples/provider-template/` は、読むだけのプロバイダーのひな形。
- **口座のキーで入口を確かめる形**(`examples/provider-gmo-fx/` の口座の部分。2026-12-28 から、gmo-coin は使わず、gmo-fx も公開の木の版は使わない): 口座の部分が入った版(Cargo の機能 `account`)だけが、`hello` の `secrets` で受けた `api_key`・`api_secret` を、GMO の私的 API の資産の照会で確かめてから口座・注文に使う(`verify_key`。確かめるのは最初の口座・注文の呼びのとき。0.7.1 から、相場には使わず、`hello` でも呼ばない)。通れば24時間(`VERIFIED_FOR_MS`)は確かめ直さない。キーが無ければ、口座・注文の機能は宣言に出ず、呼ばれても `AUTH_REQUIRED`(相場は通る。宣言の2つのキーは `optional`)。届かない・混んでいる・メンテナンス中(ERR-5201・5202・5003)はキーの誤りではないので、60秒(`RETRY_AFTER_MS`)あけて確かめ直す。公開の木の gmo-fx と gmo-coin 0.4.0 以降はキーを使わず、公開 API(`/public`)だけで値を取る。口座の部分は公開の木に置かない(`scripts/gmo-public-check.mjs` が、公開の部分に私的 API の印が無いことを確かめる)。為替のキーと暗号資産のキーは別。
- 会社ごとの見本は `examples/` の下にあり、配布物に入れる物と入れない物がある(利用者が自分で入れる SDK に頼る物は入れない)。合成の値を流す見本は、撮影用の data root でだけつながる。
- 配布物は、規格・手引き・ひな形・模擬と検査の写しを `provider-kit/` に持つ(`scripts/provider-kit.mjs`)。

## 9.7 ぶつかりうる所と、未確認

- **承認が外れる**: 宣言ファイルを書き換えると指紋が変わり、起動しなくなる。同梱の版上げでは、版の番号のほかを一緒に変えない決まり(provider.md 10)。
- **常駐のプロバイダーの入れ替え**: Service の入れ替えとは別の作業で、相手のゲートウェイのログインに触れることがある。本番では人の許可を取ってから行う。
- **未確認**: この章では、会社ごとの見本の中の作り(再認証、ゲートウェイの再起動の扱い)を書いていない。会社ごとの違いは各見本の README にある。

## 9.8 出どころ

`crates/qrp-provider/src/lib.rs`、`crates/qrp-provider/src/protocol.rs`、`crates/qrp-provider/src/manifest.rs`、`crates/qrp-provider/src/session.rs`、`crates/qrp-provider/src/manager.rs`、`crates/qrp-provider/src/history.rs`、`crates/qrp-provider/src/data.rs`、`crates/qrp-cli/src/provider_data.rs`、`crates/qrp-cli/src/provider_hub.rs`、`crates/qrp-cli/src/provider_install.rs`、`crates/qrp-cli/src/provider_history.rs`、`crates/qrp-cli/src/provider_cli.rs`、`crates/qrp-cli/src/accounts.rs`、`crates/qrp-cli/src/fx_live.rs`、`crates/qrp-cli/src/fx_orders.rs`、`crates/qrp-cli/src/fx_auto.rs`。
