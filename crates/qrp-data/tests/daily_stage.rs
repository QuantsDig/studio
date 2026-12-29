//! The staging of the daily bars (`Ingest::add_daily_bars`) writes the same files, byte for byte, whatever
//! the way its rows come in (the J-Quants answer read by the Data Plane, or the rows already read:
//! `Ingest::stage_daily`), and the same as it wrote before the two were told apart.

use std::fs;
use std::path::{Path, PathBuf};

use qrp_data::{Bar, DailyRecord, DataPlane, Date, Error, Rejection};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};

fn row(date: &str, code: &str, ohlc: Option<[f64; 4]>, factor: Option<f64>) -> Value {
    let [o, h, l, c] = ohlc.map_or([Value::Null, Value::Null, Value::Null, Value::Null], |p| {
        p.map(|x| json!(x))
    });
    json!({
        "Date": date, "Code": code, "O": o, "H": h, "L": l, "C": c,
        "UL": "0", "LL": "0", "Vo": ohlc.map(|_| 1000.0), "Va": ohlc.map(|_| 250_000.0),
        "AdjFactor": factor, "AdjO": null, "AdjH": null, "AdjL": null, "AdjC": null, "AdjVo": null,
    })
}

fn body(rows: Vec<Value>) -> Vec<u8> {
    json!({ "data": rows }).to_string().into_bytes()
}

/// The answers, one per session, in the order they are received: a new instrument in the middle, a null
/// price row, a null and a split factor, a session received again with other values, one earlier session late.
fn answers() -> Vec<Vec<u8>> {
    let p = |x: f64| Some([x, x + 10.0, x - 10.0, x + 5.0]);
    vec![
        body(vec![
            row("2024-04-24", "72030", p(100.0), Some(1.0)),
            row("2024-04-24", "67580", p(200.0), Some(1.0)),
        ]),
        body(vec![
            row("2024-04-25", "72030", p(101.0), Some(1.0)),
            row("2024-04-25", "67580", None, None),
            row("2024-04-25", "13010", p(300.0), Some(1.0)),
        ]),
        body(vec![
            row("2024-04-26", "72030", p(55.0), Some(0.5)),
            row("2024-04-26", "67580", p(202.0), Some(1.0)),
            row("2024-04-26", "13010", p(301.0), Some(1.0)),
            row("2024-04-26", "99841", p(50.0), Some(1.0)),
        ]),
        // Received again with other values (and a factor that was null).
        body(vec![
            row("2024-04-25", "72030", p(102.0), Some(1.0)),
            row("2024-04-25", "67580", p(203.0), Some(1.0)),
            row("2024-04-25", "13010", p(300.0), Some(1.0)),
        ]),
        // An earlier session, late.
        body(vec![row("2024-04-23", "72030", p(99.0), Some(1.0))]),
    ]
}

/// SHA-256 over the relative path and the bytes of every file under `root` that the staging writes: the
/// files of the relations and of the views, but not the manifest's times and identifiers (the lineage of a
/// plane is random).
fn fingerprint(root: &Path) -> String {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                out.push(path.strip_prefix(root).unwrap().to_owned());
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    let mut context = Context::new(&SHA256);
    let mut named = Vec::new();
    for file in &files {
        let name = file.to_string_lossy().replace('\\', "/");
        let mut bytes = fs::read(root.join(file)).unwrap();
        if name.contains("/views/") {
            // The lineage is the plane's own random identifier.
            let mut view: Value = serde_json::from_slice(&bytes).unwrap();
            view.as_object_mut().unwrap().remove("lineage");
            bytes = serde_json::to_vec(&view).unwrap();
        }
        let one = ring::digest::digest(&SHA256, &bytes);
        named.push(format!(
            "{name} {:02x}{:02x}{:02x}",
            one.as_ref()[0],
            one.as_ref()[1],
            one.as_ref()[2]
        ));
        context.update(name.as_bytes());
        context.update(&[0]);
        context.update(&bytes);
    }
    let _ = named;
    context
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What the staging of these answers wrote when it was one function that read the answer and staged it
/// (the commit before `stage_daily`).
const WRITTEN_BEFORE: &str = "ee0649bbafe3ba3e47b680b4ba34954ba1107e674bbe093585132a7d34b24b02";

/// The rows of an answer, read as a source other than the one the Data Plane reads would hand them over.
fn records_of(answer: &[u8]) -> Vec<DailyRecord> {
    let answer: Value = serde_json::from_slice(answer).unwrap();
    answer["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let code = row["Code"].as_str().unwrap();
            let number = |key: &str| row[key].as_f64();
            DailyRecord {
                instrument_id: if code.ends_with('0') {
                    format!("JP_{}", &code[..4])
                } else {
                    format!("JP_{code}")
                },
                date: Date::parse(row["Date"].as_str().unwrap()).unwrap(),
                ohlc: match (number("O"), number("H"), number("L"), number("C")) {
                    (Some(open), Some(high), Some(low), Some(close)) => Some(Bar {
                        open,
                        high,
                        low,
                        close,
                        volume: number("Vo"),
                        turnover: number("Va"),
                    }),
                    _ => None,
                },
                adjustment_factor: number("AdjFactor"),
            }
        })
        .collect()
}

#[test]
fn the_answers_of_a_source_stage_the_files_they_staged_before() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    for answer in answers() {
        let mut ingest = plane.ingest().unwrap();
        ingest.add_daily_bars(&answer).unwrap();
        ingest.publish().unwrap();
    }
    assert_eq!(fingerprint(dir.path()), WRITTEN_BEFORE);
}

