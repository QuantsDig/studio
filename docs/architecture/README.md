# 内部アーキテクチャ(中の作りの地図)

2026-12-07。ユーザーの依頼(内部アーキテクチャ仕様もまとめておきたい。結構ボリュームが大きい)で書き始めた。

この文書群は**説明**で、規範ではない。外から見える振る舞いの約束は [docs/spec/](../spec/README.md) に、開発の決まりは `AGENTS.md` にあり、食い違えばそちらが正しい。ここには「どこに何があり、どうつながり、なぜそうしたか」を書く。

## 0. 読み手

- いまの読み手は、作っている本人と、一緒に作業する AI。
- いずれ(知人への展開、ベータテスターへの展開の後)、オープンソースにした時にフォークする開発者も読む(ユーザー 2026-12-07)。そのため、内輪の前提に頼らず、用語は初めに出る所で説明するか [用語集](../glossary.md) へ案内し、「なぜそうしたか」を書く。
- 取得元のデータの値、口座や資金の事は書かない。

## 1. 書き方の決まり

- **事実**(コード・Spec・実測)、**推測**、**未確認**を分けて書く。事実には出どころ(ファイルの道と、型・関数の名前)を付ける。行番号は書かない(すぐ古くなる)。
- 振る舞いの約束は書き写さず、Spec の節へ案内する。上限・枠・秒数などの数字は Spec にあればそちらだけに置く。
- 図は mermaid で文書の中に置く。
- 相場の値、建玉の値、実測のスプレッドは書かない。遅れの実測は ms だけ書く。
- バッククォートで書いたリポジトリの中の道(`crates/`・`docs/`・`frontend/`・`desktop/`・`scripts/`・`examples/`・`proofs/` で始まるもの)と、文書どうしのリンクの先は、実在するかを試験(`crates/qrp-cli/tests/architecture_docs.rs`)が確かめる。名前は、crate名から書いた物(`qrp_data::memory` の形)だけ確かめる。
- 手入れの流れ(変更のたび・毎回の検査・週1回の点検)は [docs/spec/README.md](../spec/README.md) の「手入れ」に書く。
- 層、プロセス、保存の場所、最短経路を変える変更は、同じ変更でこの文書群も直す(`AGENTS.md` 8節)。

## 2. 章

| 章 | ファイル | 中身 | 状態 |
| --- | --- | --- | --- |
| 0 | この文書 | 全体の地図、章の案内 | 書いた(2026-12-07) |
| 1 | [layers.md](layers.md) | crate と依存の向き、各層の責任と「知らない事」 | 書いた(2026-12-07) |
| 2 | [processes.md](processes.md) | プロセス、スレッドと枠、起動と停止 | 書いた(2026-12-09) |
| 3 | [storage.md](storage.md) | data root の木、Data Plane、別置きの系列、書き込みの約束 | 書いた(2026-12-09。派生 store の中の作りは4章で書く) |
| 4 | [evaluation.md](evaluation.md) | 式の段(解析・検査・正規形・評価)、欠損理由、未来情報を読まない仕組み、派生 store | 書いた(2026-12-09) |
| 5 | [strategy-engine.md](strategy-engine.md) | Strategy の日ごとの流れ、数量エンジン、一時領域、組と窓、Preview・Paper・運用、台帳 | 書いた(2026-12-09) |
| 6 | [qql.md](qql.md) | 入口と1回の実行、search、Strategy を読む種類、為替の試算と値を振る段、履歴と結果の持ち方 | 書いた(2026-12-12) |
| 7 | [fx-live.md](fx-live.md) | レート → 足 → 判断 → 注文の最短経路、遅れ、ぶつかりうる所 | 書いた(2026-12-01)、最新化(2026-12-09) |
| 8 | [orders.md](orders.md) | 注文が出る3つの道、口座、朝の送信、為替の手動と自動、台帳、誰が押せるか | 書いた(2026-12-12) |
| 9 | [providers.md](providers.md) | 本体の側のクライアント、届け方と承認、接続の管理、宣言から使う物を決める所 | 書いた(2026-12-12) |
| 10 | [surfaces.md](surfaces.md) | HTTP の経路と届く端末、MCP と skills、画面、デスクトップ | 書いた(2026-12-12) |
| 11 | [quality.md](quality.md) | メモリの考え方、メモリに持つ物の一覧、検査がどこで動くか、配る物の作り方 | 書いた(2026-12-12) |
| 付録 | [decisions.md](decisions.md) | 主題から、決定が書いてある Spec の節へ行く索引 | 書いた(2026-12-12) |

## 3. 全体の地図

### 3.1 動いている物

```mermaid
flowchart LR
  subgraph Machine["利用者の機械(Mac / Windows)"]
    UI["画面<br/>ブラウザ / デスクトップ(Tauri)"]
    AI["AI クライアント"]
    MCP["MCP サーバー<br/>(quantsdig mcp、別プロセス)"]
    subgraph S["Service(1プロセス、127.0.0.1)"]
      API["HTTP API と画面の配信"]
      CALC["計算の順番(部屋と枠)"]
      FX["為替の受信・足・判断・注文"]
      HUB["プロバイダーの窓口"]
      BG["取り込み(Worker)・日次の計算"]
    end
    P["プロバイダー<br/>(会社ごとに別プロセス)"]
    ROOT[("data root<br/>(home の下のファイル)")]
  end
  SRC["取得元<br/>(J-Quants・日本銀行・JPX)"]
  BRK["証券会社・取引先"]
  UI <-- HTTP --> API
  AI <-- stdio --> MCP
  MCP -- HTTP --> API
  HUB <-- "1行1JSON" --> P
  P <--> BRK
  BG --> SRC
  S <--> ROOT
```

