//! The state that the evaluator carries from one time window to the next
//! (docs/spec/dsl.md §7). A window is evaluated from the state at its first day and the
//! window's own rows, and gives the same values as one evaluation over the whole grid.
//!
//! Per-instrument (per-lane) stateful functions carry a state of their own type. Pointwise
//! functions carry nothing, and cross-sectional functions (`rank`, the aggregations,
//! `group_*`) are computed day by day, so they are local to a window. The states are plain
//! data (serializable). The derived store keeps the prefix functions' and `month_start`'s
//! states at fixed days to resume from; a [`History`] is not stored (docs/spec/data.md
//! §4.8).

use serde::{Deserialize, Serialize};

use crate::reason::Reason;

/// The state of one stateful node on one lane after the grid days it has seen.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum NodeState {
    /// `lag(x, n)`: the last `n` cells of `x`.
    Lag(History),
    /// `difference(x, n)`: the last `n` cells of `x`.
    Difference(History),
    /// `pct_change(x, n)`: the last `n` cells of `x`.
    PctChange(History),
    /// `rolling_*(x, n)`: the last `n - 1` cells of `x`.
    Rolling(History),
    /// `rci(x, n)`: the last `n - 1` cells of `x`.
    Rci(History),
    /// `wilder_mean(x, period, start=)`.
    Wilder(WilderState),
    /// `ema(x, span, start=)`: the same recursive mean as `wilder_mean`, with another
    /// smoothing factor.
    Ema(WilderState),
    /// `cumulative_max(x, start=)`.
    CumulativeMax(CumulativeMaxState),
    /// `cumulative_sum(x, start=)`.
    CumulativeSum(CumulativeSumState),
    /// `bars_since(x, start=)`.
    BarsSince(BarsSinceState),
    /// `value_when(condition, x, start=)`.
    ValueWhen(ValueWhenState),
    /// `value_when(condition, x, start=, nth=n)` for `n` of 2 or more.
    ValueWhenNth(ValueWhenNthState),
    Since(SinceState),
    /// `month_start(x)`.
    MonthStart(MonthStartState),
}

/// The input of a function over a fixed number of past observations: the observations seen
/// so far (the grid days whose input is not missing data, docs/spec/dsl.md §6) and the
/// newest of them, oldest first (as many as the function looks back, or all of them when
/// fewer were seen).
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct History {
    /// A count of grid days, which fit a `u32` (kept as small as `start` beside it).
    pub seen: u32,
    pub values: Cells<f64>,
    pub reasons: Cells<Option<Reason>>,
    /// One more than the grid day of the oldest of them when they are consecutive grid
    /// days; 0 when a day is missing between them (or there are none). With `seen`, it
    /// takes 8 bytes, so that a lane's state stays within the allocator's small blocks
    /// ([`History::start`]).
    start: u32,
}

impl History {
    /// The grid day of the oldest observation when they are consecutive grid days.
    pub fn start(&self) -> Option<u32> {
        self.start.checked_sub(1)
    }

    pub fn set_start(&mut self, start: Option<u32>) {
        self.start = start.map_or(0, |s| s + 1);
    }

    /// Makes this history the one after a window: `after` holds what the window wrote (the
    /// observations seen, the start, and the window's own newest observations, at most
    /// `need`), and the newest of this history's cells fill it up to `need` in front of
    /// them. Only the window's cells are written: the history is kept once, not once for
    /// the window before and once for the window after.
    pub fn follow(&mut self, after: &History, need: usize) {
        let keep = need
            .saturating_sub(after.values.len())
            .min(self.values.len());
        self.values.keep_last(keep);
        self.reasons.keep_last(keep);
        // Room for `need` cells and no more (a buffer that grows window by window would
        // hold up to twice that).
        self.values.reserve_up_to(need);
        self.reasons.reserve_up_to(need);
        self.values.extend_from_slice(&after.values);
        self.reasons.extend_from_slice(&after.reasons);
        self.seen = after.seen;
        self.start = after.start;
    }
}

/// How many cells [`Cells`] keeps in place.
const INLINE: usize = 4;

