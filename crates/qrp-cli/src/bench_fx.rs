//! The currency benchmark (`quantsdig bench`, and the `fx_sma` case of the `batch_bench`
//! example, which includes this file): a moving-average cross over synthetic 1-minute bars of
//! one currency pair, through the entry the screen's trial uses (`qrp_qql::fx_trial::run`).
//!
//! The bars are made with integers only ([`bars`]): a price is a count of 0.001 and becomes
//! an `f64` by one division, so every machine stores the same bytes and the result's
//! [`digest`] is the same everywhere. They are invented, a walk of a hashed step per
//! minute, and say nothing about a market. They are kept in a Data Plane of their own (the
//! directory [`sma`] is given), never in the one a home reads.

use std::path::Path;
use std::time::Instant;

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar};
use serde_json::{Value, json};

const PAIR: &str = "USD_JPY";
/// The Monday the bars begin on.
const FIRST: &str = "2016-01-04";
/// The name a result carries: what was measured. Another problem gets another name.
pub const NAME: &str = "fx-sma-1";
/// The same cross with the two means varied, every run of the grid at once on the threads
/// the host gives a job ([`many`]).
pub const NAME_MT: &str = "fx-sma-mt-1";
/// The lengths of the two means [`NAME_MT`] tries: every pair of them is a run.
const FAST: [usize; 8] = [5, 8, 10, 13, 16, 20, 25, 30];
const SLOW: [usize; 8] = [40, 50, 60, 80, 100, 120, 150, 200];
const SEED: u64 = 0x5144_4245_4E43_4831;
const DAY_MINUTES: i64 = 1440;
/// What the walk is pulled back into, in counts of 0.001.
const BAND: [i64; 2] = [110_000, 180_000];
/// The ASK over the BID, in counts of 0.001.
const SPREAD: i64 = 2;
/// The two means of the cross, in bars.
const MEANS: [usize; 2] = [20, 100];
/// The columns a cross must read once: the BID and the ASK of the close (the middle price
/// the means are of) and of the open (what an order fills at).
const COLUMNS_READ: u64 = 4;

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Whether the minute `minute` (since 1970-01-01 UTC) is in the week's pause: Friday 21:00
/// to Sunday 21:00.
fn paused(minute: i64) -> bool {
    // 1970-01-01 was a Thursday: 0 is a Monday.
    let weekday = (minute.div_euclid(DAY_MINUTES) + 3).rem_euclid(7);
    let hour = minute.rem_euclid(DAY_MINUTES) / 60;
    match weekday {
        4 => hour >= 21,
        5 => true,
        6 => hour < 21,
        _ => false,
    }
}

/// The bars of the minutes `from..to`, continuing a walk at `level` (a count of 0.001),
/// and the level they end at. A minute's step is the sum of four hashed numbers of 0..=28
/// less 56, one more toward [`BAND`] outside it; its high and low reach up to 8 past the
/// open and the close.
fn bars(from: i64, to: i64, mut level: i64) -> (Vec<FxBar>, i64) {
    let mut out = Vec::with_capacity(((to - from) * 5 / 7) as usize);
    for minute in (from..to).filter(|minute| !paused(*minute)) {
        let h = mix(SEED ^ minute as u64);
        let part = |shift: u32, of: u64| ((h >> shift) % of) as i64;
        let pull = i64::from(level < BAND[0]) - i64::from(level > BAND[1]);
        let step = part(0, 29) + part(8, 29) + part(16, 29) + part(24, 29) - 56 + pull;
        let (open, close) = (level, level + step);
        let high = open.max(close) + part(40, 9);
        let low = open.min(close) - part(48, 9);
        let side = |add: i64| [open, high, low, close].map(|count| (count + add) as f64 / 1000.0);
        out.push(FxBar {
            open_time: minute * FX_MINUTE_MICROS,
            bid: side(0),
            ask: side(SPREAD),
        });
        level = close;
    }
    (out, level)
}

fn first_minute() -> i64 {
    Date::parse(FIRST).map_or(0, |day| i64::from(day.0)) * DAY_MINUTES
}

/// Stores `days` of the bars in the Data Plane of `root`, a year per publication, and counts
/// them.
pub fn make(root: &Path, days: i64) -> Result<u64, String> {
    let plane = DataPlane::new(root);
    let mut level = 150_000;
    let (mut day, mut made) = (0, 0);
    while day < days {
        let from = first_minute() + day * DAY_MINUTES;
        let to = first_minute() + (day + 365).min(days) * DAY_MINUTES;
        let (year_bars, next) = bars(from, to, level);
        level = next;
        made += year_bars.len() as u64;
        let mut ingest = plane.ingest().map_err(|e| e.to_string())?;
        ingest
            .add_fx_bars(PAIR, &year_bars)
            .map_err(|e| e.to_string())?;
        ingest.publish().map_err(|e| e.to_string())?;
        day += 365;
    }
    Ok(made)
}

