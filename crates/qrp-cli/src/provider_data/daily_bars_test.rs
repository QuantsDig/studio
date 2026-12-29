//! Made-up daily bars (旧番号 1502, `examples/provider-synth-bars`) taken in two ways and compared:
//! through the provider spec (`data.read`, the host's `fetch`, the declared relation read back by
//! the query a person asks, `series_rows`) and through the built-in road (the Data Plane's
//! staging of daily rows, `Ingest::stage_daily`, read back from `daily_market` and
//! `daily_adjustment`).
//!
//! The input is one fixed table, `examples/provider-synth-bars/bars.json` (16 rows in the order
//! the made-up source states them; synthetic codes and values only, the codes are of a form no
//! exchange gives to a company). The same rows go to the built-in road already read, as
//! `DailyRecord`s (the reading of a J-Quants answer is a separate step before `stage_daily`).
//! Nothing here changes either road or any stored format.
//!
//! The built-in road keeps one row per (instrument, day), with no time of its own: a row
//! received again replaces the row, and the day's rule of the engine decides what a decision
//! day may read. The declared relation keeps the times (`published_at`, `fetched_at`,
//! `usable_from`) and adds a corrected row after the first. So the two are compared as:
//! `equal` (the same prices, volume and factor), `both_without_prices` (the source said no
//! prices; both show only the factor), `only_old` (the built-in road shows a row the declared
//! relation does not show: unknown publication time, or not yet shown at that time),
//! `only_sdk` (the declared relation shows a row the built-in road has no place for: a day for
//! which the source states only the volume), and `different` (a value differs: before or after
//! a correction, of a price, of the volume, or of the factor). The
//! expected counts are in the tests; the README of the example has the same table.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::{Bar, BarColumns, DailyRecord, DataPlane, FactorColumns, View};
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::story_test::{Counts, MINUTE, day, instant_text, jst};
use super::{Progress, Request, fetch, resolve};
use crate::provider_hub::progress_after_a_restart;
use crate::python_tools;

const PROVIDER: &str = "synth-bars";
const DATASET: &str = "equities.bars.d1";
const FIELDS: [&str; 6] = [
    "open",
    "high",
    "low",
    "close",
    "volume",
    "adjustment_factor",
];

/// The rows of the fixed input, in the order the source states them.
fn source() -> Vec<Value> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-synth-bars/bars.json");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["rows"]
        .as_array()
        .unwrap()
        .clone()
}

