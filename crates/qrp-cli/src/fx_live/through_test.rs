//! The path from a provider's standard output to the minute bars, end to end: a small fake
//! provider (a child process written in Python, standard library only) answers `hello`,
//! `spec` and `subscribe` over standard input and output and then writes the notifications a
//! test scripts, byte for byte; the real `qrp_provider::Manager` reads them, its listener is
//! the real [`FxLive`] listener, and what the test looks at are the bars written. The rest of
//! the tests of this path take a notification at a time (`FxLive::quote`) or a socket
//! (`qrp-provider/tests`); these are the lines of a live provider, with what a live provider
//! does: the same notification twice, rates out of order, a rate of a minute already
//! finished, a line nobody can read, a number skipped, the connection lost and made again.
//! Where no Python 3 can be started they fail (docs/spec/verification.md 1.3).

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use qrp_provider::manager::Values;
use qrp_provider::{Config, Manager, Manifest, Options};
use serde_json::{Value, json};

use super::FxLive;
use crate::fx_view::rfc3339_ms;
use crate::python_tools;

const PROVIDER: &str = r#"
import json, os, sys, time
plan = json.load(open(sys.argv[1]))
counter = sys.argv[1] + ".n"
k = int(open(counter).read()) if os.path.exists(counter) else 0
open(counter, "w").write(str(k + 1))
conn = plan[min(k, len(plan) - 1)]
requests = open(sys.argv[1] + ".requests", "a")
SPEC = {"provider": {"name": "fake-fx", "version": "1"}, "protocol": {"min": "0.1", "max": "0.2"},
        "kind": "external", "execution": "API", "features": {},
        "markets": {"FX": {"market.subscribe": {"access": "GRANTED", "kinds": {"quote": {"access": "GRANTED"}}},
                           "market.history": {"datasets": [{"symbols": ["USD_JPY", "EUR_JPY"]}]}}}}
