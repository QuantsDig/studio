//! Manager の試験: 状態機械・再接続・心拍・注意の通知。相手は試験の中で動かす偽のプロバイダ(UDS)。

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use qrp_provider::manager::Values;
use qrp_provider::{Config, Manager, Manifest, Options, State};
use serde_json::{Value, json};

const SPEC: &str = r#"{"provider": {"name": "fake", "version": "1"}, "protocol": {"min": "0.1", "max": "0.1"},
    "kind": "external", "execution": "API", "features": {}}"#;

#[derive(Default)]
struct Behavior {
    answer_ping: AtomicBool,
    mismatch: AtomicBool,
    accepts: AtomicUsize,
    /// The stage each hello said, in the order they came.
    stages: Mutex<Vec<u64>>,
    writers: Mutex<Vec<UnixStream>>,
}

struct Server {
    behavior: Arc<Behavior>,
}

impl Server {
    fn start(path: &Path) -> Server {
        Server::serve(UnixListener::bind(path).unwrap())
    }

    fn serve(listener: UnixListener) -> Server {
        let behavior = Arc::new(Behavior::default());
        behavior.answer_ping.store(true, Ordering::SeqCst);
        let shared = Arc::clone(&behavior);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                shared.accepts.fetch_add(1, Ordering::SeqCst);
                shared
                    .writers
                    .lock()
                    .unwrap()
                    .push(stream.try_clone().unwrap());
                let behavior = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &behavior));
            }
        });
        Server { behavior }
    }

    fn accepts(&self) -> usize {
        self.behavior.accepts.load(Ordering::SeqCst)
    }

    /// つながっている全部を相手の側から切る。
    fn drop_all(&self) {
        for stream in self.behavior.writers.lock().unwrap().drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    fn send(&self, value: &Value) {
        for stream in self.behavior.writers.lock().unwrap().iter_mut() {
            let _ = writeln!(stream, "{value}");
        }
    }
}

fn serve(stream: UnixStream, behavior: &Behavior) {
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let request: Value = serde_json::from_str(&line).unwrap();
        let id = &request["id"];
        let reply = match request["method"].as_str().unwrap() {
            "hello" if behavior.mismatch.load(Ordering::SeqCst) => {
                json!({"id": id, "error": {"code": "PROTOCOL_MISMATCH", "message": "", "retryable": false, "needs_human": true}})
            }
            "hello" => {
                let said = request["params"]["stage"].as_u64().unwrap();
                behavior.stages.lock().unwrap().push(said);
                json!({"id": id, "result": {"protocol": "0.1", "provider": {"name": "fake", "version": "1"}, "epoch": "e1",
                "instance": {"id": "i-1", "started_at": "2026-11-20T00:00:00Z"}}})
            }
            "spec" => json!({"id": id, "result": serde_json::from_str::<Value>(SPEC).unwrap()}),
            "ping" if !behavior.answer_ping.load(Ordering::SeqCst) => continue,
            _ => json!({"id": id, "result": {}}),
        };
        if writeln!(writer, "{reply}").is_err() {
            return;
        }
    }
}

fn manifest(dir: &Path, command: Option<&str>) -> Manifest {
    let text = match command {
        None => format!(
            r#"{{"name": "fake", "version": "1", "protocol": {{"min": "0.1", "max": "0.1"}},
            "transport": {{"kind": "uds", "path": "{}"}}}}"#,
            dir.join("p.sock").display()
        ),
        Some(command) => format!(
            r#"{{"name": "fake", "version": "1", "protocol": {{"min": "0.1", "max": "0.1"}}, "command": ["{command}"]}}"#
        ),
    };
    Manifest::parse(text.as_bytes(), dir).unwrap().manifest
}

fn fast() -> Config {
    Config {
        ping_every: Duration::from_millis(40),
        ping_timeout: Duration::from_millis(60),
        ping_failures: 2,
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        spawn_failure_budget: 3,
        tick: Duration::from_millis(10),
        place: None,
        stop_grace: Duration::from_millis(500),
    }
}

