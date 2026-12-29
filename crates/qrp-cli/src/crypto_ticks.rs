//! The crypto trades written down (docs/spec/qql.md §2.9h; the user's decisions 2026-12-15:
//! 「約定だけ貯める」, then a rolling year: 「止めるというかローリングやね」 and the card
//! 「この形で消してよい」). Off unless a person starts it at this machine's own screen.
//!
//! - A provider that grants `market.subscribe` ticks for `CRYPTO` (gmo-coin 0.2.0, GMO Coin's
//!   public WebSocket `trades`) streams `market.ticks`; only providers whose crypto history
//!   the person confirmed the terms of are listened to (provider_hub.rs), as for the currency
//!   rates.
//! - `<data_root>/crypto/ticks/<SYMBOL>/<UTC day of receipt>.ndjson`: one line `[t, received,
//!   sent, "side", "price", "size"]` for every trade (`t`: the trade's own time, UTC ms;
//!   `received`: how long after `t` it came here, by this machine's clock; `sent`: how long
//!   after `t` the provider sent it, or null; `side`: the taker's; `price`, `size`: the
//!   provider's own text). Nothing is left out: unlike the currency rates, each line is a
//!   trade. The day is UTC, as the currency ticks' are (the venue's own day, 6:00 in Japan,
//!   is neither the screen's nor the files').
//! - The vessel is the currency ticks' (tick_capture.rs), rolling: it goes on until a person
//!   stops it, and deletes the day files older than [`KEEP_DAYS`], and the oldest days while
//!   the files are over [`MAX_BYTES`].
//! - What is read out is counts and delays (`GET /api/crypto/ticks/capture`): no price.
//!   The trials, the signals and the orders do not read these files.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use qrp_data::CRYPTO_SYMBOLS;
use qrp_provider::{Event, Listener, Session};
use serde_json::{Value, json};

use crate::http::Response;
use crate::tick_capture::{self, Kind};

type Answer = Result<Response, Response>;

/// The days kept (a rolling year).
pub const KEEP_DAYS: i64 = 365;
/// The most the files may hold together (about 5 MB a day of the three, 2026-12-15, measured
/// for 90 seconds: a guess).
pub const MAX_BYTES: u64 = 10 * (1 << 30);

static KIND: Kind = Kind {
    folder: ["crypto", "ticks"],
    keys: &CRYPTO_SYMBOLS,
    default_keys: &CRYPTO_SYMBOLS,
    max_keys: CRYPTO_SYMBOLS.len(),
    max_days: KEEP_DAYS,
    max_bytes: MAX_BYTES,
    code: "CRYPTO_TICKS",
    log: "crypto ticks",
    noun: "銘柄",
    example: "BTC_JPY",
    table: "暗号資産の表",
};

/// The trades of one symbol since the Service started: counts and delays, no price.
#[derive(Default)]
struct Seen {
    trades: u64,
    delay_sum_ms: i64,
    delay_max_ms: i64,
    last_received: Option<i64>,
}

#[derive(Default)]
struct Counts {
    symbols: BTreeMap<&'static str, Seen>,
    /// Trades that could not be read (a symbol not in the table, a value not a decimal).
    unreadable: u64,
    /// The times a provider's epoch changed (it reconnected; trades may be lost or repeated:
    /// the venue gives them no number).
    epochs_changed: u64,
}

