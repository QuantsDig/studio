//! A provider that handles one request at a time cannot answer a `ping` while it works on a long read (`data.read`,
//! `market.history`). That is not a lost connection: while such a read is being waited for (within its own time) no ping is
//! sent and none is counted. The read's own time rules; after one has passed unanswered, a single missed ping ends the
//! connection, so a provider that stopped is found at most one call time and one ping after, whatever calls follow. No other
//! call excuses anything (an order above all), so for them nothing changed. A call that is cut off because QuantsDig ends the
//! connection is told that reason, not "the provider closed the connection (EOF)".
//!
//! The timing is the default one (a ping every 10 s, 5 s to answer, 2 misses) taken at 1/100, and a call (30 s) at 1/75.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use qrp_provider::{CallError, Config, Manager, Manifest, Options, State};
use serde_json::{Value, json};

const SPEC: &str = r#"{"provider": {"name": "fake", "version": "1"}, "protocol": {"min": "0.1", "max": "0.1"},
    "kind": "external", "execution": "API", "features": {}}"#;

/// How the fake provider behaves. `Serial` reads one line, answers it, and only then reads the next (as a loop over stdin
/// does); `data.read` takes 600 ms and `orders.place` 150 ms; a request with `{"hang": true}` never ends, and nothing after
/// it is read. `Events` is `Serial` with a thread of its own that sends a notification every 30 ms, whatever else is stuck
/// (a provider that stopped handling requests but still pushes). `PingOnly` reads on after a hung request and answers
/// everything but that (the `ping`s included). `Slow` takes 2 s over a `data.read` (more than a call's time here, 400 ms).
/// `Freezes` is `Serial` that stops dead 150 ms after the connection was made, with no call in flight.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Serial,
    Events,
    PingOnly,
    Slow,
    Freezes,
}

fn serve(stream: UnixStream, mode: Mode) {
    let writer = Arc::new(Mutex::new(stream.try_clone().unwrap()));
    let mut reader = BufReader::new(stream);
    if mode == Mode::Events {
        let writer = Arc::clone(&writer);
        thread::spawn(move || {
            for seq in 1.. {
                thread::sleep(Duration::from_millis(30));
                let event = json!({"event": "fills", "epoch": "e1", "seq": seq, "at": "2026-11-20T00:00:00Z", "data": {}});
                if writeln!(writer.lock().unwrap(), "{event}").is_err() {
                    return;
                }
            }
        });
    }
    let made = Instant::now();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if mode == Mode::Freezes && made.elapsed() > Duration::from_millis(150) {
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
        }
        let request: Value = serde_json::from_str(&line).unwrap();
        let id = &request["id"];
        let reply = match request["method"].as_str().unwrap() {
            "hello" => {
                json!({"id": id, "result": {"protocol": "0.1", "provider": {"name": "fake", "version": "1"}, "epoch": "e1",
                "instance": {"id": "i-1", "started_at": "2026-11-20T00:00:00Z"}}})
            }
            "spec" => json!({"id": id, "result": serde_json::from_str::<Value>(SPEC).unwrap()}),
            _ if request["params"]["hang"] == json!(true) => {
                if mode == Mode::PingOnly {
                    continue;
                }
                loop {
                    thread::sleep(Duration::from_secs(3600));
                }
            }
            "data.read" => {
                let took = if mode == Mode::Slow { 2000 } else { 600 };
                thread::sleep(Duration::from_millis(took));
                json!({"id": id, "result": {"done": true}})
            }
            "orders.place" => {
                thread::sleep(Duration::from_millis(150));
                json!({"id": id, "result": {"done": true}})
            }
            _ => json!({"id": id, "result": {}}),
        };
        if writeln!(writer.lock().unwrap(), "{reply}").is_err() {
            return;
        }
    }
}

fn listen(path: &Path) -> Arc<AtomicUsize> {
    listen_as(path, Mode::Serial)
}

fn listen_as(path: &Path, mode: Mode) -> Arc<AtomicUsize> {
    let listener = UnixListener::bind(path).unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&accepts);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            count.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || serve(stream, mode));
        }
    });
    accepts
}