fn options() -> Options {
    Options {
        handshake_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(2),
        close_grace: Duration::from_millis(200),
        ..Options::default()
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn attach(dir: &Path) -> Manager {
    Manager::new(manifest(dir, None), options(), fast())
}

#[test]
fn it_connects_and_reports_the_provider_facts() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    assert_eq!(manager.status().state, State::Disabled);
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    let status = manager.status();
    assert_eq!(status.instance.as_ref().map(|i| i.id.as_str()), Some("i-1"));
    assert!(status.last_rx_at.is_some() && status.reason.is_none() && status.failures == 0);
    assert!(
        manager
            .session()
            .unwrap()
            .call("anything", &json!({}))
            .is_ok()
    );
    assert_eq!(server.accepts(), 1);
}

#[test]
fn a_dropped_connection_is_taken_up_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    server.drop_all();
    until("a second connection", || {
        server.accepts() == 2 && manager.status().state == State::Ready
    });
    assert_eq!(manager.status().failures, 0);
}

#[test]
fn a_provider_that_stops_answering_pings_is_treated_as_lost() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    server.behavior.answer_ping.store(false, Ordering::SeqCst);
    until("RECONNECTING", || {
        manager.status().state == State::Reconnecting && manager.session().is_none()
    });
    let reason = manager.status().reason.unwrap();
    assert_eq!(reason.code, "CONNECTION_LOST");
    assert!(reason.message.contains("ping"), "{}", reason.message);
    server.behavior.answer_ping.store(true, Ordering::SeqCst);
    until("READY again", || manager.status().state == State::Ready);
}

#[test]
fn an_attach_provider_that_is_not_there_yet_is_waited_for_without_giving_up() {
    let dir = tempfile::tempdir().unwrap();
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("several failed attempts", || manager.status().failures >= 5);
    let status = manager.status();
    assert_eq!(
        (
            status.state,
            status.reason.as_ref().map(|r| r.code.as_str())
        ),
        (State::Reconnecting, Some("CONNECT"))
    );
    assert!(status.retryable);
    let _server = Server::start(&dir.path().join("p.sock"));
    until("READY", || manager.status().state == State::Ready);
}

#[test]
fn a_spawn_provider_that_cannot_start_ends_in_failed_and_waits_for_a_new_start() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(
        manifest(dir.path(), Some("/definitely/not/there")),
        options(),
        fast(),
    );
    manager.start(Values::new());
    until("FAILED", || manager.status().state == State::Failed);
    let status = manager.status();
    assert_eq!(
        (status.failures, status.reason.unwrap().code.as_str()),
        (3, "LAUNCH")
    );
    assert!(!status.retryable);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        manager.status().state,
        State::Failed,
        "no automatic retry after FAILED"
    );
}

/// 置き直す前の版の常駐が残っているとき: 承認した宣言と違う版にはつながない。
#[test]
fn a_provider_of_another_version_than_the_declaration_is_not_connected() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let text = format!(
        r#"{{"name": "fake", "version": "2", "protocol": {{"min": "0.1", "max": "0.1"}},
        "transport": {{"kind": "uds", "path": "{}"}}}}"#,
        dir.path().join("p.sock").display()
    );
    let newer = Manifest::parse(text.as_bytes(), dir.path())
        .unwrap()
        .manifest;
    let manager = Manager::new(newer, options(), fast());
    manager.start(Values::new());
    until("ATTENTION", || manager.status().state == State::Attention);
    let status = manager.status();
    let reason = status.reason.unwrap();
    assert_eq!(reason.code, "VERSION_MISMATCH");
    assert!(reason.message.contains("版 2") && reason.message.contains("版 1"));
    assert!(status.needs_human && !status.retryable);
    assert!(manager.session().is_none());
    thread::sleep(Duration::from_millis(150));
    assert_eq!(server.accepts(), 1, "not tried again by itself");
}

#[test]
fn a_protocol_mismatch_needs_a_person_and_is_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    server.behavior.mismatch.store(true, Ordering::SeqCst);
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("ATTENTION", || manager.status().state == State::Attention);
    let status = manager.status();
    assert_eq!(status.reason.unwrap().code, "PROTOCOL_MISMATCH");
    assert!(status.needs_human && !status.retryable);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(server.accepts(), 1);
    // 直してから始め直せば、つながる。
    server.behavior.mismatch.store(false, Ordering::SeqCst);
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
}

