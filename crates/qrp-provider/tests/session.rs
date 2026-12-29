//! Session の試験。相手は、試験の中で動かす偽のプロバイダ(Unix ドメインソケット)と、見本の `mock`(標準入出力)。
//! 故障(応答の入れ替わり・時間切れ・欠番・切断・長すぎる行)を、相手の側から起こして確かめる。

// Not on Windows: the fake providers here speak over Unix domain sockets (`Conn::Uds` is `cfg(unix)`
// in the crate). The tests that start a Python provider over standard input and output are in
// `session_stdio.rs`, which runs everywhere.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use qrp_provider::session::validate_spec;
use qrp_provider::{CallError, Manifest, Options, Session, SessionError, Version};
use serde_json::{Value, json};

const SPEC: &str = r#"{"provider": {"name": "fake", "version": "1"}, "protocol": {"min": "0.1", "max": "0.1"},
    "kind": "external", "execution": "API", "features": {"account.balance": {}}}"#;

fn manifest(dir: &Path, extra: &str) -> Manifest {
    let text = format!(
        r#"{{"name": "fake", "version": "1", "protocol": {{"min": "0.1", "max": "0.1"}},
        "transport": {{"kind": "uds", "path": "{}"}} {extra}}}"#,
        dir.join("p.sock").display()
    );
    Manifest::parse(text.as_bytes(), dir).unwrap().manifest
}

fn options() -> Options {
    Options {
        handshake_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        close_grace: Duration::from_millis(500),
        ..Options::default()
    }
}

/// 偽のプロバイダ側の1接続。
struct Peer {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Peer {
    fn request(&mut self) -> Option<Value> {
        let mut line = String::new();
        (self.reader.read_line(&mut line).ok()? > 0).then(|| serde_json::from_str(&line).unwrap())
    }
    fn send(&mut self, value: Value) {
        self.send_raw(&value.to_string());
    }
    fn send_raw(&mut self, text: &str) {
        let _ = self.writer.write_all(text.as_bytes());
        let _ = self.writer.write_all(b"\n");
        let _ = self.writer.flush();
    }
    fn reply(&mut self, request: &Value, result: Value) {
        self.send(json!({"id": request["id"], "result": result}));
    }
    /// hello と spec に標準の応答をする。
    fn handshake(&mut self) {
        let hello = self.request().unwrap();
        assert_eq!(hello["method"], "hello");
        self.reply(&hello, json!({"protocol": "0.1", "provider": {"name": "fake", "version": "1"}, "epoch": "e1",
            "instance": {"id": "i-1", "started_at": "2026-11-20T00:00:00Z"}, "now": "2026-11-20T00:00:00Z"}));
        let spec = self.request().unwrap();
        assert_eq!(spec["method"], "spec");
        self.reply(&spec, serde_json::from_str(SPEC).unwrap());
    }
}

/// ソケットを待ち受け、最初の1接続を `script` に渡す。
fn serve(dir: &Path, script: impl FnOnce(Peer) + Send + 'static) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(dir.join("p.sock")).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        script(Peer {
            reader: BufReader::new(stream.try_clone().unwrap()),
            writer: stream,
        });
    })
}

fn open(dir: &Path, extra: &str) -> Result<Session, SessionError> {
    Session::open(&manifest(dir, extra), &BTreeMap::new(), &options()).map_err(|f| f.error)
}

fn open_fail(manifest: &Manifest) -> Result<Session, SessionError> {
    Session::open(manifest, &BTreeMap::new(), &options()).map_err(|f| f.error)
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_handshake_reads_the_provider_facts() {
    let dir = tempfile::tempdir().unwrap();
    let server = serve(dir.path(), |mut peer| {
        peer.handshake();
        let _ = peer.request(); // 閉じるときの shutdown
    });
    let session = open(dir.path(), "").unwrap();
    let hello = session.hello();
    assert_eq!(
        (
            hello.protocol,
            hello.provider_name.as_str(),
            hello.epoch.as_str()
        ),
        (Version::new(0, 1), "fake", "e1")
    );
    assert_eq!(hello.instance.as_ref().map(|i| i.id.as_str()), Some("i-1"));
    // 偽の時計(2026-11-20)は今の時計より前: ずれが事実として出る(符号はプロバイダ−QRP)。
    assert!(hello.clock_skew_s.is_some_and(|s| s < 0));
    assert_eq!(session.spec()["provider"]["name"], "fake");
    drop(session);
    server.join().unwrap();
}

#[test]
fn answers_in_another_order_reach_their_own_callers() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let first = peer.request().unwrap();
        let second = peer.request().unwrap();
        // 後の要求を先に答える。
        peer.reply(&second, json!({"echo": second["params"]["n"]}));
        peer.reply(&first, json!({"echo": first["params"]["n"]}));
        let _ = peer.request();
    });
    let session = std::sync::Arc::new(open(dir.path(), "").unwrap());
    let a = {
        let s = session.clone();
        thread::spawn(move || s.call("echo", &json!({"n": 1})))
    };
    thread::sleep(Duration::from_millis(100));
    let b = {
        let s = session.clone();
        thread::spawn(move || s.call("echo", &json!({"n": 2})))
    };
    assert_eq!(a.join().unwrap().unwrap(), json!({"echo": 1}));
    assert_eq!(b.join().unwrap().unwrap(), json!({"echo": 2}));
}

