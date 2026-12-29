//! `instruments` (docs/spec/qql.md §2.8): a Strategy's Entry and Exit run on each instrument
//! alone, to judge the signal apart from the choice of instruments. The roles are evaluated
//! once over every instrument (as a Preview does); the trades are those of a Preview with the
//! Filter, the ranking, the limit on the positions and the budget taken away: every Entry is
//! bought at the next open with cash that never runs out, one position per instrument (an
//! Entry while holding is ignored), each instrument's trades independent of the others'.
//! Without a fee table, the withheld tax or Settings of the query, the trades are followed
//! instrument by instrument from the evaluated columns, without the engine and its records
//! (the same trades; an exit1 sells exactly its share, where the engine's lots round).
//! The result is the distribution over the instruments of how the trades ended (E), whether
//! the instrument was held on the day of its highest high (D), and the worst and best cases.
//! [`trace`] gives one instrument's days and trades for a chart (same trades, followed alone).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};

use qrp_data::{Date, View, schedule};
use qrp_dsl::expand::{FeatureLookup, NoFeatures};
use qrp_dsl::{BandLine, Kind, Mode, Program, QualificationReason, Scope};

use qrp_engine::{Allocation, Decimal};
use qrp_strategy::providers::Provider;
use qrp_strategy::{
    Definition, FillRow, PreviewArea, PreviewRequest, PreviewWindow, WindowSet, preview_window_sets,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx_trial_narrow::Narrow;
use crate::grade::{Grade, Prices};
use crate::portfolio::{self, distribution, number, share};
use crate::query::{DEFAULT_INPUTS, Root, hex};
use crate::run::{Day, calendar_sessions, scaled_budget, stream, stream_instrument};
use crate::trade_stats::{self, StatRow, TradeStats};

/// The fields of an `instruments` query.
const FIELDS: [&str; 27] = [
    "kind",
    "strategy",
    "source",
    "parameters",
    "period",
    "commission_rate",
    "slippage_bps",
    "withholding_tax",
    "provider",
    "settings",
    "top",
    "grade",
    "variants",
    "ablate",
    "baseline",
    "trade_list",
    "trade_stats",
    "top_k",
    "reentry",
    "expected",
    "population_baseline",
    "series",
    "sample",
    "auto",
    "effects",
    "narrow",
    "hold",
];

/// The price levels a trace draws at most.
const MAX_LEVELS: usize = 8;

/// The cases listed by default, and at most.
pub const DEFAULT_TOP: usize = 10;
pub const MAX_TOP: usize = 100;

/// The cash and the budget no instrument's trades can exhaust, and the holding limit nobody
/// reaches (it makes an Entry while holding no BUY: one position per instrument).
const CASH: u64 = 1_000_000_000_000_000;
const BUDGET: u64 = 1_000_000_000_000_000;
const POSITIONS: u32 = 1_000_000;

/// The fields of a variant's patch that mean something without a budget: the script and
/// its edits and the parameters (the limits, the cash and the Settings are not part of an
/// instrument's trades).
const VARIANT_FIELDS: [&str; 11] = [
    "script",
    "set",
    "entry_drop",
    "entry_add",
    "exit_drop",
    "exit_add",
    "exit_held_drop",
    "exit_held_add",
    "select_add",
    "exit1_ratio",
    "parameters",
];

/// What a variant run beside another is taken to hold, per instrument of the view, when
/// the process's memory is reserved for it ([`qrp_data::memory::reserve`]). A run keeps more
/// than its windows (what it follows and collects), which the window budget does not divide:
/// on the real data (2026-11-22, about 4,400 instruments, s29 v5 with `expected`, 12 variants,
/// 7 at once) the peak footprint was 761 to 1,170MB against 180MB one after another, up to
/// about 165MB (37KB an instrument) a run beyond the first.
const VARIANT_BYTES_PER_INSTRUMENT: u64 = 40_000;

/// The most variants of a query.
pub const MAX_VARIANTS: usize = 16;

/// The most points of a `sample`: each is a run of its own with its expectation, so a
/// query of them takes about as long as so many runs one after another on a room (on the
/// real data, about 5,000 instruments over 1,052 sessions on 8 cores, 62 points took 29
/// seconds, 2026-12-09: a thousand are a job of minutes, watched point by point and stopped
/// at will). What a point leaves until the answer is made is its figures alone
/// ([`point_json`]), not its run's whole result.
pub const MAX_SAMPLE_RUNS: usize = 1_000;

/// `sample`: the parameters' values set at points spread evenly over the ranges written
/// (as `fx_trial_vary`'s sample), a variant each, and their figures beside the expectation.
#[derive(Clone, Debug)]
pub struct Sampled {
    /// The parameters' names, in the order written.
    pub names: Vec<String>,
    /// The values of each point, in the names' order (a variant `p1`, `p2`, ... each).
    pub points: Vec<Vec<Value>>,
    /// The names' ranges, which `narrow` measures the points in and makes new ones from.
    ranges: Vec<crate::fx_trial_vary::Range>,
    /// The seed of the points (1 where the points are written with `at`).
    seed: u64,
    canonical: Value,
}

impl Sampled {
    /// The name of the variant of the point `at` (from 0): `p01`, `p02`, ... The digits are
    /// as many as the last point's, so that the names in their order are the points in
    /// theirs (the variants run and are answered in the order of their names).
    fn name(&self, at: usize) -> String {
        let width = self.points.len().to_string().len().max(2);
        format!("p{:0width$}", at + 1)
    }
}

/// What a point of a `sample` says, by the names `effects` reads it by: the strategy's
/// trades, then the figures of `expected.summary` (`_difference`: the strategy's minus the
/// expectation's).
const SAMPLE_SAID: [&str; 7] = [
    "trades",
    "mean_return_difference",
    "return_per_day_difference",
    "win_share_difference",
    "mean_return",
    "return_per_day",
    "win_share",
];

/// `effects`: `{"by", "min_trades", "bins"?, "parts"?}`. `by` and `min_trades` are not left
/// out: which figure a search is read by, and how few trades a point may have, decide what
/// it finds.
fn effects_of(written: &Value) -> Result<crate::fx_trial_effects::Effects, QqlError> {
    let shape = || {
        invalid(format!(
            "effects は {{\"by\": 数字の名前, \"min_trades\": 0以上の整数, \"bins\": 2〜8, \"parts\": 2〜8}} です（by と min_trades は省けません。bins・parts は省くと 4。by は {} のどれか。_difference は戦略 − 期待値）",
            SAMPLE_SAID[1..].join("・")
        ))
    };
    let object = written.as_object().ok_or_else(shape)?;
    let by = object.get("by").and_then(Value::as_str).ok_or_else(shape)?;
    if by == SAMPLE_SAID[0] || !object.get("min_trades").is_some_and(Value::is_u64) {
        return Err(shape());
    }
    crate::fx_trial_effects::Effects::of(written, &SAMPLE_SAID).map_err(|_| shape())
}

/// Where a point's answer has the figure `said` names: the figure of its `summary`, and
/// whose (`strategy`, or the `difference` from the expectation).
fn figure_of(said: &str) -> (&str, &'static str) {
    match said.strip_suffix("_difference") {
        Some(figure) => (figure, "difference"),
        None => (said, "strategy"),
    }
}

/// A point's trades of the strategy, and its figure `said`.
///
/// With `hold`, the figures are those of the months searched (`search`), not of the whole
/// period: what is held back is not read while searching.
fn point_figures(point: &Value, said: &str) -> (u64, Option<f64>) {
    let (figure, of) = figure_of(said);
    let figures = point.get("search").unwrap_or(&point["summary"]);
    (
        figures["trades"]["strategy"]
            .as_f64()
            .map_or(0, |trades| trades as u64),
        figures[figure][of].as_f64(),
    )
}

/// `hold`: `{"from": "YYYY-MM"}`. The month from which the trades (by their fill day) are
/// held back from the search and shown beside it.
fn hold_of(written: &Value) -> Result<String, QqlError> {
    let shape = || {
        invalid(
            "hold は {\"from\": \"YYYY-MM\"} です（買った日がこの月より前の取引で探し、この月からの取引で確かめます。期間は切らずに1回流し、取引を買った月で分けます）",
        )
    };
    let object = written.as_object().ok_or_else(shape)?;
    if object.keys().any(|key| key != "from") {
        return Err(shape());
    }
    let from = object
        .get("from")
        .and_then(Value::as_str)
        .ok_or_else(shape)?;
    let (year, month) = from.split_once('-').ok_or_else(shape)?;
    let digits =
        |text: &str, len: usize| text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(year, 4)
        || !digits(month, 2)
        || !(1..=12).contains(&month.parse::<u32>().unwrap_or(0))
    {
        return Err(shape());
    }
    Ok(from.to_owned())
}

/// The figures of a point over the rows of its series (`rows`: those of the months searched,
/// or of the months held), in the shape of a `summary`: the trades, the mean return of a
/// trade and the return per held session, the strategy's and the expectation's, from the
/// sums of the periods.
fn period_figures<'a>(rows: impl Iterator<Item = &'a Value>) -> Value {
    // trades, sum_return, sessions: the strategy's, then the expectation's.
    let mut sums = [[0.0f64; 3]; 2];
    let mut periods = 0;
    for row in rows {
        periods += 1;
        for (side, of) in ["strategy", "expected"].into_iter().enumerate() {
            for (at, key) in ["trades", "sum_return", "sessions"].into_iter().enumerate() {
                sums[side][at] += row[of][key].as_f64().unwrap_or(0.0);
            }
        }
    }
    let ratio = |side: usize, over: usize| {
        (sums[side][over] > 0.0).then(|| sums[side][1] / sums[side][over])
    };
    let beside = |over: usize| {
        let (mine, theirs) = (ratio(0, over), ratio(1, over));
        json!({
            "strategy": mine.map_or(Value::Null, number),
            "expected": theirs.map_or(Value::Null, number),
            "difference": match (mine, theirs) {
                (Some(x), Some(m)) => number(x - m),
                _ => Value::Null,
            },
        })
    };
    json!({
        "periods": periods,
        "trades": {"strategy": sums[0][0], "expected": number(sums[1][0])},
        "mean_return": beside(0),
        "return_per_day": beside(2),
    })
}