fn minute_text(minute: i64) -> String {
    let day = Date(minute.div_euclid(DAY_MINUTES) as i32);
    let of_day = minute.rem_euclid(DAY_MINUTES);
    format!("{day}T{:02}:{:02}", of_day / 60, of_day % 60)
}

/// FNV-1a of the result's numbers that do not depend on how many rows are shown.
fn digest(result: &Value) -> String {
    let text = json!([
        result["summary"],
        result["total_rows"],
        result["monthly"]["rows"],
        result["bars_evaluated"],
    ])
    .to_string();
    fnv(&text)
}

/// Runs the cross several times ([`RUNS`]) over `years` of the bars in the Data Plane of `root` (made
/// first when it has none) and reports the best run: its time, the bars a second, and the
/// time over the floor (the bytes of [`COLUMNS_READ`] columns at the memory's copy speed).
/// Each step is told as it ends, outside the timed part: what is measured does not change.
///
/// `name` is what is measured: [`NAME`], one trial, or [`NAME_MT`], the grid of
/// [`FAST`] × [`SLOW`] as a sweep runs it (as many times, the best counted).
pub fn sma(
    root: &Path,
    name: &str,
    years: usize,
    sizes: Sizes,
    told: &mut dyn FnMut(Step),
) -> Result<Value, String> {
    let mut report = run(root, name, years as i64 * 365, sizes, told)?;
    report["years"] = json!(years);
    Ok(report)
}

/// A step of the measurement that ended, for one who shows how far it is.
pub enum Step {
    /// The bars are in the Data Plane: so many were made now (none when they were there).
    Bars(u64),
    /// Run `n` of `of` ended after `ms`.
    Run { n: usize, of: usize, ms: f64 },
}

/// The fewest and the most runs of one measurement, and the time the runs are meant to
/// take together: a run of a few tens of milliseconds says little alone (the first runs
/// are slower than those after them, and one run is as long as what else the machine does
/// lets it be), so a fast machine runs more times and the best run is counted.
const RUNS: [usize; 2] = [3, 20];
const RUNS_MS: f64 = 2000.0;

/// The runs of a measurement whose first run took `first_ms`.
fn runs_after(first_ms: f64) -> usize {
    let [fewest, most] = RUNS;
    if first_ms > 0.0 && first_ms * (most as f64) > RUNS_MS {
        ((RUNS_MS / first_ms).ceil() as usize).clamp(fewest, most)
    } else {
        most
    }
}

/// Where the `ms` of a run went, in the order it goes: reading the bars, the expressions,
/// following the rules, and making the answer (what is left of `ms`). The trial counts the
/// first three itself with a clock read between them, so the run is not slowed.
fn steps_of(ms: f64, spent: &qrp_qql::fx_trial::Spent) -> Value {
    let part = |us: u64| us as f64 / 1e3;
    let (read, eval, trade) = (
        part(spent.bars_us),
        part(spent.columns_us),
        part(spent.rules_us),
    );
    json!([
        {"name": "read", "ms": read},
        {"name": "eval", "ms": eval},
        {"name": "trade", "ms": trade},
        {"name": "result", "ms": (ms - read - eval - trade).max(0.0)},
    ])
}

/// The sizes a run that only measures works with, in place of the engine's own
/// (`bench --chunk-bars N --together-mb M`): the bars of a chunk, and the bytes of columns
/// a sweep works out together. The results are the same whatever they are. And the runs of
/// the grid (`--points N`): so many at least, in place of the 64 of [`FAST`] × [`SLOW`]
/// ([`grid_of`]; another grid, so other rows).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Sizes {
    pub chunk_bars: Option<usize>,
    pub together_bytes: Option<usize>,
    pub points: Option<usize>,
    /// `--whole`: the sweep works out columns as long as the bars (the sweeps that cannot
    /// be worked out in chunks), and `--helpers N`: on N threads beside its own at most.
    pub whole: bool,
    pub helpers: Option<usize>,
    /// `--evaluator-only`: the rules are worked out by the evaluator alone, where a cross of
    /// two means is worked out from integers otherwise (`qrp_dsl::use_integer_cross`: the
    /// same results, which this measures the time of).
    pub evaluator_only: bool,
}