- **事実**: Service は1プロセスで、画面の配信、HTTP API、計算、為替の受信から注文までを持つ(`crates/qrp-cli/src/service.rs` の `serve`)。CLI の `start` が配布物の同じ実行ファイルを Service として起動する(`crates/qrp-cli/src/main.rs` の先頭の説明、[runtime.md](../spec/runtime.md) 1章)。
- **事実**: MCP サーバーは別プロセスで、Service の HTTP API を呼ぶ入口(`crates/qrp-cli/src/mcp.rs`、`crates/qrp-cli/src/explore.rs`)。
- **事実**: プロバイダーは会社ごとの別プロセスで、Service とは1行1JSON でやり取りする([provider.md](../spec/provider.md) 2章、クライアントは `crates/qrp-provider`、束ねるのは `crates/qrp-cli/src/provider_hub.rs`)。リポジトリの中の実装は `examples/provider-gmo-fx`・`examples/provider-gmo-coin`・`examples/provider-ibkr`・`examples/provider-synth-fx`、見本は `examples/provider-mock`・`examples/provider-template`。
- **事実**: 保存はすべて home の下のファイルで、データベースのサーバーは無い(Data Plane は `crates/qrp-data`、[data.md](../spec/data.md))。
- スレッドと枠、為替の最短経路は [fx-live.md](fx-live.md)。

### 3.2 データの流れ(日本株、日足)

```mermaid
flowchart LR
  A["取得<br/>(Worker)"] --> B["Data Plane<br/>正規化した表を view として公開"]
  B --> C["派生 store<br/>前もって作る状態"]
  B --> D["母集団判定"]
  D --> E["式の評価<br/>(分析指標・役割)"]
  C --> E
  E --> F["Strategy の日ごとの判断"]
  F --> G["数量エンジン<br/>注文・約定・現金・保有"]
  G --> H["Preview / Paper / 運用の記録"]
  E --> Q["QQL(検索・集計)"]
  Q --> R["画面・MCP・CLI"]
  H --> R
```

- **事実**: 流れは「日次取得 → Data Plane → 母集団判定 → Feature 評価 → Strategy Preview → Paper Trading」([docs/spec/README.md](../spec/README.md) 対象範囲)。
- **事実**: Preview・Paper・運用は同じ数量エンジンを通り、違いは開始日と実発注の有無([docs/spec/README.md](../spec/README.md) 対象外の節、[quantity-engine.md](../spec/quantity-engine.md))。
- **事実**: 画面・AI・CLI がデータを問い合わせる道は QQL の1つ(`crates/qrp-qql/src/lib.rs` の先頭の説明、[qql.md](../spec/qql.md))。

### 3.3 データの流れ(為替、リアルタイム)

```mermaid
flowchart LR
  T["レート<br/>(プロバイダーの通知 market.quote)"] --> L["1分足を作る"]
  L --> W["足が確定 → 判断"]
  W --> O["自動売買の係 → 注文"]
  W --> C["合図の記録"]
  O --> LG["注文の台帳"]
  L --> SCR["画面への押し出し(SSE)"]
  HIST["公式の1分足の取り込み"] --> FB["為替の足の保存"]
  FB --> W
  FB --> TR["試算・最適化(QQL)"]
```

- **事実**: レートから足を作るのは `crates/qrp-cli/src/fx_live.rs`、確定した足での判断は `crates/qrp-cli/src/fx_watch.rs`、注文は `crates/qrp-cli/src/fx_orders.rs`(手動)と `crates/qrp-cli/src/fx_auto.rs`(自動)。試算と最適化は `crates/qrp-qql/src/fx_trial.rs` とその仲間。
- 遅れの内訳、順番待ち、記録の書き込みは [fx-live.md](fx-live.md)。運用の約束は [live.md](../spec/live.md)、[qql.md](../spec/qql.md) 2.9。

## 4. リポジトリの木

| 場所 | 中身 |
| --- | --- |
| `crates/` | Rust の9つの crate([layers.md](layers.md)) |
| `frontend/` | 画面(TypeScript / React)。build したものを Service が同じ port で配る([docs/spec/README.md](../spec/README.md) 画面の実装) |
| `desktop/` | デスクトップの入れ物(Tauri)。`desktop/src-tauri` が Service を起動して画面を開く |
| `examples/` | プロバイダーの実装と見本 |
| `docs/spec/` | 現行仕様の正本 |
| `docs/handbook/` | 取説 |
| `docs/skills/` | MCP で配る skills の本文 |
| `docs/release/` | リリースの手順とノート |
| `proofs/pit` | 関数が未来を読まない事の証明の表 |
| `scripts/` | 検査(`scripts/check.sh`)と配布物づくり |
| `samples/` | Strategy の見本 |
