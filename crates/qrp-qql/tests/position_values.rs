//! What the Exit reads of a held position is the same number on every path (the engine's, the
//! direct path of `instruments`): bit for bit, in every world the data can be (splits and
//! consolidations, one or several, with slippage).
//!
//! A comparison of two numbers that are the same number is decided by the last bit
//! (`close >= (high + entry) - entry` when the close is the high), so a value that is one bit
//! off on one path sells on one path and holds on the other. Comparing trades finds that
//! once in thousands of expressions; comparing the values handed to the expression finds it
//! in every world that makes them differ.

use qrp_data::{DataPlane, Date, View};
use qrp_qql::QqlError;
use qrp_qql::instruments::{compile, run};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::probe::{self, Seen};
use qrp_strategy::script::{lift, lower};
use qrp_strategy::{Definition, Threshold};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tempfile::TempDir;

/// The probe is the process's: the tests of this file run one at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// A tiny deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// A change of the share count: the code, the session index it happens on, and the `AdjFactor`
/// of that day (0.5 a 2-for-1 split, 3 a 1-for-3 consolidation, 2/3 a 3-for-2).
type Change = (&'static str, usize, f64);

/// Weekdays 2024-01-01..=2024-08-30, a price path per instrument that does not depend on
/// the others, with the `changes` (the prices from then on are the factor times what they
/// were) and, with `jumps`, every fourth session a jump to twice the last close.
fn world(changes: &[Change], jumps: Option<bool>) -> (TempDir, View) {
    world_with_holes(changes, jumps, &[])
}

/// A bar that is not there: the code, the session index, and whether the whole row is missing
/// (the instrument is halted that day) or only its open is (a row with a close and no open).
type Hole = (&'static str, usize, bool);

fn world_with_holes(changes: &[Change], jumps: Option<bool>, holes: &[Hole]) -> (TempDir, View) {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for (k, code) in CODES.iter().enumerate() {
        let mut last_close = 0.0;
        for (t, date) in sessions.iter().enumerate() {
            let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
            let mut close = 100.0 * (k + 1) as f64 + x;
            let normal_close = close;
            let mut open = close * (1.0 + 0.003 * ((t + k) % 5) as f64 - 0.006);
            let mut factor = 1.0;
            for (change_code, at, to) in changes {
                if change_code == code && t >= *at {
                    (close, open) = (close * to, open * to);
                    if t == *at {
                        factor *= to;
                    }
                }
            }
            let (mut high, mut low) = (open.max(close), open.min(close));
            if let Some(flat) = jumps
                && t % 4 == 1
            {
                let up = last_close * 2.0;
                (open, close) = (up, up);
                (high, low) = if flat {
                    (up, up)
                } else {
                    (up * 1.01, up * 0.99)
                };
            }
            last_close = normal_close;
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": if k % 2 == 0 { "0111" } else { "0113" },
                "ProdCat": "011",
            }));
            let hole = holes.iter().find(|h| h.0 == *code && h.1 == t);
            if hole.is_some_and(|h| h.2) {
                continue;
            }
            bars.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": if hole.is_some() { Value::Null } else { json!(open) },
                "H": high, "L": low, "C": close,
                "Vo": 1000.0, "AdjFactor": factor,
            }));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view)
}