/// A grid of `points` runs at least for a run that only measures: the short means from 5
/// on (40 of them at most), the long ones from 50 on, 5 apart.
fn grid_of(points: usize) -> (Vec<usize>, Vec<usize>) {
    let fast = points.clamp(1, 40);
    let slow = points.div_ceil(fast).max(1);
    (
        (5..5 + fast).collect(),
        (0..slow).map(|k| 50 + 5 * k).collect(),
    )
}

/// `f`, with `sizes` on this thread.
fn sized<T>(sizes: Sizes, f: impl FnOnce() -> T) -> T {
    use qrp_qql::fx_trial::{with_helpers, with_whole_columns};
    use qrp_qql::{fx_search::with_chunk_bars, fx_trial::with_together_bytes};
    let f = || match sizes.helpers {
        Some(helpers) => with_helpers(helpers, f),
        None => f(),
    };
    let f = || {
        if sizes.whole {
            with_whole_columns(f)
        } else {
            f()
        }
    };
    match (sizes.chunk_bars, sizes.together_bytes) {
        (Some(bars), Some(bytes)) => with_chunk_bars(bars, || with_together_bytes(bytes, f)),
        (Some(bars), None) => with_chunk_bars(bars, f),
        (None, Some(bytes)) => with_together_bytes(bytes, f),
        (None, None) => f(),
    }
}

/// FNV-1a of `text`, as 16 hex digits.
fn fnv(text: &str) -> String {
    let hash = text.bytes().fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    });
    format!("{hash:016x}")
}

/// The grid of [`NAME_MT`] over the bars of `view`: every run's summary, several times ([`RUNS`]), as a
/// sweep of the screen works them out (the bars read once, the expressions of the runs on
/// the threads the host's rooms give a job (a sweep of columns as long as the bars, `--whole`:
/// four at most, `--helpers N` + 1 when that is asked, and fewer when the estimate of the
/// memory lets fewer work at once), the long windows as running sums). The rows come
/// in the runs' order whichever thread made them, so the digest does not depend on the
/// threads.
fn many(
    view: &qrp_data::View,
    query: &Value,
    sizes: Sizes,
    told: &mut dyn FnMut(Step),
) -> Result<Value, String> {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let failed = |error: qrp_qql::QqlError| format!("{}: {}", error.code, error.message);
    let mut query = query.clone();
    query["kind"] = json!("fx_trial_vary");
    query["let"] = json!({
        "fast": "rolling_mean(m.close, fast_bars)",
        "slow": "rolling_mean(m.close, slow_bars)",
    });
    let (fast, slow) = match sizes.points {
        Some(points) => grid_of(points),
        None => (FAST.to_vec(), SLOW.to_vec()),
    };
    query["vary"] = json!([
        {"name": "fast_bars", "values": fast},
        {"name": "slow_bars", "values": slow},
    ]);
    let began = Instant::now();
    let vary = qrp_qql::fx_trial_vary::compile(&query).map_err(failed)?;
    let made = vary.block(0, &vary.points).map_err(failed)?;
    let trials: Vec<&qrp_qql::fx_trial::FxTrial> = made.iter().map(|(_, trial)| trial).collect();
    let make_ms = began.elapsed().as_secs_f64() * 1e3;
    let scheduler = Scheduler::for_host();
    let mut runs = Vec::new();
    let mut rows = Vec::new();
    let mut threads = 0;
    let (mut n, mut of) = (0, RUNS[0]);
    while n < of {
        n += 1;
        rows.clear();
        let started = Instant::now();
        threads = scheduler
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| {
                sized(sizes, || {
                    qrp_dsl::with_running_sums(true, || {
                        qrp_qql::fx_trial::briefs(
                            view,
                            &trials,
                            trials.len(),
                            false,
                            None,
                            None,
                            &mut |one| rows.push(one),
                        )
                    })
                })
                .map(|()| qrp_qql::fx_trial::threads_last())
            })
            .map_err(|_| "the runs were cancelled".to_owned())?
            .map_err(failed)?;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        runs.push(ms);
        if n == 1 {
            of = runs_after(ms);
        }
        told(Step::Run { n, of, ms });
    }
    let best = runs.iter().copied().fold(f64::INFINITY, f64::min);
    let trades: u64 = rows
        .iter()
        .filter_map(|row| row["summary"]["all"]["trades"].as_u64())
        .sum();
    Ok(json!({
        "points": rows.len(),
        "trades": trades,
        "digest": fnv(&Value::Array(rows).to_string()),
        "runs_ms": runs,
        "best_ms": best,
        "worked_threads": threads,
        "steps": [{"name": "make", "ms": make_ms}, {"name": "runs", "ms": best}],
    }))
}