/// `hold` of the answer: the places of `narrow` and the sample's own points, in the months
/// searched beside the months held.
fn hold_json(from: &str, out: &Value) -> Value {
    let points = out["sample"]["points"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let places: Vec<Value> = out["narrow"]["places"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|place| points.iter().find(|point| point["name"] == place["name"]))
        .map(|point| {
            json!({"name": point["name"], "values": point["values"],
                "search": point["search"], "hold": point["hold"]})
        })
        .collect();
    // The points spread over the ranges (not those a stage chose by the months searched).
    let spread = || {
        points
            .iter()
            .filter(|point| point.get("stage").is_none_or(|stage| *stage == json!(0)))
    };
    let mut sample = Map::new();
    sample.insert("points".into(), json!(spread().count()));
    for figure in ["mean_return", "return_per_day"] {
        let pairs: Vec<(f64, f64)> = spread()
            .filter_map(|point| {
                Some((
                    point["search"][figure]["difference"].as_f64()?,
                    point["hold"][figure]["difference"].as_f64()?,
                ))
            })
            .collect();
        let count = |of: &dyn Fn(&(f64, f64)) -> bool| pairs.iter().filter(|pair| of(pair)).count();
        sample.insert(
            format!("{figure}_difference"),
            json!({
                "with_both": pairs.len(),
                "positive_search": count(&|pair| pair.0 > 0.0),
                "positive_hold": count(&|pair| pair.1 > 0.0),
                "positive_both": count(&|pair| pair.0 > 0.0 && pair.1 > 0.0),
                "rank_correlation": crate::fx_trial_roll::rank_correlation(&pairs),
            }),
        );
    }
    json!({
        "from": from,
        "of": "hold: one run over the whole period, its trades parted by the month of their fill day: `search` are the months before `from`, `hold` the months from it (a trade bought before `from` and sold after is a trade of the search). Each point has both (`periods`: the months with a trade or a candidate; trades, the mean return of a trade and the return per held session, the strategy's beside the expectation's, from the sums of the months). `effects` and `narrow` read the months searched alone, so the places are chosen without the months held. `places`: the places of `narrow` in both. `sample`: over the sample's own points (stage 0) with a figure in both, how many are above zero in the search, in the hold and in both, and the rank correlation of the two (near 0: what was better in the search was not better in the hold). The months held check a place only if nothing was chosen by them: a Strategy written after looking at the whole period has seen them already, and choosing values or ranges again after reading `hold` uses them up. Numbers only: nothing is named good by them.",
        "places": places,
        "sample": sample,
    })
}

/// `narrow`: `{"by", "min_trades", "stages"?, "around"?, "runs"?}` beside a sample of
/// `sampled` points. `by` and `min_trades` are not left out, as with `effects`. The points
/// of the sample and of the stages together are a query's at most ([`MAX_SAMPLE_RUNS`]).
fn narrow_of(written: &Value, sampled: usize) -> Result<Narrow, QqlError> {
    let shape = || {
        invalid(format!(
            "narrow は {{\"by\": 数字の名前, \"min_trades\": 0以上の整数, \"stages\": 0以上の整数, \"around\": 1〜{}, \"runs\": 1以上の整数}} です（by と min_trades は省けません。stages は省くと 2、around〔同時に回る所〕は 3、runs〔段ごとに足す点〕は sample の点の半分。sample の点と stages × runs の合計は {MAX_SAMPLE_RUNS} まで。by は {} のどれか。_difference は戦略 − 期待値）",
            crate::fx_trial_vary::MAX_AROUND,
            SAMPLE_SAID[1..].join("・")
        ))
    };
    let object = written.as_object().ok_or_else(shape)?;
    if object
        .keys()
        .any(|key| !["by", "min_trades", "stages", "around", "runs"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let by = object.get("by").and_then(Value::as_str).ok_or_else(shape)?;
    if by == SAMPLE_SAID[0] || !object.get("min_trades").is_some_and(Value::is_u64) {
        return Err(shape());
    }
    let narrow =
        Narrow::of(written, &SAMPLE_SAID, sampled, MAX_SAMPLE_RUNS, 0).map_err(|_| shape())?;
    let all = sampled + narrow.stages * narrow.runs;
    if all > MAX_SAMPLE_RUNS {
        return Err(invalid(format!(
            "narrow: 点の合計が {MAX_SAMPLE_RUNS} を超えます（sample の {sampled} 点 + {} 段 × {} 点 = {all}。sample の runs か、narrow の stages・runs を減らします）",
            narrow.stages, narrow.runs
        )));
    }
    Ok(narrow)
}

/// How many points a stage of `narrow` draws around a place for each one it means to add.
const DRAWN_FOR_ONE: usize = 4;

/// The points answered so far in shares of the names' ranges, with the figure `narrow`
/// reads them by.
fn in_shares(sample: &Sampled, said: &str, points: &[Value]) -> Vec<crate::fx_trial_narrow::Point> {
    points
        .iter()
        .map(|point| {
            let (trades, by) = point_figures(point, said);
            crate::fx_trial_narrow::Point {
                at: sample
                    .ranges
                    .iter()
                    .map(|range| {
                        range.share(point["values"][&range.name].as_f64().unwrap_or(f64::NAN))
                    })
                    .collect(),
                trades,
                by,
            }
        })
        .collect()
}

/// The stages of `narrow` after the sample's own points (`out`: the sample's answer): each
/// adds points around the places that did best so far and runs them as a sample of points
/// written out (`again` checks that query as the first was checked), and at the end the
/// places are read over every point.
fn narrow_stages(
    view: &View,
    instruments: &Instruments,
    (sample, narrow): (&Sampled, &Narrow),
    scratch: &Path,
    again: &dyn Fn(&Value) -> Result<Instruments, QqlError>,
    watch: Option<&Watch<'_>>,
    out: &mut Value,
) -> Result<(), QqlError> {
    use crate::fx_trial_narrow::{alike, around, edges, half_width, places};
    let said = SAMPLE_SAID[narrow.by()];
    let values_of = |point: &Value| -> Vec<Value> {
        sample
            .names
            .iter()
            .map(|name| point["values"][name].clone())
            .collect()
    };
    // A point as a key: the bits of its values (`-0.0` as `0.0`).
    let key = |values: &[Value]| -> Vec<u64> {
        values
            .iter()
            .map(|v| (v.as_f64().unwrap_or(f64::NAN) + 0.0).to_bits())
            .collect()
    };
    let mut points: Vec<Value> = out["sample"]["points"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default();
    for point in &mut points {
        point["stage"] = json!(0);
    }
    let mut done: Vec<Value> = Vec::new();
    for stage in 1..=narrow.stages {
        let half = half_width(stage);
        let shares = in_shares(sample, said, &points);
        let chosen = places(narrow, &shares, half);
        if chosen.is_empty() {
            break;
        }
        let each = (narrow.runs / chosen.len()).max(1);
        let mut tried: HashSet<Vec<u64>> = points.iter().map(|p| key(&values_of(p))).collect();
        let (mut new, mut centres, mut at_edge) = (Vec::new(), Vec::new(), Vec::new());
        for (nth, place) in chosen.iter().enumerate() {
            let centre = &shares[place.run].at;
            let values = values_of(&points[place.run]);
            centres.push(points[place.run]["name"].clone());
            for (axis, upper) in edges(centre, half) {
                at_edge.push(json!({
                    "name": sample.names[axis],
                    "side": if upper { "to" } else { "from" },
                    "value": values[axis],
                }));
            }
            // Turned by the stage and the place: no two boxes get the same points.
            let seed = sample
                .seed
                .wrapping_add((stage as u64) << 32)
                .wrapping_add((nth as u64 + 1) << 16);
            // More points than asked are drawn, and the first `each` not tried yet are
            // taken: whole numbers in a small box fall on each other often.
            let mut taken = 0;
            for shares in around(centre, half, each * DRAWN_FOR_ONE, seed) {
                let values: Vec<Value> = shares
                    .iter()
                    .zip(&sample.ranges)
                    .map(|(share, range)| range.at(*share))
                    .collect();
                if taken < each && new.len() < narrow.runs && tried.insert(key(&values)) {
                    new.push(values);
                    taken += 1;
                }
            }
        }
        // Every point around the places is tried already (whole numbers in a small box).
        if new.is_empty() {
            break;
        }
        let mut query = instruments.asked.clone();
        if let Some(query) = query.as_object_mut() {
            query.remove("narrow");
            query.remove("effects");
            query.insert(
                "sample".into(),
                json!({"names": sample.canonical["names"], "at": new}),
            );
        }
        let staged = again(&query)?;
        let watched = watch.map(|watch| Watched {
            watch,
            stage,
            before: points.len(),
            later: (narrow.stages - stage) * narrow.runs,
        });
        let mut got = run_in(
            view,
            &staged,
            &scratch.join(format!("stage-{stage}")),
            watched,
        )?;
        let added = got["sample"]["points"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        done.push(
            json!({"stage": stage, "around": centres, "runs": added.len(),
            "half_width": half, "edges": at_edge}),
        );
        for mut point in added {
            in_stage(&mut point, stage);
            points.push(point);
        }
    }
    // Apart by the first stage's box: places, not points of one place.
    let shares = in_shares(sample, said, &points);
    let found = places(narrow, &shares, half_width(1));
    let like = alike(narrow, &shares, &found);
    let places: Vec<Value> = found
        .iter()
        .zip(&like)
        .map(|(place, runs)| {
            let point = &points[place.run];
            let reach: Map<String, Value> = sample
                .names
                .iter()
                .map(|name| {
                    let values = || {
                        runs.iter()
                            .filter_map(|run| points[*run]["values"][name].as_f64())
                    };
                    (
                        name.clone(),
                        json!([
                            values().fold(f64::INFINITY, f64::min),
                            values().fold(f64::NEG_INFINITY, f64::max),
                        ]),
                    )
                })
                .collect();
            json!({
                "name": point["name"],
                "stage": point["stage"],
                "values": point["values"],
                "trades": shares[place.run].trades,
                said: place.own,
                "near_median": place.near,
                "alike": {"points": runs.len(), "values": reach},
            })
        })
        .collect();
    let mut figures: Vec<f64> = shares
        .iter()
        .filter(|p| p.trades >= narrow.min_trades())
        .filter_map(|p| p.by.filter(|by| by.is_finite()))
        .collect();
    figures.sort_by(f64::total_cmp);
    let middle = match figures.len() {
        0 => None,
        n if n % 2 == 1 => Some(figures[n / 2]),
        n => Some((figures[n / 2 - 1] + figures[n / 2]) / 2.0),
    };
    let mut told = narrow.canonical(&SAMPLE_SAID);
    told["of"] = json!(
        "narrow: after the sample's points (stage 0), each stage adds points around the places that did best so far by `by`, in a box around each (half_width: its half as a share of each range, halved a stage), and runs them as the sample's points are run. A place is read by the lesser of a point's own figure and the middle of the figures of itself and the points nearest it (twice as many as the names), among the points with min_trades trades of the strategy and a figure; the places are apart from each other (names that move the figure weigh more). `done` has per stage the points it went around, how many it added (fewer where the points around were tried already: whole numbers in a small box; four are drawn for each one meant) and the ends of the ranges its boxes were cut at (`edges`: there may be more beyond that end). `places` are the places over every point at the end: the point, its figure, the middle near it, and `alike`, the points that did no worse than the place's score and are nearest to it, with the reach of their values by name (a wide reach is a plateau or a ridge, not one point; not everything within it did well). `read` counts what the places were chosen among: with no place, with_min_trades 0 means too few trades, positive 0 means nothing above zero. The points were chosen by looking at results on this period: count all of them (`runs`) as tried when reading the best, and check a place on days it was not chosen on. Not every combination is tried: a narrow peak between the points is not seen. Numbers only: nothing is named good by them."
    );
    told["done"] = json!(done);
    told["places"] = json!(places);
    told["read"] = json!({
        "runs": points.len(),
        "with_min_trades": shares.iter().filter(|p| p.trades >= narrow.min_trades()).count(),
        "most_trades": shares.iter().map(|p| p.trades).max(),
        "counted": figures.len(),
        "positive": figures.iter().filter(|by| **by > 0.0).count(),
        "median": middle,
        "best": figures.last(),
    });
    told["runs"] = json!(points.len());
    out["sample"]["points"] = json!(points);
    out["narrow"] = told;
    Ok(())
}

/// The `effects` of a sample's answer (`sampled`: its `sample` as answered).
fn sample_effects(
    spec: &crate::fx_trial_effects::Effects,
    sample: &Sampled,
    id: &str,
    sampled: &Value,
) -> Value {
    let said = SAMPLE_SAID[spec.by()];
    let points: Vec<crate::fx_trial_effects::Point> = sampled["points"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|point| {
            let (trades, by) = point_figures(point, said);
            crate::fx_trial_effects::Point {
                values: sample
                    .names
                    .iter()
                    .map(|name| point["values"][name].as_f64().unwrap_or(f64::NAN))
                    .collect(),
                trades,
                by,
            }
        })
        .collect();
    // The points are split into parts from the query's id: the same answer every time.
    let seed = u64::from_str_radix(id.get(..16).unwrap_or("0"), 16).unwrap_or(0);
    let mut out =
        crate::fx_trial_effects::effects(spec, &SAMPLE_SAID, &sample.names, seed, &points);
    out["of"] = json!(
        "effects: the points of the sample cut by each name's value (bins; equal values are not parted) and the middle of `by` in each part, side by side. A point with fewer than min_trades trades of the strategy, or without the figure, is not counted (left_out). `all` is the counted points together: a distribution over the ranges written, which changes with them. A name's `width` is the greatest minus the least of its parts' middles; `agree` counts, over the points split into `parts` groups, the groups in which the part that was best among the other groups was above the one that was worst there (chosen and checked on different points). `pairs` reads two names together (three parts each). Numbers only: nothing is chosen or named good by them."
    );
    out
}

/// The points `auto` asks for when `runs` is not written.
pub const AUTO_RUNS: usize = 32;

/// `auto`: `{"runs"?, "seed"?, "names"?, "part"?}`. The `sample` it stands for, and what was
/// decided.
///
/// The names are the Strategy's numeric parameters (a truth value is not a number to
/// search). Where the script writes a `@range` before some of them, those alone are the
/// candidates, each over its range; where it writes none, every numeric parameter is, over
/// half to double its value (by the ratio; a whole number stays whole, 1 at least). `names`
/// picks among the candidates.
///
/// A number the script compares with `==` or `!=` picks one of several ways (a method's
/// number) and is not a candidate, unless it has a `@range` or `names` writes it.
///
/// More candidates than [`crate::fx_trial_vary::MAX_AXES`] are parted in the order declared,
/// so many a part, and `part` (from 1) says which part is varied: none is dropped for good.
fn auto_sample(
    asked: &Value,
    query: &Map<String, Value>,
    resolve: &dyn Fn(&Value) -> Result<portfolio::Resolved, QqlError>,
) -> Result<(Value, Value), QqlError> {
    use crate::fx_trial_vary::MAX_AXES;
    use qrp_dsl::ParamValue;
    let shape = || {
        invalid(format!(
            "auto は {{\"runs\": 2〜{MAX_SAMPLE_RUNS}, \"seed\": 0以上の整数, \"names\": [パラメータ名, …], \"part\": 1以上の整数}} です（どれも省ける。runs は省くと {AUTO_RUNS}、seed は 1、names は省くと候補の全部、part は 1〔候補が{MAX_AXES}つを超えるとき、宣言の順に{MAX_AXES}つずつ分けた何組目を振るか〕。`{{}}` で全部おまかせ）"
        ))
    };
    let asked = asked.as_object().ok_or_else(shape)?;
    if asked
        .keys()
        .any(|key| !["runs", "seed", "names", "part"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let part = match asked.get("part") {
        None => 1,
        Some(part) => part.as_u64().filter(|part| *part >= 1).ok_or_else(shape)? as usize,
    };
    if query.get("sample").is_some_and(|v| !v.is_null()) {
        return Err(invalid(
            "auto は sample と同時に使えません（auto が sample を作ります。自分で決めるときは sample だけを書きます）",
        ));
    }
    let runs = match asked.get("runs") {
        None => AUTO_RUNS as u64,
        Some(runs) => runs
            .as_u64()
            .filter(|runs| (2..=MAX_SAMPLE_RUNS as u64).contains(runs))
            .ok_or_else(shape)?,
    };
    let seed = match asked.get("seed") {
        None => 1,
        Some(seed) => seed.as_u64().ok_or_else(shape)?,
    };
    let picked: Option<Vec<&str>> = match asked.get("names") {
        None => None,
        Some(names) => Some(
            names
                .as_array()
                .filter(|names| !names.is_empty())
                .ok_or_else(shape)?
                .iter()
                .map(|name| name.as_str().ok_or_else(shape))
                .collect::<Result<_, _>>()?,
        ),
    };
    let strategy = query
        .get("strategy")
        .ok_or_else(|| invalid("auto: strategy が要ります"))?;
    let resolved = resolve(strategy)?;
    // The ranges the script writes (a definition kept without its script writes none).
    let ranges: Vec<(String, String, String)> = resolved
        .source
        .get("script")
        .and_then(Value::as_str)
        .and_then(|script| qrp_strategy::script::lower(script).ok())
        .map(|lowered| lowered.parameter_ranges)
        .unwrap_or_default();
    let compiled = qrp_strategy::Strategy::compile(&resolved.definition, &[]).map_err(|found| {
        let first = found.first().map(|f| f.diagnostic.message.clone());
        invalid(format!(
            "auto: Strategy を読めません（{}）",
            first.unwrap_or_default()
        ))
    })?;
    // A value written in the query's `parameters` is the one the range is made around.
    let written = query.get("parameters").and_then(Value::as_object);
    let declared_only = !ranges.is_empty();
    let compared = compiled.parameters_compared_equal();
    // What the expressions read is told under the values the query runs with: its
    // `parameters` over the declared ones.
    let bound: Vec<(&str, ParamValue)> = compiled
        .declared_parameters()
        .into_iter()
        .filter_map(|(name, declared)| {
            let value = written?.get(name)?;
            Some((
                name,
                match declared {
                    ParamValue::Bool(_) => ParamValue::Bool(value.as_bool()?),
                    ParamValue::Int(_) => ParamValue::Int(value.as_i64()?),
                    ParamValue::Number(_) => ParamValue::Number(value.as_f64()?),
                },
            ))
        })
        .collect();
    let run_with = qrp_strategy::Strategy::compile(&resolved.definition, &bound).ok();
    let unread = run_with
        .as_ref()
        .map(qrp_strategy::Strategy::parameters_unread)
        .unwrap_or_default();
    let charted = compiled.parameters_read_only_by_charts();
    let (mut names, mut left_out): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
    let mut known: Vec<&str> = Vec::new();
    for (name, default) in compiled.declared_parameters() {
        known.push(name);
        let leave = |reason: &str| json!({"name": name, "reason": reason});
        let (value, whole) = match default {
            ParamValue::Bool(_) => {
                left_out.push(leave("真偽値です"));
                continue;
            }
            ParamValue::Int(v) => (v as f64, true),
            ParamValue::Number(v) => (v, false),
        };
        let value = written
            .and_then(|w| w.get(name))
            .and_then(Value::as_f64)
            .unwrap_or(value);
        let range = ranges.iter().find(|(n, _, _)| n == name);
        if declared_only && range.is_none() {
            left_out.push(leave(
                "@range がありません（script に @range を書いた数だけを振ります）",
            ));
            continue;
        }
        if picked
            .as_ref()
            .is_some_and(|picked| !picked.contains(&name))
        {
            left_out.push(leave("names に書かれていません"));
            continue;
        }
        if range.is_none() && picked.is_none() && charted.contains(name) {
            left_out.push(leave(
                "チャートの線だけがこの数を読みます（式は読まないので、どう振っても結果は同じです）",
            ));
            continue;
        }
        if range.is_none() && picked.is_none() && unread.contains(name) {
            left_out.push(leave(
                "今の値では、式がこの数を読みません（& や | の相手側が parameter の値だけで決まっていて、この数をどう変えても結果は同じです。振るなら、切り替えの parameter を parameters に書くか、auto の names・script の @range に書きます）",
            ));
            continue;
        }
        if range.is_none() && picked.is_none() && compared.contains(name) {
            left_out.push(leave(
                "式が == か != で比べているので、やり方を選ぶ番号と読みました（振るなら auto の names か、script の @range に書きます）",
            ));
            continue;
        }
        let mut axis = match range {
            Some((_, from, to)) => {
                let (from, to) = (
                    from.parse::<f64>().unwrap_or(f64::NAN),
                    to.parse::<f64>().unwrap_or(f64::NAN),
                );
                if whole && (from.fract() != 0.0 || to.fract() != 0.0) {
                    return Err(invalid(format!(
                        "auto: `${name}` は整数ですが、@range {from}..{to} が整数でありません"
                    )));
                }
                json!({"name": name, "from": from, "to": to, "whole": whole,
                    "range_from": "declared"})
            }
            None if value > 0.0 => {
                let (from, to) = if whole {
                    let from = (value / 2.0).round().max(1.0);
                    (from, (value * 2.0).max(from + 1.0))
                } else {
                    (value / 2.0, value * 2.0)
                };
                json!({"name": name, "from": from, "to": to, "whole": whole, "scale": "log",
                    "range_from": "half_to_double"})
            }
            None => {
                left_out.push(leave(
                    "値が 0 以下なので範囲を決められません（script に @range を書きます）",
                ));
                continue;
            }
        };
        axis["value"] = json!(value);
        names.push(axis);
    }
    if let Some(unknown) = picked.iter().flatten().find(|name| !known.contains(*name)) {
        return Err(invalid(format!(
            "auto: names の `{unknown}` は Strategy の parameter にありません（{}）",
            known.join(", ")
        )));
    }
    if names.is_empty() {
        return Err(invalid(format!(
            "auto: 振る数がありません（{}）",
            left_out
                .iter()
                .map(|l| format!(
                    "{}: {}",
                    l["name"].as_str().unwrap_or_default(),
                    l["reason"].as_str().unwrap_or_default()
                ))
                .collect::<Vec<_>>()
                .join("、")
        )));
    }
    // More candidates than a sample's names: parted in the order declared, one part varied.
    let parts = names.len().div_ceil(MAX_AXES);
    if part > parts {
        return Err(invalid(format!(
            "auto: part {part} はありません（候補は {} 個で、{MAX_AXES}つずつ {parts} 組です）",
            names.len()
        )));
    }
    let other_parts: Vec<Value> = names
        .chunks(MAX_AXES)
        .enumerate()
        .filter(|(at, _)| at + 1 != part)
        .map(|(at, of)| {
            json!({"part": at + 1,
                "names": of.iter().map(|axis| axis["name"].clone()).collect::<Vec<_>>()})
        })
        .collect();
    for (at, axis) in names.iter().enumerate() {
        if at / MAX_AXES + 1 != part {
            left_out.push(json!({"name": axis["name"], "reason": format!(
                "{} 組目です（候補が{MAX_AXES}つを超えたので宣言の順に分けました。auto の part に {} と書くと振ります）",
                at / MAX_AXES + 1,
                at / MAX_AXES + 1
            )}));
        }
    }
    let names: Vec<Value> = names
        .into_iter()
        .skip((part - 1) * MAX_AXES)
        .take(MAX_AXES)
        .collect();
    let axes: Vec<Value> = names
        .iter()
        .map(|decided| {
            let mut axis = decided.clone();
            if let Some(axis) = axis.as_object_mut() {
                axis.remove("range_from");
                axis.remove("value");
            }
            axis
        })
        .collect();
    Ok((
        json!({"names": axes, "runs": runs, "seed": seed}),
        json!({
            "of": "auto: the names and the ranges were decided, not told. The names are the Strategy's numeric parameters: where its script writes `@range` before some, those alone, each over the range written (`range_from: declared`); where it writes none, all of them, each over half to double its value, spread by the ratio (`half_to_double`; a whole number stays whole). `value` is the value the range was made around (the query's `parameters`, else the declared one). A number the script compares with `==` or `!=` picks one of several ways and is not varied unless `names` or a `@range` writes it. Nor is a number no expression reads under the values the query runs with (it stands behind a `&` whose other side is false, or a `|` whose other side is true, by the parameters alone: any value of it gives the same results). More than six candidates are parted by six in the order declared: `part` is the part varied, `parts` how many there are, `other_parts` the names of the others (ask again with `part` for each, read which names move the figure with `effects`, then write the ones to search together in `names`). `left_out` are the parameters not varied, and why. Another way to decide the ranges gives other points: the canonical query has the `sample` written out, to decide them yourself.",
            "names": names,
            "left_out": left_out,
            "part": part,
            "parts": parts,
            "other_parts": other_parts,
            "runs": runs,
            "seed": seed,
        }),
    ))
}

/// `{"names": [{"name", "from", "to", "whole"?, "step"?, "scale"?}], "runs", "seed"?}`.
fn sample_of(written: &Value) -> Result<Sampled, QqlError> {
    use crate::fx_trial_vary::{MAX_AXES, Range, Sample};
    let shape = || {
        invalid(format!(
            "sample は {{\"names\": [{{\"name\": パラメータ名, \"from\": 数, \"to\": from より大きい数, \"whole\"・\"step\"・\"scale\" は省ける}}, …], \"runs\": 2〜{MAX_SAMPLE_RUNS}, \"seed\": 0以上の整数}} です（names は1〜{MAX_AXES}個。seed は省くと 1。同じ seed は同じ点。点を自分で書くときは runs・seed の代わりに \"at\": [[names の順の値, …], …] を1〜{MAX_SAMPLE_RUNS}点）"
        ))
    };
    let object = written.as_object().ok_or_else(shape)?;
    if object
        .keys()
        .any(|key| !["names", "runs", "seed", "at"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let written_names = object
        .get("names")
        .and_then(Value::as_array)
        .filter(|names| !names.is_empty() && names.len() <= MAX_AXES)
        .ok_or_else(shape)?;
    let mut ranges: Vec<Range> = Vec::with_capacity(written_names.len());
    for axis in written_names {
        let axis = axis.as_object().ok_or_else(shape)?;
        let name = axis.get("name").and_then(Value::as_str).ok_or_else(shape)?;
        if ranges.iter().any(|r| r.name == name) {
            return Err(invalid(format!(
                "sample の names に `{name}` が2回あります"
            )));
        }
        let range = Range::of(name, axis).map_err(|_| {
            invalid(format!(
                "sample の `{name}` は {{\"name\", \"from\": 数, \"to\": from より大きい数, \"whole\": true か false, \"step\": 0より大きい数, \"scale\": \"linear\" か \"log\"}} です（whole・step・scale は省ける。whole は from・to が整数、log は from が0より大きいとき）"
            ))
        })?;
        ranges.push(range);
    }
    let names: Vec<String> = ranges.iter().map(|r| r.name.clone()).collect();
    let axes: Vec<Value> = ranges.iter().map(Range::canonical).collect();
    // `at`: the points as written, in place of the ones spread by `runs` and `seed`.
    if let Some(at) = object.get("at") {
        if object.contains_key("runs") || object.contains_key("seed") {
            return Err(invalid(
                "sample の at は runs・seed と同時に書けません（at は点を自分で書くとき、runs・seed は範囲にむらなく散らすとき）",
            ));
        }
        let rows = at
            .as_array()
            .filter(|rows| !rows.is_empty() && rows.len() <= MAX_SAMPLE_RUNS)
            .ok_or_else(shape)?;
        let mut points: Vec<Vec<Value>> = Vec::with_capacity(rows.len());
        for row in rows {
            let values = row
                .as_array()
                .filter(|values| values.len() == ranges.len())
                .ok_or_else(shape)?;
            for (value, range) in values.iter().zip(&ranges) {
                let number = value.as_f64().filter(|v| v.is_finite());
                if !number.is_some_and(|v| !range.is_whole() || v.fract() == 0.0) {
                    return Err(invalid(format!(
                        "sample の at の `{}` の値 {value} を読めません（数です。whole の名前は整数）",
                        range.name
                    )));
                }
            }
            if points.contains(values) {
                return Err(invalid(format!(
                    "sample の at に同じ点 {} が2回あります",
                    Value::Array(values.clone())
                )));
            }
            points.push(values.clone());
        }
        return Ok(Sampled {
            names,
            canonical: json!({"names": axes, "at": points}),
            points,
            ranges,
            seed: 1,
        });
    }
    let runs = object
        .get("runs")
        .and_then(Value::as_u64)
        .filter(|runs| (2..=MAX_SAMPLE_RUNS as u64).contains(runs))
        .ok_or_else(shape)? as usize;
    let seed = match object.get("seed") {
        None => 1,
        Some(seed) => seed.as_u64().ok_or_else(shape)?,
    };
    let sample = Sample { runs, seed };
    Ok(Sampled {
        names,
        points: sample.points(&ranges),
        canonical: json!({"names": axes, "runs": runs, "seed": seed}),
        ranges,
        seed,
    })
}

/// The trade rows by default, and at most, of one answer.
pub const DEFAULT_TRADE_ROWS: usize = 200;
pub const MAX_TRADE_ROWS: usize = 10_000;

/// Which trades `trade_list` lists, and in which order.
#[derive(Clone, Debug)]
pub struct TradeList {
    limit: usize,
    offset: usize,
    order: TradeOrder,
    descending: bool,
    /// Whether each sale says the terms of the Exit that were true when it was decided.
    exit_terms: bool,
    /// The columns of the rows: an expression of the Strategy's declarations read on the
    /// decision day of each trade, or folded over its holding days, by name.
    columns: Vec<ColumnSpec>,
}

/// The most columns of a `trade_list`.
pub const MAX_TRADE_COLUMNS: usize = 16;

/// A column of the trade rows (`trade_list.columns`).
#[derive(Clone, Debug)]
struct ColumnSpec {
    name: String,
    expression: String,
    over: Over,
    fold: ColumnFold,
}

/// The days a column reads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    /// The day the trade was decided (the Entry's day, before the buy at the next open).
    Decision,
    /// The sessions from the buy's fill to the final sale's fill (the period's last session
    /// while the trade is open), both included.
    Hold,
    /// The first `n` sessions from the buy's fill (the fill's session is the first).
    Sessions(usize),
}

/// How the days of a column are put in one value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ColumnFold {
    /// The value of the decision day.
    Value,
    /// Whether the condition held on some day (`null` if it did not and a day was unknown).
    Any,
    /// The days the condition held.
    Count,
    /// The first session (0 = the fill's) on which the condition held.
    FirstOffset,
}

impl ColumnSpec {
    fn canonical(&self) -> Value {
        json!({
            "expr": self.expression,
            "over": match self.over {
                Over::Decision => json!("decision"),
                Over::Hold => json!("hold"),
                Over::Sessions(n) => json!({"sessions": n}),
            },
            "as": match self.fold {
                ColumnFold::Value => "value",
                ColumnFold::Any => "any",
                ColumnFold::Count => "count",
                ColumnFold::FirstOffset => "first_offset",
            },
        })
    }
}

/// A column ready to run: its checked expression, and whether its values are a condition.
#[derive(Clone)]
struct ColumnRun {
    name: String,
    program: Program,
    over: Over,
    fold: ColumnFold,
    condition: bool,
}

/// What a trade's holding days said of a column.
#[derive(Clone, Copy, Default)]
struct DayFold {
    days: u64,
    true_days: u64,
    unknown_days: u64,
    first_true: Option<u64>,
    /// An unknown day came before the first true one: the first true day is then not known
    /// to be the first.
    unknown_before_first: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TradeOrder {
    BuyDate,
    Return,
    Days,
}

impl TradeOrder {
    fn name(self) -> &'static str {
        match self {
            TradeOrder::BuyDate => "buy_date",
            TradeOrder::Return => "return",
            TradeOrder::Days => "days",
        }
    }
}

/// The most instruments a day's Entries are cut to.
pub const MAX_TOP_K: usize = 1000;

/// `top_k`: each decision day only the `k` instruments with the highest Entry score among the
/// day's candidates (the Entry holds and nothing is held) are bought.
#[derive(Clone, Debug)]
pub struct TopK {
    k: usize,
}

/// How a day's candidates are cut to `k`: the highest scores (the lowest instrument ID among
/// equals).
#[derive(Clone, Copy, Debug)]
struct Pick {
    k: usize,
}

/// What cutting the candidates did over the days of a run.
#[derive(Default, Clone, Copy)]
struct PickCount {
    /// The days with at least one candidate, those with more than `k`, and among those the
    /// days where the cut falls between equal scores (the order of the instruments decided).
    days: u64,
    cut_days: u64,
    tie_days: u64,
    candidates: u64,
    picked: u64,
}

/// A checked `instruments` query.
#[derive(Clone, Debug)]
pub struct Instruments {
    /// The canonical query (every default written out) and its id (SHA-256 of its JSON).
    pub canonical: Value,
    pub id: String,
    /// The `portfolio` whose single window runs the trades.
    portfolio: portfolio::Portfolio,
    pub top: usize,
    /// Whether the Entry and the Exit are graded apart ([`crate::grade`]): asked for with
    /// `grade: true`, since it costs a good part of the run again.
    pub grade: bool,
    /// The Exit (or other) alternatives run on the same Entry, by name: one run each, in the
    /// portfolio's order. Empty: the strategy alone.
    pub variants: Vec<String>,
    /// The variant the others are paired with (the first by name when not given).
    baseline: usize,
    /// The points of `sample`, which are the variants (`p1`, `p2`, ...).
    pub sample: Option<Sampled>,
    /// What `auto` decided (the names, their ranges and what was left out), told with the
    /// answer: the query itself is the one written out with `sample`.
    pub auto: Option<Value>,
    /// `effects`: what each name of the `sample` does to one figure of the points.
    effects: Option<crate::fx_trial_effects::Effects>,
    /// `narrow`: stages of more points around the places of the `sample` that did best.
    narrow: Option<Narrow>,
    /// `hold`: the month (`YYYY-MM`) from which the trades are held back from the search.
    hold: Option<String>,
    /// Whether the points' `series` was asked for (with `hold` it is made all the same, to
    /// part the trades by).
    series_asked: bool,
    /// With `narrow`: the query as it was asked (`auto` written out as its `sample`), which
    /// a stage's query is made from; null otherwise.
    asked: Value,
    /// The list of the trades asked for with `trade_list`.
    pub trade_list: Option<TradeList>,
    /// The trades grouped and summed up, asked for with `trade_stats`.
    trade_stats: Option<TradeStats>,
    /// The columns of the trade rows (the list's and the table's, by name), and their
    /// expressions checked under each parameter set's declarations (indexed by the
    /// portfolio's sets, in the columns' order).
    columns: Vec<ColumnSpec>,
    column_programs: Vec<Vec<Program>>,
    /// Per parameter set, the saved Features (and their versions) the columns called.
    column_features: Vec<Vec<Value>>,
    /// The cut of each day's candidates to the best `k`.
    top_k: Option<TopK>,
    /// Buy once for each run of lit days, also while an earlier buy is held (the direct path
    /// only; docs/spec/qql.md).
    reentry: bool,
    /// The same Exit on a buy of every candidate on the days the strategy bought, weighted so
    /// that it is the mean over all the ways to pick the same number: no draw.
    expected: bool,
    /// With `expected`: the candidates the strategy held on a day are not among those it picks
    /// from (`{"exclude_held": true}`); otherwise every candidate counts, held or not.
    expected_exclude_held: bool,
    /// With `expected` or `population_baseline`: also their figures by month or by day
    /// ([`Series`]), for tests that need more points than the years.
    series: Option<Series>,
    /// The mean daily return of holding every instrument of the strategy's universe, and of
    /// the whole market, beside the strategy's own: see [`PopulationReturns`].
    population_baseline: bool,
    /// Whether the trades need the engine (a provider's fee table, the withheld tax or the
    /// query's own Settings): they are then a Preview's ([`run_in`]); otherwise they are
    /// followed instrument by instrument ([`direct`]).
    engine: bool,
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

impl Instruments {
    /// With `sample`: its points, and the most points the query may run (with every stage
    /// of `narrow`).
    pub fn sample_points(&self) -> Option<(usize, usize)> {
        let points = self.sample.as_ref()?.points.len();
        let later = self.narrow.map_or(0, |narrow| narrow.stages * narrow.runs);
        Some((points, points + later))
    }

    /// Whether the trades run in the engine (a Preview) rather than instrument by
    /// instrument.
    pub fn uses_engine(&self) -> bool {
        self.engine
    }
}

/// `ablate: "entry" | "exit"`: the variants that drop the arguments of the call one at a time,
/// beside the strategy as it is (`base`), as `variants` would write them.
fn ablations(
    role: &Value,
    strategy: Option<&Value>,
    resolve: &dyn Fn(&Value) -> Result<portfolio::Resolved, QqlError>,
) -> Result<Value, QqlError> {
    use qrp_strategy::script::{Call, lower};
    // `exit` covers both of the Exit's fields: what stops buying and what is read only while held.
    let calls: Vec<(Call, &str)> = match role.as_str() {
        Some("entry") => vec![(Call::Entry, "entry_drop")],
        Some("exit") => vec![
            (Call::Exit, "exit_drop"),
            (Call::ExitHeld, "exit_held_drop"),
        ],
        _ => {
            return Err(invalid(
                "ablate は \"entry\" か \"exit\" です（Selection は銘柄ごとの通しに入りません）",
            ));
        }
    };
    let strategy = strategy.ok_or_else(|| invalid("ablate には strategy が要ります"))?;
    let resolved = resolve(strategy)?;
    let Some(script) = resolved.source.get("script").and_then(Value::as_str) else {
        return Err(invalid("ablate は script の形のStrategyで使います"));
    };
    let lowered = lower(script).map_err(|e| QqlError::new(e.code, e.message))?;
    let chars: Vec<char> = script.chars().collect();
    let mut out = Map::new();
    out.insert("base".into(), json!({}));
    // The arguments that come to one condition once the variables are expanded drop to one
    // computation however many times they are written: the first of them stands for all.
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    let mut seen: Vec<String> = Vec::new();
    for argument in lowered
        .arguments
        .iter()
        .filter(|a| calls.iter().any(|(c, _)| *c == a.call))
    {
        let field = calls
            .iter()
            .find(|(c, _)| *c == argument.call)
            .map_or("", |(_, f)| *f);
        // The same text in the two calls is two conditions (one stops buying, one does not).
        let same = format!("{field}:{}", squeeze(&argument.expanded));
        if seen.contains(&same) {
            continue;
        }
        seen.push(same);
        let text = match &argument.name {
            Some(name) => name.clone(),
            None => chars[argument.span.start..argument.span.end]
                .iter()
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        };
        let mut name = format!("drop:{text}");
        let mut again = 2;
        while out.contains_key(&name) {
            name = format!("drop:{text}#{again}");
            again += 1;
        }
        out.insert(name, json!({ field: [text] }));
    }
    if out.len() == 1 {
        return Err(invalid(format!(
            "ablate: {}(…) に外せる条件の引数がありません",
            calls[0].0.name()
        )));
    }
    if out.len() > MAX_VARIANTS {
        return Err(invalid(format!(
            "ablate: 引数が{}個あり、variants の上限{MAX_VARIANTS}を超えます",
            out.len() - 1
        )));
    }
    Ok(Value::Object(out))
}

/// The definition's ranking and Selection taken away (the Selection is a layer of money and
/// slots, which `instruments` leaves out on the engine's path as on the direct one): what is
/// left is its Entry (the score with its threshold, and the Filter's condition) and Exit.
fn neutral(mut definition: Definition) -> Definition {
    definition.selection = None;
    definition
}

/// Checks an `instruments` query; `resolve` is [`portfolio::compile`]'s.
pub fn compile(
    query: &Value,
    resolve: &dyn Fn(&Value) -> Result<portfolio::Resolved, QqlError>,
) -> Result<Instruments, QqlError> {
    compile_with(query, resolve, &NoFeatures)
}

/// [`compile`] where the expressions of `trade_list.columns` may call the saved Features
/// `lookup` finds.
pub fn compile_with(
    query: &Value,
    resolve: &dyn Fn(&Value) -> Result<portfolio::Resolved, QqlError>,
    lookup: &dyn FeatureLookup,
) -> Result<Instruments, QqlError> {
    let Value::Object(map) = query else {
        return Err(invalid("問い合わせはJSONのobjectです"));
    };
    if let Some(unknown) = map.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(invalid(format!(
            "知らない項目 `{unknown}` があります（{}）",
            FIELDS.join(", ")
        )));
    }
    if map.get("kind") != Some(&json!("instruments")) {
        return Err(invalid("kind は \"instruments\" です"));
    }
    // `auto`: the names and their ranges are decided first, and the query is the one written
    // out with `sample`.
    if let Some(asked) = map.get("auto").filter(|v| !v.is_null()) {
        let (sample, decided) = auto_sample(asked, map, resolve)?;
        let mut written_out = map.clone();
        written_out.remove("auto");
        written_out.insert("sample".into(), sample);
        let mut instruments = compile_with(&Value::Object(written_out), resolve, lookup)?;
        instruments.auto = Some(decided);
        return Ok(instruments);
    }
    let top = match map.get("top") {
        None | Some(Value::Null) => DEFAULT_TOP,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_TOP as u64).contains(&n) => n as usize,
            _ => return Err(invalid(format!("top は1〜{MAX_TOP}の整数です"))),
        },
    };
    let grade = match map.get("grade") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("grade は真偽値です")),
    };
    let reentry = match map.get("reentry") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("reentry は真偽値です")),
    };
    // `true`, or an object (`{"exclude_held": bool}`; `{}` is `true`); `false` and null are none.
    let (expected, expected_exclude_held) = match map.get("expected") {
        None | Some(Value::Null) => (false, false),
        Some(Value::Bool(b)) => (*b, false),
        Some(Value::Object(o)) => {
            if let Some(key) = o.keys().find(|k| k.as_str() != "exclude_held") {
                return Err(invalid(format!(
                    "expected の項目 `{key}` はありません（exclude_held）"
                )));
            }
            let exclude = match o.get("exclude_held") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err(invalid("expected.exclude_held は真偽値です")),
            };
            (true, exclude)
        }
        Some(_) => return Err(invalid("expected は真偽値か {\"exclude_held\": true} です")),
    };
    let series = match map.get("series") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if t == "month" => Some(Series::Month),
        Some(Value::String(t)) if t == "day" => Some(Series::Day),
        Some(_) => return Err(invalid("series は \"month\" か \"day\" です")),
    };
    let population_baseline = match map.get("population_baseline") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("population_baseline は真偽値です")),
    };
    if series.is_some() && !expected && !population_baseline {
        return Err(invalid(
            "series は expected か population_baseline と使います（それらの差を月ごと・日ごとに返す項目です）",
        ));
    }

    let sample = match map.get("sample") {
        None | Some(Value::Null) => None,
        Some(written) => {
            if let Some(other) = ["variants", "ablate", "baseline"]
                .into_iter()
                .find(|k| map.get(*k).is_some_and(|v| !v.is_null()))
            {
                return Err(invalid(format!(
                    "sample は {other} と同時に使えません（sample が点ごとの variants を作ります）"
                )));
            }
            if !expected {
                return Err(invalid(
                    "sample は expected と使います（点ごとの成績を、同じ日に買える候補から無作為に買った期待値との差で並べます）",
                ));
            }
            if let Some(other) = [
                "grade",
                "trade_list",
                "trade_stats",
                "top_k",
                "population_baseline",
            ]
            .into_iter()
            .find(|k| {
                map.get(*k)
                    .is_some_and(|v| !v.is_null() && *v != json!(false))
            }) {
                return Err(invalid(format!(
                    "sample は {other} と使えません（点ごとの答えは expected の数字だけです。気になる点は parameters に書いて1本で問い合わせます）"
                )));
            }
            Some(sample_of(written)?)
        }
    };
    let effects = match map.get("effects") {
        None | Some(Value::Null) => None,
        Some(_) if sample.is_none() => {
            return Err(invalid(
                "effects は sample（か auto）と一緒に書きます（散らした点を名前の値で区切って読む数字です）",
            ));
        }
        Some(written) => Some(effects_of(written)?),
    };
    let narrow = match (map.get("narrow"), &sample) {
        (None | Some(Value::Null), _) => None,
        (Some(_), None) => {
            return Err(invalid(
                "narrow は sample（か auto）と一緒に書きます（散らした点の良かった所の周りへ点を足します）",
            ));
        }
        (Some(written), Some(sample)) => Some(narrow_of(written, sample.points.len())?),
    };
    let hold = match map.get("hold") {
        None | Some(Value::Null) => None,
        Some(_) if sample.is_none() => {
            return Err(invalid(
                "hold は sample（か auto）と一緒に書きます（散らした点を、探す月と確かめる月に分けて並べます）",
            ));
        }
        Some(written) => Some(hold_of(written)?),
    };
    if hold.is_some() {
        let by_wins = |by: usize| SAMPLE_SAID[by].starts_with("win_share");
        if effects.as_ref().is_some_and(|spec| by_wins(spec.by()))
            || narrow.as_ref().is_some_and(|spec| by_wins(spec.by()))
        {
            return Err(invalid(
                "hold と一緒のとき、effects・narrow の by は mean_return・return_per_day（と _difference）です（月ごとの表に勝ちの数がないため、win_share は月で分けられません）",
            ));
        }
    }
    let sampled_variants = sample.as_ref().map(|sample| {
        Value::Object(
            sample
                .points
                .iter()
                .enumerate()
                .map(|(at, values)| {
                    let parameters: Map<String, Value> = sample
                        .names
                        .iter()
                        .cloned()
                        .zip(values.iter().cloned())
                        .collect();
                    (sample.name(at), json!({"parameters": parameters}))
                })
                .collect(),
        )
    });
    let ablation = match map.get("ablate") {
        None | Some(Value::Null) => None,
        Some(role) => {
            if map.get("variants").is_some_and(|v| !v.is_null()) {
                return Err(invalid(
                    "ablate は variants と同時に使えません（ablate が variants を作ります）",
                ));
            }
            Some(ablations(role, map.get("strategy"), resolve)?)
        }
    };
    let (names, variant_axis) = match sampled_variants
        .as_ref()
        .or(ablation.as_ref())
        .or(map.get("variants"))
    {
        None | Some(Value::Null) => (Vec::new(), None),
        Some(Value::Object(patches)) if !patches.is_empty() => {
            if sample.is_none() && patches.len() > MAX_VARIANTS {
                return Err(invalid(format!("variants は{MAX_VARIANTS}通りまでです")));
            }
            for (name, patch) in patches {
                let Value::Object(patch) = patch else {
                    return Err(invalid(format!(
                        "variants の `{name}` は差し替えのobjectです（{}）",
                        VARIANT_FIELDS.join(", ")
                    )));
                };
                if let Some(other) = patch.keys().find(|k| !VARIANT_FIELDS.contains(&k.as_str())) {
                    return Err(invalid(format!(
                        "variants の `{name}` の `{other}` は差し替えられません（{}。枠・資金・Settings は銘柄ごとの通しに入りません）",
                        VARIANT_FIELDS.join(", ")
                    )));
                }
            }
            (
                patches.keys().cloned().collect::<Vec<_>>(),
                Some(json!([{"name": "variant", "patches": patches}])),
            )
        }
        Some(_) => {
            return Err(invalid(
                "variants は {名前: 差し替え} のobjectです（空にはできません）",
            ));
        }
    };
    let baseline = match map.get("baseline") {
        None | Some(Value::Null) => 0,
        Some(Value::String(name)) if variant_axis.is_some() => names
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| invalid(format!("baseline の `{name}` は variants にありません")))?,
        Some(_) => {
            return Err(invalid(
                "baseline は variants の名前（文字列）で、variants が要ります",
            ));
        }
    };
    let trade_list = match map.get("trade_list") {
        None | Some(Value::Null) => None,
        Some(value) => Some(trade_list_of(value)?),
    };
    // A `regime(condition)` key of the table is a hidden column of that condition.
    let (stats_value, regimes) = expand_regimes(map.get("trade_stats"))?;
    let stats_columns = match &stats_value {
        Some(Value::Object(stats)) => match stats.get("columns") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => columns_of(value)?,
        },
        _ => Vec::new(),
    };
    let mut columns: Vec<ColumnSpec> = trade_list
        .as_ref()
        .map(|list| list.columns.clone())
        .unwrap_or_default();
    for column in &stats_columns {
        match columns.iter().find(|c| c.name == column.name) {
            Some(same) if same.canonical() == column.canonical() => {}
            Some(_) => {
                return Err(invalid(format!(
                    "列 `{}` が trade_list と trade_stats で違う定義です",
                    column.name
                )));
            }
            None => columns.push(column.clone()),
        }
    }
    columns.sort_by(|a, b| a.name.cmp(&b.name));
    if columns.len() > MAX_TRADE_COLUMNS {
        return Err(invalid(format!(
            "trade_list と trade_stats の列は合わせて{MAX_TRADE_COLUMNS}個までです"
        )));
    }
    let trade_stats = match &stats_value {
        None | Some(Value::Null) => None,
        Some(value) => {
            let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
            let mut stats = trade_stats::parse(value, &names)?;
            stats.relabel(&regimes);
            Some(stats)
        }
    };
    let top_k = match map.get("top_k") {
        None | Some(Value::Null) => None,
        Some(value) => Some(top_k_of(value)?),
    };
    // The same checks as a `portfolio` of one window and one run (or of a run per variant).
    let mut inner = Map::new();
    for (name, value) in map {
        if ![
            "top",
            "kind",
            "settings",
            "grade",
            "variants",
            "ablate",
            "baseline",
            "trade_list",
            "trade_stats",
            "top_k",
            "reentry",
            "expected",
            "population_baseline",
            "series",
            "sample",
            "effects",
            "narrow",
            "hold",
        ]
        .contains(&name.as_str())
        {
            inner.insert(name.clone(), value.clone());
        }
    }
    if let Some(axis) = variant_axis {
        inner.insert("vary".into(), axis);
    }
    inner.insert("kind".into(), json!("portfolio"));
    inner.insert("initial_cash".into(), json!(CASH));
    let settings = match map.get("settings") {
        None | Some(Value::Null) => json!({
            "target_gross_budget_jpy": BUDGET,
            "minimum_purchasable_lots": 1,
        }),
        Some(s) => s.clone(),
    };
    inner.insert("settings".into(), settings);
    // The runs go one after another on their own lanes ([`run_in`]), so the sets are not
    // evaluated together and a sample's points are its bound, not the portfolio's sets'.
    let most_sets = MAX_SAMPLE_RUNS.max(portfolio::MAX_SETS);
    let portfolio = portfolio::compile_up_to(
        &Value::Object(inner),
        &|strategy| {
            resolve(strategy).map(|resolved| portfolio::Resolved {
                definition: neutral(resolved.definition),
                ..resolved
            })
        },
        most_sets,
    )?;
    let mut portfolio = portfolio;
    // A declared parameter the query leaves out is bound to its declared default (the screen's
    // trace and overview send none): the trades followed alone and the engine's (a fee table,
    // the withheld tax, Settings) then run the same values, where the engine's Preview would
    // refuse the binding. The canonical form keeps what was written.
    for set in &mut portfolio.sets {
        let declared = {
            let bound: Vec<(&str, qrp_dsl::ParamValue)> =
                set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
            qrp_strategy::Strategy::compile(&set.definition, &bound)
                .map(|strategy| {
                    strategy
                        .declared_parameters()
                        .into_iter()
                        .filter(|(name, _)| !set.values.iter().any(|(n, _)| n == name))
                        .map(|(name, default)| (name.to_owned(), default))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        set.values.extend(declared);
    }
    let (column_programs, column_features) = if columns.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        column_programs(&portfolio, &columns, lookup)?
    };
    // What `regime` groups by is a condition (true, false or unknown).
    for set in &column_programs {
        for (column, program) in columns.iter().zip(set) {
            if let Some((_, written)) = regimes.iter().find(|(name, _)| *name == column.name)
                && !matches!(program.output_type().kind, Kind::Condition)
            {
                return Err(invalid(format!(
                    "trade_stats の group_by `{written}` の式は条件（真・偽・不明）でなければなりません"
                )));
            }
        }
    }
    let mut canonical = json!({
        "kind": "instruments",
        "strategy": portfolio.canonical["strategy"],
        "parameters": portfolio.canonical["parameters"],
        "period": portfolio.canonical["period"],
        "commission_rate": portfolio.canonical["commission_rate"],
        "slippage_bps": portfolio.canonical["slippage_bps"],
        "top": top,
    });
    // Given Settings are part of the question (another budget or lot count is another answer),
    // so they are in the canonical form, which a re-run is built from. Omitted, the form is the old one.
    if !matches!(map.get("settings"), None | Some(Value::Null)) {
        canonical["settings"] = portfolio.canonical["settings"].clone();
    }
    for name in ["provider", "withholding_tax", "source"] {
        if let Some(v) = portfolio.canonical.get(name) {
            canonical[name] = v.clone();
        }
    }
    // Only when asked for, so that the id of every other query stays what it was.
    if grade {
        canonical["grade"] = json!(true);
    }
    // Likewise: false, omitted and null are one question.
    if reentry {
        canonical["reentry"] = json!(true);
    }
    if expected_exclude_held {
        canonical["expected"] = json!({"exclude_held": true});
    } else if expected {
        canonical["expected"] = json!(true);
    }
    if population_baseline {
        canonical["population_baseline"] = json!(true);
    }
    if let Some(series) = series {
        canonical["series"] = json!(series.name());
    }
    if let Some(role) = map.get("ablate").filter(|v| !v.is_null()) {
        canonical["ablate"] = role.clone();
    }
    if let Some(variants) = map.get("variants").filter(|v| !v.is_null()) {
        canonical["variants"] = variants.clone();
    }
    if let Some(sample) = &sample {
        canonical["sample"] = sample.canonical.clone();
    }
    if let Some(effects) = &effects {
        canonical["effects"] = effects.canonical(&SAMPLE_SAID);
    }
    if let Some(narrow) = &narrow {
        canonical["narrow"] = narrow.canonical(&SAMPLE_SAID);
    }
    if let Some(from) = &hold {
        // Both sides have a month of the period.
        let (first, last) = (portfolio.from.to_string(), portfolio.to.to_string());
        if from.as_str() <= &first[..7] || from.as_str() > &last[..7] {
            return Err(invalid(format!(
                "hold の from {from} は、期間（{first}〜{last}）の2か月目から最後の月までの月です（探す月と確かめる月の両方が要ります）"
            )));
        }
        canonical["hold"] = json!({"from": from});
    }
    if !names.is_empty()
        && let Some(Value::String(name)) = map.get("baseline")
    {
        canonical["baseline"] = json!(name);
    }
    if let Some(list) = &trade_list {
        canonical["trade_list"] = list.canonical();
    }
    if let Some(stats) = &trade_stats {
        canonical["trade_stats"] = stats.canonical().clone();
        // The table's own columns (the list's are in the list).
        // (A `regime(...)` key's hidden column is written by the key.)
        let own: Vec<&ColumnSpec> = stats_columns
            .iter()
            .filter(|c| !regimes.iter().any(|(name, _)| *name == c.name))
            .collect();
        if !own.is_empty() {
            canonical["trade_stats"]["columns"] = Value::Object(
                own.iter()
                    .map(|c| (c.name.clone(), c.canonical()))
                    .collect(),
            );
        }
    }
    if let Some(top_k) = &top_k {
        canonical["top_k"] = json!({"k": top_k.k});
    }
    // The id names what decides the answer, as a `portfolio`'s does: the portfolio's own id
    // (the Entry and Exit as the DSL's canonical forms, the parameters, the period, the costs,
    // the Settings given, the variants' names), and what the answer is made of. Not the
    // definition as it was written (comments, spaces, how a variable is split), nor the saved
    // version it was read from: the same question is the same id. `canonical` stays the form a
    // re-run is built from (docs/spec/qql.md).
    let mut identity = json!({
        "kind": "instruments",
        "portfolio": portfolio.id,
        "top": top,
    });
    if grade {
        identity["grade"] = json!(true);
    }
    if reentry {
        identity["reentry"] = json!(true);
    }
    if !names.is_empty() {
        identity["baseline"] = json!(names[baseline]);
    }
    for name in [
        "trade_list",
        "trade_stats",
        "top_k",
        "expected",
        "population_baseline",
        "series",
        "sample",
        "effects",
        "narrow",
        "hold",
    ] {
        if let Some(v) = canonical.get(name) {
            identity[name] = v.clone();
        }
    }
    let id = hex(&Sha256::digest(identity.to_string().as_bytes()));
    let engine = portfolio.provider != Provider::Rate
        || portfolio.costs.withholding_tax
        || !matches!(map.get("settings"), None | Some(Value::Null));
    if engine && reentry {
        return Err(invalid(
            "reentry は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路はエンジンの約定から作り、1銘柄1ポジションです）",
        ));
    }
    if expected_exclude_held && reentry {
        return Err(invalid(
            "expected.exclude_held は reentry と使えません（reentry は保有中でも重ねて買うので、保有中の候補を外す基準がありません）",
        ));
    }
    if expected {
        if engine {
            return Err(invalid(
                "expected は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路は取引を銘柄ごとに追わないため、全候補の買いを同じ売りで追えません）",
            ));
        }
        if let Some(stats) = &trade_stats
            && let Some(label) = stats.outcome_key()
        {
            return Err(invalid(format!(
                "expected があるとき trade_stats の group_by に取引の結果（return・sessions・max_drawdown・max_runup・max_close_drawdown の区切り）は使えません（`{label}`。結果で分けると戦略と期待値で群の意味が変わり、差が比べられません）。判断日の値（columns）・buy_year・buy_month・instrument_id で分けてください"
            )));
        }
    }
    if population_baseline && engine {
        return Err(invalid(
            "population_baseline は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路は戦略の取引を銘柄ごとに追わないため、取引の集計を作れません）",
        ));
    }
    if engine && top_k.is_some() {
        return Err(invalid(
            "top_k は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路は取引を銘柄ごとに追わず、エンジンの約定から作るため、日ごとの候補をまだ選べません）",
        ));
    }
    if engine && trade_stats.is_some() {
        return Err(invalid(
            "trade_stats は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路は取引を銘柄ごとに追わないため、取引の集計はまだ出せません）",
        ));
    }
    if engine && trade_list.is_some() {
        return Err(invalid(
            "trade_list は手数料表・源泉の税・settings を与えない問い合わせで使えます（その経路は取引を銘柄ごとに追わず、エンジンの約定から作るため、取引の行はまだ出せません）",
        ));
    }
    Ok(Instruments {
        canonical,
        id,
        portfolio,
        top,
        grade,
        variants: names,
        baseline,
        sample,
        auto: None,
        effects,
        asked: if narrow.is_some() {
            query.clone()
        } else {
            Value::Null
        },
        narrow,
        series_asked: series.is_some(),
        trade_list,
        trade_stats,
        columns,
        column_programs,
        column_features,
        top_k,
        reentry,
        expected,
        expected_exclude_held,
        // The trades are parted by the month of their fill day.
        series: series.or(hold.as_ref().map(|_| Series::Month)),
        hold,
        population_baseline,
        engine,
    })
}

/// The columns' expressions checked under the declarations and parameters of each of the
/// portfolio's sets.
/// Per parameter set, the columns' programs and the saved Features they called.
type ColumnPrograms = (Vec<Vec<Program>>, Vec<Vec<Value>>);

fn column_programs(
    p: &portfolio::Portfolio,
    columns: &[ColumnSpec],
    lookup: &dyn FeatureLookup,
) -> Result<ColumnPrograms, QqlError> {
    let mut out = Vec::new();
    let mut features = Vec::new();
    for set in &p.sets {
        let mut used: Vec<Value> = Vec::new();
        let parameters: Vec<(&str, qrp_dsl::ParamValue)> =
            set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        let mut programs = Vec::new();
        for column in columns {
            let bad = |message: String| {
                invalid(format!(
                    "trade_list の columns `{}`: {message}",
                    column.name
                ))
            };
            let (program, calls) = set
                .definition
                .compile_expression(&column.expression, &parameters, lookup)
                .map_err(|found| {
                    let first = &found[0];
                    QqlError::new(
                        first.code,
                        format!("trade_list の columns `{}`: {}", column.name, first.message),
                    )
                })?;
            let ty = program.output_type();
            if ty.scope != Some(Scope::Instrument) {
                return Err(bad(format!(
                    "式は銘柄ごとの系列でなければなりません（{ty}）"
                )));
            }
            let condition = matches!(ty.kind, Kind::Condition);
            if !condition && !matches!(ty.kind, Kind::Number(_)) {
                return Err(bad(format!("式は数か条件でなければなりません（{ty}）")));
            }
            if column.fold != ColumnFold::Value && !condition {
                return Err(bad(format!(
                    "保有中を畳む列（as: any・count・first_offset）の式は条件でなければなりません（{ty}）"
                )));
            }
            for call in &calls {
                let call = json!({"name": call.name, "feature_id": call.feature_id, "version": call.version});
                if !used.contains(&call) {
                    used.push(call);
                }
            }
            programs.push(program);
        }
        out.push(programs);
        features.push(used);
    }
    Ok((out, features))
}

/// The columns of the run `run` of `instruments`, ready to be evaluated.
fn columns_of_run(instruments: &Instruments, run: usize) -> Vec<ColumnRun> {
    let Some(programs) = instruments
        .column_programs
        .get(instruments.portfolio.runs[run].set)
    else {
        return Vec::new();
    };
    instruments
        .columns
        .iter()
        .zip(programs)
        .map(|(column, program)| ColumnRun {
            name: column.name.clone(),
            condition: matches!(program.output_type().kind, Kind::Condition),
            program: program.clone(),
            over: column.over,
            fold: column.fold,
        })
        .collect()
}

impl TradeList {
    /// The list as the canonical query writes it (every default written out).
    fn canonical(&self) -> Value {
        let mut out = json!({
            "limit": self.limit,
            "offset": self.offset,
            "order_by": format!(
                "{}{}",
                self.order.name(),
                if self.descending { " desc" } else { "" }
            ),
            "exit_terms": self.exit_terms,
        });
        // Only when given, so that the id of a list without columns stays what it was.
        if !self.columns.is_empty() {
            out["columns"] = Value::Object(
                self.columns
                    .iter()
                    .map(|c| (c.name.clone(), c.canonical()))
                    .collect(),
            );
        }
        out
    }
}

/// The expanded `trade_stats` and the (hidden column, key as written) pairs of its regimes.
type Expanded = (Option<Value>, Vec<(String, String)>);

/// The `trade_stats` with each `regime(condition)` of its `group_by` replaced by the name of a
/// hidden column of that condition (`columns` gets it), and the pairs (hidden name, the key as
/// written). The name is of the condition's text, so that the same text is the same column.
fn expand_regimes(stats: Option<&Value>) -> Result<Expanded, QqlError> {
    let Some(Value::Object(map)) = stats else {
        return Ok((stats.cloned(), Vec::new()));
    };
    let Some(Value::Array(keys)) = map.get("group_by") else {
        return Ok((stats.cloned(), Vec::new()));
    };
    let mut out = map.clone();
    let mut columns = match map.get("columns") {
        Some(Value::Object(columns)) => columns.clone(),
        _ => Map::new(),
    };
    let mut regimes = Vec::new();
    let mut replaced = Vec::new();
    for key in keys {
        let inner = key
            .as_str()
            .map(str::trim)
            .and_then(|text| text.strip_prefix("regime("))
            .and_then(|rest| rest.strip_suffix(')'))
            .map(str::trim);
        let Some(inner) = inner else {
            replaced.push(key.clone());
            continue;
        };
        if inner.is_empty() {
            return Err(invalid(
                "trade_stats の group_by の `regime()` に条件式がありません",
            ));
        }
        let name = format!("regime_{}", &hex(&Sha256::digest(inner.as_bytes()))[..10]);
        columns.insert(name.clone(), json!(inner));
        regimes.push((name.clone(), format!("regime({inner})")));
        replaced.push(json!(name));
    }
    if regimes.is_empty() {
        return Ok((stats.cloned(), regimes));
    }
    out.insert("group_by".into(), Value::Array(replaced));
    out.insert("columns".into(), Value::Object(columns));
    Ok((Some(Value::Object(out)), regimes))
}

/// Checks `top_k`: `{k}`.
fn top_k_of(value: &Value) -> Result<TopK, QqlError> {
    let bad = |what: &str| invalid(format!("top_k の{what}"));
    let Value::Object(map) = value else {
        return Err(bad(" 形は {\"k\"} のobjectです"));
    };
    if let Some(unknown) = map.keys().find(|k| k.as_str() != "k") {
        return Err(bad(&format!(" `{unknown}` は知らない項目です（k）")));
    }
    let k = match map.get("k").and_then(Value::as_u64) {
        Some(n) if (1..=MAX_TOP_K as u64).contains(&n) => n as usize,
        _ => return Err(bad(&format!(" k は1〜{MAX_TOP_K}の整数です"))),
    };
    Ok(TopK { k })
}

/// Checks `trade_list`: `{limit?, offset?, order_by?, exit_terms?}`.
fn trade_list_of(value: &Value) -> Result<TradeList, QqlError> {
    let bad = |what: &str| invalid(format!("trade_list の{what}"));
    let Value::Object(map) = value else {
        return Err(bad(
            " 形は {\"limit\"?, \"offset\"?, \"order_by\"?, \"exit_terms\"?, \"columns\"?} のobjectです",
        ));
    };
    if let Some(unknown) = map
        .keys()
        .find(|k| !["limit", "offset", "order_by", "exit_terms", "columns"].contains(&k.as_str()))
    {
        return Err(bad(&format!(
            " `{unknown}` は知らない項目です（limit, offset, order_by, exit_terms, columns）"
        )));
    }
    let limit = match map.get("limit") {
        None | Some(Value::Null) => DEFAULT_TRADE_ROWS,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_TRADE_ROWS as u64).contains(&n) => n as usize,
            _ => return Err(bad(&format!(" limit は1〜{MAX_TRADE_ROWS}の整数です"))),
        },
    };
    let offset = match map.get("offset") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .map(|n| n as usize)
            .ok_or_else(|| bad(" offset は0以上の整数です"))?,
    };
    let (order, descending) = match map.get("order_by") {
        None | Some(Value::Null) => (TradeOrder::BuyDate, false),
        Some(Value::String(text)) => {
            let mut parts = text.split_whitespace();
            let order = match parts.next() {
                Some("buy_date") => TradeOrder::BuyDate,
                Some("return") => TradeOrder::Return,
                Some("days") => TradeOrder::Days,
                _ => {
                    return Err(bad(
                        " order_by は buy_date, return, days のどれか（後ろに desc）です",
                    ));
                }
            };
            let descending = match parts.next() {
                None | Some("asc") => false,
                Some("desc") => true,
                _ => return Err(bad(" order_by の向きは desc か asc です")),
            };
            if parts.next().is_some() {
                return Err(bad(" order_by は「名前 desc」の形です"));
            }
            (order, descending)
        }
        Some(_) => return Err(bad(" order_by は文字列です")),
    };
    let exit_terms = match map.get("exit_terms") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(" exit_terms は真偽値です")),
    };
    let columns = match map.get("columns") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => columns_of(value)?,
    };
    Ok(TradeList {
        limit,
        offset,
        order,
        descending,
        exit_terms,
        columns,
    })
}

