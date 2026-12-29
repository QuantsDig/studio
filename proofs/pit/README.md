# 式が先読みしないことの証明（Lean 4）

QRPの式（DSL）が、ある足（日）の値を、その足より後の入力から作らないこと（PIT、point in time）を、Lean 4 で証明しています。位置づけと言えること・言えないことは [docs/spec/verification.md](../../docs/spec/verification.md) の 1.2 を見てください。

## 何が証明されているか

| 定理 | 場所 | 中身 |
|---|---|---|
| `Qrp.Expr.pit` | `QrpPit/Expr.lean` | 先を読む形（`lead`）を含まない式は、入力が足 t まで同じなら、足 t の値が同じ |
| `Qrp.Expr.pit_upTo` | 同上 | 同じことを足 t までのすべての足について（後ろを切り落としても置き換えても変わらない） |
| `Qrp.Expr.lead_reads_a_later_bar` | 同上 | `lead` は後の足を読む（検査が要ること） |
| `Qrp.Expr.eval_lag` | 同上 | `lag` の値は n 本前の値（形の例） |
| `Qrp.pit_frames` | `QrpPit/Frames.lean` | 長い足を読む式は、終わった長い足だけが同じなら値が同じ |
| `Qrp.pit_minutes` | 同上 | 足 t の終わりより前の分足が同じなら、足 t の値が同じ |
| `Qrp.pit_minutes_engine` | `QrpPit/Ended.lean` | 上を、実装と同じ「終わった本数」の数え方で。仮定は足が時刻の順であることだけ |
| `Qrp.points_pit` | `QrpPit/Swing.lean` | 山谷の点: 「山かどうか」は後の k 本で決まる定義だが、足 t で分かっている点は足 t までの高値・安値だけで決まる |
| `Qrp.bar_add_le_of_mem_points` | 同上 | 点は、その足の k 本あとより前には現れない |
| `Qrp.pointsOfPast_eq` | 同上 | 足 t までの値の列だけから計算した点は、定義どおりの点と同じ（山谷の関数が `past2` の形であること） |

値の型は何でもよい形で証明しているので、浮動小数点の丸めには依りません。銘柄をまたぐ関数（`rank` など）は、値を「その日の銘柄ごとの値」と読めば、同じ日の値だけの関数です。

## 実装とのつながり

- `QrpPit/Functions.lean`: 関数の中身（`lag`、窓、`start` のある関数、出来事の関数、山谷の読み出し）を模型の式として書いたもの。`cases` が、DSLの式の文と模型の式の組20個。`cases_pass` は、その全部が `Expr.pit` の検査を通ること。
- `Oracle.lean` と `oracle.tsv`: 整数の足を作り、`cases` の値を定義どおりに計算して書き出したもの。`crates/qrp-dsl/tests/proofs_oracle.rs` が、同じ足を実装に渡して同じ式を評価し、値と「分からない」の位置が全部同じであることを確かめます。`oracle.tsv` は手で直しません（`scripts/check-proofs.sh` が作り直して比べます）。

- `functions.tsv`: DSLの関数それぞれが、模型のどの形か。関数を足したら行を足します（足さないと `crates/qrp-dsl/tests/proofs_table.rs` が落ちます）。
- 実装そのものは、無作為に作った式で確かめています（`crates/qrp-dsl/tests/pit.rs`、`pit_days.rs`）。
- 足ごとに持ち越す行（`carry`、2026-12-19）は模型に入れていません。行の値は「前の足の行の値」と「その足までの値だけで決まる式」から、その足の値だけの演算で作るので、足の番号についての帰納で、その足までの値だけで決まります（行の中で過去を読む関数に持ち越す値を渡す書き方は検査で断ります）。実装は `crates/qrp-dsl/tests/carry.rs` の `a_later_bar_changes_no_earlier_cell`（後ろの足を替えても前の足の値がビットまで同じ）で確かめています。
- 実装が模型と同じであること自体は証明していません。山谷の模型は、実装（`Swings::step`）の確定の規則と交互に残す規則を写していますが、覚えておく点の数の上限（古い点を捨てる）と、まだ確定していない先端（`swing_open`）は入れていません。

## 回し方

```sh
scripts/check-proofs.sh
```

Lean 4 の版は `lean-toolchain` のとおりです。elan を入れてあれば、その版が自動で使われます。Mathlibは使っていません（ビルドは数秒）。
