//! `effects` of an `fx_trial_vary` with `sample` (docs/spec/qql.md §2.11c): what each name
//! varied, and each two of them together, do to one column of the runs. The points of a
//! sample move every name at once, so a name is read by cutting the points by its value and
//! setting the middles of the parts side by side. Numbers only: nothing is chosen, fixed or
//! named good by them.

use serde_json::{Value, json};

use crate::QqlError;

/// The most parts a name's values are cut into, and the most parts the points are split into
/// to see whether a difference holds in each.
const MAX_BINS: usize = 8;
const MAX_PARTS: usize = 8;

/// The parts a name's values are cut into when two names are read together.
const PAIR_BINS: usize = 3;

/// `effects`: `{"by"?, "bins"?, "parts"?, "min_trades"?}`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Effects {
    /// The place of the column read among what a run says.
    by: usize,
    bins: usize,
    parts: usize,
    min_trades: u64,
}

impl Effects {
    /// `said`: what a run's row says after its values.
    pub fn of(written: &Value, said: &[&str]) -> Result<Effects, QqlError> {
        let shape = || {
            QqlError::new(
                "QQL_INVALID_QUERY",
                format!(
                    "effects は {{\"by\": 列の名前, \"bins\": 2〜{MAX_BINS}, \"parts\": 2〜{MAX_PARTS}, \"min_trades\": 0以上の整数}} です（どれも省ける。既定は day_ratio〔daily が false なら mean_return〕・4・4・1。by は {} のどれか）",
                    said.join("・")
                ),
            )
        };
        let object = written.as_object().ok_or_else(shape)?;
        if object
            .keys()
            .any(|key| !["by", "bins", "parts", "min_trades"].contains(&key.as_str()))
        {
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
                    .filter(|n| (2..=most as u64).contains(n))
                    .map(|n| n as usize)
                    .ok_or_else(shape),
            }
        };
        Ok(Effects {
            by,
            bins: count("bins", 4, MAX_BINS)?,
            parts: count("parts", 4, MAX_PARTS)?,
            min_trades: match object.get("min_trades") {
                None => 1,
                Some(value) => value.as_u64().ok_or_else(shape)?,
            },
        })
    }

    pub fn canonical(&self, said: &[&str]) -> Value {
        json!({"by": said[self.by], "bins": self.bins, "parts": self.parts,
            "min_trades": self.min_trades})
    }

    /// The place of the column read among what a run says.
    pub fn by(&self) -> usize {
        self.by
    }
}

/// A run: the values of its names, its trades and what it says in the column read.
pub struct Point {
    pub values: Vec<f64>,
    pub trades: u64,
    pub by: Option<f64>,
}

/// The middle of `values` (the mean of the two in the middle of an even number); `None` of
/// none.
fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    Some(if values.len() % 2 == 1 {
        values[half]
    } else {
        (values[half - 1] + values[half]) / 2.0
    })
}

/// The greatest less the least of `values`; `None` of none.
fn width(values: impl Iterator<Item = f64>) -> Option<f64> {
    values
        .fold(None, |ends: Option<(f64, f64)>, v| {
            Some(ends.map_or((v, v), |(least, most)| (least.min(v), most.max(v))))
        })
        .map(|(least, most)| most - least)
}

/// Cuts `values` into at most `bins` parts of as equal a count as they let, in order: equal
/// values are never parted. Gives each value's part and the parts' least and greatest values.
fn cut(values: &[f64], bins: usize) -> (Vec<usize>, Vec<(f64, f64)>) {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|a, b| values[*a].total_cmp(&values[*b]));
    let n = order.len();
    let mut of = vec![0; n];
    let mut ends: Vec<(f64, f64)> = Vec::new();
    let mut begin = 0;
    for bin in 1..=bins {
        let mut end = (bin * n / bins).max(begin);
        while end > begin && end < n && values[order[end]] == values[order[end - 1]] {
            end += 1;
        }
        if end == begin {
            continue;
        }
        for at in &order[begin..end] {
            of[*at] = ends.len();
        }
        ends.push((values[order[begin]], values[order[end - 1]]));
        begin = end;
    }
    (of, ends)
}

/// SplitMix64 of `seed` and a run's place: the part a run is of.
fn part_of(seed: u64, at: usize, parts: usize) -> usize {
    let mut z = seed.wrapping_add((at as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) % parts as u64) as usize
}

