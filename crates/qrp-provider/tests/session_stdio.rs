//! Session's tests with the sample providers (`examples/`, Python) as child processes over standard
//! input and output: the mock, the template, and a mock changed to look like an older provider. They
//! run on every OS (Python is found by `python_tools`; the fake providers of `session.rs`, over Unix
//! domain sockets, are `cfg(unix)`). Where no Python 3.9 or later can be started they fail
//! (docs/spec/verification.md 1.3).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use qrp_provider::{Manifest, Options, Session, Version};
use serde_json::{Value, json};

#[path = "../../qrp-cli/tests/python_tools/mod.rs"]
mod python_tools;

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn options() -> Options {
    Options {
        handshake_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        close_grace: Duration::from_millis(500),
        ..Options::default()
    }
}

#[test]
fn the_mock_provider_speaks_to_the_client_over_stdio() {
    let mock =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-mock/mock_provider.py");
    let text = json!({"name": "mock", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.1"}, "command": python_tools::command(&[mock.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    let session = Session::open(
        &manifest,
        &BTreeMap::new(),
        &Options {
            stage: 1,
            ..options()
        },
    )
    .unwrap();
    assert_eq!(session.hello().provider_name, "mock");
    let balance = session.call("account.balance", &json!({})).unwrap();
    assert!(balance["balances"].is_array(), "{balance}");

    // The series it declares outside the markets (§3.4) is read as declared, and its
    // `data.read` pages (§4.8) are followed by the cursor to the end.
    use qrp_provider::data::{self, Kind, Scalar};
    let declared = data::datasets(&session.spec());
    let series = &declared[0];
    assert_eq!(
        (series.id.as_str(), series.shape.as_str()),
        ("mock.series.d1", "series")
    );
    assert_eq!(series.access.as_deref(), Some("GRANTED"));
    assert!(series.stamped && series.daily && !series.sealed());
    let kinds: Vec<(&str, Kind)> = series
        .fields
        .iter()
        .map(|field| (field.name.as_str(), Kind::parse(&field.kind).unwrap()))
        .collect();
    assert_eq!(kinds, [("level", Kind::Decimal), ("count", Kind::Integer)]);
    let (mut cursor, mut rows, mut calls) = (None::<String>, Vec::new(), 0);
    loop {
        let mut params = json!({"dataset": series.id});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let answer = session.call("data.read", &params).unwrap();
        let page = data::page(&answer, true, &kinds, (None, None)).unwrap();
        calls += 1;
        rows.extend(page.rows);
        cursor = page.next_cursor;
        if page.complete {
            break;
        }
    }
    // 150 days of two entities, 60 days a page.
    assert_eq!((calls, rows.len()), (3, 300));
    assert_eq!(rows[0].period, data::day("2025-01-01").unwrap());
    assert_eq!(rows[0].published_at, data::micros("2025-01-02T06:00:00Z"));
    assert!(matches!(rows[0].values[0], Some(Scalar::Decimal(_))));
    // A value the source does not state is left out, not filled.
    assert_eq!(rows[0].values[1], None);
    assert!(matches!(rows[2].values[1], Some(Scalar::Integer(_))));
    // After the end the cursor gives nothing new; a period is answered inside it.
    let after = session
        .call(
            "data.read",
            &json!({"dataset": series.id, "cursor": cursor}),
        )
        .unwrap();
    assert!(
        data::page(&after, true, &kinds, (None, None))
            .unwrap()
            .rows
            .is_empty()
    );
    let asked = (data::day("2025-02-01"), data::day("2025-02-03"));
    let period = session
        .call(
            "data.read",
            &json!({"dataset": series.id, "period_from": "2025-02-01", "period_to": "2025-02-03"}),
        )
        .unwrap();
    assert_eq!(
        data::page(&period, true, &kinds, asked).unwrap().rows.len(),
        4
    );
}

/// The mock streams synthetic quotes and ticks (the provisional shapes of provider.md §7) when the
/// test asks it to (`x-mock.tick`): the same seed gives the same series, a skipped `seq` is a hole,
/// and a new epoch is a break, as the session reads them. Nothing here is a real market's value.
#[test]
fn the_mock_streams_synthetic_ticks_that_repeat_and_can_show_a_hole_and_a_new_epoch() {
    let mock =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-mock/mock_provider.py");
    let text = json!({"name": "mock", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": python_tools::command(&[mock.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    let session = Session::open(
        &manifest,
        &BTreeMap::new(),
        &Options {
            stage: 1,
            ..options()
        },
    )
    .unwrap();
    let wanted = |topic: &str| json!({"topic": topic, "keys": ["USD_JPY"]});
    let answer = session
        .call(
            "subscribe",
            &json!({"topics": [wanted("market.quote"), wanted("market.ticks"), {"topic": "market.depth"}]}),
        )
        .unwrap();
    assert_eq!(answer["granted"].as_array().unwrap().len(), 2, "{answer}");
    assert_eq!(answer["denied"][0]["topic"], "market.depth", "{answer}");

    let series = |session: &Session, count: u64| {
        let emitted = session
            .call("x-mock.tick", &json!({"count": count}))
            .unwrap();
        assert_eq!(emitted["emitted"], 2 * count, "{emitted}");
        let mut events = Vec::new();
        until("the ticks", || {
            events.extend(session.take_events());
            events.len() as u64 >= 2 * count
        });
        events
    };
    let first = series(&session, 3);
    assert!(!session.take_stale(), "no hole, no new epoch yet");
    let seqs: Vec<u64> = first.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [1, 2, 3, 4, 5, 6]);
    for pair in first.chunks(2) {
        let (quote, tick) = (&pair[0], &pair[1]);
        assert_eq!(quote.event, "market.quote");
        assert_eq!(tick.event, "market.ticks");
        assert_eq!(quote.data["symbol"], "USD_JPY");
        assert_eq!(quote.data["t"], tick.data["t"]);
        assert_eq!(quote.data["x-synthetic"], true);
        let text = |v: &Value, k: &str| v[k].as_str().unwrap().to_owned();
        let (bid, ask) = (text(&quote.data, "bid"), text(&quote.data, "ask"));
        assert!(bid.parse::<f64>().unwrap() < ask.parse::<f64>().unwrap());
        let side = text(&tick.data, "side");
        assert_eq!(
            text(&tick.data, "price"),
            if side == "BUY" { ask } else { bid }
        );
    }

    // The same seed again starts the same series from its first tick.
    session
        .call("x-mock.tick_seed", &json!({"seed": 1}))
        .unwrap();
    let again = series(&session, 3);
    let data =
        |events: &[qrp_provider::Event]| events.iter().map(|e| e.data.clone()).collect::<Vec<_>>();
    assert_eq!(data(&first), data(&again));

    // A number the provider did not use is a hole in `seq`.
    session
        .call("x-mock.scenario", &json!({"name": "skip_seq"}))
        .unwrap();
    series(&session, 1);
    assert!(session.take_stale());
    assert_eq!(session.counters().seq_holes, 1);

    // A new epoch is a break as well.
    session
        .call("x-mock.scenario", &json!({"name": "new_epoch"}))
        .unwrap();
    until("the new epoch", || {
        let _ = session.take_events();
        session.take_stale()
    });
}

/// A provider from before `data` existed (protocol 0.1 to 0.2, no `spec.data`, no `data.read`) is
/// taken up as it is: it lists no dataset, and the session never sends it `data.read` by itself.
/// The old provider is the example mock with the data declaration and its method taken away, so
/// the rest of it (the account reads) is the one the other tests use.
#[test]
fn a_provider_that_declares_no_data_lists_no_dataset_and_is_not_sent_data_read() {
    use qrp_provider::data;

    let dir = tempfile::tempdir().unwrap();
    let mock =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-mock/mock_provider.py");
    let log = dir.path().join("methods.log");
    let wrapper = dir.path().join("old_mock.py");
    std::fs::write(
        &wrapper,
        r#"import importlib.util, sys
path, log = sys.argv[1], sys.argv[2]
found = importlib.util.spec_from_file_location("old_mock", path)
mod = importlib.util.module_from_spec(found)
found.loader.exec_module(mod)
declared = mod.Mock.spec
def without_data(self):
    spec = declared(self)
    spec.pop("data", None)
    return spec
mod.Mock.spec = without_data
del mod.Mock.m_data_read
handle = mod.Mock.handle
def logged(self, message):
    with open(log, "a") as f:
        f.write(str(message.get("method")) + "\n")
    return handle(self, message)
mod.Mock.handle = logged
mod.main()
"#,
    )
    .unwrap();
    let text = json!({"name": "mock", "version": "0.2.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": python_tools::command(&[wrapper.to_str().unwrap(), mock.to_str().unwrap(), log.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    let session = Session::open(&manifest, &BTreeMap::new(), &options()).unwrap();
    // Negotiated at the top of the range both speak, and the spec carries no data.
    assert_eq!(session.hello().protocol, Version::new(0, 2));
    assert!(session.spec().get("data").is_none());
    assert!(data::datasets(&session.spec()).is_empty());
    // A call the session was not asked to make is not made: the old provider has no such method.
    let balance = session.call("account.balance", &json!({})).unwrap();
    assert!(balance["balances"].is_array(), "{balance}");
    // Asked anyway (which no layer does without a declared dataset), the old provider says so.
    let refused = session
        .call("data.read", &json!({"dataset": "mock.series.d1"}))
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("METHOD_NOT_FOUND"),
        "{refused:?}"
    );
    drop(session);
    let log = std::fs::read_to_string(&log).unwrap();
    let methods: Vec<&str> = log.lines().collect();
    // The one `data.read` in the log is the explicit call above; none came before it.
    let first = methods.iter().position(|m| *m == "data.read");
    let balance_at = methods.iter().position(|m| *m == "account.balance");
    assert!(first > balance_at, "{methods:?}");
    assert_eq!(methods.iter().filter(|m| **m == "data.read").count(), 1);
    assert_eq!(&methods[..2], ["hello", "spec"], "{methods:?}");
}

/// The template a user starts their own provider from (`examples/provider-template`) is taken
/// up by the client as it is: the handshake, the spec, and the reads of an account.
#[test]
fn the_template_provider_speaks_to_the_client_over_stdio() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/provider-template");
    let mut text: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("provider.json")).unwrap()).unwrap();
    // The declaration names a place on the user's machine: here, the file in the repository.
    text["command"] = json!(python_tools::command(&[dir
        .join("provider.py")
        .to_str()
        .unwrap()]));
    let manifest = Manifest::parse(text.to_string().as_bytes(), &dir)
        .unwrap()
        .manifest;
    let session = Session::open(&manifest, &BTreeMap::new(), &options()).unwrap();
    assert_eq!(session.hello().provider_name, "my-provider");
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

/// A provider's lines are UTF-8 whatever the machine's own encoding is (§2.1). Python opens a
/// pipe in the machine's encoding (cp932 on a Japanese Windows), so the two providers in
/// `examples/` set their own: started under another encoding, their Japanese still arrives whole.
#[test]
fn the_example_providers_speak_utf8_on_a_machine_of_another_encoding() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for (name, version, script, said) in [
        (
            "mock",
            "0.2.0",
            "provider-mock/mock_provider.py",
            "未知のメソッド",
        ),
        (
            "my-provider",
            "0.1.0",
            "provider-template/provider.py",
            "知らないメソッドです",
        ),
    ] {
        let script = examples.join(script);
        let text = json!({"name": name, "version": version, "protocol": {"min": "0.1", "max": "0.1"}, "command": python_tools::command_with_env(&[("PYTHONIOENCODING", "cp932")], &[script.to_str().unwrap()])});
        let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
            .unwrap()
            .manifest;
        let session = Session::open(&manifest, &BTreeMap::new(), &options()).unwrap();
        assert_eq!(session.hello().provider_name, name);
        let refused = session.call("no.such.method", &json!({})).unwrap_err();
        assert!(format!("{refused:?}").contains(said), "{refused:?}");
    }
}
