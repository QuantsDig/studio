//! A made-up daily USD/JPY rate (旧番号 1502, `examples/provider-synth-usdjpy`) taken in two ways and
//! compared: through the provider spec (`data.read`, the host's `fetch`, the declared relation
//! read back by the query a person asks, `series_rows`) and through the built-in road (the 日本銀行
//! answer of `FXERD04` read and staged by the Data Plane, `Ingest::add_boj_usdjpy`, read back from
//! `fx_usdjpy`).
//!
//! The input is one fixed table, `examples/provider-synth-usdjpy/rates.json` (8 rows in the order
//! the made-up source states them; synthetic values only). The built-in road is given what the
//! 日本銀行 would answer at each intake: an answer that states every business day of the weeks of
//! the story, with a value for a day the source has stated one for (its latest word, as of the
//! intake) and `null` for any other day (a holiday, or a day not yet published: the answer does
//! not tell them apart). Nothing here changes either road or any stored format.
//!
//! The built-in road keeps one row per day, with no time of its own; a day received again
//! replaces the row. The declared relation keeps the times and adds a corrected row after the
//! first. So the two are compared as: `equal` (the same rate), `both_without_value` (both show
//! the day with no rate: a holiday), `only_old` (the built-in road shows a day the declared
//! relation does not show: unknown publication time, or not yet shown at that time), `only_sdk`
//! (the declared relation shows a day the built-in road does not: the built-in reading leaves out
//! the `null`s after the last value, so a holiday is not staged until a later day has a value) and
//! `different` (a value differs: before or after a correction). The expected counts are in the
//! tests; the README of the example has the same table.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::{DataPlane, Date, FxColumns, View};
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::story_test::{Counts, MINUTE, day, instant_text, jst};
use super::{Progress, Request, fetch, resolve};
use crate::provider_hub::progress_after_a_restart;
use crate::python_tools;

const PROVIDER: &str = "synth-usdjpy";
const DATASET: &str = "fx.usdjpy.d1";
const PAIR: &str = "USD_JPY";

/// The rows of the fixed input, in the order the source states them.
fn source() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-synth-usdjpy/rates.json");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["rows"]
        .as_array()
        .unwrap()
        .clone()
}

/// The provider, started with `now` as the time of its source (`STORY_NOW`).
fn open(now: i64) -> Session {
    let provider = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-synth-usdjpy/provider.py");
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
/// the others are the ordinary daily ones at 17:30 JST on the business days.
const INTAKES: [&str; 8] = [
    "03-02 09:00",
    "03-02 17:30",
    "03-03 17:30",
    "03-04 17:30",
    "03-05 17:30",
    "03-06 17:30",
    "03-09 17:30",
    "03-10 17:30",
];

/// What one day shows: the rate, or `None` for a day shown with no rate.
type Shown = BTreeMap<i64, Option<f64>>;

/// The declared relation's rows as of `at`.
fn sdk_shown(view: &View, at: i64) -> Shown {
    let query = json!({"kind": "series_rows", "relation": relation(),
        "entity": PAIR, "as_of": instant_text(at), "limit": 5000});
    let answer = qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let period = Date::parse(row["period"].as_str().unwrap()).unwrap();
            (i64::from(period.0), row["values"]["rate"].as_f64())
        })
        .collect()
}

/// The built-in road's rows: the `value` of every day of `fx_usdjpy` (`None`: a null).
fn old_shown(view: &View) -> Shown {
    let (from, to) = (
        Date::parse("2026-02-01").unwrap(),
        Date::parse("2026-03-31").unwrap(),
    );
    let mut shown = Shown::new();
    for chunk in view.fx_usdjpy(from, to) {
        let columns = FxColumns::new(&chunk);
        for (i, date) in columns.dates.iter().enumerate() {
            shown.insert(i64::from(*date), columns.value.get(i));
        }
    }
    shown
}

/// The business days of the weeks of the story, as an answer of the 日本銀行 lists them.
const DAYS: [&str; 11] = [
    "2026-02-27",
    "2026-03-02",
    "2026-03-03",
    "2026-03-04",
    "2026-03-05",
    "2026-03-06",
    "2026-03-09",
    "2026-03-10",
    "2026-03-11",
    "2026-03-12",
    "2026-03-13",
];

