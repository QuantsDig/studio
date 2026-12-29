//! What the client of today does about the optional things a provider of 2026-12-26 never declared
//! (docs/spec/provider.md §0.1, §4: a method needs the `features` it names; the decision of
//! 2026-12-26: a change of the client does not ask a provider's author to change a line of theirs).
//! The providers are the frozen files of `frozen_providers.rs`, as they are.
//!
//! For every optional thing the client has, three things hold of a provider that does not declare it:
//!   (a) the client does not send it on its own: what a session sends by itself is `hello`, `spec`,
//!       `ping` and `shutdown`, and a call that asks for something is the caller's (the table of what a
//!       caller asks for is `OPTIONAL` below, one row for each);
//!   (b) sent all the same, it is refused by the provider as an error the client reads (not a timeout,
//!       not a cut connection), nothing is done, and the session goes on;
//!   (c) the client reads that one thing as absent and the rest of the provider as it is.
//! A thing the client does not have yet (start/stop of a stream, a replay, a limit on how many are
//! started at once) is not in the table: the row comes with the change that adds it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qrp_provider::{CallError, Manifest, Options, Session, SessionError, data, history};
use serde_json::{Value, json};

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

/// The manifest of a frozen provider with the range `min`..`max`, started through `tee.py` that
/// writes down the methods the client sends (into `log`).
fn manifest(provider: &str, script: &str, min: &str, max: &str, log: &Path) -> Manifest {
    let dir = frozen().join(provider);
    let file = dir.join("provider.json");
    let mut text: Value = if file.is_file() {
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    } else {
        json!({"name": "mock", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.2"}})
    };
    text["protocol"] = json!({"min": min, "max": max});
    let tee = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/tee.py");
    let mut words: Vec<String> = vec![tee.to_str().unwrap().into(), log.to_str().unwrap().into()];
    words.extend(python_tools::interpreter().iter().cloned());
    words.push(dir.join(script).to_str().unwrap().into());
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    text["command"] = json!(python_tools::command(&words));
    Manifest::parse(text.to_string().as_bytes(), &dir)
        .unwrap()
        .manifest
}

fn open(provider: &str, script: &str, max: &str, log: &Path) -> Session {
    Session::open(
        &manifest(provider, script, "0.1", max, log),
        &BTreeMap::new(),
        &options(),
    )
    .map_err(|failure| failure.error)
    .unwrap()
}

fn methods_sent(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Every optional method the client has (provider.md §4, "要る機能"), with a call that is
/// well-formed enough to reach the method. The methods the client does not have yet are not here.
const OPTIONAL: [&str; 14] = [
    "accounts.list",
    "account.balance",
    "account.positions",
    "orders.list",
    "fills.list",
    "orders.place",
    "orders.cancel",
    "orders.amend",
    "subscribe",
    "market.snapshot",
    "market.history",
    "data.datasets",
    "data.read",
    "x-undeclared",
];

/// What each frozen provider declares (hand-written from its `spec`, not read from it, so that the
/// table says what is meant). `answers`: declared and answers `{}`. `needs_params`: declared, and
/// a call needs real parameters (covered by `frozen_providers.rs`).
struct Declared {
    provider: &'static str,
    script: &'static str,
    answers: &'static [&'static str],
    needs_params: &'static [&'static str],
    /// What the client reads from `spec`: (data sets, history data sets, events).
    reads: (usize, usize, bool),
}

const READ: [&str; 5] = [
    "accounts.list",
    "account.balance",
    "account.positions",
    "orders.list",
    "fills.list",
];

const TABLE: [Declared; 3] = [
    Declared {
        provider: "series",
        script: "provider.py",
        answers: &READ,
        needs_params: &["data.read"],
        reads: (1, 0, false),
    },
    Declared {
        provider: "template",
        script: "provider.py",
        answers: &READ,
        needs_params: &[],
        reads: (0, 0, false),
    },
    Declared {
        provider: "mock",
        script: "mock_provider.py",
        answers: &READ,
        needs_params: &[
            "orders.place",
            "orders.cancel",
            "subscribe",
            "market.history",
        ],
        reads: (2, 1, true),
    },
];

/// (a) What a session sends by itself, and what keeping it alive and refreshing the declaration
/// sends, is `hello`, `spec`, `ping`, `shutdown`: no optional method, whatever the version taken up.
/// (The `Manager` does no more than that; `manager.rs` tests it.)
#[test]
fn the_client_sends_no_optional_method_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    for row in &TABLE {
        for max in ["0.1", "0.2"] {
            let log = dir.path().join(format!("{}-{max}.log", row.provider));
            let session = open(row.provider, row.script, max, &log);
            session.call("ping", &json!({})).unwrap();
            session.refresh_spec().unwrap();
            session.close();
            assert_eq!(
                methods_sent(&log),
                ["hello", "spec", "ping", "spec", "shutdown"],
                "{} {max}",
                row.provider
            );
        }
    }
}

