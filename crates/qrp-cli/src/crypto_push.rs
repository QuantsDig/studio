//! Pushing the crypto trades to the screen (`GET /api/crypto/stream?symbols=BTC_JPY,ETH_JPY`,
//! server-sent events), as the currency rates are pushed (`GET /api/fx/stream`, fx_live.rs).
//!
//! Shared with the currency stream: the form of an event ([`crate::fx_live`]'s `event`), the
//! quiet-time signal that lets both sides see a lost connection (`STREAM_PING`; here a `ping` event, not a
//! comment line: a page is not told of a comment, and has to tell few trades from a lost stream), the most streams open
//! at once (`STREAM_MAX`), and the loop that waits for a move and writes until a write fails.
//! Not shared: what is held. A pair holds the minute being made and the newest rate (a
//! quote, bid and ask); a symbol here holds the trades themselves, because the source states the
//! prices of the trades and no bid or ask, and a screen makes its bars of seconds and minutes of them.
//!
//! - What the screen is sent is what [`crate::tick_bars::recent`] answers when it is asked
//!   every second: `[t, "BUY" | "SELL", price, size]` (the taker's side), in the order received. The
//!   trades come from this machine's receiver ([`crate::crypto_ticks`]) as they arrive, in
//!   memory, not from the day files (which lag by the time the writing down waits to write).
//! - Only while the symbol is being written down (a person started it at this machine's own
//!   screen): nothing is held or sent otherwise, as `recent` answers none. A stream that is open
//!   when it is stopped is told (`writing`, `false`), and when it is started again the stream is
//!   sent the newest trades again (`snapshot`). Starting or stopping it empties what is held, so
//!   trades of a past capture are not shown as new ones.
//! - `snapshot` (`symbol`, `writing`, `seq`, `trades`: the newest [`SNAPSHOT`], or after a start
//!   of the Service the newest the day files hold) at once for each symbol, and again for a symbol
//!   when the stream has fallen more than [`RING`] trades behind. `trades` (`symbol`, `seq`, `trades`)
//!   follows, at most one for a symbol per [`GAP`], at most [`MOST`] in one (a stream that is behind
//!   by more is sent a `snapshot`). `seq` is the number of the newest trade sent (a count of this
//!   run of the Service, from 1): a screen does not apply what it has already.
//! - A screen that lost the connection is given a `snapshot` when it comes back (the `EventSource`
//!   asks again): what it holds is replaced by it, so nothing is repeated, and nothing is lost that
//!   the newest [`SNAPSHOT`] trades hold; trades past that are in the bars written down.
//! - At most [`STREAM_MAX`] streams at once (429 `CRYPTO_STREAM_BUSY`). The capture's answer says how
//!   many are open, and how many events and trades were sent; never a price.
//! - Not to a LAN peer, as the other doors of the crypto screen (lan.rs lets through only what it
//!   names, and this is not named).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fx_live::{STREAM_MAX, STREAM_PING};
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The newest trades of a symbol held in memory (what a screen keeps to make its bars).
pub const RING: usize = 2000;
/// The trades a `snapshot` carries at most.
pub const SNAPSHOT: usize = 2000;
/// The most trades in one `trades` event.
pub const MOST: usize = 1000;
/// The shortest time between two `trades` events of one symbol on one stream: the trades that come
/// in the time are sent together (the first after a quiet is sent at once).
pub const GAP: Duration = Duration::from_millis(50);
/// How long a stream waits for a move at the longest (a change of the writing down is seen then).
const LOOK: Duration = Duration::from_millis(250);

/// One trade as it was received: the trade's own time (UTC ms), the taker's side, the price and the size.
#[derive(Clone, Copy)]
pub struct Trade {
    seq: u64,
    t: i64,
    buy: bool,
    price: f64,
    size: f64,
}

impl Trade {
    fn row(&self) -> Value {
        json!([
            self.t,
            if self.buy { "BUY" } else { "SELL" },
            self.price,
            self.size
        ])
    }
}

