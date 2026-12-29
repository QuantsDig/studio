//! `fx_shapes` (docs/spec/qql.md §2.12): the swing points of a currency pair's bars and the
//! shapes they may be growing into, as of the last bar of the period. Nothing after that bar
//! is read: the points are those confirmed by it ([`qrp_dsl::Swings`]), and the open point is
//! the extreme since the newest of them.
//!
//! A shape is a row of points, written in the unit of its first leg (the first point is 0,
//! the second 1; a shape that starts downward is the same row measured downward). Each later
//! point has a range; a point inside it scores 1, and one outside reaches 0 at half the range's
//! width outside ([`MIN_SLACK`] at least). The newest `j` points (3 or more) are set against the first `j` points of
//! every shape, and each fit that is not 0 is a candidate, with the range the next point
//! would have to fall in. No candidate is chosen and none is labelled.

use qrp_data::{FxBar, FxBars, FxFrame, View};
use qrp_dsl::{SwingPoint, Swings};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx::{Span, held, invalid, jst_text, only_keys, span};
use crate::fx_search::HELD_BYTES;

/// The largest `k`.
pub const MAX_K: u64 = 500;
/// The most points of the period a result carries (the newest).
pub const MAX_POINTS: usize = 2000;
/// The least distance outside its range at which a point's score reaches 0, in first legs:
/// the distance is half the width of the range, and this where the range is narrower.
pub const MIN_SLACK: f64 = 0.1;

/// The range of a point, from the heights of the points before it.
type Range = fn(&[f64]) -> (f64, f64);

/// A shape: its name when the first leg is upward and when it is downward, and the ranges of
/// its third and later points.
pub struct Shape {
    pub up: &'static str,
    pub down: &'static str,
    ranges: &'static [Range],
}

/// The shapes (the table of the swing-shape patterns
/// §3; the numbers are a first proposal). `h` holds A, B, C, … in order: `h[0]` is 0 and
/// `h[1]` is 1.
pub const SHAPES: &[Shape] = &[
    Shape {
        up: "double_top",
        down: "double_bottom",
        ranges: &[|_| (0.3, 0.7), |_| (0.9, 1.1)],
    },
    Shape {
        up: "triple_top",
        down: "triple_bottom",
        ranges: &[
            |_| (0.3, 0.7),
            |_| (0.9, 1.1),
            |h| (h[2] - 0.15, h[2] + 0.15),
            |_| (0.9, 1.1),
        ],
    },
    Shape {
        up: "head_and_shoulders",
        down: "inverse_head_and_shoulders",
        ranges: &[
            |_| (0.3, 0.7),
            |_| (1.15, 1.8),
            |h| (h[2] - 0.2, h[2] + 0.2),
            |h| (0.8, f64::min(1.2, h[3] - 0.1)),
        ],
    },
    Shape {
        up: "stairs_up",
        down: "stairs_down",
        ranges: &[
            |_| (0.3, 0.8),
            |_| (1.15, 2.0),
            |h| (h[2] + 0.15, h[3] - 0.2),
            |h| (h[3] + 0.15, h[3] + 1.0),
        ],
    },
    Shape {
        up: "channel_up",
        down: "channel_down",
        ranges: &[
            |_| (0.3, 0.8),
            |_| (1.15, 2.0),
            |h| (h[2] + (h[3] - h[1]) - 0.2, h[2] + (h[3] - h[1]) + 0.2),
            |h| (h[3] + (h[3] - h[1]) - 0.2, h[3] + (h[3] - h[1]) + 0.2),
        ],
    },
    Shape {
        up: "ascending_triangle",
        down: "descending_triangle",
        ranges: &[
            |_| (0.2, 0.6),
            |_| (0.9, 1.1),
            |h| (h[2] + 0.1, 0.85),
            |_| (0.9, 1.1),
        ],
    },
    Shape {
        up: "symmetric_triangle_up",
        down: "symmetric_triangle_down",
        ranges: &[
            |_| (0.15, 0.4),
            |_| (0.6, 0.85),
            |h| (h[2] + 0.05, h[3] - 0.1),
            |h| (h[4] + 0.05, h[3] - 0.05),
        ],
    },
    Shape {
        up: "wedge_up",
        down: "wedge_down",
        ranges: &[
            |_| (0.3, 0.7),
            |_| (1.05, 1.5),
            |h| (h[2] + (h[3] - h[1]) + 0.05, h[3] - 0.1),
            |h| (h[3] + 0.02, h[3] + (h[3] - h[1])),
        ],
    },
    Shape {
        up: "box_up",
        down: "box_down",
        ranges: &[
            |_| (-0.15, 0.15),
            |_| (0.85, 1.15),
            |_| (-0.15, 0.15),
            |_| (0.85, 1.15),
        ],
    },
    Shape {
        up: "broadening_up",
        down: "broadening_down",
        ranges: &[
            |_| (-0.6, -0.05),
            |_| (1.05, 1.6),
            |h| (h[2] - 0.6, h[2] - 0.05),
            |h| (h[3] + 0.05, h[3] + 0.6),
        ],
    },
];

impl Shape {
    /// The points of the whole shape.
    pub fn points(&self) -> usize {
        self.ranges.len() + 2
    }
}

/// The distance of a height outside a range and its score: 1 inside, falling to 0 at half
/// the range's width outside ([`MIN_SLACK`] at least). A range that the points before left
/// empty scores 0.
fn score(height: f64, (low, high): (f64, f64)) -> (f64, f64) {
    if low > high {
        return (f64::NAN, 0.0);
    }
    let outside = (low - height).max(height - high).max(0.0);
    let slack = ((high - low) / 2.0).max(MIN_SLACK);
    (outside, (1.0 - outside / slack).max(0.0))
}

