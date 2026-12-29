//! The day loop's facts that do not depend on the engine (cash, holdings, pending signals),
//! built column by column ahead of the days that read them.
//!
//! A block of the area ([`crate::area::Layout`]) is split into groups of [`FACT_DAYS`]
//! days. A group's facts are built instrument by instrument (each instrument's role cells,
//! qualification bytes and price rows are read in order, one pass) into rows by day: the
//! decision byte of every instrument when it is neither held nor pending and the cash buys
//! a lot of every qualified instrument, the price flags, the qualified closes for the cash
//! check, and per day the candidates in instrument order with their purchase order (Entry
//! score descending, instrument ascending) and the day's totals. The day loop then copies a
//! day's row, checks the cash against the closes in one pass over the row, and touches one
//! by one only the candidates and the held or pending instruments.
//!
//! Groups are independent of each other, so the extra lanes of the job build the next groups
//! while the day loop runs the engine over the current one ([`Pipeline`]); the day loop
//! takes them in order, so the result does not depend on which thread built a group.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};

use qrp_data::{BarColumns, Date, DayRows, Selection, schedule};
use qrp_dsl::{QualificationReason, Reason};

use crate::area::{Outcome, QUALIFICATIONS, RoleBlock};

/// Days of one group of facts.
pub(crate) const FACT_DAYS: usize = 32;
/// Groups the extra lanes may build ahead of the group the day loop is at.
const AHEAD: usize = 3;
/// Extra lanes a block asks for: one per group built ahead.
pub(crate) const LANES: usize = AHEAD;
/// How long a thread waits for a group before a safe point of its own.
const WAIT: std::time::Duration = std::time::Duration::from_millis(5);

/// The decision byte of a qualified instrument with a row and a known or NULL Exit in the
/// facts shared by the sets of one Exit ([`Common`]), which a set's Filter and Entry decide:
/// the Exit is NULL, false or true.
const MEMBER_EXIT_NULL: u8 = 0xFD;
const MEMBER_EXIT_FALSE: u8 = 0xFE;
const MEMBER_EXIT_TRUE: u8 = 0xFF;
const _: () =
    assert!((crate::area::OUTCOME_CODES.len() as u8 | crate::area::HELD) < MEMBER_EXIT_NULL);
const _: () = assert!(FACT_DAYS < 64, "a group's rows are a 64-bit mask");

/// The qualification byte of a candidate (`qualification.bin`).
pub(crate) const QUALIFIED: u8 = 8;
const _: () = assert!(matches!(
    QUALIFICATIONS[QUALIFIED as usize],
    QualificationReason::Qualified
));

/// The close of a cell that is not a qualified instrument with a row: never checked
/// against the cash. A qualified close that is not positive and finite is `+∞`: never
/// affordable.
const NO_CLOSE: f64 = f64::NEG_INFINITY;

/// Reasons of unknown role values carried as NULL: root input absence (strategy.md §4.3)
/// and, as in the old code, an output outside the primary membership. Any other reason is
/// a value that could not be computed: the instrument is skipped on the day (not bought,
/// not exited) and the cell is recorded (user decision 2026-10-22).
pub const fn carried_as_null(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::MissingRow
            | Reason::MissingValue
            | Reason::IncompleteWindow
            | Reason::IncompletePrefix
            | Reason::MissingFreshRow
            | Reason::OutsidePrimaryMembership
    )
}

/// A reason byte's class: a known value, NULL, a value that could not be computed, or a
/// byte that is no reason (the cell stops the Preview).
const KNOWN: u8 = 0;
const NULL: u8 = 1;
const FAILED: u8 = 2;
const STOP: u8 = 3;
const CLASS: [u8; 256] = {
    let mut out = [STOP; 256];
    out[0] = KNOWN;
    let mut k = 0;
    while k < Reason::ALL.len() {
        out[k + 1] = if carried_as_null(Reason::ALL[k]) {
            NULL
        } else {
            FAILED
        };
        k += 1;
    }
    out
};

/// The outcome by `score >= threshold` (bit 0) and the Exit being true (bit 1).
/// The bits of 1.0, of -0.0, and of an f64's exponent.
const ONE: u64 = 0x3FF0_0000_0000_0000;
const NEG_ZERO: u64 = 1 << 63;
const EXPONENT: u64 = 0x7FF0_0000_0000_0000;

const OUTCOMES: [u8; 4] = [
    Outcome::EntryBelowThreshold as u8,
    Outcome::Candidate as u8,
    Outcome::EntryBelowThreshold as u8,
    Outcome::ExitConditionMatched as u8,
];

/// The bit of a day's purchase ([`Day::buys`]) that says its Exit is known (it is then
/// false); the other bits are the instrument.
pub(crate) const EXIT_KNOWN: u32 = 1 << 31;

/// The sort key of an instrument whose Entry permits a purchase on a day (before the cash
/// check): Entry score descending (`f64::total_cmp`), then instrument ascending; the lowest
/// bit says whether its Exit is known.
#[inline]
fn purchase_key(score: f64, instrument: usize, exit_known: bool) -> u128 {
    let bits = score.to_bits();
    // `total_cmp`'s order as unsigned integers, then descending.
    let ordered = if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    };
    u128::from(!ordered) << 64 | (instrument as u128) << 1 | u128::from(exit_known)
}

/// A day's totals.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct DayTotals {
    /// The highest close of a qualified instrument with a row (−∞ when none, +∞ when one
    /// is not positive and finite).
    pub highest: f64,
    pub any_member: bool,
    pub any_observed: bool,
    /// A cell that may stop the Preview when it is read: the day is decided cell by cell.
    pub irregular: bool,
    /// A cell decided by a value that could not be computed (an Exit, Filter or Entry
    /// whose reason is not root input absence): the day's row is searched for them.
    pub failed: bool,
    /// The NOT_QUALIFIED decision bytes of the row, by qualification byte.
    pub not_qualified: [u32; QUALIFICATIONS.len()],
}

/// [`DayTotals`] of a run of days, by field.
#[derive(Default)]
struct Totals {
    highest: Vec<f64>,
    any_member: Vec<bool>,
    any_observed: Vec<bool>,
    irregular: Vec<bool>,
    failed: Vec<bool>,
    not_qualified: Vec<[u32; QUALIFICATIONS.len()]>,
}

impl Totals {
    fn reset(&mut self, len: usize) {
        self.highest.clear();
        self.highest.resize(len, f64::NEG_INFINITY);
        for flags in [
            &mut self.any_member,
            &mut self.any_observed,
            &mut self.irregular,
            &mut self.failed,
        ] {
            flags.clear();
            flags.resize(len, false);
        }
        self.not_qualified.clear();
        self.not_qualified.resize(len, [0; QUALIFICATIONS.len()]);
    }

