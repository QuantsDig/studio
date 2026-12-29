//! What a run read of the series providers declared (`import alt`, docs/spec/dsl.md §3), for the
//! record of the run (旧番号 1502 G5): the result, the history line and the held result carry
//! `data_series`, one entry per series the query's Strategy reads, so that a value that was
//! rewritten later can be told from the one the run was computed with.
//!
//! The view number of a run does not give the data back (a view that nothing reads is
//! collected), so each entry says what the relation held in that view: how many rows, the
//! latest time one was received and its receipt number, and a fingerprint of the files that
//! hold them (written once, never changed; a relation is only added to). The limit on the age
//! of the row the line allows (`max_age`) is there, with how many days of the sessions up to the
//! last price (instrument-days for a series read for each instrument) it left without a value
//! (`stale_days`; none with no limit), so that a series that was late or stopped is not read as
//! one that was kept up. A series read by
//! `by jp_code` also says how its entities were taken for instruments, so that none is left
//! out without a word. Nothing is stored for it: it is read from the view the run used, and
//! a query that reads no such series has no `data_series` (its record is as it was).

use serde_json::Value;

use qrp_data::View;

/// The `data_series` of a run of `query` over `view`; `None` when the query's Strategy reads
/// no series a provider declared.
pub(crate) fn of_query(view: &View, query: &Value) -> Option<Value> {
    let mut texts = Vec::new();
    strings(query, &mut texts);
    qrp_dsl::data_series_of(view, &texts)
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(all) => all.iter().for_each(|one| strings(one, out)),
        Value::Object(map) => map.values().for_each(|one| strings(one, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrp_data::{
        Availability, DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
        PeriodKind,
    };
    use serde_json::json;

    const SCRIPT: &str = "import primary jquants.equity.daily as c\nimport alt mock.visits.v1 by jp_code max_age none as v\nimport alt mock.mood.v1 key X max_age none as m\nentry(v.n > 0 & m.n > 0)";

    fn declaration(dataset: &str, entity: &str) -> Declaration {
        Declaration {
            provider: "mock".to_owned(),
            dataset: dataset.split('.').next().unwrap().to_owned(),
            schema_version: 1,
            entity: entity.to_owned(),
            period: PeriodKind::Date,
            fields: vec![DeclaredField {
                name: "n".to_owned(),
                kind: FieldKind::Integer,
                unit: None,
            }],
            availability: Availability::Instant,
            sealed: false,
        }
    }

    fn row(entity: &str, fetched: i64, batch: u64, value: i64) -> DeclaredRow {
        DeclaredRow {
            entity: entity.to_owned(),
            period: 20_500,
            period_end: None,
            published_at: Some(fetched),
            fetched_at: fetched,
            batch,
            usable_from: Some(fetched),
            fields: vec![Some(FieldValue::Integer(value))],
        }
    }

    fn publish(plane: &DataPlane, relation: &str, entity: &str, rows: Vec<DeclaredRow>) {
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_declared(&declaration(relation, entity), rows)
            .unwrap();
        ingest.publish().unwrap();
    }

    /// A run that reads declared series says what each held in its view; what a later receipt
    /// changed is told by the fingerprint, the row count and the latest receipt; a query that
    /// reads none has nothing (its record stays as it was).
    #[test]
    fn a_run_says_what_the_series_it_read_held() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let at = 1_760_000_000_000_000;
        publish(
            &plane,
            "visits.d1",
            "instrument",
            vec![
                row("7203", at, 1, 3),
                row("72031", at, 1, 3),
                row("ZZ", at, 1, 3),
            ],
        );
        publish(&plane, "mood.d1", "custom", vec![row("X", at, 1, 3)]);
        let query = json!({"kind": "instruments", "strategy": {"definition": {"script": SCRIPT}}});
        let view = plane.open_view().unwrap();
        let first = of_query(&view, &query).unwrap();
        let list = first.as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["relation"], "mock.visits.v1");
        assert_eq!(list[0]["read"], json!({"by": "jp_code"}));
        assert_eq!(list[0]["rows"], 3);
        assert_eq!(
            list[0]["keys"],
            json!({"entities": 3, "unmappable": 2, "ambiguous": 0, "mapped": 0})
        );
        assert_eq!(list[1]["read"], json!({"key": "X"}));
        assert_eq!(list[1]["rows"], 1);
        assert_eq!(list[1]["last_fetched_at"], "2025-10-09T08:53:20Z");
        // A row received later (one that says something new) changes what a run says it read.
        publish(
            &plane,
            "mood.d1",
            "custom",
            vec![row("X", at + 3_600_000_000, 2, 4)],
        );
        let second = of_query(&plane.open_view().unwrap(), &query).unwrap();
        assert_eq!(second[0], first[0], "the other series is the same");
        assert_ne!(second[1]["fingerprint"], first[1]["fingerprint"]);
        assert_eq!(second[1]["rows"], 2);
        assert_eq!(second[1]["last_batch"], 2);
        assert_eq!(second[1]["last_fetched_at"], "2025-10-09T09:53:20Z");
        // A query without a line of the kind has none, and a relation the view lacks says so.
        let plain = json!({"strategy": {"definition": {"script": "import primary jquants.equity.daily as c\nentry(c.close > 1)"}}});
        assert_eq!(of_query(&view, &plain), None);
        let missing = json!({"script": "import alt mock.none.v1 max_age none as q\nq.n"});
        assert_eq!(of_query(&view, &missing).unwrap()[0]["held"], json!(false));
    }

    /// A key is counted once however many files hold rows of it (the files are cut by the month
    /// the rows became readable in), as an entity and as one that is no code.
    #[test]
    fn a_key_with_rows_in_several_files_is_counted_once() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let at = 1_760_000_000_000_000;
        let month = 40 * 86_400_000_000;
        publish(
            &plane,
            "visits.d1",
            "instrument",
            vec![row("7203", at, 1, 3), row("ZZ", at, 1, 3)],
        );
        publish(
            &plane,
            "visits.d1",
            "instrument",
            vec![row("7203", at + month, 2, 4), row("ZZ", at + month, 2, 4)],
        );
        let query = json!({"kind": "instruments", "strategy": {"definition": {"script": SCRIPT}}});
        let view = plane.open_view().unwrap();
        let held = of_query(&view, &query).unwrap()[0].clone();
        assert_eq!(held["files"], 2, "{held}");
        assert_eq!(held["rows"], 4);
        assert_eq!(
            held["keys"],
            json!({"entities": 2, "unmappable": 1, "ambiguous": 0, "mapped": 0})
        );
    }

    /// What the rows say of their times: the rows a decision may read before this machine
    /// received them (the past, read from its publication), the rows that state a publication
    /// time. A row that is held (no publication) is neither read before it was received nor
    /// states one. Nothing here is stored: it is counted from the columns the rows have.
    #[test]
    fn the_record_counts_the_rows_readable_before_they_were_received() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let at = 1_760_000_000_000_000;
        let day = 86_400_000_000;
        let ordinary = row("X", at, 1, 3);
        let mut past = row("X", at, 1, 4);
        past.period = 20_499;
        past.published_at = Some(at - day);
        past.usable_from = Some(at - day);
        let mut held = row("X", at, 1, 5);
        held.period = 20_498;
        held.published_at = None;
        held.usable_from = None;
        publish(&plane, "mood.d1", "custom", vec![ordinary, past, held]);
        let query = json!({"script": "import alt mock.mood.v1 key X max_age none as m\nm.n"});
        let entry = of_query(&plane.open_view().unwrap(), &query).unwrap()[0].clone();
        assert_eq!(entry["rows"], 3, "{entry}");
        assert_eq!(entry["rows_readable_before_received"], 1, "{entry}");
        assert_eq!(entry["rows_with_published_at"], 2, "{entry}");
        // No prices in this view, so no day is counted.
        assert!(entry.get("days_read_from_rows_received_later").is_none());
    }
}