/// Checks `trade_list.columns`: `{name: expression}` (the value on the decision day) or
/// `{name: {"expr", "over"?, "as"?}}`, by name.
fn columns_of(value: &Value) -> Result<Vec<ColumnSpec>, QqlError> {
    let bad = |what: &str| invalid(format!("trade_list の columns の{what}"));
    let Value::Object(map) = value else {
        return Err(bad(
            " 形は {名前: 式} か {名前: {\"expr\", \"over\"?, \"as\"?}} のobjectです",
        ));
    };
    if map.len() > MAX_TRADE_COLUMNS {
        return Err(bad(&format!(" 列は{MAX_TRADE_COLUMNS}個までです")));
    }
    let mut out = Vec::new();
    for (name, spec) in map {
        let mut chars = name.chars();
        let named = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !named {
            return Err(bad(&format!(
                " 名前 `{name}` は英数字と `_` です（先頭は英字か `_`）"
            )));
        }
        let (expression, over, fold) = match spec {
            Value::String(text) => (text.as_str(), None, None),
            Value::Object(parts) => {
                if let Some(unknown) = parts
                    .keys()
                    .find(|k| !["expr", "over", "as"].contains(&k.as_str()))
                {
                    return Err(bad(&format!(
                        " `{name}` の `{unknown}` は知らない項目です（expr, over, as）"
                    )));
                }
                let Some(Value::String(text)) = parts.get("expr") else {
                    return Err(bad(&format!(" `{name}` の expr は式の文字列です")));
                };
                (text.as_str(), parts.get("over"), parts.get("as"))
            }
            _ => {
                return Err(bad(&format!(
                    " `{name}` は式の文字列か {{\"expr\", ...}} のobjectです"
                )));
            }
        };
        if expression.trim().is_empty() {
            return Err(bad(&format!(" `{name}` の式が空です")));
        }
        let over = match over {
            None | Some(Value::Null) => Over::Decision,
            Some(Value::String(t)) if t == "decision" => Over::Decision,
            Some(Value::String(t)) if t == "hold" => Over::Hold,
            Some(Value::Object(m))
                if m.len() == 1 && m.get("sessions").and_then(Value::as_u64).is_some() =>
            {
                match m["sessions"].as_u64() {
                    Some(n) if (1..=10_000).contains(&n) => Over::Sessions(n as usize),
                    _ => {
                        return Err(bad(&format!(
                            " `{name}` の over の sessions は1〜10000の整数です"
                        )));
                    }
                }
            }
            Some(_) => {
                return Err(bad(&format!(
                    " `{name}` の over は \"decision\"・\"hold\"・{{\"sessions\": n}} のどれかです"
                )));
            }
        };
        let fold = match (over, fold) {
            (Over::Decision, None | Some(Value::Null)) => ColumnFold::Value,
            (Over::Decision, Some(Value::String(t))) if t == "value" => ColumnFold::Value,
            (Over::Decision, Some(_)) => {
                return Err(bad(&format!(
                    " `{name}` は判断日の値なので as は付けません（保有中を畳むには over を hold か sessions にします）"
                )));
            }
            (_, None | Some(Value::Null)) => ColumnFold::Any,
            (_, Some(Value::String(t))) => match t.as_str() {
                "any" => ColumnFold::Any,
                "count" => ColumnFold::Count,
                "first_offset" => ColumnFold::FirstOffset,
                _ => {
                    return Err(bad(&format!(
                        " `{name}` の as は any・count・first_offset のどれかです"
                    )));
                }
            },
            (_, Some(_)) => return Err(bad(&format!(" `{name}` の as は文字列です"))),
        };
        out.push(ColumnSpec {
            name: name.clone(),
            expression: expression.trim().to_owned(),
            over,
            fold,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// An instrument's first trade: what it returned (a multiple of its cost) and the buy it began
/// with.
struct FirstTrade {
    multiple: f64,
    date: String,
    price: f64,
    /// The final sale of the trade: its fill day and adjusted open (`None`: still held at
    /// the period's end, or not known on the engine's path).
    sale: Option<(String, f64)>,
}

/// What one instrument's fills came to.
#[derive(Default)]
struct Account {
    trades: usize,
    first_price: f64,
    first_date: String,
    /// The product of the closed cycles' returns.
    growth: f64,
    /// The open cycle: what its BUYs cost and its SELLs gave so far.
    outlay: f64,
    proceeds: f64,
    holding: bool,
    /// The days held, `[from, to)` by fill day (`to` empty: still held), per cycle.
    held: Vec<(Date, Option<Date>)>,
    /// What the first trade returned as a multiple of its cost (the open one at its value).
    first: Option<f64>,
    /// The first trade's final sale (the direct path only): its fill day and the adjusted open
    /// it filled at; `None` while the trade is open.
    first_sale: Option<(String, f64)>,
}

impl Account {
    fn close(&mut self) {
        if self.holding && self.outlay > 0.0 {
            self.growth *= self.proceeds / self.outlay;
            if self.trades == 1 {
                self.first = Some(self.proceeds / self.outlay);
            }
        }
        self.holding = false;
    }

    /// Cash the open cycle got without a fill (a conversion's fraction, a delisted holding's
    /// settlement); `ends`: the position is gone with it, and the cycle closes on `day`.
    fn cash(&mut self, amount: f64, ends: bool, day: &str) {
        if !self.holding {
            return;
        }
        self.proceeds += amount;
        if ends {
            if let Some(last) = self.held.last_mut() {
                last.1 = Date::parse(day);
            }
            self.close();
        }
    }

    /// `exit_all`: the fill is a SELL of the rest of the holding.
    fn fill(&mut self, fill: &FillRow, exit_all: bool) {
        let day = fill.fill_time.get(..10).unwrap_or_default().to_owned();
        let day_date = Date::parse(&day).unwrap_or(Date(0));
        let amount = fill.quantity.unsigned_abs() as f64 * fill.price;
        if fill.quantity > 0 {
            if !self.holding {
                if self.trades == 0 {
                    self.growth = 1.0;
                    self.first_price = fill.price;
                    self.first_date = day.clone();
                }
                self.trades += 1;
                self.holding = true;
                self.outlay = 0.0;
                self.proceeds = 0.0;
                self.held.push((day_date, None));
            }
            self.outlay += amount + fill.cost;
        } else {
            self.proceeds += amount - fill.cost;
            if exit_all {
                if let Some(last) = self.held.last_mut() {
                    last.1 = Some(day_date);
                }
                self.close();
            }
        }
    }

    /// Whether the instrument was held at the close of `day` (bought on or before it, not
    /// sold at an open on or before it).
    fn held_on(&self, day: Date) -> bool {
        self.held
            .iter()
            .any(|&(from, to)| from <= day && to.is_none_or(|to| to > day))
    }
}

/// The Strategy screen's overview: [`run`]'s result (of a query without the engine) and what
/// to compare it with: buying and holding every instrument.
pub fn overview(view: &mut View, instruments: &Instruments) -> Result<Value, QqlError> {
    let p = &instruments.portfolio;
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < p.from);
    let end = calendar.partition_point(|d| *d <= p.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に観測市場日がありません",
        ));
    }
    let (from, to) = (calendar[first], calendar[end - 1]);
    let (accounts, peaks, followed) = direct::<false>(
        view,
        p,
        from,
        to,
        None,
        Follow::Own,
        TraceOptions {
            grade: instruments.grade,
            reentry: instruments.reentry,
            ..TraceOptions::default()
        },
    )?;
    // The instruments with a buy in the period, counted as `summarize` counts `traded`: the
    // screen steps through these (前・次・ランダム), so none of them opens empty.
    let mut entered: Vec<&str> = peaks
        .iter()
        .filter(|peak| accounts.contains_key(peak.id.as_str()))
        .map(|peak| peak.id.as_str())
        .collect();
    entered.sort_unstable();
    let entered = json!(entered);
    let entries = instruments
        .reentry
        .then(|| entries_json(&followed, &accounts));
    let mut result = summarize(instruments, from, to, accounts, peaks)?;
    result["entered"] = entered;
    if let Some(entries) = entries {
        result["entries"] = entries;
    }
    if let Some(grade) = &followed.grade {
        result["grade"] = grade.json(instruments.top);
    }
    let compare = json!({
        "hold": {
            "instruments": followed.holds.len(),
            "above_1": share(followed.holds.iter().filter(|v| **v > 1.0).count(), followed.holds.len()),
            "distribution": distribution(&followed.holds),
        },
    });
    result["compare"] = compare;
    Ok(result)
}

/// Whether an order is stopped by a price limit at this open (quantity-engine.md §4.2a): the
/// session is a single price (`[open, high, low, close]`, adjusted, all equal) at or beyond
/// the upper limit of the base price for a BUY, at or below the lower limit for a SELL. The
/// base is the instrument's last adjusted close restated to the open's share basis (the
/// ratio of its unadjusted open to its adjusted open); `raw_open` is the unadjusted open.
pub(crate) fn stuck_at_limit(buy: bool, last_close: f64, bar: [f64; 4], raw_open: f64) -> bool {
    let [open, high, low, close] = bar;
    if !(open == high && high == low && low == close) {
        return false;
    }
    qrp_engine::stuck_at_price_limit(buy, last_close * (raw_open / open), raw_open)
}

/// The window budget of each of the runs side by side: one run's own budget (`own`) and
/// what the pool spared for the `helpers` beside it (`spare`), shared evenly, and never more
/// than one run's own.
fn lane_window_bytes(own: usize, spare: u64, helpers: usize) -> usize {
    let spare = usize::try_from(spare).unwrap_or(usize::MAX);
    (own.saturating_add(spare) / (helpers + 1)).clamp(1, own.max(1))
}

/// The held positions whose Exit is decided at a time ([`direct`]).
const DECIDE_BLOCK: usize = 512;

/// What a run of a `sample` tells while it goes ([`run_watched`]).
pub enum Told<'a> {
    /// The points of a stage begin (stage 0: the sample's own; later: a stage of `narrow`).
    Stage {
        stage: usize,
        /// The points of this stage.
        points: usize,
        /// The points of the stages before it, and the most the stages after it may add.
        before: usize,
        later: usize,
        /// What a point evaluates the Strategy over: the instruments of the view and the
        /// sessions of the period.
        instruments: usize,
        sessions: usize,
    },
    /// A point is done: what the answer says of it (`name`, `stage`, `values`, the
    /// figures; never its `series`). The points of a stage end in no fixed order.
    Point(&'a Value),
}

/// Who watches a run of a `sample`: told from the threads the points run on, and asked
/// whether to stop (the points not begun yet are then not run, and the run is
/// `QQL_CANCELLED`).
pub struct Watch<'a> {
    pub tell: &'a (dyn Fn(Told<'_>) + Sync),
    pub stop: &'a AtomicBool,
}

/// A stage of a watched run.
#[derive(Clone, Copy)]
struct Watched<'a> {
    watch: &'a Watch<'a>,
    stage: usize,
    before: usize,
    later: usize,
}

/// Runs `instruments` over `view`, in `scratch`, a directory owned by this run and emptied
/// afterwards.
pub fn run(view: &mut View, instruments: &Instruments, scratch: &Path) -> Result<Value, QqlError> {
    run_with(view, instruments, scratch, &|_| {
        Err(QqlError::new(
            "QQL_INTERNAL",
            "narrow の段の問い合わせを組み直す手立てが渡されていません",
        ))
    })
}

/// [`run`] of a query that may have `narrow`: `again` checks the query of a stage (the
/// query asked with the stage's points as its `sample`) as [`compile_with`] checked the
/// first, with the same Strategies and Features.
pub fn run_with(
    view: &mut View,
    instruments: &Instruments,
    scratch: &Path,
    again: &dyn Fn(&Value) -> Result<Instruments, QqlError>,
) -> Result<Value, QqlError> {
    run_watched(view, instruments, scratch, again, None)
}

/// [`run_with`], telling `watch` of the points of a `sample` as they go. The answer is the
/// same with and without it.
pub fn run_watched(
    view: &mut View,
    instruments: &Instruments,
    scratch: &Path,
    again: &dyn Fn(&Value) -> Result<Instruments, QqlError>,
    watch: Option<&Watch<'_>>,
) -> Result<Value, QqlError> {
    let result = run_all(view, instruments, scratch, again, watch);
    let _ = fs::remove_dir_all(scratch);
    result
}

fn run_all(
    view: &View,
    instruments: &Instruments,
    scratch: &Path,
    again: &dyn Fn(&Value) -> Result<Instruments, QqlError>,
    watch: Option<&Watch<'_>>,
) -> Result<Value, QqlError> {
    let first = watch.map(|watch| Watched {
        watch,
        stage: 0,
        before: 0,
        later: instruments
            .narrow
            .as_ref()
            .map_or(0, |narrow| narrow.stages * narrow.runs),
    });
    let mut out = run_in(view, instruments, scratch, first)?;
    let Some(sample) = &instruments.sample else {
        return Ok(out);
    };
    // Read from the sample's own points, before a stage adds any: the points of the stages
    // are not spread over the ranges, and a part's middle would lean to where they are.
    let effects = instruments
        .effects
        .as_ref()
        .map(|spec| sample_effects(spec, sample, &instruments.id, &out["sample"]));
    if let Some(narrow) = &instruments.narrow {
        narrow_stages(
            view,
            instruments,
            (sample, narrow),
            scratch,
            again,
            watch,
            &mut out,
        )?;
    }
    if let Some(effects) = effects {
        out["effects"] = effects;
    }
    if let Some(from) = &instruments.hold {
        out["hold"] = hold_json(from, &out);
    }
    if let Some(decided) = &instruments.auto {
        out["auto"] = decided.clone();
    }
    Ok(out)
}

/// A point of a stage of `narrow` as the answer names it: `s<stage>-<its name in the stage>`.
fn in_stage(point: &mut Value, stage: usize) {
    point["name"] = json!(format!(
        "s{stage}-{}",
        point["name"].as_str().unwrap_or_default()
    ));
    point["stage"] = json!(stage);
}