    fn get(&self, d: usize) -> DayTotals {
        DayTotals {
            highest: self.highest[d],
            any_member: self.any_member[d],
            any_observed: self.any_observed[d],
            irregular: self.irregular[d],
            failed: self.failed[d],
            not_qualified: self.not_qualified[d],
        }
    }
}

/// The price rows of a block's days, for reading them instrument by instrument.
pub(crate) struct Prices<'s, 'v> {
    /// The block's days.
    dates: Vec<i32>,
    /// The block's days by the segment of the relation that holds them: consecutive days
    /// of one segment (or of none).
    spans: Vec<(Range<usize>, Option<SpanRows<'s, 'v>>)>,
}

/// A segment's rows, and its date and close columns.
#[derive(Clone, Copy)]
struct SpanRows<'s, 'v> {
    rows: DayRows<'s, 'v>,
    dates: &'v [i32],
    close: &'v [f64],
}

impl<'s, 'v> Prices<'s, 'v> {
    /// The rows of `days` (a block's) in `bars`.
    pub(crate) fn new(bars: &'s Selection<'v>, days: &[Date]) -> Self {
        let columns: Vec<(&'v [i32], &'v [f64])> = (0..bars.segment_count())
            .map(|s| {
                let columns = BarColumns::new(&bars.segment(s));
                (columns.session_dates, columns.close)
            })
            .collect();
        let mut spans: Vec<(Range<usize>, Option<SpanRows<'s, 'v>>)> = Vec::new();
        for (d, day) in days.iter().enumerate() {
            let rows = bars.on_day(*day);
            let segment = rows.map(|rows| rows.segment());
            match spans.last_mut() {
                Some((range, last)) if last.map(|l| l.rows.segment()) == segment => {
                    range.end = d + 1;
                }
                _ => spans.push((
                    d..d + 1,
                    rows.map(|rows| {
                        let (dates, close) = columns[rows.segment()];
                        SpanRows { rows, dates, close }
                    }),
                )),
            }
        }
        Prices {
            dates: days.iter().map(|d| d.0).collect(),
            spans,
        }
    }

    /// The spans of the block's days `days`, relative to its first day.
    fn spans(&self, days: Range<usize>) -> Vec<(Range<usize>, SpanRows<'s, 'v>)> {
        self.spans
            .iter()
            .filter_map(|(range, rows)| {
                let (a, b) = (range.start.max(days.start), range.end.min(days.end));
                if a >= b {
                    return None;
                }
                Some((a - days.start..b - days.start, (*rows)?))
            })
            .collect()
    }

    /// Instrument `i`'s closes on the block's days from `first` (`spans` =
    /// [`Prices::spans`] of them) into `closes`, and the days with a row as a mask.
    /// Asks for the cache lines of instrument `i`'s rows of `spans` ([`prefetch`]).
    fn prefetch(&self, i: usize, spans: &[(Range<usize>, SpanRows<'_, '_>)]) {
        for (_, rows) in spans {
            let run = rows.rows.run(i);
            prefetch(&rows.dates[run.clone()]);
            prefetch(&rows.close[run]);
        }
    }

    fn closes(
        &self,
        i: usize,
        first: usize,
        spans: &[(Range<usize>, SpanRows<'_, '_>)],
        closes: &mut [f64; FACT_DAYS],
    ) -> u64 {
        let mut mask = 0;
        for (days, rows) in spans {
            let run = rows.rows.run(i);
            let dates = &rows.dates[run.clone()];
            let close = &rows.close[run];
            let want = &self.dates[first + days.start..first + days.end];
            let start = dates.partition_point(|d| *d < want[0]);
            // The common case: a row on every day.
            if dates.get(start..start + want.len()) == Some(want) {
                closes[days.clone()].copy_from_slice(&close[start..start + want.len()]);
                mask |= ((1u64 << want.len()) - 1) << days.start;
                continue;
            }
            let mut k = start;
            for (d, day) in days.clone().zip(want) {
                while k < dates.len() && dates[k] < *day {
                    k += 1;
                }
                if k < dates.len() && dates[k] == *day {
                    closes[d] = close[k];
                    mask |= 1 << d;
                }
            }
        }
        mask
    }
}

/// What the facts of a block are built from.
pub(crate) struct Inputs<'a> {
    pub instruments: usize,
    /// The block's days.
    pub block_days: usize,
    /// The block's qualification bytes, lane-major.
    pub qualified: &'a [u8],
    pub exit: &'a RoleBlock,
    pub prices: &'a Prices<'a, 'a>,
}

/// A set's Filter and Entry over a block, and its threshold ([`SetRoles::prefetch`] asks
/// for an instrument's cells ahead of reading them).
pub(crate) struct SetRoles<'a> {
    pub filter: Option<&'a RoleBlock>,
    pub entry: &'a RoleBlock,
    /// The Selection (strategy.md §4.3), read after the cells are decided, for the
    /// candidates the Entry allowed ([`Group::select`]).
    pub selection: Option<&'a RoleBlock>,
    pub thresholds: Thresholds<'a>,
}

/// The Entry threshold of a set over a block: one value for every day, or one for each day of
/// the block (when versions of a Strategy that differ in it take turns).
#[derive(Clone, Copy)]
pub(crate) enum Thresholds<'a> {
    One(f64),
    /// By the block's day.
    Days(&'a [f64]),
}

impl<'a> Thresholds<'a> {
    /// The thresholds of the days `from..from + len` (indexed from the run's first day).
    fn run(self, from: usize, len: usize) -> Thresholds<'a> {
        match self {
            Thresholds::One(value) => Thresholds::One(value),
            Thresholds::Days(days) => Thresholds::Days(&days[from..from + len]),
        }
    }
}

/// What [`classify`] reads the threshold of a day from: a value for every day, or a slice. Two
/// types, so that a run with one threshold is the code it was before there were two.
trait DayThreshold: Copy {
    fn at(self, d: usize) -> f64;
}

impl DayThreshold for f64 {
    #[inline(always)]
    fn at(self, _: usize) -> f64 {
        self
    }
}

impl DayThreshold for &[f64] {
    #[inline(always)]
    fn at(self, d: usize) -> f64 {
        self[d]
    }
}

impl SetRoles<'_> {
    /// Asks for the cache lines of instrument `i`'s Filter and Entry cells of `len` days from
    /// `first` ([`prefetch`]).
    fn prefetch(&self, i: usize, first: usize, len: usize) {
        for role in [Some(self.entry), self.filter].into_iter().flatten() {
            let (values, reasons) = role.lane(i, first, len).cells();
            prefetch(values);
            prefetch(reasons);
        }
    }
}

/// What a set's Filter and Entry make of a qualified instrument with a row and a known or
/// NULL Exit.
enum Decided {
    Base(u8),
    Score(u8, f64),
    /// FILTER_INPUT_UNAVAILABLE or ENTRY_INPUT_UNAVAILABLE by a value that could not be
    /// computed.
    Failed(u8),
    Irregular,
}

