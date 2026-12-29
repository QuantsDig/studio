//! What the Service makes of a declared dataset and of the rows a provider answers (旧番号 1502), fixed
//! as one table: `tests/golden/provider_data_verdicts.json`.
//!
//! The kit's checks (`examples/provider-mock/conformance.py`, `examples/provider-series/pit_check.py`)
//! say "the Service would not use this" or "the Service would refuse this round" for a provider
//! the person is writing, before the provider meets the Service. They may say it only where the
//! Service says it. So the Service's own verdicts are written down once, here, and both sides
//! read the same table: this test runs every case of it through the Service's own functions
//! (`declaration`, `data::datasets`, `data::page`), and `examples/provider-mock/service_verdicts_test.py`
//! runs the same cases through the checks of the kit. A change of the Service that moves a verdict
//! fails here, and the table is changed together with the checks.
//!
//! Synthetic values only; nothing is stored and no provider is started.

use std::path::Path;

use qrp_provider::data::{self, Kind};
use qrp_provider::history::Storable;
use serde_json::{Value, json};

use super::{ENTITY_KINDS, declaration};

fn table() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/provider_data_verdicts.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The verdict of the Service on one dataset entry of `spec.data`: `used`, a not-used code, or
/// `ignored` when the entry is not a dataset at all.
fn declared(case: &Value) -> String {
    let mut data = case["data"].clone();
    data["datasets"] = json!([case["dataset"].clone()]);
    let spec = json!({"data": data});
    match data::datasets(&spec).first() {
        None => "ignored".to_owned(),
        Some(dataset) => match declaration(case["provider"].as_str().unwrap(), dataset) {
            Ok(_) => "used".to_owned(),
            Err(not_used) => not_used.code.to_owned(),
        },
    }
}

fn texts(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect()
}

#[test]
fn the_lists_the_table_repeats_are_the_services_own() {
    let table = table();
    assert_eq!(texts(&table["entity_kinds"]), ENTITY_KINDS);
    let builtin: Vec<&str> = qrp_data::BUILTIN_SOURCES.iter().map(|s| s.id).collect();
    assert_eq!(texts(&table["builtin_sources"]), builtin);
    // The reserved columns are the ones the declaration refuses as a field's name: each one is
    // refused, and a name next to it is not.
    for column in texts(&table["reserved_columns"]) {
        let case = json!({"provider": "mock", "data": {"access": "GRANTED"}, "dataset": {
            "id": "a.b", "shape": "series", "entity": {"kind": "custom"},
            "period": {"kind": "date"}, "fields": [{"name": column, "type": "decimal"}]}});
        assert_eq!(declared(&case), "NAME_NOT_USED", "{column}");
        let next = json!({"provider": "mock", "data": {"access": "GRANTED"}, "dataset": {
            "id": "a.b", "shape": "series", "entity": {"kind": "custom"},
            "period": {"kind": "date"}, "fields": [{"name": format!("{column}_2"), "type": "decimal"}]}});
        assert_eq!(declared(&next), "used", "{column}_2");
    }
}

#[test]
fn every_declaration_of_the_table_gets_the_verdict_the_service_gives() {
    let table = table();
    let cases = table["declarations"].as_array().unwrap();
    assert!(cases.len() >= 100, "{}", cases.len());
    let mut names = std::collections::BTreeSet::new();
    for case in cases {
        let name = case["case"].as_str().unwrap();
        assert!(names.insert(name), "the case {name} is twice in the table");
        assert_eq!(
            declared(case),
            case["verdict"].as_str().unwrap(),
            "the declaration case {name}"
        );
    }
}

fn kind_of(name: &str) -> Kind {
    Kind::parse(name).unwrap()
}

#[test]
fn every_answer_of_the_table_gets_the_verdict_the_service_gives() {
    let table = table();
    let cases = table["rows"].as_array().unwrap();
    assert!(cases.len() >= 100, "{}", cases.len());
    let mut names = std::collections::BTreeSet::new();
    for case in cases {
        let name = case["case"].as_str().unwrap();
        assert!(names.insert(name), "the case {name} is twice in the table");
        let dated = case["dated"].as_bool().unwrap();
        let fields: Vec<(&str, Kind)> = case["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap(),
                    kind_of(pair[1].as_str().unwrap()),
                )
            })
            .collect();
        let bound = |at: &Value| {
            at.as_str()
                .map(|text| (if dated { data::day } else { data::micros })(text).expect(name))
        };
        let asked = match case["asked"].as_array() {
            Some(pair) => (bound(&pair[0]), bound(&pair[1])),
            None => (None, None),
        };
        let verdict = match data::page(&case["answer"], dated, &fields, asked) {
            Ok(_) => "ok",
            Err(_) => "bad",
        };
        assert_eq!(
            verdict,
            case["verdict"].as_str().unwrap(),
            "the answer case {name}"
        );
    }
}

#[test]
fn every_terms_case_of_the_table_gets_the_reading_the_service_gives() {
    let table = table();
    let cases = table["storable"].as_array().unwrap();
    assert!(cases.len() >= 15, "{}", cases.len());
    for case in cases {
        let name = case["case"].as_str().unwrap();
        let mut entry = json!({"id": "a.b", "shape": "series"});
        let mut data = json!({"access": "GRANTED"});
        let mut spec = json!({});
        for (key, target) in [
            ("entry_terms", &mut entry),
            ("data_terms", &mut data),
            ("spec_terms", &mut spec),
        ] {
            if let Some(terms) = case.get(key) {
                target["terms"] = terms.clone();
            }
        }
        data["datasets"] = json!([entry]);
        spec["data"] = data;
        let read = match &data::datasets(&spec)[0].storable {
            Storable::Yes => "YES".to_owned(),
            Storable::Conditional(_) => "CONDITIONAL".to_owned(),
            Storable::No(value) => format!("NO:{value}"),
        };
        assert_eq!(
            read,
            case["verdict"].as_str().unwrap(),
            "the terms case {name}"
        );
    }
}
