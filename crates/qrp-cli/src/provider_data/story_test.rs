//! The made-up daily catch of 旧番号 1502 ("C1", `examples/provider-series`) taken in through the
//! host the way a daily intake would take it: a real provider process over a real `Session`,
//! `fetch` with the time of each intake, and the rows that come to be stored read back
//! through the query a person asks (`series_rows`, as of a time).
//!
//! The same table is checked against a hand-made `DataPlane` in
//! `crates/qrp-qql/tests/series_pit_table.rs` (the relation's rule) and against a small
//! reader of the rule in `examples/provider-series/story_check.py` (the provider's side).
//! This is the one that goes through the host: what `fetch` decides (the first reach of the
//! end is the past, the instant a row may be read from, the rows it does not add) and what
//! the Data Plane then shows. The intake times are given by the test (`fetch` takes the time
//! it received the rows as an argument); the provider is told the same time as its "now".
//!
//! The expected values are those of the table, not
//! worked out from the code. Synthetic values only.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::{DataPlane, View};
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::{Progress, Request, fetch, resolve};
use crate::python_tools;

pub(super) const MINUTE: i64 = 60_000_000;
pub(super) const HOUR: i64 = 60 * MINUTE;
pub(super) const DAY: i64 = 24 * HOUR;
pub(super) const ENTITY: &str = "XA-PORT";

/// A date of 2026 (`"03-02"`) as its day number.
pub(super) fn day(text: &str) -> i64 {
    i64::from(qrp_data::Date::parse(&format!("2026-{text}")).unwrap().0)
}

/// `"03-02 17:30"` JST as microseconds since the epoch (UTC).
pub(super) fn jst(text: &str) -> i64 {
    let (date, clock) = text.split_once(' ').unwrap();
    let (hour, minute) = clock.split_once(':').unwrap();
    day(date) * DAY + hour.parse::<i64>().unwrap() * HOUR + minute.parse::<i64>().unwrap() * MINUTE
        - 9 * HOUR
}

pub(super) fn instant_text(at: i64) -> String {
    let (days, rest) = (at.div_euclid(DAY), at.rem_euclid(DAY));
    format!(
        "{}T{:02}:{:02}:00Z",
        qrp_data::Date(days as i32),
        rest / HOUR,
        rest % HOUR / MINUTE
    )
}