/// (b) and (c). A method the provider does not declare, sent all the same, is answered with an
/// error the client reads (`METHOD_NOT_FOUND`, `NOT_SUPPORTED` or `READ_ONLY_STAGE`, none of them
/// retried), not a timeout and not a cut connection; nothing is placed; and the declared methods
/// answer after it, in the same session, as before. What the client reads from `spec` has only
/// the one thing missing that the provider never declared.
#[test]
fn an_undeclared_optional_method_is_refused_and_only_that_one_reads_as_absent() {
    let dir = tempfile::tempdir().unwrap();
    for row in &TABLE {
        for max in ["0.1", "0.2"] {
            let log = dir.path().join(format!("{}-{max}.log", row.provider));
            let session = open(row.provider, row.script, max, &log);
            let name = format!("{} {max}", row.provider);
            let before = session.call("orders.list", &json!({})).unwrap()["orders"].clone();

            let mut refused = 0;
            for method in OPTIONAL {
                if row.answers.contains(&method) || row.needs_params.contains(&method) {
                    continue;
                }
                // `subscribe` with a topic: the frozen series and template providers answer
                // INTERNAL (a thing of their own, they never heard of it); still an error the client
                // reads, nothing granted.
                let params = json!({"topics": ["market.ticks"]});
                match session.call(method, &params) {
                    Err(CallError::Provider(e)) => {
                        assert!(!e.retryable, "{name} {method}: {e:?}");
                        assert!(
                            [
                                "METHOD_NOT_FOUND",
                                "NOT_SUPPORTED",
                                "READ_ONLY_STAGE",
                                "INTERNAL"
                            ]
                            .contains(&e.code.as_str()),
                            "{name} {method}: {e:?}"
                        );
                        refused += 1;
                    }
                    other => panic!("{name} {method}: {other:?}"),
                }
                // The session goes on, and a declared method answers as before.
                assert!(session.closed().is_none(), "{name} {method}");
                assert_eq!(
                    session.call("orders.list", &json!({})).unwrap()["orders"],
                    before,
                    "{name} {method}"
                );
                session.call("account.balance", &json!({})).unwrap();
            }
            assert_eq!(
                refused,
                OPTIONAL.len() - row.answers.len() - row.needs_params.len(),
                "{name}"
            );
            for method in row.answers {
                session
                    .call(method, &json!({}))
                    .unwrap_or_else(|e| panic!("{name} {method}: {e}"));
            }
            session.call("ping", &json!({})).unwrap();
            session.refresh_spec().unwrap();

            let spec = session.spec();
            assert_eq!(
                (
                    data::datasets(&spec).len(),
                    history::datasets(&spec).len(),
                    spec["features"].get("events").is_some()
                ),
                row.reads,
                "{name}"
            );
            // Declared features are exactly those the provider says; nothing is made up for it.
            let features: Vec<&str> = spec["features"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            for method in OPTIONAL {
                let declared = features.contains(&method);
                let expected = row.answers.contains(&method)
                    || (row.provider == "mock"
                        && ["orders.place", "orders.cancel"].contains(&method));
                assert_eq!(declared, expected, "{name} {method}: {features:?}");
            }
            session.close();
        }
    }
}

/// A range that does not meet the client's `0.1`..`0.2` is refused before the provider is started,
/// in these words (they are what the user reads in the status of the provider), whichever side of
/// the range the provider is on.
#[test]
fn a_range_that_does_not_meet_the_clients_is_refused_in_fixed_words_before_any_start() {
    let dir = tempfile::tempdir().unwrap();
    for (min, max) in [("0.3", "0.4"), ("0.0", "0.0")] {
        let log = dir.path().join(format!("{min}.log"));
        let failure = Session::open(
            &manifest("series", "provider.py", min, max, &log),
            &BTreeMap::new(),
            &options(),
        )
        .map(|_| ())
        .unwrap_err();
        assert!(
            matches!(failure.error, SessionError::ProtocolMismatch { .. }),
            "{:?}",
            failure.error
        );
        assert_eq!(
            failure.error.to_string(),
            format!("protocol mismatch: QuantsDig 0.1-0.2, provider {min}-{max}")
        );
        assert!(!log.exists(), "the provider was started: {min}-{max}");
    }
}
