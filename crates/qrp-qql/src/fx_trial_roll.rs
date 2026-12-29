//! `roll` of an `fx_trial_vary` (docs/spec/qql.md §2.11c): whether the values that did best
//! over some trading days do well over the days after them. The period's trading days are cut
//! into stretches; before each, a run is chosen by what the runs said over the days before it
//! (their trades closed by then), and the stretch is given the trades the chosen run entered
//! in it. Everything is added up from one table of each run's trades by the day: no run is
//! made again.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::QqlError;

/// The most of runs × trading days of the period a `roll` holds (48 bytes each).
pub const MAX_ROLL_CELLS: usize = 1_500_000;

/// What a run is chosen by, read from its trades of the days learnt from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    SumPips,
    SumReturn,
    MeanPips,
    MeanReturn,
}

const BY: [(&str, By); 4] = [
    ("sum_pips", By::SumPips),
    ("sum_return", By::SumReturn),
    ("mean_pips", By::MeanPips),
    ("mean_return", By::MeanReturn),
];

impl By {
    fn name(self) -> &'static str {
        BY.iter()
            .find(|(_, by)| *by == self)
            .map_or("", |(name, _)| name)
    }

    /// The figure of `sums` (a count, a summed return, summed pips).
    fn of(self, sums: [f64; 3]) -> Option<f64> {
        match self {
            By::SumPips => Some(sums[2]),
            By::SumReturn => Some(sums[1]),
            By::MeanPips => (sums[0] > 0.0).then(|| sums[2] / sums[0]),
            By::MeanReturn => (sums[0] > 0.0).then(|| sums[1] / sums[0]),
        }
    }
}

/// `roll`: `{"learn", "apply", "start"?, "by"?, "min_trades"?}`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Roll {
    /// The trading days before a stretch its run is chosen from: `None` all of them.
    learn: Option<usize>,
    /// The trading days of a stretch.
    apply: usize,
    /// The trading days before the first stretch.
    start: usize,
    by: By,
    /// The fewest trades closed in the days learnt from of a run that is chosen.
    min_trades: u64,
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// The most trading days `learn`, `apply` and `start` may say.
const MAX_DAYS: u64 = 10_000;

impl Roll {
    /// Reads `roll`.
    ///
    /// With `returns_only` (the runs are of several pairs together, whose pips are not one
    /// unit) `by` is a return: `sum_return` when left out.
    pub fn of(written: &Value, returns_only: bool) -> Result<Roll, QqlError> {
        let shape = || {
            invalid(
                "roll は {\"learn\": 取引日の数 か \"all\", \"apply\": 取引日の数, \"start\": 取引日の数, \"by\": 列の名前, \"min_trades\": 0以上の整数} です（learn と apply は要る。start は最初の区間の前の日数で、省くと learn〔\"all\" なら apply〕。by は省くと sum_pips、min_trades は省くと 20）",
            )
        };
        let object = written.as_object().ok_or_else(shape)?;
        if object
            .keys()
            .any(|key| !["learn", "apply", "start", "by", "min_trades"].contains(&key.as_str()))
        {
            return Err(shape());
        }
        let count = |value: &Value| -> Result<usize, QqlError> {
            value
                .as_u64()
                .filter(|n| (1..=MAX_DAYS).contains(n))
                .map(|n| n as usize)
                .ok_or_else(shape)
        };
        let learn = match object.get("learn") {
            Some(Value::String(all)) if all == "all" => None,
            Some(value) => Some(count(value)?),
            None => return Err(shape()),
        };
        let apply = count(object.get("apply").ok_or_else(shape)?)?;
        let start = match object.get("start") {
            None => learn.unwrap_or(apply),
            Some(value) => count(value)?,
        };
        if learn.is_some_and(|learn| start < learn) {
            return Err(invalid(
                "roll の start は learn 以上にします（最初の区間の前に、学ぶ日数が要ります）",
            ));
        }
        let by = match object.get("by") {
            None if returns_only => By::SumReturn,
            None => By::SumPips,
            Some(by) => {
                let by = by.as_str().ok_or_else(shape)?;
                BY.iter()
                    .find(|(name, _)| *name == by)
                    .map(|(_, by)| *by)
                    .ok_or_else(|| {
                        invalid(format!(
                            "roll の by は {} のどれかです（日ごとの表から足し算で出せる数字）",
                            BY.map(|(name, _)| name).join("・")
                        ))
                    })?
            }
        };
        if returns_only && matches!(by, By::SumPips | By::MeanPips) {
            return Err(invalid(
                "assets を書いた fx_trial_vary の roll の by は sum_return か mean_return です（1pips の大きさがペアで違うので、ペアをまとめた通りは割合で選びます。省くと sum_return）",
            ));
        }
        Ok(Roll {
            learn,
            apply,
            start,
            by,
            min_trades: match object.get("min_trades") {
                None => 20,
                Some(value) => value.as_u64().ok_or_else(shape)?,
            },
        })
    }