/// The trades held of one symbol. `seq` is the number of the newest trade taken: it only goes up (it is not
/// started again when what is held is emptied), so a screen can tell what it has.
#[derive(Default)]
struct Ring {
    seq: u64,
    q: VecDeque<Trade>,
}

impl Ring {
    fn put(&mut self, t: i64, buy: bool, price: f64, size: f64) {
        self.seq += 1;
        if self.q.len() >= RING {
            self.q.pop_front();
        }
        self.q.push_back(Trade {
            seq: self.seq,
            t,
            buy,
            price,
            size,
        });
    }
}

#[derive(Default)]
struct Rings {
    /// Bumped when what is held is emptied: a stream that has not seen it is sent a `snapshot`.
    epoch: u64,
    by: BTreeMap<&'static str, Ring>,
}

#[derive(Default)]
struct Counts {
    opened: u64,
    closed: u64,
    refused: u64,
    max_open: usize,
    events: u64,
    trades: u64,
}

/// What the receiver hands over and the streams read.
pub struct Feed {
    rings: Mutex<Rings>,
    moved: Condvar,
    open: AtomicUsize,
    counts: Mutex<Counts>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One open stream's place among [`STREAM_MAX`].
struct Place(Arc<Feed>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
        lock(&self.0.counts).closed += 1;
    }
}

/// What a stream asks of its owner while it runs: whether a symbol is being written down now, and
/// the trades the day files hold (`[t, side, price, size]`, oldest first) for a first snapshot after the
/// Service was started again (the memory is empty then).
pub trait Source: Send + Sync + 'static {
    fn writing(&self, symbol: &str) -> bool;
    fn written(&self, symbol: &str) -> Vec<Value>;
}

impl Feed {
    pub fn new() -> Arc<Feed> {
        Arc::new(Feed {
            rings: Mutex::default(),
            moved: Condvar::new(),
            open: AtomicUsize::new(0),
            counts: Mutex::default(),
        })
    }

    /// One trade, while its symbol is being written down. Handed over before it is written down,
    /// so that the files seeding a first snapshot never hold one that is sent after (see `seed`).
    pub fn push(&self, symbol: &'static str, t: i64, buy: bool, price: f64, size: f64) {
        lock(&self.rings)
            .by
            .entry(symbol)
            .or_default()
            .put(t, buy, price, size);
        self.moved.notify_all();
    }

    /// Empties what is held: the writing down was started or stopped by a person.
    pub fn clear(&self) {
        let mut rings = lock(&self.rings);
        rings.epoch += 1;
        for ring in rings.by.values_mut() {
            ring.q.clear();
        }
        drop(rings);
        self.moved.notify_all();
    }

    /// The trades of `symbol` held, newest [`SNAPSHOT`] (oldest first), the number of the newest, and
    /// the epoch. With none held and `seed`, the trades the files hold are put in first (under the
    /// lock, so no trade handed over meanwhile is held twice).
    fn snapshot(
        &self,
        symbol: &'static str,
        seed: &dyn Fn() -> Vec<Value>,
    ) -> (Vec<Value>, u64, u64) {
        let mut rings = lock(&self.rings);
        let epoch = rings.epoch;
        let ring = rings.by.entry(symbol).or_default();
        if ring.q.is_empty() {
            for row in seed() {
                if let (Some(t), Some(side), Some(price), Some(size)) = (
                    row[0].as_i64(),
                    row[1].as_str(),
                    row[2].as_f64(),
                    row[3].as_f64(),
                ) {
                    ring.put(t, side == "BUY", price, size);
                }
            }
        }
        let skip = ring.q.len().saturating_sub(SNAPSHOT);
        (
            ring.q.iter().skip(skip).map(Trade::row).collect(),
            ring.seq,
            epoch,
        )
    }