/// One instrument's Filter and Entry cells of a run of days.
///
/// Generic in how it reads the threshold of a day ([`DayThreshold`]): a run with one threshold
/// is the code it was before versions could differ in it, with no choice made per day.
struct SetCells<'a, T: DayThreshold> {
    filter: Option<(&'a [[u8; 8]], &'a [u8])>,
    entry: (&'a [[u8; 8]], &'a [u8]),
    threshold: T,
}

impl<'a, T: DayThreshold> SetCells<'a, T> {
    /// `threshold`: the run's thresholds, already cut to the run (see [`Thresholds::run`]).
    #[inline(always)]
    fn of(roles: &'a SetRoles<'_>, i: usize, from: usize, len: usize, threshold: T) -> Self {
        SetCells {
            filter: roles.filter.map(|block| block.lane(i, from, len).cells()),
            entry: roles.entry.lane(i, from, len).cells(),
            threshold,
        }
    }

    /// The decision on the run's day `d` (`exits_now`: the Exit is true).
    #[inline]
    fn decide(&self, d: usize, exits_now: bool) -> Decided {
        if let Some((values, reasons)) = self.filter {
            match CLASS[usize::from(reasons[d])] {
                KNOWN => {
                    let v = f64::from_le_bytes(values[d]);
                    if !v.is_finite() {
                        return Decided::Irregular;
                    }
                    if v != 1.0 {
                        return Decided::Base(Outcome::FilterNotMatched as u8);
                    }
                }
                NULL => return Decided::Base(Outcome::FilterInputUnavailable as u8),
                FAILED => return Decided::Failed(Outcome::FilterInputUnavailable as u8),
                _ => return Decided::Irregular,
            }
        }
        let (values, reasons) = self.entry;
        match CLASS[usize::from(reasons[d])] {
            KNOWN => {
                let score = f64::from_le_bytes(values[d]);
                // Not finite, or outside 0..=1.
                if !(0.0..=1.0).contains(&score) {
                    return Decided::Irregular;
                }
                let reached = usize::from(score >= self.threshold.at(d));
                Decided::Score(OUTCOMES[reached | usize::from(exits_now) << 1], score)
            }
            NULL => Decided::Base(Outcome::EntryInputUnavailable as u8),
            FAILED => Decided::Failed(Outcome::EntryInputUnavailable as u8),
            _ => Decided::Irregular,
        }
    }
}

/// The facts of one group of days of one set.
#[derive(Default)]
pub(crate) struct Group {
    /// The block's day of the first day, and the number of days.
    pub first: usize,
    pub len: usize,
    instruments: usize,
    /// Per day and instrument: the decision byte (0 = no row, or a cell that stops).
    base: Vec<u8>,
    /// Per day and instrument ([`Group::fused`] only; else the [`Common`] facts'): the
    /// close of a qualified instrument with a row (see [`NO_CLOSE`]).
    closes: Vec<f64>,
    /// Per day ([`Group::fused`] only; else only `irregular` is the set's).
    totals: Totals,
    /// Per day: its candidates' [`purchase_key`]s, sorted at the end of the build.
    candidates: Vec<Vec<u128>>,
    /// Per day: its candidates in purchase order (see [`Day::buys`]).
    buys: Vec<Vec<u32>>,
}

/// One day of a [`Group`], with the [`Common`] facts it reads when it has them.
pub(crate) struct Day<'a> {
    /// The decision bytes. When the day is not irregular, an instrument has a row on the
    /// day exactly when its byte is neither 0 nor PRICE_ROW_MISSING.
    pub base: &'a [u8],
    pub closes: &'a [f64],
    pub totals: DayTotals,
    /// The candidates (instruments whose Entry permits a purchase before the cash check)
    /// in purchase order (Entry score descending, then instrument ascending): each its
    /// instrument, with [`EXIT_KNOWN`] when its Exit is known.
    pub buys: &'a [u32],
}

impl Group {
    fn reset(&mut self, first: usize, len: usize, instruments: usize, fused: bool) {
        let cells = len * instruments;
        assert!(
            instruments <= EXIT_KNOWN as usize,
            "instruments fit in a purchase"
        );
        self.first = first;
        self.len = len;
        self.instruments = instruments;
        // Every cell is written by the build.
        self.base.resize(cells, 0);
        self.closes.resize(if fused { cells } else { 0 }, NO_CLOSE);
        self.totals.reset(len);
        self.candidates.resize_with(len, Vec::new);
        for day in &mut self.candidates {
            day.clear();
        }
        self.buys.resize_with(len, Vec::new);
    }

    /// Builds the facts of the block's days `first..first + len` of a set whose facts no
    /// other set shares: one pass per instrument over its qualification, Exit, Filter and
    /// Entry cells and price rows.
    pub(crate) fn fused(
        &mut self,
        first: usize,
        len: usize,
        inputs: &Inputs<'_>,
        set: &SetRoles<'_>,
    ) {
        self.reset(first, len, inputs.instruments, true);
        scan(
            first,
            len,
            inputs,
            Some(set),
            Out {
                base: &mut self.base,
                closes: &mut self.closes,
                totals: &mut self.totals,
                totals_from: 0,
                candidates: &mut self.candidates,
            },
        );
        if let Some(selection) = set.selection {
            self.select(selection);
        }
        self.sort_candidates();
    }

    /// Builds the facts of the block's days `first..first + len` of a set from the facts its
    /// Exit shares with other sets: the qualified instruments with a row and a known or NULL
    /// Exit are decided by `set`'s Filter and Entry, the rest is `common`'s.
    pub(crate) fn apply(&mut self, first: usize, len: usize, common: &Common, set: &SetRoles<'_>) {
        match set.thresholds.run(first, len) {
            Thresholds::One(value) => self.apply_with(first, len, common, set, value),
            Thresholds::Days(days) => self.apply_with(first, len, common, set, days),
        }
    }