def send(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    requests.write(json.dumps({"conn": k, "method": method, "params": request.get("params")}) + "\n")
    requests.flush()
    if method == "hello":
        send({"id": request["id"], "result": {"protocol": "0.2", "provider": {"name": "fake-fx", "version": "1"},
              "epoch": conn["epoch"], "instance": {"id": "i-%d" % k, "started_at": "2026-11-25T09:00:00Z"},
              "now": "2026-11-25T10:00:00Z"}})
    elif method == "spec":
        send({"id": request["id"], "result": SPEC})
    elif method == "subscribe":
        send({"id": request["id"], "result": {"granted": ["market.quote"], "denied": []}})
        for text in conn["lines"]:
            sys.stdout.write(text + "\n")
            sys.stdout.flush()
            time.sleep(0.003)
        if conn.get("exit"):
            sys.exit(0)
    elif method == "shutdown":
        send({"id": request["id"], "result": {}})
        break
    else:
        send({"id": request["id"], "result": {"at": "2026-11-25T10:00:00Z"}})
"#;

/// One connection of the fake provider: the `epoch` it says, the lines it writes after the
/// subscription is granted, and whether it then ends (the connection is lost).
struct Connection {
    epoch: &'static str,
    lines: Vec<String>,
    exit: bool,
}

/// A `market.quote` line (the bid 2 hundredths under the ask).
fn rate(epoch: &str, seq: u64, symbol: &str, bid: f64, t: &str) -> String {
    json!({"event": "market.quote", "epoch": epoch, "seq": seq, "at": t,
        "data": {"symbol": symbol, "bid": format!("{bid:.2}"), "ask": format!("{:.2}", bid + 0.02), "t": t}})
    .to_string()
}

struct Rig {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    live: Arc<FxLive>,
    clock: Arc<AtomicI64>,
    manager: Manager,
    plan: std::path::PathBuf,
}

impl Rig {
    /// Starts the fake provider with `connections`, the real manager and the real listener; waits
    /// until the provider is READY. Where `python3` cannot be started it fails (always), so that a run
    /// that checked nothing cannot look like one that passed (docs/spec/verification.md 1.3).
    fn start(connections: &[Connection]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let plan = dir.path().join("plan.json");
        let list: Vec<Value> = connections
            .iter()
            .map(|c| json!({"epoch": c.epoch, "lines": c.lines, "exit": c.exit}))
            .collect();
        std::fs::write(&plan, Value::Array(list).to_string()).unwrap();
        let script = dir.path().join("provider.py");
        std::fs::write(&script, PROVIDER).unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-25T10:00:30Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(&root, Box::new(move || c.load(Ordering::SeqCst)));
        let text = json!({"name": "fake-fx", "version": "1", "protocol": {"min": "0.1", "max": "0.2"},
            "command": python_tools::command(&[script.to_str().unwrap(), plan.to_str().unwrap()])});
        let manifest = Manifest::parse(text.to_string().as_bytes(), dir.path())
            .unwrap()
            .manifest;
        let manager = Manager::new(
            manifest,
            Options {
                handshake_timeout: Duration::from_secs(5),
                call_timeout: Duration::from_secs(5),
                close_grace: Duration::from_millis(300),
                ..Options::default()
            },
            Config {
                ping_every: Duration::from_millis(200),
                ping_timeout: Duration::from_millis(500),
                ping_failures: 3,
                backoff_min: Duration::from_millis(20),
                backoff_max: Duration::from_millis(80),
                spawn_failure_budget: 3,
                tick: Duration::from_millis(10),
                place: None,
                stop_grace: Duration::from_millis(500),
            },
        );
        manager.listen(live.listener("fake-fx", false));
        manager.start(Values::new());
        Rig {
            _dir: dir,
            root,
            live,
            clock,
            manager,
            plan,
        }
    }

    /// Waits for `what`, five seconds at most.
    fn until(&self, what: &str, mut ok: impl FnMut(&Rig) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !ok(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The bars of `pair` written so far.
    fn bars(&self, pair: &str) -> Vec<super::Bar> {
        FxLive::lines_in(&self.root, pair, 0, self.clock.load(Ordering::SeqCst))
    }

    /// What the provider was asked, in the order, as `(connection, method, params)`.
    fn requests(&self) -> Vec<(u64, String, Value)> {
        let path = format!("{}.requests", self.plan.display());
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|l| {
                let v: Value = serde_json::from_str(l).unwrap();
                (
                    v["conn"].as_u64().unwrap(),
                    v["method"].as_str().unwrap().to_owned(),
                    v["params"].clone(),
                )
            })
            .collect()
    }

    /// The sum of a count over the minute lines of the log (the clock is moved on so the
    /// minute being counted is written).
    fn counted(&self, name: &str) -> i64 {
        self.clock.fetch_add(120_000, Ordering::SeqCst);
        self.live.tick();
        let dir = self.root.join("fx").join("log");
        std::fs::read_dir(dir)
            .map(|files| {
                files
                    .flatten()
                    .flat_map(|f| {
                        std::fs::read_to_string(f.path())
                            .unwrap_or_default()
                            .lines()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                            .collect::<Vec<_>>()
                    })
                    .filter(|l| l["event"] == "fx_live")
                    .map(|l| l[name].as_i64().unwrap_or(0))
                    .sum()
            })
            .unwrap_or(0)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.manager.stop();
    }
}

fn t(second: u32, minute: u32) -> String {
    format!("2026-11-25T10:{minute:02}:{second:02}.000Z")
}

fn one(lines: Vec<String>) -> Vec<Connection> {
    vec![Connection {
        epoch: "e1",
        lines,
        exit: false,
    }]
}

/// The rates of a live provider are the bars of the minutes they made, and what the provider
/// was asked is the subscription of the pairs of its history, once.
#[test]
fn rates_written_to_standard_output_make_the_minutes_bar() {
    let lines = vec![
        rate("e1", 1, "USD_JPY", 155.10, &t(1, 0)),
        rate("e1", 2, "USD_JPY", 155.30, &t(20, 0)),
        rate("e1", 3, "USD_JPY", 155.05, &t(40, 0)),
        rate("e1", 4, "USD_JPY", 155.20, &t(59, 0)),
        rate("e1", 5, "USD_JPY", 155.21, &t(1, 1)),
    ];
    let rig = Rig::start(&one(lines));
    rig.until("the bar of 10:00", |r| !r.bars("USD_JPY").is_empty());
    let bar = &rig.bars("USD_JPY")[0];
    assert_eq!(bar.bid, [155.10, 155.30, 155.05, 155.20]);
    assert_eq!(bar.ticks, 4);
    let asked = rig.requests();
    let subscribed: Vec<_> = asked.iter().filter(|r| r.1 == "subscribe").collect();
    assert_eq!(subscribed.len(), 1, "{asked:?}");
    assert_eq!(subscribed[0].2["topics"][0]["topic"], "market.quote");
    assert_eq!(
        subscribed[0].2["topics"][0]["keys"],
        json!(["USD_JPY", "EUR_JPY"])
    );
}

/// Gives what the provider wrote time to reach the bars.
fn settle() {
    std::thread::sleep(Duration::from_millis(600));
}

/// The bars of USD_JPY written: (minute, bid OHLC, rates counted, gap).
fn made(rig: &Rig) -> Vec<(i64, [f64; 4], u64, bool)> {
    rig.bars("USD_JPY")
        .iter()
        .map(|b| (b.t / 60_000 % 60, b.bid, b.ticks as u64, b.gap))
        .collect()
}

fn usd(seq: u64, bid: f64, second: u32, minute: u32) -> String {
    rate("e1", seq, "USD_JPY", bid, &t(second, minute))
}

fn lines_of_data(seq: u64, data: Value) -> String {
    json!({"event": "market.quote", "epoch": "e1", "seq": seq, "at": t(0, 0), "data": data})
        .to_string()
}

/// The same notification twice (the same number, or a new number for the same rate) changes
/// no price of the bar.
#[test]
fn a_notification_twice_changes_no_price() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 1, 0),
        usd(2, 155.30, 20, 0),
        usd(2, 155.30, 20, 0),
        usd(3, 155.30, 20, 0),
        usd(4, 155.20, 59, 0),
        usd(5, 155.21, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    settle();
    let bar = &made(&rig)[0];
    assert_eq!(bar.1, [155.10, 155.30, 155.10, 155.20], "{bar:?}");
    // The same epoch and number twice is one notification; a new number for the same rate
    // cannot be told the same, and is counted.
    assert_eq!(bar.2, 4, "{bar:?}");
    assert_eq!(rig.counted("duplicate"), 1);
}

/// Rates out of order inside a minute keep the minute's high and low, and the screen's last
/// rate is the one with the newest time.
#[test]
fn rates_out_of_order_keep_the_high_and_low_and_the_newest_last_rate() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(2, 155.30, 30, 0),
        usd(3, 155.00, 20, 0),
        usd(4, 155.21, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    settle();
    let bar = &made(&rig)[0];
    assert_eq!(
        bar.1,
        [155.10, 155.30, 155.00, 155.30],
        "close is the latest time's: {bar:?}"
    );
    assert_eq!(bar.2, 3);
    let read: Value = serde_json::from_slice(&rig.live.read("USD_JPY").ok().unwrap().body).unwrap();
    assert_eq!(read["last"]["bid"], 155.21);
}

/// A rate of a minute already finished is not used and is counted late.
#[test]
fn a_rate_of_a_finished_minute_is_late() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(2, 155.20, 1, 1),
        usd(3, 150.00, 30, 0),
        usd(4, 155.30, 20, 1),
        usd(5, 155.31, 1, 2),
    ]));
    rig.until("two bars", |r| r.bars("USD_JPY").len() >= 2);
    settle();
    let bars = made(&rig);
    assert_eq!(bars[0].1, [155.10; 4], "the late rate is not in the bar");
    assert_eq!(bars[1].1, [155.20, 155.30, 155.20, 155.30], "{bars:?}");
    assert_eq!(rig.counted("late"), 1);
    assert!(!bars[1].3, "no number was skipped: {bars:?}");
}