/// The groups (of `groups`, each run in the one `group` says) whose runs' middle is the
/// greatest and the least, among the runs `counted`; of equal ones the earlier group is the
/// best and the worst. `None` with fewer than two groups that have a run.
fn ends(
    groups: usize,
    group: &[usize],
    by: &[f64],
    counted: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let middles: Vec<(usize, f64)> = (0..groups)
        .filter_map(|g| {
            let of = (0..by.len())
                .filter(|at| group[*at] == g && counted(*at))
                .map(|at| by[at])
                .collect();
            Some((g, median(of)?))
        })
        .collect();
    let best = middles
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))?;
    let worst = middles
        .iter()
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?;
    (best.0 != worst.0).then_some((best.0, worst.0))
}

/// Whether a difference between the groups holds outside the runs it was found in: for each
/// part, the best and the worst group are chosen by the runs of the other parts, and the
/// part says whether the middle of its runs of that best group is above that of its runs of
/// that worst. Gives in how many parts it is, and in how many it could be read (both groups
/// chosen and both with a run in the part).
fn agree(
    parts: usize,
    part: &[usize],
    groups: usize,
    group: &[usize],
    by: &[f64],
) -> (usize, usize) {
    (0..parts).fold((0, 0), |(above, read), p| {
        let Some((best, worst)) = ends(groups, group, by, &|at| part[at] != p) else {
            return (above, read);
        };
        let middle = |g: usize| {
            median(
                (0..by.len())
                    .filter(|at| part[*at] == p && group[*at] == g)
                    .map(|at| by[at])
                    .collect(),
            )
        };
        match (middle(best), middle(worst)) {
            (Some(best), Some(worst)) => (above + usize::from(best > worst), read + 1),
            _ => (above, read),
        }
    })
}

/// For `narrow`: of each name (its values a run in `at`), how far the middles of `by` over
/// four stretches of its values are apart, when the direction held in more than half of
/// four parts of the runs (the best and the worst stretch chosen from the other parts, as
/// `agree`); `None` for a name whose direction did not hold.
pub(crate) fn steady_widths(at: &[Vec<f64>], by: &[f64], seed: u64) -> Vec<Option<f64>> {
    const PARTS: usize = 4;
    let part: Vec<usize> = (0..by.len()).map(|run| part_of(seed, run, PARTS)).collect();
    (0..at.first().map_or(0, Vec::len))
        .map(|name| {
            let values: Vec<f64> = at.iter().map(|at| at[name]).collect();
            let (of, ends) = cut(&values, PARTS);
            let (agreed, _) = agree(PARTS, &part, ends.len(), &of, by);
            if 2 * agreed <= PARTS {
                return None;
            }
            width((0..ends.len()).filter_map(|group| {
                median(
                    (0..by.len())
                        .filter(|run| of[*run] == group)
                        .map(|run| by[run])
                        .collect(),
                )
            }))
        })
        .collect()
}