#[test]
fn attention_and_session_notifications_move_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    let at = "2026-11-20T00:00:00Z";
    server.send(&json!({"event": "session", "epoch": "e1", "seq": 1, "at": at, "data": {"layer": 3, "state": "DOWN", "reason": "AUTH_REQUIRED", "needs_human": true, "planned": false}}));
    server.send(&json!({"event": "attention", "epoch": "e1", "seq": 2, "at": at, "data": {"reason": "AUTH_REQUIRED", "needs_human": true, "retryable": false, "fixable_by_user": true}}));
    until("ATTENTION", || manager.status().state == State::Attention);
    let status = manager.status();
    assert_eq!(status.reason.unwrap().code, "AUTH_REQUIRED");
    assert!(
        status.needs_human
            && !status.layers[&3].up
            && status.layers[&3].reason.as_deref() == Some("AUTH_REQUIRED")
    );
    // 接続そのものは生きている。
    assert!(manager.session().is_none(), "reads are for READY only");
    server.send(&json!({"event": "session", "epoch": "e1", "seq": 3, "at": at, "data": {"layer": 3, "state": "UP"}}));
    until("READY again", || manager.status().state == State::Ready);
    assert!(manager.status().layers[&3].up);
    assert_eq!(server.accepts(), 1);
}

#[test]
fn stop_closes_the_connection_and_start_opens_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    assert!(manager.session().is_none());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    assert_eq!(server.accepts(), 2);
}

#[test]
fn the_check_uses_the_live_connection_and_reports_a_failure_in_facts() {
    let dir = tempfile::tempdir().unwrap();
    let manager = attach(dir.path());
    // まだ誰もいない: 一時的に開こうとして、つながれなかった事実が出る。
    let report = manager.check();
    assert!(!report.ok);
    assert_eq!(
        (report.steps.len(), report.steps[0].name, report.steps[0].ok),
        (1, "open", false)
    );
    assert!(report.steps[0].detail.as_ref().unwrap().contains("p.sock"));
    let server = Server::start(&dir.path().join("p.sock"));
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    let before = server.accepts();
    let report = manager.check();
    assert!(report.ok, "{report:?}");
    assert_eq!(
        report.steps.iter().map(|s| s.name).collect::<Vec<_>>(),
        ["ping", "spec"]
    );
    assert_eq!(
        server.accepts(),
        before,
        "no second connection while one is live"
    );
}

#[test]
fn dropping_the_manager_closes_the_connection() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = attach(dir.path());
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    // 読みのタイムアウトは閉じる前に決めておく(macOS は、相手が閉じたソケットへの設定を EINVAL で断る)。
    let mut stream = server.behavior.writers.lock().unwrap().remove(0);
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    drop(manager);
    let mut buf = [0u8; 1];
    // 閉じた側からの読みは EOF(0)になる。
    assert_eq!(std::io::Read::read(&mut stream, &mut buf).unwrap_or(0), 0);
}

/// `launch` つきの attach 宣言。起動するのは、`started` に1行足して `body` を続けるシェル。
fn with_launch(dir: &Path, body: &str) -> Manager {
    with_launch_waiting(dir, body, 5)
}

fn with_launch_waiting(dir: &Path, body: &str, wait_s: u64) -> Manager {
    let script = format!("echo x >> started; {body}");
    let text = json!({"name": "fake", "version": "1", "protocol": {"min": "0.1", "max": "0.1"},
        "transport": {"kind": "uds", "path": dir.join("p.sock")},
        "launch": {"command": ["sh", "-c", script], "wait_s": wait_s}})
    .to_string();
    let manifest = Manifest::parse(text.as_bytes(), dir).unwrap().manifest;
    let config = Config {
        place: Some(dir.join("place")),
        ..fast()
    };
    Manager::new(manifest, options(), config)
}

fn started(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("place/started")).map_or(0, |t| t.lines().count())
}

#[test]
fn an_absent_provider_is_started_once_and_then_connected() {
    let dir = tempfile::tempdir().unwrap();
    let manager = with_launch(dir.path(), "sleep 3");
    manager.start(Values::new());
    until("the launch command ran", || started(dir.path()) == 1);
    let _server = Server::start(&dir.path().join("p.sock"));
    until("READY", || manager.status().state == State::Ready);
    assert_eq!(
        started(dir.path()),
        1,
        "a running provider is not started again"
    );
    assert!(dir.path().join("place/provider.log").exists());
}

