//! `chance` of an `fx_trial_vary` (docs/spec/qql.md §2.11c): how many of the runs would say
//! as much as the best of them by chance alone. The period's trading days are drawn again
//! with replacement in stretches of days one after another (days beside each other are
//! alike), the same days for every run (runs that trade alike stay alike), and each run's sum
//! over the days drawn less its own sum is what it would say with no edge at all.

use serde_json::{Value, json};

use crate::QqlError;
use crate::fx_trial_roll::Summed;

/// The shares of the runs whose least figure is a level looked at.
const SHARES: [f64; 3] = [0.01, 0.05, 0.10];

/// `chance`: `{"by"?, "draws"?}`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chance {
    /// The place of the figure in a day of [`Summed`]: the summed return or the summed pips
    /// of the trades closed.
    part: usize,
    /// How many times the days are drawn again.
    draws: usize,
    /// How many trading days one after another are drawn together.
    block: usize,
    /// Whether a run with no edge is taken to lose what its trades paid (`centre: "costs"`),
    /// or to say nothing (`"zero"`).
    costs: bool,
}

const BY: [(&str, usize); 2] = [("sum_pips", 2), ("sum_return", 1)];

impl Chance {
    /// Reads `chance`.
    ///
    /// With `returns_only` (the runs are of several pairs together, whose pips are not one
    /// unit) `by` is `sum_return`, also when left out.
    pub fn of(written: &Value, returns_only: bool) -> Result<Chance, QqlError> {
        let shape = || {
            QqlError::new(
                "QQL_INVALID_QUERY",
                "chance は {\"by\": \"sum_pips\" か \"sum_return\", \"draws\": 100〜2000, \"block\": 1〜60, \"centre\": \"costs\" か \"zero\"} です（どれも省ける。既定は sum_pips・1000・5・costs）",
            )
        };
        let object = written.as_object().ok_or_else(shape)?;
        if object
            .keys()
            .any(|key| !["by", "draws", "block", "centre"].contains(&key.as_str()))
        {
            return Err(shape());
        }
        let part = match object.get("by") {
            None if returns_only => 1,
            None => 2,
            Some(by) => BY
                .iter()
                .find(|(name, _)| by.as_str() == Some(name))
                .map(|(_, part)| *part)
                .ok_or_else(shape)?,
        };
        if returns_only && part != 1 {
            return Err(QqlError::new(
                "QQL_INVALID_QUERY",
                "assets を書いた fx_trial_vary の chance の by は sum_return です（1pips の大きさがペアで違うので、ペアをまとめた通りは割合で数えます。省いても sum_return）",
            ));
        }
        let draws = match object.get("draws") {
            None => 1_000,
            Some(draws) => draws
                .as_u64()
                .filter(|n| (100..=2_000).contains(n))
                .ok_or_else(shape)? as usize,
        };
        let block = match object.get("block") {
            None => 5,
            Some(block) => block
                .as_u64()
                .filter(|n| (1..=60).contains(n))
                .ok_or_else(shape)? as usize,
        };
        let costs = match object.get("centre").map(Value::as_str) {
            None | Some(Some("costs")) => true,
            Some(Some("zero")) => false,
            Some(_) => return Err(shape()),
        };
        Ok(Chance {
            part,
            draws,
            block,
            costs,
        })
    }

    fn by(&self) -> &'static str {
        BY.iter()
            .find(|(_, part)| *part == self.part)
            .map_or("", |(name, _)| name)
    }

    fn centre(&self) -> &'static str {
        if self.costs { "costs" } else { "zero" }
    }

    /// `chance` with what was left out filled in.
    pub fn canonical(&self) -> Value {
        json!({"by": self.by(), "draws": self.draws, "block": self.block,
            "centre": self.centre()})
    }
}

/// SplitMix64: the same draws for the same seed, without a dependency.
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// The value `share` of the way through `sorted`, between the two beside it in proportion.
fn quantile(sorted: &[f64], share: f64) -> f64 {
    let last = sorted.len() - 1;
    let at = share * last as f64;
    let below = at.floor() as usize;
    let above = (below + 1).min(last);
    sorted[below] + (sorted[above] - sorted[below]) * (at - below as f64)
}