/// An Exit that reads every value of the position and sells when the position is old (the
/// condition on the values never holds, so the position stays until then: every day of its
/// life is decided from the values).
///
/// `rich`: also a snapshot, a track, the stage and an exit1 (which sells half of the lots when
/// the close is 1% over the entry), all read by the Exit.
fn definition(hold: usize, entry_scale: f64, rich: bool, universe: Option<f64>) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: {
            let base: &str = if rich {
                "$w:3\nimport primary jquants.equity.daily as s\nsnapshot stop = s.close * 0.95\ntrack ceiling = max(s.close)"
            } else {
                "$w:3\nimport primary jquants.equity.daily as s"
            };
            match universe {
                Some(lo) => format!("{base}\nuniverse(s.close >= {lo})"),
                None => base.to_owned(),
            }
        },
        filter: None,
        entry: format!(
            "linear_score(rolling_mean(s.close, $w) - s.close, -{entry_scale}, {entry_scale})"
        ),
        exit: format!(
            "position.bars_held >= {hold} | (position.entry_price + position.first_entry_price \
             + position.high_since_entry + position.low_since_entry \
             + position.close_high_since_entry) < 0 | position.lots < 0{}",
            if rich {
                " | (position.snap.stop + position.track.ceiling) < 0 | (position.stage == 1 & position.entry_price < 0)"
            } else {
                ""
            }
        ),
        exit1: rich.then(|| "s.close >= position.entry_price * 1.01".to_owned()),
        entry_threshold: Threshold::Value(0.6),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn query(extra: Value, slippage_bps: f64) -> Value {
    let mut q = json!({
        "kind": "instruments",
        "strategy": {"id": "s", "version": 1},
        "parameters": {"w": 3},
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
        "commission_rate": 0.001,
        "slippage_bps": slippage_bps,
        "top": 100,
    });
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

/// What the Exit read on `path`: the alone (direct) path, or the engine's (`settings`).
fn read(view_root: &TempDir, d: &Definition, q: &Value) -> Vec<Seen> {
    let script = lift(d);
    let lowered = lower(&script).unwrap();
    let resolved = |_: &Value| -> Result<Resolved, QqlError> {
        Ok(Resolved {
            source: json!({"script": script.clone()}),
            definition: lowered.definition(),
        })
    };
    let instruments = compile(q, &resolved).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut view = DataPlane::new(view_root.path()).open_view().unwrap();
    probe::start();
    let outcome = run(&mut view, &instruments, &scratch.path().join("run"));
    let mut seen = probe::finish();
    outcome.unwrap();
    // The lots a position holds are a difference of the paths the spec gives (qql.md 2.8: the
    // direct path holds a fixed count, the engine the lots its budget buys).
    for s in &mut seen {
        (s.lots, s.entered_lots) = (0, 0);
        no_unknown_track_tail(s);
    }
    seen
}

/// What the Exit read when `exit_return` follows a position bought on every instrument on
/// every decision day (a superset of the positions any Strategy holds): the same exit text, the
/// same costs.
fn read_exit_return(view_root: &TempDir, d: &Definition, slippage_bps: f64) -> Vec<Seen> {
    let query = json!({
        "kind": "search",
        "period": {"from": "2024-01-05", "to": "2024-08-29"},
        "where": "s.volume >= 0",
        "exits": {"x": {
            "declarations": d.declarations.replace("$w:3\n", ""),
            "exit_held": d.exit,
            "exit1": d.exit1,
            "horizon": 60,
            "commission_rate": 0.001,
            "slippage_bps": slippage_bps,
        }},
        "measure": {"r": "exit_return(x)"},
        "agg": {"n": "count()"},
    });
    let search =
        qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap_or_else(|e| panic!("{e}"));
    let mut view = DataPlane::new(view_root.path()).open_view().unwrap();
    probe::start();
    let outcome = qrp_qql::run(&mut view, None, &search);
    let mut seen = probe::finish();
    outcome.unwrap_or_else(|e| panic!("{e}"));
    for s in &mut seen {
        (s.lots, s.entered_lots) = (0, 0);
        no_unknown_track_tail(s);
    }
    seen
}

/// On the day a position is bought a track has no value yet: the direct path hands the Exit
/// that cell as unknown (code 1), the engine hands it no cell, which the Exit reads as unknown
/// too (`field_cell`: `MissingValue`). The Exit decides the same; only the label of why it is
/// unknown differs, so the trailing unknown cells are not compared.
fn no_unknown_track_tail(s: &mut Seen) {
    while s
        .snapshot
        .last()
        .is_some_and(|(bits, code)| *code == 1 && f64::from_bits(*bits).is_nan())
    {
        s.snapshot.pop();
    }
}

fn name(k: usize) -> &'static str {
    [
        "bars_held",
        "entry_price",
        "first_entry_price",
        "high_since_entry",
        "low_since_entry",
        "close_high_since_entry",
    ][k]
}

/// A line for each position of `a` that no position of `b` is, with the position of `b` that
/// has the most values the same and the values that differ.
fn only_in(a: &BTreeSet<Seen>, b: &BTreeSet<Seen>, what: &str) -> Vec<String> {
    a.difference(b)
        .take(3)
        .map(|s| {
            let same = |t: &Seen| {
                (0..5).filter(|k| t.prices[*k] == s.prices[*k]).count()
                    + usize::from(t.bars_held == s.bars_held)
                    + usize::from(t.snapshot == s.snapshot)
            };
            let near = b.iter().max_by_key(|t| same(t));
            let diff: Vec<String> = near.map_or_else(Vec::new, |t| {
                let mut out: Vec<String> = (0..5)
                    .filter(|k| t.prices[*k] != s.prices[*k])
                    .map(|k| {
                        format!(
                            "{} {:?} / {:?}",
                            name(k + 1),
                            f64::from_bits(s.prices[k]),
                            f64::from_bits(t.prices[k])
                        )
                    })
                    .collect();
                if t.bars_held != s.bars_held {
                    out.push(format!("bars_held {} / {}", s.bars_held, t.bars_held));
                }
                if t.lots != s.lots || t.entered_lots != s.entered_lots || t.stage != s.stage {
                    out.push(format!(
                        "lots {} {} {} / {} {} {}",
                        s.lots, s.entered_lots, s.stage, t.lots, t.entered_lots, t.stage
                    ));
                }
                if t.snapshot != s.snapshot {
                    let show = |v: &[(u64, u8)]| -> Vec<String> {
                        v.iter()
                            .map(|(b, u)| format!("{:?}/{u}", f64::from_bits(*b)))
                            .collect()
                    };
                    out.push(format!(
                        "snapshot {:?} / {:?}",
                        show(&s.snapshot),
                        show(&t.snapshot)
                    ));
                }
                out
            });
            format!("only {what}: bars {} {}", s.bars_held, diff.join("; "))
        })
        .collect()
}