fn run_in(
    view: &View,
    instruments: &Instruments,
    scratch: &Path,
    watched: Option<Watched<'_>>,
) -> Result<Value, QqlError> {
    let p = &instruments.portfolio;
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < p.from);
    let end = calendar.partition_point(|d| *d <= p.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に観測市場日がありません",
        ));
    }
    let (from, to) = (calendar[first], calendar[end - 1]);
    if instruments.variants.is_empty() {
        return run_one(view, instruments, 0, from, to, scratch).map(|(result, _)| result);
    }
    // The alternatives each followed alone over the same period, then paired: an instrument's
    // first trades are paired only when both bought on the same day at the same price (nothing is
    // held before it, so the buy is the Entry's alone; where a variant changed the Entry the
    // buys may differ, and such an instrument is left out and counted in `unpaired`), so what
    // differs between the two is the Exit's alone.
    //
    // The alternatives run on the job's free rooms too, one on a thread, as many beside the
    // first as the process's memory has room for. Each has a window budget of its own where
    // the memory left after them has room for it (up to one run's); what is short of that
    // they share (shorter windows each, the same values: a shorter window repeats the
    // warm-up of the history functions more often, so it costs time, not values). A run
    // after one that failed is not started, and the error is the first failing run's, as one
    // after another.
    let runs = instruments.variants.len();
    let each = view.instrument_ids().count() as u64 * VARIANT_BYTES_PER_INSTRUMENT;
    let mut reserved = qrp_data::memory::reserve(each, runs - 1);
    let helpers = schedule::lanes(reserved.len());
    reserved.truncate(helpers.len());
    let own = view.window_bytes();
    let spare = qrp_data::memory::reserve_up_to((own * helpers.len()) as u64);
    let budget = lane_window_bytes(own, spare.as_ref().map_or(0, |s| s.bytes()), helpers.len());
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(usize::MAX));
    type One = Result<(Value, HashMap<String, FirstTrade>), QqlError>;
    let done: Vec<Mutex<Option<One>>> = (0..runs).map(|_| Mutex::new(None)).collect();
    // A watched `sample`: its stage is told before its points, each point as it ends.
    let watched = watched.zip(instruments.sample.as_ref());
    let stopped = || watched.is_some_and(|(w, _)| w.watch.stop.load(Ordering::Relaxed));
    if let Some((w, _)) = watched {
        (w.watch.tell)(Told::Stage {
            stage: w.stage,
            points: runs,
            before: w.before,
            later: w.later,
            instruments: view.instrument_ids().count(),
            sessions: end - first,
        });
    }
    let work = || {
        qrp_data::with_window_bytes(budget, || {
            loop {
                if stopped() {
                    break;
                }
                let run = next.fetch_add(1, Ordering::Relaxed);
                if run >= runs || run > failed.load(Ordering::Relaxed) {
                    break;
                }
                let sub = scratch.join(format!("variant-{run}"));
                let one = run_one(view, instruments, run, from, to, &sub);
                let _ = fs::remove_dir_all(&sub);
                if one.is_err() {
                    failed.fetch_min(run, Ordering::Relaxed);
                }
                if let (Some((w, sample)), Ok((result, _))) = (watched, &one) {
                    let name = &instruments.variants[run];
                    let mut point = point_json(sample, instruments, name, result, false);
                    if w.stage == 0 {
                        point["stage"] = json!(0);
                    } else {
                        in_stage(&mut point, w.stage);
                    }
                    (w.watch.tell)(Told::Point(&point));
                }
                // A point of a sample is kept as its figures: the run's whole result (and
                // its first trades, which only paired variants read) is let go here, so
                // that many points hold little.
                let one = match (&instruments.sample, one) {
                    (Some(sample), Ok((result, _))) => {
                        let name = &instruments.variants[run];
                        let asked = instruments.series_asked;
                        let point = point_json(sample, instruments, name, &result, asked);
                        Ok((point, HashMap::new()))
                    }
                    (_, one) => one,
                };
                *done[run].lock().unwrap_or_else(|e| e.into_inner()) = Some(one);
            }
        })
    };
    std::thread::scope(|scope| {
        for helper in helpers {
            let work = &work;
            scope.spawn(move || helper.run(work));
        }
        work();
    });
    drop((reserved, spare));
    if stopped() {
        // Asked to stop: the points not begun were not run, and no answer is made of the rest.
        return Err(QqlError::new(
            "QQL_CANCELLED",
            "途中で止めました（止める指示があったので、残りの点は流していません）",
        ));
    }
    let mut results: Vec<(Value, HashMap<String, FirstTrade>)> = Vec::new();
    for one in done {
        match one.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(one) => results.push(one?),
            None => unreachable!("a run before the first failing one is done"),
        }
    }
    if let Some(sample) = &instruments.sample {
        return Ok(sample_json(sample, from, to, results));
    }
    let base = &results[instruments.baseline].1;
    let mut paired = Vec::new();
    for (run, (_, firsts)) in results.iter().enumerate() {
        if run == instruments.baseline {
            continue;
        }
        let same_buy = |id: &String, v: &FirstTrade| {
            base.get(id)
                .filter(|b| b.date == v.date && b.price.to_bits() == v.price.to_bits())
                .map(|b| (v.multiple, b.multiple))
        };
        let differences: Vec<f64> = firsts
            .iter()
            .filter_map(|(id, v)| same_buy(id, v).map(|(v, b)| v - b))
            .collect();
        let unpaired = firsts
            .iter()
            .filter(|(id, v)| base.contains_key(*id) && same_buy(id, v).is_none())
            .count();
        let better = differences.iter().filter(|d| **d > 0.0).count();
        let equal = differences.iter().filter(|d| **d == 0.0).count();
        // Where the two sold the same first buy apart: the variant that sold earlier cut the
        // trade, and the price moved from its sale to the other's sale after the cut.
        let mut timing = Timing::default();
        for (id, v) in firsts {
            if same_buy(id, v).is_some() {
                let b = &base[id];
                timing.add(v.sale.as_ref(), b.sale.as_ref(), v.multiple - b.multiple);
            }
        }
        paired.push(json!({
            // The sales are known only where the trades are followed instrument by instrument.
            "timing": if instruments.engine { Value::Null } else { timing.json() },
            "name": instruments.variants[run],
            "instruments": differences.len(),
            "unpaired": unpaired,
            "only_in_baseline": base.keys().filter(|id| !firsts.contains_key(*id)).count(),
            "only_in_variant": firsts.keys().filter(|id| !base.contains_key(*id)).count(),
            "difference": distribution(&differences),
            "better_share": share(better, differences.len()),
            "equal_share": share(equal, differences.len()),
        }));
    }
    let variants: Vec<Value> = results
        .into_iter()
        .enumerate()
        .map(|(run, (mut result, _))| {
            if let Some(map) = result.as_object_mut() {
                map.remove("kind");
                map.remove("period");
                map.insert("name".into(), json!(instruments.variants[run]));
                // What was run: the script after this variant's edits.
                if let Some(script) = &instruments.portfolio.runs[run].script {
                    map.insert("script".into(), json!(&**script));
                }
            }
            result
        })
        .collect();
    Ok(json!({
        "kind": "instruments",
        "period": {"from": from.to_string(), "to": to.to_string()},
        "variants": variants,
        "paired": {
            "baseline": instruments.variants[instruments.baseline],
            "of": "the difference of the first trades' returns (multiple of the cost, variant minus baseline) over the instruments whose first trade began with the same buy (same day, same price) in both; `unpaired` counts the instruments both traded whose first buys differ",
            "variants": paired,
        },
    }))
}

/// What the answer of a `sample` says of the point run as the variant `name`, from the
/// answer of its run: its values, its figures beside the expectation, how its trades are
/// spread over the instruments and, `with_series`, the series.
fn point_json(
    sample: &Sampled,
    instruments: &Instruments,
    name: &str,
    result: &Value,
    with_series: bool,
) -> Value {
    let at = (0..sample.points.len())
        .find(|at| sample.name(*at) == *name)
        .expect("a variant of a sample is one of its points");
    let values = &sample.points[at];
    let expected = &result["expected"];
    let mut point = json!({
        "name": name,
        "values": sample
            .names
            .iter()
            .cloned()
            .zip(values.iter().cloned())
            .collect::<Map<String, Value>>(),
        "decision_days": expected["decision_days"],
        "summary": expected["summary"],
        "instruments": {
            "traded": result["instruments"]["traded"],
            "trades_per_instrument": result["trades"]["per_instrument"],
            "e": result["e"]["distribution"],
            "above_1": result["e"]["above_1"],
            "gains": result["e"]["gains"],
            "losses": result["e"]["losses"],
            "net": result["e"]["net"],
            "gain_to_loss": result["e"]["gain_to_loss"],
            "tails": result["e"]["tails"],
        },
    });
    if let Some(held) = &instruments.hold {
        let rows = || expected["series"]["rows"].as_array().into_iter().flatten();
        let searched = |row: &&Value| row["period"].as_str().is_some_and(|p| p < held.as_str());
        point["search"] = period_figures(rows().filter(searched));
        point["hold"] = period_figures(rows().filter(|row| !searched(row)));
    }
    if with_series && let Some(series) = expected.get("series") {
        point["series"] = series.clone();
    }
    point
}

/// The answer of a `sample`: per point, its values and its figures beside the expectation
/// (the summary, and the series when asked for), in the order of the points.
fn sample_json(
    sample: &Sampled,
    from: Date,
    to: Date,
    results: Vec<(Value, HashMap<String, FirstTrade>)>,
) -> Value {
    // The runs are in the order of the variants' names, which is the points' (see
    // [`Sampled::name`]); each was made its point as it ended ([`run_in`]).
    let points: Vec<Value> = results.into_iter().map(|(point, _)| point).collect();
    json!({
        "kind": "instruments",
        "period": {"from": from.to_string(), "to": to.to_string()},
        "sample": {
            "names": sample.names,
            "of": "per point of the sample (the parameters' values spread evenly over the ranges written, every name moving in every point; or the points written with `at`), the strategy's trades beside the expectation of buying at random on the days it bought, as `expected` gives them for one run: `summary` has per figure the strategy's, the expectation's and the difference. `instruments` is how the point's trades are spread over the instruments, over the whole period (also with `hold`): `traded` instruments, the trades each made, E (the product of an instrument's trades' returns; `above_1` is the share of the traded instruments that ended above 1), and the two sides of E apart, sizes and all: `gains` (the instruments above 1, by E - 1) and `losses` (those below 1, by 1 - E) have the instruments, the sum, the sums of the 1, 5 and 10 largest and how many instruments of equal size would be as concentrated (`effective`); `net` is the gains' sum minus the losses', `gain_to_loss` the one over the other (null with no loss); `tails` compares the two ends from the outside in: per size `times`, the instruments that ended at `times` or more (with the sum of E - 1) beside those that ended at 1 / `times` or less (with the sum of 1 - E), and the gains' minus the losses' (`net_instruments`, `net`). Numbers only: nothing is named good by them. The same query gives the same points.",
            "query": sample.canonical,
            "points": points,
        },
    })
}

/// The paired first trades by which of the two sold earlier (`own` is the variant's sale,
/// `other` the baseline's; `None`: still held at the period's end).
#[derive(Default)]
struct Timing {
    /// Per trade the variant cut: the move after the cut (unknown while the baseline still
    /// holds) and the difference of the returns.
    cut: Vec<(Option<f64>, f64)>,
    /// The same for the trades the variant held longer (unknown while the variant holds).
    longer: Vec<(Option<f64>, f64)>,
    same_day: usize,
    both_open: usize,
}

impl Timing {
    /// `difference` is the variant's multiple minus the baseline's. The moves are the
    /// adjusted open at the later sale over the one at the earlier sale, minus 1.
    fn add(&mut self, own: Option<&(String, f64)>, other: Option<&(String, f64)>, difference: f64) {
        match (own, other) {
            (Some((a, x)), Some((b, y))) => match a.cmp(b) {
                std::cmp::Ordering::Less => self.cut.push((Some(y / x - 1.0), difference)),
                std::cmp::Ordering::Greater => self.longer.push((Some(x / y - 1.0), difference)),
                std::cmp::Ordering::Equal => self.same_day += 1,
            },
            (Some(_), None) => self.cut.push((None, difference)),
            (None, Some(_)) => self.longer.push((None, difference)),
            (None, None) => self.both_open += 1,
        }
    }

    fn json(&self) -> Value {
        let part = |trades: &[(Option<f64>, f64)], open: &str| {
            let moves: Vec<f64> = trades.iter().filter_map(|t| t.0).collect();
            let differences: Vec<f64> = trades.iter().map(|t| t.1).collect();
            json!({
                "count": trades.len(),
                open: trades.iter().filter(|t| t.0.is_none()).count(),
                "after": distribution(&moves),
                "difference": distribution(&differences),
            })
        };
        json!({
            "of": "the paired first trades by who sold first. `cut`: the variant sold the trade earlier than the baseline; `after` is the adjusted open of the baseline's sale over the variant's sale, minus 1 (the move after the cut: positive, the cut gave up a gain; negative, it avoided a loss) and `difference` the variant's return minus the baseline's. `held_longer`: the variant sold later, `after` the variant's sale over the baseline's. `after` leaves out the trades whose other side is still held at the period's end (no sale to measure to: `baseline_open`, `variant_open`), `difference` and `count` have all of them.",
            "cut": part(&self.cut, "baseline_open"),
            "held_longer": part(&self.longer, "variant_open"),
            "same_day": self.same_day,
            "both_open": self.both_open,
        })
    }
}

/// The answer of one run of the portfolio (the strategy, or one of its variants) over
/// `from..=to`, and the return of each instrument's first trade.
fn run_one(
    view: &View,
    instruments: &Instruments,
    run: usize,
    from: Date,
    to: Date,
    scratch: &Path,
) -> Result<(Value, HashMap<String, FirstTrade>), QqlError> {
    let p = &instruments.portfolio;
    let firsts = |accounts: &HashMap<String, Account>| -> HashMap<String, FirstTrade> {
        accounts
            .iter()
            .filter_map(|(id, a)| {
                a.first.map(|multiple| {
                    (
                        id.clone(),
                        FirstTrade {
                            multiple,
                            date: a.first_date.clone(),
                            price: a.first_price,
                            sale: a.first_sale.clone(),
                        },
                    )
                })
            })
            .collect()
    };
    if !instruments.engine {
        let columns = columns_of_run(instruments, run);
        let population = instruments
            .population_baseline
            .then(|| std::cell::RefCell::new(PopulationReturns::default()));
        let options = TraceOptions {
            columns: &columns,
            grade: instruments.grade,
            rows: instruments.trade_list.is_some()
                || instruments.trade_stats.is_some()
                || instruments.top_k.is_some()
                || instruments.expected
                || instruments.population_baseline,
            pick: instruments.top_k.as_ref().map(|t| Pick { k: t.k }),
            terms: instruments
                .trade_list
                .as_ref()
                .is_some_and(|list| list.exit_terms),
            run,
            reentry: instruments.reentry,
            record_held: instruments.expected_exclude_held,
            population: population.as_ref(),
            ..TraceOptions::default()
        };
        let (accounts, peaks, followed, expected) = if instruments.expected {
            // The same Exit on a buy of every candidate on the days the strategy bought: that
            // run follows each day this one evaluates (one evaluation).
            let mut own = None;
            let drawn = beside_expected(
                view,
                p,
                (&columns, run),
                (from, to),
                &mut |next: &mut HandDay<'_>| {
                    let follow = Follow::OwnThen(next);
                    own = Some(direct::<false>(view, p, from, to, None, follow, options)?);
                    Ok(())
                },
                (instruments.trade_stats.as_ref(), instruments.series),
                // Variants run beside each other on the free rooms: none is left to split.
                instruments.variants.is_empty(),
            )?;
            let (accounts, peaks, followed) = own.expect("the strategy's run gave the days");
            let expected = weigh_expected(
                drawn,
                &followed,
                (instruments.expected_exclude_held, instruments.series),
            );
            (accounts, peaks, followed, Some(expected))
        } else {
            let (accounts, peaks, followed) =
                direct::<false>(view, p, from, to, None, Follow::Own, options)?;
            (accounts, peaks, followed, None)
        };
        let firsts = firsts(&accounts);
        let entries = instruments
            .reentry
            .then(|| entries_json(&followed, &accounts));
        let mut result = summarize(instruments, from, to, accounts, peaks)?;
        if let Some(entries) = entries {
            result["entries"] = entries;
        }
        if let Some(grade) = &followed.grade {
            result["grade"] = grade.json(instruments.top);
        }
        if let Some(list) = &instruments.trade_list {
            result["trade_list"] = trade_list_json(list, &followed);
        }
        // The versions of the saved Features the columns called without naming one: the
        // canonical query stays the same when a newer version is saved, the values may not.
        if let Some(used) = instruments
            .column_features
            .get(p.runs[run].set)
            .filter(|used| !used.is_empty())
        {
            result["features"] = json!(used);
        }
        if let Some(stats) = &instruments.trade_stats {
            result["trade_stats"] = trade_stats_json(stats, &followed, expected.as_ref());
        }
        if let Some(expected) = &expected {
            result["expected"] = expected_json(&followed, expected, instruments.series);
        }
        if let Some(population) = population {
            let market = market_returns(view, from, to)?;
            result["population_baseline"] = population_baseline_json(
                &followed,
                &population.into_inner(),
                &market,
                instruments.series,
            );
        }
        if let Some(top_k) = &instruments.top_k {
            result["top_k"] = top_k_json(top_k, &followed);
        }
        return Ok((result, firsts));
    }
    let set = &p.sets[p.runs[run].set];
    let settings = p.runs[run]
        .settings
        .expect("instruments set their Settings");
    let area = scratch.join("area");
    let roles = scratch.join("roles");
    // A variant's `exit1_ratio` is the run's allocation, not the set's definition; the holding
    // limit nobody reaches is the run's own (an Entry while holding buys nothing).
    let allocation = Allocation {
        max_positions: Some(POSITIONS),
        ..p.runs[run]
            .allocation
            .unwrap_or_else(|| set.definition.stage_allocation())
    };
    let windows = [PreviewWindow {
        from,
        to,
        initial_cash: Decimal::from(CASH),
        settings,
        allocation: Some(allocation),
        area: &area,
        records: qrp_strategy::WindowRecords::All,
    }];
    let request = PreviewRequest {
        holding: Default::default(),
        from,
        to,
        initial_cash: Decimal::from(CASH),
        costs: p.costs,
        settings,
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: p.provider,
        record_volume: false,
    };
    let parameters: Vec<(&str, qrp_dsl::ParamValue)> =
        set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let window_set = WindowSet {
        definition: &set.definition,
        parameters: &parameters,
        area: &roles,
        windows: &windows,
    };
    let summary = preview_window_sets(view, &[window_set], &request)
        .map_err(|(_, e)| QqlError::new(e.code, e.message))?
        .pop()
        .and_then(|mut w| w.pop())
        .expect("one window")
        .map_err(|e| QqlError::new(e.code, e.message))?;
    let _ = fs::remove_dir_all(&roles);
    let io =
        |e: std::io::Error| QqlError::new("QQL_INTERNAL", format!("試算の結果を読めません: {e}"));
    let records = PreviewArea::open(&area).map_err(io)?;
    let mut exit_all: std::collections::HashSet<u64> = std::collections::HashSet::new();
    records
        .each_order(|order| {
            if order.reason == "EXIT_ALL" {
                exit_all.insert(order.order_id);
            }
        })
        .map_err(io)?;
    // What happened to the holdings, in the order it happened: at an open the conversions and
    // the settlements come before the fills (quantity-engine.md 4.5, 4.6a). The fills alone
    // miss the cash a conversion pays for a fraction and the cash a delisted holding is settled
    // for, and the position a conversion leaves without a whole share (旧Issue 1736).
    enum Event {
        Fill(FillRow, bool),
        /// Cash the holding got without a fill, and whether the position ended with it.
        Cash(f64, bool),
    }
    let mut events: Vec<(String, String, u8, Event)> = Vec::new();
    for a in records.share_adjustments().map_err(io)? {
        let day = a.effective_time.get(..10).unwrap_or_default().to_owned();
        let ends = a.quantity_after == 0;
        if a.cash_in_lieu != 0.0 || ends {
            events.push((
                a.instrument_id,
                day,
                0,
                Event::Cash(a.cash_in_lieu - a.tax, ends),
            ));
        }
    }
    for settled in &summary.settlements {
        let day = settled
            .effective_time
            .get(..10)
            .unwrap_or_default()
            .to_owned();
        events.push((
            settled.instrument_id.clone(),
            day,
            0,
            Event::Cash(settled.cash_in - settled.tax, true),
        ));
    }
    records
        .each_fill(|fill| {
            let all = exit_all.contains(&fill.order_id);
            let day = fill.fill_time.get(..10).unwrap_or_default().to_owned();
            events.push((fill.instrument_id.clone(), day, 1, Event::Fill(fill, all)));
        })
        .map_err(io)?;
    // Stable: the fills of a day keep their order.
    events.sort_by(|a, b| (&a.1, a.2).cmp(&(&b.1, b.2)));
    let mut accounts: HashMap<String, Account> = HashMap::new();
    for (id, day, _, event) in events {
        let account = accounts.entry(id).or_default();
        match event {
            Event::Fill(fill, all) => account.fill(&fill, all),
            Event::Cash(amount, ends) => account.cash(amount, ends, &day),
        }
    }
    let open_value: HashMap<&str, f64> = summary
        .open_holdings
        .iter()
        .map(|h| (h.instrument_id.as_str(), h.market_value))
        .collect();
    for (id, account) in &mut accounts {
        match open_value.get(id.as_str()) {
            Some(value) => {
                account.proceeds += value;
                account.close();
            }
            None => account.close(),
        }
    }
    let set = &p.sets[p.runs[run].set];
    // The same population as the Strategy's roles (a dynamic `universe` term included).
    let reference = {
        let parameters: Vec<(&str, qrp_dsl::ParamValue)> =
            set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        qrp_strategy::Strategy::compile(&set.definition, &parameters)
            .map_err(|d| QqlError::new(d[0].diagnostic.code, d[0].diagnostic.message.clone()))?
            .entry
    };
    let peaks = peaks(view, from, to, set.definition.restriction(), &reference)?;
    let _ = fs::remove_dir_all(&area);
    let firsts = firsts(&accounts);
    summarize(instruments, from, to, accounts, peaks).map(|result| (result, firsts))
}

/// The trade-by-trade figures of `rows`, over `sessions` decision days: the trades (the open
/// ones at the last close), their mean return and the share above 0, the held days, the return
/// per held day (the sum of the returns over the sum of the days) and the trades per day.
fn trade_stats(rows: &[TradeRow], sessions: u64) -> Value {
    // Sorted, so that the sum (and the figures from it) does not depend on the order the
    // instruments were ingested in.
    let mut returns: Vec<f64> = rows.iter().map(|r| r.multiple - 1.0).collect();
    returns.sort_by(f64::total_cmp);
    let days: u64 = rows.iter().map(|r| r.sessions).sum();
    let sum: f64 = returns.iter().sum();
    let n = rows.len();
    // No trade at all is the same shape: the counts 0 and the rest null.
    json!({
        "trades": n,
        "open": rows.iter().filter(|r| r.open).count(),
        "mean_return": if n == 0 { Value::Null } else { number(sum / n as f64) },
        "win_share": share(returns.iter().filter(|r| **r > 0.0).count(), n),
        "mean_days": if n == 0 { Value::Null } else { number(days as f64 / n as f64) },
        "return_per_day": if days == 0 { Value::Null } else { number(sum / days as f64) },
        "trades_per_day": if sessions == 0 || n == 0 { Value::Null } else { number(n as f64 / sessions as f64) },
        "return": distribution(&returns),
    })
}

/// `top_k`'s answer: the cut's counts and the trade figures of the best `k` by score.
fn top_k_json(top_k: &TopK, followed: &Trace) -> Value {
    let c = &followed.picks;
    json!({
        "k": top_k.k,
        "of": "each decision day the k candidates (Entry holds, nothing held) with the highest Entry score are bought at the next open; `tie_days` are the cut days where the k-th and the next score are equal, so that the instrument ID chose",
        "picks": {
            "days": c.days,
            "cut_days": c.cut_days,
            "tie_days": c.tie_days,
            "candidates": c.candidates,
            "picked": c.picked,
        },
        "trades": trade_stats(&followed.rows, followed.sessions),
    })
}

/// The list of the trades `list` asks for: a page of them in the order asked, with the Exit's
/// terms each sale found true when they were asked for.
fn trade_list_json(list: &TradeList, followed: &Trace) -> Value {
    let mut order: Vec<usize> = (0..followed.rows.len()).collect();
    let key = |row: &TradeRow| match list.order {
        TradeOrder::BuyDate => 0.0,
        TradeOrder::Return => row.multiple,
        TradeOrder::Days => row.sessions as f64,
    };
    order.sort_by(|&a, &b| {
        let (a, b) = (&followed.rows[a], &followed.rows[b]);
        let by_key = match list.order {
            TradeOrder::BuyDate => a.buy_date.cmp(&b.buy_date),
            _ => key(a).total_cmp(&key(b)),
        };
        let by_key = if list.descending {
            by_key.reverse()
        } else {
            by_key
        };
        by_key
            .then_with(|| followed.ids[a.instrument].cmp(&followed.ids[b.instrument]))
            .then_with(|| a.buy_date.cmp(&b.buy_date))
    });
    let total = order.len();
    let page: Vec<Value> = order
        .iter()
        .skip(list.offset)
        .take(list.limit)
        .map(|&at| {
            let row = &followed.rows[at];
            let last = row.sells.iter().rev().find(|s| s.all);
            let mut out = json!({
                "instrument_id": followed.ids[row.instrument],
                "buy_date": row.buy_date,
                "buy_price": number(row.buy_price),
                "sell_date": last.map(|s| s.date.to_string()),
                "sell_price": last.map(|s| number(s.price)),
                "first_stage_sells": row
                    .sells
                    .iter()
                    .filter(|s| !s.all)
                    .map(|s| json!({"date": s.date, "price": number(s.price)}))
                    .collect::<Vec<_>>(),
                "return": number(row.multiple - 1.0),
                "max_drawdown": number(row.drawdown),
                "max_runup": number(row.runup),
                "max_close_drawdown": number(row.close_drawdown),
                "sessions": row.sessions,
                "open": row.open,
                "exit": if row.open {
                    "OPEN"
                } else if row.delisting {
                    "DELISTED"
                } else if row.settlement.is_some() {
                    "SETTLED"
                } else {
                    "EXIT"
                },
            });
            if list.exit_terms && followed.terms_unavailable.is_none() {
                out["exit_terms"] = json!(row.terms);
            }
            if !list.columns.is_empty() {
                out["columns"] = Value::Object(
                    followed
                        .columns
                        .iter()
                        .enumerate()
                        .filter(|(_, (name, _, _))| list.columns.iter().any(|c| c.name == *name))
                        .map(|(c, (name, shown_bool, fold))| {
                            (name.clone(), column_value(row, c, *shown_bool, *fold))
                        })
                        .collect(),
                );
                // Why a folded column is null: the holding days whose value was unknown.
                let unknown: serde_json::Map<String, Value> = followed
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(c, (name, _, fold))| {
                        *fold != ColumnFold::Value
                            && row.folds[*c].unknown_days > 0
                            && list.columns.iter().any(|l| l.name == *name)
                    })
                    .map(|(c, (name, _, _))| (name.clone(), json!(row.folds[c].unknown_days)))
                    .collect();
                if !unknown.is_empty() {
                    out["columns_unknown_days"] = Value::Object(unknown);
                }
            }
            out
        })
        .collect();
    let mut out = json!({
        "total": total,
        "limit": list.limit,
        "offset": list.offset,
        "order_by": list.canonical()["order_by"],
        "truncated": list.offset + page.len() < total,
        "rows": page,
    });
    if list.exit_terms {
        match followed.terms_unavailable {
            Some(reason) => out["exit_terms_unavailable"] = json!(reason),
            None => {
                out["exit_terms"] = if followed.terms.is_empty() {
                    json!([])
                } else {
                    json!(followed.terms)
                }
            }
        }
    }
    out
}

/// One column of a trade row: the decision day's value, or what the holding days said.
fn column_value(row: &TradeRow, c: usize, condition: bool, fold: ColumnFold) -> Value {
    let day = row.folds[c];
    match fold {
        ColumnFold::Value => {
            let value = row.values[c];
            match (value.is_finite(), condition) {
                (false, _) => Value::Null,
                (true, true) => json!(value != 0.0),
                (true, false) => number(value),
            }
        }
        ColumnFold::Any => {
            if day.true_days > 0 {
                json!(true)
            } else if day.unknown_days > 0 || day.days == 0 {
                Value::Null
            } else {
                json!(false)
            }
        }
        // A count or an offset is given only when every day it rests on is known: with an
        // unknown day the exact value is not decided, so it is null (see `unknown_days`).
        ColumnFold::Count => {
            if day.days == 0 || day.unknown_days > 0 {
                Value::Null
            } else {
                json!(day.true_days)
            }
        }
        ColumnFold::FirstOffset => match day.first_true {
            Some(n) if !day.unknown_before_first => json!(n),
            _ => Value::Null,
        },
    }
}

/// One column of a trade as a number (NaN: unknown; a condition is 1 or 0).
fn column_cell(row: &TradeRow, c: usize, fold: ColumnFold) -> f64 {
    let day = row.folds[c];
    match fold {
        ColumnFold::Value => row.values[c],
        ColumnFold::Any => {
            if day.true_days > 0 {
                1.0
            } else if day.unknown_days > 0 || day.days == 0 {
                f64::NAN
            } else {
                0.0
            }
        }
        // As in the trade list: undecided (unknown) over an unknown day.
        ColumnFold::Count => {
            if day.days == 0 || day.unknown_days > 0 {
                f64::NAN
            } else {
                day.true_days as f64
            }
        }
        ColumnFold::FirstOffset => match day.first_true {
            Some(n) if !day.unknown_before_first => n as f64,
            _ => f64::NAN,
        },
    }
}

/// The table `trade_stats` asks for, over the trades followed.
fn trade_stats_json(spec: &TradeStats, followed: &Trace, expected: Option<&Expected>) -> Value {
    let dates = buy_dates(followed);
    let rows = stat_rows(followed, &dates);
    let shown_bool: Vec<bool> = followed.columns.iter().map(|(_, b, _)| *b).collect();
    let mut table = trade_stats::run(spec, &rows, &shown_bool);
    if let Some(expected) = expected {
        table["vs_expected"] = trade_stats::against_expected(spec, &table, &expected.rows);
    }
    table
}

fn buy_dates(followed: &Trace) -> Vec<String> {
    followed
        .rows
        .iter()
        .map(|row| row.buy_date.to_string())
        .collect()
}

/// The followed trades as the `trade_stats` table reads them.
fn stat_rows<'a>(followed: &'a Trace, buy_dates: &'a [String]) -> Vec<StatRow<'a>> {
    followed
        .rows
        .iter()
        .zip(buy_dates)
        .map(|(row, buy_date)| StatRow {
            instrument: &followed.ids[row.instrument],
            buy_date,
            ret: row.multiple - 1.0,
            sessions: row.sessions as f64,
            open: row.open,
            drawdown: row.drawdown,
            runup: row.runup,
            close_drawdown: row.close_drawdown,
            cells: followed
                .columns
                .iter()
                .enumerate()
                .map(|(c, (_, _, fold))| column_cell(row, c, *fold))
                .collect(),
        })
        .collect()
}

/// The expectation of buying at random on the days the strategy bought: the trades of every
/// candidate on those days, each with the weight (the strategy's buys that day) / (that day's
/// candidates), so that a figure over them is the mean over all the ways to pick the same number
/// of candidates from the same candidates, without a draw. Whether an instrument is held is not
/// asked of the candidates unless `exclude_held` (each trade is followed on its own, so a
/// candidate the strategy holds still counts), and a candidate whose next open is missing makes
/// no trade. With `exclude_held` the candidates the strategy held that day (it buys one position
/// per instrument, so could not have bought them) are left out of the candidates and of the
/// weight's denominator.
struct Expected {
    /// The trades with their weights.
    rows: trade_stats::ExpectedRows,
    /// The candidates the strategy held were left out.
    exclude_held: bool,
    /// With `series`: the weighted trades by the period of their fill day.
    periods: Option<std::collections::BTreeMap<String, TradeSums>>,
}

