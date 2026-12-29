//! The calls of the FX signals are written down as they are told and never rewritten: a record
//! made by one build is gone on from by another. This test makes the calls of rules over means
//! on a price grid where two means are often the same number, and
//!
//! - always: gone on from the calls written by this build, the record is the calls of one run
//!   over every bar (`calls_resumed`, as the Service does);
//! - with `FXS_DUMP=<file>`: writes the calls of every run (whole, and as far as the part of the
//!   history that was there earlier) to the file, to be made by another build's sources;
//! - with `FXS_COMPARE=<file>` (a file another build wrote): reports how many runs and calls
//!   differ between that build and this one, and what this build's `calls_resumed` makes of the
//!   record the other build wrote.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::fx_trial::{Call, calls, calls_resumed, compile, resume_point};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// USD/JPY for `minutes` from 2024-02-28 21:00 UTC: a walk of steps of 0.001 about 150, with
/// many flat and repeated values, so that means of different windows are often one number.
fn world(seed: u64, minutes: i64) -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    // The walk is the same for any length (the part is the first of the whole).
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut tick = 0i64;
    let mut level = Vec::new();
    for _ in 0..=2880 {
        level.push(150.0 + tick as f64 / 1000.0);
        tick += [-1, 0, 0, 0, 1][(r.next() % 5) as usize];
        tick = tick.clamp(-6, 6);
    }
    let mut ingest = plane.ingest().unwrap();
    let bars: Vec<FxBar> = (0..minutes)
        .map(|m| {
            let (open, close) = (level[m as usize], level[m as usize + 1]);
            let (high, low) = (open.max(close), open.min(close));
            FxBar {
                open_time: first + m * FX_MINUTE_MICROS,
                bid: [open, high, low, close],
                ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
            }
        })
        .collect();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

fn queries() -> Vec<Value> {
    let query = |long: (String, String), short: (String, String)| {
        json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m5",
            "from": "2024-02-29T06:00", "to": "2024-03-02T06:00", "slippage_bps": 0,
            "long": {"entry": long.0, "exit": long.1},
            "short": {"entry": short.0, "exit": short.1},
        })
    };
    let mean = |n: u32| format!("rolling_mean(m.close, {n})");
    let mut out = Vec::new();
    for (a, b) in [(5, 20), (3, 12), (10, 30), (4, 8)] {
        let (fast, slow) = (mean(a), mean(b));
        out.push(query(
            (format!("{fast} > {slow}"), format!("{fast} < {slow}")),
            (format!("{fast} < {slow}"), format!("{fast} > {slow}")),
        ));
        out.push(query(
            (format!("{fast} >= {slow}"), format!("{fast} <= {slow}")),
            (format!("{fast} <= {slow}"), format!("{fast} >= {slow}")),
        ));
    }
    for n in [3, 5, 7] {
        let m = mean(n);
        out.push(query(
            (format!("m.close >= {m}"), format!("m.close < {m}")),
            (format!("m.close < {m}"), format!("m.close >= {m}")),
        ));
    }
    out
}

/// A call as the record keeps it.
fn row(c: &Call) -> Value {
    json!([
        c.entry, c.side, c.decided, c.filled, c.price, c.reason, c.qty
    ])
}

fn rows(calls: &[Call]) -> Vec<Value> {
    calls.iter().filter(|c| c.qty.is_none()).map(row).collect()
}

/// The calls of a record, read back from `rows`.
fn read(rows: &Value) -> Vec<Call> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|r| {
            Call::recorded(
                r[0].as_bool().unwrap(),
                r[1].as_str().unwrap(),
                r[2].as_i64().unwrap(),
                r[3].as_i64(),
                r[4].as_f64(),
                r[5].as_str(),
            )
            .unwrap()
        })
        .collect()
}

/// Whether `record` is one position at a time: an entry only when flat, an exit only of the side
/// held (an exit and the entry of the other way may share a bar).
fn one_position_at_a_time(record: &[Call]) -> bool {
    let mut held: Option<&str> = None;
    for call in record.iter().filter(|c| c.qty.is_none()) {
        match (call.entry, held) {
            (true, None) => held = Some(call.side),
            (false, Some(side)) if side == call.side => held = None,
            _ => return false,
        }
    }
    true
}