    /// `roll` with what was left out filled in.
    pub fn canonical(&self) -> Value {
        json!({
            "learn": self.learn.map_or(json!("all"), |learn| json!(learn)),
            "apply": self.apply,
            "start": self.start,
            "by": self.by.name(),
            "min_trades": self.min_trades,
        })
    }
}

/// A run's trades by the trading day: of each of the period's trading days, the count, the
/// summed return and the summed pips of the trades closed on it, the same of the trades
/// entered on it, and what the trades closed on it paid (as a return and in pips).
///
/// The days are kept as they are and a stretch of them is added up day by day when asked
/// for ([`over`]): two runs with the same trades in a stretch say the same to the last bit,
/// whatever they traded before it (a difference of two running sums would not).
pub type Summed = Vec<[f64; 8]>;

/// [`Summed`] of a run from its days: the day and its eight figures each. A day not among
/// `days` (before the period) is left out.
pub fn summed(days: &[i32], of: impl Iterator<Item = (i32, [f64; 8])>) -> Summed {
    let mut each = vec![[0.0; 8]; days.len()];
    for (day, said) in of {
        if let Ok(at) = days.binary_search(&day) {
            each[at] = said;
        }
    }
    each
}

/// The trades closed (`side` 0) or entered (`side` 1) on the days `from..to` of a run.
fn over(summed: &Summed, side: usize, from: usize, to: usize) -> [f64; 3] {
    let mut sums = [0.0; 3];
    for day in &summed[from..to] {
        for (part, sum) in sums.iter_mut().enumerate() {
            *sum += day[side * 3 + part];
        }
    }
    sums
}

fn number(value: f64) -> Value {
    if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

/// The value `share` of the way through `sorted` (0: the least, 1: the greatest), between
/// the two beside it in proportion. `None` of none.
fn quantile(sorted: &[f64], share: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let at = share * last as f64;
    let below = at.floor() as usize;
    let above = (below + 1).min(last);
    Some(sorted[below] + (sorted[above] - sorted[below]) * (at - below as f64))
}

fn sorted(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    values
}

/// The places of `values` in their order, equal ones the mean of their places.
fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|a, b| values[*a].total_cmp(&values[*b]));
    let mut ranks = vec![0.0; values.len()];
    let mut at = 0;
    while at < order.len() {
        let mut end = at + 1;
        while end < order.len() && values[order[end]] == values[order[at]] {
            end += 1;
        }
        let rank = (at + end - 1) as f64 / 2.0;
        for place in &order[at..end] {
            ranks[*place] = rank;
        }
        at = end;
    }
    ranks
}

