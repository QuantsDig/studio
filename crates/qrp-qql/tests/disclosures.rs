//! The timely disclosures of the issuers (`jquants.disclosures.v1`, docs/spec/data.md §4.27)
//! as the daily fetch would add them, read back with `series_rows` at an instant (`as_of`,
//! qql.md §2.13): what a decision could read is what it could read, whatever is added
//! afterwards. The source's answers are made up (no value of a contract's data is kept), and
//! the form of the real answer is not confirmed.

use std::sync::Arc;

use qrp_data::sealed::{FileKeys, install};
use qrp_data::{DISCLOSURES_RELATION, DataPlane, Date, Intake, Publication};
use serde_json::{Value, json};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
const ISSUER: &str = "JP_9999";

/// The keys of the sealing, kept once for the tests of this file (they run side by side).
fn keys() {
    static KEYS: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        install(Arc::new(FileKeys::new(dir.path())));
        dir
    });
}

/// A UTC instant: `date` at `hour`:00.
fn at(date: &str, hour: i64) -> i64 {
    i64::from(Date::parse(date).unwrap().0) * DAY + hour * HOUR
}

/// One answer of the list (made up). `DiscTime` is JST.
fn answer(rows: &[Value]) -> Vec<u8> {
    json!({"data": rows}).to_string().into_bytes()
}

fn disclosure(number: &str, date: &str, time: Option<&str>, title: &str, status: Value) -> Value {
    json!({"DiscNo": number, "Code": "99990", "Name": "Made-up Co.", "DiscDate": date,
           "DiscTime": time, "Title": title, "DiscStatus": status, "RevNo": null,
           "DiscItems": ["A1"], "Docs": ["g"]})
}

/// A disclosure as read: its number, status and title.
type Read = (String, String, String);

/// The disclosures an instant could read, in the order read.
fn readable(plane: &DataPlane, as_of: &str) -> Vec<Read> {
    let view = plane.open_view().unwrap();
    let query = json!({"kind": "series_rows", "relation": DISCLOSURES_RELATION,
                       "entity": ISSUER, "as_of": as_of});
    let answer: Value =
        qrp_qql::series::run(&view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let text = |name: &str| row["values"][name].as_str().unwrap().to_owned();
            (text("disc_no"), text("status"), text("title"))
        })
        .collect()
}

fn row(number: &str, status: &str, title: &str) -> Read {
    (number.to_owned(), status.to_owned(), title.to_owned())
}

