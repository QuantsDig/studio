//! `narrow` of an `fx_trial_vary` with `sample` (docs/spec/qql.md §2.11c): after the points
//! spread over the ranges, stages of more points around the places that did well, several
//! places at once, each stage in a smaller box than the one before. The places are read as
//! `refine` reads a grid: by the lesser of a point's own figure and the middle of the figures
//! of the points near it, so a level place comes before a lone peak.
//!
//! Here the points are in shares of their ranges (0 to 1 a name); the query's side turns
//! them into values and trials.

use serde_json::{Value, json};

use crate::QqlError;

/// The half-width of the first stage's box around a place, as a share of each range; a
/// stage's is half that of the stage before.
const FIRST_HALF_WIDTH: f64 = 0.15;

/// The last stage whose box is half the stage before's: the stages after keep its width (a
/// box that goes on halving ends as one point, and the stages after add nothing).
const LAST_HALVED: usize = 4;

/// The most stages of `narrow`: a search that goes on until it is finished
/// (`POST /api/qql/jobs/<job>/finish`) asks for many.
pub const MAX_STAGES: usize = 20;

/// `narrow`: `{"by"?, "stages"?, "around"?, "runs"?, "fresh"?, "min_trades"?}`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Narrow {
    /// The place of the column read among what a run says.
    by: usize,
    pub stages: usize,
    /// How many places a stage goes around.
    pub around: usize,
    /// How many runs a stage adds, over its places together.
    pub runs: usize,
    /// How many of a stage's runs are new points of the sample's own sequence (spread over
    /// the whole ranges, where nothing was looked at yet) and not points around the places.
    pub fresh: usize,
    min_trades: u64,
}

impl Narrow {
    /// `said`: what a run's row says after its values. `sampled`: the runs of `sample`
    /// (a stage adds half as many when `runs` is left out). `most`: of the runs of a query.
    /// `least_trades`: `min_trades` when it is left out.
    pub fn of(
        written: &Value,
        said: &[&str],
        sampled: usize,
        most: usize,
        least_trades: u64,
    ) -> Result<Narrow, QqlError> {
        let shape = || {
            QqlError::new(
                "QQL_INVALID_QUERY",
                format!(
                    "narrow は {{\"by\": 列の名前, \"stages\": 0〜{}, \"around\": 1〜{}, \"runs\": 1〜{most}, \"fresh\": 0〜runs, \"min_trades\": 0以上の整数}} です（どれも省ける。既定は day_ratio〔daily が false なら mean_return〕・2・3・sample の runs の半分・0・探す期間の1か月あたり2回で20以上。by は {} のどれか）",
                    MAX_STAGES,
                    crate::fx_trial_vary::MAX_AROUND,
                    said.join("・")
                ),
            )
        };
        let object = written.as_object().ok_or_else(shape)?;
        if object.keys().any(|key| {
            !["by", "stages", "around", "runs", "fresh", "min_trades"].contains(&key.as_str())
        }) {
            return Err(shape());
        }
        let by = match object.get("by") {
            None => crate::fx_trial_vary::default_by(said),
            Some(by) => by.as_str().ok_or_else(shape)?,
        };
        let by = said.iter().position(|said| *said == by).ok_or_else(shape)?;
        let count = |key: &str, default: usize, most: usize| -> Result<usize, QqlError> {
            match object.get(key) {
                None => Ok(default),
                Some(value) => value
                    .as_u64()
                    .filter(|n| (1..=most as u64).contains(n))
                    .map(|n| n as usize)
                    .ok_or_else(shape),
            }
        };
        let runs = count("runs", (sampled / 2).max(1), most)?;
        Ok(Narrow {
            by,
            // 0: no points are added; the places are read from the sample alone (what a
            // search finished before its first stage is).
            stages: match object.get("stages") {
                Some(none) if none.as_u64() == Some(0) => 0,
                _ => count("stages", 2, MAX_STAGES)?,
            },
            around: count("around", 3, crate::fx_trial_vary::MAX_AROUND)?,
            runs,
            fresh: match object.get("fresh") {
                Some(none) if none.as_u64() == Some(0) => 0,
                _ => count("fresh", 0, runs)?,
            },
            min_trades: match object.get("min_trades") {
                None => least_trades,
                Some(value) => value.as_u64().ok_or_else(shape)?,
            },
        })
    }