/// The answer of the 日本銀行 at `at`: a value for a day whose latest word (stated by `at`, or with
/// no time: the past) has a rate, `null` for the others.
fn answer_at(rows: &[Value], at: i64) -> Vec<u8> {
    let values: Vec<Value> = DAYS
        .iter()
        .map(|date| {
            let latest = rows.iter().rfind(|row| {
                row["date"] == json!(date)
                    && row["published_jst"]
                        .as_str()
                        .is_none_or(|p| jst(p.trim_start_matches("2026-")) <= at)
            });
            latest
                .and_then(|row| row["rate"].as_str())
                .map_or(Value::Null, |rate| json!(rate.parse::<f64>().unwrap()))
        })
        .collect();
    let dates: Vec<Value> = DAYS
        .iter()
        .map(|d| json!(d.replace('-', "").parse::<u64>().unwrap()))
        .collect();
    json!({"STATUS": 200, "NEXTPOSITION": null, "RESULTSET": [
        {"SERIES_CODE": "FXERD04", "VALUES": {"SURVEY_DATES": dates, "VALUES": values}}]})
    .to_string()
    .into_bytes()
}

/// The built-in road: the answer of each intake time of `times`, one publication each, as a daily
/// fetch brings it (a day received again replaces the row).
fn old_plane(root: &Path, rows: &[Value], times: &[&str]) -> DataPlane {
    let plane = DataPlane::new(root);
    for time in times {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_boj_usdjpy(
                &answer_at(rows, jst(time)),
                Date::parse("2026-01-01").unwrap(),
                Date::parse("2026-12-31").unwrap(),
            )
            .unwrap();
        ingest.publish().unwrap();
    }
    plane
}

/// The kinds of the difference between the two roads, over every day either shows.
fn compare(old: &View, sdk: &View, at: i64) -> BTreeMap<&'static str, usize> {
    let (old, sdk) = (old_shown(old), sdk_shown(sdk, at));
    let days: std::collections::BTreeSet<i64> = old.keys().chain(sdk.keys()).copied().collect();
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for day in days {
        let kind = match (old.get(&day), sdk.get(&day)) {
            (Some(_), None) => "only_old",
            (None, Some(_)) => "only_sdk",
            (Some(None), Some(None)) => "both_without_value",
            (Some(o), Some(s)) if o == s => "equal",
            (Some(_), Some(_)) => "different",
            (None, None) => unreachable!(),
        };
        *counts.entry(kind).or_default() += 1;
    }
    counts
}

