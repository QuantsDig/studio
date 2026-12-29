//! Providers written by hand against an older QRP are frozen here as files, and the client of today
//! is run against them as they are (docs/spec/provider.md §0; the decision of 2026-12-26: a change of
//! the client or of the collector does not ask a provider's author to change a line of theirs).
//!
//! `tests/frozen/2026-12-26/` holds the sample providers of that day, copied byte for byte and
//! named in `SHA256SUMS`: the series provider (daily data only, `data.read`), the template (accounts
//! only, no data) and the mock (quotes and ticks as well). They are NOT the files under `examples/`:
//! a later change to the template or to an example does not change these, and a change to one of
//! these files fails the first test. A newer sample goes into a new dated folder beside it; this one
//! is not edited.
//!
//! The same file is started with the protocol range of its declaration cut down to `0.1` and to `0.2`
//! (the declaration, not the file, is what a person changes), and what the client takes from it is
//! what is asserted: the version negotiated, the defaults of what the provider did not say, the data
//! read, the account reads, the ticks. Where a test below fails, the client of today has changed what
//! an old provider meets; decide that on purpose (and say so in the notes of the change), do not edit
//! the expectation to make it pass. Synthetic values only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use qrp_provider::data::{self, Kind};
use qrp_provider::{Manifest, Options, Session, SessionError, Version};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "../../qrp-cli/tests/python_tools/mod.rs"]
mod python_tools;

fn frozen() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frozen/2026-12-26")
}

