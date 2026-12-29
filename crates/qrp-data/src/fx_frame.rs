//! Bars of a longer frame made from the 1-minute bars of a currency pair when they are read
//! (docs/spec/data.md §4.13): the Data Plane stores nothing of a longer frame, so the rule of
//! a frame (its length, where a day begins) can change without rewriting the data. The bars
//! of some frames are made ahead beside the derived store and read from there
//! ([`crate::fx_frames`]): made of the same rows by the same rule, and made again when the
//! rule changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::relation::{
    Chunk, CryptoBarColumns, FX_MINUTE_MICROS, FxBar, FxBarColumns, FxBarM1, fx_bar_rows,
};
use crate::store::{SegmentMeta, View};

const DAY_MICROS: i64 = 86_400_000_000;

/// The frames a pair's 1-minute bars are read as.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FxFrame {
    M1,
    M5,
    M15,
    H1,
    H4,
    D1,
}

impl FxFrame {
    pub const ALL: [FxFrame; 6] = [
        FxFrame::M1,
        FxFrame::M5,
        FxFrame::M15,
        FxFrame::H1,
        FxFrame::H4,
        FxFrame::D1,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FxFrame::M1 => "m1",
            FxFrame::M5 => "m5",
            FxFrame::M15 => "m15",
            FxFrame::H1 => "h1",
            FxFrame::H4 => "h4",
            FxFrame::D1 => "d1",
        }
    }

    pub fn from_name(name: &str) -> Option<FxFrame> {
        FxFrame::ALL.into_iter().find(|frame| frame.name() == name)
    }

    /// The minutes one bar of the frame spans.
    pub fn minutes(self) -> i64 {
        match self {
            FxFrame::M1 => 1,
            FxFrame::M5 => 5,
            FxFrame::M15 => 15,
            FxFrame::H1 => 60,
            FxFrame::H4 => 240,
            FxFrame::D1 => 1440,
        }
    }

    pub fn micros(self) -> i64 {
        self.minutes() * FX_MINUTE_MICROS
    }

    /// The first instant of the frame's bar that holds the minute beginning at `open_time`
    /// (UTC microseconds), when a day begins `day_start` after 00:00 UTC (microseconds, a
    /// whole number of minutes in `0..DAY`): the bars are counted from the day's beginning,
    /// so that a day's bar and the 4-hour bars inside it share their edges.
    pub fn bar_of(self, open_time: i64, day_start: i64) -> i64 {
        let width = self.micros();
        (open_time - day_start).div_euclid(width) * width + day_start
    }
}

/// The facts of an instant in Japan's time (UTC+9), as a bar's beginning is read
/// (docs/spec/qql.md §2.9).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FxClock {
    /// Japan's date (days since 1970-01-01).
    pub day: i32,
    /// 1 (Monday) ..= 7 (Sunday).
    pub weekday: u8,
    pub minute_of_day: u32,
    /// The day is a 5/10 day: a weekday whose number is a multiple of 5, or a Friday when
    /// the Saturday or Sunday after it is one (the settlement moved before the weekend).
    /// Holidays are not looked at.
    pub gotobi: bool,
    /// The day is the last weekday (Monday to Friday) of its month. Holidays are not looked at.
    pub month_end: bool,
}

/// 1 (Monday) ..= 7 (Sunday) of a day (1970-01-01 was a Thursday).
fn weekday(day: i32) -> u8 {
    ((i64::from(day) + 3).rem_euclid(7) + 1) as u8
}

/// A financial centre whose own clock, daylight saving time included, an instant is read by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FxCentre {
    London,
    NewYork,
}

/// The minute of the day (0 ..= 1439) of the instant `micros` (UTC microseconds since
/// 1970-01-01) on the centre's own clock. Daylight saving time is worked out by the rules in
/// force (no table of time zones is read): London is an hour ahead of UTC from 01:00 UTC of
/// the last Sunday of March to 01:00 UTC of the last Sunday of October (the rule since 1996);
/// New York is four hours behind UTC from 02:00 of its clock on the second Sunday of March
/// to 02:00 on the first Sunday of November, and five hours otherwise (the rule since 2007).
/// An instant before those years is read by the same rule, which was not the one in force.
pub fn fx_local_minute(micros: i64, centre: FxCentre) -> u32 {
    const HOUR: i64 = 60 * FX_MINUTE_MICROS;
    let (year, _, _) = crate::Date(micros.div_euclid(DAY_MICROS) as i32).ymd();
    let first = |month: u32| {
        crate::Date::from_ymd(year, month, 1)
            .expect("a month's first")
            .0
    };
    // The Sunday on or after `day`, and the last one of the month before `next_first`.
    let sunday_from = |day: i32| day + i32::from(7 - weekday(day));
    let last_sunday = |next_first: i32| next_first - i32::from(weekday(next_first - 1) % 7) - 1;
    let at = |day: i32, hours: i64| i64::from(day) * DAY_MICROS + hours * HOUR;
    let ahead = match centre {
        FxCentre::London => {
            let (from, to) = (at(last_sunday(first(4)), 1), at(last_sunday(first(11)), 1));
            if (from..to).contains(&micros) { 1 } else { 0 }
        }
        FxCentre::NewYork => {
            // 02:00 standard time is 07:00 UTC; 02:00 daylight time is 06:00 UTC.
            let from = at(sunday_from(first(3)) + 7, 7);
            let to = at(sunday_from(first(11)), 6);
            if (from..to).contains(&micros) { -4 } else { -5 }
        }
    };
    ((micros + ahead * HOUR).rem_euclid(DAY_MICROS) / FX_MINUTE_MICROS) as u32
}