/// The `chance` of an answer: `runs` each run's [`Summed`] over the period's trading days,
/// `seed` what the draws are made from (the same answer for the same query).
pub fn chance(chance: &Chance, seed: u64, runs: &[Summed]) -> Value {
    let days = runs.first().map_or(0, Vec::len);
    if days == 0 || runs.is_empty() {
        return json!({"by": chance.by(), "draws": chance.draws, "block": chance.block,
            "centre": chance.centre(), "days": days, "levels": [], "max": Value::Null});
    }
    // Each run's figure of each day, and of the period (the days added up in order).
    let each: Vec<Vec<f64>> = runs
        .iter()
        .map(|run| run.iter().map(|day| day[chance.part]).collect())
        .collect();
    let whole = |part: usize| -> Vec<f64> {
        runs.iter()
            .map(|run| run.iter().fold(0.0, |sum, day| sum + day[part]))
            .collect()
    };
    let said = whole(chance.part);
    // What each run's trades paid over the period, in the figure's unit (the return or
    // pips): with no edge a run loses that much.
    let paid = whole(5 + chance.part);
    let mut ordered = said.clone();
    ordered.sort_by(|a, b| b.total_cmp(a));
    let levels: Vec<(f64, f64)> = SHARES
        .iter()
        .map(|share| {
            let place = ((share * runs.len() as f64).ceil() as usize).clamp(1, runs.len());
            (*share, ordered[place - 1])
        })
        .collect();
    let mut generator = Draws(seed);
    let mut counts: Vec<Vec<f64>> = vec![Vec::with_capacity(chance.draws); levels.len()];
    let mut most: Vec<f64> = Vec::with_capacity(chance.draws);
    // How many times more than once each day is drawn (-1: not at all).
    let mut times = vec![0.0f64; days];
    for _ in 0..chance.draws {
        // Stretches of `block` days one after another, begun at any day and going on from
        // the last day to the first, until as many days are drawn as the period has (the
        // last stretch is cut short).
        times.fill(-1.0);
        let mut left = days;
        while left > 0 {
            let from = (generator.next() % days as u64) as usize;
            let long = chance.block.min(left);
            for step in 0..long {
                times[(from + step) % days] += 1.0;
            }
            left -= long;
        }
        let mut over = vec![0usize; levels.len()];
        let mut greatest = f64::NEG_INFINITY;
        for (run, paid) in each.iter().zip(&paid) {
            // The sum over the days drawn, less the run's own sum, about the centre.
            let moved: f64 = run
                .iter()
                .zip(&times)
                .map(|(said, times)| said * times)
                .sum();
            let drawn = if chance.costs { moved - paid } else { moved };
            greatest = greatest.max(drawn);
            for (count, (_, level)) in over.iter_mut().zip(&levels) {
                if drawn >= *level {
                    *count += 1;
                }
            }
        }
        for (all, count) in counts.iter_mut().zip(over) {
            all.push(count as f64);
        }
        most.push(greatest);
    }
    let rows: Vec<Value> = levels
        .iter()
        .zip(&mut counts)
        .map(|((share, level), counts)| {
            counts.sort_by(f64::total_cmp);
            json!([
                share,
                level,
                said.iter().filter(|own| **own >= *level).count(),
                quantile(counts, 0.5),
                quantile(counts, 0.95)
            ])
        })
        .collect();
    let at_least = most.iter().filter(|drawn| **drawn >= ordered[0]).count();
    let mut ordered_paid = paid.clone();
    ordered_paid.sort_by(f64::total_cmp);
    most.sort_by(f64::total_cmp);
    json!({
        "by": chance.by(),
        "draws": chance.draws,
        "block": chance.block,
        "centre": chance.centre(),
        "costs": {"median": quantile(&ordered_paid, 0.5), "min": ordered_paid[0],
            "max": ordered_paid[ordered_paid.len() - 1]},
        "days": days,
        "levels": {
            "columns": ["share", "level", "runs", "chance_median", "chance_p95"],
            "rows": rows,
        },
        "max": {
            "observed": ordered[0],
            "chance_median": quantile(&most, 0.5),
            "chance_p95": quantile(&most, 0.95),
            "share_at_least": at_least as f64 / chance.draws as f64,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx_trial_roll::summed;

    /// A run that closes one trade a day, of `pips(day)` pips.
    fn daily(days: &[i32], pips: impl Fn(i32) -> f64) -> Summed {
        summed(
            days,
            days.iter().map(|day| {
                let p = pips(*day);
                (*day, [1.0, p / 100.0, p, 1.0, p / 100.0, p, 0.003, 0.3])
            }),
        )
    }

    #[test]
    fn runs_that_gain_the_same_every_day_are_never_reached_by_chance() {
        let days: Vec<i32> = (0..40).collect();
        // The same gain every day: the days drawn add up to what the days were, and no run
        // says more by chance than nothing.
        let runs: Vec<Summed> = (1..=20).map(|n| daily(&days, |_| f64::from(n))).collect();
        let asked = Chance::of(&json!({"draws": 200}), false).unwrap();
        let said = chance(&asked, 7, &runs);
        assert_eq!(said["days"], 40);
        let rows = said["levels"]["rows"].as_array().unwrap();
        // The best 1%, 5% and 10% of 20 runs: 1, 1 and 2 runs, of 800 and 760 pips.
        assert_eq!(rows[0], json!([0.01, 800.0, 1, 0.0, 0.0]));
        assert_eq!(rows[2], json!([0.10, 760.0, 2, 0.0, 0.0]));
        assert_eq!(said["max"]["observed"], 800.0);
        // About what the trades paid (0.3 pips a day): every run loses 12 pips by chance.
        assert_eq!(said["centre"], "costs");
        let paid = &said["costs"];
        assert!(
            (paid["median"].as_f64().unwrap() - 12.0).abs() < 1e-9,
            "{paid}"
        );
        assert!((said["max"]["chance_p95"].as_f64().unwrap() + 12.0).abs() < 1e-9);
        assert_eq!(said["max"]["share_at_least"], 0.0);
        // About nothing: no run says more by chance than nothing.
        let zero = Chance::of(&json!({"draws": 200, "centre": "zero"}), false).unwrap();
        let most = &chance(&zero, 7, &runs)["max"];
        assert!(most["chance_p95"].as_f64().unwrap().abs() < 1e-9);
    }

    #[test]
    fn runs_of_uneven_days_are_reached_by_chance_and_the_draws_are_the_same_again() {
        let days: Vec<i32> = (0..40).collect();
        // Gains and losses that nearly cancel out: by chance alone some run says more than
        // the best of them did.
        let runs: Vec<Summed> = (0..30)
            .map(|n| daily(&days, |day| f64::from((day * 7 + n * 13) % 11 - 5) * 10.0))
            .collect();
        let asked = Chance::of(&json!({}), false).unwrap();
        let said = chance(&asked, 11, &runs);
        let most = &said["max"];
        assert!(most["chance_median"].as_f64().unwrap() > 0.0, "{said}");
        assert!(most["chance_p95"].as_f64() >= most["chance_median"].as_f64());
        assert!(most["share_at_least"].as_f64().unwrap() > 0.5, "{said}");
        let rows = said["levels"]["rows"].as_array().unwrap();
        // The best tenth of 30 runs is 3 of them at least.
        assert!(rows[2][2].as_u64().unwrap() >= 3);
        assert!(rows[2][1].as_f64() <= rows[0][1].as_f64());
        assert!(rows[2][4].as_f64() >= rows[2][3].as_f64());
        assert_eq!(said, chance(&asked, 11, &runs));
        assert_ne!(said, chance(&asked, 12, &runs));
        // Drawn a day at a time, the days are other days.
        let single = Chance::of(&json!({"block": 1}), false).unwrap();
        assert_ne!(said["max"], chance(&single, 11, &runs)["max"]);
        assert_eq!(said["block"], 5);
        assert_eq!(said["centre"], "costs");
    }

    #[test]
    fn chance_is_checked() {
        for wrong in [
            json!([]),
            json!({"by": "profit_factor"}),
            json!({"draws": 5}),
            json!({"draws": 5000}),
            json!({"days": 5}),
            json!({"block": 0}),
            json!({"block": 61}),
            json!({"centre": "mid"}),
        ] {
            assert_eq!(
                Chance::of(&wrong, false).unwrap_err().code,
                "QQL_INVALID_QUERY",
                "{wrong}"
            );
        }
        assert_eq!(
            Chance::of(&json!({}), false).unwrap().canonical(),
            json!({"by": "sum_pips", "draws": 1000, "block": 5, "centre": "costs"})
        );
    }
}
