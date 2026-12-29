//! The engine's side of the cross-check of values (docs/spec/cross-check.md §9): made-up
//! bars with the shapes rounding goes wrong on, the expressions of
//! `docs/spec/cross-check/values/cases.json`, and the engine's value of every expression for
//! every instrument and day, as `engine.ndjson` beside them. The files in the repository
//! must be what this test makes (`QRP_CROSS_CHECK_WRITE=1` writes them anew): a change of a
//! value shows as a change of the file. A checker written apart from the engine reads the
//! same bars and cases and writes `checker.ndjson`; the two are compared here by the rule of
//! §9.3.

mod common;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use common::{World, run_with};
use qrp_dsl::Targets;
use serde_json::{Value, json};

/// The instruments, `JP_1301`..`JP_1308`.
const CODES: [&str; 8] = [
    "13010", "13020", "13030", "13040", "13050", "13060", "13070", "13080",
];
/// The sessions of the calendar, and the first one of the period (the sessions before it are
/// the history the windows read).
const SESSIONS: usize = 80;
const FIRST: usize = 30;
/// A value differs when it is further than this from the other, relative to the larger of
/// 1 and the two (§9.3), unless the case states its own tolerance (`tolerance`, with the
/// `reason` for it).
const TOLERANCE: f64 = 1e-9;
/// How far the engine's value of a cell may be from `engine.ndjson` on another machine. The
/// platform's `ln`, `exp` and the like may round the last bit another way (macOS and glibc
/// differ on a few of the cases' `log`); anything wider is a changed result. Which cells are
/// known, and the reasons, must still be the same.
const MACHINE: f64 = 1e-13;

fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/cross-check/values")
}

/// splitmix64, as `random(seed)` and tests/pit.rs: no dependency, the same on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A whole number of `-span..=span`.
    fn step(&mut self, span: i64) -> i64 {
        (self.next() % (2 * span as u64 + 1)) as i64 - span
    }
}

/// Tenths of a yen as a price: the decimal the files show, so that a checker reading the
/// text as a fraction reads the same number.
fn yen(tenths: i64) -> f64 {
    format!("{}.{}", tenths / 10, tenths % 10).parse().unwrap()
}

/// The bars: every instrument a shape of its own.
fn world() -> World {
    let mut w = World::new("2024-01-04", "2024-04-30");
    w.sessions.truncate(SESSIONS);
    let last = *w.sessions.last().unwrap();
    w.calendar.retain(|(d, _)| *d <= last);
    let s = w.sessions.clone();
    let mut rng = Rng(20_261_208);
    // A walk with its own open, high, low and close.
    let mut walk = |w: &mut World, code: &str, days: std::ops::Range<usize>, skip: &[usize]| {
        let mut close = 12_345;
        for t in days {
            let open = close + rng.step(40);
            close = (open + rng.step(90)).max(1_000);
            let high = open.max(close) + rng.step(30).abs();
            let low = open.min(close) - rng.step(30).abs();
            let volume = (1 + rng.next() % 90) as f64 * 100.0;
            if !skip.contains(&t) {
                w.ohlc(
                    code,
                    s[t],
                    [yen(open), yen(high), yen(low), yen(close)],
                    volume,
                );
            }
        }
    };
    // 1: moves every day.
    walk(&mut w, CODES[0], 0..SESSIONS, &[]);
    // 2: one value on every day, not a binary fraction; so is its volume.
    for &d in &s {
        w.bar(CODES[1], d, Some(100.1), Some(1000.0), Some(1.0));
    }
    // 3: flat, one day away, flat again, then a step up that stays.
    for (t, &d) in s.iter().enumerate() {
        let close = match t {
            36 => 250.4,
            60.. => 251.7,
            _ => 250.3,
        };
        let volume = if t % 7 == 3 {
            0.0
        } else {
            300.0 + (t % 5) as f64 * 100.0
        };
        w.bar(CODES[2], d, Some(close), Some(volume), Some(1.0));
    }
    // 4: days without a row (a halt of three days, and single days).
    walk(&mut w, CODES[3], 0..SESSIONS, &[20, 21, 22, 41, 50, 51, 66]);
    // 5: listed late. 6: gone early.
    walk(&mut w, CODES[4], 25..SESSIONS, &[]);
    walk(&mut w, CODES[5], 0..61, &[]);
    // 7: a 1:2 split on session 40 (the factor of the day the price halves), and repeated
    // closes before and after it.
    for (t, &d) in s.iter().enumerate() {
        let base = 4_000 + [0, 0, 12, 12, 12, -6, 20, 20][t % 8] * 10 + (t as i64 / 16) * 30;
        let (close, factor) = match t {
            ..40 => (yen(base), 1.0),
            40 => (yen(base / 2), 0.5),
            _ => (yen(base / 2), 1.0),
        };
        let volume = (2_000 + (t % 9) * 300) as f64 * if t < 40 { 1.0 } else { 2.0 };
        w.bar(CODES[6], d, Some(close), Some(volume), Some(factor));
    }
    // 8: a large price with small steps, and long runs of one value. About 100,000 yen
    // with steps of 0.1: a step a million times smaller than the level leaves ten of
    // binary64's sixteen digits, enough for the rule's 1e-9 where the arithmetic is sound.
    // (At a hundred times the level, `ema(12) - ema(26)` itself is short of it.)
    for (t, &d) in s.iter().enumerate() {
        let close = 987_654 + [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, -3, 7][t % 14];
        w.bar(CODES[7], d, Some(yen(close)), Some(100.0), Some(1.0));
    }
    for code in CODES {
        w.classify(code, Some("0050"));
    }
    w
}