/// A fit of the newest points to the first points of a shape.
#[derive(Clone, PartialEq, Debug)]
pub struct Candidate {
    pub shape: &'static str,
    /// The points set against the shape, and the points of the whole shape.
    pub used: usize,
    pub total: usize,
    /// The last point used is the open point (not confirmed).
    pub provisional: bool,
    /// The scores of the third and later points used.
    pub scores: Vec<f64>,
    /// How far outside its range each of those points is, in first legs (0 inside).
    pub distances: Vec<f64>,
    /// The prices of the first two points: the first leg, the unit of the shape.
    pub a: f64,
    pub b: f64,
    /// The prices the next point would have to fall between, when the shape has one more.
    pub next: Option<(f64, f64)>,
    /// The next point is a peak.
    pub next_peak: bool,
    /// The lines that complete the shape or end the candidate, as of the last bar.
    pub lines: Vec<Line>,
}

/// A line of a candidate: the close going beyond it completes the shape, or ends the
/// candidate.
#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    /// Completes the shape (otherwise: ends the candidate).
    pub complete: bool,
    /// The close goes below it (otherwise above).
    pub below: bool,
    /// Its price at the last bar.
    pub price: f64,
    /// The two points (bar and price) a sloped line runs through; a level has none.
    pub through: Option<[(usize, f64); 2]>,
    /// The last close is beyond it.
    pub crossed: bool,
}

/// A line in the unit of the first leg: a level, or the line through two points of the
/// shape moved by an offset.
#[derive(Clone, Copy)]
enum Rule {
    Level(f64),
    Through(usize, usize, f64),
}

/// The lines of shape `index` of [`SHAPES`] from the heights of the points there are
/// (`shape_patterns.md` §4; upward first leg): whether it completes, whether the close goes
/// below, and the line. A line whose points are not there yet is left out; the ends that are
/// not a line (a triangle run past its apex, a broadening's point inside) are not given.
fn rules(index: usize, h: &[f64]) -> Vec<(bool, bool, Rule)> {
    use Rule::{Level, Through};
    let m = h.len();
    let peaks = || {
        h.iter()
            .skip(1)
            .step_by(2)
            .copied()
            .fold(f64::MIN, f64::max)
    };
    let valleys = || {
        h.iter()
            .skip(2)
            .step_by(2)
            .copied()
            .fold(f64::MAX, f64::min)
    };
    let mut lines = Vec::new();
    match index {
        // Double and triple top: the neckline, and above the tops.
        0 | 1 => {
            lines.push((true, true, Level(valleys())));
            lines.push((false, false, Level(peaks() + 0.1)));
        }
        // Head and shoulders: the line of the two valleys, and above the head.
        2 => {
            if m > 4 {
                lines.push((true, true, Through(2, 4, 0.0)));
            }
            if m > 3 {
                lines.push((false, false, Level(h[3])));
            }
        }
        // Stairs: below the newest valley.
        3 => lines.push((false, true, Level(h[(m - 1) / 2 * 2]))),
        // Channel: outside either of its lines.
        4 => {
            if m > 4 {
                lines.push((false, true, Through(2, 4, -0.1)));
            }
            if m > 3 {
                lines.push((false, false, Through(1, 3, 0.1)));
            }
        }
        // Ascending triangle: above the flat top; below the rising valleys.
        5 => {
            lines.push((true, false, Level(peaks() + 0.05)));
            lines.push((
                false,
                true,
                if m > 4 {
                    Through(2, 4, 0.0)
                } else {
                    Level(h[2])
                },
            ));
        }
        // Symmetric triangle: out of either line.
        6 => {
            if m > 3 {
                lines.push((true, false, Through(1, 3, 0.0)));
            }
            if m > 4 {
                lines.push((true, true, Through(2, 4, 0.0)));
            }
        }
        // Wedge: below the valleys' line; above the peaks' line.
        7 => {
            if m > 4 {
                lines.push((true, true, Through(2, 4, 0.0)));
            }
            if m > 3 {
                lines.push((false, false, Through(1, 3, 0.1)));
            }
        }
        // Box: out of either side.
        8 => {
            lines.push((true, false, Level(peaks() + 0.05)));
            lines.push((true, true, Level(valleys() - 0.05)));
        }
        _ => {}
    }
    lines
}

impl Candidate {
    pub fn min(&self) -> f64 {
        self.scores.iter().copied().fold(1.0, f64::min)
    }

    /// How much there is to go by: the points set against a range, times the least score (a
    /// fit of three points has one such point, whatever it scores).
    pub fn evidence(&self) -> f64 {
        (self.used - 2) as f64 * self.min()
    }

    /// Where the candidate stands: `failed` once the close is beyond a line that ends it,
    /// or beyond a line that completes it while points are still to come (the shape did not
    /// form); `forming` while points are to come otherwise. With every point there: `ready`
    /// before the close is beyond a line that completes it, then `completed`, or
    /// `crossed_provisional` while the last point is the open one.
    pub fn stage(&self) -> &'static str {
        let crossed = |complete| {
            self.lines
                .iter()
                .any(|l: &Line| l.complete == complete && l.crossed)
        };
        if crossed(false) || (self.used < self.total && crossed(true)) {
            "failed"
        } else if self.used < self.total {
            "forming"
        } else if !crossed(true) {
            "ready"
        } else if self.provisional {
            "crossed_provisional"
        } else {
            "completed"
        }
    }

    pub fn mean(&self) -> f64 {
        self.scores.iter().sum::<f64>() / self.scores.len() as f64
    }
}