#[test]
fn rows_already_read_stage_the_same_files_as_the_answer_they_were_read_from() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    for answer in answers() {
        let mut ingest = plane.ingest().unwrap();
        ingest.stage_daily(records_of(&answer)).unwrap();
        ingest.publish().unwrap();
    }
    assert_eq!(fingerprint(dir.path()), WRITTEN_BEFORE);
}

#[test]
fn rows_the_data_plane_refuses_are_refused_as_the_answer_is_and_nothing_is_staged() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    let good = records_of(&answers()[0]);
    let refused = |records: Vec<DailyRecord>| {
        let mut ingest = plane.ingest().unwrap();
        let error = ingest.stage_daily(records).unwrap_err();
        // What was staged before is not staged: the publish has nothing to add.
        assert!(matches!(
            ingest.publish().unwrap(),
            qrp_data::Publication::Unchanged
        ));
        error
    };
    // One row for an instrument and a day.
    let mut twice = good.clone();
    twice.push(good[0].clone());
    assert!(matches!(
        refused(twice),
        Error::Rejected(Rejection::JquantsInvalidResponse)
    ));
    // At least one priced row.
    let unpriced = good
        .iter()
        .cloned()
        .map(|record| DailyRecord {
            ohlc: None,
            ..record
        })
        .collect();
    assert!(matches!(
        refused(unpriced),
        Error::Rejected(Rejection::JquantsDailyNotAvailable)
    ));
    assert!(matches!(
        refused(Vec::new()),
        Error::Rejected(Rejection::JquantsDailyNotAvailable)
    ));
}

/// What the answer of J-Quants and the rows already read are both refused for, with the same code, and
/// nothing is staged by either.
#[test]
fn a_value_the_answer_is_refused_for_is_refused_in_rows_already_read_with_the_same_code() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    let p = Some([100.0, 110.0, 90.0, 105.0]);
    type Change = Box<dyn Fn(&mut DailyRecord)>;
    let cases: Vec<(&str, Value, Change)> = vec![
        (
            "JQUANTS_INVALID_VOLUME",
            json!({"Vo": -1.0}),
            Box::new(|r| r.ohlc.as_mut().unwrap().volume = Some(-1.0)),
        ),
        (
            "JQUANTS_INVALID_TURNOVER",
            json!({"Va": -1.0}),
            Box::new(|r| r.ohlc.as_mut().unwrap().turnover = Some(-1.0)),
        ),
        (
            "JQUANTS_INVALID_ADJUSTMENT_FACTOR",
            json!({"AdjFactor": 0.0}),
            Box::new(|r| r.adjustment_factor = Some(0.0)),
        ),
        (
            "JQUANTS_INVALID_ADJUSTMENT_FACTOR",
            json!({"AdjFactor": -0.5}),
            Box::new(|r| r.adjustment_factor = Some(-0.5)),
        ),
        (
            "JQUANTS_INVALID_INSTRUMENT_CODE",
            json!({"Code": "7203"}),
            Box::new(|r| r.instrument_id = "7203".into()),
        ),
        (
            "JQUANTS_INVALID_INSTRUMENT_CODE",
            json!({"Code": "72o30"}),
            Box::new(|r| r.instrument_id = "JP_72o3".into()),
        ),
    ];
    for (code, patch, change) in cases {
        let mut row = row("2024-04-24", "72030", p, Some(1.0));
        for (key, value) in patch.as_object().unwrap() {
            row[key] = value.clone();
        }
        let answer = body(vec![row]);
        let mut ingest = plane.ingest().unwrap();
        let error = ingest.add_daily_bars(&answer).unwrap_err();
        assert!(
            matches!(&error, Error::Rejected(r) if r.code() == code),
            "{code}: {error:?}"
        );
        let mut record = records_of(&body(vec![self::row("2024-04-24", "72030", p, Some(1.0))]));
        change(&mut record[0]);
        let error = ingest.stage_daily(record).unwrap_err();
        assert!(
            matches!(&error, Error::Rejected(r) if r.code() == code),
            "{code}: {error:?}"
        );
        assert!(matches!(
            ingest.publish().unwrap(),
            qrp_data::Publication::Unchanged
        ));
    }
    // Numbers that are not numbers cannot be written in an answer: only rows already read can hold them.
    for (code, change) in [
        (
            "JQUANTS_INVALID_PRICE",
            Box::new(|r: &mut DailyRecord| r.ohlc.as_mut().unwrap().high = f64::NAN) as Change,
        ),
        (
            "JQUANTS_INVALID_PRICE",
            Box::new(|r| r.ohlc.as_mut().unwrap().close = f64::INFINITY),
        ),
        (
            "JQUANTS_INVALID_VOLUME",
            Box::new(|r| r.ohlc.as_mut().unwrap().volume = Some(f64::NAN)),
        ),
        (
            "JQUANTS_INVALID_TURNOVER",
            Box::new(|r| r.ohlc.as_mut().unwrap().turnover = Some(f64::INFINITY)),
        ),
        (
            "JQUANTS_INVALID_ADJUSTMENT_FACTOR",
            Box::new(|r| r.adjustment_factor = Some(f64::NAN)),
        ),
        (
            "JQUANTS_INVALID_ADJUSTMENT_FACTOR",
            Box::new(|r| r.adjustment_factor = Some(f64::INFINITY)),
        ),
    ] {
        let mut record = records_of(&body(vec![row("2024-04-24", "72030", p, Some(1.0))]));
        change(&mut record[0]);
        let mut ingest = plane.ingest().unwrap();
        let error = ingest.stage_daily(record).unwrap_err();
        assert!(
            matches!(&error, Error::Rejected(r) if r.code() == code),
            "{code}: {error:?}"
        );
        assert!(matches!(
            ingest.publish().unwrap(),
            qrp_data::Publication::Unchanged
        ));
    }
}