/// The cells of a [`History`]: up to [`INLINE`] of them in place, so that the short
/// histories of most functions lie with the rest of the lane's states (no allocation of
/// their own), and more on the heap.
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "Vec<T>", into = "Vec<T>")]
pub struct Cells<T: Copy + Default> {
    /// The number of cells in `inline`; unused when the cells are in `heap`.
    len: usize,
    inline: [T; INLINE],
    /// Every cell when there are more than [`INLINE`].
    heap: Vec<T>,
}

impl<T: Copy + Default> Default for Cells<T> {
    fn default() -> Self {
        Cells {
            len: 0,
            inline: [T::default(); INLINE],
            heap: Vec::new(),
        }
    }
}

impl<T: Copy + Default> Cells<T> {
    pub fn as_slice(&self) -> &[T] {
        if self.heap.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.heap
        }
    }

    /// Removes every cell (a heap keeps its capacity).
    pub fn clear(&mut self) {
        self.len = 0;
        self.heap.clear();
    }

    pub fn push(&mut self, cell: T) {
        self.extend_from_slice(&[cell]);
    }

    /// Makes room for `cells` cells in all, exactly, when they do not fit in place and the
    /// heap is smaller.
    pub fn reserve_up_to(&mut self, cells: usize) {
        if cells > INLINE && self.heap.capacity() < cells {
            let held = self.heap.len();
            self.heap.reserve_exact(cells - held);
        }
    }

    /// Removes every cell but the last `keep` (all of them when there are fewer).
    pub fn keep_last(&mut self, keep: usize) {
        if self.heap.is_empty() {
            let drop = self.len.saturating_sub(keep);
            self.inline.copy_within(drop..self.len, 0);
            self.len -= drop;
        } else {
            let drop = self.heap.len().saturating_sub(keep);
            self.heap.drain(..drop);
        }
    }

    pub fn extend_from_slice(&mut self, cells: &[T]) {
        if self.heap.is_empty() && self.len + cells.len() <= INLINE {
            self.inline[self.len..self.len + cells.len()].copy_from_slice(cells);
            self.len += cells.len();
            return;
        }
        if self.heap.is_empty() {
            self.heap.extend_from_slice(&self.inline[..self.len]);
            self.len = 0;
        }
        self.heap.extend_from_slice(cells);
    }
}

impl<T: Copy + Default> std::ops::Deref for Cells<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T: Copy + Default + PartialEq> PartialEq for Cells<T> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Copy + Default + std::fmt::Debug> std::fmt::Debug for Cells<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_slice().fmt(f)
    }
}

impl<T: Copy + Default> From<Vec<T>> for Cells<T> {
    fn from(cells: Vec<T>) -> Self {
        let mut out = Cells::default();
        out.extend_from_slice(&cells);
        out
    }
}

impl<T: Copy + Default> From<Cells<T>> for Vec<T> {
    fn from(cells: Cells<T>) -> Self {
        cells.as_slice().to_vec()
    }
}

/// `wilder_mean` and `ema`: the known observations from `start`, their sum until the seed,
/// and the mean (NaN before the seed). A prefix function skips a day whose input is unknown
/// (docs/spec/dsl.md §6): its state carries nothing of it.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct WilderState {
    pub count: u64,
    pub total: f64,
    pub mean: f64,
}

impl Default for WilderState {
    fn default() -> Self {
        WilderState {
            count: 0,
            total: 0.0,
            mean: f64::NAN,
        }
    }
}

/// `cumulative_max`: the largest known observation from `start` (NaN when none).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct CumulativeMaxState {
    pub max: f64,
}

impl Default for CumulativeMaxState {
    fn default() -> Self {
        CumulativeMaxState { max: f64::NAN }
    }
}

/// `cumulative_sum`: the sum of the known observations from `start` (0 before the first).
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct CumulativeSumState {
    pub total: f64,
}

/// `bars_since`: the observations since the newest known non-zero one from `start`
/// (`None` before the first).
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct BarsSinceState {
    pub since_event: Option<u64>,
}

/// `value_when`: the cell of `x` (value and reason) on the newest day from `start` whose
/// condition was true (`None` before the first).
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct ValueWhenState {
    pub event: Option<(f64, Option<Reason>)>,
}