/// The candidates of `points` (confirmed, the newest last) and the open point after them:
/// every shape and every count of points whose fit is above 0, the more evidence first
/// ([`Candidate::evidence`]), and of equal evidence the fits with every point of their shape.
///
/// `at` is the last bar and `close` its close: a sloped line is read there, and a line is
/// crossed when the close is beyond it.
pub fn candidates(
    points: &[SwingPoint],
    open: Option<(f64, usize)>,
    at: usize,
    close: f64,
) -> Vec<Candidate> {
    let mut found = Vec::new();
    for (index, shape) in SHAPES.iter().enumerate() {
        for used in 3..=shape.points() {
            for provisional in [false, true] {
                let confirmed = used - usize::from(provisional);
                let Some(first) = points.len().checked_sub(confirmed) else {
                    continue;
                };
                let mut prices: Vec<f64> = points[first..].iter().map(|p| p.price).collect();
                let mut bars: Vec<usize> = points[first..].iter().map(|p| p.bar).collect();
                if provisional {
                    let Some((open, bar)) = open else { continue };
                    prices.push(open);
                    bars.push(bar);
                }
                let (a, leg) = (prices[0], prices[1] - prices[0]);
                if leg == 0.0 {
                    continue;
                }
                let heights: Vec<f64> = prices.iter().map(|p| (p - a) / leg).collect();
                let (distances, scores): (Vec<f64>, Vec<f64>) = (2..used)
                    .map(|i| score(heights[i], shape.ranges[i - 2](&heights[..i])))
                    .unzip();
                if scores.iter().any(|s| *s <= 0.0) {
                    continue;
                }
                let next = shape
                    .ranges
                    .get(used - 2)
                    .map(|range| range(&heights))
                    .filter(|(low, high)| low <= high)
                    .map(|(low, high)| {
                        let (x, y) = (a + low * leg, a + high * leg);
                        (x.min(y), x.max(y))
                    });
                // The points alternate: the side of a point follows from the first one's.
                let first_peak = points[first].peak;
                let lines = rules(index, &heights)
                    .into_iter()
                    .map(|(complete, below, rule)| {
                        let (height, through) = match rule {
                            Rule::Level(height) => (height, None),
                            Rule::Through(i, j, offset) => {
                                let slope = (heights[j] - heights[i]) / (bars[j] - bars[i]) as f64;
                                (
                                    heights[i] + slope * (at - bars[i]) as f64 + offset,
                                    Some(
                                        [i, j].map(|p| (bars[p], a + (heights[p] + offset) * leg)),
                                    ),
                                )
                            }
                        };
                        let price = a + height * leg;
                        // A shape that starts downward is measured downward.
                        let below = below == (leg > 0.0);
                        Line {
                            complete,
                            below,
                            price,
                            through,
                            crossed: if below { close < price } else { close > price },
                        }
                    })
                    .collect();
                found.push(Candidate {
                    shape: if first_peak { shape.down } else { shape.up },
                    used,
                    total: shape.points(),
                    provisional,
                    scores,
                    distances,
                    a,
                    b: prices[1],
                    next,
                    next_peak: first_peak == (used % 2 == 0),
                    lines,
                });
            }
        }
    }
    found.sort_by(|x, y| {
        y.evidence()
            .total_cmp(&x.evidence())
            // Of equal evidence, a fit with every point of its shape before one that waits
            // for points (a double top's four points before four of a shape of six).
            .then((y.used == y.total).cmp(&(x.used == x.total)))
            .then(y.min().total_cmp(&x.min()))
            .then(y.mean().total_cmp(&x.mean()))
            .then(x.shape.cmp(y.shape))
            .then(x.provisional.cmp(&y.provisional))
    });
    found
}

/// A checked `fx_shapes` query.
pub struct FxShapes {
    pub id: String,
    pub canonical: Value,
    span: Span,
    k: usize,
    min_score: f64,
    min_points: usize,
    include_failed: bool,
    /// The wider `k` the stretches are cut of, and what counts as the same height.
    wide: Option<(usize, f64)>,
}

/// Checks an `fx_shapes` query and gives its canonical form and id.
pub fn compile(query: &Value) -> Result<FxShapes, QqlError> {
    let Value::Object(object) = query else {
        return Err(invalid("query はオブジェクトです"));
    };
    only_keys(
        object,
        &[
            "kind",
            "asset",
            "frame",
            "from",
            "to",
            "day_start",
            "spread_pips",
            "spread_bps",
            "k",
            "min_score",
            "min_points",
            "include_failed",
            "k_wide",
            "same_within",
        ],
        "fx_shapes",
    )?;
    let span = span(object)?;
    match span.source {
        // A crypto asset's middle is its trade price: the spread assumed is the same on both
        // sides of it.
        crate::fx::Source::Gmo | crate::fx::Source::Crypto { .. } => {}
        crate::fx::Source::Ecb { .. } => {
            return Err(invalid(
                "fx_shapes は ECB の参照レートの日足（ecb.fx）を読みません（高値・安値が無いため。gmo.fx の asset を使います）",
            ));
        }
    }
    let k = match object.get("k").and_then(Value::as_u64) {
        Some(k) if (1..=MAX_K).contains(&k) => k as usize,
        _ => {
            return Err(invalid(format!(
                "k が要ります（1〜{MAX_K} の整数。山・谷は、前後 k 本でいちばん高い・安い足で、k 本あとに確定します）"
            )));
        }
    };
    let min_score = match object.get("min_score") {
        None | Some(Value::Null) => 0.0,
        Some(value) => match value.as_f64() {
            Some(v) if (0.0..=1.0).contains(&v) => v,
            _ => {
                return Err(invalid(
                    "min_score は 0〜1 の数です（候補の score_min がこれ以上のものだけ返します。既定 0）",
                ));
            }
        },
    };
    let min_points = match object.get("min_points") {
        None | Some(Value::Null) => 3,
        Some(value) => match value.as_u64() {
            Some(v) if (3..=6).contains(&v) => v as usize,
            _ => {
                return Err(invalid(
                    "min_points は 3〜6 の整数です（当てはめた点がこれ以上の候補だけ返します。既定 3）",
                ));
            }
        },
    };
    let include_failed = match object.get("include_failed") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        _ => {
            return Err(invalid(
                "include_failed は true か false です（true: 崩れる線を終値が越えた候補も返します）",
            ));
        }
    };
    let k_wide = match object.get("k_wide") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(v) if (k as u64..=MAX_K).contains(&v) => Some(v as usize),
            _ => {
                return Err(invalid(format!(
                    "k_wide は k 以上 {MAX_K} 以下の整数です（この幅の山・谷で値動きを区間に切り、segments を返します。書かなければ区間は返しません）"
                )));
            }
        },
    };
    let same_within = match object.get("same_within") {
        None | Some(Value::Null) => SAME_WITHIN,
        Some(value) => match value.as_f64() {
            Some(v) if (0.0..=1.0).contains(&v) && k_wide.is_some() => v,
            _ => {
                return Err(invalid(format!(
                    "same_within は 0〜1 の数で、k_wide と一緒に書きます（前の同じ側の点との差が、手前の脚の長さのこの割合以内なら同じ高さと数えます。既定 {SAME_WITHIN}）"
                )));
            }
        },
    };
    let mut canonical = json!({
        "kind": "fx_shapes",
        "asset": span.asset(),
        "frame": span.frame.name(),
        "from": jst_text(span.from),
        "to": jst_text(span.to),
        "day_start": span.day_start_text(),
        "k": k,
        "min_score": min_score,
        "min_points": min_points,
    });
    // The spread assumed of a crypto asset (nothing for a currency pair: its id stays).
    span.canonical_into(&mut canonical);
    // Written only when asked for (the id of a query without it stays what it was).
    if include_failed {
        canonical["include_failed"] = json!(true);
    }
    if let Some(k_wide) = k_wide {
        canonical["k_wide"] = json!(k_wide);
        canonical["same_within"] = json!(same_within);
    }
    Ok(FxShapes {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        span,
        k,
        min_score,
        min_points,
        include_failed,
        wide: k_wide.map(|k| (k, same_within)),
    })
}