#[test]
fn the_exit_reads_the_same_bits_of_a_held_position_on_the_direct_path_and_the_engine() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let seed = std::env::var("POSV_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let count = std::env::var("POSV_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24);
    let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ seed);
    let (mut failures, mut compared) = (Vec::new(), 0);
    for n in 0..count {
        // 0 to 3 changes, on different instruments or the same, any factor.
        let factors = [0.5, 2.0, 3.0, 1.0 / 3.0, 2.0 / 3.0, 0.25, 1.5];
        let changes: Vec<Change> = (0..r.below(4))
            .map(|_| {
                (
                    CODES[r.below(CODES.len())],
                    30 + r.below(120),
                    factors[r.below(factors.len())],
                )
            })
            .collect();
        // The rich Exit has a first stage, which sells half of the lots held: the direct path
        // holds two lots, the engine the lots its budget buys (qql.md 2.8), so after a
        // consolidation (a factor over 1) one holds one lot and does not sell its first stage
        // while the other still does. Those worlds have splits only.
        let changes: Vec<Change> = if n % 2 == 1 {
            changes.into_iter().filter(|c| c.2 < 1.0).collect()
        } else {
            changes
        };
        let jumps = [None, None, Some(true), Some(false)][r.below(4)];
        let slippage = [0.0, 1.0, 2.0, 5.0, 10.0, 20.0][r.below(6)];
        // The days of a change have no price row on some runs (the row of no prices carries the
        // factor, as the production data does), and a change often follows another a day or
        // two later, over days without a row (consecutive ratios that leave fractions: 2/3,
        // 1/3, 3/2 ...).
        let mut changes = changes;
        let mut holes: Vec<Hole> = Vec::new();
        for k in 0..changes.len() {
            if r.below(2) == 0 {
                let (code, at, _) = changes[k];
                let len = 1 + r.below(4);
                // Two changes between two price rows (旧Issue 1732): the engine converts at each
                // factor row, and so do the fast paths.
                let next = factors[r.below(factors.len())];
                if r.below(2) == 0 {
                    changes.push((code, at + 1, next));
                }
                if std::env::var("POSV_NO_HOLES").is_err() {
                    holes.extend((at..at + len).map(|t| (code, t, false)));
                }
            }
        }
        if n % 2 == 1 {
            changes.retain(|c| c.2 < 1.0);
        }
        let (root, _view) = world_with_holes(&changes, jumps, &holes);
        let d = definition(
            2 + r.below(40),
            [2.0, 4.0, 6.0][r.below(3)],
            n % 2 == 1,
            (n % 3 == 0).then(|| [195.0, 305.0, 405.0, 505.0][r.below(4)]),
        );
        let alone: BTreeSet<Seen> = read(&root, &d, &query(json!({}), slippage))
            .into_iter()
            .collect();
        let engine_seen: BTreeSet<Seen> = read(&root, &d, &query(engine.clone(), slippage))
            .into_iter()
            .collect();
        assert!(!alone.is_empty(), "no position was decided: {changes:?}");
        compared += 1;
        // `exit_return` follows a position of every instrument on every day: the engine's
        // positions are among them, read as the engine reads them.
        // (Not in a world with a universe either: an exit of `exit_return` cannot declare one, so
        // it follows a position outside it as the Exit's values are known there.)
        let followed: BTreeSet<Seen> = if d.declarations.find("universe").is_none() {
            read_exit_return(&root, &d, slippage).into_iter().collect()
        } else {
            engine_seen.clone()
        };
        if !engine_seen.is_subset(&followed) {
            let mut why = only_in(&engine_seen, &followed, "engine, not exit_return");
            why.truncate(3);
            failures.push(format!(
                "#{n} exit_return slippage {slippage} jumps {jumps:?} changes {changes:?} exit {}\n  {}",
                &d.exit[..30],
                why.join("\n  ")
            ));
        }
        if std::env::var("POSV_SHAPES").is_ok() && n % 2 == 1 {
            let shape = |set: &BTreeSet<Seen>| {
                let mut m = std::collections::BTreeMap::new();
                for s in set {
                    let key = format!(
                        "bars {} stage {} cells {:?}",
                        s.bars_held.min(3),
                        s.stage,
                        s.snapshot
                            .iter()
                            .map(|(b, u)| if f64::from_bits(*b).is_nan() {
                                format!("nan/{u}")
                            } else {
                                "v".to_owned()
                            })
                            .collect::<Vec<_>>()
                    );
                    *m.entry(key).or_insert(0usize) += 1;
                }
                m
            };
            println!(
                "SHAPE #{n} direct {:?}\nSHAPE #{n} engine {:?}",
                shape(&alone),
                shape(&engine_seen)
            );
        }
        if std::env::var("POSV_DUMP").is_ok() && n == 0 {
            println!("alone {} engine {}", alone.len(), engine_seen.len());
            for s in alone.iter().take(4) {
                println!("A {s:?}");
            }
            for s in engine_seen.iter().take(4) {
                println!("E {s:?}");
            }
        }
        // The costs: the trades and the returns they make (commission 0.1% and the slippage
        // in the fill price) are the same on both paths where the shares stay whole through
        // the changes (splits of 2 or 4: a fraction of a share paid in cash, ~0.1%, is the
        // engine's alone, 旧番号 1699).
        if changes.iter().all(|c| c.2 == 0.5 || c.2 == 0.25) {
            let direct = cases(&root, &d, &query(json!({}), slippage));
            let with_engine = cases(&root, &d, &query(engine.clone(), slippage));
            for (a, e) in direct.iter().zip(&with_engine) {
                if a.1 != e.1 || (a.2 - e.2).abs() > 1e-9 * e.2.abs().max(1e-12) {
                    failures.push(format!(
                        "#{n} returns slippage {slippage} jumps {jumps:?} changes {changes:?}: {} direct {a:?} engine {e:?}",
                        a.0
                    ));
                }
            }
        }
        if alone != engine_seen {
            let mut why = only_in(&alone, &engine_seen, "direct");
            why.extend(only_in(&engine_seen, &alone, "engine"));
            failures.push(format!(
                "#{n} slippage {slippage} jumps {jumps:?} changes {changes:?}\n  {}",
                why.join("\n  ")
            ));
        }
    }
    println!(
        "POSV|seed={seed} n={count} compared={compared} failures={}",
        failures.len()
    );
    for f in failures.iter().take(6) {
        println!("{f}");
    }
    assert!(
        failures.is_empty(),
        "{} of {count} worlds differ",
        failures.len()
    );
}