    fn apply_with<T: DayThreshold>(
        &mut self,
        first: usize,
        len: usize,
        common: &Common,
        set: &SetRoles<'_>,
        threshold: T,
    ) {
        let n = common.instruments;
        self.reset(first, len, n, false);
        self.base
            .copy_from_slice(&common.base[first * n..(first + len) * n]);
        let (base, irregular, failed, candidates) = (
            &mut self.base,
            &mut self.totals.irregular,
            &mut self.totals.failed,
            &mut self.candidates,
        );
        for i in 0..n {
            if i + PREFETCH < n {
                set.prefetch(i + PREFETCH, first, len);
            }
            let cells = SetCells::of(set, i, first, len, threshold);
            for d in 0..len {
                let at = d * n + i;
                let byte = base[at];
                if byte < MEMBER_EXIT_NULL {
                    continue;
                }
                let exits_now = byte == MEMBER_EXIT_TRUE;
                // The usual cell of a set without a Filter: a known score within 0..=1
                // (as in SetCells::decide, decided without its table and branches).
                if cells.filter.is_none() {
                    let (values, reasons) = cells.entry;
                    let score = f64::from_le_bytes(values[d]);
                    let bits = score.to_bits();
                    if (reasons[d] == 0) & ((bits <= ONE) | (bits == NEG_ZERO)) {
                        let reached = score >= cells.threshold.at(d);
                        let outcome = if !reached {
                            Outcome::EntryBelowThreshold as u8
                        } else if exits_now {
                            Outcome::ExitConditionMatched as u8
                        } else {
                            Outcome::Candidate as u8
                        };
                        base[at] = outcome;
                        if outcome == Outcome::Candidate as u8 {
                            candidates[d].push(purchase_key(score, i, byte != MEMBER_EXIT_NULL));
                        }
                        continue;
                    }
                }
                match cells.decide(d, exits_now) {
                    Decided::Base(outcome) => base[at] = outcome,
                    Decided::Score(outcome, score) => {
                        base[at] = outcome;
                        if outcome == Outcome::Candidate as u8 {
                            candidates[d].push(purchase_key(score, i, byte != MEMBER_EXIT_NULL));
                        }
                    }
                    Decided::Failed(outcome) => {
                        base[at] = outcome;
                        failed[d] = true;
                    }
                    Decided::Irregular => {
                        base[at] = 0;
                        irregular[d] = true;
                    }
                }
            }
        }
        if let Some(selection) = set.selection {
            self.select(selection);
        }
        self.sort_candidates();
    }

    /// Reads the Selection (strategy.md §4.3) for the candidates the Entry allowed: one it
    /// is not true for, or cannot be computed for, is not bought. Done after the cells are
    /// decided, so that a set without a Selection reads nothing more.
    fn select(&mut self, selection: &RoleBlock) {
        let (n, first, len) = (self.instruments, self.first, self.len);
        for d in 0..len {
            self.candidates[d].retain(|key| {
                let i = ((*key >> 1) as u32 & !EXIT_KNOWN) as usize;
                let (values, reasons) = selection.lane(i, first, len).cells();
                let at = d * n + i;
                match CLASS[usize::from(reasons[d])] {
                    KNOWN => {
                        let v = f64::from_le_bytes(values[d]);
                        if !v.is_finite() {
                            self.base[at] = 0;
                            self.totals.irregular[d] = true;
                            false
                        } else if v != 1.0 {
                            self.base[at] = Outcome::SelectionNotMatched as u8;
                            false
                        } else {
                            true
                        }
                    }
                    NULL => {
                        self.base[at] = Outcome::SelectionInputUnavailable as u8;
                        false
                    }
                    FAILED => {
                        self.base[at] = Outcome::SelectionInputUnavailable as u8;
                        self.totals.failed[d] = true;
                        false
                    }
                    _ => {
                        self.base[at] = 0;
                        self.totals.irregular[d] = true;
                        false
                    }
                }
            });
        }
    }

    /// Each day's purchase order ([`Day::buys`]); the keys are distinct (they hold the
    /// instrument).
    fn sort_candidates(&mut self) {
        for (keys, buys) in self.candidates.iter_mut().zip(&mut self.buys) {
            keys.sort_unstable();
            buys.clear();
            buys.extend(keys.iter().map(|key| {
                (*key >> 1) as u32 & !EXIT_KNOWN | if key & 1 == 1 { EXIT_KNOWN } else { 0 }
            }));
        }
    }

    /// The group's day `d`; `common` is the facts it was applied to.
    pub(crate) fn day<'a>(&'a self, d: usize, common: Option<&'a Common>) -> Day<'a> {
        let n = self.instruments;
        let row = d * n..(d + 1) * n;
        let (closes, totals) = match common {
            Some(common) => {
                let k = self.first + d;
                let mut totals = common.totals.get(k);
                totals.irregular |= self.totals.irregular[d];
                totals.failed |= self.totals.failed[d];
                (&common.closes[k * n..(k + 1) * n], totals)
            }
            None => (&self.closes[row.clone()], self.totals.get(d)),
        };
        Day {
            base: &self.base[row],
            closes,
            totals,
            buys: &self.buys[d],
        }
    }
}

impl Day<'_> {
    /// Whether instrument `i` has a row on the day; only when the day is not irregular.
    pub(crate) fn observed(&self, i: usize) -> bool {
        debug_assert!(!self.totals.irregular);
        !matches!(self.base[i], 0 | PRICE_ROW_MISSING)
    }
}

const PRICE_ROW_MISSING: u8 = Outcome::PriceRowMissing as u8;

/// The facts of a block that do not depend on a set's Filter, Entry or threshold, built once
/// for the sets of a sweep that share their Exit (and so their qualification and prices).
pub(crate) struct Common {
    instruments: usize,
    /// Per day and instrument: the decision byte, or [`MEMBER_EXIT_NULL`],
    /// [`MEMBER_EXIT_FALSE`] or [`MEMBER_EXIT_TRUE`] for a set to decide.
    base: Vec<u8>,
    closes: Vec<f64>,
    totals: Totals,
}

impl Common {
    pub(crate) fn build(inputs: &Inputs<'_>) -> Common {
        let (n, len) = (inputs.instruments, inputs.block_days);
        let mut common = Common {
            instruments: n,
            base: vec![0; n * len],
            closes: vec![NO_CLOSE; n * len],
            totals: Totals::default(),
        };
        common.totals.reset(len);
        let mut candidates = Vec::new();
        for first in (0..len).step_by(FACT_DAYS) {
            let days = FACT_DAYS.min(len - first);
            let cells = first * n..(first + days) * n;
            scan(
                first,
                days,
                inputs,
                None,
                Out {
                    base: &mut common.base[cells.clone()],
                    closes: &mut common.closes[cells],
                    totals: &mut common.totals,
                    totals_from: first,
                    candidates: &mut candidates,
                },
            );
        }
        common
    }
}

/// The rows a scan writes, by day and instrument, from its first day.
struct Out<'a> {
    base: &'a mut [u8],
    closes: &'a mut [f64],
    /// From day `totals_from` on: indexed by the block's day ([`Common`]) or by the
    /// group's ([`Group`]).
    totals: &'a mut Totals,
    totals_from: usize,
    candidates: &'a mut [Vec<u128>],
}

/// Instruments whose cells a scan keeps by day before writing them to the rows: the rows'
/// pages are then touched once per tile instead of once per instrument.
const TILE: usize = 64;

/// The cells of one tile of instruments by day ([`TILE`]), and the days' totals a scan
/// writes, from the scan's first day.
struct Tile<'a> {
    base: Box<[[u8; TILE]; FACT_DAYS]>,
    closes: Box<[[f64; TILE]; FACT_DAYS]>,
    /// The Entry score of a cell whose byte is Candidate.
    scores: Box<[[f64; TILE]; FACT_DAYS]>,
    /// Per day, the instruments of the tile whose byte is Candidate, and of those, the ones
    /// whose Exit is NULL (a candidate's `exit_known`).
    candidate: [u64; FACT_DAYS],
    exit_null: [u64; FACT_DAYS],
    irregular: &'a mut [bool],
    failed: &'a mut [bool],
    not_qualified: &'a mut [[u32; QUALIFICATIONS.len()]],
}