/// The expectation's trades before their weights ([`draw_expected`]): the weights need the
/// strategy's run to have ended.
struct Drawn {
    collected: trade_stats::ExpectedTrades,
    /// With `series`, per trade of `collected`: the day it ended (the greatest day when it
    /// is still held at the end).
    ended: Vec<i32>,
    /// With `series`: the day the buys of each decision day filled.
    filled: HashMap<i32, Date>,
    /// How many candidates each decision day bought.
    candidates: HashMap<i32, usize>,
}

impl Drawn {
    /// Takes in the trades of another part of the instruments ([`Shard`]).
    fn add(&mut self, other: Drawn) {
        self.collected.append(other.collected);
        self.ended.extend(other.ended);
        self.filled.extend(other.filled);
        for (decided_on, n) in other.candidates {
            *self.candidates.entry(decided_on).or_default() += n;
        }
    }
}

/// The part of the instruments a run of every candidate follows: those whose index leaves
/// `at` when divided by `of`.
#[derive(Clone, Copy)]
struct Shard {
    at: usize,
    of: usize,
}

/// One day of the strategy's run, as the runs of every candidate on other threads take it.
struct Fed {
    day: Day,
    bought: bool,
    held: Vec<u32>,
}

/// The rooms the run of every candidate asks for beside the strategy's run: a thread each.
const EXPECTED_LANES: usize = 3;
/// The days the strategy's run may be ahead of a thread that follows them.
const DAYS_AHEAD: usize = 8;
/// How often a thread waiting for a day is at a safe point of the schedule.
const WAIT: std::time::Duration = std::time::Duration::from_millis(1);

/// Runs the strategy's run (`strategy`, which hands each day it has followed to the function
/// given to it) and beside it the trades of every candidate: with `split`, on the job's free
/// rooms, one thread for each part of the instruments; else, or with no free room, on this
/// thread, each day right after the strategy's. The trades and their figures are the same either way: a trade
/// of a candidate is followed on its own, whatever the other instruments do.
fn beside_expected(
    view: &View,
    p: &portfolio::Portfolio,
    (columns, run): (&[ColumnRun], usize),
    (from, to): (Date, Date),
    strategy: &mut dyn FnMut(&mut HandDay<'_>) -> Result<(), QqlError>,
    (spec, series): (Option<&TradeStats>, Option<Series>),
    split: bool,
) -> Result<Drawn, QqlError> {
    let draw = |days: &mut GiveDays<'_>, shard: Option<Shard>| {
        let of_run = (columns, run);
        draw_expected(view, p, of_run, (from, to), days, (spec, series), shard)
    };
    let lanes = schedule::lanes(if split { EXPECTED_LANES } else { 0 });
    if lanes.is_empty() {
        let mut days = |follow: &mut FollowDay<'_>| {
            strategy(&mut |day: Day, bought: bool, held: &[u32]| follow(&day, bought, held))
        };
        return draw(&mut days, None);
    }
    let of = lanes.len();
    let draw = &draw;
    std::thread::scope(|scope| {
        let mut feeds = Vec::with_capacity(of);
        let mut parts = Vec::with_capacity(of);
        for (at, lane) in lanes.into_iter().enumerate() {
            let (feed, fed) = std::sync::mpsc::sync_channel::<Arc<Fed>>(DAYS_AHEAD);
            feeds.push(feed);
            parts.push(scope.spawn(move || {
                lane.run(|| {
                    let mut days = |follow: &mut FollowDay<'_>| loop {
                        match fed.recv_timeout(WAIT) {
                            Ok(next) => follow(&next.day, next.bought, &next.held)?,
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return Ok(()),
                        }
                        schedule::checkpoint();
                    };
                    draw(&mut days, Some(Shard { at, of }))
                })
            }));
        }
        let ran = strategy(&mut |day: Day, bought: bool, held: &[u32]| {
            let next = Arc::new(Fed {
                day,
                bought,
                held: held.to_vec(),
            });
            for feed in &feeds {
                // A thread that stopped says why when it is joined.
                feed.send(Arc::clone(&next))
                    .map_err(|_| invalid("expected の計算が途中で止まりました"))?;
            }
            Ok(())
        });
        drop(feeds);
        let mut drawn: Option<Drawn> = None;
        for part in parts {
            let part = part
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
            match &mut drawn {
                Some(all) => all.add(part),
                None => drawn = Some(part),
            }
        }
        ran?;
        Ok(drawn.expect("at least one thread"))
    })
}

/// The trades of every candidate on the days the strategy's run decided buys, followed from
/// the days that run hands over as it follows them (`days` gives them): the two runs read the
/// same roots' values, so they are evaluated once. With `shard`, only its instruments.
fn draw_expected(
    view: &View,
    p: &portfolio::Portfolio,
    (columns, run): (&[ColumnRun], usize),
    (from, to): (Date, Date),
    days: &mut GiveDays<'_>,
    (spec, series): (Option<&TradeStats>, Option<Series>),
    shard: Option<Shard>,
) -> Result<Drawn, QqlError> {
    let shown: Vec<bool> = columns.iter().map(|c| c.condition).collect();
    let collected = std::cell::RefCell::new(trade_stats::ExpectedTrades::new(spec, &shown));
    type Ends = (Vec<i32>, HashMap<i32, Date>);
    let ends: std::cell::RefCell<Ends> = Default::default();
    let instruments = view.instrument_ids().count() as u32;
    // The text of the latest trade's fill day: the trades that end on a day come in the order
    // they were bought in, so runs of them share it.
    let mut buy_day: Option<(Date, String)> = None;
    let take = |_: usize, row: &TradeRow, instrument: &str, cells: &[f64]| {
        // The place in the order the trades are bought in: by fill day, then instrument.
        let place = (row.buy_date.0 - from.0) as u32 * instruments + row.instrument as u32;
        if series.is_some() {
            let (ended, filled) = &mut *ends.borrow_mut();
            ended.push(match row.sells.last() {
                Some(sell) if !row.open => sell.date.0,
                _ => i32::MAX,
            });
            filled.insert(row.decided_on, row.buy_date);
        }
        if buy_day
            .as_ref()
            .is_none_or(|(date, _)| *date != row.buy_date)
        {
            buy_day = Some((row.buy_date, row.buy_date.to_string()));
        }
        let buy_date = buy_day.as_ref().map_or("", |(_, text)| text.as_str());
        collected.borrow_mut().add(
            place,
            row.decided_on,
            &StatRow {
                instrument,
                buy_date,
                ret: row.multiple - 1.0,
                sessions: row.sessions as f64,
                open: row.open,
                drawdown: row.drawdown,
                runup: row.runup,
                close_drawdown: row.close_drawdown,
                cells: cells.to_vec(),
            },
        );
    };
    let sink = std::cell::RefCell::new(take);
    let options = TraceOptions {
        columns,
        rows: true,
        run,
        // Every candidate buys, whatever is held: a trade of its own each.
        reentry: true,
        sink: Some(&sink),
        shard,
        ..TraceOptions::default()
    };
    // On the days the strategy bought; the candidates it held (told with `exclude_held`) could
    // not have been bought by it.
    let follow = Follow::EveryCandidate(days);
    let (.., trace) = direct::<false>(view, p, from, to, None, follow, options)?;
    let (ended, filled) = ends.into_inner();
    Ok(Drawn {
        collected: collected.into_inner(),
        ended,
        filled,
        candidates: trace.decided,
    })
}

/// The weights of the expectation's trades, once the strategy's run (`followed`) has ended.
fn weigh_expected(
    drawn: Drawn,
    followed: &Trace,
    (exclude_held, series): (bool, Option<Series>),
) -> Expected {
    let Drawn {
        collected,
        ended,
        filled,
        candidates,
    } = drawn;
    let weight = |decided_on: i32| {
        let bought = followed.decided.get(&decided_on).copied().unwrap_or(0);
        let candidates = candidates.get(&decided_on).copied().unwrap_or(0);
        if candidates == 0 {
            0.0
        } else {
            bought as f64 / candidates as f64
        }
    };
    let periods = series.map(|series| {
        // The trades' sums by decision day (the buys of one filled on one day, so in one
        // period), added in the order the trades ended in, then each day's weight.
        let mut by_decision: std::collections::BTreeMap<(String, i32), TradeSums> =
            Default::default();
        let mut days: HashMap<i32, TradeSums> = Default::default();
        collected.each_as_ended(&ended, |decided_on, ret, sessions| {
            let sums = days.entry(decided_on).or_default();
            sums.trades += 1.0;
            sums.sum_return += ret;
            sums.sessions += sessions;
        });
        for (decided_on, sums) in days {
            let period = series.period(filled[&decided_on]);
            by_decision.insert((period, decided_on), sums);
        }
        let mut by: std::collections::BTreeMap<String, TradeSums> = Default::default();
        for ((period, decided_on), sums) in by_decision {
            let w = weight(decided_on);
            if w > 0.0 {
                let into = by.entry(period).or_default();
                into.trades += w * sums.trades;
                into.sum_return += w * sums.sum_return;
                into.sessions += w * sums.sessions;
            }
        }
        by
    });
    Expected {
        rows: collected.finish(&weight),
        exclude_held,
        periods,
    }
}

/// The strategy's figures beside the expectation's: per figure the strategy's value, the
/// expected value and the difference (the strategy's minus it). Only figures, no label.
fn expected_json(followed: &Trace, expected: &Expected, series: Option<Series>) -> Value {
    let mine = trade_stats(&followed.rows, followed.sessions);
    let all = expected.rows.all();
    let weight: f64 = all.returns().map(|(_, _, w)| w).sum();
    let weighted = |value: &dyn Fn(f64, f64) -> f64| -> f64 {
        all.returns()
            .map(|(ret, days, w)| value(ret, days) * w)
            .sum()
    };
    let days = weighted(&|_, sessions| sessions);
    let sum = weighted(&|ret, _| ret);
    let wins = weighted(&|ret, _| f64::from(ret > 0.0));
    let figures = [
        ("trades", (weight > 0.0).then_some(weight)),
        ("mean_return", (weight > 0.0).then(|| sum / weight)),
        ("win_share", (weight > 0.0).then(|| wins / weight)),
        ("mean_days", (weight > 0.0).then(|| days / weight)),
        ("return_per_day", (days > 0.0).then(|| sum / days)),
        (
            "trades_per_day",
            (followed.sessions > 0 && weight > 0.0).then(|| weight / followed.sessions as f64),
        ),
    ];
    let mut summary = Map::new();
    for (name, theirs) in figures {
        let strategy = mine[name].as_f64();
        summary.insert(
            name.into(),
            json!({
                "strategy": strategy.map_or(Value::Null, number),
                "expected": theirs.map_or(Value::Null, number),
                "difference": match (strategy, theirs) {
                    (Some(x), Some(m)) => number(x - m),
                    _ => Value::Null,
                },
            }),
        );
    }
    let mut answer = json!({
        "of": "the strategy's trades beside the expectation of buying at random on the days it bought: the trades of every candidate (qualified, not stopped by the market's Exit) on those days, with the same Exit, costs and period, each weighted by the strategy's buys that day over that day's candidates. No draw: `expected` is the mean over all the ways to pick the same number of candidates each day, and the same question gives the same numbers. `difference` is the strategy's minus it.",
        "exclude_held": expected.exclude_held,
        "decision_days": followed.decided.len(),
        "strategy": mine,
        "summary": Value::Object(summary),
    });
    if let (Some(series), Some(periods)) = (series, &expected.periods) {
        let mine = strategy_periods(followed, series);
        let mut names: std::collections::BTreeSet<&String> = mine.keys().collect();
        names.extend(periods.keys());
        let rows: Vec<Value> = names
            .into_iter()
            .map(|period| {
                let (a, b) = (
                    mine.get(period).copied().unwrap_or_default(),
                    periods.get(period).copied().unwrap_or_default(),
                );
                json!({
                    "period": period,
                    "strategy": a.json(true),
                    "expected": b.json(false),
                    "difference": match (a.per_day(), b.per_day()) {
                        (Some(x), Some(y)) => number(x - y),
                        _ => Value::Null,
                    },
                })
            })
            .collect();
        answer["series"] = json!({
            "by": series.name(),
            "of": "per period of the fill day: the strategy's trades and the expectation's (weights in `trades`), the sum of their returns and of their held sessions, and `return_per_day` (sum_return / sessions). `difference` is the strategy's minus the expected return per day of that period. The return per day of any set of periods is the ratio of the sums of those periods, so a resampling of periods (a block bootstrap) works on the sums.",
            "rows": rows,
        });
    }
    answer
}

/// How `series` splits the figures: by the fill day's month, or by the fill day.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Series {
    Month,
    Day,
}

impl Series {
    fn name(self) -> &'static str {
        match self {
            Series::Month => "month",
            Series::Day => "day",
        }
    }

    /// The period a fill day is in: `YYYY-MM` or `YYYY-MM-DD`.
    fn period(self, date: Date) -> String {
        let text = date.to_string();
        match self {
            Series::Month => text[..7].to_owned(),
            Series::Day => text,
        }
    }
}

/// The trades of a period: how many (or their weights), the sum of their returns and of their
/// sessions, so that the return per held session of any set of periods is the ratio of the sums.
#[derive(Default, Clone, Copy)]
struct TradeSums {
    trades: f64,
    sum_return: f64,
    sessions: f64,
}

impl TradeSums {
    fn per_day(&self) -> Option<f64> {
        (self.sessions > 0.0).then(|| self.sum_return / self.sessions)
    }

    fn json(&self, whole_trades: bool) -> Value {
        json!({
            "trades": if whole_trades { json!(self.trades as u64) } else { number(self.trades) },
            "sum_return": number(self.sum_return),
            "sessions": number(self.sessions),
            "return_per_day": self.per_day().map_or(Value::Null, number),
        })
    }
}

/// The strategy's trades by the period of their fill day.
fn strategy_periods(
    followed: &Trace,
    series: Series,
) -> std::collections::BTreeMap<String, TradeSums> {
    let mut by: std::collections::BTreeMap<String, TradeSums> = Default::default();
    for row in &followed.rows {
        let sums = by.entry(series.period(row.buy_date)).or_default();
        sums.trades += 1.0;
        sums.sum_return += row.multiple - 1.0;
        sums.sessions += row.sessions as f64;
    }
    by
}

/// The mean daily return of holding a population, with no selling, and no look-ahead: the
/// members of a decision day `D` are the instruments in the universe on `D` (what is known by
/// `D`'s close), each is bought at the open of `D + 1` and valued at the open of `D + 2`, and
/// the return of the decision day is the mean of the members' returns (equal weight; a member
/// with either open missing is left out). No cost. The return of a day settled by prices that
/// came after the members were chosen is not the return of the members: choosing them with
/// the day's own close lifts it.
#[derive(Default)]
struct PopulationReturns {
    /// Every session streamed, its adjusted opens (one per instrument) and whether each
    /// instrument was a member of the population on it.
    dates: Vec<Date>,
    opens: Vec<Vec<f64>>,
    members: Vec<Vec<bool>>,
    total: PopulationSums,
    by_year: std::collections::BTreeMap<i32, PopulationSums>,
    /// Each decision day's mean return, member count and sum of returns, by the fill day
    /// (the session after the decision day).
    daily: Vec<(Date, f64, u64, f64)>,
    returns: Vec<f64>,
}

#[derive(Default, Clone, Copy)]
struct PopulationSums {
    days: u64,
    sum_of_means: f64,
    member_days: u64,
    sum_of_returns: f64,
}

impl PopulationSums {
    fn add(&mut self, mean: f64, count: u64, sum: f64) {
        self.days += 1;
        self.sum_of_means += mean;
        self.member_days += count;
        self.sum_of_returns += sum;
    }

    fn json(&self) -> Value {
        json!({
            "days": self.days,
            "member_days": self.member_days,
            "mean_members": if self.days == 0 { Value::Null } else { number(self.member_days as f64 / self.days as f64) },
            "return_per_day": if self.days == 0 { Value::Null } else { number(self.sum_of_means / self.days as f64) },
            "pooled_return_per_day": if self.member_days == 0 { Value::Null } else { number(self.sum_of_returns / self.member_days as f64) },
        })
    }

    fn per_day(&self) -> Option<f64> {
        (self.days > 0).then(|| self.sum_of_means / self.days as f64)
    }
}

impl PopulationReturns {
    /// The next session `date`: its universe and its adjusted opens (one per instrument).
    fn day(&mut self, date: Date, universe: &[QualificationReason], opens: &[f64]) {
        let t = self.dates.len();
        if t >= 2 {
            // The members of session t-2, bought at the open of t-1 and valued at the open of t.
            self.returns.clear();
            for (i, &member) in self.members[t - 2].iter().enumerate() {
                if !member {
                    continue;
                }
                let (from, to) = (self.opens[t - 1][i], opens[i]);
                if from > 0.0 && from.is_finite() && to > 0.0 && to.is_finite() {
                    self.returns.push(to / from - 1.0);
                }
            }
            if !self.returns.is_empty() {
                // Sorted, so that the sum does not depend on the order the instruments were
                // ingested in.
                self.returns.sort_by(f64::total_cmp);
                let count = self.returns.len() as u64;
                let sum: f64 = self.returns.iter().sum();
                let mean = sum / count as f64;
                self.total.add(mean, count, sum);
                self.by_year
                    .entry(year_of(self.dates[t - 1]))
                    .or_default()
                    .add(mean, count, sum);
                self.daily.push((self.dates[t - 1], mean, count, sum));
            }
        }
        self.dates.push(date);
        self.opens.push(opens.to_vec());
        self.members.push(
            universe
                .iter()
                .map(|r| *r == QualificationReason::Qualified)
                .collect(),
        );
    }

    /// The mean return of the members of session `decided`, bought at the open of the next
    /// session and valued at the open of session `end` (equal weight; a member with either
    /// open missing is left out). `None` without a known return.
    fn window_mean(&self, decided: usize, end: usize) -> Option<f64> {
        let bought = decided + 1;
        if end <= bought || end >= self.dates.len() {
            return None;
        }
        let mut returns: Vec<f64> = Vec::new();
        for (i, &member) in self.members[decided].iter().enumerate() {
            if !member {
                continue;
            }
            let (from, to) = (self.opens[bought][i], self.opens[end][i]);
            if from > 0.0 && from.is_finite() && to > 0.0 && to.is_finite() {
                returns.push(to / from - 1.0);
            }
        }
        if returns.is_empty() {
            return None;
        }
        returns.sort_by(f64::total_cmp);
        Some(returns.iter().sum::<f64>() / returns.len() as f64)
    }

    /// The session number of the day with the day number `day`.
    fn session_of(&self, day: i32) -> Option<usize> {
        self.dates.binary_search_by(|d| d.0.cmp(&day)).ok()
    }
}

fn year_of(date: Date) -> i32 {
    date.to_string()[..4].parse().unwrap_or(0)
}

/// [`PopulationReturns`] of the whole market: every instrument of the data's default universe
/// (no market, sector, scale or price restriction, no `universe(…)` term) over the period.
fn market_returns(view: &View, from: Date, to: Date) -> Result<PopulationReturns, QqlError> {
    let roots = [Root {
        program: Program::compile_shared(
            &format!(
                "{}\ns.adj_open",
                crate::benchmark::inputs(qrp_dsl::Restriction::ALL)
            ),
            Mode::Feature,
            &[],
        )
        .expect("the open's expression checks"),
        primary_admission: false,
        instrument: true,
    }];
    let mut returns = PopulationReturns::default();
    let scaled = scaled_budget(view.window_bytes(), roots.len());
    qrp_data::with_window_bytes(scaled, || {
        stream(view, &roots, None, from, to, |day| {
            returns.day(day.date, &day.universe, &day.values[0]);
            Ok(())
        })
    })?;
    Ok(returns)
}

/// The strategy's closed trades against the population and the market held over the same
/// window: for a trade bought on the decision day D and sold at the open of the session `E`,
/// the mean return of the instruments the population (or the market) held on D, bought at the
/// open after D and valued at the open of `E`. The figures are over the trades with both
/// windows known; a trade still held at the end is left out (the window would end at the last
/// close for the strategy and at an open for the others).
fn same_window_json(
    followed: &Trace,
    population: &PopulationReturns,
    market: &PopulationReturns,
) -> Value {
    #[derive(Default, Clone, Copy)]
    struct Sums {
        trades: u64,
        returns: f64,
        sessions: f64,
    }
    impl Sums {
        fn json(&self) -> Value {
            if self.trades == 0 {
                return json!({"mean_return": Value::Null, "return_per_day": Value::Null});
            }
            json!({
                "mean_return": number(self.returns / self.trades as f64),
                "return_per_day": if self.sessions > 0.0 { number(self.returns / self.sessions) } else { Value::Null },
            })
        }
        fn minus(&self, other: &Sums) -> Value {
            let (a, b) = (self.json(), other.json());
            let d = |key: &str| match (a[key].as_f64(), b[key].as_f64()) {
                (Some(x), Some(y)) => number(x - y),
                _ => Value::Null,
            };
            json!({"mean_return": d("mean_return"), "return_per_day": d("return_per_day")})
        }
    }
    let (mut mine, mut theirs, mut whole) = (Sums::default(), Sums::default(), Sums::default());
    let (mut measured, mut skipped, mut open) = (0u64, 0u64, 0u64);
    let mut cache: HashMap<(usize, usize), (Option<f64>, Option<f64>)> = HashMap::new();
    let mut rows: Vec<&TradeRow> = followed.rows.iter().collect();
    // In a fixed order, so that the sums do not depend on how the instruments were ingested.
    rows.sort_by(|a, b| {
        (a.buy_date.0, a.multiple.to_bits(), a.sessions).cmp(&(
            b.buy_date.0,
            b.multiple.to_bits(),
            b.sessions,
        ))
    });
    for row in rows {
        if row.open {
            open += 1;
            continue;
        }
        let Some(decided) = population.session_of(row.decided_on) else {
            skipped += 1;
            continue;
        };
        let end = decided + 1 + row.sessions as usize;
        let (pop, mkt) = *cache.entry((decided, end)).or_insert_with(|| {
            (
                population.window_mean(decided, end),
                market.window_mean(decided, end),
            )
        });
        let (Some(pop), Some(mkt)) = (pop, mkt) else {
            skipped += 1;
            continue;
        };
        measured += 1;
        let days = row.sessions as f64;
        for (sums, value) in [
            (&mut mine, row.multiple - 1.0),
            (&mut theirs, pop),
            (&mut whole, mkt),
        ] {
            sums.trades += 1;
            sums.returns += value;
            sums.sessions += days;
        }
    }
    json!({
        "of": "the closed trades against the population and the market held over the same window: a trade decided on D, bought at the open of D+1 and sold at the open of session E is compared with the mean return of the instruments the population (or the market) held on D, valued from the open of D+1 to the open of E (equal weight, never sold, no cost). `return_per_day` is the sum of the returns over the sum of the trades' sessions, as the trade figures'; the strategy's trades carry the costs of the query (commission, slippage) and the baselines none, so ask with both at 0 to compare without them. Trades still held at the end are left out (`open`); `skipped` are the trades with a window not known for both.",
        "trades": measured,
        "open": open,
        "skipped": skipped,
        "strategy": mine.json(),
        "population": theirs.json(),
        "market": whole.json(),
        "difference": {
            "strategy_minus_population": mine.minus(&theirs),
            "population_minus_market": theirs.minus(&whole),
            "strategy_minus_market": mine.minus(&whole),
        },
    })
}

/// The strategy's return per held session beside the universe's and the market's.
fn population_baseline_json(
    followed: &Trace,
    population: &PopulationReturns,
    market: &PopulationReturns,
    series: Option<Series>,
) -> Value {
    let strategy_sums = |rows: &mut dyn Iterator<Item = &TradeRow>| {
        let (mut sum, mut days, mut n) = (0.0, 0u64, 0usize);
        for row in rows {
            sum += row.multiple - 1.0;
            days += row.sessions;
            n += 1;
        }
        (n, (days > 0).then(|| sum / days as f64))
    };
    let (trades, strategy) = strategy_sums(&mut followed.rows.iter());
    let minus = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => number(a - b),
        _ => Value::Null,
    };
    let (mine, universe, whole) = (strategy, population.total.per_day(), market.total.per_day());
    let mut years: std::collections::BTreeSet<i32> = population.by_year.keys().copied().collect();
    years.extend(market.by_year.keys());
    years.extend(followed.rows.iter().map(|r| year_of(r.buy_date)));
    let by_year: Vec<Value> = years
        .into_iter()
        .map(|year| {
            let (n, mine) =
                strategy_sums(&mut followed.rows.iter().filter(|r| year_of(r.buy_date) == year));
            let pop = population.by_year.get(&year).copied().unwrap_or_default();
            let mkt = market.by_year.get(&year).copied().unwrap_or_default();
            json!({
                "year": year,
                "strategy": {"trades": n, "return_per_day": mine.map_or(Value::Null, number)},
                "population": pop.json(),
                "market": mkt.json(),
                "strategy_minus_population": minus(mine, pop.per_day()),
                "population_minus_market": minus(pop.per_day(), mkt.per_day()),
            })
        })
        .collect();
    let mut answer = json!({
        "of": "three returns per session, to separate what the strategy adds from what its universe adds. `market`: the mean daily return of holding every instrument of the default universe (no market, sector, scale, price or `universe(…)` restriction). `population`: the same for the instruments the strategy's universe lets through, chosen each decision day D from what is known by D's close, bought at the open of D+1 and valued at the open of D+2 (never sold, no cost, equal weight; a member whose opens are missing is left out). `strategy`: its trades' return per held session (the sum of their returns over the sum of their sessions: `return_per_day` of the trade figures). `return_per_day` of a population is the mean over its days of the day's equal-weight mean; `pooled_return_per_day` weights every member-day alike. `strategy_minus_population` is what the strategy's Entry, Exit and selection add to its universe; `population_minus_market` is what the universe adds to the market. Years are by the fill day. The strategy's figure is per trade-session and the population's per instrument-session, so the two are close in kind, not the same quantity; no cost is taken from the population.",
        "strategy": {"trades": trades, "return_per_day": mine.map_or(Value::Null, number)},
        "population": population.total.json(),
        "market": market.total.json(),
        "difference": {
            "strategy_minus_population": minus(mine, universe),
            "population_minus_market": minus(universe, whole),
            "strategy_minus_market": minus(mine, whole),
        },
        "by_year": by_year,
        "same_window": same_window_json(followed, population, market),
    });
    if let Some(series) = series {
        let periods = |returns: &PopulationReturns| {
            let mut by: std::collections::BTreeMap<String, PopulationSums> = Default::default();
            for &(date, mean, count, sum) in &returns.daily {
                by.entry(series.period(date))
                    .or_default()
                    .add(mean, count, sum);
            }
            by
        };
        let (pop, mkt, mine) = (
            periods(population),
            periods(market),
            strategy_periods(followed, series),
        );
        let mut names: std::collections::BTreeSet<&String> = mine.keys().collect();
        names.extend(pop.keys());
        names.extend(mkt.keys());
        let rows: Vec<Value> = names
            .into_iter()
            .map(|period| {
                let a = mine.get(period).copied().unwrap_or_default();
                let b = pop.get(period).copied().unwrap_or_default();
                let c = mkt.get(period).copied().unwrap_or_default();
                json!({
                    "period": period,
                    "strategy": a.json(true),
                    "population": b.json(),
                    "market": c.json(),
                    "strategy_minus_population": minus(a.per_day(), b.per_day()),
                    "population_minus_market": minus(b.per_day(), c.per_day()),
                })
            })
            .collect();
        answer["series"] = json!({
            "by": series.name(),
            "of": "per period of the fill day. `strategy`: its trades' count, the sum of their returns and sessions, and `return_per_day` (sum_return / sessions). `population` and `market`: the days of the period, the sum of the days' mean returns (`return_per_day` is the mean over the days, as in the totals) and the member-days. The differences are of the periods' return per day; the strategy's and the population's are in kind close, not the same quantity (see `of` above).",
            "rows": rows,
        });
    }
    answer
}

/// The result of the accounts by instrument and the instruments' peaks.
fn summarize(
    instruments: &Instruments,
    from: Date,
    to: Date,
    accounts: HashMap<String, Account>,
    peaks: Vec<Peak>,
) -> Result<Value, QqlError> {
    // Per instrument qualified on the day of its highest high.
    struct Row<'a> {
        id: &'a str,
        peak: String,
        held: bool,
        account: Option<&'a Account>,
    }
    let mut rows: Vec<Row<'_>> = Vec::new();
    for peak in &peaks {
        let account = accounts.get(peak.id.as_str());
        let day = peak.date.to_string();
        rows.push(Row {
            id: &peak.id,
            held: account.is_some_and(|a| a.held_on(peak.date)),
            peak: day,
            account,
        });
    }
    let traded: Vec<&Row<'_>> = rows.iter().filter(|r| r.account.is_some()).collect();
    let growth = |r: &Row<'_>| r.account.map_or(f64::NAN, |a| a.growth);
    let counts: Vec<f64> = traded
        .iter()
        .map(|r| r.account.map_or(0.0, |a| a.trades as f64))
        .collect();
    let values: Vec<f64> = traded.iter().map(|r| growth(r)).collect();
    let held = rows.iter().filter(|r| r.held).count();
    let held_traded = traded.iter().filter(|r| r.held).count();
    let case = |r: &Row<'_>| {
        let a = r.account.expect("a traded instrument");
        json!({
            "instrument_id": r.id,
            "first_entry_date": a.first_date,
            "first_entry_price": a.first_price,
            "trades": a.trades,
            "e": number(a.growth),
            "peak_date": r.peak,
            "held_at_peak": r.held,
        })
    };
    let order: Vec<&Row<'_>> = by_growth(
        traded
            .iter()
            .copied()
            .filter(|r| growth(r).is_finite())
            .map(|r| (growth(r), r.id, r))
            .collect(),
    );
    let worst: Vec<Value> = order
        .iter()
        .take(instruments.top)
        .map(|r| case(r))
        .collect();
    let best: Vec<Value> = order
        .iter()
        .rev()
        .take(instruments.top)
        .map(|r| case(r))
        .collect();
    let total_trades: usize = counts.iter().sum::<f64>() as usize;
    // The two sides of E apart, sizes and all: which weighs more is not seen in a
    // histogram whose far spans are few and large.
    let (gain, gains) = side(values.iter().map(|e| e - 1.0).filter(|g| *g > 0.0));
    let (loss, losses) = side(values.iter().map(|e| 1.0 - e).filter(|g| *g > 0.0));
    Ok(json!({
        "kind": "instruments",
        "period": {"from": from.to_string(), "to": to.to_string()},
        "instruments": {
            "qualified_at_peak": rows.len(),
            "traded": traded.len(),
            "never_entered": rows.len() - traded.len(),
        },
        "trades": {"total": total_trades, "per_instrument": distribution(&counts)},
        "e": {
            "distribution": distribution(&values),
            "above_1": share(values.iter().filter(|v| **v > 1.0).count(), values.len()),
            "gains": gains,
            "losses": losses,
            "net": number(gain - loss),
            "gain_to_loss": if loss > 0.0 { number(gain / loss) } else { Value::Null },
            "tails": tails(&values),
            "histogram": histogram(&values),
        },
        "d": {
            "held": held,
            "not_held": rows.len() - held,
            "held_share": share(held, rows.len()),
            "held_share_of_traded": share(held_traded, traded.len()),
        },
        "worst": worst,
        "best": best,
    }))
}