/// The facts of the instant `micros` (UTC microseconds since 1970-01-01) in Japan's time.
pub fn fx_clock(micros: i64) -> FxClock {
    const JST: i64 = 9 * 3_600_000_000;
    let local = micros + JST;
    let day = local.div_euclid(DAY_MICROS) as i32;
    let weekday_of = weekday(day);
    let number = |d: i32| crate::Date(d).ymd().2;
    let month = |d: i32| crate::Date(d).month();
    let fives = |d: i32| number(d) % 5 == 0;
    // A 5/10 day on a weekend is moved to the Friday before it.
    let gotobi =
        weekday_of <= 5 && (fives(day) || (weekday_of == 5 && (fives(day + 1) || fives(day + 2))));
    // The last weekday: a weekday with no weekday after it in the month.
    let weekday_after_in_month =
        (1..=3).any(|k| month(day + k) == month(day) && weekday(day + k) <= 5);
    FxClock {
        day,
        weekday: weekday_of,
        minute_of_day: (local.rem_euclid(DAY_MICROS) / FX_MINUTE_MICROS) as u32,
        gotobi,
        month_end: weekday_of <= 5 && !weekday_after_in_month,
    }
}

/// What a row of `fx_bar_m1` takes in its file: the time and the eight prices.
const M1_ROW_BYTES: usize = 72;

/// A read over more bytes of the files than this maps each file again for the time it
/// copies its rows (or makes the bars kept of it). A shorter read (a judgement every minute
/// over the same months) reads the view's mapping, whose pages are there already.
const APART_BYTES: usize = 32 << 20;

#[cfg(test)]
thread_local! {
    /// [`APART_BYTES`] of this thread's reads, for a test that reads few rows both ways.
    pub(crate) static APART_BYTES_HERE: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn apart_bytes() -> usize {
    #[cfg(test)]
    if let Some(bytes) = APART_BYTES_HERE.get() {
        return bytes;
    }
    APART_BYTES
}

/// Forgets the bars kept by segment, for a test that has them made again.
#[cfg(test)]
pub(crate) fn forget_kept() {
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The bars of one frame of a pair, in time order: each is made of the 1-minute bars whose
/// minute begins inside it. A bar with no minute inside it is not there.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FxBars {
    /// The first instant of each bar (UTC, microseconds since 1970-01-01).
    pub open_times: Vec<i64>,
    /// Open, high, low and close of the BID side: the first minute's open, the highest high,
    /// the lowest low, the last minute's close.
    pub bid: [Vec<f64>; 4],
    /// The same of the ASK side.
    pub ask: [Vec<f64>; 4],
    /// How many 1-minute bars each bar is made of.
    pub minutes: Vec<u32>,
}

/// The bars of [`FxBars`] read where they are: the columns of bars held elsewhere (an
/// [`FxBars`], or a part of one from a bar on), not copied.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FxBarsRef<'a> {
    pub open_times: &'a [i64],
    pub bid: [&'a [f64]; 4],
    pub ask: [&'a [f64]; 4],
    pub minutes: &'a [u32],
}

impl View {
    /// The bars of `pair` in `frame`, counted from `day_start`, where the files of the
    /// bars made ahead hold them ([`crate::fx_frames`]), not copied: the bars of each file
    /// of `fx_bar_m1` that holds some, in the order of the files, which together are the
    /// bars [`View::fx_bars`] gives of all the view holds. `None` when they cannot be read
    /// so: a frame or a `day_start` that has no files, no derived root, or a file that is
    /// not there yet (they are made after a publish) or does not read. The files stay
    /// mapped while the view is.
    pub fn fx_bars_made_ahead(
        &self,
        pair: &str,
        frame: FxFrame,
        day_start: i64,
    ) -> Option<Vec<FxBarsRef<'_>>> {
        let code = self.fx_code_of(pair)?;
        let which = crate::fx_frames::FRAMES
            .iter()
            .position(|made| *made == frame)?;
        if !crate::fx_frames::made_ahead(frame, day_start) {
            return None;
        }
        let derived = self.derived_root()?;
        let lineage = Some(self.manifest.lineage.as_deref()?);
        let metas = self.metas::<FxBarM1>();
        let held = self
            .fx_frames
            .get_or_init(|| metas.iter().map(|_| Default::default()).collect());
        let mut runs = Vec::with_capacity(metas.len());
        for (meta, held) in metas.iter().zip(held.iter()) {
            let mapped = held[which]
                .get_or_init(|| {
                    crate::fx_frames::Mapped::of(
                        crate::fx_frames::Of {
                            derived,
                            lineage,
                            file: &meta.file,
                            rows: meta.rows,
                        },
                        frame,
                    )
                })
                .as_ref()?;
            let bars = mapped.bars(code);
            if !bars.open_times.is_empty() {
                runs.push(bars);
            }
        }
        Some(runs)
    }
}

impl<'a> FxBarsRef<'a> {
    /// The middle price of bar `t`: its open (0), high (1), low (2) or close (3).
    ///
    /// The open and the close are the middle of the BID and the ASK at one moment. The high
    /// and the low are not: the BID's low and the ASK's high may come at another moment than
    /// the other side's. When the spread widens (New York's close) the BID falls and the ASK
    /// rises while the middle stays, and the plain middle of the two highs (lows) is a wick of
    /// half the widening that the middle never had: a peak or a valley nobody could see. So
    /// the high is at most the BID's high plus half the narrower of the open's and the close's
    /// spread, the low at least the ASK's low less it, and neither inside the open and the
    /// close. Everything that reads a middle high or low reads this one (the expressions'
    /// `high` and `low`, the shapes, the searches' measures, the screen's middle bars), so a
    /// swing point is the same point wherever it is read (known-limits K21).
    pub fn middle(&self, value: usize, t: usize) -> f64 {
        let (bid, ask) = (|v: usize| self.bid[v][t], |v: usize| self.ask[v][t]);
        if value == 0 || value == 3 {
            return crate::decimal::middle(bid(value), ask(value));
        }
        if let Some(exact) = crate::decimal::clamped_middle(
            value == 1,
            (bid(0), ask(0)),
            (bid(3), ask(3)),
            (bid(value), ask(value)),
        ) {
            return exact;
        }
        let (open, close) = (
            crate::decimal::middle(bid(0), ask(0)),
            crate::decimal::middle(bid(3), ask(3)),
        );
        let half = (ask(0) - bid(0)).min(ask(3) - bid(3)).max(0.0) / 2.0;
        if value == 1 {
            crate::decimal::middle(bid(1), ask(1))
                .min(bid(1) + half)
                .max(open)
                .max(close)
        } else {
            crate::decimal::middle(bid(2), ask(2))
                .max(ask(2) - half)
                .min(open)
                .min(close)
        }
    }

    pub fn len(&self) -> usize {
        self.open_times.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open_times.is_empty()
    }

    /// The bars from bar `from` on: bar `from` is bar 0 of them.
    pub fn from(self, from: usize) -> FxBarsRef<'a> {
        self.slice(from..self.len())
    }

    /// The bars `bars`: bar `bars.start` is bar 0 of them.
    pub fn slice(self, bars: std::ops::Range<usize>) -> FxBarsRef<'a> {
        FxBarsRef {
            open_times: &self.open_times[bars.clone()],
            bid: self.bid.map(|values| &values[bars.clone()]),
            ask: self.ask.map(|values| &values[bars.clone()]),
            minutes: &self.minutes[bars.clone()],
        }
    }
}