/// What counts as the same height when nothing is said: a tenth of the leg before, the
/// narrowest half-width of a shape's range (`SHAPES`).
const SAME_WITHIN: f64 = 0.1;

/// The most stretches given (the newest).
const MAX_SEGMENTS: usize = 200;

/// The stretches of the bars by the swing points of `k`, the newest [`MAX_SEGMENTS`] of
/// those that reach into the period: what `wide` of the result holds.
fn wide_segments(
    open_times: &[i64],
    high: &[f64],
    low: &[f64],
    (k, same_within): (usize, f64),
    from: i64,
    last_close: f64,
    pip: f64,
) -> Value {
    use crate::fx_segments::{Run, counts, segments};
    let n = open_times.len();
    let mut swings = Swings::new(k, usize::MAX);
    for t in 0..n {
        swings.step(high, low, t);
    }
    let points = swings.points();
    let found = segments(points, same_within);
    // Those that end in the period or after its beginning, the newest [`MAX_SEGMENTS`] of
    // them: only these are written out (a long period of 1-minute bars has tens of thousands
    // of stretches, and a row of each held at once was most of what the answer used).
    let inside: Vec<&crate::fx_segments::Segment> = found
        .iter()
        .filter(|segment| segment.open || open_times[points[segment.last].bar] >= from)
        .collect();
    let skip = inside.len().saturating_sub(MAX_SEGMENTS);
    let rows: Vec<Value> = inside[skip..]
        .iter()
        .map(|segment| {
            let (first, last) = (&points[segment.first], &points[segment.last]);
            // An open stretch runs to the last bar.
            let (end_bar, end_price) = if segment.open {
                (n - 1, last_close)
            } else {
                (last.bar, last.price)
            };
            let mut path: f64 = points[segment.first..=segment.last]
                .windows(2)
                .map(|leg| (leg[1].price - leg[0].price).abs())
                .sum();
            if segment.open {
                path += (last_close - last.price).abs();
            }
            let net = end_price - first.price;
            let top = high[first.bar..=end_bar]
                .iter()
                .fold(f64::NEG_INFINITY, |a, b| a.max(*b));
            let bottom = low[first.bar..=end_bar]
                .iter()
                .fold(f64::INFINITY, |a, b| a.min(*b));
            let [peaks, valleys] = counts(points, segment, same_within);
            let said = |c: [usize; 3]| match c {
                [0, 0, 0] => Value::Null,
                [_, 0, 0] => json!("higher"),
                [0, _, 0] => json!("lower"),
                [0, 0, _] => json!("same"),
                _ => json!("mixed"),
            };
            json!({
                "from": jst_text(open_times[first.bar]),
                "to": jst_text(open_times[end_bar]),
                "open": segment.open,
                "run": match segment.run {
                    Run::Up => "up",
                    Run::Down => "down",
                    Run::Neither => "neither",
                },
                "start_price": first.price,
                "end_price": end_price,
                "bars": end_bar - first.bar + 1,
                "points": segment.last - segment.first + 1,
                "net_pips": net / pip,
                "path_pips": path / pip,
                "net_over_path": (path > 0.0).then(|| net.abs() / path),
                "band_pips": (top - bottom) / pip,
                "peaks": said(peaks),
                "valleys": said(valleys),
                "higher_peaks": peaks[0],
                "lower_peaks": peaks[1],
                "same_peaks": peaks[2],
                "higher_valleys": valleys[0],
                "lower_valleys": valleys[1],
                "same_valleys": valleys[2],
            })
        })
        .collect();
    json!({
        "k": k,
        "same_within": same_within,
        "points": points.len(),
        "segments_truncated": skip > 0,
        "segments": rows,
    })
}

/// The highs and the lows of the middle price of the bars ([`FxBars::middle`]): the screen
/// draws its middle bars the same way (`midOf`), so a point sits on a bar's end.
fn middle_high_low(bars: &FxBars) -> (Vec<f64>, Vec<f64>) {
    let n = bars.len();
    (
        (0..n).map(|t| bars.middle(1, t)).collect(),
        (0..n).map(|t| bars.middle(2, t)).collect(),
    )
}

impl FxShapes {
    /// The currency pair read.
    pub fn pair(&self) -> &'static str {
        self.span.pair
    }

    /// The end of the period (UTC microseconds, excluded).
    pub fn to(&self) -> i64 {
        self.span.to
    }
}

