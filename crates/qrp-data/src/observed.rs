//! The observation index of a view (docs/spec/data.md §4.9): per instrument, its first and
//! last `daily_market` row and the sessions between them that are not observations (no row,
//! a NULL volume or turnover, or no market capitalization), written at each publish so that
//! an evaluation finds how far back an instrument's `n` latest observations reach without
//! reading its rows.

use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::{Date32Type, UInt8Type, UInt32Type};
use arrow_array::{ArrayRef, Date32Array, RecordBatch, UInt8Array, UInt32Array};
use arrow_schema::{DataType, Field, Schema, SchemaRef};

use crate::error::Result;
use crate::relation::{CalendarColumns, Chunk};
use crate::store::Segment;

/// The kinds of an index row, in the order an instrument's rows are sorted.
const FIRST: u8 = 0;
const LAST: u8 = 1;
/// A session between the first and the last row without a row.
const MISSING: u8 = 2;
/// A row whose volume is NULL and turnover is not.
const NULL_VOLUME: u8 = 3;
/// A row whose turnover is NULL and volume is not.
const NULL_TURNOVER: u8 = 4;
/// A row whose volume and turnover are both NULL.
const NULL_BOTH: u8 = 5;
/// A row without a known market capitalization (no `daily_valuation` row that day, or a
/// NULL one), by the row's other kind: `NO_CAP + 0` with a volume and a turnover, then
/// `NO_CAP + 1..=3` as [`NULL_VOLUME`], [`NULL_TURNOVER`], [`NULL_BOTH`] (2026-10-25: so
/// that a plan reading the market capitalization uses the index too).
const NO_CAP: u8 = 6;
/// One row of an instrument whose rows with a known market capitalization are fewer than
/// those without: its [`WITH_CAP`] rows are listed in place of its [`NO_CAP`] rows (an
/// instrument without any has this row alone).
const CAPS_LISTED: u8 = 10;
/// A row with a known market capitalization, by the row's other kind as [`NO_CAP`].
const WITH_CAP: u8 = 11;

/// The values a day must have to be an observation besides its price row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reads {
    pub volume: bool,
    pub turnover: bool,
    pub market_cap: bool,
}

pub(crate) fn schema() -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("instrument", DataType::UInt32, false),
        Field::new("kind", DataType::UInt8, false),
        Field::new("session_date", DataType::Date32, false),
    ]))
}

/// Whether a calendar division is an observed market day (`HolDiv` 1 and 2), as the
/// evaluation's grid takes them.
pub(crate) fn is_session(division: u8) -> bool {
    division == 1 || division == 2
}

/// One segment of an instrument-keyed relation (sorted by instrument and date), read in
/// instrument order: the next instrument's rows start at `at`.
struct Rows<'b> {
    ids: &'b [u32],
    dates: &'b [i32],
    at: usize,
}