    /// The trades of `symbol` after number `after`, oldest first (at most [`MOST`]), and the number of the
    /// newest sent; `None` when some of them have gone from memory or what is held was emptied since `epoch`
    /// (the stream is sent a snapshot).
    fn after(&self, symbol: &'static str, after: u64, epoch: u64) -> Option<(Vec<Value>, u64)> {
        let rings = lock(&self.rings);
        if rings.epoch != epoch {
            return None;
        }
        let Some(ring) = rings.by.get(symbol) else {
            return Some((Vec::new(), after));
        };
        if ring.seq > after && ring.q.front().is_none_or(|first| first.seq > after + 1) {
            return None;
        }
        let start = ring.q.partition_point(|t| t.seq <= after);
        let rows: Vec<&Trade> = ring.q.iter().skip(start).take(MOST).collect();
        let newest = rows.last().map_or(after, |t| t.seq);
        Some((rows.iter().map(|t| t.row()).collect(), newest))
    }

    /// Counts for the capture's answer: no price.
    pub fn said(&self) -> Value {
        let counts = lock(&self.counts);
        json!({"open": self.open.load(Ordering::SeqCst), "opened": counts.opened,
            "closed": counts.closed, "refused": counts.refused, "max_open": counts.max_open,
            "events": counts.events, "trades": counts.trades})
    }

    /// `GET /api/crypto/stream?symbols=BTC_JPY,ETH_JPY` (every symbol of the table when none are
    /// named). 404 for a symbol that is not in the table, 429 `CRYPTO_STREAM_BUSY` at
    /// [`STREAM_MAX`] open.
    pub fn stream(self: &Arc<Self>, query: &str, source: Arc<dyn Source>) -> Answer {
        let mut symbols: Vec<&'static str> = Vec::new();
        for (key, value) in query.split('&').filter_map(|kv| kv.split_once('=')) {
            if key != "symbols" {
                continue;
            }
            for name in value.split([',', '+']).filter(|n| !n.is_empty()) {
                let Some(symbol) = qrp_data::CRYPTO_SYMBOLS
                    .iter()
                    .copied()
                    .find(|s| *s == name)
                else {
                    return Err(Response::error(
                        404,
                        "NOT_FOUND",
                        "この銘柄は暗号資産の表にありません",
                    ));
                };
                if !symbols.contains(&symbol) {
                    symbols.push(symbol);
                }
            }
        }
        if symbols.is_empty() {
            symbols = qrp_data::CRYPTO_SYMBOLS.to_vec();
        }
        let open = self.open.fetch_add(1, Ordering::SeqCst) + 1;
        if open > STREAM_MAX {
            self.open.fetch_sub(1, Ordering::SeqCst);
            lock(&self.counts).refused += 1;
            return Err(Response::error(
                429,
                "CRYPTO_STREAM_BUSY",
                &format!("暗号資産の押し出しは同時に {STREAM_MAX} 本までです"),
            ));
        }
        {
            let mut counts = lock(&self.counts);
            counts.opened += 1;
            counts.max_open = counts.max_open.max(open);
        }
        // Given back when the stream ends, or when it is never written (dropped).
        let place = Place(Arc::clone(self));
        Ok(Response::event_stream(Box::new(move |out| {
            place.0.serve(out, &symbols, &*source, STREAM_PING);
        })))
    }

    /// The `snapshot` event of `symbol`, the number of the newest trade, the epoch, and how many trades it holds.
    fn snapshot_event(
        &self,
        symbol: &'static str,
        source: &dyn Source,
    ) -> (String, u64, u64, usize) {
        let writing = source.writing(symbol);
        let (trades, seq, epoch) = if writing {
            self.snapshot(symbol, &|| source.written(symbol))
        } else {
            let rings = lock(&self.rings);
            (
                Vec::new(),
                rings.by.get(symbol).map_or(0, |r| r.seq),
                rings.epoch,
            )
        };
        let n = trades.len();
        (
            crate::fx_live::event(
                "snapshot",
                &json!({"symbol": symbol, "writing": writing, "seq": seq, "trades": trades}),
            ),
            seq,
            epoch,
            n,
        )
    }

