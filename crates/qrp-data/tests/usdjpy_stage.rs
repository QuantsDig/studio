//! The staging of the USD/JPY rate (`Ingest::add_boj_usdjpy`) writes the same files, byte for byte, whatever
//! the way its rows come in (the 日本銀行 answer read by the Data Plane, or the rows already read:
//! `Ingest::stage_usdjpy`), and the same as it wrote before the two were told apart.

use std::fs;
use std::path::{Path, PathBuf};

use qrp_data::{DataPlane, Date, Error, Rejection, boj_usdjpy};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};

type Rows = Vec<(Date, Option<f64>)>;

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// One call of the fetch: the days the source answers (`null` for a day without a value), the range asked
/// for, and the rows that are staged out of them.
struct Call {
    survey: Vec<(&'static str, Option<f64>)>,
    from: &'static str,
    to: &'static str,
    staged: Vec<(&'static str, Option<f64>)>,
}

/// The calls, one per year, in the order the fetch makes them: a holiday (null) in the middle, days before
/// the range asked for and the nulls after the last value (not staged), a day received again with another
/// value, and an earlier year late.
fn calls() -> Vec<Call> {
    vec![
        Call {
            survey: vec![
                ("2024-01-04", Some(144.5)),
                ("2024-01-05", None),
                ("2024-01-08", Some(145.0)),
                ("2024-01-09", None),
                ("2024-01-10", None),
            ],
            from: "2024-01-01",
            to: "2024-01-31",
            staged: vec![
                ("2024-01-04", Some(144.5)),
                ("2024-01-05", None),
                ("2024-01-08", Some(145.0)),
            ],
        },
        Call {
            survey: vec![
                ("2023-12-29", Some(141.0)),
                ("2024-01-08", Some(145.5)),
                ("2024-01-09", Some(146.25)),
                ("2024-01-10", None),
            ],
            from: "2024-01-05",
            to: "2024-01-31",
            staged: vec![("2024-01-08", Some(145.5)), ("2024-01-09", Some(146.25))],
        },
        Call {
            survey: vec![("2023-12-28", Some(142.5)), ("2023-12-29", Some(141.0))],
            from: "2023-12-01",
            to: "2023-12-31",
            staged: vec![("2023-12-28", Some(142.5)), ("2023-12-29", Some(141.0))],
        },
    ]
}

/// A 日本銀行 `getDataCode` answer that states these days.
fn answer(survey: &[(&str, Option<f64>)]) -> Vec<u8> {
    let dates: Vec<Value> = survey
        .iter()
        .map(|(d, _)| json!(d.replace('-', "").parse::<u64>().unwrap()))
        .collect();
    let values: Vec<Value> = survey.iter().map(|(_, v)| json!(v)).collect();
    json!({
        "STATUS": 200, "NEXTPOSITION": null,
        "RESULTSET": [{"SERIES_CODE": "FXERD04", "VALUES": {"SURVEY_DATES": dates, "VALUES": values}}]
    })
    .to_string()
    .into_bytes()
}

fn rows(staged: &[(&str, Option<f64>)]) -> Rows {
    staged.iter().map(|(d, v)| (day(d), *v)).collect()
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
/// (the commit before `stage_usdjpy`).
const WRITTEN_BEFORE: &str = "97d30358cbb662a81cde3c3f15e3ec41b087921edc2be66e021f0c5acc4a5b05";

#[test]
fn the_answers_of_the_source_stage_the_files_they_staged_before() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    for call in calls() {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_boj_usdjpy(&answer(&call.survey), day(call.from), day(call.to))
            .unwrap();
        ingest.publish().unwrap();
    }
    assert_eq!(fingerprint(dir.path()), WRITTEN_BEFORE);
}

#[test]
fn the_answer_of_the_source_is_read_into_the_rows_that_are_staged() {
    for call in calls() {
        assert_eq!(
            boj_usdjpy(&answer(&call.survey), day(call.from), day(call.to)).unwrap(),
            rows(&call.staged)
        );
    }
}

#[test]
fn rows_already_read_stage_the_same_files_as_the_answer_they_were_read_from() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    for call in calls() {
        let mut ingest = plane.ingest().unwrap();
        ingest.stage_usdjpy(rows(&call.staged)).unwrap();
        ingest.publish().unwrap();
    }
    assert_eq!(fingerprint(dir.path()), WRITTEN_BEFORE);
}

#[test]
fn the_order_the_rows_come_in_does_not_change_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    for call in calls() {
        let mut backwards = rows(&call.staged);
        backwards.reverse();
        let mut ingest = plane.ingest().unwrap();
        ingest.stage_usdjpy(backwards).unwrap();
        ingest.publish().unwrap();
    }
    assert_eq!(fingerprint(dir.path()), WRITTEN_BEFORE);
}

#[test]
fn rows_the_data_plane_refuses_are_refused_as_the_answer_is_and_nothing_is_staged() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    let good = rows(&calls()[0].staged);
    let refused = |rows: Rows| {
        let mut ingest = plane.ingest().unwrap();
        let error = ingest.stage_usdjpy(rows).unwrap_err();
        // What was staged before is not staged: the publish has nothing to add.
        assert!(matches!(
            ingest.publish().unwrap(),
            qrp_data::Publication::Unchanged
        ));
        error
    };
    // A day stated once.
    let mut twice = good.clone();
    twice.push(good[0]);
    assert!(matches!(
        refused(twice),
        Error::Rejected(Rejection::BojInvalidResponse)
    ));
    // A value above 0 and a number.
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut changed = good.clone();
        changed[0].1 = Some(bad);
        assert!(
            matches!(
                refused(changed),
                Error::Rejected(Rejection::BojInvalidResponse)
            ),
            "{bad}"
        );
    }
    // No row is not refused: there is nothing to stage, as an answer that states no day in the range.
    let mut ingest = plane.ingest().unwrap();
    ingest.stage_usdjpy(Vec::new()).unwrap();
    assert!(matches!(
        ingest.publish().unwrap(),
        qrp_data::Publication::Unchanged
    ));
}

/// What the answer of the 日本銀行 and the rows already read are both refused for, with the same code.
#[test]
fn a_value_the_answer_is_refused_for_is_refused_in_rows_already_read_with_the_same_code() {
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    let (from, to) = (day("2024-01-01"), day("2024-12-31"));
    let cases: [Vec<(&str, Option<f64>)>; 3] = [
        vec![("2024-01-04", Some(0.0))],
        vec![("2024-01-04", Some(-1.0))],
        vec![("2024-01-04", Some(144.0)), ("2024-01-04", Some(145.0))],
    ];
    for survey in cases {
        let mut ingest = plane.ingest().unwrap();
        let error = ingest
            .add_boj_usdjpy(&answer(&survey), from, to)
            .unwrap_err();
        assert!(
            matches!(&error, Error::Rejected(Rejection::BojInvalidResponse)),
            "{error:?}"
        );
        let error = ingest.stage_usdjpy(rows(&survey)).unwrap_err();
        assert!(
            matches!(&error, Error::Rejected(Rejection::BojInvalidResponse)),
            "{error:?}"
        );
        assert!(matches!(
            ingest.publish().unwrap(),
            qrp_data::Publication::Unchanged
        ));
    }
}