/// The instruments of a run, by id: the trades and E.
fn cases(view_root: &TempDir, d: &Definition, q: &Value) -> Vec<(String, u64, f64)> {
    let script = lift(d);
    let lowered = lower(&script).unwrap();
    let resolved = |_: &Value| -> Result<Resolved, QqlError> {
        Ok(Resolved {
            source: json!({"script": script.clone()}),
            definition: lowered.definition(),
        })
    };
    let instruments = compile(q, &resolved).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut view = DataPlane::new(view_root.path()).open_view().unwrap();
    let answer = run(&mut view, &instruments, &scratch.path().join("run")).unwrap();
    let mut out: Vec<(String, u64, f64)> = answer["worst"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            (
                c["instrument_id"].as_str().unwrap().to_owned(),
                c["trades"].as_u64().unwrap(),
                c["e"].as_f64().unwrap(),
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// A sale a one-price day at the lower limit kept from filling is decided again at that day's
/// close; when the Exit cannot be computed then, the order stays and fills at the next open,
/// on both paths (quantity-engine.md §4.2a: an unknown Exit decides nothing for an order).
#[test]
fn a_sale_kept_from_filling_by_a_one_price_day_stays_when_the_exit_is_unknown_on_both_paths() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    // Sells the day after a jump up (the price doubles); on the day after that (the price
    // falls back to half: past the lower limit, and a one-price day on some of them) the
    // expression has no value.
    let plain = "s.close > 1.5 * lag(s.close, 1)";
    let unknown_after = "(s.close > 1.5 * lag(s.close, 1)) \
        | ((s.close / if(s.close < 0.75 * lag(s.close, 1), 0 * s.close, s.close)) > 1e9)";
    let mut differs_from_plain = 0;
    for (n, jumps) in [Some(false), Some(true)].into_iter().enumerate() {
        let (root, _view) = world(&[], jumps);
        for entry_scale in [2.0, 4.0, 6.0] {
            let mut with_unknown = definition(40, entry_scale, false, None);
            with_unknown.exit = unknown_after.into();
            let mut without = definition(40, entry_scale, false, None);
            without.exit = plain.into();
            let alone = cases(&root, &with_unknown, &query(json!({}), 5.0));
            let engine_cases = cases(&root, &with_unknown, &query(engine.clone(), 5.0));
            assert_eq!(alone.len(), engine_cases.len());
            for (a, e) in alone.iter().zip(&engine_cases) {
                assert_eq!(a.0, e.0);
                assert_eq!(
                    a.1, e.1,
                    "world {n} scale {entry_scale}: the trades of {} differ: direct {a:?} engine {e:?}",
                    a.0
                );
                assert!(
                    (a.2 - e.2).abs() <= 1e-9 * e.2.abs(),
                    "world {n} scale {entry_scale}: E of {} differs: direct {a:?} engine {e:?}",
                    a.0
                );
            }
            // The unknown day does something: the engine's trades are not those of the same
            // Exit without it (which has no unknown day).
            let plain_cases = cases(&root, &without, &query(engine.clone(), 5.0));
            differs_from_plain += usize::from(
                plain_cases
                    .iter()
                    .zip(&engine_cases)
                    .any(|(p, e)| p.1 != e.1 || (p.2 - e.2).abs() > 1e-9 * e.2.abs()),
            );
        }
    }
    assert!(
        differs_from_plain > 0,
        "no world had an unknown Exit that mattered"
    );
}

/// Bars that are not there: an instrument halted for a day (no row), or a row whose open is
/// null, which the Data Plane keeps as a row of no prices at all (`jquants.rs`
/// `all_null_and_partial_null_ohlc_become_source_null`): a row with a close and no open does
/// not exist, so both kinds are the same day to the paths. On the days a sale or a buy is waiting for the open, a position is held, or a
/// decision is made. What a decision does with the pending order there is the same on both
/// paths: a pending sale stays while the Exit is unknown, is replaced by the decision when it
/// is true or false (the engine cancels it on false), and a buy with no open lapses.
#[test]
fn bars_that_are_not_there_give_the_same_trades_on_both_paths() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let seed: u64 = std::env::var("POSV_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let count: usize = std::env::var("POSV_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(16);
    let mut r = Rng(0xA076_1D64_78BD_642F ^ seed);
    let (mut worlds_with_trades, mut failures) = (0, Vec::new());
    for n in 0..count {
        // Runs of 1 to 12 sessions (a sale or a buy waits through a run).
        let mut holes: Vec<Hole> = Vec::new();
        let mut changes: Vec<Change> = Vec::new();
        for _ in 0..1 + r.below(4) {
            let code = CODES[r.below(CODES.len())];
            let (from, len) = (20 + r.below(130), 1 + r.below(12));
            // A split on the first day of a run: its factor is on the row of no prices (the
            // form the production data has, a factor row of a day with no price row), or on
            // a day after the run. Splits of 2 and 4 keep the shares whole.
            let on_the_row = r.below(3) == 0;
            let after_the_run = r.below(4) == 0;
            let whole_row = !on_the_row && r.below(2) == 0;
            if on_the_row {
                changes.push((code, from, [0.5, 0.25][r.below(2)]));
            }
            if after_the_run {
                changes.push((code, from + len, [0.5, 0.25][r.below(2)]));
            }
            holes.extend((from..from + len).map(|t| (code, t, whole_row)));
        }
        // A run to the end of the period: a holding with no price row on the last day.
        if r.below(2) == 0 {
            let code = CODES[r.below(CODES.len())];
            let from = 150 + r.below(15);
            holes.extend((from..from + 40).map(|t| (code, t, true)));
        }
        let (root, _view) = world_with_holes(&changes, None, &holes);
        // An Exit that turns true and false from day to day (the close above the last day's by
        // 1% / 0.5%), and one that has no value on some days (a ratio with a zero in it).
        for exit in [
            "s.close > 1.01 * lag(s.close, 1)",
            "s.close > 1.005 * lag(s.close, 1) | position.bars_held >= 30",
            "(s.close > 1.005 * lag(s.close, 1)) | ((s.close / (s.close - lag(s.close, 1))) > 1e9)",
        ] {
            let mut d = definition(40, [2.0, 4.0][r.below(2)], false, None);
            d.exit = exit.into();
            let alone = cases(&root, &d, &query(json!({}), 2.0));
            let with_engine = cases(&root, &d, &query(engine.clone(), 2.0));
            worlds_with_trades += usize::from(alone.iter().any(|c| c.1 > 0));
            for (a, e) in alone.iter().zip(&with_engine) {
                if a.1 != e.1 || (a.2 - e.2).abs() > 1e-9 * e.2.abs().max(1e-12) {
                    failures.push(format!(
                        "#{n} exit `{exit}` changes {changes:?} holes {holes:?}: {} direct {a:?} engine {e:?}",
                        a.0
                    ));
                }
            }
        }
    }
    println!(
        "HOLES|seed={seed} n={count} with_trades={worlds_with_trades} failures={}",
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} cases differ", failures.len());
}

/// The sessions of `world`.
fn sessions() -> Vec<Date> {
    let mut sessions = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        if (d.0 + 3).rem_euclid(7) < 5 {
            sessions.push(d);
        }
        d = d.next();
    }
    sessions
}

/// Two splits or consolidations between two price rows (旧Issue 1732). The engine converts the
/// shares at each factor row, one at a time (the whole shares of the first, then of the second:
/// 200 shares through 1:3 and 3:1 are 66 and then 198), and so do the direct path and
/// `exit_return`, which read the factor rows too. The relation has one row per instrument and
/// session (data.md: `instrument_id`, `session_date`, `adjustment_factor`), so two changes on
/// one day cannot be a world; the forms are on consecutive days, where the first day, the
/// second or both have no price row (the row of no prices that carries the factor).
#[test]
fn two_changes_between_price_rows_are_converted_one_at_a_time_on_every_path() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let engine = json!({"settings": {
        "target_gross_budget_jpy": 1_000_000_000_000_000u64,
        "minimum_purchasable_lots": 1,
    }});
    let third = 1.0 / 3.0;
    // (the changes, the days without a price row)
    let forms: Vec<(&str, Vec<Change>, Vec<usize>)> = vec![
        (
            "split then consolidation",
            vec![("13010", 60, 0.5), ("13010", 61, 2.0)],
            vec![60],
        ),
        (
            "consolidation then split",
            vec![("13010", 60, 3.0), ("13010", 61, third)],
            vec![60],
        ),
        (
            "fractions left (2/3 then 3/2)",
            vec![("13020", 60, 2.0 / 3.0), ("13020", 61, 1.5)],
            vec![60, 61],
        ),
        (
            "two splits, the second day without a price row",
            vec![("13010", 60, 0.5), ("13010", 61, 0.25)],
            vec![61],
        ),
        (
            "three days of changes, two without a row",
            vec![("13030", 60, 0.5), ("13030", 61, 3.0), ("13030", 62, third)],
            vec![60, 61],
        ),
        // The forms the random worlds found with the factors read from the price rows (the
        // extremes differ in the last bit): two consolidations, and a run of three days.
        (
            "two consolidations (3, 3/2)",
            vec![("13050", 58, 3.0), ("13050", 59, 1.5)],
            vec![58],
        ),
        (
            "3/2 then 2/3 after a consolidation",
            vec![
                ("13040", 55, 3.0),
                ("13040", 78, 1.5),
                ("13040", 79, 2.0 / 3.0),
            ],
            vec![78],
        ),
        (
            "three days: 1/3, 1/2, 1/3",
            vec![
                ("13050", 34, third),
                ("13050", 35, 0.5),
                ("13050", 36, third),
            ],
            vec![34, 35],
        ),
    ];
    let mut compared = 0;
    for (label, changes, holes) in forms {
        let code = changes[0].0;
        let holes: Vec<Hole> = holes.iter().map(|&t| (code, t, false)).collect();
        let (root, _view) = world_with_holes(&changes, None, &holes);
        // The days without a price row are the shape the production data has: the Data Plane
        // has no `daily_market` row there and does have the `daily_adjustment` row with the
        // factor (the row of no prices that J-Quants gives, whose factor is stored).
        {
            let view = DataPlane::new(root.path()).open_view().unwrap();
            let id = format!("JP_{}", &code[..4]);
            let all = sessions();
            for &(_, at, factor) in &changes {
                let at_day = all[at];
                let priced = |chunks: Vec<Vec<qrp_data::Chunk<'_>>>| -> Vec<(i32, f64)> {
                    chunks
                        .iter()
                        .flatten()
                        .flat_map(|chunk| {
                            let columns = qrp_data::FactorColumns::new(chunk);
                            (0..columns.session_dates.len())
                                .filter_map(|r| {
                                    columns
                                        .adjustment_factor
                                        .get(r)
                                        .map(|f| (columns.session_dates[r], f))
                                })
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                let factors = priced(view.daily_adjustment(&[&id], at_day, at_day).to_vecs());
                assert_eq!(factors, vec![(at_day.0, factor)], "{label}: factor row");
                let has_price_row = view
                    .daily_market(&[&id], at_day, at_day)
                    .to_vecs()
                    .iter()
                    .flatten()
                    .map(|chunk| qrp_data::BarColumns::new(chunk).session_dates.len())
                    .sum::<usize>()
                    > 0;
                assert_eq!(
                    has_price_row,
                    !holes.iter().any(|h| h.1 == at),
                    "{label}: price row on session {at}"
                );
            }
        }
        // A first stage sells half of the lots held, which differ after a consolidation (the
        // direct path holds two lots, the engine its budget's: qql.md 2.8), so the rich Exit
        // is for the splits only.
        let splits_only = changes.iter().all(|c| c.2 < 1.0);
        for hold in [3, 12, 33, 45] {
            for slippage in [0.0, 5.0] {
                for rich in [false, true] {
                    if rich && !splits_only {
                        continue;
                    }
                    let d = definition(hold, 4.0, rich, None);
                    let alone: BTreeSet<Seen> = read(&root, &d, &query(json!({}), slippage))
                        .into_iter()
                        .collect();
                    let with_engine: BTreeSet<Seen> =
                        read(&root, &d, &query(engine.clone(), slippage))
                            .into_iter()
                            .collect();
                    assert!(!alone.is_empty(), "{label}: no position was decided");
                    let followed: BTreeSet<Seen> =
                        read_exit_return(&root, &d, slippage).into_iter().collect();
                    let context = format!("{label}, hold {hold}, slippage {slippage}, rich {rich}");
                    let mut why = only_in(&alone, &with_engine, "direct");
                    why.extend(only_in(&with_engine, &alone, "engine"));
                    assert!(why.is_empty(), "{context}: {}", why.join("\n"));
                    let why = only_in(&with_engine, &followed, "engine, not exit_return");
                    assert!(why.is_empty(), "{context}: {}", why.join("\n"));
                    compared += 1;
                }
            }
        }
    }
    println!("POSV|two changes between price rows: {compared} worlds compared");
}

/// `world` with a notice that a delisting was decided on `decided_on` for `code` (four
/// digits): usable from the next session, the delisting day the last session.
fn with_notice(root: &TempDir, code: &str, decided_on: Date) -> View {
    use qrp_data::{Delisted, Designation, Supervision};
    let all = sessions();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[Delisted {
                date: fetched,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                reason: "上場維持基準への不適合".into(),
            }]),
            Some(&[Supervision {
                date: decided_on,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                released: None,
                designation: Designation::DelistingDecided,
                note: String::new(),
            }]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

/// `world` with `code` (four digits) designated 監理銘柄 on `designated` (usable from the next
/// session) and released on `released`.
fn with_supervision(root: &TempDir, code: &str, designated: Date, released: Date) -> View {
    use qrp_data::{Designation, Supervision};
    let all = sessions();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[]),
            Some(&[Supervision {
                date: designated,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                released: Some(released),
                designation: Designation::SupervisionConfirming,
                note: String::new(),
            }]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

/// `exit_return` of the position decided on session `at` of `code` (13010) under `exit`, its
/// `exit_state`, and the `exit_notes` of the answer.
fn exit_row(
    view: &mut View,
    at: usize,
    exit: &str,
    horizon: usize,
) -> (Option<f64>, f64, Vec<Value>) {
    exit_row_of(view, at, None, exit, horizon)
}

/// As [`exit_row`], with an Exit of the market (`market`) beside the Exit that reads the
/// position.
fn exit_row_of(
    view: &mut View,
    at: usize,
    market: Option<&str>,
    exit: &str,
    horizon: usize,
) -> (Option<f64>, f64, Vec<Value>) {
    let mut exits = json!({
        "declarations": "import primary jquants.equity.daily as s",
        "exit_held": exit,
        "horizon": horizon,
    });
    if let Some(market) = market {
        exits["exit"] = json!(market);
    }
    let query = json!({
        "kind": "search",
        "codes": ["1301"],
        "period": {"from": sessions()[at].to_string(), "to": sessions()[at].to_string()},
        "where": "s.volume >= 0",
        "exits": {"x": exits},
        "measure": {"r": "exit_return(x)", "st": "exit_state(x)"},
        "agg": {"n": "count()", "r": "mean(r)", "st": "mean(st)"},
    });
    let search =
        qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap_or_else(|e| panic!("{e}"));
    let out = qrp_qql::run(view, None, &search).unwrap_or_else(|e| panic!("{e}"));
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    assert_eq!(out.rows[0][col("n")], json!(1), "session {at}");
    (
        out.rows[0][col("r")].as_f64(),
        out.rows[0][col("st")].as_f64().unwrap(),
        out.exit_notes,
    )
}

/// A position whose holding a delisting notice touches is left without a value, with its own
/// state (6) and a note of how many; the Exit never reads the notice, so a position sold before
/// the notice is usable has the value it has without it, and one the Exit sells on the day the
/// notice becomes usable keeps its value (the same sale).
#[test]
fn a_delisting_notice_leaves_the_positions_it_touches_without_a_value() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let all = sessions();
    // The notice is decided on session `u - 1`, usable from session `u`.
    let u = 100;
    let (root, mut plain) = world(&[], None);
    let mut noticed = with_notice(&root, "1301", all[u - 1]);
    // Sold on the open after the fourth decision day (`bars_held >= 3` at the close of the
    // fill day + 3): the sale is decided on session at + 4.
    let exit = "position.bars_held >= 3";
    let sale_decided = |at: usize| at + 4;
    let cases = [
        // (decision session, masked?)
        (u - 20, false),
        (u - 6, false),
        (u - 5, false),
        // The notice becomes usable on the day the Exit sells: the same sale.
        (u - 4, false),
        // Usable a day before the Exit's decision: the Strategy sells then.
        (u - 3, true),
        (u - 1, true),
        (u, true),
        (u + 10, true),
    ];
    for (at, masked) in cases {
        let (with_r, with_state, notes) = exit_row(&mut noticed, at, exit, 10);
        let (without_r, without_state, _) = exit_row(&mut plain, at, exit, 10);
        assert_eq!(without_state, 0.0, "session {at}: sold without the notice");
        assert!(sale_decided(at) < all.len());
        if masked {
            assert_eq!(with_r, None, "session {at}");
            assert_eq!(with_state, 6.0, "session {at}");
            assert!(
                notes
                    .iter()
                    .any(|n| n["kind"] == "delisting_notice" && n["left_out"] == 1),
                "session {at}: {notes:?}"
            );
        } else {
            assert_eq!(with_state, 0.0, "session {at}");
            // The value is the one without the notice, to the bit.
            assert_eq!(
                with_r.map(f64::to_bits),
                without_r.map(f64::to_bits),
                "session {at}"
            );
            assert!(
                notes.iter().all(|n| n["kind"] != "delisting_notice"),
                "session {at}"
            );
        }
    }
    // An Exit that sells nothing in the horizon: a notice usable on any decision day of the
    // horizon leaves the row without a value (state 6, not 4), one usable after it does not.
    let never = "s.close > 1e12";
    let (r, state, _) = exit_row(&mut noticed, u - 11, never, 10);
    assert_eq!(
        (r, state),
        (None, 4.0),
        "the horizon ends before the notice"
    );
    let (r, state, _) = exit_row(&mut noticed, u - 10, never, 10);
    assert_eq!(
        (r, state),
        (None, 6.0),
        "the notice is usable on the last decision day"
    );
}

/// The Strategy buys nothing of a supervised instrument (strategy.md 4.3a), so a position taken on
/// a day the instrument is supervised in the decision has no value (state 7, a note of how many);
/// a holding is not sold for it, so a position whose holding the designation falls into keeps
/// its value (the bits it has without it), and a position decided after the release is as before.
#[test]
fn exit_return_leaves_a_position_decided_on_a_supervised_day_without_a_value() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let all = sessions();
    // Designated on session `u - 1` (usable from `u`), released on session `u + 20`.
    let u = 100;
    let (root, mut plain) = world(&[], None);
    let mut supervised = with_supervision(&root, "1301", all[u - 1], all[u + 20]);
    let exit = "position.bars_held >= 3";
    for (at, banned) in [
        (u - 30, false),
        // Decided the day before: bought, and held into the designation (not sold for it).
        (u - 1, false),
        (u - 2, false),
        (u, true),
        (u + 1, true),
        (u + 10, true),
        (u + 40, false),
    ] {
        let (with_r, with_state, notes) = exit_row(&mut supervised, at, exit, 10);
        let (without_r, without_state, _) = exit_row(&mut plain, at, exit, 10);
        assert_eq!(without_state, 0.0, "session {at}");
        if banned {
            assert_eq!((with_r, with_state), (None, 7.0), "session {at}");
            assert!(
                notes
                    .iter()
                    .any(|n| n["kind"] == "supervised" && n["rows"] == 1),
                "session {at}: {notes:?}"
            );
        } else {
            assert_eq!(with_state, 0.0, "session {at}");
            assert_eq!(
                with_r.map(f64::to_bits),
                without_r.map(f64::to_bits),
                "session {at}"
            );
            assert!(
                notes.iter().all(|n| n["kind"] != "supervised"),
                "session {at}"
            );
        }
    }
}

/// The Strategy buys only where the Exit of the market does not hold on the decision day, and
/// not where it cannot be computed there (strategy.md 4.3); `exit_return` took the position
/// either way. Both are rows without a value now, each with its state and its note.
#[test]
fn exit_return_does_not_buy_where_the_exit_holds_or_cannot_be_computed_on_the_decision_day() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Every fourth session is a one-price day, and every fifth a day whose close is its open:
    // the Exit `close / (close - open)` is a division by zero there, and unknown.
    let (_root, mut view) = world(&[], Some(true));
    let unknown = "s.close / (s.close - s.open) > 1e9";
    let (mut cannot, mut can) = (0, 0);
    for at in 20..140 {
        let (r, state, notes) =
            exit_row_of(&mut view, at, Some(unknown), "position.bars_held >= 3", 10);
        if at % 4 == 1 || at % 5 == 2 {
            cannot += 1;
            assert_eq!((r, state), (None, 9.0), "session {at}");
            assert!(
                notes
                    .iter()
                    .any(|n| n["kind"] == "exit_unknown_at_decision" && n["rows"] == 1),
                "session {at}: {notes:?}"
            );
        } else {
            can += 1;
            assert!(state == 0.0 || state == 5.0, "session {at}: {r:?} {state}");
        }
    }
    assert!(cannot > 20 && can > 20, "cannot {cannot} can {can}");
    // An Exit that holds on the decision day: the closes of 1301 are over 105 on some days.
    let (_root, mut view) = world(&[], None);
    let (mut holds, mut not) = (0, 0);
    for at in 5..120 {
        let (r, state, notes) = exit_row_of(
            &mut view,
            at,
            Some("s.close > 105"),
            "position.bars_held >= 3",
            10,
        );
        let (_, _, _) = (&r, &state, &notes);
        match state as i64 {
            8 => {
                holds += 1;
                assert_eq!(r, None, "session {at}");
                assert!(
                    notes
                        .iter()
                        .any(|n| n["kind"] == "exit_at_decision" && n["rows"] == 1),
                    "session {at}: {notes:?}"
                );
            }
            _ => not += 1,
        }
    }
    assert!(holds > 5 && not > 5, "holds {holds} not {not}");
}

/// A conversion that leaves less than a whole share (200 shares through 1:500) closes the
/// position out without a sale, as the engine does (quantity-engine.md 4.5): no value.
#[test]
fn a_conversion_that_leaves_no_whole_share_closes_the_position_out() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_root, mut view) = world(&[("13010", 50, 500.0)], None);
    let exit = "position.bars_held >= 3";
    // Bought at 45..=48's next open and sold at the open of session 50, where the shares go.
    for at in [45, 46, 47, 48] {
        let (r, state, notes) = exit_row(&mut view, at, exit, 10);
        assert_eq!((r, state), (None, 10.0), "session {at}");
        assert!(
            notes
                .iter()
                .any(|n| n["kind"] == "closed_by_conversion" && n["rows"] == 1),
            "session {at}: {notes:?}"
        );
    }
    // Sold before it, or bought at the open of the conversion's session (after the conversion).
    for at in [43, 44, 49, 50] {
        let (r, state, _) = exit_row(&mut view, at, exit, 10);
        assert!(r.is_some() && state == 0.0, "session {at}: {r:?} {state}");
    }
}