/// The `effects` of the answer. `seed`: of the split of the runs into parts (the query's
/// own, so the same answer every time).
pub fn effects(
    spec: &Effects,
    said: &[&str],
    names: &[String],
    seed: u64,
    points: &[Point],
) -> Value {
    let counted: Vec<&Point> = points
        .iter()
        .filter(|p| p.trades >= spec.min_trades && p.by.is_some_and(f64::is_finite))
        .collect();
    let by: Vec<f64> = counted.iter().filter_map(|p| p.by).collect();
    let n = by.len();
    let part: Vec<usize> = (0..n).map(|at| part_of(seed, at, spec.parts)).collect();
    let share = |of: &[f64]| {
        (!of.is_empty()).then(|| of.iter().filter(|v| **v > 0.0).count() as f64 / of.len() as f64)
    };
    let within = |which: &dyn Fn(usize) -> bool| -> Vec<f64> {
        (0..n).filter(|at| which(*at)).map(|at| by[at]).collect()
    };
    let mut name_rows = Vec::new();
    let mut bin_rows = Vec::new();
    let mut ranges = Vec::new();
    for (k, name) in names.iter().enumerate() {
        let values: Vec<f64> = counted.iter().map(|p| p.values[k]).collect();
        let (of, ends) = cut(&values, spec.bins);
        let middles: Vec<Option<f64>> = (0..ends.len())
            .map(|bin| median(within(&|at| of[at] == bin)))
            .collect();
        for (bin, (from, to)) in ends.iter().enumerate() {
            let inside = within(&|at| of[at] == bin);
            bin_rows.push(json!([
                name,
                bin,
                from,
                to,
                inside.len(),
                middles[bin],
                share(&inside)
            ]));
        }
        let known = || {
            middles
                .iter()
                .enumerate()
                .filter_map(|(bin, m)| Some((bin, (*m)?)))
        };
        let best = known().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        let worst = known().min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        let (above, read) = agree(spec.parts, &part, ends.len(), &of, &by);
        name_rows.push(json!([
            name,
            width(known().map(|(_, m)| m)),
            best.map(|(bin, _)| bin),
            worst.map(|(bin, _)| bin),
            above,
            read
        ]));
        if let (Some(first), Some(last)) = (ends.first(), ends.last()) {
            ranges.push(json!([name, first.0, last.1]));
        }
    }
    // Two names together: the cells of a coarser cut of each, and how much of their spread
    // the two names' own parts do not give (a cell less its row's and its column's middle,
    // plus the middle of all).
    let all = median(by.clone());
    let mut pair_rows = Vec::new();
    let mut cell_rows = Vec::new();
    for a in 0..names.len() {
        for b in a + 1..names.len() {
            let cuts = [a, b].map(|k| {
                let values: Vec<f64> = counted.iter().map(|p| p.values[k]).collect();
                cut(&values, PAIR_BINS.min(spec.bins))
            });
            let ([of_a, of_b], [ends_a, ends_b]) =
                ([&cuts[0].0, &cuts[1].0], [&cuts[0].1, &cuts[1].1]);
            let row = |i: usize| median(within(&|at| of_a[at] == i));
            let column = |j: usize| median(within(&|at| of_b[at] == j));
            let mut cells = Vec::new();
            let mut least = usize::MAX;
            for i in 0..ends_a.len() {
                for j in 0..ends_b.len() {
                    let inside = within(&|at| of_a[at] == i && of_b[at] == j);
                    let runs = inside.len();
                    least = least.min(runs);
                    let middle = median(inside);
                    cell_rows.push(json!([names[a], names[b], i, j, runs, middle]));
                    if let (Some(middle), Some(row), Some(column), Some(all)) =
                        (middle, row(i), column(j), all)
                    {
                        cells.push(((i, j), middle, middle - row - column + all));
                    }
                }
            }
            let cell: Vec<usize> = (0..n)
                .map(|at| of_a[at] * ends_b.len() + of_b[at])
                .collect();
            let (above, read) = agree(spec.parts, &part, ends_a.len() * ends_b.len(), &cell, &by);
            pair_rows.push(json!([
                names[a],
                names[b],
                width(cells.iter().map(|c| c.1)),
                width(cells.iter().map(|c| c.2)),
                above,
                read,
                least
            ]));
        }
    }
    json!({
        "by": said[spec.by],
        "bins": spec.bins,
        "parts": spec.parts,
        "min_trades": spec.min_trades,
        "runs": n,
        "left_out": points.len() - n,
        "all": {
            "positive_share": share(&by),
            "median": all,
            "part_medians": (0..spec.parts)
                .map(|p| median(within(&|at| part[at] == p)))
                .collect::<Vec<_>>(),
            "ranges": {"columns": ["name", "from", "to"], "rows": ranges},
        },
        "names": {
            "columns": ["name", "width", "best_bin", "worst_bin", "agree", "parts_read"],
            "rows": name_rows,
        },
        "bins": {
            "columns": ["name", "bin", "from", "to", "runs", "median", "positive_share"],
            "rows": bin_rows,
        },
        "pairs": {
            "columns": ["a", "b", "width", "beyond_each", "agree", "parts_read", "least_runs"],
            "rows": pair_rows,
        },
        "cells": {
            "columns": ["a", "b", "bin_a", "bin_b", "runs", "median"],
            "rows": cell_rows,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(written: Value) -> Effects {
        Effects::of(&written, &["trades", "mean_return"]).unwrap()
    }

    /// Equal values are never parted, and the parts are as equal as that lets them be.
    #[test]
    fn a_cut_keeps_equal_values_together() {
        let (of, ends) = cut(&[3.0, 1.0, 2.0, 4.0, 1.0, 1.0, 1.0, 5.0], 4);
        assert_eq!(of, [1, 0, 1, 2, 0, 0, 0, 2]);
        assert_eq!(ends, [(1.0, 1.0), (2.0, 3.0), (4.0, 5.0)]);
        // Fewer values than parts: a part each.
        let (of, ends) = cut(&[2.0, 1.0], 4);
        assert_eq!((of, ends.len()), (vec![1, 0], 2));
    }

    /// A name the column follows shows a width and the same direction in every part; a name
    /// it does not follow shows neither; two names that only do something together show in
    /// `beyond_each`.
    #[test]
    fn effects_tell_the_names_the_column_follows_alone_and_together() {
        let names: Vec<String> = ["x", "idle", "u", "v"].map(str::to_owned).into();
        // 400 points over the unit cube, from a fixed sequence.
        let mut state = 7u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let points: Vec<Point> = (0..400)
            .map(|_| {
                let values: Vec<f64> = (0..4).map(|_| next()).collect();
                // Rises with `x`; `u` and `v` matter only together (above or below the
                // middle alike); `idle` not at all. A little noise.
                let together = if (values[2] > 0.5) == (values[3] > 0.5) {
                    0.6
                } else {
                    -0.6
                };
                let by = 4.0 * values[0] + together + 0.2 * (next() - 0.5);
                Point {
                    values,
                    trades: 10,
                    by: Some(by),
                }
            })
            .chain([
                Point {
                    values: vec![0.5; 4],
                    trades: 0,
                    by: None,
                },
                Point {
                    values: vec![0.5; 4],
                    trades: 3,
                    by: Some(100.0),
                },
            ])
            .collect();
        let said = ["trades", "mean_return"];
        let found = effects(&spec(json!({"min_trades": 5})), &said, &names, 1, &points);
        assert_eq!(
            (found["runs"].as_u64(), found["left_out"].as_u64()),
            (Some(400), Some(2))
        );
        let row = |table: &str, key: &[&str]| -> Vec<Value> {
            found[table]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| key.iter().enumerate().all(|(at, k)| row[at] == *k))
                .unwrap()
                .as_array()
                .unwrap()
                .clone()
        };
        let number = |value: &Value| value.as_f64().unwrap();
        // `x`: about 3 between the lowest and the highest quarter, the highest the best, in
        // all four parts.
        let x = row("names", &["x"]);
        assert!((number(&x[1]) - 3.0).abs() < 0.5, "{x:?}");
        assert_eq!(
            (&x[2], &x[3], &x[4], &x[5]),
            (&json!(3), &json!(0), &json!(4), &json!(4))
        );
        // `idle`, and `u` alone: far less.
        for name in ["idle", "u", "v"] {
            assert!(number(&row("names", &[name])[1]) < 1.0, "{name}");
        }
        // `u` and `v` together: what the cells say beyond each name's own part is wide;
        // `x` and `idle` together say nothing beyond `x`.
        let together = row("pairs", &["u", "v"]);
        assert!(number(&together[3]) > 0.8, "{together:?}");
        assert!(together[4].as_u64().unwrap() >= 3, "{together:?}");
        assert_eq!(together[5], 4);
        assert!(together[6].as_u64().unwrap() >= 20, "{together:?}");
        // What is chosen by all the runs is not what is checked: a name the column does
        // not follow is not said to hold in every part.
        let idle = row("names", &["idle"]);
        assert!(idle[4].as_u64().unwrap() < 4, "{idle:?}");
        let apart = row("pairs", &["x", "idle"]);
        assert!(number(&apart[3]) < number(&together[3]) / 1.5, "{apart:?}");
        // The cells of a pair hold every run counted.
        let cells: u64 = found["cells"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == "u" && row[1] == "v")
            .map(|row| row[4].as_u64().unwrap())
            .sum();
        assert_eq!(cells, 400);
        // The same seed, the same answer; the ranges are those of the runs counted.
        assert_eq!(
            found,
            effects(&spec(json!({"min_trades": 5})), &said, &names, 1, &points)
        );
        assert_eq!(found["all"]["ranges"]["rows"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn effects_is_checked_and_written_with_its_defaults() {
        let said = ["trades", "mean_return"];
        assert_eq!(
            spec(json!({})).canonical(&said),
            json!({"by": "mean_return", "bins": 4, "parts": 4, "min_trades": 1})
        );
        for wrong in [
            json!(true),
            json!({"by": "sharpe"}),
            json!({"bins": 1}),
            json!({"parts": 9}),
            json!({"min_trades": -1}),
            json!({"top": 3}),
        ] {
            assert!(Effects::of(&wrong, &said).is_err(), "{wrong}");
        }
    }
}
