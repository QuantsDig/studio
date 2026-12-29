//! What a declared relation shows at each decision of a made-up daily catch, against a table
//! worked out by hand before the test was written (the comment of 旧番号 1502, "C1"), and the
//! judgements made from it. `series_pit.rs` checks the rule against random receipts; this
//! one fixes the expected values of one story: a level told late, a receipt two days late,
//! corrections (one after the decision that read the level before), two rows readable from
//! the same instant, a level told again, a row of the past with no publication and one with.
//!
//! The table is not to be changed to make a test pass: a row that does not match is an
//! example to keep, with its cause. Synthetic values only (a made-up port, made-up tonnes).

use std::collections::BTreeMap;

use qrp_data::{
    Availability, DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind, View,
};
use serde_json::{Value, json};

const MINUTE: i64 = 60_000_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const ENTITY: &str = "XA-PORT";

fn declaration() -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "fishing.catch.d1".to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "catch_t".to_owned(),
            kind: FieldKind::Decimal,
            unit: Some("t".to_owned()),
        }],
        availability: Availability::Instant,
        sealed: false,
    }
}

/// A date of 2026 (`"03-02"`) as its day number.
fn day(text: &str) -> i64 {
    i64::from(qrp_data::Date::parse(&format!("2026-{text}")).unwrap().0)
}

/// `"03-02 17:30"` JST as microseconds since the epoch (UTC).
fn jst(text: &str) -> i64 {
    let (date, clock) = text.split_once(' ').unwrap();
    let (hour, minute) = clock.split_once(':').unwrap();
    day(date) * DAY + hour.parse::<i64>().unwrap() * HOUR + minute.parse::<i64>().unwrap() * MINUTE
        - 9 * HOUR
}

fn instant_text(at: i64) -> String {
    let (days, rest) = (at.div_euclid(DAY), at.rem_euclid(DAY));
    format!(
        "{}T{:02}:{:02}:00Z",
        qrp_data::Date(days as i32),
        rest / HOUR,
        rest % HOUR / MINUTE
    )
}

/// One row of the table: its period, tonnes, publication, receipt and the time it is read
/// from (the table's last column, written by hand; `None` for the row that is held).
fn row(
    period: &str,
    tonnes: f64,
    published: Option<&str>,
    fetched: &str,
    usable: Option<&str>,
    batch: u64,
) -> DeclaredRow {
    DeclaredRow {
        entity: ENTITY.to_owned(),
        period: day(period),
        period_end: None,
        published_at: published.map(jst),
        fetched_at: jst(fetched),
        batch,
        usable_from: usable.map(jst),
        fields: vec![Some(FieldValue::Decimal(tonnes))],
    }
}

/// The receipts r1 to r10 of the table, one publication for each, in the order they came.
/// r9 tells again a level the relation already shows.
fn receipts() -> Vec<Vec<DeclaredRow>> {
    vec![
        // 03-02 09:00: the past, once, before the ordinary receipts. r1 states its
        // publication; r2 states none and is held.
        vec![
            row(
                "02-27",
                80.0,
                Some("02-27 17:00"),
                "03-02 09:00",
                Some("02-27 17:00"),
                1,
            ),
            row("02-26", 70.0, None, "03-02 09:00", None, 1),
        ],
        // r3: published 30 minutes before it was received.
        vec![row(
            "03-02",
            100.0,
            Some("03-02 17:00"),
            "03-02 17:30",
            Some("03-02 17:30"),
            2,
        )],
        // r4: the level of 03-03, published a day late.
        vec![row(
            "03-03",
            120.0,
            Some("03-04 10:00"),
            "03-04 17:30",
            Some("03-04 17:30"),
            3,
        )],
        // r5: the correction of 03-02 (100 to 108); r6 and r7: two rows of 03-05 in one answer,
        // both readable from the same instant.
        vec![
            row(
                "03-02",
                108.0,
                Some("03-05 16:00"),
                "03-05 17:30",
                Some("03-05 17:30"),
                4,
            ),
            row(
                "03-05",
                60.0,
                Some("03-05 17:00"),
                "03-05 17:30",
                Some("03-05 17:30"),
                4,
            ),
            row(
                "03-05",
                65.0,
                Some("03-05 17:00"),
                "03-05 17:30",
                Some("03-05 17:30"),
                4,
            ),
        ],
        // r8: 03-04, received two days after it was published (the machine was down); r9: the
        // level of 03-03 told again (nothing new).
        vec![
            row(
                "03-04",
                95.0,
                Some("03-06 09:00"),
                "03-06 17:30",
                Some("03-06 17:30"),
                5,
            ),
            row(
                "03-03",
                120.0,
                Some("03-06 09:00"),
                "03-06 17:30",
                Some("03-06 17:30"),
                5,
            ),
        ],
        // r10: a later correction of 03-05 (65 to 110), after the decisions that read it.
        vec![row(
            "03-05",
            110.0,
            Some("03-10 16:00"),
            "03-10 17:30",
            Some("03-10 17:30"),
            6,
        )],
    ]
}