/// Numbers that come out of order (3 before 2) are all read, and the notification sent again
/// (the same epoch and number) is read once. The skip before 2 came marks the bars it touches.
#[test]
fn a_number_gone_back_that_was_not_seen_is_read_and_one_seen_is_not() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(3, 155.30, 20, 0),
        usd(2, 155.20, 30, 0),
        usd(2, 155.20, 30, 0),
        usd(1, 155.10, 10, 0),
        usd(4, 155.25, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    settle();
    let bar = &made(&rig)[0];
    assert_eq!(
        (bar.1, bar.2),
        ([155.10, 155.30, 155.10, 155.20], 3),
        "{bar:?}"
    );
    assert_eq!(rig.counted("duplicate"), 2);
}

/// The connection lost in the middle of a minute: the provider is spoken to again (a new
/// hello and a new subscription of the pairs of its history), the bar being made is marked
/// as lacking rates, and the rates of the new connection go on into the same minute.
#[test]
fn a_connection_lost_mid_minute_marks_the_bar_and_the_subscription_is_made_again() {
    let rig = Rig::start(&[
        Connection {
            epoch: "e1",
            lines: vec![
                usd(1, 155.10, 10, 0),
                usd(2, 155.20, 1, 1),
                usd(3, 155.30, 20, 1),
            ],
            exit: true,
        },
        Connection {
            epoch: "e2",
            lines: vec![
                rate("e2", 1, "USD_JPY", 155.40, &t(40, 1)),
                rate("e2", 2, "USD_JPY", 155.50, &t(1, 2)),
            ],
            exit: false,
        },
    ]);
    rig.until("two bars", |r| r.bars("USD_JPY").len() >= 2);
    let bars = made(&rig);
    assert_eq!(bars[1], (1, [155.20, 155.40, 155.20, 155.40], 3, true));
    let asked = rig.requests();
    for connection in [0, 1] {
        let subscribed = asked
            .iter()
            .filter(|r| r.0 == connection && r.1 == "subscribe")
            .count();
        assert_eq!(subscribed, 1, "connection {connection}: {asked:?}");
    }
}