impl FxBars {
    /// The bars, read where they are.
    pub fn as_ref(&self) -> FxBarsRef<'_> {
        FxBarsRef {
            open_times: &self.open_times,
            bid: std::array::from_fn(|value| self.bid[value].as_slice()),
            ask: std::array::from_fn(|value| self.ask[value].as_slice()),
            minutes: &self.minutes,
        }
    }

    /// [`FxBarsRef::middle`] of these bars.
    pub fn middle(&self, value: usize, t: usize) -> f64 {
        self.as_ref().middle(value, t)
    }

    pub fn len(&self) -> usize {
        self.open_times.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open_times.is_empty()
    }

    /// Room for `more` bars, and no more: 1-minute bars are as many as the rows read, and a
    /// vector grown a push at a time ends up to twice as long as what it holds.
    fn reserve(&mut self, more: usize) {
        self.open_times.reserve_exact(more);
        for value in 0..4 {
            self.bid[value].reserve_exact(more);
            self.ask[value].reserve_exact(more);
        }
        self.minutes.reserve_exact(more);
    }

    fn push(&mut self, bar: i64, columns: &FxBarColumns<'_>, row: usize) {
        self.open_times.push(bar);
        for value in 0..4 {
            self.bid[value].push(columns.bid[value][row]);
            self.ask[value].push(columns.ask[value][row]);
        }
        self.minutes.push(1);
    }

    fn extend_last(&mut self, columns: &FxBarColumns<'_>, row: usize) {
        let last = self.open_times.len() - 1;
        for (side, source) in [(&mut self.bid, &columns.bid), (&mut self.ask, &columns.ask)] {
            side[1][last] = side[1][last].max(source[1][row]);
            side[2][last] = side[2][last].min(source[2][row]);
            side[3][last] = source[3][row];
        }
        self.minutes[last] += 1;
    }

    /// The minutes of `chunk`, after every minute already in.
    pub(crate) fn add_rows(&mut self, chunk: &Chunk<'_>, frame: FxFrame, day_start: i64) {
        let columns = FxBarColumns::new(chunk);
        for (row, &open_time) in columns.open_times.iter().enumerate() {
            let bar = frame.bar_of(open_time, day_start);
            if self.open_times.last() == Some(&bar) {
                self.extend_last(&columns, row);
            } else {
                self.push(bar, &columns, row);
            }
        }
    }

    /// The bars of `next`, made of minutes after every minute already in: its first bar goes
    /// on the last one here when they are the same bar, as its minutes added one by one would.
    fn append(&mut self, next: &FxBars) {
        let Some(&first) = next.open_times.first() else {
            return;
        };
        let mut from = 0;
        if self.open_times.last() == Some(&first) {
            let last = self.open_times.len() - 1;
            for (side, source) in [(&mut self.bid, &next.bid), (&mut self.ask, &next.ask)] {
                side[1][last] = side[1][last].max(source[1][0]);
                side[2][last] = side[2][last].min(source[2][0]);
                side[3][last] = source[3][0];
            }
            self.minutes[last] += next.minutes[0];
            from = 1;
        }
        self.open_times.extend_from_slice(&next.open_times[from..]);
        for value in 0..4 {
            self.bid[value].extend_from_slice(&next.bid[value][from..]);
            self.ask[value].extend_from_slice(&next.ask[value][from..]);
        }
        self.minutes.extend_from_slice(&next.minutes[from..]);
    }

    /// One more minute, after every minute already in: a new bar, or the last bar goes on.
    fn add_minute(&mut self, bar: i64, minute: &FxBar) {
        if self.open_times.last() == Some(&bar) {
            let last = self.open_times.len() - 1;
            for (side, source) in [(&mut self.bid, &minute.bid), (&mut self.ask, &minute.ask)] {
                side[1][last] = side[1][last].max(source[1]);
                side[2][last] = side[2][last].min(source[2]);
                side[3][last] = source[3];
            }
            self.minutes[last] += 1;
        } else {
            self.open_times.push(bar);
            for value in 0..4 {
                self.bid[value].push(minute.bid[value]);
                self.ask[value].push(minute.ask[value]);
            }
            self.minutes.push(1);
        }
    }
}