/// The provider, started with `now` as the time of its source (`STORY_NOW`).
pub(super) fn open(now: i64) -> Session {
    let provider =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-series/provider.py");
    let text = json!({"name": "my-series-provider", "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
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

/// What one intake did, in the counts the host reports.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) rows: u64,
    pub(super) same: u64,
    pub(super) held: u64,
}

/// One intake at `at`: the provider is asked until it says it has given what it has, the
/// progress of the dataset is kept between intakes as the hub keeps it.
fn intake(plane: &DataPlane, progress: &mut Progress, at: i64) -> Counts {
    intake_with(open, plane, progress, at)
}

/// [`intake`] with the provider started by `start` (given the time of its source).
pub(super) fn intake_with(
    start: impl Fn(i64) -> Session,
    plane: &DataPlane,
    progress: &mut Progress,
    at: i64,
) -> Counts {
    let session = start(at);
    let request = json!({"id": "catch.d1"});
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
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

/// What the relation shows of the port at `at`: day to tonnes.
pub(super) fn shown(view: &View, relation: &str, at: i64) -> BTreeMap<i64, f64> {
    let query = json!({"kind": "series_rows", "relation": relation,
        "entity": ENTITY, "as_of": instant_text(at), "limit": 5000});
    let answer = qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row: &Value| {
            let day = qrp_data::Date::parse(row["period"].as_str().unwrap()).unwrap();
            (i64::from(day.0), row["values"]["catch_t"].as_f64().unwrap())
        })
        .collect()
}

pub(super) fn expected(pairs: &[(&str, f64)]) -> BTreeMap<i64, f64> {
    pairs.iter().map(|(p, t)| (day(p), *t)).collect()
}

/// Buy when the level of the decision day is shown and is at least 105; pass when it is
/// shown and lower; no judgement when it is not shown.
pub(super) fn judge(shown: &BTreeMap<i64, f64>, period: &str) -> &'static str {
    match shown.get(&day(period)) {
        Some(tonnes) if *tonnes >= 105.0 => "buy",
        Some(_) => "pass",
        None => "none",
    }
}

#[test]
fn the_story_taken_in_through_the_host_shows_what_the_table_says() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    // The first intake reaches the end of what the source has said (the past); from the
    // next one on the rows are the ordinary ones, one intake each day at 17:30 JST.
    let mut taken = vec![intake(&plane, &mut progress, jst("03-02 09:00"))];
    for date in [
        "03-02", "03-03", "03-04", "03-05", "03-06", "03-07", "03-08", "03-09", "03-10",
    ] {
        taken.push(intake(&plane, &mut progress, jst(&format!("{date} 17:30"))));
    }
    assert!(progress.caught_up);
    // r1 and r2 of the past (r2 states no publication: held), then r3 to r10 as the table has
    // them; r9 tells again what is shown (03-03 at 120), so it is not added.
    let rows: Vec<u64> = taken.iter().map(|c| c.rows).collect();
    assert_eq!(rows, [2, 1, 0, 1, 3, 1, 0, 0, 0, 1], "{taken:?}");
    assert_eq!(
        taken.iter().map(|c| c.same).sum::<u64>(),
        1,
        "r9: {taken:?}"
    );
    assert_eq!(
        taken.iter().map(|c| c.held).sum::<u64>(),
        1,
        "r2: {taken:?}"
    );

    let view = plane.open_view().unwrap();
    let relation = {
        let session = open(jst("03-02 09:00"));
        let request = json!({"id": "catch.d1"});
        let resolved = resolve(
            "story",
            &session.spec(),
            &Request::read(&request).ok().unwrap(),
        )
        .ok()
        .unwrap();
        resolved.declaration.relation()
    };
    let at = |text: &str| shown(&view, &relation, jst(text));
    // The views of the table, one by one.
    assert_eq!(at("03-02 17:29"), expected(&[("02-27", 80.0)]));
    assert_eq!(
        at("03-02 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0)])
    );
    assert_eq!(
        at("03-03 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0)])
    );
    assert_eq!(
        at("03-04 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 120.0)])
    );
    assert_eq!(
        at("03-05 18:00"),
        expected(&[
            ("02-27", 80.0),
            ("03-02", 108.0),
            ("03-03", 120.0),
            ("03-05", 65.0)
        ])
    );
    let after_the_late_receipt = expected(&[
        ("02-27", 80.0),
        ("03-02", 108.0),
        ("03-03", 120.0),
        ("03-04", 95.0),
        ("03-05", 65.0),
    ]);
    assert_eq!(at("03-06 18:00"), after_the_late_receipt);
    assert_eq!(at("03-09 18:00"), after_the_late_receipt);
    assert_eq!(
        at("03-10 18:00"),
        expected(&[
            ("02-27", 80.0),
            ("03-02", 108.0),
            ("03-03", 120.0),
            ("03-04", 95.0),
            ("03-05", 110.0)
        ])
    );
    // The row of the past with no publication is shown at no time at all.
    for text in ["02-28 00:00", "03-02 18:00", "03-10 18:00", "03-31 00:00"] {
        assert!(!at(text).contains_key(&day("02-26")), "{text}");
    }
    // The judgements of the table, read from the stored rows: T1 pass, T4 pass, the rest none;
    // with the latest of everything the first four would all be different.
    let everything = at("12-31 00:00");
    let decisions = [
        ("03-02 18:00", "03-02", "pass", "buy"),
        ("03-03 18:00", "03-03", "none", "buy"),
        ("03-04 18:00", "03-04", "none", "pass"),
        ("03-05 18:00", "03-05", "pass", "buy"),
        ("03-06 18:00", "03-06", "none", "none"),
    ];
    for (text, period, judgement, latest) in decisions {
        assert_eq!(judge(&at(text), period), judgement, "{text}");
        assert_eq!(
            judge(&everything, period),
            latest,
            "{text}, with the latest"
        );
    }
}
