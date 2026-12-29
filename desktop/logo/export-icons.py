#!/usr/bin/env python3
"""Export the app icon files from the official logo draft A (desktop/logo/mark.svg).

    python3 -m venv /tmp/logo-venv && /tmp/logo-venv/bin/pip install resvg_py==0.6.0
    /tmp/logo-venv/bin/python desktop/logo/export-icons.py            # write the files and desktop/logo/CONVERSION.md
    /tmp/logo-venv/bin/python desktop/logo/export-icons.py --check    # write nothing; fail if a committed file differs
    /tmp/logo-venv/bin/python desktop/logo/export-icons.py --lp DIR   # also write the landing-page favicon set into DIR (outside the repo)
    /tmp/logo-venv/bin/python desktop/logo/export-icons.py --transparent DIR  # also write the icons without the plate into DIR

Only mark.svg is the source. Nothing here changes its shape or its two colors.
The app icons, the tab icon and the landing-page set sit on one light rounded plate (PLATE_FILL), because the navy mark sinks on a dark
taskbar or tab (contrast 1.1-1.3). `--transparent` writes the same files with no plate.
The vector is rendered at each size directly (no scaling down from a large PNG).
"""
import argparse
import hashlib
import platform
import struct
import sys
from importlib import metadata
from pathlib import Path

import resvg_py

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "desktop/logo/mark.svg"
# SHA-256 of the original file (209 bytes), as the logo's author handed it over. Any other bytes are not the original.
SRC_SHA256 = "79e9b7314fd8a908b391af75334b9b4140b821cdc967ad2aec8e8a61e9cfd487"
RECORD = ROOT / "desktop/logo/CONVERSION.md"

PLATE_FILL = "#f5f6f8"  # the light face of the screen (--page of the light theme)
PLATE_INSET = 0.0  # extra margin around the mark, in the 16-unit grid: none (the mark keeps its own 1-unit margin and is not scaled down)
PLATE_RADIUS = 3.2  # 20% of a side
ICON_DIR = ROOT / "desktop/src-tauri/icons"
ICO_SIZES = (16, 24, 32, 48, 64, 128, 256)  # the same seven sizes as the file this replaces


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def inner_of(svg: str) -> str:
    """The two <path> elements of mark.svg, to place them inside another 16x16 drawing."""
    start = svg.index("<path")
    return svg[start:svg.rindex("</svg>")]


def render(svg: str, px: int) -> bytes:
    return bytes(resvg_py.svg_to_bytes(svg_string=svg, width=px, height=px))


def with_plate(svg: str, fill: str = PLATE_FILL, inset: float = PLATE_INSET) -> str:
    """The same mark on a rounded square of one flat color. `inset` is the margin in the 16-unit grid."""
    scale = (16 - 2 * inset) / 16
    body = inner_of(svg) if inset == 0 else f'<g transform="translate({inset} {inset}) scale({scale})">{inner_of(svg)}</g>'
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 16 16">'
        f'<rect width="16" height="16" rx="{PLATE_RADIUS}" fill="{fill}"/>'
        f'{body}</svg>'
    )


def ico(images: dict[int, bytes]) -> bytes:
    """An ICO whose entries are PNGs (the way the file it replaces is built; Windows Vista and later read it)."""
    sizes = sorted(images)
    head = struct.pack("<HHH", 0, 1, len(sizes))
    offset = 6 + 16 * len(sizes)
    table, body = b"", b""
    for s in sizes:
        png = images[s]
        table += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(png), offset + len(body))
        body += png
    return head + table + body


def outputs(svg: str, plate: bool = True) -> dict[Path, bytes]:
    face = with_plate(svg) if plate else svg
    return {
        ICON_DIR / "32x32.png": render(face, 32),
        ICON_DIR / "128x128.png": render(face, 128),
        ICON_DIR / "icon.png": render(face, 512),
        ICON_DIR / "icon.ico": ico({s: render(face, s) for s in ICO_SIZES}),
        # The screen's header takes the mark itself (it is put on the plate by CSS only on the dark page); the tab takes the plate.
        ROOT / "frontend/public/qrp-mark.svg": svg.encode(),
        ROOT / "frontend/public/favicon.svg": face.encode(),
    }


def lp_outputs(svg: str, directory: Path) -> dict[Path, bytes]:
    face = with_plate(svg)
    return {
        directory / "favicon.svg": face.encode(),
        directory / "favicon.ico": ico({s: render(face, s) for s in (16, 32, 48)}),
        directory / "apple-touch-icon.png": render(face, 180),
    }