/// The finished minutes after the last minute the view holds of the pair, made from the live
/// rates: read as if the view held them ([`View::fx_bars_with_tail`]).
#[derive(Default, Clone, Copy)]
pub struct LiveTail<'a> {
    /// In time order, every one after the view's last minute of the pair.
    pub minutes: &'a [FxBar],
    /// How many of them may lack rates.
    pub may_lack_rates: usize,
}

/// The bars read at a time ([`read_middles`]). A window of this many bars (a frame's width
/// times it) is made, read for what the points need, and let go of.
const WINDOW_BARS: i64 = 65_536;
/// What is held of a bar while the points are followed: its beginning, the middle high and the
/// middle low.
const MIDDLE_BYTES: usize = 24;

/// What the points are made of, bar by bar, and the close of the last bar.
struct Middles {
    open_times: Vec<i64>,
    high: Vec<f64>,
    low: Vec<f64>,
    last_close: f64,
}

/// The bars of the period's source from the first one the view (or the tail) holds up to the
/// end of the period, as the middle highs and lows ([`middle_high_low`]), read a window at a
/// time: the windows begin and end on the frame's bar beginnings, so each bar is made of the
/// same minutes as when all are read at once, and the values are the same bit for bit.
fn read_middles(
    view: &View,
    span: &Span,
    tail: LiveTail,
    window_bars: i64,
) -> Result<Middles, QqlError> {
    let live = qrp_data::FxTail {
        minutes: tail.minutes,
        until: i64::MAX,
    };
    let frame = span.frame;
    let width = frame.micros();
    let mut out = Middles {
        open_times: Vec::new(),
        high: Vec::new(),
        low: Vec::new(),
        last_close: f64::NAN,
    };
    // The first bar there is: the first day the view holds of the asset (a bar of the frame
    // begins no earlier than its day), or the tail's first minute.
    let days = crate::fx::source_bars(
        view,
        span.source,
        (span.pair, FxFrame::D1),
        (i64::MIN, span.to),
        span.day_start,
        qrp_data::FxTail {
            minutes: &[],
            until: i64::MAX,
        },
    );
    let first_held = days
        .open_times
        .first()
        .copied()
        .into_iter()
        .chain(tail.minutes.first().map(|minute| minute.open_time));
    let Some(first) = first_held.min() else {
        return Ok(out);
    };
    let mut from = frame.bar_of(first, span.day_start);
    while from < span.to {
        let upto = from
            .saturating_add(width.saturating_mul(window_bars))
            .min(span.to);
        let bars = crate::fx::source_bars(
            view,
            span.source,
            (span.pair, frame),
            (from, upto),
            span.day_start,
            live,
        );
        let n = bars.len();
        if n > 0 {
            let (high, low) = middle_high_low(&bars);
            out.open_times.extend_from_slice(&bars.open_times);
            out.high.extend(high);
            out.low.extend(low);
            out.last_close = qrp_data::decimal::middle(bars.bid[3][n - 1], bars.ask[3][n - 1]);
            let held = out.open_times.len();
            if held * MIDDLE_BYTES > HELD_BYTES {
                return Err(QqlError::new(
                    "QQL_TOO_LARGE",
                    format!(
                        "{held}本の足を読んだところで、持つ分が上限の{}MBを超えました。長い足にしてください",
                        HELD_BYTES / 1_000_000
                    ),
                ));
            }
        }
        from = upto;
    }
    Ok(out)
}

/// Runs an `fx_shapes` over `view`.
pub fn run(view: &View, query: &FxShapes) -> Result<Value, QqlError> {
    run_with_tail(view, query, LiveTail::default())
}

/// [`run`], with the minutes of `tail` joined after the view's own. The minutes of the period
/// are read whoever holds them; a minute of a bar that begins at or after the end of the
/// period is not read (nothing after the period changes the result).
pub fn run_with_tail(view: &View, query: &FxShapes, tail: LiveTail) -> Result<Value, QqlError> {
    run_with_tail_in(view, query, tail, WINDOW_BARS)
}