impl<'b> Rows<'b> {
    /// The segments of a relation by their first row's date (an instrument's rows come in
    /// date order when their dates do not overlap, as with one segment per month).
    fn of(batches: &'b [Segment]) -> Vec<Rows<'b>> {
        let mut segments: Vec<Rows<'b>> = batches
            .iter()
            .filter(|b| b.num_rows() > 0)
            .map(|b| Rows {
                ids: b.column(0).as_primitive::<UInt32Type>().values(),
                dates: b.column(1).as_primitive::<Date32Type>().values(),
                at: 0,
            })
            .collect();
        segments.sort_by_key(|r| r.dates[0]);
        segments
    }

    /// The rows of instrument `id` (no smaller instrument's rows remain before `at`): a
    /// run of a month's rows, stepped over.
    fn take(&mut self, id: u32) -> std::ops::Range<usize> {
        let start = self.at;
        while self.ids.get(self.at) == Some(&id) {
            self.at += 1;
        }
        start..self.at
    }
}

/// The index of the `daily_market` segments (with the `daily_valuation` segments' known
/// market capitalizations) over the calendar's sessions, sorted by instrument, kind and
/// date; `None` when there are no rows. Each segment is sorted by instrument and date, so
/// that one instrument after another is read from every segment in date order.
pub(crate) fn build(
    market: &[Segment],
    valuation: &[Segment],
    calendar: &[Segment],
    instruments: usize,
) -> Result<Option<RecordBatch>> {
    let mut sessions: Vec<i32> = Vec::new();
    for batch in calendar {
        let columns = CalendarColumns::new(&Chunk::new(batch, 0, batch.num_rows()));
        sessions.extend(
            columns
                .session_dates
                .iter()
                .zip(columns.division)
                .filter(|(_, division)| is_session(**division))
                .map(|(d, _)| *d),
        );
    }
    sessions.sort_unstable();
    let mut bars = Rows::of(market);
    // Per market segment, the validity of its volume and turnover (the values' pages are
    // not read).
    let validity: Vec<_> = {
        let mut by_date: Vec<&Segment> = market.iter().filter(|b| b.num_rows() > 0).collect();
        by_date.sort_by_key(|b| b.column(1).as_primitive::<Date32Type>().values()[0]);
        by_date
            .into_iter()
            .map(|b| (b.column(6).nulls().cloned(), b.column(7).nulls().cloned()))
            .collect()
    };
    let mut caps = Rows::of(valuation);
    let cap_validity: Vec<_> = {
        let mut by_date: Vec<&Segment> = valuation.iter().filter(|b| b.num_rows() > 0).collect();
        by_date.sort_by_key(|b| b.column(1).as_primitive::<Date32Type>().values()[0]);
        by_date
            .into_iter()
            .map(|b| b.column(2).nulls().cloned())
            .collect()
    };
    let null = |n: &Option<arrow_buffer::NullBuffer>, row: usize| {
        n.as_ref().is_some_and(|n| n.is_null(row))
    };
    let (mut ids, mut kinds, mut dates) = (Vec::new(), Vec::new(), Vec::new());
    // One instrument's rows (date, kind) and its dates with a known market capitalization.
    let (mut own, mut known): (Vec<(i32, u8)>, Vec<i32>) = (Vec::new(), Vec::new());
    let (mut no_cap, mut with_cap): ([Vec<i32>; 4], [Vec<i32>; 4]) = Default::default();
    for id in 0..instruments as u32 {
        own.clear();
        for (segment, (volume, turnover)) in bars.iter_mut().zip(&validity) {
            for row in segment.take(id) {
                let kind = match (null(volume, row), null(turnover, row)) {
                    (false, false) => 0,
                    (true, false) => NULL_VOLUME,
                    (false, true) => NULL_TURNOVER,
                    (true, true) => NULL_BOTH,
                };
                own.push((segment.dates[row], kind));
            }
        }
        known.clear();
        for (segment, cap) in caps.iter_mut().zip(&cap_validity) {
            let rows = segment.take(id);
            known.extend(
                rows.filter(|&row| !null(cap, row))
                    .map(|row| segment.dates[row]),
            );
        }
        // Segments whose dates overlap (several of one month, as before a relayout) give
        // an instrument's rows out of date order: sorted then.
        if !own.is_sorted_by_key(|(d, _)| *d) {
            own.sort_unstable();
        }
        if !known.is_sorted() {
            known.sort_unstable();
        }
        let (Some(&(first, _)), Some(&(last, _))) = (own.first(), own.last()) else {
            continue;
        };
        let mut push = |kind: u8, date: i32| {
            ids.push(id);
            kinds.push(kind);
            dates.push(date);
        };
        push(FIRST, first);
        push(LAST, last);
        let from = sessions.partition_point(|d| *d < first);
        let to = sessions.partition_point(|d| *d <= last);
        let mut k = 0;
        for &session in &sessions[from..to] {
            while k < own.len() && own[k].0 < session {
                k += 1;
            }
            if own.get(k).is_none_or(|(d, _)| *d != session) {
                push(MISSING, session);
            }
        }
        for kind in [NULL_VOLUME, NULL_TURNOVER, NULL_BOTH] {
            for &(date, _) in own.iter().filter(|(_, k)| *k == kind) {
                push(kind, date);
            }
        }
        // The rows without a market capitalization and those with one, by their other
        // kind (`known` is in date order); the fewer of the two are listed.
        let mut c = 0;
        for list in no_cap.iter_mut().chain(with_cap.iter_mut()) {
            list.clear();
        }
        for &(date, kind) in &own {
            while c < known.len() && known[c] < date {
                c += 1;
            }
            let k = usize::from(kind.saturating_sub(NULL_VOLUME - 1));
            if known.get(c) == Some(&date) {
                with_cap[k].push(date);
            } else {
                no_cap[k].push(date);
            }
        }
        let count = |lists: &[Vec<i32>; 4]| lists.iter().map(Vec::len).sum::<usize>();
        let (kind, lists) = if count(&no_cap) <= count(&with_cap) {
            (NO_CAP, &no_cap)
        } else {
            push(CAPS_LISTED, first);
            (WITH_CAP, &with_cap)
        };
        for (k, list) in (0..).zip(lists) {
            for &date in list {
                push(kind + k, date);
            }
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    let columns: Vec<ArrayRef> = vec![
        Arc::new(UInt32Array::from(ids)),
        Arc::new(UInt8Array::from(kinds)),
        Arc::new(Date32Array::from(dates)),
    ];
    Ok(Some(RecordBatch::try_new(schema(), columns)?))
}

/// Per instrument (by its position in the view's dictionary): its first and last row's
/// dates and the rows `gaps..end` of the index that list its days without an observation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    first: i32,
    last: i32,
    gaps: u32,
    end: u32,
}

const NO_ROWS: Entry = Entry {
    first: i32::MAX,
    last: i32::MIN,
    gaps: 0,
    end: 0,
};

/// The entries of an index batch for `count` instruments, from one pass over its rows.
pub(crate) fn entries(batch: &RecordBatch, count: usize) -> Box<[Entry]> {
    let ids = batch.column(0).as_primitive::<UInt32Type>().values();
    let kinds = batch.column(1).as_primitive::<UInt8Type>().values();
    let dates = batch.column(2).as_primitive::<Date32Type>().values();
    let mut entries = vec![NO_ROWS; count];
    // Each instrument's rows: its first and last row's dates, then its other kinds.
    let mut row = 0;
    while row + 1 < kinds.len() {
        let gaps = row + 2;
        let end = gaps
            + kinds[gaps.min(kinds.len())..]
                .iter()
                .position(|k| *k == FIRST)
                .unwrap_or(kinds.len().saturating_sub(gaps));
        let i = ids[row] as usize;
        if kinds[row] == FIRST && kinds[row + 1] == LAST && i < count {
            entries[i] = Entry {
                first: dates[row],
                last: dates[row + 1],
                gaps: gaps as u32,
                end: end as u32,
            };
        }
        row = end;
    }
    entries.into_boxed_slice()
}

/// A view's observation index, mapped ([`crate::View::observations`]).
pub struct ObservationIndex<'v> {
    pub(crate) kinds: &'v [u8],
    pub(crate) dates: &'v [i32],
    pub(crate) entries: &'v [Entry],
    /// Whether the index lists the rows without a market capitalization (views written
    /// before 2026-10-25 do not).
    caps: bool,
}

impl<'v> ObservationIndex<'v> {
    pub(crate) fn new(batch: &'v RecordBatch, entries: &'v [Entry], caps: bool) -> Self {
        ObservationIndex {
            kinds: batch.column(1).as_primitive::<UInt8Type>().values(),
            dates: batch.column(2).as_primitive::<Date32Type>().values(),
            entries,
            caps,
        }
    }

