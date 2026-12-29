//! The currency bars made from the live rates (the user's decision, 2026-11-25: 「リアルタイム側で
//! 貯めれるはずだから先そっち」): a provider that grants `market.subscribe` quotes for `FX`
//! (gmo-fx 0.3.0, GMO's public WebSocket ticker) streams `market.quote`; the Service makes
//! one-minute bars of BID and ASK from them (open, high, low, close, the count of rates).
//!
//! - The bar being made is kept in memory for the screen (`GET /api/fx/live/<pair>`); a finished
//!   bar is appended to `<data_root>/fx/live/<PAIR>/<UTC day>.ndjson`, apart from the history
//!   (`fx_bar_m1`, which takes only the source's own final bars; provider.md §3.3).
//! - A bar is finished when a rate of a later minute comes, or [`SETTLE_MS`] after its minute
//!   ended with no rate since. A rate of a minute already finished is not used (`late`).
//! - A bar that may lack rates (the provider's connection to its source was lost, or its epoch
//!   changed, while it was made, or the provider's numbers skipped notifications in a stretch
//!   touching its minute) is written with `gap: true`.
//! - Only providers whose currency history the person confirmed the terms of are listened to
//!   (provider_hub.rs): the same conditions cover these bars.
//! - Each minute one line `fx_live` goes to the currency log (fx/log): bars written, rates,
//!   late rates, gaps and the delay from a rate's own time to its arrival, and pair by pair
//!   (`pairs`) the rates, the longest delay and how long after its minute the bar was finished;
//!   never a price.
//! - Pushing to the screens: `GET /api/fx/stream?pairs=USD_JPY,EUR_JPY` (server-sent events)
//!   sends each pair's state at once (`snapshot`, the shape of `/api/fx/live/<pair>`), then the
//!   newest rate and bar being made (`live`, at most once per [`STREAM_GAP`] for each pair; the
//!   rates between are not sent) and each finished bar (`bar`). A `ping` event every
//!   [`STREAM_PING`] of quiet lets both sides see a lost connection (an event, not a comment
//!   line: the page's `EventSource` does not hand a comment on). At most [`STREAM_MAX`] at once
//!   (429 `FX_STREAM_BUSY`). Each minute one line `fx_stream`: the open streams and the events
//!   sent, thinned and the streams closed; never a price.
//! - Comparing with the source's own bars (`fx_bar_m1`): `GET /api/fx/live/<pair>/compare/<day>`
//!   writes one line `fx_live_compare` (counts and differences in pips).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use qrp_data::{FX_MINUTE_MICROS, FX_PAIRS, FX_REAL_PAIRS, FxFrame, fx_pip_size};
use qrp_provider::{Event, Listener, Session};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::Response;

type Answer = Result<Response, Response>;

const MINUTE_MS: i64 = 60_000;
/// How long after its minute ended a bar with no later rate is finished.
pub const SETTLE_MS: i64 = 3_000;

/// How far ahead of the Service's clock a rate's own time may be and still be taken as it is
/// (旧Issue 1837 D2). A rate ahead by more is taken at the clock's time: it closes no bar before
/// its minute is over and is not the newest rate by a time that real rates cannot reach. A
/// source whose clock runs ahead all the time (measured at 2 to 4 seconds) has every rate taken
/// at the time it came, so that no bar waits for ever and no rate is dropped as late.
pub const AHEAD_MS: i64 = SETTLE_MS;
/// How long a stretch of skipped notifications is kept after its end: longer than a bar waits
/// for its rates, so a bar begun later in a minute the stretch touches still gets the mark.
const HOLE_KEPT_MS: i64 = 10 * MINUTE_MS;
/// A high or low of a bar made here within this of the source's own is the same (pips).
const SAME_PIPS: f64 = 0.05;
/// The finished bars of each pair kept in memory for the screen.
const RECENT: usize = 240;
/// The shortest time between two `live` events of one pair on one stream.
pub const STREAM_GAP: Duration = Duration::from_millis(200);
/// A `ping` event this often on a stream that has sent nothing.
pub const STREAM_PING: Duration = Duration::from_secs(15);
/// The most streams open at once.
pub const STREAM_MAX: usize = 16;

/// Whether the market of `pair` is closed for the weekend at `ms` (UTC): the made-up pair's
/// never is ([`closed_for_the_weekend`] is the real pairs').
pub fn pair_closed_for_the_weekend(pair: &str, ms: i64) -> bool {
    pair != crate::fx_synthetic::PAIR && closed_for_the_weekend(ms)
}

/// Whether the market is closed for the weekend at `ms` (UTC): the currency market's hours
/// ([`qrp_data::Market::Fx`]). No bar is made of a rate of these hours, and a bar of them
/// written before this rule is not read.
pub fn closed_for_the_weekend(ms: i64) -> bool {
    qrp_data::Market::Fx.closed(ms)
}

/// Whether the weekend's hours are kept under `data_root`: not where the values are invented
/// ([`crate::demo::synthetic_place`]), whose rates come on every day, so that a screen can be
/// filmed on a weekend too. Only the bars made of the rates and the ticker follow this; orders do not.
pub fn keeps_weekends(data_root: &Path) -> bool {
    !crate::demo::synthetic_place(data_root)
}

/// [`keeps_weekends`] for the bars of `pair`: the made-up pair's rates come on every day
/// wherever it is kept.
pub(crate) fn pair_keeps_weekends(data_root: &Path, pair: &str) -> bool {
    pair != crate::fx_synthetic::PAIR && keeps_weekends(data_root)
}

/// When the market opens again (UTC ms: Monday 07:00 in Japan), while it is closed for the
/// weekend at `ms`; none while it is open.
pub fn weekend_opens_at(ms: i64) -> Option<i64> {
    qrp_data::Market::Fx.opens_at(ms)
}

/// The lines of the days' files read so far, by file: a day's file only grows (a line is
/// added when a bar is finished), and a judgement of every pair reads it every minute, so
/// the lines read once are kept and only what was added since is read (reading and telling
/// the whole day again was most of joining the live bars: up to 1,440 lines a pair). A file
/// as long as when it was read, written at the same time, is not opened. At most
/// [`DAYS_KEPT_BYTES`]: beyond it the files not read for the longest go. A file that does
/// not go on from what was read (shorter, or other bytes where the lines kept ended:
/// removed and made again, written over) is read whole again.
static DAYS_KEPT: Mutex<Option<DaysKept>> = Mutex::new(None);

/// The most the lines kept of the days' files take: two days of every pair are some 4 MB.
const DAYS_KEPT_BYTES: usize = 8 << 20;

/// The last bytes of the lines kept of a file that are compared with the file's.
const DAY_END_BYTES: usize = 64;

#[derive(Default)]
struct DaysKept {
    days: BTreeMap<PathBuf, DayKept>,
    turn: u64,
}

#[derive(Default)]
struct DayKept {
    /// The bytes of the file told in `bars` (whole lines), and the last of them.
    read: u64,
    end: Vec<u8>,
    bars: Vec<Bar>,
    /// The file's length and when it was written, when it was last read: `bars` and `last`
    /// are all it tells while these are the same.
    seen: Option<(u64, std::time::SystemTime)>,
    /// A last line without its end, as it read then (read again with its end).
    last: Vec<Bar>,
    /// The turn it was last read at.
    used: u64,
}

impl DaysKept {
    fn bytes(&self) -> usize {
        self.days
            .values()
            .map(|day| (day.bars.capacity() + day.last.capacity()) * std::mem::size_of::<Bar>())
            .sum()
    }
}

fn bars_told(text: &str, bars: &mut Vec<Bar>) {
    bars.extend(
        text.lines()
            .filter_map(|line| serde_json::from_str::<Bar>(line).ok()),
    );
}

impl DayKept {
    /// Reads what the file at `path` holds after the lines kept; `None` when it does not go
    /// on from them, or does not read.
    fn go_on(&mut self, path: &Path, seen: (u64, std::time::SystemTime)) -> Option<()> {
        use std::io::{Read, Seek};
        if seen.0 < self.read {
            return None;
        }
        let back = self.end.len() as u64;
        let mut added = Vec::new();
        let mut file = std::fs::File::open(path).ok()?;
        file.seek(std::io::SeekFrom::Start(self.read - back)).ok()?;
        file.read_to_end(&mut added).ok()?;
        let added = added.strip_prefix(self.end.as_slice())?;
        // Whole lines are kept; a last one without its end is told this time only.
        let ended = added
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        let (lines, rest) = added.split_at(ended);
        // (A line is one write, so the lines never end inside a character.)
        let lines = std::str::from_utf8(lines).ok()?;
        bars_told(lines, &mut self.bars);
        self.read += ended as u64;
        self.end.extend_from_slice(lines.as_bytes());
        let over = self.end.len().saturating_sub(DAY_END_BYTES);
        self.end.drain(..over);
        self.last.clear();
        bars_told(&String::from_utf8_lossy(rest), &mut self.last);
        self.seen = Some(seen);
        Some(())
    }
}