/// `value_when(…, nth=n)`: the cells of `x` (value and reason) on the newest `n` days from
/// `start` whose condition was true, the newest first (fewer before `n` events).
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct ValueWhenNthState {
    pub events: Vec<(f64, Option<Reason>)>,
}

/// `min_since` / `max_since` / `mean_since`: the observations of `x` from the newest day (from
/// `start`) whose condition was true, through the day seen (`None` before the first such day).
/// `unknown` is the reason of the first unknown cell of the segment (an unknown `x`, or an
/// unknown condition after the event): the segment's value is unknown from there until the next
/// event.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct SinceState {
    pub segment: Option<Segment>,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Segment {
    pub count: u64,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    pub unknown: Option<Reason>,
}

/// `month_start`: the calendar month ([`qrp_data::Date::month`]) of the newest grid day
/// seen, the value of that month (the cell of the day before its first day), and the newest
/// cell seen. A cell is a value and its reason.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct MonthStartState {
    pub month: Option<i32>,
    pub current: (f64, Option<Reason>),
    pub last: Option<(f64, Option<Reason>)>,
}

impl Default for MonthStartState {
    fn default() -> Self {
        MonthStartState {
            month: None,
            current: (f64::NAN, Some(Reason::IncompleteWindow)),
            last: None,
        }
    }
}

/// What one instrument's reads carry from one window to the next, independent of the
/// expression's nodes.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct InstrumentState {
    /// `adj_*`: the product of the instrument's `adjustment_factor` rows dated before the
    /// window, in date order (1 when none; a NULL factor counts as 1).
    pub factor_product: f64,
    /// The `sector33` key: the code of the `classification` row in effect before the window
    /// (`None` without a row; `Some(None)` for a row without a code).
    pub group_key: Option<Option<String>>,
    /// `topix100`: whether the `classification` row in effect before the window is TOPIX
    /// Core30 or Large70 (`None` without a row; `Some(None)` for a row without a size
    /// category).
    pub topix100: Option<Option<bool>>,
    /// `loanable`: whether the `classification` row in effect before the window is 貸借
    /// (`None` without a row; `Some(None)` for a row without a margin classification).
    #[serde(default)]
    pub loanable: Option<Option<bool>>,
    /// `market_code`: the market division code of the `classification` row in effect before
    /// the window (`None` without a row; `Some(None)` for a row without a usable code).
    #[serde(default)]
    pub market_code: Option<Option<f64>>,
    /// `sector_code` and the `sector_*` fields of `short_ratio`: the 33-sector code (as a
    /// number) of the `classification` row in effect before the window (`None` without a
    /// row; `Some(None)` for a row without a usable code).
    #[serde(default)]
    pub sector_code: Option<Option<f64>>,
    /// Whether the instrument has a `classification` row before the window (the population
    /// of a non-primary `sector33` input).
    pub classified: bool,
    /// `fins` fields: the numbers of the `fins` row in effect before the window (`None`
    /// without a row).
    #[serde(default, with = "fins_numbers")]
    pub fins: Option<FinsNumbers>,
    /// `last_period`: the quarter (1 to 4) of the results of that `fins` row.
    #[serde(default)]
    pub fins_period: Option<u8>,
    /// `margin_*` fields: the `margin_interest` row published last before the window (the
    /// day its balance is of, then its numbers; `None` without a row).
    #[serde(default)]
    pub margin: Option<MarginNumbers>,
    /// `alert_*` fields: the `margin_alert` row published last before the window (`None`
    /// without a row).
    #[serde(default)]
    pub alert: Option<AlertRow>,
    /// `short_pos_*` fields: the short positions public by the reports published before the
    /// window (`None` without a report).
    #[serde(default)]
    pub short_positions: Option<ShortPositionsHeld>,
}

/// The short positions of an instrument public at a day, by the reports published by then.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct ShortPositionsHeld {
    /// The day the latest report was published.
    pub published: i32,
    /// Per reporter ([`qrp_data::short_reporter`]) whose report published last tells a
    /// ratio of [`qrp_data::SHORT_POSITION_PUBLIC_FROM`] or more: that ratio and the
    /// shares it tells; by reporter.
    pub reporters: Vec<(u64, f64, Option<f64>)>,
}