/// A BUY at an open stuck at the upper price limit does not fill (quantity-engine.md §4.2a):
/// `exit_return` does not buy there, as the Preview does not: state 5, no value. The days next to
/// it are bought as before.
#[test]
fn exit_return_does_not_buy_into_an_open_stuck_at_the_upper_limit() {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Every fourth session (1 of 4) is a jump to twice the last close with one price all day.
    let (_root, mut view) = world(&[], Some(true));
    for at in [40, 80, 120] {
        let (r, state, _) = exit_row(&mut view, at, "position.bars_held >= 3", 10);
        assert_eq!(
            (r, state),
            (None, 5.0),
            "the open of session {} is stuck",
            at + 1
        );
    }
    for at in [41, 42, 43, 81] {
        let (r, state, _) = exit_row(&mut view, at, "position.bars_held >= 3", 10);
        assert!(r.is_some() && state == 0.0, "session {at}: {r:?} {state}");
    }
}

/// The probe's log is the process's, so a test that runs while another has the probe on puts
/// its own decisions into that one's log (the full run of 2026-12-26 compared 24 worlds and
/// found 3 that differed with rows only on one path, which passed seven times alone).
/// Every test of this binary holds `ONE_AT_A_TIME` for its whole run.
#[test]
fn every_test_of_this_file_runs_alone() {
    let source = include_str!("position_values.rs");
    let tests = source.lines().filter(|line| *line == "#[test]").count();
    let held = source
        .lines()
        .filter(|line| {
            *line == "    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());"
        })
        .count();
    // This test is the one that does not hold it.
    assert_eq!(held, tests - 1, "a test of this file runs without the lock");
}