impl Tile<'_> {
    /// The decision byte of a qualified instrument with a row and a known or NULL Exit by a
    /// set's Filter and Entry.
    #[inline]
    fn decided(&mut self, d: usize, t: usize, exit_known: bool, decided: Decided) -> u8 {
        match decided {
            Decided::Base(outcome) => outcome,
            Decided::Score(outcome, score) => {
                self.scores[d][t] = score;
                let candidate = outcome == Outcome::Candidate as u8;
                self.candidate[d] |= u64::from(candidate) << t;
                self.exit_null[d] |= u64::from(candidate & !exit_known) << t;
                outcome
            }
            Decided::Failed(outcome) => {
                self.failed[d] = true;
                outcome
            }
            Decided::Irregular => {
                self.irregular[d] = true;
                0
            }
        }
    }

    /// Any cell but a qualified instrument with a row and a known Exit (and, when the fast
    /// path decides the Entry, a known score within 0..=1).
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn other<T: DayThreshold>(
        &mut self,
        d: usize,
        t: usize,
        qualification: u8,
        observed: bool,
        exit_reason: u8,
        exit_value: f64,
        close: f64,
        cells: Option<&SetCells<'_, T>>,
    ) {
        let member = qualification == QUALIFIED;
        self.closes[d][t] = NO_CLOSE;
        if !observed {
            self.base[d][t] = if member { PRICE_ROW_MISSING } else { 0 };
            return;
        }
        // Exit is read for every qualified, held or pending instrument with a row. A
        // qualified instrument whose Exit could not be computed is skipped on the day (the
        // day loop decides a held one's Exit again).
        let exit = match CLASS[usize::from(exit_reason)] {
            KNOWN => exit_value.is_finite().then_some(Some(exit_value != 0.0)),
            NULL => Some(None),
            FAILED if member => {
                self.failed[d] = true;
                self.base[d][t] = Outcome::ExitInputUnavailable as u8;
                return;
            }
            FAILED => Some(None),
            _ => None,
        };
        let Some(exit) = exit else {
            self.irregular[d] = true;
            self.base[d][t] = 0;
            return;
        };
        if !member {
            self.base[d][t] = Outcome::NotQualified as u8;
            self.not_qualified[d][usize::from(qualification)] += 1;
            return;
        }
        self.closes[d][t] = if close > 0.0 && close < f64::INFINITY {
            close
        } else {
            f64::INFINITY
        };
        let exits_now = exit == Some(true);
        self.base[d][t] = match cells {
            None => match exit {
                None => MEMBER_EXIT_NULL,
                Some(false) => MEMBER_EXIT_FALSE,
                Some(true) => MEMBER_EXIT_TRUE,
            },
            Some(cells) => self.decided(d, t, exit.is_some(), cells.decide(d, exits_now)),
        };
    }
}

/// How many instruments ahead a scan asks for the lanes' cache lines.
const PREFETCH: usize = 4;

/// Asks for the cache lines of `cells` (a hint; no effect on the result).
#[inline(always)]
pub(crate) fn prefetch<T>(cells: &[T]) {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        let bytes = size_of_val(cells);
        let start = cells.as_ptr().cast::<i8>();
        let mut offset = 0;
        // SAFETY: SSE is part of x86_64, and a prefetch reads nothing and never faults.
        unsafe {
            while offset < bytes {
                _mm_prefetch::<_MM_HINT_T0>(start.wrapping_add(offset));
                offset += 64;
            }
            // The last line, when the cells do not start on a line.
            if bytes > 0 {
                _mm_prefetch::<_MM_HINT_T0>(start.wrapping_add(bytes - 1));
            }
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = cells;
}

/// One instrument's cells of a scan's days, each sliced to the number of days.
struct Lanes<'a> {
    qualified: &'a [u8],
    exit_values: &'a [[u8; 8]],
    exit_reasons: &'a [u8],
    entry_values: &'a [[u8; 8]],
    entry_reasons: &'a [u8],
    prices: &'a [f64],
    /// The days with a row, as a mask.
    observed: u64,
}

/// One branch-free pass over an instrument's days: writes the common cell's byte, close
/// and (`ENTRY`: a set without a Filter, whose byte is decided here) score into column `t`
/// of the tile. Returns the days the instrument is qualified, the days of the common cell,
/// and the days it is a candidate, as masks.
#[inline(always)]
fn classify<const ENTRY: bool, T: DayThreshold>(
    lanes: &Lanes<'_>,
    t: usize,
    threshold: T,
    tile: &mut Tile<'_>,
) -> (u64, u64, u64) {
    let len = lanes.qualified.len();
    let (exit_values, exit_reasons) = (&lanes.exit_values[..len], &lanes.exit_reasons[..len]);
    let (entry_values, entry_reasons) = (&lanes.entry_values[..len], &lanes.entry_reasons[..len]);
    let prices = &lanes.prices[..len];
    let (base, closes, scores) = (
        &mut tile.base[..len],
        &mut tile.closes[..len],
        &mut tile.scores[..len],
    );
    let (mut member, mut common, mut candidates) = (0u64, 0u64, 0u64);
    for d in 0..len {
        let qualification = lanes.qualified[d] == QUALIFIED;
        member |= u64::from(qualification) << d;
        let exit = u64::from_le_bytes(exit_values[d]);
        // Finite: an exponent that is not all ones.
        let finite = exit & EXPONENT != EXPONENT;
        let mut is_common =
            qualification & (lanes.observed >> d & 1 != 0) & (exit_reasons[d] == 0) & finite;
        let exits_now = exit << 1 != 0;
        base[d][t] = if ENTRY {
            let score = f64::from_le_bytes(entry_values[d]);
            let bits = score.to_bits();
            // Within 0..=1 (-0.0 included): a NaN or a negative number is above 1.0's
            // bits as an unsigned integer.
            is_common &= (entry_reasons[d] == 0) & ((bits <= ONE) | (bits == NEG_ZERO));
            let reached = score >= threshold.at(d);
            candidates |= u64::from(is_common & reached & !exits_now) << d;
            scores[d][t] = score;
            let byte = if exits_now {
                Outcome::ExitConditionMatched as u8
            } else {
                Outcome::Candidate as u8
            };
            if reached {
                byte
            } else {
                Outcome::EntryBelowThreshold as u8
            }
        } else {
            MEMBER_EXIT_FALSE | u8::from(exits_now)
        };
        common |= u64::from(is_common) << d;
        // Above 0.0 and below infinity: as an integer, 1 ..= the largest finite.
        let close = prices[d];
        let valid = close.to_bits().wrapping_sub(1) < EXPONENT - 1;
        let close = if valid { close } else { f64::INFINITY };
        closes[d][t] = if is_common { close } else { NO_CLOSE };
    }
    (member, common, candidates)
}