/// [`run_with_tail`], with the bars read `window_bars` at a time (1 or more). The answer does
/// not depend on it; it is a choice of memory against the number of reads (and a test reads
/// with small windows to show the answer is the same).
pub fn run_with_tail_in(
    view: &View,
    query: &FxShapes,
    tail: LiveTail,
    window_bars: i64,
) -> Result<Value, QqlError> {
    let span = &query.span;
    // Every bar up to the end of the period: the points do not depend on where it begins.
    // They are read a window at a time and only what the points need is kept of each (the
    // time, the middle high and low), so a long period does not hold its bars.
    let Middles {
        open_times,
        high,
        low,
        last_close,
    } = read_middles(view, span, tail, window_bars.max(1))?;
    let crypto = matches!(span.source, crate::fx::Source::Crypto { .. });
    // The minutes of the tail inside the bars read: those before the end of the last bar that
    // begins before the end of the period.
    let read_end = span.frame.bar_of(span.to - 1, span.day_start) + span.frame.micros();
    let joined: Vec<&FxBar> = tail
        .minutes
        .iter()
        .filter(|minute| !crypto && minute.open_time < read_end)
        .collect();
    let n = open_times.len();
    let mut swings = Swings::new(query.k, usize::MAX);
    for t in 0..n {
        swings.step(&high, &low, t);
    }
    let width = span.frame.micros();
    let side = |peak: bool| if peak { "peak" } else { "valley" };
    let inside: Vec<&SwingPoint> = swings
        .points()
        .iter()
        .filter(|p| open_times[p.bar] >= span.from)
        .collect();
    let shown = &inside[inside.len().saturating_sub(MAX_POINTS)..];
    let points: Vec<Value> = shown
        .iter()
        .map(|p| {
            json!({
                "side": side(p.peak),
                "time": jst_text(open_times[p.bar]),
                "price": p.price,
                // The end of the bar that confirmed it.
                "confirmed_at": jst_text(open_times[p.bar + query.k] + width),
            })
        })
        .collect();
    let open = swings.open().map(|(price, bar)| {
        json!({
            "side": side(!swings.points().last().expect("a point before it").peak),
            "time": jst_text(open_times[bar]),
            "price": price,
            "confirmed_at": Value::Null,
        })
    });
    let found = candidates(
        swings.points(),
        swings.open(),
        n.saturating_sub(1),
        last_close,
    );
    let row = |c: &Candidate| {
        let mut row = Map::new();
        row.insert("shape".into(), json!(c.shape));
        row.insert("points_used".into(), json!(c.used));
        row.insert("points_total".into(), json!(c.total));
        row.insert("provisional".into(), json!(c.provisional));
        row.insert("stage".into(), json!(c.stage()));
        row.insert("evidence".into(), json!(c.evidence()));
        row.insert("score_min".into(), json!(c.min()));
        row.insert("score_mean".into(), json!(c.mean()));
        row.insert("scores".into(), json!(c.scores));
        row.insert("distances".into(), json!(c.distances));
        row.insert("a".into(), json!(c.a));
        row.insert("b".into(), json!(c.b));
        row.insert("unit".into(), json!((c.b - c.a).abs()));
        row.insert(
            "next".into(),
            match c.next {
                Some((low, high)) => json!({
                    "side": side(c.next_peak),
                    "low": low,
                    "high": high,
                    // The shapes put no condition on time yet.
                    "bars_from": Value::Null,
                    "bars_to": Value::Null,
                }),
                None => Value::Null,
            },
        );
        let lines: Vec<Value> = c
            .lines
            .iter()
            .map(|line| {
                json!({
                    "role": if line.complete { "complete" } else { "fail" },
                    "cross": if line.below { "below" } else { "above" },
                    "price": line.price,
                    "through": line.through.map(|ends| {
                        ends.map(|(bar, price)| {
                            json!({"time": jst_text(open_times[bar]), "price": price})
                        })
                    }),
                    "crossed": line.crossed,
                })
            })
            .collect();
        row.insert("lines".into(), json!(lines));
        row
    };
    let kept: Vec<&Candidate> = found
        .iter()
        .filter(|c| c.used >= query.min_points && c.min() >= query.min_score)
        .filter(|c| query.include_failed || c.stage() != "failed")
        .collect();
    // What the price may do next, from the highest price down: the ranges the next point of
    // a candidate would fall in and the lines not crossed yet, each with the shapes it
    // belongs to (those of the candidates that have not failed).
    let mut branches: Vec<(f64, Value, Vec<&'static str>)> = Vec::new();
    for c in kept.iter().filter(|c| c.stage() != "failed") {
        let mut add = |at: f64, branch: Value| match branches.iter_mut().find(|b| b.1 == branch) {
            Some(known) => {
                if !known.2.contains(&c.shape) {
                    known.2.push(c.shape);
                }
            }
            None => branches.push((at, branch, vec![c.shape])),
        };
        if let Some((low, high)) = c.next {
            add(
                (low + high) / 2.0,
                json!({"kind": "next", "side": side(c.next_peak), "low": low, "high": high}),
            );
        }
        for line in c.lines.iter().filter(|l| !l.crossed) {
            add(
                line.price,
                json!({
                    "kind": "line",
                    "role": if line.complete { "complete" } else { "fail" },
                    "cross": if line.below { "below" } else { "above" },
                    "price": line.price,
                }),
            );
        }
    }
    branches.sort_by(|x, y| y.0.total_cmp(&x.0));
    let branches: Vec<Value> = branches
        .into_iter()
        .map(|(_, mut branch, shapes)| {
            branch["shapes"] = json!(shapes);
            branch
        })
        .collect();
    // One row a shape: its fit of the most evidence; its other fits follow it as
    // alternatives.
    let mut rows: Vec<Map<String, Value>> = Vec::new();
    for c in kept {
        match rows.iter_mut().find(|r| r["shape"] == c.shape) {
            Some(first) => first["alternatives"]
                .as_array_mut()
                .expect("an array")
                .push(Value::Object(row(c))),
            None => {
                let mut first = row(c);
                first.insert("alternatives".into(), json!([]));
                rows.push(first);
            }
        }
    }
    let wide = query.wide.map(|wide| {
        wide_segments(
            &open_times,
            &high,
            &low,
            wide,
            span.from,
            last_close,
            crate::fx::pip_of(span.source, span.pair),
        )
    });
    let mut answer = json!({
        "kind": "fx_shapes",
        "asset": span.asset(),
        "pair": span.pair,
        "frame": span.frame.name(),
        "k": query.k,
        "pip_size": crate::fx::pip_of(span.source, span.pair),
        "at": open_times.last().map(|t| jst_text(t + width)),
        "bars_evaluated": n,
        "points": points,
        "points_truncated": inside.len() > shown.len(),
        "open": open,
        "candidates": rows,
        "branches": branches,
        "held": held(view, span.source, span.pair, span.day_start),
        "live": {
            "from": joined.first().map(|minute| jst_text(minute.open_time)),
            "minutes": joined.len(),
            "may_lack_rates": if joined.is_empty() { 0 } else { tail.may_lack_rates },
        },
        "notes": [
            "live の minutes が 0 より大きいときは、取り込んだ最後の1分足の後ろに、リアルタイムのレートから作った確定済みの1分足（live.from から）をつないで読んでいます。公式の足を取り込むと、その分の値が少し変わることがあります。",
            "山・谷は k 本あとの足が終わってから確定します。points は at の時点で確定している点、open は最後の点のあとの先端（未確定）です。",
            "candidates は、直近の点が途中まで当てはまる形の全部です。1つに決めていません。score は範囲に入っていれば 1 で、成立の判定はありません。同じ形の別の当てはめ方は alternatives にあります。",
            "unit は形の最初の脚（a から b）の長さで、distances は範囲から外れた量をこの単位で表したものです。",
            "next は、その形になるために次の点が入る値の範囲です。provisional が true の行は、未確定の先端を最後の点として数えています。",
            "stage は forming（次の点待ち）、ready（点は揃った・完成の線はまだ）、completed（点が確定して揃い、完成の線を越えた）、crossed_provisional（未確定の先端を数えると点が揃い、完成の線を越えた。先端が確定すると completed）、failed（崩れる線を越えた、または点が揃う前に完成の線を越えた。include_failed のときだけ返します）。evidence は（当てはめた点の数−2）× score_min で、候補はこの大きい順です（同じなら、点が揃った候補が先）。",
            "branches は、次の点が入る範囲と、まだ越えていない線を、価格の高い順に並べたものです。それぞれに、その先に残る形の名前が付きます。",
            "lines は、終値が越えたら形が完成する線（complete）と、候補が消える線（fail）です。price は at の時点の値で、crossed は最後の終値がもう越えているかです。",
        ],
    });
    if let Some(note) = crate::fx::source_note(span.source) {
        answer["notes"]
            .as_array_mut()
            .expect("an array")
            .push(json!(note));
    }
    // Only when asked for (the answer of a query without `k_wide` stays what it was).
    if let Some(wide) = wide {
        answer["wide"] = wide;
        answer["notes"].as_array_mut().expect("an array").push(json!(
            "wide.segments は、幅 k_wide の山・谷を、前の同じ側の点より高いか低いかの続きで切った区間です。run が up は山も谷も切り上げ、down は切り下げ、neither はどちらでもない間で、名前や判定は付けていません。net_pips は始まりから終わりまで、path_pips は山谷の往復の合計、net_over_path はその比、band_pips は区間の高値と安値の差です。open が true の区間は終わっておらず、次の山・谷で延びるか切れます。"
        ));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widening_spread_is_not_a_peak_or_a_valley_of_the_middle() {
        // Three bars with the middle at 150.00 throughout. In the second the spread widens
        // from 0.2 to 16 pips on both sides and comes back: the BID's low and the ASK's high
        // move, the BID's high and the ASK's low do not. The third is a real move of the
        // middle (both sides rise 10 pips with the spread unchanged).
        let bars = FxBars {
            open_times: vec![0, 60_000_000, 120_000_000],
            bid: [
                vec![149.999, 149.999, 149.999],
                vec![149.999, 149.999, 150.099],
                vec![149.999, 149.920, 149.999],
                vec![149.999, 149.999, 150.099],
            ],
            ask: [
                vec![150.001, 150.001, 150.001],
                vec![150.001, 150.080, 150.101],
                vec![150.001, 150.001, 150.001],
                vec![150.001, 150.001, 150.101],
            ],
            minutes: vec![1, 1, 1],
        };
        let (high, low) = middle_high_low(&bars);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // The plain middle of the highs would be 150.0395 and of the lows 149.9605.
        assert!(near(high[1], 150.0) && near(low[1], 150.0));
        // A move of both sides is kept whole.
        assert!(near(high[2], 150.1) && near(low[2], 150.0));
        assert!(near(high[0], 150.0) && near(low[0], 150.0));
        // A bar whose spread stays wide from its open to its close keeps the middle of the
        // highs and the lows (nothing is known to take away).
        let wide = FxBars {
            open_times: vec![0],
            bid: [vec![149.92], vec![149.96], vec![149.90], vec![149.94]],
            ask: [vec![150.08], vec![150.12], vec![150.06], vec![150.10]],
            minutes: vec![1],
        };
        let (high, low) = middle_high_low(&wide);
        assert!(near(high[0], 150.04) && near(low[0], 149.98));
    }

    fn points(prices: &[f64], first_peak: bool) -> Vec<SwingPoint> {
        prices
            .iter()
            .enumerate()
            .map(|(i, price)| SwingPoint {
                peak: first_peak == (i % 2 == 0),
                price: *price,
                bar: i * 10,
            })
            .collect()
    }

    #[test]
    fn a_shape_is_measured_in_its_first_leg_and_a_downward_one_is_its_mirror() {
        // Valley 100, peak 110, valley 105: C is 0.5 of the first leg.
        let up = candidates(&points(&[100.0, 110.0, 105.0], false), None, 40, 106.0);
        let double = up.iter().find(|c| c.shape == "double_top").unwrap();
        assert_eq!(
            (double.used, double.total, double.provisional),
            (3, 4, false)
        );
        assert_eq!(double.scores, [1.0]);
        // The next point is a peak between 0.9 and 1.1 of the leg.
        assert!(double.next_peak);
        let (low, high) = double.next.unwrap();
        assert!((low - 109.0).abs() < 1e-9 && (high - 111.0).abs() < 1e-9);
        // C at 0.5 is outside the box's range by 0.35: no candidate.
        assert!(up.iter().all(|c| !c.shape.starts_with("box")));
        // The mirror: peak 110, valley 100, peak 105.
        let down = candidates(&points(&[110.0, 100.0, 105.0], true), None, 40, 104.0);
        let double = down.iter().find(|c| c.shape == "double_bottom").unwrap();
        assert!(!double.next_peak);
        let (low, high) = double.next.unwrap();
        assert!((low - 99.0).abs() < 1e-9 && (high - 101.0).abs() < 1e-9);
        assert_eq!(
            up.iter().map(|c| c.scores.clone()).collect::<Vec<_>>(),
            down.iter().map(|c| c.scores.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_point_outside_its_range_loses_score_by_its_distance() {
        // D at 1.15 is 0.05 above the double top's range, whose half width is 0.1.
        let found = candidates(
            &points(&[100.0, 110.0, 105.0, 111.5], false),
            None,
            40,
            106.0,
        );
        let double = found
            .iter()
            .find(|c| c.shape == "double_top" && c.used == 4)
            .unwrap();
        assert!((double.scores[1] - 0.5).abs() < 1e-9);
        assert!((double.distances[1] - 0.05).abs() < 1e-9 && double.distances[0] == 0.0);
        assert_eq!((double.a, double.b), (100.0, 110.0));
        assert!((double.min() - 0.5).abs() < 1e-9 && (double.mean() - 0.75).abs() < 1e-9);
        assert_eq!(double.next, None);
        // The same four points are the head of a head and shoulders, in range.
        let head = found
            .iter()
            .find(|c| c.shape == "head_and_shoulders" && c.used == 4)
            .unwrap();
        assert_eq!(head.scores, [1.0, 1.0]);
        // The next point (E, a valley) is within 0.2 of C.
        assert!(!head.next_peak);
        let (low, high) = head.next.unwrap();
        assert!((low - 103.0).abs() < 1e-9 && (high - 107.0).abs() < 1e-9);
        // The more evidence first: the points set against a range times the least score.
        assert!(found.windows(2).all(|w| w[0].evidence() >= w[1].evidence()));
        // Of equal evidence, the fits with every point of their shape come first: the double
        // top's four points are before every four points of a shape of six.
        assert!(found.windows(2).all(|w| {
            w[0].evidence() > w[1].evidence()
                || (w[0].used == w[0].total) >= (w[1].used == w[1].total)
        }));
        // With D at B's height the double top is in range, and is the first of the fits of
        // four points in range.
        let level = candidates(
            &points(&[100.0, 110.0, 105.0, 110.0], false),
            None,
            40,
            106.0,
        );
        let four: Vec<&Candidate> = level
            .iter()
            .filter(|c| c.used == 4 && c.min() == 1.0)
            .collect();
        assert!(four.len() > 1 && four[0].shape == "double_top");
        assert!(four[1..].iter().all(|c| c.used < c.total));
        assert!((double.evidence() - 1.0).abs() < 1e-9 && (head.evidence() - 2.0).abs() < 1e-9);
        // Every point of the double top is there and no line is crossed; the head and
        // shoulders waits for points.
        assert_eq!((double.stage(), head.stage()), ("ready", "forming"));
    }

    #[test]
    fn the_open_point_stands_for_the_next_point_and_says_so() {
        let confirmed = points(&[100.0, 110.0, 105.0], false);
        let found = candidates(&confirmed, Some((110.2, 25)), 40, 106.0);
        let forming = found
            .iter()
            .find(|c| c.shape == "double_top" && c.provisional)
            .unwrap();
        assert_eq!((forming.used, forming.scores.clone()), (4, vec![1.0, 1.0]));
        // The close is above the neckline: the fit with the open point has every point, the
        // fit of the confirmed three waits for the fourth.
        let stage = |close: f64, provisional: bool| {
            candidates(&confirmed, Some((110.2, 25)), 40, close)
                .iter()
                .find(|c| c.shape == "double_top" && c.provisional == provisional)
                .unwrap()
                .stage()
        };
        assert_eq!(
            (stage(106.0, true), stage(106.0, false)),
            ("ready", "forming")
        );
        // A close below the neckline before the last top is confirmed is not a completion:
        // the fit with the open point says so, and the fit short of points has failed.
        assert_eq!(
            (stage(104.0, true), stage(104.0, false)),
            ("crossed_provisional", "failed")
        );
        // Without an open point there is no provisional candidate.
        assert!(
            candidates(&confirmed, None, 40, 106.0)
                .iter()
                .all(|c| !c.provisional)
        );
        // Fewer than three points give none.
        assert!(candidates(&confirmed[..2], None, 40, 106.0).is_empty());
    }

    #[test]
    fn the_lines_complete_a_shape_or_end_a_candidate_and_mirror_with_the_first_leg() {
        // Valley 100, peak 110, valley 105, peak 110 (bars 0, 10, 20, 30); the close is 104.
        let found = candidates(
            &points(&[100.0, 110.0, 105.0, 110.0], false),
            None,
            40,
            104.0,
        );
        let double = found
            .iter()
            .find(|c| c.shape == "double_top" && c.used == 4)
            .unwrap();
        // The neckline is C, crossed by a close below it; the end is 0.1 legs above the tops.
        let (neck, end) = (&double.lines[0], &double.lines[1]);
        assert!(neck.complete && neck.below && neck.crossed && neck.through.is_none());
        assert_eq!(double.stage(), "completed");
        // The same points with the close above the tops: the candidate has failed.
        let over = candidates(
            &points(&[100.0, 110.0, 105.0, 110.0], false),
            None,
            40,
            111.5,
        );
        let failed = over
            .iter()
            .find(|c| c.shape == "double_top" && c.used == 4)
            .unwrap();
        assert_eq!(failed.stage(), "failed");
        assert!((neck.price - 105.0).abs() < 1e-9);
        assert!(!end.complete && !end.below && !end.crossed);
        assert!((end.price - 111.0).abs() < 1e-9);
        // The mirror: the neckline is above, and a close above it has crossed.
        let found = candidates(
            &points(&[110.0, 100.0, 105.0, 100.0], true),
            None,
            40,
            106.0,
        );
        let double = found
            .iter()
            .find(|c| c.shape == "double_bottom" && c.used == 4)
            .unwrap();
        let (neck, end) = (&double.lines[0], &double.lines[1]);
        assert!(neck.complete && !neck.below && neck.crossed);
        assert!((neck.price - 105.0).abs() < 1e-9);
        assert!(!end.complete && end.below && (end.price - 99.0).abs() < 1e-9);

        // A sloped line is read at the last bar: valleys 100 → 104 over 20 bars from bar 0
        // are at 108 by bar 40; the channel ends 0.1 legs under it.
        let found = candidates(
            &points(&[100.0, 110.0, 104.0, 114.0, 108.0], false),
            None,
            40,
            109.0,
        );
        let channel = found
            .iter()
            .find(|c| c.shape == "channel_up" && c.used == 5)
            .unwrap();
        let under = channel.lines.iter().find(|l| l.below).unwrap();
        assert!(!under.complete && !under.crossed);
        // Through C (bar 20) and E (bar 40): 4 a 20 bars; at bar 40 it is E, less the offset.
        assert!((under.price - 107.0).abs() < 1e-9, "{}", under.price);
        let through = under.through.unwrap();
        assert_eq!((through[0].0, through[1].0), (20, 40));
        assert!((through[0].1 - 103.0).abs() < 1e-9 && (through[1].1 - 107.0).abs() < 1e-9);
    }
}