/// The pair and the frame whose bars are kept by segment ([`KEPT`]): of one Data Plane (its
/// files and its lineage, so that one fetched again from nothing is another).
#[derive(Clone, PartialEq, Eq, Hash)]
struct Whose {
    files: PathBuf,
    lineage: Option<String>,
    pair: u32,
    frame: FxFrame,
    day_start: i64,
}

/// The most the kept bars may take (docs/spec/data.md §4.13): the hourly bars of every pair
/// over three years are about 20 MB, the 5-minute bars of one pair about 17 MB.
const KEPT_BYTES: usize = 128 << 20;

/// What one kept bar takes: its time, eight prices and its count of minutes.
const KEPT_BAR_BYTES: usize = 8 + 8 * 8 + 4;

/// The bars made of every minute one segment file holds of a pair, by the file's name. A
/// segment file is never written again, and what a bar is made of is decided by the frame and
/// where the day begins alone, so these are what reading the file again would give. Read
/// again and again by the signals (every pair, every minute, over every month held), where
/// making them was the largest part of a judgement (measured 2026-11-30). Not kept for 1-minute
/// bars, which are the rows themselves and as many. [`KEPT_BYTES`] at most: beyond it the
/// ones not read for the longest go.
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

#[derive(Default)]
struct Kept {
    /// With each file's bars, the turn they were last read at.
    bars: HashMap<(Whose, String), (Arc<FxBars>, u64)>,
    bytes: usize,
    turn: u64,
}

impl Kept {
    fn drop_where(&mut self, gone: impl Fn(&Whose, &str) -> bool) {
        let mut freed = 0;
        self.bars.retain(|(whose, file), (bars, _)| {
            let goes = gone(whose, file);
            if goes {
                freed += bars.len() * KEPT_BAR_BYTES;
            }
            !goes
        });
        self.bytes -= freed;
    }
}

/// The bytes the bars kept by segment take now ([`KEPT_BYTES`] at most), for the logs.
pub fn fx_bars_kept_bytes() -> usize {
    KEPT.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, |kept| kept.bytes)
}

impl Kept {
    /// Keeps `bars` within `most` bytes in all: the ones not read for the longest go first,
    /// and bars larger than `most` alone are not kept.
    fn keep(&mut self, key: (Whose, String), bars: Arc<FxBars>, most: usize) {
        let bytes = bars.len() * KEPT_BAR_BYTES;
        if bytes > most {
            return;
        }
        while self.bytes + bytes > most {
            let Some(oldest) = self
                .bars
                .iter()
                .min_by_key(|(_, (_, read))| *read)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.drop_where(|whose, file| *whose == oldest.0 && file == oldest.1);
        }
        self.turn += 1;
        if let Some((before, _)) = self.bars.insert(key, (bars, self.turn)) {
            self.bytes -= before.len() * KEPT_BAR_BYTES;
        }
        self.bytes += bytes;
    }
}

impl Whose {
    /// The bars of every minute `file` holds of the pair: those kept, or made now by
    /// `add` (which adds the file's rows to the bars it is given) and kept.
    fn bars_of(&self, file: &str, add: impl FnOnce(&mut FxBars)) -> Arc<FxBars> {
        let key = (self.clone(), file.to_owned());
        let kept = || KEPT.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut kept = kept();
            let kept = kept.get_or_insert_with(Kept::default);
            kept.turn += 1;
            let turn = kept.turn;
            if let Some((bars, read)) = kept.bars.get_mut(&key) {
                *read = turn;
                return bars.clone();
            }
        }
        let mut bars = FxBars::default();
        add(&mut bars);
        let bars = Arc::new(bars);
        kept()
            .get_or_insert_with(Kept::default)
            .keep(key, bars.clone(), KEPT_BYTES);
        bars
    }

    /// Drops the bars of the files this view does not have (a month written again), and
    /// those of another Data Plane (another place, or this one fetched again from nothing).
    fn keep_only(&self, metas: &[SegmentMeta]) {
        if let Some(kept) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            kept.drop_where(|whose, file| {
                whose.files != self.files
                    || whose.lineage != self.lineage
                    || !metas.iter().any(|meta| meta.file == file)
            });
        }
    }
}

/// The one-minute bars joined after the view's ([`View::fx_bars_with_tail`]), and the instant
/// (UTC microseconds) from which no minute is read, of the view or of these.
#[derive(Clone, Copy)]
pub struct FxTail<'a> {
    pub minutes: &'a [FxBar],
    pub until: i64,
}