/// `install` の `check`: 誰も起動していない準備の途中でも、宣言の `launch` で起動した相手に流れる。
#[test]
fn the_check_of_an_install_starts_the_absent_provider_first() {
    let dir = tempfile::tempdir().unwrap();
    let manager = with_launch(dir.path(), "sleep 3");
    // 起動しない接続確認は、相手がいないので落ちる。
    assert!(!manager.check().ok);
    assert_eq!(started(dir.path()), 0);
    let sock = dir.path().join("p.sock");
    let server = thread::spawn({
        let place = dir.path().to_path_buf();
        move || {
            until("the launch command ran", || started(&place) == 1);
            Server::start(&sock)
        }
    });
    let report = manager.check_started(Values::new());
    let _server = server.join().unwrap();
    assert!(report.ok, "{:?}", report.steps);
    let names: Vec<&str> = report.steps.iter().map(|s| s.name).collect();
    assert_eq!(names, ["ping", "spec"], "over the connection it started");
    assert_eq!(manager.status().state, State::Ready);
    assert_eq!(started(dir.path()), 1);
}

/// ソケットのファイルは bind でできるが、listen までは接続を拒否する。起動した相手がその間に
/// いても、聞き始めるのを待ってつなぐ(「動いているがつながらない」と落とさない)。
#[test]
fn a_started_provider_that_has_bound_but_does_not_listen_yet_is_waited_for() {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let manager = with_launch(dir.path(), "sleep 3");
    let sock = dir.path().join("p.sock");
    let server = thread::spawn({
        let place = dir.path().to_path_buf();
        move || {
            until("the launch command ran", || started(&place) == 1);
            // SAFETY: plain socket calls on a descriptor this thread owns; the address is
            // zeroed and the path, shorter than `sun_path`, is copied with its NUL.
            let fd = unsafe {
                let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                assert!(fd >= 0);
                let mut address: libc::sockaddr_un = std::mem::zeroed();
                address.sun_family = libc::AF_UNIX as libc::sa_family_t;
                let bytes = sock.as_os_str().as_bytes();
                assert!(bytes.len() < address.sun_path.len());
                for (to, from) in address.sun_path.iter_mut().zip(bytes) {
                    *to = *from as libc::c_char;
                }
                let size = size_of::<libc::sockaddr_un>() as libc::socklen_t;
                assert_eq!(libc::bind(fd, (&raw const address).cast(), size), 0);
                fd
            };
            // Bound, not listening: a connection is refused for a while.
            thread::sleep(Duration::from_millis(300));
            // SAFETY: the descriptor is the bound socket above, owned by the listener from here.
            unsafe {
                assert_eq!(libc::listen(fd, 16), 0);
                Server::serve(UnixListener::from_raw_fd(fd))
            }
        }
    });
    let report = manager.check_started(Values::new());
    let _server = server.join().unwrap();
    assert!(report.ok, "{:?}", report.steps);
    assert_eq!(manager.status().state, State::Ready);
    assert_eq!(started(dir.path()), 1);
}

/// 起動した相手につながらなければ、理由つきで落ちて、接続は止まる(つなぎ直しを続けない)。
#[test]
fn the_check_of_an_install_fails_with_the_reason_when_the_launch_fails() {
    let dir = tempfile::tempdir().unwrap();
    let manager = with_launch(dir.path(), "echo boom; exit 3");
    let report = manager.check_started(Values::new());
    assert!(!report.ok);
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.steps[0].name, "start");
    let detail = report.steps[0].detail.as_deref().unwrap();
    assert!(
        detail.contains("LAUNCH") && detail.contains("provider.log"),
        "{detail}"
    );
    until("STOPPED", || manager.status().state == State::Stopped);
    // やり直しても、前の失敗の状態を今回のものと取り違えない。
    let again = manager.check_started(Values::new());
    assert!(!again.ok);
    assert!(again.steps[0].detail.as_deref().unwrap().contains("LAUNCH"));
}

#[test]
fn a_provider_that_is_already_there_is_not_started() {
    let dir = tempfile::tempdir().unwrap();
    let _server = Server::start(&dir.path().join("p.sock"));
    let manager = with_launch(dir.path(), "sleep 3");
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    assert_eq!(started(dir.path()), 0);
}