/// Writes the facts of the block's days `first..first + len` (at most [`FACT_DAYS`]),
/// instrument by instrument, into every cell of `out`'s rows. Without `set`, a qualified
/// instrument with a row and a known or NULL Exit gets [`MEMBER_EXIT_NULL`],
/// [`MEMBER_EXIT_FALSE`] or [`MEMBER_EXIT_TRUE`] for a set to decide.
///
/// Per instrument, the common cell (a qualified instrument with a row and a known Exit and,
/// for a set without a Filter, a known score within 0..=1) is classified for all the days
/// in one branch-free pass; only the other cells are decided one by one.
fn scan(first: usize, len: usize, inputs: &Inputs<'_>, set: Option<&SetRoles<'_>>, out: Out<'_>) {
    match set.map_or(Thresholds::One(0.0), |set| set.thresholds.run(first, len)) {
        Thresholds::One(value) => scan_with(first, len, inputs, set, out, value),
        Thresholds::Days(days) => scan_with(first, len, inputs, set, out, days),
    }
}

/// [`scan`] for a threshold read as `T`.
fn scan_with<T: DayThreshold>(
    first: usize,
    len: usize,
    inputs: &Inputs<'_>,
    set: Option<&SetRoles<'_>>,
    out: Out<'_>,
    threshold: T,
) {
    let n = inputs.instruments;
    let Out {
        base,
        closes,
        totals,
        totals_from: at_day,
        candidates,
    } = out;
    let Totals {
        highest,
        any_member,
        any_observed,
        irregular,
        failed,
        not_qualified,
    } = totals;
    let highest = &mut highest[at_day..at_day + len];
    let mut tile = Tile {
        base: Box::new([[0; TILE]; FACT_DAYS]),
        closes: Box::new([[0.0; TILE]; FACT_DAYS]),
        scores: Box::new([[0.0; TILE]; FACT_DAYS]),
        candidate: [0; FACT_DAYS],
        exit_null: [0; FACT_DAYS],
        irregular: &mut irregular[at_day..at_day + len],
        failed: &mut failed[at_day..at_day + len],
        not_qualified: &mut not_qualified[at_day..at_day + len],
    };
    let spans = inputs.prices.spans(first..first + len);
    // Per day of the instrument at hand: its close.
    let mut prices = [0.0; FACT_DAYS];
    // The days with a qualified instrument, and with a row, as masks.
    let (mut members_mask, mut rows_mask) = (0u64, 0u64);
    // Whether the common cell's byte is decided here (a set without a Filter), or by the
    // set's cells one by one (a set with a Filter).
    let entry_here = set.is_some_and(|set| set.filter.is_none());
    let decide_each = set.is_some_and(|set| set.filter.is_some());
    for from in (0..n).step_by(TILE) {
        let width = TILE.min(n - from);
        tile.candidate = [0; FACT_DAYS];
        tile.exit_null = [0; FACT_DAYS];
        for (t, i) in (from..from + width).enumerate() {
            // The lanes are far apart (one block's days each): their lines are asked for a
            // few instruments ahead so that the reads do not wait on each one in turn.
            if i + PREFETCH < n {
                let ahead = i + PREFETCH;
                inputs.prices.prefetch(ahead, &spans);
                prefetch(&inputs.qualified[ahead * inputs.block_days + first..][..len]);
                let (values, reasons) = inputs.exit.lane(ahead, first, len).cells();
                prefetch(values);
                prefetch(reasons);
                if let Some(set) = set {
                    set.prefetch(ahead, first, len);
                }
            }
            let qualified = &inputs.qualified[i * inputs.block_days + first..][..len];
            let (exit_values, exit_reasons) = inputs.exit.lane(i, first, len).cells();
            let cells = set.map(|set| SetCells::of(set, i, first, len, threshold));
            let observed = inputs.prices.closes(i, first, &spans, &mut prices);
            rows_mask |= observed;
            let (entry_values, entry_reasons) = match &cells {
                Some(cells) => cells.entry,
                None => (exit_values, exit_reasons),
            };
            // One branch-free pass over the days ([`classify`]), every lane sliced to `len`
            // first so that it runs without bounds checks. The days of the other cells are
            // kept as a mask.
            let (qualified, exit_values, exit_reasons) =
                (&qualified[..len], &exit_values[..len], &exit_reasons[..len]);
            let (entry_values, entry_reasons, prices) =
                (&entry_values[..len], &entry_reasons[..len], &prices[..len]);
            let lanes = Lanes {
                qualified,
                exit_values,
                exit_reasons,
                entry_values,
                entry_reasons,
                prices,
                observed,
            };
            let (member, common, mut candidate) = if entry_here {
                classify::<true, T>(&lanes, t % TILE, threshold, &mut tile)
            } else {
                classify::<false, T>(&lanes, t % TILE, threshold, &mut tile)
            };
            while candidate != 0 {
                let d = candidate.trailing_zeros() as usize;
                candidate &= candidate - 1;
                tile.candidate[d] |= 1 << t;
            }
            members_mask |= member;
            if decide_each && let Some(cells) = &cells {
                for d in 0..len {
                    if common >> d & 1 != 0 {
                        let exits_now = tile.base[d][t] == MEMBER_EXIT_TRUE;
                        let decided = cells.decide(d, exits_now);
                        tile.base[d][t] = tile.decided(d, t, true, decided);
                    }
                }
            }
            let mut others = !common & ((1u64 << len) - 1);
            while others != 0 {
                let d = others.trailing_zeros() as usize;
                others &= others - 1;
                tile.other(
                    d,
                    t,
                    qualified[d],
                    observed >> d & 1 != 0,
                    exit_reasons[d],
                    f64::from_le_bytes(exit_values[d]),
                    prices[d],
                    cells.as_ref(),
                );
            }
        }
        for d in 0..len {
            let row = d * n + from..d * n + from + width;
            let (bytes, kept) = (&tile.base[d][..width], &tile.closes[d][..width]);
            base[row.clone()].copy_from_slice(bytes);
            closes[row].copy_from_slice(kept);
            // A cell that is not a qualified instrument with a row and a known or NULL Exit
            // has NO_CLOSE.
            highest[d] = kept
                .iter()
                .fold(highest[d], |h, c| if *c > h { *c } else { h });
            let (mut candidate, null) = (tile.candidate[d], tile.exit_null[d]);
            while candidate != 0 {
                let t = candidate.trailing_zeros() as usize;
                candidate &= candidate - 1;
                candidates[d].push(purchase_key(
                    tile.scores[d][t],
                    from + t,
                    null >> t & 1 == 0,
                ));
            }
        }
    }
    for d in 0..len {
        any_member[at_day + d] |= members_mask >> d & 1 != 0;
        any_observed[at_day + d] |= rows_mask >> d & 1 != 0;
    }
}