impl View {
    /// The bars of `frame` of the currency pair `pair` that begin in `from..to` (UTC
    /// microseconds), made of the `fx_bar_m1` rows inside them ([`FxBars`]); a day begins
    /// `day_start` after 00:00 UTC (microseconds; taken modulo a day and down to a whole
    /// minute). Only the bars that begin in `from..to` are given, each made of every minute
    /// of it the view holds (a bar is never cut by the period). Empty for a pair that is not
    /// known.
    pub fn fx_bars(
        &self,
        pair: &str,
        frame: FxFrame,
        from: i64,
        to: i64,
        day_start: i64,
    ) -> FxBars {
        self.fx_bars_with_tail(pair, frame, from, to, day_start, &[])
    }

    /// [`View::fx_bars`], with the minutes of `tail` (in time order) that come after the last
    /// minute the view holds of the pair counted as if the view held them: the bars made from
    /// the live rates, for the time the source's own bars are not in yet. A minute of `tail`
    /// the view holds, or one before a minute it holds, is not used (the view's rows win).
    pub fn fx_bars_with_tail(
        &self,
        pair: &str,
        frame: FxFrame,
        from: i64,
        to: i64,
        day_start: i64,
        tail: &[FxBar],
    ) -> FxBars {
        let live = FxTail {
            minutes: tail,
            until: i64::MAX,
        };
        self.fx_bars_with_tail_until(pair, frame, from, to, day_start, live)
    }

    /// [`View::fx_bars_with_tail`] made only of the minutes that begin before `live.until`,
    /// those of the view and those of the tail: the bars as they were when no later minute
    /// was there (the bar `until` falls in is made of its minutes before it).
    pub fn fx_bars_with_tail_until(
        &self,
        pair: &str,
        frame: FxFrame,
        from: i64,
        to: i64,
        day_start: i64,
        live: FxTail<'_>,
    ) -> FxBars {
        let FxTail {
            minutes: tail,
            until,
        } = live;
        let day_start = day_start
            .rem_euclid(DAY_MICROS)
            .div_euclid(FX_MINUTE_MICROS)
            * FX_MINUTE_MICROS;
        let mut bars = FxBars::default();
        // Far enough for any time the relation can hold, and inside what the edges below add to.
        const FAR: i64 = 1 << 60;
        let (from, to) = (from.clamp(-FAR, FAR), to.clamp(-FAR, FAR));
        if from >= to {
            return bars;
        }
        // The first bar beginning at or after `from`, and the end of the last bar beginning
        // before `to`: the minutes read are exactly those of the bars given.
        let width = frame.micros();
        let first = match frame.bar_of(from, day_start) {
            bar if bar == from => bar,
            bar => bar + width,
        };
        let end = frame.bar_of(to - 1, day_start) + width;
        let end = end.min(until);
        if let Some(code) = self.fx_code_of(pair).filter(|_| first < end) {
            let whose = Whose {
                files: self.files_dir().to_path_buf(),
                lineage: self.manifest.lineage.clone(),
                pair: code,
                frame,
                day_start,
            };
            let segments = self
                .metas::<FxBarM1>()
                .iter()
                .zip(self.segments::<FxBarM1>());
            let rows: usize = self
                .segments::<FxBarM1>()
                .iter()
                .map(|segment| fx_bar_rows(segment, code, first, end).len())
                .sum();
            if frame == FxFrame::M1 {
                bars.reserve(rows + tail.len());
            } else {
                // About as many bars as the rows make when every bar is whole, and a quarter
                // more for the bars cut by a gap: the columns are not moved again and again
                // while they grow (a judgement reads every bar of years each time; measured
                // 2026-12-19, 225,528 5-minute bars: 12.6 ms without, 1.5 ms with). Room
                // that is not written to is not memory in use; more bars than this grow
                // the columns as before.
                let each = (width / FX_MINUTE_MICROS).max(1) as usize;
                bars.reserve(rows / each + rows / each / 4 + tail.len() + 16);
            }
            // A long read copies each file's rows from a mapping of its own, dropped when
            // they are copied: the pages read through the view's mapping would stay in the
            // process beside the copy, for as long as the view.
            let apart = rows.saturating_mul(M1_ROW_BYTES) > apart_bytes();
            for (meta, segment) in segments {
                let chunk = fx_bar_rows(segment, code, first, end);
                if chunk.is_empty() {
                    continue;
                }
                // (A sealed file's columns are decrypted into memory of their own.)
                let plain = matches!(segment, crate::store::Segment::Plain(_));
                let add = |bars: &mut FxBars| match (apart && plain)
                    .then(|| self.mapped_again::<FxBarM1>(meta))
                    .flatten()
                {
                    Some(own) => {
                        bars.add_rows(&fx_bar_rows(&own, code, first, end), frame, day_start)
                    }
                    None => bars.add_rows(&chunk, frame, day_start),
                };
                // Every minute the segment holds of the pair is read: its bars are the same
                // whenever they are read, so they are made once and kept.
                let whole = fx_bar_rows(segment, code, i64::MIN, i64::MAX).len() == chunk.len();
                if whole && frame != FxFrame::M1 {
                    // Those of a frame made ahead are read from its file; when it is not
                    // there they are made of the rows as before, and nothing is written
                    // here: the files are made after a publish ([`crate::fx_frames`]).
                    let ahead = self
                        .derived_root()
                        .filter(|_| crate::fx_frames::made_ahead(frame, day_start))
                        // (Without a lineage a file could be another Data Plane's.)
                        .filter(|_| self.manifest.lineage.is_some())
                        .map(|derived| crate::fx_frames::Of {
                            derived,
                            lineage: self.manifest.lineage.as_deref(),
                            file: &meta.file,
                            rows: meta.rows,
                        });
                    let kept = whose.bars_of(&meta.file, |bars: &mut FxBars| {
                        let Some(of) = ahead else {
                            return add(bars);
                        };
                        match crate::fx_frames::read(of, frame, code) {
                            Some(read) => *bars = read,
                            None => add(bars),
                        }
                    });
                    bars.append(&kept);
                } else {
                    add(&mut bars);
                }
            }
            whose.keep_only(self.metas::<FxBarM1>());
        }
        if let Some(earliest) = tail.first()
            && self.fx_code_of(pair).is_some()
        {
            // The last minute the view holds at or after the tail's first.
            let mut held = i64::MIN;
            for chunk in self.fx_bars_m1(pair, earliest.open_time, FAR) {
                if let Some(&last) = FxBarColumns::new(&chunk).open_times.last() {
                    held = held.max(last);
                }
            }
            for minute in tail {
                let t = minute.open_time;
                if t > held && (first..end).contains(&t) {
                    held = t;
                    bars.add_minute(frame.bar_of(t, day_start), minute);
                }
            }
        }
        bars
    }