    /// Whether it answers for `reads`: an index written without the market
    /// capitalizations does not when they are read.
    pub fn answers(&self, reads: Reads) -> bool {
        self.caps || !reads.market_cap
    }

    /// Instrument `instrument`'s (its position in the view's dictionary) observations.
    pub fn get(&self, instrument: usize) -> Observed<'v> {
        let Some(entry) = self.entries.get(instrument).filter(|e| e.first <= e.last) else {
            return Observed::NONE;
        };
        let (lo, hi) = (entry.gaps as usize, entry.end as usize);
        let (kinds, dates) = (&self.kinds[lo..hi], &self.dates[lo..hi]);
        let of = |kind: u8| {
            let a = kinds.partition_point(|k| *k < kind);
            let b = a + kinds[a..].partition_point(|k| *k <= kind);
            &dates[a..b]
        };
        let none: &[i32] = &[];
        if kinds.is_empty() {
            return Observed {
                span: Some((entry.first, entry.last)),
                ..Observed::NONE
            };
        }
        Observed {
            span: Some((entry.first, entry.last)),
            missing: of(MISSING),
            null_volume: of(NULL_VOLUME),
            null_turnover: of(NULL_TURNOVER),
            null_both: of(NULL_BOTH),
            no_cap: if self.caps {
                [0, 1, 2, 3].map(|k| of(NO_CAP + k))
            } else {
                [none; 4]
            },
            with_cap: (self.caps && !of(CAPS_LISTED).is_empty())
                .then(|| [0, 1, 2, 3].map(|k| of(WITH_CAP + k))),
        }
    }