    pub fn canonical(&self, said: &[&str]) -> Value {
        let mut written = json!({"by": said[self.by], "stages": self.stages,
            "around": self.around, "runs": self.runs, "min_trades": self.min_trades});
        // Written only when asked for: a query without it is the query it was.
        if self.fresh > 0 {
            written["fresh"] = json!(self.fresh);
        }
        written
    }

    /// The place of the column read among what a run says.
    pub fn by(&self) -> usize {
        self.by
    }

    /// The fewest trades of a run that is read.
    pub fn min_trades(&self) -> u64 {
        self.min_trades
    }
}

/// The half-width of the box of `stage` (1 is the first after the sample).
pub fn half_width(stage: usize) -> f64 {
    FIRST_HALF_WIDTH * 0.5f64.powi(stage.min(LAST_HALVED) as i32 - 1)
}

/// How far a name's sequence is turned: from the seed and the name's place.
pub(crate) fn turn(seed: u64, axis: usize) -> f64 {
    let mut z = seed.wrapping_add((axis as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// The `at`-th of the sequence in `base`: the digits of `at` behind the point.
pub(crate) fn place(mut at: u64, base: u64) -> f64 {
    let (mut share, mut of) = (0.0, 1.0 / base as f64);
    while at > 0 {
        share += (at % base) as f64 * of;
        at /= base;
        of /= base as f64;
    }
    share
}

/// A run in shares of the ranges, with its trades and what it says in the column read.
pub struct Point {
    pub at: Vec<f64>,
    pub trades: u64,
    pub by: Option<f64>,
}

/// A place: the run it is, its own figure, the middle of the figures of itself and the runs
/// nearest it, and the lesser of the two, which it is chosen by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub run: usize,
    pub own: f64,
    pub near: f64,
    pub score: f64,
}

fn distance(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt()
}

/// How much each name moves the figure, the most 1: the spread of the middles of the figure
/// over four stretches of the name's values, over the greatest of them; 0 for a name whose
/// direction does not hold when the runs are split (`fx_trial_effects::steady_widths`: the
/// spread of a name that does nothing is often a third of the greatest by chance alone).
/// All 1 when no name's direction holds, or there are too few runs to tell.
fn weights(points: &[Point], read: &[(usize, f64)]) -> Vec<f64> {
    let names = points.first().map_or(0, |p| p.at.len());
    if read.len() < 16 {
        return vec![1.0; names];
    }
    let at: Vec<Vec<f64>> = read
        .iter()
        .map(|&(run, _)| points[run].at.clone())
        .collect();
    let by: Vec<f64> = read.iter().map(|&(_, by)| by).collect();
    let spreads = crate::fx_trial_effects::steady_widths(&at, &by, 0);
    let most = spreads.iter().flatten().copied().fold(0.0, f64::max);
    if most > 0.0 {
        spreads
            .iter()
            .map(|spread| spread.map_or(0.0, |spread| spread / most))
            .collect()
    } else {
        vec![1.0; names]
    }
}

/// The runs that are read, each with its figure: those with `min_trades` trades and a figure.
fn read(spec: &Narrow, points: &[Point]) -> Vec<(usize, f64)> {
    points
        .iter()
        .enumerate()
        .filter(|(_, p)| p.trades >= spec.min_trades)
        .filter_map(|(run, p)| Some((run, p.by.filter(|by| by.is_finite())?)))
        .collect()
}

/// For each of `places`, the runs that did as well as it says: the runs read whose own
/// figure is no less than the place's score, each counted to the place nearest it (the
/// earlier of equally near ones; measured as [`places`] measures). The place's own run is
/// one of them. A place is one run of these, not the only one that did so.
pub fn alike(spec: &Narrow, points: &[Point], places: &[Place]) -> Vec<Vec<usize>> {
    let read = read(spec, points);
    let weights = weights(points, &read);
    let weighed = |run: usize| -> Vec<f64> {
        points[run]
            .at
            .iter()
            .zip(&weights)
            .map(|(at, weight)| at * weight)
            .collect()
    };
    let centres: Vec<Vec<f64>> = places.iter().map(|place| weighed(place.run)).collect();
    let mut alike = vec![Vec::new(); places.len()];
    for (run, own) in read {
        let at = weighed(run);
        let nearest = centres
            .iter()
            .enumerate()
            .map(|(place, centre)| (distance(centre, &at), place))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((_, place)) = nearest
            && own >= places[place].score
        {
            alike[place].push(run);
        }
    }
    alike
}

/// The best `spec.around` places of `points`, no two nearer than `apart` (so several places
/// are gone around at once, not one place several times). How far two places are apart is
/// measured with each name weighed by how much it moves the figure ([`weights`]): two runs
/// that differ only in a name that does nothing are one place. Only runs with `min_trades` trades
/// and a figure are read; a run's neighbours are the twice-as-many-as-names nearest of those.
pub fn places(spec: &Narrow, points: &[Point], apart: f64) -> Vec<Place> {
    let read = read(spec, points);
    let names = points.first().map_or(0, |p| p.at.len());
    let mut scored: Vec<Place> = read
        .iter()
        .map(|&(run, own)| {
            let mut others: Vec<(f64, f64)> = read
                .iter()
                .filter(|(other, _)| *other != run)
                .map(|&(other, by)| (distance(&points[run].at, &points[other].at), by))
                .collect();
            others.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut near: Vec<f64> = others.iter().take(2 * names).map(|o| o.1).collect();
            near.push(own);
            near.sort_by(f64::total_cmp);
            let half = near.len() / 2;
            let near = if near.len() % 2 == 1 {
                near[half]
            } else {
                (near[half - 1] + near[half]) / 2.0
            };
            Place {
                run,
                own,
                near,
                score: near.min(own),
            }
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.own.total_cmp(&a.own))
            .then(a.run.cmp(&b.run))
    });
    let weights = weights(points, &read);
    let weighed = |run: usize| -> Vec<f64> {
        points[run]
            .at
            .iter()
            .zip(&weights)
            .map(|(at, weight)| at * weight)
            .collect()
    };
    let mut chosen: Vec<Place> = Vec::new();
    for place in scored {
        if chosen.len() == spec.around {
            break;
        }
        if chosen
            .iter()
            .all(|other| distance(&weighed(other.run), &weighed(place.run)) >= apart)
        {
            chosen.push(place);
        }
    }
    chosen
}

/// `count` points spread over the box of half-width `half` around `centre`, cut at the
/// ranges' ends (shares 0 and 1).
pub fn around(centre: &[f64], half: f64, count: usize, seed: u64) -> Vec<Vec<f64>> {
    const PRIMES: [u64; crate::fx_trial_vary::MAX_AXES] = [2, 3, 5, 7, 11, 13];
    (1..=count as u64)
        .map(|at| {
            centre
                .iter()
                .enumerate()
                .map(|(axis, c)| {
                    let (low, high) = ((c - half).max(0.0), (c + half).min(1.0));
                    let share = (place(at, PRIMES[axis]) + turn(seed, axis)).fract();
                    low + (high - low) * share
                })
                .collect()
        })
        .collect()
}

/// The names (by place) whose range ends inside the box around `centre`, and whether it is
/// the upper end: the place is at the edge of what was let move.
pub fn edges(centre: &[f64], half: f64) -> Vec<(usize, bool)> {
    centre
        .iter()
        .enumerate()
        .flat_map(|(axis, c)| {
            [
                (c - half < 0.0).then_some((axis, false)),
                (c + half > 1.0).then_some((axis, true)),
            ]
        })
        .flatten()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(written: Value) -> Narrow {
        Narrow::of(&written, &["trades", "mean_return"], 200, 5_000, 20).unwrap()
    }

    /// A ridge of runs as good as each other is one place, and what is alike reaches along
    /// the ridge, not beside it.
    #[test]
    fn what_is_alike_reaches_along_a_ridge() {
        let points: Vec<Point> = (1..=300u64)
            .map(|k| {
                let at = vec![place(k, 2), place(k, 3)];
                let on = (at[0] - at[1]).abs() < 0.08;
                Point {
                    by: Some(if on { 2.0 } else { 0.0 }),
                    at,
                    trades: 50,
                }
            })
            .collect();
        let spec = spec(json!({"around": 1, "min_trades": 20}));
        let found = places(&spec, &points, half_width(1));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].score, 2.0);
        let alike = alike(&spec, &points, &found);
        assert!(alike[0].contains(&found[0].run));
        assert!(alike[0].iter().all(|run| points[*run].by == Some(2.0)));
        let on = points.iter().filter(|p| p.by == Some(2.0)).count();
        assert_eq!(alike[0].len(), on);
        let reach = |axis: usize| {
            let of = || alike[0].iter().map(|run| points[*run].at[axis]);
            of().fold(f64::MIN, f64::max) - of().fold(f64::MAX, f64::min)
        };
        assert!(reach(0) > 0.8 && reach(1) > 0.8);
    }

    /// Two hills and a lone spike: the places are the hills (apart), not the spike, and a
    /// run with too few trades is no place.
    #[test]
    fn the_places_are_level_ground_apart_from_each_other_before_a_lone_peak() {
        let hill = |at: &[f64], top: &[f64], height: f64| {
            height * (1.0 - 4.0 * distance(at, top)).max(0.0)
        };
        let mut points: Vec<Point> = (1..=300u64)
            .map(|k| {
                let at = vec![place(k, 2), place(k, 3)];
                let by = hill(&at, &[0.25, 0.25], 3.0) + hill(&at, &[0.8, 0.7], 2.0);
                Point {
                    at,
                    trades: 50,
                    by: Some(by),
                }
            })
            .collect();
        // A spike far from both, and a high run with 3 trades on the first hill.
        points.push(Point {
            at: vec![0.05, 0.95],
            trades: 50,
            by: Some(50.0),
        });
        points.push(Point {
            at: vec![0.25, 0.26],
            trades: 3,
            by: Some(99.0),
        });
        let found = places(&spec(json!({"around": 2})), &points, half_width(1));
        assert_eq!(found.len(), 2);
        let near = |place: &Place, top: &[f64]| distance(&points[place.run].at, top) < 0.1;
        assert!(near(&found[0], &[0.25, 0.25]), "{found:?}");
        assert!(near(&found[1], &[0.8, 0.7]), "{found:?}");
        assert!(found.iter().all(|p| p.score <= p.own && p.score <= p.near));
        // The spike's own figure is the greatest, and it is read by its neighbours.
        let all = places(&spec(json!({"around": 5, "min_trades": 0})), &points, 0.0);
        assert!(all.iter().all(|p| p.run != 300), "{all:?}");
    }

    /// Two runs that differ only in a name that does nothing are one place: the second place
    /// is the other hill, not the first again.
    #[test]
    fn places_are_apart_in_the_names_that_move_the_figure() {
        // Two groups of runs, each at one value of the first two names and spread over the
        // third, which does nothing; and runs all over that say nothing.
        let group = |x: f64, y: f64, by: f64| {
            (0..20).map(move |k| Point {
                at: vec![x, y, (f64::from(k) + 0.5) / 20.0],
                trades: 50,
                by: Some(by),
            })
        };
        let points: Vec<Point> = group(0.2, 0.2, 3.0)
            .chain(group(0.8, 0.8, 2.0))
            .chain((1..=20u64).map(|k| Point {
                at: vec![place(k, 2), place(k, 3), place(k, 5)],
                trades: 50,
                by: Some(0.0),
            }))
            .collect();
        let found = places(&spec(json!({"around": 2})), &points, half_width(1));
        assert_eq!(found.len(), 2);
        let near = |place: &Place, top: &[f64]| distance(&points[place.run].at[..2], top) < 0.01;
        assert!(near(&found[0], &[0.2, 0.2]), "{found:?}");
        assert!(near(&found[1], &[0.8, 0.8]), "{found:?}");
        // A name that does nothing weighs nothing, though the figure is noisy.
        let noisy: Vec<Point> = (1..=250u64)
            .map(|k| Point {
                at: vec![place(k, 2), place(k, 3)],
                trades: 50,
                by: Some(3.0 * place(k, 2) + 2.0 * turn(k, 7)),
            })
            .collect();
        let read: Vec<(usize, f64)> = noisy
            .iter()
            .enumerate()
            .map(|(run, point)| (run, point.by.unwrap()))
            .collect();
        assert_eq!(weights(&noisy, &read), [1.0, 0.0]);
        // A figure no name moves: every name counts the same.
        let flat: Vec<Point> = (1..=40u64)
            .map(|k| Point {
                at: vec![place(k, 2), place(k, 3)],
                trades: 50,
                by: Some(1.0),
            })
            .collect();
        assert_eq!(
            weights(&flat, &(0..40).map(|run| (run, 1.0)).collect::<Vec<_>>()),
            [1.0, 1.0]
        );
    }

    /// The points around a place are inside its box and the ranges, spread over the box;
    /// a box cut by a range's end names that end.
    #[test]
    fn the_points_around_a_place_fill_its_box_inside_the_ranges() {
        let centre = [0.5, 0.05, 0.98];
        let half = half_width(2);
        assert_eq!(half, 0.075);
        let points = around(&centre, half, 64, 9);
        assert_eq!(points, around(&centre, half, 64, 9));
        assert_ne!(points, around(&centre, half, 64, 10));
        for (axis, (low, high)) in [(0.425, 0.575), (0.0, 0.125), (0.905, 1.0)]
            .into_iter()
            .enumerate()
        {
            let of: Vec<f64> = points.iter().map(|p| p[axis]).collect();
            assert!(of.iter().all(|v| (low..=high).contains(v)), "{axis}");
            // Every quarter of the box has points.
            for quarter in 0..4 {
                let from = low + (high - low) * f64::from(quarter) / 4.0;
                let to = from + (high - low) / 4.0;
                assert!(of.iter().filter(|v| (from..to).contains(*v)).count() >= 8);
            }
        }
        assert_eq!(edges(&centre, half), [(1, false), (2, true)]);
    }

    #[test]
    fn narrow_is_checked_and_written_with_its_defaults() {
        let said = ["trades", "mean_return"];
        assert_eq!(
            spec(json!({})).canonical(&said),
            json!({"by": "mean_return", "stages": 2, "around": 3, "runs": 100, "min_trades": 20})
        );
        // New points among a stage's runs, and many stages: written when asked for.
        assert_eq!(
            spec(json!({"stages": 20, "runs": 10, "fresh": 5})).canonical(&said),
            json!({"by": "mean_return", "stages": 20, "around": 3, "runs": 10, "fresh": 5,
                "min_trades": 20})
        );
        assert!(
            spec(json!({"fresh": 0}))
                .canonical(&said)
                .get("fresh")
                .is_none()
        );
        assert_eq!(half_width(3), 0.0375);
        assert_eq!(half_width(4), 0.01875);
        assert_eq!(half_width(5), 0.01875);
        assert_eq!(half_width(20), 0.01875);
        // No stages: the places are read from the sample alone.
        assert_eq!(
            spec(json!({"stages": 0})).canonical(&said)["stages"],
            json!(0)
        );
        for wrong in [
            json!(1),
            json!({"by": "best"}),
            json!({"stages": 21}),
            json!({"fresh": 101}),
            json!({"runs": 10, "fresh": 11}),
            json!({"stages": -1}),
            json!({"around": 9}),
            json!({"runs": 5_001}),
            json!({"width": 0.1}),
        ] {
            assert!(
                Narrow::of(&wrong, &said, 200, 5_000, 20).is_err(),
                "{wrong}"
            );
        }
    }
}
