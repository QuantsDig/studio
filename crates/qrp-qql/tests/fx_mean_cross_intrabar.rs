//! A rule judged in the bar being made (`intrabar`, docs/spec/qql.md 2.11e) is worked out at
//! every minute over a window of the frame's bars with no state carried
//! (`qrp_dsl::evaluate_frames_window`), so it can take the integer road for a cross of two
//! means of a price (`qrp_dsl::use_integer_cross`). The calls and the rows it gives are
//! those of the evaluator bit for bit: at every minute of the bar being made, at ties (two
//! means that are the same number), where minutes are missing, and where a price is off the
//! 1e-7 grid (the evaluator answers, the count says so).

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_dsl::{cross_stats, reset_cross_stats, use_integer_cross};
use qrp_qql::fx_trial::{Call, calls, calls_resumed, compile, resume_point, run};
use serde_json::{Value, json};
use std::sync::Mutex;
use tempfile::TempDir;

/// The switch and the counters of the integer road are of the process: one test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const MINUTES: i64 = 1440 + 360;

fn first_minute() -> i64 {
    (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS
}

/// A scene: the BID close of minute `m` (the open of a minute is the close before), the
/// ASK above it by `spread`, the minutes left out and the way a price is written.
struct Scene {
    name: &'static str,
    level: fn(i64) -> f64,
    spread: f64,
    missing: fn(i64) -> bool,
}

fn rounded(x: f64) -> f64 {
    format!("{x:.5}").parse().unwrap()
}

fn bars_of(scene: &Scene) -> Vec<FxBar> {
    (0..MINUTES)
        .filter(|m| !(scene.missing)(*m))
        .map(|m| {
            let (open, close) = ((scene.level)(m), (scene.level)(m + 1));
            let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
            let up = |b: f64| rounded(b + scene.spread);
            FxBar {
                open_time: first_minute() + m * FX_MINUTE_MICROS,
                bid: [open, high, low, close],
                ask: [up(open), up(high), up(low), up(close)],
            }
        })
        .collect()
}

fn world(scene: &Scene, minutes: i64) -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let bars: Vec<FxBar> = bars_of(scene)
        .into_iter()
        .filter(|b| (b.open_time - first_minute()) / FX_MINUTE_MICROS < minutes)
        .collect();
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

fn swing(m: i64) -> f64 {
    150.0 + ((m as f64 / 97.0).sin() * 500.0).round() / 1000.0
}

/// Steps that stay: the two means are the same number in long stretches (ties).
fn steps(m: i64) -> f64 {
    150.0 + ((m / 45) % 4) as f64 * 0.001
}

/// The same four prices over and over: the two means meet again and again.
fn periodic(m: i64) -> f64 {
    150.0 + [0.0, 0.001, 0.002, 0.001][(m % 4) as usize]
}

fn flat(_: i64) -> f64 {
    150.123
}

/// A price off the 1e-7 grid now and then (the evaluator's road, by its reason).
fn off_grid(m: i64) -> f64 {
    swing(m) + if m % 211 == 0 { 1.0e-9 } else { 0.0 }
}

fn nothing_missing(_: i64) -> bool {
    false
}

/// Stretches of minutes with no bar (a bar of the frame made of fewer minutes, a bar with
/// none at all).
fn holes(m: i64) -> bool {
    (300..340).contains(&m) || (900..906).contains(&m) || m % 173 == 5 || (1500..1530).contains(&m)
}

const SCENES: [Scene; 7] = [
    Scene {
        name: "swing",
        level: swing,
        spread: 0.004,
        missing: nothing_missing,
    },
    Scene {
        name: "steps",
        level: steps,
        spread: 0.004,
        missing: nothing_missing,
    },
    Scene {
        name: "periodic",
        level: periodic,
        spread: 0.004,
        missing: nothing_missing,
    },
    Scene {
        name: "flat",
        level: flat,
        spread: 0.004,
        missing: nothing_missing,
    },
    Scene {
        name: "holes",
        level: swing,
        spread: 0.004,
        missing: holes,
    },
    Scene {
        name: "steps_with_holes",
        level: steps,
        spread: 0.002,
        missing: holes,
    },
    Scene {
        name: "off_grid",
        level: off_grid,
        spread: 0.004,
        missing: nothing_missing,
    },
];

/// A cross of a short mean over a long one, in and out, with the bars of the bar being made.
fn rules(short: u32, long: u32, exits: bool) -> Value {
    let (a, b) = (
        format!("rolling_mean(m.close, {short})"),
        format!("rolling_mean(m.close, {long})"),
    );
    let (la, lb) = (
        format!("lag(rolling_mean(m.close, {short}), 1)"),
        format!("lag(rolling_mean(m.close, {long}), 1)"),
    );
    let mut long_side = json!({
        "entry": format!("{a} > {b} & {la} <= {lb}"),
        "max_bars": 6,
    });
    let mut short_side = json!({
        "entry": format!("{a} < {b} & {la} >= {lb}"),
        "max_bars": 6,
    });
    if exits {
        long_side["exit"] = json!(format!("{a} < {b}"));
        short_side["exit"] = json!(format!("{a} > {b}"));
    }
    json!({"long": long_side, "short": short_side})
}

fn query(rules: &Value) -> Value {
    json!({
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
        "intrabar": true, "slippage_bps": 0,
        "long": rules["long"], "short": rules["short"],
    })
}

/// What `answers` gives: the calls over the whole world, the rows, the calls minute by
/// minute, and how many windows of the minutes took the integer road.
type Answers = (Vec<Call>, Value, Vec<Call>, u64);

/// The calls over the whole world and the rows, and the calls minute by minute as the
/// minutes come (the record each call goes on from), with the integer road `on` or not.
fn answers(scene: &Scene, rules: &Value, on: bool, one_by_one: bool) -> Answers {
    use_integer_cross(on);
    let trial = compile(&query(rules)).unwrap();
    let (_all, whole) = world(scene, MINUTES);
    let called = calls(&whole, &trial).unwrap().calls;
    let rows = run(&whole, &trial).unwrap();
    // The minutes after the first day come one by one on a world that stops before them.
    let (_part, part) = world(scene, 1440);
    let tail_of = |minutes: i64| -> Vec<FxBar> {
        bars_of(scene)
            .into_iter()
            .filter(|b| {
                let at = (b.open_time - first_minute()) / FX_MINUTE_MICROS;
                (1437..minutes).contains(&at)
            })
            .collect()
    };
    let mut record: Vec<Call> = Vec::new();
    let before = cross_stats().taken;
    // A stretch with a hole in it (minutes 1500 to 1529 have no bar in the scenes with holes).
    let last = if one_by_one { 1560 } else { 1439 };
    for minutes in 1440..=last {
        let found = calls_resumed(&part, &trial, &tail_of(minutes), resume_point(&record))
            .unwrap()
            .calls;
        for call in found {
            let same = |r: &&mut Call| {
                (r.entry, r.side, r.decided) == (call.entry, call.side, call.decided)
            };
            match record.iter_mut().find(same) {
                Some(seen) if seen.filled.is_none() => *seen = call.clone(),
                Some(_) => {}
                None => record.push(call),
            }
        }
        record.sort_by_key(|c| (c.decided, c.entry));
    }
    (called, rows, record, cross_stats().taken - before)
}

#[test]
fn the_calls_and_rows_of_a_bar_in_the_making_are_the_evaluators_in_every_scene() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for scene in &SCENES {
        for (short, long, exits) in [(3, 8, true), (2, 5, false), (4, 4, true)] {
            let rules = rules(short, long, exits);
            let label = format!("{} ({short},{long},{exits})", scene.name);
            // The calls minute by minute are worked out for the first pair only (the cost).
            let one_by_one = (short, long) == (3, 8);
            let (called_off, rows_off, record_off, _) = answers(scene, &rules, false, one_by_one);
            reset_cross_stats();
            let (called_on, rows_on, record_on, in_the_making) =
                answers(scene, &rules, true, one_by_one);
            let stats = cross_stats();
            use_integer_cross(true);
            assert_eq!(called_on, called_off, "calls over the whole: {label}");
            assert_eq!(rows_on, rows_off, "rows: {label}");
            assert_eq!(record_on, record_off, "calls minute by minute: {label}");
            // The scenes are not empty: there is something to be equal about (a 4,4 pair is
            // the same mean twice: no entry at all, which is the answer too).
            if short != long && scene.name != "flat" {
                assert!(!called_on.is_empty(), "no call: {label}");
            }
            if scene.name == "off_grid" {
                assert!(stats.off_grid > 0, "{label}: {stats:?}");
            } else {
                // The road is taken for the windows of the bar being made (`taken` counts
                // the calls that took it); the holes leave fewer bars, not off the grid.
                assert!(stats.taken > 0, "{label}: {stats:?}");
                if one_by_one {
                    // The minutes of the bar being made took it too, not only the whole run.
                    assert!(in_the_making > 0, "{label}: {stats:?}");
                }
            }
        }
    }
}
