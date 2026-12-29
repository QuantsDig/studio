//! `series_catalog` and `series_rows` over declared relations of the Data Plane: a relation a
//! provider declared, and the copy of a series file (`quantsdig move-series`). Synthetic
//! values only.

use qrp_data::{
    Availability, DataPlane, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind, PolicyRates, RatesKnown, View,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const DAY: i64 = 86_400_000_000;

fn declaration() -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "retail.footfall.d1".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
        period: PeriodKind::Date,
        fields: vec![
            DeclaredField {
                name: "visits".to_owned(),
                kind: FieldKind::Decimal,
                unit: Some("count".to_owned()),
            },
            DeclaredField {
                name: "open".to_owned(),
                kind: FieldKind::Flag,
                unit: None,
            },
        ],
        availability: Availability::NextDay,
        sealed: false,
    }
}

/// Day 10 told as 100, then again as 110 two days later; day 11 told on day 12; day 12
/// received with no time of publication (held: never readable).
fn rows() -> Vec<DeclaredRow> {
    let row =
        |entity: &str, period: i64, usable: Option<i64>, visits: f64, batch: u64| DeclaredRow {
            entity: entity.to_owned(),
            period,
            period_end: None,
            published_at: usable,
            fetched_at: 20 * DAY + batch as i64,
            batch,
            usable_from: usable,
            fields: vec![
                Some(FieldValue::Decimal(visits)),
                Some(FieldValue::Flag(true)),
            ],
        };
    vec![
        row("7203", 10, Some(11 * DAY), 100.0, 1),
        row("7203", 10, Some(13 * DAY + 3_600_000_000), 110.0, 2),
        row("7203", 11, Some(12 * DAY), 200.0, 1),
        row("7203", 12, None, 300.0, 1),
        row("6758", 10, Some(11 * DAY), 9.0, 1),
    ]
}

fn world() -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest.add_declared(&declaration(), rows()).unwrap();
    ingest.publish().unwrap();
    let mut rates = PolicyRates::default();
    rates
        .import(
            "date,currency,percent\n2024-01-10,USD,5.5\n2024-03-20,USD,5.25\n",
            RatesKnown::NextDay,
        )
        .unwrap();
    rates.write(root.path()).unwrap();
    qrp_data::sync_series(&plane, root.path(), 30 * DAY, false).unwrap();
    (root, plane.open_view().unwrap())
}

fn run(view: &View, query: Value) -> Value {
    qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap()
}

fn visits(result: &Value) -> Vec<(String, f64)> {
    result["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["period"].as_str().unwrap().to_owned(),
                row["values"]["visits"].as_f64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn the_catalog_says_what_each_relation_holds() {
    let (_root, view) = world();
    let catalog = run(&view, json!({"kind": "series_catalog"}));
    let relations = catalog["relations"].as_array().unwrap();
    let names: Vec<&str> = relations
        .iter()
        .map(|relation| relation["relation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["bis.policy_rate.v1", "mock.retail.footfall.d1.v1"]);
    let footfall = &relations[1];
    assert_eq!(footfall["rows"], 5);
    assert_eq!(
        (
            &footfall["entity"],
            &footfall["period"],
            &footfall["availability"],
            &footfall["sealed"]
        ),
        (
            &json!("instrument"),
            &json!("date"),
            &json!("next_day"),
            &json!(false)
        )
    );
    assert_eq!(
        footfall["fields"],
        json!([{"name": "visits", "type": "decimal", "unit": "count"},
               {"name": "open", "type": "boolean", "unit": null}])
    );
    assert_eq!(relations[0]["availability"], "instant");
}

#[test]
fn rows_are_read_as_stored_or_as_they_were_readable_at_an_instant() {
    let (_root, view) = world();
    let base =
        json!({"kind": "series_rows", "relation": "mock.retail.footfall.d1.v1", "entity": "7203"});
    // As stored: every row, the one told again and the held one among them.
    let stored = run(&view, base.clone());
    assert_eq!(
        (&stored["total"], &stored["truncated"]),
        (&json!(4), &json!(false))
    );
    let mut told = visits(&stored);
    told.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        told,
        [
            ("1970-01-11".to_owned(), 100.0),
            ("1970-01-11".to_owned(), 110.0),
            ("1970-01-12".to_owned(), 200.0),
            ("1970-01-13".to_owned(), 300.0),
        ]
    );
    let held = stored["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["period"] == "1970-01-13")
        .unwrap();
    assert_eq!(held["usable_from"], Value::Null);
    assert_eq!(held["values"]["open"], true);

    // At an instant: the last row of each period readable by then, by period.
    let at = |as_of: &str| {
        let mut query = base.clone();
        query["as_of"] = json!(as_of);
        visits(&run(&view, query))
    };
    assert!(at("1970-01-11").is_empty());
    assert_eq!(at("1970-01-12"), [("1970-01-11".to_owned(), 100.0)]);
    assert_eq!(
        at("1970-01-14T00:59:59Z"),
        [
            ("1970-01-11".to_owned(), 100.0),
            ("1970-01-12".to_owned(), 200.0)
        ]
    );
    assert_eq!(
        at("1970-01-14T01:00:00Z"),
        [
            ("1970-01-11".to_owned(), 110.0),
            ("1970-01-12".to_owned(), 200.0)
        ]
    );
    // The held row is never readable.
    assert_eq!(at("2030-01-01").len(), 2);

    // The days of the periods, the order and the limit.
    let mut query = base.clone();
    query["from"] = json!("1970-01-12");
    query["to"] = json!("1970-01-12");
    assert_eq!(
        visits(&run(&view, query)),
        [("1970-01-12".to_owned(), 200.0)]
    );
    let mut query = base.clone();
    query["as_of"] = json!("2030-01-01");
    query["order"] = json!("desc");
    query["limit"] = json!(1);
    let newest = run(&view, query);
    assert_eq!(visits(&newest), [("1970-01-12".to_owned(), 200.0)]);
    assert_eq!(
        (&newest["total"], &newest["truncated"]),
        (&json!(2), &json!(true))
    );

    // Another entity, an entity with no rows, a relation that is not there.
    let mut other = base.clone();
    other["entity"] = json!("6758");
    assert_eq!(visits(&run(&view, other)), [("1970-01-11".to_owned(), 9.0)]);
    let mut none = base.clone();
    none["entity"] = json!("0000");
    assert_eq!(run(&view, none)["total"], 0);
    let mut missing = base;
    missing["relation"] = json!("mock.nothing.v1");
    let error = qrp_qql::series::run(&view, &qrp_qql::series::compile(&missing).unwrap());
    assert_eq!(error.unwrap_err().code, "QQL_SERIES_NOT_FOUND");
}

#[test]
fn the_copy_of_a_series_file_is_read_like_any_relation() {
    let (_root, view) = world();
    let result = run(
        &view,
        json!({"kind": "series_rows", "relation": "bis.policy_rate.v1", "entity": "USD",
               "as_of": "2024-02-01"}),
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["period"], "2024-01-10");
    assert_eq!(rows[0]["usable_from"], "2024-01-11T00:00:00Z");
    assert_eq!(rows[0]["values"]["percent"], 5.5);
}