    /// The date of instrument `instrument`'s last row; `None` without rows.
    pub fn last_row(&self, instrument: usize) -> Option<i32> {
        self.entries
            .get(instrument)
            .filter(|e| e.first <= e.last)
            .map(|e| e.last)
    }

    /// [`Observed::nth_before`] of instrument `instrument`; an instrument without a day
    /// that is not an observation is answered from its first and last row alone.
    pub fn nth_before(
        &self,
        instrument: usize,
        calendar: &[i32],
        day: usize,
        n: usize,
        reads: Reads,
    ) -> usize {
        debug_assert!(self.answers(reads));
        if let Some(e) = self.entries.get(instrument)
            && e.gaps == e.end
            && n > 0
            && day >= n
            && calendar[day - n] >= e.first
            && calendar[day - 1] <= e.last
        {
            return day - n;
        }
        self.get(instrument).nth_before(calendar, day, n, reads)
    }

    /// [`ObservationIndex::nth_before`] of instruments `0..lanes`, all before `day`, into
    /// `out`.
    pub fn nth_before_each(
        &self,
        calendar: &[i32],
        day: usize,
        n: usize,
        reads: Reads,
        lanes: usize,
        out: &mut Vec<usize>,
    ) {
        out.clear();
        if n == 0 || day < n {
            out.extend((0..lanes).map(|i| self.nth_before(i, calendar, day, n, reads)));
            return;
        }
        let (from, to) = (calendar[day - n], calendar[day - 1]);
        out.extend((0..lanes).map(|i| match self.entries.get(i) {
            Some(e) if e.gaps == e.end && from >= e.first && to <= e.last => day - n,
            _ => self.nth_before(i, calendar, day, n, reads),
        }));
    }
}