/// Rates a provider sends that are not rates (no data, a price that is not a number, a pair
/// outside the table, a time that is not a time) make no bar and are counted unreadable; the
/// connection goes on and the rates around them make the bar.
#[test]
fn what_is_not_a_rate_is_counted_and_the_connection_goes_on() {
    let ok = |symbol: &str, bid: &str, tt: String| json!({"symbol": symbol, "bid": bid, "ask": "155.5", "t": tt});
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        lines_of_data(2, Value::Null),
        lines_of_data(3, ok("USD_JPY", "abc", t(11, 0))),
        lines_of_data(4, ok("XXX_YYY", "1", t(12, 0))),
        lines_of_data(5, ok("USD_JPY", "155.0", "yesterday".into())),
        usd(6, 155.20, 30, 0),
        usd(7, 155.21, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    settle();
    let bar = &made(&rig)[0];
    assert_eq!((bar.1, bar.2), ([155.10, 155.20, 155.10, 155.20], 2));
    assert_eq!(rig.counted("unreadable"), 4);
    assert_eq!(rig.manager.status().state, qrp_provider::State::Ready);
}

/// A line that is not a notification closes the connection (the provider broke the protocol):
/// the manager connects again, the rest of that connection's lines are lost and the bar
/// being made is marked.
#[test]
fn a_line_that_is_not_a_notification_closes_the_connection_and_the_next_goes_on() {
    let rig = Rig::start(&[
        Connection {
            epoch: "e1",
            lines: vec![
                usd(1, 155.10, 10, 0),
                usd(2, 155.20, 1, 1),
                "garbage".into(),
                usd(4, 155.30, 20, 1),
            ],
            exit: false,
        },
        Connection {
            epoch: "e1",
            lines: vec![usd(5, 155.40, 40, 1), usd(6, 155.50, 1, 2)],
            exit: false,
        },
    ]);
    rig.until("two bars", |r| r.bars("USD_JPY").len() >= 2);
    let bars = made(&rig);
    assert_eq!(
        bars[1],
        (1, [155.20, 155.40, 155.20, 155.40], 2, true),
        "{bars:?}"
    );
}

/// Skipped numbers are the provider saying it dropped notifications (provider.md §7: the
/// stretch lacking is handed on as a gap): the bar the dropped rates belong to is marked.
#[test]
fn a_skipped_number_marks_the_bar_it_falls_in() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(2, 155.20, 1, 1),
        usd(3, 155.21, 20, 1),
        usd(7, 155.25, 30, 1),
        usd(8, 155.26, 1, 2),
    ]));
    rig.until("two bars", |r| r.bars("USD_JPY").len() >= 2);
    assert!(made(&rig)[1].3, "{:?}", made(&rig));
}

/// Rates sent again after the connection is made again (a provider that sends the day's
/// rates again) do not change the bar's close, which is the newest rate's by its time.
#[test]
fn rates_sent_again_after_a_new_connection_change_neither_close_nor_count() {
    let rig = Rig::start(&[
        Connection {
            epoch: "e1",
            lines: vec![
                usd(1, 155.10, 10, 0),
                usd(2, 155.20, 20, 0),
                usd(3, 155.40, 40, 0),
            ],
            exit: true,
        },
        Connection {
            epoch: "e2",
            lines: vec![
                rate("e2", 1, "USD_JPY", 155.10, &t(10, 0)),
                rate("e2", 2, "USD_JPY", 155.20, &t(20, 0)),
                rate("e2", 3, "USD_JPY", 155.50, &t(1, 1)),
            ],
            exit: false,
        },
    ]);
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    let bar = &made(&rig)[0];
    assert_eq!(bar.1[3], 155.40, "{bar:?}");
    // A replay under a new epoch cannot be told the same rates: they are counted.
    assert_eq!(bar.2, 5, "{bar:?}");
}