/// The cases in the order of E, the least first: E to twelve significant digits, then the code.
/// The direct path and the engine's add up the same trades in another order, so two
/// instruments whose E is the same by the figures can lie 1e-14 apart, and `total_cmp` of the
/// raw values would put them in the order of that rounding (旧番号 1725). The `e` shown is the raw
/// figure; only the order is by the rounded one. Items are (E, code, the case).
fn by_growth<T>(mut items: Vec<(f64, &str, T)>) -> Vec<T> {
    let key = |e: f64| format!("{e:.11e}").parse().unwrap_or(e);
    items.sort_by(|a, b| key(a.0).total_cmp(&key(b.0)).then(a.1.cmp(b.1)));
    items.into_iter().map(|(_, _, t)| t).collect()
}

#[cfg(test)]
mod near_tie {
    use super::by_growth;

    /// Two E that differ in the last digits of the sum (the pair of 旧番号 1725, 3.8e12 apart by
    /// 5e-4) are ordered by the code, whichever side the rounding put them: the same on both
    /// paths. A real difference in the twelfth digit still orders by E.
    #[test]
    fn figures_equal_but_for_the_last_digits_are_ordered_by_the_code() {
        let direct = vec![
            (3867177576687.415, "13040", 0),
            (3867177576687.4155, "13020", 1),
        ];
        let engine = vec![
            (3867177576687.377, "13040", 0),
            (3867177576687.375, "13020", 1),
        ];
        assert_eq!(by_growth(direct), [1, 0]);
        assert_eq!(by_growth(engine), [1, 0]);
        let apart = vec![(1.000_000_000_1, "13020", 0), (1.0, "13040", 1)];
        assert_eq!(by_growth(apart), [1, 0]);
    }
}

/// One side of E over the instruments (those above 1, or those below 1), as figures to
/// read which side weighs more. `parts`: per instrument how far E is from 1 (above 0). The
/// instruments, the sum of the distances, the sums of the 1, 5 and 10 largest, and how
/// many equal parts would be as concentrated (the square of the sum over the sum of the
/// squares: as many as the instruments when all are equal, 1 when one made it all).
fn side(parts: impl Iterator<Item = f64>) -> (f64, Value) {
    let mut parts: Vec<f64> = parts.filter(|part| part.is_finite()).collect();
    parts.sort_by(|a, b| b.total_cmp(a));
    let sum: f64 = parts.iter().sum();
    let top = |most: usize| number(parts.iter().take(most).sum());
    let squares: f64 = parts.iter().map(|part| part * part).sum();
    let said = json!({
        "instruments": parts.len(),
        "sum": number(sum),
        "top_1_sum": top(1),
        "top_5_sum": top(5),
        "top_10_sum": top(10),
        "effective": if squares > 0.0 { number(sum * sum / squares) } else { Value::Null },
    });
    (sum, said)
}

/// The sizes the two tails of E are compared at beyond the histogram's ends.
const E_FAR: [f64; 3] = [3.0, 5.0, 10.0];

/// The two tails of E side by side, from the outside in: per size `times` (the
/// histogram's edges above 1, then [`E_FAR`]) the instruments that ended at `times` or
/// more with the sum of their E - 1, those that ended at 1 / `times` or less with the
/// sum of their 1 - E, and the gains' minus the losses' (instruments and sums). A size and
/// its inverse are as far from 1 on the histogram's scale.
fn tails(values: &[f64]) -> Value {
    let edges = e_edges();
    let sizes = edges[E_HALF as usize + 1..].iter().chain(&E_FAR);
    let tail = |far: &dyn Fn(f64) -> bool, part: &dyn Fn(f64) -> f64| -> (usize, f64) {
        let parts = values.iter().filter(|e| e.is_finite() && far(**e));
        (parts.clone().count(), parts.map(|e| part(*e)).sum())
    };
    let said =
        |(instruments, sum): (usize, f64)| json!({"instruments": instruments, "sum": number(sum)});
    sizes
        .map(|times| {
            let gains = tail(&|e| e >= *times, &|e| e - 1.0);
            let losses = tail(&|e| e <= 1.0 / times, &|e| 1.0 - e);
            json!({
                "times": times,
                "gains": said(gains),
                "losses": said(losses),
                "net_instruments": gains.0 as i64 - losses.0 as i64,
                "net": number(gains.1 - losses.1),
            })
        })
        .collect()
}

/// The instruments of each span of E: `from` is included and `to` excluded (null: no end).
fn histogram(values: &[f64]) -> Value {
    let edges = e_edges();
    let mut counts = [0_usize; E_SPANS + 2];
    for value in values {
        counts[edges.partition_point(|edge| edge <= value)] += 1;
    }
    let edge = |k: Option<&f64>| k.map_or(Value::Null, |edge| json!(edge));
    counts
        .iter()
        .enumerate()
        .map(|(k, count)| {
            let from = k.checked_sub(1).and_then(|k| edges.get(k));
            json!({"from": edge(from), "to": edge(edges.get(k)), "count": count})
        })
        .collect()
}

/// An instrument that qualified (rules 1〜7) on the day of its highest adjusted high of the
/// period, and that day.
struct Peak {
    id: String,
    date: Date,
}

/// Per instrument, the day of the highest adjusted high over `from..=to` (the first of equal
/// highs), for the instruments qualified on that day.
fn peaks(
    view: &View,
    from: Date,
    to: Date,
    restriction: qrp_dsl::Restriction,
    reference: &Program,
) -> Result<Vec<Peak>, QqlError> {
    let roots = [Root {
        program: Program::compile_shared(
            &format!("{}\ns.adj_high", crate::benchmark::inputs(restriction)),
            Mode::Feature,
            &[],
        )
        .expect("the high's expression checks")
        .with_population_of(reference),
        primary_admission: false,
        instrument: true,
    }];
    let n = view.instrument_ids().count();
    let mut best = vec![f64::NEG_INFINITY; n];
    let mut at: Vec<Option<(Date, bool)>> = vec![None; n];
    let scaled = scaled_budget(view.window_bytes(), roots.len());
    let result = qrp_data::with_window_bytes(scaled, || {
        stream(view, &roots, None, from, to, |day| {
            for i in 0..n {
                let high = day.values[0][i];
                if high > best[i] {
                    best[i] = high;
                    at[i] = Some((day.date, day.universe[i] == QualificationReason::Qualified));
                }
            }
            Ok(())
        })
    });
    result?;
    Ok(view
        .instrument_ids()
        .zip(at)
        .filter_map(|(id, at)| match at {
            Some((date, true)) => Some(Peak {
                id: id.to_owned(),
                date,
            }),
            _ => None,
        })
        .collect())
}

/// How many spans of E the histogram has on each side of 1 (each ×[`E_STEP`]), and the step:
/// equal on a log scale, so a gain and the loss it takes back are as wide (the user's pick,
/// 2026-11-28: 等比で5%ずつ). 1.05^14 ≈ 1.98 and 1.05^-14 ≈ 0.505; the rest fall in the ends.
const E_HALF: i32 = 14;
const E_STEP: f64 = 1.05;
const E_SPANS: usize = 2 * E_HALF as usize;

/// The ends of the spans of E in the output's histogram: 1.05^k for k = -14..=14, to 6 decimals.
fn e_edges() -> [f64; E_SPANS + 1] {
    std::array::from_fn(|i| {
        let edge = E_STEP.powi(i as i32 - E_HALF);
        (edge * 1e6).round() / 1e6
    })
}

use crate::exit::{decimal_of, engine_float as float_of};

/// The price a BUY fills at an unadjusted `open`, as the engine computes it (in decimal,
/// `open × (1 + slippage)`).
fn fill_price(open: f64, slippage_bps: f64) -> f64 {
    crate::exit::fill_decimal(open, slippage_bps).map_or(f64::NAN, float_of)
}

/// The price a SELL fills at an unadjusted `open` (in decimal, `open × (1 − slippage)`).
fn sell_price(open: f64, slippage_bps: f64) -> f64 {
    match (decimal_of(open), decimal_of(slippage_bps)) {
        (Some(open), Some(bps)) => float_of(open * (Decimal::ONE - bps / Decimal::from(10_000))),
        _ => f64::NAN,
    }
}

/// What [`direct`] gives: the accounts of the instruments that traded, the highest-high days
/// of the instruments in the universe then, and the watched instrument's trace.
type Followed = (HashMap<String, Account>, Vec<Peak>, Trace);

/// One day of the instrument followed by [`trace`].
struct TraceDay {
    date: String,
    /// The day's close, as traded (not adjusted for splits).
    close: f64,
    /// The day's open, high and low adjusted for splits, as `adj_close`.
    adj_open: f64,
    adj_high: f64,
    adj_low: f64,
    /// The day's close adjusted for splits (continuous across them).
    adj_close: f64,
    /// The day's volume adjusted for splits; NaN when it is not known.
    adj_volume: f64,
    /// The Entry's score; NaN when it is not known.
    signal: f64,
    /// The Exit Signal; NaN when it is not known or the definition has none.
    exit_signal: f64,
    /// The Filter's condition (true when the definition has none); `None` when unknown.
    condition: Option<bool>,
    qualified: bool,
    /// Why the instrument was or was not in the population on the day (rules 1〜7 and the
    /// Strategy's named instruments, markets and price band).
    reason: QualificationReason,
}

struct TraceSell {
    date: Date,
    price: f64,
    /// The rest of the holding (false: the half sold by exit1).
    all: bool,
}

struct TraceTrade {
    buy_date: Date,
    buy_price: f64,
    sells: Vec<TraceSell>,
}

/// A price level of the roles, on the axis of the adjusted prices.
struct TraceLevel {
    /// The expression, and what the line is.
    label: String,
    name: String,
    band: Option<&'static str>,
    values: Vec<f64>,
}

#[derive(Default)]
struct Trace {
    /// The Entry score at or above which the Entry holds.
    threshold: f64,
    exit_threshold: Option<f64>,
    days: Vec<TraceDay>,
    levels: Vec<TraceLevel>,
    levels_omitted: usize,
    /// Per instrument bought and held to the end from its first qualified day: what the
    /// money became (`overview`'s comparison).
    holds: Vec<f64>,
    /// The lit days (the Entry and the Filter held, with or without a position), and with
    /// `reentry` those that continued a run (no buy), and the most trades of one instrument
    /// held at once.
    lit_days: u64,
    continued_days: u64,
    max_open_seen: u32,
    trades: Vec<TraceTrade>,
    /// The Entry and the Exit graded apart ([`crate::grade`]); only a followed run of the
    /// strategy's own Entry gives it (not a trace, not every candidate's buy).
    grade: Option<Grade>,
    /// With `rows` asked for: every trade followed, in the order bought; the indices of the
    /// instruments are those of `ids`.
    rows: Vec<TradeRow>,
    ids: std::sync::Arc<[String]>,
    /// The terms of the Exit (its top-level `|`) the sales' `terms` index; empty when the
    /// terms were not asked for or `terms_unavailable` says why not.
    terms: Vec<String>,
    terms_unavailable: Option<&'static str>,
    /// With `parts` asked for: the terms of the Condition and of the Exit, day by day.
    parts: Option<TraceParts>,
    /// The columns of the rows: name, whether a condition, and how the days are put in one.
    columns: Vec<(String, bool, ColumnFold)>,
    /// How many buys each decision day (its day number) decided, after any cut.
    decided: HashMap<i32, usize>,
    /// With a `pick`: what the cut did.
    picks: PickCount,
    /// The decision days followed.
    sessions: u64,
}

/// One term of the Condition or of the Exit, and what it said on each day of the trace: one
/// character per day, `t` (true), `f` (false), `u` (unknown) or `-` (not decided: the Exit of a
/// day the instrument was not held).
struct TracePart {
    text: String,
    days: Vec<u8>,
}

#[derive(Default)]
struct TraceParts {
    condition: Vec<TracePart>,
    exit: Vec<TracePart>,
    /// Why the Exit's terms could not be told apart.
    exit_unavailable: Option<&'static str>,
}

/// One trade of an instrument, from its buy to the sale of the rest (or the period's end).
struct TradeRow {
    /// Its place in the order the trades were bought in.
    seq: usize,
    instrument: usize,
    /// The day number of the decision day (the session before the fill).
    decided_on: i32,
    buy_date: Date,
    buy_price: f64,
    /// The sales, the first stage's and the rest: date, price, and whether it is the rest.
    sells: Vec<TraceSell>,
    /// What the trade returned as a multiple of its cost; still held at the end: valued at
    /// the last close.
    multiple: f64,
    /// The sessions from the buy's fill to the final sale's fill (or the period's last).
    sessions: u64,
    open: bool,
    /// The lowest low and the highest high since the fill, and the lowest close, over the
    /// fill's price (slippage in) minus 1 (as `grade.exit.all_trades`): from the fill's
    /// session (its low and high included) to the session before the sale is decided, or to
    /// the last session while held. NaN until the trade ends.
    drawdown: f64,
    runup: f64,
    close_drawdown: f64,
    /// The final sale was decided by a delisting notice (not by the Exit).
    delisting: bool,
    /// The Exit terms true on the day the final sale was decided.
    terms: Vec<usize>,
    /// The columns' values on the decision day, and what the holding days said of each
    /// (both along the columns).
    values: Vec<f64>,
    folds: Vec<DayFold>,
    /// The sessions of the trade seen so far, the fill's included.
    days_held: u64,
    /// The trade was closed by the settlement of a delisted instrument at the latest close
    /// (quantity-engine.md §4.6a): `Some(true)` when a notice was usable before the delisting
    /// day (`NOTICE_UNSOLD`), `Some(false)` when it was not (`NO_NOTICE`).
    settlement: Option<bool>,
}

/// One instrument's days (close, Entry score, Filter condition) and trades, followed
/// instrument by instrument as in [`run`] (a fee table, the withheld tax and the query's
/// Settings are not applied).
pub fn trace(
    view: &mut View,
    instruments: &Instruments,
    instrument_id: &str,
) -> Result<Value, QqlError> {
    trace_lanes(view, instruments, instrument_id, false, false)
}

/// What [`follow_all`] gives.
pub struct FollowedAll {
    /// The instruments of the run, ascending.
    pub ids: Vec<String>,
    /// Per observed market day of the period: the date, the instruments in the population that
    /// day, and the lit ones (indices into `ids`, ascending).
    pub days: Vec<(String, Vec<u32>, Vec<u32>)>,
    /// Per trade, by instrument then buy date: the instrument, the buy date, the sales (date,
    /// whether it is the rest of the holding) and whether it was still open at the end.
    pub trades: Vec<FollowedTrade>,
}

pub struct FollowedTrade {
    pub instrument_id: String,
    pub buy_date: String,
    pub sells: Vec<(String, bool)>,
    pub open: bool,
}

/// Every instrument followed in one pass (the lanes share no cash, so each instrument's days
/// and trades are those [`trace`] gives for it alone): the roots are evaluated once over the
/// instruments, where a trace of each evaluates the cross-sectional nodes over all of them
/// again. For the external cross-check, which asks for every instrument.
pub fn follow_all(view: &mut View, instruments: &Instruments) -> Result<FollowedAll, QqlError> {
    let p = &instruments.portfolio;
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < p.from);
    let end = calendar.partition_point(|d| *d <= p.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に観測市場日がありません",
        ));
    }
    let lit = std::cell::RefCell::new(Vec::new());
    let (_, _, followed) = direct::<false>(
        view,
        p,
        calendar[first],
        calendar[end - 1],
        None,
        Follow::Own,
        TraceOptions {
            rows: true,
            reentry: instruments.reentry,
            lit: Some(&lit),
            ..TraceOptions::default()
        },
    )?;
    let ids = followed.ids.to_vec();
    let days = lit
        .into_inner()
        .into_iter()
        .map(|d| (d.date.to_string(), d.qualified, d.lit))
        .collect();
    let mut trades: Vec<FollowedTrade> = followed
        .rows
        .iter()
        .map(|t| FollowedTrade {
            instrument_id: ids[t.instrument].clone(),
            buy_date: t.buy_date.to_string(),
            sells: t
                .sells
                .iter()
                .map(|s| (s.date.to_string(), s.all))
                .collect(),
            open: !t.sells.iter().any(|s| s.all),
        })
        .collect();
    trades.sort_by(|a, b| (&a.instrument_id, &a.buy_date).cmp(&(&b.instrument_id, &b.buy_date)));
    Ok(FollowedAll { ids, days, trades })
}

/// One expression of a `chart(…)` statement, checked (strategy.md §2.2).
#[derive(Clone)]
pub struct ChartExpression {
    /// What the legend says.
    pub name: String,
    pub program: Program,
    /// A condition (drawn as marks or a band, its values true, false or unknown) rather than
    /// a number.
    pub condition: bool,
    /// A hindsight function of `program` (the window's lowest, highest, or whether the day is
    /// one): `program` is the expression inside it.
    pub hindsight: Option<qrp_strategy::script::ChartHindsight>,
}

/// A `chart(…)` statement as the screen draws it: lines and bars beside the price, or in a
/// pane of their own.
#[derive(Clone)]
pub struct ChartPlan {
    pub pane: bool,
    pub log: bool,
    pub hline: Option<f64>,
    pub ymin: Option<f64>,
    pub ymax: Option<f64>,
    pub lines: Vec<ChartExpression>,
    pub bars: Option<ChartExpression>,
    /// For conditions: the mark on the days they are true (`filled` or `hollow`), and whether
    /// the days are drawn as a band.
    pub mark: Option<&'static str>,
    pub band: bool,
}

/// The chart statements' values for `instrument_id` alone over the observed market days
/// `from`..=`to` (`{"instrument_id", "evaluated_from", "days", "charts": [{"pane", "log", "hline", "ymin",
/// "ymax", "lines": [{"name", "values"}], "bars": {"name", "values"} | null}]}`; a value is null
/// where not known, and on the days before `evaluated_from` when a line needs more history than
/// the period's start has). The expressions are evaluated on their own, not with a Strategy's roles,
/// so the screen asks for them beside a trace it has instead of evaluating the Strategy
/// again; the cross-sectional nodes (`rank` and the like) are still computed over every
/// instrument. A line that is not in a pane is a price: one in traded prices is brought to the
/// price chart's axis (the adjusted prices) by the day's split scale, as the trace's levels are.
pub fn charts(
    view: &View,
    plans: &[ChartPlan],
    instrument_id: &str,
    from: Date,
    to: Date,
) -> Result<Value, QqlError> {
    if !view.instrument_ids().any(|id| id == instrument_id) {
        return Err(QqlError::new(
            "QQL_UNKNOWN_CODE",
            format!("銘柄 `{instrument_id}` はデータにありません"),
        ));
    }
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < from);
    let end = calendar.partition_point(|d| *d <= to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に観測市場日がありません",
        ));
    }
    if plans.is_empty() {
        // Nothing to evaluate (and an evaluation without a root has no universe).
        return Ok(json!({"instrument_id": instrument_id, "days": [], "charts": []}));
    }
    let expressions: Vec<(&ChartExpression, bool)> = plans
        .iter()
        .flat_map(|plan| {
            plan.lines.iter().chain(plan.bars.iter()).map(move |e| {
                (
                    e,
                    !plan.pane && !e.condition && e.program.outputs_traded_price(),
                )
            })
        })
        .collect();
    let scaled = expressions.iter().any(|(_, traded)| *traded);
    let mut roots: Vec<Root> = expressions
        .iter()
        .map(|(e, _)| Root {
            program: e.program.clone().broadcast_to_instruments(),
            primary_admission: false,
            instrument: !matches!(e.program.output_type().scope, Some(Scope::Market)),
        })
        .collect();
    // The split scale of a day: the adjusted close over the traded one.
    let scale = roots.len();
    if scaled {
        for text in ["s.adj_close", "s.close"] {
            roots.push(Root {
                program: Program::compile_shared(
                    &format!("{DEFAULT_INPUTS}\n{text}"),
                    Mode::Feature,
                    &[],
                )
                .expect("a price expression checks")
                .with_population_of(&expressions[0].0.program),
                primary_admission: false,
                instrument: true,
            });
        }
    }
    // A line can read further back than the period's start allows: the values are computed
    // from the first day with the history they need, and the days before it are unknown (null),
    // so the series stay on the days asked for (the trace's levels start there instead).
    // A hindsight function reads `k` days past each side of a day: the values are computed
    // over the period widened by the largest `k` (where the data has the days), so that a day
    // of the period does not depend on where the period ends; the widened days are not returned.
    let reach = expressions
        .iter()
        .filter_map(|(e, _)| e.hindsight.map(|h| h.k))
        .max()
        .unwrap_or(0);
    let lead = first.saturating_sub(reach);
    let last = (end + reach).min(calendar.len());
    let evaluated = {
        let programs: Vec<&Program> = roots.iter().map(|r| &r.program).collect();
        match qrp_dsl::earliest_from(&programs, view, calendar[last - 1]) {
            Ok(Some(earliest)) if earliest > calendar[lead] => {
                lead + calendar[lead..last].partition_point(|d| *d < earliest)
            }
            _ => lead,
        }
    };
    let mut days: Vec<String> = calendar[lead..evaluated]
        .iter()
        .map(ToString::to_string)
        .collect();
    let mut columns: Vec<Vec<f64>> = vec![vec![f64::NAN; evaluated - lead]; expressions.len()];
    let value = |day: &Day, k: usize| day.values[k].first().copied().unwrap_or(f64::NAN);
    stream_instrument(
        view,
        &roots,
        instrument_id,
        calendar[evaluated.min(last - 1)],
        calendar[last - 1],
        |day: Day| {
            days.push(day.date.to_string());
            let ratio = if scaled {
                value(&day, scale) / value(&day, scale + 1)
            } else {
                1.0
            };
            for (k, (_, traded)) in expressions.iter().enumerate() {
                let x = value(&day, k);
                columns[k].push(if *traded { x * ratio } else { x });
            }
            Ok(())
        },
    )?;
    for ((e, _), column) in expressions.iter().zip(columns.iter_mut()) {
        if let Some(h) = e.hindsight {
            *column = hindsight_values(column, h);
        }
    }
    // Back to the days asked for.
    let (skip, take) = (first - lead, end - first);
    days.drain(..skip);
    days.truncate(take);
    for column in &mut columns {
        column.drain(..skip.min(column.len()));
        column.truncate(take);
    }
    let number = |x: f64| if x.is_finite() { json!(x) } else { Value::Null };
    let mut next = 0;
    let mut series = |e: &ChartExpression, plan: &ChartPlan| {
        let column = &columns[next];
        next += 1;
        if e.condition {
            // True, false or unknown (null): an unknown day is not drawn as false.
            let values: Vec<Value> = column
                .iter()
                .map(|x| {
                    if x.is_finite() {
                        json!(*x != 0.0)
                    } else {
                        Value::Null
                    }
                })
                .collect();
            json!({"name": e.name, "kind": "condition", "values": values, "mark": plan.mark, "band": plan.band})
        } else {
            let values: Vec<Value> = column.iter().map(|x| number(*x)).collect();
            json!({"name": e.name, "kind": "number", "values": values})
        }
    };
    let charts: Vec<Value> = plans
        .iter()
        .map(|plan| {
            let lines: Vec<Value> = plan.lines.iter().map(|e| series(e, plan)).collect();
            let bars = plan.bars.as_ref().map(|e| series(e, plan));
            json!({
                "pane": plan.pane,
                "log": plan.log,
                "hline": plan.hline,
                "ymin": plan.ymin,
                "ymax": plan.ymax,
                "lines": lines,
                "bars": bars,
            })
        })
        .collect();
    // The first day the values are computed on: the days before it are null.
    let evaluated_from = calendar[evaluated.clamp(first, end - 1)].to_string();
    Ok(json!({
        "instrument_id": instrument_id,
        "evaluated_from": evaluated_from,
        "days": days,
        "charts": charts,
    }))
}

/// A hindsight function over a column of `x`'s values: per day `t`, the lowest or highest of
/// `x` over [t − k, t + k], or (`IsMin`/`IsMax`) 1 or 0 for whether `x[t]` is it (a tie counts).
/// A day whose window leaves the column, or holds a value that is not known, is not known
/// (NaN): nothing is filled in.
fn hindsight_values(x: &[f64], h: qrp_strategy::script::ChartHindsight) -> Vec<f64> {
    use qrp_strategy::script::HindsightKind;
    (0..x.len())
        .map(|t| {
            if t < h.k || t + h.k >= x.len() {
                return f64::NAN;
            }
            let window = &x[t - h.k..=t + h.k];
            if window.iter().any(|v| !v.is_finite()) {
                return f64::NAN;
            }
            let low = window.iter().copied().fold(f64::INFINITY, f64::min);
            let high = window.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            match h.kind {
                HindsightKind::Min => low,
                HindsightKind::Max => high,
                HindsightKind::IsMin => f64::from(u8::from(x[t] <= low)),
                HindsightKind::IsMax => f64::from(u8::from(x[t] >= high)),
            }
        })
        .collect()
}

/// [`trace`] that also says, per day, whether each term of the Condition (its top-level
/// `&`) and of the Exit (its top-level `|`) held: `parts`. Every term is evaluated as a role of
/// its own, which costs about one more role each.
pub fn trace_with_parts(
    view: &mut View,
    instruments: &Instruments,
    instrument_id: &str,
) -> Result<Value, QqlError> {
    trace_lanes(view, instruments, instrument_id, false, true)
}

/// [`trace`] evaluating every instrument even when the roots read no other instrument
/// than their own (which `trace_with` then leaves out): the answer is the same, only slower; for
/// checking that it is.
pub fn trace_all_instruments(
    view: &mut View,
    instruments: &Instruments,
    instrument_id: &str,
) -> Result<Value, QqlError> {
    trace_lanes(view, instruments, instrument_id, true, false)
}