/// Counts of decision bytes by outcome (the [`crate::area::HELD`] bit cleared; index 0 = no
/// row), kept in four tables so that equal bytes in a row do not wait on each other.
pub(crate) struct OutcomeCounts {
    tables: Box<[[u64; 128]; 4]>,
}

impl OutcomeCounts {
    pub(crate) fn new() -> OutcomeCounts {
        OutcomeCounts {
            tables: Box::new([[0; 128]; 4]),
        }
    }

    /// Counts every byte of `decided`.
    pub(crate) fn add_row(&mut self, decided: &[u8]) {
        let tables = &mut *self.tables;
        let (quads, rest) = decided.as_chunks::<4>();
        for quad in quads {
            for (table, byte) in tables.iter_mut().zip(quad) {
                table[usize::from(byte & 0x7F)] += 1;
            }
        }
        for byte in rest {
            tables[0][usize::from(byte & 0x7F)] += 1;
        }
    }

    /// A counted byte became `to` (taken from a table that counted it).
    #[inline]
    pub(crate) fn change(&mut self, from: u8, to: u8) {
        let (from, to) = (usize::from(from & 0x7F), usize::from(to & 0x7F));
        let table = self
            .tables
            .iter_mut()
            .find(|table| table[from] > 0)
            .expect("the byte was counted");
        table[from] -= 1;
        table[to] += 1;
    }

    /// The counts by outcome byte.
    pub(crate) fn totals(&self) -> [u64; 128] {
        let mut out = [0u64; 128];
        for table in self.tables.iter() {
            for (total, count) in out.iter_mut().zip(table) {
                *total += count;
            }
        }
        out
    }
}

/// A day's decision row from its facts, in one pass over the row: `base` copied into
/// `decided`, the qualified instruments whose lot at the close is beyond the cash (`bounds`
/// = [`qrp_engine::Engine::affordability_bounds`], when the cash may not buy every lot)
/// marked INSUFFICIENT_CURRENT_CASH (unless the Filter does not hold), and every byte counted into `counts`. Returns whether
/// a close is within float error of the cash, so that the caller checks those exactly
/// ([`unsure`]).
pub(crate) fn decision_row(
    decided: &mut [u8],
    base: &[u8],
    closes: &[f64],
    bounds: Option<(f64, f64, f64)>,
    counts: &mut OutcomeCounts,
) -> bool {
    let Some((lot, below, above)) = bounds else {
        decided.copy_from_slice(base);
        counts.add_row(decided);
        return false;
    };
    let tables = &mut *counts.tables;
    let mut unsure = false;
    let mut one = |out: &mut u8, byte: u8, close: f64, table: &mut [u64; 128]| {
        let cost = close * lot;
        let beyond = cost > above;
        // A Filter that does not hold stays FILTER_NOT_MATCHED: the cash is told only of an
        // instrument the Filter lets through.
        let byte = if beyond && byte & 0x7F != Outcome::FilterNotMatched as u8 {
            Outcome::InsufficientCurrentCash as u8
        } else {
            byte
        };
        *out = byte;
        table[usize::from(byte & 0x7F)] += 1;
        // A NaN cost is unsure too: the exact check decides it.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        let within = !(cost < below);
        unsure |= !beyond & within;
    };
    let (decided, closes) = (&mut decided[..base.len()], &closes[..base.len()]);
    let (out, out_rest) = decided.as_chunks_mut::<4>();
    let (bytes, bytes_rest) = base.as_chunks::<4>();
    let (kept, kept_rest) = closes.as_chunks::<4>();
    for ((out, bytes), kept) in out.iter_mut().zip(bytes).zip(kept) {
        for (t, table) in tables.iter_mut().enumerate() {
            one(&mut out[t], bytes[t], kept[t], table);
        }
    }
    for ((out, byte), close) in out_rest.iter_mut().zip(bytes_rest).zip(kept_rest) {
        one(out, *byte, *close, &mut tables[0]);
    }
    unsure
}

/// The positions of the closes [`decision_row`] could not decide.
pub(crate) fn unsure(closes: &[f64], bounds: (f64, f64, f64)) -> impl Iterator<Item = usize> + '_ {
    let (lot, below, above) = bounds;
    closes.iter().enumerate().filter_map(move |(i, close)| {
        let cost = close * lot;
        // As in decision_row, a NaN cost is unsure.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        let within = !(cost > above) && !(cost < below);
        within.then_some(i)
    })
}

/// The groups of a block, built in order on this thread and on the job's extra lanes, at
/// most [`AHEAD`] groups ahead of the one the day loop takes.
pub(crate) struct Pipeline<'a> {
    groups: usize,
    build: &'a (dyn Fn(usize, &mut Group) + Sync),
    state: Mutex<PipeState>,
    changed: Condvar,
    stopped: AtomicBool,
    /// The time spent building, and the groups built (for `QRP_PROFILE`).
    nanos: AtomicU64,
}

struct PipeState {
    /// The next group to build.
    next: usize,
    /// The groups the day loop has taken.
    taken: usize,
    done: Vec<Option<Group>>,
    /// Groups given back, for reuse.
    pool: Vec<Group>,
}