/// Spearman's rank correlation of the pairs: `None` of fewer than three, or when either
/// side is all one value.
pub(crate) fn rank_correlation(pairs: &[(f64, f64)]) -> Option<f64> {
    if pairs.len() < 3 {
        return None;
    }
    let a = ranks(&pairs.iter().map(|pair| pair.0).collect::<Vec<_>>());
    let b = ranks(&pairs.iter().map(|pair| pair.1).collect::<Vec<_>>());
    let mean = (pairs.len() - 1) as f64 / 2.0;
    let (mut both, mut left, mut right) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(&b) {
        both += (x - mean) * (y - mean);
        left += (x - mean) * (x - mean);
        right += (y - mean) * (y - mean);
    }
    (left > 0.0 && right > 0.0).then(|| both / (left * right).sqrt())
}

/// A point as a key: the bits of its values (`-0.0` as `0.0`).
fn point(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| (v + 0.0).to_bits()).collect()
}

/// For each run, the runs beside it: the next value tried below and above of one name, the
/// other names the same.
fn beside(points: &[Vec<f64>]) -> Vec<Vec<usize>> {
    let names = points.first().map_or(0, Vec::len);
    let at: HashMap<Vec<u64>, usize> = points
        .iter()
        .enumerate()
        .map(|(run, of)| (point(of), run))
        .collect();
    let axes: Vec<Vec<f64>> = (0..names)
        .map(|axis| {
            let mut of = sorted(points.iter().map(|point| point[axis]).collect());
            of.dedup();
            of
        })
        .collect();
    points
        .iter()
        .map(|of| {
            let mut near = Vec::new();
            for (axis, tried) in axes.iter().enumerate() {
                let place = tried.partition_point(|v| *v < of[axis]);
                let others = [
                    place.checked_sub(1).map(|below| tried[below]),
                    tried.get(place + 1).copied(),
                ];
                for other in others.into_iter().flatten() {
                    let mut moved = of.clone();
                    moved[axis] = other;
                    if let Some(run) = at.get(&point(&moved)) {
                        near.push(*run);
                    }
                }
            }
            near
        })
        .collect()
}

/// A count, a summed return, summed pips and the means of a trade, as an object.
fn figures(sums: [f64; 3]) -> Map<String, Value> {
    let mean = |sum: f64| {
        if sums[0] > 0.0 {
            number(sum / sums[0])
        } else {
            Value::Null
        }
    };
    let mut out = Map::new();
    out.insert("trades".into(), number(sums[0]));
    out.insert("sum_pips".into(), number(sums[2]));
    out.insert("sum_return".into(), number(sums[1]));
    out.insert("mean_pips".into(), mean(sums[2]));
    out.insert("mean_return".into(), mean(sums[1]));
    out
}

/// The middle, the 5% and the 95% of `values`.
fn spread(values: Vec<f64>) -> Value {
    let values = sorted(values);
    let at = |share: f64| quantile(&values, share).map_or(Value::Null, number);
    json!({"median": at(0.5), "p5": at(0.05), "p95": at(0.95)})
}

/// The mean of `values`, null of none.
fn mean_of(values: impl Iterator<Item = f64>) -> Value {
    let (mut sum, mut count) = (0.0, 0usize);
    for value in values {
        sum += value;
        count += 1;
    }
    if count == 0 {
        Value::Null
    } else {
        number(sum / count as f64)
    }
}

/// The straight line of the second of each pair on the first by least squares: how many
/// pairs, their correlation and the line's slope (null of fewer than three pairs, or when
/// a side is all one value).
fn line(pairs: &[(f64, f64)]) -> Value {
    let n = pairs.len() as f64;
    let (mean_x, mean_y) = (
        pairs.iter().map(|pair| pair.0).sum::<f64>() / n,
        pairs.iter().map(|pair| pair.1).sum::<f64>() / n,
    );
    let (mut both, mut left, mut right) = (0.0, 0.0, 0.0);
    for (x, y) in pairs {
        both += (x - mean_x) * (y - mean_y);
        left += (x - mean_x) * (x - mean_x);
        right += (y - mean_y) * (y - mean_y);
    }
    let known = pairs.len() >= 3 && left > 0.0 && right > 0.0;
    json!({
        "pairs": pairs.len(),
        "corr": if known { number(both / (left * right).sqrt()) } else { Value::Null },
        "slope": if known { number(both / left) } else { Value::Null },
    })
}