fn options() -> Options {
    Options {
        stage: 1,
        handshake_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        close_grace: Duration::from_millis(500),
        ..Options::default()
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The declaration a person writes: the frozen `provider.json` where there is one (its `command` is
/// the place on their machine, replaced by the file here), with the highest protocol it declares cut
/// down to `max`.
fn manifest(provider: &str, script: &str, max: &str) -> Manifest {
    let dir = frozen().join(provider);
    let file = dir.join("provider.json");
    let mut text: Value = if file.is_file() {
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    } else {
        // The mock was declared in the tests that started it, not by a file.
        json!({"name": "mock", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.2"}})
    };
    text["protocol"]["max"] = json!(max);
    text["command"] = json!(python_tools::command(&[dir.join(script).to_str().unwrap()]));
    Manifest::parse(text.to_string().as_bytes(), &dir)
        .unwrap()
        .manifest
}

fn open(provider: &str, script: &str, max: &str) -> Session {
    Session::open(
        &manifest(provider, script, max),
        &BTreeMap::new(),
        &options(),
    )
    .map_err(|failure| failure.error)
    .unwrap()
}

const PROVIDERS: [(&str, &str, &str); 3] = [
    ("series", "provider.py", "my-series-provider"),
    ("template", "provider.py", "my-provider"),
    ("mock", "mock_provider.py", "mock"),
];

/// The bytes are the ones recorded, and nothing sits in the folder that the record does not name.
#[test]
fn the_frozen_files_are_the_bytes_that_were_recorded() {
    let sums = std::fs::read_to_string(frozen().join("SHA256SUMS")).unwrap();
    let mut named = Vec::new();
    for line in sums.lines().filter(|line| !line.trim().is_empty()) {
        let (digest, name) = line.split_once("  ").expect("`<sha256>  <path>`");
        let bytes = std::fs::read(frozen().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let found: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            found, digest,
            "{name} is frozen: it was changed (put a changed sample in a new dated folder)"
        );
        named.push(name.to_owned());
    }
    let mut present = Vec::new();
    for sub in std::fs::read_dir(frozen()).unwrap() {
        let sub = sub.unwrap().path();
        if sub.is_dir() {
            for file in std::fs::read_dir(&sub).unwrap() {
                let name = file.unwrap().file_name().into_string().unwrap();
                present.push(format!(
                    "{}/{name}",
                    sub.file_name().unwrap().to_str().unwrap()
                ));
            }
        }
    }
    present.sort();
    named.sort();
    assert_eq!(
        present, named,
        "SHA256SUMS names every file, and only those"
    );
}

/// The version the client and the provider agree on is the highest both speak, and a provider that
/// declares `0.1` at most is not taken up at `0.2`. The same file, the declaration cut down.
#[test]
fn each_frozen_provider_is_taken_up_at_the_top_of_the_range_it_declares() {
    for (provider, script, name) in PROVIDERS {
        for (max, minor) in [("0.1", 1), ("0.2", 2)] {
            let session = open(provider, script, max);
            let hello = session.hello();
            assert_eq!(
                hello.protocol,
                Version::new(0, minor),
                "{provider} at {max}"
            );
            assert_eq!(hello.provider_name, name);
            assert!(
                !hello.epoch.is_empty(),
                "{provider}: the epoch of the hello"
            );
            let spec = session.spec();
            // What the client reads of every provider before it lets it do anything.
            assert_eq!(spec["kind"], "external", "{provider}");
            assert_eq!(spec["provider"]["name"], name, "{provider}");
            assert!(spec["features"].is_object(), "{provider}");
        }
    }
}

/// A provider whose range does not meet the client's is refused, as `PROTOCOL_MISMATCH`, and not
/// started as another version. The range the client speaks is `0.1` to `0.2` (`SUPPORTED`).
#[test]
fn a_range_that_does_not_meet_the_clients_is_refused_as_a_protocol_mismatch() {
    let dir = frozen().join("series");
    let mut text: Value =
        serde_json::from_slice(&std::fs::read(dir.join("provider.json")).unwrap()).unwrap();
    text["protocol"] = json!({"min": "0.3", "max": "0.4"});
    text["command"] = json!(python_tools::command(&[dir
        .join("provider.py")
        .to_str()
        .unwrap()]));
    let manifest = Manifest::parse(text.to_string().as_bytes(), &dir)
        .unwrap()
        .manifest;
    let failure = Session::open(&manifest, &BTreeMap::new(), &options())
        .map(|_| ())
        .unwrap_err();
    assert!(
        matches!(failure.error, SessionError::ProtocolMismatch { .. }),
        "{:?}",
        failure.error
    );
}

/// The series provider: daily data only. What it does not say, the client does not make up (the
/// defaults of provider.md §3.4), and the rows it gives are read to the end by the cursor.
#[test]
fn the_frozen_series_provider_is_read_as_a_daily_series() {
    for max in ["0.1", "0.2"] {
        let session = open("series", "provider.py", max);
        let declared = data::datasets(&session.spec());
        assert_eq!(declared.len(), 1);
        let series = &declared[0];
        assert_eq!(
            (
                series.id.as_str(),
                series.shape.as_str(),
                series.schema_version
            ),
            ("catch.d1", "series", 1)
        );
        assert_eq!(series.access.as_deref(), Some("GRANTED"));
        // Stamped (it gives the time each row was published) and daily; the availability it
        // declares is `instant`, which the client reads as given.
        assert!(series.stamped && series.daily && !series.sealed());
        assert_eq!(series.availability, "instant");
        let kinds: Vec<(&str, Kind)> = series
            .fields
            .iter()
            .map(|field| (field.name.as_str(), Kind::parse(&field.kind).unwrap()))
            .collect();
        assert_eq!(kinds, [("catch_t", Kind::Decimal)]);

        let (mut cursor, mut rows) = (None::<String>, Vec::new());
        loop {
            let mut params = json!({"dataset": series.id});
            if let Some(cursor) = &cursor {
                params["cursor"] = json!(cursor);
            }
            let answer = session.call("data.read", &params).unwrap();
            let page = data::page(&answer, true, &kinds, (None, None)).unwrap();
            rows.extend(page.rows);
            cursor = page.next_cursor;
            if page.complete {
                break;
            }
        }
        // The ten lines of `story.json` (one is a repeated statement the provider still gives; it
        // is the intake that does not add it).
        assert_eq!(rows.len(), 10, "at {max}");
        assert!(rows.iter().filter(|row| row.published_at.is_none()).count() == 1);
        // A name it did not declare is refused by it, and the session goes on.
        let refused = session
            .call("data.read", &json!({"dataset": "no.such.dataset"}))
            .unwrap_err();
        assert!(
            format!("{refused:?}").contains("NOT_SUPPORTED"),
            "{refused:?}"
        );
        assert!(session.call("ping", &json!({})).is_ok());
    }
}

/// The template: accounts only, read only. Nothing about data is declared and none is asked.
#[test]
fn the_frozen_template_is_read_as_an_account_provider_without_data() {
    for max in ["0.1", "0.2"] {
        let session = open("template", "provider.py", max);
        assert!(session.spec().get("data").is_none());
        assert!(data::datasets(&session.spec()).is_empty());
        let accounts = session.call("accounts.list", &json!({})).unwrap();
        let account = accounts["accounts"][0]["account"].clone();
        let balance = session
            .call("account.balance", &json!({"account": account}))
            .unwrap();
        assert_eq!(balance["balances"][0]["cash"], "0");
        let refused = session.call("orders.place", &json!({})).unwrap_err();
        assert!(
            format!("{refused:?}").contains("READ_ONLY_STAGE"),
            "{refused:?}"
        );
    }
}

/// The mock: quotes and ticks. Granted what it declares, denied what it only reserves, numbered by
/// `seq`; a number it skips is a hole and a new epoch a break.
#[test]
fn the_frozen_mock_streams_numbered_ticks_and_a_skip_or_a_new_epoch_is_noticed() {
    let session = open("mock", "mock_provider.py", "0.2");
    let wanted = |topic: &str| json!({"topic": topic, "keys": ["USD_JPY"]});
    let answer = session
        .call(
            "subscribe",
            &json!({"topics": [wanted("market.quote"), wanted("market.ticks"), {"topic": "market.depth"}]}),
        )
        .unwrap();
    assert_eq!(answer["granted"].as_array().unwrap().len(), 2, "{answer}");
    assert_eq!(answer["denied"][0]["topic"], "market.depth", "{answer}");
    let emit = |count: u64| {
        session
            .call("x-mock.tick", &json!({"count": count}))
            .unwrap();
        let mut events = Vec::new();
        until("the ticks", || {
            events.extend(session.take_events());
            events.len() as u64 >= 2 * count
        });
        events
    };
    let first = emit(3);
    assert!(!session.take_stale());
    assert_eq!(
        first.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(first[0].event, "market.quote");
    assert_eq!(first[1].event, "market.ticks");
    session
        .call("x-mock.scenario", &json!({"name": "skip_seq"}))
        .unwrap();
    emit(1);
    assert!(session.take_stale());
    assert_eq!(session.counters().seq_holes, 1);
    session
        .call("x-mock.scenario", &json!({"name": "new_epoch"}))
        .unwrap();
    until("the new epoch", || {
        let _ = session.take_events();
        session.take_stale()
    });
}