impl ShortPositionsHeld {
    /// The same after a report published on `published`: the reporter holds what it tells,
    /// or nothing public below [`qrp_data::SHORT_POSITION_PUBLIC_FROM`]. A report that
    /// tells no ratio changes no position.
    pub fn told(&mut self, published: i32, reporter: u64, ratio: Option<f64>, shares: Option<f64>) {
        self.published = published;
        let Some(ratio) = ratio else {
            return;
        };
        let at = self
            .reporters
            .binary_search_by_key(&reporter, |(key, _, _)| *key);
        let public = ratio >= qrp_data::SHORT_POSITION_PUBLIC_FROM;
        match (at, public) {
            (Ok(at), true) => self.reporters[at] = (reporter, ratio, shares),
            (Ok(at), false) => {
                self.reporters.remove(at);
            }
            (Err(at), true) => self.reporters.insert(at, (reporter, ratio, shares)),
            (Err(_), false) => {}
        }
    }
}

/// A `margin_alert` row: the day its balance is of, the bits of its reasons
/// ([`qrp_data::MARGIN_ALERT_REASONS`]), its regulation class as a number (`None`: not
/// told) and its numbers ([`qrp_data::MARGIN_ALERT_NUMBERS`]).
pub type AlertRow = (i32, u8, Option<f64>, [Option<f64>; 15]);

/// A `margin_interest` row: the day its balance is of and its numbers
/// ([`qrp_data::MARGIN_NUMBERS`]).
pub type MarginNumbers = (i32, [Option<f64>; 12]);

/// The numbers of a `fins` row ([`qrp_data::FINS_NUMBERS`]).
pub type FinsNumbers = [Option<f64>; qrp_data::FINS_COUNT];

/// `Option<FinsNumbers>` as a plain list of numbers: serde has no impl for an array of more
/// than 32, which a row of [`qrp_data::FINS_NUMBERS`] now is. A list of another length does
/// not read.
mod fins_numbers {
    use super::FinsNumbers;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<FinsNumbers>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(|numbers| &numbers[..])
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<FinsNumbers>, D::Error> {
        Option::<Vec<Option<f64>>>::deserialize(deserializer)?
            .map(|list| {
                FinsNumbers::try_from(list)
                    .map_err(|list| serde::de::Error::invalid_length(list.len(), &"a fins row"))
            })
            .transpose()
    }
}

impl Default for InstrumentState {
    fn default() -> Self {
        InstrumentState {
            factor_product: 1.0,
            group_key: None,
            topix100: None,
            loanable: None,
            market_code: None,
            sector_code: None,
            classified: false,
            fins: None,
            fins_period: None,
            margin: None,
            alert: None,
            short_positions: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(values: &[f64], seen: u32) -> History {
        let mut h = History {
            seen,
            ..History::default()
        };
        h.values.extend_from_slice(values);
        h.reasons.extend_from_slice(&vec![None; values.len()]);
        h
    }

    #[test]
    fn a_history_follows_a_window_as_the_carried_tail_and_the_windows_cells() {
        // Short (in place) and long (on the heap) histories, windows of fewer and of more
        // cells than the function reads.
        for need in [0, 1, 3, 4, 5, 9] {
            for held in 0..=need {
                for own in 0..=need {
                    let carried: Vec<f64> = (0..held).map(|k| k as f64).collect();
                    let window: Vec<f64> = (0..own).map(|k| 100.0 + k as f64).collect();
                    let mut h = history(&carried, held as u32);
                    let mut after = history(&window, (held + own) as u32);
                    after.set_start(Some(7));
                    h.follow(&after, need);
                    let keep = (need - own).min(held);
                    let expected: Vec<f64> = carried[held - keep..]
                        .iter()
                        .chain(&window)
                        .copied()
                        .collect();
                    assert_eq!(h.values.as_slice(), expected, "{need} {held} {own}");
                    assert_eq!(h.reasons.len(), expected.len());
                    assert_eq!((h.seen, h.start()), ((held + own) as u32, Some(7)));
                }
            }
        }
    }
}