fn trace_lanes(
    view: &mut View,
    instruments: &Instruments,
    instrument_id: &str,
    all_lanes: bool,
    parts: bool,
) -> Result<Value, QqlError> {
    let p = &instruments.portfolio;
    if !view.instrument_ids().any(|id| id == instrument_id) {
        return Err(QqlError::new(
            "QQL_UNKNOWN_CODE",
            format!("銘柄 `{instrument_id}` はデータにありません"),
        ));
    }
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < p.from);
    let end = calendar.partition_point(|d| *d <= p.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に観測市場日がありません",
        ));
    }
    let (from, to) = (calendar[first], calendar[end - 1]);
    let (_, _, trace) = direct::<true>(
        view,
        p,
        from,
        to,
        Some(instrument_id),
        Follow::Own,
        TraceOptions {
            all_lanes,
            parts,
            reentry: instruments.reentry,
            ..TraceOptions::default()
        },
    )?;
    let (code, name) = qrp_strategy::instrument_label(view, instrument_id, to);
    let number = |x: f64| if x.is_finite() { json!(x) } else { Value::Null };
    // The days that were not in the population, counted by the reason (the codes of the
    // decisions' `not_qualified`): says why an instrument never qualified.
    let mut not_qualified = std::collections::BTreeMap::<&str, usize>::new();
    for d in trace.days.iter().filter(|d| !d.qualified) {
        *not_qualified.entry(d.reason.code()).or_default() += 1;
    }
    let mut traced = json!({
        "instrument_id": instrument_id,
        "code": code,
        "name": name,
        // The levels' history can start the days later than asked.
        "period": {
            "from": trace.days.first().map_or_else(|| from.to_string(), |d| d.date.clone()),
            "to": to.to_string(),
        },
        "days": {
            "date": trace.days.iter().map(|d| d.date.as_str()).collect::<Vec<_>>(),
            "close": trace.days.iter().map(|d| number(d.close)).collect::<Vec<_>>(),
            "adj_open": trace.days.iter().map(|d| number(d.adj_open)).collect::<Vec<_>>(),
            "adj_high": trace.days.iter().map(|d| number(d.adj_high)).collect::<Vec<_>>(),
            "adj_low": trace.days.iter().map(|d| number(d.adj_low)).collect::<Vec<_>>(),
            "adj_close": trace.days.iter().map(|d| number(d.adj_close)).collect::<Vec<_>>(),
            "adj_volume": trace.days.iter().map(|d| number(d.adj_volume)).collect::<Vec<_>>(),
            "signal": trace.days.iter().map(|d| number(d.signal)).collect::<Vec<_>>(),
            "exit_signal": trace.days.iter().map(|d| number(d.exit_signal)).collect::<Vec<_>>(),
            "condition": trace.days.iter().map(|d| d.condition).collect::<Vec<_>>(),
            "qualified": trace.days.iter().map(|d| d.qualified).collect::<Vec<_>>(),
            "not_qualified": not_qualified,
        },
        "threshold": number(trace.threshold),
        "exit_threshold": trace.exit_threshold,
        "levels": trace.levels.iter().map(|l| json!({
            "label": l.label,
            "name": l.name,
            "band": l.band,
            "values": l.values.iter().map(|v| number(*v)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "levels_omitted": trace.levels_omitted,
        "trades": trace.trades.iter().map(|t| json!({
            "buy_date": t.buy_date,
            "buy_price": number(t.buy_price),
            "sells": t.sells.iter().map(|s| json!({
                "date": s.date, "price": number(s.price), "all": s.all,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    if let Some(parts) = &trace.parts {
        let list = |terms: &[TracePart]| {
            terms
                .iter()
                .map(|t| {
                    json!({
                        "text": t.text,
                        "days": String::from_utf8_lossy(&t.days),
                    })
                })
                .collect::<Vec<_>>()
        };
        traced["parts"] = json!({
            "condition": list(&parts.condition),
            "exit": list(&parts.exit),
            "exit_unavailable": parts.exit_unavailable,
        });
    }
    Ok(traced)
}

/// The trades of [`run_in`] followed instrument by instrument from the evaluated Entry and
/// Exit, without the engine: no cash, budget or lots. Each Entry (a qualified instrument
/// whose Entry reaches the threshold and whose Exit does not hold) is bought at the next
/// open; the position is sold by the Exit (and exit1) as [`crate::exit`] sells it.
/// Returns the accounts by instrument and the instruments' peaks.
/// What a trace adds to a followed run: evaluating every instrument even where one alone gives
/// the same answer, and the terms of the roles.
#[derive(Clone, Copy, Default)]
struct TraceOptions<'a> {
    /// With `rows`: the columns of the trade rows.
    columns: &'a [ColumnRun],
    all_lanes: bool,
    /// Grade the Entry and the Exit apart (a followed run of the strategy's own buys).
    grade: bool,
    /// Keep every trade (`Trace::rows`).
    rows: bool,
    /// With `rows`: find the terms of the Exit that were true at each sale.
    terms: bool,
    /// A trace: say per day whether each term of the Condition (its top-level `&`) and of the
    /// Exit (its top-level `|`) held ([`Trace::parts`]).
    parts: bool,
    /// The run of the portfolio followed (its set's definition and parameters).
    run: usize,
    /// Cut each day's candidates to `k` (by score, or drawn).
    pick: Option<Pick>,
    /// Buy once for each run of lit days, whatever is held ([`Instruments::reentry`]).
    reentry: bool,
    /// Where each day's qualified count and lit instruments go ([`follow_all`]).
    lit: Option<&'a std::cell::RefCell<Vec<LitDay>>>,
    /// Tell, for each day that decided buys, the instruments held then ([`FollowDay`]).
    record_held: bool,
    /// Where each day's universe and open go, for the return of holding the universe
    /// ([`PopulationReturns`]).
    population: Option<&'a std::cell::RefCell<PopulationReturns>>,
    /// With `rows`: where each trade goes as it ends instead of being kept in `Trace::rows`
    /// (its place in the order the trades were bought in, the trade, the instrument's id and
    /// the columns' values as numbers), so that a run of millions of trades holds only the ones
    /// not yet ended.
    sink: Option<&'a RowSink<'a>>,
    /// Only these instruments buy (a run of every candidate, split over threads).
    shard: Option<Shard>,
}

/// A run's follow of one day that another run evaluated: the day (the roots' values the two
/// runs share, the first run's own roots taken out), whether that run decided buys on it, and
/// with [`TraceOptions::record_held`] the instruments it held on such a day.
type FollowDay<'a> = dyn FnMut(&Day, bool, &[u32]) -> Result<(), QqlError> + 'a;

/// Takes a day a run has followed, with what it decided: as [`FollowDay`], the day itself.
type HandDay<'a> = dyn FnMut(Day, bool, &[u32]) -> Result<(), QqlError> + 'a;

/// Gives a run its days: calls the run's [`FollowDay`] once for each day, in order.
type GiveDays<'a> = dyn FnMut(&mut FollowDay<'_>) -> Result<(), QqlError> + 'a;

/// What a followed run buys and where its days come from.
enum Follow<'a> {
    /// The strategy's own buys (the Entry and the Filter), on the days it evaluates.
    Own,
    /// [`Follow::Own`], handing each day on once it is followed, with what it decided: the
    /// expectation's run follows the same days, so they are evaluated once.
    OwnThen(&'a mut HandDay<'a>),
    /// In place of the Entry and the Filter, every qualified instrument-day is a candidate
    /// that buys (the `expected` baseline's trades), on the days another run decided buys
    /// and but for the instruments it held: the days come from that run, which the giver
    /// runs, in place of an evaluation.
    EveryCandidate(&'a mut GiveDays<'a>),
}

/// See [`TraceOptions::sink`].
type RowSink<'a> = std::cell::RefCell<dyn FnMut(usize, &TradeRow, &str, &[f64]) + 'a>;

/// One observed market day of a followed run: how many instruments were in the population
/// and which were lit (the Entry at or above its threshold, the Filter true), as indices of
/// the run's instruments.
struct LitDay {
    date: Date,
    qualified: Vec<u32>,
    lit: Vec<u32>,
}

/// What a held position needs to find its own records when it is sold: whether it was the
/// instrument's first trade, its span in the instrument's held days, its trade in the trace,
/// and its trade in the grade.
#[derive(Clone, Copy)]
struct Own {
    first: bool,
    span: usize,
    trace: usize,
    grade: u32,
}

/// The answer's `entries` of a run with `reentry`: the lit days, those that only continued a
/// run (no buy), the most trades of one instrument held at once, and the share of all trades
/// the ten most traded instruments made.
fn entries_json(followed: &Trace, accounts: &HashMap<String, Account>) -> Value {
    let mut counts: Vec<usize> = accounts.values().map(|a| a.trades).collect();
    counts.sort_unstable_by(|a, b| b.cmp(a));
    let total: usize = counts.iter().sum();
    let top: usize = counts.iter().take(10).sum();
    json!({
        "lit_days": followed.lit_days,
        "continued_days": followed.continued_days,
        "continued_share": if followed.lit_days == 0 {
            Value::Null
        } else {
            number(followed.continued_days as f64 / followed.lit_days as f64)
        },
        "max_open_seen": followed.max_open_seen,
        "top10_share": if total == 0 { Value::Null } else { number(top as f64 / total as f64) },
    })
}

fn direct<const TRACE: bool>(
    view: &View,
    p: &portfolio::Portfolio,
    from: Date,
    to: Date,
    watch: Option<&str>,
    follow: Follow<'_>,
    options: TraceOptions<'_>,
) -> Result<Followed, QqlError> {
    let TraceOptions {
        columns: row_columns,
        all_lanes,
        grade: graded,
        rows: with_rows,
        terms: with_terms,
        parts,
        run,
        pick,
        reentry,
        lit: lit_sink,
        record_held,
        population,
        sink,
        shard,
    } = options;
    let (every_candidate, give, next) = match follow {
        Follow::Own => (false, None, None),
        Follow::OwnThen(next) => (false, None, Some(next)),
        Follow::EveryCandidate(give) => (true, Some(give), None),
    };
    let with_parts = TRACE && parts;
    let set = &p.sets[p.runs[run].set];
    // The run's allocation (a variant's `exit1_ratio`) is in place of the definition's, as the
    // preview of a window reads it.
    let mut written = set.definition.clone();
    if let Some(allocation) = p.runs[run].allocation {
        written.exit1_ratio = allocation.exit1_ratio;
    }
    let definition = &written;
    use crate::exit::{Held, Sale, TrackStep, context_of, update_tracks};
    use qrp_dsl::Cell;
    use qrp_engine::{PositionContext, SnapshotCell};
    use qrp_strategy::{ExitCells, ExitRule, Scratch, Strategy, cell_of};

    let parameters: Vec<(&str, qrp_dsl::ParamValue)> =
        set.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let checked = |d: Vec<qrp_strategy::RoleDiagnostic>| {
        let d = &d[0];
        QqlError::new(d.diagnostic.code, d.diagnostic.message.clone())
    };
    let strategy = Strategy::compile(definition, &parameters).map_err(checked)?;
    let entry = strategy.entry.clone();
    let filter = strategy.filter.clone();
    let threshold = strategy.entry_threshold;
    let exit_threshold = strategy.exit_threshold;
    let exit_signal = if TRACE {
        strategy.exit_signal.clone()
    } else {
        None
    };
    // Only a trace draws the levels.
    let (levels, levels_omitted) = if TRACE {
        strategy.price_levels(MAX_LEVELS)
    } else {
        (Vec::new(), 0)
    };
    let rule = ExitRule::of(strategy, definition);
    // The Exit of the market (`exit`) holds for an instrument not held as for one held: it
    // stops a buy. The `exit_held` is read only while held (strategy.md §4.5).
    let market_exit = rule.market_exit_column();
    // The terms of the Exit (its top-level `|`), each checked as an Exit of its own, to say
    // which were true when a position was sold. Only where a term alone sees what the whole
    // Exit sees: the same snapshots, no running tracks, no Exit Signal folded in.
    let mut term_texts: Vec<String> = Vec::new();
    let mut term_rules: Vec<ExitRule> = Vec::new();
    let mut terms_unavailable: Option<&'static str> = None;
    if (with_rows && with_terms) || with_parts {
        if definition.exit_signal.is_some() {
            terms_unavailable = Some("Exit Signal があるため、Exit の項に分けられません");
        } else if !rule.tracks().is_empty() {
            terms_unavailable =
                Some("Exit が保有中の高値・安値の追跡を読むため、項に分けられません");
        } else {
            // The Exit of the market's terms, then the `exit_held`'s.
            if !definition.exit.trim().is_empty() {
                term_texts = split_or(&definition.exit);
            }
            let market_terms = term_texts.len();
            if let Some(held) = definition.exit_held.as_deref() {
                term_texts.extend(split_or(held));
            }
            if term_texts.len() > 1 {
                // Each term as an Exit of the definition's own: the other terms stay written
                // in it as `term | (term & others)`, which is the term (absorption, in the
                // three-valued logic too), so that every `$parameter` stays used (the check
                // refuses an unused one) and the term decides alone.
                for (at, text) in term_texts.iter().enumerate() {
                    let others: Vec<&str> = term_texts
                        .iter()
                        .enumerate()
                        .filter(|(k, _)| *k != at)
                        .map(|(_, t)| t.as_str())
                        .collect();
                    let mut alone = definition.clone();
                    // A term of the market stays the Exit; the others stay written beside it
                    // in the `exit_held` (where they may read the position). A term of the
                    // `exit_held` is the `exit_held` of the rule alone.
                    let alone_text = if others.is_empty() {
                        text.clone()
                    } else {
                        format!("({text}) | (({text}) & ({}))", others.join(" | "))
                    };
                    if at < market_terms {
                        alone.exit = text.clone();
                        alone.exit_held = (!others.is_empty())
                            .then(|| format!("({text}) & ({})", others.join(" | ")));
                    } else {
                        alone.exit = String::new();
                        alone.exit_held = Some(alone_text);
                    }
                    // Without the first stage the share it sells goes too (the check refuses a
                    // ratio with no `exit1`).
                    alone.exit1 = None;
                    alone.exit1_ratio = None;
                    alone.exit_signal = None;
                    alone.exit_threshold = None;
                    match Strategy::compile(&alone, &parameters) {
                        Ok(checked) => {
                            let term = ExitRule::of(checked, &alone);
                            if term.snapshots().len() == rule.snapshots().len()
                                && term.tracks().is_empty()
                            {
                                term_rules.push(term);
                            } else {
                                terms_unavailable =
                                    Some("Exit の項の追跡が全体の Exit と合いません");
                                break;
                            }
                        }
                        Err(_) => {
                            terms_unavailable =
                                Some("Exit の項を単独の Exit として検査できませんでした");
                            break;
                        }
                    }
                }
            }
            if terms_unavailable.is_some() {
                term_texts.clear();
                term_rules.clear();
            }
        }
    }
    // The terms of the Condition (its top-level `&`), each as a Condition of its own. The other
    // terms stay written in it as `term & (term | others)`, which is the term (absorption, in
    // the three-valued logic too), so that every `$parameter` and `import` stays used.
    let mut condition_texts: Vec<String> = Vec::new();
    let mut condition_programs: Vec<Program> = Vec::new();
    // A Condition of one term is that term: its answer is the Condition's own (no root of its own).
    let mut condition_single = false;
    if with_parts && let Some(text) = definition.filter.as_deref() {
        let texts = split_top(text, '&');
        if texts.len() == 1 {
            condition_texts = texts;
            condition_single = true;
        } else if texts.len() > 1 {
            for (at, term) in texts.iter().enumerate() {
                let others: Vec<&str> = texts
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| *k != at)
                    .map(|(_, t)| t.as_str())
                    .collect();
                let mut alone = definition.clone();
                alone.filter = Some(format!("({term}) & (({term}) | ({}))", others.join(" & ")));
                let program = Strategy::compile(&alone, &parameters)
                    .ok()
                    .and_then(|checked| checked.filter);
                match program {
                    Some(program) => condition_programs.push(program),
                    None => {
                        condition_programs.clear();
                        break;
                    }
                }
            }
            if !condition_programs.is_empty() {
                condition_texts = texts;
            }
        }
    }
    // The price roots are evaluated with the Strategy's roles: the same universe.
    let inputs = crate::benchmark::inputs(definition.restriction());
    // The prices share the roles' population (a dynamic `universe` term included).
    let population_of = entry.clone();
    let price = |text: &str| Root {
        program: Program::compile_shared(&format!("{inputs}\n{text}"), Mode::Feature, &[])
            .expect("a price's expression checks")
            .with_population_of(&population_of),
        primary_admission: false,
        instrument: true,
    };
    let mut roots = vec![Root {
        program: entry.broadcast_to_instruments(),
        primary_admission: true,
        instrument: true,
    }];
    // The Filter's condition, when the definition has one: the Entry counts only where it
    // holds (an unknown one does not).
    let filter_root = filter.map(|program| {
        roots.push(Root {
            program: program.broadcast_to_instruments(),
            primary_admission: true,
            instrument: true,
        });
        roots.len() - 1
    });
    let mut condition_roots: Vec<usize> = Vec::new();
    if condition_single {
        condition_roots.extend(filter_root);
    }
    for program in &condition_programs {
        condition_roots.push(roots.len());
        roots.push(Root {
            program: program.clone().broadcast_to_instruments(),
            primary_admission: true,
            instrument: true,
        });
    }
    let first_column = roots.len();
    for program in rule.columns() {
        roots.push(Root {
            program: program.clone().broadcast_to_instruments(),
            primary_admission: false,
            instrument: true,
        });
    }
    let columns: Vec<usize> = (first_column..roots.len()).collect();
    // The markets of each term's own Exit.
    let first_term = roots.len();
    let mut term_columns: Vec<Vec<usize>> = Vec::new();
    for term in &term_rules {
        let markets = term.snapshot_start();
        let mut at = Vec::new();
        for program in term.columns().into_iter().take(markets) {
            at.push(roots.len());
            roots.push(Root {
                program: program.clone().broadcast_to_instruments(),
                primary_admission: false,
                instrument: true,
            });
        }
        term_columns.push(at);
    }
    // The roots of this run alone: a run fed with its days ([`TraceOptions::tee`]) has none.
    let own_roots = first_term..roots.len();
    // The trade rows' columns, as their own roots.
    let mut column_roots: Vec<usize> = Vec::new();
    if with_rows {
        for column in row_columns {
            column_roots.push(roots.len());
            roots.push(Root {
                program: column.program.clone().broadcast_to_instruments(),
                primary_admission: false,
                instrument: true,
            });
        }
    }
    let open = roots.len();
    roots.push(price("s.adj_open"));
    let high = roots.len();
    roots.push(price("s.adj_high"));
    let low = roots.len();
    roots.push(price("s.adj_low"));
    let close = roots.len();
    roots.push(price("s.adj_close"));
    let raw_close = roots.len();
    roots.push(price("s.close"));
    let raw_open = roots.len();
    roots.push(price("s.open"));
    // The session's adjustment factor row, a day without a price row included: the conversion
    // of the shares the engine makes at that open.
    let factor = roots.len();
    roots.push(price("s.adjustment_factor"));
    // The unadjusted high and low, only for a rule that reads them: the engine follows them in
    // the prices traded, and the Exit must read the same bits.
    let raw_high = rule.reads_high().then(|| {
        roots.push(price("s.high"));
        roots.len() - 1
    });
    let raw_low = rule.reads_low().then(|| {
        roots.push(price("s.low"));
        roots.len() - 1
    });
    // Only a trace shows the volume: the search over all instruments does not read it.
    let volume = roots.len();
    if TRACE {
        roots.push(price("s.adj_volume"));
    }
    let exit_signal_root = exit_signal.map(|program| {
        roots.push(Root {
            program: program.broadcast_to_instruments(),
            primary_admission: true,
            instrument: true,
        });
        roots.len() - 1
    });
    let first_level = roots.len();
    let traded: Vec<bool> = levels
        .iter()
        .map(|level| level.program.outputs_traded_price())
        .collect();
    let mut level_rows: Vec<TraceLevel> = levels
        .iter()
        .map(|level| TraceLevel {
            label: level.program.expression_text().to_owned(),
            name: level.name.clone(),
            band: level.band.map(|line| match line {
                BandLine::Upper => "upper",
                BandLine::Middle => "middle",
                BandLine::Lower => "lower",
            }),
            values: Vec::new(),
        })
        .collect();
    for level in levels {
        roots.push(Root {
            program: level.program,
            primary_admission: false,
            instrument: true,
        });
    }
    // A level can read further back than the roles, which the period's start was chosen for:
    // the trace starts where the lines have their history (a few days at the calendar's start).
    let from = if TRACE || lit_sink.is_some() {
        let programs: Vec<&Program> = roots.iter().map(|r| &r.program).collect();
        match qrp_dsl::earliest_from(&programs, view, to) {
            Ok(Some(earliest)) if earliest > from => earliest,
            _ => from,
        }
    } else {
        from
    };

    let (fill, keep) = {
        let (c, s) = (p.costs.commission_rate, p.costs.slippage_bps / 10_000.0);
        (1.0 + s, (1.0 - s) * (1.0 - c) / (1.0 + c))
    };
    let buy_cost = 1.0 + p.costs.commission_rate;
    let snapshots = rule.snapshots();
    let first_snapshot = rule.snapshot_start();
    let tracks = rule.tracks();
    let follows_close_high = rule.reads_close_high();
    let per = snapshots.len() + tracks.len();
    let track_starts: Vec<usize> = (0..tracks.len()).map(|t| rule.track_start(t)).collect();

    // A trace evaluates the roots for the watched instrument only: the others cannot change a
    // value of it but through a cross-sectional node (`rank` and the like), which the
    // evaluation still computes over every instrument, and the instruments are followed one by
    // one (no cash shared), so nothing else of the answer depends on them.
    let alone = if TRACE
        && !all_lanes
        && let Some(id) = watch
        && view.instrument_ids().any(|x| x == id)
    {
        Some(id)
    } else {
        None
    };
    let ids: std::sync::Arc<[String]> = match alone {
        Some(id) => std::sync::Arc::from(vec![id.to_owned()]),
        None => view.instrument_ids().map(str::to_owned).collect(),
    };
    let n = ids.len();
    // The delisting notices of the lanes (strategy.md §4.3a), as the portfolio reads them:
    // no purchase from the decision day a notice is usable on, and a holding is sold then.
    let notices = {
        let names: Vec<&str> = ids.iter().map(String::as_str).collect();
        qrp_data::DelistingGate::new(view, &names)
    };
    // Only `direct::<true>` records a trace: the other one compiles without it.
    let target = if TRACE {
        watch.and_then(|id| ids.iter().position(|x| x == id))
    } else {
        None
    };
    // Only the strategy's own buys are graded (not every candidate's, not a trace).
    let mut grade = (!TRACE && !every_candidate && graded).then(|| Grade::new(n, keep, buy_cost));
    let mut trace = Trace {
        threshold,
        exit_threshold,
        levels_omitted,
        ..Trace::default()
    };
    if with_parts {
        let part = |text: &String| TracePart {
            text: text.clone(),
            days: Vec::new(),
        };
        trace.parts = Some(TraceParts {
            condition: condition_texts.iter().map(part).collect(),
            exit: term_texts.iter().map(part).collect(),
            exit_unavailable: terms_unavailable,
        });
    }
    let mut accounts: Vec<Account> = (0..n).map(|_| Account::default()).collect();
    // Per instrument: held or bought at the next open.
    let mut busy = vec![false; n];
    // With `reentry`, per instrument whether a run of lit days is on (its first day was the buy
    // decision, bought or not); the trades held now and the most at once; the lit days that
    // only continued a run. Per held position, what its sale needs to find its own records
    // (an instrument can hold several).
    let mut streak = vec![false; n];
    let mut open_now = vec![0_u32; n];
    let mut max_open: u32 = 0;
    let mut continued: u64 = 0;
    let mut owns: Vec<Own> = Vec::new();
    let mut last_close = vec![f64::NAN; n];
    // The BUYs decided yesterday, with their snapshot cells (`per` each).
    let mut buys: Vec<u32> = Vec::new();
    // The Entry's score on the day each of them was decided.
    let mut buy_scores: Vec<f64> = Vec::new();
    let mut buy_cells: Vec<(f64, bool)> = Vec::new();
    // The columns' values on the decision day of each buy, along `buys`.
    let mut buy_values: Vec<f64> = Vec::new();
    // The positions held, their fill session and snapshot cells (`per` each).
    let mut held: Vec<Held> = Vec::new();
    let mut filled: Vec<u64> = Vec::new();
    // The lowest close of each held trade so far (the entry price's base is applied when the
    // trade ends): beside the positions, so that a day's update does not reach into the rows.
    let mut close_lows: Vec<f64> = Vec::new();
    // The index in `rows_out` of each held position's trade (0 when the rows are not kept).
    let mut tags: Vec<usize> = Vec::new();
    // Whether the pending sale of each held position was set by a delisting notice.
    let mut noticed: Vec<bool> = Vec::new();
    let mut rows_out: Vec<TradeRow> = Vec::new();
    // With a sink: the slots of `rows_out` of trades that ended, to be used by the next.
    let mut free: Vec<usize> = Vec::new();
    // With a sink: the columns' values of the trade that goes to it.
    let mut row_cells: Vec<f64> = Vec::new();
    let mut bought_rows = 0usize;
    let mut term_scratch = Scratch::default();
    let mut term_decided: Vec<ExitCells> = Vec::new();
    let mut taken: Vec<(f64, bool)> = Vec::new();
    let mut sold: Vec<bool> = Vec::new();
    let mut deciding: Vec<(usize, f64)> = Vec::new();
    let mut cells: Vec<SnapshotCell> = Vec::new();
    let mut decided: Vec<ExitCells> = Vec::new();
    let mut stack: Vec<Cell> = Vec::new();
    let mut scratch = Scratch::default();
    let mut best = vec![f64::NEG_INFINITY; n];
    let mut at: Vec<Option<(Date, bool)>> = vec![None; n];
    let mut session: u64 = 0;
    // The sessions nobody has a row of (K37), whose pending sales are not carried.
    let market = view.market_days();
    // The day number of the day followed before this one (the decision day of today's fills).
    let mut previous_day = i32::MIN;
    // Bought and held from the first qualified day: decided, then the price it filled at.
    let mut hold_decided = vec![false; n];
    let mut hold_entry = vec![f64::NAN; n];
    let (mut signals, mut chances) = (0_u64, 0_u64);

    let scaled = scaled_budget(view.window_bytes(), roots.len());
    // Of the day a fed run follows: whether the giver decided buys, and the instruments it held.
    let fed_bought = std::cell::Cell::new(false);
    let fed_held: std::cell::RefCell<Vec<u32>> = Default::default();
    // The day's answer: with buys decided, the instruments held then (`record_held`).
    let mut on_day = |day: &Day| -> Result<Option<Vec<u32>>, QqlError> {
        let date = day.date.to_string();
        let v = &day.values;
        let (opens, highs, lows, closes, raw_closes, raw_opens, factors) = (
            &v[open],
            &v[high],
            &v[low],
            &v[close],
            &v[raw_close],
            &v[raw_open],
            &v[factor],
        );
        let (raw_highs, raw_lows) = (raw_high.map(|k| &v[k]), raw_low.map(|k| &v[k]));
        if let Some(population) = population {
            population.borrow_mut().day(day.date, &day.universe, opens);
        }
        if let Some(grade) = grade.as_mut() {
            grade.day_start(&Prices {
                date: day.date,
                opens,
                highs,
                lows,
                closes,
            });
        }
        if TRACE && let Some(t) = target {
            let condition = match filter_root {
                Some(f) => v[f][t],
                None => 1.0,
            };
            trace.days.push(TraceDay {
                date: date.clone(),
                close: raw_closes[t],
                adj_open: opens[t],
                adj_high: highs[t],
                adj_low: lows[t],
                adj_close: closes[t],
                adj_volume: v[volume][t],
                signal: v[0][t],
                exit_signal: exit_signal_root.map_or(f64::NAN, |root| v[root][t]),
                condition: condition.is_finite().then_some(condition != 0.0),
                qualified: day.universe[t] == QualificationReason::Qualified,
                reason: day.universe[t],
            });
            if let Some(parts) = trace.parts.as_mut() {
                for (part, &root) in parts.condition.iter_mut().zip(&condition_roots) {
                    let value = v[root][t];
                    part.days.push(match (value.is_finite(), value != 0.0) {
                        (false, _) => b'u',
                        (true, true) => b't',
                        (true, false) => b'f',
                    });
                }
                // The Exit is told only on the days the instrument is held.
                for part in &mut parts.exit {
                    part.days.push(b'-');
                }
            }
            for (k, row) in level_rows.iter_mut().enumerate() {
                let value = v[first_level + k][t];
                // On the chart's axis: a level in traded prices at the day's split scale.
                row.values.push(if traded[k] {
                    value * closes[t] / raw_closes[t]
                } else {
                    value
                });
            }
        }
        if let Some(sink) = lit_sink {
            let mut qualified = Vec::new();
            let mut lit = Vec::new();
            for (i, reason) in day.universe.iter().enumerate().take(n) {
                if *reason != QualificationReason::Qualified {
                    continue;
                }
                qualified.push(i as u32);
                let condition = filter_root.map_or(1.0, |f| v[f][i]);
                if condition.is_finite() && condition != 0.0 && v[0][i] >= threshold {
                    lit.push(i as u32);
                }
            }
            sink.borrow_mut().push(LitDay {
                date: day.date,
                qualified,
                lit,
            });
        }
        for i in 0..n {
            if highs[i] > best[i] {
                best[i] = highs[i];
                at[i] = Some((day.date, day.universe[i] == QualificationReason::Qualified));
            }
        }
        for k in 0..n {
            if hold_decided[k] && hold_entry[k].is_nan() && opens[k] > 0.0 && opens[k].is_finite() {
                hold_entry[k] = opens[k] * fill;
            }
        }
        // The open: yesterday's BUYs fill, the pending sales sell.
        for (b, &i) in buys.iter().enumerate() {
            let k = i as usize;
            let o = opens[k];
            if !(o > 0.0 && o.is_finite()) {
                busy[k] = false;
                continue;
            }
            // A BUY at an open stuck at the upper price limit does not fill, and is not
            // carried (quantity-engine.md §4.2a).
            if stuck_at_limit(
                true,
                last_close[k],
                [o, highs[k], lows[k], closes[k]],
                raw_opens[k],
            ) {
                busy[k] = false;
                continue;
            }
            let account = &mut accounts[k];
            if account.trades == 0 {
                account.growth = 1.0;
                account.first_price = fill_price(raw_opens[k], p.costs.slippage_bps);
                account.first_date = date.clone();
            }
            account.trades += 1;
            let mut own = Own {
                first: account.trades == 1,
                span: account.held.len(),
                trace: trace.trades.len(),
                grade: 0,
            };
            // The spans of a buy of every candidate are read by nobody (millions of them).
            if !every_candidate {
                account.held.push((day.date, None));
            }
            open_now[k] += 1;
            max_open = max_open.max(open_now[k]);
            if TRACE && Some(k) == target {
                trace.trades.push(TraceTrade {
                    buy_date: day.date,
                    buy_price: fill_price(raw_opens[k], p.costs.slippage_bps),
                    sells: Vec::new(),
                });
            }
            if let Some(grade) = grade.as_mut() {
                own.grade = grade.bought(
                    k,
                    o * fill,
                    fill_price(raw_opens[k], p.costs.slippage_bps),
                    buy_scores[b],
                );
            }
            owns.push(own);
            let lots = if rule.has_exit1_ratio() {
                crate::exit::RATIO_LOTS
            } else {
                crate::exit::DEFAULT_LOTS
            };
            held.push(Held::new(
                i,
                o * fill,
                lots,
                crate::exit::fill_decimal(raw_opens[k], p.costs.slippage_bps),
            ));
            filled.push(session);
            close_lows.push(f64::NAN);
            noticed.push(false);
            let slot = match free.pop() {
                Some(slot) if with_rows => slot,
                _ => rows_out.len(),
            };
            tags.push(slot);
            if with_rows {
                bought_rows += 1;
                // A slot used again gives its trade's space to the next.
                let (mut values, mut folds) = match rows_out.get_mut(slot) {
                    Some(old) => (
                        std::mem::take(&mut old.values),
                        std::mem::take(&mut old.folds),
                    ),
                    None => Default::default(),
                };
                values.clear();
                values.extend_from_slice(
                    &buy_values[b * column_roots.len()..(b + 1) * column_roots.len()],
                );
                folds.clear();
                folds.resize(column_roots.len(), DayFold::default());
                let row = TradeRow {
                    seq: bought_rows - 1,
                    instrument: k,
                    decided_on: previous_day,
                    buy_date: day.date,
                    buy_price: fill_price(raw_opens[k], p.costs.slippage_bps),
                    sells: Vec::new(),
                    multiple: f64::NAN,
                    sessions: 0,
                    open: false,
                    drawdown: f64::NAN,
                    runup: f64::NAN,
                    close_drawdown: f64::NAN,
                    delisting: false,
                    settlement: None,
                    terms: Vec::new(),
                    values,
                    folds,
                    days_held: 0,
                };
                if slot < rows_out.len() {
                    rows_out[slot] = row;
                } else {
                    rows_out.push(row);
                }
            }
            // A per-share snapshot is kept in shares of the day, as the engine keeps it: the
            // value of the decision's day, restated by the split of the fill's open if any.
            let restate = crate::exit::restate_per_share(factors[k]);
            taken.extend(
                buy_cells[b * per..(b + 1) * per]
                    .iter()
                    .map(|&(x, per_share)| match (per_share, restate) {
                        (true, Some(f)) => (x * f, true),
                        _ => (x, per_share),
                    }),
            );
        }
        // The days the held trades' columns read, from the fill's session to the sale's.
        if with_rows && row_columns.iter().any(|c| c.over != Over::Decision) {
            for (q, h) in held.iter().enumerate() {
                let k = h.i as usize;
                let row = &mut rows_out[tags[q]];
                for (c, column) in row_columns.iter().enumerate() {
                    let reads = match column.over {
                        Over::Decision => false,
                        Over::Hold => true,
                        Over::Sessions(n) => row.days_held < n as u64,
                    };
                    if reads {
                        let value = v[column_roots[c]][k];
                        let fold = &mut row.folds[c];
                        if !value.is_finite() {
                            fold.unknown_days += 1;
                        } else if value != 0.0 {
                            fold.true_days += 1;
                            if fold.first_true.is_none() {
                                fold.first_true = Some(row.days_held);
                                fold.unknown_before_first = fold.unknown_days > 0;
                            }
                        }
                        fold.days += 1;
                    }
                }
                row.days_held += 1;
            }
        }
        buys.clear();
        buy_scores.clear();
        buy_values.clear();
        buy_cells.clear();
        deciding.clear();
        sold.clear();
        sold.resize(held.len(), false);
        // A session nobody has a row of, with rows after it: the exchange traded nothing that
        // day (known-limits K37), and carried none of the sales decided before it. They are
        // decided again from the next session's close, as the engine does.
        let nobody_traded = market.nobody_traded(day.date);
        for (q, h) in held.iter_mut().enumerate() {
            let k = h.i as usize;
            let o = opens[k];
            // Only the day's own decision may bring a kept-back sale back.
            h.unfilled = None;
            if nobody_traded {
                h.pending = None;
                noticed[q] = false;
            }
            let c = closes[k];
            let ratio = raw_closes[k] / c;
            let has_row = c.is_finite() && ratio.is_finite() && ratio > 0.0;
            // A split at this open converts the shares before any sale fills, whether the day
            // has a price row or only the adjustment factor's.
            let ratio_before = h.ratio;
            if let Some(f) = h.session(if has_row { ratio } else { f64::NAN }, factors[k]) {
                for (x, per_share) in &mut taken[q * per..(q + 1) * per] {
                    if *per_share {
                        *x *= f;
                    }
                }
            }
            // The orders of a position the conversion closes out are cancelled.
            if h.closed {
                h.pending = None;
            }
            // A SELL at an open stuck at the lower price limit does not fill; the Exit is
            // decided again at this close (quantity-engine.md §4.2a).
            if h.pending.is_some()
                && o > 0.0
                && o.is_finite()
                && stuck_at_limit(
                    false,
                    last_close[k],
                    [o, highs[k], lows[k], closes[k]],
                    raw_opens[k],
                )
            {
                h.unfilled = h.pending.take();
                noticed[q] = false;
            }
            if let Some(sale) = h.pending
                && o > 0.0
                && o.is_finite()
            {
                h.pending = None;
                match sale {
                    Sale::All => {
                        if TRACE
                            && Some(k) == target
                            && let Some(trade) = trace.trades.get_mut(owns[q].trace)
                        {
                            trade.sells.push(TraceSell {
                                date: day.date,
                                price: sell_price(raw_opens[k], p.costs.slippage_bps),
                                all: true,
                            });
                        }
                        let account = &mut accounts[k];
                        let multiple = (h.proceeds + h.held * o / h.entry) * keep;
                        account.growth *= multiple;
                        if owns[q].first {
                            account.first = Some(multiple);
                            account.first_sale = Some((date.clone(), o));
                        }
                        if with_rows {
                            let row = &mut rows_out[tags[q]];
                            row.sells.push(TraceSell {
                                date: day.date,
                                price: sell_price(raw_opens[k], p.costs.slippage_bps),
                                all: true,
                            });
                            row.multiple = multiple;
                            if sink.is_none() {
                                row.sells.shrink_to_fit();
                            }
                            row.delisting = noticed[q];
                            row.sessions = session - filled[q];
                            row.drawdown = h.low / h.entry - 1.0;
                            row.runup = h.high / h.entry - 1.0;
                            row.close_drawdown = close_lows[q] / h.entry - 1.0;
                        }
                        if let Some(grade) = grade.as_mut() {
                            grade.sold(
                                owns[q].grade,
                                k,
                                (o, sell_price(raw_opens[k], p.costs.slippage_bps)),
                                multiple,
                                h.stage == 1,
                                (h.high, h.low),
                            );
                        }
                        if let Some(span) = account.held.get_mut(owns[q].span) {
                            span.1 = Some(day.date);
                        }
                        busy[k] = false;
                        open_now[k] -= 1;
                        sold[q] = true;
                        continue;
                    }
                    Sale::Stage1 => {
                        let sold_first = h.sell_first_stage(o, &rule);
                        if sold_first
                            && TRACE
                            && Some(k) == target
                            && let Some(trade) = trace.trades.get_mut(owns[q].trace)
                        {
                            trade.sells.push(TraceSell {
                                date: day.date,
                                price: sell_price(raw_opens[k], p.costs.slippage_bps),
                                all: false,
                            });
                        }
                        if sold_first && with_rows {
                            rows_out[tags[q]].sells.push(TraceSell {
                                date: day.date,
                                price: sell_price(raw_opens[k], p.costs.slippage_bps),
                                all: false,
                            });
                        }
                    }
                }
            }
            // The instrument is delisted and the holding has no row any more: it is cashed in
            // at the latest close, as the engine does (quantity-engine.md §4.6a), which frees
            // the instrument and closes the trade.
            // A conversion that left less than a whole share closes the position out, with no
            // sale: the engine pays the shares at the latest known close in cash (the fraction
            // is all there is, quantity-engine.md §4.5), as a settlement does.
            let settled = if h.closed {
                Some(None)
            } else if !has_row && !sold[q] && last_close[k].is_finite() {
                notices.settled(k, day.date.0).map(Some)
            } else {
                None
            };
            if let Some(chance) = settled
                && !sold[q]
            {
                h.pending = None;
                let multiple = h.proceeds * keep + h.held * last_close[k] / h.entry / buy_cost;
                let sell = last_close[k] * if h.closed { ratio_before } else { h.ratio };
                if TRACE
                    && Some(k) == target
                    && let Some(trade) = trace.trades.get_mut(owns[q].trace)
                {
                    trade.sells.push(TraceSell {
                        date: day.date,
                        price: sell,
                        all: true,
                    });
                }
                let account = &mut accounts[k];
                account.growth *= multiple;
                if owns[q].first {
                    account.first = Some(multiple);
                    account.first_sale = Some((date.clone(), last_close[k]));
                }
                if with_rows {
                    let row = &mut rows_out[tags[q]];
                    row.sells.push(TraceSell {
                        date: day.date,
                        price: sell,
                        all: true,
                    });
                    row.multiple = multiple;
                    if sink.is_none() {
                        row.sells.shrink_to_fit();
                    }
                    row.sessions = session - filled[q];
                    row.settlement = chance;
                    row.drawdown = h.low / h.entry - 1.0;
                    row.runup = h.high / h.entry - 1.0;
                    row.close_drawdown = close_lows[q] / h.entry - 1.0;
                }
                if let Some(grade) = grade.as_mut() {
                    grade.sold(
                        owns[q].grade,
                        k,
                        (last_close[k], sell),
                        multiple,
                        h.stage == 1,
                        (h.high, h.low),
                    );
                }
                if let Some(span) = account.held.get_mut(owns[q].span) {
                    span.1 = Some(day.date);
                }
                busy[k] = false;
                open_now[k] -= 1;
                sold[q] = true;
                continue;
            }
            if !has_row {
                continue;
            }
            h.high = h.high.max(highs[k]);
            if follows_close_high {
                h.close_high = h.close_high.max(c);
                h.traded_close_high = h.traded_close_high.max(raw_closes[k]);
            }
            h.low = h.low.min(lows[k]);
            if let Some(raw) = raw_highs {
                h.traded_high = h.traded_high.max(raw[k]);
            }
            if let Some(raw) = raw_lows {
                h.traded_low = h.traded_low.min(raw[k]);
            }
            if with_rows {
                close_lows[q] = close_lows[q].min(c);
            }
            if h.pending.is_some() {
                continue;
            }
            deciding.push((q, ratio));
        }
        // The Exit of the positions that decide today, a block of them at a time: the cells
        // and contexts of a block stay in the nearest caches however many are held.
        let value = |k: usize, i: u32| v[k][i as usize];
        // The instrument watched is told of its first deciding position only.
        let mut watched_told = false;
        for block in deciding.chunks(DECIDE_BLOCK) {
            cells.clear();
            for &(q, _) in block {
                cells.extend(taken[q * per..(q + 1) * per].iter().map(|&(v, _)| {
                    if v.is_finite() {
                        SnapshotCell {
                            value: v,
                            unknown: 0,
                        }
                    } else {
                        SnapshotCell {
                            value: f64::NAN,
                            unknown: 1,
                        }
                    }
                }));
            }
            if !tracks.is_empty() {
                for (d, &(q, ratio)) in block.iter().enumerate() {
                    update_tracks(
                        &TrackStep {
                            tracks,
                            starts: &track_starts,
                            first: snapshots.len(),
                            per,
                            bars: session - filled[q],
                            value: &value,
                            columns: &columns,
                        },
                        &held,
                        &[(q, ratio)],
                        &mut taken,
                        &mut cells[d * per..(d + 1) * per],
                        &mut stack,
                    );
                }
            }
            let positions: Vec<PositionContext<'_>> = block
                .iter()
                .enumerate()
                .map(|(d, &(q, ratio))| {
                    context_of(
                        &held[q],
                        session - filled[q],
                        ratio,
                        &cells[d * per..(d + 1) * per],
                    )
                })
                .collect();
            let column = |k: usize, range: std::ops::Range<usize>, out: &mut Vec<Cell>| {
                let root = columns[k];
                out.extend(
                    block[range]
                        .iter()
                        .map(|&(q, _)| cell_of(value(root, held[q].i))),
                );
            };
            rule.decide_many(&column, &positions, &mut scratch, &mut decided);
            // The terms of the Exit on this day of the instrument watched, held or not sold.
            if !watched_told
                && let (Some(t), Some(parts)) = (target, trace.parts.as_mut())
                && let Some(d) = block.iter().position(|&(q, _)| held[q].i as usize == t)
                && !parts.exit.is_empty()
            {
                watched_told = true;
                let letter = |cell: Cell| match cell {
                    Ok(x) if x != 0.0 => b't',
                    Ok(_) => b'f',
                    Err(_) => b'u',
                };
                if term_rules.is_empty() {
                    // One term: the Exit itself.
                    if let Some(last) = parts.exit[0].days.last_mut() {
                        *last = letter(decided[d].exit);
                    }
                } else {
                    for (t_at, term) in term_rules.iter().enumerate() {
                        let roots_of = &term_columns[t_at];
                        let term_column =
                            |k: usize, range: std::ops::Range<usize>, out: &mut Vec<Cell>| {
                                let root = roots_of[k];
                                out.extend(
                                    block[range]
                                        .iter()
                                        .map(|&(q, _)| cell_of(value(root, held[q].i))),
                                );
                            };
                        term.decide_many(
                            &term_column,
                            &positions,
                            &mut term_scratch,
                            &mut term_decided,
                        );
                        if let Some(last) = parts.exit[t_at].days.last_mut() {
                            *last = letter(term_decided[d].exit);
                        }
                    }
                }
            }
            // The terms of the Exit that hold, for the positions it sells whole.
            let mut hits: Vec<Vec<usize>> = Vec::new();
            if with_rows && with_terms && decided.iter().any(ExitCells::exit_true) {
                hits = vec![Vec::new(); block.len()];
                if term_rules.is_empty() {
                    for (d, c) in decided.iter().enumerate() {
                        if c.exit_true() && !term_texts.is_empty() {
                            hits[d].push(0);
                        }
                    }
                } else {
                    for (t, term) in term_rules.iter().enumerate() {
                        let roots_of = &term_columns[t];
                        let term_column =
                            |k: usize, range: std::ops::Range<usize>, out: &mut Vec<Cell>| {
                                let root = roots_of[k];
                                out.extend(
                                    block[range]
                                        .iter()
                                        .map(|&(q, _)| cell_of(value(root, held[q].i))),
                                );
                            };
                        term.decide_many(
                            &term_column,
                            &positions,
                            &mut term_scratch,
                            &mut term_decided,
                        );
                        for (d, c) in term_decided.iter().enumerate() {
                            if c.exit_true() {
                                hits[d].push(t);
                            }
                        }
                    }
                }
            }
            drop(positions);
            for (d, (&(q, _), c)) in block.iter().zip(&decided).enumerate() {
                let h = &mut held[q];
                // A sale a one-price day kept from filling stays when the Exit cannot be
                // decided again (unknown): an unknown Exit decides nothing for an order
                // (quantity-engine.md §4.2a).
                if let Some(sale) = h.unfilled.take()
                    && c.exit.is_err()
                {
                    h.pending = Some(sale);
                    continue;
                }
                if c.exit_true() {
                    if with_rows && !hits.is_empty() {
                        rows_out[tags[q]].terms = std::mem::take(&mut hits[d]);
                    }
                    h.pending = Some(Sale::All);
                } else if c.stage1() && rule.first_stage_lots(h.lots()) > 0 {
                    h.pending = Some(Sale::Stage1);
                }
            }
        }
        // A holding whose delisting notice is usable in today's decision is sold whole at the
        // next open, unless the Exit already sells it (strategy.md §4.3a). A day without a
        // price row decides nothing: the first day with one does.
        if notices.any() {
            for (q, h) in held.iter_mut().enumerate() {
                let k = h.i as usize;
                let ratio = raw_closes[k] / closes[k];
                let has_row = closes[k].is_finite() && ratio.is_finite() && ratio > 0.0;
                if !sold[q]
                    && has_row
                    && notices.usable(k, day.date.0)
                    && !matches!(h.pending, Some(Sale::All))
                {
                    h.pending = Some(Sale::All);
                    noticed[q] = true;
                }
            }
        }
        let mut kept = 0;
        for q in 0..held.len() {
            if sold[q] {
                if let (Some(sink), true) = (sink, with_rows) {
                    let row = &rows_out[tags[q]];
                    row_cells.clear();
                    row_cells.extend(
                        row_columns
                            .iter()
                            .enumerate()
                            .map(|(c, column)| column_cell(row, c, column.fold)),
                    );
                    (sink.borrow_mut())(row.seq, row, &ids[row.instrument], &row_cells);
                    // The slot waits for its next trade without the sales of this one.
                    rows_out[tags[q]].sells = Vec::new();
                    free.push(tags[q]);
                }
                continue;
            }
            if kept != q {
                // What is left behind is cut off below.
                held[kept] = held[q];
                filled[kept] = filled[q];
                close_lows[kept] = close_lows[q];
                noticed[kept] = noticed[q];
                tags[kept] = tags[q];
                owns[kept] = owns[q];
                taken.copy_within(q * per..(q + 1) * per, kept * per);
            }
            kept += 1;
        }
        held.truncate(kept);
        filled.truncate(kept);
        close_lows.truncate(kept);
        noticed.truncate(kept);
        tags.truncate(kept);
        owns.truncate(kept);
        taken.truncate(kept * per);
        // The close: the Entries of the instruments not held.
        let entries = &v[0];
        let mut held_today: Vec<u32> = Vec::new();
        let left_out = fed_held.borrow();
        for k in 0..n {
            let c = closes[k];
            if c.is_finite() {
                last_close[k] = c;
            }
            // A day without a price row decides nothing, and carries a run of lit days over.
            if !c.is_finite() {
                continue;
            }
            if shard.is_some_and(|s| k % s.of != s.at) {
                continue;
            }
            // Outside the universe, a delisting notice usable today, or the instrument under
            // supervision (`DELISTING_ANNOUNCED`, `SUPERVISION_DESIGNATED`): not a candidate,
            // and the run of lit days ends.
            if day.universe[k] != QualificationReason::Qualified
                || notices.usable(k, day.date.0)
                || notices.supervised(k, day.date.0)
            {
                streak[k] = false;
                continue;
            }
            if record_held && busy[k] {
                held_today.push(k as u32);
            }
            if left_out.binary_search(&(k as u32)).is_ok() {
                streak[k] = false;
                continue;
            }
            hold_decided[k] = true;
            chances += 1;
            if let Some(grade) = grade.as_mut() {
                grade.qualified(k);
            }
            // Whether the Entry and the Filter hold, and whether they could not be told (the
            // score or the Filter unknown while the other does not say no).
            // An Exit of the market that could not be computed (a reason other than missing
            // input) skips the instrument on the day, as the engine does (EXIT_INPUT_UNAVAILABLE,
            // strategy.md §4.3): not bought, and a day that cannot be told carries the run.
            let exit_failed = market_exit.is_some_and(|m| crate::run::is_failed(v[columns[m]][k]));
            let (holds, unknown) = match every_candidate {
                true => (true, false),
                false if exit_failed => (false, true),
                false => {
                    let e = entries[k];
                    let score = e.is_finite().then_some(e >= threshold);
                    let filter = match filter_root {
                        None => Some(true),
                        Some(f) => v[f][k].is_finite().then(|| v[f][k] != 0.0),
                    };
                    match (score, filter) {
                        (Some(true), Some(true)) => (true, false),
                        (Some(false), _) | (_, Some(false)) => (false, false),
                        _ => (false, true),
                    }
                }
            };
            if !holds {
                // A day that cannot be told carries the run; a day that says no ends it.
                if !unknown {
                    streak[k] = false;
                }
                continue;
            }
            if let Some(grade) = grade.as_mut() {
                grade.signal(k, c);
            }
            signals += 1;
            if reentry {
                // Once for each run of lit days, on its first day, whatever happens to that buy
                // (the Exit already true, the cut, no open next day): the rest of the run is
                // not bought. A buy of every candidate has no runs.
                if !every_candidate {
                    if streak[k] {
                        continued += 1;
                        continue;
                    }
                    streak[k] = true;
                }
            } else if busy[k] {
                continue;
            }
            if let Some(m) = market_exit
                && ((v[columns[m]][k] != 0.0 && v[columns[m]][k].is_finite()) || exit_failed)
            {
                continue;
            }
            busy[k] = !reentry;
            buys.push(k as u32);
            buy_scores.push(entries[k]);
            buy_values.extend(column_roots.iter().map(|&root| v[root][k]));
            buy_cells.extend(
                snapshots
                    .iter()
                    .zip(&columns[first_snapshot..])
                    .map(|(snapshot, &root)| (v[root][k], snapshot.per_share)),
            );
            buy_cells.extend(tracks.iter().map(|t| (f64::NAN, t.per_share)));
        }
        // The expectation buys every candidate, on the days the strategy bought only.
        drop(left_out);
        if every_candidate && !fed_bought.get() {
            for &b in &buys {
                busy[b as usize] = false;
            }
            buys.clear();
            buy_scores.clear();
            buy_cells.clear();
            buy_values.clear();
        }
        // Only `k` of the day's candidates are bought: those the cut leaves free again.
        if let Some(pick) = pick
            && !buys.is_empty()
        {
            trace.picks.days += 1;
            trace.picks.candidates += buys.len() as u64;
            let keep_n = pick.k;
            if buys.len() > keep_n {
                trace.picks.cut_days += 1;
                let mut order: Vec<usize> = (0..buys.len()).collect();
                // Equal keys are told apart by the instrument ID, not by the position the
                // data was ingested at, so a reordered store gives the same answer.
                let id_of = |a: usize| ids[buys[a] as usize].as_str();
                order.sort_by(|&a, &b| {
                    buy_scores[b]
                        .total_cmp(&buy_scores[a])
                        .then_with(|| id_of(a).cmp(id_of(b)))
                });
                if buy_scores[order[keep_n - 1]] == buy_scores[order[keep_n]] {
                    trace.picks.tie_days += 1;
                }
                let mut keep = vec![false; buys.len()];
                for &a in &order[..keep_n] {
                    keep[a] = true;
                }
                let cells = buy_cells.len() / buys.len();
                let width = column_roots.len();
                let (mut kept_buys, mut kept_scores, mut kept_cells) =
                    (Vec::new(), Vec::new(), Vec::new());
                let mut kept_values = Vec::new();
                for a in 0..buys.len() {
                    if keep[a] {
                        kept_buys.push(buys[a]);
                        kept_scores.push(buy_scores[a]);
                        kept_cells.extend_from_slice(&buy_cells[a * cells..(a + 1) * cells]);
                        kept_values.extend_from_slice(&buy_values[a * width..(a + 1) * width]);
                    } else {
                        busy[buys[a] as usize] = false;
                    }
                }
                buys = kept_buys;
                buy_scores = kept_scores;
                buy_cells = kept_cells;
                buy_values = kept_values;
            }
            trace.picks.picked += buys.len() as u64;
        }
        // What the day decided to buy: the `expected` baseline weights its candidates by it.
        let bought = !buys.is_empty();
        if bought {
            trace.decided.insert(day.date.0, buys.len());
        }
        session += 1;
        previous_day = day.date.0;
        if let Some(grade) = grade.as_mut() {
            grade.day_end(opens);
        }
        Ok(bought.then_some(held_today))
    };
    match (give, next) {
        (Some(give), _) => {
            // The days another run evaluated, followed as they come.
            let width = roots.len();
            give(&mut |day: &Day, bought: bool, held: &[u32]| {
                debug_assert_eq!(day.values.len(), width);
                fed_bought.set(bought);
                let mut left_out = fed_held.borrow_mut();
                left_out.clear();
                left_out.extend_from_slice(held);
                drop(left_out);
                on_day(day).map(|_| ())
            })?;
        }
        (None, mut next) => {
            // Each evaluated day is followed as it comes.
            qrp_data::with_window_bytes(scaled, || {
                let mut each = |mut day: Day| {
                    let decided = on_day(&day)?;
                    let Some(next) = next.as_mut() else {
                        return Ok(());
                    };
                    day.values.drain(own_roots.clone());
                    match &decided {
                        Some(held) => next(day, true, held),
                        None => next(day, false, &[]),
                    }
                };
                match alone {
                    Some(id) => stream_instrument(view, &roots, id, from, to, &mut each),
                    None => stream(view, &roots, None, from, to, &mut each),
                }
                .map(|_| ())
            })?;
        }
    }
    trace.grade = grade.map(|mut grade| {
        grade.finish(
            &last_close,
            held.iter().zip(&owns).map(|(h, own)| {
                let k = h.i as usize;
                let multiple = h.proceeds * keep + h.held * last_close[k] / h.entry / buy_cost;
                (own.grade, multiple, h.high, h.low, h.stage == 1)
            }),
            &ids,
        );
        grade
    });
    // The positions still held, at their last close.
    for (q, h) in held.iter().enumerate() {
        let k = h.i as usize;
        let account = &mut accounts[k];
        let multiple = h.proceeds * keep + h.held * last_close[k] / h.entry / buy_cost;
        account.growth *= multiple;
        if owns[q].first {
            account.first = Some(multiple);
        }
        if with_rows {
            let row = &mut rows_out[tags[q]];
            row.multiple = multiple;
            row.open = true;
            row.sessions = (session - 1).saturating_sub(filled[q]);
            row.drawdown = h.low / h.entry - 1.0;
            row.runup = h.high / h.entry - 1.0;
            row.close_drawdown = close_lows[q] / h.entry - 1.0;
        }
    }
    trace.columns = row_columns
        .iter()
        .map(|c| {
            (
                c.name.clone(),
                // Shown as true/false: a condition's value, or whether it held on some day.
                c.condition && matches!(c.fold, ColumnFold::Value | ColumnFold::Any),
                c.fold,
            )
        })
        .collect();
    trace.ids = if with_rows {
        std::sync::Arc::clone(&ids)
    } else {
        std::sync::Arc::from([])
    };
    if let Some(sink) = sink.filter(|_| with_rows) {
        // The trades still held at the end, then no trade is kept whole.
        for (q, _) in held.iter().enumerate() {
            let row = &rows_out[tags[q]];
            let cells: Vec<f64> = row_columns
                .iter()
                .enumerate()
                .map(|(c, column)| column_cell(row, c, column.fold))
                .collect();
            (sink.borrow_mut())(row.seq, row, &ids[row.instrument], &cells);
        }
        rows_out = Vec::new();
    }
    trace.rows = rows_out;
    trace.sessions = session;
    trace.terms = term_texts;
    trace.terms_unavailable = terms_unavailable;
    let peaks = ids
        .iter()
        .zip(at)
        .filter_map(|(id, at)| match at {
            Some((date, true)) => Some(Peak {
                id: id.clone(),
                date,
            }),
            _ => None,
        })
        .collect();
    let accounts = ids
        .iter()
        .zip(accounts)
        .filter(|(_, a)| a.trades > 0)
        .map(|(id, a)| (id.clone(), a))
        .collect();
    trace.levels = level_rows;
    trace.holds = hold_entry
        .iter()
        .zip(&last_close)
        .filter(|(entry, _)| entry.is_finite())
        .map(|(entry, close)| close / entry / buy_cost)
        .collect();
    trace.lit_days = signals;
    trace.continued_days = continued;
    trace.max_open_seen = max_open;
    Ok((accounts, peaks, trace))
}

/// The top-level `|` terms of a DSL condition (`|` binds weakest, so the condition holds
/// where one of them does), each as written. A `|` inside parentheses or a string belongs to
/// its term.
fn split_or(text: &str) -> Vec<String> {
    split_top(text, '|')
}

/// The top-level terms of a DSL condition split at `separator` (`|`, or `&`), each as written.
/// `&` binds tighter than `|`: a condition with a top-level `|` is one term for `&` (it is not
/// the conjunction of what stands around the `&`). A separator inside parentheses or a string
/// belongs to its term.
fn split_top(text: &str, separator: char) -> Vec<String> {
    if separator == '&' && split_or(text).len() > 1 {
        return vec![text.trim().to_owned()];
    }
    let (mut terms, mut depth, mut quote, mut start) = (Vec::new(), 0_i32, None, 0);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, c) if c == separator && depth == 0 => {
                terms.push(text[start..at].trim().to_owned());
                start = at + 1;
            }
            _ => {}
        }
    }
    terms.push(text[start..].trim().to_owned());
    terms.retain(|t| !t.is_empty());
    terms
}

#[cfg(test)]
mod account_tests {
    use super::*;

    fn fill(order_id: u64, day: &str, quantity: i64, price: f64) -> FillRow {
        serde_json::from_value(json!({
            "order_id": order_id,
            "instrument_id": "JP_1301",
            "fill_time": format!("{day}T09:00:00+09:00"),
            "quantity": quantity,
            "price": price,
            "cost": 0.0,
        }))
        .unwrap()
    }

    /// What a position that ends without a SELL (a conversion that leaves no whole share, a
    /// settlement at a delisting) returned is the cash it got, and the cycle is closed at that
    /// day; cash for a fraction while the position stays is added to what it gives (旧Issue 1736).
    #[test]
    fn a_position_that_ends_without_a_sale_returns_the_cash_it_got() {
        let mut account = Account::default();
        account.fill(&fill(1, "2024-03-01", 100, 100.0), false);
        account.cash(250.0, false, "2024-03-05");
        assert!(account.holding);
        account.cash(8_000.0, true, "2024-03-08");
        assert!(!account.holding);
        assert!((account.growth - (8_250.0 / 10_000.0)).abs() < 1e-12);
        assert_eq!(account.first, Some(0.825));
        assert_eq!(
            account.held,
            vec![(
                Date::parse("2024-03-01").unwrap(),
                Date::parse("2024-03-08")
            )]
        );
        // Nothing is held, so cash that arrives anyway is not a trade.
        account.cash(1.0, true, "2024-03-09");
        assert!((account.growth - 0.825).abs() < 1e-12);
    }
}

#[cfg(test)]
mod price_tests {
    use super::*;

    /// The prices through the texts, as they were computed before.
    fn through_text(open: f64, bps: f64, buy: bool) -> f64 {
        let decimal = |v: f64| format!("{v}").parse::<Decimal>().ok();
        let sign = if buy { Decimal::ONE } else { -Decimal::ONE };
        match (decimal(open), decimal(bps)) {
            (Some(open), Some(bps)) => (open * (Decimal::ONE + sign * bps / Decimal::from(10_000)))
                .to_string()
                .parse()
                .unwrap_or(f64::NAN),
            _ => f64::NAN,
        }
    }

    /// The fill prices without the texts are bit for bit the ones through them: tick prices,
    /// prices of many digits, tiny, huge and unknown ones.
    #[test]
    fn fill_prices_are_those_through_the_decimal_texts() {
        let mut seed = 11u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut opens: Vec<f64> = (1..40_000).map(|k| k as f64 / 10.0).collect();
        opens.extend((0..10_000).map(|_| (next() * 1e6).round() / 10.0));
        opens.extend((0..10_000).map(|_| next() * 1e5));
        opens.extend((0..5_000).map(|_| next() * 1e-3));
        opens.extend([
            0.0,
            -0.0,
            1e-7,
            0.00005,
            123456789012.3456,
            99999999999.9999,
            1e14,
            1e15,
            1e22,
            1e300,
            -123.4,
            f64::NAN,
            f64::INFINITY,
            f64::MIN_POSITIVE,
        ]);
        for bps in [
            0.0,
            5.0,
            30.0,
            50.0,
            2.5,
            0.1,
            12.345,
            1.0 / 3.0,
            1e4,
            f64::NAN,
        ] {
            for &open in &opens {
                for buy in [true, false] {
                    let got = if buy {
                        fill_price(open, bps)
                    } else {
                        sell_price(open, bps)
                    };
                    let want = through_text(open, bps, buy);
                    assert_eq!(got.to_bits(), want.to_bits(), "{open} {bps} {buy}");
                }
            }
        }
    }
}

#[cfg(test)]
mod histogram_tests {
    use super::*;

    /// The spans are ×1.05 each from 1.05^-14 to 1.05^14, 1 is an end, and the ends past them
    /// are open (null).
    #[test]
    fn the_spans_of_e_are_equal_on_a_log_scale() {
        let edges = e_edges();
        assert_eq!(edges.len(), 29);
        assert_eq!(edges[14], 1.0);
        assert_eq!((edges[15], edges[13]), (1.05, 0.952381));
        assert_eq!((edges[0], edges[28]), (0.505068, 1.979932));
        let out = histogram(&[1.0, 1.049, 1.05, 0.96, 0.3, 5.0]);
        let bins = out.as_array().unwrap();
        assert_eq!(bins.len(), 30);
        assert_eq!(bins[0], json!({"from": null, "to": 0.505068, "count": 1}));
        assert_eq!(bins[14], json!({"from": 0.952381, "to": 1.0, "count": 1}));
        assert_eq!(bins[15], json!({"from": 1.0, "to": 1.05, "count": 2}));
        assert_eq!(bins[16]["count"], json!(1));
        assert_eq!(bins[29], json!({"from": 1.979932, "to": null, "count": 1}));
    }
}

#[cfg(test)]
mod sides {
    use super::*;

    /// Both sides of E at once: the sums, the largest, and the tails from the outside in.
    #[test]
    fn the_two_sides_and_their_tails() {
        let es = [4.0, 2.0, 1.25, 1.0, 0.75, 0.5, 0.25, 0.0];
        let (gain, gains) = side(es.iter().map(|e| e - 1.0).filter(|g| *g > 0.0));
        let (loss, losses) = side(es.iter().map(|e| 1.0 - e).filter(|g| *g > 0.0));
        assert_eq!((gain, loss), (4.25, 2.5));
        assert_eq!(
            gains,
            json!({"instruments": 3, "sum": 4.25, "top_1_sum": 3.0, "top_5_sum": 4.25,
                "top_10_sum": 4.25, "effective": 4.25 * 4.25 / (9.0 + 1.0 + 0.0625)})
        );
        assert_eq!(losses["instruments"], 4);
        assert_eq!(losses["top_1_sum"], 1.0);
        let none = side(std::iter::empty()).1;
        assert_eq!(
            none,
            json!({"instruments": 0, "sum": 0.0, "top_1_sum": 0.0, "top_5_sum": 0.0,
                "top_10_sum": 0.0, "effective": null})
        );
        let tails = tails(&es);
        let at = |times: f64| {
            tails
                .as_array()
                .unwrap()
                .iter()
                .find(|tail| tail["times"] == json!(times))
                .unwrap()
                .clone()
        };
        // At 1.05: every instrument away from 1 by that much or more on its side.
        assert_eq!(at(1.05)["gains"], json!({"instruments": 3, "sum": 4.25}));
        assert_eq!(at(1.05)["losses"], json!({"instruments": 4, "sum": 2.5}));
        // At 3: the one that ended at 4, beside those at a third or less (0.25 and 0).
        assert_eq!(at(3.0)["gains"], json!({"instruments": 1, "sum": 3.0}));
        assert_eq!(at(3.0)["losses"], json!({"instruments": 2, "sum": 1.75}));
        assert_eq!(at(3.0)["net_instruments"], json!(-1));
        assert_eq!(at(3.0)["net"], json!(1.25));
        assert_eq!(at(10.0)["gains"], json!({"instruments": 0, "sum": 0.0}));
        assert_eq!(at(10.0)["losses"], json!({"instruments": 1, "sum": 1.0}));
    }
}
