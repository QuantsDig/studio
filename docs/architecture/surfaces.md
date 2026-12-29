# 10. 入口(HTTP、MCP、画面、デスクトップ)

2026-12-12。外から Service に届く道と、道ごとに「何ができて、何ができないか」をどこで決めているかを書く。振る舞いの約束は [runtime.md](../spec/runtime.md) の 1.2(HTTP API)、1.3(MCP)、1.4(画面の AI)、1.5(デスクトップ)、1.10(同意)にあり、この章はそれを実装の場所へ結び付ける。

## 10.1 入口の一覧

**事実**(`crates/qrp-cli/src/api.rs`、`crates/qrp-cli/src/lan.rs`、`crates/qrp-cli/src/remote.rs`、`crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/service.rs`)。

```mermaid
flowchart LR
  subgraph Own["この機械"]
    B["ブラウザ / デスクトップの窓"]
    M["AI クライアント"] -- "stdio" --> MCP["quantsdig mcp<br/>(別プロセス)"]
    CLI["quantsdig の操作(CLI)"]
  end
  subgraph Home["家の LAN"]
    F["家族の端末"]
  end
  subgraph Tail["tailnet"]
    O["tailnet の端末"]
    C["離れた機械の AI"]
  end
  subgraph S["Service"]
    P1["画面の port(127.0.0.1)<br/>route"]
    P2["リモートの入口の port<br/>route_remote"]
    D["dispatch(/api/ の中身)"]
  end
  B --> P1
  MCP -- "HTTP" --> P1
  CLI -- "HTTP(health など)" --> P1
  F -- "lan-access がある時だけ" --> P1
  O -- "tailscale serve(public-origin)" --> P1
  C -- "tailscale serve(remote-entry)" --> P2
  P1 --> D
  P2 --> D
```

| 入口 | 開く条件 | 届く範囲を決める所 | できない事の例 |
| --- | --- | --- | --- |
| この機械の画面 | いつも(`127.0.0.1` だけに bind) | `route`(Host と Origin が loopback) | なし(全部の API) |
| 家の LAN | home の `lan-access` に網を書いた時 | `lan::allows` に載った道だけ | 認証情報、設定、データ取得、Live 口座、通知、注文 |
| tailnet の端末 | home の `public-origin` | `route`(Host と Origin が `public-origin`) | なし(この機械の画面と同じ。誰が届くかは Tailscale の ACL) |
| 公開デモ | home の `public-demo`(ほかの入口の印と一緒には使えない) | `public_demo::allows` に載った道だけ(どの相手にも。本物のデータも口座も無い置き場) | 載っていない道の全部(口座、設定、注文、データ取得、AI、株の画面) |
| リモートの入口 | home の `remote-entry` | `remote::allows` に載った道だけ | 画面の port の API 全部(計算と Strategy の読み書きだけが載っている) |
| MCP(stdio) | AI クライアントが `quantsdig mcp` を起動 | 道具の一覧(`OPERATIONS` と `explore::TOOLS`) | 注文、キー、データ取得、同意 |
| MCP(HTTP) | リモートの入口の `POST /mcp` | `mcp::handle_remote` | 7つの操作、`evidence`、上と同じ |

**考え方**: 入口ごとに「載っている物だけ通す」表を持つ。新しい API を足しても、表に足さない限り LAN とリモートには出ない。認証(ログイン)は持たない。`public-origin` に誰が届くかは入口(Tailscale の ACL)が決め、届いた要求はこの機械の画面と同じ事ができる(2026-12-19 から。それまでは、資金に触れる物をこの機械の画面と持ち主のログインの端末に残していた)。LAN には入口の守りが無いので、資金と認証情報に触れる物は表に載せない。

## 10.2 HTTP の受け口

**事実**(`crates/qrp-cli/src/http.rs`、`crates/qrp-cli/src/api.rs`)。

