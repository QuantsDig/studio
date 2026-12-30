//! `instruments` (the screen's per-instrument check and "run through all instruments") over a
//! series a provider declared (`import alt … by jp_code`, docs/spec/dsl.md §3): each instrument is
//! decided by the series of its own code, in the run and in the trace of one instrument alone.
//! Made-up values only.

#[path = "../../qrp-strategy/tests/common/mod.rs"]
mod common;

use common::*;
use qrp_data::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind, View,
};
use qrp_qql::QqlError;
use qrp_qql::instruments::{compile, run_with, trace};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::script::{lift, lower};
use serde_json::{Value, json};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;

fn declaration() -> Declaration {
    Declaration {
        provider: "mock".to_owned(),
        dataset: "fishing.catch.d1".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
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

/// A row of the entity `entity`, readable from 17:30 JST of 2024-06-10.
fn named(entity: &str, tonnes: f64) -> DeclaredRow {
    let at = i64::from(day("2024-06-10").0) * DAY + 8 * HOUR + 30 * 60_000_000;
    DeclaredRow {
        entity: entity.to_owned(),
        period: i64::from(day("2024-06-10").0),
        period_end: None,
        published_at: Some(at),
        fetched_at: at,
        batch: 1,
        usable_from: Some(at),
        fields: vec![Some(FieldValue::Decimal(tonnes))],
    }
}

/// 1301 is high under its 5-character name, 1304 high under its 4-character name, 1302 low (under
/// its 4-character name), 1303 high under both of its names (read by nobody: which of the two is
/// meant is not told). So an instrument that is bought is found by either name, and the ones that
/// are not bought are not for want of a name that cannot be found.
fn world() -> (tempfile::TempDir, View, String, String) {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for code in ["13010", "13020", "13030", "13040"] {
        for k in 0..w.sessions.len() {
            w.bar(code, k, 10.0, 10.0);
        }
        w.classify_in(code, "0111");
    }
    w.declared(
        declaration(),
        vec![
            named("13010", 150.0),
            named("1302", 10.0),
            named("1303", 150.0),
            named("13030", 150.0),
            named("1304", 150.0),
        ],
    );
    let (from, to) = (
        w.sessions[0].to_string(),
        w.sessions[w.sessions.len() - 1].to_string(),
    );
    let (root, view) = w.open();
    (root, view, from, to)
}

fn resolve(_strategy: &Value) -> Result<Resolved, QqlError> {
    let mut d = definition(
        "if(s.close > 0, digital_score(f.catch_t, 100, 100000), 0)",
        "s.close < 0",
        0.5,
    );
    d.declarations =
        format!("{IMPORT}\nimport alt mock.fishing.catch.d1.v1 by jp_code max_age none as f");
    let script = lift(&d);
    Ok(Resolved {
        source: json!({"script": script}),
        definition: lower(&script).unwrap().definition(),
    })
}

fn query(from: &str, to: &str) -> Value {
    json!({
        "kind": "instruments",
        "strategy": {"id": "alt", "version": 1},
        "period": {"from": from, "to": to},
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
        "top": 100,
    })
}

#[test]
fn the_run_through_all_instruments_decides_each_by_the_series_of_its_own_code() {
    let (_root, mut view, from, to) = world();
    let instruments = compile(&query(&from, &to), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let result = run_with(
        &mut view,
        &instruments,
        &scratch.path().join("run"),
        &|stage| compile(stage, &resolve),
    )
    .unwrap();
    let traded: Vec<String> = result["worst"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["instrument_id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(traded, ["JP_1301", "JP_1304"], "{result}");
}

#[test]
fn the_trace_of_one_instrument_alone_reads_the_series_of_its_own_code() {
    let (_root, mut view, from, to) = world();
    let instruments = compile(&query(&from, &to), &resolve).unwrap();
    let mut trades = |id: &str| {
        trace(&mut view, &instruments, id).unwrap()["trades"]
            .as_array()
            .unwrap()
            .len()
    };
    assert!(trades("JP_1301") > 0);
    // High under the 4-character name alone: that name is found too.
    assert!(trades("JP_1304") > 0);
    // The one that reads low, and the one with rows under both of its names, are traced (they are
    // known instruments) and buy nothing.
    assert_eq!(trades("JP_1302"), 0);
    assert_eq!(trades("JP_1303"), 0);
}