/// What the Service's record becomes when the bars after its last call are judged: a call not
/// there is added, one that waited gets its fill.
fn merged(written: &[Call], resumed: &[Call]) -> Vec<Call> {
    let mut record = written.to_vec();
    for call in resumed.iter().filter(|c| c.qty.is_none()) {
        let same =
            |r: &&mut Call| (r.entry, r.side, r.decided) == (call.entry, call.side, call.decided);
        match record.iter_mut().find(same) {
            Some(seen) if seen.filled.is_none() => *seen = call.clone(),
            Some(_) => {}
            None => record.push(call.clone()),
        }
    }
    record.sort_by_key(|c| (c.decided, c.entry));
    record
}

#[test]
fn a_record_is_gone_on_from_by_the_calls_of_one_run_and_across_builds() {
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, worlds) = (env("FXS_SEED", 1), env("FXS_N", 12));
    let queries = queries();
    let other: Option<Vec<Value>> = std::env::var("FXS_COMPARE").ok().map(|path| {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    });
    let mut dump = Vec::new();
    let (mut runs, mut with_calls, mut calls_total, mut ties_seen) = (0, 0, 0, 0);
    let (mut self_differ, mut runs_differ, mut calls_differ) = (0, 0, 0);
    let (mut goes_on, mut goes_on_to_other, mut goes_on_to_own) = (0, 0, 0);
    let mut broken = 0;
    let mut k = 0;
    for w in 0..worlds {
        let (_a, whole) = world(seed * 1000 + w, 2880);
        let (_b, part) = world(seed * 1000 + w, 900);
        for query in &queries {
            let trial = compile(query).unwrap();
            let whole_calls = calls(&whole, &trial).unwrap();
            let expected: Vec<Call> = whole_calls
                .calls
                .iter()
                .filter(|c| c.qty.is_none())
                .cloned()
                .collect();
            let written: Vec<Call> = calls(&part, &trial)
                .unwrap()
                .calls
                .into_iter()
                .filter(|c| c.qty.is_none())
                .collect();
            runs += 1;
            with_calls += usize::from(!expected.is_empty());
            calls_total += expected.len();
            // This build's record, gone on from by this build.
            let resumed = calls_resumed(&whole, &trial, &[], resume_point(&written)).unwrap();
            if merged(&written, &resumed.calls) != expected {
                self_differ += 1;
            }
            dump.push(json!({"world": w, "query": query,
                "whole": rows(&expected), "part": rows(&written)}));
            if let Some(other) = &other {
                let theirs = &other[k];
                assert_eq!(theirs["world"], json!(w));
                assert_eq!(&theirs["query"], query, "the same runs in the same order");
                let their_whole = &theirs["whole"];
                if *their_whole != json!(rows(&expected)) {
                    runs_differ += 1;
                    let (a, b) = (their_whole.as_array().unwrap(), rows(&expected));
                    calls_differ += a
                        .iter()
                        .filter(|r| !b.contains(r))
                        .count()
                        .max(b.iter().filter(|r| !a.contains(r)).count());
                    ties_seen += 1;
                }
                // The other build's record, gone on from by this build's judgement.
                let their_written = read(&theirs["part"]);
                let resumed =
                    calls_resumed(&whole, &trial, &[], resume_point(&their_written)).unwrap();
                let record = merged(&their_written, &resumed.calls);
                goes_on += 1;
                broken += usize::from(!one_position_at_a_time(&record));
                goes_on_to_other += usize::from(json!(rows(&record)) == *their_whole);
                goes_on_to_own += usize::from(record == expected);
            }
            k += 1;
        }
    }
    println!(
        "FXS|seed={seed} worlds={worlds} runs={runs} with_calls={with_calls} calls={calls_total} \
         own_record_differs={self_differ}"
    );
    if other.is_some() {
        println!(
            "FXS|compare: runs_whose_calls_differ={runs_differ} (calls up to {calls_differ}) \
             record_of_the_other_gone_on={goes_on} equal_to_the_others_whole={goes_on_to_other} \
             equal_to_this_builds_whole={goes_on_to_own} ties_seen={ties_seen} broken_records={broken}"
        );
    }
    if let Ok(path) = std::env::var("FXS_DUMP") {
        let text: Vec<String> = dump.iter().map(Value::to_string).collect();
        std::fs::write(path, text.join("\n") + "\n").unwrap();
    }
    assert_eq!(
        broken, 0,
        "{broken} records gone on from are not one position at a time"
    );
    assert!(
        with_calls * 2 >= runs,
        "only {with_calls} of {runs} runs make calls: the test checks too little"
    );
    assert_eq!(
        self_differ, 0,
        "{self_differ} of {runs} records parted from the run over every bar"
    );
}