fn manager(dir: &Path) -> Manager {
    let text = format!(
        r#"{{"name": "fake", "version": "1", "protocol": {{"min": "0.1", "max": "0.1"}},
        "transport": {{"kind": "uds", "path": "{}"}}}}"#,
        dir.join("p.sock").display()
    );
    let manifest = Manifest::parse(text.as_bytes(), dir).unwrap().manifest;
    let config = Config {
        ping_every: Duration::from_millis(100),
        ping_timeout: Duration::from_millis(50),
        ping_failures: 2,
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        spawn_failure_budget: 3,
        tick: Duration::from_millis(10),
        place: None,
        stop_grace: Duration::from_millis(500),
    };
    let options = Options {
        handshake_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_millis(400),
        close_grace: Duration::from_millis(200),
        ..Options::default()
    };
    let manager = Manager::new(manifest, options, config);
    manager.start(Default::default());
    manager
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < limit, "gave up waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Three calls of 600 ms each, one after another (the back-to-back calls of a follow), take six times the ping interval
/// and cover several pings: the connection is the one it was, and every call is answered.
#[test]
fn a_long_call_is_not_cut_off_for_the_ping_it_could_not_answer() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    for n in 0..3 {
        let session = manager.session().expect("still connected between calls");
        let answer = session.call_with("data.read", &json!({}), Duration::from_secs(5));
        assert_eq!(
            answer.expect("the call is answered").get("done"),
            Some(&json!(true)),
            "call {n}"
        );
    }
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        1,
        "the connection was made again"
    );
    assert_eq!(manager.status().state, State::Ready);
}

/// A provider that does not answer is still found out: the call ends as a timeout (its own time), and the pings count
/// again then, so the connection is made again.
#[test]
fn pings_count_again_once_the_call_has_timed_out() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    let answer = session.call("data.read", &json!({"hang": true}));
    assert!(matches!(answer, Err(CallError::Timeout)), "{answer:?}");
    assert!(began.elapsed() >= Duration::from_millis(400));
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
}

/// A call that is in flight when QuantsDig ends the connection (here: the stage changes, so it is ended and made again) is told
/// so, and not that the provider closed the connection.
#[test]
fn a_call_cut_off_by_quantsdig_is_told_why() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let caller = thread::spawn({
        let session = Arc::clone(&session);
        move || session.call_with("data.read", &json!({}), Duration::from_secs(5))
    });
    thread::sleep(Duration::from_millis(100));
    assert!(manager.restage(2));
    let answer = caller.join().unwrap();
    let Err(CallError::Closed(why)) = answer else {
        panic!("{answer:?}")
    };
    assert!(
        why.starts_with("closed by QuantsDig: the connection is ended or made again"),
        "{why}"
    );
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
}

/// The provider stops (it never answers again) while reads follow one another with no gap, each started before the one
/// before has ended: the time that is excused must not be renewed by them. The first read that passes its time (400 ms here;
/// 30 s) ends the excuse, and one ping not answered (150 ms; 15 s) then ends the connection: at most about 45 s.
#[test]
fn a_provider_that_stops_is_found_however_many_reads_follow() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    let feeder = thread::spawn({
        let accepts = Arc::clone(&accepts);
        move || {
            while accepts.load(Ordering::SeqCst) < 2 && began.elapsed() < Duration::from_secs(4) {
                let session = Arc::clone(&session);
                thread::spawn(move || session.call("data.read", &json!({"hang": true})));
                thread::sleep(Duration::from_millis(120));
            }
        }
    });
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    feeder.join().unwrap();
    let took = began.elapsed();
    assert!(
        took >= Duration::from_millis(350),
        "found before the first read passed its time: {took:?}"
    );
    assert!(
        took <= Duration::from_millis(1200),
        "found only after {took:?}"
    );
}