fn run(
    root: &Path,
    name: &str,
    days: i64,
    sizes: Sizes,
    told: &mut dyn FnMut(Step),
) -> Result<Value, String> {
    qrp_dsl::use_integer_cross(!sizes.evaluator_only);
    let plane = DataPlane::new(root);
    let generated = !plane
        .open_view()
        .is_ok_and(|view| view.fx_bar_m1_coverage().is_some());
    let started = Instant::now();
    let made = if generated { make(root, days)? } else { 0 };
    let generate_ms = started.elapsed().as_secs_f64() * 1e3;
    told(Step::Bars(made));
    let view = plane.open_view().map_err(|e| e.to_string())?;
    let [fast, slow] = MEANS;
    let query = json!({
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": minute_text(first_minute() + 9 * 60),
        "to": minute_text(first_minute() + days * DAY_MINUTES + 9 * 60),
        "let": {
            "fast": format!("rolling_mean(m.close, {fast})"),
            "slow": format!("rolling_mean(m.close, {slow})"),
        },
        "long": {"entry": "fast > slow & lag(fast, 1) <= lag(slow, 1)", "exit": "fast < slow"},
        "short": {"entry": "fast < slow & lag(fast, 1) >= lag(slow, 1)", "exit": "fast > slow"},
        "slippage_bps": 0,
    });
    let failed = |error: qrp_qql::QqlError| format!("{}: {}", error.code, error.message);
    if name == NAME_MT {
        // The bars of the period, which the runs' rows do not say.
        let bars = view
            .fx_bar_m1_coverage()
            .map_or(0, |(rows, _, _)| rows as u64);
        let mut report = many(&view, &query, sizes, told)?;
        let points = report["points"].as_u64().unwrap_or(0);
        let best = report["best_ms"].as_f64().unwrap_or(f64::NAN);
        let floor_ms =
            (bars * points * COLUMNS_READ * 8) as f64 / qrp_data::profile::copy_rate() * 1e3;
        for (key, value) in [
            ("bench", json!(NAME_MT)),
            ("generated", json!(generated)),
            ("generate_ms", json!(generate_ms)),
            ("bars", json!(bars)),
            (
                "bars_per_second",
                json!((bars * points) as f64 / (best / 1e3)),
            ),
            ("floor_ms", json!(floor_ms)),
            ("over_floor", json!(best / floor_ms)),
        ] {
            report[key] = value;
        }
        return Ok(report);
    }
    if name != NAME {
        return Err(format!("{name}: no such bench"));
    }
    let compiled = qrp_qql::fx_trial::compile(&query).map_err(failed)?;
    let mut runs = Vec::new();
    let mut result = Value::Null;
    let (mut best, mut steps) = (f64::INFINITY, Value::Null);
    let (mut n, mut of) = (0, RUNS[0]);
    while n < of {
        n += 1;
        let started = Instant::now();
        let (said, spent) = sized(sizes, || {
            qrp_qql::fx_trial::run_spent(&view, &compiled, None)
        })
        .map_err(failed)?;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        result = said;
        runs.push(ms);
        if ms < best {
            (best, steps) = (ms, steps_of(ms, &spent));
        }
        if n == 1 {
            of = runs_after(ms);
        }
        told(Step::Run { n, of, ms });
    }
    let bars = result["bars_evaluated"].as_u64().unwrap_or(0);
    let floor_ms = (bars * COLUMNS_READ * 8) as f64 / qrp_data::profile::copy_rate() * 1e3;
    Ok(json!({
        "bench": NAME,
        "generated": generated,
        "generate_ms": generate_ms,
        "bars": bars,
        "bars_in_period": result["bars_in_period"],
        "trades": result["total_rows"],
        "digest": digest(&result),
        "runs_ms": runs,
        "best_ms": best,
        "steps": steps,
        "bars_per_second": bars as f64 / (best / 1e3),
        "floor_ms": floor_ms,
        "over_floor": best / floor_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bars and the cross are the same on every machine: the digest of 30 days is fixed.
    /// A change of this value is a change of the trial's results or of the bars.
    #[test]
    fn thirty_days_of_the_bars_give_the_same_cross_everywhere() {
        let root = tempfile::tempdir().unwrap();
        // Each step is told as it ends: the bars (how many were made), then every run.
        let mut steps = Vec::new();
        let mut told = |step: Step| {
            steps.push(match step {
                Step::Bars(made) => (0, usize::from(made > 0)),
                Step::Run { n, of, ms } => {
                    assert!(ms > 0.0 && (RUNS[0]..=RUNS[1]).contains(&of));
                    (n, of)
                }
            });
        };
        let report = run(root.path(), NAME, 30, Sizes::default(), &mut told).unwrap();
        assert_eq!(report["generated"], true);
        assert_eq!(report["bars"], report["bars_in_period"]);
        let again = run(root.path(), NAME, 30, Sizes::default(), &mut told).unwrap();
        assert_eq!(again["generated"], false);
        // The bars (made the first time only), then the runs the first run's time gave.
        let mut at = 0;
        for (report, made) in [(&report, 1), (&again, 0)] {
            let of = report["runs_ms"].as_array().unwrap().len();
            assert_eq!(steps[at], (0, made));
            let runs: Vec<_> = (1..=of).map(|n| (n, of)).collect();
            assert_eq!(steps[at + 1..at + 1 + of], runs[..]);
            at += 1 + of;
        }
        assert_eq!(at, steps.len());
        // The runs follow the first run's time: some 2 seconds of them, 3 at least.
        assert_eq!(
            [0.0, 60.0, 100.0, 101.0, 250.0, 700.0, 9000.0].map(runs_after),
            [20, 20, 20, 20, 8, 3, 3]
        );
        assert_eq!(again["digest"], report["digest"]);
        // Where the best run's time went: four steps in the order they go, which make it up.
        let parts = report["steps"].as_array().unwrap();
        let names: Vec<_> = parts
            .iter()
            .map(|step| step["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["read", "eval", "trade", "result"]);
        let sum: f64 = parts.iter().map(|step| step["ms"].as_f64().unwrap()).sum();
        let best = report["best_ms"].as_f64().unwrap();
        assert!(sum >= best - 1e-6, "{sum} of {best}");
        assert!(parts.iter().all(|step| step["ms"].as_f64().unwrap() >= 0.0));
        assert_eq!(
            (
                report["bars"].as_u64(),
                report["trades"].as_u64(),
                report["digest"].as_str()
            ),
            (Some(31_680), Some(427), Some("ebc680e6beac6727")),
        );
    }

    /// The grid: 64 runs whose rows are those of a sweep, the same whatever threads made
    /// them. A change of this value is a change of a sweep's results or of the bars.
    #[test]
    fn thirty_days_of_the_bars_give_the_same_grid_everywhere() {
        let root = tempfile::tempdir().unwrap();
        let mut runs = 0;
        let report = run(root.path(), NAME_MT, 30, Sizes::default(), &mut |step| {
            runs += usize::from(matches!(step, Step::Run { .. }));
        })
        .unwrap();
        assert_eq!(report["runs_ms"].as_array().map(Vec::len), Some(runs));
        assert!((RUNS[0]..=RUNS[1]).contains(&runs));
        let names: Vec<_> = report["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["make", "runs"]);
        assert_eq!(
            (
                report["bench"].as_str(),
                report["bars"].as_u64(),
                report["points"].as_u64(),
                report["trades"].as_u64(),
                report["digest"].as_str()
            ),
            (
                Some(NAME_MT),
                Some(31_680),
                Some(64),
                Some(37_094),
                Some("5e1f2d58ea04a143")
            ),
        );
        // The rooms give the threads of the sweep worked out in chunks, and the sweep of
        // columns as long as the bars says the same on the threads it is let work on.
        let rooms = qrp_data::schedule::parallel_limit().min(64);
        assert_eq!(report["worked_threads"].as_u64(), Some(rooms as u64));
        let whole = Sizes {
            whole: true,
            helpers: Some(rooms + 2),
            ..Sizes::default()
        };
        let other = run(root.path(), NAME_MT, 30, whole, &mut |_| ()).unwrap();
        assert_eq!(other["digest"], report["digest"]);
        // (The estimate of the memory lets fewer work on a host of very many rooms.)
        let worked = other["worked_threads"].as_u64().unwrap();
        assert!(worked >= rooms.min(4) as u64 && worked <= rooms as u64);
        assert!(run(root.path(), "fx-sma-2", 30, Sizes::default(), &mut |_| ()).is_err());
    }

    #[test]
    fn the_bars_pause_from_friday_evening_to_sunday_evening_and_stay_ordered() {
        let from = first_minute();
        let (week, level) = bars(from, from + 7 * DAY_MINUTES, 150_000);
        // Monday 00:00 to Friday 21:00, and Sunday 21:00 to midnight.
        assert_eq!(week.len(), (4 * 24 + 21 + 3) * 60);
        assert!(week.iter().all(|bar| {
            let [open, high, low, close] = bar.bid;
            high >= open.max(close) && low <= open.min(close) && bar.ask[3] > close
        }));
        assert_eq!(
            week.last().map(|bar| bar.bid[3]),
            Some(level as f64 / 1000.0)
        );
    }
}