    /// Writes the events of `symbols` to `out` until a write fails (the reader went away).
    fn serve(
        &self,
        out: &mut dyn Write,
        symbols: &[&'static str],
        source: &dyn Source,
        ping: Duration,
    ) {
        struct Sent {
            seq: u64,
            epoch: u64,
            writing: bool,
            at: Option<Instant>,
        }
        let mut sent: Vec<Sent> = Vec::with_capacity(symbols.len());
        let mut first = String::from("retry: 3000\n\n");
        let mut told = 0u64;
        let mut trades_told = 0u64;
        for symbol in symbols {
            let (text, seq, epoch, n) = self.snapshot_event(symbol, source);
            first.push_str(&text);
            told += 1;
            trades_told += n as u64;
            sent.push(Sent {
                seq,
                epoch,
                writing: source.writing(symbol),
                at: Some(Instant::now()),
            });
        }
        if out
            .write_all(first.as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            return;
        }
        self.add(told, trades_told);
        let mut last_write = Instant::now();
        loop {
            // Within the gap of a symbol just sent, the trades are left to gather (slept, not woken by each: at thousands of
            // trades a second a wake for each is most of the work); else wait for a move (a change of the writing down is seen in LOOK).
            let hold = sent
                .iter()
                .filter_map(|s| s.at)
                .map(|at| GAP.saturating_sub(at.elapsed()))
                .filter(|d| !d.is_zero())
                .min();
            if let Some(hold) = hold {
                std::thread::sleep(hold);
            } else {
                let rings = lock(&self.rings);
                let behind = symbols.iter().zip(&sent).any(|(symbol, mine)| {
                    rings.epoch != mine.epoch
                        || rings.by.get(symbol).is_some_and(|r| r.seq > mine.seq)
                });
                if !behind {
                    drop(
                        self.moved
                            .wait_timeout(rings, LOOK)
                            .unwrap_or_else(|e| e.into_inner()),
                    );
                }
            }
            let mut text = String::new();
            let (mut events, mut trades) = (0u64, 0u64);
            for (symbol, mine) in symbols.iter().zip(sent.iter_mut()) {
                let writing = source.writing(symbol);
                if writing != mine.writing {
                    mine.writing = writing;
                    if writing {
                        let (snap, seq, epoch, n) = self.snapshot_event(symbol, source);
                        text.push_str(&snap);
                        (mine.seq, mine.epoch) = (seq, epoch);
                        events += 1;
                        trades += n as u64;
                    } else {
                        text.push_str(&crate::fx_live::event(
                            "writing",
                            &json!({"symbol": symbol, "writing": false}),
                        ));
                        events += 1;
                    }
                    mine.at = Some(Instant::now());
                    continue;
                }
                if !writing || mine.at.is_some_and(|at| at.elapsed() < GAP) {
                    continue;
                }
                match self.after(symbol, mine.seq, mine.epoch) {
                    None => {
                        let (snap, seq, epoch, n) = self.snapshot_event(symbol, source);
                        text.push_str(&snap);
                        (mine.seq, mine.epoch) = (seq, epoch);
                        mine.at = Some(Instant::now());
                        events += 1;
                        trades += n as u64;
                    }
                    Some((rows, seq)) if !rows.is_empty() => {
                        trades += rows.len() as u64;
                        text.push_str(&crate::fx_live::event(
                            "trades",
                            &json!({"symbol": symbol, "seq": seq, "trades": rows}),
                        ));
                        mine.seq = seq;
                        mine.at = Some(Instant::now());
                        events += 1;
                    }
                    Some(_) => {}
                }
            }
            if text.is_empty() && last_write.elapsed() >= ping {
                text.push_str(&crate::fx_live::event("ping", &json!({})));
            }
            if text.is_empty() {
                continue;
            }
            if out
                .write_all(text.as_bytes())
                .and_then(|()| out.flush())
                .is_err()
            {
                return;
            }
            last_write = Instant::now();
            self.add(events, trades);
        }
    }

    /// The stream of BTC_JPY alone, as a measurement runs it.
    #[cfg(test)]
    pub(crate) fn serve_for_measure(&self, out: &mut dyn Write, source: &dyn Source) {
        self.serve(out, &["BTC_JPY"], source, STREAM_PING);
    }

    fn add(&self, events: u64, trades: u64) {
        let mut counts = lock(&self.counts);
        counts.events += events;
        counts.trades += trades;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// A source the test sets: which symbols are written down, and what the files hold.
    #[derive(Default)]
    struct Fake {
        writing: Mutex<Vec<&'static str>>,
        files: Mutex<Vec<Value>>,
    }

    impl Source for Fake {
        fn writing(&self, symbol: &str) -> bool {
            lock(&self.writing).contains(&symbol)
        }
        fn written(&self, _symbol: &str) -> Vec<Value> {
            lock(&self.files).clone()
        }
    }

    /// A writer the test reads, that fails once told to (the reader went away).
    #[derive(Clone, Default)]
    struct Pipe {
        text: Arc<Mutex<String>>,
        gone: Arc<AtomicBool>,
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.gone.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("gone"));
            }
            lock(&self.text).push_str(std::str::from_utf8(buf).unwrap());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn events(text: &str) -> Vec<(String, Value)> {
        text.split("\n\n")
            .filter_map(|block| {
                let name = block.lines().find_map(|l| l.strip_prefix("event: "))?;
                let data = block.lines().find_map(|l| l.strip_prefix("data: "))?;
                Some((name.to_owned(), serde_json::from_str(data).unwrap()))
            })
            .collect()
    }

    fn wait_for(pipe: &Pipe, what: impl Fn(&str) -> bool) {
        let started = Instant::now();
        while !what(&lock(&pipe.text)) {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{}",
                lock(&pipe.text)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn serving(
        feed: &Arc<Feed>,
        source: &Arc<Fake>,
        symbols: &'static [&'static str],
        pipe: &Pipe,
    ) -> std::thread::JoinHandle<()> {
        let (feed, source, mut out) = (Arc::clone(feed), Arc::clone(source), pipe.clone());
        std::thread::spawn(move || {
            feed.serve(&mut out, symbols, &*source, Duration::from_millis(300))
        })
    }

    /// Every trade pushed (price = its number) as the `trades` and `snapshot` events of a stream hold them.
    fn prices(got: &[(String, Value)]) -> Vec<i64> {
        got.iter()
            .flat_map(|(_, d)| d["trades"].as_array().cloned().unwrap_or_default())
            .map(|row| row[2].as_f64().unwrap() as i64)
            .collect()
    }

    #[test]
    fn a_stream_sends_a_snapshot_then_the_trades_together_and_stops_when_the_reader_goes() {
        let (feed, source) = (Feed::new(), Arc::new(Fake::default()));
        *lock(&source.writing) = vec!["BTC_JPY"];
        for p in 1..=3 {
            feed.push("BTC_JPY", 1_000 + p, p % 2 == 0, p as f64, 0.5);
        }
        let pipe = Pipe::default();
        let serving = serving(&feed, &source, &["BTC_JPY", "ETH_JPY"], &pipe);
        wait_for(&pipe, |t| t.matches("event: snapshot").count() == 2);
        let got = events(&lock(&pipe.text));
        assert_eq!(got[0].1["symbol"], "BTC_JPY");
        assert_eq!(got[0].1["writing"], true);
        assert_eq!(
            got[0].1["trades"],
            json!([
                [1001, "SELL", 1.0, 0.5],
                [1002, "BUY", 2.0, 0.5],
                [1003, "SELL", 3.0, 0.5]
            ])
        );
        // A symbol not being written down: none, and said so.
        assert_eq!(
            (
                got[1].1["symbol"].clone(),
                got[1].1["writing"].clone(),
                got[1].1["trades"].clone()
            ),
            (json!("ETH_JPY"), json!(false), json!([]))
        );
        // A burst is sent together (few events), each trade once and in order.
        for p in 4..=203 {
            feed.push("BTC_JPY", 1_000 + p, true, p as f64, 0.1);
        }
        wait_for(&pipe, |t| prices(&events(t)).len() == 203);
        let got = events(&lock(&pipe.text));
        assert_eq!(prices(&got), (1..=203).collect::<Vec<_>>());
        let sent = got.iter().filter(|(n, _)| n == "trades").count();
        assert!((1..=3).contains(&sent), "{sent}");
        // Quiet: a comment line. Then the reader goes: the stream ends at its next write.
        wait_for(&pipe, |t| t.contains("event: ping"));
        pipe.gone.store(true, Ordering::SeqCst);
        feed.push("BTC_JPY", 9_999, true, 9.0, 1.0);
        serving.join().unwrap();
        let said = feed.said();
        assert!(said["trades"].as_u64().unwrap() >= 203, "{said}");
        assert_eq!(said["opened"], 0, "{said}");
    }

    #[test]
    fn a_stream_that_comes_back_is_given_the_newest_trades_once_and_one_that_fell_behind_a_snapshot()
     {
        let (feed, source) = (Feed::new(), Arc::new(Fake::default()));
        *lock(&source.writing) = vec!["BTC_JPY"];
        // The first stream saw 1..=10, then went (the page lost its connection).
        for p in 1..=10 {
            feed.push("BTC_JPY", p, true, p as f64, 1.0);
        }
        let first = Pipe::default();
        let a = serving(&feed, &source, &["BTC_JPY"], &first);
        wait_for(&first, |t| t.contains("event: snapshot"));
        first.gone.store(true, Ordering::SeqCst);
        // Trades come in while it is away; it comes back (a new stream): one snapshot of them all, no repeat of the old stream's.
        for p in 11..=20 {
            feed.push("BTC_JPY", p, true, p as f64, 1.0);
        }
        a.join().unwrap_or(());
        let second = Pipe::default();
        let b = serving(&feed, &source, &["BTC_JPY"], &second);
        wait_for(&second, |t| t.contains("event: snapshot"));
        let got = events(&lock(&second.text));
        assert_eq!(prices(&got), (1..=20).collect::<Vec<_>>());
        // And on going on: only the new trades, none twice.
        for p in 21..=25 {
            feed.push("BTC_JPY", p, false, p as f64, 1.0);
        }
        wait_for(&second, |t| prices(&events(t)).len() == 25);
        let got = events(&lock(&second.text));
        assert_eq!(prices(&got), (1..=25).collect::<Vec<_>>());
        // A stream that fell behind by more than the memory holds is given a snapshot (not a hole).
        for p in 26..=(26 + RING as i64 + 50) {
            feed.push("BTC_JPY", p, true, p as f64, 1.0);
        }
        wait_for(&second, |t| {
            events(t).iter().filter(|(n, _)| n == "snapshot").count() == 2
        });
        let got = events(&lock(&second.text));
        let snap = got.iter().rev().find(|(n, _)| n == "snapshot").unwrap();
        let rows = snap.1["trades"].as_array().unwrap();
        assert_eq!(rows.len(), RING);
        assert_eq!(rows.last().unwrap()[2], (26 + RING as i64 + 50) as f64);
        second.gone.store(true, Ordering::SeqCst);
        feed.push("BTC_JPY", 99_999, true, 1.0, 1.0);
        b.join().unwrap();
    }

    #[test]
    fn stopping_the_writing_down_tells_the_stream_and_starting_it_again_sends_only_new_trades() {
        let (feed, source) = (Feed::new(), Arc::new(Fake::default()));
        *lock(&source.writing) = vec!["BTC_JPY"];
        feed.push("BTC_JPY", 1, true, 1.0, 1.0);
        let pipe = Pipe::default();
        let serving = serving(&feed, &source, &["BTC_JPY"], &pipe);
        wait_for(&pipe, |t| t.contains("event: snapshot"));
        // Stopped: told, and what is held is gone (a person stopped it at the screen).
        lock(&source.writing).clear();
        feed.clear();
        wait_for(&pipe, |t| t.contains("event: writing"));
        // A trade of the time it is not written down is not held (the receiver hands none over).
        // Started again: a snapshot of what is new.
        feed.push("BTC_JPY", 5, true, 5.0, 1.0);
        lock(&source.writing).push("BTC_JPY");
        wait_for(&pipe, |t| {
            events(t).iter().filter(|(n, _)| n == "snapshot").count() == 2
        });
        let got = events(&lock(&pipe.text));
        let again = got.iter().rev().find(|(n, _)| n == "snapshot").unwrap();
        assert_eq!(again.1["trades"], json!([[5, "BUY", 5.0, 1.0]]));
        pipe.gone.store(true, Ordering::SeqCst);
        feed.push("BTC_JPY", 6, true, 6.0, 1.0);
        serving.join().unwrap();
    }

    #[test]
    fn after_a_start_of_the_service_the_first_snapshot_is_of_the_files_and_never_holds_a_trade_twice()
     {
        let (feed, source) = (Feed::new(), Arc::new(Fake::default()));
        *lock(&source.writing) = vec!["BTC_JPY"];
        *lock(&source.files) = vec![json!([1, "BUY", 1.0, 1.0]), json!([2, "SELL", 2.0, 1.0])];
        let pipe = Pipe::default();
        let serving = serving(&feed, &source, &["BTC_JPY"], &pipe);
        wait_for(&pipe, |t| t.contains("event: snapshot"));
        // The files are put in once; a trade handed over after is sent once, and a second stream is not seeded again.
        feed.push("BTC_JPY", 3, true, 3.0, 1.0);
        wait_for(&pipe, |t| prices(&events(t)).len() == 3);
        let second = Pipe::default();
        let other = serving_symbols(&feed, &source, &second);
        wait_for(&second, |t| t.contains("event: snapshot"));
        assert_eq!(prices(&events(&lock(&second.text))), vec![1, 2, 3]);
        for p in [&pipe, &second] {
            p.gone.store(true, Ordering::SeqCst);
        }
        feed.push("BTC_JPY", 4, true, 4.0, 1.0);
        serving.join().unwrap();
        other.join().unwrap();
    }

    fn serving_symbols(
        feed: &Arc<Feed>,
        source: &Arc<Fake>,
        pipe: &Pipe,
    ) -> std::thread::JoinHandle<()> {
        serving(feed, source, &["BTC_JPY"], pipe)
    }

    #[test]
    fn streams_are_limited_unknown_symbols_refused_and_a_place_is_given_back() {
        let (feed, source) = (Feed::new(), Arc::new(Fake::default()));
        let src: Arc<dyn Source> = source;
        assert_eq!(
            feed.stream("symbols=DOGE_JPY", Arc::clone(&src))
                .err()
                .unwrap()
                .status,
            404
        );
        let open: Vec<Response> = (0..STREAM_MAX)
            .map(|_| {
                feed.stream("symbols=BTC_JPY,ETH_JPY", Arc::clone(&src))
                    .ok()
                    .unwrap()
            })
            .collect();
        assert_eq!(open[0].content_type, "text/event-stream");
        let busy = feed.stream("", Arc::clone(&src)).err().unwrap();
        assert_eq!(busy.status, 429);
        assert!(String::from_utf8_lossy(&busy.body).contains("CRYPTO_STREAM_BUSY"));
        // One that ends gives its place back; so does one never written (dropped).
        let mut open = open.into_iter();
        let mut first = open.next().unwrap();
        let pipe = Pipe::default();
        pipe.gone.store(true, Ordering::SeqCst);
        (first.stream.take().unwrap())(&mut pipe.clone());
        assert!(feed.stream("", Arc::clone(&src)).is_ok());
        drop(open);
        assert_eq!(feed.open.load(Ordering::SeqCst), 0);
    }
}