/// Only a long read excuses pings: an order in flight, or any other call, does not, and an order in flight stops the excuse
/// of a read beside it. A provider that stopped is then found in the time it always was.
#[test]
fn only_a_long_read_excuses_the_pings_and_an_order_in_flight_takes_the_excuse_away() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let busy_during = |method: &'static str| {
        let caller = thread::spawn({
            let session = Arc::clone(&session);
            move || session.call_with(method, &json!({}), Duration::from_secs(5))
        });
        thread::sleep(Duration::from_millis(60));
        let busy = session.busy();
        caller.join().unwrap().expect("answered");
        busy
    };
    assert!(busy_during("data.read"));
    assert!(!busy_during("orders.place"));
    assert!(!session.busy());
    // A read and an order together: not excused.
    let read = thread::spawn({
        let session = Arc::clone(&session);
        move || session.call_with("data.read", &json!({}), Duration::from_secs(5))
    });
    thread::sleep(Duration::from_millis(50));
    let order = thread::spawn({
        let session = Arc::clone(&session);
        move || session.call_with("orders.place", &json!({}), Duration::from_secs(5))
    });
    thread::sleep(Duration::from_millis(50));
    assert!(!session.busy());
    let _ = (read.join(), order.join());
    // A provider that stops while an order is waiting is found as before (the order's own 5 s is not waited for).
    let began = Instant::now();
    let stuck = thread::spawn({
        let session = Arc::clone(&session);
        move || {
            session.call_with(
                "orders.place",
                &json!({"hang": true}),
                Duration::from_secs(5),
            )
        }
    });
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    assert!(
        began.elapsed() <= Duration::from_millis(1000),
        "found only after {:?}",
        began.elapsed()
    );
    assert!(matches!(stuck.join().unwrap(), Err(CallError::Closed(_))));
}

/// How long after the provider stops (the first hung long read) the connection is made again, reads following one another
/// meanwhile with no gap, in the given way of stopping. `None` if it is not made again within `watch`.
fn time_to_find(mode: Mode, watch: Duration) -> Option<Duration> {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen_as(&dir.path().join("p.sock"), mode);
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    let feeder = thread::spawn({
        let accepts = Arc::clone(&accepts);
        move || {
            while accepts.load(Ordering::SeqCst) < 2 && began.elapsed() < watch {
                let session = Arc::clone(&session);
                thread::spawn(move || session.call("data.read", &json!({"hang": true})));
                thread::sleep(Duration::from_millis(120));
            }
        }
    });
    feeder.join().unwrap();
    (accepts.load(Ordering::SeqCst) >= 2).then(|| began.elapsed())
}

/// The ways a provider can stop, with reads following one another: the connection is made again within the stated bound
/// (one call time, one ping interval, one ping's wait: 400 + 100 + 50 ms here, which is about 45 s), whatever the provider
/// goes on doing. Notifications that keep coming from a thread of their own do not hold it off.
#[test]
fn a_provider_that_stops_is_found_within_the_bound_in_every_way_of_stopping() {
    let watch = Duration::from_secs(4);
    // Everything stopped, and only the requests stopped (it still pushes notifications every 30 ms).
    for mode in [Mode::Serial, Mode::Events] {
        let took = time_to_find(mode, watch).expect("found");
        assert!(
            (Duration::from_millis(350)..=Duration::from_millis(1000)).contains(&took),
            "found after {took:?}"
        );
    }
    // A provider that answers the pings and no request is alive as far as the connection can tell (as it always was); each
    // call ends as a timeout of its own.
    assert_eq!(
        time_to_find(Mode::PingOnly, Duration::from_millis(1500)),
        None
    );
}

/// A provider that answers, but only after more than a call's time (here 2 s, call 400 ms), is found as one that stopped: the
/// call ends as a timeout, and one ping not answered ends the connection.
#[test]
fn a_provider_that_answers_far_too_late_is_found_within_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen_as(&dir.path().join("p.sock"), Mode::Slow);
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    let answer = session.call("data.read", &json!({}));
    assert!(matches!(answer, Err(CallError::Timeout)), "{answer:?}");
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    let took = began.elapsed();
    assert!(took <= Duration::from_millis(1000), "found after {took:?}");
}