pub struct CryptoTicks {
    data_root: std::path::PathBuf,
    capture: tick_capture::Capture,
    /// The trades pushed to the screens (crypto_push.rs): held only while a symbol is written down.
    feed: Arc<crate::crypto_push::Feed>,
    counts: Mutex<Counts>,
    epochs: Mutex<BTreeMap<String, String>>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A decimal as the providers write them (digits, at most one point, not negative).
fn decimal(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().filter(|b| *b == b'.').count() <= 1
        && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

impl CryptoTicks {
    pub fn new(data_root: &Path) -> Arc<CryptoTicks> {
        Self::with_clock(data_root, Box::new(now_ms))
    }

    fn with_clock(data_root: &Path, now: Box<dyn Fn() -> i64 + Send + Sync>) -> Arc<CryptoTicks> {
        Arc::new(CryptoTicks {
            data_root: data_root.to_path_buf(),
            feed: crate::crypto_push::Feed::new(),
            capture: tick_capture::Capture::open(data_root, &KIND, now()),
            counts: Mutex::default(),
            epochs: Mutex::default(),
            now,
        })
    }

    /// The listener for one provider's connection.
    pub fn listener(self: &Arc<Self>, provider: &str) -> Arc<dyn Listener> {
        Arc::new(ProviderListener {
            ticks: Arc::clone(self),
            provider: provider.to_owned(),
        })
    }

    /// One `market.ticks` notification.
    fn trade(&self, provider: &str, event: &Event) {
        let received = (self.now)();
        let data = &event.data;
        let text = |key: &str| data[key].as_str().filter(|s| decimal(s));
        let side = data["side"]
            .as_str()
            .filter(|s| matches!(*s, "BUY" | "SELL"));
        let mut counts = lock(&self.counts);
        let (Some(symbol), Some(price), Some(size), Some(side), Some(t)) = (
            CRYPTO_SYMBOLS
                .iter()
                .copied()
                .find(|s| *s == data["symbol"]),
            text("price"),
            text("size"),
            side,
            data["t"].as_str().and_then(crate::fx_view::rfc3339_ms),
        ) else {
            counts.unreadable += 1;
            return;
        };
        {
            let mut epochs = lock(&self.epochs);
            let before = epochs.insert(provider.to_owned(), event.epoch.clone());
            if before.is_some_and(|e| e != event.epoch) {
                counts.epochs_changed += 1;
            }
        }
        let seen = counts.symbols.entry(symbol).or_default();
        seen.trades += 1;
        let delay = received - t;
        seen.delay_sum_ms += delay;
        seen.delay_max_ms = seen.delay_max_ms.max(delay);
        seen.last_received = Some(received);
        drop(counts);
        let sent = crate::fx_view::rfc3339_ms(&event.at);
        // Pushed to the screens before it is written down (crypto_push.rs: the files seeding a snapshot hold none sent after).
        if self.capture.writing(symbol)
            && let (Ok(p), Ok(s)) = (price.parse::<f64>(), size.parse::<f64>())
        {
            self.feed.push(symbol, t, side == "BUY", p, s);
        }
        // Handed over only (a flag is read while nothing is written down).
        self.capture.note(symbol, None, received, || {
            format!(
                "{}\n",
                json!([
                    t,
                    received - t,
                    sent.map(|sent| sent - t),
                    side,
                    price,
                    size
                ])
            )
        });
    }

    fn said(&self) -> Value {
        let mut said = self.capture.said();
        let counts = lock(&self.counts);
        let symbols: serde_json::Map<String, Value> = counts
            .symbols
            .iter()
            .map(|(symbol, seen)| {
                let mean = (seen.trades > 0).then(|| seen.delay_sum_ms / seen.trades as i64);
                (
                    (*symbol).to_owned(),
                    json!({"trades": seen.trades, "delay_mean_ms": mean,
                        "delay_max_ms": seen.delay_max_ms, "last_received": seen.last_received}),
                )
            })
            .collect();
        said["stream"] = self.feed.said();
        said["since_start"] = json!({"symbols": symbols, "unreadable": counts.unreadable,
            "epochs_changed": counts.epochs_changed});
        said
    }

    /// Whether the trades of `symbol` are being written down now.
    pub fn writing(&self, symbol: &str) -> bool {
        self.capture.writing(symbol)
    }

    /// `GET /api/crypto/ticks/capture`.
    pub fn read(&self) -> Answer {
        Ok(Response::json(200, &self.said()))
    }

    /// `PUT /api/crypto/ticks/capture`: `{human_confirmed: true, pairs?}` starts it (the
    /// symbols, all three when none are named), `{human_confirmed: true, stop: true}` ends it.
    pub fn put(&self, body: &Value) -> Answer {
        self.capture.put(body, (self.now)())?;
        // Started or stopped by a person: what was held is of the capture before.
        self.feed.clear();
        self.read()
    }

    /// `GET /api/crypto/stream?symbols=BTC_JPY,...` (crypto_push.rs).
    pub fn stream(self: &Arc<Self>, query: &str) -> Answer {
        self.feed
            .stream(query, Arc::new(StreamSource(Arc::clone(self))))
    }

    #[cfg(test)]
    fn flush(&self) {
        self.capture.flush();
    }
}

/// What the pushed streams ask of the receiver.
struct StreamSource(Arc<CryptoTicks>);

impl crate::crypto_push::Source for StreamSource {
    fn writing(&self, symbol: &str) -> bool {
        self.0.capture.writing(symbol)
    }

    /// The newest trades the day files hold (what a read of the latest trades gives at first).
    fn written(&self, symbol: &str) -> Vec<Value> {
        let Ok(answer) = crate::tick_bars::recent(&self.0.data_root, symbol, None, &|_| true)
        else {
            return Vec::new();
        };
        serde_json::from_slice::<Value>(&answer.body)
            .ok()
            .and_then(|body| body["trades"].as_array().cloned())
            .unwrap_or_default()
    }
}

struct ProviderListener {
    ticks: Arc<CryptoTicks>,
    provider: String,
}

impl Listener for ProviderListener {
    fn ready(&self, session: &Session) {
        let spec = session.spec();
        let crypto = &spec["markets"]["CRYPTO"];
        if crypto["market.subscribe"]["kinds"]["ticks"]["access"] != "GRANTED" {
            return;
        }
        // The symbols of both the provider's history and the table.
        let keys: Vec<&str> = crypto["market.history"]["datasets"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["symbols"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|s| CRYPTO_SYMBOLS.contains(s))
            .collect();
        let answer = session.call(
            "subscribe",
            &json!({"topics": [{"topic": "market.ticks", "keys": keys}]}),
        );
        // Counts only, on the standard error.
        match answer {
            Ok(a) => eprintln!(
                "crypto ticks: {}: subscribed {} symbols, granted {}",
                self.provider,
                keys.len(),
                a["granted"]
            ),
            Err(e) => eprintln!("crypto ticks: {}: subscribe failed: {e:?}", self.provider),
        }
    }

    fn event(&self, event: &Event) {
        if event.event == "market.ticks" {
            self.ticks.trade(&self.provider, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tick_capture::DAY_MS;
    use std::sync::atomic::{AtomicI64, Ordering};

    /// 2024-03-18 00:00 UTC.
    const DAY: i64 = 19_800 * DAY_MS;

    fn body(answer: Answer) -> (u16, Value) {
        let response = answer.unwrap_or_else(|r| r);
        (
            response.status,
            serde_json::from_slice(&response.body).unwrap(),
        )
    }

    /// `t` (UTC ms) as the providers write it, to the millisecond.
    fn text_of(t: i64) -> String {
        let (day, ms) = (t.div_euclid(DAY_MS), t.rem_euclid(DAY_MS));
        format!(
            "{}T{:02}:{:02}:{:02}.{:03}Z",
            qrp_data::Date(day as i32),
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    }

    fn trade(epoch: &str, symbol: &str, side: &str, price: &str, t: i64) -> Event {
        Event {
            event: "market.ticks".into(),
            epoch: epoch.into(),
            seq: 1,
            at: text_of(t + 3),
            data: json!({"symbol": symbol, "price": price, "side": side, "size": "0.01",
                "t": text_of(t)}),
        }
    }

    fn lines(root: &Path, symbol: &str, day: i64) -> Vec<Value> {
        let name = format!("{}.ndjson", qrp_data::Date(day.div_euclid(DAY_MS) as i32));
        std::fs::read_to_string(root.join("crypto/ticks").join(symbol).join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn ticks_at(root: &Path, clock: &Arc<AtomicI64>) -> Arc<CryptoTicks> {
        let clock = Arc::clone(clock);
        CryptoTicks::with_clock(root, Box::new(move || clock.load(Ordering::SeqCst)))
    }

    #[test]
    fn every_trade_is_written_down_once_started_and_only_counts_are_read_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let clock = Arc::new(AtomicI64::new(DAY + 10));
        let ticks = ticks_at(root, &clock);
        // Off: counted, not written.
        ticks.trade("gmo-coin", &trade("e1", "BTC_JPY", "BUY", "100.5", DAY));
        assert!(!root.join("crypto/ticks/BTC_JPY").exists());
        // Started by a person only; no days (a rolling year); symbols of the table.
        for (wrong, code) in [
            (json!({}), "HUMAN_CONFIRMATION_REQUIRED"),
            (
                json!({"human_confirmed": true, "days": 3}),
                "INVALID_REQUEST",
            ),
            (
                json!({"human_confirmed": true, "pairs": ["DOGE_JPY"]}),
                "INVALID_REQUEST",
            ),
        ] {
            assert_eq!(body(ticks.put(&wrong)).1["error"]["code"], code);
        }
        let (status, started) = body(ticks.put(&json!({"human_confirmed": true})));
        assert_eq!(status, 200, "{started}");
        assert_eq!(started["capturing"], true);
        assert_eq!(started["pairs"], json!(CRYPTO_SYMBOLS));
        assert_eq!(started["max_days"], KEEP_DAYS);
        let kept: Value =
            serde_json::from_slice(&std::fs::read(root.join("crypto/ticks/capture.json")).unwrap())
                .unwrap();
        assert!(kept.get("until").is_none(), "{kept}");
        // The same trade twice is two lines (each line is a trade).
        clock.store(DAY + 40, Ordering::SeqCst);
        ticks.trade(
            "gmo-coin",
            &trade("e1", "BTC_JPY", "SELL", "100.5", DAY + 20),
        );
        ticks.trade(
            "gmo-coin",
            &trade("e1", "BTC_JPY", "SELL", "100.5", DAY + 20),
        );
        ticks.trade("gmo-coin", &trade("e2", "XRP_JPY", "BUY", "0.5", DAY + 30));
        ticks.trade("gmo-coin", &trade("e2", "DOGE_JPY", "BUY", "1", DAY + 30));
        ticks.trade("gmo-coin", &trade("e2", "ETH_JPY", "HOLD", "1", DAY + 30));
        ticks.flush();
        assert_eq!(
            lines(root, "BTC_JPY", DAY),
            [
                json!([DAY + 20, 20, 3, "SELL", "100.5", "0.01"]),
                json!([DAY + 20, 20, 3, "SELL", "100.5", "0.01"]),
            ]
        );
        assert_eq!(lines(root, "XRP_JPY", DAY).len(), 1);
        let read = body(ticks.read()).1;
        let since = &read["since_start"];
        assert_eq!(since["symbols"]["BTC_JPY"]["trades"], 3);
        assert_eq!(since["symbols"]["BTC_JPY"]["delay_max_ms"], 20);
        assert_eq!(
            (&since["unreadable"], &since["epochs_changed"]),
            (&json!(2), &json!(1))
        );
        let said = read.to_string();
        assert!(!said.contains("100.5") && !said.contains("0.01"), "{said}");
        // A Service started again goes on (no days to pass), and a person stops it.
        ticks.flush();
        let again = ticks_at(root, &clock);
        assert_eq!(body(again.read()).1["capturing"], true);
        let stopped = body(again.put(&json!({"human_confirmed": true, "stop": true}))).1;
        assert_eq!(
            (&stopped["capturing"], &stopped["stopped"]),
            (&json!(false), &json!("STOPPED"))
        );
    }

    #[test]
    fn the_days_older_than_a_year_are_deleted_in_the_symbols_folders_only_and_no_link_is_followed()
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("crypto/ticks/BTC_JPY");
        std::fs::create_dir_all(&folder).unwrap();
        let today = DAY + 400 * DAY_MS;
        let day = |ms: i64| qrp_data::Date(ms.div_euclid(DAY_MS) as i32).to_string();
        let old = day(today - KEEP_DAYS * DAY_MS);
        let kept = day(today - (KEEP_DAYS - 1) * DAY_MS);
        for name in [format!("{old}.ndjson"), format!("{kept}.ndjson")] {
            std::fs::write(folder.join(name), "[1]\n").unwrap();
        }
        // Not a day file, and a file beside the symbols' folders: never touched.
        std::fs::write(folder.join("notes.txt"), "x").unwrap();
        std::fs::write(folder.join("2020-01-01.ndjson.bak"), "x").unwrap();
        // A folder that is not a symbol's, and links (to a folder, to a day file) whose
        // targets are outside: their old day files stay.
        let stranger = root.join("crypto/ticks/NOT_A_SYMBOL");
        let outside = root.join("outside");
        std::fs::create_dir_all(&stranger).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(stranger.join(format!("{old}.ndjson")), "[1]\n").unwrap();
        std::fs::write(outside.join(format!("{old}.ndjson")), "[1]\n").unwrap();
        std::fs::write(outside.join("2000-01-01.ndjson"), "[1]\n").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("crypto/ticks/ETH_JPY")).unwrap();
            std::os::unix::fs::symlink(
                outside.join("2000-01-01.ndjson"),
                folder.join("2000-01-01.ndjson"),
            )
            .unwrap();
        }
        let clock = Arc::new(AtomicI64::new(today));
        let ticks = ticks_at(root, &clock);
        body(ticks.put(&json!({"human_confirmed": true, "pairs": ["BTC_JPY"]})));
        ticks.trade("gmo-coin", &trade("e1", "BTC_JPY", "BUY", "1", today - 5));
        ticks.flush();
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names.retain(|name| name != "2000-01-01.ndjson");
        assert_eq!(
            names,
            [
                "2020-01-01.ndjson.bak".to_owned(),
                format!("{kept}.ndjson"),
                format!("{}.ndjson", day(today)),
                "notes.txt".to_owned(),
            ]
        );
        assert!(root.join("crypto/ticks/capture.json").exists());
        assert!(stranger.join(format!("{old}.ndjson")).exists());
        assert!(outside.join(format!("{old}.ndjson")).exists());
        assert!(outside.join("2000-01-01.ndjson").exists());
        #[cfg(unix)]
        assert!(folder.join("2000-01-01.ndjson").symlink_metadata().is_ok());
        let pruned = &body(ticks.read()).1["pruned"];
        assert_eq!((&pruned["files"], &pruned["bytes"]), (&json!(1), &json!(4)));
    }

    /// The delay from a trade reaching the receiver to the screen's side having it, by the way it is had: the latest trades read
    /// every second from the files that are written down (before), and the pushed stream (after), of the same synthetic trades at
    /// several rates; and the CPU time the process used meanwhile. A measurement, not a check: `cargo test -p qrp-cli --release
    /// --bin quantsdig measure_the_delay -- --ignored --nocapture`. Linux only (CPU from /proc).
    #[test]
    #[ignore]
    fn measure_the_delay_of_the_trades_to_the_screen() {
        use std::io::Write;
        use std::time::{Duration, Instant};

        fn cpu_ms() -> f64 {
            let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
            let rest: Vec<&str> = stat[stat.rfind(')').unwrap() + 2..].split(' ').collect();
            let ticks: f64 = rest[11].parse::<f64>().unwrap() + rest[12].parse::<f64>().unwrap();
            ticks * 10.0
        }
        fn percentile(sorted: &[f64], p: f64) -> f64 {
            sorted
                .get(((sorted.len() as f64 - 1.0) * p).round() as usize)
                .copied()
                .unwrap_or(f64::NAN)
        }

        /// A writer that notes when each trade was written (its price is the trade's number).
        #[derive(Clone)]
        struct Reader {
            got: Arc<Mutex<Vec<(u64, Instant)>>>,
            partial: Arc<Mutex<String>>,
        }
        impl Write for Reader {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let at = Instant::now();
                let mut text = self.partial.lock().unwrap();
                text.push_str(std::str::from_utf8(buf).unwrap());
                while let Some(end) = text.find("\n\n") {
                    let block: String = text.drain(..end + 2).collect();
                    if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                        let v: Value = serde_json::from_str(data).unwrap();
                        for row in v["trades"].as_array().into_iter().flatten() {
                            self.got
                                .lock()
                                .unwrap()
                                .push((row[2].as_f64().unwrap() as u64, at));
                        }
                    }
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        for rate in [5u64, 50, 500, 2000] {
            for way in [
                "baseline: no reader",
                "before: read every second",
                "after: pushed",
            ] {
                let dir = tempfile::tempdir().unwrap();
                let ticks = CryptoTicks::new(dir.path());
                assert_eq!(
                    body(ticks.put(&json!({"human_confirmed": true, "pairs": ["BTC_JPY"]}))).0,
                    200
                );
                let sent: Arc<Mutex<Vec<Instant>>> = Arc::default();
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let got: Arc<Mutex<Vec<(u64, Instant)>>> = Arc::default();
                let consumer = if way.starts_with("baseline") {
                    let stop = Arc::clone(&stop);
                    std::thread::spawn(move || {
                        while !stop.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    })
                } else if way.starts_with("after") {
                    let (ticks, stop) = (Arc::clone(&ticks), Arc::clone(&stop));
                    let mut out = Reader {
                        got: Arc::clone(&got),
                        partial: Arc::default(),
                    };
                    struct Stoppable(Reader, Arc<std::sync::atomic::AtomicBool>);
                    impl Write for Stoppable {
                        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                            if self.1.load(Ordering::SeqCst) {
                                return Err(std::io::Error::other("gone"));
                            }
                            self.0.write(buf)
                        }
                        fn flush(&mut self) -> std::io::Result<()> {
                            Ok(())
                        }
                    }
                    let mut stoppable = Stoppable(
                        std::mem::replace(
                            &mut out,
                            Reader {
                                got: Arc::default(),
                                partial: Arc::default(),
                            },
                        ),
                        stop,
                    );
                    std::thread::spawn(move || {
                        let src = StreamSource(Arc::clone(&ticks));
                        ticks.feed.serve_for_measure(&mut stoppable, &src);
                    })
                } else {
                    let (data_root, got, stop) = (
                        dir.path().to_path_buf(),
                        Arc::clone(&got),
                        Arc::clone(&stop),
                    );
                    std::thread::spawn(move || {
                        let mut place: Option<(String, String)> = None;
                        while !stop.load(Ordering::SeqCst) {
                            let answer = crate::tick_bars::recent(
                                &data_root,
                                "BTC_JPY",
                                place.as_ref().map(|(d, a)| (d.as_str(), a.as_str())),
                                &|_| true,
                            )
                            .unwrap_or_else(|r| r);
                            let at = Instant::now();
                            let v: Value = serde_json::from_slice(&answer.body).unwrap();
                            for row in v["trades"].as_array().into_iter().flatten() {
                                got.lock()
                                    .unwrap()
                                    .push((row[2].as_f64().unwrap() as u64, at));
                            }
                            if let Some(next) = v["next"].as_object() {
                                place = Some((
                                    next["day"].as_str().unwrap().to_owned(),
                                    next["at"].to_string(),
                                ));
                            }
                            std::thread::sleep(Duration::from_millis(1000));
                        }
                    })
                };
                std::thread::sleep(Duration::from_millis(400));
                let (cpu0, started) = (cpu_ms(), Instant::now());
                let total = rate * 10;
                for i in 0..total {
                    // Trades at an even pace for 10 s; the price is the trade's number.
                    let due = started + Duration::from_micros(i * 1_000_000 / rate);
                    while Instant::now() < due {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as i64;
                    sent.lock().unwrap().push(Instant::now());
                    ticks.trade(
                        "gmo-coin",
                        &trade(
                            "e1",
                            "BTC_JPY",
                            if i % 2 == 0 { "BUY" } else { "SELL" },
                            &(i + 1).to_string(),
                            now_ms,
                        ),
                    );
                }
                std::thread::sleep(Duration::from_millis(1500));
                let cpu = cpu_ms() - cpu0;
                stop.store(true, Ordering::SeqCst);
                ticks.feed.clear();
                let sent = sent.lock().unwrap().clone();
                let mut first: std::collections::HashMap<u64, Instant> =
                    std::collections::HashMap::new();
                let mut times = 0u64;
                for (n, at) in got.lock().unwrap().iter() {
                    times += 1;
                    first.entry(*n).or_insert(*at);
                }
                let mut delays: Vec<f64> = (0..total)
                    .filter_map(|i| {
                        first.get(&(i + 1)).map(|at| {
                            at.saturating_duration_since(sent[i as usize]).as_secs_f64() * 1000.0
                        })
                    })
                    .collect();
                delays.sort_by(|a, b| a.total_cmp(b));
                let missing = total as usize - delays.len();
                let repeats = times - first.len() as u64;
                println!(
                    "RESULT rate={rate}/s {way}: trades={total} got={} missing={missing} repeats={repeats} delay_ms median={:.1} p99={:.1} max={:.1} cpu_ms={:.0} ({:.1}% of one core)",
                    delays.len(),
                    percentile(&delays, 0.5),
                    percentile(&delays, 0.99),
                    delays.last().copied().unwrap_or(0.0),
                    cpu,
                    cpu / 100.0,
                );
                let _ = consumer.join();
            }
        }
    }
}