#[test]
fn a_launch_that_keeps_exiting_ends_in_failed_with_the_log_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let manager = with_launch(dir.path(), "echo boom; exit 3");
    manager.start(Values::new());
    until("FAILED", || manager.status().state == State::Failed);
    let status = manager.status();
    let reason = status.reason.unwrap();
    assert_eq!(reason.code, "LAUNCH");
    assert!(
        reason.message.contains("終了") && reason.message.contains("provider.log"),
        "{}",
        reason.message
    );
    assert_eq!(
        started(dir.path()),
        3,
        "one start per failure, up to the budget"
    );
    let log = std::fs::read_to_string(dir.path().join("place/provider.log")).unwrap();
    assert!(log.contains("boom"));
}

#[test]
fn a_socket_left_by_a_dead_provider_is_removed_before_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("p.sock");
    drop(UnixListener::bind(&sock).unwrap());
    assert!(sock.exists());
    let manager = with_launch(dir.path(), "sleep 3");
    manager.start(Values::new());
    until("the launch command ran", || started(dir.path()) == 1);
    assert!(!sock.exists(), "a refused, stale socket is removed");
    drop(manager);
}

/// pid のプロセスがいるか(シグナル 0)。
fn alive(pid: u32) -> bool {
    // SAFETY: kill はメモリに触れない。
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn recorded_pid(place: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(place.join("launched.json")).ok()?;
    let record: Value = serde_json::from_str(&text).ok()?;
    u32::try_from(record["pid"].as_u64()?).ok()
}

/// 利用者の `stop` は、QRP が起動した常駐プロセスを終わらせる(次の `start` が、置き直した版を
/// 起動できるように)。
#[test]
fn stop_ends_the_provider_qrp_started_and_the_next_start_launches_again() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("place");
    let manager = with_launch(dir.path(), "sleep 30");
    manager.start(Values::new());
    until("the launch command ran", || started(dir.path()) == 1);
    until("the record", || recorded_pid(&place).is_some());
    let pid = recorded_pid(&place).unwrap();
    assert!(alive(pid));
    let server = Server::start(&dir.path().join("p.sock"));
    until("READY", || manager.status().state == State::Ready);
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    assert!(!alive(pid), "the launched process is ended");
    assert!(manager.status().reason.is_none());
    assert!(!place.join("launched.json").exists());
    // 始め直すと、いなくなったので、もう一度起動する。
    drop(server);
    std::fs::remove_file(dir.path().join("p.sock")).unwrap();
    manager.start(Values::new());
    until("the launch command ran again", || started(dir.path()) == 2);
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
}

/// 終了の頼み(SIGTERM)を聞かないものは、待ってから強制終了する。
#[test]
fn stop_kills_a_launched_provider_that_ignores_the_request_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("place");
    let manager = with_launch(dir.path(), "trap '' TERM; while :; do sleep 1; done");
    manager.start(Values::new());
    until("the record", || recorded_pid(&place).is_some());
    let pid = recorded_pid(&place).unwrap();
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    assert!(!alive(pid));
}