#[test]
fn what_a_decision_could_read_stays_what_it_could_read_as_disclosures_are_added() {
    keys();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());

    // The relation holds paid data: it is not kept while the sealing is off.
    let first = answer(&[disclosure(
        "20300425000001",
        "2030-04-25",
        Some("14:30"),
        "Statement",
        Value::Null,
    )]);
    let mut ingest = plane.ingest().unwrap();
    let refused = ingest.add_disclosures(&first, at("2030-04-26", 0), Intake::Daily);
    assert_eq!(
        refused
            .err()
            .map(|e| e.to_string())
            .as_deref()
            .map(|s| s.contains("SEALING_OFF")),
        Some(true)
    );
    drop(ingest);
    plane.seal(true).unwrap();

    // The runs, each the daily fetch of one day (a day's answer at its fetch time), and what
    // the instants asked about afterwards read.
    let runs: Vec<(&str, i64, Vec<u8>)> = vec![
        // 04-26 00:00Z: the statement of 04-25 14:30 JST (05:30Z) reaches this machine a day
        // late, with a forecast revision of the same minute (two disclosures of one issuer
        // in one minute) and one the source gives no time for.
        (
            "2030-04-26",
            0,
            answer(&[
                disclosure(
                    "20300425000001",
                    "2030-04-25",
                    Some("14:30"),
                    "Statement",
                    Value::Null,
                ),
                disclosure(
                    "20300425000002",
                    "2030-04-25",
                    Some("14:30"),
                    "Forecast",
                    Value::Null,
                ),
                disclosure("20300425000003", "2030-04-25", None, "Notice", Value::Null),
            ]),
        ),
        // 04-30 09:00Z: the statement is revised under its number; the forecast is deleted.
        (
            "2030-04-30",
            9,
            answer(&[
                disclosure(
                    "20300425000001",
                    "2030-04-25",
                    Some("14:30"),
                    "Statement (revised)",
                    json!("revision"),
                ),
                disclosure(
                    "20300425000002",
                    "2030-04-25",
                    Some("14:30"),
                    "Forecast",
                    json!("delete"),
                ),
            ]),
        ),
        // 05-08 09:00Z: a new one of the day, made at 15:00 JST (06:00Z).
        (
            "2030-05-08",
            9,
            answer(&[disclosure(
                "20300508000001",
                "2030-05-08",
                Some("15:00"),
                "Buyback",
                Value::Null,
            )]),
        ),
    ];
    let new = |n: &str, t: &str| row(n, "new", t);
    let asked: Vec<(&str, Vec<Read>)> = vec![
        // The statement was made public at 05:30Z on 04-25 and not on this machine before
        // 04-26 00:00Z: nothing can be read before.
        ("2030-04-25T23:59:59Z", vec![]),
        // From the fetch: the two of the minute (in the order of their keys) and, readable only
        // from the fetch, the notice (its time is not given, so it stands at the start of its
        // day, JST: first).
        (
            "2030-04-26T00:00:00Z",
            vec![
                new("20300425000003", "Notice"),
                new("20300425000001", "Statement"),
                new("20300425000002", "Forecast"),
            ],
        ),
        (
            "2030-04-29T23:00:00Z",
            vec![
                new("20300425000003", "Notice"),
                new("20300425000001", "Statement"),
                new("20300425000002", "Forecast"),
            ],
        ),
        // From the second fetch: the revision, and the deletion as a row of its own.
        (
            "2030-04-30T09:00:00Z",
            vec![
                new("20300425000003", "Notice"),
                row("20300425000001", "revision", "Statement (revised)"),
                row("20300425000002", "delete", "Forecast"),
            ],
        ),
        (
            "2030-05-08T10:00:00Z",
            vec![
                new("20300425000003", "Notice"),
                row("20300425000001", "revision", "Statement (revised)"),
                row("20300425000002", "delete", "Forecast"),
                new("20300508000001", "Buyback"),
            ],
        ),
    ];
    let mut now = 0;
    for (date, hour, body) in &runs {
        let fetched = at(date, *hour);
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_disclosures(body, fetched, Intake::Daily)
            .unwrap();
        assert!(
            matches!(ingest.publish().unwrap(), Publication::Published { .. }),
            "{date}"
        );
        // The same answer received again adds nothing.
        let mut again = plane.ingest().unwrap();
        let staged = again
            .add_disclosures(body, fetched + HOUR, Intake::Daily)
            .unwrap();
        assert_eq!(staged.added, 0, "{date}");
        assert_eq!(again.publish().unwrap(), Publication::Unchanged, "{date}");

        // Every instant already past reads, at this run, what it read at the run that
        // passed it.
        now = fetched;
        for (as_of, expected) in &asked {
            let instant = at(&as_of[..10], as_of[11..13].parse().unwrap());
            if instant <= now {
                assert_eq!(
                    &readable(&plane, as_of),
                    expected,
                    "{as_of} at the run of {date}"
                );
            }
        }
    }
    assert!(now > 0);
    // At the end, every instant reads what it was asked for.
    for (as_of, expected) in &asked {
        assert_eq!(&readable(&plane, as_of), expected, "{as_of}");
    }

    // A past period asked for at once reads from the disclosures' own time; one without a time
    // is kept and read from nowhere. (A made-up other issuer, so that it is told apart.)
    let past = answer(&[
        json!({"DiscNo": "20290101000001", "Code": "88880", "DiscDate": "2029-01-04",
               "DiscTime": "10:00", "Title": "Old", "DiscStatus": null, "RevNo": null,
               "DiscItems": [], "Docs": []}),
        json!({"DiscNo": "20290101000002", "Code": "88880", "DiscDate": "2029-01-04",
               "DiscTime": null, "Title": "Old, no time", "DiscStatus": null, "RevNo": null,
               "DiscItems": [], "Docs": []}),
    ]);
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_disclosures(&past, at("2030-05-09", 0), Intake::History)
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let ask = |query: Value| -> Value {
        qrp_qql::series::run(&view, &qrp_qql::series::compile(&query).unwrap()).unwrap()
    };
    let base =
        json!({"kind": "series_rows", "relation": DISCLOSURES_RELATION, "entity": "JP_8888"});
    let all = ask(base.clone());
    assert_eq!(all["total"], 2, "both are kept");
    let mut read = base.clone();
    read["as_of"] = json!("2030-05-09T00:00:00Z");
    let read = ask(read);
    let titles: Vec<&str> = read["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["values"]["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Old"]);
    // Read from 01:00Z on 2029-01-04 (10:00 JST), not before.
    let mut before = base.clone();
    before["as_of"] = json!("2029-01-04T00:59:59Z");
    assert_eq!(ask(before)["rows"].as_array().unwrap().len(), 0);
    let mut after = base;
    after["as_of"] = json!("2029-01-04T01:00:00Z");
    assert_eq!(ask(after)["rows"].as_array().unwrap().len(), 1);
}

/// Two different disclosures of one issuer that would stand at one `period` (their numbers
/// differ by a whole number of 60,000,000 within one minute) are refused, not kept with one
/// hiding the other: within one answer, against what the view holds, and against what an
/// earlier call of the same ingest staged. The same disclosure again is no collision.
#[test]
fn two_disclosures_that_would_share_a_key_are_refused_and_not_kept_as_one() {
    keys();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    plane.seal(true).unwrap();
    let (a, b) = ("20300425000001", "20300485000001");
    let one = |number: &str| {
        answer(&[disclosure(
            number,
            "2030-04-25",
            Some("14:30"),
            "Statement",
            Value::Null,
        )])
    };
    let both = answer(&[
        disclosure(a, "2030-04-25", Some("14:30"), "Statement", Value::Null),
        disclosure(b, "2030-04-25", Some("14:30"), "Forecast", Value::Null),
    ]);
    let refused = |result: Result<_, qrp_data::Error>| matches!(&result, Err(e) if e.to_string().contains("DISCLOSURE_KEY_COLLISION"));
    let fetched = at("2030-04-26", 0);

    // Within one answer.
    let mut ingest = plane.ingest().unwrap();
    assert!(refused(ingest.add_disclosures(
        &both,
        fetched,
        Intake::Daily
    )));
    drop(ingest);

    // Against a row the view holds.
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_disclosures(&one(a), fetched, Intake::Daily)
        .unwrap();
    ingest.publish().unwrap();
    let mut ingest = plane.ingest().unwrap();
    assert!(refused(ingest.add_disclosures(
        &one(b),
        fetched + HOUR,
        Intake::Daily
    )));
    // The same disclosure again is none.
    ingest
        .add_disclosures(&one(a), fetched + HOUR, Intake::Daily)
        .unwrap();
    drop(ingest);

    // Against what an earlier call of the same ingest staged.
    let other = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(other.path());
    plane.seal(true).unwrap();
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_disclosures(&one(a), fetched, Intake::Daily)
        .unwrap();
    assert!(refused(ingest.add_disclosures(
        &one(b),
        fetched,
        Intake::Daily
    )));
}