- HTTP/1.1 の最小の受け口を `std::net` の上に自前で持つ。1接続1要求で、答えたら閉じる。頭と本文の大きさ、要求が届くまでの時間に上限があり、遅い相手がスレッドを持ち続けない。続けて流す答え(NDJSON)は長さを書かず、接続を閉じて終わりを知らせる。
- 画面の port の要求は `route` が受ける。順は次のとおり。
  0. home に `public-demo` があれば(`route_public_demo`)、相手の住所を見ずに `Origin` と `Host`、`public_demo::allows`、試算の本文、試算の places の順に見て `dispatch` へ渡す。以下の 1〜5 は通らない。
  1. 相手が loopback でなければ LAN の相手として `check_lan`(網と Host・Origin)。loopback なら Host と Origin が loopback か `public-origin` かを見る。別のサイトを開いたブラウザから API を動かせないようにするため。
  2. 道に危ない形(隠しファイル、Windows のドライブやストリーム)が無いかを見る。
  3. `/api/` で始まらなければ、画面の静的ファイルを返す(`static_file`)。
  4. LAN の相手は `lan::allows` に無い道を 403 `LAN_LOCAL_ONLY` で断る。
  5. `dispatch` へ渡す。loopback の相手(この機械の画面と `public-origin` 越し)は、ここから先で分けない。
- `dispatch` は、利用条件への同意の記録の有無で何も断らない(2026-12-13 に外した。同意は Windows のインストーラで取る。`GET /api/consent` の `needed` はいつも false。`crates/qrp-cli/src/consent.rs`、`docs/spec/runtime.md` 1.10)。同意を記録する `POST /api/consent` は LAN の表に載せない。
- 中継が付ける頭(`Forwarded`、`X-Forwarded-*`、`Tailscale-*`)は、画面のファイルを圧縮して返すかどうかにだけ使う。tailnet のログインの頭は読まない。
- 答えに API キーは入らない(キーを読む所は `crates/qrp-cli/src/private.rs` と `crates/qrp-cli/src/secret_file.rs`)。

## 10.3 リモートの入口

**事実**(`crates/qrp-cli/src/remote.rs`、`crates/qrp-cli/src/api.rs` の `route_remote`)。

- home の `remote-entry` があると、Service は画面とは別の loopback の port でも聞く。`tailscale serve` がそこへ中継し、tailnet の ACL がその port だけを離れた機械に開ける。画面の port には届かない。
- 要求は、書かれた origin の Host(と Origin)を名乗り、`remote::allows` に載った道だけが通る。載っているのは計算と読み(QQL の実行と結果、Strategy の一覧、決まり)と、Strategy の保存・削除。
- 行の終わりに `read-only` と書いた入口は、保存と削除を 403 `REMOTE_READ_ONLY` で断る(`remote::changes`)。
- home に `remote-token`(人が置く1行)があると、この入口のすべての呼び出しに `Authorization: Bearer` を求める(無い・違うは 401 `REMOTE_TOKEN_NEEDED`)。検査の順は Host、Origin、トークン、道。トークンは `App` が持ち(`remote::Token`)、ログにも答えにも出さない。
- origin は `https://<host>`(手前に `tailscale serve`)か、loopback の `http://127.0.0.1:<port>`(WSL・`ssh -L`・同じ機械の client)。後者はトークンが無いと Service が起動しない。待ち受けはどちらも `127.0.0.1` だけ。
- 重い計算は同時に走る数を絞る(`HEAVY_LIMIT`。数は runtime.md)。日次の計算と画面を待たせないため。
- `logs/remote.log` に、時刻・メソッド・道・状態・かかった ms を書く。
- トークンは持たない。届く相手は tailnet の ACL で絞る(ユーザーの決定)。Tailscale を使わない置き方のためのトークンは、まだ無い(設計案の段2)。

## 10.4 MCP

**事実**(`crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/explore.rs`、`crates/qrp-cli/src/mcp_skills.rs`)。

```mermaid
flowchart LR
  A["AI クライアント"] -- "stdio(1行1 JSON)" --> H["mcp::handle<br/>Profile::Stdio"]
  R["離れた AI"] -- "POST /mcp(1要求1 JSON)" --> RH["mcp::handle_remote<br/>Profile::Remote"]
  H -- "7つの操作" --> OP["CLI と同じ操作"]
  H -- "Strategy の道具" --> EX["explore::call<br/>(home から Service の port を探す)"]
  RH -- "Strategy の道具" --> EX2["explore::call_at<br/>(画面の port)"]
  EX --> API["Service の HTTP API"]
  EX2 --> API
```