/// Service を起動し直したあと(子として持っていない)も、前の Service が起動して控えに残る常駐を
/// 終わらせる。控えと開始時刻が合わない pid(別のプロセスに使い回された)には触らない。
#[test]
fn stop_ends_the_provider_an_earlier_service_started_and_no_other_process() {
    use std::os::unix::process::CommandExt;
    let spawn = || {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id();
        // 親(この試験)が待って片付ける: 終わったら、いなくなる。
        thread::spawn(move || child.wait());
        pid
    };
    let lstart = |pid: u32| {
        let out = std::process::Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("place");
    std::fs::create_dir_all(&place).unwrap();
    let manager = with_launch(dir.path(), "sleep 30");

    // 開始時刻が控えと違う: 触らず、控えを片付ける。
    let other = spawn();
    let record = json!({"pid": other, "started": "Thu Jan  1 00:00:00 1970"});
    std::fs::write(place.join("launched.json"), record.to_string()).unwrap();
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    until("the record is gone", || {
        !place.join("launched.json").exists()
    });
    assert!(
        alive(other),
        "a process the record does not match is left alone"
    );

    // 控えと合う: 終わらせる。
    let record = json!({"pid": other, "started": lstart(other)});
    std::fs::write(place.join("launched.json"), record.to_string()).unwrap();
    manager.stop();
    until("the launched process is ended", || !alive(other));
    until("the record is gone", || {
        !place.join("launched.json").exists()
    });
    assert_eq!(started(dir.path()), 0, "stop starts nothing");
}

/// 接続確認の失敗で接続を止めるとき(利用者の `stop` ではない)は、起動したプロセスを終わらせない。
#[test]
fn a_failed_check_of_an_install_leaves_the_launched_process_running() {
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("place");
    // 起動はするがソケットを作らない: 確認は失敗する。
    let manager = with_launch_waiting(dir.path(), "sleep 30", 1);
    let report = manager.check_started(Values::new());
    assert!(!report.ok);
    let pid = recorded_pid(&place).expect("the launched process is recorded");
    assert!(alive(pid));
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    until("ended by the user's stop", || !alive(pid));
}

/// 受け手が受け取った通知の時刻。
struct Seen(Mutex<Vec<Instant>>);

impl qrp_provider::Listener for Seen {
    fn ready(&self, _session: &qrp_provider::Session) {}
    fn event(&self, _event: &qrp_provider::Event) {
        self.0.lock().unwrap().push(Instant::now());
    }
}

/// 通知は、見回りの刻み(tick)を待たずに受け手へ渡る(2026-11-28、ユーザーの要望: バッファリングせず、中継(リレー)のような作りにして、最短で QRP に届ける)。刻みを長くしても、届いてからすぐ。
#[test]
fn a_notification_reaches_the_listener_without_waiting_for_the_tick() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let manager = Manager::new(
        manifest(dir.path(), None),
        options(),
        Config {
            tick: Duration::from_secs(2),
            ping_every: Duration::from_secs(60),
            ping_timeout: Duration::from_secs(5),
            ..fast()
        },
    );
    let seen = Arc::new(Seen(Mutex::new(Vec::new())));
    manager.listen(Arc::clone(&seen) as Arc<dyn qrp_provider::Listener>);
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    // 刻みの途中に入る。
    thread::sleep(Duration::from_millis(300));
    let mut worst = Duration::ZERO;
    for seq in 1..=5u64 {
        let sent = Instant::now();
        server.send(&json!({"event": "market.quote", "epoch": "e1", "seq": seq, "at": "2026-11-20T00:00:00.000Z", "data": {}}));
        until("the notification", || {
            seen.0.lock().unwrap().len() as u64 == seq
        });
        worst = worst.max(seen.0.lock().unwrap()[seq as usize - 1] - sent);
        thread::sleep(Duration::from_millis(37));
    }
    assert!(worst < Duration::from_millis(200), "{worst:?}");
}

/// A stage is said once, at the hello: a manager given another stage connects again and says
/// it, with no start of the Service between; one not started says it at its start.
#[test]
fn a_new_stage_is_said_by_connecting_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(&dir.path().join("p.sock"));
    let stages = || server.behavior.stages.lock().unwrap().clone();
    let manager = attach(dir.path());
    let first = options().stage;
    // Not started: the stage is kept, and nothing is connected for it.
    assert!(manager.restage(first + 1));
    thread::sleep(Duration::from_millis(60));
    assert_eq!(
        (server.accepts(), manager.status().state),
        (0, State::Disabled)
    );
    manager.start(Values::new());
    until("READY", || manager.status().state == State::Ready);
    assert_eq!(stages(), [u64::from(first + 1)]);
    // The same stage again: no new connection.
    assert!(!manager.restage(first + 1));
    thread::sleep(Duration::from_millis(60));
    assert_eq!(server.accepts(), 1);
    // Another stage while connected: one more connection, which says it.
    assert!(manager.restage(first));
    until("the second hello", || stages().len() == 2);
    until("READY again", || manager.status().state == State::Ready);
    assert_eq!(stages(), [u64::from(first + 1), u64::from(first)]);
    // Stopped: kept for the next start.
    manager.stop();
    until("STOPPED", || manager.status().state == State::Stopped);
    assert!(manager.restage(first + 1));
    thread::sleep(Duration::from_millis(60));
    assert_eq!(manager.status().state, State::Stopped);
    manager.start(Values::new());
    until("the third hello", || stages().len() == 3);
    assert_eq!(stages()[2], u64::from(first + 1));
}