/// The provider, started with `now` as the time of its source (`STORY_NOW`).
fn open(now: i64) -> Session {
    let provider = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-synth-bars/provider.py");
    let text = json!({"name": PROVIDER, "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": python_tools::command_with_env(&[("STORY_NOW", &instant_text(now))],
                                                  &[provider.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    Session::open(
        &manifest,
        &BTreeMap::new(),
        &Options {
            stage: 1,
            ..Options::default()
        },
    )
    .map_err(|failure| failure.error)
    .unwrap()
}

fn resolved(session: &Session) -> super::Resolved {
    let request = json!({"id": DATASET});
    resolve(
        PROVIDER,
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap()
}

/// The name of the declared relation (the provider is asked once).
fn relation() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| resolved(&open(jst("03-02 09:00"))).declaration.relation())
}

/// One intake at `at` (the provider is told the same time as its "now"): the provider is asked
/// until it says it has given what it has. `restart`: the progress goes through the saved file
/// first, as when the Service was stopped and started between two intakes.
fn intake(plane: &DataPlane, progress: &mut Progress, at: i64, restart: bool) -> Counts {
    if restart {
        *progress = progress_after_a_restart(progress);
    }
    let session = open(at);
    let resolved = resolved(&session);
    let mut counts = Counts::default();
    loop {
        let batch = fetch(&session, plane, &resolved, progress, at)
            .ok()
            .unwrap();
        let count = |key: &str| batch.answer[key].as_u64().unwrap();
        counts.rows += count("rows");
        counts.same += count("same");
        counts.held += count("held");
        *progress = batch.progress.unwrap();
        if batch.answer["done"] == json!(true) {
            return counts;
        }
    }
}

/// The intakes of the story: the first reaches the end of what the source has said (the past),
/// the others are the ordinary daily ones at 17:30 JST.
const INTAKES: [&str; 7] = [
    "03-02 09:00",
    "03-02 17:30",
    "03-03 17:30",
    "03-04 17:30",
    "03-05 17:30",
    "03-06 17:30",
    "03-07 17:30",
];

/// What one code shows: day number to the fields that are said (a field the source does not say
/// is not there).
type Shown = BTreeMap<i64, BTreeMap<String, f64>>;

/// The declared relation's rows of `code` as of `at`.
fn sdk_shown(view: &View, code: &str, at: i64) -> Shown {
    let query = json!({"kind": "series_rows", "relation": relation(),
        "entity": code, "as_of": instant_text(at), "limit": 5000});
    let answer = qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let period = qrp_data::Date::parse(row["period"].as_str().unwrap()).unwrap();
            let values = row["values"].as_object().unwrap();
            let said = values
                .iter()
                .filter_map(|(name, value)| Some((name.clone(), value.as_f64()?)))
                .collect();
            (i64::from(period.0), said)
        })
        .collect()
}

/// The built-in road's rows of `code`: the prices and the volume of `daily_market` and the
/// factor of `daily_adjustment`, over the days of the story.
fn old_shown(view: &View, code: &str) -> Shown {
    let id = qrp_data::instrument_id(code).unwrap();
    let (from, to) = (
        qrp_data::Date::parse("2026-02-01").unwrap(),
        qrp_data::Date::parse("2026-03-31").unwrap(),
    );
    let mut shown = Shown::new();
    if let Some(chunks) = view.daily_market(&[&id], from, to).to_vecs().first() {
        for chunk in chunks {
            let bars = BarColumns::new(chunk);
            for (i, date) in bars.session_dates.iter().enumerate() {
                let row = shown.entry(i64::from(*date)).or_default();
                row.insert("open".into(), bars.open[i]);
                row.insert("high".into(), bars.high[i]);
                row.insert("low".into(), bars.low[i]);
                row.insert("close".into(), bars.close[i]);
                if let Some(volume) = bars.volume.get(i) {
                    row.insert("volume".into(), volume);
                }
            }
        }
    }
    if let Some(chunks) = view.daily_adjustment(&[&id], from, to).to_vecs().first() {
        for chunk in chunks {
            let factors = FactorColumns::new(chunk);
            for (i, date) in factors.session_dates.iter().enumerate() {
                if let Some(factor) = factors.adjustment_factor.get(i) {
                    shown
                        .entry(i64::from(*date))
                        .or_default()
                        .insert("adjustment_factor".into(), factor);
                }
            }
        }
    }
    shown
}

/// The rows as the Data Plane takes them (`DailyRecord`): the four prices and the volume go in one
/// bar, and only when the source states all four prices (a day with fewer has no bar, as in the
/// answer of the built-in source: the volume of such a day has no place there). A field the
/// source does not say is `None`.
fn records(rows: &[&Value]) -> Vec<DailyRecord> {
    let number = |row: &Value, name: &str| row[name].as_str().map(|t| t.parse::<f64>().unwrap());
    rows.iter()
        .map(|row| DailyRecord {
            instrument_id: qrp_data::instrument_id(row["code"].as_str().unwrap()).unwrap(),
            date: qrp_data::Date::parse(row["date"].as_str().unwrap()).unwrap(),
            ohlc: match (
                number(row, "open"),
                number(row, "high"),
                number(row, "low"),
                number(row, "close"),
            ) {
                (Some(open), Some(high), Some(low), Some(close)) => Some(Bar {
                    open,
                    high,
                    low,
                    close,
                    volume: number(row, "volume"),
                    turnover: None,
                }),
                _ => None,
            },
            adjustment_factor: number(row, "adjustment_factor"),
        })
        .collect()
}

/// The built-in road: the rows of `batches`, one publication each, as a daily fetch brings them.
fn old_plane(root: &Path, batches: &[&[&Value]]) -> DataPlane {
    let plane = DataPlane::new(root);
    for rows in batches {
        let mut ingest = plane.ingest().unwrap();
        ingest.stage_daily(records(rows)).unwrap();
        ingest.publish().unwrap();
    }
    plane
}

const CODES: [&str; 3] = ["ZZ010", "ZZ020", "ZZ030"];

/// The kinds of the difference between the two roads, over every (code, day) either shows.
fn compare(old: &View, sdk: &View, at: i64) -> BTreeMap<&'static str, usize> {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for code in CODES {
        let (old, sdk) = (old_shown(old, code), sdk_shown(sdk, code, at));
        let days: std::collections::BTreeSet<i64> = old.keys().chain(sdk.keys()).copied().collect();
        for day in days {
            let kind = match (old.get(&day), sdk.get(&day)) {
                (Some(_), None) => "only_old",
                (None, Some(_)) => "only_sdk",
                (Some(o), Some(s)) if o == s => {
                    if s.contains_key("close") {
                        "equal"
                    } else {
                        "both_without_prices"
                    }
                }
                (Some(_), Some(_)) => "different",
                (None, None) => unreachable!(),
            };
            *counts.entry(kind).or_default() += 1;
        }
    }
    counts
}