def record(files: dict[Path, bytes], lp_files: dict[Path, bytes] | None) -> str:
    def rel(p: Path) -> str:
        return str(p.relative_to(ROOT)) if ROOT in p.parents else p.name

    rows = "\n".join(f"| `{rel(p)}` | {len(b):,} | `{sha(b)}` |" for p, b in sorted(files.items()))
    lp_rows = ""
    if lp_files:
        lp_rows = (
            "\n\n## ランディングページ用(リポジトリの外に渡す物)\n\n"
            "アプリのアイコンと同じ、明るい面の角丸に載せた形。形と2色は変えない。\n\n"
            "| ファイル | バイト数 | SHA-256 |\n|---|---:|---|\n"
            + "\n".join(f"| `{p.name}` | {len(b):,} | `{sha(b)}` |" for p, b in sorted(lp_files.items()))
        )
    return f"""# アプリのアイコンの変換記録

この表は `desktop/logo/export-icons.py` が書く(手で直さない)。元は `desktop/logo/mark.svg` の1つだけ。

## 元のファイル

| ファイル | バイト数 | SHA-256 |
|---|---:|---|
| `desktop/logo/mark.svg` | {len(SRC.read_bytes()):,} | `{SRC_SHA256}` |

- 出所: 公式ロゴの原案 A(2026-12 に採用)。AI(Codex)が、16×16 の座標に円弧と多角形の2つのパスを Python で直接書いた物。
  画像生成モデルの出力や既存ロゴのトレースは使っていない。第三者の写真・アイコン・フォント・素材は使っていない(2026-12-27 に作者側から確認)。
- 上の SHA-256 は、作者側が渡した原本(209 バイト)のもの。ファイルは文字なし(フォント不使用)。
- 色は2つだけ: `#122B40`(紺)と `#009985`(青緑)。

## 使った道具

| 道具 | 版 |
|---|---|
| Python | {platform.python_version()} |
| resvg_py(PNG への書き出し。中身は resvg) | {metadata.version("resvg_py")} |

アイコン(`desktop/src-tauri/icons/*`・`frontend/public/favicon.svg`)は、明るい面 `{PLATE_FILL}` の角丸(余白の足し {PLATE_INSET}/16、角の丸み {PLATE_RADIUS}/16 = 一辺の20%。枠・影なし。絵は縮めず、原版の余白のまま)に載せている。
面を付けない同じ物は `--transparent DIR` で作れる。`frontend/public/qrp-mark.svg` は絵そのもの(画面のヘッダーが使う。暗い画面の面は CSS が足す)。

Pillow・ImageMagick は使っていない。ICO は同じスクリプトが PNG の入れ物として組み立てる(`ico()`)。

## 手順

```
python3 -m venv /tmp/logo-venv && /tmp/logo-venv/bin/pip install resvg_py=={metadata.version("resvg_py")}
/tmp/logo-venv/bin/python desktop/logo/export-icons.py          # 書き出し
/tmp/logo-venv/bin/python desktop/logo/export-icons.py --check  # 差があれば失敗
```

各大きさは、ベクターから直接その大きさで描く(大きい PNG を縮めない)。ICO は 16・24・32・48・64・128・256px の7つを入れる。
同じ道具・同じ版なら、同じバイト列になる。版が変わると PNG のバイト列が変わりうる(絵の見た目ではなく圧縮の違い)ので、その時はこの表を作り直す。

## 書き出した物

| ファイル | バイト数 | SHA-256 |
|---|---:|---|
{rows}{lp_rows}
"""


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="write nothing; fail when a committed file differs")
    ap.add_argument("--lp", metavar="DIR", help="also write the landing-page favicon set into DIR")
    ap.add_argument("--transparent", metavar="DIR", help="also write the icons without the plate into DIR")
    args = ap.parse_args()

    raw = SRC.read_bytes()
    if sha(raw) != SRC_SHA256:
        print(f"mark.svg is not the original (SHA-256 {sha(raw)}); refusing to export", file=sys.stderr)
        return 2
    svg = raw.decode()

    files = outputs(svg)
    lp_dir = Path(args.lp).resolve() if args.lp else Path("lp")
    lp_files = lp_outputs(svg, lp_dir)  # always built, so the record lists the set; written to disk only with --lp
    text = record(files, lp_files)

    if args.check:
        bad = [str(p.relative_to(ROOT)) for p, b in files.items() if not p.exists() or p.read_bytes() != b]
        # The record is compared only by the file table, so a new Python patch version does not fail the check.
        if bad:
            print("differs from mark.svg: " + ", ".join(bad), file=sys.stderr)
            return 1
        print("icons match mark.svg")
        return 0

    for p, b in files.items():
        p.write_bytes(b)
    if args.lp:
        for p, b in lp_files.items():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b)
    if args.transparent:
        d = Path(args.transparent).resolve()
        d.mkdir(parents=True, exist_ok=True)
        for p, b in outputs(svg, plate=False).items():
            if p.parent == ICON_DIR:
                (d / p.name).write_bytes(b)
    RECORD.write_text(text)
    print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