    /// The bars of `frame` of the crypto asset `symbol` that begin in `from..to`, made of its
    /// 1-minute bars (`crypto_bar_m1`, docs/spec/data.md §4.22) as [`View::fx_bars`] makes a
    /// pair's. The source states the prices of the trades and no BID or ASK, so each minute's
    /// BID and ASK are set around its trade prices, `spread_ratio` of the price apart (half
    /// below, half above): an assumption of the caller, not a quote that was. A minute nothing
    /// traded in is read as stored (its four prices are one price). Nothing is kept between
    /// calls.
    pub fn crypto_bars_as_quotes(
        &self,
        symbol: &str,
        frame: FxFrame,
        (from, to): (i64, i64),
        day_start: i64,
        spread_ratio: f64,
    ) -> FxBars {
        self.crypto_bars(symbol, frame, (from, to), day_start, spread_ratio)
            .0
    }

    /// [`View::crypto_bars_as_quotes`], and the amount traded in each bar (the sum of its
    /// minutes' volumes), in the bars' order.
    pub fn crypto_bars(
        &self,
        symbol: &str,
        frame: FxFrame,
        (from, to): (i64, i64),
        day_start: i64,
        spread_ratio: f64,
    ) -> (FxBars, Vec<f64>) {
        let day_start = day_start
            .rem_euclid(DAY_MICROS)
            .div_euclid(FX_MINUTE_MICROS)
            * FX_MINUTE_MICROS;
        let mut bars = FxBars::default();
        let mut volumes: Vec<f64> = Vec::new();
        const FAR: i64 = 1 << 60;
        let (from, to) = (from.clamp(-FAR, FAR), to.clamp(-FAR, FAR));
        if from >= to || !(spread_ratio.is_finite() && (0.0..1.0).contains(&spread_ratio)) {
            return (bars, volumes);
        }
        // As in `fx_bars_with_tail_until`: the minutes read are exactly those of the bars given.
        let width = frame.micros();
        let first = match frame.bar_of(from, day_start) {
            bar if bar == from => bar,
            bar => bar + width,
        };
        let end = frame.bar_of(to - 1, day_start) + width;
        let (below, above) = (1.0 - spread_ratio / 2.0, 1.0 + spread_ratio / 2.0);
        for chunk in self.crypto_bars_m1(symbol, first, end) {
            let columns = CryptoBarColumns::new(&chunk);
            for (row, &open_time) in columns.open_times.iter().enumerate() {
                let minute = FxBar {
                    open_time,
                    bid: std::array::from_fn(|value| columns.prices[value][row] * below),
                    ask: std::array::from_fn(|value| columns.prices[value][row] * above),
                };
                bars.add_minute(frame.bar_of(open_time, day_start), &minute);
                if volumes.len() == bars.len() {
                    *volumes.last_mut().expect("a bar") += columns.volume[row];
                } else {
                    volumes.push(columns.volume[row]);
                }
            }
        }
        (bars, volumes)
    }