#[test]
fn a_timed_out_call_leaves_the_session_usable_and_the_late_answer_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let slow = peer.request().unwrap();
        let quick = peer.request().unwrap();
        peer.reply(&quick, json!("quick"));
        thread::sleep(Duration::from_millis(100));
        peer.reply(&slow, json!("late"));
        let _ = peer.request();
    });
    let session = open(dir.path(), "").unwrap();
    assert_eq!(
        session.call_with("slow", &json!({}), Duration::from_millis(50)),
        Err(CallError::Timeout)
    );
    assert_eq!(session.call("quick", &json!({})).unwrap(), json!("quick"));
    until("the late answer", || {
        session.counters().unexpected_responses == 1
    });
    assert!(session.closed().is_none());
}

#[test]
fn a_provider_error_keeps_what_the_provider_wrote() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let request = peer.request().unwrap();
        peer.send(json!({"id": request["id"], "error": {"code": "NOT_READY", "message": "m", "retryable": true, "needs_human": false}}));
        let _ = peer.request();
    });
    let session = open(dir.path(), "").unwrap();
    let Err(CallError::Provider(error)) = session.call("account.balance", &json!({})) else {
        panic!()
    };
    assert!(error.retryable && !error.needs_human && error.code == "NOT_READY");
}

#[test]
fn a_protocol_mismatch_from_the_provider_carries_its_range() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        let hello = peer.request().unwrap();
        peer.send(json!({"id": hello["id"], "error": {"code": "PROTOCOL_MISMATCH", "message": "", "retryable": false, "needs_human": true,
            "detail": {"provider": {"min": "0.3", "max": "0.4"}}}}));
    });
    let Err(SessionError::ProtocolMismatch {
        provider: Some(range),
        ..
    }) = open(dir.path(), "")
    else {
        panic!()
    };
    assert_eq!(
        (range.min, range.max),
        (Version::new(0, 3), Version::new(0, 4))
    );
}

#[test]
fn a_manifest_that_cannot_overlap_is_refused_before_anything_is_started() {
    let text = r#"{"name": "far", "version": "1", "protocol": {"min": "1.0", "max": "1.2"}, "command": ["/definitely/not/there"]}"#;
    let manifest = Manifest::parse(text.as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    // 起動に進めば Launch になる。版の不一致が先に出る。
    assert!(matches!(
        open_fail(&manifest),
        Err(SessionError::ProtocolMismatch { .. })
    ));
}

#[test]
fn a_spec_missing_what_the_spec_requires_is_refused_with_the_list() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        let hello = peer.request().unwrap();
        peer.reply(
            &hello,
            json!({"protocol": "0.1", "provider": {"name": "fake", "version": "1"}, "epoch": "e1"}),
        );
        let spec = peer.request().unwrap();
        peer.reply(
            &spec,
            json!({"provider": {"name": "fake"}, "kind": "virtual"}),
        );
        let _ = peer.request();
    });
    let Err(SessionError::SpecInvalid(list)) = open(dir.path(), "") else {
        panic!()
    };
    let joined = list.join("|");
    for field in ["protocol", "kind", "execution", "features"] {
        assert!(joined.contains(field), "{field}: {joined}");
    }
    assert!(!joined.contains("provider.name"));
    assert!(validate_spec(&serde_json::from_str(SPEC).unwrap(), Version::new(0, 1)).is_empty());
}

#[test]
fn a_skipped_seq_and_a_new_epoch_mark_the_notifications_stale() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let at = "2026-11-20T00:00:00Z";
        for (epoch, seq) in [("e1", 1), ("e1", 2), ("e1", 5), ("e2", 1), ("e2", 2)] {
            peer.send(json!({"event": "orders", "epoch": epoch, "seq": seq, "at": at, "data": {"s": seq}}));
        }
        let _ = peer.request();
    });
    let session = open(dir.path(), "").unwrap();
    let mut events = Vec::new();
    until("the events", || {
        events.extend(session.take_events());
        events.len() >= 5
    });
    assert!(session.take_stale());
    assert!(!session.take_stale(), "the flag is lowered once read");
    assert_eq!(session.counters().seq_holes, 2);
    assert_eq!(
        events
            .iter()
            .map(|e| (e.epoch.as_str(), e.seq))
            .collect::<Vec<_>>(),
        [("e1", 1), ("e1", 2), ("e1", 5), ("e2", 1), ("e2", 2)]
    );
}