fn counts(pairs: &[(&'static str, usize)]) -> BTreeMap<&'static str, usize> {
    pairs.iter().copied().collect()
}

/// Rows by the reference ("r1".."r16") of the fixed input.
fn rows_of<'a>(rows: &'a [Value], refs: &[&str]) -> Vec<&'a Value> {
    refs.iter()
        .map(|r| {
            rows.iter()
                .find(|row| row["ref"] == json!(r))
                .unwrap_or_else(|| panic!("{r}"))
        })
        .collect()
}

#[test]
fn the_input_is_what_the_readme_says() {
    let rows = source();
    assert_eq!(rows.len(), 16);
    let keys: std::collections::BTreeSet<(String, String)> = rows
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap().to_owned(),
                row["date"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    // 16 rows say 12 (code, day)s: r11 corrects r5, r13 says r3 again, r15 corrects r6 (the volume
    // only), r16 corrects r9 (the factor only); r14 is a day of its own with only a volume.
    assert_eq!(keys.len(), 12);
    for row in &rows {
        assert!(FIELDS.iter().all(|name| row.get(*name).is_some()));
    }
}

#[test]
fn the_two_roads_show_the_same_rows_at_each_stage_of_the_story() {
    let rows = source();
    let root = tempfile::tempdir().unwrap();
    let sdk_root = root.path().join("sdk");
    let sdk_plane = DataPlane::new(&sdk_root);
    let mut progress = Progress::default();
    let taken: Vec<Counts> = INTAKES
        .iter()
        .map(|at| intake(&sdk_plane, &mut progress, jst(at), false))
        .collect();
    // r1 is of the past with no publication (held); r2-r4; r5-r6; r7-r10; r11-r12; r13 says r3
    // again (same), so it is not added; r14-r16 of 03-07.
    let added: Vec<u64> = taken.iter().map(|c| c.rows).collect();
    assert_eq!(added, [1, 3, 2, 4, 2, 0, 3], "{taken:?}");
    assert_eq!(taken.iter().map(|c| c.held).sum::<u64>(), 1, "{taken:?}");
    assert_eq!(taken.iter().map(|c| c.same).sum::<u64>(), 1, "{taken:?}");
    let sdk = sdk_plane.open_view().unwrap();

    // The built-in road gets the rows as the daily fetch brings them: what was said by the
    // times below, one publication each (r11 replaces r5, as a refetched day does).
    let by = |text: &str| -> Vec<&str> {
        rows.iter()
            .filter(|row| {
                row["published_jst"]
                    .as_str()
                    .is_some_and(|p| jst(p.trim_start_matches("2026-")) <= jst(text))
            })
            .map(|row| row["ref"].as_str().unwrap())
            .collect()
    };
    let known: Vec<&str> = by("03-05 15:00");
    // Stage 1: before the correction. r1 is in the built-in road (it has no time) and not in the
    // declared relation (no publication time: read at no time).
    let first: Vec<&Value> = rows_of(&rows, &known)
        .into_iter()
        .chain(rows_of(&rows, &["r1"]))
        .collect();
    let old1 = old_plane(&root.path().join("old1"), &[&first]);
    assert_eq!(
        compare(&old1.open_view().unwrap(), &sdk, jst("03-05 15:00")),
        counts(&[("equal", 8), ("both_without_prices", 1), ("only_old", 1)])
    );
    // The value of the day the correction is about, before it, in both.
    let close = |shown: &Shown, d: &str| shown[&day(d)]["close"];
    assert_eq!(
        close(&old_shown(&old1.open_view().unwrap(), "ZZ010"), "03-03"),
        104.5
    );
    assert_eq!(
        close(&sdk_shown(&sdk, "ZZ010", jst("03-05 15:00")), "03-03"),
        104.5
    );

    // Stage 2: the intake of 03-05 17:30 brings the correction (r11, stated at 16:00) and r12
    // together. The declared relation shows a row from the later of its statement and its intake,
    // so the corrected value is shown from 17:30, not from 16:00.
    let second = rows_of(&rows, &["r11", "r12"]);
    let old2 = old_plane(&root.path().join("old2"), &[&first, &second]);
    let after = counts(&[("equal", 9), ("both_without_prices", 1), ("only_old", 1)]);
    assert_eq!(
        compare(&old2.open_view().unwrap(), &sdk, jst("03-05 18:00")),
        after
    );
    assert_eq!(
        close(&old_shown(&old2.open_view().unwrap(), "ZZ010"), "03-03"),
        104.7
    );
    for (at, expected) in [
        ("03-05 16:30", 104.5),
        ("03-05 17:29", 104.5),
        ("03-05 17:30", 104.7),
    ] {
        assert_eq!(
            close(&sdk_shown(&sdk, "ZZ010", jst(at)), "03-03"),
            expected,
            "{at}"
        );
    }

    // After r13 (the same values as r3 again, not added): nothing changes in either.
    assert_eq!(
        compare(&old2.open_view().unwrap(), &sdk, jst("03-07 00:00")),
        after
    );

    // Stage 3: the intake of 03-07 17:30 brings r14 (a day with only a volume), r15 (the volume of
    // r6 corrected) and r16 (the factor of r9 corrected). Against the built-in road that has not
    // taken them: the day of r14 only the declared relation shows (only_sdk), and the two
    // corrections are two values that differ (different).
    let volume = |shown: &Shown, d: &str| shown[&day(d)]["volume"];
    let factor = |shown: &Shown, d: &str| shown[&day(d)]["adjustment_factor"];
    let before = jst("03-08 00:00");
    assert_eq!(
        compare(&old2.open_view().unwrap(), &sdk, before),
        counts(&[
            ("equal", 7),
            ("both_without_prices", 1),
            ("only_old", 1),
            ("only_sdk", 1),
            ("different", 2)
        ])
    );
    assert_eq!(
        volume(&old_shown(&old2.open_view().unwrap(), "ZZ030"), "03-03"),
        800.0
    );
    assert_eq!(volume(&sdk_shown(&sdk, "ZZ030", before), "03-03"), 850.0);
    assert_eq!(
        factor(&old_shown(&old2.open_view().unwrap(), "ZZ020"), "03-04"),
        1.0
    );
    assert_eq!(factor(&sdk_shown(&sdk, "ZZ020", before), "03-04"), 0.5);
    // The built-in road that has taken them agrees on both corrections and still has no place for
    // the volume of r14, so that day stays with the declared relation only.
    let third = rows_of(&rows, &["r14", "r15", "r16"]);
    let old3 = old_plane(&root.path().join("old3"), &[&first, &second, &third]);
    let last = counts(&[
        ("equal", 9),
        ("both_without_prices", 1),
        ("only_old", 1),
        ("only_sdk", 1),
    ]);
    assert_eq!(compare(&old3.open_view().unwrap(), &sdk, before), last);
    assert!(!old_shown(&old3.open_view().unwrap(), "ZZ030").contains_key(&day("03-05")));
    assert_eq!(volume(&sdk_shown(&sdk, "ZZ030", before), "03-05"), 900.0);
    // The corrections are shown from the intake (17:30), not from the time they were stated.
    for (at, expected) in [
        ("03-07 12:30", 800.0),
        ("03-07 17:29", 800.0),
        ("03-07 17:30", 850.0),
    ] {
        assert_eq!(
            volume(&sdk_shown(&sdk, "ZZ030", jst(at)), "03-03"),
            expected,
            "{at}"
        );
    }
}

#[test]
fn what_only_the_declared_relation_knows_is_counted_apart() {
    // The built-in road has no time: the whole of it, compared with what the declared relation
    // showed at earlier times, differs by what had not been stated yet (only_old) and by the
    // value before the correction (different). Nothing here is a fault of either road.
    let rows = source();
    let root = tempfile::tempdir().unwrap();
    let sdk_plane = DataPlane::new(&root.path().join("sdk"));
    let mut progress = Progress::default();
    for at in INTAKES {
        intake(&sdk_plane, &mut progress, jst(at), false);
    }
    let sdk = sdk_plane.open_view().unwrap();
    let all: Vec<&Value> = rows_of(
        &rows,
        &["r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10"],
    );
    let old = old_plane(
        &root.path().join("old"),
        &[&all, &rows_of(&rows, &["r11"]), &rows_of(&rows, &["r12"])],
    );
    let old = old.open_view().unwrap();
    // The evening of 03-03: r7 (a late row) and everything after it is not stated yet; r5 is
    // not yet corrected.
    assert_eq!(
        compare(&old, &sdk, jst("03-03 18:00")),
        counts(&[
            ("equal", 3),
            ("both_without_prices", 1),
            ("only_old", 6),
            ("different", 1)
        ])
    );
    // The late row (ZZ020 on 03-03, stated 03-04 10:00, taken in at 03-04 17:30): not shown the
    // evening it is about, nor when it was stated; shown from the intake.
    let late = |at: &str| sdk_shown(&sdk, "ZZ020", jst(at)).contains_key(&day("03-03"));
    assert!(!late("03-03 18:00"));
    assert!(!late("03-04 10:30"));
    assert!(!late("03-04 17:29"));
    assert!(late("03-04 17:30"));
    // The row with no publication time is shown at no time at all.
    for at in ["03-02 18:00", "03-06 18:00", "12-31 00:00"] {
        assert!(
            !sdk_shown(&sdk, "ZZ010", jst(at)).contains_key(&day("02-27")),
            "{at}"
        );
    }
    assert!(old_shown(&old, "ZZ010").contains_key(&day("02-27")));
}

#[test]
fn a_restart_between_the_intakes_gives_the_same_answers() {
    let root = tempfile::tempdir().unwrap();
    let steady = DataPlane::new(&root.path().join("steady"));
    let restarted = DataPlane::new(&root.path().join("restarted"));
    let (mut a, mut b) = (Progress::default(), Progress::default());
    for at in INTAKES {
        let one = intake(&steady, &mut a, jst(at), false);
        let two = intake(&restarted, &mut b, jst(at), true);
        assert_eq!(
            (one.rows, one.same, one.held),
            (two.rows, two.same, two.held),
            "{at}"
        );
    }
    let (steady, restarted) = (steady.open_view().unwrap(), restarted.open_view().unwrap());
    // What is shown every half hour from 03-02 to 03-07 (the last intake is of 03-07), for every
    // code.
    let begin = jst("03-02 00:00");
    for i in 0..(6 * 48) {
        let at = begin + i * 30 * MINUTE;
        for code in CODES {
            assert_eq!(
                sdk_shown(&steady, code, at),
                sdk_shown(&restarted, code, at),
                "{code} at {}",
                instant_text(at)
            );
        }
    }
}
