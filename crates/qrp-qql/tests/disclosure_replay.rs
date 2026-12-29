//! 決算の開示を、宣言されたrelation(data.md §4.23)に足すだけの形で持つと、「その時点の
//! 見え方」(`series_rows` の `as_of`)を、後から何度読んでも同じに再生できる、という確かめ
//!保存の形は変えず、既にある口だけを使う。値は全部合成。
//!
//! 公表日で作り直す `fins`(data.md §4.10)は、遅れて取れた開示を「開示の日」へ書き直す
//! (`tests/fins_pit.rs` in qrp-dsl)ので、「当時の判断の再現」とは別の条件になる。ここでは
//! 行を書き直さず、読める時刻 `usable_from`(公表時刻と取得時刻の遅い方)で並べる。

use qrp_data::{
    Availability, DataPlane, Date, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind, Publication,
};
use serde_json::{Value, json};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
const RELATION: &str = "mock.disclosures.v1";

fn declaration() -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "disclosures".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "eps".to_owned(),
            kind: FieldKind::Decimal,
            unit: Some("jpy".to_owned()),
        }],
        availability: Availability::Instant,
        sealed: false,
    }
}

/// A UTC instant: `date` at `hour`:00.
fn at(date: &str, hour: i64) -> i64 {
    i64::from(Date::parse(date).unwrap().0) * DAY + hour * HOUR
}

/// A statement of the year to 2024-03-31 (the period), disclosed at `published`, fetched at
/// `fetched`, readable from the later of the two (§4.23).
fn statement(published: i64, fetched: i64, eps: f64, batch: u64) -> DeclaredRow {
    DeclaredRow {
        entity: "7203".to_owned(),
        period: i64::from(Date::parse("2024-03-31").unwrap().0),
        period_end: None,
        published_at: Some(published),
        fetched_at: fetched,
        batch,
        usable_from: Some(published.max(fetched)),
        fields: vec![Some(FieldValue::Decimal(eps))],
    }
}

/// What a decision made at `as_of` could read: the eps of the year, or `None`.
fn eps_at(plane: &DataPlane, as_of: &str) -> Option<f64> {
    let view = plane.open_view().unwrap();
    let query = json!({"kind": "series_rows", "relation": RELATION, "entity": "7203",
                       "as_of": as_of});
    let answer: Value =
        qrp_qql::series::run(&view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    let rows = answer["rows"].as_array().unwrap();
    assert!(rows.len() <= 1, "{answer}");
    rows.first()
        .map(|row| row["values"]["eps"].as_f64().unwrap())
}

#[test]
fn what_was_readable_at_an_instant_is_what_every_later_view_says_of_it() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());

    // The runs, each fetching what the source gives that day (the date and hour are the
    // fetch's), and the instants asked about afterwards.
    let runs: [(&str, i64, DeclaredRow); 4] = [
        // 04-25 (Thu): the 速報 of 14:30 JST (05:30Z) is not given that day; 04-26 gives
        // it, a day late.
        (
            "2024-04-26",
            0,
            statement(at("2024-04-25", 5) + HOUR / 2, at("2024-04-26", 0), 6.0, 1),
        ),
        // 04-30: a 訂正 (a new disclosure of the same year), got on the day.
        (
            "2024-04-30",
            9,
            statement(at("2024-04-30", 4), at("2024-04-30", 9), 7.0, 2),
        ),
        // 05-08: one the source gives for that run only ...
        (
            "2024-05-08",
            9,
            statement(at("2024-05-08", 5), at("2024-05-08", 9), 99.0, 3),
        ),
        // 05-09: ... and no longer. A relation only gets rows added, so the importer has to
        // write the value that stands again as a row of its own (nothing does so today).
        (
            "2024-05-09",
            9,
            statement(at("2024-04-30", 4), at("2024-05-09", 9), 7.0, 4),
        ),
    ];
    let asked = [
        // Before the 速報 was fetched: nothing, then and for ever.
        ("2024-04-25T23:59:59Z", None),
        ("2024-04-26T00:00:00Z", Some(6.0)),
        ("2024-04-29T23:00:00Z", Some(6.0)),
        ("2024-04-30T09:00:00Z", Some(7.0)),
        // The one given for a run only: what that day's decision read.
        ("2024-05-08T10:00:00Z", Some(99.0)),
        ("2024-05-09T08:00:00Z", Some(99.0)),
        ("2024-05-09T10:00:00Z", Some(7.0)),
    ];

    // Before anything is fetched there is no relation: a decision of 04-25 reads nothing.
    for (k, (date, hour, row)) in runs.iter().enumerate() {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_declared(&declaration(), vec![row.clone()])
            .unwrap();
        assert!(matches!(
            ingest.publish().unwrap(),
            Publication::Published { .. }
        ));
        // The same answer received again adds nothing.
        let mut again = plane.ingest().unwrap();
        again
            .add_declared(&declaration(), vec![row.clone()])
            .unwrap();
        assert_eq!(again.publish().unwrap(), Publication::Unchanged, "{date}");

        // Every instant already past at this run reads what it read at the run that passed
        // it, however many rows were added since.
        let now = at(date, *hour);
        for (as_of, expected) in &asked {
            let instant = at(&as_of[..10], as_of[11..13].parse().unwrap());
            if instant <= now {
                assert_eq!(
                    eps_at(&plane, as_of),
                    *expected,
                    "{as_of} read at run {k} ({date})"
                );
            }
        }
    }
    // The last view answers all of them at once.
    for (as_of, expected) in &asked {
        assert_eq!(eps_at(&plane, as_of), *expected, "{as_of}");
    }
}