/// The cases: `[{name, source}]`.
fn cases() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(directory().join("cases.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    // A name is the key of a line (`case instrument_id`, split at the space) and of a
    // tolerance: it must be one word and appear once.
    let mut seen = std::collections::BTreeSet::new();
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        assert!(
            !name.is_empty() && !name.contains(char::is_whitespace),
            "case name {name:?}: empty or with white space"
        );
        assert!(seen.insert(name), "case name {name:?} appears twice");
    }
    cases
        .iter()
        .map(|case| {
            (
                case["name"].as_str().unwrap().to_owned(),
                case["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The file in the repository is `made`, or is written when `QRP_CROSS_CHECK_WRITE` is set.
#[track_caller]
fn same_as_the_file(name: &str, made: &str) {
    let path = directory().join(name);
    if std::env::var_os("QRP_CROSS_CHECK_WRITE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, made).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept == made,
        "{name} is not what the engine makes now: run this test with QRP_CROSS_CHECK_WRITE=1 \
         and read the difference (a changed value is a changed result)"
    );
}

/// The engine's answers: one line per case and instrument, the cells of the period's
/// sessions in order, a number or the reason's code.
fn engine() -> String {
    let w = world();
    let (from, to) = (w.sessions[FIRST], w.sessions[SESSIONS - 1]);
    let (root, view) = w.open();
    let made = root.path().join("fixture");
    qrp_data::export::export_cross_check(&view, None, to, &made).unwrap();
    for name in [
        "daily_market.ndjson",
        "daily_adjustment.ndjson",
        "calendar.ndjson",
        "classification.ndjson",
    ] {
        let text = std::fs::read_to_string(made.join(name)).unwrap();
        same_as_the_file(&format!("fixture/{name}"), &text);
    }
    let ids: Vec<String> = CODES
        .iter()
        .map(|code| format!("JP_{}", &code[..4]))
        .collect();
    let mut lines = String::new();
    for (name, source) in cases() {
        let program = common::compile(&source);
        let mut outs = run_with(&view, &program, from, to, Targets::Instruments(ids.clone()))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        outs.sort_by(|a, b| a.target.cmp(&b.target));
        assert_eq!(outs.len(), ids.len(), "{name}");
        for out in outs {
            assert_eq!(out.values.len(), SESSIONS - FIRST, "{name}");
            let cells: Vec<Value> = out
                .values
                .iter()
                .zip(&out.reasons)
                .map(|(value, reason)| match (value, reason) {
                    (Some(value), None) => json!(value),
                    (_, Some(reason)) => json!(reason),
                    (None, None) => unreachable!("an unknown cell has its reason"),
                })
                .collect();
            let line = json!({"case": name, "instrument_id": out.target, "cells": cells});
            writeln!(lines, "{line}").unwrap();
        }
    }
    lines
}

/// The tolerance of each case that states one (`tolerance` in `cases.json`). A case that
/// widens it must say why (`reason`) and may not go beyond 1e-6.
fn tolerances() -> std::collections::BTreeMap<String, f64> {
    let text = std::fs::read_to_string(directory().join("cases.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    let mut found = std::collections::BTreeMap::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let Some(tolerance) = case.get("tolerance") else {
            assert!(
                case.get("reason").is_none(),
                "{name}: a reason without a tolerance"
            );
            continue;
        };
        let tolerance = tolerance.as_f64().unwrap();
        assert!(
            (TOLERANCE..=1e-6).contains(&tolerance),
            "{name}: tolerance {tolerance}"
        );
        assert!(
            case["reason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty()),
            "{name}: a wider tolerance needs its reason"
        );
        found.insert(name.to_owned(), tolerance);
    }
    found
}

/// The file in the repository is `made` but for values within [`MACHINE`] (the last bits a
/// platform's `ln` rounds another way), or is written when `QRP_CROSS_CHECK_WRITE` is set.
#[track_caller]
fn close_to_the_file(name: &str, made: &str) {
    let path = directory().join(name);
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    if std::env::var_os("QRP_CROSS_CHECK_WRITE").is_some() || kept == made {
        return same_as_the_file(name, made);
    }
    let found = compare(&kept, made, |_| MACHINE);
    assert!(
        found.cells > 0
            && found.lines.is_empty()
            && found.known.is_empty()
            && found.values.is_empty()
            && found.reasons == 0,
        "{name} is not what the engine makes now: run this test with QRP_CROSS_CHECK_WRITE=1 \
         and read the difference (a changed value is a changed result): {found:#?}"
    );
}

/// What two answers differ in (§9.3).
#[derive(Debug, Default, PartialEq)]
struct Differences {
    /// Lines only one side has (`case instrument_id`).
    lines: Vec<String>,
    /// Cells known on one side only: `case instrument_id session-index a b`.
    known: Vec<String>,
    /// Cells known on both whose values are further apart than the tolerance of the case.
    values: Vec<String>,
    /// Cells unknown on both for different reasons.
    reasons: usize,
    /// Cells compared.
    cells: usize,
}

fn differences(a: &str, b: &str) -> Differences {
    let tolerances = tolerances();
    compare(a, b, |case| {
        tolerances.get(case).copied().unwrap_or(TOLERANCE)
    })
}

/// [`differences`] with the tolerance of each case from `tolerance`.
fn compare(a: &str, b: &str, tolerance: impl Fn(&str) -> f64) -> Differences {
    let read = |text: &str| -> std::collections::BTreeMap<String, Vec<Value>> {
        text.lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                let key = format!(
                    "{} {}",
                    row["case"].as_str().unwrap(),
                    row["instrument_id"].as_str().unwrap()
                );
                (key, row["cells"].as_array().unwrap().clone())
            })
            .collect()
    };
    let (a, b) = (read(a), read(b));
    let mut found = Differences::default();
    for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
        let (Some(x), Some(y)) = (a.get(key), b.get(key)) else {
            found.lines.push(key.clone());
            continue;
        };
        if x.len() != y.len() {
            found.lines.push(key.clone());
            continue;
        }
        let tolerance = tolerance(key.split(' ').next().unwrap());
        for (t, (x, y)) in x.iter().zip(y).enumerate() {
            found.cells += 1;
            match (x.as_f64(), y.as_f64()) {
                (Some(p), Some(q)) => {
                    if (p - q).abs() > tolerance * p.abs().max(q.abs()).max(1.0) {
                        found.values.push(format!("{key} {t} {p} {q}"));
                    }
                }
                (None, None) => found.reasons += usize::from(x != y),
                _ => found.known.push(format!("{key} {t} {x} {y}")),
            }
        }
    }
    found
}

#[test]
fn the_files_are_what_the_engine_makes_and_the_checker_agrees() {
    let engine = engine();
    close_to_the_file("engine.ndjson", &engine);
    // The comparison finds nothing between an answer and itself, and finds a moved value, a
    // cell made unknown and a missing line.
    let same = differences(&engine, &engine);
    assert!(same.cells > 10_000, "{}", same.cells);
    assert_eq!(
        (
            same.lines.len(),
            same.known.len(),
            same.values.len(),
            same.reasons
        ),
        (0, 0, 0, 0)
    );
    let mut rows: Vec<Value> = engine
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let cells = rows[0]["cells"].as_array_mut().unwrap();
    let at = cells.iter().position(|cell| cell.is_f64()).unwrap();
    cells[at] = json!(cells[at].as_f64().unwrap() * (1.0 + 1e-8));
    let other = cells.iter().rposition(|cell| cell.is_f64()).unwrap();
    assert_ne!(at, other);
    cells[other] = json!("MISSING_ROW");
    rows.pop();
    let altered: String = rows.iter().map(|row| format!("{row}\n")).collect();
    let found = differences(&altered, &engine);
    assert_eq!(
        (found.lines.len(), found.known.len(), found.values.len()),
        (1, 1, 1),
        "{found:?}"
    );
    // The checker's answers: every line and cell of the engine's, the same cells known, the
    // values within the tolerance, and the same reason where both are unknown.
    let checker = std::fs::read_to_string(directory().join("checker.ndjson")).unwrap();
    let found = differences(&checker, &engine);
    assert_eq!(found.cells, same.cells);
    assert!(
        found.lines.is_empty()
            && found.known.is_empty()
            && found.values.is_empty()
            && found.reasons == 0,
        "{found:#?}"
    );
}