/// The provider stops while idle, and a long read comes within the ping interval after (before the next ping): the read
/// excuses that ping, and the bound is the one for that case (the read's start, one call time, one ping interval, one ping's
/// wait: 10 s more than for a read already waiting; here 100 ms more). A read that comes after the ping was sent excuses nothing
/// of it, and the connection ends as soon as it always did.
#[test]
fn a_read_that_comes_after_the_provider_stopped_is_excused_for_one_call_time_only() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    // Stop it: a request that never ends, which is not a long read (it excuses nothing).
    let hung = thread::spawn({
        let session = Arc::clone(&session);
        move || session.call("account.balance", &json!({"hang": true}))
    });
    let began = Instant::now();
    // Reads come one after another from now on.
    let feeder = thread::spawn({
        let accepts = Arc::clone(&accepts);
        let session = Arc::clone(&session);
        move || {
            while accepts.load(Ordering::SeqCst) < 2 && began.elapsed() < Duration::from_secs(4) {
                let session = Arc::clone(&session);
                thread::spawn(move || session.call("data.read", &json!({})));
                thread::sleep(Duration::from_millis(60));
            }
        }
    });
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    feeder.join().unwrap();
    // The hung call was owed since `began`; the reads that followed did not renew it.
    let took = began.elapsed();
    assert!(took <= Duration::from_millis(1100), "found after {took:?}");
    let _ = hung.join();
}

/// The provider stops while no call is in flight (between the pings), and long reads come only after the next ping went out
/// unanswered: one ping missed. A read does not excuse the ping after that (nothing excuses once a ping has been missed), so
/// the connection ends at the second miss, as it always did (about 350 ms, and the close and the new connection take about 270 ms
/// more), and not one call time later (about 1000 ms).
#[test]
fn a_read_that_comes_after_a_missed_ping_does_not_hold_off_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen_as(&dir.path().join("p.sock"), Mode::Freezes);
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    // The pings go out at about 100, 200 (the first unanswered; it was sent while idle), 300 ms; the read comes at 260.
    thread::sleep(Duration::from_millis(260));
    let feeder = thread::spawn({
        let accepts = Arc::clone(&accepts);
        move || {
            while accepts.load(Ordering::SeqCst) < 2 && began.elapsed() < Duration::from_secs(4) {
                let session = Arc::clone(&session);
                thread::spawn(move || session.call("data.read", &json!({})));
                thread::sleep(Duration::from_millis(60));
            }
        }
    });
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    feeder.join().unwrap();
    let took = began.elapsed();
    assert!(
        took <= Duration::from_millis(800),
        "found only after {took:?}"
    );
}

/// A `ping` that went out while a long read was waiting stands behind it in the provider's input, and is excused with it;
/// one that went out before the read was sent is not.
#[test]
fn a_ping_is_excused_only_by_a_read_that_was_already_waiting_when_it_went_out() {
    let dir = tempfile::tempdir().unwrap();
    listen(&dir.path().join("p.sock"));
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let before = Instant::now();
    let read = thread::spawn({
        let session = Arc::clone(&session);
        move || session.call_with("data.read", &json!({}), Duration::from_secs(5))
    });
    thread::sleep(Duration::from_millis(40));
    let after = Instant::now();
    assert!(session.excused_since(Some(after)));
    assert!(!session.excused_since(Some(before)));
    let _ = read.join();
    assert!(!session.excused_since(Some(Instant::now())));
}

/// The worst case of the bound: the provider stops while idle, and a long read comes before the next ping goes out, so that
/// ping is excused. The connection then ends one call time after the read's start, one ping interval and one ping's wait
/// later: 10 s more than when a read was already waiting at the stop (about 55 s; here 400 + 100 + 50 ms after the read at 170,
/// and the close and the new connection take about 270 ms more).
#[test]
fn a_read_that_comes_before_the_next_ping_after_the_stop_gives_the_worst_case_of_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let accepts = listen_as(&dir.path().join("p.sock"), Mode::Freezes);
    let manager = manager(dir.path());
    until("READY", || manager.session().is_some());
    let session = manager.session().unwrap();
    let began = Instant::now();
    thread::sleep(Duration::from_millis(170));
    let feeder = thread::spawn({
        let accepts = Arc::clone(&accepts);
        move || {
            while accepts.load(Ordering::SeqCst) < 2 && began.elapsed() < Duration::from_secs(4) {
                let session = Arc::clone(&session);
                thread::spawn(move || session.call("data.read", &json!({})));
                thread::sleep(Duration::from_millis(60));
            }
        }
    });
    until("the connection to be made again", || {
        accepts.load(Ordering::SeqCst) >= 2
    });
    feeder.join().unwrap();
    let took = began.elapsed();
    assert!(
        took >= Duration::from_millis(600),
        "ended before the read's time was up: {took:?}"
    );
    assert!(
        took <= Duration::from_millis(1150),
        "found only after {took:?}"
    );
}