- **道具は2種類**。7つの操作(`OPERATIONS`。入れる・入れ替える・戻す・起動・停止・状態・点検)は CLI と同じ操作を動かし、CLI の出力を文字で返す。Strategy の道具(`explore::TOOLS`。一覧、点検、Preview、明細、保存、削除、QQL の実行・例・図・窓・取り消し)は、動いている Service の HTTP API の客になる。
- **なぜ道具が HTTP API の客か**: Preview や QQL の実装と、同時に1つだけ動かす鍵を、画面と同じ1つにするため。MCP の側に計算は無い。
- **読むだけの形**(`quantsdig mcp --read-only`)は、入れ物・Service・保存した定義を変えない道具だけを出す。出さない道具は呼んでも動かない。入れる・入れ替えるは `--with-install` の時だけ出す(渡されたディレクトリの実行ファイルを動かすため)。
- **HTTP の MCP**(2026-12-12): リモートの入口の `POST /mcp` が、`initialize`・`tools/list`・`ping`・Skills に加えて `tools/call` を受ける。Streamable HTTP の最小の形で、1つの POST に1つの JSON-RPC、答えは `application/json`、通知には 202、セッションは持たない。出すのは Strategy の道具だけで、7つの操作と `evidence`(呼び手のディレクトリに書く物)は出さない。`read-only` の入口では、読むだけの道具だけになる。重い道具(`remote_computes`)は 10.3 の同時の数に数える。同意の前の `tools/call` は 409。
- **保存する道具**(`explore::TOOLS` の中の読むだけでない物): Strategy の保存・削除に加えて、`feature_save`(分析指標)と `part_save`(部品)がある(2026-12-23 前後)。どちらも、画面の保存の確認の代わりなので、AI が勝手に保存せず、人に承認を取って呼ぶ前提で説明が書いてある。ソースを画面の保存と同じに先にコンパイルし、通らなければ何も保存しない。名前は新規の時に空いていなければならず(別の分析指標・部品・組み込み関数と重ならない)、`feature_id`・`part_id` を渡すと次の版になる。保存した版は変えず、消さない。版を付けずに名前で呼ぶ Strategy は最新の版に従うので、保存し直すとそれらが変わる。読むだけの入口(`--read-only`、`POST /mcp` の `read-only`)には出ない。
- **MCP に無い物**: 注文、自動売買の印、ティック、キー、データ取得、プロバイダーの承認、同意。これらは道具として作らない(足さない事が決まり)。
- **Skills**: 問い合わせの書き方などの文(`docs/skills/` の `SKILL.md`)を実行ファイルに入れて、クライアントが要る時に読む(`skill://<名前>/SKILL.md`)。スクリプトは無く、何も実行しない。stdio でも HTTP でも同じ答えを返す。道具の説明に長い手引きを書かずに済ませるため。

## 10.5 画面

**事実**(`frontend/src/App.tsx`、`crates/qrp-cli/src/api.rs` の `static_file`)。

- 画面は `frontend/` の単一ページ(React、Vite でビルド)で、ビルドした物は配布物の `web/` に入り、Service が静的ファイルとして返す。画面のための別のサーバーは無い。
- ページの切り替えは道(pathname)で行い、データは全部 `/api/` から取る。画面だけが使える裏の口は無いので、画面でできる事は 10.1 の表のとおりに入口で決まる。
- **画面の AI は無い**(2026-12-19 に外した。runtime.md 1.4): Service は AI の提供元と話さない。AI は外からつなぐ(MCP、画面 port の `/mcp`、ブラウザの WebMCP)。
- ブラウザの AI(WebMCP)は、画面が「いまできる操作」として宣言した物を道具として呼べる(試算を流す、表示を変えるなど。runtime.md 1.4 の「WebMCP」)。保存、注文、自動売買の印、運用の作成と停止、削除、データ取得、キー、承認、同意は、画面の操作として宣言しない。
- 取説は `docs/handbook/` から作り、関数や決まりの表は `quantsdig handbook-data` がコードから出す(`crates/qrp-cli/src/handbook.rs`)。コードに無い名前を取説が使うと、取説のビルドの検査が見つける。