#[test]
fn a_full_queue_drops_the_oldest_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        for seq in 1..=10 {
            peer.send(json!({"event": "fills", "epoch": "e1", "seq": seq, "at": "2026-11-20T00:00:00Z", "data": {}}));
        }
        let _ = peer.request();
    });
    let manifest = manifest(dir.path(), "");
    let options = Options {
        event_capacity: 4,
        ..options()
    };
    let session = Session::open(&manifest, &BTreeMap::new(), &options).unwrap();
    until("the overflow", || session.counters().dropped == 6);
    assert!(session.take_stale());
    let seqs: Vec<u64> = session.take_events().iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [7, 8, 9, 10]);
}

#[test]
fn a_dropped_connection_fails_the_waiting_call_and_every_later_one() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let _ = peer.request(); // 答えずに切る
    });
    let session = open(dir.path(), "").unwrap();
    let Err(CallError::Closed(reason)) = session.call("account.balance", &json!({})) else {
        panic!()
    };
    assert!(reason.contains("EOF"), "{reason}");
    assert!(matches!(
        session.call("ping", &json!({})),
        Err(CallError::Closed(_))
    ));
    assert!(session.closed().is_some());
}

#[test]
fn a_line_over_the_limit_closes_the_session() {
    let dir = tempfile::tempdir().unwrap();
    serve(dir.path(), |mut peer| {
        peer.handshake();
        let _ = peer.request();
        let _ = peer.writer.write_all(&vec![b'a'; (1 << 20) + 10]);
        let _ = peer.writer.write_all(b"\n");
        thread::sleep(Duration::from_millis(500));
    });
    let session = open(dir.path(), "").unwrap();
    let Err(CallError::Closed(reason)) = session.call("x", &json!({})) else {
        panic!()
    };
    assert!(reason.contains("limit"), "{reason}");
}

#[test]
fn closing_says_shutdown_first_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    serve(dir.path(), move |mut peer| {
        peer.handshake();
        let shutdown = peer.request().unwrap();
        tx.send(shutdown["method"].as_str().unwrap().to_string())
            .unwrap();
        peer.reply(&shutdown, json!({}));
    });
    let session = open(dir.path(), "").unwrap();
    session.close();
    session.close();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "shutdown");
    assert!(matches!(
        session.call("ping", &json!({})),
        Err(CallError::Closed(_))
    ));
}

/// 子プロセスには、承認済みの provider.json が名指しした環境変数だけが渡る。
#[test]
fn a_spawned_provider_sees_only_the_named_environment() {
    let script = r#"read l; printf '{"id":1,"result":{"protocol":"0.1","provider":{"name":"sh","version":"1"},"epoch":"[%s]"}}\n' "$CARGO_MANIFEST_DIR";
        read l; printf '%s\n' '{"id":2,"result":{"provider":{"name":"sh"},"protocol":{"min":"0.1","max":"0.1"},"kind":"external","execution":"API","features":{}}}'; cat >/dev/null"#;
    let build = |env_pass: &str| {
        let text = json!({"name": "sh", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}, "command": ["sh", "-c", script], "env_pass": env_pass.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()});
        Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
            .unwrap()
            .manifest
    };
    let hidden = Session::open(&build(""), &BTreeMap::new(), &options()).unwrap();
    assert_eq!(hidden.hello().epoch, "[]");
    let passed = Session::open(&build("CARGO_MANIFEST_DIR"), &BTreeMap::new(), &options()).unwrap();
    assert_eq!(
        passed.hello().epoch,
        format!("[{}]", env!("CARGO_MANIFEST_DIR"))
    );
}

#[test]
fn a_command_that_does_not_exist_is_a_launch_failure() {
    let text = r#"{"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}, "command": ["/definitely/not/there"]}"#;
    let manifest = Manifest::parse(text.as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    assert!(matches!(open_fail(&manifest), Err(SessionError::Launch(_))));
}

#[test]
fn a_provider_that_exits_during_the_handshake_reports_why_it_closed_and_what_it_said() {
    let text = json!({"name": "x", "version": "1", "protocol": {"min": "0.1", "max": "0.1"}, "command": ["sh", "-c", "echo boom >&2; exit 3"]});
    let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
        .unwrap()
        .manifest;
    let failure = Session::open(&manifest, &BTreeMap::new(), &options())
        .err()
        .unwrap();
    let SessionError::Closed(reason) = &failure.error else {
        panic!("{:?}", failure.error)
    };
    assert!(
        reason.contains("EOF") || reason.contains("write"),
        "{reason}"
    );
    assert_eq!(failure.stderr_tail, ["boom"]);
}