/// Gives `each` every bar the file at `path` tells, in the order written (a line that does
/// not read is left out; no file, none): as reading the whole file would, from the lines
/// kept of it and the bytes added since ([`DAYS_KEPT`]).
fn lines_of(path: &Path, each: &mut dyn FnMut(&Bar)) {
    let seen = std::fs::metadata(path)
        .and_then(|file| Ok((file.len(), file.modified()?)))
        .ok();
    let mut all = lock(&DAYS_KEPT);
    let all = all.get_or_insert_default();
    let Some(seen) = seen else {
        // Not there (or not read): nothing of it is kept.
        all.days.remove(path);
        return;
    };
    all.turn += 1;
    let turn = all.turn;
    let mut kept = all.days.remove(path).unwrap_or_default();
    if kept.seen != Some(seen) && kept.go_on(path, seen).is_none() {
        kept = DayKept::default();
        if kept.go_on(path, seen).is_none() {
            return;
        }
    }
    kept.used = turn;
    kept.bars.iter().chain(&kept.last).for_each(each);
    all.days.insert(path.to_path_buf(), kept);
    while all.bytes() > DAYS_KEPT_BYTES {
        let Some(oldest) = all
            .days
            .iter()
            .min_by_key(|(_, day)| day.used)
            .map(|(path, _)| path.clone())
        else {
            break;
        };
        all.days.remove(&oldest);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One minute of BID and ASK made from the rates. Times are UTC milliseconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    /// The minute's first instant.
    pub t: i64,
    pub bid: [f64; 4],
    pub ask: [f64; 4],
    pub ticks: u32,
    /// The times of the first and the last rate in it (the source's times).
    pub first: i64,
    pub last: i64,
    /// It may lack rates (the connection was lost while it was made).
    #[serde(default)]
    pub gap: bool,
    /// When the high and the low were made, in milliseconds from the minute's first instant
    /// (the source's time of the earliest rate at that value): BID high, BID low, ASK high,
    /// ASK low (2026-11-28, the user's decision). Bars written before
    /// have none. Measured (2 days, 12 pairs): these bars' high and low were the source's own
    /// (`fx_bar_m1`) in 99.8% of the minutes; where not, the time is of the rates seen here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hl_ms: Option<[u32; 4]>,
}

impl Bar {
    fn new(t: i64, bid: f64, ask: f64, at: i64) -> Bar {
        Bar {
            t,
            bid: [bid; 4],
            ask: [ask; 4],
            ticks: 1,
            first: at,
            last: at,
            gap: false,
            hl_ms: Some([Self::offset(t, at); 4]),
        }
    }

    /// Milliseconds from the minute's first instant `t` to `at` (within the minute).
    fn offset(t: i64, at: i64) -> u32 {
        (at - t).clamp(0, MINUTE_MS - 1) as u32
    }

    fn add(&mut self, bid: f64, ask: f64, at: i64) {
        let o = Self::offset(self.t, at);
        let mut hl = self.hl_ms.unwrap_or([o; 4]);
        for (i, (side, value)) in [(&mut self.bid, bid), (&mut self.ask, ask)]
            .into_iter()
            .enumerate()
        {
            // A new extreme, or the same value seen earlier by its own time (rates can come out
            // of order): the earliest rate at the extreme is kept.
            if value > side[1] || (value == side[1] && o < hl[2 * i]) {
                hl[2 * i] = o;
            }
            if value < side[2] || (value == side[2] && o < hl[2 * i + 1]) {
                hl[2 * i + 1] = o;
            }
            side[1] = side[1].max(value);
            side[2] = side[2].min(value);
            // Open and close are the rates of the earliest and the latest time (rates can come
            // out of order, or again after a new connection). Of two rates at one time, the one
            // that came later is the later: it is the close and not the open.
            if at < self.first {
                side[0] = value;
            }
            if at >= self.last {
                side[3] = value;
            }
        }
        self.hl_ms = Some(hl);
        self.ticks += 1;
        self.first = self.first.min(at);
        self.last = self.last.max(at);
    }
}

#[derive(Default)]
struct Pair {
    provider: String,
    current: Option<Bar>,
    recent: VecDeque<Bar>,
    /// The last rate: BID, ASK, its time, when it came.
    last: Option<(f64, f64, i64, i64)>,
    /// Counts the rates taken (a stream sends `live` when it moved).
    rev: u64,
    /// Counts the bars finished (a stream sends the bars it has not sent).
    finished: u64,
    /// A bar was begun since the Service started. The first one begins wherever in its
    /// minute the first rate came, so it is written with `gap`.
    begun: bool,
}

/// What a minute's line `fx_stream` counts.
#[derive(Default)]
struct StreamCounts {
    opened: u32,
    closed: u32,
    refused: u32,
    events: u64,
    thinned: u64,
    max_open: usize,
}

/// What a minute's line of the log counts.
#[derive(Default)]
struct Minute {
    written: u32,
    ticks: u64,
    late: u64,
    /// Rates whose own time was ahead of the clock by more than [`AHEAD_MS`] (taken at the
    /// clock's time), and the most they were ahead (ms; 旧Issue 1837 D2).
    ahead: u64,
    ahead_max_ms: i64,
    /// Rates told to the check of the exits that were old when they came: of a minute already
    /// finished, so that no bar has them (`late`) and they are the newest by their time; and
    /// the oldest of them (ms; 旧Issue 1837 D1). Counted, the check is as before.
    old_told: u64,
    old_told_max_ms: i64,
    /// Notifications of a rate whose (epoch, number) came before: taken once.
    duplicate: u64,
    /// The rates of the hours the market is closed for the weekend (no bar is made of them).
    closed: u64,
    unreadable: u64,
    /// Rates whose bid is above the ask (taken as they are; counted only, 旧Issue 1784).
    crossed: u64,
    gaps: u32,
    delay_max_ms: i64,
    delay_sum_ms: i64,
    /// From the provider sending a rate (its event's `at`) to the Service taking it: the
    /// relay (pipe, the connection thread's wait). Counted in [`RELAY_LE`] steps.
    relay: Spread,
    /// From the rate's own time `t` (the source's clock) to the provider sending it.
    source: Spread,
    write_errors: u32,
    by_pair: BTreeMap<&'static str, PairMinute>,
}

/// The upper ends (ms) of the steps a delay is counted in; the last counts the rest.
const RELAY_LE: [i64; 7] = [1, 5, 20, 50, 100, 200, 500];

/// Delays of a minute: how many, their sum, the longest, and how many in each [`RELAY_LE`] step.
#[derive(Default)]
struct Spread {
    n: u64,
    sum_ms: i64,
    max_ms: i64,
    steps: [u64; RELAY_LE.len() + 1],
}

impl Spread {
    fn add(&mut self, ms: i64) {
        self.n += 1;
        self.sum_ms += ms;
        self.max_ms = if self.n == 1 { ms } else { self.max_ms.max(ms) };
        let i = RELAY_LE
            .iter()
            .position(|le| ms <= *le)
            .unwrap_or(RELAY_LE.len());
        self.steps[i] += 1;
    }

    fn json(&self) -> Value {
        let mut le = serde_json::Map::new();
        for (i, n) in self.steps.iter().enumerate() {
            let key = RELAY_LE.get(i).map_or("more".to_owned(), |v| v.to_string());
            le.insert(key, json!(n));
        }
        json!({"n": self.n, "mean_ms": self.sum_ms / self.n.max(1) as i64, "max_ms": self.max_ms, "le": le})
    }
}

/// One pair's part of a minute's line: its rates, the longest delay of one, and how long
/// after its minute ended the bar finished in this minute was finished (by a rate of the next
/// minute, or [`SETTLE_MS`] after with none).
#[derive(Default)]
struct PairMinute {
    ticks: u64,
    delay_max_ms: i64,
    finish_lag_ms: Option<i64>,
}

pub struct FxLive {
    data_root: PathBuf,
    /// How far ahead of the clock a rate's own time may be (ms) before it is taken at the
    /// clock's time ([`AHEAD_MS`]); [`FxLive::new`] sets it. A set made with [`FxLive::with_clock`]
    /// takes every rate at its own time, whatever its clock says: the clocks of the cases that
    /// use it stand still while their rates go on.
    ahead_ms: AtomicI64,
    /// [`keeps_weekends`] of the data root, read once.
    weekends: bool,
    pairs: Mutex<BTreeMap<&'static str, Pair>>,
    /// The epoch each provider's quotes came in last.
    epochs: Mutex<BTreeMap<String, String>>,
    /// The stretches (provider, from, to; UTC ms) a provider's numbers skipped notifications in
    /// (provider.md §7: the stretch lacking is handed on as a gap): a bar of a minute touching
    /// one is made with `gap: true`. Kept [`HOLE_KEPT_MS`] after their end.
    holes: Mutex<Vec<(String, i64, i64)>>,
    minute: Mutex<(i64, Minute)>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    /// Bumped when a pair's state moved; the streams wait on it.
    moved: (Mutex<u64>, Condvar),
    open_streams: AtomicUsize,
    streams: Mutex<StreamCounts>,
    /// Told the pair of each finished bar (the pair's signals look at it, fx_watch.rs).
    finished: Mutex<Option<Finished>>,
    rated: Mutex<Option<Rated>>,
    /// The closes of the last stored bars, read once for a weekend (its opening time).
    stored_last: Mutex<Option<(i64, StoredLast)>>,
    /// The last minute told as settled, and who is told ([`FxLive::on_settled`]).
    settled: Mutex<(i64, Option<Settled>)>,
    /// The rates written down for a while, when a person started that (fx_ticks.rs).
    ticks: Arc<crate::fx_ticks::Capture>,
    /// The made-up pair's rates written down under its place, while the pair is on
    /// (fx_ticks.rs). Looked at for that pair's rates alone.
    made_up_ticks: Mutex<Option<Arc<crate::fx_ticks::Capture>>>,
}

/// What [`FxLive::on_settled`] is given.
pub type Settled = Box<dyn Fn() + Send + Sync>;

/// What [`FxLive::on_rate`] is given: the pair, the BID, the ASK and the rate's own time (UTC
/// ms). It is called under the receiver's locks at every rate, so it only looks and hands on.
pub type Rated = Box<dyn Fn(&'static str, f64, f64, i64) + Send + Sync>;

/// Each pair's `(bid, ask, t)` of [`FxLive::stored_last`].
type StoredLast = Vec<(&'static str, f64, f64, i64)>;

/// What [`FxLive::on_finished`] is given. It is called under the receiver's locks, so it only
/// hands the pair on (to a thread of its own).
pub type Finished = Box<dyn Fn(&'static str, Closing) + Send + Sync>;

/// How a bar was finished, for the path from a rate to what is done about it (the log line
/// `fx_path`). Times are UTC ms.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Closing {
    /// The beginning of the bar's minute.
    pub bar: i64,
    /// The rate of the next minute that finished it: its own time, and when the provider
    /// sent it (when its notification says). `None`: no rate came, and the bar was finished
    /// [`SETTLE_MS`] after its minute.
    pub rate: Option<(i64, Option<i64>)>,
    /// When the Service finished it (with that rate in hand).
    pub finished: i64,
}

/// The most days back from now the bars after the source's own are read for
/// ([`FxLive::bars_after`]).
pub const TAIL_DAYS: i64 = 10;

/// The bars made from the live rates after a minute, for a judgement: in time order, one of a
/// minute. `gaps`: those that may lack rates (`gap`, or a minute written more than once, of
/// which the last is kept).
#[derive(Default, Debug, PartialEq)]
pub struct Tail {
    pub bars: Vec<qrp_data::FxBar>,
    pub gaps: usize,
    /// The bars left out of `bars` because the rates did not move ([`drop_unchanged`]).
    pub unchanged_dropped: usize,
    /// The bars left out because the source's own bars are final up to a time after them, and
    /// it has none for their minute (they are not the source's: 旧Issue 1907, the closure of
    /// 2026-12-25).
    pub unofficial_dropped: usize,
    /// How many bars at the end of the minutes read (those left out too) are an unchanged run
    /// still going on ([`UNCHANGED_FROM`] of them or more leave bars out).
    pub unchanged_end: usize,
}

/// A bar is unchanged when its four BID and four ASK values are one value each, the closes of
/// the bar before it (at most [`UNCHANGED_GAP_MINUTES`] minutes before): the rates did not move
/// in it (a feed that repeats its last rate while the market is closed, 旧Issue 1907). This many
/// unchanged bars in a row, and a bar after them is left out of the bars a judgement or a chart
/// is given ([`drop_unchanged`]): the judgement is not taken further while the rates stand
/// still, so a bar that is only the passing of time is no bar of `max_bars` or of an exit. The
/// bars before stay (they were judged as they came, and a judgement is not taken back). An entry
/// decided while bars are left out is written down and not handed to the orders' worker (an
/// exit is). **既定**: 15. The runs of ordinary business days seen are 4 to 9 minutes (around
/// 07:00 JST, 3 pairs over 10 days; 12 pairs for 1 day only), and the longest, 29 minutes, was
/// a stop of the source with the rates still coming (2026-12-15): 15 is 6 more than the ordinary
/// longest, so a quiet stretch of the sample's kind is not left out, and the 29 minutes are left
/// out from the 15th. A longer boundary leaves more of a run in `max_bars`' count (at most
/// 14 bars of a closure).
pub const UNCHANGED_FROM: usize = 15;
/// An entry decided while an unchanged run is this long or longer (or while bars of one are
/// left out) is written down and not handed to the orders' worker (an exit is): bars before
/// [`UNCHANGED_FROM`] are judged as they came, and the entries they decide are not sent from the
/// rates that stand still. **既定**: 10, one more than the longest run of an ordinary day seen (9
/// minutes, around 07:00 JST; 3 pairs over 10 days, 12 pairs for 1 day only): such a run stops
/// no entry, and the 29 minutes of 2026-12-15 stop them from the 10th.
pub const FLAT_HOLD_FROM: usize = 10;
/// A bar is of the run of the one before it when that is at most this many minutes before
/// (a minute lacking in a stale feed does not begin the count again).
pub const UNCHANGED_GAP_MINUTES: i64 = 5;

/// Leaves out of `bars` (in time order, one of a minute): every bar from the [`UNCHANGED_FROM`]th
/// of an unchanged run on, and every bar before the time the source's bars are final to (the
/// source has none for its minute: it is not one of the source's). Only what the bars before a
/// bar show decides whether a run leaves it out, so the bars a judgement is given of a run are
/// the same whenever it is made (a bar that was judged is not left out afterwards by the run).
/// `source.stored` are the last bars the source's own history holds before them (in time
/// order): the run goes on from them, as the bars the history holds are given as they are.
/// Returns the bars left out by the run, the bars left out as not the source's, and the length
/// of the run the bars end with (all of its bars counted, those left out too).
fn drop_unchanged(source: Source<'_>, bars: &mut Vec<qrp_data::FxBar>) -> (usize, usize, usize) {
    let steady = |bar: &qrp_data::FxBar| {
        bar.bid.iter().all(|v| *v == bar.bid[0]) && bar.ask.iter().all(|v| *v == bar.ask[0])
    };
    let final_to = source.final_through.map(|through| through * 1000);
    let (mut run, mut dropped, mut unofficial) = (0usize, 0usize, 0usize);
    let mut kept = Vec::with_capacity(bars.len());
    let mut before: Option<qrp_data::FxBar> = None;
    let given = bars.len();
    for (n, bar) in source
        .stored
        .iter()
        .copied()
        .chain(bars.drain(..))
        .enumerate()
    {
        let same = before.as_ref().is_some_and(|before| {
            let apart = bar.open_time - before.open_time;
            (1..=UNCHANGED_GAP_MINUTES * FX_MINUTE_MICROS).contains(&apart)
                && steady(&bar)
                && bar.bid[0] == before.bid[3]
                && bar.ask[0] == before.ask[3]
        });
        run = if same { run + 1 } else { 0 };
        before = Some(bar);
        if n < source.stored.len() {
            continue;
        }
        if final_to.is_some_and(|to| bar.open_time < to) {
            unofficial += 1;
        } else if run >= UNCHANGED_FROM {
            dropped += 1;
        } else {
            kept.push(bar);
        }
    }
    debug_assert!(kept.len() + dropped + unofficial == given);
    *bars = kept;
    (dropped, unofficial, run)
}

/// What the source's own bars say of the minutes the live bars are read after.
#[derive(Clone, Copy, Default)]
pub struct Source<'a> {
    /// The last bars it holds ([`stored_end`]).
    pub stored: &'a [qrp_data::FxBar],
    /// The time (UTC ms) its bars are final before: the rounds have asked for them, and the
    /// minutes before it with no bar have none at the source
    /// ([`crate::fx_follow::round_through`]).
    pub final_through: Option<i64>,
}

/// The last bars of `pair` the view holds (as many as [`drop_unchanged`] needs to know whether
/// a run goes on from them), searched from `back` (UTC microseconds).
pub fn stored_end(view: &qrp_data::View, pair: &str, back: i64) -> Vec<qrp_data::FxBar> {
    let chunks = view.fx_bars_m1(pair, back, i64::MAX);
    let mut columns: Vec<qrp_data::FxBarColumns<'_>> =
        chunks.iter().map(qrp_data::FxBarColumns::new).collect();
    columns.sort_by_key(|c| c.open_times.last().copied());
    let mut bars = Vec::new();
    'newest: for c in columns.iter().rev() {
        for i in (0..c.open_times.len()).rev() {
            if bars.len() > UNCHANGED_FROM {
                break 'newest;
            }
            bars.push(qrp_data::FxBar {
                open_time: c.open_times[i],
                bid: std::array::from_fn(|v| c.bid[v][i]),
                ask: std::array::from_fn(|v| c.ask[v][i]),
            });
        }
    }
    bars.reverse();
    bars
}

impl FxLive {
    pub fn new(data_root: &Path) -> Arc<FxLive> {
        let live = Self::with_clock(data_root, Box::new(|| crate::clock::now_millis() as i64));
        live.limit_rates_ahead_of_the_clock();
        live
    }

    /// From now on a rate whose own time is ahead of the clock by more than [`AHEAD_MS`] is taken
    /// at the clock's time (旧Issue 1837 D2).
    pub fn limit_rates_ahead_of_the_clock(&self) {
        self.ahead_ms.store(AHEAD_MS, Ordering::Relaxed);
    }

    pub fn with_clock(data_root: &Path, now: Box<dyn Fn() -> i64 + Send + Sync>) -> Arc<FxLive> {
        let live = Self::empty(data_root, now);
        live.read_back();
        live
    }

    /// The finished bars of the last hours go back into memory from the days' files, so that
    /// the screen has no hole after the Service is started again (the newest [`RECENT`] of
    /// each pair, among those of [`RECENT`] minutes back from now; a minute written twice is
    /// its last line). One line `fx_live_read_back` goes to the currency log.
    fn read_back(&self) {
        let now = (self.now)();
        let started = Instant::now();
        let mut pairs = lock(&self.pairs);
        let mut counts = serde_json::Map::new();
        for pair in FX_PAIRS.iter().copied() {
            let after = now - (RECENT as i64 + 1) * MINUTE_MS;
            let mut bars: Vec<Bar> = Vec::new();
            for bar in self.lines_after(pair, after, now) {
                match bars.last_mut() {
                    Some(last) if last.t == bar.t => *last = bar,
                    _ => bars.push(bar),
                }
            }
            if bars.is_empty() {
                continue;
            }
            let skip = bars.len().saturating_sub(RECENT);
            counts.insert(pair.to_owned(), json!(bars.len() - skip));
            pairs.entry(pair).or_default().recent = bars.into_iter().skip(skip).collect();
        }
        drop(pairs);
        if !counts.is_empty() {
            crate::fx_view::fx_log(
                &self.data_root,
                json!({"event": "fx_live_read_back", "at": now, "bars": counts,
                    "ms": started.elapsed().as_millis() as u64}),
            );
        }
    }

    /// The lines of `pair`'s files whose minute begins after `after`, of the days up to
    /// `now`'s, by their minute (a minute written again follows its first).
    fn lines_after(&self, pair: &str, after: i64, now: i64) -> Vec<Bar> {
        Self::lines_in(&self.data_root, pair, after, now)
    }

    fn lines_in(data_root: &Path, pair: &str, after: i64, now: i64) -> Vec<Bar> {
        const DAY_MS: i64 = 86_400_000;
        let weekends = pair_keeps_weekends(data_root, pair);
        let mut bars: Vec<Bar> = Vec::new();
        for day in after.div_euclid(DAY_MS)..=now.div_euclid(DAY_MS) {
            let keeps = |bar: &Bar| bar.t > after && !(weekends && closed_for_the_weekend(bar.t));
            lines_of(&Self::file_in(data_root, pair, day * DAY_MS), &mut |bar| {
                if keeps(bar) {
                    bars.push(bar.clone());
                }
            });
        }
        bars.sort_by_key(|bar| bar.t);
        bars
    }

    fn empty(data_root: &Path, now: Box<dyn Fn() -> i64 + Send + Sync>) -> Arc<FxLive> {
        Arc::new(FxLive {
            ticks: crate::fx_ticks::Capture::open(data_root, now()),
            made_up_ticks: Mutex::new(None),
            data_root: data_root.to_path_buf(),
            ahead_ms: AtomicI64::new(i64::MAX),
            weekends: keeps_weekends(data_root),
            pairs: Mutex::new(BTreeMap::new()),
            epochs: Mutex::new(BTreeMap::new()),
            holes: Mutex::new(Vec::new()),
            minute: Mutex::new((0, Minute::default())),
            now,
            moved: (Mutex::new(0), Condvar::new()),
            open_streams: AtomicUsize::new(0),
            streams: Mutex::new(StreamCounts::default()),
            finished: Mutex::new(None),
            rated: Mutex::new(None),
            stored_last: Mutex::new(None),
            settled: Mutex::new((0, None)),
        })
    }

    /// The rates written down for a while (`/api/fx/ticks/capture`).
    pub fn ticks(&self) -> &crate::fx_ticks::Capture {
        &self.ticks
    }

    /// The receiver's clock (UTC ms).
    pub fn now_ms(&self) -> i64 {
        (self.now)()
    }

    /// When the market opens again, while it is closed for the weekend now; none while it is
    /// open, and none ever under a showcase's data root ([`keeps_weekends`]).
    pub fn weekend_opens_at(&self) -> Option<i64> {
        weekend_opens_at(self.now_ms()).filter(|_| self.weekends)
    }

    /// The last rate of `pair`: BID, ASK, its own time and when it came (UTC ms).
    pub fn last_rate(&self, pair: &str) -> Option<(f64, f64, i64, i64)> {
        lock(&self.pairs).get(pair)?.last
    }

    /// `told` is called with every rate that is the newest of its pair by its own time, while
    /// the market is open.
    pub fn on_rate(&self, told: Rated) {
        *lock(&self.rated) = Some(told);
    }

    /// `told` is called with the pair of every bar finished from now on.
    pub fn on_finished(&self, told: Finished) {
        *lock(&self.finished) = Some(told);
    }

    /// `told` is called once for each minute, when no pair gets a bar of it any more by
    /// [`SETTLE_MS`] having passed (a pair without a rate in the minute finishes no bar, so
    /// [`FxLive::on_finished`] says nothing of it). Called from [`FxLive::tick`], without the
    /// receiver's locks.
    pub fn on_settled(&self, told: Settled) {
        lock(&self.settled).1 = Some(told);
    }

    /// The last minute at `now` a bar is not waited for any more whatever the pair: the one
    /// that ended [`SETTLE_MS`] ago or more.
    fn settled_by_time(now: i64) -> i64 {
        (now - MINUTE_MS - SETTLE_MS).div_euclid(MINUTE_MS) * MINUTE_MS
    }

    /// The beginning (UTC ms) of the last minute of `pair` that gets no bar any more: the
    /// one before the bar being made; with none being made, its last finished bar's or, when
    /// later, the minute that ended [`SETTLE_MS`] ago. Every bar of `pair` up to it is
    /// written ([`FxLive::bars_after`] reads it). A rate that comes later than that for a
    /// minute with no bar still makes one (it is not waited for).
    pub fn settled_through(&self, pair: &str) -> i64 {
        let by_time = Self::settled_by_time((self.now)());
        match lock(&self.pairs).get(pair) {
            Some(state) => match &state.current {
                Some(bar) => bar.t - MINUTE_MS,
                None => by_time.max(state.recent.back().map_or(i64::MIN, |bar| bar.t)),
            },
            None => by_time,
        }
    }

    /// The finished bars of `pair` whose minute begins after `after` (UTC ms), read from the
    /// days' files. `None` when `after` is more than [`TAIL_DAYS`] days before now.
    pub fn bars_after(&self, pair: &str, after: i64, source: Source<'_>) -> Option<Tail> {
        Self::bars_after_at(&self.data_root, pair, after, (self.now)(), source)
    }

    /// [`FxLive::bars_after`] from the files of `data_root`, at `now` (the chart's read of the
    /// bars joins them without the receiver).
    pub fn bars_after_at(
        data_root: &Path,
        pair: &str,
        after: i64,
        now: i64,
        source: Source<'_>,
    ) -> Option<Tail> {
        const DAY_MS: i64 = 86_400_000;
        if after < now - TAIL_DAYS * DAY_MS {
            return None;
        }
        let mut tail = Tail::default();
        // Written in the order finished; a minute written again (the Service was started
        // again inside it) follows its first.
        for bar in Self::lines_in(data_root, pair, after, now) {
            let minute = qrp_data::FxBar {
                open_time: bar.t * 1000,
                bid: bar.bid,
                ask: bar.ask,
            };
            match tail.bars.last_mut() {
                Some(last) if last.open_time == minute.open_time => {
                    *last = minute;
                    tail.gaps += usize::from(!bar.gap);
                }
                _ => tail.bars.push(minute),
            }
            tail.gaps += usize::from(bar.gap);
        }
        (
            tail.unchanged_dropped,
            tail.unofficial_dropped,
            tail.unchanged_end,
        ) = drop_unchanged(source, &mut tail.bars);
        Some(tail)
    }

    /// The start (UTC ms) of the newest minute made from the live rates after `after`, read from
    /// the days' files (newest day first; the weekend's minutes left out, as [`Self::bars_after_at`]
    /// leaves them); `None` when there is none, or when `after` is more than [`TAIL_DAYS`] days
    /// before `now` (the bars read then do not join them either).
    pub fn last_after_at(data_root: &Path, pair: &str, after: i64, now: i64) -> Option<i64> {
        const DAY_MS: i64 = 86_400_000;
        if after < now - TAIL_DAYS * DAY_MS {
            return None;
        }
        let weekends = pair_keeps_weekends(data_root, pair);
        (after.div_euclid(DAY_MS)..=now.div_euclid(DAY_MS))
            .rev()
            .find_map(|day| {
                let text =
                    std::fs::read_to_string(Self::file_in(data_root, pair, day * DAY_MS)).ok()?;
                text.lines()
                    .filter_map(|line| serde_json::from_str::<Bar>(line).ok())
                    .map(|bar| bar.t)
                    .filter(|t| *t > after && !(weekends && closed_for_the_weekend(*t)))
                    .max()
            })
    }

    /// Forgets what is held in memory of `pair` (its last rate, the bar being made, the newest
    /// bars): the made-up pair's, when it is turned off.
    pub fn forget(&self, pair: &str) {
        if pair == crate::fx_synthetic::PAIR {
            // The writer of its rates ends with what it was handed.
            *lock(&self.made_up_ticks) = None;
        }
        lock(&self.pairs).remove(pair);
        self.wake();
    }

    /// From now on the made-up pair's rates are written down under `place`, its place
    /// (until [`FxLive::forget`] of the pair).
    pub fn write_down_made_up(&self, place: &Path) {
        *lock(&self.made_up_ticks) =
            Some(crate::fx_ticks::Capture::open_made_up(place, self.now_ms()));
    }

    /// The listener for one provider's connection; `made_up` as [`FxLive::quote_of`] takes it.
    pub fn listener(self: &Arc<Self>, provider: &str, made_up: bool) -> Arc<dyn Listener> {
        Arc::new(ProviderListener {
            live: Arc::clone(self),
            provider: provider.to_owned(),
            made_up,
            seen: Mutex::new(None),
        })
    }

    /// The provider's notifications skipped from `from` to `to` (UTC ms, by the provider's own
    /// times): the bars being made that touch the stretch are marked, and so is a bar begun
    /// later in a minute that touches it. The stretch's width is not known (the rates dropped
    /// carry no time), so it is taken wide: from a minute before the last notification before
    /// the skip to the first one after it.
    fn note_hole(&self, provider: &str, from: i64, to: i64) {
        let from = from - MINUTE_MS;
        let now = self.now_ms();
        {
            let mut holes = lock(&self.holes);
            holes.retain(|(_, _, end)| *end + HOLE_KEPT_MS >= now);
            holes.push((provider.to_owned(), from, to));
        }
        for state in lock(&self.pairs).values_mut() {
            if state.provider == provider
                && let Some(bar) = &mut state.current
                && bar.t <= to
                && bar.t + MINUTE_MS > from
            {
                bar.gap = true;
            }
        }
        self.wake();
    }

    /// A notification of a rate that came before (its epoch and number) was not taken again.
    fn note_duplicate(&self) {
        let now = (self.now)();
        let mut minute = lock(&self.minute);
        self.roll_log(&mut minute, now);
        minute.1.duplicate += 1;
    }

    /// Whether a stretch of `provider`'s skipped notifications touches the minute beginning `t`.
    fn in_hole(&self, provider: &str, t: i64) -> bool {
        lock(&self.holes)
            .iter()
            .any(|(p, from, to)| p == provider && t <= *to && t + MINUTE_MS > *from)
    }

    fn file(&self, pair: &str, t: i64) -> PathBuf {
        Self::file_in(&self.data_root, pair, t)
    }

    fn file_in(data_root: &Path, pair: &str, t: i64) -> PathBuf {
        let day = qrp_data::Date(t.div_euclid(86_400_000) as i32);
        crate::fx_synthetic::root_of(data_root, pair)
            .join("fx")
            .join("live")
            .join(pair)
            .join(format!("{day}.ndjson"))
    }

    fn write(&self, pair: &str, bar: &Bar) -> std::io::Result<()> {
        let path = self.file(pair, bar.t);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let line = serde_json::to_string(bar).map_err(std::io::Error::other)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(format!("{line}\n").as_bytes())
    }

    /// Finishes a pair's bar: kept in memory, appended to its day's file, counted.
    fn finish(
        &self,
        pair: &'static str,
        state: &mut Pair,
        counts: &mut Minute,
        now: i64,
        // The rate that finished it ([`Closing::rate`]).
        by: Option<(i64, Option<i64>)>,
    ) {
        let Some(bar) = state.current.take() else {
            return;
        };
        let t = bar.t;
        counts.by_pair.entry(pair).or_default().finish_lag_ms = Some(now - bar.t - MINUTE_MS);
        if bar.gap {
            counts.gaps += 1;
        }
        match self.write(pair, &bar) {
            Ok(()) => counts.written += 1,
            Err(error) => {
                counts.write_errors += 1;
                eprintln!("fx live: {pair}: not written: {error}");
            }
        }
        state.recent.push_back(bar);
        state.finished += 1;
        if let Some(told) = &*lock(&self.finished) {
            told(
                pair,
                Closing {
                    bar: t,
                    rate: by,
                    finished: now,
                },
            );
        }
        while state.recent.len() > RECENT {
            state.recent.pop_front();
        }
    }

    /// One `market.quote` of `provider`, a source of a real market's pairs.
    pub fn quote(&self, provider: &str, event: &Event) {
        self.quote_of(provider, event, false);
    }

    /// One `market.quote` of `provider`. `made_up`: the provider is the one of the place of
    /// the made-up pair (fx_synthetic.rs). The made-up pair is taken from it alone, and
    /// nothing else is taken from it; a rate of any other pairing is counted as unreadable.
    pub(crate) fn quote_of(&self, provider: &str, event: &Event, made_up: bool) {
        let now = (self.now)();
        let mut minute = lock(&self.minute);
        self.roll_log(&mut minute, now);
        let counts = &mut minute.1;
        let data = &event.data;
        // A price is a finite number above zero ("NaN", "inf", 0 and below are not rates: a NaN
        // in a bar would make its line unreadable, and a 0 would be its low).
        let number = |key: &str| {
            data[key]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|x| x.is_finite() && *x > 0.0)
        };
        let (Some(pair), Some(bid), Some(ask), Some(at)) = (
            pair_taken(data["symbol"].as_str(), made_up),
            number("bid"),
            number("ask"),
            data["t"].as_str().and_then(crate::fx_view::rfc3339_ms),
        ) else {
            counts.unreadable += 1;
            return;
        };
        // The rate's own time as the bars and the check of the exits take it: not further ahead
        // of the clock than [`AHEAD_MS`]. The written-down tick keeps the rate's own time.
        let own = at;
        let ahead = at - now;
        let at = if ahead > self.ahead_ms.load(Ordering::Relaxed) {
            counts.ahead += 1;
            counts.ahead_max_ms = counts.ahead_max_ms.max(ahead);
            now
        } else {
            at
        };
        let changed = {
            let mut epochs = lock(&self.epochs);
            let before = epochs.insert(provider.to_owned(), event.epoch.clone());
            before.is_some_and(|e| e != event.epoch)
        };
        if changed {
            self.mark_gap(provider);
        }
        counts.ticks += 1;
        if bid > ask {
            counts.crossed += 1;
        }
        let sent = crate::fx_view::rfc3339_ms(&event.at);
        // Handed over only (a flag is read while nothing is written down).
        if let (Some(bid), Some(ask)) = (data["bid"].as_str(), data["ask"].as_str()) {
            if pair == crate::fx_synthetic::PAIR {
                if let Some(ticks) = lock(&self.made_up_ticks).as_ref() {
                    ticks.note(pair, (bid, ask), own, now, sent);
                }
            } else {
                self.ticks.note(pair, (bid, ask), own, now, sent);
            }
        }
        if let Some(sent) = sent {
            counts.relay.add(now - sent);
            counts.source.add(sent - own);
        }
        let delay = now - own;
        counts.delay_max_ms = counts.delay_max_ms.max(delay);
        counts.delay_sum_ms += delay;
        let of_pair = counts.by_pair.entry(pair).or_default();
        of_pair.ticks += 1;
        of_pair.delay_max_ms = of_pair.delay_max_ms.max(delay);
        let t = at - at.rem_euclid(MINUTE_MS);
        let mut pairs = lock(&self.pairs);
        let state = pairs.entry(pair).or_default();
        state.provider = provider.to_owned();
        // The newest rate by its own time (a late one does not replace it).
        let newest = state.last.is_none_or(|(_, _, t, _)| at >= t);
        if newest {
            state.last = Some((bid, ask, at, now));
        }
        state.rev += 1;
        // The rate is kept as the last one (the screen shows it); no bar is made of it.
        if self.weekends && pair != crate::fx_synthetic::PAIR && closed_for_the_weekend(at) {
            counts.closed += 1;
            drop(pairs);
            self.wake();
            return;
        }
        if newest && let Some(told) = lock(&self.rated).as_ref() {
            told(pair, bid, ask, at);
        }
        let mut late = false;
        match &mut state.current {
            Some(bar) if bar.t == t => bar.add(bid, ask, at),
            Some(bar) if bar.t > t => {
                counts.late += 1;
                late = true;
            }
            _ => {
                if state.recent.back().is_some_and(|b| b.t >= t) {
                    counts.late += 1;
                    late = true;
                } else {
                    self.finish(pair, state, counts, now, Some((at, sent)));
                    let mut bar = Bar::new(t, bid, ask, at);
                    // The first bar since the start: the rates before this one are not here.
                    bar.gap =
                        !std::mem::replace(&mut state.begun, true) || self.in_hole(provider, t);
                    state.current = Some(bar);
                }
            }
        }
        // A rate that no bar has but that was told to the check of the exits as the newest:
        // counted with how old it was when it came (the check is as it was).
        if newest && late {
            counts.old_told += 1;
            counts.old_told_max_ms = counts.old_told_max_ms.max(now - at);
        }
        drop(pairs);
        self.wake();
    }

    fn wake(&self) {
        *lock(&self.moved.0) += 1;
        self.moved.1.notify_all();
    }

    /// The bars being made of `provider` may lack rates.
    pub fn mark_gap(&self, provider: &str) {
        for state in lock(&self.pairs).values_mut() {
            if state.provider == provider
                && let Some(bar) = &mut state.current
            {
                bar.gap = true;
            }
        }
    }

    /// Finishes the bars whose minute ended [`SETTLE_MS`] ago, and writes the last minute's line.
    pub fn tick(&self) {
        let now = (self.now)();
        let mut minute = lock(&self.minute);
        self.roll_log(&mut minute, now);
        let mut pairs = lock(&self.pairs);
        let mut finished = false;
        for (pair, state) in pairs.iter_mut() {
            if state
                .current
                .as_ref()
                .is_some_and(|bar| bar.t + MINUTE_MS + SETTLE_MS <= now)
            {
                self.finish(pair, state, &mut minute.1, now, None);
                finished = true;
            }
        }
        drop(pairs);
        drop(minute);
        if finished {
            self.wake();
        }
        let through = Self::settled_by_time(now);
        let mut settled = lock(&self.settled);
        if settled.0 < through {
            // The first tick only notes the minute: nothing waited before the start.
            let first = std::mem::replace(&mut settled.0, through) == 0;
            if let (false, Some(told)) = (first, &settled.1) {
                told();
            }
        }
    }

    /// At a new minute, the line of the minute before.
    fn roll_log(&self, minute: &mut (i64, Minute), now: i64) {
        let this = now - now.rem_euclid(MINUTE_MS);
        if minute.0 == this {
            return;
        }
        let (at, counts) = std::mem::replace(minute, (this, Minute::default()));
        if at != 0 {
            self.log_streams(at);
        }
        if at == 0 || (counts.ticks == 0 && counts.written == 0) {
            return;
        }
        let by_pair: serde_json::Map<String, Value> = counts
            .by_pair
            .iter()
            .map(|(pair, c)| {
                let line = json!({"ticks": c.ticks, "delay_max_ms": c.delay_max_ms,
                    "finish_lag_ms": c.finish_lag_ms});
                ((*pair).to_owned(), line)
            })
            .collect();
        crate::fx_view::fx_log(
            &self.data_root,
            json!({"event": "fx_live", "minute": at, "written": counts.written, "pairs": by_pair,
                "ticks": counts.ticks, "late": counts.late, "ahead": counts.ahead,
                "ahead_max_ms": counts.ahead_max_ms, "old_told": counts.old_told,
                "old_told_max_ms": counts.old_told_max_ms, "duplicate": counts.duplicate, "closed": counts.closed, "unreadable": counts.unreadable,
                "crossed": counts.crossed, "gaps": counts.gaps, "write_errors": counts.write_errors,
                "delay_max_ms": counts.delay_max_ms,
                "delay_mean_ms": counts.delay_sum_ms / counts.ticks.max(1) as i64,
                "relay": counts.relay.json(), "source": counts.source.json()}),
        );
    }

    /// `GET /api/fx/live/<pair>`: the bar being made, the finished bars kept in memory (the
    /// newest [`RECENT`]) and the last rate. Nothing is read from disk.
    pub fn read(&self, pair: &str) -> Answer {
        let pair = crate::fx_view::pair_of(pair)?;
        let pairs = lock(&self.pairs);
        Ok(Response::json(200, &self.snapshot(pair, pairs.get(pair))))
    }

    fn snapshot(&self, pair: &str, state: Option<&Pair>) -> Value {
        let Some(state) = state else {
            return json!({"pair": pair, "current": null, "bars": [], "last": null, "provider": null});
        };
        // Read back from the files and no rate yet: no provider to name.
        let provider = (!state.provider.is_empty()).then_some(&state.provider);
        json!({"pair": pair, "provider": provider, "current": state.current,
            "bars": state.recent, "last": last_json(state), "as_of": (self.now)()})
    }

    /// `GET /api/fx/stream?pairs=<PAIR>,<PAIR>` (all pairs of the table when absent): the
    /// server-sent events of the module's head. Refused with 429 `FX_STREAM_BUSY` when
    /// [`STREAM_MAX`] are open.
    pub fn stream(self: &Arc<Self>, query: &str) -> Answer {
        let mut pairs: Vec<&'static str> = Vec::new();
        for (key, value) in query.split('&').filter_map(|kv| kv.split_once('=')) {
            if key != "pairs" {
                continue;
            }
            for name in value.split([',', '+']).filter(|n| !n.is_empty()) {
                let pair = crate::fx_view::pair_shown(&self.data_root, name)?;
                if !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
        if pairs.is_empty() {
            pairs = crate::fx_view::pairs_shown(&self.data_root);
        }
        let open = self.open_streams.fetch_add(1, Ordering::SeqCst) + 1;
        if open > STREAM_MAX {
            self.open_streams.fetch_sub(1, Ordering::SeqCst);
            lock(&self.streams).refused += 1;
            return Err(Response::error(
                429,
                "FX_STREAM_BUSY",
                &format!("為替の押し出しは同時に {STREAM_MAX} 本までです"),
            ));
        }
        {
            let mut counts = lock(&self.streams);
            counts.opened += 1;
            counts.max_open = counts.max_open.max(open);
        }
        // The place is given back when the stream ends, or when it is never written (the
        // connection failed before the head went out and the body was dropped).
        let place = Place(Arc::clone(self));
        Ok(Response::event_stream(Box::new(move |out| {
            place.0.serve_stream(out, &pairs, STREAM_PING);
        })))
    }

    /// Writes the events of `pairs` to `out` until a write fails (the reader went away).
    fn serve_stream(&self, out: &mut dyn Write, pairs: &[&'static str], ping: Duration) {
        struct Sent {
            rev: u64,
            finished: u64,
            at: Option<Instant>,
        }
        let mut sent: Vec<Sent> = Vec::with_capacity(pairs.len());
        let mut first = String::from("retry: 3000\n\n");
        {
            let state = lock(&self.pairs);
            for pair in pairs {
                let s = state.get(pair);
                first.push_str(&event("snapshot", &self.snapshot(pair, s)));
                sent.push(Sent {
                    rev: s.map_or(0, |s| s.rev),
                    finished: s.map_or(0, |s| s.finished),
                    at: None,
                });
            }
        }
        if out
            .write_all(first.as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            return;
        }
        lock(&self.streams).events += pairs.len() as u64;
        let mut seen = *lock(&self.moved.0);
        let mut last_write = Instant::now();
        loop {
            // Wait for a move, but no longer than the gap (a held-back `live` is sent then).
            {
                let guard = lock(&self.moved.0);
                if *guard == seen {
                    let (guard, _) = self
                        .moved
                        .1
                        .wait_timeout(guard, STREAM_GAP)
                        .unwrap_or_else(|e| e.into_inner());
                    seen = *guard;
                } else {
                    seen = *guard;
                }
            }
            let mut text = String::new();
            let (mut events, mut thinned) = (0u64, 0u64);
            {
                let state = lock(&self.pairs);
                for (pair, mine) in pairs.iter().zip(sent.iter_mut()) {
                    let Some(s) = state.get(pair) else { continue };
                    if s.finished > mine.finished {
                        let new = ((s.finished - mine.finished) as usize).min(s.recent.len());
                        for bar in s.recent.iter().skip(s.recent.len() - new) {
                            text.push_str(&event("bar", &json!({"pair": pair, "bar": bar})));
                            events += 1;
                        }
                        mine.finished = s.finished;
                    }
                    if s.rev > mine.rev && mine.at.is_none_or(|at| at.elapsed() >= STREAM_GAP) {
                        text.push_str(&event(
                            "live",
                            &json!({"pair": pair, "current": s.current, "last": last_json(s)}),
                        ));
                        events += 1;
                        thinned += s.rev - mine.rev - 1;
                        mine.rev = s.rev;
                        mine.at = Some(Instant::now());
                    }
                }
            }
            if text.is_empty() && last_write.elapsed() >= ping {
                text.push_str(&event("ping", &json!({})));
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
            let mut counts = lock(&self.streams);
            counts.events += events;
            counts.thinned += thinned;
        }
    }

    /// The minute's line `fx_stream` (only when a stream was open or came or went).
    fn log_streams(&self, at: i64) {
        let open = self.open_streams.load(Ordering::SeqCst);
        let counts = {
            let mut counts = lock(&self.streams);
            let taken = std::mem::take(&mut *counts);
            counts.max_open = open;
            taken
        };
        if open == 0 && counts.opened == 0 && counts.closed == 0 && counts.refused == 0 {
            return;
        }
        crate::fx_view::fx_log(
            &self.data_root,
            json!({"event": "fx_stream", "minute": at, "open": open,
                "max_open": counts.max_open.max(open), "opened": counts.opened,
                "closed": counts.closed, "refused": counts.refused, "events": counts.events,
                "thinned": counts.thinned}),
        );
    }

    /// The close of each pair's last stored bar of the last days, with the time of the bar's
    /// last rate: what is known of the last rates when the Service was started while the
    /// market is closed (no rate comes until it opens). Read from the days' files once for
    /// the weekend that ends at `opens_at`, since nothing is written in it.
    pub fn stored_last(&self, opens_at: i64) -> StoredLast {
        const BACK_MS: i64 = 4 * 86_400_000;
        let mut held = lock(&self.stored_last);
        if let Some((at, rows)) = held.as_ref()
            && *at == opens_at
        {
            return rows.clone();
        }
        let now = (self.now)();
        let rows: StoredLast = FX_REAL_PAIRS
            .iter()
            .filter_map(|pair| {
                let bar = self.lines_after(pair, now - BACK_MS, now).pop()?;
                Some((*pair, bar.bid[3], bar.ask[3], bar.last))
            })
            .collect();
        *held = Some((opens_at, rows.clone()));
        rows
    }

    /// The last rate of the made-up pair, when it came in the last `fresh_ms`:
    /// `{pair, bid, ask, t, synthetic: true}`.
    pub fn latest_made_up(&self, fresh_ms: i64) -> Option<Value> {
        let now = (self.now)();
        let pair = crate::fx_synthetic::PAIR;
        let (bid, ask, t, received) = lock(&self.pairs).get(pair)?.last?;
        (now - received <= fresh_ms)
            .then(|| json!({"pair": pair, "bid": bid, "ask": ask, "t": t, "synthetic": true}))
    }

    /// The last rate of each real pair, when it came in the last `fresh_ms`:
    /// `[{pair, bid, ask, t}]`. The made-up pair's is [`FxLive::latest_made_up`].
    pub fn latest(&self, fresh_ms: i64) -> Option<(String, Vec<Value>)> {
        let now = (self.now)();
        let pairs = lock(&self.pairs);
        let rows: Vec<(String, Value)> = pairs
            .iter()
            .filter(|(pair, _)| **pair != crate::fx_synthetic::PAIR)
            .filter_map(|(pair, state)| {
                let (bid, ask, t, received) = state.last?;
                (now - received <= fresh_ms).then(|| {
                    (
                        state.provider.clone(),
                        json!({"pair": pair, "bid": bid, "ask": ask, "t": t}),
                    )
                })
            })
            .collect();
        let provider = rows.first()?.0.clone();
        Some((provider, rows.into_iter().map(|(_, row)| row).collect()))
    }

    /// `GET /api/fx/live/<pair>/compare/<YYYY-MM-DD>`: the bars made from the rates on that UTC
    /// day against the source's own bars of the history (`fx_bar_m1`), minute by minute:
    /// how many of each, how many in both, and the differences of BID and ASK in pips (the
    /// largest and the mean of the absolute differences of open, high, low and close, and how
    /// many minutes differ by more than 0.1 pip). Writes one line `fx_live_compare` too.
    pub fn compare(&self, view: &qrp_data::View, pair: &str, day: &str) -> Answer {
        let pair = crate::fx_view::pair_of(pair)?;
        let date = qrp_data::Date::parse(day).ok_or_else(|| {
            Response::error(400, "INVALID_DAY", "日は YYYY-MM-DD(UTC)で書いてください")
        })?;
        let from_ms = i64::from(date.0) * 86_400_000;
        let answer = Self::compared(&self.data_root, view, pair, from_ms)
            .map_err(|e| Response::error(500, "FX_LIVE_UNREADABLE", &e.to_string()))?;
        let mut line = answer.clone();
        line["event"] = json!("fx_live_compare");
        crate::fx_view::fx_log(&self.data_root, line);
        Ok(Response::json(200, &answer))
    }

    /// What [`FxLive::compare`] answers for the UTC day beginning at `from_ms`: counts and
    /// differences in pips, never a price.
    fn compared(
        data_root: &Path,
        view: &qrp_data::View,
        pair: &'static str,
        from_ms: i64,
    ) -> std::io::Result<Value> {
        let day = qrp_data::Date(from_ms.div_euclid(86_400_000) as i32).to_string();
        let (live, unreadable) = Self::day_bars(data_root, pair, from_ms)?;
        let source = Self::source_day(view, pair, from_ms);
        let pip = fx_pip_size(pair);
        let (mut both, mut gaps_in_both, mut over) = (0usize, 0usize, 0usize);
        let mut sides = [Diff::default(), Diff::default()];
        for (t, bar) in &live {
            let Some((bid, ask)) = source.get(t) else {
                continue;
            };
            both += 1;
            if bar.gap {
                gaps_in_both += 1;
            }
            let mut worst: f64 = 0.0;
            for (diff, (mine, theirs)) in sides.iter_mut().zip([(&bar.bid, bid), (&bar.ask, ask)]) {
                for k in 0..4 {
                    let d = (mine[k] - theirs[k]).abs() / pip;
                    diff.add(k, d);
                    worst = worst.max(d);
                }
            }
            if worst > 0.1 {
                over += 1;
            }
        }
        Ok(json!({
            "pair": pair, "day": day, "live": live.len(), "source": source.len(), "both": both,
            "only_live": live.keys().filter(|t| !source.contains_key(t)).count(),
            "only_source": source.keys().filter(|t| !live.contains_key(t)).count(),
            "gaps_in_both": gaps_in_both, "over_0_1_pip": over, "unreadable_lines": unreadable,
            "bid_pips": sides[0].json(both), "ask_pips": sides[1].json(both),
        }))
    }

    /// The bars of the UTC day beginning at `from_ms` made from the rates (the later line of a
    /// minute written twice), and the count of lines not read.
    fn day_bars(
        data_root: &Path,
        pair: &'static str,
        from_ms: i64,
    ) -> std::io::Result<(BTreeMap<i64, Bar>, usize)> {
        let text = match std::fs::read_to_string(Self::file_in(data_root, pair, from_ms)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let mut live: BTreeMap<i64, Bar> = BTreeMap::new();
        let mut unreadable = 0;
        for line in text.lines() {
            match serde_json::from_str::<Bar>(line) {
                Ok(bar) => {
                    live.insert(bar.t, bar);
                }
                Err(_) => unreadable += 1,
            }
        }
        Ok((live, unreadable))
    }

    /// The source's own bars (`fx_bar_m1`) of the UTC day beginning at `from_ms`.
    fn source_day(
        view: &qrp_data::View,
        pair: &'static str,
        from_ms: i64,
    ) -> BTreeMap<i64, ([f64; 4], [f64; 4])> {
        let official = view.fx_bars(
            pair,
            FxFrame::M1,
            from_ms * 1_000,
            (from_ms + 86_400_000) * 1_000,
            0,
        );
        let mut source = BTreeMap::new();
        for (i, &open) in official.open_times.iter().enumerate() {
            let side = |s: &[Vec<f64>; 4]| [s[0][i], s[1][i], s[2][i], s[3][i]];
            source.insert(
                open / FX_MINUTE_MICROS * MINUTE_MS,
                (side(&official.bid), side(&official.ask)),
            );
        }
        source
    }

    /// Where the times of the highs and lows are kept after the day's file is gone (the
    /// user's decision, 2026-11-28): one file a month for each pair.
    fn times_file(data_root: &Path, pair: &str, t: i64) -> PathBuf {
        let date = qrp_data::Date(t.div_euclid(86_400_000) as i32).to_string();
        crate::fx_synthetic::root_of(data_root, pair)
            .join("fx")
            .join("live_hl")
            .join(pair)
            .join(format!("{}.ndjson", &date[..7]))
    }

    /// The times kept of the month `t` (UTC ms) is in, by the minute's beginning: the lines
    /// of [`FxLive::keep_times`], a minute written twice read as its later line. Empty when
    /// the month has no file; a line that cannot be read is left out.
    fn kept_month(data_root: &Path, pair: &str, t: i64) -> Kept {
        #[derive(Deserialize)]
        struct Line {
            t: i64,
            hl_ms: [u32; 4],
            sure: [bool; 4],
        }
        let Ok(text) = std::fs::read_to_string(Self::times_file(data_root, pair, t)) else {
            return BTreeMap::new();
        };
        text.lines()
            .filter_map(|line| serde_json::from_str::<Line>(line).ok())
            .map(|line| (line.t, (line.hl_ms, line.sure)))
            .collect()
    }

    /// Appends the times of the highs and lows of a day's bars to the month's file, each
    /// with `sure`: whether that high or low is the source's own (within [`SAME_PIPS`]); a
    /// minute the source does not have is not sure. Bars without the times are left out.
    /// The lines written.
    fn keep_times(
        data_root: &Path,
        view: &qrp_data::View,
        pair: &'static str,
        from_ms: i64,
    ) -> std::io::Result<usize> {
        let (live, _) = Self::day_bars(data_root, pair, from_ms)?;
        let source = Self::source_day(view, pair, from_ms);
        let pip = fx_pip_size(pair);
        let mut text = String::new();
        for (t, bar) in &live {
            let Some(hl) = bar.hl_ms else { continue };
            let sure = match source.get(t) {
                Some((bid, ask)) => [
                    (bar.bid[1] - bid[1]).abs() / pip <= SAME_PIPS,
                    (bar.bid[2] - bid[2]).abs() / pip <= SAME_PIPS,
                    (bar.ask[1] - ask[1]).abs() / pip <= SAME_PIPS,
                    (bar.ask[2] - ask[2]).abs() / pip <= SAME_PIPS,
                ],
                None => [false; 4],
            };
            text.push_str(&json!({"t": t, "hl_ms": hl, "sure": sure}).to_string());
            text.push('\n');
        }
        if text.is_empty() {
            return Ok(0);
        }
        let path = Self::times_file(data_root, pair, from_ms);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        file.write_all(text.as_bytes())?;
        Ok(text.lines().count())
    }

    /// Removes the days' files of the bars made from the rates that are no longer read (the
    /// user's decision, 2026-11-28): a day all of whose minutes are a day
    /// or more before the last minute the history holds of the pair, and any day more than
    /// [`TAIL_DAYS`] days old (the tail never reaches that far; this is what clears a pair
    /// that is not followed). Whole files only, and never the day being written, so the
    /// writer does not wait. Before a file goes, its bars are compared with the source's own
    /// and one line `fx_live_rolled` is logged (counts and pips, never a price). The files
    /// removed.
    pub fn roll(
        data_root: &Path,
        view: &qrp_data::View,
        pairs: &[&'static str],
        now: i64,
        log: &dyn Fn(Value),
    ) -> usize {
        const DAY_MS: i64 = 86_400_000;
        let mut removed = 0;
        for pair in pairs.iter().copied() {
            let Ok(entries) = std::fs::read_dir(
                crate::fx_synthetic::root_of(data_root, pair)
                    .join("fx")
                    .join("live")
                    .join(pair),
            ) else {
                continue;
            };
            let held = view
                .fx_bars(
                    pair,
                    FxFrame::M1,
                    (now - TAIL_DAYS * DAY_MS) * 1_000,
                    i64::MAX,
                    0,
                )
                .open_times
                .last()
                .map(|t| t / FX_MINUTE_MICROS * MINUTE_MS);
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(day) = name
                    .to_str()
                    .and_then(|name| name.strip_suffix(".ndjson"))
                    .and_then(qrp_data::Date::parse)
                else {
                    continue;
                };
                let end = (i64::from(day.0) + 1) * DAY_MS;
                let taken = held.is_some_and(|held| end + DAY_MS <= held);
                let old = end + TAIL_DAYS * DAY_MS <= now;
                if !(taken || old) {
                    continue;
                }
                let mut line = match Self::compared(data_root, view, pair, end - DAY_MS) {
                    Ok(line) => line,
                    // Not read: left where it is.
                    Err(_) => continue,
                };
                line["event"] = json!("fx_live_rolled");
                line["reason"] = json!(if taken { "taken" } else { "old" });
                // The times of the highs and lows are kept first; if they cannot be, the file
                // stays (tried again next time).
                match Self::keep_times(data_root, view, pair, end - DAY_MS) {
                    Ok(n) => line["times_kept"] = json!(n),
                    Err(e) => {
                        line["times_kept"] = json!(0);
                        line["times_error"] = json!(e.to_string());
                        line["removed"] = json!(false);
                        log(line);
                        continue;
                    }
                }
                line["removed"] = json!(std::fs::remove_file(entry.path()).is_ok());
                removed += usize::from(line["removed"] == true);
                log(line);
            }
        }
        removed
    }
}

/// One open stream's place among [`STREAM_MAX`].
struct Place(Arc<FxLive>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.open_streams.fetch_sub(1, Ordering::SeqCst);
        lock(&self.0.streams).closed += 1;
    }
}

fn last_json(state: &Pair) -> Value {
    state.last.map_or(
        Value::Null,
        |(bid, ask, t, received)| json!({"bid": bid, "ask": ask, "t": t, "received": received}),
    )
}

/// One server-sent event: its name and one line of JSON.
pub(crate) fn event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// The absolute differences of open, high, low and close (pips).
#[derive(Default)]
struct Diff {
    max: [f64; 4],
    sum: [f64; 4],
}

impl Diff {
    fn add(&mut self, k: usize, d: f64) {
        self.max[k] = self.max[k].max(d);
        self.sum[k] += d;
    }

    fn json(&self, n: usize) -> Value {
        let round = |x: f64| (x * 1000.0).round() / 1000.0;
        let names = ["open", "high", "low", "close"];
        let mut out = serde_json::Map::new();
        for (k, name) in names.iter().enumerate() {
            out.insert(
                (*name).into(),
                json!({"max": round(self.max[k]), "mean": round(self.sum[k] / n.max(1) as f64)}),
            );
        }
        Value::Object(out)
    }
}

struct ProviderListener {
    live: Arc<FxLive>,
    provider: String,
    /// The provider is the one of the place of the made-up pair.
    made_up: bool,
    /// The numbers of the connection's epoch seen.
    seen: Mutex<Option<Seen>>,
}

/// The numbers of one epoch's notifications seen: the highest, the time of the last, and the
/// latest [`SEEN_KEPT`] numbers (to tell a notification sent twice).
struct Seen {
    epoch: String,
    seq: u64,
    was: i64,
    kept: VecDeque<u64>,
    set: std::collections::HashSet<u64>,
}

/// How many numbers back a notification sent again is told by its number.
const SEEN_KEPT: usize = 4096;

impl ProviderListener {
    /// Follows the numbers of the provider's notifications: a number past the next one of the
    /// same epoch means notifications were dropped on the way (the provider's own, or the
    /// session's queue), which the bars of that stretch are told of.
    fn follow(&self, event: &Event) -> bool {
        let at = crate::fx_view::rfc3339_ms(&event.at)
            .max(
                event.data["t"]
                    .as_str()
                    .and_then(crate::fx_view::rfc3339_ms),
            )
            .unwrap_or_else(|| self.live.now_ms());
        let mut seen = lock(&self.seen);
        match &mut *seen {
            Some(s) if s.epoch == event.epoch => {
                // The same epoch and number: the same notification, sent again.
                if s.set.contains(&event.seq) {
                    return true;
                }
                let skipped = event.seq > s.seq + 1;
                let from = s.was.min(at);
                // A number gone back (and not seen) is not a stretch lacking; the highest
                // number seen is the one the next is compared with.
                s.seq = s.seq.max(event.seq);
                s.was = s.was.max(at);
                s.set.insert(event.seq);
                s.kept.push_back(event.seq);
                if s.kept.len() > SEEN_KEPT
                    && let Some(old) = s.kept.pop_front()
                {
                    s.set.remove(&old);
                }
                drop(seen);
                if skipped {
                    self.live.note_hole(&self.provider, from, at);
                }
            }
            _ => {
                *seen = Some(Seen {
                    epoch: event.epoch.clone(),
                    seq: event.seq,
                    was: at,
                    kept: VecDeque::from([event.seq]),
                    set: std::collections::HashSet::from([event.seq]),
                });
            }
        }
        false
    }
}

/// The pair a rate or a subscription of `symbol` is taken as: the made-up pair from the
/// provider of its place alone (`made_up`), a real market's pair from any other.
fn pair_taken(symbol: Option<&str>, made_up: bool) -> Option<&'static str> {
    let symbol = symbol?;
    if made_up {
        (symbol == crate::fx_synthetic::PAIR).then_some(crate::fx_synthetic::PAIR)
    } else {
        FX_REAL_PAIRS.iter().copied().find(|p| *p == symbol)
    }
}

impl Listener for ProviderListener {
    fn ready(&self, session: &Session) {
        let spec = session.spec();
        let fx = &spec["markets"]["FX"];
        if fx["market.subscribe"]["kinds"]["quote"]["access"] != "GRANTED" {
            return;
        }
        // The pairs of both the provider's history and the table.
        let keys: Vec<&str> = fx["market.history"]["datasets"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["symbols"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|s| pair_taken(Some(s), self.made_up).is_some())
            .collect();
        let started = std::time::Instant::now();
        let answer = session.call(
            "subscribe",
            &json!({"topics": [{"topic": "market.quote", "keys": keys}]}),
        );
        self.live.mark_gap(&self.provider);
        crate::fx_view::fx_log(
            &self.live.data_root,
            json!({"event": "fx_live_subscribe", "provider": self.provider,
                "pairs": keys.len(), "elapsed_ms": started.elapsed().as_millis() as u64,
                "granted": answer.as_ref().ok().map(|a| a["granted"].clone()),
                "error": answer.as_ref().err().map(|e| format!("{e:?}"))}),
        );
    }

    fn event(&self, event: &Event) {
        if self.follow(event) {
            if event.event == "market.quote" {
                self.live.note_duplicate();
            }
            return;
        }
        match event.event.as_str() {
            "market.quote" => self.live.quote_of(&self.provider, event, self.made_up),
            "session" if event.data["state"] == "DOWN" => self.live.mark_gap(&self.provider),
            _ => {}
        }
    }

    fn tick(&self) {
        self.live.tick();
    }
}

/// The times kept of a month's minutes, by the minute's beginning (UTC ms): the times, and
/// whether each is sure.
type Kept = BTreeMap<i64, ([u32; 4], [bool; 4])>;

/// The times kept of the highs and lows of a pair's minutes (`fx/live_hl/`, docs/spec/qql.md
/// §2.9e), for a trial to read which of a minute's high and low came first. A month's file is
/// read when a minute of it is first asked for.
pub struct KeptTimes {
    data_root: PathBuf,
    pair: String,
    months: std::sync::Mutex<BTreeMap<String, Kept>>,
}

impl KeptTimes {
    pub fn new(data_root: &Path, pair: &str) -> KeptTimes {
        KeptTimes {
            data_root: data_root.to_owned(),
            pair: pair.to_owned(),
            months: Default::default(),
        }
    }

    /// The times of the minute that begins at `open_time` (UTC microseconds).
    pub fn at(&self, open_time: i64) -> Option<qrp_qql::fx_trial::HighLowTimes> {
        let t = open_time.div_euclid(1000);
        let month = qrp_data::Date(t.div_euclid(86_400_000) as i32).to_string()[..7].to_owned();
        let mut months = self.months.lock().unwrap_or_else(|e| e.into_inner());
        let kept = months
            .entry(month)
            .or_insert_with(|| FxLive::kept_month(&self.data_root, &self.pair, t));
        kept.get(&t)
            .map(|(ms, sure)| qrp_qql::fx_trial::HighLowTimes {
                ms: *ms,
                sure: *sure,
            })
    }
}

/// What the minute lines of the currency log (`fx/log`) say of the rates that were not taken
/// in, summed over a window that ends now (`doctor` prints it).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// How many `fx_live` minute lines fall in the window.
    pub minutes: u64,
    /// Rates that could not be read (the shape of the notification, a price that is not a
    /// number above zero, a pair or a time that is not known).
    pub unreadable: u64,
    /// Rates that came after their bar was finished.
    pub late: u64,
    /// Rates told again (the same epoch and number).
    pub duplicate: u64,
    /// Rates whose own time was ahead of the clock by more than [`AHEAD_MS`], and the most
    /// (ms): taken at the clock's time (旧Issue 1837 D2).
    pub ahead: u64,
    pub ahead_max_ms: i64,
    /// Rates told to the check of the exits that were old when they came, and the oldest (ms;
    /// 旧Issue 1837 D1).
    pub old_told: u64,
    pub old_told_max_ms: i64,
}

/// The `fx_live` lines of the last `window_ms` before `now`, summed. Reads the log only: no
/// price is in it, and nothing is written.
pub fn recent_trouble(data_root: &std::path::Path, now: i64, window_ms: i64) -> Trouble {
    let mut trouble = Trouble::default();
    let (first, last) = (
        (now - window_ms).div_euclid(86_400_000),
        now.div_euclid(86_400_000),
    );
    for day in first..=last {
        let path = data_root
            .join("fx")
            .join("log")
            .join(format!("{}.ndjson", qrp_data::Date(day as i32)));
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines() {
            let Ok(line) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(minute) = line["minute"]
                .as_i64()
                .filter(|_| line["event"] == "fx_live")
            else {
                continue;
            };
            if minute <= now - window_ms || minute > now {
                continue;
            }
            let count = |key: &str| line[key].as_u64().unwrap_or(0);
            trouble.minutes += 1;
            trouble.unreadable += count("unreadable");
            trouble.late += count("late");
            trouble.duplicate += count("duplicate");
            trouble.ahead += count("ahead");
            trouble.ahead_max_ms = trouble
                .ahead_max_ms
                .max(line["ahead_max_ms"].as_i64().unwrap_or(0));
            trouble.old_told += count("old_told");
            trouble.old_told_max_ms = trouble
                .old_told_max_ms
                .max(line["old_told_max_ms"].as_i64().unwrap_or(0));
        }
    }
    trouble
}

impl Trouble {
    /// The line `doctor` prints, and whether something could not be read (a warning). `None`
    /// when no minute line is in the window (no live rates, nothing to say).
    pub fn line(&self, window_minutes: i64) -> Option<(bool, String)> {
        (self.minutes > 0).then(|| {
            (
                self.unreadable > 0,
                format!(
                    "currency live rates, last {window_minutes} minutes ({} minute lines): {} not readable, {} late, {} repeated, {} ahead of the clock (the most {} ms), {} old when the exit check had them (the oldest {} ms) (counts only; the minute lines are in fx/log)",
                    self.minutes,
                    self.unreadable,
                    self.late,
                    self.duplicate,
                    self.ahead,
                    self.ahead_max_ms,
                    self.old_told,
                    self.old_told_max_ms
                ),
            )
        })
    }
}

#[cfg(test)]
mod through_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx_view::rfc3339_ms;
    use std::sync::atomic::{AtomicI64, Ordering};

    fn quote(epoch: &str, symbol: &str, bid: &str, ask: &str, t: &str) -> Event {
        Event {
            event: "market.quote".into(),
            epoch: epoch.into(),
            seq: 1,
            at: String::new(),
            data: json!({"symbol": symbol, "bid": bid, "ask": ask, "t": t}),
        }
    }

    /// The lines kept of a day's file and what was added since tell what the whole file
    /// tells, whatever was done to the file between two reads.
    #[test]
    fn a_days_file_read_from_where_the_last_read_ended_tells_what_the_whole_file_tells() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("2026-11-27.ndjson");
        let line = |t: i64| serde_json::to_string(&Bar::new(t, 155.1, 155.12, t)).unwrap();
        let whole = || -> Vec<Bar> {
            std::fs::read_to_string(&path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        };
        let read = || {
            let mut bars = Vec::new();
            lines_of(&path, &mut |bar| bars.push(bar.clone()));
            assert_eq!(bars, whole());
            bars.len()
        };
        let add = |text: &str| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        };
        // No file, lines added one by one, the same file read twice.
        assert_eq!(read(), 0);
        for t in 1..=5 {
            add(&format!("{}\n", line(t * 60_000)));
            assert_eq!(read(), t as usize);
            assert_eq!(read(), t as usize);
        }
        // A line that does not read, and a last line without its end: told as it reads now,
        // and again with its end.
        add("not a bar\n");
        let last = line(6 * 60_000);
        add(&last[..last.len() - 9]);
        assert_eq!(read(), 5);
        add(&last[last.len() - 9..]);
        assert_eq!(read(), 6);
        add("\n");
        assert_eq!(read(), 6);
        // Written over with other lines, as long or longer: not what was read goes on.
        let other: String = (11..=17)
            .map(|t| format!("{}\n", line(t * 60_000)))
            .collect();
        std::fs::write(&path, &other).unwrap();
        assert_eq!(read(), 7);
        // Shorter, then removed.
        std::fs::write(&path, format!("{}\n", line(60_000))).unwrap();
        assert_eq!(read(), 1);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read(), 0);
        assert!(!lock(&DAYS_KEPT).as_ref().unwrap().days.contains_key(&path));
    }

    /// What is kept of the days' files stays within its bytes: the files not read for the
    /// longest are let go of.
    #[test]
    fn the_lines_kept_of_the_days_files_stay_within_their_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let line = |t: i64| serde_json::to_string(&Bar::new(t, 155.1, 155.12, t)).unwrap();
        let day: String = (0..1440)
            .map(|t| format!("{}\n", line(t * 60_000)))
            .collect();
        let files = DAYS_KEPT_BYTES / (1440 * std::mem::size_of::<Bar>()) + 8;
        for n in 0..files {
            let path = dir.path().join(format!("{n}.ndjson"));
            std::fs::write(&path, &day).unwrap();
            let mut bars = 0;
            lines_of(&path, &mut |_| bars += 1);
            assert_eq!(bars, 1440);
            assert!(lock(&DAYS_KEPT).as_ref().unwrap().bytes() <= DAYS_KEPT_BYTES);
        }
        let kept = lock(&DAYS_KEPT);
        let kept = &kept.as_ref().unwrap().days;
        assert!(!kept.contains_key(&dir.path().join("0.ndjson")));
        assert!(kept.contains_key(&dir.path().join(format!("{}.ndjson", files - 1))));
    }

    fn lines(root: &Path, pair: &str, day: &str) -> Vec<Bar> {
        let path = root
            .join("fx")
            .join("live")
            .join(pair)
            .join(format!("{day}.ndjson"));
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// A writer the test reads, that fails once told to (the reader went away).
    #[derive(Clone, Default)]
    struct Pipe {
        text: Arc<Mutex<String>>,
        gone: Arc<std::sync::atomic::AtomicBool>,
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
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_bar_keeps_when_its_high_and_low_were_made_and_old_lines_read_without() {
        let t = rfc3339_ms("2026-11-25T10:00:00Z").unwrap();
        let mut bar = Bar::new(t, 155.10, 155.12, t + 500);
        bar.add(155.20, 155.22, t + 12_000); // high
        bar.add(155.05, 155.07, t + 30_000); // low
        bar.add(155.20, 155.22, t + 40_000); // the same high again: the first is kept
        bar.add(155.05, 155.08, t + 1_000); // late by its own time: an earlier BID low
        assert_eq!(bar.hl_ms, Some([12_000, 1_000, 12_000, 30_000]));
        let line = serde_json::to_string(&bar).unwrap();
        assert!(
            line.contains("\"hl_ms\":[12000,1000,12000,30000]"),
            "{line}"
        );
        let old: Bar = serde_json::from_str(
            r#"{"t":0,"bid":[1,1,1,1],"ask":[1,1,1,1],"ticks":1,"first":0,"last":0}"#,
        )
        .unwrap();
        assert_eq!(old.hl_ms, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("hl_ms"));
    }

    #[test]
    fn a_stream_sends_a_snapshot_then_thinned_rates_and_each_finished_bar() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-25T10:00:01Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        live.quote(
            "gmo-fx",
            &quote(
                "e1",
                "USD_JPY",
                "155.10",
                "155.12",
                "2026-11-25T10:00:00.500Z",
            ),
        );
        let pipe = Pipe::default();
        let (me, mut out) = (Arc::clone(&live), pipe.clone());
        let serving = std::thread::spawn(move || {
            me.serve_stream(
                &mut out,
                &["USD_JPY", "EUR_JPY"],
                Duration::from_millis(300),
            )
        });
        wait_for(&pipe, |t| t.matches("event: snapshot").count() == 2);
        // Many rates at once: one `live` with the newest, the rest thinned.
        for i in 0..50 {
            live.quote(
                "gmo-fx",
                &quote(
                    "e1",
                    "USD_JPY",
                    &format!("155.{:02}", 20 + i % 10),
                    "155.40",
                    &format!("2026-11-25T10:00:{:02}.000Z", 2 + i % 50),
                ),
            );
        }
        wait_for(&pipe, |t| t.contains("event: live"));
        std::thread::sleep(STREAM_GAP * 2);
        // The next minute finishes the bar: one `bar`.
        live.quote(
            "gmo-fx",
            &quote(
                "e1",
                "USD_JPY",
                "155.30",
                "155.32",
                "2026-11-25T10:01:00.100Z",
            ),
        );
        wait_for(&pipe, |t| t.contains("event: bar"));
        // Quiet: a `ping` event (a named one: the page's EventSource does not hand on a comment line).
        wait_for(&pipe, |t| t.contains("event: ping"));
        pipe.gone.store(true, Ordering::SeqCst);
        live.quote(
            "gmo-fx",
            &quote(
                "e1",
                "USD_JPY",
                "155.31",
                "155.33",
                "2026-11-25T10:01:01.000Z",
            ),
        );
        serving.join().unwrap();
        let got = events(&lock(&pipe.text));
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(&names[..2], ["snapshot", "snapshot"]);
        assert_eq!(got[0].1["pair"], "USD_JPY");
        assert_eq!(got[0].1["current"]["ticks"], 1);
        assert_eq!(got[1].1["pair"], "EUR_JPY");
        assert_eq!(got[1].1["bars"], json!([]));
        let lives = names.iter().filter(|n| **n == "live").count();
        assert!((1..=3).contains(&lives), "{names:?}");
        let bars: Vec<&Value> = got
            .iter()
            .filter(|(n, _)| n == "bar")
            .map(|(_, d)| d)
            .collect();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0]["pair"], "USD_JPY");
        assert_eq!(bars[0]["bar"]["ticks"], 51);
        let last_live = got.iter().rev().find(|(n, _)| n == "live").unwrap();
        assert!(last_live.1["last"]["bid"].is_number());
    }

    #[test]
    fn streams_are_limited_and_unknown_pairs_refused() {
        let dir = tempfile::tempdir().unwrap();
        let live = FxLive::new(dir.path());
        assert_eq!(live.stream("pairs=ZAR_JPY").err().unwrap().status, 404);
        let open: Vec<Response> = (0..STREAM_MAX)
            .map(|_| live.stream("pairs=USD_JPY,EUR_JPY").ok().unwrap())
            .collect();
        assert_eq!(open[0].content_type, "text/event-stream");
        let busy = live.stream("").err().unwrap();
        assert_eq!(busy.status, 429);
        assert!(String::from_utf8_lossy(&busy.body).contains("FX_STREAM_BUSY"));
        // A stream that ends gives its place back.
        let mut open = open.into_iter();
        let mut first = open.next().unwrap();
        let pipe = Pipe::default();
        pipe.gone.store(true, Ordering::SeqCst);
        (first.stream.take().unwrap())(&mut pipe.clone());
        assert!(live.stream("").is_ok());
        // So does one never written (dropped): every place is free again.
        drop(open);
        assert_eq!(live.open_streams.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn rates_make_minute_bars_that_are_finished_by_the_next_minute_or_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-25T10:00:01Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        for (bid, ask, t) in [
            ("155.10", "155.12", "2026-11-25T10:00:00.500Z"),
            ("155.20", "155.22", "2026-11-25T10:00:20.000Z"),
            ("155.05", "155.07", "2026-11-25T10:00:40.000Z"),
            ("155.15", "155.17", "2026-11-25T10:00:59.900Z"),
        ] {
            live.quote("gmo-fx", &quote("e1", "USD_JPY", bid, ask, t));
        }
        assert!(lines(dir.path(), "USD_JPY", "2026-11-25").is_empty());
        // A rate of the next minute finishes the bar.
        live.quote(
            "gmo-fx",
            &quote(
                "e1",
                "USD_JPY",
                "155.16",
                "155.18",
                "2026-11-25T10:01:00.100Z",
            ),
        );
        let written = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!(written.len(), 1);
        let bar = &written[0];
        assert_eq!(bar.t, rfc3339_ms("2026-11-25T10:00:00Z").unwrap());
        assert_eq!(bar.bid, [155.10, 155.20, 155.05, 155.15]);
        assert_eq!(bar.ask, [155.12, 155.22, 155.07, 155.17]);
        assert_eq!(bar.ticks, 4);
        // The first bar since the start may lack the rates before the first one.
        assert!(bar.gap);
        // A rate of a finished minute is not used.
        live.quote(
            "gmo-fx",
            &quote("e1", "USD_JPY", "150", "150.1", "2026-11-25T10:00:30.000Z"),
        );
        // No rate since: the clock finishes the bar SETTLE_MS after its minute.
        clock.store(
            rfc3339_ms("2026-11-25T10:02:02Z").unwrap(),
            Ordering::SeqCst,
        );
        live.tick();
        assert_eq!(lines(dir.path(), "USD_JPY", "2026-11-25").len(), 1);
        clock.store(
            rfc3339_ms("2026-11-25T10:02:03Z").unwrap(),
            Ordering::SeqCst,
        );
        live.tick();
        let written = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!(written.len(), 2);
        assert_eq!((written[1].ticks, written[1].gap), (1, false));
        // The screen's read: the finished bars and the last rate.
        let read: Value = serde_json::from_slice(&live.read("USD_JPY").ok().unwrap().body).unwrap();
        assert_eq!(read["bars"].as_array().unwrap().len(), 2);
        assert_eq!(read["current"], Value::Null);
        assert_eq!(read["last"]["bid"], 155.16);
        assert!(live.latest(5_000).is_none());
        assert_eq!(live.latest(200_000).unwrap().1.len(), 1);
        // The minute's line says, pair by pair, the rates and how long after its minute the
        // bar was finished (here by the clock: SETTLE_MS).
        clock.store(
            rfc3339_ms("2026-11-25T10:03:00Z").unwrap(),
            Ordering::SeqCst,
        );
        live.tick();
        let log: Vec<Value> = std::fs::read_dir(dir.path().join("fx").join("log"))
            .unwrap()
            .flat_map(|f| {
                std::fs::read_to_string(f.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect::<Vec<Value>>()
            })
            .filter(|l: &Value| l["event"] == "fx_live")
            .collect();
        let first = &log[0]["pairs"]["USD_JPY"];
        assert_eq!(
            (&first["ticks"], &first["delay_max_ms"]),
            (&json!(6), &json!(500))
        );
        let settled = log
            .iter()
            .find(|l| l["minute"] == rfc3339_ms("2026-11-25T10:02:00Z").unwrap())
            .unwrap();
        assert_eq!(settled["pairs"]["USD_JPY"]["finish_lag_ms"], SETTLE_MS);
        assert!(
            !log.iter().any(|l| l.to_string().contains("155.")),
            "no price"
        );
    }

    /// `doctor` says how many live rates were not taken in, from the minute lines of the log:
    /// those of the last window only, over a change of the UTC day, other lines and lines that
    /// are not JSON left alone.
    #[test]
    fn the_minute_lines_of_the_log_are_summed_over_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("fx").join("log");
        std::fs::create_dir_all(&log).unwrap();
        let day = rfc3339_ms("2026-11-26T00:00:00Z").unwrap();
        let now = day + 10 * MINUTE_MS;
        let minute = |at: i64, unreadable: u64, late: u64, duplicate: u64| {
            json!({"event": "fx_live", "minute": at, "unreadable": unreadable, "late": late,
                "duplicate": duplicate})
            .to_string()
        };
        let other = json!({"event": "fx_live_rolled", "minute": now - MINUTE_MS, "unreadable": 99});
        let yesterday = [
            // Inside the window of 30 minutes (it begins after 23:40), at its start and before it.
            minute(day - 10 * MINUTE_MS, 1, 2, 3),
            minute(day - 20 * MINUTE_MS, 50, 50, 50),
            minute(day - 40 * MINUTE_MS, 70, 70, 70),
        ];
        let today = [
            minute(day + 5 * MINUTE_MS, 4, 0, 1),
            other.to_string(),
            "not json".to_owned(),
            // After now: not counted.
            minute(now + MINUTE_MS, 80, 80, 80),
        ];
        std::fs::write(log.join("2026-11-25.ndjson"), yesterday.join("\n")).unwrap();
        std::fs::write(log.join("2026-11-26.ndjson"), today.join("\n")).unwrap();
        let trouble = recent_trouble(dir.path(), now, 30 * MINUTE_MS);
        assert_eq!(
            trouble,
            Trouble {
                minutes: 2,
                unreadable: 5,
                late: 2,
                duplicate: 4,
                ..Trouble::default()
            }
        );
        let (warn, line) = trouble.line(30).unwrap();
        assert!(warn);
        assert!(line.contains("2 minute lines): 5 not readable, 2 late, 4 repeated"));
        // Nothing unreadable: said without a warning; no minute lines: nothing said.
        let quiet = Trouble {
            minutes: 3,
            ..Trouble::default()
        };
        assert_eq!(quiet.line(60).map(|(warn, _)| warn), Some(false));
        assert_eq!(Trouble::default().line(60), None);
        assert_eq!(
            recent_trouble(&dir.path().join("missing"), now, 30 * MINUTE_MS),
            Trouble::default()
        );
    }

    /// Under a showcase's data root the invented rates of a weekend make bars, are read back
    /// and the market is never said to be closed.
    /// The made-up pair is taken from the provider of its place alone, and nothing else is
    /// taken from that provider. Its bars are written under the place, not under the data
    /// root's own `fx/live`, and are made on the weekend too while the real pairs' are not.
    #[test]
    fn the_made_up_pair_is_taken_from_its_own_provider_and_kept_under_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pair = crate::fx_synthetic::PAIR;
        // A Saturday.
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-28T09:00:00Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(root, Box::new(move || c.load(Ordering::SeqCst)));
        for t in ["2026-11-28T09:00:10Z", "2026-11-28T09:01:05Z"] {
            clock.store(rfc3339_ms(t).unwrap(), Ordering::SeqCst);
            // From a source of real pairs the made-up pair is not taken.
            live.quote("gmo-fx", &quote("e1", pair, "100.10", "100.12", t));
            // From the place's provider: the made-up pair, and no real pair.
            live.quote_of("synth-fx", &quote("e2", pair, "100.10", "100.12", t), true);
            live.quote_of(
                "synth-fx",
                &quote("e2", "USD_JPY", "155.10", "155.12", t),
                true,
            );
        }
        let place = crate::fx_synthetic::dir(root);
        assert_eq!(lines(&place, pair, "2026-11-28").len(), 1);
        assert!(!root.join("fx").join("live").exists());
        assert!(live.last_rate("USD_JPY").is_none());
        let tail = live
            .bars_after(
                pair,
                rfc3339_ms("2026-11-28T08:00:00Z").unwrap(),
                Source::default(),
            )
            .unwrap();
        assert_eq!(tail.bars.len(), 1);
        // None of its rates was written down: the place was not opened for that.
        assert!(!place.join("fx/ticks").exists());
        // Turned off: nothing of the pair is held in memory any more.
        assert!(live.last_rate(pair).is_some());
        live.forget(pair);
        assert!(live.last_rate(pair).is_none());
    }

    /// While the made-up pair is on its rates are written down under its place, with no
    /// person's start, beside what is (or is not) written down of the real pairs; turned off,
    /// no more is written.
    #[test]
    fn the_made_up_pairs_rates_are_written_down_under_its_place_while_it_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pair = crate::fx_synthetic::PAIR;
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-28T09:00:00Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(root, Box::new(move || c.load(Ordering::SeqCst)));
        let place = crate::fx_synthetic::dir(root);
        let rate = |t: &str, bid: &str| {
            clock.store(rfc3339_ms(t).unwrap(), Ordering::SeqCst);
            live.quote_of("synth-fx", &quote("e2", pair, bid, "100.12", t), true);
            live.quote("gmo-fx", &quote("e1", "USD_JPY", "155.10", "155.12", t));
        };
        let written = || {
            if let Some(ticks) = lock(&live.made_up_ticks).as_ref() {
                ticks.flush();
            }
            std::fs::read_to_string(place.join("fx/ticks").join(pair).join("2026-11-28.ndjson"))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<Value>>()
        };
        live.write_down_made_up(&place);
        rate("2026-11-28T09:00:10Z", "100.10");
        rate("2026-11-28T09:00:11Z", "100.11");
        let at = rfc3339_ms("2026-11-28T09:00:10Z").unwrap();
        assert_eq!(
            written(),
            [
                json!([at, 0, null, "100.10", "100.12"]),
                json!([at + 1000, 0, null, "100.11", "100.12"]),
            ]
        );
        // The real pairs' are their own: nothing of them was started, nothing is written.
        assert!(!root.join("fx/ticks").exists());
        assert!(!place.join("fx/ticks/USD_JPY").exists());
        // Opened again (the Service started again, or the pair turned on again): it goes on.
        live.write_down_made_up(&place);
        rate("2026-11-28T09:00:12Z", "100.12");
        assert_eq!(written().len(), 3);
        live.forget(pair);
        rate("2026-11-28T09:00:13Z", "100.13");
        assert_eq!(written().len(), 3);
    }

    #[test]
    fn a_showcase_has_no_weekend() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(qrp_data::showcase::MARK), "").unwrap();
        assert!(!keeps_weekends(dir.path()));
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-28T09:00:00Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        assert_eq!(live.weekend_opens_at(), None);
        for t in ["2026-11-28T09:00:10Z", "2026-11-28T09:01:05Z"] {
            clock.store(rfc3339_ms(t).unwrap(), Ordering::SeqCst);
            live.quote("synth-fx", &quote("e1", "USD_JPY", "155.10", "155.12", t));
        }
        let saturday = lines(dir.path(), "USD_JPY", "2026-11-28");
        assert_eq!(saturday.len(), 1);
        let tail = live
            .bars_after(
                "USD_JPY",
                rfc3339_ms("2026-11-28T08:00:00Z").unwrap(),
                Source::default(),
            )
            .unwrap();
        assert_eq!(tail.bars.len(), 1);
        // Elsewhere the weekend is kept.
        let other = tempfile::tempdir().unwrap();
        assert!(keeps_weekends(other.path()));
        let live = FxLive::with_clock(other.path(), Box::new(move || clock.load(Ordering::SeqCst)));
        assert!(live.weekend_opens_at().is_some());
    }

    /// Made-up rates around a weekend: the last minute of Saturday morning is a bar, the rates
    /// the source keeps sending until Monday 07:00 in Japan are none, and a bar of those hours
    /// written before this rule is not read back.
    #[test]
    fn no_bar_is_made_of_the_hours_the_market_is_closed_for_the_weekend() {
        // 2026-11-27 is a Friday (UTC): 20:59 is Saturday 05:59 in Japan.
        for (at, closed) in [
            ("2026-11-27T20:59:59.999Z", false),
            ("2026-11-27T21:00:00Z", true),
            ("2026-11-28T12:00:00Z", true),
            ("2026-11-29T21:59:59.999Z", true),
            ("2026-11-29T22:00:00Z", false),
            ("2026-11-25T10:00:00Z", false),
            ("2026-11-20T21:30:00Z", true),
        ] {
            assert_eq!(
                closed_for_the_weekend(rfc3339_ms(at).unwrap()),
                closed,
                "{at}"
            );
        }
        let monday = rfc3339_ms("2026-11-29T22:00:00Z");
        for at in [
            "2026-11-27T21:00:00Z",
            "2026-11-28T12:00:00Z",
            "2026-11-29T21:59:59Z",
        ] {
            assert_eq!(weekend_opens_at(rfc3339_ms(at).unwrap()), monday, "{at}");
        }
        assert_eq!(weekend_opens_at(monday.unwrap()), None);
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-27T20:59:30Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        let rate = |t: &str| {
            clock.store(rfc3339_ms(t).unwrap(), Ordering::SeqCst);
            live.quote("gmo-fx", &quote("e1", "USD_JPY", "155.10", "155.12", t));
        };
        // Nothing is written down of the rates unless a person started that.
        assert!(!dir.path().join("fx/ticks").exists());
        rate("2026-11-27T20:59:30Z");
        assert!(!dir.path().join("fx/ticks").exists());
        // The same rate goes on coming through the weekend.
        rate("2026-11-27T21:00:05Z");
        rate("2026-11-27T21:01:05Z");
        rate("2026-11-28T09:00:00Z");
        live.tick();
        let saturday = lines(dir.path(), "USD_JPY", "2026-11-27");
        assert_eq!(saturday.len(), 1);
        assert_eq!(saturday[0].t, rfc3339_ms("2026-11-27T20:59:00Z").unwrap());
        assert!(lines(dir.path(), "USD_JPY", "2026-11-28").is_empty());
        // The last rate is still shown.
        assert_eq!(
            live.last_rate("USD_JPY").unwrap().2,
            rfc3339_ms("2026-11-28T09:00:00Z").unwrap()
        );
        // Monday 07:00 in Japan: bars again, and not marked as lacking rates.
        rate("2026-11-29T22:00:10Z");
        rate("2026-11-29T22:01:00Z");
        let monday = lines(dir.path(), "USD_JPY", "2026-11-29");
        assert_eq!((monday.len(), monday[0].gap), (1, false));
        // A bar of the closed hours written by an earlier build is left in its file and not read.
        let old = Bar::new(
            rfc3339_ms("2026-11-28T03:00:00Z").unwrap(),
            155.1,
            155.12,
            0,
        );
        let path = dir.path().join("fx/live/USD_JPY/2026-11-28.ndjson");
        std::fs::write(&path, format!("{}\n", serde_json::to_string(&old).unwrap())).unwrap();
        let tail = live
            .bars_after(
                "USD_JPY",
                rfc3339_ms("2026-11-27T20:00:00Z").unwrap(),
                Source::default(),
            )
            .unwrap();
        let minutes: Vec<i64> = tail.bars.iter().map(|b| b.open_time / 1000).collect();
        assert_eq!(
            minutes,
            [saturday[0].t, monday[0].t],
            "the closed hours are not in the tail"
        );
        assert!(path.exists());
    }

    #[test]
    fn a_service_started_again_reads_the_finished_bars_back_and_marks_its_first_bar() {
        let dir = tempfile::tempdir().unwrap();
        let at = |time: &str| rfc3339_ms(&format!("2026-11-25T{time}Z")).unwrap();
        let now = at("10:03:30");
        let first = FxLive::with_clock(dir.path(), Box::new(move || now));
        for minute in 0..3 {
            let t = format!("2026-11-25T10:0{minute}:10Z");
            first.quote("gmo-fx", &quote("e1", "USD_JPY", "155.1", "155.2", &t));
        }
        // 10:00 and 10:01 are finished; 10:02 was being made when the Service stopped.
        drop(first);
        let again = FxLive::with_clock(dir.path(), Box::new(move || now));
        let read = |live: &FxLive| -> Value {
            serde_json::from_slice(&live.read("USD_JPY").ok().unwrap().body).unwrap()
        };
        let before = read(&again);
        let times = |v: &Value| -> Vec<i64> {
            v["bars"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["t"].as_i64().unwrap())
                .collect()
        };
        assert_eq!(times(&before), [at("10:00:00"), at("10:01:00")]);
        assert_eq!(before["provider"], Value::Null);
        assert_eq!(read(&again)["current"], Value::Null);
        // A rate of a minute read back is late; the first bar made is marked.
        again.quote(
            "gmo-fx",
            &quote("e2", "USD_JPY", "155.1", "155.2", "2026-11-25T10:01:50Z"),
        );
        assert_eq!(read(&again)["current"], Value::Null);
        for time in ["10:03:40", "10:04:01", "10:05:01"] {
            let t = format!("2026-11-25T{time}Z");
            again.quote("gmo-fx", &quote("e2", "USD_JPY", "155.1", "155.2", &t));
        }
        let written = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!(
            written.iter().map(|b| (b.t, b.gap)).collect::<Vec<_>>(),
            [
                (at("10:00:00"), true),
                (at("10:01:00"), false),
                (at("10:03:00"), true),
                (at("10:04:00"), false)
            ]
        );
        assert_eq!(times(&read(&again)).len(), 4);
        // Bars older than the screen's window are not read back.
        let later = at("10:03:30") + (RECENT as i64 + 5) * MINUTE_MS;
        let late = FxLive::with_clock(dir.path(), Box::new(move || later));
        assert_eq!(times(&read(&late)), [] as [i64; 0]);
    }

    #[test]
    fn a_new_epoch_or_a_lost_source_marks_the_bar_being_made() {
        let dir = tempfile::tempdir().unwrap();
        let now = rfc3339_ms("2026-11-25T10:00:30Z").unwrap();
        let live = FxLive::with_clock(dir.path(), Box::new(move || now));
        live.quote(
            "gmo-fx",
            &quote("e1", "EUR_JPY", "162.1", "162.2", "2026-11-25T10:00:01Z"),
        );
        live.quote(
            "gmo-fx",
            &quote("e2", "EUR_JPY", "162.1", "162.2", "2026-11-25T10:00:10Z"),
        );
        live.quote(
            "gmo-fx",
            &quote("e2", "EUR_JPY", "162.1", "162.2", "2026-11-25T10:01:10Z"),
        );
        live.mark_gap("gmo-fx");
        live.quote(
            "gmo-fx",
            &quote("e2", "EUR_JPY", "162.1", "162.2", "2026-11-25T10:02:10Z"),
        );
        let written = lines(dir.path(), "EUR_JPY", "2026-11-25");
        assert_eq!(
            written.iter().map(|b| b.gap).collect::<Vec<_>>(),
            [true, true]
        );
        // A rate of a pair outside the table, or an unreadable one, makes no bar.
        live.quote(
            "gmo-fx",
            &quote("e2", "ZAR_JPY", "8", "8.1", "2026-11-25T10:02:10Z"),
        );
        live.quote(
            "gmo-fx",
            &quote("e2", "USD_JPY", "x", "8.1", "2026-11-25T10:02:10Z"),
        );
        assert!(lines(dir.path(), "ZAR_JPY", "2026-11-25").is_empty());
        assert!(lines(dir.path(), "USD_JPY", "2026-11-25").is_empty());
    }

    /// Bars of rates that do not move are left out from the 10th of the run on (旧Issue 1907), and
    /// whether a bar is left out is told by the bars before it alone: the bars given to a judgement
    /// are the same whenever it is made, whatever came after.
    #[test]
    fn unchanged_bars_are_left_out_from_the_tenth_and_by_the_bars_before_them_alone() {
        let minute = FX_MINUTE_MICROS;
        let bar = |m: i64, bid: f64, ask: f64| qrp_data::FxBar {
            open_time: 1_000_000 * minute + m * minute,
            bid: [bid; 4],
            ask: [ask; 4],
        };
        let kept_of = |bars: &[qrp_data::FxBar]| -> (Vec<i64>, usize, usize) {
            let mut bars = bars.to_vec();
            let (dropped, _, end) = drop_unchanged(Source::default(), &mut bars);
            (
                bars.iter()
                    .map(|b| (b.open_time / minute) - 1_000_000)
                    .collect(),
                dropped,
                end,
            )
        };
        // 3 moving bars, then 70 bars of one value (the first of them jumps to it, the 69 after it
        // repeat it), then 5 moving bars.
        let mut series: Vec<qrp_data::FxBar> = (0..3)
            .map(|m| bar(m, 150.0 + m as f64 * 0.01, 150.002 + m as f64 * 0.01))
            .collect();
        series.extend((3..73).map(|m| bar(m, 150.07, 150.072)));
        series
            .extend((73..78).map(|m| bar(m, 150.1 + m as f64 * 0.001, 150.102 + m as f64 * 0.001)));
        let (kept, dropped, end) = kept_of(&series);
        // The 69 bars that repeat bar 3 are bars 4..73: the UNCHANGED_FROM-th of them and the later
        // ones are left out; the bars before it and the moving ones stay.
        let n = UNCHANGED_FROM as i64;
        let last_kept = 3 + n - 1;
        assert_eq!((dropped as i64, end), (69 - (n - 1), 0));
        assert_eq!(kept.len() as i64, 78 - (69 - (n - 1)));
        assert!(
            kept.contains(&last_kept)
                && !kept.contains(&(last_kept + 1))
                && !kept.contains(&72)
                && kept.contains(&73)
        );
        // Exactly n - 1 unchanged bars after the first are none left out; n leave one out.
        let run = |n: i64| -> Vec<qrp_data::FxBar> {
            let mut v = vec![bar(0, 150.0, 150.002)];
            v.extend((1..=n).map(|m| bar(m, 150.0, 150.002)));
            v
        };
        assert_eq!(
            kept_of(&run(n - 1)),
            ((0..=n - 1).collect(), 0, n as usize - 1)
        );
        assert_eq!(kept_of(&run(n)).1, 1);
        // The run a series ends with is told (those left out included).
        assert_eq!(kept_of(&run(100)).2, 100);
        // A prefix of a series gives the bars the whole series gives that are in the prefix:
        // nothing left out is decided by what comes after it.
        let (whole, ..) = kept_of(&series);
        for end in 1..=series.len() {
            let (part, ..) = kept_of(&series[..end]);
            let expected: Vec<i64> = whole
                .iter()
                .copied()
                .filter(|m| (*m as usize) < end)
                .collect();
            assert_eq!(part, expected, "the first {end} bars");
        }
        // A run is broken by a stretch with no bar that is long (the weekend), by a bar that does
        // not repeat the close before it (a jump), by a bar whose four values differ, and by a
        // side that moves.
        // (The bars after a break are a run of their own: its first is the base.)
        let mut broken = run(5);
        let from = 6 + UNCHANGED_GAP_MINUTES;
        broken.extend((from..=60).map(|m| bar(m, 150.0, 150.002)));
        assert_eq!(
            kept_of(&broken).1 as i64,
            (60 - from + 1) - n,
            "a long stretch is missing"
        );
        let mut bridged = run(5);
        let from = 5 + UNCHANGED_GAP_MINUTES;
        bridged.extend((from..=60).map(|m| bar(m, 150.0, 150.002)));
        // 6 bars of the first part, then the others: the run goes on, n - 1 are kept in all.
        assert_eq!(
            kept_of(&bridged).1 as i64,
            (6 + (60 - from + 1)) - n,
            "a stretch the count bridges"
        );
        let mut jumped = run(5);
        jumped.extend((6..=60).map(|m| bar(m, 150.5, 150.502)));
        assert_eq!(kept_of(&jumped).1 as i64, (60 - 6 + 1) - n, "a jump");
        let mut ranged = run(100);
        ranged[50].bid[1] = 150.001;
        ranged[50].bid[0] = 150.0;
        assert!(
            kept_of(&ranged).1 < kept_of(&run(100)).1,
            "a bar with a range"
        );
        let mut ask = run(100);
        for b in ask.iter_mut().skip(30) {
            b.ask = [150.003; 4];
        }
        assert!(kept_of(&ask).1 < kept_of(&run(100)).1, "the ask moved");
    }

    /// A minute that lacks in a stale feed does not begin the count again (up to
    /// [`UNCHANGED_GAP_MINUTES`] minutes between two bars), and the run goes on from the last bars
    /// the source's own history holds (QV, 旧Issue 1907): what was left out of the live bars stays
    /// out when the history comes over a part of the run.
    #[test]
    fn a_missing_minute_does_not_begin_the_count_again_and_a_run_goes_on_from_the_stored_bars() {
        let minute = FX_MINUTE_MICROS;
        let bar = |m: i64| qrp_data::FxBar {
            open_time: 2_000_000 * minute + m * minute,
            bid: [150.0; 4],
            ask: [150.002; 4],
        };
        let dropped_of = |stored: &[qrp_data::FxBar], minutes: &[i64]| -> (usize, usize) {
            let mut bars: Vec<_> = minutes.iter().map(|m| bar(*m)).collect();
            let source = Source {
                stored,
                final_through: None,
            };
            let (dropped, _, end) = drop_unchanged(source, &mut bars);
            (dropped, end)
        };
        let n = UNCHANGED_FROM;
        // Every other minute is missing: 30 bars over 60 minutes are one run (29 repeat the first).
        let every_other: Vec<i64> = (0..60).step_by(2).collect();
        assert_eq!(dropped_of(&[], &every_other), (30 - n, 29));
        // The same with one more minute missing than the count bridges: no run.
        let apart: Vec<i64> = (0..30).map(|k| k * (UNCHANGED_GAP_MINUTES + 1)).collect();
        assert_eq!(dropped_of(&[], &apart), (0, 0));
        // The history holds the first 40 minutes of a run, the live bars are the 30 after it: none
        // of the live bars begins a run of its own.
        let stored: Vec<_> = (0..40).map(bar).collect();
        let live: Vec<i64> = (40..70).collect();
        assert_eq!(dropped_of(&stored, &live), (30, 69));
        // The history holds 5 bars of a run (the live ones go on from its 5th repeat): the live
        // ones leave bars out from the run's UNCHANGED_FROM-th bar on.
        assert_eq!(
            dropped_of(&stored[..5], &(5..40).collect::<Vec<_>>()),
            (40 - n, 39)
        );
        // The history's last bar is far before the first live one (a hole): the run begins there.
        assert_eq!(
            dropped_of(&stored[..5], &(60..70).collect::<Vec<_>>()),
            (0, 9)
        );
        assert!(n > 10);
        // A history of a moving rate gives no run to go on from.
        let mut moving = stored.clone();
        for (k, b) in moving.iter_mut().enumerate() {
            b.bid = [149.0 + k as f64 * 0.001; 4];
            b.ask = [149.002 + k as f64 * 0.001; 4];
        }
        assert_eq!(dropped_of(&moving, &live), (30 - n, 29));
    }

    /// The bars before the time the source's bars are final to are left out whatever they are (the
    /// source has none for their minute), and the run is counted over them all: a run that went on
    /// through them is a long one at the end, and the bars after are the live ones.
    #[test]
    fn the_bars_the_source_is_final_past_and_has_none_of_are_left_out_and_the_run_goes_on_over_them()
     {
        let minute = FX_MINUTE_MICROS;
        let base = 3_000_000 * minute;
        let bar = |m: i64, level: f64| qrp_data::FxBar {
            open_time: base + m * minute,
            bid: [level; 4],
            ask: [level + 0.002; 4],
        };
        // 30 bars of one value, then 3 that move.
        let mut bars: Vec<_> = (0..30).map(|m| bar(m, 150.0)).collect();
        bars.extend((30..33).map(|m| bar(m, 150.0 + (m - 29) as f64 * 0.01)));
        // Final before minute 25 (UTC ms): bars 0..25 are not the source's.
        let through = (base + 25 * minute) / 1000;
        let source = Source {
            stored: &[],
            final_through: Some(through),
        };
        let mut left = bars.clone();
        let (dropped, unofficial, end) = drop_unchanged(source, &mut left);
        assert_eq!((unofficial, end), (25, 0));
        // The run's 15th bar is minute 15: of the bars the source may have, 25..30 are in the run
        // and left out by it, 30..33 stay.
        assert_eq!(dropped, 5);
        assert_eq!(left.len(), 3);
        // Nothing final: only the run leaves bars out.
        let mut left = bars.clone();
        let (dropped, unofficial, _) = drop_unchanged(Source::default(), &mut left);
        assert_eq!((dropped, unofficial), (29 - (UNCHANGED_FROM - 1), 0));
        // The run at the end counts the bars that were left out as not the source's.
        let mut flat = bars[..30].to_vec();
        let (_, unofficial, end) = drop_unchanged(source, &mut flat);
        assert_eq!((unofficial, end), (25, 29));
    }

    /// The tail read from the days' files leaves the unchanged bars out and says how many, and how
    /// long the run it ends with is.
    #[test]
    fn the_tail_leaves_out_the_unchanged_bars_and_says_how_many() {
        let dir = tempfile::tempdir().unwrap();
        let after = rfc3339_ms("2026-11-25T10:00:00Z").unwrap();
        let now = after + 200 * MINUTE_MS;
        for (m, bid) in (1..=100)
            .map(|m| (m, 150.0))
            .chain([(101, 150.5), (102, 150.5)])
        {
            let mut bar = Bar::new(
                after + m * MINUTE_MS,
                bid,
                bid + 0.002,
                after + m * MINUTE_MS,
            );
            bar.gap = false;
            FxLive::with_clock(dir.path(), Box::new(move || now))
                .write("USD_JPY", &bar)
                .unwrap();
        }
        let tail =
            FxLive::bars_after_at(dir.path(), "USD_JPY", after, now, Source::default()).unwrap();
        // 100 bars at one value (the first begins the run, 99 repeat it): the UNCHANGED_FROM-th
        // and the later ones are left out; then a bar that jumps and one that repeats it.
        let dropped = 99 - (UNCHANGED_FROM - 1);
        assert_eq!((tail.unchanged_dropped, tail.unchanged_end), (dropped, 1));
        assert_eq!(tail.bars.len(), 102 - dropped);
    }

    /// A notification the provider sends again (the same epoch and number) is taken once, and
    /// counted as `duplicate`; the same numbers of another epoch are another connection's, and
    /// a number gone back that was not seen is a new one.
    #[test]
    fn a_notification_sent_twice_is_taken_once_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-25T10:00:01Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        let listener = live.listener("gmo-fx", false);
        let send = |epoch: &str, seq: u64, bid: &str, ask: &str, t: &str| {
            let mut event = quote(epoch, "USD_JPY", bid, ask, t);
            event.seq = seq;
            listener.event(&event);
        };
        send("e1", 1, "155.10", "155.12", "2026-11-25T10:00:05Z");
        send("e1", 2, "155.20", "155.22", "2026-11-25T10:00:10Z");
        // Sent again, its content altered on the way: still the same notification, not used.
        send("e1", 2, "155.90", "155.92", "2026-11-25T10:00:15Z");
        send("e1", 3, "155.15", "155.17", "2026-11-25T10:00:20Z");
        // The next minute finishes the bar (and has its own rates: number 4, then 6, then the
        // number 5 that was never seen, which is a new notification and not a repeat).
        send("e1", 4, "155.30", "155.32", "2026-11-25T10:01:05Z");
        send("e1", 6, "155.31", "155.33", "2026-11-25T10:01:10Z");
        send("e1", 5, "155.32", "155.34", "2026-11-25T10:01:15Z");
        // The numbers of another epoch begin again: number 1 of epoch e2 is not a repeat.
        send("e2", 1, "155.33", "155.35", "2026-11-25T10:01:20Z");
        send("e2", 1, "155.99", "156.01", "2026-11-25T10:01:25Z");
        // The third minute finishes the second bar.
        send("e2", 2, "155.40", "155.42", "2026-11-25T10:02:05Z");
        let written = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!(written.len(), 2, "{written:?}");
        let (first, second) = (&written[0], &written[1]);
        assert_eq!(first.ticks, 3);
        assert_eq!(first.bid, [155.10, 155.20, 155.10, 155.15]);
        assert_eq!(first.ask, [155.12, 155.22, 155.12, 155.17]);
        assert_eq!(second.ticks, 4);
        assert_eq!(second.bid, [155.30, 155.33, 155.30, 155.33]);
        // The minute lines say how many were sent again.
        clock.store(
            rfc3339_ms("2026-11-25T10:04:00Z").unwrap(),
            Ordering::SeqCst,
        );
        live.tick();
        let repeated: u64 = std::fs::read_dir(dir.path().join("fx").join("log"))
            .unwrap()
            .flat_map(|f| {
                std::fs::read_to_string(f.unwrap().path())
                    .unwrap()
                    .lines()
                    .map(|l| serde_json::from_str::<Value>(l).unwrap())
                    .collect::<Vec<_>>()
            })
            .filter(|l| l["event"] == "fx_live")
            .map(|l| l["duplicate"].as_u64().unwrap_or(0))
            .sum();
        assert_eq!(repeated, 2);
    }

    /// Rates that come in another order than their own times: the open and the close of a bar
    /// are the rates of its earliest and latest time, and of two rates at one time the one that
    /// came later is the close; the high and the low are of all of them.
    #[test]
    fn rates_out_of_order_inside_a_minute_open_and_close_by_their_own_time() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms("2026-11-25T10:00:01Z").unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        // In the order they came (their times: 30, 10, 50, 20, 50 seconds).
        for (bid, ask, t) in [
            ("155.20", "155.22", "2026-11-25T10:00:30Z"),
            ("155.10", "155.12", "2026-11-25T10:00:10Z"),
            ("155.05", "155.07", "2026-11-25T10:00:50Z"),
            ("155.30", "155.32", "2026-11-25T10:00:20Z"),
            ("155.07", "155.09", "2026-11-25T10:00:50Z"),
        ] {
            live.quote("gmo-fx", &quote("e1", "USD_JPY", bid, ask, t));
        }
        live.quote(
            "gmo-fx",
            &quote(
                "e1",
                "USD_JPY",
                "155.16",
                "155.18",
                "2026-11-25T10:01:00.100Z",
            ),
        );
        let written = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!(written.len(), 1, "{written:?}");
        let bar = &written[0];
        assert_eq!(bar.ticks, 5);
        // Open: the rate of 10 s. Close: of the two rates of 50 s, the one that came later.
        assert_eq!(bar.bid, [155.10, 155.30, 155.05, 155.07]);
        assert_eq!(bar.ask, [155.12, 155.32, 155.07, 155.09]);
    }

    #[test]
    fn the_bars_are_compared_with_the_sources_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let minute = |m: i64| rfc3339_ms("2026-11-25T10:00:00Z").unwrap() + m * MINUTE_MS;
        let plane = qrp_data::DataPlane::new(&root);
        let mut ingest = plane.ingest().unwrap();
        let official: Vec<qrp_data::FxBar> = (0..3)
            .map(|m| qrp_data::FxBar {
                open_time: minute(m) * 1_000,
                bid: [150.0; 4],
                ask: [150.02; 4],
            })
            .collect();
        ingest.add_fx_bars("USD_JPY", &official).unwrap();
        ingest.publish().unwrap();
        let live = FxLive::with_clock(&root, Box::new(move || minute(10)));
        // Minutes 0 and 1 as the source's, minute 1 off by 0.5 pip on the BID close, minute 5 only here.
        for (m, bid_close) in [(0, 150.0), (1, 150.005), (5, 150.0)] {
            let mut bar = Bar::new(minute(m), 150.0, 150.02, minute(m));
            bar.bid[3] = bid_close;
            live.write("USD_JPY", &bar).unwrap();
        }
        let view = plane.open_view().unwrap();
        let answer: Value = serde_json::from_slice(
            &live
                .compare(&view, "USD_JPY", "2026-11-25")
                .ok()
                .unwrap()
                .body,
        )
        .unwrap();
        assert_eq!(answer["live"], 3);
        assert_eq!(answer["source"], 3);
        assert_eq!(answer["both"], 2);
        assert_eq!(answer["only_live"], 1);
        assert_eq!(answer["only_source"], 1);
        assert_eq!(answer["over_0_1_pip"], 1);
        assert_eq!(answer["bid_pips"]["close"]["max"], 0.5);
        assert_eq!(answer["ask_pips"]["close"]["max"], 0.0);
        assert!(live.compare(&view, "USD_JPY", "11/25").is_err());
    }

    /// Made-up bars: a day's file goes once the history holds a day past its end, or once it
    /// is too old to be read; the day being written and a day the history has not passed stay.
    #[test]
    fn the_days_files_no_longer_read_are_removed_with_a_line_of_what_they_held() {
        const DAY_MS: i64 = 86_400_000;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let at = |text: &str| rfc3339_ms(text).unwrap();
        let plane = qrp_data::DataPlane::new(&root);
        let mut ingest = plane.ingest().unwrap();
        // The history holds USD_JPY up to the 26th 12:00, and nothing of EUR_JPY.
        let official: Vec<qrp_data::FxBar> = ["2026-11-24T10:00:00Z", "2026-11-26T12:00:00Z"]
            .iter()
            .map(|t| qrp_data::FxBar {
                open_time: at(t) * 1_000,
                bid: [150.0; 4],
                ask: [150.02; 4],
            })
            .collect();
        ingest.add_fx_bars("USD_JPY", &official).unwrap();
        ingest.publish().unwrap();
        let now = at("2026-11-26T12:20:00Z");
        let live = FxLive::with_clock(&root, Box::new(move || now));
        for (pair, t) in [
            ("USD_JPY", "2026-11-24T10:00:00Z"),
            ("USD_JPY", "2026-11-24T10:01:00Z"),
            ("USD_JPY", "2026-11-25T10:00:00Z"),
            ("USD_JPY", "2026-11-26T12:10:00Z"),
            ("EUR_JPY", "2026-11-10T10:00:00Z"),
            ("EUR_JPY", "2026-11-24T10:00:00Z"),
        ] {
            live.write(pair, &Bar::new(at(t), 150.0, 150.02, at(t)))
                .unwrap();
        }
        let view = plane.open_view().unwrap();
        let logged = std::cell::RefCell::new(Vec::new());
        let removed = FxLive::roll(&root, &view, &FX_REAL_PAIRS, now, &|line| {
            logged.borrow_mut().push(line)
        });
        assert_eq!(removed, 2);
        let there =
            |pair: &str, day: &str| root.join(format!("fx/live/{pair}/{day}.ndjson")).exists();
        // The 24th ended a day and more before the last minute held; the 25th did not.
        assert!(!there("USD_JPY", "2026-11-24"));
        assert!(there("USD_JPY", "2026-11-25"));
        assert!(there("USD_JPY", "2026-11-26"));
        // Not followed: only by age.
        assert!(!there("EUR_JPY", "2026-11-10"));
        assert!(there("EUR_JPY", "2026-11-24"));
        let logged = logged.into_inner();
        let taken = logged.iter().find(|l| l["pair"] == "USD_JPY").unwrap();
        assert_eq!(taken["event"], "fx_live_rolled");
        assert_eq!(
            (&taken["day"], &taken["reason"]),
            (&json!("2026-11-24"), &json!("taken"))
        );
        assert_eq!(
            (taken["live"].as_u64(), taken["both"].as_u64()),
            (Some(2), Some(1))
        );
        assert_eq!(
            logged.iter().find(|l| l["pair"] == "EUR_JPY").unwrap()["reason"],
            "old"
        );
        // The times of the highs and lows stay in the month's file, each with whether it is
        // the source's own (10:00 is, 10:01 the source does not have).
        assert_eq!(taken["times_kept"], 2);
        let kept: Vec<Value> =
            std::fs::read_to_string(root.join("fx/live_hl/USD_JPY/2026-11.ndjson"))
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
        assert_eq!(
            kept,
            [
                json!({"t": at("2026-11-24T10:00:00Z"), "hl_ms": [0, 0, 0, 0], "sure": [true, true, true, true]}),
                json!({"t": at("2026-11-24T10:01:00Z"), "hl_ms": [0, 0, 0, 0], "sure": [false, false, false, false]}),
            ]
        );
        assert!(root.join("fx/live_hl/EUR_JPY/2026-11.ndjson").exists());
        // Read back by the minute: the later line of a minute written twice, nothing of a
        // minute or a month that is not there.
        let kept = KeptTimes::new(&root, "USD_JPY");
        let first = at("2026-11-24T10:00:00Z");
        assert_eq!(
            kept.at(first * 1000),
            Some(qrp_qql::fx_trial::HighLowTimes {
                ms: [0; 4],
                sure: [true; 4]
            })
        );
        assert_eq!(kept.at((first + 120_000) * 1000), None);
        assert_eq!(kept.at(at("2026-10-24T10:00:00Z") * 1000), None);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(root.join("fx/live_hl/USD_JPY/2026-11.ndjson"))
            .unwrap();
        writeln!(
            file,
            "{}",
            json!({"t": first, "hl_ms": [7, 9, 7, 9], "sure": [true, false, true, true]})
        )
        .unwrap();
        writeln!(file, "not a line").unwrap();
        assert_eq!(
            KeptTimes::new(&root, "USD_JPY").at(first * 1000),
            Some(qrp_qql::fx_trial::HighLowTimes {
                ms: [7, 9, 7, 9],
                sure: [true, false, true, true]
            })
        );
        // Again: nothing more to remove.
        assert_eq!(
            FxLive::roll(&root, &view, &FX_REAL_PAIRS, now + DAY_MS / 2, &|_| {}),
            0
        );
    }

    /// A file of the times of the highs and lows written as the trial's reader finds it
    /// (`fx/live_hl/<pair>/<month>.ndjson`, a line `{t, hl_ms, sure}` by the minute's beginning
    /// in UTC milliseconds), read into a trial of made-up bars: a minute that reached both the stop
    /// and the take-profit is told by the times (the high came first: the take-profit), where the
    /// body of the minute would have told the stop.
    #[test]
    fn the_times_of_a_file_kept_tell_which_of_a_minutes_high_and_low_came_first_in_a_trial() {
        use qrp_data::{DataPlane, Date, FxBar};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let first =
            (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
        let plane = DataPlane::new(&root);
        let bars: Vec<FxBar> = (0..1440i64)
            .map(|m| {
                // The minute 197 closes above its open and reaches both 0.5% above and below.
                let bid = match m {
                    197 => [100.0, 100.6, 99.4, 100.1],
                    198 => [100.1, 100.1, 100.0, 100.0],
                    _ => [100.0; 4],
                };
                FxBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    bid,
                    ask: bid.map(|p| p + 0.004),
                }
            })
            .collect();
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        let trial = qrp_qql::fx_trial::compile(&json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-02-29T06:00", "to": "2024-03-01T06:00", "slippage_bps": 0,
            "long": {"entry": "m.minute_of_day == 540", "max_bars": 4,
                     "stop_loss": 0.005, "take_profit": 0.005},
        }))
        .unwrap();
        let reason = |kept: &KeptTimes| {
            let result =
                qrp_qql::fx_trial::run_with_times(&view, &trial, Some(&|t| kept.at(t))).unwrap();
            let rows = result["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 1, "{result}");
            (
                rows[0][5].as_str().unwrap().to_owned(),
                result["summary"]["all"]["in_bar_order"].clone(),
            )
        };
        // No file: the body of the minute tells, and it closed above its open (the low first).
        let none = KeptTimes::new(&root, "USD_JPY");
        assert_eq!(reason(&none).0, "STOP");
        assert_eq!(reason(&none).1["body"], 1);
        // A line for the minute: the high at 1 second, the low at 30 seconds, all sure.
        let minute = (first + 197 * FX_MINUTE_MICROS) / 1_000;
        let month = qrp_data::Date(minute.div_euclid(86_400_000) as i32).to_string();
        let month_file = root.join(format!("fx/live_hl/USD_JPY/{}.ndjson", &month[..7]));
        std::fs::create_dir_all(month_file.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(&month_file).unwrap();
        for sure in [[true; 4], [true, false, true, true]] {
            writeln!(
                file,
                "{}",
                json!({"t": minute, "hl_ms": [1000, 30000, 1000, 30000], "sure": sure})
            )
            .unwrap();
            drop(file.flush());
            let kept = KeptTimes::new(&root, "USD_JPY");
            let (why, order) = reason(&kept);
            // A line that is sure is read; a later line of the same minute that is not sure
            // is the one kept, and is not read (the body again).
            if sure == [true; 4] {
                assert_eq!(why, "TAKE");
                assert_eq!(order["hl_time"], 1);
            } else {
                assert_eq!(why, "STOP");
                assert_eq!(order["body"], 1);
            }
        }
    }

    /// Made-up rates: the last minute a pair gets no bar of any more, and the minute told
    /// once as settled for every pair.
    #[test]
    fn a_minute_is_settled_by_a_later_bar_or_by_the_clock() {
        let dir = tempfile::tempdir().unwrap();
        let t = rfc3339_ms("2026-11-25T10:00:00Z").unwrap();
        let clock = Arc::new(AtomicI64::new(t + 30_000));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        let told = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&told);
        live.on_settled(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        // No rate yet: by the clock, the minute that ended 3 seconds ago or more.
        assert_eq!(live.settled_through("USD_JPY"), t - MINUTE_MS);
        live.quote(
            "gmo-fx",
            &quote("e1", "USD_JPY", "155.10", "155.12", "2026-11-25T10:00:30Z"),
        );
        // A bar is being made: the minute before it, whatever the clock.
        assert_eq!(live.settled_through("USD_JPY"), t - MINUTE_MS);
        live.tick();
        clock.store(t + MINUTE_MS + SETTLE_MS - 1, Ordering::SeqCst);
        live.tick();
        assert_eq!(live.settled_through("USD_JPY"), t - MINUTE_MS);
        assert_eq!(told.load(Ordering::SeqCst), 0);
        // Finished by the clock: its own minute, and the minute is told once.
        clock.store(t + MINUTE_MS + SETTLE_MS, Ordering::SeqCst);
        live.tick();
        live.tick();
        assert_eq!(live.settled_through("USD_JPY"), t);
        assert_eq!(live.settled_through("EUR_USD"), t);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        // Finished by a rate of the next minute: before the clock says so.
        live.quote(
            "gmo-fx",
            &quote("e1", "USD_JPY", "155.10", "155.12", "2026-11-25T10:01:59Z"),
        );
        clock.store(t + 2 * MINUTE_MS + 100, Ordering::SeqCst);
        live.quote(
            "gmo-fx",
            &quote("e1", "USD_JPY", "155.10", "155.12", "2026-11-25T10:02:00Z"),
        );
        assert_eq!(live.settled_through("USD_JPY"), t + MINUTE_MS);
        assert_eq!(live.settled_through("EUR_USD"), t);
    }
    /// A live set over a clock the test moves, and the rates it tells the check of the exits.
    #[allow(clippy::type_complexity)]
    fn clocked(
        start: &str,
    ) -> (
        tempfile::TempDir,
        Arc<AtomicI64>,
        Arc<FxLive>,
        Arc<Mutex<Vec<i64>>>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicI64::new(rfc3339_ms(start).unwrap()));
        let c = Arc::clone(&clock);
        let live = FxLive::with_clock(dir.path(), Box::new(move || c.load(Ordering::SeqCst)));
        live.limit_rates_ahead_of_the_clock();
        let told: Arc<Mutex<Vec<i64>>> = Arc::default();
        let t = Arc::clone(&told);
        live.on_rate(Box::new(move |_, _, _, at| t.lock().unwrap().push(at)));
        (dir, clock, live, told)
    }

    /// The counts of every minute line `fx_live` wrote under `dir` (the files are named by the
    /// real day, whatever the test's clock says), summed.
    fn trouble(dir: &Path, _now: i64) -> Trouble {
        let mut sum = Trouble::default();
        for file in std::fs::read_dir(dir.join("fx").join("log"))
            .into_iter()
            .flatten()
        {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for line in text.lines() {
                let Ok(line) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if line["event"] != "fx_live" {
                    continue;
                }
                let count = |key: &str| line[key].as_u64().unwrap_or(0);
                sum.minutes += 1;
                sum.late += count("late");
                sum.ahead += count("ahead");
                sum.ahead_max_ms = sum.ahead_max_ms.max(line["ahead_max_ms"].as_i64().unwrap());
                sum.old_told += count("old_told");
                sum.old_told_max_ms = sum
                    .old_told_max_ms
                    .max(line["old_told_max_ms"].as_i64().unwrap());
            }
        }
        sum
    }

    /// 旧Issue 1837 D2: one rate whose own time is a minute ahead of the clock closed the bar of
    /// the minute at once, the rates of that minute that came after it were dropped as late, and
    /// it was the newest rate by its time for ever (the real rates no longer reached the check
    /// of the exits). It is taken at the clock's time now: it closes nothing early, it is counted
    /// with how far ahead it was, and the bar and the check go on with the real rates.
    #[test]
    fn a_rate_ahead_of_the_clock_closes_no_bar_early_and_is_counted() {
        let ms = |text: &str| rfc3339_ms(text).unwrap();
        let q = |bid: &str, ask: &str, t: &str| quote("e1", "USD_JPY", bid, ask, t);
        let (dir, clock, live, told) = clocked("2026-11-25T10:00:21Z");
        live.quote("gmo-fx", &q("155.20", "155.22", "2026-11-25T10:00:20.000Z"));
        clock.store(ms("2026-11-25T10:00:26Z"), Ordering::SeqCst);
        live.quote("gmo-fx", &q("155.30", "155.32", "2026-11-25T10:01:05.000Z"));
        assert!(
            lines(dir.path(), "USD_JPY", "2026-11-25").is_empty(),
            "the bar of 10:00 is not finished by a rate of the next minute that is not there yet"
        );
        // The real rates of the minute go on into its bar and reach the check.
        clock.store(ms("2026-11-25T10:00:30Z"), Ordering::SeqCst);
        live.quote("gmo-fx", &q("155.25", "155.27", "2026-11-25T10:00:30.000Z"));
        assert_eq!(
            told.lock().unwrap().last().copied(),
            Some(ms("2026-11-25T10:00:30Z")),
            "the real rate is the newest, not starved by the early one"
        );
        // The early one was told at the clock's time of its coming, not at the time it carried.
        assert_eq!(
            told.lock().unwrap().get(1).copied(),
            Some(ms("2026-11-25T10:00:26Z"))
        );
        clock.store(ms("2026-11-25T10:01:04Z"), Ordering::SeqCst);
        live.tick();
        let bars = lines(dir.path(), "USD_JPY", "2026-11-25");
        assert_eq!((bars.len(), bars[0].ticks), (1, 3), "{bars:?}");
        // The minute line is written when the next minute begins.
        clock.store(ms("2026-11-25T10:02:04Z"), Ordering::SeqCst);
        live.tick();
        let seen = trouble(dir.path(), ms("2026-11-25T10:03:00Z"));
        assert_eq!((seen.late, seen.ahead), (0, 1), "{seen:?}");
        assert_eq!(seen.ahead_max_ms, 39_000);
        // A rate ahead by no more than the tolerance is taken as it is (the bar closes with it).
        let (dir, _clock, live, _told) = clocked("2026-11-25T10:00:58.000Z");
        live.quote("gmo-fx", &q("155.20", "155.22", "2026-11-25T10:00:57.000Z"));
        live.quote("gmo-fx", &q("155.30", "155.32", "2026-11-25T10:01:00.900Z"));
        assert_eq!(lines(dir.path(), "USD_JPY", "2026-11-25").len(), 1);
    }

    /// 旧Issue 1837 D2: a source whose clock runs ahead all the time (measured at 2 to 4 seconds
    /// for 48 minutes) loses no rate and leaves no bar open: every rate is taken at the time it
    /// came, the bars close in their minutes and none is counted late.
    #[test]
    fn a_clock_that_runs_ahead_for_good_loses_no_rate_and_leaves_no_bar_open() {
        let ms = |text: &str| rfc3339_ms(text).unwrap();
        let (dir, clock, live, _told) = clocked("2026-11-25T10:00:50Z");
        let from = ms("2026-11-25T10:00:50Z");
        for second in 0..=90_i64 {
            let now = from + second * 1_000;
            clock.store(now, Ordering::SeqCst);
            let own = qrp_provider::time::format_rfc3339_utc((now + 4_050) / 1_000);
            live.quote(
                "gmo-fx",
                &quote(
                    "e1",
                    "USD_JPY",
                    "155.20",
                    "155.22",
                    &format!("{}.050Z", &own[..19]),
                ),
            );
        }
        clock.store(ms("2026-11-25T10:03:00Z"), Ordering::SeqCst);
        live.tick();
        clock.store(ms("2026-11-25T10:04:00Z"), Ordering::SeqCst);
        live.tick();
        let bars = lines(dir.path(), "USD_JPY", "2026-11-25");
        let ticks: Vec<u32> = bars.iter().map(|bar| bar.ticks).collect();
        assert_eq!(ticks, [10, 60, 21], "{bars:?}");
        let seen = trouble(dir.path(), ms("2026-11-25T10:05:00Z"));
        assert_eq!((seen.late, seen.ahead), (0, 91), "{seen:?}");
    }

    /// 旧Issue 1837 D1: a rate that is old when it comes, of a minute already finished, is in no
    /// bar and is still told to the check of the exits as before (a stop that is found late is a
    /// fair late sign); now it is counted, with how old it was.
    #[test]
    fn an_old_rate_told_to_the_exit_check_is_counted_and_checked_as_before() {
        let ms = |text: &str| rfc3339_ms(text).unwrap();
        let q = |bid: &str, ask: &str, t: &str| quote("e1", "USD_JPY", bid, ask, t);
        let (dir, clock, live, told) = clocked("2026-11-25T10:00:30Z");
        live.quote("gmo-fx", &q("155.20", "155.22", "2026-11-25T10:00:20.000Z"));
        clock.store(ms("2026-11-25T10:02:10Z"), Ordering::SeqCst);
        live.tick();
        live.quote("gmo-fx", &q("154.00", "154.02", "2026-11-25T10:00:50.000Z"));
        assert_eq!(
            told.lock().unwrap().last().copied(),
            Some(ms("2026-11-25T10:00:50Z")),
            "told as before, at its own time"
        );
        assert_eq!(lines(dir.path(), "USD_JPY", "2026-11-25")[0].ticks, 1);
        clock.store(ms("2026-11-25T10:03:10Z"), Ordering::SeqCst);
        live.tick();
        let seen = trouble(dir.path(), ms("2026-11-25T10:04:00Z"));
        assert_eq!(
            (seen.old_told, seen.old_told_max_ms),
            (1, 80_000),
            "{seen:?}"
        );
        assert_eq!((seen.late, seen.ahead), (1, 0));
        let line = seen.line(30).unwrap().1;
        assert!(
            line.contains("1 old when the exit check had them (the oldest 80000 ms)"),
            "{line}"
        );
    }
}