/// One instrument's observations: the sessions from its first to its last row, but those
/// listed (ascending dates).
#[derive(Clone, Copy, Debug)]
pub struct Observed<'v> {
    /// The first and the last row's date; `None` without rows.
    pub span: Option<(i32, i32)>,
    pub missing: &'v [i32],
    pub null_volume: &'v [i32],
    pub null_turnover: &'v [i32],
    pub null_both: &'v [i32],
    /// The rows without a known market capitalization, by their other kind: with a volume
    /// and a turnover, a NULL volume, a NULL turnover, both NULL.
    pub no_cap: [&'v [i32]; 4],
    /// In place of `no_cap` (then empty) when they are fewer: the rows with a known market
    /// capitalization, by their other kind as `no_cap` (all empty: none at all).
    pub with_cap: Option<[&'v [i32]; 4]>,
}

impl Observed<'_> {
    const NONE: Observed<'static> = Observed {
        span: None,
        missing: &[],
        null_volume: &[],
        null_turnover: &[],
        null_both: &[],
        no_cap: [&[]; 4],
        with_cap: None,
    };

    /// The lists of the days that are not observations when the volume (`volume`) or the
    /// turnover (`turnover`) must be known as well, and with `market_cap` the market
    /// capitalization; they hold no date twice.
    fn gaps(
        &self,
        Reads {
            volume,
            turnover,
            market_cap,
        }: Reads,
    ) -> [&[i32]; 8] {
        let none: &[i32] = &[];
        let unless = |read: bool, list| if read { none } else { list };
        let [cap, cap_volume, cap_turnover, cap_both] =
            self.no_cap.map(|l| if market_cap { l } else { none });
        [
            self.missing,
            if volume { self.null_volume } else { none },
            if turnover { self.null_turnover } else { none },
            if volume || turnover {
                self.null_both
            } else {
                none
            },
            cap,
            unless(volume, cap_volume),
            unless(turnover, cap_turnover),
            unless(volume || turnover, cap_both),
        ]
    }

    /// The index in `calendar` (ascending sessions) of the `n`-th observation (`n` ≥ 1)
    /// before `calendar[day]`; the earliest observation when there are fewer, and `day`
    /// when there is none. With the market capitalization read, the earlier of that and
    /// the same of the price rows alone (a plan that reads it has price windows too, whose
    /// observations need none), as the evaluation counts them from the rows.
    pub fn nth_before(&self, calendar: &[i32], day: usize, n: usize, reads: Reads) -> usize {
        let prices = Reads {
            market_cap: false,
            ..reads
        };
        let at = self.nth_among(calendar, day, n, prices);
        if !reads.market_cap {
            return at;
        }
        let caps = match self.with_cap {
            Some(lists) => Self::nth_listed(lists, calendar, day, n, reads),
            None => self.nth_among(calendar, day, n, reads),
        };
        at.min(caps)
    }

    /// [`Observed::nth_before`] among the rows with a market capitalization listed by kind
    /// (`lists`, as [`Observed::with_cap`]): those whose other values `reads` needs are
    /// known.
    fn nth_listed(
        lists: [&[i32]; 4],
        calendar: &[i32],
        day: usize,
        n: usize,
        Reads {
            volume, turnover, ..
        }: Reads,
    ) -> usize {
        let wanted = [true, !volume, !turnover, !(volume || turnover)];
        let lists: Vec<&[i32]> = lists
            .into_iter()
            .zip(wanted)
            .filter(|(_, w)| *w)
            .map(|(l, _)| l)
            .collect();
        let before = calendar.get(day).copied().unwrap_or(i32::MAX);
        let mut ends: Vec<usize> = lists
            .iter()
            .map(|l| l.partition_point(|d| *d < before))
            .collect();
        let index = |date: i32| calendar.partition_point(|d| *d < date);
        if ends.iter().all(|e| *e == 0) || n == 0 {
            return day;
        }
        // The `n`-th latest date before `day`, stepping back through the lists' tails.
        let mut date = None;
        for _ in 0..n {
            let next = (0..lists.len())
                .filter(|&k| ends[k] > 0)
                .max_by_key(|&k| lists[k][ends[k] - 1]);
            let Some(k) = next else { break };
            ends[k] -= 1;
            date = Some(lists[k][ends[k]]);
        }
        date.map_or(day, index)
    }

    /// [`Observed::nth_before`] counting only the days with every value `reads` names.
    fn nth_among(&self, calendar: &[i32], day: usize, n: usize, reads: Reads) -> usize {
        let Some((first, last)) = self.span else {
            return day;
        };
        let gaps = self.gaps(reads);
        let index = |date: i32| calendar.partition_point(|d| *d < date);
        let between = |s: usize, e: usize| -> usize {
            let (a, b) = (calendar[s], calendar.get(e).copied().unwrap_or(i32::MAX));
            gaps.iter()
                .map(|g| g.partition_point(|d| *d < b) - g.partition_point(|d| *d < a))
                .sum()
        };
        let is_gap = |s: usize| gaps.iter().any(|g| g.binary_search(&calendar[s]).is_ok());
        // Most instruments: a row on each of the `n` sessions before the day.
        if n > 0
            && day >= n
            && calendar[day - n] >= first
            && calendar[day - 1] <= last
            && (gaps.iter().all(|g| g.is_empty()) || between(day - n, day) == 0)
        {
            return day - n;
        }
        let (f, e) = (index(first), day.min(index(last) + 1));
        // The earliest observation (`day` when none comes before it).
        let earliest = || (f..e).find(|&s| !is_gap(s)).unwrap_or(day);
        if n == 0 || e <= f {
            return if n == 0 { day } else { earliest() };
        }
        // The days `s..e` hold `e - s - between(s, e)` observations: move `s` back until
        // they are `n`.
        let mut s = match e.checked_sub(n) {
            Some(s) if s >= f => s,
            _ => return earliest(),
        };
        loop {
            let want = match e.checked_sub(n + between(s, e)) {
                Some(w) if w >= f => w,
                _ => return earliest(),
            };
            if want == s {
                break;
            }
            s = want;
        }
        while is_gap(s) {
            s += 1;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::relation::{Bar, Calendar, DailyMarket, DailyValuation, InstrumentKey, Relation};

    /// Sessions 0..10 (dates 100..110); rows from 101 to 108, missing 104 and 105, a NULL
    /// volume on 106; no market capitalization on 102 and 106.
    fn observed() -> (Vec<i32>, Observed<'static>) {
        let calendar: Vec<i32> = (100..110).collect();
        let observed = Observed {
            span: Some((101, 108)),
            missing: &[104, 105],
            null_volume: &[106],
            null_turnover: &[],
            null_both: &[],
            no_cap: [&[102], &[106], &[], &[]],
            with_cap: None,
        };
        (calendar, observed)
    }

    fn reads(volume: bool, turnover: bool, market_cap: bool) -> Reads {
        Reads {
            volume,
            turnover,
            market_cap,
        }
    }

    #[test]
    fn the_nth_observation_before_a_day_steps_over_its_gaps() {
        let (calendar, o) = observed();
        // Before 109 (index 9): 108, 107, 106, 103, 102, 101.
        assert_eq!(o.nth_before(&calendar, 9, 1, reads(false, false, false)), 8);
        assert_eq!(o.nth_before(&calendar, 9, 3, reads(false, false, false)), 6);
        assert_eq!(o.nth_before(&calendar, 9, 4, reads(false, false, false)), 3);
        // A NULL volume is not an observation when the volume is read.
        assert_eq!(o.nth_before(&calendar, 9, 3, reads(true, false, false)), 3);
        assert_eq!(o.nth_before(&calendar, 9, 3, reads(false, true, false)), 6);
        // Fewer observations: the earliest; none before the day: the day.
        assert_eq!(
            o.nth_before(&calendar, 9, 20, reads(false, false, false)),
            1
        );
        assert_eq!(o.nth_before(&calendar, 1, 2, reads(false, false, false)), 1);
        assert_eq!(o.nth_before(&calendar, 9, 0, reads(false, false, false)), 9);
        assert_eq!(
            Observed::NONE.nth_before(&calendar, 9, 2, reads(false, false, false)),
            9
        );
    }

    #[test]
    fn a_plan_reading_the_market_cap_counts_back_the_earlier_of_its_two_kinds() {
        let (calendar, o) = observed();
        // With a market capitalization before 109: 108, 107, 103, 101.
        assert_eq!(o.nth_before(&calendar, 9, 3, reads(false, false, true)), 3);
        assert_eq!(o.nth_before(&calendar, 9, 4, reads(false, false, true)), 1);
        // Fewer: the earlier of the earliest with one (101) and the 5th price row (102).
        assert_eq!(o.nth_before(&calendar, 9, 5, reads(false, false, true)), 1);
        // 106's NULL volume is listed once when both are read.
        assert_eq!(o.nth_before(&calendar, 9, 3, reads(true, false, true)), 3);
    }

    #[test]
    fn without_any_market_cap_the_price_rows_alone_count() {
        let (calendar, o) = observed();
        let none = Observed {
            no_cap: [&[]; 4],
            with_cap: Some([&[]; 4]),
            ..o
        };
        for n in [1, 3, 5, 20] {
            assert_eq!(
                none.nth_before(&calendar, 9, n, reads(true, false, true)),
                o.nth_before(&calendar, 9, n, reads(true, false, false)),
            );
        }
    }

    /// A small deterministic generator (xorshift64*).
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n
        }

        fn chance(&mut self, percent: u64) -> bool {
            self.below(100) < percent
        }
    }

    /// The rows as segments of `months` months each, every segment cut in two when `split`
    /// (by the parity of instrument plus date, so that an instrument's rows alternate
    /// between the two), each sorted by instrument and date.
    fn segments<R: Relation<Key = InstrumentKey>>(
        rows: &[(InstrumentKey, R::Row)],
        months: i32,
        split: bool,
    ) -> Vec<RecordBatch> {
        type Part<R> = Vec<(InstrumentKey, <R as Relation>::Row)>;
        let mut parts: BTreeMap<(i32, bool), Part<R>> = BTreeMap::new();
        for (key, row) in rows {
            let bucket = crate::Date(key.1).month() / months;
            parts
                .entry((bucket, split && (key.0 as i32 + key.1) % 2 == 1))
                .or_default()
                .push((*key, row.clone()));
        }
        parts
            .into_values()
            .map(|mut part| {
                part.sort_by_key(|(key, _)| *key);
                R::to_batch(&part).unwrap()
            })
            .collect()
    }

    /// The calendar index of the `n`-th of `days` (ascending indices) before `day`: the
    /// earliest of them when fewer, `day` when none.
    fn nth(days: &[usize], day: usize, n: usize) -> usize {
        let before: Vec<usize> = days.iter().copied().filter(|d| *d < day).collect();
        match before.len() {
            0 => day,
            len if len >= n => before[len - n],
            _ => before[0],
        }
    }

    /// The index answers what counting the rows gives (the evaluation's rule: the `n`-th
    /// observation before a day, the earliest when fewer, the day when none; with the
    /// market capitalization read, the earlier of that among the rows that have one and
    /// among the price rows), over random rows: instruments listed late and delisted
    /// early, days without a price row (some with a valuation row), NULL volumes,
    /// turnovers and market capitalizations, instruments with few or none; laid out as one
    /// segment per month, months cut in two segments whose order is not the dates', and
    /// segments of several months.
    #[test]
    fn the_index_counts_back_as_the_rows_do() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        // About four months of days, a fifth of them not sessions.
        let first = crate::Date::parse("2024-01-01").unwrap().0;
        let calendar_rows: Vec<(i32, u8)> = (0..120)
            .map(|k| (first + k, if random.chance(20) { 0 } else { 1 }))
            .collect();
        let sessions: Vec<i32> = calendar_rows
            .iter()
            .filter(|(_, d)| is_session(*d))
            .map(|(d, _)| *d)
            .collect();
        let instruments = 40;
        let (mut bars, mut caps) = (Vec::new(), Vec::new());
        // Per instrument and session: a price row, its volume, its turnover, and a known
        // market capitalization.
        let mut known: Vec<Vec<(bool, bool, bool, bool)>> = Vec::new();
        for i in 0..instruments as u32 {
            let listed = if random.chance(30) {
                random.below(60) as usize
            } else {
                0
            };
            let delisted = if random.chance(30) {
                40 + random.below(60) as usize
            } else {
                usize::MAX
            };
            // No market capitalization, a few (listed by the days with one), or most.
            let density = [0, 25, 90][random.below(3) as usize];
            let mut own = Vec::new();
            for (s, &date) in sessions.iter().enumerate() {
                // Instrument 7 has no price row at all.
                let priced = i != 7 && s >= listed && s < delisted && !random.chance(10);
                let volume = !random.chance(8);
                let turnover = !random.chance(8);
                if priced {
                    let bar = Bar {
                        open: 100.0,
                        high: 101.0,
                        low: 99.0,
                        close: 100.0,
                        volume: volume.then_some(1000.0),
                        turnover: turnover.then_some(1.0e5),
                    };
                    bars.push(((i, date), bar));
                }
                let cap_row = random.chance(density) && (priced || random.chance(30));
                let cap = cap_row && !random.chance(10);
                if cap_row {
                    caps.push(((i, date), cap.then_some(1.0e4)));
                }
                own.push((priced, volume, turnover, cap));
            }
            known.push(own);
        }
        let calendar = vec![Calendar::to_batch(&calendar_rows).unwrap()];
        let last = sessions.len() - 1;
        for (months, split) in [(1, false), (1, true), (2, false), (12, true)] {
            let market = segments::<DailyMarket>(&bars, months, split);
            let valuation = segments::<DailyValuation>(&caps, months, split);
            let plain = |batches: &[RecordBatch]| -> Vec<Segment> {
                batches.iter().cloned().map(Segment::Plain).collect()
            };
            let batch = build(
                &plain(&market),
                &plain(&valuation),
                &plain(&calendar),
                instruments,
            )
            .unwrap()
            .unwrap();
            let entries = entries(&batch, instruments);
            let index = ObservationIndex::new(&batch, &entries, true);
            for (i, own) in known.iter().enumerate() {
                for (volume, turnover) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let prices: Vec<usize> = (0..sessions.len())
                        .filter(|&s| {
                            let (p, v, t, _) = own[s];
                            p && (v || !volume) && (t || !turnover)
                        })
                        .collect();
                    let with_caps: Vec<usize> =
                        prices.iter().copied().filter(|&s| own[s].3).collect();
                    for day in 0..=last {
                        for n in [1, 2, 5, 23] {
                            let at = |market_cap| {
                                let reads = Reads {
                                    volume,
                                    turnover,
                                    market_cap,
                                };
                                index.nth_before(i, &sessions, day, n, reads)
                            };
                            let (p, c) = (nth(&prices, day, n), nth(&with_caps, day, n));
                            let what = format!(
                                "{months} months, split {split}: instrument {i} day {day} n {n} volume {volume} turnover {turnover}"
                            );
                            assert_eq!(at(false), p, "{what}");
                            assert_eq!(at(true), p.min(c), "{what}, market cap");
                        }
                    }
                }
            }
        }
    }
}