fn stored() -> (tempfile::TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    for rows in receipts() {
        let mut ingest = plane.ingest().unwrap();
        ingest.add_declared(&declaration(), rows).unwrap();
        ingest.publish().unwrap();
    }
    let view = plane.open_view().unwrap();
    (root, view)
}

/// What the relation shows of the port at `at`, through the query a person asks:
/// day number to tonnes.
fn shown(view: &View, at: i64) -> BTreeMap<i64, f64> {
    let query = json!({"kind": "series_rows", "relation": declaration().relation(),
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

fn expected(pairs: &[(&str, f64)]) -> BTreeMap<i64, f64> {
    pairs
        .iter()
        .map(|(period, tonnes)| (day(period), *tonnes))
        .collect()
}

/// The table of what each time shows (section 2 of the comment), worked out by hand.
#[test]
fn each_time_shows_what_the_table_says() {
    let (_kept, view) = stored();
    let at = |text: &str| shown(&view, jst(text));
    // Published 17:00, received 17:30: not shown before it was received.
    assert_eq!(at("03-02 17:29"), expected(&[("02-27", 80.0)]));
    assert_eq!(
        at("03-02 17:30"),
        expected(&[("02-27", 80.0), ("03-02", 100.0)])
    );
    assert_eq!(
        at("03-02 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0)])
    );
    // 03-03's level exists at the source, but was published on 03-04: not shown at T2.
    assert_eq!(
        at("03-03 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0)])
    );
    assert_eq!(
        at("03-04 18:00"),
        expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 120.0)])
    );
    // The correction is read from when it was here; 03-04 is not here yet; r6 and r7 are
    // readable from the same instant and the later receipt (r7) is shown.
    assert_eq!(
        at("03-05 18:00"),
        expected(&[
            ("02-27", 80.0),
            ("03-02", 108.0),
            ("03-03", 120.0),
            ("03-05", 65.0)
        ])
    );
    // The level of 03-04 comes two days after its publication; r9 changes nothing.
    let after_the_late_receipt = expected(&[
        ("02-27", 80.0),
        ("03-02", 108.0),
        ("03-03", 120.0),
        ("03-04", 95.0),
        ("03-05", 65.0),
    ]);
    assert_eq!(at("03-06 18:00"), after_the_late_receipt);
    assert_eq!(at("03-09 18:00"), after_the_late_receipt);
    // The later correction of 03-05 is read from its own time; the times before keep 65.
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
    assert_eq!(
        at("03-09 18:00"),
        after_the_late_receipt,
        "read again, after r10 is here"
    );
    // r2 (the past, no publication) is shown at no time at all.
    for text in ["02-28 00:00", "03-02 18:00", "03-10 18:00", "03-31 00:00"] {
        assert!(!at(text).contains_key(&day("02-26")), "{text}");
    }
}

/// Buy when the level of the decision day is shown and is at least 105; pass when it is
/// shown and lower; no judgement when it is not shown (section 3 of the comment).
fn judge(shown: &BTreeMap<i64, f64>, period: &str) -> &'static str {
    match shown.get(&day(period)) {
        Some(tonnes) if *tonnes >= 105.0 => "buy",
        Some(_) => "pass",
        None => "none",
    }
}

/// Judged at each decision with what was shown then, and read again after everything is
/// here (as of that decision), the judgements are the same. Judged with the latest of
/// everything received (the look-ahead the rule keeps out), the table's last column says
/// which decisions would change: the first four, all of them (the comment of 旧番号 1502 says
/// "3 of 4" in its prose, a miscount: its own table rows show T4 too, 65 read then, 110 now).
#[test]
fn a_judgement_stays_what_it_was_when_corrections_and_late_receipts_come_after() {
    let decisions = [
        ("03-02 18:00", "03-02", "pass"),
        ("03-03 18:00", "03-03", "none"),
        ("03-04 18:00", "03-04", "none"),
        ("03-05 18:00", "03-05", "pass"),
        ("03-06 18:00", "03-06", "none"),
    ];
    // Judged then: what the relation showed with the receipts up to the decision only.
    let then = |text: &str, period: &str| {
        let upto: Vec<Vec<DeclaredRow>> = receipts()
            .into_iter()
            .filter(|rows| rows[0].fetched_at <= jst(text))
            .collect();
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        for rows in upto {
            let mut ingest = plane.ingest().unwrap();
            ingest.add_declared(&declaration(), rows).unwrap();
            ingest.publish().unwrap();
        }
        let view = plane.open_view().unwrap();
        judge(&shown(&view, jst(text)), period)
    };
    let (_kept, view) = stored();
    let everything = shown(&view, jst("12-31 00:00"));
    let with_the_latest = ["buy", "buy", "pass", "buy", "none"];
    for ((text, period, judgement), latest) in decisions.into_iter().zip(with_the_latest) {
        assert_eq!(then(text, period), judgement, "{text}, as it was judged");
        assert_eq!(
            judge(&shown(&view, jst(text)), period),
            judgement,
            "{text}, read again with everything here"
        );
        assert_eq!(
            judge(&everything, period),
            latest,
            "{text}, judged with the latest"
        );
    }
}