    /// What is held of the crypto asset `symbol`: the first and the last minute's first
    /// instant and how many minutes there are; none without a minute. Reads no price.
    pub fn crypto_held(&self, symbol: &str) -> Option<(i64, i64, usize)> {
        let mut held: Option<(i64, i64, usize)> = None;
        for chunk in self.crypto_bars_m1(symbol, i64::MIN, i64::MAX) {
            let times = CryptoBarColumns::new(&chunk).open_times;
            let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
                continue;
            };
            held = Some(match held {
                None => (first, last, times.len()),
                Some((a, b, n)) => (a.min(first), b.max(last), n + times.len()),
            });
        }
        held
    }

    /// The mid price of `pair` at each instant of `cuts` (UTC microseconds, ascending): the
    /// mid of the opening BID and ASK of the 1-minute bar that begins at the instant; without
    /// that bar, the mid of the closing BID and ASK of the last bar that begins in the
    /// `within` before it; `None` without either (the market was closed, or the minutes are
    /// not held). Nothing after the instant is read.
    pub fn fx_levels(&self, pair: &str, cuts: &[i64], within: i64) -> Vec<Option<f64>> {
        let mut levels: Vec<Option<(i64, f64)>> = vec![None; cuts.len()];
        let (Some(&first), Some(&last)) = (cuts.first(), cuts.last()) else {
            return Vec::new();
        };
        for chunk in self.fx_bars_m1(
            pair,
            first.saturating_sub(within),
            last.saturating_add(FX_MINUTE_MICROS),
        ) {
            let columns = FxBarColumns::new(&chunk);
            let times = columns.open_times;
            let (Some(&earliest), Some(&latest)) = (times.first(), times.last()) else {
                continue;
            };
            // The instants a row of this chunk can answer.
            let begin = cuts.partition_point(|cut| *cut < earliest);
            let end = cuts.partition_point(|cut| cut.saturating_sub(within) <= latest);
            for (level, &cut) in levels[begin..end.max(begin)]
                .iter_mut()
                .zip(&cuts[begin..end.max(begin)])
            {
                let after = times.partition_point(|time| *time <= cut);
                let Some(row) = after.checked_sub(1) else {
                    continue;
                };
                let time = times[row];
                if time < cut.saturating_sub(within) || level.is_some_and(|(held, _)| held >= time)
                {
                    continue;
                }
                let value = if time == cut { 0 } else { 3 };
                *level = Some((
                    time,
                    crate::decimal::middle(columns.bid[value][row], columns.ask[value][row]),
                ));
            }
        }
        levels
            .into_iter()
            .map(|level| level.map(|(_, mid)| mid))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kept bars stay within the bytes given: the ones not read for the longest go, bars
    /// too large alone are not kept, and those of another Data Plane are dropped whole.
    #[test]
    fn the_kept_bars_stay_within_their_bytes_and_the_oldest_go_first() {
        let whose = |lineage: &str| Whose {
            files: PathBuf::from("files"),
            lineage: Some(lineage.to_owned()),
            pair: 0,
            frame: FxFrame::H1,
            day_start: 0,
        };
        let of = |n: usize| {
            Arc::new(FxBars {
                open_times: vec![0; n],
                ..Default::default()
            })
        };
        let most = 10 * KEPT_BAR_BYTES;
        let mut kept = Kept::default();
        for file in ["a", "b"] {
            kept.keep((whose("x"), file.to_owned()), of(4), most);
        }
        assert_eq!(kept.bytes, 8 * KEPT_BAR_BYTES);
        // `a` is read again, so `b` is the one that goes for `c`.
        kept.turn += 1;
        kept.bars.get_mut(&(whose("x"), "a".to_owned())).unwrap().1 = kept.turn;
        kept.keep((whose("x"), "c".to_owned()), of(4), most);
        let mut files: Vec<&str> = kept.bars.keys().map(|(_, file)| file.as_str()).collect();
        files.sort_unstable();
        assert_eq!(files, ["a", "c"]);
        kept.keep((whose("x"), "huge".to_owned()), of(11), most);
        assert_eq!((kept.bars.len(), kept.bytes), (2, 8 * KEPT_BAR_BYTES));
        // The Data Plane fetched again from nothing: what was kept of the old one goes.
        kept.keep((whose("y"), "a".to_owned()), of(2), most);
        kept.drop_where(|of, _| of.lineage != whose("y").lineage);
        assert_eq!((kept.bars.len(), kept.bytes), (1, 2 * KEPT_BAR_BYTES));
    }

    const HOUR: i64 = 60 * FX_MINUTE_MICROS;

    #[test]
    fn a_centres_clock_moves_with_its_daylight_saving_time() {
        let at = |date: &str, hour: i64, minute: i64| {
            i64::from(crate::Date::parse(date).unwrap().0) * DAY_MICROS
                + hour * HOUR
                + minute * FX_MINUTE_MICROS
        };
        let read = |date: &str, hour: i64, minute: i64, centre: FxCentre| {
            let local = fx_local_minute(at(date, hour, minute), centre);
            (local / 60, local % 60)
        };
        let (london, new_york) = (FxCentre::London, FxCentre::NewYork);
        // London: an hour ahead from 01:00 UTC of March's last Sunday to October's.
        assert_eq!(read("2024-03-31", 0, 59, london), (0, 59));
        assert_eq!(read("2024-03-31", 1, 0, london), (2, 0));
        assert_eq!(read("2024-10-27", 0, 59, london), (1, 59));
        assert_eq!(read("2024-10-27", 1, 0, london), (1, 0));
        assert_eq!(read("2026-03-28", 12, 0, london), (12, 0));
        assert_eq!(read("2026-03-29", 12, 0, london), (13, 0));
        assert_eq!(read("2026-10-24", 12, 0, london), (13, 0));
        assert_eq!(read("2026-10-25", 12, 0, london), (12, 0));
        assert_eq!(read("2025-01-01", 0, 0, london), (0, 0));
        assert_eq!(read("2025-12-31", 23, 59, london), (23, 59));
        // New York: 02:00 on March's second Sunday becomes 03:00, and 02:00 on November's
        // first Sunday becomes 01:00.
        assert_eq!(read("2024-03-10", 6, 59, new_york), (1, 59));
        assert_eq!(read("2024-03-10", 7, 0, new_york), (3, 0));
        assert_eq!(read("2024-11-03", 5, 59, new_york), (1, 59));
        assert_eq!(read("2024-11-03", 6, 0, new_york), (1, 0));
        assert_eq!(read("2026-03-07", 17, 0, new_york), (12, 0));
        assert_eq!(read("2026-03-08", 17, 0, new_york), (13, 0));
        assert_eq!(read("2026-10-31", 17, 0, new_york), (13, 0));
        assert_eq!(read("2026-11-01", 17, 0, new_york), (12, 0));
        // The year is UTC's: the first hours of a year in UTC are the year before in New York.
        assert_eq!(read("2025-01-01", 2, 30, new_york), (21, 30));
        // Between the two changes of spring London is four hours ahead of New York, not five.
        assert_eq!(read("2026-03-16", 12, 0, london), (12, 0));
        assert_eq!(read("2026-03-16", 12, 0, new_york), (8, 0));
    }

    #[test]
    fn a_bar_begins_on_the_frames_edge_counted_from_the_days_beginning() {
        // A day beginning at 21:00 UTC (06:00 in Japan).
        let day_start = 21 * HOUR;
        let t = 3 * DAY_MICROS + 22 * HOUR + 7 * FX_MINUTE_MICROS;
        assert_eq!(FxFrame::M1.bar_of(t, day_start), t);
        assert_eq!(FxFrame::M5.bar_of(t, day_start), t - 2 * FX_MINUTE_MICROS);
        assert_eq!(FxFrame::H1.bar_of(t, day_start), 3 * DAY_MICROS + 22 * HOUR);
        assert_eq!(FxFrame::H4.bar_of(t, day_start), 3 * DAY_MICROS + 21 * HOUR);
        assert_eq!(FxFrame::D1.bar_of(t, day_start), 3 * DAY_MICROS + 21 * HOUR);
        // The minute before the day's beginning belongs to the day before.
        let before = 3 * DAY_MICROS + 21 * HOUR - FX_MINUTE_MICROS;
        assert_eq!(
            FxFrame::D1.bar_of(before, day_start),
            2 * DAY_MICROS + 21 * HOUR
        );
        assert_eq!(
            FxFrame::H4.bar_of(before, day_start),
            3 * DAY_MICROS + 17 * HOUR
        );
        // Before 1970 too.
        assert_eq!(FxFrame::D1.bar_of(-1, 0), -DAY_MICROS);
        for frame in FxFrame::ALL {
            assert_eq!(FxFrame::from_name(frame.name()), Some(frame));
        }
        assert_eq!(FxFrame::from_name("m2"), None);
    }

    /// Crypto minutes are read as bars of a frame with a BID and an ASK set around the trade
    /// prices, the given share of the price apart (synthetic values).
    #[test]
    fn crypto_minutes_are_read_as_quote_bars_of_a_frame() {
        use crate::{CryptoBar, DataPlane};
        const MINUTE: i64 = FX_MINUTE_MICROS;
        // 2026-11-23 00:00 UTC.
        let start = 1_795_392_000_000_000;
        let bar = |minute: i64, prices: [f64; 4]| CryptoBar {
            open_time: start + minute * MINUTE,
            prices,
            volume: 1.0,
        };
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_crypto_bars(
                "BTC_JPY",
                &[
                    bar(0, [100.0, 110.0, 90.0, 105.0]),
                    bar(1, [105.0, 120.0, 100.0, 115.0]),
                    // Minute 2 has no bar; minute 5 begins the next 5-minute bar.
                    bar(5, [200.0, 200.0, 200.0, 200.0]),
                ],
            )
            .unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        let all = (start, start + 60 * MINUTE);

        let exact = view.crypto_bars_as_quotes("BTC_JPY", FxFrame::M5, all, 0, 0.0);
        assert_eq!(exact.open_times, [start, start + 5 * MINUTE]);
        assert_eq!(exact.minutes, [2, 1]);
        for side in [&exact.bid, &exact.ask] {
            assert_eq!(side[0], [100.0, 200.0]);
            assert_eq!(side[1], [120.0, 200.0]);
            assert_eq!(side[2], [90.0, 200.0]);
            assert_eq!(side[3], [115.0, 200.0]);
        }

        // 2% apart: 1% below and 1% above each price.
        let apart = view.crypto_bars_as_quotes("BTC_JPY", FxFrame::M1, all, 0, 0.02);
        assert_eq!(apart.len(), 3);
        assert_eq!((apart.bid[0][0], apart.ask[0][0]), (99.0, 101.0));
        assert_eq!((apart.bid[3][2], apart.ask[3][2]), (198.0, 202.0));

        // Only the bars that begin in the span; an unknown symbol and a ratio that is not
        // one hold nothing.
        let later = (start + 5 * MINUTE, start + 60 * MINUTE);
        let part = view.crypto_bars_as_quotes("BTC_JPY", FxFrame::M5, later, 0, 0.0);
        assert_eq!(part.open_times, [start + 5 * MINUTE]);
        assert!(
            view.crypto_bars_as_quotes("DOGE_JPY", FxFrame::M5, all, 0, 0.0)
                .is_empty()
        );
        assert!(
            view.crypto_bars_as_quotes("BTC_JPY", FxFrame::M5, all, 0, f64::NAN)
                .is_empty()
        );
        assert!(
            view.crypto_bars_as_quotes("BTC_JPY", FxFrame::M5, all, 0, 1.0)
                .is_empty()
        );
    }
}