/// A price that is not a finite number above zero is not a rate (counted unreadable): it
/// does not enter a bar and does not make the minute's line unreadable.
#[test]
fn a_price_that_is_not_a_finite_positive_number_is_not_a_rate() {
    for (bid, ask) in [("NaN", "inf"), ("0", "0"), ("-5", "-4")] {
        let rig = Rig::start(&one(vec![
            usd(1, 155.10, 10, 0),
            lines_of_data(
                2,
                json!({"symbol": "USD_JPY", "bid": bid, "ask": ask, "t": t(15, 0)}),
            ),
            usd(3, 155.20, 30, 0),
            usd(4, 155.21, 1, 1),
        ]));
        rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
        settle();
        let bar = &made(&rig)[0];
        assert_eq!(
            (bar.1, bar.2),
            ([155.10, 155.20, 155.10, 155.20], 2),
            "{bid}: {bar:?}"
        );
        assert_eq!(rig.counted("unreadable"), 1, "{bid}");
    }
}

/// A bid above the ask can happen for an instant in a real market: it is taken (旧Issue 1784
/// has the options), not counted unreadable, and counted in the minute's line as `crossed`
/// (a count only: no price is in the log).
#[test]
fn a_bid_above_the_ask_is_still_taken() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        lines_of_data(
            2,
            json!({"symbol": "USD_JPY", "bid": "155.30", "ask": "155.20", "t": t(20, 0)}),
        ),
        usd(3, 155.21, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    settle();
    let bar = &made(&rig)[0];
    assert_eq!((bar.1[1], bar.2), (155.30, 2), "{bar:?}");
    assert_eq!(rig.counted("unreadable"), 0);
    assert_eq!(rig.counted("crossed"), 1);
}

/// The stretch touches the minute the skip ended in too (the rates dropped may be of it), and
/// no minute after it.
#[test]
fn a_skipped_number_marks_the_minutes_it_touches_and_no_later_one() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(2, 155.20, 20, 1),
        usd(6, 155.30, 5, 2),
        usd(7, 155.31, 30, 2),
        usd(8, 155.32, 1, 3),
        usd(9, 155.33, 1, 4),
    ]));
    rig.until("four bars", |r| r.bars("USD_JPY").len() >= 4);
    let gaps: Vec<(i64, bool)> = made(&rig).iter().map(|b| (b.0, b.3)).collect();
    assert_eq!(
        gaps,
        [(0, true), (1, true), (2, true), (3, false)],
        "{gaps:?}"
    );
}

/// Of two rates at one time the one that came later is the close; of two at the earliest time
/// the one that came first is the open.
#[test]
fn of_two_rates_at_one_time_the_later_one_is_the_close_and_the_earlier_the_open() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        usd(2, 155.12, 10, 0),
        usd(3, 155.20, 40, 0),
        usd(4, 155.22, 40, 0),
        usd(5, 155.30, 1, 1),
    ]));
    rig.until("the bar", |r| !r.bars("USD_JPY").is_empty());
    let bar = &made(&rig)[0];
    assert_eq!((bar.1[0], bar.1[3], bar.2), (155.10, 155.22, 4), "{bar:?}");
}

fn other(seq: u64, event: &str, data: Value, second: u32, minute: u32) -> String {
    json!({"event": event, "epoch": "e1", "seq": seq, "at": t(second, minute), "data": data})
        .to_string()
}

/// The providers number every notification of an epoch in one run (gmo-fx, gmo-coin and the
/// mock do: one counter for `session`, `market.quote` and the rest), and all of them reach
/// the listener. Notifications of other topics between the quotes, numbered in a run, are no
/// stretch lacking: no bar is marked by them.
#[test]
fn notifications_of_other_topics_between_the_quotes_are_no_skip() {
    let rig = Rig::start(&one(vec![
        usd(1, 155.10, 10, 0),
        other(2, "session", json!({"state": "UP"}), 15, 0),
        other(3, "market.trade", json!({"symbol": "USD_JPY"}), 20, 0),
        usd(4, 155.20, 1, 1),
        other(5, "market.trade", json!({"symbol": "USD_JPY"}), 10, 1),
        usd(6, 155.30, 30, 1),
        usd(7, 155.31, 1, 2),
    ]));
    rig.until("two bars", |r| r.bars("USD_JPY").len() >= 2);
    let gaps: Vec<(i64, bool)> = made(&rig).iter().map(|b| (b.0, b.3)).collect();
    // The first bar since the start is marked (its first rate came in the middle of its minute).
    assert_eq!(gaps, [(0, true), (1, false)], "{gaps:?}");
}