## 10.6 デスクトップ

**事実**(`desktop/src-tauri/src/main.rs`、`desktop/src-tauri/src/service.rs`)。

- デスクトップ版(Tauri)は、Service の画面を映す窓。同梱の配布物を自分の home に入れ(入れ替え)、空いている port で Service を起動し、その画面を開く。窓を閉じてもトレイに残り、Service は動き続ける(日次の取得と運用が続く)。トレイの「終了」で Service も止める。利用者ごとに1つだけ動く。
- 起動と停止は `quantsdig` の操作(入れる・起動・停止)をそのまま使う。デスクトップ版だけの計算や保存は無い。
- 同じ機械のブラウザから、同じ URL で同じ画面を開ける。

## 10.7 更新の確認

**事実**(`crates/qrp-cli/src/updates.rs`、runtime.md 1.9)。Service から外へ出る通信の1つ。配布元の小さい公開ファイルを読み、新しい版とお知らせを画面に出すだけで、何も取って来て入れない。設定でオフにでき、オフなら要求を出さない。ファイルは署名していないので、中身は文字として見せるだけにし、案内先はプロジェクトのサイトの中に限る。

## 10.7a 配る版で塞ぐ機能(`shut`)

**事実**(`crates/qrp-cli/src/shut.rs`、`docs/release/shut.json`、runtime.md 1.11)。

- 一覧は、リポジトリの1つのファイル `docs/release/shut.json`(`{"shut": [...]}`)。2026-12-25 の main では**空**で、塞いでいる機能は無い。
- 配る版(cargo の feature `handed-out`。`scripts/make-dist.sh --handed-out`、`--with-demo` はこれを含む)のときだけ効く。自分の機械で動かす版と、リポジトリのビルドは、何も塞がない(作る人には、他人に塞いだ機能も塞がらない)。
- 塞いだ機能の API は 404 `FEATURE_SHUT` を返し(`crates/qrp-cli/src/api.rs`)、その機能の市場のプロバイダーは承認できる一覧から外れ、画面には `GET /api/health` の `shut` で知らせる。取説のビルドも、塞いだ機能の章を外す。
- 配る版でも、home に `open-features`(1行に1つの機能名、`#` は注釈)があれば、その機能を開ける。所有者の機械の `fx-orders-owner` が例。

## 10.8 ぶつかりうる所と、未確認

- **入口の表の入れ忘れ**: 新しい API は `dispatch` に足すだけでは LAN・リモートに出ない(安全な側に倒れる)。逆に、表に足す時は、その道が資金・認証情報・この機械だけの操作に触れないかを見る。試験は `crates/qrp-cli/src/api.rs` と `crates/qrp-cli/tests/setup_api.rs` にある。
- **loopback の相手は全部できる**: この機械の上の中継(`tailscale serve`、ほかの reverse proxy、Tunnel)の後ろから来た要求は、Service からは loopback に見え、この機械の画面と同じ事ができる。誰でも届く所へ中継を向ける置き方(公開のデモなど)では、Service の側に断る表を別に足す必要がある。
- **未確認**: Claude Code・Codex などの実物のクライアントから HTTP の MCP へつなぐこと、中継の待ち時間の上限(長い Preview の答えが切れないか)、Linux に置く時のキーの保管。

## 10.9 出どころ

`crates/qrp-cli/src/http.rs`、`crates/qrp-cli/src/api.rs`、`crates/qrp-cli/src/lan.rs`、`crates/qrp-cli/src/remote.rs`、`crates/qrp-cli/src/public_demo.rs`、`crates/qrp-cli/src/consent.rs`、`crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/explore.rs`、`crates/qrp-cli/src/mcp_skills.rs`、`crates/qrp-cli/src/updates.rs`、`crates/qrp-cli/src/handbook.rs`、`crates/qrp-cli/src/service.rs`、`frontend/src/App.tsx`、`desktop/src-tauri/src/main.rs`、`desktop/src-tauri/src/service.rs`。
