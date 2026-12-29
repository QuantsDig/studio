//! The deliberate mistakes of a provider (旧番号 1502), run through the Service's own functions to see
//! what the Service does with each: `examples/provider-mock/mistakes_provider.py` is started with
//! `MISTAKE=<name>`, its `spec` goes through `resolve` (is the dataset used, and under what
//! code), and its `data.read` answers go through `fetch` into a Data Plane of a temporary folder
//! (is the round taken in or refused whole).
//!
//! The table of the mistakes, `tests/golden/provider_mistakes.json`, says what the Service is to
//! do and what the checks of the kit say of the same mistake; `examples/provider-mock/service_verdicts_test.py`
//! reads the same table and runs the checks. Below the HTTP entrance: the entrance's own part
//! (`Hub::data`: the code and the status of a refusal, the terms of the dataset) is tested in
//! `provider_hub`. What is not run here is the terms: `terms.storable` is read from the `spec`
//! the Service has (`resolved.dataset.storable`), and the fetch that the Hub refuses with
//! `TERMS_NOT_STORABLE` is not started.
//!
//! Synthetic values only; nothing outside a temporary folder is written.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::DataPlane;
use qrp_provider::history::Storable;
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::{Failure, Progress, Request, fetch, resolve};
use crate::python_tools;

const PROVIDER: &str = "mistakes-provider";

fn table() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/provider_mistakes.json");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["mistakes"]
        .as_array()
        .unwrap()
        .clone()
}

fn open(mistake: &str) -> Session {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-mock/mistakes_provider.py");
    let text = json!({"name": PROVIDER, "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": python_tools::command_with_env(&[("MISTAKE", mistake)],
                                                  &[script.to_str().unwrap()])});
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

/// What the Service does with the provider that makes `mistake`, in the words of the table.
fn service_does(mistake: &str) -> String {
    let session = open(mistake);
    // The id a person would ask for: the one the provider declares (the Service takes it as
    // written; `idupper` declares an id with upper-case letters).
    let id = if mistake == "idupper" {
        "Bars.D1"
    } else {
        "bars.d1"
    };
    let body = json!({"id": id});
    let resolved = match resolve(
        PROVIDER,
        &session.spec(),
        &Request::read(&body).ok().unwrap(),
    ) {
        Ok(resolved) => resolved,
        Err((_, code, _)) => return code.to_owned(),
    };
    if let Storable::No(_) = resolved.dataset.storable {
        return "TERMS_NOT_STORABLE".to_owned();
    }
    let dir = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(dir.path());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    let stored = |plane: &DataPlane| {
        plane
            .open_view()
            .ok()
            .and_then(|view| {
                view.declared(&resolved.declaration.relation())
                    .map(|d| d.rows())
            })
            .unwrap_or(0)
    };
    let mut progress = Progress::default();
    let rows = loop {
        match fetch(&session, &plane, &resolved, &progress, now) {
            Err(Failure::BadAnswer(_)) => {
                assert_eq!(
                    stored(&plane),
                    0,
                    "{mistake}: a refused round stores nothing"
                );
                return "ROUND_REFUSED".to_owned();
            }
            Err(Failure::Call(error)) => panic!("{mistake}: {error:?}"),
            Err(_) => panic!("{mistake}: the Data Plane refused"),
            Ok(batch) => {
                progress = batch.progress.unwrap();
                if batch.answer["done"] == json!(true) {
                    break batch.answer["rows"].as_u64().unwrap();
                }
            }
        }
    };
    assert!(rows > 0 && stored(&plane) > 0, "{mistake}");
    // The same dataset read again by hand, with a period asked.
    let by_hand = json!({"id": id, "period_from": "2026-03-03", "period_to": "2026-03-04"});
    let resolved = resolve(
        PROVIDER,
        &session.spec(),
        &Request::read(&by_hand).ok().unwrap(),
    )
    .ok()
    .unwrap();
    match fetch(&session, &plane, &resolved, &Progress::default(), now) {
        Err(Failure::BadAnswer(_)) => "STORED_BUT_REFUSED_WHEN_ASKED_BY_PERIOD".to_owned(),
        Ok(_) => "used".to_owned(),
        Err(_) => panic!("{mistake}: unexpected failure when asked by hand"),
    }
}

#[test]
fn the_service_does_with_each_mistake_what_the_table_says() {
    let cases = table();
    assert!(cases.len() >= 20, "{}", cases.len());
    // A provider that makes no mistake is taken in, by the ordinary fetch and by hand.
    assert_eq!(service_does("none"), "used");
    for case in cases {
        let mistake = case["mistake"].as_str().unwrap();
        assert_eq!(
            service_does(mistake),
            case["service"].as_str().unwrap(),
            "the mistake {mistake} ({})",
            case["what"].as_str().unwrap()
        );
    }
}
