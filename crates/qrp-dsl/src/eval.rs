//! The evaluator: computes a [`Program`] for a range of observation days directly over the
//! memory-mapped columns of one `qrp-data` [`View`].
//!
//! Evaluation runs on a grid of the calendar's observed market days (`HolDiv` 1 or 2) that
//! starts early enough for the expression's warm-up. The grid is evaluated in time windows
//! of whole calendar months ([`View::window_months`]): each window maps only its months'
//! files ([`View::window`]) and unmaps them when it is done, and every stateful node carries
//! its state ([`crate::state`]) to the next window, so the values are those of one pass
//! over the whole grid while the memory is bounded by the window, not by the period.
//!
//! In a window, per-instrument ("lane") work reads the instrument's contiguous column
//! slices and keeps buffers of one lane only. A cross-sectional function (`rank`,
//! `group_rank`, the aggregations) first evaluates its argument for every instrument into
//! one day-major matrix of the window and then computes each day; its result is the only
//! data kept across lanes. Identical subexpressions are evaluated once per lane.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use qrp_data::{
    BarColumns, Chunk, ClassificationColumns, CumulativeFactors, Date, FINS_DISCLOSURE,
    FINS_NUMBERS, FINS_QUARTERS, FINS_SCHEDULE, FX_MINUTE_MICROS, FactorColumns, FinsColumns,
    FxColumns, IndexBarColumns, MARGIN_ALERT_NUMBERS, MARGIN_NUMBERS, MarginAlertColumns,
    MarginColumns, Relations, Selection, ShortPositionColumns, ShortRatioColumns, TopixColumns,
    ValuationColumns, View, Window, month_windows, profile, schedule, window_span,
};

use crate::check::{Population, Program};
use crate::functions::Function;
use crate::population::{QualificationReason, Restriction, Universe, universe_matrix};
use crate::reason::{Reason, combine, combine2};
use crate::state::{
    AlertRow, BarsSinceState, CumulativeMaxState, CumulativeSumState, FinsNumbers, History,
    InstrumentState, MarginNumbers, MonthStartState, NodeState, Segment, ShortPositionsHeld,
    SinceState, ValueWhenNthState, ValueWhenState, WilderState,
};
use crate::syntax::{BinaryOp, Interface, NodeId, NodeKind, UnaryOp};
use crate::types::Scope;
use qrp_data::decimal::{OFF as DECIMAL_OFF, SCALE as DECIMAL_SCALE, count as decimal_count};
use sha2::{Digest, Sha256};

pub(crate) mod bars;
mod ema_cross;
mod fuse;
mod mean_cross;

pub use ema_cross::{EmaCrossStats, ema_stats, reset_ema_stats, use_ema_cross};
pub use mean_cross::{
    CrossForm, CrossStats, PackedColumn, PackedSet, reset_stats as reset_cross_stats,
    stats as cross_stats, use_integer_cross,
};

pub use bars::{
    BarColumn, Carried, FrameBars, JpDays, SwingPoint, Swings, bars_read_back, evaluate_bars,
    evaluate_frames, evaluate_frames_carried, evaluate_frames_from, evaluate_frames_from_packed,
    evaluate_frames_window, evaluate_frames_window_packed,
};

/// The variant of a [`NodeState`] that a stored node ([`Op::stored`]) carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StateKind {
    Wilder,
    Ema,
    CumulativeMax,
    CumulativeSum,
    BarsSince,
    ValueWhen,
    ValueWhenNth,
    Since,
    MonthStart,
}

/// Observed market days of the calendar (`HolDiv` 1 or 2).
fn is_session(division: u8) -> bool {
    division == 1 || division == 2
}

const MICROS_PER_DAY: i64 = 86_400_000_000;
/// The observed market days between a day and the day of the USD/JPY rate it reads
/// (docs/spec/dsl.md §3).
pub const USDJPY_DELAY_SESSIONS: usize = 2;

/// What to output: the lanes of the expression's output scope.
#[derive(Clone, PartialEq, Debug)]
pub enum Targets {
    Instruments(Vec<String>),
    Market,
    /// Group keys (`sector33` codes).
    Groups(Vec<String>),
    /// Every lane of each root's own kind: the view's instruments, the market, or the
    /// period's group keys. The derived store's build ([`crate::derived`]) evaluates the
    /// roots of every saved definition as one plan this way, whatever their output scopes.
    Every,
}

/// One evaluation: output observation days `from..=to` and the lanes to output.
///
/// The population of a primary input is the universe (population.md rules 1, 2, 4–6),
/// which does not depend on the Settings: the same expression has the same values in a
/// Feature and in a Strategy (user decision 2026-10-21). The Strategy applies its buying
/// rules (3 and 8) to the candidates only, after evaluation, with the universe of each
/// window ([`WindowOutput`]).
#[derive(Clone, PartialEq, Debug)]
pub struct Request {
    pub from: Date,
    pub to: Date,
    pub targets: Targets,
    /// Whether an Instrument output of a source with a primary input is unknown
    /// (`OUTSIDE_PRIMARY_MEMBERSHIP`) on days the instrument is not in the universe. True for
    /// Features and the Strategy Entry / Filter; false for the Strategy Exit, which is
    /// decided for held instruments regardless of qualification (strategy.md §4.3).
    pub primary_admission: bool,
}

/// The values of one output lane over the output days of one window: output days
/// `first_day..first_day + values.len()` (numbered from 0 at the first output day).
/// `values[t]` is NaN exactly when `reasons[t]` is set. Conditions are 1.0 (true) / 0.0
/// (false). `admitted` / `excluded` are the aggregation's member counts when the
/// expression's root is an aggregation.
///
/// The windows come in day order and, in a window, the lanes in target order, so a lane's
/// values over the whole period are its windows' values one after another.
#[derive(Debug)]
pub struct LaneOutput<'a> {
    pub target: &'a str,
    /// The target's position in the request's targets.
    pub position: usize,
    pub first_day: usize,
    pub values: &'a [f64],
    pub reasons: &'a [Option<Reason>],
    pub admitted: Option<&'a [u32]>,
    pub excluded: Option<&'a [u32]>,
}

/// One root's values of consecutive lanes of one window, given by
/// [`evaluate_many_unordered`]: the targets at positions `position..position + lanes`, each
/// lane's `values.len() / lanes` values (as in [`LaneOutput`]) after the lane before it.
#[derive(Debug)]
pub struct ChunkOutput<'a> {
    pub position: usize,
    pub lanes: usize,
    pub first_day: usize,
    pub values: &'a [f64],
    pub reasons: &'a [Option<Reason>],
}

/// Receives a root's [`ChunkOutput`]s, on any of the evaluation's threads.
pub type ChunkSink<'s> = dyn Fn(usize, ChunkOutput<'_>) + Sync + 's;

/// One window of [`evaluate_many`], after its lanes were output: its mapped files (dropped
/// after this), its output days and, with a primary input, its universe.
pub struct WindowOutput<'a> {
    pub window: &'a Window<'a>,
    /// The index of the window's first output day among the output days.
    pub first_day: usize,
    /// The window's output days (Date32).
    pub sessions: &'a [i32],
    /// The universe on every grid day of the window (warm-up days included), instruments
    /// in the view's order.
    pub universe: Option<&'a Universe>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Evaluation {
    /// The output observation days.
    pub sessions: Vec<Date>,
    /// Observed market days read before the first output day as warm-up.
    pub warmup_sessions: usize,
    /// The day after which the evaluation started from stored states
    /// ([`crate::derived`]); `None` when it computed every day it needs. The values are
    /// the same either way.
    pub resumed_after: Option<Date>,
    /// The group keys (`sector33` codes, sorted) that the values of a group key expression
    /// ([`crate::Kind::Key`]) index; empty when no expression reads them.
    pub keys: Vec<String>,
    /// What was found of the entities of each series read for each instrument.
    pub alt_keys: Vec<AltKeys>,
}

/// An evaluation that cannot run (fail-closed); nothing was output for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EvalError {
    pub code: &'static str,
    pub message: String,
    /// `DSL_INSUFFICIENT_HISTORY` only: the first day a period can start on (`Some(None)`:
    /// no start up to the end works, the warm-up needs history before the calendar's first
    /// day). `None` for every other error.
    pub earliest_from: Option<Option<Date>>,
}

impl EvalError {
    fn new(code: &'static str, message: impl Into<String>) -> EvalError {
        EvalError {
            code,
            message: message.into(),
            earliest_from: None,
        }
    }
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EvalError {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BarField {
    Open,
    High,
    Low,
    Close,
    Volume,
    AdjOpen,
    AdjHigh,
    AdjLow,
    AdjClose,
    AdjVolume,
    Turnover,
    /// From `daily_valuation`, in yen.
    MarketCap,
    /// From `classification`: the size category is TOPIX Core30 or Large70.
    Topix100,
    /// From `classification`: the margin classification is 貸借 (`Mrgn` "2").
    Loanable,
    /// From `classification`: the market division code (`Mkt`, "0111" is 111) in effect.
    MarketCode,
    /// From `fins`: number `k` of [`FINS_NUMBERS`] in the row in effect.
    Fins(u8),
    /// From `fins`: whether a financial disclosure is first usable that day (a row takes
    /// effect with `disclosure_row` set).
    Disclosed,
    /// From `fins`: the days from the session to the nearest announced date of results that
    /// is not before it (the quarters' dates of the row in effect); unknown when none is.
    EarningsIn,
    /// From `fins`: the trading days (by the exchange's rule calendar, docs/spec/time.md §6)
    /// from the session to the nearest announced date as in [`BarField::EarningsIn`]: 0 on
    /// that day, and the next trading day when the date is not a trading day; unknown when
    /// none is, or a day is outside the years the rule calendar covers.
    EarningsInSessions,
    /// From `fins`: the same for one fiscal quarter's announced date (0: 1Q, 1: 2Q, 2: 3Q,
    /// 3: the full year); unknown when that quarter has none that is not before the session.
    EarningsInQuarter(u8),
    /// From `fins`: which quarter the nearest announced date (as in [`BarField::EarningsIn`])
    /// is of: 1, 2, 3, or 4 for the full year; the earlier quarter when two share the date.
    NextPeriod,
    /// From `fins`: which quarter the latest results are of: 1, 2, 3, or 4 for the full year.
    LastPeriod,
    Factor,
    /// From `margin_interest`: number `k` of [`MARGIN_NUMBERS`] in the row published last
    /// before the session.
    Margin(u8),
    /// From `margin_interest`: the calendar days from the day that row's balance is of to
    /// the session.
    MarginAge,
    /// From `margin_alert`: number `k` of [`MARGIN_ALERT_NUMBERS`] in the row published
    /// last before the session.
    Alert(u8),
    /// From `margin_alert`: whether that row is published for reason `k` of
    /// [`qrp_data::MARGIN_ALERT_REASONS`].
    AlertReason(u8),
    /// From `margin_alert`: that row's regulation class as a number.
    AlertRegulation,
    /// From `margin_alert`: the calendar days from the day that row's balance is of to the
    /// session.
    AlertAge,
    /// From `short_positions`: of the positions public by the reports published before the
    /// session, the sum of the ratios, the sum of the shares, the number of reporters, or
    /// the calendar days since the latest report was published.
    ShortPos(ShortPosPart),
    /// From `index_topix`: the session's open, high, low or close (0 to 3) of TOPIX.
    Topix(u8),
    /// From `index_bars`: the session's open, high, low or close (0 to 3) of the index of
    /// the instrument's sector.
    SectorIndex(u8),
    /// From `classification`: the 33-sector code (`S33`, "3700" is 3700) in effect.
    SectorCode,
    /// From `short_ratio`: value `k` of [`SHORT_RATIO_VALUES`] of the instrument's sector on
    /// the last day told before the session.
    SectorShort(u8),
    /// From `short_ratio`: the calendar days from that day to the session.
    SectorShortAge,
}

/// Which number of the public short positions a `short_pos_*` field is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ShortPosPart {
    Ratio,
    Shares,
    Holders,
    Age,
}

impl BarField {
    fn from_name(name: &str) -> BarField {
        match name {
            "open" => BarField::Open,
            "high" => BarField::High,
            "low" => BarField::Low,
            "close" => BarField::Close,
            "volume" => BarField::Volume,
            "adj_open" => BarField::AdjOpen,
            "adj_high" => BarField::AdjHigh,
            "adj_low" => BarField::AdjLow,
            "adj_close" => BarField::AdjClose,
            "adj_volume" => BarField::AdjVolume,
            "turnover" => BarField::Turnover,
            "market_cap" => BarField::MarketCap,
            "topix100" => BarField::Topix100,
            "loanable" => BarField::Loanable,
            "market_code" => BarField::MarketCode,
            "disclosed" => BarField::Disclosed,
            "earnings_in" => BarField::EarningsIn,
            "earnings_in_sessions" => BarField::EarningsInSessions,
            "earnings_in_1q" => BarField::EarningsInQuarter(0),
            "earnings_in_2q" => BarField::EarningsInQuarter(1),
            "earnings_in_3q" => BarField::EarningsInQuarter(2),
            "earnings_in_fy" => BarField::EarningsInQuarter(3),
            "next_period" => BarField::NextPeriod,
            "last_period" => BarField::LastPeriod,
            "margin_age" => BarField::MarginAge,
            "alert_restricted" => BarField::AlertReason(0),
            "alert_daily_publication" => BarField::AlertReason(1),
            "alert_monitoring" => BarField::AlertReason(2),
            "alert_restricted_by_jsf" => BarField::AlertReason(3),
            "alert_precaution_by_jsf" => BarField::AlertReason(4),
            "alert_unclear" => BarField::AlertReason(5),
            "alert_regulation" => BarField::AlertRegulation,
            "alert_age" => BarField::AlertAge,
            "short_pos_ratio" => BarField::ShortPos(ShortPosPart::Ratio),
            "short_pos_shares" => BarField::ShortPos(ShortPosPart::Shares),
            "short_pos_holders" => BarField::ShortPos(ShortPosPart::Holders),
            "short_pos_age" => BarField::ShortPos(ShortPosPart::Age),
            "topix_open" => BarField::Topix(0),
            "topix_high" => BarField::Topix(1),
            "topix_low" => BarField::Topix(2),
            "topix_close" => BarField::Topix(3),
            "sector_index_open" => BarField::SectorIndex(0),
            "sector_index_high" => BarField::SectorIndex(1),
            "sector_index_low" => BarField::SectorIndex(2),
            "sector_index_close" => BarField::SectorIndex(3),
            "sector_code" => BarField::SectorCode,
            "sector_sell_ex_short" => BarField::SectorShort(0),
            "sector_short_restricted" => BarField::SectorShort(1),
            "sector_short_other" => BarField::SectorShort(2),
            "sector_short_age" => BarField::SectorShortAge,
            _ => match FINS_NUMBERS.iter().position(|n| *n == name) {
                Some(k) => BarField::Fins(k as u8),
                None => match name
                    .strip_prefix("margin_")
                    .and_then(|number| MARGIN_NUMBERS.iter().position(|n| *n == number))
                {
                    Some(k) => BarField::Margin(k as u8),
                    None => match name
                        .strip_prefix("alert_")
                        .and_then(|number| MARGIN_ALERT_NUMBERS.iter().position(|n| *n == number))
                    {
                        Some(k) => BarField::Alert(k as u8),
                        None => BarField::Factor,
                    },
                },
            },
        }
    }

    /// A read of the `fins` row in effect ([`Lane::fins`]).
    fn fins(self) -> bool {
        matches!(
            self,
            BarField::Fins(_)
                | BarField::Disclosed
                | BarField::EarningsIn
                | BarField::EarningsInSessions
                | BarField::EarningsInQuarter(_)
                | BarField::NextPeriod
                | BarField::LastPeriod
        )
    }

    /// A read of the `margin_interest` row published last before the session
    /// ([`Lane::margin`]).
    fn margin(self) -> bool {
        matches!(self, BarField::Margin(_) | BarField::MarginAge)
    }

    /// A read of the `margin_alert` row published last before the session
    /// ([`Lane::alert`]).
    fn alert(self) -> bool {
        matches!(
            self,
            BarField::Alert(_)
                | BarField::AlertReason(_)
                | BarField::AlertRegulation
                | BarField::AlertAge
        )
    }

    /// A read of the `short_positions` reports published before the session
    /// ([`Lane::short_positions`]).
    fn short_positions(self) -> bool {
        matches!(self, BarField::ShortPos(_))
    }

    /// A value of the `classification` row in effect ([`class_number`]).
    fn classified(self) -> bool {
        matches!(
            self,
            BarField::Topix100
                | BarField::Loanable
                | BarField::MarketCode
                | BarField::SectorCode
                | BarField::SectorShort(_)
                | BarField::SectorShortAge
                | BarField::SectorIndex(_)
        )
    }

    /// A read of an index's bar of the session ([`Lane::index`]).
    fn index(self) -> bool {
        matches!(self, BarField::Topix(_) | BarField::SectorIndex(_))
    }

    /// A read of `short_ratio` for the instrument's sector ([`Lane::sector_shorts`]).
    fn shorts(self) -> bool {
        matches!(self, BarField::SectorShort(_) | BarField::SectorShortAge)
    }

    fn adjusted(self) -> bool {
        matches!(
            self,
            BarField::AdjOpen
                | BarField::AdjHigh
                | BarField::AdjLow
                | BarField::AdjClose
                | BarField::AdjVolume
        )
    }
}

/// What `min_since`, `max_since` and `mean_since` fold the segment into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fold {
    Min,
    Max,
    Mean,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Roll {
    Mean,
    /// Weighted mean: the newest of the `n` values weighs `n`, the oldest 1.
    Wma,
    Sum,
    Min,
    Max,
    /// The middle of the window's values (the mean of the two middle ones when the
    /// window holds an even number).
    Median,
    /// Gaussian weights over the window (`ta.alma`): `offset` and `sigma` as the bits of
    /// the numbers written in the call.
    Alma {
        offset: u64,
        sigma: u64,
    },
    Std,
    /// The population's standard deviation (`rolling_std(x, w, ddof=0)`): the sum of
    /// squares over the window, not over one less.
    StdPopulation,
    /// Mean absolute deviation from the window's own mean.
    MeanAbsDev,
    Zscore,
    /// The newest value's percentile rank in the window (as `rank`).
    Rank,
}

/// What `rolling_corr` / `rolling_beta` give of the window's pairs ([`pairs`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pair {
    Corr,
    Beta,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Agg {
    Sum,
    Count,
    Mean,
}

#[derive(Clone, PartialEq, Debug)]
enum Op {
    Const(f64),
    Bar(BarField),
    Key,
    /// The USD/JPY rate (a market value, [`usdjpy`]).
    UsdJpy,
    /// USD/JPY at an instant of the day ([`fx_session`]): 0 the 09:00 value, 1 the value at
    /// the exchange's close.
    FxSession(usize),
    /// A field of a series a provider declared (`import alt`, [`alt_series`]): a market value.
    Alt(AltField),
    /// A field of the bars of a currency pair ([`bars`]): read only by the evaluation of a
    /// series of bars.
    FxBar(bars::FxField),
    /// The same of a longer frame of the pair (`d1.close`): the frame's own series, read at
    /// the last of its bars that has ended.
    FxFrameBar(bars::FxOther, bars::FxField),
    /// A reading of the swing points of a high and a low series (the operands), confirmed
    /// `k` bars late; `n` counts the points from the newest ([`bars`]).
    Swing(bars::SwingRead, usize, usize),
    /// A reading of the line that follows two bands of a close (the operands: the upper
    /// band, the lower band, the close) ([`bars`]).
    Supertrend(bars::BandRead),
    /// A `carry` row's value at each bar: the group of rows it is of, and which row
    /// ([`bars`]). The operands are the columns the group reads (what in its rows does not
    /// depend on a carried value).
    Carry(std::sync::Arc<bars::CarryGroup>, usize),
    /// A reading of the bars of the past whose shape is nearest the bar's (the operands: the
    /// series the shape is of, and the series whose change after them is read) ([`bars`]).
    Knn(bars::KnnRead, bars::Knn),
    Neg,
    Not,
    Bin(BinaryOp),
    Abs,
    Sign,
    Log,
    Sqrt,
    IsFinite,
    IsKnown,
    /// `if(condition, then, else)`: the operands are the three, in that order.
    If,
    Clip(f64, f64),
    Between(f64, f64),
    Digital(f64, f64),
    Linear(f64, f64),
    Normal(f64, f64),
    Lag(usize),
    Difference(usize),
    PctChange(usize),
    Rolling(Roll, usize),
    /// `rolling_corr` / `rolling_beta` over the last `w` observations of the operands `x`
    /// and `y`, or (`true`) their `_when` forms over those of the operands `condition`, `x`
    /// and `y` where the condition is true. A history function of more than one operand:
    /// each operand is where the others are known ([`Op::Joint`]), so a day is an
    /// observation of all or of none, and the days' cells side by side ([`zipped`]) are one
    /// series of [`Op::stride`] cells a day.
    Pairs(Pair, usize, bool),
    Rci(usize),
    /// Prefix functions; the operand is the start timestamp in UTC microseconds.
    Wilder(usize, i64),
    /// `ema(x, span, start=)`.
    Ema(usize, i64),
    CumMax(i64),
    CumSum(i64),
    BarsSince(i64),
    /// `value_when(condition, x, start=)`: the operands are the condition and `x`.
    ValueWhen(i64),
    /// `value_when(condition, x, start=, nth=n)`, `n` of 2 or more: the start and `n`.
    ValueWhenNth(i64, usize),
    /// `min_since` / `max_since` / `mean_since(condition, x, start=)`: the operands are the
    /// condition and `x`.
    Since(Fold, i64),
    Rank,
    GroupRank,
    Agg(Agg),
    GroupAgg(Agg),
    /// `top_n(x, n)` / `group_top_n(x, key, n)`.
    TopN(usize),
    GroupTopN(usize),
    /// `month_start(x)`.
    MonthStart,
    /// `random(seed)`: a leaf, the hash of the seed, the instrument and the day ([`random`]).
    Random(u64),
    /// The weekday of the day (Monday 1 … Friday 5): a market value.
    Weekday,
    /// The calendar week of the day, numbered from the week of Monday 1970-01-05 (0): a
    /// market value, a function of the date alone.
    WeekIndex,
    /// The calendar month of the day, numbered from 1970-01 (0): a market value.
    MonthIndex,
    /// `x` where `y` is known too, else `y`'s reason (the reasons combined as a binary
    /// operator's): the pairs of `rolling_corr` / `rolling_beta` skip a day either one is
    /// missing.
    Joint,
    /// A market or group value given to each lane of the node's lane kind: the market's
    /// value to every lane (`[x]`), a group's value to each instrument by its group key
    /// that day (`[x, key]`).
    Broadcast,
}

impl Op {
    fn is_cross(&self) -> bool {
        matches!(
            self,
            Op::Rank
                | Op::GroupRank
                | Op::Agg(_)
                | Op::GroupAgg(_)
                | Op::TopN(_)
                | Op::GroupTopN(_)
                | Op::Broadcast
        )
    }

    /// The same function with `start=first` standing for `lookback` sessions after the
    /// calendar's first, where its input can first be read.
    fn first_after(self, lookback: usize) -> Op {
        let moved = |s: i64| {
            if s == START_FIRST {
                s + lookback as i64
            } else {
                s
            }
        };
        match self {
            Op::Wilder(p, s) => Op::Wilder(p, moved(s)),
            Op::Ema(p, s) => Op::Ema(p, moved(s)),
            Op::CumMax(s) => Op::CumMax(moved(s)),
            Op::CumSum(s) => Op::CumSum(moved(s)),
            Op::BarsSince(s) => Op::BarsSince(moved(s)),
            Op::ValueWhen(s) => Op::ValueWhen(moved(s)),
            Op::ValueWhenNth(s, n) => Op::ValueWhenNth(moved(s), n),
            Op::Since(f, s) => Op::Since(f, moved(s)),
            other => other,
        }
    }

    fn start(&self) -> Option<i64> {
        match self {
            Op::Wilder(_, s)
            | Op::Ema(_, s)
            | Op::CumMax(s)
            | Op::CumSum(s)
            | Op::BarsSince(s)
            | Op::ValueWhen(s)
            | Op::ValueWhenNth(s, _)
            | Op::Since(_, s) => Some(*s),
            _ => None,
        }
    }

    /// The number of past observations of its input that a history function reads (its
    /// [`History`]); `None` for the other functions.
    fn history(&self) -> Option<usize> {
        match *self {
            Op::Lag(n) | Op::Difference(n) | Op::PctChange(n) => Some(n),
            Op::Rolling(_, n) | Op::Rci(n) | Op::Pairs(_, n, _) => Some(n.saturating_sub(1)),
            _ => None,
        }
    }

    /// The cells one day has in a history function's input: its operands side by side.
    fn stride(&self) -> usize {
        match *self {
            Op::Pairs(_, _, false) => 2,
            Op::Pairs(_, _, true) => 3,
            _ => 1,
        }
    }

    /// Whether the node carries a state from one window to the next ([`NodeState`]).
    fn stateful(&self) -> bool {
        self.history().is_some() || self.stored()
    }

    /// Whether the derived store keeps the node's state ([`crate::derived`]): the prefix
    /// functions (a state of every observation since `start`) and `month_start` (the cell
    /// before the month's first day), a few numbers per lane. A history function's state is
    /// its input's last cells, which an evaluation that resumes reads again from the Data
    /// Plane (docs/spec/data.md §4.8).
    fn stored(&self) -> bool {
        self.start().is_some() || *self == Op::MonthStart
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LaneKind {
    Scalar,
    Instrument,
    Market,
    Group,
}

#[derive(Debug)]
struct PlanNode {
    op: Op,
    args: Vec<usize>,
    lane: LaneKind,
    /// Declarations read in this subtree (bit per declaration): its population membership.
    decls: u64,
    /// Observations before a day that the value of that day reads (prefix functions: 0;
    /// their history is required separately from `start`): the history a period start
    /// requires before it, and the grid days an evaluation reads before its first output
    /// day for an instrument without missing days ([`LaneStarts`] for the others).
    lookback: usize,
}

/// One or more expressions as a DAG: identical subexpressions share one node, within an
/// expression and across expressions. Children precede parents.
///
/// A node is identified by its canonical form: the operation with its bound literals
/// (parameters substituted by their values, `start` included), the declaration it reads
/// by interface and primary flag (not by alias), its lane kind and its children's nodes.
/// Two expressions that differ only in a parameter's name or an alias share every node;
/// nodes that differ by a parameter's value are separate.
pub(crate) struct Plan {
    nodes: Vec<PlanNode>,
    /// Per expression, its root node.
    roots: Vec<usize>,
    /// The declarations read by the expressions: interface and whether it is the primary
    /// input. A node's `decls` bits index this list.
    decls: Vec<(Interface, bool)>,
    /// Per declaration: what a primary import restricts the population to
    /// ([`Restriction::ALL`] for the others and for an import without clauses).
    decl_restrictions: Vec<Restriction>,
    /// The identity of the dynamic population of the expressions' `universe(…)`
    /// ([`Program::population_digest`]); every node is of that population.
    population: Option<String>,
    /// Per node: the index of its state among the stateful nodes ([`Op::stateful`]).
    slots: Vec<Option<usize>>,
    /// Per node: its computation id, the SHA-256 of its canonical form with the children's
    /// ids in place of the children (the key of its state in the derived store,
    /// [`crate::derived`]).
    pub(crate) ids: Vec<[u8; 32]>,
    /// Per node: its group of siblings ([`Plan::siblings`]), when it has any.
    sibling: Vec<Option<usize>>,
    /// Groups of stateful nodes of the same function over the same input and lane that
    /// differ only in their window or period (`wilder_mean(x, 2..20, start)`,
    /// `rolling_mean(x, n)` for several `n`), ascending: a lane evaluates every member of a
    /// group when it needs one of them, reading the input once.
    siblings: Vec<Vec<usize>>,
    /// Per node: whether it is computed only inside the chain of its one consumer
    /// ([`Plan::chains`]), never as a column of its own.
    inner: Vec<bool>,
    /// Per node: the chain it is the top of, when it is one.
    chain: Vec<Option<usize>>,
    /// Chains of pointwise and window functions ([`fuse`]): a top whose operands include
    /// nodes read by it alone (and not outputs, sibling members or cross-sectional
    /// arguments), and so on down. A lane computes a chain in one go per window, without a
    /// column of values and reasons per node.
    chains: Vec<fuse::Chain>,
}

thread_local! {
    /// Whether plans built on this thread fuse chains ([`without_chains`]).
    static CHAINS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Runs `f` with the plans it builds on this thread evaluating every node as a column of
/// its own (no [`fuse`] chains), for comparing the two. The values are the same.
#[doc(hidden)]
pub fn without_chains<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CHAINS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(CHAINS.with(|c| c.replace(false)));
    f()
}

thread_local! {
    /// Whether the windows of more than 8 cells of `rolling_mean` and `rolling_sum` are
    /// summed as running totals on this thread ([`with_running_sums`]).
    static RUNNING_SUMS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the windows of more than 8 cells of `rolling_mean` and `rolling_sum` that it
/// works out on this thread (and on the threads it works with) summed from the sums of
/// blocks of cells kept as they go ([`anchored_window_sums`]), instead of each window summed
/// alone. Far faster for long windows, and not the same bits: a value differs from the
/// window summed alone in its last digits, and so, rarely, does a comparison of two such
/// values that are all but equal (`running`: `true`; `false` sums each window alone, as
/// everywhere else). A window's value is told by its cells and the place of its bar in the
/// series alone ([`with_bars_origin`]): the same bits whatever bars are worked out with it,
/// and from wherever. Only the previews of `fx_trial_vary` use it (docs/spec/qql.md 2.11c):
/// a run picked from them is worked out again as itself.
pub fn with_running_sums<R>(running: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            RUNNING_SUMS.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(RUNNING_SUMS.with(|c| c.replace(running)));
    f()
}

/// Whether this thread sums long windows as running totals ([`with_running_sums`]).
pub fn running_sums() -> bool {
    RUNNING_SUMS.with(std::cell::Cell::get)
}

thread_local! {
    /// The place in its series of the first cell of the columns worked out on this thread
    /// ([`with_bars_origin`]).
    static BARS_ORIGIN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with the columns it works out on this thread beginning `origin` cells into
/// their series (bars given from the series' bar `origin` on): the windows summed under
/// [`with_running_sums`] are then the series' own, bit for bit, wherever the bars given
/// begin. Without it the columns begin at the series' first cell.
pub fn with_bars_origin<R>(origin: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            BARS_ORIGIN.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(BARS_ORIGIN.with(|c| c.replace(origin)));
    f()
}

/// The place in its series of the first cell of this thread's columns ([`with_bars_origin`]).
fn bars_origin() -> usize {
    BARS_ORIGIN.with(std::cell::Cell::get)
}

/// While it lives, this thread's columns begin `cells` further into their series (a column
/// worked out from a later bar than the bars given begin at).
struct OriginMoved(usize);

impl OriginMoved {
    fn by(cells: usize) -> OriginMoved {
        let before = BARS_ORIGIN.with(|c| c.replace(bars_origin() + cells));
        OriginMoved(before)
    }
}

impl Drop for OriginMoved {
    fn drop(&mut self) {
        BARS_ORIGIN.with(|c| c.set(self.0));
    }
}

/// The observations before a day that `month_start` may read: the days of its month before
/// it and the day before them. A month of the TSE calendar has at most 23 observed market
/// days (31 days with at least 8 weekend days); on a longer month a grid that starts within
/// it gives `INCOMPLETE_WINDOW` there, never a wrong value.
const MONTH_LOOKBACK: usize = 23;

/// Lookbacks are capped so that arithmetic on them cannot overflow; any value this large
/// exceeds every calendar.
const LOOKBACK_CAP: usize = if usize::BITS > 40 { 1 << 40 } else { 1 << 30 };

impl Plan {
    fn build(program: &Program) -> Plan {
        Plan::build_many(&[program])
    }

    /// The plan of several expressions, each with its root in `roots` (in order).
    pub(crate) fn build_many(programs: &[&Program]) -> Plan {
        Plan::build_with(programs, None)
    }

    /// [`Plan::build_many`] of expressions evaluated over the population `membership` limits
    /// to (a stage of a dynamic population, [`Membership`]): another population, other nodes.
    fn build_with(programs: &[&Program], membership: Option<&Membership>) -> Plan {
        let mut plan = Plan {
            nodes: Vec::new(),
            roots: Vec::new(),
            decls: Vec::new(),
            decl_restrictions: Vec::new(),
            population: programs
                .first()
                .and_then(|p| p.population_digest())
                .or_else(|| membership.map(|m| m.key.clone())),
            slots: Vec::new(),
            ids: Vec::new(),
            sibling: Vec::new(),
            siblings: Vec::new(),
            inner: Vec::new(),
            chain: Vec::new(),
            chains: Vec::new(),
        };
        let mut interned: HashMap<String, usize> = HashMap::new();
        for program in programs {
            let decls: Vec<usize> = program
                .source
                .decls
                .iter()
                .map(|d| {
                    let key = (d.interface, d.primary);
                    let found = plan
                        .decls
                        .iter()
                        .zip(&plan.decl_restrictions)
                        .position(|(x, m)| *x == key && *m == d.restriction);
                    match found {
                        Some(k) => k,
                        None => {
                            plan.decls.push(key);
                            plan.decl_restrictions.push(d.restriction);
                            plan.decls.len() - 1
                        }
                    }
                })
                .collect();
            let mut memo: HashMap<NodeId, usize> = HashMap::new();
            let root = plan.add(
                program,
                &decls,
                program.source.ast.root,
                &mut interned,
                &mut memo,
            );
            let root = match program.instrument_root {
                Some(_) => plan.conform(
                    program,
                    &decls,
                    root,
                    program.source.ast.root,
                    LaneKind::Instrument,
                    &mut interned,
                ),
                None => root,
            };
            plan.roots.push(root);
        }
        let mut count = 0;
        plan.slots = plan
            .nodes
            .iter()
            .map(|node| {
                node.op.stateful().then(|| {
                    count += 1;
                    count - 1
                })
            })
            .collect();
        let mut shapes: HashMap<String, usize> = HashMap::new();
        plan.sibling = vec![None; plan.nodes.len()];
        for (id, node) in plan.nodes.iter().enumerate() {
            let shape = match node.op {
                Op::Wilder(_, start) => format!("Wilder|{start}"),
                Op::Ema(_, start) => format!("Ema|{start}"),
                Op::Rolling(roll, _) => format!("Rolling|{roll:?}"),
                _ => continue,
            };
            let key = format!("{shape}|{:?}|{:?}", node.args, node.lane);
            let group = *shapes.entry(key).or_insert_with(|| {
                plan.siblings.push(Vec::new());
                plan.siblings.len() - 1
            });
            plan.siblings[group].push(id);
        }
        // Only groups of two or more are evaluated together.
        plan.siblings.retain(|members| members.len() > 1);
        for (group, members) in plan.siblings.iter().enumerate() {
            for &id in members {
                plan.sibling[id] = Some(group);
            }
        }
        plan.inner = vec![false; plan.nodes.len()];
        plan.chain = vec![None; plan.nodes.len()];
        if CHAINS.with(std::cell::Cell::get) {
            fuse::plan_chains(&mut plan);
        }
        plan
    }

    fn stateful_nodes(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// Whether every root outputs lanes ([`Targets::Every`]): instruments, the market or
    /// group keys, not a scalar.
    pub(crate) fn roots_have_lanes(&self) -> bool {
        self.roots
            .iter()
            .all(|r| self.nodes[*r].lane != LaneKind::Scalar)
    }

    /// The stateful nodes, by slot.
    pub(crate) fn stateful(&self) -> Vec<usize> {
        let mut out = vec![0; self.stateful_nodes()];
        for (id, slot) in self.slots.iter().enumerate() {
            if let Some(slot) = slot {
                out[*slot] = id;
            }
        }
        out
    }

    /// The nodes whose states the derived store keeps ([`Op::stored`]), by slot.
    ///
    /// A node that reads a declared series ([`Op::Alt`]) is not one: the series is added to
    /// by a publish that records no rewritten day (a row of an earlier period can be
    /// readable from a day long gone), so a state stored over it could be one a later row
    /// would have changed. Such a node is computed from its first day each time.
    pub(crate) fn stored(&self) -> Vec<usize> {
        let alt = self.reads_alt();
        self.stateful()
            .into_iter()
            .filter(|&id| self.nodes[id].op.stored() && !alt[id])
            .collect()
    }

    /// Per node, whether it is [`Op::Alt`] or takes a node that is (children come first).
    fn reads_alt(&self) -> Vec<bool> {
        let mut out = vec![false; self.nodes.len()];
        for (id, node) in self.nodes.iter().enumerate() {
            out[id] = matches!(node.op, Op::Alt(_)) || node.args.iter().any(|&a| out[a]);
        }
        out
    }

    /// The slot of stateful node `id` (its index among [`Plan::stateful`]).
    pub(crate) fn slot(&self, id: usize) -> usize {
        self.slots[id].expect("a stateful node has a slot")
    }

    /// The lane kind of node `id`: its stored state is one per view instrument, one for the
    /// market, or one per group key. A group key's index never reaches a value (it is read
    /// only to group and by `is_known`), so the states do not depend on the period's keys.
    pub(crate) fn lane(&self, id: usize) -> LaneKind {
        self.nodes[id].lane
    }

    /// The kind of state stored node `id` ([`Plan::stored`]) carries ([`NodeState`]'s
    /// variant), for checking a stored state.
    pub(crate) fn state_kind(&self, id: usize) -> StateKind {
        match self.nodes[id].op {
            Op::Wilder(..) => StateKind::Wilder,
            Op::Ema(..) => StateKind::Ema,
            Op::CumMax(_) => StateKind::CumulativeMax,
            Op::CumSum(_) => StateKind::CumulativeSum,
            Op::BarsSince(_) => StateKind::BarsSince,
            Op::ValueWhen(_) => StateKind::ValueWhen,
            Op::ValueWhenNth(..) => StateKind::ValueWhenNth,
            Op::Since(..) => StateKind::Since,
            Op::MonthStart => StateKind::MonthStart,
            _ => unreachable!("a node whose state is not stored"),
        }
    }

    /// The node's operation, as its canonical form writes it (for people reading the
    /// derived store).
    pub(crate) fn describe(&self, id: usize) -> String {
        format!("{:?}", self.nodes[id].op)
    }

    /// `decls` maps the program's declarations to `self.decls`.
    fn add(
        &mut self,
        program: &Program,
        decls: &[usize],
        id: NodeId,
        interned: &mut HashMap<String, usize>,
        memo: &mut HashMap<NodeId, usize>,
    ) -> usize {
        if let Some(&p) = memo.get(&id) {
            return p;
        }
        if let NodeKind::Carried(row) = program.source.ast.nodes[id].kind {
            // What depends on a carried value (children come before their parents).
            let nodes = &program.source.ast.nodes;
            let mut depends = vec![false; nodes.len()];
            for (node, written) in nodes.iter().enumerate() {
                depends[node] = match &written.kind {
                    NodeKind::Prev { .. } | NodeKind::Carried(_) => true,
                    NodeKind::Unary(_, x) => depends[*x],
                    NodeKind::Binary(_, a, b) => depends[*a] || depends[*b],
                    NodeKind::Call(_, args) => args.iter().flatten().any(|a| depends[*a]),
                    _ => false,
                };
            }
            let mut build = CarryBuild {
                depends,
                plan: self,
                program,
                decls,
                interned,
                memo,
                inputs: Vec::new(),
                code: Vec::new(),
                cells: HashMap::new(),
            };
            let mut rows = Vec::with_capacity(program.source.carries.len());
            let mut ends = Vec::with_capacity(rows.capacity());
            for carry in &program.source.carries {
                let value = build.cell(carry.root);
                ends.push(build.code.len());
                rows.push((value, build.cell(carry.from)));
            }
            let (inputs, code) = (build.inputs, build.code);
            let group = std::sync::Arc::new(bars::CarryGroup { code, rows, ends });
            let plan_id = self.intern(
                Op::Carry(group, row),
                inputs,
                None,
                LaneKind::Instrument,
                interned,
            );
            memo.insert(id, plan_id);
            return plan_id;
        }
        let ty = &program.types[id];
        let lane = match &ty.scope {
            None => LaneKind::Scalar,
            Some(Scope::Instrument) => LaneKind::Instrument,
            Some(Scope::Market) => LaneKind::Market,
            Some(Scope::Group(_)) => LaneKind::Group,
        };
        let mut child =
            |plan: &mut Plan, node: NodeId| plan.add(program, decls, node, interned, memo);
        let int = |node: Option<NodeId>, default: i64| -> usize {
            let value = node.map_or(Some(default), |n| program.int_value(n));
            usize::try_from(value.expect("checked integer argument")).unwrap_or(LOOKBACK_CAP)
        };
        // An `if` whose condition is a constant (literals and parameters alone) is the branch
        // it selects: the other branch is not planned, so it is not computed.
        if let NodeKind::Call(Function::If, args) = &program.source.ast.nodes[id].kind
            && program.static_value(id).is_none()
            && let Some(condition) = program.static_value(args[0].expect("condition"))
        {
            let node = args[if condition != 0.0 { 1 } else { 2 }].expect("a branch");
            let chosen = child(self, node);
            let chosen = self.conform(program, decls, chosen, node, lane, interned);
            memo.insert(id, chosen);
            return chosen;
        }
        let (op, args, decl) = if let Some(value) = program.static_value(id) {
            (Op::Const(value), Vec::new(), None)
        } else {
            match &program.source.ast.nodes[id].kind {
                NodeKind::Field { alias, field } => {
                    let decl = program.decl(alias).expect("checked alias");
                    let op = match program.source.decls[decl].interface {
                        Interface::EquityBar => {
                            Op::Bar(BarField::from_name(field.as_deref().unwrap_or_default()))
                        }
                        Interface::Sector33 => Op::Key,
                        Interface::UsdJpy => Op::UsdJpy,
                        Interface::Alt => {
                            let source = program.source.decls[decl]
                                .alt
                                .as_ref()
                                .expect("an alt import names its relation");
                            Op::Alt(AltField {
                                relation: source.relation.clone(),
                                entity: source.entity().to_owned(),
                                field: field.clone().unwrap_or_default(),
                                each: source.by_jp_code,
                                max_age: source.max_age,
                            })
                        }
                        Interface::FxSession => {
                            Op::FxSession(usize::from(field.as_deref() == Some("close")))
                        }
                        Interface::FxBar => {
                            let field =
                                bars::FxField::from_name(field.as_deref().unwrap_or_default());
                            // An input that is not the primary is a longer frame or a pair,
                            // named by its alias (checked: `Program::bars_refusal`).
                            match bars::FxOther::from_name(alias) {
                                Some(other) if !program.source.decls[decl].primary => {
                                    Op::FxFrameBar(other, field)
                                }
                                _ => Op::FxBar(field),
                            }
                        }
                    };
                    (op, Vec::new(), Some(decls[decl]))
                }
                NodeKind::Unary(op, x) => {
                    let x = child(self, *x);
                    let op = if *op == UnaryOp::Neg {
                        Op::Neg
                    } else {
                        Op::Not
                    };
                    (op, vec![x], None)
                }
                NodeKind::Binary(op, a_node, b_node) => {
                    let (a, b) = (child(self, *a_node), child(self, *b_node));
                    let a = self.conform(program, decls, a, *a_node, lane, interned);
                    let b = self.conform(program, decls, b, *b_node, lane, interned);
                    (Op::Bin(*op), vec![a, b], None)
                }
                NodeKind::Call(function, args) if function.binary_op().is_some() => {
                    let (a_node, b_node) = (args[0].expect("a"), args[1].expect("b"));
                    let (a, b) = (child(self, a_node), child(self, b_node));
                    let a = self.conform(program, decls, a, a_node, lane, interned);
                    let b = self.conform(program, decls, b, b_node, lane, interned);
                    (Op::Bin(function.binary_op().unwrap()), vec![a, b], None)
                }
                NodeKind::Call(Function::If, args) => {
                    let nodes: Vec<NodeId> = args.iter().map(|a| a.expect("an operand")).collect();
                    let ids: Vec<usize> = nodes.iter().map(|&node| child(self, node)).collect();
                    let mut operands = Vec::with_capacity(3);
                    for (id, node) in ids.into_iter().zip(nodes) {
                        operands.push(self.conform(program, decls, id, node, lane, interned));
                    }
                    (Op::If, operands, None)
                }
                NodeKind::Call(Function::Random, args) => {
                    (Op::Random(int(args[0], 0) as u64), Vec::new(), None)
                }
                NodeKind::Call(Function::Weekday, _) => (Op::Weekday, Vec::new(), None),
                NodeKind::Call(Function::WeekIndex, _) => (Op::WeekIndex, Vec::new(), None),
                NodeKind::Call(Function::MonthIndex, _) => (Op::MonthIndex, Vec::new(), None),
                NodeKind::Call(function, args) => {
                    let x = child(self, args[0].expect("x"));
                    let bound = |i: usize| program.static_value(args[i].expect("bound")).unwrap();
                    let start = || match program.source.ast.nodes
                        [args[function.start_index()].unwrap()]
                    .kind
                    {
                        NodeKind::Timestamp(micros) => micros,
                        NodeKind::FirstDay => START_FIRST,
                        _ => unreachable!("checked start"),
                    };
                    use Function as F;
                    if function.is_swing() {
                        let low = child(self, args[1].expect("low"));
                        let x = self.conform(program, decls, x, args[0].unwrap(), lane, interned);
                        let low =
                            self.conform(program, decls, low, args[1].unwrap(), lane, interned);
                        let read = match function {
                            F::SwingPrice => bars::SwingRead::Price,
                            F::SwingSide => bars::SwingRead::Side,
                            F::SwingBars => bars::SwingRead::Bars,
                            F::SwingEvent => bars::SwingRead::Event,
                            _ => bars::SwingRead::Open,
                        };
                        let n = args.get(3).map_or(1, |a| int(*a, 1));
                        let op = Op::Swing(read, int(args[2], 0), n);
                        let plan_id = self.intern(op, vec![x, low], None, lane, interned);
                        memo.insert(id, plan_id);
                        return plan_id;
                    }
                    if function.is_supertrend() {
                        let lower = child(self, args[1].expect("lower"));
                        let close = child(self, args[2].expect("close"));
                        let mut operands = Vec::with_capacity(3);
                        for (of, at) in [(x, 0), (lower, 1), (close, 2)] {
                            let of =
                                self.conform(program, decls, of, args[at].unwrap(), lane, interned);
                            operands.push(of);
                        }
                        let read = match function {
                            F::SupertrendLine => bars::BandRead::Line,
                            _ => bars::BandRead::Side,
                        };
                        let plan_id =
                            self.intern(Op::Supertrend(read), operands, None, lane, interned);
                        memo.insert(id, plan_id);
                        return plan_id;
                    }
                    if function.is_knn() {
                        let of = child(self, args[1].expect("x"));
                        let x = self.conform(program, decls, x, args[0].unwrap(), lane, interned);
                        let of = self.conform(program, decls, of, args[1].unwrap(), lane, interned);
                        let read = match function {
                            F::KnnEmbed => bars::KnnRead::Mean,
                            F::KnnCount => bars::KnnRead::Count,
                            _ => bars::KnnRead::Distance,
                        };
                        let h = int(args[4], 0);
                        let gap = match args.get(7).map_or(0, |a| int(*a, 0)) {
                            0 => h,
                            gap => gap,
                        };
                        let op = Op::Knn(
                            read,
                            bars::Knn {
                                m: int(args[2], 0),
                                step: int(args[3], 0),
                                h,
                                k: int(args[5], 0),
                                lookback: int(args[6], 0),
                                gap,
                            },
                        );
                        let plan_id = self.intern(op, vec![x, of], None, lane, interned);
                        memo.insert(id, plan_id);
                        return plan_id;
                    }
                    if matches!(function, F::RollingCorr | F::RollingBeta) {
                        let y = child(self, args[1].expect("y"));
                        let x = self.conform(program, decls, x, args[0].unwrap(), lane, interned);
                        let y = self.conform(program, decls, y, args[1].unwrap(), lane, interned);
                        let w = int(args[2], 0);
                        let plan_id = self.pair_moments(*function, x, y, w, lane, interned);
                        memo.insert(id, plan_id);
                        return plan_id;
                    }
                    if matches!(function, F::RollingCorrWhen | F::RollingBetaWhen) {
                        let (v, y) = (
                            child(self, args[1].expect("x")),
                            child(self, args[2].expect("y")),
                        );
                        let d = self.conform(program, decls, x, args[0].unwrap(), lane, interned);
                        let v = self.conform(program, decls, v, args[1].unwrap(), lane, interned);
                        let y = self.conform(program, decls, y, args[2].unwrap(), lane, interned);
                        let w = int(args[3], 0);
                        let plan_id = self.pair_moments_when(*function, d, v, y, w, lane, interned);
                        memo.insert(id, plan_id);
                        return plan_id;
                    }
                    if matches!(
                        function,
                        F::ValueWhen | F::MinSince | F::MaxSince | F::MeanSince
                    ) {
                        let value = child(self, args[1].expect("x"));
                        let x = self.conform(program, decls, x, args[0].unwrap(), lane, interned);
                        let value =
                            self.conform(program, decls, value, args[1].unwrap(), lane, interned);
                        let op = match function {
                            F::MinSince => Op::Since(Fold::Min, start()),
                            F::MaxSince => Op::Since(Fold::Max, start()),
                            F::MeanSince => Op::Since(Fold::Mean, start()),
                            _ => match int(args[3], 1) {
                                1 => Op::ValueWhen(start()),
                                n => Op::ValueWhenNth(start(), n),
                            },
                        };
                        (op, vec![x, value], None)
                    } else {
                        let op = match function {
                            F::Max | F::Min | F::Random | F::If => unreachable!("composed above"),
                            F::Weekday | F::WeekIndex | F::MonthIndex => {
                                unreachable!("composed above")
                            }
                            F::Abs => Op::Abs,
                            F::Sign => Op::Sign,
                            F::Log => Op::Log,
                            F::Sqrt => Op::Sqrt,
                            F::IsFinite => Op::IsFinite,
                            F::IsKnown => Op::IsKnown,
                            F::Clip => Op::Clip(bound(1), bound(2)),
                            F::Between => Op::Between(bound(1), bound(2)),
                            F::DigitalScore => Op::Digital(bound(1), bound(2)),
                            F::LinearScore => Op::Linear(bound(1), bound(2)),
                            F::NormalScore => Op::Normal(bound(1), bound(2)),
                            F::Lag => Op::Lag(int(args[1], 0)),
                            F::Difference => Op::Difference(int(args[1], 1)),
                            F::PctChange => Op::PctChange(int(args[1], 1)),
                            F::RollingMean => Op::Rolling(Roll::Mean, int(args[1], 0)),
                            F::Wma => Op::Rolling(Roll::Wma, int(args[1], 0)),
                            F::RollingSum => Op::Rolling(Roll::Sum, int(args[1], 0)),
                            F::RollingMin => Op::Rolling(Roll::Min, int(args[1], 0)),
                            F::RollingMax => Op::Rolling(Roll::Max, int(args[1], 0)),
                            F::RollingMedian => Op::Rolling(Roll::Median, int(args[1], 0)),
                            F::Alma => Op::Rolling(
                                Roll::Alma {
                                    offset: bound(2).to_bits(),
                                    sigma: bound(3).to_bits(),
                                },
                                int(args[1], 0),
                            ),
                            F::RollingStd if int(args[2], 1) == 0 => {
                                Op::Rolling(Roll::StdPopulation, int(args[1], 0))
                            }
                            F::RollingStd => Op::Rolling(Roll::Std, int(args[1], 0)),
                            F::RollingMeanAbsDev => Op::Rolling(Roll::MeanAbsDev, int(args[1], 0)),
                            F::RollingZscore => Op::Rolling(Roll::Zscore, int(args[1], 0)),
                            F::RollingRank => Op::Rolling(Roll::Rank, int(args[1], 0)),
                            F::Ema => Op::Ema(int(args[1], 0), start()),
                            F::Rci => Op::Rci(int(args[1], 0)),
                            F::WilderMean => Op::Wilder(int(args[1], 0), start()),
                            F::CumulativeMax => Op::CumMax(start()),
                            F::CumulativeSum => Op::CumSum(start()),
                            F::RollingCorr
                            | F::RollingBeta
                            | F::RollingCorrWhen
                            | F::RollingBetaWhen => unreachable!("composed above"),
                            F::BarsSince => Op::BarsSince(start()),
                            F::ValueWhen | F::MinSince | F::MaxSince | F::MeanSince => {
                                unreachable!("composed above")
                            }
                            F::Rank => Op::Rank,
                            F::GroupRank => Op::GroupRank,
                            F::Sum => Op::Agg(Agg::Sum),
                            F::Count => Op::Agg(Agg::Count),
                            F::Mean => Op::Agg(Agg::Mean),
                            F::GroupSum => Op::GroupAgg(Agg::Sum),
                            F::GroupCount => Op::GroupAgg(Agg::Count),
                            F::GroupMean => Op::GroupAgg(Agg::Mean),
                            F::TopN => Op::TopN(int(args[1], 0)),
                            F::GroupTopN => Op::GroupTopN(int(args[2], 0)),
                            F::MonthStart => Op::MonthStart,
                            F::SwingPrice
                            | F::SwingSide
                            | F::SwingBars
                            | F::SwingEvent
                            | F::SwingOpen
                            | F::SupertrendLine
                            | F::SupertrendSide
                            | F::KnnEmbed
                            | F::KnnCount
                            | F::KnnDistance => unreachable!("composed above"),
                        };
                        let mut operands = vec![x];
                        if matches!(
                            function,
                            F::GroupRank
                                | F::GroupSum
                                | F::GroupCount
                                | F::GroupMean
                                | F::GroupTopN
                        ) {
                            operands.push(child(self, args[1].expect("key")));
                        }
                        (op, operands, None)
                    }
                }
                NodeKind::Literal(_)
                | NodeKind::Param(_)
                | NodeKind::Timestamp(_)
                | NodeKind::FirstDay => {
                    unreachable!("non-numeric scalars are not evaluated")
                }
                NodeKind::Prev { .. } | NodeKind::Carried(_) => {
                    unreachable!("a carried value is planned with its group")
                }
            }
        };
        let plan_id = self.intern(op, args, decl, lane, interned);
        memo.insert(id, plan_id);
        plan_id
    }

    /// Plan node `node` (of AST node `source`) as an operand of a node of lane kind `lane`:
    /// a market or group value is broadcast to it ([`Op::Broadcast`]), a group's value by
    /// the instrument's key of the group's `sector33` input.
    fn conform(
        &mut self,
        program: &Program,
        decls: &[usize],
        node: usize,
        source: NodeId,
        lane: LaneKind,
        interned: &mut HashMap<String, usize>,
    ) -> usize {
        match self.nodes[node].lane {
            LaneKind::Market if matches!(lane, LaneKind::Instrument | LaneKind::Group) => {
                self.intern(Op::Broadcast, vec![node], None, lane, interned)
            }
            LaneKind::Group if lane == LaneKind::Instrument => {
                let Some(Scope::Group(alias)) = &program.types[source].scope else {
                    unreachable!("a group lane has a group scope");
                };
                let decl = decls[program.decl(alias).expect("checked alias")];
                let key = self.intern(Op::Key, Vec::new(), Some(decl), lane, interned);
                self.intern(Op::Broadcast, vec![node, key], None, lane, interned)
            }
            _ => node,
        }
    }

    /// `rolling_corr(x, y, w)` / `rolling_beta(x, y, w)`: [`Op::Pairs`] over `x` and `y`,
    /// each where the other is known. A day either one is missing is skipped
    /// (docs/spec/dsl.md §6).
    fn pair_moments(
        &mut self,
        function: Function,
        x: usize,
        y: usize,
        w: usize,
        lane: LaneKind,
        interned: &mut HashMap<String, usize>,
    ) -> usize {
        let mut node =
            |plan: &mut Plan, op: Op, args: Vec<usize>| plan.intern(op, args, None, lane, interned);
        let (x, y) = (
            node(self, Op::Joint, vec![x, y]),
            node(self, Op::Joint, vec![y, x]),
        );
        let pair = if function == Function::RollingBeta {
            Pair::Beta
        } else {
            Pair::Corr
        };
        node(self, Op::Pairs(pair, w, false), vec![x, y])
    }

    /// `rolling_corr_when(d, x, y, w)` / `rolling_beta_when(d, x, y, w)`: [`Op::Pairs`] over
    /// the days of the window where the condition `d` is true. A day any of the three is
    /// missing on (an unknown condition too) is skipped, as in `rolling_beta`: the window
    /// reaches back to the observation before it.
    #[allow(clippy::too_many_arguments)]
    fn pair_moments_when(
        &mut self,
        function: Function,
        d: usize,
        x: usize,
        y: usize,
        w: usize,
        lane: LaneKind,
        interned: &mut HashMap<String, usize>,
    ) -> usize {
        let mut node =
            |plan: &mut Plan, op: Op, args: Vec<usize>| plan.intern(op, args, None, lane, interned);
        // Each operand where the other two are known.
        let mut joint = |plan: &mut Plan, v: usize, a: usize, b: usize| {
            let first = node(plan, Op::Joint, vec![v, a]);
            node(plan, Op::Joint, vec![first, b])
        };
        let (dj, xj, yj) = (
            joint(self, d, x, y),
            joint(self, x, y, d),
            joint(self, y, x, d),
        );
        let pair = if function == Function::RollingBetaWhen {
            Pair::Beta
        } else {
            Pair::Corr
        };
        node(self, Op::Pairs(pair, w, true), vec![dj, xj, yj])
    }

    /// The node of `op` over `args` (reading declaration `decl`), shared with an identical
    /// node already in the plan.
    fn intern(
        &mut self,
        op: Op,
        args: Vec<usize>,
        decl: Option<usize>,
        lane: LaneKind,
        interned: &mut HashMap<String, usize>,
    ) -> usize {
        let read_before = args
            .iter()
            .map(|a| self.nodes[*a].lookback)
            .max()
            .unwrap_or(0);
        let op = op.first_after(read_before);
        let key = format!("{op:?}|{args:?}|{decl:?}|{lane:?}");
        match interned.get(&key) {
            Some(&existing) => existing,
            None => {
                let decls = decl.map_or(0, |d| 1u64 << d)
                    | args.iter().fold(0, |m, a| m | self.nodes[*a].decls);
                let inner = |f: fn(&PlanNode) -> usize| {
                    args.iter().map(|a| f(&self.nodes[*a])).max().unwrap_or(0)
                };
                let own = match op {
                    Op::MonthStart => MONTH_LOOKBACK,
                    _ => op.history().unwrap_or(0),
                };
                let lookback = if op.start().is_some() {
                    0
                } else {
                    inner(|n| n.lookback).saturating_add(own).min(LOOKBACK_CAP)
                };
                let mut canonical = format!("{op:?}|{:?}|{lane:?}|", decl.map(|d| self.decls[d]));
                // A restricted primary is another population: its nodes are other nodes.
                if let Some(clauses) = decl.and_then(|d| self.decl_restrictions[d].text()) {
                    canonical.push_str(&format!("{clauses}|"));
                }
                if let Some(population) = &self.population {
                    canonical.push_str(&format!("universe {population}|"));
                }
                for a in &args {
                    for byte in self.ids[*a] {
                        canonical.push_str(&format!("{byte:02x}"));
                    }
                    canonical.push(',');
                }
                self.ids.push(Sha256::digest(canonical.as_bytes()).into());
                self.nodes.push(PlanNode {
                    op,
                    args,
                    lane,
                    decls,
                    lookback,
                });
                interned.insert(key, self.nodes.len() - 1);
                self.nodes.len() - 1
            }
        }
    }

    fn uses(&self, test: impl Fn(&Op) -> bool) -> bool {
        self.nodes.iter().any(|n| test(&n.op))
    }

    /// The fields of declared series the plan reads, each once.
    fn alt_reads(&self) -> Vec<AltField> {
        let mut reads: Vec<AltField> = Vec::new();
        for node in &self.nodes {
            if let Op::Alt(read) = &node.op
                && !reads.contains(read)
            {
                reads.push(read.clone());
            }
        }
        reads
    }

    /// Whether no node reads other lanes than its own: no cross-sectional node and no
    /// group key.
    fn lanes_alone(&self) -> bool {
        self.population.is_none()
            && self
                .nodes
                .iter()
                .all(|node| !node.op.is_cross() && node.op != Op::Key)
    }

    /// The cross-sectional nodes that `root` reads (itself included).
    fn cross_nodes(&self, root: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if std::mem::replace(&mut seen[id], true) {
                continue;
            }
            if self.nodes[id].op.is_cross() {
                out.insert(id);
            }
            stack.extend(&self.nodes[id].args);
        }
        out
    }
}

/// The observation-day grid of one evaluation.
///
/// Days are numbered two ways: by their index among the calendar's observed market days
/// (the calendar index, from 0 at the calendar's first session), and by their index in
/// the grid. A prefix's `start` is the grid index of the grid that computed its state,
/// which starts at the first day the evaluation needs; the derived store keeps states of
/// grids that start at the calendar's first session, so that their numbers are calendar
/// indices. A history's `seen` counts the days it has seen from the grid's first day (a
/// history is never stored).
#[derive(Clone)]
struct Grid {
    /// Grid days (Date32), the warm-up first.
    sessions: Vec<i32>,
    /// Index of the first output day in `sessions`.
    output_start: usize,
    /// The state number of the grid's first day ([`Grid::resume`]); 0 otherwise.
    offset: usize,
    /// State number of each prefix function's start (past the grid when after it).
    starts: HashMap<i64, usize>,
    /// The observed market days of the calendar up to the last output day.
    calendar: Vec<i32>,
    /// Calendar index of the first grid day of the evaluation without resuming (the first
    /// day it needs), and of the first output day.
    first_needed: usize,
    first_output: usize,
    /// Calendar index of each prefix function's start (`calendar.len()` when after it).
    calendar_starts: HashMap<i64, usize>,
    /// The calendar index the windows are aligned to when the grid was started earlier
    /// ([`Grid::start_at`]): the windows from there are those of the grid before, so that
    /// the lanes that need no earlier day are evaluated in the same windows.
    aligned: Option<usize>,
}

/// The calendar of an evaluation of a plan up to its last day, and the history the plan
/// needs in it, before a period start is placed in it ([`Grid::build`]).
struct Needs {
    /// Observed market days of the calendar up to the last day.
    sessions: Vec<i32>,
    /// Sessions before an output day that the roots read.
    root_lookback: usize,
    /// The history functions that make `root_lookback`, outermost first (for the refusal).
    root_chain: Vec<String>,
    /// The earliest calendar index a prefix function's explicit `start` requires history
    /// from (`i64::MAX` when none): negative when it reaches before the calendar.
    start_needed: i64,
    /// Calendar index of each prefix function's start (`sessions.len()` when after it).
    start_index: HashMap<i64, usize>,
}

impl Needs {
    fn new(view: &View, plan: &Plan, to: Date) -> Result<Needs, EvalError> {
        let mut days: Vec<(i32, u8)> = Vec::new();
        for chunk in view.calendar(Date(i32::MIN), Date(i32::MAX)) {
            let columns = qrp_data::CalendarColumns::new(&chunk);
            days.extend(
                columns
                    .session_dates
                    .iter()
                    .copied()
                    .zip(columns.division.iter().copied()),
            );
        }
        let unresolved = || {
            EvalError::new(
                "DSL_UNRESOLVED_CALENDAR",
                format!("暦が {to} まで欠けなく揃っていないため評価できません"),
            )
        };
        let Some(&(first, _)) = days.first() else {
            return Err(unresolved());
        };
        let covered = days
            .iter()
            .position(|(d, _)| *d == to.0)
            .ok_or_else(unresolved)?;
        if days[..=covered]
            .windows(2)
            .any(|pair| pair[1].0 != pair[0].0 + 1)
            || days[covered].0 - first != covered as i32
        {
            return Err(unresolved());
        }
        let sessions: Vec<i32> = days[..=covered]
            .iter()
            .filter(|(_, division)| is_session(*division))
            .map(|(d, _)| *d)
            .collect();
        let roots = |f: fn(&PlanNode) -> usize| {
            plan.roots
                .iter()
                .map(|r| f(&plan.nodes[*r]))
                .max()
                .unwrap_or(0)
        };
        let root_lookback = roots(|n| n.lookback);
        let root_chain = plan
            .roots
            .iter()
            .copied()
            .max_by_key(|r| plan.nodes[*r].lookback)
            .map_or_else(Vec::new, |r| lookback_chain(plan, r));
        let mut start_needed = i64::MAX;
        let mut start_index: HashMap<i64, usize> = HashMap::new();
        for node in &plan.nodes {
            let Some(micros) = node.op.start() else {
                continue;
            };
            if let Some(after) = first_after(micros) {
                start_needed = start_needed.min(0);
                start_index.insert(micros, after);
                continue;
            }
            let day = Date(micros.div_euclid(MICROS_PER_DAY) as i32);
            // A day of the calendar that is not an observed market day stands for the first
            // observed market day after it.
            let in_calendar = micros.rem_euclid(MICROS_PER_DAY) == 0
                && days.binary_search_by_key(&day.0, |(d, _)| *d).is_ok();
            if !in_calendar {
                return Err(EvalError::new(
                    "DSL_INVALID_START",
                    start_refusal(micros, day, days.first().map(|(d, _)| Date(*d))),
                ));
            }
            let index = sessions.partition_point(|d| *d < day.0);
            if index < sessions.len() {
                let lookback = node
                    .args
                    .iter()
                    .map(|&a| plan.nodes[a].lookback)
                    .max()
                    .unwrap_or(0) as i64;
                start_needed = start_needed.min(index as i64 - lookback);
            }
            start_index.insert(micros, index);
        }
        Ok(Needs {
            sessions,
            root_lookback,
            root_chain,
            start_needed,
            start_index,
        })
    }

    /// The first period start that needs no history before the calendar: the session with
    /// `root_lookback` sessions of the calendar before it. `None` when a `start` needs
    /// history before the calendar (no period start helps) or the calendar ends first.
    fn earliest_from(&self) -> Option<i32> {
        if self.start_needed < 0 {
            return None;
        }
        self.sessions.get(self.root_lookback).copied()
    }
}

/// The first day a period of an evaluation of `programs` together ([`evaluate_many`]) up
/// to `to` can start on without `DSL_INSUFFICIENT_HISTORY`: the day the refusal's message
/// names, computed by the same grid. `Ok(None)` when no start up to `to` works (a `start`
/// needs history before the calendar, or the warm-up does not fit). The other refusals of
/// the grid (`DSL_UNRESOLVED_CALENDAR`, `DSL_INVALID_START`) are errors.
/// `start=first` in an [`Op`]: this value plus the sessions after the calendar's first where
/// the function's input can first be read. No timestamp literal reaches it.
const START_FIRST: i64 = i64::MIN;

/// The session index of a `start=first`; `None` for a date.
fn first_after(micros: i64) -> Option<usize> {
    let after = micros.wrapping_sub(START_FIRST) as u64;
    (after <= LOOKBACK_CAP as u64).then_some(after as usize)
}

/// Why a `start` cannot stand on the calendar `first..`: before the data, or not at midnight UTC.
fn start_refusal(micros: i64, day: Date, first: Option<Date>) -> String {
    match first {
        Some(first) if micros.rem_euclid(MICROS_PER_DAY) == 0 && day < first => {
            format!("start（{day}）はデータの暦より前です。{first} 以後にしてください")
        }
        _ => format!("start は暦の日付（その日の00:00 UTC）でなければなりません（{day}）"),
    }
}

pub fn earliest_from(
    programs: &[&Program],
    view: &View,
    to: Date,
) -> Result<Option<Date>, EvalError> {
    let plan = Plan::build_many(programs);
    Ok(Needs::new(view, &plan, to)?.earliest_from().map(Date))
}

/// The history functions on the path from `node` that reads the most observations before a
/// day, outermost first, as the user wrote them (`rolling_max(…, 250)`).
fn lookback_chain(plan: &Plan, mut node: usize) -> Vec<String> {
    let mut chain = Vec::new();
    loop {
        let n = &plan.nodes[node];
        if n.lookback == 0 {
            return chain;
        }
        let label = match &n.op {
            Op::Lag(k) => Some(format!("lag(…, {k})")),
            Op::Difference(k) => Some(format!("difference(…, {k})")),
            Op::PctChange(k) => Some(format!("pct_change(…, {k})")),
            Op::Rolling(Roll::StdPopulation, w) => Some(format!("rolling_std(…, {w}, ddof=0)")),
            Op::Rolling(roll, w) => Some(format!(
                "rolling_{}(…, {w})",
                format!("{roll:?}").to_lowercase()
            )),
            Op::Pairs(pair, w, when) => Some(format!(
                "rolling_{}{}(…, {w})",
                format!("{pair:?}").to_lowercase(),
                if *when { "_when" } else { "" }
            )),
            Op::Rci(w) => Some(format!("rci(…, {w})")),
            Op::MonthStart => Some("month_start(…)".to_owned()),
            _ => None,
        };
        chain.extend(label);
        match n
            .args
            .iter()
            .copied()
            .max_by_key(|a| plan.nodes[*a].lookback)
        {
            Some(next) => node = next,
            None => return chain,
        }
    }
}

impl Grid {
    /// The grid from the first day the evaluation needs; with `full`, from the calendar's
    /// first session (the derived store's grid).
    fn build(
        view: &View,
        plan: &Plan,
        from: Date,
        to: Date,
        full: bool,
    ) -> Result<Grid, EvalError> {
        let needs = Needs::new(view, plan, to)?;
        let from_index = needs.sessions.partition_point(|d| *d < from.0);
        let required = (from_index as i64 - needs.root_lookback as i64).min(needs.start_needed);
        if required < 0 {
            // When only the period's start is too early, name the first day that works.
            let root_lookback = needs.root_lookback;
            let by = if needs.root_chain.is_empty() {
                String::new()
            } else {
                format!("{}で", needs.root_chain.join("・"))
            };
            let earliest = needs.earliest_from().map(Date);
            let mut error = EvalError::new(
                "DSL_INSUFFICIENT_HISTORY",
                match needs.earliest_from() {
                    Some(day) => format!(
                        "暦の先頭より前の履歴が必要な式です（{by}開始日の前に{root_lookback}観測が必要）。開始日を{}以後にしてください",
                        Date(day)
                    ),
                    None => "暦の先頭より前の履歴が必要な式です。期間または `start` を後ろにしてください".to_owned(),
                },
            );
            error.earliest_from = Some(earliest);
            return Err(error);
        }
        let first_needed = required as usize;
        let Needs {
            sessions,
            start_index,
            ..
        } = needs;
        let g0 = if full { 0 } else { first_needed };
        Ok(Grid {
            sessions: sessions[g0..].to_vec(),
            output_start: from_index - g0,
            offset: 0,
            starts: start_index
                .iter()
                .map(|(micros, index)| (*micros, index - g0.min(*index)))
                .collect(),
            calendar: sessions,
            first_needed,
            first_output: from_index,
            calendar_starts: start_index,
            aligned: None,
        })
    }

    /// The calendar index of grid day 0.
    fn first(&self) -> usize {
        self.calendar.len() - self.sessions.len()
    }

    /// The windows of the grid ([`month_windows`]), as they are without resuming: a
    /// resumed grid's first window is the part of the window it starts in from its first
    /// day. Each window is also cut after the grid days in `cuts` (calendar indices: the
    /// derived store's boundaries), so that a state can be taken there.
    fn windows(&self, months: u32, cuts: &BTreeSet<usize>) -> Vec<Range<usize>> {
        let first = self.first();
        let base = self.aligned.unwrap_or_else(|| self.first_needed.min(first));
        // The days before the aligned windows (after an earlier start), then those windows.
        let parts = [first..base.max(first), base..self.calendar.len()];
        let mut out = Vec::new();
        for part in parts.into_iter().filter(|p| !p.is_empty()) {
            for range in month_windows(&self.calendar[part.clone()], months) {
                let (start, end) = (part.start + range.start, part.start + range.end);
                if end <= first {
                    continue;
                }
                let mut at = start.max(first);
                for &cut in cuts.range(at + 1..end) {
                    out.push(at - first..cut - first);
                    at = cut;
                }
                out.push(at - first..end - first);
            }
        }
        out
    }

    /// Restarts the grid at calendar index `seen` from states stored for it (by a grid from
    /// the calendar's first session): the grid holds the days from there, and the states'
    /// day numbers are calendar indices.
    fn resume(&mut self, seen: usize) {
        self.sessions = self.calendar[seen..].to_vec();
        self.output_start = self.first_output - seen;
        self.offset = seen;
        self.starts = self.calendar_starts.clone();
    }

    /// Starts the grid earlier, on calendar index `first` (before its first day), with the
    /// states it starts from.
    fn start_at(&mut self, first: usize) {
        self.aligned = Some(self.first_needed.min(self.first()));
        if self.offset > 0 {
            self.resume(first);
            return;
        }
        self.sessions = self.calendar[first..].to_vec();
        self.output_start = self.first_output - first;
        self.starts = self
            .calendar_starts
            .iter()
            .map(|(micros, index)| (*micros, index - first.min(*index)))
            .collect();
    }
}

/// The observations of each instrument, from the Data Plane's rows: the days an
/// instrument has a price row (and, when the plan reads them, a volume, a turnover and a
/// market capitalization). A history function's input misses at most the days without an
/// observation (docs/spec/dsl.md §6: the days it skips are those whose input is missing
/// data), so that the observations before a day bound how far back its window reaches.
struct Observations<'v, 'w> {
    view: &'v View,
    kinds: Kinds,
    /// The view's observation index, when the observations are of its kinds.
    index: Option<qrp_data::ObservationIndex<'v>>,
    /// The Data Plane's months over the calendar, mapped when first read (and unmapped
    /// with the cell, so that the pages read return).
    whole: &'w OnceCell<Option<Window<'v>>>,
    /// Per instrument: its rows over the calendar, selected when first asked for (one
    /// instrument's selection searches each month's rows instead of indexing them all, and
    /// reads only the months it goes back through).
    lanes: HashMap<usize, (Selection<'w>, Option<Selection<'w>>)>,
    calendar: &'v [i32],
    /// Per lane, its instrument's position among the view's instruments (the index's
    /// order) when the lanes are some of them.
    positions: Option<Vec<usize>>,
}

/// The values a day must have to be an observation besides its price row: those the plan
/// reads among a volume, a turnover and a market capitalization.
#[derive(Clone, Copy)]
struct Kinds {
    volume: bool,
    turnover: bool,
    valuation: bool,
}

impl Kinds {
    fn reads(self) -> qrp_data::Reads {
        qrp_data::Reads {
            volume: self.volume,
            turnover: self.turnover,
            market_cap: self.valuation,
        }
    }
}

impl<'v, 'w> Observations<'v, 'w> {
    fn new(
        view: &'v View,
        whole: &'w OnceCell<Option<Window<'v>>>,
        plan: &Plan,
        calendar: &'v [i32],
        positions: Option<&[usize]>,
    ) -> Self {
        let reads = |f: fn(&BarField) -> bool| plan.uses(|op| matches!(op, Op::Bar(b) if f(b)));
        let kinds = Kinds {
            valuation: reads(|b| *b == BarField::MarketCap),
            volume: reads(|b| matches!(b, BarField::Volume | BarField::AdjVolume)),
            turnover: reads(|b| *b == BarField::Turnover),
        };
        let index = view
            .observations()
            .filter(|index| index.answers(kinds.reads()));
        Observations {
            view,
            kinds,
            positions: positions.filter(|_| index.is_some()).map(<[usize]>::to_vec),
            index,
            whole,
            lanes: HashMap::new(),
            calendar,
        }
    }

    /// The relations whose rows are observations, over `from..=to` of a window of the Data
    /// Plane (`None` when it cannot be mapped).
    fn window(&self, from: Date, to: Date) -> Option<Window<'v>> {
        let relations = Relations {
            daily_market: true,
            daily_valuation: self.kinds.valuation,
            ..Relations::default()
        };
        self.view.window(from, to, relations).ok()
    }

    /// The calendar index of instrument `i`'s (`id`'s) `n`-th observation before calendar
    /// index `day`: its earliest observation when it has fewer, and `day` when it has none.
    /// `near` holds every instrument's rows (`i` by the view's order) from a day at most
    /// `n` days before `day`: an instrument without missing days there is answered from
    /// it alone.
    fn back(
        &mut self,
        i: usize,
        id: &str,
        day: usize,
        n: usize,
        near: Option<&(Selection<'_>, Option<Selection<'_>>)>,
    ) -> usize {
        if n == 0 || day == usize::MAX {
            return day;
        }
        let calendar = self.calendar;
        // From the view's observation index, when the observations are its kinds.
        if let Some(index) = &self.index {
            let position = self.positions.as_ref().map_or(i, |p| p[i]);
            let at = index.nth_before(position, calendar, day, n, self.kinds.reads());
            #[cfg(debug_assertions)]
            {
                let rows = self.by_rows(i, id, day, n, None);
                debug_assert_eq!(at, rows, "{id} {n} before {}", calendar[day]);
            }
            return at;
        }
        self.by_rows(i, id, day, n, near)
    }

    /// [`Observations::back`] of every lane (`days`: per lane, or one day for all) into
    /// `out`.
    fn back_each(
        &mut self,
        ids: &[&str],
        days: &[usize],
        n: usize,
        near: Option<&(Selection<'_>, Option<Selection<'_>>)>,
        out: &mut Vec<usize>,
    ) {
        let day = |l: usize| if days.len() == 1 { days[0] } else { days[l] };
        match &self.index {
            Some(index)
                if days.len() == 1
                    && n > 0
                    && days[0] != usize::MAX
                    && self.positions.is_none() =>
            {
                let reads = self.kinds.reads();
                index.nth_before_each(self.calendar, days[0], n, reads, ids.len(), out);
                #[cfg(debug_assertions)]
                for (l, at) in out.iter().enumerate() {
                    debug_assert_eq!(*at, self.by_rows(l, ids[l], days[0], n, None), "{}", ids[l]);
                }
            }
            _ => {
                out.clear();
                out.extend((0..ids.len()).map(|l| self.back(l, ids[l], day(l), n, near)));
            }
        }
    }

    /// [`Observations::back`] from the instrument's rows.
    fn by_rows(
        &mut self,
        i: usize,
        id: &str,
        day: usize,
        n: usize,
        near: Option<&(Selection<'_>, Option<Selection<'_>>)>,
    ) -> usize {
        let calendar = self.calendar;
        let before = calendar[day];
        let index = |date: i32| calendar.partition_point(|d| *d < date);
        if let Some((market, valuation)) = near
            && let Ok(date) = scan(self.kinds, market, valuation.as_ref(), i, before, n)
        {
            return index(date);
        }
        let (view, wants) = (self.view, self.kinds.valuation);
        let (first, last) = (Date(i32::MIN + 1), Date(*calendar.last().unwrap_or(&0)));
        let whole = self.whole.get_or_init(|| self.window(first, last));
        let (market, valuation) = self.lanes.entry(i).or_insert_with(|| match whole {
            Some(w) => (
                w.daily_market(&[id], first, last),
                wants.then(|| w.daily_valuation(&[id], first, last)),
            ),
            None => (
                view.daily_market(&[id], first, last),
                wants.then(|| view.daily_valuation(&[id], first, last)),
            ),
        });
        match scan(self.kinds, market, valuation.as_ref(), 0, before, n) {
            Ok(date) | Err(Some(date)) => index(date),
            Err(None) => day,
        }
    }
}

/// The date of instrument `i`'s `n`-th observation before `before` among the rows of
/// `market` (and `valuation`); when it has fewer there, `Err` with its earliest. A plan that
/// reads a market capitalization also has price windows, whose observations do not need
/// one (an instrument may have no market capitalization at all): the earlier of the two.
fn scan(
    kinds: Kinds,
    market: &Selection<'_>,
    valuation: Option<&Selection<'_>>,
    i: usize,
    before: i32,
    n: usize,
) -> Result<i32, Option<i32>> {
    let prices = Kinds {
        valuation: false,
        ..kinds
    };
    let by_prices = scan_rows(prices, market, None, i, before, n);
    if !kinds.valuation {
        return by_prices;
    }
    let date = |r: &Result<i32, Option<i32>>| match r {
        Ok(d) => Some(*d),
        Err(e) => *e,
    };
    match (by_prices, scan_rows(kinds, market, valuation, i, before, n)) {
        (Ok(p), Ok(c)) => Ok(p.min(c)),
        // Fewer market capitalizations than `n` among these rows: `Err`, so that a scan of
        // the recent months only goes on to the whole history.
        (p, c) => Err(date(&p).into_iter().chain(date(&c)).min()),
    }
}

/// [`scan`] counting only the rows that have every value `kinds` names.
fn scan_rows(
    kinds: Kinds,
    market: &Selection<'_>,
    valuation: Option<&Selection<'_>>,
    i: usize,
    before: i32,
    n: usize,
) -> Result<i32, Option<i32>> {
    // Every row is an observation unless the plan reads a volume, a turnover or a
    // market capitalization: the `n`-th row before, from the rows' dates.
    if !(kinds.volume || kinds.turnover || kinds.valuation) {
        return market
            .nth_before(i, Date(before), n)
            .map(|d| d.0)
            .map_err(|e| e.map(|d| d.0));
    }
    // The market capitalizations known, newest first, read along the price rows.
    let mut caps = valuation
        .iter()
        .flat_map(|v| v.chunks(i).rev())
        .flat_map(|chunk| {
            let columns = ValuationColumns::new(&chunk);
            let dates = columns.session_dates;
            let caps = columns.market_cap;
            (0..dates.len())
                .rev()
                .filter(move |&row| caps.get(row).is_some())
                .map(move |row| dates[row])
        });
    let mut cap = caps.next();
    let (mut count, mut earliest) = (0, None);
    for chunk in market.chunks(i).rev() {
        let bars = BarColumns::new(&chunk);
        if bars.session_dates.first().is_some_and(|d| *d >= before) {
            continue;
        }
        let end = bars.session_dates.partition_point(|d| *d < before);
        for row in (0..end).rev() {
            let date = bars.session_dates[row];
            if (kinds.volume && bars.volume.get(row).is_none())
                || (kinds.turnover && bars.turnover.get(row).is_none())
            {
                continue;
            }
            if kinds.valuation {
                while cap.is_some_and(|c| c > date) {
                    cap = caps.next();
                }
                if cap != Some(date) {
                    continue;
                }
            }
            count += 1;
            earliest = Some(date);
            if count == n {
                return Ok(date);
            }
        }
    }
    Err(earliest)
}

/// Per node: whether its cell on a day its instrument has no price row is a missing-data
/// reason ([`skipped`]) whatever the days before hold. A price field is `MISSING_ROW` that
/// day; an operation that gives its operand's reason gives a missing-data one when every
/// operand does (a constant has none; a fatal reason of another operand would win,
/// [`combine2`]); a history or prefix function skips the day (its value is the input's
/// reason, or `INCOMPLETE_PREFIX` before its start). The functions that answer for an
/// unknown operand (`is_known`, `if`, `&`, `|`), the fields of other relations (known on
/// days without a price row) and the values of other lanes are not.
fn rowless(plan: &Plan) -> Vec<bool> {
    let mut out = vec![false; plan.nodes.len()];
    // Children precede parents.
    for (id, node) in plan.nodes.iter().enumerate() {
        if node.lane != LaneKind::Instrument {
            continue;
        }
        let constant = |a: &usize| matches!(plan.nodes[*a].op, Op::Const(_));
        let every = !node.args.is_empty() && node.args.iter().all(|a| out[*a]);
        out[id] = match node.op {
            Op::Bar(
                BarField::Open
                | BarField::High
                | BarField::Low
                | BarField::Close
                | BarField::Volume
                | BarField::AdjOpen
                | BarField::AdjHigh
                | BarField::AdjLow
                | BarField::AdjClose
                | BarField::AdjVolume
                | BarField::Turnover,
            ) => true,
            Op::Neg
            | Op::Not
            | Op::Abs
            | Op::Sign
            | Op::Log
            | Op::Sqrt
            | Op::IsFinite
            | Op::Clip(..)
            | Op::Between(..)
            | Op::Digital(..)
            | Op::Linear(..)
            | Op::Normal(..)
            | Op::Joint
            | Op::Lag(_)
            | Op::Difference(_)
            | Op::PctChange(_)
            | Op::Rolling(..)
            | Op::Pairs(..)
            | Op::Rci(_)
            | Op::Wilder(..)
            | Op::Ema(..)
            | Op::CumMax(_)
            | Op::CumSum(_)
            | Op::BarsSince(_) => every,
            Op::Bin(BinaryOp::And | BinaryOp::Or) => false,
            // A constant divisor of 0 is `ZERO_DENOMINATOR` whatever the dividend.
            Op::Bin(op) => {
                let zero = |a: &usize| plan.nodes[*a].op == Op::Const(0.0);
                node.args.iter().any(|a| out[*a])
                    && node.args.iter().all(|a| out[*a] || constant(a))
                    && !(op == BinaryOp::Div && node.args.get(1).is_some_and(zero))
            }
            _ => false,
        };
    }
    out
}

/// Per node and lane, the calendar index of the first day whose value is read
/// (docs/spec/dsl.md §7): the roots' first output day; a history function's input on an
/// instrument from its `n`-th observation before ([`Observations::back`]), so that a window
/// finds its observations past missing days however many there are (an instrument without
/// a row from the day the function is read, as one delisted before, from that day: the
/// function's value is its input's reason there, [`rowless`]), and on the market and
/// group lanes (observed every day) `n` days before; a cross-sectional function's input
/// from the earliest day any lane reads it; a stored node's input from its boundary or its
/// `start` (`month_start`: 23 days before); another node's inputs the same day.
struct LaneNeeds {
    /// Per node: per instrument (an instrument node) or one day (another node); `usize::MAX`
    /// when no root reads it.
    days: Vec<Vec<usize>>,
    /// Per instrument: the first day any of its nodes is read from.
    starts: Vec<usize>,
    /// The first day a market or group node is read from.
    others: usize,
    /// The first day a value that lanes share is read from: a market or group node, or a
    /// cross-sectional one. A window that ends before it reads each instrument alone.
    shared: usize,
    /// Whether the plan has cross-sectional nodes (an instrument's values are then read on
    /// the days other lanes need them: from the first window that reaches `shared`, every
    /// lane is evaluated).
    cross: bool,
    /// Per slot ([`Plan::slot`]): the boundary (calendar index) after which a stored node
    /// takes its stored state; `None` when it computes from the first day.
    begins: Vec<Option<usize>>,
}

impl LaneNeeds {
    /// The days, with each stored node's latest boundary up to the first day it is read
    /// from (`latest(slot, until)`; docs/spec/dsl.md §7): a Preview uses a boundary only
    /// after the node's own first needed day without one (its `start`); with `all` (a
    /// build), every stored node takes a boundary or there are no days (`None`), so that
    /// each state a build stores is computed from a stored one. A history function starts
    /// on the grid's first day with no cells, as without the store: its state is never
    /// stored, and its window is read again from the Data Plane. A stored node whose
    /// boundary is after the first day computes from it with no state and takes the stored
    /// state at its boundary; nothing reads its values before.
    fn new(
        view: &View,
        plan: &Plan,
        grid: &Grid,
        (ids, positions): (&[&str], Option<&[usize]>),
        all: bool,
        mut latest: impl FnMut(usize, usize) -> Option<usize>,
    ) -> Option<LaneNeeds> {
        let whole = OnceCell::new();
        let mut observations = Observations::new(view, &whole, plan, &grid.calendar, positions);
        let instrument = |id: usize| plan.nodes[id].lane == LaneKind::Instrument;
        // One day for all lanes until the lanes of a node differ (most nodes: the instruments
        // without missing days reach back alike).
        let mut days: Vec<Vec<usize>> = vec![vec![usize::MAX]; plan.nodes.len()];
        let lanes = ids.len();
        let widen = |v: &mut Vec<usize>| {
            if v.len() == 1 && lanes > 1 {
                v.resize(lanes, v[0]);
            }
        };
        // The days each lane of a history function reads from, reused.
        let mut backs: Vec<usize> = Vec::new();
        let rowless = rowless(plan);
        for &root in &plan.roots {
            days[root].fill(grid.first_output);
        }
        let mut begins = vec![None; plan.stateful_nodes()];
        // Per history function counted from the rows: its width, the days it is read from
        // and the days it reads from.
        let mut counted: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new();
        // How many history functions of each width the plan has (only a width with two or
        // more keeps what it counted).
        let mut widths: HashMap<usize, usize> = HashMap::new();
        for node in &plan.nodes {
            if let Some(n) = node.op.history() {
                *widths.entry(n).or_default() += 1;
            }
        }
        // Children precede parents: from the last node, every parent is done before its child.
        for id in (0..plan.nodes.len()).rev() {
            let (children, rest) = days.split_at_mut(id);
            let here = &rest[0];
            let Some(&low) = here.iter().min().filter(|d| **d != usize::MAX) else {
                continue;
            };
            let node = &plan.nodes[id];
            let stored = if node.op.stored() {
                // The first day its input is read from without a stored state.
                let fresh = match node.op.start() {
                    Some(micros) => Some(grid.calendar_starts[&micros])
                        .filter(|start| *start < grid.calendar.len()),
                    None => Some(low.saturating_sub(MONTH_LOOKBACK)),
                };
                let slot = plan.slot(id);
                let at = latest(slot, low).filter(|b| all || fresh.is_some_and(|f| *b > f));
                begins[slot] = at;
                match at {
                    Some(at) => Some(Some(at)),
                    None if all => return None,
                    None => Some(fresh),
                }
            } else {
                None
            };
            for &arg in &node.args {
                let child = &mut children[arg];
                let per_lane = instrument(id) && instrument(arg) && !node.op.is_cross();
                match (stored, node.op.history()) {
                    (Some(None), _) => {}
                    (Some(Some(input)), _) => child.iter_mut().for_each(|d| *d = (*d).min(input)),
                    (None, Some(n)) if per_lane => {
                        // Another history function of the same width read from the same days
                        // reaches back to the same days.
                        if let Some((_, _, known)) =
                            counted.iter().find(|(m, days, _)| *m == n && days == here)
                        {
                            backs.clone_from(known);
                        } else {
                            // The rows of the days a window reads without missing days, from a
                            // window of the Data Plane (unmapped once read).
                            let (from, to) = (
                                Date(grid.calendar[low.saturating_sub(n)]),
                                Date(*grid.calendar.last().expect("a day")),
                            );
                            // Without it when the view's observation index answers.
                            let window = observations
                                .index
                                .is_none()
                                .then(|| observations.window(from, to))
                                .flatten();
                            let near = window.as_ref().map(|w| {
                                let valuation = w.daily_valuation(
                                    if observations.kinds.valuation {
                                        ids
                                    } else {
                                        &[]
                                    },
                                    from,
                                    to,
                                );
                                (
                                    w.daily_market(ids, from, to),
                                    observations.kinds.valuation.then_some(valuation),
                                )
                            });
                            observations.back_each(ids, here, n, near.as_ref(), &mut backs);
                            if widths.get(&n).copied().unwrap_or(0) >= 2 {
                                counted.push((n, here.clone(), backs.clone()));
                            }
                        }
                        // An instrument without a row from the day the function is read:
                        // every day read is one the function skips, and reads nothing before.
                        if let Some(index) = &observations.index
                            && node.args.iter().all(|a| rowless[*a])
                        {
                            for (l, back) in backs.iter_mut().enumerate() {
                                let day = if here.len() == 1 { here[0] } else { here[l] };
                                let position = observations.positions.as_ref().map_or(l, |p| p[l]);
                                if day != usize::MAX
                                    && index
                                        .last_row(position)
                                        .is_none_or(|last| last < grid.calendar[day])
                                {
                                    *back = day;
                                }
                            }
                        }
                        if child.len() == 1 && backs.iter().all(|b| Some(b) == backs.first()) {
                            if let Some(&back) = backs.first() {
                                child[0] = child[0].min(back);
                            }
                        } else {
                            widen(child);
                            for (d, back) in child.iter_mut().zip(&backs) {
                                *d = (*d).min(*back);
                            }
                        }
                    }
                    (None, Some(n)) => {
                        let input = low.saturating_sub(n);
                        child.iter_mut().for_each(|d| *d = (*d).min(input));
                    }
                    (None, None) if per_lane && here.len() > 1 => {
                        widen(child);
                        for (d, h) in child.iter_mut().zip(here) {
                            *d = (*d).min(*h);
                        }
                    }
                    (None, None) => child.iter_mut().for_each(|d| *d = (*d).min(low)),
                }
            }
        }
        let mut starts = vec![usize::MAX; ids.len()];
        let mut others = usize::MAX;
        for (id, lanes) in days.iter().enumerate() {
            match plan.nodes[id].lane {
                LaneKind::Instrument if lanes.len() == 1 => {
                    starts.iter_mut().for_each(|s| *s = (*s).min(lanes[0]));
                }
                LaneKind::Instrument => {
                    for (s, d) in starts.iter_mut().zip(lanes) {
                        *s = (*s).min(*d);
                    }
                }
                LaneKind::Scalar => {}
                _ => others = others.min(lanes[0]),
            }
        }
        let cross = plan.nodes.iter().any(|n| n.op.is_cross());
        let shared = plan
            .nodes
            .iter()
            .zip(&days)
            .filter(|(node, _)| node.op.is_cross())
            .filter_map(|(_, days)| days.iter().copied().min())
            .fold(others, usize::min);
        Some(LaneNeeds {
            days,
            starts,
            others,
            shared,
            cross,
            begins,
        })
    }

    /// What makes the evaluation start on `first` ([`LaneNeeds::first`]), for the profile
    /// (counts only): the day (`eval.resume.first`, a calendar index, beside the first
    /// output day `eval.resume.first_output`); the instruments read from it, with a row from
    /// the first output day on or without (`eval.resume.first.lanes.with_rows`,
    /// `.without_rows`; without the view's observation index, `.lanes`); whether a market
    /// or group lane is (`eval.resume.first.other_lanes`); and the nodes that read an
    /// operand from that day and are themselves read later (history and stored functions), by kind
    /// (`eval.resume.first.by.<kind>`, with `.rowless` when every operand is missing data on
    /// a day without a row, [`rowless`], else `.reads_rows`).
    fn emit_first(
        &self,
        view: &View,
        plan: &Plan,
        grid: &Grid,
        positions: Option<&[usize]>,
        first: usize,
    ) {
        let count = |name: std::fmt::Arguments<'_>, n: usize| {
            profile::emit(name, Duration::ZERO, n as u64);
        };
        count(format_args!("eval.resume.first"), first);
        count(format_args!("eval.resume.first_output"), grid.first_output);
        if self.others == first {
            count(format_args!("eval.resume.first.other_lanes"), 1);
        }
        let at_first = || (0..self.starts.len()).filter(|l| self.starts[*l] == first);
        match view.observations() {
            Some(index) => {
                let from = grid.calendar.get(grid.first_output).copied();
                let rows = |l: &usize| {
                    let position = positions.map_or(*l, |p| p[*l]);
                    index
                        .last_row(position)
                        .zip(from)
                        .is_some_and(|(last, from)| last >= from)
                };
                let with = at_first().filter(rows).count();
                count(format_args!("eval.resume.first.lanes.with_rows"), with);
                count(
                    format_args!("eval.resume.first.lanes.without_rows"),
                    at_first().count() - with,
                );
            }
            None => count(format_args!("eval.resume.first.lanes"), at_first().count()),
        }
        let rowless = rowless(plan);
        let earliest = |id: usize| self.days[id].iter().copied().min().unwrap_or(usize::MAX);
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for (id, node) in plan.nodes.iter().enumerate() {
            if node.op.stateful()
                && earliest(id) > first
                && node.args.iter().any(|a| earliest(*a) == first)
            {
                let name = format!("{:?}", node.op);
                let kind = name.split('(').next().unwrap_or("");
                let reads = if node.args.iter().all(|a| rowless[*a]) {
                    "rowless"
                } else {
                    "reads_rows"
                };
                *by.entry(format!("{kind}.{reads}")).or_default() += 1;
            }
        }
        for (kind, n) in by {
            count(format_args!("eval.resume.first.by.{kind}"), n);
        }
    }

    /// Whether node `id` reads an operand on `lane` before calendar day `end`.
    fn reads_before(&self, plan: &Plan, id: usize, lane: usize, end: usize) -> bool {
        plan.nodes[id].args.iter().any(|&a| {
            let days = &self.days[a];
            (if days.len() == 1 { days[0] } else { days[lane] }) < end
        })
    }

    /// The last calendar day any lane starts on (`usize::MAX` when nothing is read).
    fn last(&self) -> usize {
        let others = Some(self.others).filter(|d| *d != usize::MAX);
        self.starts
            .iter()
            .copied()
            .chain(others)
            .max()
            .unwrap_or(usize::MAX)
    }

    /// The first calendar day any lane is read from.
    fn first(&self) -> usize {
        self.starts
            .iter()
            .copied()
            .min()
            .unwrap_or(usize::MAX)
            .min(self.others)
    }
}

/// A cross-sectional result over one window, lane-major (`lane * days + t`).
struct Matrix {
    values: Vec<f64>,
    reasons: Vec<Option<Reason>>,
    admitted: Option<Vec<u32>>,
    excluded: Option<Vec<u32>>,
}

/// A history function's state.
fn history_of(state: &mut NodeState) -> Option<&mut History> {
    match state {
        NodeState::Lag(h)
        | NodeState::Difference(h)
        | NodeState::PctChange(h)
        | NodeState::Rolling(h)
        | NodeState::Rci(h) => Some(h),
        _ => None,
    }
}

/// [`history_of`], to read.
fn history_ref(state: &NodeState) -> Option<&History> {
    match state {
        NodeState::Lag(h)
        | NodeState::Difference(h)
        | NodeState::PctChange(h)
        | NodeState::Rolling(h)
        | NodeState::Rci(h) => Some(h),
        _ => None,
    }
}

/// The states carried into the window being evaluated (at its first day).
struct Carry {
    /// Per lane, per stateful node (by its slot): one lane's states lie together, so that
    /// a lane's evaluation reads them from one place.
    nodes: Vec<Vec<Option<NodeState>>>,
    /// Per instrument (the view's order).
    instruments: Vec<InstrumentState>,
}

/// The states at the end of the window, as its lanes compute them. A node evaluated more
/// than once for a lane in a window (in a cross-sectional argument and in a root) starts
/// each time from the carried state and ends in the same state.
struct Next {
    /// Per lane and stateful node: the state at the end of the window where `computed`
    /// says so, else a state of an earlier window whose buffers the next one reuses.
    nodes: Vec<Vec<Option<NodeState>>>,
    computed: Vec<Vec<bool>>,
    instruments: Vec<InstrumentState>,
}

/// The part of [`Next`] that one evaluation of lanes writes: every lane, or the lanes from
/// `offset` of one chunk of a group evaluated on several threads ([`Parts`]).
struct NextLanes<'n> {
    offset: usize,
    /// The lanes' states from `offset` on, per lane by slot.
    nodes: &'n mut [Vec<Option<NodeState>>],
    computed: &'n mut [Vec<bool>],
    /// The instruments' states from `offset` on.
    instruments: &'n mut [InstrumentState],
}

impl<'n> NextLanes<'n> {
    fn whole(next: &'n mut Next) -> NextLanes<'n> {
        NextLanes {
            offset: 0,
            nodes: &mut next.nodes,
            computed: &mut next.computed,
            instruments: &mut next.instruments,
        }
    }

    /// Lane `lane`'s state of slot `slot`, marked computed.
    fn node(&mut self, slot: usize, lane: usize) -> &mut Option<NodeState> {
        self.computed[lane - self.offset][slot] = true;
        &mut self.nodes[lane - self.offset][slot]
    }

    fn instrument(&mut self, i: usize) -> &mut InstrumentState {
        &mut self.instruments[i - self.offset]
    }

    /// Splits the lanes into parts that start at `starts` (ascending, the first at
    /// `offset`), each up to the next start and the last to the end.
    fn split(&mut self, starts: &[usize]) -> Vec<NextLanes<'_>> {
        fn cut<'s, T>(mut rest: &'s mut [T], offset: usize, starts: &[usize]) -> Vec<&'s mut [T]> {
            let mut out = Vec::with_capacity(starts.len());
            for (c, start) in starts.iter().enumerate() {
                let end = starts
                    .get(c + 1)
                    .map_or(rest.len(), |next| (next - start).min(rest.len()));
                debug_assert!(c > 0 || *start == offset);
                let (head, tail) = std::mem::take(&mut rest).split_at_mut(end);
                out.push(head);
                rest = tail;
            }
            out
        }
        let offset = self.offset;
        let nodes = cut(self.nodes, offset, starts);
        let computed = cut(self.computed, offset, starts);
        let instruments = cut(self.instruments, offset, starts);
        nodes
            .into_iter()
            .zip(computed)
            .zip(instruments)
            .zip(starts)
            .map(|(((nodes, computed), instruments), start)| NextLanes {
                offset: *start,
                nodes,
                computed,
                instruments,
            })
            .collect()
    }
}

/// One window of the grid: its days and mapped rows, and the states it starts from.
struct Context<'a> {
    plan: &'a Plan,
    /// The window's grid days.
    days: usize,
    sessions: &'a [i32],
    /// The grid index of the window's first day.
    base: usize,
    /// Per node and lane, the first day its values are read from ([`LaneNeeds`]); `None`
    /// when every day is computed (a build).
    needs: Option<&'a LaneNeeds>,
    /// The calendar index of grid index 0 ([`Context::base`]).
    shift: usize,
    /// The grid's first day: a row after it on a day that is not an observed market day
    /// refuses the evaluation.
    grid_first: i32,
    ids: &'a [&'a str],
    /// Per instrument: `daily_market` of the window.
    market: Selection<'a>,
    /// Per instrument: `daily_adjustment` of the window (the factors before it are in
    /// [`InstrumentState::factor_product`]).
    factors: Selection<'a>,
    /// Per instrument: `daily_valuation` of the window.
    valuation: Selection<'a>,
    /// Per instrument: `classification` of the window (the row in effect before it is in
    /// [`InstrumentState::group_key`]).
    classification: Selection<'a>,
    /// Per instrument: `fins` of the window (the row in effect before it is in
    /// [`InstrumentState::fins`]).
    fins: Selection<'a>,
    /// Per instrument: `margin_interest` published in the window (the row published last
    /// before it is in [`InstrumentState::margin`]).
    margin: Selection<'a>,
    /// Per instrument: `margin_alert` published in the window (the row published last
    /// before it is in [`InstrumentState::alert`]).
    alert: Selection<'a>,
    /// Per instrument: `short_positions` published in the window (what the reports before
    /// it tell is in [`InstrumentState::short_positions`]).
    short_positions: Selection<'a>,
    /// Sorted group keys (`sector33_code`) of the view up to the last day.
    keys: &'a [String],
    /// The USD/JPY rate of the window's days ([`usdjpy`]): values and reasons; empty when no
    /// node reads it.
    usdjpy: (&'a [f64], &'a [Option<Reason>]),
    /// The declared series' fields the plan reads, for the window's days ([`alt_series`]).
    alt: Vec<(&'a AltField, Vec<AltCells<'a>>)>,
    /// `short_ratio` up to the last day ([`SectorShorts`]); `None` when no node reads it.
    shorts: Option<&'a SectorShorts>,
    /// The indices' bars up to the last day ([`Indices`]); `None` when no node reads one.
    indices: Option<&'a Indices>,
    /// USD/JPY at the two instants of the window's days ([`fx_session`]); empty when no node
    /// reads them.
    fx_session: [(&'a [f64], &'a [Option<Reason>]); 2],
    /// The universe of the window's days, with a primary input.
    qualified: Option<&'a Universe>,
    /// Grid index of each prefix function's start (`grid length` when after the grid).
    starts: &'a HashMap<i64, usize>,
    matrices: Vec<Option<Arc<Matrix>>>,
    carry: &'a Carry,
    next: RefCell<NextLanes<'a>>,
    /// The carried cells joined with a window's first days ([`with_history`]), reused.
    scratch: RefCell<Buf>,
    /// Per node: time and calls in `Lane::eval`, only when `QRP_PROFILE` is set.
    node_times: Option<&'a RefCell<Vec<(Duration, u64)>>>,
}

/// One lane's values and reasons over the window's days.
#[derive(Clone, Debug)]
struct Buf {
    v: Vec<f64>,
    r: Vec<Option<Reason>>,
}

thread_local! {
    /// The buffers of finished lanes, for the next lanes to write into: an evaluation makes
    /// one buffer per node, lane and window. Emptied when the evaluation ends ([`PoolGuard`]).
    static POOL: RefCell<Vec<Buf>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// The most bytes [`POOL`] keeps from one evaluation to the next
    /// ([`with_buffers_kept`]); `None`: the pool is emptied when an evaluation ends.
    static POOL_KEPT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// The bytes of the buffers in [`POOL`].
    static POOL_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with the buffers of the evaluations inside it kept from one to the next, `most`
/// bytes of them at most, and dropped when `f` ends: evaluations of one chunk of bars after
/// another (the same columns, the same length) write into the same memory instead of
/// taking it and giving it back each time. The cells are the same. Of this thread alone.
pub fn with_buffers_kept<T>(most: usize, f: impl FnOnce() -> T) -> T {
    struct Ends(Option<usize>);
    impl Drop for Ends {
        fn drop(&mut self) {
            POOL_KEPT.set(self.0);
            if self.0.is_none() {
                empty_pool();
            }
        }
    }
    let _ends = Ends(POOL_KEPT.replace(Some(most)));
    f()
}

/// Gives the memory of columns that are read no more to the evaluations after, inside
/// [`with_buffers_kept`]; outside it they are dropped.
pub fn give_back(columns: Vec<BarColumn>) {
    if POOL_KEPT.get().is_some() {
        for column in columns {
            Buf {
                v: column.values,
                r: column.reasons,
            }
            .recycle();
        }
    }
}

/// Whether the buffers are kept from one evaluation to the next ([`with_buffers_kept`]).
fn buffers_kept() -> bool {
    POOL_KEPT.get().is_some()
}

fn empty_pool() {
    POOL.with_borrow_mut(Vec::clear);
    POOL_BYTES.set(0);
}

/// The most buffers [`POOL`] keeps.
const POOL_LIMIT: usize = 4096;

/// A pooled buffer of up to twice this many cells serves a column of any length.
const POOL_SMALL: usize = 4096;

/// Empties [`POOL`] when the evaluation that filled it ends, however it ends.
struct PoolGuard;

impl Drop for PoolGuard {
    fn drop(&mut self) {
        if POOL_KEPT.get().is_none() {
            empty_pool();
        }
    }
}

impl Buf {
    /// A buffer of [`POOL`] to hold `days` cells, or a new one. One that holds far more is
    /// left for a longer column: a column from a late bar on, written into the buffer of a
    /// column over every bar, would keep all of that buffer for as long as it lives.
    fn pooled(days: usize) -> Buf {
        let most = days.max(POOL_SMALL).saturating_mul(2);
        POOL.with_borrow_mut(|pool| {
            let fit = pool
                .iter()
                .rposition(|buf| (days..=most).contains(&buf.v.capacity()))?;
            let buf = pool.swap_remove(fit);
            POOL_BYTES.set(POOL_BYTES.get().saturating_sub(buf.bytes()));
            Some(buf)
        })
        .unwrap_or_else(|| Buf {
            v: Vec::with_capacity(days),
            r: Vec::with_capacity(days),
        })
    }

    /// `days` cells of `value` and `reason`, in a pooled buffer when there is one.
    fn of(days: usize, value: f64, reason: Option<Reason>) -> Buf {
        let mut buf = Buf::pooled(days);
        buf.v.clear();
        buf.v.resize(days, value);
        buf.r.clear();
        buf.r.resize(days, reason);
        buf
    }

    fn missing(days: usize, reason: Reason) -> Buf {
        Buf::of(days, f64::NAN, Some(reason))
    }

    /// `days` cells whose contents are not set (a pooled buffer keeps its old cells), for a
    /// kernel that writes every cell's reason and the value of every cell without one
    /// ([`Buf::finish`] then makes the values of the others NaN).
    fn unset(days: usize) -> Buf {
        let mut buf = Buf::pooled(days);
        buf.v.truncate(days);
        buf.v.resize(days, f64::NAN);
        buf.r.truncate(days);
        buf.r.resize(days, None);
        buf
    }

    fn filled(days: usize, value: f64) -> Buf {
        Buf::of(days, value, None)
    }

    /// The bytes the buffer holds.
    fn bytes(&self) -> usize {
        self.v.capacity() * size_of::<f64>() + self.r.capacity() * size_of::<Option<Reason>>()
    }

    /// Gives the buffer back to [`POOL`].
    fn recycle(self) {
        let held = POOL_BYTES.get() + self.bytes();
        if POOL_KEPT.get().is_some_and(|most| held > most) {
            return;
        }
        POOL.with_borrow_mut(|pool| {
            if pool.len() < POOL_LIMIT {
                POOL_BYTES.set(held);
                pool.push(self);
            }
        });
    }

    /// A copy of the cells from `from` on, for one who keeps it: as long as they are, or,
    /// inside [`with_buffers_kept`], in a buffer of [`POOL`] ([`give_back`] returns it).
    fn kept_from(&self, from: usize) -> Buf {
        if POOL_KEPT.get().is_none() {
            return Buf {
                v: self.v[from..].to_vec(),
                r: self.r[from..].to_vec(),
            };
        }
        let mut buf = Buf::pooled(self.v.len() - from);
        buf.v.clear();
        buf.v.extend_from_slice(&self.v[from..]);
        buf.r.clear();
        buf.r.extend_from_slice(&self.r[from..]);
        buf
    }

    /// Non-finite results become `NON_FINITE_RESULT`; unknown values are NaN.
    fn finish(mut self) -> Buf {
        finish_cells(&mut self.sub(..self.v.len()));
        self
    }
}

/// One cell: a known value, or why it is unknown.
pub type Cell = Result<f64, Reason>;

/// One cell of node `node` of `program`, a pointwise operation (a unary or binary operator,
/// or a function of [`Function::is_pointwise`]), from its operands' cells (`y` for a binary
/// operator), computed as an evaluation computes the node: the reasons combined, a zero
/// divisor `ZERO_DENOMINATOR`, a non-finite result `NON_FINITE_RESULT`. A Strategy computes
/// the part of its Exit that reads the held position with it, one held instrument and day
/// at a time.
pub fn pointwise_cell(program: &Program, node: NodeId, x: Cell, y: Option<Cell>) -> Cell {
    Pointwise::of(program, node).cell(x, y)
}

/// A pointwise operation of a program's node, resolved once for [`Pointwise::cell`].
#[derive(Clone, Debug)]
pub struct Pointwise(Op);

impl Pointwise {
    pub fn of(program: &Program, node: NodeId) -> Pointwise {
        let bound = |args: &[Option<NodeId>], i: usize| {
            program
                .static_value(args[i].expect("a checked bound"))
                .expect("a constant bound")
        };
        Pointwise(match &program.source.ast.nodes[node].kind {
            NodeKind::Unary(UnaryOp::Neg, _) => Op::Neg,
            NodeKind::Unary(UnaryOp::Not, _) => Op::Not,
            NodeKind::Binary(op, _, _) => Op::Bin(*op),
            NodeKind::Call(function, _) if function.binary_op().is_some() => {
                Op::Bin(function.binary_op().unwrap())
            }
            NodeKind::Call(function, args) => match function {
                Function::Abs => Op::Abs,
                Function::Sign => Op::Sign,
                Function::Log => Op::Log,
                Function::Sqrt => Op::Sqrt,
                Function::IsFinite => Op::IsFinite,
                Function::IsKnown => Op::IsKnown,
                Function::If => Op::If,
                Function::Clip => Op::Clip(bound(args, 1), bound(args, 2)),
                Function::Between => Op::Between(bound(args, 1), bound(args, 2)),
                Function::DigitalScore => Op::Digital(bound(args, 1), bound(args, 2)),
                Function::LinearScore => Op::Linear(bound(args, 1), bound(args, 2)),
                Function::NormalScore => Op::Normal(bound(args, 1), bound(args, 2)),
                other => panic!("`{}` is not a pointwise function", other.name()),
            },
            other => panic!("not a pointwise operation: {other:?}"),
        })
    }

    /// The operation's cell of its operands' (`y` for a binary operator).
    #[inline]
    pub fn cell(&self, x: Cell, y: Option<Cell>) -> Cell {
        scalar(&self.0, x, y)
    }

    /// [`Pointwise::cell`] of each cell of `x` (with the cell of `y` at the same place, for a
    /// binary operator), appended to `out`: the same cells, the operation told apart once
    /// for all of them.
    pub fn cells(&self, x: &[Cell], y: Option<&[Cell]>, out: &mut Vec<Cell>) {
        // Inlined with the operation written out, each arm is the loop of that operation alone.
        #[inline(always)]
        fn two(op: &Op, x: &[Cell], y: &[Cell], out: &mut Vec<Cell>) {
            out.extend(
                x.iter()
                    .zip(y)
                    .map(|(&x, &y)| scalar_inline(op, x, Some(y))),
            );
        }
        #[inline(always)]
        fn one(op: &Op, x: &[Cell], out: &mut Vec<Cell>) {
            out.extend(x.iter().map(|&x| scalar_inline(op, x, None)));
        }
        macro_rules! binary {
            ($y:expr, $($name:ident),*) => {
                match &self.0 {
                    $(Op::Bin(BinaryOp::$name) => two(&Op::Bin(BinaryOp::$name), x, $y, out),)*
                    op => two(op, x, $y, out),
                }
            };
        }
        match y {
            Some(y) => {
                assert_eq!(x.len(), y.len());
                binary!(
                    y, Add, Sub, Mul, Div, Lt, Le, Gt, Ge, Eq, Ne, And, Or, Max, Min
                )
            }
            None => match &self.0 {
                Op::Neg => one(&Op::Neg, x, out),
                Op::Not => one(&Op::Not, x, out),
                op => one(op, x, out),
            },
        }
    }

    /// Whether the operation has three operands (`if`), for [`Pointwise::cell3`].
    pub fn is_ternary(&self) -> bool {
        self.0 == Op::If
    }

    /// `if`'s cell of the condition's and the branches' cells: the selected branch's cell
    /// as it is (the other branch's unknown is ignored), or the condition's reason when the
    /// condition is unknown.
    #[inline]
    pub fn cell3(&self, condition: Cell, then: Cell, otherwise: Cell) -> Cell {
        debug_assert!(self.is_ternary());
        match condition {
            Ok(c) if c != 0.0 => then,
            Ok(_) => otherwise,
            Err(reason) => Err(reason),
        }
    }
}

/// [`apply`] of one cell (no buffer): the same reasons and values.
#[inline]
fn scalar(op: &Op, x: Cell, y: Option<Cell>) -> Cell {
    scalar_inline(op, x, y)
}

/// [`scalar`], always inlined: where the caller knows the operation, only its arm is left.
#[inline(always)]
fn scalar_inline(op: &Op, x: Cell, y: Option<Cell>) -> Cell {
    #[inline(always)]
    fn done(v: f64) -> Cell {
        if v.is_finite() {
            Ok(v)
        } else {
            Err(Reason::NonFiniteResult)
        }
    }
    if let Op::Bin(_) | Op::Joint = op {
        let y = y.expect("a second operand");
        let (a, b) = match (x, y) {
            (Ok(a), Ok(b)) => (a, b),
            (x, y) => {
                // Three-valued logic: a known operand that decides the result decides it.
                match op {
                    Op::Bin(BinaryOp::Or)
                        if x.is_ok_and(|v| v != 0.0) || y.is_ok_and(|v| v != 0.0) =>
                    {
                        return Ok(1.0);
                    }
                    Op::Bin(BinaryOp::And) if x == Ok(0.0) || y == Ok(0.0) => return Ok(0.0),
                    _ => {}
                }
                let r = combine2(x.err(), y.err());
                let r = if matches!(op, Op::Bin(BinaryOp::Div)) && y == Ok(0.0) {
                    combine2(r, Some(Reason::ZeroDenominator))
                } else {
                    r
                };
                return Err(r.expect("an unknown operand"));
            }
        };
        let Op::Bin(op) = op else {
            return done(a);
        };
        return match op {
            BinaryOp::Add => done(a + b),
            BinaryOp::Sub => done(a - b),
            BinaryOp::Max => done(a.max(b)),
            BinaryOp::Min => done(a.min(b)),
            BinaryOp::Mul => done(a * b),
            BinaryOp::Div if b == 0.0 => Err(Reason::ZeroDenominator),
            BinaryOp::Div => done(a / b),
            BinaryOp::Lt => Ok(f64::from(a < b)),
            BinaryOp::Le => Ok(f64::from(a <= b)),
            BinaryOp::Gt => Ok(f64::from(a > b)),
            BinaryOp::Ge => Ok(f64::from(a >= b)),
            BinaryOp::Eq => Ok(f64::from(a == b)),
            BinaryOp::Ne => Ok(f64::from(a != b)),
            BinaryOp::And => Ok(f64::from(a != 0.0 && b != 0.0)),
            BinaryOp::Or => Ok(f64::from(a != 0.0 || b != 0.0)),
        };
    }
    if let Op::IsKnown = op {
        return Ok(f64::from(x.is_ok()));
    }
    let v = x?;
    match *op {
        Op::Neg => done(-v),
        Op::Not => done(f64::from(v == 0.0)),
        Op::Abs => done(v.abs()),
        Op::Sign => done(sign(v)),
        Op::Log if v <= 0.0 => Err(Reason::DomainError),
        Op::Log => done(v.ln()),
        Op::Sqrt if v < 0.0 => Err(Reason::DomainError),
        Op::Sqrt => done(v.sqrt()),
        Op::IsFinite => done(f64::from(v.is_finite())),
        Op::Clip(lo, hi) => done(v.clamp(lo, hi)),
        Op::Between(lo, hi) | Op::Digital(lo, hi) => done(between(v, lo, hi)),
        Op::Linear(lo, hi) => done(linear(v, lo, hi)),
        Op::Normal(center, width) => done(normal(v, center, width)),
        _ => unreachable!("not a pointwise operation"),
    }
}

/// Observations before an output day that the expression's value of that day reads (the
/// warm-up of docs/spec/feature.md §3). History that a prefix function needs before its
/// explicit `start` is not included; it depends on where `start` lies in the calendar.
pub fn warmup_observations(program: &Program) -> usize {
    let plan = Plan::build(program);
    plan.nodes[plan.roots[0]].lookback
}

/// The state that an evaluation of `programs` together carries per instrument from one
/// window to the next: per stateful instrument node of their plan (identical
/// subexpressions once), the cells it keeps (a history function its window's; a prefix
/// function or `month_start`, a few numbers, counted as [`STORED_CELLS`]) and the programs
/// that read it. A caller bounds the memory of evaluating many programs at once by these.
pub fn lane_states(programs: &[&Program]) -> Vec<(usize, Vec<usize>)> {
    let plan = Plan::build_many(programs);
    let mut readers: Vec<Vec<usize>> = vec![Vec::new(); plan.nodes.len()];
    for (k, &root) in plan.roots.iter().enumerate() {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if readers[id].last() != Some(&k) {
                readers[id].push(k);
                stack.extend(plan.nodes[id].args.iter().copied());
            }
        }
    }
    plan.nodes
        .iter()
        .zip(readers)
        .filter(|(node, _)| node.lane == LaneKind::Instrument && node.op.stateful())
        .map(|(node, readers)| {
            let cells = node.op.history().map(|n| n * node.op.stride());
            (cells.unwrap_or(STORED_CELLS), readers)
        })
        .collect()
}

/// The cells [`lane_states`] counts for a state that is not a history.
pub const STORED_CELLS: usize = 4;

/// The bytes one cell of a state takes per instrument: a value, its reason and the
/// allocation around them (measured 2026-10-25: about 19 bytes for windows of 200).
pub const STATE_CELL_BYTES: usize = 24;

/// Whether a prefix function with an explicit `start` reads every observation from that
/// day on, which `warmup_observations` leaves out.
pub fn reads_from_start(program: &Program) -> bool {
    Plan::build(program)
        .nodes
        .iter()
        .any(|n| n.op.start().is_some())
}

/// Evaluates `program` and calls `sink` once per target lane and window ([`LaneOutput`]).
pub fn evaluate(
    program: &Program,
    view: &View,
    request: &Request,
    mut sink: impl FnMut(LaneOutput<'_>),
) -> Result<Evaluation, EvalError> {
    let root = Root {
        program,
        primary_admission: request.primary_admission,
    };
    // Nothing reads the windows: the named instruments may be evaluated alone.
    let windows = Windows {
        on_window: |_: &WindowOutput<'_>| {},
        alone: true,
        on_blocks: None,
    };
    run(
        &[root],
        view,
        request,
        |_, lane| sink(lane),
        windows,
        None,
        None,
        None,
    )
    .map(|(evaluation, _)| evaluation)
}

/// One expression of [`evaluate_many`]: the program and whether its Instrument output is
/// unknown outside the universe (as [`Request::primary_admission`]).
#[derive(Clone, Copy, Debug)]
pub struct Root<'a> {
    pub program: &'a Program,
    pub primary_admission: bool,
}

fn unavailable(error: qrp_data::Error) -> EvalError {
    EvalError::new(
        "DATA_PLANE_UNAVAILABLE",
        format!("Data Planeのファイルを読めません: {error}"),
    )
}

/// What the rows before the grid (and, for the group keys, up to the last day) give the
/// evaluation: the sorted group keys and each instrument's state at the grid's first day.
/// Read month by month, each month's files mapped alone.
fn history(
    view: &View,
    ids: &[&str],
    plan: &Plan,
    grid_first: Date,
    to: Date,
) -> Result<(Vec<String>, Vec<InstrumentState>), EvalError> {
    let mut states = vec![InstrumentState::default(); ids.len()];
    let reads_keys = plan.uses(|op| matches!(op, Op::Key));
    let reads_adjusted = plan.uses(|op| matches!(op, Op::Bar(f) if f.adjusted()));
    let reads_scale = plan.uses(|op| matches!(op, Op::Bar(f) if f.classified()));
    let reads_fins = plan.uses(|op| matches!(op, Op::Bar(f) if f.fins()));
    let reads_margin = plan.uses(|op| matches!(op, Op::Bar(f) if f.margin()));
    let reads_alert = plan.uses(|op| matches!(op, Op::Bar(f) if f.alert()));
    let reads_short_positions = plan.uses(|op| matches!(op, Op::Bar(f) if f.short_positions()));
    let secondary_sector = plan
        .decls
        .iter()
        .any(|(interface, primary)| !primary && *interface == Interface::Sector33);
    let classified = reads_keys || secondary_sector || reads_scale;
    let mut keys: BTreeSet<String> = BTreeSet::new();
    let Some((first, _)) = view.monthly_span() else {
        return Ok((Vec::new(), states));
    };
    // The group keys are those of every row up to the last day; the states need the rows
    // before the grid only.
    let last = if reads_keys {
        to
    } else if reads_adjusted
        || secondary_sector
        || reads_scale
        || reads_fins
        || reads_margin
        || reads_alert
        || reads_short_positions
    {
        Date(grid_first.0 - 1)
    } else {
        return Ok((Vec::new(), states));
    };
    let before = Date(grid_first.0 - 1);
    for month in first.month()..=last.month() {
        schedule::checkpoint();
        let from = Date::first_of_month(month).max(first);
        let until = Date(Date::first_of_month(month + 1).0 - 1).min(last);
        let relations = Relations {
            classification: classified,
            daily_adjustment: reads_adjusted && from <= before,
            fins: reads_fins && from <= before,
            margin_interest: reads_margin && from <= before,
            margin_alert: reads_alert && from <= before,
            short_positions: reads_short_positions && from <= before,
            ..Relations::default()
        };
        let window = view.window(from, until, relations).map_err(unavailable)?;
        if classified {
            let classification = window.classification(ids, from, until);
            for (i, state) in states.iter_mut().enumerate() {
                for chunk in classification.chunks(i) {
                    let columns = ClassificationColumns::new(&chunk);
                    for row in 0..chunk.len() {
                        let code = columns.sector33_code.get(row);
                        if reads_keys
                            && let Some(code) = code
                            && !keys.contains(code)
                        {
                            keys.insert(code.to_owned());
                        }
                        if columns.effective_from[row] > before.0 {
                            continue;
                        }
                        state.classified = true;
                        if reads_scale {
                            state.topix100 =
                                Some(class_condition(BarField::Topix100, &columns, row));
                            state.loanable =
                                Some(class_condition(BarField::Loanable, &columns, row));
                            state.market_code = Some(market_code(&columns, row));
                            state.sector_code = Some(sector_code(&columns, row));
                        }
                        if reads_keys
                            && state.group_key.as_ref().map(Option::as_deref) != Some(code)
                        {
                            state.group_key = Some(code.map(str::to_owned));
                        }
                    }
                }
            }
        }
        if reads_fins && from <= before {
            let fins = window.fins(ids, from, until.min(before));
            for (i, state) in states.iter_mut().enumerate() {
                if let Some(chunk) = fins.chunks(i).last() {
                    let columns = FinsColumns::new(&chunk);
                    let row = chunk.len() - 1;
                    state.fins = Some(std::array::from_fn(|k| columns.numbers[k].get(row)));
                    state.fins_period = period_number(columns.period.get(row));
                }
            }
        }
        if reads_margin && from <= before {
            let margin = window.margin_interest(ids, from, until.min(before));
            for (i, state) in states.iter_mut().enumerate() {
                if let Some(row) = margin
                    .chunks(i)
                    .last()
                    .and_then(|chunk| last_margin(&chunk))
                {
                    state.margin = Some(row);
                }
            }
        }
        if reads_alert && from <= before {
            let alert = window.margin_alert(ids, from, until.min(before));
            for (i, state) in states.iter_mut().enumerate() {
                if let Some(row) = alert.chunks(i).last().and_then(|chunk| last_alert(&chunk)) {
                    state.alert = Some(row);
                }
            }
        }
        if reads_short_positions && from <= before {
            let reports = window.short_positions(ids, from, until.min(before));
            for (i, state) in states.iter_mut().enumerate() {
                for chunk in reports.chunks(i) {
                    told_short_positions(&mut state.short_positions, &chunk);
                }
            }
        }
        if reads_adjusted && from <= before {
            let factors = window.daily_adjustment(ids, from, until.min(before));
            for (i, state) in states.iter_mut().enumerate() {
                for chunk in factors.chunks(i) {
                    let columns = FactorColumns::new(&chunk);
                    for row in 0..chunk.len() {
                        if let Some(factor) = columns.adjustment_factor.get(row) {
                            state.factor_product *= factor;
                        }
                    }
                }
            }
        }
    }
    Ok((keys.into_iter().collect(), states))
}

/// The group keys (`sector33` codes) of the view up to `to` that an evaluation of `plan`
/// with `to` as its last day numbers its group lanes by.
pub(crate) fn period_keys(view: &View, plan: &Plan, to: Date) -> Result<Vec<String>, EvalError> {
    let ids: Vec<&str> = view.instrument_ids().collect();
    // No row is before the grid: the instruments' states are not read.
    Ok(history(view, &ids, plan, Date(i32::MIN + 1), to)?.0)
}

/// Evaluates several expressions over the same days and targets as one plan: a node
/// with the same canonical form (see [`Plan`]) is computed once per lane for all of them,
/// and the price rows and the universe are read once. Each expression's values are those
/// [`evaluate`] gives it alone. `request.primary_admission` is not used; each root has its
/// own.
///
/// The grid is evaluated window by window (see the module). `sink(k, lane)` receives root
/// `k`'s lanes of each window in target order, and `on_window` each window with output
/// days after its lanes, while its files are still mapped. Roots whose output is the same
/// as an earlier root's (the same node and admission) are not output; the returned list
/// names, per root, the first root with the same output (itself when none).
///
/// Cross-sectional nodes are kept for every day of the window and every instrument; roots
/// are taken in groups that together read no more of them than the root that reads the
/// most, and a node's matrix is freed after the last group that reads it, so the batch
/// holds no more of them at once than the largest single evaluation.
///
/// When the view has a derived store ([`View::derived_root`]) holding the states of every
/// stateful node of the plan at a day after the first day the evaluation needs and not
/// after its first output day ([`crate::derived`]), the grid starts at that day from
/// those states instead; the values are the same.
pub fn evaluate_many(
    roots: &[Root<'_>],
    view: &View,
    request: &Request,
    sink: impl FnMut(usize, LaneOutput<'_>),
    on_window: impl FnMut(&WindowOutput<'_>),
) -> Result<(Evaluation, Vec<usize>), EvalError> {
    run(
        roots,
        view,
        request,
        sink,
        Windows::all(on_window),
        None,
        None,
        None,
    )
}

/// [`evaluate_many`], except that the lanes of an instrument group evaluated in chunks on
/// the job's free rooms go to `chunks` from the thread that evaluated them, in no order;
/// the other lanes go to `sink` as in [`evaluate_many`] (each lane by one of the two, in
/// a window all of a root's lanes by the same one). After an error, `chunks` may have
/// received lanes that come after it.
pub fn evaluate_many_unordered(
    roots: &[Root<'_>],
    view: &View,
    request: &Request,
    sink: impl FnMut(usize, LaneOutput<'_>),
    chunks: &ChunkSink<'_>,
    on_window: impl FnMut(&WindowOutput<'_>),
) -> Result<(Evaluation, Vec<usize>), EvalError> {
    run(
        roots,
        view,
        request,
        sink,
        Windows::all(on_window),
        None,
        Some(chunks),
        None,
    )
}

/// [`evaluate_many_unordered`] for a caller that reads a window's universe only at the rows of
/// the targets (`request.targets` named instruments): when no root reads another lane than its
/// own ([`lanes_alone`]) only those instruments are evaluated, and the window's universe holds
/// their rows in the targets' order (`Universe::instruments()` is the number of targets);
/// otherwise, as in [`evaluate_many_unordered`], the universe holds every instrument of the view,
/// by the view's order. The values are the same either way.
pub fn evaluate_many_unordered_alone(
    roots: &[Root<'_>],
    view: &View,
    request: &Request,
    sink: impl FnMut(usize, LaneOutput<'_>),
    chunks: &ChunkSink<'_>,
    on_window: impl FnMut(&WindowOutput<'_>),
) -> Result<(Evaluation, Vec<usize>), EvalError> {
    run(
        roots,
        view,
        request,
        sink,
        Windows {
            on_window,
            alone: true,
            on_blocks: None,
        },
        None,
        Some(chunks),
        None,
    )
}

/// Whether no root of `roots` reads another instrument's value than its own (no
/// cross-sectional function, no group key): each instrument can then be evaluated alone.
pub fn lanes_alone(roots: &[Root<'_>]) -> bool {
    let programs: Vec<&Program> = roots.iter().map(|r| r.program).collect();
    Plan::build_many(&programs).lanes_alone()
}

/// [`evaluate_many_unordered`], telling `on_blocks` before any lane is output how the
/// evaluation splits the output days: the index among the output days of each window's
/// first output day, ascending from 0. A caller that lays its files out in these blocks
/// receives each window's lanes as whole blocks.
pub fn evaluate_many_unordered_in_blocks(
    roots: &[Root<'_>],
    view: &View,
    request: &Request,
    sink: impl FnMut(usize, LaneOutput<'_>),
    chunks: &ChunkSink<'_>,
    on_blocks: &mut dyn FnMut(&[usize]),
    on_window: impl FnMut(&WindowOutput<'_>),
) -> Result<(Evaluation, Vec<usize>), EvalError> {
    run(
        roots,
        view,
        request,
        sink,
        Windows {
            on_window,
            alone: false,
            on_blocks: Some(on_blocks),
        },
        None,
        Some(chunks),
        None,
    )
}

/// The nodes an evaluation of `programs` together computes (the ones they share once).
pub fn plan_nodes(programs: &[&Program]) -> usize {
    Plan::build_many(programs).nodes.len()
}

/// The refusals of [`run`]'s grid for a build of `plan` up to `last` (`DSL_INVALID_START`,
/// `DSL_INSUFFICIENT_HISTORY`, `DSL_UNRESOLVED_CALENDAR`), without evaluating: the derived
/// store leaves a definition refused this way out of the plan it builds for the others.
pub(crate) fn check_build(view: &View, plan: &Plan, last: Date) -> Result<(), EvalError> {
    Grid::build(view, plan, last, last, true).map(|_| ())
}

/// [`Build::on_capture`].
pub(crate) type OnCapture<'b> =
    dyn FnMut(usize, &[Vec<Option<NodeState>>], &[bool], &[String]) -> Result<(), EvalError> + 'b;

/// What the derived store's build asks of [`run`] besides an evaluation: a grid from the
/// calendar's first session (or from the stored states), and the states of the stored
/// nodes ([`Plan::stored`]) after the grid days numbered in `captures` (calendar indices).
pub(crate) struct Build<'b> {
    pub captures: BTreeSet<usize>,
    /// Receives each captured calendar index, the states by lane and slot (an instrument
    /// lane by the view's instruments, the market at lane 0, a group lane by the index of
    /// its key), per slot whether every lane of its kind (the view's instruments, the
    /// market, the period's keys) was computed in every window so far (only such states are
    /// stored), and the period's group keys.
    pub on_capture: &'b mut OnCapture<'b>,
    /// Set by [`run`]: the calendar index of its first day when it resumed from stored
    /// states (0 otherwise).
    pub resumed_from: usize,
}

/// Per root: whether its Instrument output is admitted by the universe (its program has a
/// primary input), and the first root with the same output (its own index when none
/// before it has).
fn outputs(roots: &[Root<'_>], plan: &Plan) -> (Vec<bool>, Vec<usize>) {
    let root_lane = |k: usize| plan.nodes[plan.roots[k]].lane;
    let admits: Vec<bool> = roots
        .iter()
        .enumerate()
        .map(|(k, r)| {
            r.primary_admission
                && r.program.source.decls.iter().any(|d| d.primary)
                && root_lane(k) == LaneKind::Instrument
        })
        .collect();
    let same_as: Vec<usize> = (0..roots.len())
        .map(|k| {
            (0..=k)
                .find(|&j| plan.roots[j] == plan.roots[k] && admits[j] == admits[k])
                .expect("k itself")
        })
        .collect();
    (admits, same_as)
}

/// Per root, the first root with the same output: [`evaluate_many`] outputs the lanes of
/// roots that compute the same series once, under the first of them (programs written
/// differently, a Feature's `input` and a Strategy's `import` of the same data for
/// example, may compute the same series).
pub fn same_outputs(roots: &[Root<'_>]) -> Vec<usize> {
    let programs: Vec<&Program> = roots.iter().map(|r| r.program).collect();
    outputs(roots, &Plan::build_many(&programs)).1
}

/// What [`run`] gives each window, and whether it may evaluate named instruments alone
/// (`alone`: nothing reads a window's instruments by the view's order).
pub(crate) struct Windows<'b, F> {
    pub on_window: F,
    pub alone: bool,
    /// Receives the first output day of each window that has output days, before the first
    /// window ([`evaluate_many_unordered_in_blocks`]).
    pub on_blocks: Option<&'b mut OnBlocks<'b>>,
}

/// [`Windows::on_blocks`].
pub(crate) type OnBlocks<'b> = dyn FnMut(&[usize]) + 'b;

impl<F: FnMut(&WindowOutput<'_>)> Windows<'_, F> {
    pub(crate) fn all(on_window: F) -> Self {
        Windows {
            on_window,
            alone: false,
            on_blocks: None,
        }
    }
}

/// Which instruments are members of the dynamic population of a `universe(…)` on which days
/// (docs/spec/dsl.md §5): the days of `sessions` (ascending) for each instrument of the view,
/// in the view's order. A day outside `sessions` is not a member.
pub(crate) struct Membership {
    sessions: Vec<i32>,
    /// Instrument-major: `member[i * sessions.len() + t]` is 1 when instrument `i` is a member
    /// on `sessions[t]`.
    member: Vec<u8>,
    instruments: usize,
    /// The identity of the stage (its program's digest): nodes judged over this population
    /// are other nodes ([`Plan`]).
    key: String,
}

impl Membership {
    /// Takes the instruments that are not members on a day of `sessions` out of `reasons`
    /// (`reasons[i * sessions.len() + t]`, the universe of one window): the reason is
    /// `MarketNotSelected` where the static rules qualified it.
    fn apply(&self, reasons: &mut [QualificationReason], sessions: &[i32], instruments: usize) {
        let days = sessions.len();
        let columns: Vec<Option<usize>> = sessions
            .iter()
            .map(|day| self.sessions.binary_search(day).ok())
            .collect();
        for i in 0..instruments.min(self.instruments) {
            let row = &self.member[i * self.sessions.len()..(i + 1) * self.sessions.len()];
            for (t, reason) in reasons[i * days..(i + 1) * days].iter_mut().enumerate() {
                if *reason == QualificationReason::Qualified
                    && !columns[t].is_some_and(|column| row[column] == 1)
                {
                    *reason = QualificationReason::MarketNotSelected;
                }
            }
        }
        // Instruments the membership does not cover (it was made for fewer) are not members.
        for i in self.instruments.min(instruments)..instruments {
            for reason in &mut reasons[i * days..(i + 1) * days] {
                if *reason == QualificationReason::Qualified {
                    *reason = QualificationReason::MarketNotSelected;
                }
            }
        }
    }
}

/// The members of one stage of a dynamic population: the days of `from..=to` (or the first
/// days a period can start on, when the stage needs history before `from`) on which
/// `program`, a Condition of each instrument, is true over the universe limited to
/// `limit_to`. An instrument whose value is unknown on a day is not a member that day.
fn stage_membership(
    program: &Program,
    view: &View,
    from: Date,
    to: Date,
    limit_to: Option<&Membership>,
) -> Result<Membership, EvalError> {
    let attempt = |from: Date| -> Result<(Vec<Vec<u8>>, Evaluation), EvalError> {
        let root = Root {
            program,
            primary_admission: true,
        };
        let request = Request {
            from,
            to,
            targets: Targets::Every,
            primary_admission: true,
        };
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let (evaluation, _) = run(
            &[root],
            view,
            &request,
            |_, lane: LaneOutput<'_>| {
                if rows.len() <= lane.position {
                    rows.resize(lane.position + 1, Vec::new());
                }
                debug_assert_eq!(rows[lane.position].len(), lane.first_day);
                rows[lane.position].extend(
                    lane.values
                        .iter()
                        .zip(lane.reasons)
                        .map(|(v, r)| u8::from(r.is_none() && *v == 1.0)),
                );
            },
            Windows::all(|_: &WindowOutput<'_>| {}),
            None,
            None,
            limit_to,
        )?;
        Ok((rows, evaluation))
    };
    let (rows, evaluation) = match attempt(from) {
        Err(EvalError {
            code: "DSL_INSUFFICIENT_HISTORY",
            earliest_from: Some(Some(day)),
            ..
        }) if day > from && day <= to => attempt(day)?,
        other => other?,
    };
    let sessions: Vec<i32> = evaluation.sessions.iter().map(|d| d.0).collect();
    let days = sessions.len();
    let instruments = rows.len();
    let mut member = Vec::with_capacity(instruments * days);
    for row in &rows {
        debug_assert_eq!(row.len(), days);
        member.extend_from_slice(row);
        member.resize(member.len() + days.saturating_sub(row.len()), 0);
    }
    Ok(Membership {
        sessions,
        member,
        instruments,
        key: program.digest().to_owned(),
    })
}

/// The members of `population` on the days of `from..=to`: the first stage over the static
/// population, the second counted over the instruments the first lets in.
fn population_membership(
    population: &Population,
    view: &View,
    from: Date,
    to: Date,
) -> Result<Membership, EvalError> {
    let first = match &population.stage1 {
        Some(program) => Some(stage_membership(program, view, from, to, None)?),
        None => None,
    };
    match &population.stage2 {
        Some(program) => stage_membership(program, view, from, to, first.as_ref()),
        None => Ok(first.expect("a population has a stage")),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    roots: &[Root<'_>],
    view: &View,
    request: &Request,
    mut sink: impl FnMut(usize, LaneOutput<'_>),
    windows: Windows<'_, impl FnMut(&WindowOutput<'_>)>,
    mut build: Option<&mut Build<'_>>,
    chunk_sink: Option<&ChunkSink<'_>>,
    limit_to: Option<&Membership>,
) -> Result<(Evaluation, Vec<usize>), EvalError> {
    let _pool = PoolGuard;
    let started = profile::start();
    let programs: Vec<&Program> = roots.iter().map(|r| r.program).collect();
    let population = programs.first().and_then(|p| p.population.clone());
    if programs
        .iter()
        .any(|p| p.population_digest() != programs[0].population_digest())
    {
        return Err(EvalError::new(
            "DSL_RESTRICTION_MIXED",
            "同じ評価の式で `universe(…)` の動的な項が違います（母集団は評価ごとに1つです）",
        ));
    }
    let plan = Plan::build_with(&programs, limit_to);
    schedule::checkpoint();
    let mut grid = Grid::build(view, &plan, request.from, request.to, build.is_some())?;
    schedule::checkpoint();
    let warmup = grid.first_output - grid.first_needed;
    profile::phase("eval.plan_grid", started);
    let root_lane = |k: usize| plan.nodes[plan.roots[k]].lane;
    for k in 0..roots.len() {
        match (&request.targets, root_lane(k)) {
            (Targets::Instruments(_), LaneKind::Instrument)
            | (Targets::Market, LaneKind::Market)
            | (Targets::Groups(_), LaneKind::Group)
            | (Targets::Every, LaneKind::Instrument | LaneKind::Market | LaneKind::Group) => {}
            _ => {
                return Err(EvalError::new(
                    "DSL_OUTPUT_SCOPE_MISMATCH",
                    "表示する対象が式の出力（銘柄・市場・業種）と一致しません",
                ));
            }
        }
    }
    let Windows {
        mut on_window,
        alone,
        on_blocks,
    } = windows;
    let all: Vec<&str> = view.instrument_ids().collect();
    // Named instruments by a plan in which no lane reads another (no cross-sectional
    // node, no group key) are evaluated alone: no other instrument is read.
    // Those instruments, and their positions among the view's.
    let named: Option<(Vec<&str>, Vec<usize>)> = match &request.targets {
        Targets::Instruments(targets) if alone && build.is_none() && plan.lanes_alone() => {
            let wanted: HashSet<&str> = targets.iter().map(String::as_str).collect();
            Some(
                all.iter()
                    .enumerate()
                    .filter(|(_, id)| wanted.contains(*id))
                    .map(|(i, id)| (*id, i))
                    .unzip(),
            )
        }
        _ => None,
    };
    let (ids, positions): (&[&str], Option<&[usize]>) = match &named {
        Some((ids, positions)) => (ids, Some(positions)),
        None => (&all, None),
    };
    // The stored states to resume from: per stored node, its latest boundary up to the
    // first day its values are read from ([`LaneNeeds::new`]). A Preview resumes when it
    // starts after the first day it needs without the store (`grid.first_needed`); a
    // build when it starts after the calendar's first day.
    let started = profile::start();
    // The days computed with the boundaries when no stored node takes one: those without.
    let mut unresumed = None;
    // Why the evaluation does not resume, for the profile (`eval.resume.none.<why>`).
    let mut why = "no_store";
    let resume = view.derived_root().and_then(|dir| {
        let boundaries = crate::derived::boundaries(dir, view, &plan, &grid.calendar);
        why = "no_boundary_for_a_build";
        let needs = LaneNeeds::new(
            view,
            &plan,
            &grid,
            (ids, positions),
            build.is_some(),
            |slot, until| boundaries.latest(slot, until),
        )?;
        if profile::enabled() {
            // The stored nodes, and those with a boundary before the first day they are
            // read from: one without makes the evaluation start where it needs its input.
            let with = needs.begins.iter().filter(|b| b.is_some()).count();
            profile::emit(
                "eval.resume.stored",
                Duration::ZERO,
                plan.stored().len() as u64,
            );
            profile::emit("eval.resume.with_boundary", Duration::ZERO, with as u64);
            // The kinds of the stored nodes without one (`Wilder`, `BarsSince`, ...).
            let mut without: BTreeMap<String, u64> = BTreeMap::new();
            for id in plan.stored() {
                if needs.begins[plan.slot(id)].is_none() {
                    let name = format!("{:?}", plan.nodes[id].op);
                    let kind = name.split('(').next().unwrap_or("").to_owned();
                    *without.entry(kind).or_default() += 1;
                }
            }
            for (kind, count) in without {
                profile::emit(
                    format_args!("eval.resume.without.{kind}"),
                    Duration::ZERO,
                    count,
                );
            }
        }
        let (first, floor) = (
            needs.first(),
            if build.is_some() {
                0
            } else {
                grid.first_needed
            },
        );
        if profile::enabled() {
            needs.emit_first(view, &plan, &grid, positions, first);
        }
        if !needs.begins.iter().any(Option::is_some) {
            why = "no_boundary";
            unresumed = build.is_none().then_some(needs);
            return None;
        }
        // No lane starts later than without the store: the stored states save nothing.
        // (One lane that reads from the calendar's first days, as an instrument whose rows
        // stop for a long time, does not keep the others from starting late.)
        if needs.last() <= floor {
            why = "not_later_than_without";
            return None;
        }
        why = "state_not_read";
        let resume = crate::derived::read(&plan, &boundaries, ids, &all, &needs.begins)?;
        Some((first, resume, needs))
    });
    profile::phase("eval.resume", started);
    let to = request.to;
    let grid_start = |grid: &Grid| Date(grid.sessions.first().copied().unwrap_or(to.0));
    let slots = plan.stateful_nodes();
    // Every lane index a stateful node can be evaluated for, once the keys are known.
    let lane_count = |keys: &[String]| ids.len().max(keys.len()).max(1);
    let started = profile::start();
    // The stored states placed on the lanes (a group's state by its key's index among the
    // period's keys), and the slots they are carried into by the calendar index of the
    // window they start; a stored group state that lacks a key of the period is not used.
    let mut stored: Vec<Vec<Option<NodeState>>> = Vec::new();
    let mut begins: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut read = None;
    let mut needs = None;
    if let Some((first, resume, resumed)) = resume {
        let mut from_store = grid.clone();
        from_store.resume(first);
        let (keys, instruments) = history(view, ids, &plan, grid_start(&from_store), to)?;
        let lanes = lane_count(&keys);
        let at = resume.begins();
        why = "group_key_without_state";
        if let Some(states) = resume.place(&keys, lanes, slots) {
            grid = from_store;
            stored = states;
            begins = at;
            read = Some((keys, instruments));
            needs = Some(resumed);
        }
    }
    if profile::enabled() && begins.is_empty() && !plan.stored().is_empty() {
        profile::emit(format_args!("eval.resume.none.{why}"), Duration::ZERO, 1);
    }
    profile::phase("eval.history", started);
    // Each instrument's windows find their observations past its missing days: the grid
    // starts as early as the instrument that needs the most days before its first output
    // day ([`LaneNeeds`]); the others are not evaluated before they need to be (but in a
    // build, which stores every lane's states).
    let started = profile::start();
    let needs = match needs.or(unresumed) {
        Some(needs) => needs,
        None => LaneNeeds::new(view, &plan, &grid, (ids, positions), false, |_, _| None)
            .expect("days without boundaries"),
    };
    profile::phase("eval.lane_needs.days", started);
    // The states before the grid are read once it starts where its lanes need it to.
    let (keys, instruments) = match read {
        Some(read) if needs.first() >= grid.first() => read,
        _ => {
            if needs.first() < grid.first() {
                grid.start_at(needs.first());
            }
            history(view, ids, &plan, grid_start(&grid), to)?
        }
    };
    let needs = build.is_none().then_some(needs);
    profile::phase("eval.lane_needs", started);
    // The days evaluated (`calls`): in all, and before the first output day.
    if profile::enabled() {
        profile::emit("eval.days", Duration::ZERO, grid.sessions.len() as u64);
        profile::emit(
            "eval.days.before_output",
            Duration::ZERO,
            grid.first_output.saturating_sub(grid.first()) as u64,
        );
        // The input the expressions need: one 8-byte cell per input column (a distinct
        // `Op::Bar` node), instrument and day. Over all the days evaluated, and over those
        // from the first output day on (what an evaluation that resumes would read).
        let columns = plan
            .nodes
            .iter()
            .filter(|n| matches!(n.op, Op::Bar(_)))
            .count();
        let cells = |days: usize| (columns * view.instrument_ids().count() * days * 8) as u64;
        profile::floor("eval.input", cells(grid.sessions.len()));
        profile::floor(
            "eval.input.from_output",
            cells(
                grid.sessions
                    .len()
                    .saturating_sub(grid.first_output.saturating_sub(grid.first())),
            ),
        );
    }
    // The day before the evaluation starts; when a lane reads from the calendar's first
    // day, the day of the first stored state taken.
    let resumed_after = begins
        .keys()
        .next()
        .map(|b| Date(grid.calendar[if grid.offset > 0 { grid.offset } else { *b }.max(1) - 1]));
    // Grid index (as [`Context::base`] counts it) = calendar index − shift.
    let shift = grid.first() - grid.offset;
    if let Some(build) = build.as_deref_mut() {
        build.resumed_from = if begins.is_empty() { 0 } else { grid.offset };
    }
    let has_primary = plan.decls.iter().any(|(_, primary)| *primary);
    let mut primary_restrictions = plan
        .decls
        .iter()
        .zip(&plan.decl_restrictions)
        .filter(|((_, primary), _)| *primary)
        .map(|(_, m)| *m);
    let restriction = primary_restrictions.next().unwrap_or(Restriction::ALL);
    if primary_restrictions.any(|m| m != restriction) {
        return Err(EvalError::new(
            "DSL_RESTRICTION_MIXED",
            "同じ評価の式のprimaryで `markets`・`sectors`・`scales`・`price` のどれかが違います（母集団は評価ごとに1つです）",
        ));
    }
    let grid_first = grid_start(&grid);
    // The dynamic population of the expressions' `universe(…)`, judged over the grid's days.
    let dynamic = match (&population, has_primary) {
        (Some(population), true) => {
            let started = profile::start();
            let membership = population_membership(population, view, grid_first, to)?;
            profile::phase("eval.population", started);
            Some(membership)
        }
        _ => None,
    };
    let overlay = dynamic.as_ref().or(limit_to);
    let reads_bars = plan.uses(|op| matches!(op, Op::Bar(_)));
    let reads_factors =
        plan.uses(|op| matches!(op, Op::Bar(f) if f.adjusted() || *f == BarField::Factor));
    let reads_valuation = plan.uses(|op| matches!(op, Op::Bar(BarField::MarketCap)));
    let reads_keys = plan.uses(|op| matches!(op, Op::Key));
    let reads_fins = plan.uses(|op| matches!(op, Op::Bar(f) if f.fins()));
    let reads_margin = plan.uses(|op| matches!(op, Op::Bar(f) if f.margin()));
    let reads_alert = plan.uses(|op| matches!(op, Op::Bar(f) if f.alert()));
    let reads_short_positions = plan.uses(|op| matches!(op, Op::Bar(f) if f.short_positions()));
    // The nodes read the classification (the universe reads it as well).
    let nodes_classify = reads_keys
        || plan.uses(|op| matches!(op, Op::Bar(f) if f.classified()))
        || plan
            .decls
            .iter()
            .any(|(interface, _)| *interface == Interface::Sector33);
    let reads_classification = nodes_classify || has_primary;
    let (admits, same_as) = outputs(roots, &plan);
    // Groups of the distinct roots, each reading at most `limit` cross-sectional nodes.
    let distinct: Vec<usize> = (0..roots.len()).filter(|&k| same_as[k] == k).collect();
    let crosses: Vec<BTreeSet<usize>> = distinct
        .iter()
        .map(|&k| plan.cross_nodes(plan.roots[k]))
        .collect();
    let limit = crosses.iter().map(BTreeSet::len).max().unwrap_or(0);
    let mut groups: Vec<(Vec<usize>, BTreeSet<usize>)> = Vec::new();
    // A group's roots have one lane kind (with [`Targets::Every`] the roots' kinds differ).
    for (&k, cross) in distinct.iter().zip(&crosses) {
        match groups.last_mut() {
            Some((members, nodes))
                if root_lane(members[0]) == root_lane(k) && nodes.union(cross).count() <= limit =>
            {
                members.push(k);
                nodes.extend(cross.iter().copied());
            }
            _ => groups.push((vec![k], cross.clone())),
        }
    }
    // The targets and their lanes; with [`Targets::Every`], by lane kind.
    let every = |kind: LaneKind| -> Vec<(String, usize)> {
        match (&request.targets, kind) {
            (Targets::Every, LaneKind::Instrument) => ids
                .iter()
                .enumerate()
                .map(|(i, id)| ((*id).to_owned(), i))
                .collect(),
            (Targets::Every, LaneKind::Market) => vec![("market".to_owned(), 0)],
            (Targets::Every, LaneKind::Group) => keys
                .iter()
                .enumerate()
                .map(|(k, key)| (key.clone(), k))
                .collect(),
            _ => Vec::new(),
        }
    };
    let lanes_by_kind = [
        every(LaneKind::Instrument),
        every(LaneKind::Market),
        every(LaneKind::Group),
    ];
    let lanes: Vec<(String, usize)> = match &request.targets {
        Targets::Every => Vec::new(),
        Targets::Instruments(targets) => {
            let index: HashMap<&str, usize> =
                ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
            targets
                .iter()
                .map(|t| match index.get(t.as_str()) {
                    Some(&i) => Ok((t.clone(), i)),
                    None => Err(EvalError::new(
                        "DSL_UNKNOWN_TARGET",
                        format!("銘柄 `{t}` はData Planeにありません"),
                    )),
                })
                .collect::<Result<_, _>>()?
        }
        Targets::Market => vec![("market".to_owned(), 0)],
        Targets::Groups(targets) => targets
            .iter()
            .map(|t| match keys.binary_search(t) {
                Ok(k) => Ok((t.clone(), k)),
                Err(_) => Err(EvalError::new(
                    "DSL_UNKNOWN_TARGET",
                    format!("業種キー `{t}` はData Planeにありません"),
                )),
            })
            .collect::<Result<_, _>>()?,
    };
    // One more for the chains ([`fuse`]).
    let node_times =
        profile::enabled().then(|| RefCell::new(vec![Default::default(); plan.nodes.len() + 1]));
    let lane_count = lane_count(&keys);
    let mut carry = Carry {
        nodes: vec![vec![None; slots]; lane_count],
        instruments,
    };
    // Per slot: the lanes a stored state has (the view's instruments, the market, or the
    // period's group keys), and whether each of them was computed in every window so far.
    let stored_lanes: Vec<usize> = plan
        .stateful()
        .iter()
        .map(|&id| match plan.lane(id) {
            LaneKind::Instrument => ids.len(),
            LaneKind::Group => keys.len(),
            LaneKind::Market | LaneKind::Scalar => 1,
        })
        .collect();
    // Per slot: the cells a history function's state holds ([`History::follow`]).
    let history_cells: Vec<usize> = plan
        .stateful()
        .iter()
        .map(|&id| {
            let op = &plan.nodes[id].op;
            op.history().map_or(0, |need| need * op.stride())
        })
        .collect();
    let mut complete = vec![true; slots];
    // A node that resumes after the grid's first day computes no state to store before its
    // boundary (its values there are read by nothing).
    for (&at, resumed) in &begins {
        for &slot in resumed {
            complete[slot] = at == grid.offset;
        }
    }
    let mut next = Next {
        nodes: vec![vec![None; slots]; lane_count],
        computed: vec![vec![false; slots]; lane_count],
        instruments: Vec::new(),
    };
    let out = grid.output_start;
    let months = view.window_months(ids.len());
    // The windows are cut after the days whose states are stored, and before the days the
    // stored states are carried into.
    let mut cuts: BTreeSet<usize> = begins.keys().copied().collect();
    if let Some(build) = &build {
        cuts.extend(build.captures.iter().copied());
    }
    let windows = grid.windows(months, &cuts);
    if let Some(on_blocks) = on_blocks {
        // As the loop below gives them: a window's output days start at its first day
        // after the warm-up.
        let blocks: Vec<usize> = windows
            .iter()
            .filter(|range| range.end > out)
            .map(|range| range.start.max(out) - out)
            .collect();
        on_blocks(&blocks);
    }
    let rate = if plan.uses(|op| *op == Op::UsdJpy) {
        usdjpy(view, &grid)
    } else {
        Buf {
            v: Vec::new(),
            r: Vec::new(),
        }
    };
    let mut alt_keys: Vec<AltKeys> = Vec::new();
    let alts: Vec<(AltField, Vec<Buf>)> = plan
        .alt_reads()
        .into_iter()
        .map(|read| {
            alt_series(view, &grid, &read, ids).map(|(bufs, keys)| {
                alt_keys.extend(keys);
                (read, bufs)
            })
        })
        .collect::<Result<_, _>>()?;
    let shorts = plan
        .uses(|op| matches!(op, Op::Bar(f) if f.shorts()))
        .then(|| SectorShorts::read(view, to));
    let indices = plan
        .uses(|op| matches!(op, Op::Bar(f) if f.index()))
        .then(|| {
            Indices::read(
                view,
                to,
                plan.uses(|op| matches!(op, Op::Bar(BarField::Topix(_)))),
                plan.uses(|op| matches!(op, Op::Bar(BarField::SectorIndex(_)))),
            )
        });
    let levels = plan
        .uses(|op| matches!(op, Op::FxSession(_)))
        .then(|| fx_session(view, &grid));
    let reading = Reading::of(&plan);
    let (mut read_time, mut universe_time, mut cross_time) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let mut lanes_time = Duration::ZERO;
    let mut sink_time = Duration::ZERO;
    // The windows evaluated instrument by instrument ([`Lane::carry`]) and the instruments
    // evaluated in them, for the profile.
    let mut alone = (0u64, 0u64);
    // The windows before the output days that were not: those that reach a day the lanes
    // share a value on, and those in which too many instruments are read.
    let mut whole = (0u64, 0u64);
    // A root's values with the universe applied, reused across lanes.
    let mut admitted = Buf {
        v: Vec::new(),
        r: Vec::new(),
    };
    for range in &windows {
        // A safe point of the job ([`schedule::checkpoint`]): between windows, and below
        // between the lanes of a window. Pausing there changes no value.
        schedule::checkpoint();
        // The stored states of the nodes that resume from this window's first day.
        for slot in begins
            .remove(&(grid.offset + range.start))
            .unwrap_or_default()
        {
            for (carried, states) in carry.nodes.iter_mut().zip(&mut stored) {
                carried[slot] = states[slot].take();
            }
            complete[slot] = true;
        }
        let read_started = profile::start();
        let sessions = &grid.sessions[range.clone()];
        let span_from = window_span(Date(sessions[0]), months).0;
        let span_to = window_span(Date(sessions[sessions.len() - 1]), months).1;
        // The windows' rows together are the rows of `grid_first..=to`. A window cut inside
        // its months ([`Grid::windows`]) reads from the day after the previous window's
        // last day, and up to the day before the next window's first day.
        let from = if range.start == 0 {
            grid_first
        } else {
            span_from.max(Date(grid.sessions[range.start - 1] + 1))
        };
        let until = if range.end == grid.sessions.len() {
            to
        } else {
            span_to.min(Date(grid.sessions[range.end] - 1))
        };
        // In a window before its output days, the prices of the instruments evaluated in
        // it ([`skips`]); a skipped one carries its states from the factors and the
        // classification.
        // A window before any value the lanes share is read, in which few instruments are
        // read (fewer than run on helpers): those instruments, each alone ([`Lane::carry`]).
        let few: Option<Vec<usize>> = needs
            .as_ref()
            .filter(|n| n.cross && range.end <= out)
            .and_then(|n| {
                let end = grid.offset + range.end + shift;
                let read = || (0..ids.len()).filter(|l| n.starts[*l] < end);
                let few = read().nth(2 * CHUNK_LANES - 1).is_none();
                match (end <= n.shared, few) {
                    (true, true) => return Some(read().collect()),
                    (true, false) => whole.1 += 1,
                    (false, _) => whole.0 += 1,
                }
                None
            });
        let each = |n: &&LaneNeeds| !n.cross || few.is_some();
        let evaluated: Option<Vec<&str>> = needs.as_ref().filter(each).and_then(|n| {
            let end = grid.offset + range.end + shift;
            (range.end <= out && n.starts.iter().any(|s| *s >= end)).then(|| {
                ids.iter()
                    .zip(&n.starts)
                    .map(|(id, s)| if *s >= end { "" } else { *id })
                    .collect()
            })
        });
        // The market rows and the classification are mapped for the universe and the
        // window's consumer (a Strategy's candidate qualification) even when no node reads
        // them; a mapped file costs nothing until its pages are read. A window that skips
        // instruments has neither, and maps the classification only when a node reads it.
        let relations = Relations {
            daily_market: true,
            daily_adjustment: reads_factors,
            classification: evaluated.is_none() || nodes_classify,
            daily_valuation: reads_valuation,
            fins: reads_fins,
            margin_interest: reads_margin,
            margin_alert: reads_alert,
            short_positions: reads_short_positions,
        };
        let window = view.window(from, until, relations).map_err(unavailable)?;
        let all = |wanted: bool| if wanted { ids } else { &[][..] };
        let priced = |wanted: bool| match &evaluated {
            Some(evaluated) if wanted => &evaluated[..],
            _ => all(wanted),
        };
        let market = window.daily_market(priced(reads_bars || has_primary), from, until);
        let factors = window.daily_adjustment(all(reads_factors), from, until);
        let valuation = window.daily_valuation(priced(reads_valuation), from, until);
        let classification = window.classification(
            all(reads_classification && relations.classification),
            from,
            until,
        );
        let fins = window.fins(all(reads_fins), from, until);
        let margin = window.margin_interest(all(reads_margin), from, until);
        let alert = window.margin_alert(all(reads_alert), from, until);
        let short_positions = window.short_positions(all(reads_short_positions), from, until);
        if let Some(started) = read_started {
            read_time += started.elapsed();
        }
        schedule::checkpoint();
        let universe_started = profile::start();
        // Without cross-sectional nodes the universe is read on the output days only.
        let reads_universe =
            needs.as_ref().is_none_or(|n| n.cross && few.is_none()) || range.end > out;
        let universe = (has_primary && reads_universe).then(|| {
            let mut reasons = universe_matrix(ids, sessions, &market, &classification, restriction);
            if let Some(membership) = overlay {
                membership.apply(&mut reasons, sessions, ids.len());
            }
            Universe::from_matrix(sessions.to_vec(), ids.len(), reasons)
        });
        if let Some(started) = universe_started {
            universe_time += started.elapsed();
        }
        schedule::checkpoint();
        next.instruments.clone_from(&carry.instruments);
        let days = sessions.len();
        let mut ctx = Context {
            plan: &plan,
            days,
            sessions,
            base: grid.offset + range.start,
            needs: needs.as_ref(),
            shift,
            grid_first: grid_first.0,
            ids,
            market,
            factors,
            valuation,
            classification,
            fins,
            margin,
            alert,
            short_positions,
            keys: &keys,
            shorts: shorts.as_ref(),
            indices: indices.as_ref(),
            usdjpy: if rate.v.is_empty() {
                (&[], &[])
            } else {
                (&rate.v[range.clone()], &rate.r[range.clone()])
            },
            alt: alts
                .iter()
                .map(|(read, bufs)| {
                    let cells = bufs
                        .iter()
                        .map(|buf| (&buf.v[range.clone()], &buf.r[range.clone()]))
                        .collect();
                    (read, cells)
                })
                .collect(),
            fx_session: std::array::from_fn(|cut| match &levels {
                Some(levels) => (&levels[cut].v[range.clone()], &levels[cut].r[range.clone()]),
                None => (&[][..], &[][..]),
            }),
            qualified: universe.as_ref(),
            starts: &grid.starts,
            matrices: (0..plan.nodes.len()).map(|_| None).collect(),
            carry: &carry,
            next: RefCell::new(NextLanes::whole(&mut next)),
            scratch: RefCell::new(Buf {
                v: Vec::new(),
                r: Vec::new(),
            }),
            node_times: node_times.as_ref(),
        };
        // The window's first output day (all its days are warm-up when it is `days`).
        let first = out.saturating_sub(range.start).min(days);
        if let (Some(read), Some(needs)) = (&few, needs.as_ref()) {
            let started = profile::start();
            let end = grid.offset + range.end + shift;
            alone = (alone.0 + 1, alone.1 + read.len() as u64);
            let mut read = read.iter().copied().peekable();
            for lane in 0..ids.len() {
                schedule::checkpoint();
                carry_reading(&ctx, lane, reading);
                if read.next_if_eq(&lane).is_some() {
                    Lane::new(&ctx, lane, LaneKind::Instrument).carry(needs, end)?;
                }
            }
            if let Some(started) = started {
                lanes_time += started.elapsed();
            }
        }
        let none = Vec::new();
        for (members, nodes) in if few.is_some() { &none } else { &groups } {
            // The matrices this group does not read are freed before its own are built.
            for (id, matrix) in ctx.matrices.iter_mut().enumerate() {
                if !nodes.contains(&id) {
                    *matrix = None;
                }
            }
            for &id in nodes {
                if ctx.matrices[id].is_none() {
                    let started = profile::start();
                    let matrix = materialize(&ctx, id)?;
                    if let Some(started) = started {
                        cross_time += started.elapsed();
                    }
                    ctx.matrices[id] = Some(Arc::new(matrix));
                }
            }
            let started = profile::start();
            let mut group_sink = Duration::ZERO;
            let kind = ctx.plan.nodes[ctx.plan.roots[members[0]]].lane;
            let lanes = match (&request.targets, kind) {
                (Targets::Every, LaneKind::Instrument) => &lanes_by_kind[0],
                (Targets::Every, LaneKind::Market) => &lanes_by_kind[1],
                (Targets::Every, _) => &lanes_by_kind[2],
                _ => &lanes,
            };
            // An instrument group of many lanes runs on the job's free rooms too, in chunks
            // of lanes whose outputs are sunk in the lanes' order ([`parallel_group`]): a
            // helper for each chunk but this thread's, as many as the scheduler has free.
            let helpers = if kind == LaneKind::Instrument
                && first < days
                && lanes.len() >= 2 * CHUNK_LANES
                && lanes.windows(2).all(|w| w[0].1 < w[1].1)
            {
                schedule::lanes(lanes.len().div_ceil(CHUNK_LANES) - 1)
            } else {
                Vec::new()
            };
            // The window's first output day among the output days (unused when the window
            // has none: all its days are warm-up).
            let window_first = (range.start + first).saturating_sub(out);
            let mut sink_one = |k: usize,
                                position: usize,
                                target: &str,
                                lane: usize,
                                values: &[f64],
                                reasons: &[Option<Reason>]| {
                let root = ctx.plan.roots[k];
                let counts = ctx.matrices[root].as_ref().and_then(|m| {
                    let range = lane * days + first..(lane + 1) * days;
                    Some((
                        &m.admitted.as_ref()?[range.clone()],
                        &m.excluded.as_ref()?[range],
                    ))
                });
                let sink_started = started.map(|_| Instant::now());
                sink(
                    k,
                    LaneOutput {
                        target,
                        position,
                        first_day: window_first,
                        values,
                        reasons,
                        admitted: counts.map(|c| c.0),
                        excluded: counts.map(|c| c.1),
                    },
                );
                if let Some(sink_started) = sink_started {
                    group_sink += sink_started.elapsed();
                }
            };
            if helpers.is_empty() {
                for (position, (target, lane)) in lanes.iter().enumerate() {
                    schedule::checkpoint();
                    if skips(&ctx, *lane, kind) {
                        debug_assert_eq!(first, days, "an output day is needed");
                        carry_reading(&ctx, *lane, reading);
                        continue;
                    }
                    let mut evaluator = Lane::new(&ctx, *lane, kind);
                    let row = outside(ctx.qualified, kind, *lane);
                    for &k in members {
                        let root = ctx.plan.roots[k];
                        evaluator.eval(root)?;
                        if first == days {
                            continue;
                        }
                        let value = evaluator.get(root);
                        let (values, reasons) = match row {
                            // The node's values stay as they are for the other roots.
                            Some(row) if admits[k] => {
                                admitted.v.clear();
                                admitted.v.extend_from_slice(&value.v[first..]);
                                admitted.r.clear();
                                admitted.r.extend_from_slice(&value.r[first..]);
                                admit(&mut admitted.v, &mut admitted.r, &row[first..]);
                                (&admitted.v[..], &admitted.r[..])
                            }
                            _ => (&value.v[first..], &value.r[first..]),
                        };
                        sink_one(k, position, target, *lane, values, reasons);
                    }
                }
            } else {
                let group = Group {
                    members,
                    admits: &admits,
                    first,
                    window_first,
                    kind,
                    lanes,
                    chunk_sink,
                };
                parallel_group(&ctx, &group, helpers, &mut |k, pos, values, reasons| {
                    let (target, lane) = &lanes[pos];
                    sink_one(k, pos, target, *lane, values, reasons);
                })?;
            }
            if let Some(started) = started {
                lanes_time += started.elapsed() - group_sink;
                sink_time += group_sink;
            }
        }
        drop(ctx);
        if first < days {
            on_window(&WindowOutput {
                window: &window,
                first_day: range.start + first - out,
                sessions: &sessions[first..],
                universe: universe.as_ref(),
            });
        }
        // The window's states become the next window's; the states they replace keep
        // their buffers for the next window to write into.
        for (lane, ((carried, states), computed)) in carry
            .nodes
            .iter_mut()
            .zip(&mut next.nodes)
            .zip(&mut next.computed)
            .enumerate()
        {
            for (slot, ((carried, state), computed)) in
                carried.iter_mut().zip(states).zip(computed).enumerate()
            {
                if lane < stored_lanes[slot] {
                    complete[slot] &= *computed;
                }
                if std::mem::take(computed) {
                    match (carried.as_mut().and_then(history_of), state.as_ref()) {
                        (Some(history), Some(after)) => {
                            let after = history_ref(after).expect("the same function's state");
                            history.follow(after, history_cells[slot]);
                        }
                        _ => std::mem::swap(carried, state),
                    }
                }
            }
        }
        std::mem::swap(&mut carry.instruments, &mut next.instruments);
        if let Some(build) = build.as_deref_mut() {
            let seen = grid.offset + range.end;
            if build.captures.contains(&seen) {
                (build.on_capture)(seen, &carry.nodes, &complete, &keys)?;
            }
        }
    }
    if profile::enabled() {
        profile::emit("eval.read", read_time, windows.len() as u64);
        profile::emit("eval.qualification", universe_time, windows.len() as u64);
        profile::emit("eval.cross", cross_time, windows.len() as u64);
        profile::emit("eval.windows.alone", Duration::ZERO, alone.0);
        profile::emit("eval.windows.alone.lanes", Duration::ZERO, alone.1);
        profile::emit("eval.windows.whole.shared", Duration::ZERO, whole.0);
        profile::emit("eval.windows.whole.many", Duration::ZERO, whole.1);
        profile::emit(
            "eval.lanes",
            lanes_time,
            (groups.len() * windows.len()) as u64,
        );
        profile::emit(
            "eval.sink",
            sink_time,
            ((lanes.len() + lanes_by_kind.iter().map(Vec::len).sum::<usize>())
                * distinct.len()
                * windows.len()) as u64,
        );
    }
    if let Some(times) = node_times {
        // One line per kind of node (`Wilder`, `Rolling`, ...), excluding its arguments, and
        // one for the chains (their nodes but the operands outside them).
        let mut by_op: BTreeMap<String, (Duration, u64)> = BTreeMap::new();
        let times = times.into_inner();
        if let Some(&(time, calls)) = times.last().filter(|t| t.1 > 0) {
            by_op.insert("Chain".to_owned(), (time, calls));
        }
        for (node, (time, calls)) in plan.nodes.iter().zip(times) {
            if calls == 0 {
                continue;
            }
            let name = format!("{:?}", node.op);
            let kind = name.split('(').next().unwrap_or("").to_owned();
            let op = by_op.entry(kind).or_default();
            (op.0, op.1) = (op.0 + time, op.1 + calls);
        }
        for (kind, (time, calls)) in by_op {
            profile::emit(format_args!("eval.node.{kind}"), time, calls);
        }
    }
    Ok((
        Evaluation {
            sessions: grid.sessions[out..].iter().map(|d| Date(*d)).collect(),
            warmup_sessions: warmup,
            resumed_after,
            keys,
            alt_keys,
        },
        same_as,
    ))
}

/// Instrument `lane`'s row of the universe (of an instrument lane), when the instrument is outside it on some day
/// (`None` when it is in it every day: [`admit`] changes nothing then).
fn outside(
    universe: Option<&Universe>,
    kind: LaneKind,
    lane: usize,
) -> Option<&[QualificationReason]> {
    let row = universe.filter(|_| kind == LaneKind::Instrument)?.row(lane);
    (!row.iter().all(|r| *r == QualificationReason::Qualified)).then_some(row)
}

/// Cells with the universe `row` (of their days) applied: an admissible cell of a day the
/// instrument is not in the universe becomes `OUTSIDE_PRIMARY_MEMBERSHIP`.
fn admit(v: &mut [f64], r: &mut [Option<Reason>], row: &[QualificationReason]) {
    for ((v, r), reason) in v.iter_mut().zip(r.iter_mut()).zip(row) {
        let admissible = r.is_none_or(|r| !r.is_fatal() || r == Reason::OutsidePrimaryMembership);
        if *reason != QualificationReason::Qualified && admissible {
            *r = Some(Reason::OutsidePrimaryMembership);
            *v = f64::NAN;
        }
    }
}

/// Lanes per chunk of a group evaluated on several threads ([`parallel_group`]).
const CHUNK_LANES: usize = 32;

/// How many chunks may be evaluated ahead of the one sunk next.
const CHUNKS_AHEAD: usize = 24;

/// How long a thread waiting for a chunk waits before a safe point of its own.
const CHUNK_WAIT: Duration = Duration::from_millis(5);

/// One group of roots of a window, for [`parallel_group`].
struct Group<'g> {
    members: &'g [usize],
    admits: &'g [bool],
    /// The window's first output day.
    first: usize,
    /// The window's first output day among the output days.
    window_first: usize,
    kind: LaneKind,
    /// The targets and their lanes, the lanes ascending.
    lanes: &'g [(String, usize)],
    /// Where the chunks' lanes go instead of the ordered sink
    /// ([`evaluate_many_unordered`]).
    chunk_sink: Option<&'g ChunkSink<'g>>,
}

/// One chunk's outputs: per lane, per root evaluated, the root and its cells from the first
/// output day; then the error that stopped the chunk, if any (the lanes and roots before it
/// are output, as one thread would have).
#[derive(Default)]
struct ChunkOut {
    lanes: Vec<Vec<RootCells>>,
    error: Option<EvalError>,
}

/// A root (by its index) and its cells of one lane from the window's first output day.
struct RootCells {
    root: usize,
    values: Vec<f64>,
    reasons: Vec<Option<Reason>>,
}

/// Receives a root's cells of the lane at a position of [`Group::lanes`].
type OrderedSink<'s> = dyn FnMut(usize, usize, &[f64], &[Option<Reason>]) + 's;

/// The chunks of a group: how many are claimed and sunk, and those done and not yet sunk.
#[derive(Default)]
struct Chunks {
    claimed: usize,
    sunk: usize,
    failed: bool,
    done: BTreeMap<usize, ChunkOut>,
}

struct ChunkBoard {
    total: usize,
    /// How many chunks may be claimed past the one sunk next.
    ahead: usize,
    state: Mutex<Chunks>,
    changed: Condvar,
}

impl ChunkBoard {
    fn lock(&self) -> MutexGuard<'_, Chunks> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits a moment for a change, then takes this thread's safe point.
    fn wait<'b>(&'b self, state: MutexGuard<'b, Chunks>) -> MutexGuard<'b, Chunks> {
        let state = self
            .changed
            .wait_timeout(state, CHUNK_WAIT)
            .unwrap_or_else(|e| e.into_inner())
            .0;
        drop(state);
        schedule::checkpoint();
        self.lock()
    }

    /// The next chunk to evaluate, at most [`CHUNKS_AHEAD`] past the one sunk next; a helper
    /// waits for room, the sinking thread does not (`None` then).
    fn claim(&self, helper: bool) -> Option<usize> {
        let mut state = self.lock();
        loop {
            if state.failed || state.claimed >= self.total {
                return None;
            }
            if state.claimed < state.sunk.saturating_add(self.ahead) {
                state.claimed += 1;
                return Some(state.claimed - 1);
            }
            if !helper {
                return None;
            }
            state = self.wait(state);
        }
    }

    fn finish(&self, c: usize, out: ChunkOut) {
        self.lock().done.insert(c, out);
        self.changed.notify_all();
    }
}

/// The read-only part of a [`Context`], shared by the threads of [`parallel_group`].
struct Parts<'a> {
    plan: &'a Plan,
    days: usize,
    sessions: &'a [i32],
    base: usize,
    needs: Option<&'a LaneNeeds>,
    shift: usize,
    grid_first: i32,
    ids: &'a [&'a str],
    market: Selection<'a>,
    factors: Selection<'a>,
    valuation: Selection<'a>,
    classification: Selection<'a>,
    fins: Selection<'a>,
    margin: Selection<'a>,
    alert: Selection<'a>,
    short_positions: Selection<'a>,
    keys: &'a [String],
    usdjpy: (&'a [f64], &'a [Option<Reason>]),
    alt: Vec<(&'a AltField, Vec<AltCells<'a>>)>,
    shorts: Option<&'a SectorShorts>,
    /// The indices' bars up to the last day ([`Indices`]); `None` when no node reads one.
    indices: Option<&'a Indices>,
    fx_session: [(&'a [f64], &'a [Option<Reason>]); 2],
    qualified: Option<&'a Universe>,
    starts: &'a HashMap<i64, usize>,
    matrices: Vec<Option<Arc<Matrix>>>,
    carry: &'a Carry,
}

impl<'a> Context<'a> {
    fn parts(&self) -> Parts<'a> {
        Parts {
            plan: self.plan,
            days: self.days,
            sessions: self.sessions,
            base: self.base,
            needs: self.needs,
            shift: self.shift,
            grid_first: self.grid_first,
            ids: self.ids,
            market: self.market.clone(),
            factors: self.factors.clone(),
            valuation: self.valuation.clone(),
            classification: self.classification.clone(),
            fins: self.fins.clone(),
            margin: self.margin.clone(),
            alert: self.alert.clone(),
            short_positions: self.short_positions.clone(),
            keys: self.keys,
            usdjpy: self.usdjpy,
            alt: self.alt.clone(),
            shorts: self.shorts,
            indices: self.indices,
            fx_session: self.fx_session,
            qualified: self.qualified,
            starts: self.starts,
            matrices: self.matrices.clone(),
            carry: self.carry,
        }
    }
}

impl Parts<'_> {
    /// A context of these parts for one thread, writing no state until a chunk's part of
    /// the states is put in.
    fn context<'b>(&'b self, node_times: Option<&'b RefCell<Vec<(Duration, u64)>>>) -> Context<'b> {
        Context {
            plan: self.plan,
            days: self.days,
            sessions: self.sessions,
            base: self.base,
            needs: self.needs,
            shift: self.shift,
            grid_first: self.grid_first,
            ids: self.ids,
            market: self.market.clone(),
            factors: self.factors.clone(),
            valuation: self.valuation.clone(),
            classification: self.classification.clone(),
            fins: self.fins.clone(),
            margin: self.margin.clone(),
            alert: self.alert.clone(),
            short_positions: self.short_positions.clone(),
            keys: self.keys,
            usdjpy: self.usdjpy,
            alt: self.alt.clone(),
            shorts: self.shorts,
            indices: self.indices,
            fx_session: self.fx_session,
            qualified: self.qualified,
            starts: self.starts,
            matrices: self.matrices.clone(),
            carry: self.carry,
            next: RefCell::new(NextLanes {
                offset: 0,
                nodes: &mut [],
                computed: &mut [],
                instruments: &mut [],
            }),
            scratch: RefCell::new(Buf {
                v: Vec::new(),
                r: Vec::new(),
            }),
            node_times,
        }
    }
}

/// Evaluates lanes `positions` of `group` (indices into `group.lanes`) with `ctx`. With an
/// unordered sink ([`Group::chunk_sink`]) each root's lanes go to it here, one after
/// another, and the chunk keeps only its error.
fn eval_chunk(ctx: &Context<'_>, group: &Group<'_>, positions: Range<usize>) -> ChunkOut {
    let mut out = ChunkOut::default();
    // Per member, with an unordered sink: its cells of the chunk's lanes so far.
    let cells = (ctx.days - group.first) * positions.len();
    let mut joined: Vec<(Vec<f64>, Vec<Option<Reason>>)> = match group.chunk_sink {
        Some(_) => group
            .members
            .iter()
            .map(|_| (Vec::with_capacity(cells), Vec::with_capacity(cells)))
            .collect(),
        None => Vec::new(),
    };
    for (_, lane) in &group.lanes[positions.clone()] {
        schedule::checkpoint();
        let mut evaluator = Lane::new(ctx, *lane, group.kind);
        let row = outside(ctx.qualified, group.kind, *lane);
        let mut roots = Vec::with_capacity(group.members.len());
        for (m, &k) in group.members.iter().enumerate() {
            if let Err(error) = evaluator.eval(ctx.plan.roots[k]) {
                out.lanes.push(roots);
                out.error = Some(error);
                return out;
            }
            let value = evaluator.get(ctx.plan.roots[k]);
            // The universe applied to the copied cells (the node's values stay as they are
            // for the other roots).
            let row = row
                .filter(|_| group.admits[k])
                .map(|row| &row[group.first..]);
            if let Some((values, reasons)) = joined.get_mut(m) {
                let at = values.len();
                values.extend_from_slice(&value.v[group.first..]);
                reasons.extend_from_slice(&value.r[group.first..]);
                if let Some(row) = row {
                    admit(&mut values[at..], &mut reasons[at..], row);
                }
                continue;
            }
            let mut cells = RootCells {
                root: k,
                values: value.v[group.first..].to_vec(),
                reasons: value.r[group.first..].to_vec(),
            };
            if let Some(row) = row {
                admit(&mut cells.values, &mut cells.reasons, row);
            }
            roots.push(cells);
        }
        out.lanes.push(roots);
    }
    if let Some(sink) = group.chunk_sink {
        for (&k, (values, reasons)) in group.members.iter().zip(&joined) {
            sink(
                k,
                ChunkOutput {
                    position: positions.start,
                    lanes: positions.len(),
                    first_day: group.window_first,
                    values,
                    reasons,
                },
            );
        }
    }
    out
}

/// Evaluates `group`'s lanes on this thread and `helpers` (lanes of the job: free rooms), in
/// chunks of [`CHUNK_LANES`] lanes, and sinks the roots' outputs in the lanes' order on this
/// thread (`sink(root, lane position, values, reasons)`). Each chunk writes its own lanes'
/// states, so the states and outputs are those of one thread; an error is returned after
/// the outputs one thread would have sunk before it.
fn parallel_group(
    ctx: &Context<'_>,
    group: &Group<'_>,
    helpers: Vec<schedule::Lane>,
    sink: &mut OrderedSink<'_>,
) -> Result<(), EvalError> {
    let n = group.lanes.len();
    let chunks: Vec<Range<usize>> = (0..n)
        .step_by(CHUNK_LANES)
        .map(|start| start..(start + CHUNK_LANES).min(n))
        .collect();
    let parts = ctx.parts();
    let mut next = ctx.next.borrow_mut();
    let mut starts: Vec<usize> = chunks.iter().map(|c| group.lanes[c.start].1).collect();
    starts[0] = next.offset;
    let shards: Vec<Mutex<Option<NextLanes<'_>>>> = next
        .split(&starts)
        .into_iter()
        .map(|shard| Mutex::new(Some(shard)))
        .collect();
    let board = ChunkBoard {
        total: chunks.len(),
        // Chunks whose lanes went to the unordered sink hold nothing while they wait.
        ahead: if group.chunk_sink.is_some() {
            usize::MAX
        } else {
            CHUNKS_AHEAD
        },
        state: Mutex::new(Chunks::default()),
        changed: Condvar::new(),
    };
    let take = |c: usize| {
        shards[c]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .expect("each chunk is claimed once")
    };
    let profiled = ctx.node_times.is_some();
    let node_count = ctx.plan.nodes.len() + 1;
    // The helpers sum windows as this thread does.
    let running = running_sums();
    std::thread::scope(|scope| {
        let workers: Vec<_> = helpers
            .into_iter()
            .map(|helper| {
                let (parts, board, chunks, take) = (&parts, &board, &chunks, &take);
                scope.spawn(move || {
                    with_running_sums(running, || {
                        helper.run(|| {
                            let times = profiled
                                .then(|| RefCell::new(vec![Default::default(); node_count]));
                            let ctx = parts.context(times.as_ref());
                            while let Some(c) = board.claim(true) {
                                *ctx.next.borrow_mut() = take(c);
                                board.finish(c, eval_chunk(&ctx, group, chunks[c].clone()));
                            }
                            drop(ctx);
                            times.map(RefCell::into_inner)
                        })
                    })
                })
            })
            .collect();
        let own = parts.context(ctx.node_times);
        let mut result = Ok(());
        let mut state = board.lock();
        while state.sunk < chunks.len() {
            let c = state.sunk;
            if let Some(done) = state.done.remove(&c) {
                drop(state);
                for (lane_roots, pos) in done.lanes.iter().zip(chunks[c].clone()) {
                    for cells in lane_roots {
                        sink(cells.root, pos, &cells.values, &cells.reasons);
                    }
                }
                state = board.lock();
                if let Some(error) = done.error {
                    state.failed = true;
                    result = Err(error);
                    break;
                }
                state.sunk += 1;
                board.changed.notify_all();
                continue;
            }
            drop(state);
            match board.claim(false) {
                Some(c) => {
                    *own.next.borrow_mut() = take(c);
                    board.finish(c, eval_chunk(&own, group, chunks[c].clone()));
                    state = board.lock();
                }
                None => state = board.wait(board.lock()),
            }
        }
        drop(state);
        board.changed.notify_all();
        drop(own);
        for worker in workers {
            let times = worker.join().expect("a chunk thread panicked");
            if let (Some(times), Some(total)) = (times, ctx.node_times) {
                for (total, time) in total.borrow_mut().iter_mut().zip(times) {
                    (total.0, total.1) = (total.0 + time.0, total.1 + time.1);
                }
            }
        }
        result
    })
}

/// Evaluation of one lane (an instrument, the market, or a group key) over one window.
struct Lane<'c, 'a> {
    ctx: &'c Context<'a>,
    lane: usize,
    kind: LaneKind,
    /// Per node: its values on this lane once evaluated.
    memo: Vec<Option<Buf>>,
    /// Per node: from which day its values are known, when its kernel said so
    /// (`usize::MAX` otherwise; [`known_from`] finds it).
    known: Vec<usize>,
    membership: Vec<Option<Rc<Vec<bool>>>>,
    cumulative: Option<CumulativeFactors>,
}

/// A lane's [`Lane::memo`] and [`Lane::known`].
type Memo = (Vec<Option<Buf>>, Vec<usize>);

/// The reading states ([`InstrumentState`]) a plan carries across windows.
#[derive(Clone, Copy)]
struct Reading {
    /// The adjustment factors' product (an adjusted bar field).
    adjusted: bool,
    /// The group key (`key`).
    key: bool,
    /// A Condition of the classification row (`topix100`, `loanable`).
    scale: bool,
    /// A field of the `fins` row.
    fins: bool,
    /// A field of the `margin_interest` row.
    margin: bool,
    /// A field of the `margin_alert` row.
    alert: bool,
    /// A field of the `short_positions` reports.
    short_positions: bool,
}

impl Reading {
    fn of(plan: &Plan) -> Reading {
        Reading {
            adjusted: plan.uses(|op| matches!(op, Op::Bar(f) if f.adjusted())),
            key: plan.uses(|op| *op == Op::Key),
            scale: plan.uses(|op| matches!(op, Op::Bar(f) if f.classified())),
            fins: plan.uses(|op| matches!(op, Op::Bar(f) if f.fins())),
            margin: plan.uses(|op| matches!(op, Op::Bar(f) if f.margin())),
            alert: plan.uses(|op| matches!(op, Op::Bar(f) if f.alert())),
            short_positions: plan.uses(|op| matches!(op, Op::Bar(f) if f.short_positions())),
        }
    }
}

/// Whether instrument `lane` is not evaluated in this window: every day of it is before
/// the first day any of its nodes is read from, and no cross-sectional node reads it.
fn skips(ctx: &Context, lane: usize, kind: LaneKind) -> bool {
    kind == LaneKind::Instrument
        && ctx.needs.is_some_and(|needs| {
            !needs.cross && ctx.base + ctx.days + ctx.shift <= needs.starts[lane]
        })
}

/// In a window instrument `i` skips ([`skips`]), carries its reading states
/// ([`InstrumentState`]) over the window, as evaluating it would.
fn carry_reading(ctx: &Context, i: usize, reading: Reading) {
    if reading.adjusted {
        // Every factor of the window, as the window's adjusted values would take.
        let mut product = ctx.carry.instruments[i].factor_product;
        for chunk in ctx.factors.chunks(i) {
            let columns = FactorColumns::new(&chunk);
            for row in 0..chunk.len() {
                if let Some(factor) = columns.adjustment_factor.get(row) {
                    product *= factor;
                }
            }
        }
        ctx.next.borrow_mut().instrument(i).factor_product = product;
    }
    if reading.key || reading.scale {
        // The window's last classification row is in effect from the next window on.
        let last = ctx.classification.chunks(i).last().and_then(|chunk| {
            let columns = ClassificationColumns::new(&chunk);
            let row = chunk.len().checked_sub(1)?;
            Some((
                columns.sector33_code.get(row).map(str::to_owned),
                class_condition(BarField::Topix100, &columns, row),
                class_condition(BarField::Loanable, &columns, row),
                market_code(&columns, row),
                sector_code(&columns, row),
            ))
        });
        if let Some((code, member, loanable, market, sector)) = last {
            let mut next = ctx.next.borrow_mut();
            let state = next.instrument(i);
            if reading.key {
                state.group_key = Some(code);
            }
            if reading.scale {
                state.topix100 = Some(member);
                state.loanable = Some(loanable);
                state.market_code = Some(market);
                state.sector_code = Some(sector);
            }
        }
    }
    if reading.fins {
        // The window's last `fins` row is in effect from the next window on.
        if let Some(chunk) = ctx.fins.chunks(i).last() {
            let columns = FinsColumns::new(&chunk);
            let row = chunk.len() - 1;
            ctx.next.borrow_mut().instrument(i).fins =
                Some(std::array::from_fn(|k| columns.numbers[k].get(row)));
        }
    }
    if reading.short_positions {
        // What the window's reports tell is read from the next window on.
        let mut held = ctx.carry.instruments[i].short_positions.clone();
        for chunk in ctx.short_positions.chunks(i) {
            told_short_positions(&mut held, &chunk);
        }
        if held != ctx.carry.instruments[i].short_positions {
            ctx.next.borrow_mut().instrument(i).short_positions = held;
        }
    }
    if reading.alert
        && let Some(row) = ctx
            .alert
            .chunks(i)
            .last()
            .and_then(|chunk| last_alert(&chunk))
    {
        ctx.next.borrow_mut().instrument(i).alert = Some(row);
    }
    if reading.margin {
        // The row published last in the window is read from the next window on.
        if let Some(row) = ctx
            .margin
            .chunks(i)
            .last()
            .and_then(|chunk| last_margin(&chunk))
        {
            ctx.next.borrow_mut().instrument(i).margin = Some(row);
        }
    }
}

/// `held` after every report of a `short_positions` chunk, in the order published.
fn told_short_positions(held: &mut Option<ShortPositionsHeld>, chunk: &Chunk) {
    let columns = ShortPositionColumns::new(chunk);
    for row in 0..chunk.len() {
        held.get_or_insert_default().told(
            columns.published[row],
            columns.reporter_key[row],
            columns.ratio.get(row),
            columns.shares.get(row),
        );
    }
}

/// Row `row` of a `margin_alert` chunk.
fn alert_row(columns: &MarginAlertColumns, row: usize) -> AlertRow {
    (
        columns.date[row],
        columns.reasons[row],
        columns
            .regulation
            .get(row)
            .and_then(|class| class.parse::<u16>().ok())
            .map(f64::from),
        std::array::from_fn(|k| columns.numbers[k].get(row)),
    )
}

/// The last row of a `margin_alert` chunk.
fn last_alert(chunk: &Chunk) -> Option<AlertRow> {
    let row = chunk.len().checked_sub(1)?;
    Some(alert_row(&MarginAlertColumns::new(chunk), row))
}

/// The last row of a `margin_interest` chunk: the day its balance is of and its numbers.
fn last_margin(chunk: &Chunk) -> Option<MarginNumbers> {
    let row = chunk.len().checked_sub(1)?;
    let columns = MarginColumns::new(chunk);
    Some((
        columns.date[row],
        std::array::from_fn(|k| columns.numbers[k].get(row)),
    ))
}

thread_local! {
    /// The emptied memos of finished lanes, for the next lanes.
    static MEMOS: RefCell<Vec<Memo>> = const { RefCell::new(Vec::new()) };
}

impl Drop for Lane<'_, '_> {
    /// The lane's buffers go back to the pool for the next lane, and its memo to
    /// [`MEMOS`].
    fn drop(&mut self) {
        for buf in self.memo.iter_mut().filter_map(Option::take) {
            buf.recycle();
        }
        let memo = std::mem::take(&mut self.memo);
        let known = std::mem::take(&mut self.known);
        MEMOS.with_borrow_mut(|memos| {
            if memos.len() < 8 {
                memos.push((memo, known));
            }
        });
    }
}

impl<'c, 'a> Lane<'c, 'a> {
    fn new(ctx: &'c Context<'a>, lane: usize, kind: LaneKind) -> Lane<'c, 'a> {
        let nodes = ctx.plan.nodes.len();
        let (memo, mut known) = MEMOS
            .with_borrow_mut(Vec::pop)
            .filter(|(memo, _)| memo.len() == nodes)
            .unwrap_or_else(|| (vec![None; nodes], vec![usize::MAX; nodes]));
        known.fill(usize::MAX);
        Lane {
            ctx,
            lane,
            kind,
            memo,
            known,
            membership: vec![None; ctx.plan.decls.len()],
            cumulative: None,
        }
    }

    fn day_index(&self, day: i32) -> Result<Option<usize>, EvalError> {
        match self.ctx.sessions.binary_search(&day) {
            Ok(t) => Ok(Some(t)),
            Err(_) if day > self.ctx.grid_first => Err(EvalError::new(
                "DSL_UNRESOLVED_CALENDAR",
                format!("観測市場日でない {} に価格行があります", Date(day)),
            )),
            Err(_) => Ok(None),
        }
    }

    /// [`Lane::day_index`] of a day not before the day of the previous call that gave
    /// `cursor` (0 on the first call): searches forward from there.
    fn day_after(&self, day: i32, cursor: &mut usize) -> Result<Option<usize>, EvalError> {
        let sessions = self.ctx.sessions;
        let mut t = *cursor;
        if t > 0 && t <= sessions.len() && sessions[t - 1] >= day {
            // Not in day order: search the whole window.
            return self.day_index(day);
        }
        while t < sessions.len() && sessions[t] < day {
            t += 1;
        }
        *cursor = t;
        if t < sessions.len() && sessions[t] == day {
            *cursor = t + 1;
            return Ok(Some(t));
        }
        self.day_index(day)
    }

    /// Node `id`'s values on this lane (evaluated by [`Lane::eval`]).
    fn get(&self, id: usize) -> &Buf {
        self.memo[id].as_ref().expect("an evaluated node")
    }

    /// The window's first day (from 0) whose value of node `id` is read on this lane
    /// ([`LaneNeeds`]): a history function does not compute the days before it.
    fn from(&self, id: usize) -> usize {
        let Some(needs) = self.ctx.needs else {
            return 0;
        };
        let days = &needs.days[id];
        let day = if days.len() == 1 {
            days[0]
        } else {
            days[self.lane]
        };
        day.saturating_sub(self.ctx.shift)
            .saturating_sub(self.ctx.base)
    }

    /// Evaluates, in a window that ends on calendar day `end` and reads no value the lanes
    /// share, the instrument's functions that carry a state and read an operand in it: the
    /// states at the window's end are those of evaluating everything, and nothing else of
    /// the window is read later. A node that reads an operand before `end` has no
    /// cross-sectional node below it (that node would be read before `end` too).
    fn carry(mut self, needs: &LaneNeeds, end: usize) -> Result<(), EvalError> {
        let plan = self.ctx.plan;
        for (id, node) in plan.nodes.iter().enumerate() {
            if node.lane == LaneKind::Instrument
                && node.op.stateful()
                && needs.reads_before(plan, id, self.lane, end)
            {
                self.eval(id)?;
            }
        }
        Ok(())
    }

    /// Evaluates node `id` on this lane, once ([`Lane::get`] gives its values).
    fn eval(&mut self, id: usize) -> Result<(), EvalError> {
        if self.memo[id].is_some() {
            return Ok(());
        }
        if let Some(group) = self.ctx.plan.sibling[id] {
            return self.eval_siblings(group);
        }
        if let Some(chain) = self.ctx.plan.chain[id] {
            return self.eval_chain(chain);
        }
        self.eval_plain(id)
    }

    /// Evaluates node `id` on this lane as a column of its own (its operands as
    /// [`Lane::eval`] evaluates them).
    /// The node of `value_when(…, nth=n)` (n of 2 or more), kept out of the evaluation's
    /// match: a function that the other nodes' evaluation does not carry or inline.
    #[cold]
    #[inline(never)]
    fn value_when_nth_node(&self, id: usize, start: i64, nth: usize, x: &Buf, y: &Buf) -> Buf {
        let slot = self.ctx.plan.slots[id].expect("a stateful node has a slot");
        let mut state = match &self.ctx.carry.nodes[self.lane][slot] {
            Some(NodeState::ValueWhenNth(s)) => s.clone(),
            _ => ValueWhenNthState::default(),
        };
        let out = value_when_nth(
            x,
            y,
            self.ctx.starts[&start],
            self.ctx.base,
            nth,
            &mut state,
        );
        *self.ctx.next.borrow_mut().node(slot, self.lane) = Some(NodeState::ValueWhenNth(state));
        out
    }

    fn eval_plain(&mut self, id: usize) -> Result<(), EvalError> {
        let node = &self.ctx.plan.nodes[id];
        let days = self.ctx.days;
        let mut started = None;
        let buf = if let Some(matrix) = &self.ctx.matrices[id]
            && node.op == Op::Broadcast
        {
            let matrix = matrix.clone();
            self.broadcast(&matrix, &node.args)?
        } else if let Some(matrix) = &self.ctx.matrices[id] {
            let range = self.lane * days..(self.lane + 1) * days;
            let mut buf = Buf::of(0, f64::NAN, None);
            buf.v.extend_from_slice(&matrix.values[range.clone()]);
            buf.r.extend_from_slice(&matrix.reasons[range]);
            buf
        } else {
            for &a in &node.args {
                self.eval(a)?;
            }
            started = self.ctx.node_times.as_ref().map(|_| Instant::now());
            // Every operation here has at most two operands, except `if` (three).
            let x = node.args.first().map(|&a| self.get(a));
            let y = node.args.get(1).map(|&a| self.get(a));
            let z = node.args.get(2).map(|&a| self.get(a));
            match &node.op {
                Op::Const(value) => Buf::filled(days, *value),
                Op::Bar(field) => self.bar(*field)?,
                Op::Key => self.key(),
                Op::Random(seed) => Buf {
                    v: self
                        .ctx
                        .sessions
                        .iter()
                        .map(|&day| random(*seed, self.ctx.ids[self.lane], day))
                        .collect(),
                    r: vec![None; days],
                },
                Op::Weekday => Buf {
                    v: self
                        .ctx
                        .sessions
                        .iter()
                        .map(|&day| f64::from((day + 3).rem_euclid(7) + 1))
                        .collect(),
                    r: vec![None; days],
                },
                Op::WeekIndex => Buf {
                    v: self
                        .ctx
                        .sessions
                        .iter()
                        .map(|&day| f64::from((day - 4).div_euclid(7)))
                        .collect(),
                    r: vec![None; days],
                },
                Op::MonthIndex => Buf {
                    v: self
                        .ctx
                        .sessions
                        .iter()
                        .map(|&day| f64::from(qrp_data::Date(day).month() - 1970 * 12))
                        .collect(),
                    r: vec![None; days],
                },
                Op::UsdJpy => Buf {
                    v: self.ctx.usdjpy.0.to_vec(),
                    r: self.ctx.usdjpy.1.to_vec(),
                },
                Op::Alt(read) => {
                    let cells = self
                        .ctx
                        .alt
                        .iter()
                        .find_map(|(each, cells)| (*each == read).then_some(cells))
                        .expect("the declared series a node reads is read");
                    // One series for the market, or one for each instrument (its lane).
                    let (v, r) = cells[if read.each { self.lane } else { 0 }];
                    Buf {
                        v: v.to_vec(),
                        r: r.to_vec(),
                    }
                }
                Op::FxSession(cut) => Buf {
                    v: self.ctx.fx_session[*cut].0.to_vec(),
                    r: self.ctx.fx_session[*cut].1.to_vec(),
                },
                Op::MonthStart => {
                    let slot = self.ctx.plan.slots[id].expect("a stateful node has a slot");
                    let mut state = match &self.ctx.carry.nodes[self.lane][slot] {
                        Some(NodeState::MonthStart(s)) => *s,
                        _ => MonthStartState::default(),
                    };
                    let out = month_start(x.expect("an operand"), self.ctx.sessions, &mut state);
                    *self.ctx.next.borrow_mut().node(slot, self.lane) =
                        Some(NodeState::MonthStart(state));
                    out
                }
                Op::ValueWhen(start) => {
                    let slot = self.ctx.plan.slots[id].expect("a stateful node has a slot");
                    let mut state = match &self.ctx.carry.nodes[self.lane][slot] {
                        Some(NodeState::ValueWhen(s)) => *s,
                        _ => ValueWhenState::default(),
                    };
                    let out = value_when(
                        x.expect("a condition"),
                        y.expect("an x"),
                        self.ctx.starts[start],
                        self.ctx.base,
                        &mut state,
                    );
                    *self.ctx.next.borrow_mut().node(slot, self.lane) =
                        Some(NodeState::ValueWhen(state));
                    out
                }
                Op::ValueWhenNth(start, nth) => self.value_when_nth_node(
                    id,
                    *start,
                    *nth,
                    x.expect("a condition"),
                    y.expect("an x"),
                ),
                Op::Since(fold, start) => {
                    let slot = self.ctx.plan.slots[id].expect("a stateful node has a slot");
                    let mut state = match &self.ctx.carry.nodes[self.lane][slot] {
                        Some(NodeState::Since(s)) => *s,
                        _ => SinceState::default(),
                    };
                    let out = since(
                        *fold,
                        x.expect("a condition"),
                        y.expect("an x"),
                        self.ctx.starts[start],
                        self.ctx.base,
                        &mut state,
                    );
                    *self.ctx.next.borrow_mut().node(slot, self.lane) =
                        Some(NodeState::Since(state));
                    out
                }
                op if op.stateful() => {
                    let slot = self.ctx.plan.slots[id].expect("a stateful node has a slot");
                    let carried = self.ctx.carry.nodes[self.lane][slot].as_ref();
                    let mut next = self.ctx.next.borrow_mut();
                    let side_by_side = (op.stride() > 1).then(|| {
                        let operands: Vec<&Buf> = [x, y, z].into_iter().flatten().collect();
                        zipped(&operands)
                    });
                    let out = stateful(
                        op,
                        side_by_side.as_ref().or(x).expect("an operand"),
                        carried,
                        self.ctx.base,
                        self.from(id),
                        self.ctx.starts,
                        next.node(slot, self.lane),
                        &mut self.ctx.scratch.borrow_mut(),
                    );
                    out.finish()
                }
                op => apply(op, x.expect("an operand"), y, z, days),
            }
        };
        if let (Some(times), Some(started)) = (&self.ctx.node_times, started) {
            let time = &mut times.borrow_mut()[id];
            (time.0, time.1) = (time.0 + started.elapsed(), time.1 + 1);
        }
        self.memo[id] = Some(buf);
        Ok(())
    }

    /// Every member of sibling group `group` ([`Plan::siblings`]) on this lane, from its
    /// input evaluated once: `wilder_mean`s side by side ([`wilder_many`]), the other
    /// functions one member after another over the same input.
    fn eval_siblings(&mut self, group: usize) -> Result<(), EvalError> {
        let plan = self.ctx.plan;
        let members = &plan.siblings[group];
        let input = plan.nodes[members[0]].args[0];
        self.eval(input)?;
        let started = self.ctx.node_times.as_ref().map(|_| Instant::now());
        let mut outs: Vec<Buf> = Vec::with_capacity(members.len());
        let x = self.get(input);
        let lane = self.lane;
        let slot = |id: usize| plan.slots[id].expect("a stateful node has a slot");
        if let Op::Wilder(_, start) | Op::Ema(_, start) = plan.nodes[members[0]].op {
            let start = self.ctx.starts[&start];
            let mut states: Vec<WilderState> = members
                .iter()
                .map(|&id| match &self.ctx.carry.nodes[lane][slot(id)] {
                    Some(NodeState::Wilder(s) | NodeState::Ema(s)) => *s,
                    _ => WilderState::default(),
                })
                .collect();
            let smooths: Vec<(usize, f64)> = members
                .iter()
                .map(|&id| smoothing(&plan.nodes[id].op))
                .collect();
            let mut next = self.ctx.next.borrow_mut();
            let (means, known) = wilder_many(x, &smooths, start, self.ctx.base, &mut states);
            let means = means.into_iter().zip(known);
            for ((&id, state), (mut out, known)) in members.iter().zip(states).zip(means) {
                *next.node(slot(id), lane) = Some(match plan.nodes[id].op {
                    Op::Wilder(..) => NodeState::Wilder(state),
                    _ => NodeState::Ema(state),
                });
                // Only the days before `known` can have a reason or a non-finite value.
                finish_cells(&mut out.sub(..known));
                self.known[id] = last_reason(&out.r[..known]).map_or(0, |t| t + 1);
                self.memo[id] = Some(out);
            }
        } else {
            for &id in members {
                let carried = self.ctx.carry.nodes[lane][slot(id)].as_ref();
                let mut next = self.ctx.next.borrow_mut();
                outs.push(stateful(
                    &plan.nodes[id].op,
                    x,
                    carried,
                    self.ctx.base,
                    self.from(id),
                    self.ctx.starts,
                    next.node(slot(id), lane),
                    &mut self.ctx.scratch.borrow_mut(),
                ));
            }
        }
        for (&id, out) in members.iter().zip(outs) {
            self.memo[id] = Some(out.finish());
        }
        if let (Some(times), Some(started)) = (&self.ctx.node_times, started) {
            // The group's time, shared by its members.
            let share = started.elapsed() / members.len() as u32;
            let mut times = times.borrow_mut();
            for &id in members {
                let time = &mut times[id];
                (time.0, time.1) = (time.0 + share, time.1 + 1);
            }
        }
        Ok(())
    }

    /// A broadcast node's values on this lane: the source's lane 0 (the market), or each
    /// day the lane of the instrument's group key (unknown with the key's reason when the
    /// key is unknown).
    fn broadcast(&mut self, matrix: &Matrix, args: &[usize]) -> Result<Buf, EvalError> {
        let days = self.ctx.days;
        let mut buf = Buf::of(0, f64::NAN, None);
        if args.len() == 1 {
            buf.v.extend_from_slice(&matrix.values[..days]);
            buf.r.extend_from_slice(&matrix.reasons[..days]);
            return Ok(buf);
        }
        self.eval(args[1])?;
        let key = self.get(args[1]);
        buf.v.resize(days, f64::NAN);
        buf.r.resize(days, None);
        for t in 0..days {
            match key.r[t] {
                Some(reason) => buf.r[t] = Some(reason),
                None => {
                    let cell = key.v[t] as usize * days + t;
                    (buf.v[t], buf.r[t]) = (matrix.values[cell], matrix.reasons[cell]);
                }
            }
        }
        Ok(buf)
    }

    fn bar(&mut self, field: BarField) -> Result<Buf, EvalError> {
        debug_assert_eq!(self.kind, LaneKind::Instrument);
        if field.shorts() {
            return Ok(self.sector_shorts(field));
        }
        if field.index() {
            return Ok(self.index(field));
        }
        if field.classified() {
            return Ok(self.class_condition(field));
        }
        if field.fins() {
            return Ok(self.fins(field));
        }
        if field.margin() {
            return Ok(self.margin(field));
        }
        if field.alert() {
            return Ok(self.alert(field));
        }
        if let BarField::ShortPos(part) = field {
            return Ok(self.short_positions(part));
        }
        let days = self.ctx.days;
        let i = self.lane;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        if field == BarField::Factor {
            for chunk in self.ctx.factors.chunks(i) {
                let columns = FactorColumns::new(&chunk);
                for (row, day) in columns.session_dates.iter().enumerate() {
                    if let Ok(t) = self.ctx.sessions.binary_search(day) {
                        match columns.adjustment_factor.get(row) {
                            Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                            None => buf.r[t] = Some(Reason::MissingValue),
                        }
                    }
                }
            }
            return Ok(buf);
        }
        if field == BarField::MarketCap {
            for chunk in self.ctx.valuation.chunks(i) {
                let columns = ValuationColumns::new(&chunk);
                for (row, day) in columns.session_dates.iter().enumerate() {
                    if let Ok(t) = self.ctx.sessions.binary_search(day) {
                        match columns.market_cap.get(row) {
                            // Stored in millions of yen.
                            Some(v) => (buf.v[t], buf.r[t]) = (v * 1_000_000.0, None),
                            None => buf.r[t] = Some(Reason::MissingValue),
                        }
                    }
                }
            }
            return Ok(buf);
        }
        if field.adjusted() && self.cumulative.is_none() {
            let (cumulative, product) = CumulativeFactors::resume(
                self.ctx.market.chunks(i),
                self.ctx.factors.chunks(i),
                self.ctx.carry.instruments[i].factor_product,
            );
            self.ctx.next.borrow_mut().instrument(i).factor_product = product;
            self.cumulative = Some(cumulative);
        }
        let mut row_index = 0;
        // The rows come in day order: each is looked up from where the one before it was.
        let mut cursor = 0;
        for chunk in self.ctx.market.chunks(i) {
            let bars = BarColumns::new(&chunk);
            for (row, day) in bars.session_dates.iter().enumerate() {
                let price_row = row_index;
                row_index += 1;
                let Some(t) = self.day_after(*day, &mut cursor)? else {
                    continue;
                };
                let adjust = |price: f64| {
                    self.cumulative
                        .as_ref()
                        .map_or(price, |c| c.adjust_price(price_row, price))
                };
                let value = match field {
                    BarField::Open => Some(bars.open[row]),
                    BarField::High => Some(bars.high[row]),
                    BarField::Low => Some(bars.low[row]),
                    BarField::Close => Some(bars.close[row]),
                    BarField::Volume => bars.volume.get(row),
                    BarField::AdjOpen => Some(adjust(bars.open[row])),
                    BarField::AdjHigh => Some(adjust(bars.high[row])),
                    BarField::AdjLow => Some(adjust(bars.low[row])),
                    BarField::AdjClose => Some(adjust(bars.close[row])),
                    BarField::AdjVolume => bars.volume.get(row).map(|v| {
                        self.cumulative
                            .as_ref()
                            .map_or(v, |c| c.adjust_volume(price_row, v))
                    }),
                    BarField::Turnover => bars.turnover.get(row),
                    BarField::Factor
                    | BarField::MarketCap
                    | BarField::Topix100
                    | BarField::Loanable
                    | BarField::MarketCode
                    | BarField::Fins(_)
                    | BarField::Disclosed
                    | BarField::EarningsIn
                    | BarField::EarningsInSessions
                    | BarField::EarningsInQuarter(_)
                    | BarField::NextPeriod
                    | BarField::LastPeriod
                    | BarField::Margin(_)
                    | BarField::MarginAge
                    | BarField::Alert(_)
                    | BarField::AlertReason(_)
                    | BarField::AlertRegulation
                    | BarField::AlertAge
                    | BarField::ShortPos(_)
                    | BarField::SectorCode
                    | BarField::SectorShort(_)
                    | BarField::SectorShortAge
                    | BarField::Topix(_)
                    | BarField::SectorIndex(_) => unreachable!(),
                };
                match value {
                    Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                    None => buf.r[t] = Some(Reason::MissingValue),
                }
            }
        }
        Ok(buf)
    }

    /// The group key (index into `keys`) of the classification row in effect each day:
    /// the carried row ([`InstrumentState::group_key`]), then the window's rows.
    fn key(&self) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried = &self.ctx.carry.instruments[self.lane].group_key;
        let mut current: Option<Option<&str>> = carried.as_ref().map(Option::as_deref);
        let rows = self.ctx.classification.chunks(self.lane).flat_map(|chunk| {
            let columns = ClassificationColumns::new(&chunk);
            (0..chunk.len()).map(move |i| (columns.effective_from[i], columns.sector33_code.get(i)))
        });
        let mut rows = rows.peekable();
        for t in 0..days {
            while let Some(&(from, code)) = rows.peek() {
                if from > self.ctx.sessions[t] {
                    break;
                }
                current = Some(code);
                rows.next();
            }
            match current {
                None => {}
                Some(None) => buf.r[t] = Some(Reason::MissingValue),
                Some(Some(code)) => {
                    let k = self.ctx.keys.binary_search_by(|key| key.as_str().cmp(code));
                    let k = k.expect("collected key");
                    (buf.v[t], buf.r[t]) = (k as f64, None);
                }
            }
        }
        // The window's rows after its last day are in effect from the next window on.
        if let Some((_, code)) = rows.last() {
            current = Some(code);
        }
        if current != carried.as_ref().map(Option::as_deref) {
            self.ctx.next.borrow_mut().instrument(self.lane).group_key =
                current.map(|code| code.map(str::to_owned));
        }
        buf
    }

    /// Whether the classification row in effect each day satisfies `field`
    /// ([`class_condition`]): the carried row ([`InstrumentState::topix100`],
    /// [`InstrumentState::loanable`]), then the window's rows.
    fn class_condition(&self, field: BarField) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried_state = &self.ctx.carry.instruments[self.lane];
        let numbers = |condition: Option<Option<bool>>| condition.map(|c| c.map(f64::from));
        let carried = match field {
            BarField::Topix100 => numbers(carried_state.topix100),
            BarField::Loanable => numbers(carried_state.loanable),
            BarField::SectorCode => carried_state.sector_code,
            _ => carried_state.market_code,
        };
        let mut current = carried;
        let rows = self.ctx.classification.chunks(self.lane).flat_map(|chunk| {
            let columns = ClassificationColumns::new(&chunk);
            (0..chunk.len()).map(move |i| {
                let scale = class_number(field, &columns, i);
                (columns.effective_from[i], scale)
            })
        });
        let mut rows = rows.peekable();
        for t in 0..days {
            while let Some(&(from, scale)) = rows.peek() {
                if from > self.ctx.sessions[t] {
                    break;
                }
                current = Some(scale);
                rows.next();
            }
            match current {
                None => {}
                Some(None) => buf.r[t] = Some(Reason::MissingValue),
                Some(Some(value)) => (buf.v[t], buf.r[t]) = (value, None),
            }
        }
        if let Some((_, scale)) = rows.last() {
            current = Some(scale);
        }
        if current != carried {
            let mut next = self.ctx.next.borrow_mut();
            let state = next.instrument(self.lane);
            let condition = |number: Option<Option<f64>>| number.map(|n| n.map(|v| v != 0.0));
            match field {
                BarField::Topix100 => state.topix100 = condition(current),
                BarField::Loanable => state.loanable = condition(current),
                BarField::SectorCode => state.sector_code = current,
                _ => state.market_code = current,
            }
        }
        buf
    }

    /// A `sector_*` field of `short_ratio` each day: of the sector the instrument's
    /// classification row in effect names ([`BarField::SectorCode`]), on the last day
    /// `short_ratio` tells before the session (a day's figures are published after its
    /// close). Unknown without a classification row, a day told before the session, or that
    /// day's row of the sector (`MissingRow`); a row without the value is `MissingValue`.
    fn sector_shorts(&self, field: BarField) -> Buf {
        let mut buf = self.class_condition(BarField::SectorCode);
        let shorts = self.ctx.shorts.expect("the plan reads short_ratio");
        for t in 0..self.ctx.days {
            if buf.r[t].is_some() {
                continue;
            }
            let session = self.ctx.sessions[t];
            let told = shorts.before(session).and_then(|(day, sectors)| {
                let values = sectors.get(&(buf.v[t] as u32))?;
                Some(match field {
                    BarField::SectorShort(k) => values[k as usize],
                    _ => Some(f64::from(session - day)),
                })
            });
            (buf.v[t], buf.r[t]) = match told {
                None => (f64::NAN, Some(Reason::MissingRow)),
                Some(None) => (f64::NAN, Some(Reason::MissingValue)),
                Some(Some(value)) => (value, None),
            };
        }
        buf
    }

    /// A `topix_*` or `sector_index_*` field each day: the session's own bar of TOPIX, or
    /// of the index of the sector the instrument's classification in effect that day names
    /// (as the instrument's own `close` is the session's). Unknown (`MissingRow`) on a day
    /// without a bar of the index, or without a sector that has an index; `MissingValue`
    /// for a price the bar does not tell (an index told by its close alone).
    fn index(&self, field: BarField) -> Buf {
        let indices = self.ctx.indices.expect("the plan reads an index");
        let sector = match field {
            BarField::SectorIndex(_) => Some(self.class_condition(BarField::SectorCode)),
            _ => None,
        };
        let mut buf = Buf::missing(self.ctx.days, Reason::MissingRow);
        for t in 0..self.ctx.days {
            let session = self.ctx.sessions[t];
            let bar = match (field, &sector) {
                (BarField::Topix(_), _) => indices.topix.get(&session),
                (_, Some(sector)) if sector.r[t].is_some() => {
                    buf.r[t] = sector.r[t];
                    continue;
                }
                (_, Some(sector)) => sector_index(sector.v[t] as u32)
                    .and_then(|index| indices.sectors.get(&(session, index))),
                _ => unreachable!(),
            };
            let (BarField::Topix(k) | BarField::SectorIndex(k)) = field else {
                unreachable!()
            };
            match bar.map(|prices| prices[k as usize]) {
                None => {}
                Some(None) => buf.r[t] = Some(Reason::MissingValue),
                Some(Some(price)) => (buf.v[t], buf.r[t]) = (price, None),
            }
        }
        buf
    }

    /// A `fins` field each day: number `k` ([`BarField::Fins`]) of the row in effect (the
    /// carried row, [`InstrumentState::fins`], then the window's rows), or whether a row
    /// takes effect that day ([`BarField::Disclosed`]). Unknown (`MissingRow`) before the
    /// instrument's first row.
    fn fins(&self, field: BarField) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried = self.ctx.carry.instruments[self.lane].fins;
        let carried_period = self.ctx.carry.instruments[self.lane].fins_period;
        let mut current = carried;
        let mut current_period = carried_period;
        let rows = self.ctx.fins.chunks(self.lane).flat_map(|chunk| {
            let columns = FinsColumns::new(&chunk);
            (0..chunk.len()).map(move |i| {
                let numbers: FinsNumbers = std::array::from_fn(|k| columns.numbers[k].get(i));
                (
                    columns.session_dates[i],
                    numbers,
                    period_number(columns.period.get(i)),
                )
            })
        });
        let mut rows = rows.peekable();
        for t in 0..days {
            let mut starts = false;
            while let Some(&(from, numbers, period)) = rows.peek() {
                if from > self.ctx.sessions[t] {
                    break;
                }
                starts = from == self.ctx.sessions[t];
                current = Some(numbers);
                current_period = period;
                rows.next();
            }
            let Some(numbers) = current else {
                continue;
            };
            let value = match field {
                BarField::Disclosed => Some(f64::from(u8::from(
                    starts && numbers[FINS_DISCLOSURE] == Some(1.0),
                ))),
                BarField::Fins(k) => numbers[k as usize],
                // The nearest announced date that is not before today (calendar days).
                BarField::EarningsIn => numbers[FINS_SCHEDULE..FINS_SCHEDULE + FINS_QUARTERS]
                    .iter()
                    .flatten()
                    .map(|date| date - f64::from(self.ctx.sessions[t]))
                    .filter(|days| *days >= 0.0)
                    .min_by(f64::total_cmp),
                // The trading days to that nearest date (the rule calendar; unknown outside it).
                BarField::EarningsInSessions => numbers
                    [FINS_SCHEDULE..FINS_SCHEDULE + FINS_QUARTERS]
                    .iter()
                    .flatten()
                    .filter(|date| **date >= f64::from(self.ctx.sessions[t]))
                    .min_by(|a, b| a.total_cmp(b))
                    .and_then(|date| {
                        qrp_data::jp_sessions_until(
                            qrp_data::Date(self.ctx.sessions[t]),
                            qrp_data::Date(*date as i32),
                        )
                    })
                    .map(f64::from),
                // One quarter's announced date, if it is not before today.
                BarField::EarningsInQuarter(q) => numbers[FINS_SCHEDULE + usize::from(q)]
                    .map(|date| date - f64::from(self.ctx.sessions[t]))
                    .filter(|days| *days >= 0.0),
                // The quarter (1 to 4) of the nearest announced date; the earliest quarter wins a tie.
                BarField::NextPeriod => numbers[FINS_SCHEDULE..FINS_SCHEDULE + FINS_QUARTERS]
                    .iter()
                    .enumerate()
                    .filter_map(|(q, date)| {
                        let days = (*date)? - f64::from(self.ctx.sessions[t]);
                        (days >= 0.0).then_some((days, q))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                    .map(|(_, q)| (q + 1) as f64),
                // The quarter (1 to 4) of the latest results.
                BarField::LastPeriod => current_period.map(f64::from),
                _ => unreachable!(),
            };
            match value {
                Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                None => buf.r[t] = Some(Reason::MissingValue),
            }
        }
        if let Some((_, numbers, period)) = rows.last() {
            current = Some(numbers);
            current_period = period;
        }
        if current != carried || current_period != carried_period {
            let mut next = self.ctx.next.borrow_mut();
            let state = next.instrument(self.lane);
            state.fins = current;
            state.fins_period = current_period;
        }
        buf
    }

    /// A `short_pos_*` field each day: of the positions public by the `short_positions`
    /// reports published before the session (what the reports before the window tell,
    /// [`InstrumentState::short_positions`], then the window's reports whose day of
    /// publication is before the session). Per reporter the report published last counts,
    /// and only while it tells [`qrp_data::SHORT_POSITION_PUBLIC_FROM`] or more. Unknown
    /// (`MissingRow`) until the instrument's first report is published.
    fn short_positions(&self, part: ShortPosPart) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried = &self.ctx.carry.instruments[self.lane].short_positions;
        let mut current = carried.clone();
        let rows = self
            .ctx
            .short_positions
            .chunks(self.lane)
            .flat_map(|chunk| {
                let columns = ShortPositionColumns::new(&chunk);
                (0..chunk.len())
                    .map(|i| {
                        (
                            columns.published[i],
                            columns.reporter_key[i],
                            columns.ratio.get(i),
                            columns.shares.get(i),
                        )
                    })
                    .collect::<Vec<_>>()
            });
        let mut rows = rows.peekable();
        for t in 0..days {
            while let Some(&(published, reporter, ratio, shares)) = rows.peek() {
                if published >= self.ctx.sessions[t] {
                    break;
                }
                current
                    .get_or_insert_default()
                    .told(published, reporter, ratio, shares);
                rows.next();
            }
            let Some(held) = &current else {
                continue;
            };
            let value = match part {
                ShortPosPart::Ratio => Some(held.reporters.iter().map(|(_, r, _)| r).sum()),
                // Unknown when a reporter counted tells no shares.
                ShortPosPart::Shares => held.reporters.iter().map(|(_, _, s)| *s).sum(),
                ShortPosPart::Holders => Some(held.reporters.len() as f64),
                ShortPosPart::Age => Some(f64::from(self.ctx.sessions[t] - held.published)),
            };
            match value {
                Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                None => buf.r[t] = Some(Reason::MissingValue),
            }
        }
        for (published, reporter, ratio, shares) in rows {
            current
                .get_or_insert_default()
                .told(published, reporter, ratio, shares);
        }
        if current != *carried {
            self.ctx
                .next
                .borrow_mut()
                .instrument(self.lane)
                .short_positions = current;
        }
        buf
    }

    /// An `alert_*` field each day: of the `margin_alert` row published last before the
    /// session (the carried row, [`InstrumentState::alert`], then the window's rows whose
    /// day of publication is before the session; of the rows published on one day, the one
    /// of the latest balance day). Unknown (`MissingRow`) until the instrument's first row
    /// is published; the row stays read after the exchange stops publishing.
    fn alert(&self, field: BarField) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried = self.ctx.carry.instruments[self.lane].alert;
        let mut current = carried;
        let rows = self.ctx.alert.chunks(self.lane).flat_map(|chunk| {
            let columns = MarginAlertColumns::new(&chunk);
            (0..chunk.len())
                .map(|i| (columns.published[i], alert_row(&columns, i)))
                .collect::<Vec<_>>()
        });
        let mut rows = rows.peekable();
        for t in 0..days {
            while let Some(&(published, row)) = rows.peek() {
                if published >= self.ctx.sessions[t] {
                    break;
                }
                current = Some(row);
                rows.next();
            }
            let Some((date, reasons, regulation, numbers)) = current else {
                continue;
            };
            let value = match field {
                BarField::Alert(k) => numbers[k as usize],
                BarField::AlertReason(k) => Some(f64::from(reasons >> k & 1)),
                BarField::AlertRegulation => regulation,
                BarField::AlertAge => Some(f64::from(self.ctx.sessions[t] - date)),
                _ => unreachable!(),
            };
            match value {
                Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                None => buf.r[t] = Some(Reason::MissingValue),
            }
        }
        if let Some((_, row)) = rows.last() {
            current = Some(row);
        }
        if current != carried {
            self.ctx.next.borrow_mut().instrument(self.lane).alert = current;
        }
        buf
    }

    /// A `margin_*` field each day: of the `margin_interest` row published last before the
    /// session (the carried row, [`InstrumentState::margin`], then the window's rows whose
    /// day of publication is before the session: a row published on a session is read from
    /// the next one). Unknown (`MissingRow`) until the instrument's first row is published.
    fn margin(&self, field: BarField) -> Buf {
        let days = self.ctx.days;
        let mut buf = Buf::missing(days, Reason::MissingRow);
        let carried = self.ctx.carry.instruments[self.lane].margin;
        let mut current = carried;
        let rows = self.ctx.margin.chunks(self.lane).flat_map(|chunk| {
            let columns = MarginColumns::new(&chunk);
            (0..chunk.len()).map(move |i| {
                let numbers = std::array::from_fn(|k| columns.numbers[k].get(i));
                (columns.published[i], (columns.date[i], numbers))
            })
        });
        let mut rows = rows.peekable();
        for t in 0..days {
            while let Some(&(published, row)) = rows.peek() {
                if published >= self.ctx.sessions[t] {
                    break;
                }
                current = Some(row);
                rows.next();
            }
            let Some((date, numbers)) = current else {
                continue;
            };
            let value = match field {
                BarField::Margin(k) => numbers[k as usize],
                BarField::MarginAge => Some(f64::from(self.ctx.sessions[t] - date)),
                _ => unreachable!(),
            };
            match value {
                Some(v) => (buf.v[t], buf.r[t]) = (v, None),
                None => buf.r[t] = Some(Reason::MissingValue),
            }
        }
        if let Some((_, row)) = rows.last() {
            current = Some(row);
        }
        if current != carried {
            self.ctx.next.borrow_mut().instrument(self.lane).margin = current;
        }
        buf
    }

    /// Whether this instrument is in declaration `decl`'s population each day: the
    /// universe for the primary declaration, the observed instruments (a row
    /// that day) otherwise.
    fn decl_membership(&mut self, decl: usize) -> Rc<Vec<bool>> {
        if let Some(m) = &self.membership[decl] {
            return m.clone();
        }
        let (i, days) = (self.lane, self.ctx.days);
        let (interface, primary) = self.ctx.plan.decls[decl];
        let member = if primary {
            let universe = self.ctx.qualified.expect("universe with a primary");
            universe
                .row(i)
                .iter()
                .map(|r| *r == QualificationReason::Qualified)
                .collect()
        } else {
            let mut member = vec![false; days];
            match interface {
                Interface::EquityBar => {
                    for chunk in self.ctx.market.chunks(i) {
                        for day in BarColumns::new(&chunk).session_dates {
                            if let Ok(t) = self.ctx.sessions.binary_search(day) {
                                member[t] = true;
                            }
                        }
                    }
                }
                // A market input: every instrument, every day.
                Interface::UsdJpy | Interface::FxSession | Interface::Alt => member.fill(true),
                Interface::FxBar => {
                    unreachable!("the bars of a currency pair are read by `bars` only")
                }
                Interface::Sector33 => {
                    // From the instrument's first classification row on.
                    let before = self.ctx.carry.instruments[i].classified;
                    let first = self.ctx.classification.chunks(i).find_map(|c| {
                        ClassificationColumns::new(&c)
                            .effective_from
                            .first()
                            .copied()
                    });
                    for (t, day) in self.ctx.sessions.iter().enumerate() {
                        member[t] = before || first.is_some_and(|first| *day >= first);
                    }
                    self.ctx.next.borrow_mut().instrument(i).classified = before || first.is_some();
                }
            }
            member
        };
        let member = Rc::new(member);
        self.membership[decl] = Some(member.clone());
        member
    }

    fn membership(&mut self, decls: u64) -> Vec<bool> {
        let mut out = vec![true; self.ctx.days];
        for decl in 0..self.ctx.plan.decls.len() {
            if decls & (1 << decl) != 0 {
                let member = self.decl_membership(decl);
                for (o, m) in out.iter_mut().zip(member.iter()) {
                    *o &= *m;
                }
            }
        }
        out
    }
}

/// A pointwise operation on one lane.
/// A pointwise operation's values, finished ([`Buf::finish`]).
fn apply(op: &Op, x: &Buf, y: Option<&Buf>, z: Option<&Buf>, days: usize) -> Buf {
    // Every operation below writes every cell's reason, and finishes the cells it writes
    // (the operations with a fast path for known inputs, [`unary`] and [`binary`]).
    let mut out = Buf::unset(days);
    let none = |_: f64| None;
    match *op {
        Op::Neg => unary(x, &mut out, |v| -v, false, none),
        Op::Not => unary(x, &mut out, |v| f64::from(v == 0.0), false, none),
        Op::Abs => unary(x, &mut out, f64::abs, false, none),
        Op::Sign => unary(x, &mut out, sign, false, none),
        Op::Log => unary(x, &mut out, f64::ln, true, |v| {
            (v <= 0.0).then_some(Reason::DomainError)
        }),
        Op::Sqrt => unary(x, &mut out, f64::sqrt, true, |v| {
            (v < 0.0).then_some(Reason::DomainError)
        }),
        Op::IsFinite => unary(x, &mut out, |v| f64::from(v.is_finite()), false, none),
        Op::IsKnown => {
            for t in 0..days {
                out.r[t] = None;
                out.v[t] = f64::from(x.r[t].is_none());
            }
            return out;
        }
        Op::Clip(lo, hi) => unary(x, &mut out, |v| v.clamp(lo, hi), false, none),
        Op::Between(lo, hi) | Op::Digital(lo, hi) => {
            unary(x, &mut out, |v| between(v, lo, hi), false, none)
        }
        Op::Linear(lo, hi) => unary(x, &mut out, |v| linear(v, lo, hi), false, none),
        Op::Normal(center, width) => unary(x, &mut out, |v| normal(v, center, width), false, none),
        Op::Bin(op) => {
            let y = y.expect("a second operand");
            let div = op == BinaryOp::Div;
            match op {
                BinaryOp::Add => binary(x, y, &mut out, div, |a, b| a + b),
                BinaryOp::Sub => binary(x, y, &mut out, div, |a, b| a - b),
                BinaryOp::Max => binary(x, y, &mut out, div, f64::max),
                BinaryOp::Min => binary(x, y, &mut out, div, f64::min),
                BinaryOp::Mul => binary(x, y, &mut out, div, |a, b| a * b),
                BinaryOp::Div => binary(x, y, &mut out, div, |a, b| a / b),
                BinaryOp::Lt => binary(x, y, &mut out, div, |a, b| f64::from(a < b)),
                BinaryOp::Le => binary(x, y, &mut out, div, |a, b| f64::from(a <= b)),
                BinaryOp::Gt => binary(x, y, &mut out, div, |a, b| f64::from(a > b)),
                BinaryOp::Ge => binary(x, y, &mut out, div, |a, b| f64::from(a >= b)),
                BinaryOp::Eq => binary(x, y, &mut out, div, |a, b| f64::from(a == b)),
                BinaryOp::Ne => binary(x, y, &mut out, div, |a, b| f64::from(a != b)),
                BinaryOp::And => logical(x, y, &mut out, false),
                BinaryOp::Or => logical(x, y, &mut out, true),
            }
        }
        Op::Joint => binary(x, y.expect("a second operand"), &mut out, false, |a, _| a),
        Op::If => select(
            x,
            y.expect("a second operand"),
            z.expect("a third operand"),
            &mut out,
        ),
        _ => unreachable!("not a pointwise operation"),
    }
    out
}

/// `if(c, a, b)`: where `c` is known, the cell of `a` (true) or `b` (false) as it is, the
/// other branch's unknown ignored; where `c` is unknown, unknown for `c`'s reason. `out` is
/// finished (the operands are).
fn select(c: &Buf, a: &Buf, b: &Buf, out: &mut Buf) {
    let cells = out.v.iter_mut().zip(out.r.iter_mut());
    for (t, (v, r)) in cells.enumerate() {
        match c.r[t] {
            Some(reason) => (*v, *r) = (f64::NAN, Some(reason)),
            None => {
                let branch = if c.v[t] != 0.0 { a } else { b };
                (*v, *r) = (branch.v[t], branch.r[t]);
            }
        }
    }
}

/// `random(seed)` of an instrument on a day: in [0, 1), from the seed, the instrument's id
/// and the day number alone (docs/spec/dsl.md §5), so the same on any window, resumption
/// or batch. splitmix64 is applied to the seed, then to the result xor-ed with the FNV-1a
/// hash of the id, then to that xor-ed with the day.
pub fn random(seed: u64, id: &str, day: i32) -> f64 {
    fn mix(x: u64) -> u64 {
        let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    let name = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, byte| {
        (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let h = mix(mix(mix(seed) ^ name) ^ u64::from(day as u32));
    (h >> 11) as f64 / (1_u64 << 53) as f64
}

/// `linear_score(v, lo, hi)`.
#[inline(always)]
fn linear(v: f64, lo: f64, hi: f64) -> f64 {
    ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// `normal_score(v, center, width)`.
#[inline(always)]
fn normal(v: f64, center: f64, width: f64) -> f64 {
    (-0.5 * ((v - center) / width).powi(2)).exp()
}

/// `between(v, lo, hi)` / `digital_score(v, lo, hi)`.
#[inline(always)]
fn between(v: f64, lo: f64, hi: f64) -> f64 {
    f64::from(lo <= v && v <= hi)
}

/// The quarter (1 to 4, the full year 4) of a `fins` row's `period` (`1Q`, `2Q`, `3Q`, `FY`);
/// `None` for another or none.
fn period_number(period: Option<&str>) -> Option<u8> {
    match period? {
        "1Q" => Some(1),
        "2Q" => Some(2),
        "3Q" => Some(3),
        "FY" => Some(4),
        _ => None,
    }
}

/// Whether a cell is a day that history and prefix functions skip: its input is missing
/// data (`MISSING_*`, `INCOMPLETE_*`), not an observation (docs/spec/dsl.md §6).
#[inline(always)]
fn skipped(reason: Option<Reason>) -> bool {
    reason.is_some_and(|r| !r.is_fatal())
}

/// A history or prefix function over one window of `x` (grid days `base..`), from the
/// state carried into the window; returns the window's values and writes the state at its
/// end into `into` (reusing the buffers of the state it holds).
#[allow(clippy::too_many_arguments)]
fn stateful(
    op: &Op,
    x: &Buf,
    carried: Option<&NodeState>,
    base: usize,
    from: usize,
    starts: &HashMap<i64, usize>,
    into: &mut Option<NodeState>,
    scratch: &mut Buf,
) -> Buf {
    if let Some(need) = op.history() {
        let history = carried.map(|state| match state {
            NodeState::Lag(h)
            | NodeState::Difference(h)
            | NodeState::PctChange(h)
            | NodeState::Rolling(h)
            | NodeState::Rci(h) => h,
            _ => unreachable!("a history function's state"),
        });
        let mut next = match into.take() {
            Some(
                NodeState::Lag(h)
                | NodeState::Difference(h)
                | NodeState::PctChange(h)
                | NodeState::Rolling(h)
                | NodeState::Rci(h),
            ) => h,
            _ => History::default(),
        };
        // Of several operands, `x` is their cells side by side: the same function of a
        // grid of `k` cells a day, whose value is the cell of a day's last.
        let k = op.stride();
        let out = with_history(
            op,
            x,
            history,
            need * k,
            base * k,
            from * k,
            &mut next,
            scratch,
        );
        *into = Some(match op {
            Op::Lag(_) => NodeState::Lag(next),
            Op::Difference(_) => NodeState::Difference(next),
            Op::PctChange(_) => NodeState::PctChange(next),
            Op::Rolling(..) | Op::Pairs(..) => NodeState::Rolling(next),
            _ => NodeState::Rci(next),
        });
        if k == 1 {
            return out;
        }
        let mut last = Buf::unset(out.v.len() / k);
        for (t, (v, r)) in last.v.iter_mut().zip(last.r.iter_mut()).enumerate() {
            (*v, *r) = (out.v[t * k + k - 1], out.r[t * k + k - 1]);
        }
        out.recycle();
        return last;
    }
    let start = starts[&op.start().expect("a prefix function")];
    let (out, state) = match *op {
        Op::Wilder(..) | Op::Ema(..) => {
            let mut state = match carried {
                Some(NodeState::Wilder(s) | NodeState::Ema(s)) => *s,
                _ => WilderState::default(),
            };
            let (mut outs, _) = wilder_many(
                x,
                &[smoothing(op)],
                start,
                base,
                std::slice::from_mut(&mut state),
            );
            let out = outs.pop().expect("one mean");
            match op {
                Op::Wilder(..) => (out, NodeState::Wilder(state)),
                _ => (out, NodeState::Ema(state)),
            }
        }
        Op::CumMax(_) => {
            let mut state = match carried {
                Some(NodeState::CumulativeMax(s)) => *s,
                _ => CumulativeMaxState::default(),
            };
            let out = cumulative_max(x, start, base, &mut state);
            (out, NodeState::CumulativeMax(state))
        }
        Op::CumSum(_) => {
            let mut state = match carried {
                Some(NodeState::CumulativeSum(s)) => *s,
                _ => CumulativeSumState::default(),
            };
            let out = cumulative_sum(x, start, base, &mut state);
            (out, NodeState::CumulativeSum(state))
        }
        _ => {
            let mut state = match carried {
                Some(NodeState::BarsSince(s)) => *s,
                _ => BarsSinceState::default(),
            };
            let out = bars_since(x, start, base, &mut state);
            (out, NodeState::BarsSince(state))
        }
    };
    *into = Some(state);
    out
}

/// Runs a history function over the carried observations followed by the window's cells
/// (`x`, grid days `base..`), returns the window's values and writes the newest `need`
/// observations into `next` ([`advance`]).
///
/// A window function reads the observations: a day whose input is missing data is skipped
/// (its value is the input's reason), and a window holds the newest observations up to its
/// day however far back they are (`INCOMPLETE_WINDOW` while fewer were seen: the grid
/// starts early enough for each instrument, [`LaneNeeds`]). When the carried observations are the days just before the window and the
/// window has no missing data (most lanes), the observations are the cells: only the
/// window's first `need` days read carried cells, computed over the carried cells joined
/// with those days (in `scratch`), and the other days read the window's cells only, as one
/// pass over the whole grid computes them. Otherwise the observations are gathered first
/// ([`compacted`]).
///
/// The observations are counted from the node's first day (its history's `seen`), which is
/// the grid's first day: a history is never stored, so that an evaluation that resumes from
/// stored states starts its history functions there with no cells, as an evaluation that
/// does not resume starts them on its first day (docs/spec/data.md §4.8).
#[allow(clippy::too_many_arguments)]
fn with_history(
    op: &Op,
    x: &Buf,
    history: Option<&History>,
    need: usize,
    base: usize,
    from: usize,
    next: &mut History,
    scratch: &mut Buf,
) -> Buf {
    let empty = History::default();
    let history = history.unwrap_or(&empty);
    let (tail, seen) = (history.values.len(), history.seen as usize);
    debug_assert!(seen <= base, "a history carried to the window's first day");
    let days = x.v.len();
    // The first cell a day from `from` on may read: the cells before it (not computed, or
    // missing data before the first observation needed) are not read.
    let lo = from.saturating_sub(need).min(days);
    let quiet = known_from(x);
    let fast =
        (lo > 0 || adjoins(history, base)) && !x.r[lo..quiet.max(lo)].iter().any(|r| skipped(*r));
    let out = if fast {
        let head = need.min(days);
        // The kernels write every cell's reason.
        let mut out = Buf::unset(days);
        if head > 0 {
            scratch.v.clear();
            scratch.r.clear();
            scratch.v.extend_from_slice(&history.values);
            scratch.v.extend_from_slice(&x.v[..head]);
            scratch.r.extend_from_slice(&history.reasons);
            scratch.r.extend_from_slice(&x.r[..head]);
            history_kernel(op, scratch, tail, seen - tail, &mut out, 0, tail + from);
        }
        history_kernel(op, x, head, seen, &mut out, head, from);
        out
    } else {
        compacted(op, x, history, from, scratch)
    };
    // The cells `lo..quiet` hold no skipped one when the window was computed directly.
    let clean_from = if fast { lo.min(quiet) } else { quiet };
    advance_known(history, &x.v, &x.r, base, need, next, quiet, clean_from);
    out
}

/// Whether the carried observations of `history` are the grid days just before `base`, one
/// per day (or there are none).
fn adjoins(history: &History, base: usize) -> bool {
    history.values.is_empty()
        || history
            .start()
            .is_some_and(|start| start as usize + history.values.len() == base)
}

/// [`with_history`] over the observations gathered: the carried ones, then the window's
/// cells that are not skipped ([`skipped`]).
fn compacted(op: &Op, x: &Buf, history: &History, from: usize, scratch: &mut Buf) -> Buf {
    let days = x.v.len();
    let (tail, seen) = (history.values.len(), history.seen as usize);
    scratch.v.clear();
    scratch.r.clear();
    scratch.v.extend_from_slice(&history.values);
    scratch.r.extend_from_slice(&history.reasons);
    let mut out = Buf::unset(days);
    // The first observation of a day from `from` on.
    let mut read = None;
    for t in 0..days {
        if skipped(x.r[t]) {
            (out.v[t], out.r[t]) = (f64::NAN, x.r[t]);
        } else {
            if t >= from && read.is_none() {
                read = Some(scratch.v.len());
            }
            scratch.v.push(x.v[t]);
            scratch.r.push(x.r[t]);
        }
    }
    let read = read.unwrap_or(scratch.v.len());
    let mut values = Buf::unset(scratch.v.len() - tail);
    history_kernel(op, scratch, tail, seen - tail, &mut values, 0, read);
    let mut j = 0;
    for t in 0..days {
        if skipped(x.r[t]) {
            continue;
        }
        (out.v[t], out.r[t]) = (values.v[j], values.r[j]);
        j += 1;
    }
    values.recycle();
    out
}

/// Writes into `next` what the window of cells `v`, `r` (grid days `base..`) that follows
/// `history` adds to the history of a history function that reads `need` observations: the
/// observations seen, the start of the newest `need` of them, and those of them that are
/// the window's own. [`History::follow`] puts them after the carried ones.
fn advance(
    history: &History,
    v: &[f64],
    r: &[Option<Reason>],
    base: usize,
    need: usize,
    next: &mut History,
) {
    let quiet = last_reason(r).map_or(0, |t| t + 1);
    advance_known(history, v, r, base, need, next, quiet, quiet);
}

/// [`advance`] with the day after the last cell of `r` with a reason (`quiet`), and a day
/// `clean_from` ≤ `quiet` from which no cell before `quiet` is skipped.
#[allow(clippy::too_many_arguments)]
fn advance_known(
    history: &History,
    v: &[f64],
    r: &[Option<Reason>],
    base: usize,
    need: usize,
    next: &mut History,
    quiet: usize,
    clean_from: usize,
) {
    let days = v.len();
    debug_assert_eq!(quiet, last_reason(r).map_or(0, |t| t + 1));
    debug_assert!(!r[clean_from..quiet].iter().any(|r| skipped(*r)));
    // The days after the window's last reason are all observations (most windows have no
    // reason at all, or only before the first day their values are computed from).
    let observed = days - clean_from
        + r[..clean_from]
            .iter()
            .map(|r| usize::from(!skipped(*r)))
            .sum::<usize>();
    let own = observed.min(need);
    let clean = own <= days - quiet;
    let carried = (need - own).min(history.values.len());
    let tail = history.values.len();
    next.seen = history.seen + observed as u32;
    // The carried cells stay where they are ([`History::follow`] keeps the newest
    // `carried` of them in front of the window's).
    next.values.clear();
    next.reasons.clear();
    // The oldest observation's grid day and the day after the newest, while they are
    // consecutive.
    let mut run = match (carried, history.start()) {
        (0, _) => Some(None),
        (_, Some(start)) => Some(Some((start + (tail - carried) as u32, start + tail as u32))),
        (_, None) => None,
    };
    if clean {
        // The window's newest `own` observations are its last `own` days, one run.
        let t = days - own;
        next.values.extend_from_slice(&v[t..]);
        next.reasons.extend_from_slice(&r[t..]);
        let first = (base + t) as u32;
        next.set_start(match run {
            _ if own == 0 => run.flatten().map(|(start, _)| start),
            Some(None) => Some(first),
            Some(Some((start, at))) if at == first => Some(start),
            _ => None,
        });
        return;
    }
    // The window's newest `own` observations, run by run of consecutive ones.
    let mut t = days;
    let mut found = 0;
    while found < own {
        t -= 1;
        if !skipped(r[t]) {
            found += 1;
        }
    }
    while t < days {
        if skipped(r[t]) {
            t += 1;
            continue;
        }
        let end = (t..days).find(|&u| skipped(r[u])).unwrap_or(days);
        next.values.extend_from_slice(&v[t..end]);
        next.reasons.extend_from_slice(&r[t..end]);
        let (first, after) = ((base + t) as u32, (base + end) as u32);
        run = match run {
            Some(None) => Some(Some((first, after))),
            Some(Some((start, at))) if at == first => Some(Some((start, after))),
            _ => None,
        };
        t = end;
    }
    next.set_start(run.flatten().map(|(start, _)| start));
}

/// A history function's values of the days `x[skip..]` (`x[0]` is observation `first`)
/// into `out[at..]`, reading `x` only.
///
/// The cells before `from` (of `x`) are not computed (`INCOMPLETE_WINDOW`; nothing reads
/// them, [`reads_from`]).
fn history_kernel(
    op: &Op,
    x: &Buf,
    skip: usize,
    first: usize,
    out: &mut Buf,
    at: usize,
    from: usize,
) {
    match *op {
        Op::Lag(n) => {
            for t in skip..x.v.len() {
                let o = t - skip + at;
                if first + t >= n {
                    (out.v[o], out.r[o]) = (x.v[t - n], x.r[t - n]);
                } else {
                    out.r[o] = Some(Reason::IncompleteWindow);
                }
            }
        }
        Op::Difference(n) | Op::PctChange(n) => {
            let pct = matches!(op, Op::PctChange(_));
            // The newest cell with a reason, so that a day whose interval has none skips
            // combining the interval's reasons.
            let mut any = x.r[..skip].iter().rposition(Option::is_some);
            for t in skip..x.v.len() {
                if x.r[t].is_some() {
                    any = Some(t);
                }
                let (o, g) = (t - skip + at, first + t);
                let mut r = if g >= n && any.is_none_or(|a| a + n < t) {
                    None
                } else {
                    let interval = (0..=n).map(|k| if k <= g { x.r[t - k] } else { None });
                    let short = (g < n).then_some(Reason::IncompleteWindow);
                    combine(interval.chain(std::iter::once(short)))
                };
                if pct && g >= n && x.r[t - n].is_none() && x.v[t - n] == 0.0 {
                    r = combine2(r, Some(Reason::ZeroDenominator));
                }
                out.r[o] = r;
                if r.is_none() {
                    let previous = x.v[t - n];
                    out.v[o] = if pct {
                        x.v[t] / previous - 1.0
                    } else {
                        x.v[t] - previous
                    };
                }
            }
        }
        Op::Pairs(pair, n, when) => {
            let k = op.stride();
            let w = Windowed {
                x,
                skip,
                first,
                n: n * k,
                at,
                from,
            };
            w.every(out, k, |w| pairs(pair, when, w));
        }
        Op::Rolling(_, n) | Op::Rci(n) => {
            let w = Windowed {
                x,
                skip,
                first,
                n,
                at,
                from,
            };
            match *op {
                Op::Rolling(Roll::Mean, _) => w.sums(out, true),
                Op::Rolling(Roll::Sum, _) => w.sums(out, false),
                // One kernel per function: no `match` per window.
                Op::Rolling(Roll::Min, _) => w.extremes(out, false),
                Op::Rolling(Roll::Max, _) => w.extremes(out, true),
                Op::Rolling(Roll::Median, _) => w.run(out, |w| rolling(Roll::Median, w)),
                Op::Rolling(Roll::Wma, _) => w.run(out, |w| rolling(Roll::Wma, w)),
                Op::Rolling(Roll::Std, _) => w.run(out, |w| rolling(Roll::Std, w)),
                Op::Rolling(Roll::StdPopulation, _) => {
                    w.run(out, |w| rolling(Roll::StdPopulation, w))
                }
                Op::Rolling(Roll::MeanAbsDev, _) => w.run(out, |w| rolling(Roll::MeanAbsDev, w)),
                Op::Rolling(Roll::Zscore, _) => w.run(out, |w| rolling(Roll::Zscore, w)),
                Op::Rolling(Roll::Rank, _) => rank_kernel(&w, out),
                Op::Rolling(Roll::Alma { offset, sigma }, n) => {
                    let weights = alma_weights(n, f64::from_bits(offset), f64::from_bits(sigma));
                    let total = weights.iter().sum::<f64>();
                    w.run(out, |w| (alma_value(w, &weights, total), None))
                }
                _ => w.run(out, |w| (rci(w), None)),
            }
        }
        _ => unreachable!("not a history function"),
    }
}

/// A finished cell ([`Buf::finish`]) of a value computed from known cells.
#[inline(always)]
fn finished(value: f64) -> (f64, Option<Reason>) {
    if value.is_finite() {
        (value, None)
    } else {
        (f64::NAN, Some(Reason::NonFiniteResult))
    }
}

/// `out[t] = f(x[t])` where `x[t]` is known and `special(x[t])` gives no reason; `out` is
/// finished.
///
/// `checked` says whether `special` can give a reason (else it is never called on a known
/// input).
/// `sign(x)`: 1 for a positive value, -1 for a negative one and 0 for zero (`f64::signum`
/// would give 1 for 0).
pub(crate) fn sign(v: f64) -> f64 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn unary(
    x: &Buf,
    out: &mut Buf,
    f: impl Fn(f64) -> f64,
    checked: bool,
    special: impl Fn(f64) -> Option<Reason>,
) {
    // Cell by cell up to the last unknown input, then the known cells in one pass without
    // the reasons' branches (each cell as cell by cell).
    let k = known_from(x);
    if k > 0 {
        let (head_x, head_out) = (Buf::view(x, ..k), &mut out.sub(..k));
        unary_cells(&head_x, head_out, &f, &special);
        finish_cells(head_out);
    }
    if !checked {
        // No input has a reason of its own: the values, then the non-finite ones.
        for (o, &v) in out.v[k..].iter_mut().zip(&x.v[k..]) {
            *o = f(v);
        }
        out.r[k..].fill(None);
        finish_values(&mut out.v[k..], &mut out.r[k..]);
        return;
    }
    for ((o, r), &v) in out.v[k..]
        .iter_mut()
        .zip(out.r[k..].iter_mut())
        .zip(&x.v[k..])
    {
        (*o, *r) = match special(v) {
            None => finished(f(v)),
            reason => (f64::NAN, reason),
        };
    }
}

/// [`unary`] cell by cell, not finished.
fn unary_cells(
    x: &Cells<'_>,
    out: &mut CellsMut<'_>,
    f: impl Fn(f64) -> f64,
    special: impl Fn(f64) -> Option<Reason>,
) {
    for ((o, r), (&v, &known)) in out
        .v
        .iter_mut()
        .zip(out.r.iter_mut())
        .zip(x.v.iter().zip(x.r))
    {
        let mut reason = known;
        if reason.is_none() {
            reason = special(v);
        }
        *r = reason;
        if reason.is_none() {
            *o = f(v);
        }
    }
}

/// [`Buf::finish`] in place.
fn finish_cells(out: &mut CellsMut<'_>) {
    // Blocks whose cells are all known and finite are left as they are; the test is one
    // branch-free pass over the block.
    const BLOCK: usize = 64;
    for (v, r) in out.v.chunks_mut(BLOCK).zip(out.r.chunks_mut(BLOCK)) {
        let known = r.iter().fold(true, |a, r| a & r.is_none());
        if known && v.iter().fold(true, |a, v| a & v.is_finite()) {
            continue;
        }
        for (v, r) in v.iter_mut().zip(r.iter_mut()) {
            if r.is_none() && !v.is_finite() {
                *r = Some(Reason::NonFiniteResult);
            }
            if r.is_some() {
                *v = f64::NAN;
            }
        }
    }
}

/// `out[t] = f(x[t], y[t])` where both are known (and, for a division, `y[t]` is not 0);
/// `out` is finished.
fn binary(x: &Buf, y: &Buf, out: &mut Buf, div: bool, f: impl Fn(f64, f64) -> f64) {
    // Cell by cell up to the last unknown input (every cell with a zero divisor), then the
    // known cells in one pass without the reasons' branches (each cell as cell by cell).
    let mut k = known_from(x).max(known_from(y));
    if div && y.v[k..].contains(&0.0) {
        k = x.v.len();
    }
    if k > 0 {
        let head_out = &mut out.sub(..k);
        binary_cells(&Buf::view(x, ..k), &Buf::view(y, ..k), head_out, div, &f);
        finish_cells(head_out);
    }
    for ((o, &a), &b) in out.v[k..].iter_mut().zip(&x.v[k..]).zip(&y.v[k..]) {
        *o = f(a, b);
    }
    out.r[k..].fill(None);
    finish_values(&mut out.v[k..], &mut out.r[k..]);
}

/// `x | y` (`or`) or `x & y` in three-valued logic (Kleene's, as SQL's): a known operand
/// that decides the result (true for `|`, false for `&`) decides it whatever the other
/// one; otherwise an unknown operand makes it unknown. `out` is finished. (User decision
/// 2026-10-25: until then any unknown operand made it unknown.)
fn logical(x: &Buf, y: &Buf, out: &mut Buf, or: bool) {
    let k = known_from(x).max(known_from(y));
    // Without branches on the cells (their unknowns are scattered: each instrument's
    // warm-up): a cell is known when an operand decides it or both are known (then neither
    // decides, and the result is the other value).
    let (head_v, head_r) = (&mut out.v[..k], &mut out.r[..k]);
    let cells = x.v[..k]
        .iter()
        .zip(&x.r[..k])
        .zip(y.v[..k].iter().zip(&y.r[..k]));
    for ((v, r), ((&a, &rx), (&b, &ry))) in head_v.iter_mut().zip(head_r).zip(cells) {
        let decided = (rx.is_none() & ((a != 0.0) == or)) | (ry.is_none() & ((b != 0.0) == or));
        let known = decided | (rx.is_none() & ry.is_none());
        let reason = combine2(rx, ry);
        *v = if known {
            f64::from(decided == or)
        } else {
            f64::NAN
        };
        *r = if known { None } else { reason };
    }
    for ((o, &a), &b) in out.v[k..].iter_mut().zip(&x.v[k..]).zip(&y.v[k..]) {
        *o = if or {
            f64::from(a != 0.0 || b != 0.0)
        } else {
            f64::from(a != 0.0 && b != 0.0)
        };
    }
    out.r[k..].fill(None);
}

/// [`finish_cells`] of known cells: a non-finite value becomes `NON_FINITE_RESULT` (as
/// [`finished`]).
fn finish_values(v: &mut [f64], r: &mut [Option<Reason>]) {
    const BLOCK: usize = 64;
    for (v, r) in v.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)) {
        if v.iter().fold(true, |a, v| a & v.is_finite()) {
            continue;
        }
        for (v, r) in v.iter_mut().zip(r.iter_mut()) {
            (*v, *r) = finished(*v);
        }
    }
}

/// [`binary`] cell by cell, not finished.
fn binary_cells(
    x: &Cells<'_>,
    y: &Cells<'_>,
    out: &mut CellsMut<'_>,
    div: bool,
    f: impl Fn(f64, f64) -> f64,
) {
    for t in 0..x.v.len() {
        let mut r = combine2(x.r[t], y.r[t]);
        if div && y.r[t].is_none() && y.v[t] == 0.0 {
            r = combine2(r, Some(Reason::ZeroDenominator));
        }
        out.r[t] = r;
        if r.is_none() {
            out.v[t] = f(x.v[t], y.v[t]);
        }
    }
}

/// Some consecutive cells of a [`Buf`].
struct Cells<'b> {
    v: &'b [f64],
    r: &'b [Option<Reason>],
}

/// Some consecutive cells of a [`Buf`], to write.
struct CellsMut<'b> {
    v: &'b mut [f64],
    r: &'b mut [Option<Reason>],
}

impl Buf {
    fn view(buf: &Buf, range: std::ops::RangeTo<usize>) -> Cells<'_> {
        Cells {
            v: &buf.v[range],
            r: &buf.r[range],
        }
    }

    fn sub(&mut self, range: std::ops::RangeTo<usize>) -> CellsMut<'_> {
        CellsMut {
            v: &mut self.v[range],
            r: &mut self.r[range],
        }
    }
}

/// A function of the last `n` cells of `x` from cell `skip` on (into `out[at..]`); `x[0]` is
/// grid day `first`.
struct Windowed<'x> {
    x: &'x Buf,
    skip: usize,
    first: usize,
    n: usize,
    /// The index in `out` of cell `skip`.
    at: usize,
    /// The first cell computed: the cells before it are `INCOMPLETE_WINDOW`.
    from: usize,
}

impl Windowed<'_> {
    /// The first cell (from `skip` on) from which every window is complete and known.
    fn steady(&self) -> usize {
        let known = known_from(self.x);
        self.skip
            .max(self.from)
            .max(known + self.n - 1)
            .max(self.n - 1)
            .max(self.n.saturating_sub(1 + self.first))
            .min(self.x.v.len())
    }

    /// `rolling_mean` (`mean`) or `rolling_sum`: [`Windowed::run`], with the steady windows
    /// of up to 8 cells summed as [`mean`] sums them and their length known to the compiler.
    fn sums(&self, out: &mut Buf, mean: bool) {
        let steady = self.steady();
        let f = |w: &[f64]| {
            if mean && same(w) {
                return (w[0], None);
            }
            if mean && let Some(exact) = exact_mean(w) {
                return (exact, None);
            }
            let sum = w.iter().sum::<f64>();
            (if mean { sum / w.len() as f64 } else { sum }, None)
        };
        if self.n == 0 || steady == self.x.v.len() {
            self.run(out, f);
            return;
        }
        self.cells(out, steady, f);
        let (x, at, skip) = (&self.x.v, self.at, self.skip);
        let cells = steady - skip + at..x.len() - skip + at;
        out.r[cells.clone()].fill(None);
        let out = &mut out.v[cells];
        let n = self.n;
        // The means some cells at a time, so that the look for the windows at one value
        // ([`same_means`]) reads cells still in the cache.
        let some = if mean && n >= 2 {
            SAME_CELLS.max(8 * n)
        } else {
            out.len()
        };
        let (running, origin) = (running_sums(), bars_origin() + self.first);
        let mut skip = steady;
        for out in out.chunks_mut(some) {
            // Every window on the grid of decimals: the means from the counts, no sum of floats.
            if mean && exact_means(&x[skip + 1 - n..], n, out, true) {
                skip += out.len();
                continue;
            }
            match n {
                9.. if running => anchored_window_sums(x, skip, n, out, mean, origin),
                9.. => block_sums(x, skip, n, out, mean),
                1 => fixed_sums::<1>(x, skip, out, mean),
                2 => fixed_sums::<2>(x, skip, out, mean),
                3 => fixed_sums::<3>(x, skip, out, mean),
                4 => fixed_sums::<4>(x, skip, out, mean),
                5 => fixed_sums::<5>(x, skip, out, mean),
                6 => fixed_sums::<6>(x, skip, out, mean),
                7 => fixed_sums::<7>(x, skip, out, mean),
                _ => fixed_sums::<8>(x, skip, out, mean),
            }
            if mean {
                exact_means(&x[skip + 1 - n..], n, out, false);
                same_means(&x[skip + 1 - n..], n, out);
            }
            skip += out.len();
        }
    }

    /// `rolling_max` (`max`) or `rolling_min`: [`Windowed::run`], with the steady windows'
    /// extremes kept in a monotonic queue (each cell enters and leaves it once) instead of
    /// scanning every window. A zero in the steady cells keeps the scan: `f64::max` of `0.0`
    /// and `-0.0` may give either, and the queue must give the scan's bits (so does a value that
    /// is not finite).
    fn extremes(&self, out: &mut Buf, max: bool) {
        let roll = if max { Roll::Max } else { Roll::Min };
        let steady = self.steady();
        let Windowed { x, skip, n, at, .. } = *self;
        let len = x.v.len();
        if steady == len
            || n < 16
            || x.v[steady + 1 - n..]
                .iter()
                .any(|&v| v == 0.0 || !v.is_finite())
        {
            self.run(out, |w| rolling(roll, w));
            return;
        }
        self.cells(out, steady, |w| rolling(roll, w));
        let cells = steady - skip + at..len - skip + at;
        out.r[cells.clone()].fill(None);
        let out = &mut out.v[cells];
        let v = &x.v[..];
        // Indices of the window's cells, oldest first, whose values strictly decrease (`max`).
        let mut queue: std::collections::VecDeque<usize> =
            std::collections::VecDeque::with_capacity(n);
        let beats = |a: f64, b: f64| if max { a >= b } else { a <= b };
        for t in steady + 1 - n..len {
            while queue.back().is_some_and(|&b| beats(v[t], v[b])) {
                queue.pop_back();
            }
            queue.push_back(t);
            if t < steady {
                continue;
            }
            while queue.front().is_some_and(|&f| f + n <= t) {
                queue.pop_front();
            }
            out[t - steady] = v[*queue.front().expect("the newest cell is queued")];
        }
    }

    /// `out[t - skip + at] = f(x[t + 1 - n..=t])` where the window is complete and has no reason
    /// ([`window_reason`]); `f` gives the value and a reason of its own.
    fn run(&self, out: &mut Buf, f: impl Fn(&[f64]) -> (f64, Option<Reason>)) {
        let steady = self.steady();
        self.cells(out, steady, &f);
        // From `steady` on every window is complete and known: the values only.
        let Windowed { x, skip, n, at, .. } = *self;
        for t in steady..x.v.len() {
            let o = t - skip + at;
            (out.v[o], out.r[o]) = f(&x.v[t + 1 - n..=t]);
        }
    }

    /// [`Windowed::run`] of the cells that end a day of `k` cells (the others are left
    /// unknown: nothing reads them).
    fn every(&self, out: &mut Buf, k: usize, f: impl Fn(&[f64]) -> (f64, Option<Reason>)) {
        let Windowed {
            x,
            skip,
            first,
            n,
            at,
            from,
        } = *self;
        let (mut fatal, mut any): (Option<usize>, Option<usize>) = (None, None);
        for t in 0..x.v.len() {
            if let Some(reason) = x.r[t] {
                any = Some(t);
                if reason.is_fatal() {
                    fatal = Some(t);
                }
            }
            if t < skip {
                continue;
            }
            let o = t - skip + at;
            if t < from || (first + t) % k != k - 1 {
                out.r[o] = Some(Reason::IncompleteWindow);
                continue;
            }
            let lo = (t + 1).saturating_sub(n);
            let r = match fatal.filter(|f| *f >= lo) {
                Some(f) => x.r[f],
                None => (first + t + 1 < n || any.is_some_and(|a| a >= lo))
                    .then_some(Reason::IncompleteWindow),
            };
            (out.v[o], out.r[o]) = match r {
                Some(_) => (f64::NAN, r),
                None => f(&x.v[t + 1 - n..=t]),
            };
        }
    }

    /// [`Windowed::run`] of the cells from `skip` up to `end`, each with its window's reason.
    fn cells(&self, out: &mut Buf, end: usize, f: impl Fn(&[f64]) -> (f64, Option<Reason>)) {
        let Windowed {
            x,
            skip,
            first,
            n,
            at,
            from,
        } = *self;
        if end <= skip {
            return;
        }
        // The newest day with a fatal reason and with any reason, so that each day's window
        // reason is found without scanning the window.
        let (mut fatal, mut any): (Option<usize>, Option<usize>) = (None, None);
        for t in 0..end {
            if let Some(reason) = x.r[t] {
                any = Some(t);
                if reason.is_fatal() {
                    fatal = Some(t);
                }
            }
            if t < skip {
                continue;
            }
            let o = t - skip + at;
            if t < from {
                out.r[o] = Some(Reason::IncompleteWindow);
                continue;
            }
            let lo = (t + 1).saturating_sub(n);
            let r = match fatal.filter(|f| *f >= lo) {
                Some(f) => x.r[f],
                None => (first + t + 1 < n || any.is_some_and(|a| a >= lo))
                    .then_some(Reason::IncompleteWindow),
            };
            debug_assert_eq!(r, window_reason(&x.r, t, n));
            out.r[o] = r;
            if r.is_some() {
                continue;
            }
            let (value, special) = f(&x.v[t + 1 - n..=t]);
            out.r[o] = special;
            out.v[o] = value;
        }
    }
}

/// [`Windowed::sums`] of windows of `N` cells: `out[t - skip]` for `t` in `skip..`.
fn fixed_sums<const N: usize>(x: &[f64], skip: usize, out: &mut [f64], mean: bool) {
    // The window of `out[i]` is `x[i..i + N]` of this slice.
    let x = &x[skip + 1 - N..];
    let x = &x[..out.len() + N - 1];
    if mean {
        for (i, o) in out.iter_mut().enumerate() {
            let w: [f64; N] = std::array::from_fn(|j| x[i + j]);
            *o = w.iter().sum::<f64>() / N as f64;
        }
    } else {
        for (i, o) in out.iter_mut().enumerate() {
            let w: [f64; N] = std::array::from_fn(|j| x[i + j]);
            *o = w.iter().sum::<f64>();
        }
    }
}

/// The windows of `n` cells of `x` ending at `skip`, `skip + 1`, … summed fast and as the
/// place of each in its series alone tells ([`with_running_sums`]). `x[0]` is cell `origin`
/// of the series, which is cut into blocks of `n` cells from its first. A window that is a
/// block is the block summed oldest first; any other is the end of one block (summed newest
/// first) plus the beginning of the next (summed oldest first). Three additions a window
/// whatever `n`, no total carried from window to window (so no drift), and no cell outside
/// the window read: the same bits from wherever the windows are worked out.
fn anchored_window_sums(
    x: &[f64],
    skip: usize,
    n: usize,
    out: &mut [f64],
    mean: bool,
    origin: usize,
) {
    let size = n as f64;
    // The sums of the ends of a block: `ends[k]` of the cells from `lo + k` to the block's last.
    let mut ends: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < out.len() {
        let t = skip + i;
        // The block the window's last cell is in begins at cell `block` of `x`.
        let block = (origin + t) / n * n - origin;
        let last = (block + n - 1).min(skip + out.len() - 1);
        // The windows ending in this block begin at `lo` or after: in the block before.
        let lo = t + 1 - n;
        ends.clear();
        if lo < block {
            ends.resize(block - lo, 0.0);
            let mut sum = x[block - 1];
            ends[block - 1 - lo] = sum;
            for k in (lo..block - 1).rev() {
                sum += x[k];
                ends[k - lo] = sum;
            }
        }
        let mut begun = x[block];
        for cell in &x[block + 1..=t] {
            begun += cell;
        }
        for end in t..=last {
            if end > t {
                begun += x[end];
            }
            let first = end + 1 - n;
            let sum = if first < block {
                ends[first - lo] + begun
            } else {
                begun
            };
            out[end - skip] = if mean { sum / size } else { sum };
        }
        i = last + 1 - skip;
    }
}

/// How many windows [`block_sums`] sums side by side.
const BLOCK: usize = 32;

/// [`Windowed::sums`] of windows of `n` cells (any `n`): `out[t - skip]` for `t` in `skip..`.
/// Each window is still summed oldest cell first from the empty sum, as [`mean`] sums it, so
/// every value has the same bits; [`BLOCK`] windows are summed side by side (the additions
/// of one window wait for each other, those of different windows do not).
fn block_sums(x: &[f64], skip: usize, n: usize, out: &mut [f64], mean: bool) {
    // The window of `out[i]` is `x[i..i + n]` of this slice.
    let x = &x[skip + 1 - n..];
    let x = &x[..out.len() + n - 1];
    let empty: f64 = [0.0f64; 0].iter().sum();
    let size = n as f64;
    for (block, o) in out.chunks_mut(BLOCK).enumerate() {
        let first = block * BLOCK;
        let mut sums = [empty; BLOCK];
        if o.len() == BLOCK {
            for j in 0..n {
                let cells: &[f64; BLOCK] = x[first + j..first + j + BLOCK]
                    .try_into()
                    .expect("a block of cells");
                for (sum, cell) in sums.iter_mut().zip(cells) {
                    *sum += cell;
                }
            }
        } else {
            for j in 0..n {
                for (sum, cell) in sums.iter_mut().zip(&x[first + j..first + j + o.len()]) {
                    *sum += cell;
                }
            }
        }
        for (o, sum) in o.iter_mut().zip(sums) {
            *o = if mean { sum / size } else { sum };
        }
    }
}

/// An integer key of `v` in `f64::total_cmp`'s order.
#[inline(always)]
fn total_key(v: f64) -> u64 {
    let bits = v.to_bits();
    if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    }
}

/// The newest fatal reason in the window ending at `t`, else `INCOMPLETE_WINDOW` when the
/// window is not complete.
fn window_reason(r: &[Option<Reason>], t: usize, n: usize) -> Option<Reason> {
    let lo = (t + 1).saturating_sub(n);
    let window = &r[lo..=t];
    if let Some(fatal) = window.iter().rev().flatten().find(|r| r.is_fatal()) {
        return Some(*fatal);
    }
    (t + 1 < n || window.iter().any(Option::is_some)).then_some(Reason::IncompleteWindow)
}

fn mean(w: &[f64]) -> f64 {
    w.iter().sum::<f64>() / w.len() as f64
}

/// Whether every value of the window is the same one. Its spread is then 0 by definition,
/// which the arithmetic does not give: the mean of n equal values need not be that value
/// (twenty 0.002 sum to a little off 0.04), and the deviations from it are then about 1e-19
/// each instead of 0.
fn flat(w: &[f64]) -> bool {
    w.iter().all(|v| *v == w[0])
}

/// Whether every value of the window has the bits of the first. An average of them
/// (`rolling_mean`, `wma`, the seed of a recursive mean) is then that value by definition,
/// which the arithmetic does not give (ten 150.123 sum to a little off 1501.23): the
/// difference `x - rolling_mean(x, 10)` would be about 1e-14 instead of 0, and a division by
/// it a value instead of `ZERO_DENOMINATOR`.
fn same(w: &[f64]) -> bool {
    let first = w[0].to_bits();
    // Its ends first: they differ in nearly every window that is not.
    w[w.len() - 1].to_bits() == first && w.iter().fold(true, |a, v| a & (v.to_bits() == first))
}

/// Counts up to here are exact in `f64` (2^53), and so is a sum of them.
const EXACT_LIMIT: u64 = 1 << 53;
/// The longest window an exact mean is worked out for (so that a sum of counts fits `i64`).
const EXACT_WINDOW: usize = 2048;

/// The mean of a window whose every value is a decimal of [`DECIMAL_SCALE`]'s grid, worked
/// out from the counts with integers: the `f64` nearest to the mean of the decimals, whatever
/// the order and the number of the cells (two windows of the same mean give the same bits).
/// `None` when a value is not on the grid, when the window is longer than [`EXACT_WINDOW`],
/// when the sum is 0, or when it is too large to be exact in `f64`.
fn exact_mean(w: &[f64]) -> Option<f64> {
    if w.len() > EXACT_WINDOW {
        return None;
    }
    let mut sum = 0i64;
    for &v in w {
        sum += decimal_count(v)?;
    }
    if sum == 0 || sum.unsigned_abs() >= EXACT_LIMIT {
        return None;
    }
    Some(sum as f64 / (w.len() as f64 * DECIMAL_SCALE))
}

thread_local! {
    /// The counts of the cells [`exact_means`] reads (kept between calls).
    static EXACT_KEYS: std::cell::RefCell<Vec<i64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The means `out[i]` of the windows `x[i..i + n]` that are [`exact_mean`]s, set to them: the
/// counts of the cells worked out once, a window's sum taken from the one before. Whether every
/// window of `out` was set. With `all_or_nothing`, a cell off the grid ends it at once with
/// nothing written (the caller works the means out as it does for any values).
fn exact_means(x: &[f64], n: usize, out: &mut [f64], all_or_nothing: bool) -> bool {
    if !(2..=EXACT_WINDOW).contains(&n) || out.is_empty() {
        return false;
    }
    let x = &x[..out.len() + n - 1];
    EXACT_KEYS.with(|keys| {
        let mut keys = keys.borrow_mut();
        keys.clear();
        for block in x.chunks(256) {
            let from = keys.len();
            keys.extend(block.iter().map(|&v| qrp_data::decimal::key(v)));
            if all_or_nothing && keys[from..].contains(&DECIMAL_OFF) {
                return false;
            }
        }
        let denominator = n as f64 * DECIMAL_SCALE;
        let (mut sum, mut off, mut all) = (0i64, 0usize, true);
        for &key in &keys[..n - 1] {
            if key == DECIMAL_OFF {
                off += 1;
            } else {
                sum += key;
            }
        }
        for (i, o) in out.iter_mut().enumerate() {
            let (newest, oldest) = (keys[i + n - 1], keys[i]);
            if newest == DECIMAL_OFF {
                off += 1;
            } else {
                sum += newest;
            }
            if off == 0 && sum != 0 && sum.unsigned_abs() < EXACT_LIMIT {
                *o = sum as f64 / denominator;
            } else {
                all = false;
            }
            if oldest == DECIMAL_OFF {
                off -= 1;
            } else {
                sum -= oldest;
            }
        }
        all
    })
}

/// How many means are worked out before [`same_means`] reads their cells again (a multiple
/// of [`BLOCK`]).
const SAME_CELLS: usize = 2048;

/// The means `out[i]` of the windows `x[i..i + n]` that are [`same`], set to that value. One
/// pass whatever `n`: the count of the cells with the same bits ending at each cell.
fn same_means(x: &[f64], n: usize, out: &mut [f64]) {
    if n < 2 || out.is_empty() {
        return;
    }
    let x = &x[..out.len() + n - 1];
    let mut run = 1 + x[..n - 1]
        .iter()
        .rev()
        .take_while(|v| v.to_bits() == x[n - 1].to_bits())
        .count();
    if run >= n {
        out[0] = x[n - 1];
    }
    for (o, pair) in out[1..].iter_mut().zip(x[n - 1..].windows(2)) {
        run = if pair[0].to_bits() == pair[1].to_bits() {
            run + 1
        } else {
            1
        };
        if run >= n {
            *o = pair[1];
        }
    }
}

/// The weights of `alma` over a window of `n` (oldest first): `exp(-(i - m)² / (2 s²))` with
/// `m = offset · (n - 1)` and `s = n / sigma`, as `ta.alma`.
fn alma_weights(n: usize, offset: f64, sigma: f64) -> Vec<f64> {
    let m = offset * (n as f64 - 1.0);
    let s = n as f64 / sigma;
    (0..n)
        .map(|i| (-((i as f64 - m).powi(2)) / (2.0 * s * s)).exp())
        .collect()
}

/// The weighted mean of a window by `weights` (their sum `total`). A window whose values
/// are all the same gives exactly that value.
fn alma_value(w: &[f64], weights: &[f64], total: f64) -> f64 {
    if same(w) {
        return w[0];
    }
    w.iter().zip(weights).map(|(v, k)| v * k).sum::<f64>() / total
}

/// The median of a window's values: the middle one, or, of an even number, the mean of the
/// two middle ones (written `lower + (upper - lower) / 2`, so two values that are the same
/// give exactly that value and a sum of large values does not overflow). A window whose
/// values are all the same gives exactly that value (docs/spec/dsl.md).
fn window_median(w: &[f64]) -> f64 {
    if same(w) {
        return w[0];
    }
    let n = w.len();
    let mut stack = [0.0_f64; 64];
    let mut heap;
    let values: &mut [f64] = if n <= stack.len() {
        stack[..n].copy_from_slice(w);
        &mut stack[..n]
    } else {
        heap = w.to_vec();
        &mut heap
    };
    let (lower, middle, _) = values.select_nth_unstable_by(n / 2, f64::total_cmp);
    if n % 2 == 1 {
        *middle
    } else {
        let below = lower.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        below + (*middle - below) / 2.0
    }
}

/// Sample standard deviation (ddof = 1). Exactly 0 over a [`flat`] window.
fn std(w: &[f64]) -> f64 {
    if flat(w) {
        return 0.0;
    }
    let m = mean(w);
    (w.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (w.len() - 1) as f64).sqrt()
}

#[inline(always)]
fn rolling(roll: Roll, w: &[f64]) -> (f64, Option<Reason>) {
    match roll {
        Roll::Mean if same(w) => (w[0], None),
        Roll::Mean => (exact_mean(w).unwrap_or_else(|| mean(w)), None),
        Roll::Wma if same(w) => (w[0], None),
        Roll::Wma => {
            // Σ (i + 1) · w[i] / (n (n + 1) / 2), the newest (the last) weighing n.
            let n = w.len() as f64;
            let weighted: f64 = w.iter().enumerate().map(|(i, v)| (i + 1) as f64 * v).sum();
            (weighted / (n * (n + 1.0) / 2.0), None)
        }
        Roll::Sum => (w.iter().sum(), None),
        Roll::Min => (w.iter().copied().fold(f64::INFINITY, f64::min), None),
        Roll::Max => (w.iter().copied().fold(f64::NEG_INFINITY, f64::max), None),
        Roll::Median => (window_median(w), None),
        Roll::Std => (std(w), None),
        Roll::StdPopulation if flat(w) => (0.0, None),
        Roll::StdPopulation => {
            let m = mean(w);
            (
                (w.iter().map(|v| (v - m).powi(2)).sum::<f64>() / w.len() as f64).sqrt(),
                None,
            )
        }
        Roll::MeanAbsDev if flat(w) => (0.0, None),
        Roll::MeanAbsDev => {
            let m = mean(w);
            (
                w.iter().map(|v| (v - m).abs()).sum::<f64>() / w.len() as f64,
                None,
            )
        }
        Roll::Zscore => {
            let s = std(w);
            if s == 0.0 {
                (f64::NAN, Some(Reason::ZeroStandardDeviation))
            } else {
                ((w[w.len() - 1] - mean(w)) / s, None)
            }
        }
        Roll::Rank => unreachable!("rolling_rank has its own kernel"),
        Roll::Alma { .. } => unreachable!("alma has its own kernel"),
    }
}

/// `rolling_corr` / `rolling_beta` of a window of days of `x, y` (or, `when`, of
/// `condition, x, y`, counting the days the condition is true): the sample moments about
/// the window's own means,
/// `sxy = Σ (x - mean x)(y - mean y)`, `sxx = Σ (x - mean x)²`, `syy` likewise, each less
/// what the rounding of the mean left in it (`Σ(x - mean x) · Σ(y - mean y) / n`), then
/// `beta = sxy / syy` and `corr = clip(sxy / (√sxx · √syy), -1, 1)`. A series whose values
/// are all the same has no spread and no covariance, exactly; fewer than 2 days counted
/// have none either. No spread to divide by is `ZERO_DENOMINATOR`.
///
/// The moments are not taken as `mean(x·y) - mean(x)·mean(y)`: of a series that moves
/// little about a high level that difference keeps few digits (a variance of 0.02 about
/// 250 lost 7 of 16) and can come out 0 or negative where the spread is not.
fn pairs(pair: Pair, when: bool, w: &[f64]) -> (f64, Option<Reason>) {
    let k = if when { 3 } else { 2 };
    let days = || {
        w.chunks_exact(k)
            .filter(|day| !when || day[0] != 0.0)
            .map(|day| (day[k - 2], day[k - 1]))
    };
    let Some((x0, y0)) = days().next() else {
        return (f64::NAN, Some(Reason::ZeroDenominator));
    };
    let (mut n, mut sum_x, mut sum_y) = (0usize, 0.0, 0.0);
    let (mut moves_x, mut moves_y) = (false, false);
    for (x, y) in days() {
        n += 1;
        sum_x += x;
        sum_y += y;
        moves_x |= x != x0;
        moves_y |= y != y0;
    }
    let size = n as f64;
    let (mean_x, mean_y) = (sum_x / size, sum_y / size);
    let (mut sxx, mut syy, mut sxy, mut left_x, mut left_y) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (x, y) in days() {
        let (dx, dy) = (x - mean_x, y - mean_y);
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
        left_x += dx;
        left_y += dy;
    }
    let sxx = if moves_x {
        (sxx - left_x * left_x / size).max(0.0)
    } else {
        0.0
    };
    let syy = if moves_y {
        (syy - left_y * left_y / size).max(0.0)
    } else {
        0.0
    };
    let sxy = if moves_x && moves_y {
        sxy - left_x * left_y / size
    } else {
        0.0
    };
    let (value, scale) = match pair {
        Pair::Beta => (sxy / syy, syy),
        Pair::Corr => {
            let scale = sxx.sqrt() * syy.sqrt();
            ((sxy / scale).clamp(-1.0, 1.0), scale)
        }
    };
    if scale == 0.0 {
        (f64::NAN, Some(Reason::ZeroDenominator))
    } else {
        (value, None)
    }
}

/// The operands of a history function of several ([`Op::stride`]) as one series: each
/// day's cells side by side, in the operands' order. The operands are known on the same
/// days ([`Op::Joint`]).
fn zipped(operands: &[&Buf]) -> Buf {
    let (k, days) = (operands.len(), operands[0].v.len());
    let mut out = Buf::unset(days * k);
    for (i, operand) in operands.iter().enumerate() {
        debug_assert_eq!(
            operand.r.iter().map(Option::is_some).collect::<Vec<_>>(),
            operands[0]
                .r
                .iter()
                .map(Option::is_some)
                .collect::<Vec<_>>(),
            "operands known on the same days"
        );
        for t in 0..days {
            (out.v[t * k + i], out.r[t * k + i]) = (operand.v[t], operand.r[t]);
        }
    }
    out
}

/// `rolling_rank` over `w`, kept out of [`history_kernel`].
#[inline(never)]
fn rank_kernel(w: &Windowed<'_>, out: &mut Buf) {
    w.run(out, |w| (window_rank(w), None));
}

/// The newest value's percentile rank among the window's `n` values,
/// `(average rank - 1) / (n - 1)` (ties share their average rank), as `rank` across
/// instruments.
fn window_rank(w: &[f64]) -> f64 {
    let newest = w[w.len() - 1];
    let (mut below, mut equal) = (0usize, 0usize);
    for &v in w {
        below += usize::from(v < newest);
        equal += usize::from(v == newest);
    }
    // 1-based average rank of the `equal` tied values: below + (equal + 1) / 2.
    let rank = below as f64 + (equal as f64 + 1.0) / 2.0;
    (rank - 1.0) / (w.len() - 1) as f64
}

/// `6/(n(n²-1)) · Σ_{g=1}^{n-1} g · Σ sign(x(t) - x(t-g))` over the window's pairs.
fn rci(w: &[f64]) -> f64 {
    let n = w.len();
    let mut total = 0.0;
    for newer in 1..n {
        for older in 0..newer {
            let sign = match w[newer].partial_cmp(&w[older]) {
                Some(std::cmp::Ordering::Greater) => 1.0,
                Some(std::cmp::Ordering::Less) => -1.0,
                _ => 0.0,
            };
            total += (newer - older) as f64 * sign;
        }
    }
    let n = n as f64;
    6.0 / (n * (n * n - 1.0)) * total
}

/// The group of a program's `carry` rows being planned ([`bars::CarryGroup`]): what in the
/// rows depends on a carried value becomes the group's own steps, the rest columns of the
/// plan the group reads.
struct CarryBuild<'a> {
    /// Whether each node of the source depends on a carried value.
    depends: Vec<bool>,
    plan: &'a mut Plan,
    program: &'a Program,
    decls: &'a [usize],
    interned: &'a mut HashMap<String, usize>,
    memo: &'a mut HashMap<NodeId, usize>,
    inputs: Vec<usize>,
    code: Vec<(Op, Vec<bars::CarryCell>)>,
    cells: HashMap<NodeId, bars::CarryCell>,
}

impl CarryBuild<'_> {
    /// Where the value of the node is at a bar.
    fn cell(&mut self, id: NodeId) -> bars::CarryCell {
        use bars::CarryCell;
        if let Some(cell) = self.cells.get(&id) {
            return *cell;
        }
        let program = self.program;
        let cell = if let Some(value) = program.static_value(id) {
            CarryCell::Const(value)
        } else if !self.depends[id] {
            let node = self
                .plan
                .add(program, self.decls, id, self.interned, self.memo);
            let node = self.plan.conform(
                program,
                self.decls,
                node,
                id,
                LaneKind::Instrument,
                self.interned,
            );
            let at = self
                .inputs
                .iter()
                .position(|n| *n == node)
                .unwrap_or_else(|| {
                    self.inputs.push(node);
                    self.inputs.len() - 1
                });
            CarryCell::Input(at)
        } else {
            let bound = |i: usize, args: &[Option<NodeId>]| {
                program
                    .static_value(args[i].expect("a bound"))
                    .expect("a checked bound")
            };
            let (op, operands): (Op, Vec<NodeId>) = match &program.source.ast.nodes[id].kind {
                NodeKind::Prev { row, back } => {
                    let cell = CarryCell::Prev(*row, *back);
                    self.cells.insert(id, cell);
                    return cell;
                }
                NodeKind::Carried(row) => {
                    let cell = CarryCell::Row(*row);
                    self.cells.insert(id, cell);
                    return cell;
                }
                NodeKind::Unary(UnaryOp::Neg, x) => (Op::Neg, vec![*x]),
                NodeKind::Unary(_, x) => (Op::Not, vec![*x]),
                NodeKind::Binary(op, a, b) => (Op::Bin(*op), vec![*a, *b]),
                NodeKind::Call(function, args) if function.binary_op().is_some() => (
                    Op::Bin(function.binary_op().unwrap()),
                    vec![args[0].expect("a"), args[1].expect("b")],
                ),
                NodeKind::Call(Function::If, args) => (
                    Op::If,
                    args.iter().map(|a| a.expect("an operand")).collect(),
                ),
                NodeKind::Call(function, args) => {
                    use Function as F;
                    let op = match function {
                        F::Abs => Op::Abs,
                        F::Sign => Op::Sign,
                        F::Log => Op::Log,
                        F::Sqrt => Op::Sqrt,
                        F::IsFinite => Op::IsFinite,
                        F::IsKnown => Op::IsKnown,
                        F::Clip => Op::Clip(bound(1, args), bound(2, args)),
                        F::Between => Op::Between(bound(1, args), bound(2, args)),
                        F::DigitalScore => Op::Digital(bound(1, args), bound(2, args)),
                        F::LinearScore => Op::Linear(bound(1, args), bound(2, args)),
                        F::NormalScore => Op::Normal(bound(1, args), bound(2, args)),
                        _ => unreachable!("checked: bar by bar inside a carry row"),
                    };
                    (op, vec![args[0].expect("x")])
                }
                _ => unreachable!("a node that depends on a carried value"),
            };
            let operands = operands.into_iter().map(|node| self.cell(node)).collect();
            self.code.push((op, operands));
            CarryCell::Code(self.code.len() - 1)
        };
        self.cells.insert(id, cell);
        cell
    }
}

/// The seed count and smoothing factor of a recursive mean: `wilder_mean(x, period)`
/// (`1/period`) and `ema(x, span)` (`2/(span+1)`).
fn smoothing(op: &Op) -> (usize, f64) {
    match *op {
        Op::Wilder(period, _) => (period, 1.0 / period as f64),
        Op::Ema(span, _) => (span, 2.0 / (span as f64 + 1.0)),
        _ => unreachable!("not a recursive mean"),
    }
}

/// From this cell of `x` on every input is known.
fn known_from(x: &Buf) -> usize {
    last_reason(&x.r).map_or(0, |t| t + 1)
}

/// The last cell of `r` with a reason. Blocks without one are skipped by a branch-free test
/// of the whole block.
fn last_reason(r: &[Option<Reason>]) -> Option<usize> {
    const BLOCK: usize = 64;
    let mut end = r.len();
    while end > 0 {
        let start = end.saturating_sub(BLOCK);
        let block = &r[start..end];
        if block.iter().fold(false, |a, r| a | r.is_some()) {
            return block.iter().rposition(Option::is_some).map(|t| start + t);
        }
        end = start;
    }
    None
}

/// The days of one recursive mean (`wilder_mean` / `ema` with seed count and smoothing
/// factor `smooth`, [`smoothing`]) from its window's first day up to the first day `t` from
/// which its recurrence alone gives the rest (seeded, after `start`, and every input from
/// there known); returns `t` (`x.v.len()` when there is none). The days from `t` on are left
/// to [`wilder_steady`].
///
/// A day whose input is unknown is skipped: its value is the input's reason, and the state
/// is not updated (docs/spec/dsl.md §6). Before the seed the value is `INCOMPLETE_PREFIX`.
fn wilder_head(
    x: &Buf,
    (seed, alpha): (usize, f64),
    start: usize,
    base: usize,
    known_from: usize,
    state: &mut WilderState,
    out: &mut Buf,
) -> usize {
    let seed_count = seed as u64;
    for t in 0..x.v.len() {
        if t >= known_from && base + t >= start && state.count >= seed_count {
            return t;
        }
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = x.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        let v = x.v[t];
        state.count += 1;
        state.total += v;
        if state.count == seed_count {
            // Observations that sum to what `seed` times the last one sum to (as they do when
            // they all are it) have it for their mean, not that sum divided ([`same`]). The
            // state carries the sum alone, and needs no more to tell.
            let alike = (0..seed).fold(0.0, |sum, _| sum + v);
            state.mean = if state.total.to_bits() == alike.to_bits() {
                v
            } else {
                state.total / seed as f64
            };
        } else if state.count > seed_count {
            state.mean = smoothed(state.mean, v, alpha);
        }
        if state.count < seed_count {
            out.r[t] = Some(Reason::IncompletePrefix);
        } else {
            (out.v[t], out.r[t]) = (state.mean, None);
        }
    }
    x.v.len()
}

/// One step of a recursive mean with smoothing factor `alpha`: `(1 - alpha) * mean + alpha *
/// v`, and `v` itself when the mean already has its bits (the two parts of a value need not
/// add up to it, and a mean that has reached a flat input stays on it).
#[inline(always)]
fn smoothed(mean: f64, v: f64, alpha: f64) -> f64 {
    let next = (1.0 - alpha) * mean + alpha * v;
    if mean.to_bits() == v.to_bits() {
        v
    } else {
        next
    }
}

/// The recurrence of a seeded recursive mean with smoothing factor `alpha` over known inputs
/// `x` into `out`; whether every value is finite.
fn wilder_steady(x: &[f64], alpha: f64, state: &mut WilderState, out: &mut [f64]) -> bool {
    let (mut total, mut mean) = (state.total, state.mean);
    let mut bits = 0;
    for (o, &v) in out.iter_mut().zip(x) {
        total += v;
        mean = smoothed(mean, v, alpha);
        bits |= fuse::non_finite_bit(mean);
        *o = mean;
    }
    (state.total, state.mean) = (total, mean);
    state.count += x.len() as u64;
    fuse::all_finite(bits)
}

/// How many recursive means [`wilder_many`] runs side by side.
const WILDER_SIDE: usize = 8;

/// The recursive means of `smooths[d]` ([`smoothing`]) of `x` from `start=` over one window
/// for every `d`, from `states[d]`: each mean's days alone up to where its recurrence alone
/// remains ([`wilder_head`]), then the recurrences of up to [`WILDER_SIDE`] means side by side
/// in one pass over `x`, each computed exactly as alone (they are independent, so their
/// latencies overlap).
///
/// Per `d`, its values and the day from which they are known and finite (the window's
/// length when one of those days is not finite): only the days before need
/// [`Buf::finish`].
fn wilder_many(
    x: &Buf,
    smooths: &[(usize, f64)],
    start: usize,
    base: usize,
    states: &mut [WilderState],
) -> (Vec<Buf>, Vec<usize>) {
    let days = x.v.len();
    let known_from = known_from(x);
    let mut outs: Vec<Buf> = Vec::with_capacity(smooths.len());
    let mut steady: Vec<usize> = Vec::with_capacity(smooths.len());
    for (&smooth, state) in smooths.iter().zip(states.iter_mut()) {
        let mut out = Buf::unset(days);
        steady.push(wilder_head(
            x, smooth, start, base, known_from, state, &mut out,
        ));
        outs.push(out);
    }
    let mut d = 0;
    while d < smooths.len() {
        let m = (smooths.len() - d).min(WILDER_SIDE);
        let side = d..d + m;
        // Each alone up to the latest start of the steady days, then side by side.
        let from = steady[side.clone()].iter().copied().max().unwrap_or(days);
        // Per mean of the side: whether its values from its steady days on are finite.
        let mut finite = [true; WILDER_SIDE];
        for k in side.clone() {
            let at = steady[k];
            finite[k - d] = wilder_steady(
                &x.v[at..from],
                smooths[k].1,
                &mut states[k],
                &mut outs[k].v[at..from],
            );
            outs[k].r[at..].fill(None);
        }
        if from < days {
            let mut columns: Vec<&mut [f64]> = outs[side.clone()]
                .iter_mut()
                .map(|o| &mut o.v[..])
                .collect();
            let states = &mut states[side.clone()];
            let smooths = &smooths[side.clone()];
            let finite = &mut finite[..m];
            match m {
                1 => wilder_side::<1>(&x.v, from, smooths, states, &mut columns, finite),
                2 => wilder_side::<2>(&x.v, from, smooths, states, &mut columns, finite),
                3 => wilder_side::<3>(&x.v, from, smooths, states, &mut columns, finite),
                4 => wilder_side::<4>(&x.v, from, smooths, states, &mut columns, finite),
                5 => wilder_side::<5>(&x.v, from, smooths, states, &mut columns, finite),
                6 => wilder_side::<6>(&x.v, from, smooths, states, &mut columns, finite),
                7 => wilder_side::<7>(&x.v, from, smooths, states, &mut columns, finite),
                _ => wilder_side::<8>(&x.v, from, smooths, states, &mut columns, finite),
            }
        }
        for k in side {
            if !finite[k - d] {
                steady[k] = days;
            }
        }
        d += m;
    }
    (outs, steady)
}

/// [`wilder_steady`] of `M` means side by side over `x[from..]`; `finite[k]` stays true
/// when every value of mean `k` is finite.
fn wilder_side<const M: usize>(
    x: &[f64],
    from: usize,
    smooths: &[(usize, f64)],
    states: &mut [WilderState],
    columns: &mut [&mut [f64]],
    finite: &mut [bool],
) {
    let (mut keep, mut gain) = ([0.0; M], [0.0; M]);
    let (mut total, mut mean) = ([0.0; M], [0.0; M]);
    for k in 0..M {
        let alpha = smooths[k].1;
        (keep[k], gain[k]) = (1.0 - alpha, alpha);
        (total[k], mean[k]) = (states[k].total, states[k].mean);
    }
    let columns: &mut [&mut [f64]; M] = columns.try_into().expect("M columns");
    let mut bits = [0; M];
    for (t, &v) in x.iter().enumerate().skip(from) {
        for k in 0..M {
            total[k] += v;
            let next = keep[k] * mean[k] + gain[k] * v;
            mean[k] = if mean[k].to_bits() == v.to_bits() {
                v
            } else {
                next
            };
            bits[k] |= fuse::non_finite_bit(mean[k]);
            columns[k][t] = mean[k];
        }
    }
    for k in 0..M {
        (states[k].total, states[k].mean) = (total[k], mean[k]);
        states[k].count += (x.len() - from) as u64;
    }
    for (finite, bits) in finite.iter_mut().zip(bits) {
        *finite &= fuse::all_finite(bits);
    }
}

/// `cumulative_max(x, start=)` over one window (grid days `base..`). A day whose input is
/// unknown is skipped (its value is the input's reason).
fn cumulative_max(x: &Buf, start: usize, base: usize, state: &mut CumulativeMaxState) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = x.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        state.max = if state.max.is_nan() {
            x.v[t]
        } else {
            state.max.max(x.v[t])
        };
        (out.v[t], out.r[t]) = (state.max, None);
    }
    out
}

/// `month_start(x)` over one window (grid days `sessions`): each day the cell of `x` on
/// the day before the first day of its calendar month (`INCOMPLETE_WINDOW` when the grid
/// does not reach that day).
fn month_start(x: &Buf, sessions: &[i32], state: &mut MonthStartState) -> Buf {
    let days = x.v.len();
    let mut out = Buf::unset(days);
    for (t, day) in sessions.iter().enumerate().take(days) {
        let month = Date(*day).month();
        if state.month != Some(month) {
            state.month = Some(month);
            state.current = state
                .last
                .unwrap_or((f64::NAN, Some(Reason::IncompleteWindow)));
        }
        (out.v[t], out.r[t]) = state.current;
        state.last = Some((x.v[t], x.r[t]));
    }
    out
}

/// Whether a `classification.scale_category` is in TOPIX 100 (Core30 or Large70).
fn is_topix100(scale: &str) -> bool {
    matches!(scale, "TOPIX Core30" | "TOPIX Large70")
}

/// The market division code of classification row `row` (`Mkt` "0111" is 111): `None` when the
/// column is NULL or not a number.
fn market_code(columns: &ClassificationColumns, row: usize) -> Option<f64> {
    columns
        .market_code
        .get(row)?
        .trim()
        .parse::<u32>()
        .ok()
        .map(f64::from)
}

/// The 33-sector code of classification row `row` (`S33` "3700" is 3700): `None` when the
/// column is NULL or not a number.
fn sector_code(columns: &ClassificationColumns, row: usize) -> Option<f64> {
    columns
        .sector33_code
        .get(row)?
        .trim()
        .parse::<u32>()
        .ok()
        .map(f64::from)
}

/// The first of the 33 sector indices' codes in `index_bars` (`0040`, 水産・農林業); the
/// others follow in the order of the sector codes, to `0060` (サービス業).
const SECTOR_INDEX_FIRST: u32 = 0x40;

/// The code in `index_bars` of the index of 33-sector `code` (`3700` for "3700"): `None`
/// for a code that is none of the 33.
fn sector_index(code: u32) -> Option<u32> {
    crate::population::SECTOR33_CODES
        .iter()
        .position(|sector| sector.parse() == Ok(code))
        .map(|at| SECTOR_INDEX_FIRST + at as u32)
}

/// The bars an evaluation reads of the indices, up to a day: TOPIX's by day (`index_topix`)
/// and the 33 sector indices' by day and index (`index_bars`); open, high, low, close.
struct Indices {
    topix: HashMap<i32, [Option<f64>; 4]>,
    sectors: HashMap<(i32, u32), [Option<f64>; 4]>,
}

impl Indices {
    fn read(view: &View, last: Date, topix: bool, sectors: bool) -> Indices {
        let mut indices = Indices {
            topix: HashMap::new(),
            sectors: HashMap::new(),
        };
        if topix {
            for chunk in view.index_topix(Date(i32::MIN), last) {
                let columns = TopixColumns::new(&chunk);
                for row in 0..chunk.len() {
                    indices.topix.insert(
                        columns.session_dates[row],
                        [
                            columns.open.get(row),
                            columns.high.get(row),
                            columns.low.get(row),
                            columns.close.get(row),
                        ],
                    );
                }
            }
        }
        if sectors {
            let codes = SECTOR_INDEX_FIRST..SECTOR_INDEX_FIRST + 33;
            for chunk in view.index_bars(Date(i32::MIN), last) {
                let columns = IndexBarColumns::new(&chunk);
                for row in 0..chunk.len() {
                    if codes.contains(&columns.index[row]) {
                        indices.sectors.insert(
                            (columns.dates[row], columns.index[row]),
                            std::array::from_fn(|k| columns.prices[k].get(row)),
                        );
                    }
                }
            }
        }
        indices
    }
}

/// The values of `short_ratio` ([`qrp_data::SHORT_RATIO_VALUES`]) of each sector on a day.
type SectorValues = HashMap<u32, [Option<f64>; 3]>;

/// `short_ratio` up to a day: per day told, in day order, the values of each sector.
struct SectorShorts {
    days: Vec<(i32, SectorValues)>,
}

impl SectorShorts {
    fn read(view: &View, last: Date) -> SectorShorts {
        let mut days: Vec<(i32, SectorValues)> = Vec::new();
        for chunk in view.short_ratio(Date(i32::MIN), last) {
            let columns = ShortRatioColumns::new(&chunk);
            for row in 0..chunk.len() {
                let day = columns.dates[row];
                if days.last().is_none_or(|(d, _)| *d != day) {
                    days.push((day, HashMap::new()));
                }
                let values = std::array::from_fn(|k| columns.values[k].get(row));
                days.last_mut()
                    .expect("pushed")
                    .1
                    .insert(columns.sector33[row], values);
            }
        }
        days.sort_by_key(|(day, _)| *day);
        SectorShorts { days }
    }

    /// The last day told before `session`, and its sectors.
    fn before(&self, session: i32) -> Option<(i32, &SectorValues)> {
        let k = self.days.partition_point(|(day, _)| *day < session);
        let (day, sectors) = self.days.get(k.checked_sub(1)?)?;
        Some((*day, sectors))
    }
}

/// The value of `field` (`topix100`, `loanable` as 1 or 0, `market_code` or `sector_code`)
/// of classification row `row`: `None` when the row's column is NULL.
fn class_number(field: BarField, columns: &ClassificationColumns, row: usize) -> Option<f64> {
    match field {
        BarField::MarketCode => market_code(columns, row),
        BarField::SectorCode => sector_code(columns, row),
        _ => class_condition(field, columns, row).map(f64::from),
    }
}

/// The Condition `field` (`topix100` or `loanable`) of classification row `row`: `None`
/// when the row's column is NULL.
fn class_condition(field: BarField, columns: &ClassificationColumns, row: usize) -> Option<bool> {
    match field {
        BarField::Topix100 => columns.scale_category.get(row).map(is_topix100),
        BarField::Loanable => columns.margin_code.get(row).map(|code| code == "2"),
        _ => unreachable!(),
    }
}

/// `cumulative_sum(x, start=)` over one window (grid days `base..`): the sum of the
/// observations from `start`, added in day order (so a window carries the running total).
/// A day whose input is unknown is skipped (its value is the input's reason).
fn cumulative_sum(x: &Buf, start: usize, base: usize, state: &mut CumulativeSumState) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = x.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        state.total += x.v[t];
        (out.v[t], out.r[t]) = (state.total, None);
    }
    out
}

/// `value_when(condition, x, start=)` over one window (grid days `base..`): from `start`, `x`
/// on the newest day the condition was true. A day whose condition is unknown is skipped
/// (its value is the condition's reason); `x`'s reason on the event day is the value's until
/// the next event.
fn value_when(
    condition: &Buf,
    x: &Buf,
    start: usize,
    base: usize,
    state: &mut ValueWhenState,
) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = condition.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        if condition.v[t] != 0.0 {
            state.event = Some((x.v[t], x.r[t]));
        }
        match state.event {
            None => out.r[t] = Some(Reason::NoEvent),
            Some((_, Some(reason))) => out.r[t] = Some(reason),
            Some((value, None)) => (out.v[t], out.r[t]) = (value, None),
        }
    }
    out
}

/// `value_when(condition, x, start=, nth=n)` over one window: [`value_when`] with the cell of
/// the `n`-th newest event (`NO_EVENT` until there are `n`). A day whose condition is unknown
/// is skipped (its value is the condition's reason), as there.
#[inline(never)]
fn value_when_nth(
    condition: &Buf,
    x: &Buf,
    start: usize,
    base: usize,
    nth: usize,
    state: &mut ValueWhenNthState,
) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = condition.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        if condition.v[t] != 0.0 {
            state.events.insert(0, (x.v[t], x.r[t]));
            state.events.truncate(nth);
        }
        match state.events.get(nth - 1) {
            None => out.r[t] = Some(Reason::NoEvent),
            Some((_, Some(reason))) => out.r[t] = Some(*reason),
            Some((value, None)) => (out.v[t], out.r[t]) = (*value, None),
        }
    }
    out
}

/// `min_since` / `max_since` / `mean_since(condition, x, start=)` over one window (grid days
/// `base..`): from `start`, the fold of `x` over the days from the newest one whose condition was
/// true through the day itself (the event day included), without a cap on the length. Before the
/// first event the value is `NO_EVENT`. A day whose condition is unknown has the condition's
/// reason, and the segment is unknown from there until the next event (the day might have been
/// the event), also when no event has been seen yet (the first reason is kept through later
/// days on which the condition is false: `NO_EVENT` would say that there was no event); an unknown `x` after the event makes the segment unknown the same way (its
/// minimum cannot be told); `x`'s reason on the event day is the segment's. A day without a row
/// (`MISSING_ROW`) is none of these: it is skipped, and the segment goes on.
fn since(
    fold: Fold,
    condition: &Buf,
    x: &Buf,
    start: usize,
    base: usize,
    state: &mut SinceState,
) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        // A condition that is unknown for another reason than a missing row counts even on a
        // day on which `x` has no row (the day might have been an event).
        let unknown_condition = condition.r[t].filter(|r| *r != Reason::MissingRow);
        // A day without a row has no value to fold: it is skipped, as the windows skip it.
        if unknown_condition.is_none()
            && (condition.r[t] == Some(Reason::MissingRow) || x.r[t] == Some(Reason::MissingRow))
        {
            out.r[t] = Some(Reason::MissingRow);
            continue;
        }
        if let Some(reason) = unknown_condition {
            out.r[t] = Some(reason);
            // Before the first event too: the day might have been it.
            state
                .segment
                .get_or_insert(Segment {
                    count: 0,
                    sum: 0.0,
                    min: f64::INFINITY,
                    max: f64::NEG_INFINITY,
                    unknown: None,
                })
                .unknown
                .get_or_insert(reason);
            continue;
        }
        if condition.v[t] != 0.0 {
            state.segment = Some(Segment {
                count: 0,
                sum: 0.0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
                unknown: None,
            });
        }
        if let Some(segment) = state.segment.as_mut() {
            match x.r[t] {
                Some(reason) => {
                    segment.unknown.get_or_insert(reason);
                }
                None => {
                    segment.count += 1;
                    segment.sum += x.v[t];
                    segment.min = segment.min.min(x.v[t]);
                    segment.max = segment.max.max(x.v[t]);
                }
            }
        }
        match &state.segment {
            None => out.r[t] = Some(Reason::NoEvent),
            Some(Segment {
                unknown: Some(reason),
                ..
            }) => out.r[t] = Some(*reason),
            Some(segment) => {
                let value = match fold {
                    Fold::Min => segment.min,
                    Fold::Max => segment.max,
                    // Observations that all are one value ([`same`]).
                    Fold::Mean if segment.min.to_bits() == segment.max.to_bits() => segment.min,
                    Fold::Mean => segment.sum / segment.count as f64,
                };
                // The sum of finite values can overflow.
                if value.is_finite() {
                    out.v[t] = value;
                    out.r[t] = None;
                } else {
                    out.r[t] = Some(Reason::NonFiniteResult);
                }
            }
        }
    }
    out
}

/// `bars_since(x, start=)` over one window (grid days `base..`): the observations since the
/// newest true one. A day whose input is unknown is skipped (its value is the input's
/// reason, and it is not counted).
fn bars_since(x: &Buf, start: usize, base: usize, state: &mut BarsSinceState) -> Buf {
    let mut out = Buf::missing(x.v.len(), Reason::MissingValue);
    for t in 0..x.v.len() {
        if base + t < start {
            out.r[t] = Some(Reason::IncompletePrefix);
            continue;
        }
        if let Some(reason) = x.r[t] {
            out.r[t] = Some(reason);
            continue;
        }
        state.since_event = if x.v[t] != 0.0 {
            Some(0)
        } else {
            state.since_event.map(|since| since + 1)
        };
        match state.since_event {
            None => out.r[t] = Some(Reason::NoEvent),
            Some(since) => (out.v[t], out.r[t]) = (since as f64, None),
        }
    }
    out
}

/// A declared series' values and reasons over the grid's days.
type AltCells<'a> = (&'a [f64], &'a [Option<Reason>]);

/// A field of one entity of a declared relation (`import alt <relation> [key <entity>]`,
/// `alias.<field>`): what a node reads of a series a provider declared.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct AltField {
    relation: String,
    /// The entity read (`*` for the market); unused when `each`.
    entity: String,
    field: String,
    /// `by jp_code`: one series for each instrument, by the code its entity is named with.
    each: bool,
    /// How old the period of the row read may be (written on the import line).
    max_age: crate::syntax::MaxAge,
}

/// The field of an `import alt` alias that is not the series': the age in days of the row the
/// other fields are read from (the observation day less its period; docs/spec/dsl.md §3).
pub(crate) const ALT_AGE_FIELD: &str = "_age";

/// What an evaluation found of the entities of a declared series it read for each instrument
/// (`import alt … by jp_code`): how its names were taken for instruments (data.md 4.23).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AltKeys {
    pub relation: String,
    /// The distinct entities the relation holds.
    pub entities: usize,
    /// The entities that are not the code of a Japanese instrument (4 characters of digits
    /// and capital letters, or those and a `0` after them): no instrument reads them.
    pub unmappable: usize,
    /// The instruments of the evaluation that have rows under both of their names (`7203`
    /// and `72030`): none of their days is read (`MISSING_ROW`), since which one is meant is
    /// not told.
    pub ambiguous: usize,
    /// The instruments of the evaluation whose series is read.
    pub mapped: usize,
}

/// The micros of a day (`Date32`) at its first instant in Japan (00:00 JST).
fn jst_day_start(day: i32) -> i64 {
    i64::from(day) * 86_400_000_000 - 9 * 3_600_000_000
}

/// The decision time of the observation day `day`: its 18:00 JST (09:00 UTC, glossary).
fn decision_time(day: i32) -> i64 {
    i64::from(day) * 86_400_000_000 + 9 * 3_600_000_000
}

/// A declared series' field for each day of the grid: of the rows of the entity that may be
/// read at the day's decision time ([`decision_time`]; [`qrp_data::Availability`] says
/// whether that is from `usable_from` itself or from the day after it, in Japan), the one of
/// the latest period (of one period, the one that became readable last, the later receipt
/// when at once). A day with no row to read is `MISSING_ROW`; a row that does not tell the
/// field, `MISSING_VALUE`. What the relation does not hold, or cannot be read as a number,
/// stops the evaluation (a program that names it is wrong, not a day's value missing).
fn alt_series(
    view: &View,
    grid: &Grid,
    read: &AltField,
    ids: &[&str],
) -> Result<(Vec<Buf>, Option<AltKeys>), EvalError> {
    let wrong = |code: &'static str, message: String| Err(EvalError::new(code, message));
    let Some(declared) = view.declared(&read.relation) else {
        return wrong(
            "DSL_ALT_RELATION_MISSING",
            format!(
                "alt の relation `{}` はこの Data Plane にありません（取り込んでから読みます。名前は series_catalog が言うもの）",
                read.relation
            ),
        );
    };
    let declaration = declared.declaration();
    if (declaration.entity == "instrument") != read.each {
        return wrong(
            "DSL_ALT_INSTRUMENT_SERIES",
            if read.each {
                format!(
                    "alt の relation `{}` は銘柄ごとの系列ではありません（`by jp_code` は entity の種類が銘柄の系列だけ。市場全体は `import alt <relation> as …`、1つの鍵は `key <entity>`）",
                    read.relation
                )
            } else {
                format!(
                    "alt の relation `{}` は銘柄ごとの系列です。`import alt {} by jp_code as …` と書くと、銘柄の J-Quants コード（entity の名前）で銘柄ごとに読みます",
                    read.relation, read.relation
                )
            },
        );
    }
    if declaration.period == qrp_data::PeriodKind::Time {
        return wrong(
            "DSL_ALT_PERIOD_TIME",
            format!(
                "alt の relation `{}` は期間が時刻（分足など）の系列です。日足の Strategy は1日に1回、その日の判断の時刻に読むので、時刻の系列は読めません（日ごとの系列だけ。時刻を指して読む書き方は、まだありません）",
                read.relation
            ),
        );
    }
    let age = read.field == ALT_AGE_FIELD;
    let Some(field) = (if age {
        Some(None)
    } else {
        declaration
            .fields
            .iter()
            .position(|f| f.name == read.field)
            .map(Some)
    }) else {
        let names: Vec<&str> = declaration.fields.iter().map(|f| f.name.as_str()).collect();
        return wrong(
            "DSL_UNKNOWN_ASSET_FIELD",
            format!(
                "alt の relation `{}` に field `{}` はありません（ある field: {}）",
                read.relation,
                read.field,
                names.join("、")
            ),
        );
    };
    if field.is_some_and(|field| {
        !matches!(
            declaration.fields[field].kind,
            qrp_data::FieldKind::Decimal | qrp_data::FieldKind::Integer
        )
    }) {
        return wrong(
            "DSL_ALT_FIELD_NOT_NUMBER",
            format!(
                "alt の field `{}` は数ではありません（今の版は decimal・integer だけ読めます）",
                read.field
            ),
        );
    }
    let days = grid.sessions.len();
    let max_age = read.max_age;
    if !read.each {
        return Ok((
            vec![alt_entity(
                declared,
                field,
                &grid.sessions,
                &read.entity,
                max_age,
            )],
            None,
        ));
    }
    // Each instrument by the code its entity is named with: `7203` or `72030` for the
    // instrument `JP_7203` (a code is 4 characters, and the common stock of it has a `0`
    // after them in J-Quants' own form). Rows under both names are not read (which one is
    // meant is not told); a name that is neither shape is read by no instrument.
    let (names, report) = alt_instrument_names(declared, &read.relation, ids);
    let bufs = names
        .iter()
        .map(|name| match name {
            Some(name) => alt_entity(declared, field, &grid.sessions, name, max_age),
            None => Buf {
                v: vec![f64::NAN; days],
                r: vec![Some(Reason::MissingRow); days],
            },
        })
        .collect();
    Ok((bufs, Some(report)))
}

/// The entity of a series of instruments each of `ids` reads (`None`: no entity, or both
/// names, so none is read), and how the entities were taken ([`AltKeys`]).
fn alt_instrument_names(
    declared: qrp_data::Declared<'_>,
    relation: &str,
    ids: &[&str],
) -> (Vec<Option<String>>, AltKeys) {
    let mut report = AltKeys {
        relation: relation.to_owned(),
        entities: 0,
        unmappable: 0,
        ambiguous: 0,
        mapped: 0,
    };
    // A key counts once, however many files hold rows of it (the files are cut by the month).
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for chunk in declared.all() {
        let mut previous: Option<&str> = None;
        for i in 0..chunk.len() {
            let name = chunk.entity(i);
            if previous == Some(name) {
                continue;
            }
            previous = Some(name);
            if !seen.insert(name) {
                continue;
            }
            report.entities += 1;
            if !is_jp_code(name) {
                report.unmappable += 1;
            }
        }
    }
    let names = ids
        .iter()
        .map(|id| {
            let code = id.strip_prefix("JP_").filter(|code| code.len() == 4)?;
            let held: Vec<String> = [code.to_owned(), format!("{code}0")]
                .into_iter()
                .filter(|name| !declared.entity(name).is_empty())
                .collect();
            match <[String; 1]>::try_from(held) {
                Ok([name]) => {
                    report.mapped += 1;
                    Some(name)
                }
                Err(held) => {
                    report.ambiguous += usize::from(held.len() > 1);
                    None
                }
            }
        })
        .collect();
    (names, report)
}

/// How the entities of the series of instruments `relation` (read by `import alt … by
/// jp_code`) are taken for the instruments of `view`; `None` when the view has no such
/// relation. What a record of a computation that read it says besides what it read.
pub fn alt_keys(view: &View, relation: &str) -> Option<AltKeys> {
    let declared = view.declared(relation)?;
    let ids: Vec<&str> = view.instrument_ids().collect();
    Some(alt_instrument_names(declared, relation, &ids).1)
}

/// Whether `name` is the code of a Japanese instrument as J-Quants names one: 4 characters of
/// digits and capital letters (`7203`, `285A`), or those with a `0` after them.
fn is_jp_code(name: &str) -> bool {
    let code = match name.len() {
        4 => name,
        5 => match name.strip_suffix('0') {
            Some(code) => code,
            None => return false,
        },
        _ => return false,
    };
    code.bytes()
        .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
}

/// A declared series' field of one entity for each of the observation `sessions`
/// ([`alt_series`]); `None` for the field is the age of the row ([`ALT_AGE_FIELD`], days). A
/// row whose period is more than `max_age` days before the day is `MISSING_FRESH_ROW`, whatever it
/// states; the age itself is told whatever the limit is.
fn alt_entity(
    declared: qrp_data::Declared<'_>,
    field: Option<usize>,
    sessions: &[i32],
    entity: &str,
    max_age: crate::syntax::MaxAge,
) -> Buf {
    alt_entity_counted(declared, field, sessions, entity, max_age).0
}

/// [`alt_entity`] and the days whose value is one of a row this machine received after the
/// decision of that day (a row of the past is read from its publication, data.md 4.23): the
/// days that have a value, whose latest period's row has `fetched_at` after the last instant a
/// row may have become readable at for the day. Nothing of the value read depends on it.
fn alt_entity_counted(
    declared: qrp_data::Declared<'_>,
    field: Option<usize>,
    sessions: &[i32],
    entity: &str,
    max_age: crate::syntax::MaxAge,
) -> (Buf, u64) {
    let days = sessions.len();
    let mut received_later = 0u64;
    let mut buf = Buf {
        v: vec![f64::NAN; days],
        r: vec![Some(Reason::MissingRow); days],
    };
    // The rows that can be read at all, by the instant they can be read from.
    struct Row {
        usable_from: i64,
        fetched_at: i64,
        period: i64,
        order: usize,
        value: Option<f64>,
    }
    let mut rows: Vec<Row> = Vec::new();
    for chunk in declared.entity(entity) {
        for i in 0..chunk.len() {
            let Some(usable_from) = chunk.usable_from(i) else {
                continue;
            };
            let value = match field.and_then(|field| chunk.value(field, i)) {
                Some(qrp_data::FieldValue::Decimal(value)) if value.is_finite() => Some(value),
                Some(qrp_data::FieldValue::Integer(value)) => Some(value as f64),
                _ => None,
            };
            rows.push(Row {
                usable_from,
                fetched_at: chunk.fetched_at(i),
                period: chunk.period(i),
                order: rows.len(),
                value,
            });
        }
    }
    rows.sort_by_key(|row| (row.usable_from, row.order));
    let next_day = declared.declaration().availability == qrp_data::Availability::NextDay;
    let mut taken = 0;
    // The row of the latest period read so far (of one period, the last to become readable).
    let mut best: Option<usize> = None;
    for (g, &day) in sessions.iter().enumerate() {
        // The last instant a row may have become readable at, for this day.
        let cut = if next_day {
            jst_day_start(day) - 1
        } else {
            decision_time(day)
        };
        while taken < rows.len() && rows[taken].usable_from <= cut {
            if best.is_none_or(|b| rows[taken].period >= rows[b].period) {
                best = Some(taken);
            }
            taken += 1;
        }
        if let Some(b) = best {
            // The observation day less the day of the period (a row of a later period is
            // not old: its age is negative).
            let age = i64::from(day) - rows[b].period;
            if field.is_none() {
                (buf.v[g], buf.r[g]) = (age as f64, None);
            } else if matches!(max_age, crate::syntax::MaxAge::Days(limit) if age > i64::from(limit))
            {
                buf.r[g] = Some(Reason::MissingFreshRow);
            } else {
                received_later += u64::from(rows[b].fetched_at > cut);
                match rows[b].value {
                    Some(value) => (buf.v[g], buf.r[g]) = (value, None),
                    None => buf.r[g] = Some(Reason::MissingValue),
                }
            }
        }
    }
    (buf, received_later)
}

/// How many days a series read by `read` was stale in `view` (`max_age` of its import line):
/// of the observed sessions up to the last day of the prices, those whose row is older than
/// the limit (`MISSING_FRESH_ROW`); for a series read for each instrument, the instrument-days of
/// the instruments it is read for. `None` when the view has no such relation, the series is
/// not of days, or its line sets no limit. What a record of a computation that read it says
/// besides what it read ([`alt_keys`]).
pub fn alt_stale_days(view: &View, read: &crate::syntax::AltSource) -> Option<u64> {
    if read.max_age == crate::syntax::MaxAge::None {
        return None;
    }
    alt_days(view, read).map(|(stale, _)| stale)
}

/// How many days a series read by `read` was read from a row this machine received after the
/// decision of that day (a row of the past is read from its publication, data.md 4.23): of the
/// observed sessions up to the last day of the prices, the days that have a value whose row has
/// `fetched_at` after the last instant a row could have become readable at for the day; for a
/// series read for each instrument, the instrument-days. `None` when the view has no such
/// relation or the series is not of days. Counted from the columns the rows already have; the
/// value a day reads is the same.
pub fn alt_late_days(view: &View, read: &crate::syntax::AltSource) -> Option<u64> {
    alt_days(view, read).map(|(_, late)| late)
}

/// The days left without a value by the limit on the age, and the days read from a row received
/// later ([`alt_stale_days`], [`alt_late_days`]).
fn alt_days(view: &View, read: &crate::syntax::AltSource) -> Option<(u64, u64)> {
    let declared = view.declared(&read.relation)?;
    if declared.declaration().period != qrp_data::PeriodKind::Date {
        return None;
    }
    let last = view.daily_market_coverage()?.last;
    let mut sessions: Vec<i32> = Vec::new();
    for chunk in view.calendar(Date(i32::MIN), last) {
        let columns = qrp_data::CalendarColumns::new(&chunk);
        sessions.extend(
            columns
                .session_dates
                .iter()
                .copied()
                .zip(columns.division.iter().copied())
                .filter(|(_, division)| is_session(*division))
                .map(|(day, _)| day),
        );
    }
    // Any field tells which days are stale: the limit is on the row, not on what it states.
    let field = (!declared.declaration().fields.is_empty()).then_some(0);
    let counted = |entity: &str| {
        let (buf, late) = alt_entity_counted(declared, field, &sessions, entity, read.max_age);
        let stale = buf
            .r
            .iter()
            .filter(|reason| **reason == Some(Reason::MissingFreshRow))
            .count() as u64;
        (stale, late)
    };
    if !read.by_jp_code {
        return Some(counted(read.entity()));
    }
    let ids: Vec<&str> = view.instrument_ids().collect();
    let (names, _) = alt_instrument_names(declared, &read.relation, &ids);
    Some(
        names
            .iter()
            .flatten()
            .map(|name| counted(name))
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1)),
    )
}

/// Computes a cross-sectional node for every day over all instruments.
/// The USD/JPY rate each grid day reads (docs/spec/dsl.md §3): the `fx_usdjpy` value of the
/// observed market day [`USDJPY_DELAY_SESSIONS`] before it, since the 日本銀行 publishes a
/// day's rate about two business days later. A day without that row is `MISSING_ROW`, a
/// NULL value (a holiday of the 日本銀行) `MISSING_VALUE`.
fn usdjpy(view: &View, grid: &Grid) -> Buf {
    let days = grid.sessions.len();
    let mut buf = Buf {
        v: vec![f64::NAN; days],
        r: vec![Some(Reason::MissingRow); days],
    };
    let Some(&last) = grid.sessions.last() else {
        return buf;
    };
    let mut rows: Vec<(i32, Option<f64>)> = Vec::new();
    for chunk in view.fx_usdjpy(Date(i32::MIN), Date(last)) {
        let columns = FxColumns::new(&chunk);
        rows.extend(
            columns
                .dates
                .iter()
                .enumerate()
                .map(|(row, day)| (*day, columns.value.get(row))),
        );
    }
    let first = grid.first();
    for g in 0..days {
        let Some(source) = (first + g).checked_sub(USDJPY_DELAY_SESSIONS) else {
            continue;
        };
        let day = grid.calendar[source];
        if let Ok(k) = rows.binary_search_by_key(&day, |(d, _)| *d) {
            match rows[k].1 {
                Some(value) => (buf.v[g], buf.r[g]) = (value, None),
                None => buf.r[g] = Some(Reason::MissingValue),
            }
        }
    }
    buf
}

/// The minutes before an instant whose last bar stands for it when no bar begins at it.
const FX_SESSION_WITHIN_MINUTES: i64 = 5;

/// The first day the exchange closes at 15:30 in Japan (2024-11-05); 15:00 before it.
const CLOSE_1530_FROM: Date = Date(20032);

/// USD/JPY at two instants of each grid day (docs/spec/dsl.md §3): 09:00 in Japan and the
/// exchange's close (15:00, and 15:30 from 2024-11-05), each the mid price of the 1-minute
/// bars at that instant ([`View::fx_levels`]). A day without a bar at the instant or in the
/// 5 minutes before it is `MISSING_ROW`. Both are known by the day's close, as the day's
/// bar is.
fn fx_session(view: &View, grid: &Grid) -> [Buf; 2] {
    const HOUR: i64 = 60 * FX_MINUTE_MICROS;
    const DAY: i64 = 24 * HOUR;
    std::array::from_fn(|cut| {
        let cuts: Vec<i64> = grid
            .sessions
            .iter()
            .map(|&day| {
                let minutes = match cut {
                    0 => 9 * 60,
                    _ if day < CLOSE_1530_FROM.0 => 15 * 60,
                    _ => 15 * 60 + 30,
                };
                // Japan is 9 hours ahead of UTC.
                i64::from(day) * DAY + minutes * FX_MINUTE_MICROS - 9 * HOUR
            })
            .collect();
        let levels = view.fx_levels(
            "USD_JPY",
            &cuts,
            FX_SESSION_WITHIN_MINUTES * FX_MINUTE_MICROS,
        );
        Buf {
            v: levels
                .iter()
                .map(|level| level.unwrap_or(f64::NAN))
                .collect(),
            r: levels
                .iter()
                .map(|level| level.is_none().then_some(Reason::MissingRow))
                .collect(),
        }
    })
}

/// The day-major argument matrices (`t * n + i`) of a cross-sectional node: its value, the
/// members of its declarations, and its group key when it has one.
struct Arguments {
    n: usize,
    xv: Vec<f64>,
    xr: Vec<Option<Reason>>,
    eligible: Vec<bool>,
    key: Vec<u32>,
    key_reason: Vec<Option<Reason>>,
}

impl Arguments {
    /// Instrument `i`'s days: its value, membership and key (values and reasons).
    fn put(
        &mut self,
        i: usize,
        x: (&[f64], &[Option<Reason>]),
        member: &[bool],
        key: Option<(&[f64], &[Option<Reason>])>,
    ) {
        let n = self.n;
        for (t, ((v, r), member)) in x.0.iter().zip(x.1).zip(member).enumerate() {
            self.xv[t * n + i] = *v;
            self.xr[t * n + i] = *r;
            self.eligible[t * n + i] = *member;
        }
        if let Some((v, r)) = key {
            for (t, (v, r)) in v.iter().zip(r).enumerate() {
                self.key_reason[t * n + i] = *r;
                if r.is_none() {
                    self.key[t * n + i] = *v as u32;
                }
            }
        }
    }
}

/// A chunk of instruments' argument values, lane-major, on their way to [`Arguments`].
#[derive(Default)]
struct ArgumentChunk {
    xv: Vec<f64>,
    xr: Vec<Option<Reason>>,
    member: Vec<bool>,
    kv: Vec<f64>,
    kr: Vec<Option<Reason>>,
    /// The error that stopped the chunk.
    error: Option<EvalError>,
}

/// Evaluates the arguments of cross-sectional node `id` for instruments `lanes`.
fn argument_chunk(ctx: &Context<'_>, id: usize, lanes: Range<usize>) -> ArgumentChunk {
    let node = &ctx.plan.nodes[id];
    let mut out = ArgumentChunk::default();
    for i in lanes {
        schedule::checkpoint();
        let mut lane = Lane::new(ctx, i, LaneKind::Instrument);
        if let Err(error) = lane.eval(node.args[0]) {
            out.error = Some(error);
            return out;
        }
        out.member.extend_from_slice(&lane.membership(node.decls));
        let x = lane.get(node.args[0]);
        out.xv.extend_from_slice(&x.v);
        out.xr.extend_from_slice(&x.r);
        if let Some(&key) = node.args.get(1) {
            if let Err(error) = lane.eval(key) {
                out.error = Some(error);
                return out;
            }
            let k = lane.get(key);
            out.kv.extend_from_slice(&k.v);
            out.kr.extend_from_slice(&k.r);
        }
    }
    out
}

/// The arguments of cross-sectional node `id` over every instrument. Many instruments are
/// evaluated on the job's free rooms too, in chunks of [`CHUNK_LANES`] (as
/// [`parallel_group`]): each chunk writes its own lanes' states, so the values and states are
/// those of one thread, and the error is the one of the first instrument that fails.
fn arguments(ctx: &Context<'_>, id: usize) -> Result<Arguments, EvalError> {
    let node = &ctx.plan.nodes[id];
    let (n, days) = (ctx.ids.len(), ctx.days);
    let keyed = node.args.len() == 2;
    let cells = if keyed { n * days } else { 0 };
    let mut out = Arguments {
        n,
        xv: vec![f64::NAN; n * days],
        xr: vec![None; n * days],
        eligible: vec![false; n * days],
        key: vec![u32::MAX; cells],
        key_reason: vec![None; cells],
    };
    let helpers = if n >= 2 * CHUNK_LANES && ctx.next.borrow().offset == 0 {
        schedule::lanes(n.div_ceil(CHUNK_LANES) - 1)
    } else {
        Vec::new()
    };
    if helpers.is_empty() {
        for i in 0..n {
            schedule::checkpoint();
            let mut lane = Lane::new(ctx, i, LaneKind::Instrument);
            lane.eval(node.args[0])?;
            let member = lane.membership(node.decls);
            let key = match node.args.get(1) {
                Some(&key) => {
                    lane.eval(key)?;
                    Some(key)
                }
                None => None,
            };
            let x = lane.get(node.args[0]);
            let key = key.map(|key| lane.get(key)).map(|k| (&k.v[..], &k.r[..]));
            out.put(i, (&x.v, &x.r), &member, key);
        }
        return Ok(out);
    }
    let chunks: Vec<Range<usize>> = (0..n)
        .step_by(CHUNK_LANES)
        .map(|start| start..(start + CHUNK_LANES).min(n))
        .collect();
    let parts = ctx.parts();
    let mut next = ctx.next.borrow_mut();
    let starts: Vec<usize> = chunks.iter().map(|c| c.start).collect();
    let shards: Vec<Mutex<Option<NextLanes<'_>>>> = next
        .split(&starts)
        .into_iter()
        .map(|shard| Mutex::new(Some(shard)))
        .collect();
    // The next chunk to claim, and the first chunk that failed (none claims past it).
    let claimed = AtomicUsize::new(0);
    let failed = AtomicUsize::new(usize::MAX);
    let claim = || {
        let c = claimed.fetch_add(1, Ordering::Relaxed);
        (c < chunks.len() && c <= failed.load(Ordering::Relaxed)).then_some(c)
    };
    let take = |c: usize| {
        shards[c]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .expect("each chunk is claimed once")
    };
    let finish = |c: usize, chunk: ArgumentChunk| {
        if chunk.error.is_some() {
            failed.fetch_min(c, Ordering::Relaxed);
        }
        (c, chunk)
    };
    let mut error: Option<(usize, EvalError)> = None;
    let mut place = |(c, chunk): (usize, ArgumentChunk)| {
        if let Some(e) = chunk.error {
            if error.as_ref().is_none_or(|(first, _)| c < *first) {
                error = Some((c, e));
            }
            return;
        }
        for (at, i) in chunks[c].clone().enumerate() {
            let days = at * days..(at + 1) * days;
            let key = keyed.then(|| (&chunk.kv[days.clone()], &chunk.kr[days.clone()]));
            out.put(
                i,
                (&chunk.xv[days.clone()], &chunk.xr[days.clone()]),
                &chunk.member[days],
                key,
            );
        }
    };
    let profiled = ctx.node_times.is_some();
    let node_count = ctx.plan.nodes.len() + 1;
    // The helpers sum windows as this thread does.
    let running = running_sums();
    // A helper waits here when the chunks it finished are not yet placed.
    let (done, placing) = mpsc::sync_channel::<(usize, ArgumentChunk)>(CHUNKS_AHEAD);
    std::thread::scope(|scope| {
        let workers: Vec<_> = helpers
            .into_iter()
            .map(|helper| {
                let (parts, chunks, done) = (&parts, &chunks, done.clone());
                let (claim, take, finish) = (&claim, &take, &finish);
                scope.spawn(move || {
                    with_running_sums(running, || {
                        helper.run(|| {
                            let times = profiled
                                .then(|| RefCell::new(vec![Default::default(); node_count]));
                            let ctx = parts.context(times.as_ref());
                            while let Some(c) = claim() {
                                *ctx.next.borrow_mut() = take(c);
                                let chunk = argument_chunk(&ctx, id, chunks[c].clone());
                                if done.send(finish(c, chunk)).is_err() {
                                    break;
                                }
                            }
                            drop(ctx);
                            times.map(RefCell::into_inner)
                        })
                    })
                })
            })
            .collect();
        drop(done);
        let own = parts.context(ctx.node_times);
        while let Some(c) = claim() {
            *own.next.borrow_mut() = take(c);
            place(finish(c, argument_chunk(&own, id, chunks[c].clone())));
            while let Ok(chunk) = placing.try_recv() {
                place(chunk);
            }
        }
        drop(own);
        loop {
            match placing.recv_timeout(CHUNK_WAIT) {
                Ok(chunk) => place(chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => schedule::checkpoint(),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        for worker in workers {
            let times = worker.join().expect("a chunk thread panicked");
            if let (Some(times), Some(total)) = (times, ctx.node_times) {
                for (total, time) in total.borrow_mut().iter_mut().zip(times) {
                    (total.0, total.1) = (total.0 + time.0, total.1 + time.1);
                }
            }
        }
    });
    match error {
        Some((_, error)) => Err(error),
        None => Ok(out),
    }
}

/// What a day of a cross-sectional node sorts in, kept by its thread.
#[derive(Default)]
struct DayScratch {
    members: Vec<usize>,
    order: Vec<(u32, u64, u32)>,
}

/// Runs `work` on this thread and on `helpers` (lanes of the job: free rooms).
fn with_helpers(helpers: Vec<schedule::Lane>, work: impl Fn() + Sync) {
    // The helpers sum windows as this thread does.
    let running = running_sums();
    std::thread::scope(|scope| {
        for helper in helpers {
            let work = &work;
            scope.spawn(move || with_running_sums(running, || helper.run(work)));
        }
        work();
    });
}

/// The matrix of an instrument-lane cross-sectional node of `n` instruments whose days are
/// independent: `day(scratch, t, values, reasons)` fills day `t`'s cells of the instruments
/// (the values unknown, the reasons none before it). Many cells are computed on the job's
/// free rooms too, a day on one thread, so the cells are those of one thread.
fn per_day(
    n: usize,
    days: usize,
    day: impl Fn(&mut DayScratch, usize, &mut [f64], &mut [Option<Reason>]) + Sync,
) -> Matrix {
    let mut matrix = Matrix {
        values: vec![f64::NAN; n * days],
        reasons: vec![None; n * days],
        admitted: None,
        excluded: None,
    };
    if n == 0 || days == 0 {
        return matrix;
    }
    let more = |units: usize| {
        if n >= 2 * CHUNK_LANES {
            units.saturating_sub(1)
        } else {
            0
        }
    };
    let helpers = schedule::lanes(more(days));
    if helpers.is_empty() {
        // One thread: a day's cells in a row, put in the instruments' lanes.
        let mut scratch = DayScratch::default();
        let mut row = (vec![f64::NAN; n], vec![None; n]);
        for t in 0..days {
            schedule::checkpoint();
            row.0.fill(f64::NAN);
            row.1.fill(None);
            day(&mut scratch, t, &mut row.0, &mut row.1);
            for (i, (value, reason)) in row.0.iter().zip(&row.1).enumerate() {
                matrix.values[i * days + t] = *value;
                matrix.reasons[i * days + t] = *reason;
            }
        }
        return matrix;
    }
    // Day-major first (`t * n + i`): a day's cells side by side.
    let mut by_day = (vec![f64::NAN; n * days], vec![None; n * days]);
    let rows = Mutex::new(
        by_day
            .0
            .chunks_mut(n)
            .zip(by_day.1.chunks_mut(n))
            .enumerate(),
    );
    with_helpers(helpers, || {
        let mut scratch = DayScratch::default();
        loop {
            schedule::checkpoint();
            let next = rows.lock().unwrap_or_else(|e| e.into_inner()).next();
            let Some((t, (values, reasons))) = next else {
                break;
            };
            day(&mut scratch, t, values, reasons);
        }
    });
    // Then lane-major (`i * days + t`), chunks of lanes at a time.
    let cells = CHUNK_LANES * days;
    let chunks = Mutex::new(
        matrix
            .values
            .chunks_mut(cells)
            .zip(matrix.reasons.chunks_mut(cells))
            .enumerate(),
    );
    let (day_values, day_reasons) = (&by_day.0, &by_day.1);
    with_helpers(schedule::lanes(more(n.div_ceil(CHUNK_LANES))), || {
        loop {
            schedule::checkpoint();
            let next = chunks.lock().unwrap_or_else(|e| e.into_inner()).next();
            let Some((c, (values, reasons))) = next else {
                break;
            };
            let first = c * CHUNK_LANES;
            let lanes = values.len() / days;
            for t in 0..days {
                let row = t * n + first;
                for l in 0..lanes {
                    values[l * days + t] = day_values[row + l];
                    reasons[l * days + t] = day_reasons[row + l];
                }
            }
        }
    });
    matrix
}

fn materialize(ctx: &Context<'_>, id: usize) -> Result<Matrix, EvalError> {
    let node = &ctx.plan.nodes[id];
    let (n, days) = (ctx.ids.len(), ctx.days);
    if node.op == Op::Broadcast {
        // The source's lanes, lane-major: the market's one lane, or every group key's.
        let kind = ctx.plan.nodes[node.args[0]].lane;
        let lanes = if kind == LaneKind::Group {
            ctx.keys.len()
        } else {
            1
        };
        let mut values = Vec::with_capacity(lanes * days);
        let mut reasons = Vec::with_capacity(lanes * days);
        for g in 0..lanes {
            schedule::checkpoint();
            let mut lane = Lane::new(ctx, g, kind);
            lane.eval(node.args[0])?;
            let x = lane.get(node.args[0]);
            values.extend_from_slice(&x.v);
            reasons.extend_from_slice(&x.r);
        }
        return Ok(Matrix {
            values,
            reasons,
            admitted: None,
            excluded: None,
        });
    }
    let Arguments {
        xv,
        xr,
        eligible,
        key,
        key_reason,
        ..
    } = arguments(ctx, id)?;
    let keyed = node.args.len() == 2;
    // The reasons of the instruments on the day whose row starts at `row`.
    let reason = |row: usize, reasons: &mut [Option<Reason>]| {
        for (i, reason) in reasons.iter_mut().enumerate() {
            let at = row + i;
            *reason = if !eligible[at] {
                Some(Reason::OutsidePrimaryMembership)
            } else if keyed {
                combine2(xr[at], key_reason[at])
            } else {
                xr[at]
            };
        }
    };
    match node.op {
        Op::Rank | Op::GroupRank => {
            // Per day and group, the eligible members with a known value (and key) are
            // ranked among themselves, ties by their average rank; a member with an unknown
            // value (or key) is not counted and keeps its own reason (as `top_n`, user
            // decision 2026-10-22).
            Ok(per_day(n, days, |scratch, t, values, reasons| {
                let row = t * n;
                reason(row, reasons);
                let group = |i: usize| if keyed { key[row + i] } else { 0 };
                // Sorted by group and value (`total_cmp`'s order, as integer keys); the order
                // of equal values does not change their rank.
                let DayScratch { members, order } = scratch;
                order.clear();
                order.extend(
                    (0..n)
                        .filter(|&i| reasons[i].is_none())
                        .map(|i| (group(i), total_key(xv[row + i]), i as u32)),
                );
                order.sort_unstable();
                members.clear();
                members.extend(order.iter().map(|&(_, _, i)| i as usize));
                let mut j = 0;
                while j < members.len() {
                    let g = group(members[j]);
                    let mut end = j;
                    while end < members.len() && group(members[end]) == g {
                        end += 1;
                    }
                    let known = end - j;
                    let mut a = j;
                    while a < end {
                        let mut b = a;
                        while b + 1 < end && xv[row + members[b + 1]] == xv[row + members[a]] {
                            b += 1;
                        }
                        // The average 1-based rank of the ties within the group.
                        let average = (a - j + b - j) as f64 / 2.0 + 1.0;
                        let value = if known == 1 {
                            0.5
                        } else {
                            (average - 1.0) / (known - 1) as f64
                        };
                        for &m in &members[a..=b] {
                            values[m] = value;
                        }
                        a = b + 1;
                    }
                    j = end;
                }
            }))
        }
        Op::TopN(top) | Op::GroupTopN(top) => {
            // Per day and group, the eligible members with a known value (and key), the
            // largest first, ties by instrument id: the first `top` are true.
            let ids = ctx.ids;
            Ok(per_day(n, days, |scratch, t, values, reasons| {
                let row = t * n;
                reason(row, reasons);
                let members = &mut scratch.members;
                members.clear();
                members.extend((0..n).filter(|&i| reasons[i].is_none()));
                let group = |i: usize| if keyed { key[row + i] } else { 0 };
                members.sort_by(|&a, &b| {
                    group(a)
                        .cmp(&group(b))
                        .then(xv[row + b].total_cmp(&xv[row + a]))
                        .then(ids[a].cmp(ids[b]))
                });
                let mut j = 0;
                while j < members.len() {
                    let g = group(members[j]);
                    let mut k = j;
                    while k < members.len() && group(members[k]) == g {
                        values[members[k]] = f64::from(k - j < top);
                        k += 1;
                    }
                    j = k;
                }
            }))
        }
        Op::Agg(agg) | Op::GroupAgg(agg) => {
            let lanes = if keyed { ctx.keys.len() } else { 1 };
            let mut values = vec![f64::NAN; lanes * days];
            let mut reasons: Vec<Option<Reason>> = vec![None; lanes * days];
            let mut admitted = vec![0u32; lanes * days];
            let mut excluded = vec![0u32; lanes * days];
            let mut sums = vec![0.0f64; lanes];
            let mut fatal: Vec<Option<Reason>> = vec![None; lanes];
            for t in 0..days {
                sums.fill(0.0);
                fatal.fill(None);
                for i in 0..n {
                    let at = t * n + i;
                    if !eligible[at] {
                        continue;
                    }
                    let g = if keyed {
                        if key[at] == u32::MAX {
                            continue;
                        }
                        key[at] as usize
                    } else {
                        0
                    };
                    let cell = g * days + t;
                    match xr[at] {
                        None => {
                            admitted[cell] += 1;
                            sums[g] += xv[at];
                        }
                        Some(r) => {
                            excluded[cell] += 1;
                            if r.is_fatal() && fatal[g].is_none() {
                                fatal[g] = Some(r);
                            }
                        }
                    }
                }
                for g in 0..lanes {
                    let cell = g * days + t;
                    let count = admitted[cell];
                    let value = match agg {
                        Agg::Sum => sums[g],
                        Agg::Count => f64::from(count),
                        Agg::Mean => sums[g] / f64::from(count),
                    };
                    let r = fatal[g]
                        .or((count > 0 && !value.is_finite()).then_some(Reason::NonFiniteResult))
                        .or((count == 0).then_some(Reason::EmptyAverageMembership));
                    reasons[cell] = r;
                    if r.is_none() {
                        values[cell] = value;
                    }
                }
            }
            Ok(Matrix {
                values,
                reasons,
                admitted: Some(admitted),
                excluded: Some(excluded),
            })
        }
        _ => unreachable!("not a cross-sectional node"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cells of many operands at once are the cells of each: every pointwise operation
    /// over known values (zero, signs, a non-finite result's operands) and unknown ones.
    /// The windows summed side by side give each window's sum, oldest cell first, to the bit:
    /// values of very different sizes (the order of the additions shows), negative zeros, a
    /// block and a tail.
    #[test]
    fn windows_summed_side_by_side_are_each_window_summed_alone() {
        let mut seed = 7u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed >> 11
        };
        let x: Vec<f64> = (0..500)
            .map(|i| match next() % 7 {
                0 => -0.0,
                1 => 1e16,
                2 => -1e16,
                3 => 1e-3 * (next() % 1000) as f64,
                _ => 150.0 + (i as f64 / 7.0).sin() / 3.0 + (next() % 100) as f64 * 1e-9,
            })
            .collect();
        let zeros = [-0.0f64; 160];
        for x in [&x[..], &zeros[..]] {
            for n in [9, 10, 31, 32, 33, 100] {
                for skip in [n - 1, n + 5] {
                    for mean in [false, true] {
                        let mut out = vec![0.0; x.len() - skip];
                        block_sums(x, skip, n, &mut out, mean);
                        for (i, o) in out.iter().enumerate() {
                            let t = skip + i;
                            let w = &x[t + 1 - n..=t];
                            let alone = if mean { super::mean(w) } else { w.iter().sum() };
                            assert_eq!(o.to_bits(), alone.to_bits(), "n {n} t {t} mean {mean}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_cells_of_many_are_the_cells_of_each() {
        let cells: Vec<Cell> = [0.0, 1.0, -1.0, 2.5, -0.0, 1e308, -1e308, 1e-320]
            .into_iter()
            .map(Ok)
            .chain(Reason::ALL.into_iter().map(Err))
            .collect();
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        for &x in &cells {
            for &y in &cells {
                xs.push(x);
                ys.push(y);
            }
        }
        use BinaryOp::*;
        for op in [
            Add, Sub, Mul, Div, Lt, Le, Gt, Ge, Eq, Ne, And, Or, Max, Min,
        ] {
            let op = Pointwise(Op::Bin(op));
            let mut out = Vec::new();
            op.cells(&xs, Some(&ys), &mut out);
            let each: Vec<Cell> = xs
                .iter()
                .zip(&ys)
                .map(|(&x, &y)| op.cell(x, Some(y)))
                .collect();
            assert_eq!(out, each, "{op:?}");
        }
        for op in [
            Op::Neg,
            Op::Not,
            Op::Abs,
            Op::Sign,
            Op::Log,
            Op::Sqrt,
            Op::IsFinite,
            Op::IsKnown,
            Op::Clip(-1.0, 1.0),
            Op::Between(-1.0, 1.0),
            Op::Digital(-1.0, 1.0),
            Op::Linear(-1.0, 1.0),
            Op::Normal(0.0, 1.0),
        ] {
            let op = Pointwise(op);
            // Appended after what `out` holds.
            let mut out = vec![Ok(7.0)];
            op.cells(&cells, None, &mut out);
            let each: Vec<Cell> = cells.iter().map(|&x| op.cell(x, None)).collect();
            assert_eq!(out[0], Ok(7.0));
            assert_eq!(out[1..], each, "{op:?}");
        }
    }

    #[test]
    fn a_start_before_the_data_says_where_the_data_begins() {
        let day = |text: &str| Date::parse(text).unwrap();
        let first = Some(day("2021-10-25"));
        let before = day("2021-10-01");
        let midnight = i64::from(before.0) * MICROS_PER_DAY;
        assert!(start_refusal(midnight, before, first).contains("2021-10-25 以後"));
        assert!(start_refusal(midnight + 1, before, first).contains("00:00 UTC"));
        assert!(start_refusal(midnight, before, None).contains("00:00 UTC"));
    }

    /// `random` is part of the DSL's definition (dsl.md §5): its values are pinned, so that a
    /// change of the hash cannot pass unseen.
    #[test]
    fn random_is_the_pinned_hash_of_seed_instrument_and_day() {
        let values = [
            random(1, "JP_1301", 19000),
            random(1, "JP_1301", 19001),
            random(2, "JP_1301", 19000),
            random(1, "JP_7203", 19000),
        ];
        assert_eq!(
            values,
            [
                0.07000417055612684,
                0.9138281727547316,
                0.21562040352461587,
                0.12194411554880946
            ]
        );
    }

    /// `rolling_max` and `rolling_min` through the queue give the scan's cells, with reasons
    /// before the steady cells, ties, and the zeros that keep the scan.
    #[test]
    fn rolling_extremes_are_the_scans() {
        let mut seed = 7u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for n in [1, 15, 16, 17, 40, 250] {
            for zero in [false, true] {
                let len = 600;
                let mut x = Buf {
                    v: (0..len).map(|_| (next() * 20.0).floor() + 1.0).collect(),
                    r: vec![None; len],
                };
                x.r[30] = Some(Reason::MissingValue);
                if zero {
                    x.v[500] = 0.0;
                }
                for (skip, first, from) in [(0, 0, 0), (50, 0, 80), (260, 0, 0)] {
                    let w = Windowed {
                        x: &x,
                        skip,
                        first,
                        n,
                        at: 0,
                        from,
                    };
                    for (max, roll) in [(true, Roll::Max), (false, Roll::Min)] {
                        let blank = || Buf {
                            v: vec![f64::NAN; len - skip],
                            r: vec![None; len - skip],
                        };
                        let (mut queued, mut scanned) = (blank(), blank());
                        w.extremes(&mut queued, max);
                        w.run(&mut scanned, |w| rolling(roll, w));
                        assert_eq!(queued.r, scanned.r, "n {n} skip {skip} max {max}");
                        let bits = |b: &Buf| b.v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                        assert_eq!(bits(&queued), bits(&scanned), "n {n} skip {skip} max {max}");
                    }
                }
            }
        }
    }

    /// `if` of one cell ([`Pointwise::cell3`]) is the cell of [`select`], for every kind of
    /// condition and branches.
    #[test]
    fn if_of_cells_is_if_of_buffers() {
        let cells: [Cell; 4] = [
            Ok(0.0),
            Ok(2.5),
            Err(Reason::MissingValue),
            Err(Reason::ZeroDenominator),
        ];
        let buf = |cells: &[Cell]| Buf {
            v: cells
                .iter()
                .map(|c| *c.as_ref().unwrap_or(&f64::NAN))
                .collect(),
            r: cells.iter().map(|c| c.err()).collect(),
        };
        let mut all = Vec::new();
        for c in cells {
            for a in cells {
                for b in cells {
                    all.push((c, a, b));
                }
            }
        }
        let column = |pick: fn(&(Cell, Cell, Cell)) -> Cell| -> Buf {
            buf(&all.iter().map(pick).collect::<Vec<_>>())
        };
        let (c, a, b) = (column(|t| t.0), column(|t| t.1), column(|t| t.2));
        let out = apply(&Op::If, &c, Some(&a), Some(&b), all.len());
        let op = Pointwise(Op::If);
        for (t, (c, a, b)) in all.iter().enumerate() {
            let want = op.cell3(*c, *a, *b);
            let got: Cell = match out.r[t] {
                Some(reason) => Err(reason),
                None => Ok(out.v[t]),
            };
            assert_eq!(got, want, "cell {t}: if({c:?}, {a:?}, {b:?})");
        }
    }

    /// One cell through [`scalar`] is the cell through [`apply`], for every pointwise
    /// operation and kind of operand.
    #[test]
    fn a_scalar_pointwise_operation_is_its_buffer_operation() {
        let cells: Vec<Cell> = vec![
            Ok(0.0),
            Ok(-0.0),
            Ok(1.5),
            Ok(-2.0),
            Ok(1e308),
            Err(Reason::MissingValue),
            Err(Reason::NonFiniteResult),
            Err(Reason::DomainError),
        ];
        let mut ops = vec![
            Op::Neg,
            Op::Not,
            Op::Abs,
            Op::Sign,
            Op::Log,
            Op::Sqrt,
            Op::IsFinite,
            Op::IsKnown,
            Op::Clip(-1.0, 1.0),
            Op::Between(0.0, 2.0),
            Op::Digital(0.0, 2.0),
            Op::Linear(-1.0, 1.0),
            Op::Normal(0.0, 1.0),
            Op::Joint,
        ];
        for op in [
            BinaryOp::Add,
            BinaryOp::Sub,
            BinaryOp::Mul,
            BinaryOp::Div,
            BinaryOp::Lt,
            BinaryOp::Le,
            BinaryOp::Gt,
            BinaryOp::Ge,
            BinaryOp::Eq,
            BinaryOp::Ne,
            BinaryOp::And,
            BinaryOp::Or,
        ] {
            ops.push(Op::Bin(op));
        }
        let buf = |cell: Cell| match cell {
            Ok(v) => Buf {
                v: vec![v],
                r: vec![None],
            },
            Err(reason) => Buf {
                v: vec![f64::NAN],
                r: vec![Some(reason)],
            },
        };
        for op in &ops {
            let binary = matches!(op, Op::Bin(_) | Op::Joint);
            for &x in &cells {
                for &y in &cells {
                    let y = binary.then_some(y);
                    let out = apply(op, &buf(x), y.map(buf).as_ref(), None, 1);
                    let expected = match out.r[0] {
                        None => Ok(out.v[0]),
                        Some(r) => Err(r),
                    };
                    let got = scalar(op, x, y);
                    let same = match (expected, got) {
                        (Ok(a), Ok(b)) => a.to_bits() == b.to_bits(),
                        (a, b) => a == b,
                    };
                    assert!(same, "{op:?} {x:?} {y:?}: {expected:?} {got:?}");
                }
            }
        }
    }

    #[test]
    fn a_long_logical_column_is_its_cells() {
        // Unknown cells late in the column (after known ones), as the batched kernel splits
        // the column at the last one.
        let missing = Err(Reason::MissingValue);
        let fatal = Err(Reason::DomainError);
        let x: Vec<Cell> = vec![
            Ok(1.0),
            Ok(0.0),
            Ok(1.0),
            missing,
            Ok(0.0),
            missing,
            fatal,
            Ok(1.0),
        ];
        let y: Vec<Cell> = vec![
            Ok(0.0),
            Ok(1.0),
            missing,
            Ok(1.0),
            missing,
            fatal,
            missing,
            Ok(0.0),
        ];
        let buf = |cells: &[Cell]| Buf {
            v: cells.iter().map(|c| c.unwrap_or(f64::NAN)).collect(),
            r: cells.iter().map(|c| c.err()).collect(),
        };
        for op in [BinaryOp::And, BinaryOp::Or] {
            let op = Op::Bin(op);
            let out = apply(&op, &buf(&x), Some(&buf(&y)), None, x.len());
            for t in 0..x.len() {
                let got = match out.r[t] {
                    None => Ok(out.v[t]),
                    Some(r) => Err(r),
                };
                assert_eq!(got, scalar(&op, x[t], Some(y[t])), "{op:?} cell {t}");
            }
        }
        // `unknown | unknown`: the reasons combine as in arithmetic (the left one, unless
        // only the right one is fatal).
        let or = |x: Cell, y: Cell| scalar(&Op::Bin(BinaryOp::Or), x, Some(y));
        assert_eq!(or(missing, fatal), fatal);
        assert_eq!(or(fatal, missing), fatal);
        assert_eq!(or(missing, Err(Reason::IncompleteWindow)), missing);
        assert_eq!(
            or(missing, Ok(0.0)),
            scalar(&Op::Bin(BinaryOp::Add), missing, Some(Ok(0.0)))
        );
        // A decided cell has no reason: the unknown operand's is dropped.
        assert_eq!(or(fatal, Ok(1.0)), Ok(1.0));
    }

    #[test]
    fn rci_of_a_rising_window_is_one() {
        assert!((rci(&[1.0, 2.0, 3.0, 4.0, 5.0]) - 1.0).abs() < 1e-12);
        assert!((rci(&[5.0, 4.0, 3.0, 2.0, 1.0]) + 1.0).abs() < 1e-12);
        assert_eq!(rci(&[1.0, 1.0, 1.0]), 0.0);
    }

    #[test]
    fn window_reason_prefers_the_newest_fatal_reason() {
        let r = [
            Some(Reason::DomainError),
            None,
            Some(Reason::ZeroDenominator),
            Some(Reason::MissingRow),
        ];
        assert_eq!(window_reason(&r, 3, 4), Some(Reason::ZeroDenominator));
        assert_eq!(
            window_reason(&[None, None], 0, 2),
            Some(Reason::IncompleteWindow)
        );
        assert_eq!(
            window_reason(&[None, Some(Reason::MissingRow), None], 2, 2),
            Some(Reason::IncompleteWindow)
        );
        assert_eq!(
            window_reason(&[None, Some(Reason::MissingRow), None, None], 3, 2),
            None
        );
    }
}
