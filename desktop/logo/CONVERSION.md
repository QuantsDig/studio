# アプリのアイコンの変換記録

この表は `desktop/logo/export-icons.py` が書く(手で直さない)。元は `desktop/logo/mark.svg` の1つだけ。

## 元のファイル

| ファイル | バイト数 | SHA-256 |
|---|---:|---|
| `desktop/logo/mark.svg` | 209 | `79e9b7314fd8a908b391af75334b9b4140b821cdc967ad2aec8e8a61e9cfd487` |

- 出所: 公式ロゴの原案 A(2026-12 に採用)。AI(Codex)が、16×16 の座標に円弧と多角形の2つのパスを Python で直接書いた物。
  画像生成モデルの出力や既存ロゴのトレースは使っていない。第三者の写真・アイコン・フォント・素材は使っていない(2026-12-27 に作者側から確認)。
- 上の SHA-256 は、作者側が渡した原本(209 バイト)のもの。ファイルは文字なし(フォント不使用)。
- 色は2つだけ: `#122B40`(紺)と `#009985`(青緑)。

## 使った道具

| 道具 | 版 |
|---|---|
| Python | 3.13.18 |
| resvg_py(PNG への書き出し。中身は resvg) | 0.6.0 |

アイコン(`desktop/src-tauri/icons/*`・`frontend/public/favicon.svg`)は、明るい面 `#f5f6f8` の角丸(余白の足し 0.0/16、角の丸み 3.2/16 = 一辺の20%。枠・影なし。絵は縮めず、原版の余白のまま)に載せている。
面を付けない同じ物は `--transparent DIR` で作れる。`frontend/public/qrp-mark.svg` は絵そのもの(画面のヘッダーが使う。暗い画面の面は CSS が足す)。

Pillow・ImageMagick は使っていない。ICO は同じスクリプトが PNG の入れ物として組み立てる(`ico()`)。

## 手順

```
python3 -m venv /tmp/logo-venv && /tmp/logo-venv/bin/pip install resvg_py==0.6.0
/tmp/logo-venv/bin/python desktop/logo/export-icons.py          # 書き出し
/tmp/logo-venv/bin/python desktop/logo/export-icons.py --check  # 差があれば失敗
```

各大きさは、ベクターから直接その大きさで描く(大きい PNG を縮めない)。ICO は 16・24・32・48・64・128・256px の7つを入れる。
同じ道具・同じ版なら、同じバイト列になる。版が変わると PNG のバイト列が変わりうる(絵の見た目ではなく圧縮の違い)ので、その時はこの表を作り直す。

## 書き出した物

| ファイル | バイト数 | SHA-256 |
|---|---:|---|
| `desktop/src-tauri/icons/128x128.png` | 3,077 | `00fefebbef30d1376d3352655383a271d46831eaf2d2f26c628d018afc544bf5` |
| `desktop/src-tauri/icons/32x32.png` | 845 | `cd27a650f1b99057edc0b554e949a9d22fa5704b937edeae0c0d40bed290c45e` |
| `desktop/src-tauri/icons/icon.ico` | 14,136 | `753c5a3b0e149b1200c8696b51a983f81028037e73e21d1b9980f53481ead6fe` |
| `desktop/src-tauri/icons/icon.png` | 12,501 | `58938168bb5df368ccd7730d228945588b3c4fd45e62f331285df526b9eb12e9` |
| `frontend/public/favicon.svg` | 263 | `50ee3548a137d3efcd0e58e0835b4894a47348bd1446501291b2cea7d0a1fb68` |
| `frontend/public/qrp-mark.svg` | 209 | `79e9b7314fd8a908b391af75334b9b4140b821cdc967ad2aec8e8a61e9cfd487` |

## ランディングページ用(リポジトリの外に渡す物)

アプリのアイコンと同じ、明るい面の角丸に載せた形。形と2色は変えない。

| ファイル | バイト数 | SHA-256 |
|---|---:|---|
| `apple-touch-icon.png` | 4,253 | `ce57a2a8315a648faf3e1e72d0d69590963d028ecacde7da3dfa814787956278` |
| `favicon.ico` | 2,610 | `e4454f44808aa71f4bab96a6bb8cf3b424fa62fbaf4c04bb4b66128bebe8d0e6` |
| `favicon.svg` | 263 | `50ee3548a137d3efcd0e58e0835b4894a47348bd1446501291b2cea7d0a1fb68` |
