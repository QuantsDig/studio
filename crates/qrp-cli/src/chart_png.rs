//! The conversation's images of a run's charts (docs/spec/qql.md §3.1): a chart of
//! `qrp_qql::charts` drawn as SVG (`qrp_qql::chart_svg`) and rasterized to PNG, kept in
//! `qql/charts/<run id>/` beside the run (removed with it).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use resvg::{tiny_skia, usvg};

/// The pixels per SVG unit: 960×540 becomes 1440×810.
const SCALE: f32 = 1.5;

/// The font files the charts use (`chart_svg`'s families): Hiragino on macOS, Yu Gothic or
/// Meiryo on Windows, IPAGothic or Noto CJK elsewhere. A Mac has some 400 system font files
/// (about 570MB); only these are read.
const FONT_FILES: [&str; 9] = [
    "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
    "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf",
    "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    r"C:\Windows\Fonts\YuGothR.ttc",
    r"C:\Windows\Fonts\YuGothB.ttc",
    r"C:\Windows\Fonts\meiryo.ttc",
];

/// The charts' fonts, loaded once per process: the files of [`FONT_FILES`] there are, else
/// (none there) the system's fonts.
fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            for file in FONT_FILES {
                let _ = db.load_font_file(file);
            }
            if db.is_empty() {
                db.load_system_fonts();
            }
            Arc::new(db)
        })
        .clone()
}

/// The PNG of an SVG document.
pub fn png(svg: &str) -> Result<Vec<u8>, String> {
    let options = usvg::Options {
        fontdb: fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
    let size = tree.size();
    let (w, h) = (
        (size.width() * SCALE).ceil() as u32,
        (size.height() * SCALE).ceil() as u32,
    );
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("an empty chart")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(SCALE, SCALE),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|e| e.to_string())
}

/// The version of the drawing: a change to `chart_svg` or to this file raises it, so that
/// images kept by an older build are drawn again.
const DRAWING: u32 = 2;

/// Where the image of the chart `id` of run `run_id` is kept: the id in hex (any table or
/// column name makes a file name) and the drawing's version.
pub fn path(data_root: &Path, run_id: &str, id: &str) -> PathBuf {
    let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
    data_root
        .join("qql")
        .join("charts")
        .join(run_id)
        .join(format!("{hex}.v{DRAWING}.png"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_kind_of_chart_draws_to_a_png() {
        let charts = [
            json!({"id": "q:q", "kind": "bars", "title": "五分位の平均", "unit": "percent",
                   "categories": ["1", "2", "3"], "series": [{"name": "q", "values": [-0.01, null, 0.02]}]}),
            json!({"id": "distribution", "kind": "dist", "title": "窓の分布", "unit": "percent",
                   "windows": [{"part": "learn", "at": "2024-01-04〜2024-01-08"}, {"part": "none", "at": "2024-01-05〜2024-01-09"}],
                   "rows": [{"label": "100万円", "p05": -0.1, "p25": 0.0, "median": 0.1, "p75": 0.2, "p95": 0.3,
                             "values": [0.1, null]}]}),
            json!({"id": "equity:0", "kind": "band", "title": "資産曲線", "unit": "percent", "sessions": 3,
                   "at": [0, 1, 2], "band": {"median": [0.0, 0.01, 0.02], "p05": [0.0, -0.01, null], "p95": [0.0, 0.02, 0.05]},
                   "curves": [[0.0, null, 0.03]]}),
        ];
        for chart in charts {
            let png = png(&qrp_qql::chart_svg::svg(&chart)).unwrap();
            assert_eq!(&png[1..4], b"PNG", "{}", chart["id"]);
            // 1440×810 in the IHDR chunk.
            assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 1440);
            assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 810);
        }
    }

    #[test]
    fn a_chart_is_kept_by_its_id() {
        assert_eq!(
            path(Path::new("/d"), "ab", "main:q"),
            Path::new("/d/qql/charts/ab/6d61696e3a71.v2.png")
        );
    }
}