/// The `roll` of an answer: `names` the names varied, `chosen` the values of each run,
/// `days` the period's trading days (as `2026-11-24`), and `runs` each run's [`Summed`] over
/// them.
pub fn roll(
    roll: &Roll,
    names: &[String],
    chosen: &[Vec<Value>],
    days: &[String],
    runs: &[Summed],
) -> Result<Value, QqlError> {
    let steps = days.len().saturating_sub(roll.start) / roll.apply;
    if steps == 0 {
        return Err(invalid(format!(
            "期間の取引日は{}日で、roll の区間が1つも取れません（最初の区間の前に{}日、区間は{}日）。期間を長くするか、日数を減らします",
            days.len(),
            roll.start,
            roll.apply
        )));
    }
    let points: Vec<Vec<f64>> = chosen
        .iter()
        .map(|of| of.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect())
        .collect();
    let near = beside(&points);
    let end = roll.start + steps * roll.apply;
    let mut rows: Vec<Value> = Vec::with_capacity(steps);
    let mut held: Option<usize> = None;
    let mut first: Option<usize> = None;
    let (mut chained, mut best_steps) = ([0.0; 3], [0.0; 2]);
    let (mut switches, mut picked_steps, mut kept_steps, mut idle_steps) = (0u64, 0u64, 0u64, 0u64);
    let mut correlations: Vec<f64> = Vec::new();
    let (mut over_pips, mut over_return): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
    // Every run of every stretch with trades on both sides: its figure learnt from and the
    // same figure of the stretch. And those of the runs in the best tenth learnt from.
    let mut pooled: Vec<(f64, f64)> = Vec::new();
    let mut top: Vec<(f64, f64)> = Vec::new();
    for step in 0..steps {
        let from = roll.start + step * roll.apply;
        let to = from + roll.apply;
        let since = roll.learn.map_or(0, |learn| from - learn);
        let learnt: Vec<[f64; 3]> = runs.iter().map(|run| over(run, 0, since, from)).collect();
        let said: Vec<Option<f64>> = learnt.iter().map(|sums| roll.by.of(*sums)).collect();
        // The lesser of a run's own figure and the median of it with the runs beside it; of
        // equal ones the greater own figure, then the earlier run.
        let mut best: Option<(f64, f64, usize)> = None;
        for (run, own) in said.iter().enumerate() {
            let Some(own) = own.filter(|_| learnt[run][0] >= roll.min_trades as f64) else {
                continue;
            };
            let mut around = vec![own];
            around.extend(near[run].iter().filter_map(|other| said[*other]));
            let around = sorted(around);
            let score = quantile(&around, 0.5).unwrap_or(own).min(own);
            let better = best.is_none_or(|(most, most_own, _)| {
                score
                    .total_cmp(&most)
                    .then(own.total_cmp(&most_own))
                    .is_gt()
            });
            if better {
                best = Some((score, own, run));
            }
        }
        let how = match (best, held) {
            (Some((_, _, run)), before) => {
                picked_steps += 1;
                if before.is_some_and(|before| before != run) {
                    switches += 1;
                }
                held = Some(run);
                first.get_or_insert(run);
                "picked"
            }
            (None, Some(_)) => {
                kept_steps += 1;
                "kept"
            }
            (None, None) => {
                idle_steps += 1;
                "none"
            }
        };
        let applied: Vec<[f64; 3]> = runs.iter().map(|run| over(run, 1, from, to)).collect();
        let pips = sorted(applied.iter().map(|sums| sums[2]).collect());
        let gains = sorted(applied.iter().map(|sums| sums[1]).collect());
        let last = pips.len() - 1;
        best_steps[0] += pips[last];
        best_steps[1] += gains[last];
        let both: Vec<(f64, f64)> = (0..runs.len())
            .filter(|run| learnt[*run][0] > 0.0 && applied[*run][0] > 0.0)
            .filter_map(|run| Some((said[run]?, roll.by.of(applied[run])?)))
            .collect();
        pooled.extend(&both);
        let mut ordered = both.clone();
        ordered.sort_by(|a, b| b.0.total_cmp(&a.0));
        top.extend(&ordered[..ordered.len().div_ceil(10)]);
        let correlation = rank_correlation(&both);
        correlations.extend(correlation);
        let own = held.map(|run| applied[run]);
        if let Some(own) = own {
            for (sum, part) in chained.iter_mut().zip(own) {
                *sum += part;
            }
            over_pips.push(own[2] - quantile(&pips, 0.5).unwrap_or(0.0));
            over_return.push(own[1] - quantile(&gains, 0.5).unwrap_or(0.0));
        }
        let mut row = vec![
            json!(step),
            json!(days[since]),
            json!(days[from - 1]),
            json!(days[from]),
            json!(days[to - 1]),
            held.map_or(Value::Null, |run| json!(run)),
        ];
        row.extend(
            (0..names.len()).map(|axis| held.map_or(Value::Null, |run| chosen[run][axis].clone())),
        );
        row.extend([
            json!(how),
            held.map_or(Value::Null, |run| number(learnt[run][0])),
            held.and_then(|run| said[run]).map_or(Value::Null, number),
            own.map_or(Value::Null, |own| number(own[0])),
            own.map_or(Value::Null, |own| number(own[2])),
            own.map_or(Value::Null, |own| number(own[1])),
            quantile(&pips, 0.5).map_or(Value::Null, number),
            number(pips[last]),
            number(pips[0]),
            quantile(&gains, 0.5).map_or(Value::Null, number),
            number(gains[last]),
            number(gains[0]),
            correlation.map_or(Value::Null, number),
            json!(both.len()),
        ]);
        rows.push(Value::Array(row));
    }
    // Each run held through every stretch.
    let whole: Vec<[f64; 3]> = runs
        .iter()
        .map(|run| over(run, 1, roll.start, end))
        .collect();
    let across = |pick: &dyn Fn(&[f64]) -> Option<f64>| -> Map<String, Value> {
        let of = |part: usize| -> Vec<f64> { whole.iter().map(|sums| sums[part]).collect() };
        let means = |part: usize| -> Vec<f64> {
            whole
                .iter()
                .filter(|sums| sums[0] > 0.0)
                .map(|sums| sums[part] / sums[0])
                .collect()
        };
        let said = |values: Vec<f64>| pick(&sorted(values)).map_or(Value::Null, number);
        let mut out = Map::new();
        out.insert("trades".into(), said(of(0)));
        out.insert("sum_pips".into(), said(of(2)));
        out.insert("sum_return".into(), said(of(1)));
        out.insert("mean_pips".into(), said(means(2)));
        out.insert("mean_return".into(), said(means(1)));
        out
    };
    let middle = across(&|values| quantile(values, 0.5));
    let mean = across(&|values| {
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    });
    let most = |part: usize| {
        whole
            .iter()
            .map(|sums| sums[part])
            .max_by(f64::total_cmp)
            .map_or(Value::Null, number)
    };
    // The run chosen first, held from its stretch on (no run is held before it).
    let fixed = first.map(|run| {
        let from = roll.start + idle_steps as usize * roll.apply;
        let mut of = figures(over(&runs[run], 1, from, end));
        of.insert("run".into(), json!(run));
        for (axis, name) in names.iter().enumerate() {
            of.insert(name.clone(), chosen[run][axis].clone());
        }
        of
    });
    let mut columns: Vec<&str> = vec![
        "step",
        "learn_from",
        "learn_to",
        "apply_from",
        "apply_to",
        "run",
    ];
    columns.extend(names.iter().map(String::as_str));
    columns.extend([
        "how",
        "learn_trades",
        "learn_by",
        "trades",
        "sum_pips",
        "sum_return",
        "all_median_pips",
        "all_max_pips",
        "all_min_pips",
        "all_median_return",
        "all_max_return",
        "all_min_return",
        "rank_corr",
        "rank_runs",
    ]);
    let mut out = roll.canonical();
    out["days"] = json!(days.len());
    out["unused_days"] = json!(days.len() - end);
    out["steps"] = json!({"columns": columns, "rows": rows});
    out["total"] = json!({
        "steps": steps,
        "picked_steps": picked_steps,
        "kept_steps": kept_steps,
        "idle_steps": idle_steps,
        "switches": switches,
        "chained": figures(chained),
        "fixed": fixed,
        "runs_median": middle,
        "runs_mean": mean,
        "best_run": {"sum_pips": most(2), "sum_return": most(1)},
        "best_steps": {"sum_pips": number(best_steps[0]), "sum_return": number(best_steps[1])},
        "rank_corr_median": quantile(&sorted(correlations.clone()), 0.5).map_or(Value::Null, number),
        "rank_corr_steps": correlations.len(),
        "over_median": {"sum_pips": spread(over_pips), "sum_return": spread(over_return)},
        "pooled": line(&pooled),
        "top_tenth": {
            "pairs": top.len(),
            "learn_mean": mean_of(top.iter().map(|pair| pair.0)),
            "apply_mean": mean_of(top.iter().map(|pair| pair.1)),
        },
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(n: usize) -> (Vec<i32>, Vec<String>) {
        (
            (0..n as i32).collect(),
            (0..n).map(|day| format!("d{day:02}")).collect(),
        )
    }

    /// A run that closes and enters one trade a day, of `pips(day)` pips.
    fn daily(days: &[i32], pips: impl Fn(i32) -> f64) -> Summed {
        summed(
            days,
            days.iter().map(|day| {
                let p = pips(*day);
                (*day, [1.0, p / 100.0, p, 1.0, p / 100.0, p, 0.0, 0.0])
            }),
        )
    }

    /// Two runs with the same trades in the days learnt from are equal to the last bit,
    /// whatever they traded before: the earlier is chosen.
    #[test]
    fn runs_alike_in_the_days_learnt_from_are_equal_whatever_came_before() {
        let (numbers, texts) = days(6);
        let run = |before: [f64; 3]| {
            daily(&numbers, move |day| match day {
                0..=2 => before[day as usize],
                3 => 12.3,
                _ => 1.0,
            })
        };
        // The running sums up to day 3 differ in their last bits between these.
        let runs = vec![run([0.1, 0.2, 0.7]), run([1e9 + 0.3, -7.7, 0.1])];
        let chosen = vec![vec![json!(1)], vec![json!(2)]];
        let names = vec!["n".to_owned()];
        let asked = Roll::of(
            &json!({"learn": 1, "apply": 1, "start": 4, "min_trades": 1}),
            false,
        )
        .unwrap();
        let said = roll(&asked, &names, &chosen, &texts, &runs).unwrap();
        let rows = said["steps"]["rows"].as_array().unwrap();
        assert_eq!(rows[0][2], "d03");
        assert_eq!(rows[0][5], 0, "{rows:?}");
        assert_eq!(over(&runs[0], 0, 3, 4), over(&runs[1], 0, 3, 4));
    }

    #[test]
    fn a_stretch_is_given_the_run_that_did_best_over_the_days_before_it() {
        let (numbers, texts) = days(10);
        // Run 0 gains on the first five days and loses after; run 1 the other way round.
        let runs = vec![
            daily(&numbers, |day| if day < 5 { 10.0 } else { -10.0 }),
            daily(&numbers, |day| if day < 5 { -10.0 } else { 10.0 }),
        ];
        let chosen = vec![vec![json!(1)], vec![json!(2)]];
        let names = vec!["n".to_owned()];
        let asked = Roll::of(&json!({"learn": 2, "apply": 2, "min_trades": 1}), false).unwrap();
        let said = roll(&asked, &names, &chosen, &texts, &runs).unwrap();
        assert_eq!(said["days"], 10);
        assert_eq!(said["unused_days"], 0);
        let rows = said["steps"]["rows"].as_array().unwrap();
        // Stretches of days 2-3, 4-5, 6-7, 8-9, each chosen from the two days before.
        assert_eq!(rows.len(), 4);
        let picks: Vec<&Value> = rows.iter().map(|row| &row[5]).collect();
        // Days 4-5 are learnt from one gain and one loss of each run: equal, the earlier.
        assert_eq!(picks, [&json!(0), &json!(0), &json!(0), &json!(1)]);
        assert_eq!(rows[1][1], "d02");
        assert_eq!(rows[1][2], "d03");
        assert_eq!(rows[1][3], "d04");
        assert_eq!(rows[1][4], "d05");
        assert_eq!(rows[0][6], 1);
        assert_eq!(rows[0][7], "picked");
        // What run 0 entered on days 2-3, 4-5 and 6-7, and run 1 on 8-9.
        let total = &said["total"];
        assert_eq!(total["chained"]["sum_pips"], 20.0 + 0.0 - 20.0 + 20.0);
        assert_eq!(total["chained"]["trades"], 8.0);
        assert_eq!(total["switches"], 1);
        assert_eq!(total["picked_steps"], 4);
        // Run 0 held from day 2 on: three gains, five losses.
        assert_eq!(total["fixed"]["run"], 0);
        assert_eq!(total["fixed"]["n"], 1);
        assert_eq!(total["fixed"]["sum_pips"], -20.0);
        assert_eq!(total["runs_median"]["sum_pips"], 0.0);
        assert_eq!(total["runs_mean"]["sum_pips"], 0.0);
        assert_eq!(total["best_run"]["sum_pips"], 20.0);
        // The better run of each stretch: 20, 0, 20, 20.
        assert_eq!(total["best_steps"]["sum_pips"], 60.0);
        // Two runs are too few for a rank correlation.
        assert_eq!(total["rank_corr_median"], Value::Null);
        // What a run said before a stretch against what it said in it, over the four
        // stretches: (20, 20), (20, 0), (0, -20), (-20, -20) of run 0 and the opposite of
        // run 1.
        assert_eq!(total["pooled"]["pairs"], 8);
        // The products add up to 1,600 and the squares to 2,400.
        assert!((total["pooled"]["slope"].as_f64().unwrap() - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(rows[0][20], 2);
    }

    #[test]
    fn a_stretch_no_run_can_be_chosen_for_keeps_the_run_before_or_none() {
        let (numbers, texts) = days(7);
        // No trade before day 3.
        let runs = vec![
            summed(
                &numbers,
                (3..7).map(|day| (day, [1.0, 0.01, 1.0, 1.0, 0.01, 1.0, 0.0, 0.0])),
            ),
            summed(
                &numbers,
                (3..7).map(|day| (day, [1.0, 0.02, 2.0, 1.0, 0.02, 2.0, 0.0, 0.0])),
            ),
        ];
        let chosen = vec![vec![json!(1)], vec![json!(2)]];
        let names = vec!["n".to_owned()];
        let asked = Roll::of(
            &json!({"learn": "all", "apply": 1, "start": 2, "min_trades": 2}),
            false,
        )
        .unwrap();
        let said = roll(&asked, &names, &chosen, &texts, &runs).unwrap();
        let rows = said["steps"]["rows"].as_array().unwrap();
        let how: Vec<&Value> = rows.iter().map(|row| &row[7]).collect();
        // Before days 2, 3 and 4 no run has closed two trades; before day 5 both have.
        assert_eq!(how, ["none", "none", "none", "picked", "picked"]);
        assert_eq!(rows[0][5], Value::Null);
        assert_eq!(rows[3][5], 1);
        assert_eq!(rows[3][1], "d00");
        let total = &said["total"];
        assert_eq!(total["idle_steps"], 3);
        assert_eq!(total["chained"]["sum_pips"], 4.0);
        // The fixed run is held from the first stretch a run was chosen for.
        assert_eq!(total["fixed"]["sum_pips"], 4.0);
        assert_eq!(total["runs_median"]["sum_pips"], 6.0);
    }

    #[test]
    fn the_run_chosen_is_of_a_level_place_and_the_rank_correlation_counts_ties() {
        let (numbers, texts) = days(4);
        // Along one name: a lone peak at the first value, a level place at the last three.
        let gains = [90.0, -20.0, 50.0, 60.0, 50.0];
        let runs: Vec<Summed> = gains
            .iter()
            .map(|gain| daily(&numbers, |_| *gain))
            .collect();
        let chosen: Vec<Vec<Value>> = (0..5).map(|n| vec![json!(n * 10)]).collect();
        let names = vec!["n".to_owned()];
        let asked = Roll::of(&json!({"learn": 2, "apply": 2, "min_trades": 0}), false).unwrap();
        let said = roll(&asked, &names, &chosen, &texts, &runs).unwrap();
        let row = &said["steps"]["rows"][0];
        // 60 with 50s beside it (the median 50) before 90 with -20 beside it (35).
        assert_eq!(row[5], 3);
        assert_eq!(row[6], 30);
        // Every run does over the stretch what it did before it.
        assert_eq!(row[19], 1.0);
        assert_eq!(row[20], 5);
        assert_eq!(said["total"]["rank_corr_median"], 1.0);
        assert_eq!(said["total"]["over_median"]["sum_pips"]["median"], 20.0);
        // Over the stretch every run says what it said before it: a line of slope 1. The
        // best tenth of five runs is the one that said most (180 over two days).
        assert_eq!(said["total"]["pooled"]["pairs"], 5);
        assert_eq!(said["total"]["pooled"]["slope"], 1.0);
        assert_eq!(said["total"]["pooled"]["corr"], 1.0);
        assert_eq!(
            said["total"]["top_tenth"],
            json!({"pairs": 1, "learn_mean": 180.0, "apply_mean": 180.0})
        );
        assert_eq!(
            rank_correlation(&[(1.0, 3.0), (2.0, 2.0), (3.0, 1.0)]),
            Some(-1.0)
        );
        assert_eq!(
            rank_correlation(&[(1.0, 1.0), (1.0, 1.0), (1.0, 1.0)]),
            None
        );
        assert_eq!(ranks(&[5.0, 1.0, 5.0]), [1.5, 0.0, 1.5]);
    }

    #[test]
    fn roll_is_checked() {
        for wrong in [
            json!({"apply": 1}),
            json!({"learn": 5}),
            json!({"learn": 0, "apply": 1}),
            json!({"learn": 5, "apply": 1, "start": 3}),
            json!({"learn": 5, "apply": 1, "by": "profit_factor"}),
            json!({"learn": 5, "apply": 1, "step": 1}),
            json!({"learn": "some", "apply": 1}),
        ] {
            assert_eq!(
                Roll::of(&wrong, false).unwrap_err().code,
                "QQL_INVALID_QUERY",
                "{wrong}"
            );
        }
        assert_eq!(
            Roll::of(&json!({"learn": "all", "apply": 5}), false)
                .unwrap()
                .canonical(),
            json!({"learn": "all", "apply": 5, "start": 5, "by": "sum_pips", "min_trades": 20})
        );
        let (_, texts) = days(3);
        let asked = Roll::of(&json!({"learn": 5, "apply": 1}), false).unwrap();
        let refused = roll(&asked, &[], &[], &texts, &[]).unwrap_err();
        assert_eq!(refused.code, "QQL_INVALID_QUERY");
    }
}