impl<'a> Pipeline<'a> {
    /// The pipeline of `groups` groups; `build(g, group)` builds group `g` into `group`.
    pub(crate) fn new(groups: usize, build: &'a (dyn Fn(usize, &mut Group) + Sync)) -> Self {
        Pipeline {
            groups,
            build,
            state: Mutex::new(PipeState {
                next: 0,
                taken: 0,
                done: (0..groups).map(|_| None).collect(),
                pool: Vec::new(),
            }),
            changed: Condvar::new(),
            stopped: AtomicBool::new(false),
            nanos: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PipeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for a change, with this thread's safe point.
    fn wait<'g>(&'g self, state: MutexGuard<'g, PipeState>) -> MutexGuard<'g, PipeState> {
        let state = self
            .changed
            .wait_timeout(state, WAIT)
            .unwrap_or_else(|e| e.into_inner())
            .0;
        drop(state);
        schedule::checkpoint();
        self.lock()
    }

    fn run(&self, g: usize, mut group: Group) -> Group {
        let started = qrp_data::profile::start();
        (self.build)(g, &mut group);
        if let Some(started) = started {
            self.nanos
                .fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        group
    }

    /// An extra lane's work: the next group not taken, while it is within [`AHEAD`] of the
    /// day loop, until none is left or the pipeline stops.
    pub(crate) fn work(&self) {
        loop {
            // A safe point before taking a group, so that a paused lane holds none.
            schedule::checkpoint();
            let mut state = self.lock();
            let (g, group) = loop {
                if self.stopped.load(Ordering::Acquire) || state.next >= self.groups {
                    return;
                }
                if state.next < state.taken + AHEAD {
                    let g = state.next;
                    state.next += 1;
                    break (g, state.pool.pop().unwrap_or_default());
                }
                state = self.wait(state);
            };
            drop(state);
            let group = self.run(g, group);
            self.lock().done[g] = Some(group);
            self.changed.notify_all();
        }
    }

    /// Group `g` (taken in order), built here when no lane has started it.
    pub(crate) fn take(&self, g: usize) -> Group {
        let mut state = self.lock();
        loop {
            if let Some(group) = state.done[g].take() {
                state.taken = g + 1;
                drop(state);
                self.changed.notify_all();
                return group;
            }
            if state.next == g {
                state.next += 1;
                state.taken = g + 1;
                let group = state.pool.pop().unwrap_or_default();
                drop(state);
                self.changed.notify_all();
                return self.run(g, group);
            }
            state = self.wait(state);
        }
    }

    /// The day loop is done with `group`.
    pub(crate) fn give_back(&self, group: Group) {
        self.lock().pool.push(group);
    }

    /// No more groups are built (the lanes return).
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.changed.notify_all();
    }

    /// The time spent building groups.
    pub(crate) fn built(&self) -> std::time::Duration {
        std::time::Duration::from_nanos(self.nanos.load(Ordering::Relaxed))
    }
}

/// The groups of `block_days` days.
pub(crate) fn groups(block_days: usize) -> impl Iterator<Item = Range<usize>> {
    (0..block_days)
        .step_by(FACT_DAYS)
        .map(move |first| first..(first + FACT_DAYS).min(block_days))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run by Miri too (scripts/check-memory.sh): the hint stays inside the cells' lines.
    #[test]
    fn miri_a_prefetch_of_any_cells_reads_nothing() {
        prefetch::<f64>(&[]);
        prefetch(&[1u8]);
        prefetch(&[0.5f64; 37]);
        let cells = vec![7u32; 1000];
        prefetch(&cells[3..]);
        assert_eq!(cells[999], 7);
    }

    /// A deterministic pseudo-random sequence.
    fn noise(seed: u64) -> impl FnMut() -> u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    /// The row as the day loop made it before [`decision_row`]: copied, marked, then
    /// counted, each in its own pass.
    fn by_passes(
        base: &[u8],
        closes: &[f64],
        bounds: Option<(f64, f64, f64)>,
    ) -> (Vec<u8>, bool, [u64; 128]) {
        let mut decided = base.to_vec();
        let mut unsure = false;
        if let Some((lot, below, above)) = bounds {
            for (byte, close) in decided.iter_mut().zip(closes) {
                let cost = close * lot;
                let beyond = cost > above;
                if beyond && *byte & 0x7F != Outcome::FilterNotMatched as u8 {
                    *byte = Outcome::InsufficientCurrentCash as u8;
                }
                #[allow(clippy::neg_cmp_op_on_partial_ord)]
                let within = !(cost < below);
                unsure |= !beyond & within;
            }
        }
        let mut counts = [0u64; 128];
        for byte in &decided {
            counts[usize::from(byte & 0x7F)] += 1;
        }
        (decided, unsure, counts)
    }

    #[test]
    fn a_changed_byte_counted_in_another_table_keeps_the_totals() {
        let mut counts = OutcomeCounts::new();
        // The second byte is counted in the second table; changing it takes it from the first.
        counts.add_row(&[3, 5, 3]);
        counts.change(5, 9);
        counts.change(3, 9);
        let totals = counts.totals();
        assert_eq!((totals[3], totals[5], totals[9]), (1, 0, 2));
        assert_eq!(totals.iter().sum::<u64>(), 3);
    }

    #[test]
    fn decision_row_is_the_row_marked_and_counted() {
        let mut next = noise(7);
        let specials = [
            NO_CLOSE,
            f64::INFINITY,
            f64::NAN,
            0.0,
            100.0,
            100.0 * (1.0 + 1e-9),
            100.0 * (1.0 - 1e-9),
        ];
        for len in [0, 1, 3, 4, 5, 63, 64, 65, 4400] {
            for bounds in [
                None,
                Some((100.0, 9_999.99, 10_000.01)),
                Some((1.0, 0.0, 0.0)),
            ] {
                let base: Vec<u8> = (0..len).map(|_| (next() % 14) as u8).collect();
                let closes: Vec<f64> = (0..len)
                    .map(|_| match next() % 4 {
                        0 => specials[(next() % specials.len() as u64) as usize],
                        _ => (next() % 20_000) as f64 / 100.0,
                    })
                    .collect();
                let (want, want_unsure, want_counts) = by_passes(&base, &closes, bounds);
                let mut decided = vec![0xEE; len];
                let mut counts = OutcomeCounts::new();
                let unsure = decision_row(&mut decided, &base, &closes, bounds, &mut counts);
                assert_eq!(decided, want, "len {len} bounds {bounds:?}");
                assert_eq!(unsure, want_unsure, "len {len} bounds {bounds:?}");
                assert_eq!(counts.totals(), want_counts, "len {len} bounds {bounds:?}");
                let mut added = OutcomeCounts::new();
                added.add_row(&want);
                assert_eq!(added.totals(), want_counts);
            }
        }
        let mut counts = OutcomeCounts::new();
        counts.add_row(&[1, 1, 2]);
        counts.change(1, 0x80 | 3);
        let totals = counts.totals();
        assert_eq!((totals[1], totals[2], totals[3]), (1, 1, 1));
    }

    #[test]
    fn purchase_keys_order_by_score_then_instrument() {
        let mut next = noise(11);
        let scores = [0.0, -0.0, 0.4, 0.5, 1.0, 0.75, 0.4000000000000001];
        // Candidates in instrument order, as the builds push them.
        let candidates: Vec<(f64, usize, bool)> = (0..500)
            .map(|i| {
                let score = if next().is_multiple_of(3) {
                    scores[(next() % scores.len() as u64) as usize]
                } else {
                    (next() % 1_000_001) as f64 / 1e6
                };
                (score, i * 3, next().is_multiple_of(2))
            })
            .collect();
        let mut want = candidates.clone();
        want.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut keys: Vec<u128> = candidates
            .iter()
            .map(|&(score, i, known)| purchase_key(score, i, known))
            .collect();
        keys.sort_unstable();
        let mut group = Group {
            candidates: vec![keys.clone()],
            buys: vec![Vec::new()],
            ..Group::default()
        };
        group.sort_candidates();
        let got: Vec<(usize, bool)> = group.buys[0]
            .iter()
            .map(|b| ((b & !EXIT_KNOWN) as usize, b & EXIT_KNOWN != 0))
            .collect();
        let want: Vec<(usize, bool)> = want.iter().map(|&(_, i, known)| (i, known)).collect();
        assert_eq!(got, want);
    }
}