fn counts(pairs: &[(&'static str, usize)]) -> BTreeMap<&'static str, usize> {
    pairs.iter().copied().collect()
}

#[test]
fn the_input_is_what_the_readme_says() {
    let rows = source();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|row| row["pair"] == json!(PAIR)));
    // 8 rows say 6 days: q6 corrects q3, q7 says q2 again; q4 is a day with no rate.
    let days: std::collections::BTreeSet<&str> =
        rows.iter().map(|r| r["date"].as_str().unwrap()).collect();
    assert_eq!(days.len(), 6);
    assert_eq!(rows.iter().filter(|r| r["rate"].is_null()).count(), 1);
}

#[test]
fn the_two_roads_show_the_same_days_at_each_stage_of_the_story() {
    let rows = source();
    let root = tempfile::tempdir().unwrap();
    let sdk_plane = DataPlane::new(&root.path().join("sdk"));
    let mut progress = Progress::default();
    let taken: Vec<Counts> = INTAKES
        .iter()
        .map(|at| intake(&sdk_plane, &mut progress, jst(at), false))
        .collect();
    // q1 is of the past with no publication (held); q2 at 03-04; q3 at 03-05; q4 (no rate) at
    // 03-06; q5 and q6 at 03-09; q7 says q2 again (same, so not added) and q8 at 03-10.
    let added: Vec<u64> = taken.iter().map(|c| c.rows).collect();
    assert_eq!(added, [1, 0, 0, 1, 1, 1, 2, 1], "{taken:?}");
    assert_eq!(taken.iter().map(|c| c.held).sum::<u64>(), 1, "{taken:?}");
    assert_eq!(taken.iter().map(|c| c.same).sum::<u64>(), 1, "{taken:?}");
    let sdk = sdk_plane.open_view().unwrap();
    let rate = |shown: &Shown, d: &str| shown[&day(d)];

    // Stage 1, after the intake of 03-06 17:30: q2, q3 and the day with no rate are stated. The
    // built-in road is given the answer of that time: 02-27 (no time of its own), 03-02 and 03-03
    // with values; 03-04 is a null with no value after it, which the reading leaves out. So the
    // declared relation alone shows the day with no rate (only_sdk), the built-in road alone shows
    // 02-27 (only_old).
    let old1 = old_plane(&root.path().join("old1"), &rows, &INTAKES[..6]);
    let at = jst("03-06 18:00");
    assert_eq!(
        compare(&old1.open_view().unwrap(), &sdk, at),
        counts(&[("equal", 2), ("only_old", 1), ("only_sdk", 1)])
    );
    assert_eq!(rate(&sdk_shown(&sdk, at), "03-04"), None);
    assert!(!old_shown(&old1.open_view().unwrap()).contains_key(&day("03-04")));

    // Stage 2, after the intake of 03-09 17:30 (q5 and the correction q6): the day with a value
    // after it is now staged as a null by the built-in road, so both show it with no rate. The
    // corrected value is shown from the intake (17:30), not from the time it was stated (11:00).
    let old2 = old_plane(&root.path().join("old2"), &rows, &INTAKES[..7]);
    let at = jst("03-09 18:00");
    assert_eq!(
        compare(&old2.open_view().unwrap(), &sdk, at),
        counts(&[("equal", 3), ("both_without_value", 1), ("only_old", 1)])
    );
    assert_eq!(
        rate(&old_shown(&old2.open_view().unwrap()), "03-03"),
        Some(150.45)
    );
    for (when, expected) in [
        ("03-09 11:30", 150.40),
        ("03-09 17:29", 150.40),
        ("03-09 17:30", 150.45),
    ] {
        assert_eq!(
            rate(&sdk_shown(&sdk, jst(when)), "03-03"),
            Some(expected),
            "{when}"
        );
    }

    // Stage 3, after the intake of 03-10 17:30 (q7 says 03-02 again; q8 is new): the same, with
    // one more day.
    let old3 = old_plane(&root.path().join("old3"), &rows, &INTAKES);
    let at = jst("03-11 00:00");
    assert_eq!(
        compare(&old3.open_view().unwrap(), &sdk, at),
        counts(&[("equal", 4), ("both_without_value", 1), ("only_old", 1)])
    );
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
    let old = old_plane(&root.path().join("old"), &rows, &INTAKES);
    let old = old.open_view().unwrap();
    // The evening of 03-04: only q2 is shown (and taken in).
    assert_eq!(
        compare(&old, &sdk, jst("03-04 18:00")),
        counts(&[("equal", 1), ("only_old", 5)])
    );
    // The evening of 03-05: q3 is shown with its value before the correction (150.40; the
    // built-in road has 150.45).
    assert_eq!(
        compare(&old, &sdk, jst("03-05 18:00")),
        counts(&[("equal", 1), ("different", 1), ("only_old", 4)])
    );
    // The row with no publication time is shown at no time at all.
    for at in ["03-02 18:00", "03-06 18:00", "12-31 00:00"] {
        assert!(
            !sdk_shown(&sdk, jst(at)).contains_key(&day("02-27")),
            "{at}"
        );
    }
    assert!(old_shown(&old).contains_key(&day("02-27")));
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
    // What is shown every half hour from 03-02 to 03-10 (the last intake is of 03-10).
    let begin = jst("03-02 00:00");
    for i in 0..(9 * 48) {
        let at = begin + i * 30 * MINUTE;
        assert_eq!(
            sdk_shown(&steady, at),
            sdk_shown(&restarted, at),
            "at {}",
            instant_text(at)
        );
    }
}
