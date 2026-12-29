//! `fx_trial` (docs/spec/qql.md §2.11): what entering and leaving by rules would have done on
//! the bars of a currency pair. A side (`long`, `short`) has an entry condition and its ways
//! out: an exit condition, a stop-loss and a take-profit as ratios of the entry price, and a
//! most number of bars. The decision is taken at a bar's close and filled at the next bar's
//! open (a buy at the ASK, a sell at the BID); the stop and the take-profit are watched
//! inside each bar, in the order its minutes or its body tell. One position at a time, of
//! one unit: no money, margin or swap is modelled, and a trade's result is its return on
//! the entry price.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use qrp_data::{Date, FxBar, FxBars, FxBarsRef, FxFrame, View, fx_clock, schedule};
use qrp_dsl::{BarColumn, BarProgram};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx::{Source, Span, held, invalid, jst_text, limit_order, only_keys, span};
use crate::fx_book::{Book, Decision, LegReason, Lot, Quotes, ReachProbe, Said, Series, Spare};
pub use crate::fx_search::Tails;
use crate::fx_search::{
    BAR_BYTES, BAR_BYTES_IN_CHUNKS, CELL_BYTES, HELD_BYTES, Lets, TRANSIENT_COLUMNS, evaluate,
    name_refusal, upper_bars, upper_bytes,
};
use crate::query::strings;
use crate::run::number;
use crate::trade_stats::{self, StatRow, TradeStats};

/// The most bars of a `max_bars`.
pub const MAX_BARS: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Long,
    Short,
}

impl Side {
    const BOTH: [Side; 2] = [Side::Long, Side::Short];

    fn name(self) -> &'static str {
        match self {
            Side::Long => "long",
            Side::Short => "short",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// A stop-loss or take-profit distance, as a ratio of the entry price.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Level {
    Fixed(f64),
    /// A DSL number read at the bar the entry is decided on (an index into the programs).
    Expr(usize),
}

/// One side's rules; the indices are into the query's programs.
#[derive(Clone, PartialEq, Debug)]
struct Rules {
    entry: usize,
    exit: Option<usize>,
    stop: Option<Level>,
    take: Option<Level>,
    /// The same distances looked at by the close of a bar (`stop_loss_close`,
    /// `take_profit_close`).
    stop_close: Option<Level>,
    take_close: Option<Level>,
    /// The stop moved while the position is held (`stop_trail`, `stop_breakeven`,
    /// `stop_step`).
    trail: Option<Level>,
    breakeven: Option<Level>,
    step: f64,
    max_bars: Option<usize>,
    /// The entry is a limit order waited for (`entry_limit`), not a fill at the next open.
    limit: Option<LimitRule>,
    /// What makes a position of several lots (docs/spec/qql.md 2.11d).
    lots: Option<LotRules>,
}

/// `add`, `scale_out`, `stop_loss_all`, `take_profit_all` and `max_bars_all` as written.
#[derive(Clone, PartialEq, Debug, Default)]
struct LotRules {
    /// The condition (an index into the programs), the quantity and the most lots held.
    add: Option<(usize, f64, usize)>,
    /// The condition and the quantity of each stage.
    scale_out: Vec<(usize, f64)>,
    stop_all: Option<Level>,
    take_all: Option<Level>,
    max_bars_all: Option<usize>,
}

/// The most stages of a partial close a side has.
pub const MAX_STAGES: usize = 4;

/// `entry_limit` or `entry_stop` as written: where the order is put and how long it waits.
#[derive(Clone, Copy, PartialEq, Debug)]
struct LimitRule {
    from: Quote,
    /// How far from the quote, on the side that is better for the order (0: at the quote).
    /// For a stop order (`stop`) it is the order's price itself.
    offset: Level,
    /// A stop order (`entry_stop`): bought when the price rises to its level, sold when it
    /// falls to it, instead of a limit order's wait for a better price.
    stop: bool,
    beyond: f64,
    bars: usize,
}

/// The quote a limit order's price is counted from: the close of the bar it is decided at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quote {
    Bid,
    Ask,
    Mid,
}

impl Quote {
    fn name(self) -> &'static str {
        match self {
            Quote::Bid => "bid",
            Quote::Ask => "ask",
            Quote::Mid => "mid",
        }
    }
}

/// A limit order to enter by ([`Signals::limit`]). Put at the close of the bar the entry is
/// decided at: a buy at `from`'s close less the share `offset` of it, a sell at that much
/// more. It waits over the next `bars` bars and is taken off after them unfilled. A buy is
/// filled in a bar whose ASK came to the order's price less the share `beyond` of it (a sell:
/// whose BID came to that much more), at the order's price, never a better one.
#[derive(Clone, Copy)]
pub struct Limit<'a> {
    pub from: Quote,
    /// How far from `from`'s close the order is put; for a stop order (`stop`) the price of
    /// the order, read at the bar it is decided at.
    pub offset: Distance<'a>,
    /// A stop order: a buy is filled in a bar whose ASK rose to the price, a sell in a bar
    /// whose BID fell to it, at the price, or at the bar's open when it opens beyond it, and
    /// with `slippage` like a market order. `from` and `beyond` are not read.
    pub stop: bool,
    pub beyond: f64,
    pub bars: usize,
}

impl Rules {
    /// Whether the stop is moved while the position is held.
    fn moves(&self) -> bool {
        self.trail.is_some() || self.breakeven.is_some()
    }

    /// Whether the position may be of several lots (`add`, `scale_out`, the levels of the
    /// whole position).
    fn lotted(&self) -> bool {
        self.lots.is_some()
    }

    /// Whether a level is looked at by the close.
    fn closes(&self) -> bool {
        self.stop_close.is_some() || self.take_close.is_some()
    }
}

pub struct FxTrial {
    pub id: String,
    pub canonical: Value,
    span: Span,
    programs: Vec<BarProgram>,
    /// By [`Side::index`].
    sides: [Option<Rules>; 2],
    /// The share of the price every market fill (an entry, an exit by signal, a stop) loses.
    slippage: f64,
    /// The commission of a fill as a share of its price (`commission_rate`; 0 when not given).
    fee: f64,
    /// The cost of carrying a position over a day as a share of its entry price
    /// (`carry_bps_per_day`; 0 for every asset but a crypto one).
    carry: f64,
    limit: usize,
    newest_first: bool,
    /// The numbers of bars after the entry and after the exit a trade is read again at.
    horizons: Vec<usize>,
    /// The table of the trades asked for (`trade_stats`).
    stats: Option<TradeStats>,
    /// The table's own columns (`trade_stats.columns`), in the order of their names.
    stat_columns: Vec<StatColumn>,
    /// Whether the trades are set beside the candidates' (`expected`).
    expected: bool,
    /// Whether a bar whose range reached the stop and the take-profit both is always the
    /// stop's (`stop_first`), whatever the order inside it was.
    stop_first: bool,
    /// The rules are judged at every minute of a bar still being made, not once the bar has
    /// ended (`intrabar`, docs/spec/qql.md 2.11e): the trial is followed over the minutes.
    intrabar: bool,
    /// The times of day the query trades in (`hours`), outside the rules.
    hours: Option<Hours>,
    /// `until` (UTC microseconds): the data are read as they were then. No minute that begins
    /// at or after it is read, so a position or an order open there is left open, as at the
    /// end of the data.
    until: Option<i64>,
}

impl FxTrial {
    /// Why the calls of this trial cannot be told, when it judges the bar in the making
    /// (`intrabar`): with lots, or with expressions that read every bar since a start (the
    /// cost of a minute would grow with the bars; docs/spec/qql.md 2.11e).
    pub fn intrabar_refusal(&self) -> Option<QqlError> {
        if !self.intrabar {
            return None;
        }
        if self.sides.iter().flatten().any(Rules::lotted) {
            return Some(QqlError::new(
                "QQL_INVALID_QUERY",
                "intrabar（足の途中で判断する）と積み増し・部分決済は、まだ売買の合図に一緒には使えません。fx_trial では使えます",
            ));
        }
        let programs: Vec<&BarProgram> = self.programs.iter().collect();
        qrp_dsl::bars_read_back(&programs).is_none().then(|| {
            QqlError::new(
                "QQL_INVALID_QUERY",
                "intrabar の売買の合図は、始まりから読む関数（ema・wilder_mean・swing_*・max_since など）をまだ使えません（最後の数本だけを読む式は使えます）。fx_trial では使えます",
            )
        })
    }

    /// The programs of its expressions.
    #[cfg(test)]
    pub(crate) fn programs(&self) -> &[BarProgram] {
        &self.programs
    }

    /// `tails` with nothing read from the trial's `until` on.
    fn walled<'a>(&self, tails: &Tails<'a>) -> Tails<'a> {
        Tails {
            until: match (tails.until, self.until) {
                (Some(live), Some(own)) => Some(live.min(own)),
                (live, own) => live.or(own),
            },
            ..*tails
        }
    }
}

/// Whose clock the times of day of [`Hours`] are read on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Zone {
    /// Japan's: nine hours ahead of UTC all year.
    Japan,
    /// `Europe/London`: UTC, and an hour ahead from 01:00 UTC of the last Sunday of March
    /// to 01:00 UTC of the last Sunday of October (the rule since 1996).
    London,
    /// `America/New_York`: five hours behind UTC, and four from 02:00 of its clock on the
    /// second Sunday of March to 02:00 on the first Sunday of November (since 2007; from
    /// 1987 to 2006 the first Sunday of April to the last Sunday of October).
    NewYork,
}

/// The first instant a zone with summer time is read at (1996-01-01 00:00 UTC): the rules
/// of [`Zone`] are those in force from then on.
const ZONE_FROM: i64 = 9_496 * DAY_MICROS;

const HOUR_MICROS: i64 = 3_600_000_000;

/// The day (since 1970-01-01) of the `nth` Sunday of a month (1 is the first), or of its
/// last Sunday (`nth` 0).
fn sunday(year: i32, month: u32, nth: i64) -> i64 {
    let day = |y: i32, m: u32| i64::from(Date::from_ymd(y, m, 1).map_or(0, |d| d.0));
    // 1970-01-01 was a Thursday: day 3 was a Sunday.
    let on_or_after = |d: i64| d + (3 - d).rem_euclid(7);
    if nth == 0 {
        let next = if month == 12 {
            day(year + 1, 1)
        } else {
            day(year, month + 1)
        };
        on_or_after(next - 7)
    } else {
        on_or_after(day(year, month)) + (nth - 1) * 7
    }
}

impl Zone {
    fn name(self) -> &'static str {
        match self {
            Zone::Japan => "Asia/Tokyo",
            Zone::London => "Europe/London",
            Zone::NewYork => "America/New_York",
        }
    }

    /// What the zone's clock is ahead of UTC by in winter, and for a year with summer time
    /// the instants it begins and ends at and what the clock is ahead by between them.
    fn year(self, year: i32) -> (i64, Option<(i64, i64, i64)>) {
        match self {
            Zone::Japan => (JST_MICROS, None),
            Zone::London => (
                0,
                Some((
                    sunday(year, 3, 0) * DAY_MICROS + HOUR_MICROS,
                    sunday(year, 10, 0) * DAY_MICROS + HOUR_MICROS,
                    HOUR_MICROS,
                )),
            ),
            Zone::NewYork => {
                let (from, to) = if year >= 2007 {
                    (sunday(year, 3, 2), sunday(year, 11, 1))
                } else {
                    (sunday(year, 4, 1), sunday(year, 10, 0))
                };
                // 02:00 of the winter clock is 07:00 UTC, of the summer clock 06:00 UTC.
                (
                    -5 * HOUR_MICROS,
                    Some((
                        from * DAY_MICROS + 7 * HOUR_MICROS,
                        to * DAY_MICROS + 6 * HOUR_MICROS,
                        -4 * HOUR_MICROS,
                    )),
                )
            }
        }
    }

    /// The zone's clock over the instants `from` to `to`.
    fn clock(self, from: i64, to: i64) -> Clock {
        let year = |t: i64| Date(t.div_euclid(DAY_MICROS) as i32).ymd().0;
        let winter = self.year(1996).0;
        let changes = (year(from) - 1..=year(to) + 1)
            .filter_map(|y| self.year(y).1)
            .flat_map(|(begins, ends, summer)| [(begins, summer), (ends, winter)])
            .collect();
        Clock { winter, changes }
    }
}

/// A [`Zone`]'s clock over a stretch of time.
struct Clock {
    /// What the clock is ahead of UTC by before the first change.
    winter: i64,
    /// The instants the clock changes at, in order, and what it is ahead by from each.
    changes: Vec<(i64, i64)>,
}

impl Clock {
    /// What the clock is ahead of UTC by at `t` (UTC microseconds).
    fn offset(&self, t: i64) -> i64 {
        match self.changes.partition_point(|(at, _)| *at <= t) {
            0 => self.winter,
            after => self.changes[after - 1].1,
        }
    }

    /// The minute of the day the clock shows at `t`.
    fn minute(&self, t: i64) -> u32 {
        ((t + self.offset(t)).rem_euclid(DAY_MICROS) / 60_000_000) as u32
    }

    /// The last instant at or before `until` the clock shows `minute` at. On the day the
    /// clock changes, a time it shows twice (the hour the summer time ends in) is its
    /// first; one it never shows (the hour skipped when the summer time begins) is read on
    /// the winter clock, an hour later on the summer's.
    fn last(&self, minute: u32, until: i64) -> i64 {
        let of_day = i64::from(minute) * 60_000_000;
        let ahead = self.offset(until);
        let plain = (until + ahead - of_day).div_euclid(DAY_MICROS) * DAY_MICROS + of_day - ahead;
        if self.offset(plain - DAY_MICROS) == ahead {
            // No change of the clock near: the same clock all the way.
            return plain;
        }
        let today = (until + ahead).div_euclid(DAY_MICROS);
        let at = |day: i64| {
            let shown = day * DAY_MICROS + of_day;
            let begins = day * DAY_MICROS - self.offset(day * DAY_MICROS);
            let (early, late) = (self.offset(begins - 1), self.offset(begins + DAY_MICROS));
            // The clocks the day begins and ends with; the one further ahead is the earlier
            // instant.
            let (first, second) = (shown - early.max(late), shown - early.min(late));
            if self.offset(first) == early.max(late) {
                first
            } else if self.offset(second) == early.min(late) {
                second
            } else {
                shown - early
            }
        };
        (today - 2..=today + 1)
            .rev()
            .map(at)
            .find(|t| *t <= until)
            .unwrap_or(plain - 2 * DAY_MICROS)
    }
}

/// The times of day a query trades in, whatever its rules say.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Hours {
    /// Whose clock the times are read on.
    zone: Zone,
    /// Minutes of the day, from (in) and to (out); a pair whose end is before its start goes
    /// over midnight. An entry is taken when the open it fills at is inside one of them.
    /// `None`: at any time.
    entry: Option<Vec<(u32, u32)>>,
    /// The minute of the day a position held is closed at: at the first open at or after it.
    flat: Option<u32>,
}

/// [`Hours`] over a series, by the bar a thing is decided at the close of.
pub struct Marks {
    /// The bar the first cell is of (0: the series' first).
    first: usize,
    /// Whether an entry decided at the bar is taken.
    entry: Vec<bool>,
    /// Whether a position held at the bar's close is closed at the next open.
    flat: Vec<bool>,
}

impl Marks {
    fn entry(&self, bar: usize) -> bool {
        self.entry[bar - self.first]
    }

    fn flat(&self, bar: usize) -> bool {
        self.flat[bar - self.first]
    }
}

impl Hours {
    /// `width`: of a bar. An entry is judged by the time the bar it is decided at ends (when
    /// the order goes out: the next bar's open, but for a bar a gap follows, which nobody
    /// knows at that time); a position held is closed by the next bar's real open, the
    /// series' last bar judged as if the next opened at its end.
    fn marks(&self, open_times: &[i64], width: i64) -> Marks {
        let n = open_times.len();
        let clock = self.zone.clock(
            open_times.first().copied().unwrap_or(0),
            open_times.last().copied().unwrap_or(0) + width,
        );
        let next = |j: usize| {
            open_times
                .get(j + 1)
                .copied()
                .unwrap_or(open_times[j] + width)
        };
        // Whether that time of day is after the bar's open and at or before `until`.
        let flat_by = |j: usize, until: i64| {
            self.flat
                .is_some_and(|minute| clock.last(minute, until) > open_times[j])
        };
        let flat: Vec<bool> = (0..n).map(|j| flat_by(j, next(j))).collect();
        let entry = (0..n)
            .map(|j| {
                let end = open_times[j] + width;
                let minute = clock.minute(end);
                !flat_by(j, end)
                    && self.entry.as_ref().is_none_or(|ranges| {
                        ranges.iter().any(|(from, to)| {
                            if from < to {
                                (*from..*to).contains(&minute)
                            } else {
                                minute >= *from || minute < *to
                            }
                        })
                    })
            })
            .collect();
        Marks {
            first: 0,
            entry,
            flat,
        }
    }

    /// [`Hours::marks`] of the bars `bars` of a series alone (the same cells: a bar's are
    /// told from its own open and the next bar's).
    fn marks_of(&self, open_times: &[i64], bars: std::ops::Range<usize>, width: i64) -> Marks {
        let given = bars.start..(bars.end + 1).min(open_times.len());
        let mut marks = self.marks(&open_times[given], width);
        marks.first = bars.start;
        marks.entry.truncate(bars.len());
        marks.flat.truncate(bars.len());
        marks
    }
}

const HOURS_SHAPE: &str = "hours は {\"entry_jst\": [[\"HH:MM\", \"HH:MM\"], …], \"flat_jst\": \"HH:MM\"} です（どちらか片方でもよい。日本時間。entry_jst: 入りを許す時間帯で、始まりを含み終わりを含まない。終わりが始まりより前なら日をまたぐ。建てる足の始まりの時刻で見る。flat_jst: 持っている建玉を手じまう時刻で、その時刻以後の最初の足の始値で決済する）。現地の時計で書くときは {\"zone\": \"Europe/London\" か \"America/New_York\", \"entry\": 同じ形, \"flat\": \"HH:MM\"} です（夏時間の切り替えはその土地の規則に従います。entry_jst・flat_jst とは一緒に書けません）";

/// `hours` as a query keeps it, or the refusal of a wrong one.
pub(crate) fn hours_written(value: &Value) -> Result<Option<Value>, QqlError> {
    Ok(hours_of(value)?.map(|(_, written)| written))
}

fn hours_of(value: &Value) -> Result<Option<(Hours, Value)>, QqlError> {
    let object = match value {
        Value::Null => return Ok(None),
        Value::Object(object) => object,
        _ => return Err(invalid(HOURS_SHAPE)),
    };
    let zone = match object.get("zone") {
        None => Zone::Japan,
        Some(written) => [Zone::London, Zone::NewYork]
            .into_iter()
            .find(|zone| written.as_str() == Some(zone.name()))
            .ok_or_else(|| invalid(HOURS_SHAPE))?,
    };
    let (entry_key, flat_key) = if zone == Zone::Japan {
        only_keys(object, &["entry_jst", "flat_jst"], "hours")?;
        ("entry_jst", "flat_jst")
    } else {
        only_keys(object, &["zone", "entry", "flat"], "hours")?;
        ("entry", "flat")
    };
    let minute = |v: &Value| v.as_str().and_then(crate::fx::minute_of_day);
    let text = |m: u32| format!("{:02}:{:02}", m / 60, m % 60);
    let mut written = Map::new();
    if zone != Zone::Japan {
        written.insert("zone".into(), json!(zone.name()));
    }
    let entry = match object.get(entry_key) {
        None | Some(Value::Null) => None,
        Some(Value::Array(ranges)) if (1..=8).contains(&ranges.len()) => {
            let ranges = ranges
                .iter()
                .map(|range| match range.as_array().map(Vec::as_slice) {
                    Some([from, to]) => match (minute(from), minute(to)) {
                        (Some(from), Some(to)) if from != to => Ok((from, to)),
                        _ => Err(invalid(HOURS_SHAPE)),
                    },
                    _ => Err(invalid(HOURS_SHAPE)),
                })
                .collect::<Result<Vec<_>, _>>()?;
            written.insert(
                entry_key.into(),
                json!(
                    ranges
                        .iter()
                        .map(|(a, b)| [text(*a), text(*b)])
                        .collect::<Vec<_>>()
                ),
            );
            Some(ranges)
        }
        _ => return Err(invalid(HOURS_SHAPE)),
    };
    let flat = match object.get(flat_key) {
        None | Some(Value::Null) => None,
        Some(v) => {
            let at = minute(v).ok_or_else(|| invalid(HOURS_SHAPE))?;
            written.insert(flat_key.into(), json!(text(at)));
            Some(at)
        }
    };
    if entry.is_none() && flat.is_none() {
        return Err(invalid(HOURS_SHAPE));
    }
    Ok(Some((Hours { zone, entry, flat }, Value::Object(written))))
}

impl FxTrial {
    /// The pairs the expressions read by name (`eurusd.close`), in the order of
    /// [`qrp_data::FX_PAIRS`]; the pair traded is among them when it is read by its name.
    pub fn pairs_read(&self) -> Vec<&'static str> {
        crate::fx_search::pairs_read(&self.programs.iter().collect::<Vec<_>>())
    }

    /// The currency pair traded (a name of [`qrp_data::FX_PAIRS`]).
    pub fn pair(&self) -> &'static str {
        self.span.pair
    }

    /// Whether everything the trial reads of the Data Plane is the 1-minute bars of its pair
    /// (and of the pairs its expressions name) and Japan's calendar: the bars are the GMOコイン
    /// ones, and no expression reads a policy rate, a swap or a report of the CFTC. The
    /// trial's own rules are not in this: they are the query.
    pub fn reads_bars_and_calendar_only(&self) -> bool {
        matches!(self.span.source, Source::Gmo)
            && !self.programs.iter().any(|program| {
                program.reads_rates() || program.reads_swaps() || program.reads_cot()
            })
    }

    /// The name of the frame of the bars followed.
    pub fn frame(&self) -> &'static str {
        self.span.frame.name()
    }
}

/// The columns of a trade a `trade_stats` table reads besides the built-in figures, and
/// whether each is a condition (shown as true or false). `side` and `reason` are shown by
/// their names when they are group keys.
const STAT_COLUMNS: [(&str, bool); 18] = [
    ("side", false),
    ("reason", false),
    ("pips", false),
    ("bars", false),
    ("best_pips", false),
    ("best_bar", false),
    ("worst_pips", false),
    ("worst_bar", false),
    ("entry_spread_pips", false),
    ("exit_spread_pips", false),
    ("entry_hour", false),
    ("exit_hour", false),
    ("entry_weekday", false),
    ("win", true),
    ("stop_and_take_in_one_bar", true),
    ("captured", false),
    ("waited_bars", false),
    ("decided_spread_pips", false),
];

/// The most `trade_stats.columns` of a query.
const MAX_STAT_COLUMNS: usize = 8;

/// A column of `trade_stats.columns`: its program among the trial's, and whether it is a
/// condition.
#[derive(Clone, Copy, Debug)]
struct StatColumn {
    program: usize,
    condition: bool,
}

/// The most `horizons` of a query.
const MAX_HORIZONS: usize = 4;

/// The names of the columns of the horizon of `n` bars, in the order of [`Later`]'s values.
fn horizon_names(n: usize) -> [String; 4] {
    [
        format!("after_entry_{n}_pips"),
        format!("after_entry_{n}_best_pips"),
        format!("after_entry_{n}_worst_pips"),
        format!("after_exit_{n}_pips"),
    ]
}

/// Every column of a trade a table reads: [`STAT_COLUMNS`], then the horizons'.
fn stat_names(horizons: &[usize]) -> Vec<String> {
    STAT_COLUMNS
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .chain(horizons.iter().flat_map(|n| horizon_names(*n)))
        .collect()
}

/// Checks `horizons`: one to four numbers of bars, ascending.
fn horizons_of(value: &Value) -> Result<Vec<usize>, QqlError> {
    let refusal = || {
        invalid(format!(
            "horizons は足の数の配列です（1〜{MAX_BARS}の整数を小さい順に1〜{MAX_HORIZONS}個。建ててから・決済してからその本数の時点の損益を出します）"
        ))
    };
    let Value::Array(items) = value else {
        return if value.is_null() {
            Ok(Vec::new())
        } else {
            Err(refusal())
        };
    };
    let horizons: Vec<usize> = items
        .iter()
        .filter_map(Value::as_u64)
        .filter(|n| (1..=MAX_BARS as u64).contains(n))
        .map(|n| n as usize)
        .collect();
    if horizons.len() != items.len()
        || horizons.is_empty()
        || horizons.len() > MAX_HORIZONS
        || horizons.windows(2).any(|w| w[0] >= w[1])
    {
        return Err(refusal());
    }
    Ok(horizons)
}

/// Checks `trade_stats` (the same form as an `instruments` query's, docs/spec/qql.md §2.8,
/// over the columns of [`STAT_COLUMNS`]).
///
/// `columns` (`{name: expression}`) are the query's own: an expression of the bars (it may
/// read the `let` names), read at the bar a trade's entry was decided at. Their programs are
/// added to `programs`.
fn stats_of(
    value: &Value,
    horizons: &[usize],
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<Option<(TradeStats, Vec<StatColumn>, Value)>, QqlError> {
    if value.is_null() {
        return Ok(None);
    }
    let mut names = stat_names(horizons);
    let mut columns = Vec::new();
    let mut written = Map::new();
    match value.get("columns") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) if map.len() <= MAX_STAT_COLUMNS => {
            for (name, text) in map {
                let at = format!("trade_stats.columns の `{name}`");
                if let Some(refusal) = name_refusal("trade_stats.columns", name) {
                    return Err(refusal);
                }
                if names.contains(name)
                    || [
                        "instrument_id",
                        "buy_year",
                        "buy_month",
                        "return",
                        "sessions",
                        "max_drawdown",
                        "max_runup",
                        "max_close_drawdown",
                    ]
                    .contains(&name.as_str())
                {
                    return Err(invalid(format!("{at} は、すでにある列の名前と重なります")));
                }
                let Some(text) = text.as_str().map(str::trim).filter(|t| !t.is_empty()) else {
                    return Err(invalid(format!("{at} は式の文字列です")));
                };
                crate::expr::reject_lookahead::<()>(text, &at, &BTreeMap::new())?;
                let (program, condition) = expanded.program(&at, text, None)?;
                programs.push(program);
                columns.push(StatColumn {
                    program: programs.len() - 1,
                    condition,
                });
                written.insert(name.clone(), json!(text));
                names.push(name.clone());
            }
        }
        Some(_) => {
            return Err(invalid(format!(
                "trade_stats の columns は {{名前: 式}} のオブジェクトです（{MAX_STAT_COLUMNS}個まで。式は建てる判断をした足で読みます）"
            )));
        }
    }
    let listed = || names.join("・");
    for name in value["agg"].as_object().into_iter().flat_map(|m| m.keys()) {
        if name == "side" || name == "reason" {
            return Err(invalid(format!(
                "trade_stats の agg の名前 `{name}` は列の名前と重なります"
            )));
        }
    }
    trade_stats::parse(value, &names)
        .map(|stats| {
            let mut canonical = stats.canonical().clone();
            // Only when given, so that the id of a table without columns stays what it was.
            if !written.is_empty() {
                canonical["columns"] = Value::Object(written);
            }
            Some((stats, columns, canonical))
        })
        .map_err(|mut refusal| {
            refusal.message = format!(
                "{}（fx_trial で読める列: {}。instrument_id は通貨ペア、buy_year・buy_month は建てた足の日本時間の年・月、sessions は持った足の数）",
                refusal.message,
                listed()
            );
            refusal
        })
}

/// Why a position was closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    Stop,
    Take,
    Exit,
    MaxBars,
    /// The close of a bar was at or beyond the stop looked at by the close.
    StopClose,
    /// The same of the take-profit.
    TakeClose,
    /// The time of day the query closes what is held at (`hours.flat_jst`).
    Time,
    /// A trade of several lots: the last leg was a partial close (`scale_out`), the stop or
    /// the take-profit of the whole position (from the average entry), or its most bars
    /// (docs/spec/qql.md 2.11d).
    ScaleOut,
    StopAll,
    TakeAll,
    MaxBarsAll,
}

impl Reason {
    /// The reasons only a trade of several lots has (`ALL`'s last four).
    const OF_LOTS: [Reason; 4] = [
        Reason::ScaleOut,
        Reason::StopAll,
        Reason::TakeAll,
        Reason::MaxBarsAll,
    ];
    const COUNT: usize = 11;

    const ALL: [Reason; Reason::COUNT] = [
        Reason::Stop,
        Reason::Take,
        Reason::Exit,
        Reason::MaxBars,
        Reason::StopClose,
        Reason::TakeClose,
        Reason::Time,
        Reason::ScaleOut,
        Reason::StopAll,
        Reason::TakeAll,
        Reason::MaxBarsAll,
    ];

    fn code(self) -> &'static str {
        match self {
            Reason::Stop => "STOP",
            Reason::Take => "TAKE",
            Reason::Exit => "EXIT",
            Reason::MaxBars => "MAX_BARS",
            Reason::StopClose => "STOP_CLOSE",
            Reason::TakeClose => "TAKE_CLOSE",
            Reason::Time => "TIME",
            Reason::ScaleOut => "SCALE_OUT",
            Reason::StopAll => "STOP_ALL",
            Reason::TakeAll => "TAKE_ALL",
            Reason::MaxBarsAll => "MAX_BARS_ALL",
        }
    }
}

/// A closed position. The bars are indices into the series.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Trade {
    pub side: Side,
    /// The bar the entry was filled at the open of.
    pub entry_bar: usize,
    pub entry_price: f64,
    /// The bar the exit was filled in (at its open for a signal, inside it for a stop or a
    /// take-profit).
    pub exit_bar: usize,
    pub exit_price: f64,
    pub reason: Reason,
    /// The prices the stop and the take-profit stood at, when the side has them.
    pub stop: Option<f64>,
    pub take: Option<f64>,
    /// When the range of the exit's bar reached the stop and the take-profit both (the bar
    /// did not open beyond either): what told which was reached first.
    pub order: Option<Basis>,
    /// Whether the stop was moved while the position was held (`stop` is where it stood
    /// last).
    pub moved: bool,
    /// The commission of a fill, as a share of its price (`commission_rate`): paid at the
    /// entry and at the exit, whatever closed it.
    pub fee: f64,
    /// What holding the position cost, as a share of the entry price: the rate of a day
    /// (`carry_bps_per_day`) for every 6:00 of Japan it was held over ([`days_carried`]).
    /// 0 without the rate.
    pub carry: f64,
    /// Whether the entry was a limit order's fill (at its price, no slippage).
    pub by_limit: bool,
    /// The bar the entry was decided at the close of: the one before `entry_bar` for a fill
    /// at the next open, the bar a limit order was put at (it may have waited over bars
    /// since). `None`: before the first bar read.
    pub decided_bar: Option<usize>,
    /// What the trade was made of (docs/spec/qql.md 2.11d): the closing fills (legs), the
    /// lots entered, the most held at once (multiples of the first entry). A trade of one lot
    /// closed whole: 1, 1, 1.
    pub legs: u32,
    pub lots: u32,
    pub max_qty: f64,
}

/// What told which of a stop and a take-profit was reached first inside a bar whose range
/// reached both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Basis {
    /// The 1-minute bars inside the bar: the first minute that reached one of them.
    Minutes,
    /// The times the minute's high and low were made at ([`HighLowTimes`]), for the minute
    /// that reached both.
    HighLowTime,
    /// The body of the bar (of the minute that reached both, when the minutes are read): a
    /// bar that closed above its open made its low first, one that closed below its high.
    Body,
    /// Nothing told (the open and the close are the same, or the order is not read): the
    /// stop.
    StopFirst,
}

impl Basis {
    pub const ALL: [Basis; 4] = [
        Basis::Minutes,
        Basis::HighLowTime,
        Basis::Body,
        Basis::StopFirst,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Basis::Minutes => "minutes",
            Basis::HighLowTime => "hl_time",
            Basis::Body => "body",
            Basis::StopFirst => "stop_first",
        }
    }
}

/// The times the highs and lows of a 1-minute bar were made at, as the live rates showed
/// them (docs/spec/qql.md §2.9e, `fx/live_hl/`): milliseconds from the minute's beginning of
/// the BID's high, the BID's low, the ASK's high and the ASK's low, and whether each is the
/// source's own high or low (a time of a rate that was not is not read).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HighLowTimes {
    pub ms: [u32; 4],
    pub sure: [bool; 4],
}

impl HighLowTimes {
    /// Whether the high of the quotes `side` leaves at came before their low; `None` when
    /// one of the two times is not sure, or they are the same.
    fn high_first(&self, side: Side) -> Option<bool> {
        let (high, low) = match side {
            Side::Long => (0, 1),
            Side::Short => (2, 3),
        };
        (self.sure[high] && self.sure[low] && self.ms[high] != self.ms[low])
            .then(|| self.ms[high] < self.ms[low])
    }
}

/// The times of the minute that begins at an instant (UTC microseconds), when they are kept.
pub type Times<'a> = &'a (dyn Fn(i64) -> Option<HighLowTimes> + Sync);

/// A 1-minute bar inside a bar: the quotes a side leaves at (open, high, low, close), and
/// whether its high came before its low, when that is known.
pub type Minute = ([f64; 4], Option<bool>);

/// The minutes inside the bar of an index, in time order (the bar itself when it is one
/// minute); empty when they are not read.
pub type Inside<'a> = &'a dyn Fn(usize, Side) -> Vec<Minute>;

/// Which of the stop and the take-profit of a position of `side` was reached first inside a
/// bar (`bar`: the side's open, high, low, close) whose range reached both and that did not
/// open beyond either. By the minutes inside it: the first that reached one of them (one
/// that opens beyond a level reached that one). A minute that reached both: by the times its
/// high and low were made at when they are known, else by its body (so the bar, when there
/// are no minutes); and the stop when the body is nothing.
fn first_reached(
    side: Side,
    stop: f64,
    take: f64,
    bar: [f64; 4],
    minutes: &[Minute],
) -> (Reason, Basis) {
    let sign = match side {
        Side::Long => 1.0,
        Side::Short => -1.0,
    };
    let reaches_stop = |price: f64| (stop - price) * sign >= 0.0;
    let reaches_take = |price: f64| (price - take) * sign >= 0.0;
    // The low came first in a bar that closed above its open: a long's stop, a short's
    // take-profit.
    let by_body = |[open, _, _, close]: [f64; 4]| {
        if close == open {
            (Reason::Stop, Basis::StopFirst)
        } else if (close > open) == (side == Side::Long) {
            (Reason::Stop, Basis::Body)
        } else {
            (Reason::Take, Basis::Body)
        }
    };
    // The high came first: a long's take-profit, a short's stop.
    let by_times = |high_first: bool| {
        if high_first == (side == Side::Long) {
            (Reason::Take, Basis::HighLowTime)
        } else {
            (Reason::Stop, Basis::HighLowTime)
        }
    };
    for (minute, high_first) in minutes {
        let [open, high, low, _] = *minute;
        let (adverse, favourable) = match side {
            Side::Long => (low, high),
            Side::Short => (high, low),
        };
        if reaches_stop(open) {
            return (Reason::Stop, Basis::Minutes);
        }
        if reaches_take(open) {
            return (Reason::Take, Basis::Minutes);
        }
        match (reaches_stop(adverse), reaches_take(favourable)) {
            (true, true) => return high_first.map_or_else(|| by_body(*minute), by_times),
            (true, false) => return (Reason::Stop, Basis::Minutes),
            (false, true) => return (Reason::Take, Basis::Minutes),
            (false, false) => {}
        }
    }
    by_body(bar)
}

impl Trade {
    /// The return on the entry price: what a long gained, or a short (sold first).
    pub fn outcome(&self) -> f64 {
        let moved = match self.side {
            Side::Long => self.exit_price / self.entry_price - 1.0,
            Side::Short => 1.0 - self.exit_price / self.entry_price,
        };
        if self.fee == 0.0 && self.carry == 0.0 {
            return moved;
        }
        if self.carry == 0.0 {
            return moved - self.commission() / self.entry_price;
        }
        moved - self.commission() / self.entry_price - self.carry
    }

    /// The commission of the two fills, as a difference of the price.
    fn commission(&self) -> f64 {
        self.fee * (self.entry_price + self.exit_price)
    }

    /// What the trade paid, as a difference of the price: half the spread (ASK less BID) at
    /// the open of the bar it was entered at, half the spread at the open of the bar it was
    /// closed in, and what `slippage` (a share of the price) moved its fills by: the entry
    /// and every exit but a take-profit reached (a limit, filled at its price). The spread at
    /// the instant of an exit inside a bar is not known: the bar's first is taken.
    pub fn paid(&self, bars: FxBarsRef<'_>, slippage: f64) -> f64 {
        self.paid_at(bars.into(), slippage)
    }

    /// [`Trade::paid`], of bars read by their place.
    fn paid_at(&self, bars: Placed<'_>, slippage: f64) -> f64 {
        let half = |bar: usize| (bars.ask[0][bar] - bars.bid[0][bar]) / 2.0;
        // A fill moved against the trade by the share `slippage` of the price before it.
        let moved = |filled: f64, up: bool| {
            if up {
                filled - filled / (1.0 + slippage)
            } else {
                filled / (1.0 - slippage) - filled
            }
        };
        let long = self.side == Side::Long;
        let exit = if self.reason == Reason::Take {
            0.0
        } else {
            moved(self.exit_price, !long)
        };
        let entry = if self.by_limit {
            0.0
        } else {
            moved(self.entry_price, long)
        };
        let spread_and_slippage = half(self.entry_bar) + half(self.exit_bar) + entry + exit;
        if self.fee == 0.0 && self.carry == 0.0 {
            return spread_and_slippage;
        }
        if self.carry == 0.0 {
            return spread_and_slippage + self.commission();
        }
        spread_and_slippage + self.commission() + self.carry * self.entry_price
    }

    /// The same gain as a difference of the price, in pips of `pip` each.
    pub fn pips(&self, pip: f64) -> f64 {
        let moved = match self.side {
            Side::Long => (self.exit_price - self.entry_price) / pip,
            Side::Short => (self.entry_price - self.exit_price) / pip,
        };
        if self.fee == 0.0 && self.carry == 0.0 {
            return moved;
        }
        if self.carry == 0.0 {
            return moved - self.commission() / pip;
        }
        moved - self.commission() / pip - self.carry * self.entry_price / pip
    }
}

/// The times a position held from `from` to `to` (UTC microseconds) was held over 6:00 of
/// Japan (21:00 UTC), the instant the cost of carrying a leveraged crypto position is
/// charged at: every 6:00 after `from`, up to `to` itself.
pub(crate) fn days_carried(from: i64, to: i64) -> i64 {
    const SIX_JST: i64 = 21 * 60 * 60_000_000;
    (to - SIX_JST).div_euclid(DAY_MICROS) - (from - SIX_JST).div_euclid(DAY_MICROS)
}

/// A position still open after the last bar.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Open {
    pub side: Side,
    pub entry_bar: usize,
    pub entry_price: f64,
    /// The prices the position leaves at once a rate reaches them, as it stands after the
    /// last bar.
    pub stop: Option<f64>,
    pub take: Option<f64>,
}

/// A distance per bar: the same everywhere, or a column.
#[derive(Clone, Copy)]
pub enum Distance<'a> {
    Fixed(f64),
    Column(&'a [f64]),
}

impl Distance<'_> {
    fn at(&self, i: usize) -> f64 {
        match self {
            Distance::Fixed(v) => *v,
            Distance::Column(c) => c[i],
        }
    }
}

/// One side's signals over the series: a condition is 1, 0 or NaN (unknown) per bar.
#[derive(Clone, Copy)]
pub struct Signals<'a> {
    pub entry: &'a [f64],
    pub exit: Option<&'a [f64]>,
    /// The entry and the exit as the signs of the means they cross ([`qrp_dsl::PackedColumn`]): then `entry` and
    /// `exit` above are empty and are not read, [`Signals::entry_at`] and [`Signals::exit_at`] tell the cells.
    pub packed: Option<PackedSignals<'a>>,
    pub stop: Option<Distance<'a>>,
    pub take: Option<Distance<'a>>,
    /// Distances looked at by the close of each bar held: when the close (of the side the
    /// position leaves at) is at or beyond one, the position leaves at the next bar's open.
    pub stop_close: Option<Distance<'a>>,
    pub take_close: Option<Distance<'a>>,
    /// The stop moved at the close of each bar held, towards the price only, and in force
    /// from the next bar. `trail`: to that distance (read at the bar) from the close.
    /// `breakeven`: to the entry price, once the close is that distance (read where the
    /// entry was decided) beyond it. `step`: a move smaller than this share of the entry
    /// price is not made.
    pub trail: Option<Distance<'a>>,
    pub breakeven: Option<Distance<'a>>,
    pub step: f64,
    pub max_bars: Option<usize>,
    /// The entry is a limit order's fill instead of the next bar's open.
    pub limit: Option<Limit<'a>>,
    /// The rules of a position of several lots.
    pub lots: Option<LotSignals<'a>>,
    /// The group each bar is of (the bar of the longer frame a minute is made into, for
    /// `intrabar`): an entry is decided once in a group, at the first bar that lights it, and
    /// a trade that ends in the group does not enter again in it.
    pub once: Option<&'a [u32]>,
    /// The group the side's last entry or exit was decided in, when the bars are followed on
    /// from a record (`once` only): no entry is decided again in it.
    pub once_from: Option<u32>,
}

/// The entry and the exit of a side left as signs ([`Signals::packed`]).
#[derive(Clone, Copy)]
pub struct PackedSignals<'a> {
    pub entry: qrp_dsl::PackedColumn<'a>,
    pub exit: Option<qrp_dsl::PackedColumn<'a>>,
}

impl Signals<'_> {
    /// The entry condition at the `i`-th bar of the columns. `PACK`: some side of the run is left as signs
    /// (decided once for the run, so that a run of columns looks no further than the columns).
    #[inline(always)]
    fn entry_at<const PACK: bool>(&self, i: usize) -> f64 {
        match &self.packed {
            Some(packed) if PACK => packed.entry.at(i),
            _ => self.entry[i],
        }
    }

    /// The exit condition at the `i`-th bar of the columns, when the side has one.
    #[inline(always)]
    fn exit_at<const PACK: bool>(&self, i: usize) -> Option<f64> {
        match &self.packed {
            Some(packed) if PACK => packed.exit.map(|exit| exit.at(i)),
            _ => self.exit.map(|exit| exit[i]),
        }
    }
}

/// What a side's position of several lots is made by (docs/spec/qql.md 2.11d).
#[derive(Clone, Copy)]
pub struct LotSignals<'a> {
    /// `add`: the condition, the quantity (multiples of the first entry) and the most lots
    /// held at once.
    pub add: Option<(&'a [f64], f64, usize)>,
    /// `scale_out`: the condition and the quantity of each stage; a stage fires once in a trade.
    pub scale_out: [Option<(&'a [f64], f64)>; MAX_STAGES],
    /// The stop and the take-profit of the whole position (a share of the average entry
    /// price, read where the first lot was decided), and its most bars.
    pub stop_all: Option<Distance<'a>>,
    pub take_all: Option<Distance<'a>>,
    pub max_bars_all: Option<usize>,
}

/// What a simulation counted besides its trades.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Counts {
    /// Bars of the period the position was flat at the close of (where an entry is decided).
    pub flat_bars: u64,
    /// Flat bars where a side's entry condition was unknown.
    pub unknown_entries: u64,
    /// Flat bars where both sides' entries were true: no entry.
    pub conflicts: u64,
    /// Entries not taken because the stop or the take-profit distance was unknown or not
    /// above 0 at that bar.
    pub unknown_levels: u64,
    /// Bars a position was held over whose exit condition was unknown (it stays held).
    pub unknown_exits: u64,
    /// Entries decided on the series' last bar (no next bar to fill at).
    pub unfilled: u64,
    /// Entries not taken because the open they would fill at is outside the query's hours.
    pub outside_hours: u64,
    /// Limit orders put to enter by, and those of them taken off unfilled: after their bars,
    /// or at a bar that begins outside the query's hours.
    pub limit_orders: u64,
    pub limit_unfilled: u64,
    /// The same of stop orders (`entry_stop`).
    pub stop_orders: u64,
    pub stop_unfilled: u64,
    /// What the series' last bar decided that waits for the next bar's open: an entry, or
    /// the exit of the position held.
    pub pending: Option<Pending>,
}

/// A decision of the last bar, to be filled at the open of the bar after it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pending {
    Entry(Side),
    /// The close of everything held.
    Exit(Side, Reason),
    /// A lot added (its quantity, a multiple of the first entry).
    Add(Side, f64),
    /// A close that leaves something held: its reason and quantity.
    Part(Side, Reason, f64),
    /// The close of everything held (its side and reason) and, at the same open, an entry the
    /// other way (its side): the position turned over (docs/spec/qql.md 2.11, rule 4b).
    Reverse(Side, Reason, Side),
}

struct Position {
    side: Side,
    entry_bar: usize,
    entry_price: f64,
    stop: Option<f64>,
    take: Option<f64>,
    stop_close: Option<f64>,
    take_close: Option<f64>,
    /// The price the close reaches for the stop to move to the entry price.
    breakeven: Option<f64>,
    /// Whether the stop has been moved.
    moved: bool,
    by_limit: bool,
    /// [`Trade::decided_bar`].
    decided: Option<usize>,
    /// The most bars the position is held for.
    max_bars: Option<usize>,
    /// The stop and the take-profit of the whole position, as shares of the average entry.
    stop_all: Option<f64>,
    take_all: Option<f64>,
}

impl Position {
    /// The position as the book of a trade of one lot of 1.
    fn into_book(self) -> Book {
        self.into_book_in(Spare::default())
    }

    /// The same, in the lists of the trade before.
    fn into_book_in(self, spare: Spare) -> Book {
        Book::open_in(self.side, self.lot(), self.stop_all, self.take_all, spare)
    }

    /// The position as a lot of 1.
    fn lot(&self) -> Lot {
        Lot {
            id: 0,
            qty: 1.0,
            entered: 1.0,
            entry_bar: self.entry_bar,
            entry_price: self.entry_price,
            stop: self.stop,
            take: self.take,
            stop_close: self.stop_close,
            take_close: self.take_close,
            breakeven: self.breakeven,
            moved: self.moved,
            max_bars: self.max_bars,
            by_limit: self.by_limit,
            decided: self.decided,
        }
    }
}

impl Reason {
    fn of_leg(reason: LegReason) -> Reason {
        match reason {
            LegReason::Stop => Reason::Stop,
            LegReason::Take => Reason::Take,
            LegReason::StopClose => Reason::StopClose,
            LegReason::TakeClose => Reason::TakeClose,
            LegReason::Exit => Reason::Exit,
            LegReason::MaxBars => Reason::MaxBars,
            LegReason::Time => Reason::Time,
            LegReason::MaxBarsAll => Reason::MaxBarsAll,
            LegReason::ScaleOut => Reason::ScaleOut,
            LegReason::StopAll => Reason::StopAll,
            LegReason::TakeAll => Reason::TakeAll,
        }
    }
}

impl Trade {
    /// The trade of a series. One leg: what the position of one lot gave. Several: the
    /// numbers the trade is read by are those of the whole, as if it were one position that
    /// entered at the average entry price (by what was entered) and left at the price that
    /// gives the whole's return before the costs: `entry_price` is that average and
    /// `exit_price` that price, `fee` the rate that makes the commission the sum of the legs',
    /// `carry` the legs' sum over what was entered. The bars are the first lot's entry to the
    /// last leg's exit, the reason and the levels those of the last leg.
    fn of_series(series: &Series) -> Trade {
        let counts = (series.legs.len() as u32, series.lots as u32, series.max_qty);
        let [leg] = series.legs.as_slice() else {
            return Trade::of_legs(series);
        };
        Trade {
            side: series.side,
            entry_bar: leg.entry_bar,
            entry_price: leg.entry_price,
            exit_bar: leg.exit_bar,
            exit_price: leg.exit_price,
            reason: Reason::of_leg(leg.reason),
            stop: leg.stop,
            take: leg.take,
            order: leg.order,
            moved: leg.moved,
            fee: leg.fee,
            carry: leg.carry,
            by_limit: series.by_limit,
            decided_bar: series.decided,
            legs: counts.0,
            lots: counts.1,
            max_qty: counts.2,
        }
    }

    fn of_legs(series: &Series) -> Trade {
        let sign = match series.side {
            Side::Long => 1.0,
            Side::Short => -1.0,
        };
        // Money, not returns, is added up: a leg's gain, its commission and its holding cost
        // in price units over the quantity it closed. The trade's returns are those sums over
        // what was put in (quantity × entry price), so a win is a trade that won money, and
        // the exit price shown is the quantity-weighted average of the prices left at.
        let entered = series.entered;
        let (mut price_in, mut gain, mut commission, mut carry) = (0.0, 0.0, 0.0, 0.0);
        for leg in &series.legs {
            price_in += leg.qty * leg.entry_price;
            gain += leg.qty * sign * (leg.exit_price - leg.entry_price);
            commission += leg.qty * leg.fee * (leg.entry_price + leg.exit_price);
            carry += leg.qty * leg.carry * leg.entry_price;
        }
        let entry_price = price_in / entered;
        let (gross, commission, carry) = (gain / price_in, commission / price_in, carry / price_in);
        let exit_price = entry_price * (1.0 + sign * gross);
        let last = series.legs.last().expect("a leg");
        Trade {
            side: series.side,
            entry_bar: series
                .legs
                .iter()
                .map(|l| l.entry_bar)
                .min()
                .expect("a leg"),
            entry_price,
            exit_bar: last.exit_bar,
            exit_price,
            reason: Reason::of_leg(last.reason),
            stop: last.stop,
            take: last.take,
            order: last.order,
            moved: series.legs.iter().any(|l| l.moved),
            // The rate whose commission on the average entry and the price left at is the legs'.
            fee: commission * entry_price / (entry_price + exit_price),
            carry,
            by_limit: series.by_limit,
            decided_bar: series.decided,
            legs: series.legs.len() as u32,
            lots: series.lots as u32,
            max_qty: series.max_qty,
        }
    }
}

/// A limit order waiting to be filled, with what the position it becomes is given.
struct Order {
    side: Side,
    /// A stop order (`entry_stop`), not a limit order.
    stop: bool,
    price: f64,
    /// The price the quote comes to for the order to be filled.
    reach: f64,
    /// The bars it still waits over.
    left: usize,
    /// The bar it was decided at the close of.
    decided: usize,
    /// The distances of the stop, the take-profit, those by the close and the breakeven.
    levels: [Option<f64>; 7],
}

/// Runs the rules over `bars`: entries are decided on the bars `decide` (a range of indices),
/// and a position opened there is followed to its end, past the range if need be.
pub fn simulate(
    bars: &FxBars,
    sides: [Option<Signals<'_>>; 2],
    slippage: f64,
    decide: std::ops::Range<usize>,
) -> (Vec<Trade>, Option<Open>, Counts) {
    simulate_from(
        bars.as_ref(),
        sides,
        (slippage, 0.0, 0.0),
        decide,
        None,
        Some(&|_, _| Vec::new()),
        None,
    )
}

/// [`simulate`] that begins with the position `held` (flat when `None`) at `decide.start`.
/// `inside`: the minutes inside a bar, read when its range reached a stop and a take-profit
/// both ([`first_reached`]); `None`: the stop is taken then, whatever the order was. `fee`: the
/// commission of a fill as a share of its price, which the trades carry ([`Trade::fee`]).
fn simulate_from(
    bars: FxBarsRef<'_>,
    sides: [Option<Signals<'_>>; 2],
    costs: (f64, f64, f64),
    decide: std::ops::Range<usize>,
    held: Option<Position>,
    inside: Option<Inside<'_>>,
    marks: Option<&Marks>,
) -> (Vec<Trade>, Option<Open>, Counts) {
    let mut follow = Follow::from(decide.start, held);
    follow.over(
        bars.into(),
        (sides, 0),
        costs,
        (decide.end, bars.len()),
        inside,
        marks,
    );
    follow.end()
}

/// The legs of `trade` (the fills that closed its lots, in the order they were made), by
/// following its decision again from a flat position, where the rules read the same columns:
/// `None` when the replay does not come to the trade it replays (it is then not shown).
fn legs_of(
    over: &Bars<'_>,
    n: usize,
    sides: [Option<Signals<'_>>; 2],
    costs: (f64, f64, f64),
    trade: &Trade,
    inside: Option<Inside<'_>>,
    marks: Option<&Marks>,
) -> Option<Vec<crate::fx_book::Leg>> {
    let decided = trade.decided_bar.unwrap_or(trade.entry_bar.checked_sub(1)?);
    let mut follow = Follow::from(decided, None);
    follow.record = Some(Vec::new());
    // A run of the series at a time, its bars at hand where they are (as the trades were made).
    while follow.at < n && !follow.done(decided + 1) {
        let run_end = match over {
            Bars::Where(runs) => runs.run_of(follow.at).0,
            _ => n,
        };
        let near = over.near(follow.at);
        follow.over(
            near,
            (sides, 0),
            costs,
            (decided + 1, run_end),
            inside,
            marks,
        );
    }
    let first = follow.trades.first()?;
    let same = first.entry_bar == trade.entry_bar
        && first.exit_bar == trade.exit_bar
        && first.legs == trade.legs;
    let mut record = follow.record?;
    same.then(|| record.swap_remove(0).legs)
}

/// A column of a series read by the place of a bar in the series: the cells of the bars at
/// hand (`near`, the first of them bar `base`'s) where they are, and any other bar's from
/// the runs the series is held in (`far`, run `r` beginning at bar `starts[r]`), where
/// those are. A series held whole is all at hand.
#[derive(Clone, Copy)]
struct Cells<'a, T> {
    near: &'a [T],
    base: usize,
    far: &'a [&'a [T]],
    starts: &'a [usize],
}

impl<'a, T> Cells<'a, T> {
    fn whole(cells: &'a [T]) -> Cells<'a, T> {
        Cells {
            near: cells,
            base: 0,
            far: &[],
            starts: &[],
        }
    }

    /// The cells from `bar` on that lie together in one piece of memory, up to `end` (not
    /// past it): the same cells as `self[bar]`, `self[bar + 1]`, … read one by one, at least
    /// one when `bar < end`. A run ends where the next one begins, so a longer stretch is
    /// read piece by piece.
    #[inline]
    fn piece(&self, bar: usize, end: usize) -> &'a [T] {
        if let Some(at) = bar.checked_sub(self.base)
            && at < self.near.len()
        {
            return &self.near[at..(end - self.base).min(self.near.len())];
        }
        let run = self.starts.partition_point(|start| *start <= bar) - 1;
        let (start, cells) = (self.starts[run], self.far[run]);
        &cells[bar - start..(end - start).min(cells.len())]
    }

    /// A bar that is not at hand: few are read (the bar after the last at hand, the bar a
    /// position was entered at long before).
    #[cold]
    fn away(&self, bar: usize) -> &T {
        let run = self.starts.partition_point(|start| *start <= bar) - 1;
        &self.far[run][bar - self.starts[run]]
    }
}

impl<T> std::ops::Index<usize> for Cells<'_, T> {
    type Output = T;

    #[inline]
    fn index(&self, bar: usize) -> &T {
        match bar.checked_sub(self.base).and_then(|at| self.near.get(at)) {
            Some(cell) => cell,
            None => self.away(bar),
        }
    }
}

/// The bars of a series ([`FxBarsRef`]) read by their place in it, whether the series is
/// held whole or only some of its bars are at hand ([`Cells`]).
#[derive(Clone, Copy)]
struct Placed<'a> {
    open_times: Cells<'a, i64>,
    bid: [Cells<'a, f64>; 4],
    ask: [Cells<'a, f64>; 4],
    /// The bars of the series.
    bars: usize,
}

impl Placed<'_> {
    fn len(&self) -> usize {
        self.bars
    }
}

impl<'a> From<FxBarsRef<'a>> for Placed<'a> {
    fn from(bars: FxBarsRef<'a>) -> Placed<'a> {
        Placed {
            open_times: Cells::whole(bars.open_times),
            bid: bars.bid.map(Cells::whole),
            ask: bars.ask.map(Cells::whole),
            bars: bars.len(),
        }
    }
}

/// The bars of a pair where the view holds them, not copied: a run is the pair's rows of
/// one file of the Data Plane (1-minute bars) or its bars in one file of the bars made
/// ahead (5-minute, 15-minute and hourly bars, [`View::fx_bars_made_ahead`]), one after
/// another in time, and the series is the runs in order. A sweep followed a chunk of bars at a time reads them here
/// ([`chunked_rows`]): what it holds does not grow with the bars.
struct Runs<'a> {
    open_times: Vec<&'a [i64]>,
    bid: [Vec<&'a [f64]>; 4],
    ask: [Vec<&'a [f64]>; 4],
    /// The place of each run's first bar in the series and, last, the bars of the series.
    starts: Vec<usize>,
    /// The minutes each bar is made of, run by run; none: one each (1-minute bars).
    minutes: Vec<&'a [u32]>,
}

impl<'a> Runs<'a> {
    /// Every bar the view holds of `span`'s pair, when the series can be read so: bars of
    /// the Data Plane's own minutes (a bar of the frame is a row) or bars made ahead of
    /// them, each file's after the file's before.
    fn of(view: &'a View, span: &Span) -> Option<Runs<'a>> {
        if !matches!(span.source, crate::fx::Source::Gmo) {
            return None;
        }
        if span.frame != FxFrame::M1 {
            let mut runs = Runs {
                open_times: Vec::new(),
                bid: Default::default(),
                ask: Default::default(),
                starts: vec![0],
                minutes: Vec::new(),
            };
            let mut last = i64::MIN;
            for bars in view.fx_bars_made_ahead(span.pair, span.frame, span.day_start)? {
                if bars.open_times[0] <= last {
                    return None;
                }
                last = bars.open_times[bars.len() - 1];
                runs.starts.push(runs.len() + bars.len());
                runs.open_times.push(bars.open_times);
                runs.minutes.push(bars.minutes);
                for value in 0..4 {
                    runs.bid[value].push(bars.bid[value]);
                    runs.ask[value].push(bars.ask[value]);
                }
            }
            return Some(runs);
        }
        // As far as [`View::fx_bars_with_tail_until`] reads.
        const FAR: i64 = 1 << 60;
        let mut runs = Runs {
            open_times: Vec::new(),
            bid: Default::default(),
            ask: Default::default(),
            starts: vec![0],
            minutes: Vec::new(),
        };
        let mut last = i64::MIN;
        for chunk in view.fx_bars_m1(span.pair, -FAR, FAR) {
            let columns = qrp_data::FxBarColumns::new(&chunk);
            let (Some(&first), Some(&end)) =
                (columns.open_times.first(), columns.open_times.last())
            else {
                continue;
            };
            if first <= last {
                return None;
            }
            last = end;
            runs.starts.push(runs.len() + columns.open_times.len());
            runs.open_times.push(columns.open_times);
            for value in 0..4 {
                runs.bid[value].push(columns.bid[value]);
                runs.ask[value].push(columns.ask[value]);
            }
        }
        Some(runs)
    }

    /// A series held whole, as one run.
    fn whole(bars: FxBarsRef<'a>) -> Runs<'a> {
        Runs {
            open_times: vec![bars.open_times],
            bid: bars.bid.map(|cells| vec![cells]),
            ask: bars.ask.map(|cells| vec![cells]),
            starts: vec![0, bars.len()],
            minutes: vec![bars.minutes],
        }
    }

    fn len(&self) -> usize {
        self.starts.last().copied().unwrap_or(0)
    }

    /// The bars that begin before `time`.
    fn before(&self, time: i64) -> usize {
        let run = self
            .open_times
            .partition_point(|times| times.last().is_some_and(|last| *last < time));
        match self.open_times.get(run) {
            Some(times) => self.starts[run] + times.partition_point(|open| *open < time),
            None => self.len(),
        }
    }

    /// The end of the run bar `bar` is in, and the bars of the run before it.
    fn run_of(&self, bar: usize) -> (usize, usize) {
        let run = self.starts.partition_point(|start| *start <= bar) - 1;
        (self.starts[run + 1], bar - self.starts[run])
    }

    /// The bars `bars` of the series: where they are when they are of one run, or copied
    /// into `copied` (what it held is dropped). `ones`: a 1 for each of them at least (a
    /// 1-minute bar is made of one minute).
    fn window<'b>(
        &'b self,
        bars: std::ops::Range<usize>,
        copied: &'b mut FxBars,
        ones: &'b [u32],
    ) -> FxBarsRef<'b> {
        let run = self.starts.partition_point(|start| *start <= bars.start) - 1;
        if bars.end <= self.starts[run + 1] {
            let within = bars.start - self.starts[run]..bars.end - self.starts[run];
            return FxBarsRef {
                open_times: &self.open_times[run][within.clone()],
                bid: std::array::from_fn(|value| &self.bid[value][run][within.clone()]),
                ask: std::array::from_fn(|value| &self.ask[value][run][within.clone()]),
                minutes: match self.minutes.get(run) {
                    Some(minutes) => &minutes[within.clone()],
                    None => &ones[..bars.len()],
                },
            };
        }
        copied.open_times.clear();
        copied.minutes.clear();
        for value in 0..4 {
            copied.bid[value].clear();
            copied.ask[value].clear();
        }
        let mut from = bars.start;
        let mut run = run;
        while from < bars.end {
            let within =
                from - self.starts[run]..bars.end.min(self.starts[run + 1]) - self.starts[run];
            copied
                .open_times
                .extend_from_slice(&self.open_times[run][within.clone()]);
            for value in 0..4 {
                copied.bid[value].extend_from_slice(&self.bid[value][run][within.clone()]);
                copied.ask[value].extend_from_slice(&self.ask[value][run][within.clone()]);
            }
            if let Some(minutes) = self.minutes.get(run) {
                copied.minutes.extend_from_slice(&minutes[within.clone()]);
            }
            from += within.len();
            run += 1;
        }
        FxBarsRef {
            open_times: &copied.open_times,
            bid: std::array::from_fn(|value| copied.bid[value].as_slice()),
            ask: std::array::from_fn(|value| copied.ask[value].as_slice()),
            minutes: match self.minutes.is_empty() {
                true => &ones[..bars.len()],
                false => &copied.minutes,
            },
        }
    }

    /// The series read by place, with the bars of the run bar `bar` is in at hand (the
    /// last run's when the series has no such bar).
    fn near(&self, bar: usize) -> Placed<'_> {
        let runs = self.open_times.len();
        let run = (self.starts.partition_point(|start| *start <= bar))
            .saturating_sub(1)
            .min(runs.saturating_sub(1));
        let base = self.starts[run];
        Placed {
            open_times: Cells {
                near: self.open_times.get(run).copied().unwrap_or(&[]),
                base,
                far: &self.open_times,
                starts: &self.starts,
            },
            bid: std::array::from_fn(|value| Cells {
                near: self.bid[value].get(run).copied().unwrap_or(&[]),
                base,
                far: self.bid[value].as_slice(),
                starts: &self.starts,
            }),
            ask: std::array::from_fn(|value| Cells {
                near: self.ask[value].get(run).copied().unwrap_or(&[]),
                base,
                far: self.ask[value].as_slice(),
                starts: &self.starts,
            }),
            bars: self.len(),
        }
    }

    /// Where the chunk that begins at bar `lo` ends, for expressions that read `back` bars
    /// back: the bars at hand are the chunk's and before them those read back and one more
    /// (the cells are told from a bar after the first). A chunk ends with its run, so that
    /// the bars at hand are where they are; the first bars of a run, which read back into
    /// the run before, are a chunk of their own (copied, few), and so are the bars of runs
    /// too short for that.
    fn chunk_end(&self, lo: usize, back: usize, chunk: usize) -> usize {
        let back_to = lo.saturating_sub(back + 1);
        let (run_end, into) = self.run_of(lo);
        let run_bars = run_end - (lo - into);
        if lo - back_to <= into {
            lo.saturating_add(chunk).min(run_end)
        } else if run_bars > back + 1 + chunk / 4 {
            (lo - into + back + 1).min(lo.saturating_add(chunk))
        } else {
            lo.saturating_add(chunk).min(self.len())
        }
    }

    /// The series read by place, with `near` (the first of them bar `base`) at hand.
    fn placed<'b>(&'b self, near: FxBarsRef<'b>, base: usize) -> Placed<'b> {
        let cells = |near, far| Cells {
            near,
            base,
            far,
            starts: &self.starts,
        };
        Placed {
            open_times: Cells {
                near: near.open_times,
                base,
                far: &self.open_times,
                starts: &self.starts,
            },
            bid: std::array::from_fn(|value| cells(near.bid[value], self.bid[value].as_slice())),
            ask: std::array::from_fn(|value| cells(near.ask[value], self.ask[value].as_slice())),
            bars: self.len(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Set by a test to follow every bar of a held position one by one (no stretch passed in one loop), to
    /// set the two against each other.
    static NO_HOLD_SKIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How many chunks of a sweep were followed from the signs of the means ([`Signals::packed`]) instead of columns of
/// cells (for a measurement and the tests to say that the road was taken).
static PACKED_CHUNKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The chunks followed from signs so far in this process ([`PACKED_CHUNKS`]).
pub fn packed_chunks() -> u64 {
    PACKED_CHUNKS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    /// Set by a test to leave no entry and no exit as signs ([`packing`]), to set the two roads against each other.
    static NO_PACKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the entries and the exits that are crosses of means may be left as signs (a test can say not).
#[inline]
fn packing() -> bool {
    #[cfg(test)]
    {
        !NO_PACKING.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Whether the stretches of a held position that change nothing are not passed in one loop (a test says so).
#[inline]
fn hold_skip_off() -> bool {
    #[cfg(test)]
    {
        NO_HOLD_SKIP.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// The sides whose held position may be passed in stretches ([`quiet_stretch`]): of one lot, with no stop
/// that a trail or a breakeven moves (a side that has one is followed bar by bar), and not when a test
/// says to follow bar by bar.
fn hold_passes(sides: &[Option<Signals<'_>>; 2]) -> [bool; 2] {
    [0, 1].map(|i| {
        !hold_skip_off()
            && sides[i].as_ref().is_some_and(|rules| {
                rules.lots.is_none() && rules.trail.is_none() && rules.breakeven.is_none()
            })
    })
}

/// The median of `values` as [`crate::run::quantile`] gives it of the sorted values (the same figure, to the bit), found by
/// picking out the two middle ones; the order of `values` is not kept. NaN when there are none.
fn median_of(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let last = values.len() - 1;
    let pos = 0.5 * last as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(last);
    let (_, low, upper) = values.select_nth_unstable_by(lo, f64::total_cmp);
    let low = *low;
    let high = if hi == lo {
        low
    } else {
        upper.iter().copied().min_by(f64::total_cmp).unwrap_or(low)
    };
    low + (high - low) * (pos - lo as f64)
}

/// How many bars [`quiet_stretch`] looks at together (of a run whose rules are left as signs: where the stretches
/// are of other rules, short as they are, the blocks are not paid for).
const QUIET_BLOCK: usize = 8;

/// Whether any of the `N` bars from `k` ends a stretch ([`quiet_stretch`]): its exit is 1 or unknown, the hours say
/// flat, or it reaches a level (the answers the bars give one by one, put together without stopping at the first).
/// `None` when the bars do not lie together in memory.
#[inline(always)]
fn quiet_block<const N: usize>(
    rules: &Signals<'_>,
    cells: &[Cells<'_, f64>; 4],
    marks: Option<&Marks>,
    probe: &ReachProbe,
    base: usize,
    k: usize,
) -> Option<bool> {
    let end = k + N;
    let high: &[f64; N] = cells[1].piece(k, end).get(..N)?.try_into().ok()?;
    let low: &[f64; N] = cells[2].piece(k, end).get(..N)?.try_into().ok()?;
    let mut ends = probe.any(high, low);
    if let Some(m) = marks {
        let flat = &m.flat[k - m.first..k - m.first + N];
        ends |= flat.iter().fold(false, |any, &f| any | f);
    }
    // Only rules left as signs are looked at in blocks (the others are followed one by one).
    let packed = rules.packed.as_ref()?;
    if let Some(exit) = packed.exit {
        ends |= exit.any_one_or_nan::<N>(k - base);
    }
    Some(ends)
}

/// The stretch of bars from `from` that a held position (one lot, no close level, no stop that moves) passes
/// without anything changing but [`Book::settle`]: up to a bar that reaches a level, that the rules close the
/// position at (the exit is 1, the hours say flat), whose exit is unknown (counted by the body), or the bar the
/// most bars of the lot are held at (that bar the body closes at). Gives the bar it stops at. Kept out of line:
/// the body of [`Follow::over`] is as it was where the stretch is not passed.
#[inline(never)]
fn quiet_stretch<const PACK: bool>(
    book: &mut Book,
    rules: &Signals<'_>,
    cells: &[Cells<'_, f64>; 4],
    marks: Option<&Marks>,
    base: usize,
    from: usize,
    until: usize,
) -> usize {
    let last = book.lots()[0].max_bars.map_or(until, |most| {
        (book.lots()[0].entry_bar + most.max(1) - 1).min(until)
    });
    let mut k = from;
    // Where the bars are asked one by one again (a block that holds the bar the stretch ends at).
    let mut alone_until = from + 1;
    // The levels are not changed by passing a bar.
    let levels = book.has_levels();
    while k < last {
        // A block of bars none of which ends the stretch is passed at once: only whether any does is looked at,
        // and a block that holds one is passed bar by bar, so the bar it ends at is the one found there.
        if PACK
            && k >= alone_until
            && k + QUIET_BLOCK <= last
            && let Some(probe) = book.reach_probe()
            && let Some(ends) = quiet_block::<QUIET_BLOCK>(rules, cells, marks, &probe, base, k)
        {
            if !ends {
                book.settle();
                k += QUIET_BLOCK;
                continue;
            }
            alone_until = k + QUIET_BLOCK;
        }
        let v = rules.exit_at::<PACK>(k - base).unwrap_or(0.0);
        if v == 1.0
            || v.is_nan()
            || marks.is_some_and(|m| m.flat(k))
            || (levels
                && book.reaches(&Quotes {
                    bar: cells.each_ref().map(|c| c[k]),
                }))
        {
            break;
        }
        book.settle();
        k += 1;
    }
    k
}

/// A run of the rules that is followed some bars at a time ([`simulate_from`] follows it
/// over every bar at once): what it has come to after the bars before `at`.
struct Follow {
    trades: Vec<Trade>,
    counts: Counts,
    position: Option<Book>,
    order: Option<Order>,
    /// The next bar to follow.
    at: usize,
    /// Every series that ended, and at the end the one still held, when asked for ([`legs_of`],
    /// the calls of lots).
    record: Option<Vec<Series>>,
    /// The lists of the trade that ended last, for the next trade.
    spare: Spare,
    /// A run begun on the bar that closed a position (the record's last call is that close, not
    /// yet filled): the side closed, so that the bar also looks at the entry of the other side
    /// (rule 4b), as the run of every bar did.
    turned: Option<Side>,
}

impl Follow {
    /// Begins at bar `start` with the position `held` (flat when `None`).
    fn from(start: usize, held: Option<Position>) -> Follow {
        Follow {
            trades: Vec::new(),
            counts: Counts::default(),
            position: held.map(Position::into_book),
            order: None,
            at: start,
            record: None,
            spare: Spare::default(),
            turned: None,
        }
    }

    /// Whether nothing is left to follow when entries are decided before bar `end`: flat
    /// with no order waiting, past the bars entries are decided on.
    fn done(&self, end: usize) -> bool {
        self.at >= end && self.position.is_none() && self.order.is_none()
    }

    /// What the run came to.
    fn end(self) -> (Vec<Trade>, Option<Open>, Counts) {
        let Follow {
            trades,
            mut counts,
            position,
            order,
            ..
        } = self;
        // An order the series ended on: no bar to be filled in yet.
        counts.unfilled += u64::from(order.is_some());
        let open = position.map(|book| {
            let lot = &book.lots()[0];
            Open {
                side: book.side(),
                entry_bar: lot.entry_bar,
                entry_price: lot.entry_price,
                stop: lot.stop,
                take: lot.take,
            }
        });
        (trades, open, counts)
    }

    /// Follows the bars from the next up to `until` (not past the series' last). `bars`: the
    /// whole series. `sides`: the signals, the first cell of whose columns is bar `base`
    /// (they hold a cell of every bar followed here). Entries are decided before bar `end`;
    /// a position or an order is followed past it.
    fn over(
        &mut self,
        bars: Placed<'_>,
        (sides, base): ([Option<Signals<'_>>; 2], usize),
        rates: (f64, f64, f64),
        (end, until): (usize, usize),
        inside: Option<Inside<'_>>,
        marks: Option<&Marks>,
    ) {
        // Whether a held position may be passed in stretches is a matter of the rules, known before the first
        // bar: the body that looks for such a stretch is made apart from the one that does not
        // (a rule with a trail, a breakeven or lots pays nothing for the look).
        // The same of whether the entries and exits are signs ([`Signals::packed`]) or columns of cells.
        let hold = hold_passes(&sides).iter().any(|&pass| pass);
        let packed = sides.iter().flatten().any(|rules| rules.packed.is_some());
        let at = (sides, base);
        match (hold, packed) {
            (true, true) => {
                self.over_with::<true, true>(bars, at, rates, (end, until), inside, marks)
            }
            (true, false) => {
                self.over_with::<true, false>(bars, at, rates, (end, until), inside, marks)
            }
            (false, true) => {
                self.over_with::<false, true>(bars, at, rates, (end, until), inside, marks)
            }
            (false, false) => {
                self.over_with::<false, false>(bars, at, rates, (end, until), inside, marks)
            }
        }
    }

    #[inline(never)]
    fn over_with<const HOLD: bool, const PACK: bool>(
        &mut self,
        bars: Placed<'_>,
        (sides, base): ([Option<Signals<'_>>; 2], usize),
        (slippage, fee, carry): (f64, f64, f64),
        (end, until): (usize, usize),
        inside: Option<Inside<'_>>,
        marks: Option<&Marks>,
    ) {
        let n = bars.len();
        let decide = self.at..end;
        let until = until.min(n);
        let (trades, counts) = (&mut self.trades, &mut self.counts);
        let record = &mut self.record;
        let mut position: Option<Book> = self.position.take();
        let mut order: Option<Order> = self.order.take();
        let mut spare = std::mem::take(&mut self.spare);
        let mut turned = self.turned.take();
        let placed = |side: Side, entry_price: f64, levels: [Option<f64>; 7], by_limit: bool| {
            let away = match side {
                Side::Long => -1.0,
                Side::Short => 1.0,
            };
            let [
                stop,
                take,
                stop_close,
                take_close,
                breakeven,
                stop_all,
                take_all,
            ] = levels;
            Position {
                side,
                entry_bar: 0,
                entry_price,
                stop: stop.map(|d| entry_price * (1.0 + away * d)),
                take: take.map(|d| entry_price * (1.0 - away * d)),
                stop_close: stop_close.map(|d| entry_price * (1.0 + away * d)),
                take_close: take_close.map(|d| entry_price * (1.0 - away * d)),
                breakeven: breakeven.map(|d| entry_price * (1.0 - away * d)),
                moved: false,
                by_limit,
                decided: None,
                max_bars: sides[side.index()]
                    .as_ref()
                    .and_then(|rules| rules.max_bars),
                stop_all,
                take_all,
            }
        };
        // What a side sells at and buys at: a long leaves by selling at the BID, a short by
        // buying at the ASK. `worse` moves a price against the position's exit.
        let quotes = |side: Side| match side {
            Side::Long => &bars.bid,
            Side::Short => &bars.ask,
        };
        let leave = |side: Side, price: f64| match side {
            Side::Long => price * (1.0 - slippage),
            Side::Short => price * (1.0 + slippage),
        };
        // What a position entered at the open of bar `entry` and closed in bar `exit` paid for
        // being carried. The instant of an exit inside a bar is not known: the bar's open.
        let held_for = |entry: usize, exit: usize| {
            if carry == 0.0 {
                return 0.0;
            }
            carry * days_carried(bars.open_times[entry], bars.open_times[exit]) as f64
        };
        // The group each side last decided an entry in (`Signals::once`).
        let mut added_in: [Option<u32>; 2] = [None; 2];
        let mut decided_in: [Option<u32>; 2] =
            [0, 1].map(|i| sides[i].as_ref().and_then(|s| s.once_from));
        let hold_passes = hold_passes(&sides);
        let mut j = decide.start;
        while j < until && (j < decide.end || position.is_some() || order.is_some()) {
            // A position held with one lot and the levels of its stop and take-profit alone (no close
            // level, no trail or breakeven that moves a stop): a bar changes nothing until
            // one that reaches a level, that the rules close the position at (the exit is 1, the hours say
            // flat) or whose exit is unknown (counted by the body), so the stretch is passed in one loop,
            // each bar settled as the body does after it.
            if HOLD
                && let Some(book) = &mut position
                && book.steady()
                && let side = book.side()
                && hold_passes[side.index()]
                && order.is_none()
                && turned.is_none()
                && let Some(rules) = sides[side.index()].as_ref()
            {
                let k = quiet_stretch::<PACK>(book, rules, quotes(side), marks, base, j, until);
                if k > j {
                    j = k;
                    continue;
                }
            }
            // A limit order waiting: filled in a bar whose quote (the ASK for a buy, the BID for
            // a sell) came to it, at the order's price. `fresh`: filled inside the bar, so what
            // the bar did before the fill is not the position's.
            if let Some(o) = &mut order {
                if marks.is_some_and(|m| !m.entry(j - 1)) {
                    if o.stop {
                        counts.stop_unfilled += 1;
                    } else {
                        counts.limit_unfilled += 1;
                    }
                    order = None;
                } else {
                    // A limit order is filled by the quote coming down to it (a buy) and a
                    // stop order by its rising to it; `far` is the bar's extreme in that way.
                    let (open, far) = match (o.stop, o.side) {
                        (false, Side::Long) => (bars.ask[0][j], bars.ask[2][j]),
                        (false, Side::Short) => (bars.bid[0][j], bars.bid[1][j]),
                        (true, Side::Long) => (bars.ask[0][j], bars.ask[1][j]),
                        (true, Side::Short) => (bars.bid[0][j], bars.bid[2][j]),
                    };
                    let comes = |price: f64| match (o.stop, o.side) {
                        (false, Side::Long) | (true, Side::Short) => price <= o.reach,
                        (false, Side::Short) | (true, Side::Long) => price >= o.reach,
                    };
                    if comes(open) || comes(far) {
                        let fresh = !comes(open);
                        // A limit order fills at its price. A stop order is a market order
                        // once reached: at its price, or at the open of a bar that opens
                        // beyond it, less `slippage`.
                        let filled = if o.stop {
                            let at = if fresh { o.price } else { open };
                            match o.side {
                                Side::Long => at * (1.0 + slippage),
                                Side::Short => at * (1.0 - slippage),
                            }
                        } else {
                            o.price
                        };
                        let book = Position {
                            entry_bar: j,
                            decided: Some(o.decided),
                            ..placed(o.side, filled, o.levels, !o.stop)
                        }
                        .into_book_in(std::mem::take(&mut spare));
                        position = Some(if fresh { book.fresh() } else { book });
                        order = None;
                    } else {
                        o.left -= 1;
                        if o.left == 0 {
                            if o.stop {
                                counts.stop_unfilled += 1;
                            } else {
                                counts.limit_unfilled += 1;
                            }
                            order = None;
                        }
                    }
                }
            }
            // Inside the bar: a bar that opens beyond a level fills at its open (the stop's
            // first). One whose range reached both levels fills at the one reached first.
            if let Some(book) = &mut position {
                let side = book.side();
                if !book.has_levels() {
                    // Nothing to reach: the bar is not looked at.
                    book.settle();
                } else {
                    let ohlc = quotes(side).each_ref().map(|c| c[j]);
                    if book.reaches(&Quotes { bar: ohlc }) {
                        book.inside(
                            j,
                            Quotes { bar: ohlc },
                            &|price| leave(side, price),
                            &|stop, take| {
                                let (reason, basis) = match inside {
                                    Some(inside) => {
                                        first_reached(side, stop, take, ohlc, &inside(j, side))
                                    }
                                    None => (Reason::Stop, Basis::StopFirst),
                                };
                                (reason == Reason::Stop, basis)
                            },
                            (fee, &held_for),
                        );
                    } else {
                        // The range reaches no level: nothing fills.
                        book.settle();
                    }
                }
                if book.is_flat() {
                    let book = position.take().expect("the book followed");
                    // A trade that ends in a group does not enter again in it.
                    if let Some(g) = sides[book.side().index()].as_ref().and_then(|s| s.once) {
                        decided_in[book.side().index()] = Some(g[j - base]);
                    }
                    let (series, lots) = book.finish_keeping();
                    if let Some(record) = record.as_mut() {
                        record.push(series.clone());
                    }
                    trades.push(Trade::of_series(&series));
                    spare.keep(series, lots);
                }
            }
            // At the close: a held position's exit, or a flat one's entry; both fill at the next
            // bar's open. A position whose whole is closed here (`turning`) also looks at the
            // entry of the other side, which fills at the same open (rule 4b).
            let held_at_close = position.is_some();
            let mut turning: Option<Side> = turned.take();
            if let Some(book) = &mut position {
                let side = book.side();
                let rules = sides[side.index()]
                    .as_ref()
                    .expect("the side of a position");
                let signal = rules.exit_at::<PACK>(j - base);
                if signal.is_some_and(f64::is_nan) {
                    counts.unknown_exits += 1;
                }
                // The levels looked at by the close come first (the stop before the take-profit,
                // though one close cannot be beyond both), then the condition.
                let close = quotes(side)[3][j];
                let exit = signal == Some(1.0);
                let flat = marks.is_some_and(|m| m.flat(j));
                // No statement of lots and one lot: what the close says is whether it closes.
                let plain = rules.lots.is_none() && book.lots().len() == 1;
                let label = if plain {
                    book.plain_label(j, close, exit, flat)
                } else {
                    None
                };
                if plain && label.is_none() {
                    // Nothing said: the lot is held on, and its stop moves by this close.
                    if (rules.trail.is_some() || rules.breakeven.is_some()) && book.has_stop() {
                        let trail = rules
                            .trail
                            .map(|d| d.at(j - base))
                            .filter(|d| d.is_finite() && *d > 0.0);
                        book.move_stops(close, trail, rules.step);
                    }
                } else {
                    let decision = if let Some(reason) = label {
                        Decision {
                            lots: vec![(book.lots()[0].id, reason)],
                            ..Decision::default()
                        }
                    } else {
                        let mut said = Said {
                            exit,
                            flat,
                            max_bars_all: rules.lots.and_then(|lots| lots.max_bars_all),
                            ..Said::default()
                        };
                        if let Some(lots) = &rules.lots {
                            for (stage, rule) in lots.scale_out.iter().enumerate() {
                                if let Some((when, qty)) = rule
                                    && when[j - base] == 1.0
                                {
                                    said.scale_out.push((stage, *qty));
                                }
                            }
                            // A lot is added once in a group (a bar of the longer frame, `intrabar`).
                            let added = rules
                                .once
                                .is_some_and(|g| added_in[side.index()] == Some(g[j - base]));
                            said.add = lots
                                .add
                                .filter(|(when, _, most)| {
                                    when[j - base] == 1.0 && book.lots().len() < *most && !added
                                })
                                .map(|(_, qty, _)| qty);
                        }
                        book.at_close(j, close, &said)
                    };
                    if let (Some(_), Some(g)) = (decision.add, rules.once) {
                        added_in[side.index()] = Some(g[j - base]);
                    }
                    let reason = decision.lots.first().map(|(_, reason)| *reason);
                    if (reason.is_some() || decision.scale_out > 0.0) && j + 1 < n {
                        book.fill(
                            &decision,
                            j + 1,
                            leave(side, quotes(side)[0][j + 1]),
                            (fee, &held_for),
                        );
                    } else if reason.is_some() || decision.scale_out > 0.0 {
                        // Decided on the last bar: the next bar is not there yet. What it closes
                        // is the whole position, or a part of it.
                        let closes = book.closing(&decision);
                        let why = reason.map_or(Reason::ScaleOut, Reason::of_leg);
                        counts.pending = Some(if closes >= book.held() - 1e-9 {
                            turning = reason.map(|_| side);
                            Pending::Exit(side, why)
                        } else {
                            Pending::Part(side, why, closes)
                        });
                    } else if let (Some(qty), true) = (decision.add, j + 1 >= n) {
                        // An add decided on the last bar; before it, the lot is entered below.
                        counts.pending = Some(Pending::Add(side, qty));
                    }
                    if book.is_flat() {
                        turning = reason.map(|_| side);
                        let book = position.take().expect("the book followed");
                        // A trade that ends in a group does not enter again in it.
                        if let Some(g) = sides[book.side().index()].as_ref().and_then(|s| s.once) {
                            decided_in[book.side().index()] = Some(g[j - base]);
                        }
                        let (series, lots) = book.finish_keeping();
                        if let Some(record) = record.as_mut() {
                            record.push(series.clone());
                        }
                        trades.push(Trade::of_series(&series));
                        spare.keep(series, lots);
                    } else {
                        // Still held: the stop is moved by this close, for the bars after it. Only
                        // towards the price (a long's up), never to the close or beyond it, and not by
                        // less than the step.
                        if (rules.trail.is_some() || rules.breakeven.is_some()) && book.has_stop() {
                            let trail = rules
                                .trail
                                .map(|d| d.at(j - base))
                                .filter(|d| d.is_finite() && *d > 0.0);
                            book.move_stops(close, trail, rules.step);
                        }
                        // A lot added: entered at the next bar's open, with the levels the rules
                        // give at this bar, as the first was.
                        if let (Some(qty), true) = (decision.add, j + 1 < n) {
                            let level =
                                |level: Option<Distance<'_>>| match level.map(|l| l.at(j - base)) {
                                    None => Ok(None),
                                    Some(d) if d.is_finite() && d > 0.0 => Ok(Some(d)),
                                    Some(_) => Err(()),
                                };
                            match (
                                level(rules.stop),
                                level(rules.take),
                                level(rules.stop_close),
                                level(rules.take_close),
                                level(rules.breakeven),
                            ) {
                                (
                                    Ok(stop),
                                    Ok(take),
                                    Ok(stop_close),
                                    Ok(take_close),
                                    Ok(breakeven),
                                ) => {
                                    let entry_price = match side {
                                        Side::Long => bars.ask[0][j + 1] * (1.0 + slippage),
                                        Side::Short => bars.bid[0][j + 1] * (1.0 - slippage),
                                    };
                                    let levels =
                                        [stop, take, stop_close, take_close, breakeven, None, None];
                                    let mut lot = Position {
                                        entry_bar: j + 1,
                                        decided: Some(j),
                                        ..placed(side, entry_price, levels, false)
                                    }
                                    .lot();
                                    lot.qty = qty;
                                    book.add(lot);
                                }
                                _ => counts.unknown_levels += 1,
                            }
                        }
                    }
                }
            }
            if order.is_none() && j < decide.end && (!held_at_close || turning.is_some()) {
                counts.flat_bars += u64::from(turning.is_none());
                // (What the side closed here would enter again is not one of the entries looked
                // at: an unknown there is not counted.)
                let closed = turning.map_or(usize::MAX, Side::index);
                let lit = Side::BOTH.map(|side| {
                    sides[side.index()].as_ref().is_some_and(|rules| {
                        let v = rules.entry_at::<PACK>(j - base);
                        counts.unknown_entries += u64::from(v.is_nan() && side.index() != closed);
                        v == 1.0
                            && rules
                                .once
                                .is_none_or(|g| decided_in[side.index()] != Some(g[j - base]))
                    })
                });
                let side = match lit {
                    [true, true] => {
                        counts.conflicts += 1;
                        None
                    }
                    [true, false] => Some(Side::Long),
                    [false, true] => Some(Side::Short),
                    [false, false] => None,
                };
                // A position turned over takes the other side's entry, not its own again.
                let side = side.filter(|side| turning.is_none_or(|from| *side != from));
                let side = side.filter(|_| {
                    let taken = marks.is_none_or(|m| m.entry(j));
                    counts.outside_hours += u64::from(!taken);
                    taken
                });
                if let Some(side) = side {
                    let rules = sides[side.index()].as_ref().expect("the side that lit");
                    decided_in[side.index()] = rules.once.map(|g| g[j - base]);
                    let distance = |level: Option<Distance<'_>>| match level.map(|l| l.at(j - base))
                    {
                        None => Ok(None),
                        Some(d) if d.is_finite() && d > 0.0 => Ok(Some(d)),
                        Some(_) => Err(()),
                    };
                    let closes = distance(rules.stop_close)
                        .and_then(|stop| distance(rules.take_close).map(|take| (stop, take)))
                        .and_then(|closes| distance(rules.breakeven).map(|even| (closes, even)));
                    let all = distance(rules.lots.and_then(|l| l.stop_all)).and_then(|stop| {
                        distance(rules.lots.and_then(|l| l.take_all)).map(|take| (stop, take))
                    });
                    let closes = closes.and_then(|closes| all.map(|all| (closes, all)));
                    // A limit order's distance from its quote may be 0 (at the quote); a stop
                    // order's price is above 0.
                    let offset = match rules.limit.map(|l| (l.stop, l.offset.at(j - base))) {
                        None => Ok(None),
                        Some((false, d)) if d.is_finite() && d >= 0.0 => Ok(Some(d)),
                        Some((true, d)) if d.is_finite() && d > 0.0 => Ok(Some(d)),
                        Some(_) => Err(()),
                    };
                    match (distance(rules.stop), distance(rules.take), closes, offset) {
                        (
                            Ok(stop),
                            Ok(take),
                            Ok((((stop_close, take_close), breakeven), (stop_all, take_all))),
                            Ok(offset),
                        ) if j + 1 < n => {
                            let levels = [
                                stop, take, stop_close, take_close, breakeven, stop_all, take_all,
                            ];
                            if let (Some(limit), Some(offset)) = (rules.limit, offset) {
                                let from = match limit.from {
                                    Quote::Bid => bars.bid[3][j],
                                    Quote::Ask => bars.ask[3][j],
                                    Quote::Mid => {
                                        qrp_data::decimal::middle(bars.bid[3][j], bars.ask[3][j])
                                    }
                                };
                                // A buy waits below, a sell above.
                                let down = match side {
                                    Side::Long => 1.0,
                                    Side::Short => -1.0,
                                };
                                let (price, reach) = if limit.stop {
                                    counts.stop_orders += 1;
                                    (offset, offset)
                                } else {
                                    counts.limit_orders += 1;
                                    let price = from * (1.0 - down * offset);
                                    (price, price * (1.0 - down * limit.beyond))
                                };
                                order = Some(Order {
                                    side,
                                    stop: limit.stop,
                                    price,
                                    reach,
                                    left: limit.bars,
                                    decided: j,
                                    levels,
                                });
                            } else {
                                // A long buys at the ASK, a short sells at the BID.
                                let entry_price = match side {
                                    Side::Long => bars.ask[0][j + 1] * (1.0 + slippage),
                                    Side::Short => bars.bid[0][j + 1] * (1.0 - slippage),
                                };
                                position = Some(
                                    Position {
                                        entry_bar: j + 1,
                                        decided: Some(j),
                                        ..placed(side, entry_price, levels, false)
                                    }
                                    .into_book_in(std::mem::take(&mut spare)),
                                );
                            }
                        }
                        (Ok(_), Ok(_), Ok(_), Ok(_)) => {
                            counts.unfilled += 1;
                            counts.pending = Some(match counts.pending {
                                Some(Pending::Exit(from, why)) if turning == Some(from) => {
                                    Pending::Reverse(from, why, side)
                                }
                                _ => Pending::Entry(side),
                            });
                        }
                        _ => counts.unknown_levels += 1,
                    }
                }
            }
            j += 1;
        }
        self.position = position;
        self.order = order;
        self.spare = spare;
        self.at = j;
    }
}

fn level(
    object: &Map<String, Value>,
    key: &str,
    place: &str,
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<(Option<Level>, Value), QqlError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok((None, Value::Null)),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() && v > 0.0 => Ok((Some(Level::Fixed(v)), json!(v))),
            _ => Err(invalid(format!(
                "{place}.{key} は0より大きい数（建てた値に対する比。0.002 は0.2%）か、数値の式です"
            ))),
        },
        Some(Value::String(text)) if !text.trim().is_empty() => {
            let text = text.trim();
            // A number written as text is not a level: an expression is one value per bar (a
            // constant is no series, DSL_TYPE_MISMATCH), so say to write the number as a number.
            if text.parse::<f64>().is_ok() {
                return Err(invalid(format!(
                    "{place}.{key} は数のときは文字列でなく数で書きます（\"{text}\" でなく {text}）。文字列は足ごとに値が出る式（例: `3 * atr / m.close`）です"
                )));
            }
            crate::expr::reject_lookahead::<()>(text, &format!("{place}.{key}"), &BTreeMap::new())?;
            programs.push(
                expanded
                    .program(&format!("{place}.{key}"), text, Some(false))?
                    .0,
            );
            Ok((Some(Level::Expr(programs.len() - 1)), json!(text)))
        }
        _ => Err(invalid(format!(
            "{place}.{key} は0より大きい数（建てた値に対する比。0.002 は0.2%）か、数値の式です"
        ))),
    }
}

/// Reads a side's `entry_limit`; written with what was left out filled in.
fn limit_of(
    value: Option<&Value>,
    side: Side,
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<(Option<LimitRule>, Value), QqlError> {
    let place = side.name();
    let shape = || {
        invalid(format!(
            "{place}.entry_limit は {{\"from\": \"bid\" | \"ask\" | \"mid\", \"offset\": 0以上の数か数値の式, \"bars\": 1〜{MAX_BARS}, \"beyond\": 0以上1未満の数}} です（どれも省ける。指値を、判断した足の終値の from から、有利な側へ offset（その値に対する比）だけ離して置き、次の足から bars 本のあいだ待ちます。買いは ASK、売りは BID が、指値をさらに beyond（比）だけ越えた足で、指値の値で約定します。既定は 買い bid・売り ask、0、1、0）"
        ))
    };
    let object = match value {
        None | Some(Value::Null) => return Ok((None, Value::Null)),
        Some(Value::Object(object)) => object,
        Some(_) => return Err(shape()),
    };
    if object
        .keys()
        .any(|key| !["from", "offset", "bars", "beyond"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let from = match object.get("from").map(Value::as_str) {
        None => match side {
            Side::Long => Quote::Bid,
            Side::Short => Quote::Ask,
        },
        Some(Some("bid")) => Quote::Bid,
        Some(Some("ask")) => Quote::Ask,
        Some(Some("mid")) => Quote::Mid,
        Some(_) => return Err(shape()),
    };
    let (offset, offset_text) = match object.get("offset") {
        None => (Level::Fixed(0.0), json!(0.0)),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() && (0.0..1.0).contains(&v) => (Level::Fixed(v), json!(v)),
            _ => return Err(shape()),
        },
        Some(Value::String(text)) if !text.trim().is_empty() => {
            let text = text.trim();
            let at = format!("{place}.entry_limit.offset");
            crate::expr::reject_lookahead::<()>(text, &at, &BTreeMap::new())?;
            programs.push(expanded.program(&at, text, Some(false))?.0);
            (Level::Expr(programs.len() - 1), json!(text))
        }
        Some(_) => return Err(shape()),
    };
    let bars = match object.get("bars") {
        None => 1,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=MAX_BARS as u64).contains(n))
            .ok_or_else(shape)? as usize,
    };
    let beyond = match object.get("beyond") {
        None => 0.0,
        Some(value) => value
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..1.0).contains(v))
            .ok_or_else(shape)?,
    };
    Ok((
        Some(LimitRule {
            from,
            offset,
            stop: false,
            beyond,
            bars,
        }),
        json!({"from": from.name(), "offset": offset_text, "bars": bars, "beyond": beyond}),
    ))
}

/// Reads a side's `entry_stop` (docs/spec/qql.md 2.11): `{"level": 価格か数値の式, "bars": n}`.
/// The level is read at the bar the entry is decided at, so it can only be what that bar's
/// close knew (a confirmed swing's price, a rolling high); it is the same kind of rule as
/// `entry_limit` and the two do not go together.
fn stop_of(
    value: Option<&Value>,
    side: Side,
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<(Option<LimitRule>, Value), QqlError> {
    let place = side.name();
    let shape = || {
        invalid(format!(
            "{place}.entry_stop は {{\"level\": 0より大きい価格か数値の式（必須）, \"bars\": 1〜{MAX_BARS}}} です。判断した足の終値でわかっている価格（確定した山・谷の価格など）をレベルに置き、次の足から bars 本のあいだ待ちます。買いは ASK がレベルまで上がった足、売りは BID がレベルまで下がった足で約定します（既定の bars は 1）"
        ))
    };
    let object = match value {
        None | Some(Value::Null) => return Ok((None, Value::Null)),
        Some(Value::Object(object)) => object,
        Some(_) => return Err(shape()),
    };
    if object
        .keys()
        .any(|key| !["level", "bars"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let (level, level_text) = match object.get("level") {
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() && v > 0.0 => (Level::Fixed(v), json!(v)),
            _ => return Err(shape()),
        },
        Some(Value::String(text)) if !text.trim().is_empty() => {
            let text = text.trim();
            let at = format!("{place}.entry_stop.level");
            crate::expr::reject_lookahead::<()>(text, &at, &BTreeMap::new())?;
            programs.push(expanded.program(&at, text, Some(false))?.0);
            (Level::Expr(programs.len() - 1), json!(text))
        }
        _ => return Err(shape()),
    };
    let bars = match object.get("bars") {
        None => 1,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=MAX_BARS as u64).contains(n))
            .ok_or_else(shape)? as usize,
    };
    Ok((
        Some(LimitRule {
            from: Quote::Mid,
            offset: level,
            stop: true,
            beyond: 0.0,
            bars,
        }),
        json!({"level": level_text, "bars": bars}),
    ))
}

/// What `lot_rules` writes into the canonical form of a side: the keys and their values.
type Written = Vec<(&'static str, Value)>;

/// Reads a side's `add`, `scale_out`, `stop_loss_all`, `take_profit_all` and `max_bars_all`
/// (docs/spec/qql.md 2.11d); written with what was left out filled in (only what is there).
fn lot_rules(
    object: &Map<String, Value>,
    place: &str,
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<(Option<LotRules>, Written), QqlError> {
    let mut written = Vec::new();
    let mut lots = LotRules::default();
    let mut condition = |at: String, value: Option<&Value>| -> Result<(usize, String), QqlError> {
        match value {
            Some(Value::String(text)) if !text.trim().is_empty() => {
                let text = text.trim();
                crate::expr::reject_lookahead::<()>(text, &at, &BTreeMap::new())?;
                programs.push(expanded.program(&at, text, Some(true))?.0);
                Ok((programs.len() - 1, text.to_owned()))
            }
            _ => Err(invalid(format!("{at} は条件の式（文字列）です（必須）"))),
        }
    };
    let quantity = |at: String, value: Option<&Value>, default: f64| -> Result<f64, QqlError> {
        match value {
            None | Some(Value::Null) => Ok(default),
            Some(value) => value
                .as_f64()
                .filter(|v| v.is_finite() && *v > 0.0 && *v <= 8.0)
                .ok_or_else(|| {
                    invalid(format!(
                        "{at} は0より大きく8以下の数です（最初の建てを1とした倍数。残りの割合ではありません）"
                    ))
                }),
        }
    };
    match object.get("add") {
        None | Some(Value::Null) => {}
        Some(Value::Object(add)) => {
            only_keys(add, &["when", "qty", "max_lots"], &format!("{place}.add"))?;
            let (program, when) = condition(format!("{place}.add.when"), add.get("when"))?;
            let qty = quantity(format!("{place}.add.qty"), add.get("qty"), 1.0)?;
            let most = match add.get("max_lots") {
                None | Some(Value::Null) => 4,
                Some(value) => value
                    .as_u64()
                    .filter(|n| (2..=crate::fx_book::MAX_LOTS as u64).contains(n))
                    .ok_or_else(|| {
                        invalid(format!(
                            "{place}.add.max_lots は 2〜{} の整数（同時に持つロットの上限。最初の建ても数える）です",
                            crate::fx_book::MAX_LOTS
                        ))
                    })? as usize,
            };
            lots.add = Some((program, qty, most));
            written.push(("add", json!({"when": when, "qty": qty, "max_lots": most})));
        }
        Some(_) => {
            return Err(invalid(format!(
                "{place}.add は {{\"when\": 条件の式, \"qty\": 数, \"max_lots\": 整数}} です"
            )));
        }
    }
    match object.get("scale_out") {
        None | Some(Value::Null) => {}
        Some(Value::Array(stages)) if !stages.is_empty() && stages.len() <= MAX_STAGES => {
            let mut text = Vec::new();
            for (k, stage) in stages.iter().enumerate() {
                let at = format!("{place}.scale_out[{k}]");
                let Value::Object(stage) = stage else {
                    return Err(invalid(format!(
                        "{at} は {{\"when\": 条件の式, \"qty\": 数}} です"
                    )));
                };
                only_keys(stage, &["when", "qty"], &at)?;
                let (program, when) = condition(format!("{at}.when"), stage.get("when"))?;
                let qty = quantity(format!("{at}.qty"), stage.get("qty"), 0.5)?;
                lots.scale_out.push((program, qty));
                text.push(json!({"when": when, "qty": qty}));
            }
            written.push(("scale_out", Value::Array(text)));
        }
        Some(_) => {
            return Err(invalid(format!(
                "{place}.scale_out は 1〜{MAX_STAGES} 個の {{\"when\": 条件の式, \"qty\": 数}} の並びです（1つの段は取引で1回だけ効きます）"
            )));
        }
    }
    let (stop_all, stop_all_text) = level(object, "stop_loss_all", place, expanded, programs)?;
    let (take_all, take_all_text) = level(object, "take_profit_all", place, expanded, programs)?;
    lots.stop_all = stop_all;
    lots.take_all = take_all;
    for (key, text) in [
        ("stop_loss_all", stop_all_text),
        ("take_profit_all", take_all_text),
    ] {
        if !text.is_null() {
            written.push((key, text));
        }
    }
    match object.get("max_bars_all") {
        None | Some(Value::Null) => {}
        Some(value) => match value.as_u64() {
            Some(n) if (1..=MAX_BARS as u64).contains(&n) => {
                lots.max_bars_all = Some(n as usize);
                written.push(("max_bars_all", json!(n)));
            }
            _ => {
                return Err(invalid(format!(
                    "{place}.max_bars_all は 1〜{MAX_BARS} の整数（取引の最初の建てから数えた足の数の上限）です"
                )));
            }
        },
    }
    Ok(((lots != LotRules::default()).then_some(lots), written))
}

fn rules(
    value: &Value,
    side: Side,
    expanded: &Lets,
    programs: &mut Vec<BarProgram>,
) -> Result<(Option<Rules>, Value), QqlError> {
    let place = side.name();
    let object = match value {
        Value::Null => return Ok((None, Value::Null)),
        Value::Object(object) => object,
        _ => return Err(invalid(format!("{place} はオブジェクトです"))),
    };
    only_keys(
        object,
        &[
            "entry",
            "exit",
            "stop_loss",
            "take_profit",
            "stop_loss_close",
            "take_profit_close",
            "stop_trail",
            "stop_breakeven",
            "stop_step",
            "max_bars",
            "entry_limit",
            "entry_stop",
            "add",
            "scale_out",
            "stop_loss_all",
            "take_profit_all",
            "max_bars_all",
        ],
        place,
    )?;
    let mut condition = |key: &str, required: bool| -> Result<(Option<usize>, Value), QqlError> {
        match object.get(key) {
            Some(Value::String(text)) if !text.trim().is_empty() => {
                let text = text.trim();
                let at = format!("{place}.{key}");
                crate::expr::reject_lookahead::<()>(text, &at, &BTreeMap::new())?;
                programs.push(expanded.program(&at, text, Some(true))?.0);
                Ok((Some(programs.len() - 1), json!(text)))
            }
            None | Some(Value::Null) if !required => Ok((None, Value::Null)),
            _ => Err(invalid(format!(
                "{place}.{key} は条件の式（文字列）です{}",
                if required { "（必須）" } else { "" }
            ))),
        }
    };
    let (entry, entry_text) = condition("entry", true)?;
    let (exit, exit_text) = condition("exit", false)?;
    let (stop, stop_text) = level(object, "stop_loss", place, expanded, programs)?;
    let (take, take_text) = level(object, "take_profit", place, expanded, programs)?;
    let (stop_close, stop_close_text) =
        level(object, "stop_loss_close", place, expanded, programs)?;
    let (take_close, take_close_text) =
        level(object, "take_profit_close", place, expanded, programs)?;
    if stop_close.is_some() && stop.is_none() {
        return Err(invalid(format!(
            "{place}.stop_loss_close（足の終値で見る損切り）を書くときは、{place}.stop_loss（足の中で届いたら約定する損切り。取引所に預ける側）も書きます。終値で見る損切りは、QuantsDigが止まっている間は判定されないためです"
        )));
    }
    let (trail, trail_text) = level(object, "stop_trail", place, expanded, programs)?;
    let (breakeven, breakeven_text) = level(object, "stop_breakeven", place, expanded, programs)?;
    let (step, step_text) = match object.get("stop_step") {
        None | Some(Value::Null) => (0.0, Value::Null),
        Some(value) => match value.as_f64() {
            Some(v) if v.is_finite() && v > 0.0 && v < 1.0 => (v, json!(v)),
            _ => {
                return Err(invalid(format!(
                    "{place}.stop_step は0より大きく1より小さい数（建てた値に対する比。損切りを動かす最小の幅）です"
                )));
            }
        },
    };
    if (trail.is_some() || breakeven.is_some()) && stop.is_none() {
        return Err(invalid(format!(
            "{place}.stop_trail・stop_breakeven（持っている間に動かす損切り）を書くときは、{place}.stop_loss（建てた時に置く損切り）も書きます。動かすのは、置いてある損切りの値です"
        )));
    }
    if step > 0.0 && trail.is_none() && breakeven.is_none() {
        return Err(invalid(format!(
            "{place}.stop_step は、stop_trail か stop_breakeven と一緒に書きます"
        )));
    }
    let max_bars = match object.get("max_bars") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(n) if (1..=MAX_BARS as u64).contains(&n) => Some(n as usize),
            _ => {
                return Err(invalid(format!(
                    "{place}.max_bars は 1〜{MAX_BARS} の整数（持つ足の数の上限）です"
                )));
            }
        },
    };
    let (lots, lots_text) = lot_rules(object, place, expanded, programs)?;
    let all_exits = lots
        .as_ref()
        .is_some_and(|l| l.stop_all.is_some() || l.take_all.is_some() || l.max_bars_all.is_some());
    if exit.is_none()
        && stop.is_none()
        && take.is_none()
        && take_close.is_none()
        && max_bars.is_none()
        && !all_exits
    {
        return Err(invalid(format!(
            "{place} に出る方法がありません。exit、stop_loss、take_profit、take_profit_close、max_bars、stop_loss_all、take_profit_all、max_bars_all のどれかを書きます"
        )));
    }
    let (limit, limit_text) = limit_of(object.get("entry_limit"), side, expanded, programs)?;
    let (stop_entry, stop_entry_text) =
        stop_of(object.get("entry_stop"), side, expanded, programs)?;
    if limit.is_some() && stop_entry.is_some() {
        return Err(invalid(format!(
            "{place} の entry_limit と entry_stop は一緒に書けません（入り方は片方です）"
        )));
    }
    let limit = limit.or(stop_entry);
    let mut written = json!({
        "entry": entry_text,
        "exit": exit_text,
        "stop_loss": stop_text,
        "take_profit": take_text,
        "max_bars": max_bars,
    });
    // Written only when there (the id of a query without them stays what it was).
    for (key, text) in [
        ("stop_loss_close", stop_close_text),
        ("take_profit_close", take_close_text),
        ("stop_trail", trail_text),
        ("stop_breakeven", breakeven_text),
        ("stop_step", step_text),
        ("entry_limit", limit_text),
        ("entry_stop", stop_entry_text),
    ] {
        if !text.is_null() {
            written[key] = text;
        }
    }
    for (key, text) in lots_text {
        written[key] = text;
    }
    Ok((
        Some(Rules {
            entry: entry.expect("a required condition"),
            exit,
            stop,
            take,
            stop_close,
            take_close,
            trail,
            breakeven,
            step,
            max_bars,
            limit,
            lots,
        }),
        written,
    ))
}

/// Checks an `fx_trial` query and gives its canonical form (every default written out) and id.
pub fn compile(query: &Value) -> Result<FxTrial, QqlError> {
    // `rate(x, y)` is written out for the pair first (fx_rate.rs): the rules are compiled, and
    // the query is kept, as the closes it stands for.
    let written = crate::fx_rate::written_out(query)?;
    let query = written.as_ref().unwrap_or(query);
    let Value::Object(object) = query else {
        return Err(invalid("query はオブジェクトです"));
    };
    only_keys(
        object,
        &[
            "kind",
            "asset",
            "frame",
            "from",
            "to",
            "day_start",
            "spread_pips",
            "spread_bps",
            "let",
            "long",
            "short",
            "slippage_bps",
            "commission_rate",
            "carry_bps_per_day",
            "limit",
            "order",
            "strategy",
            "trade_stats",
            "horizons",
            "expected",
            "stop_first",
            "hours",
            "until",
            "intrabar",
        ],
        "fx_trial",
    )?;
    // The saved Strategy the rules were taken from (the Service fills `asset`, `frame`,
    // `let`, `long` and `short` from its script before this): kept as the query's own word
    // of where they came from. A query without it is written as before.
    let strategy = match object.get("strategy") {
        None | Some(Value::Null) => None,
        Some(Value::Object(named)) => {
            let id = named.get("id").and_then(Value::as_str);
            let version = named
                .get("version")
                .and_then(Value::as_u64)
                .filter(|v| (1..=u64::from(u32::MAX)).contains(v));
            match (id, version, named.len()) {
                (Some(id), Some(version), 2) => Some(json!({"id": id, "version": version})),
                _ => {
                    return Err(invalid(
                        "strategy は {\"id\": 保存したStrategyのid, \"version\": 版} です",
                    ));
                }
            }
        }
        _ => {
            return Err(invalid(
                "strategy は {\"id\": 保存したStrategyのid, \"version\": 版} です",
            ));
        }
    };
    let span = span(object)?;
    let (limit, newest_first) = limit_order(object)?;
    let field = |key: &str| object.get(key).unwrap_or(&Value::Null);
    let lets = strings(field("let"), "let")?;
    for (name, text) in &lets {
        if let Some(refusal) = name_refusal("let", name) {
            return Err(refusal);
        }
        crate::expr::reject_lookahead::<()>(text, &format!("let `{name}`"), &BTreeMap::new())?;
    }
    // A `let` is text put into the conditions; each is checked on its own too, so that a
    // wrong one is refused even when nothing reads it.
    let expanded = Lets::of(&lets)?;
    // The costs of a fill decide the result: they are not left to a default.
    let slippage_bps = match field("slippage_bps").as_f64() {
        Some(v) if v.is_finite() && (0.0..=1_000.0).contains(&v) => v,
        _ => {
            return Err(invalid(
                "slippage_bps が要ります（0以上1000以下。約定ごとに不利な向きへずらす幅で、1 は0.01%。BID と ASK の差はすでに入っているので、足さないなら 0）",
            ));
        }
    };
    // The broker's commission of a fill, as a share of its amount (GMO Coin's API orders:
    // 0.00002). Not given, or 0: none, and the query is the one written before the field was.
    let commission_rate = match field("commission_rate") {
        Value::Null => 0.0,
        given => match given.as_f64() {
            Some(v) if v.is_finite() && (0.0..=0.01).contains(&v) => v,
            _ => {
                return Err(invalid(
                    "commission_rate は 0 以上 0.01 以下の数です（約定ごとの手数料の、約定金額に対する割合。0.002% なら 0.00002。建てと決済の両方に掛かります。書かなければ手数料なし）",
                ));
            }
        },
    };
    // What a leveraged crypto position pays for every day it is carried over: the result of
    // a rule that holds over days depends on it, so it is not left to a default.
    let crypto = matches!(span.source, crate::fx::Source::Crypto { .. });
    let carry_bps_per_day = match (crypto, field("carry_bps_per_day")) {
        (false, Value::Null) => 0.0,
        (false, _) => {
            return Err(invalid(
                "carry_bps_per_day は暗号資産の asset（gmo.crypto.<銘柄>.m1）のときだけ書けます",
            ));
        }
        (true, given) => match given.as_f64() {
            Some(v) if v.is_finite() && (0.0..=100.0).contains(&v) => v,
            _ => {
                return Err(invalid(
                    "carry_bps_per_day が要ります（0以上100以下。建玉を日本時間 6:00 をまたいで持つたびに引く持ち越しの費用で、建てた値に対する割合。1 は0.01%。取引所の率が1日0.04%なら 4、引かないなら 0）",
                ));
            }
        },
    };
    let mut programs = Vec::new();
    let (long, long_text) = rules(field("long"), Side::Long, &expanded, &mut programs)?;
    let (short, short_text) = rules(field("short"), Side::Short, &expanded, &mut programs)?;
    if long.is_none() && short.is_none() {
        return Err(invalid(
            "long か short が要ります（{\"entry\": 条件, …}。両方書けば、買いからも売りからも入ります）",
        ));
    }
    let mut canonical = json!({
        "kind": "fx_trial",
        "asset": span.asset(),
        "frame": span.frame.name(),
        "from": jst_text(span.from),
        "to": jst_text(span.to),
        "day_start": span.day_start_text(),
        "let": lets,
        "long": long_text,
        "short": short_text,
        "slippage_bps": slippage_bps,
        "limit": limit,
        "order": if newest_first { "desc" } else { "asc" },
    });
    span.canonical_into(&mut canonical);
    if crypto {
        canonical["carry_bps_per_day"] = json!(carry_bps_per_day);
    }
    if let Some(strategy) = strategy {
        canonical["strategy"] = strategy;
    }
    if commission_rate > 0.0 {
        canonical["commission_rate"] = json!(commission_rate);
    }
    // Only `true` asks for it and is written (the id of a query without it stays what it was).
    let expected = match field("expected") {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => {
            canonical["expected"] = json!(true);
            true
        }
        _ => {
            return Err(invalid(
                "expected は true か false です（true: 入りの条件を外して、同じ向き・同じ時間帯のすべての足で建てた場合の平均と比べます）",
            ));
        }
    };
    if expected
        && [&long, &short]
            .into_iter()
            .flatten()
            .any(|r| r.lots.is_some())
    {
        return Err(invalid(
            "expected は、積み増し・部分決済の規則（add・scale_out・stop_loss_all・take_profit_all・max_bars_all）と一緒にはまだ使えません（比べる相手が1ロットの建玉の形のため）",
        ));
    }
    if expected
        && [&long, &short]
            .into_iter()
            .flatten()
            .any(|r| r.limit.is_some())
    {
        return Err(invalid(
            "expected は、entry_limit（指値で入る）・entry_stop（逆指値で入る）と一緒にはまだ使えません（注文が約定しない足があるため、比べる相手の形が決まっていません）",
        ));
    }
    // Only `true` is written, as `expected`.
    let stop_first = match field("stop_first") {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => {
            canonical["stop_first"] = json!(true);
            true
        }
        _ => {
            return Err(invalid(
                "stop_first は true か false です（true: 同じ足で損切りと利確の両方に届いたら、足の中の順番を読まずに損切りにします）",
            ));
        }
    };
    // Written only when asked for (the id of a query without it stays what it was).
    let hours = match hours_of(field("hours"))? {
        Some((hours, written)) => {
            if hours.zone != Zone::Japan && span.from < ZONE_FROM {
                return Err(invalid(
                    "hours の zone は 1996-01-01 以後の期間で使えます（それより前は夏時間の規則が違います）",
                ));
            }
            canonical["hours"] = written;
            Some(hours)
        }
        None => None,
    };
    // Written only when asked for.
    let until = match field("until") {
        Value::Null => None,
        written => {
            let at = written
                .as_str()
                .and_then(crate::fx::instant)
                .filter(|at| *at >= span.to)
                .ok_or_else(|| {
                    invalid(
                        "until は to かそれより後の時刻です（`YYYY-MM-DD` か `YYYY-MM-DDTHH:MM`、日本時間。その時刻から後の足を読みません: そこでまだ持っている建玉は、データの終わりと同じく取引に数えません）",
                    )
                })?;
            canonical["until"] = json!(crate::fx::jst_text(at));
            Some(at)
        }
    };
    // Written only when asked for.
    let intrabar = match field("intrabar") {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => {
            canonical["intrabar"] = json!(true);
            true
        }
        _ => {
            return Err(invalid(
                "intrabar は true か false です（true: 足が終わるのを待たず、1分足が終わるたびに、作りかけの足を最後の1本として規則を判断します）",
            ));
        }
    };
    let horizons = horizons_of(field("horizons"))?;
    if !horizons.is_empty() {
        canonical["horizons"] = json!(horizons);
    }
    let (stats, stat_columns) =
        match stats_of(field("trade_stats"), &horizons, &expanded, &mut programs)? {
            Some((stats, columns, written)) => {
                canonical["trade_stats"] = written;
                (Some(stats), columns)
            }
            None => (None, Vec::new()),
        };
    let others = crate::fx_search::frames_read(span.frame, &programs)?;
    if intrabar {
        let why = if span.frame == FxFrame::M1 {
            Some("1分足の frame では足の途中がありません。frame を長い足にします")
        } else if !others.is_empty() || programs.iter().any(|p| !p.pairs().is_empty()) {
            Some("別の足・別のペアを読む式はまだ使えません")
        } else if stats.is_some() || !horizons.is_empty() || expected {
            Some(
                "trade_stats・horizons・expected はまだ使えません（取引の足は1分足で数えるため、長い足の値と並べる形が決まっていません）",
            )
        } else if until.is_some() {
            Some("until はまだ使えません")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(invalid(format!("intrabar: {why}")));
        }
    }
    Ok(FxTrial {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        span,
        programs,
        sides: [long, short],
        slippage: slippage_bps / 10_000.0,
        fee: commission_rate,
        carry: carry_bps_per_day / 10_000.0,
        limit,
        newest_first,
        horizons,
        stats,
        stat_columns,
        expected,
        stop_first,
        intrabar,
        hours,
        until,
    })
}

/// The most bars the candidates of `expected` are followed over, all together.
const MAX_EXPECTED_STEPS: u64 = 400_000_000;

/// The means of a set of trades `expected` sets side by side.
#[derive(Clone, Copy, Default)]
struct Means {
    /// The trades (the strategy's), or the candidates' weights summed.
    weight: f64,
    pips: f64,
    outcome: f64,
    wins: f64,
    bars: f64,
}

impl Means {
    fn add(&mut self, weight: f64, of: &Means) {
        self.weight += weight;
        self.pips += weight * of.pips;
        self.outcome += weight * of.outcome;
        self.wins += weight * of.wins;
        self.bars += weight * of.bars;
    }

    fn of(t: &Trade, pip: f64) -> Means {
        Means {
            weight: 1.0,
            pips: t.pips(pip),
            outcome: t.outcome(),
            wins: f64::from(u8::from(t.pips(pip) > 0.0)),
            bars: (t.exit_bar - t.entry_bar + 1) as f64,
        }
    }

    /// The sums over the weight.
    fn mean(&self) -> Means {
        let over = |sum: f64| sum / self.weight;
        Means {
            weight: 1.0,
            pips: over(self.pips),
            outcome: over(self.outcome),
            wins: over(self.wins),
            bars: over(self.bars),
        }
    }

    fn json(&self) -> Value {
        json!({
            "mean_pips": known(self.pips),
            "mean_return": known(self.outcome),
            "win_rate": known(self.wins),
            "mean_bars": known(self.bars),
        })
    }
}

/// The hour (Japan's) of the bar a trade was entered in.
fn entry_hour(bars: Placed<'_>, entry_bar: usize) -> usize {
    (fx_clock(bars.open_times[entry_bar]).minute_of_day / 60) as usize
}

/// `expected` (docs/spec/qql.md §2.11): the strategy's trades beside what entering without
/// the entry condition would have done. Every bar of the period whose next bar is in an hour
/// (Japan's) the strategy entered that side in is a candidate: a position of that side is
/// opened there on its own (whatever else is held) and followed by the same ways out and
/// costs. A candidate weighs (the strategy's entries of its side and hour) / (the candidates
/// of that side and hour), so the weighted mean is the mean over every way of placing as many
/// entries in each hour as the strategy did. No random number is drawn.
fn expected_json(
    bars: FxBarsRef<'_>,
    sides: [Option<Signals<'_>>; 2],
    costs: (f64, f64, f64),
    period: std::ops::Range<usize>,
    trades: &[Trade],
    pip: f64,
    (inside, marks): (Option<Inside<'_>>, Option<&Marks>),
) -> Result<Value, QqlError> {
    let n = bars.len();
    // By side and hour: the strategy's trades, and the candidates'.
    let mut own = [[Means::default(); 24]; 2];
    for t in trades {
        own[t.side.index()][entry_hour(bars.into(), t.entry_bar)].add(1.0, &Means::of(t, pip));
    }
    let mut candidates = [[Means::default(); 24]; 2];
    let always = vec![1.0; n];
    let mut steps = 0u64;
    for side in Side::BOTH {
        let Some(rules) = sides[side.index()] else {
            continue;
        };
        let mut only = [None, None];
        only[side.index()] = Some(Signals {
            entry: &always,
            ..rules
        });
        for decided in period.clone() {
            if decided + 1 >= n {
                break;
            }
            let hour = entry_hour(bars.into(), decided + 1);
            if own[side.index()][hour].weight == 0.0 {
                continue;
            }
            let (closed, open, _) =
                simulate_from(bars, only, costs, decided..decided + 1, None, inside, marks);
            steps += match (closed.first(), open) {
                (Some(t), _) => {
                    candidates[side.index()][hour].add(1.0, &Means::of(t, pip));
                    (t.exit_bar - t.entry_bar + 1) as u64
                }
                // Not closed by the series' end: not a trade, as the strategy's is not.
                (None, Some(_)) => (n - decided - 1) as u64,
                (None, None) => 1,
            };
            if steps > MAX_EXPECTED_STEPS {
                return Err(QqlError::new(
                    "QQL_TOO_LARGE",
                    format!(
                        "expected は、候補の建玉を合わせて{MAX_EXPECTED_STEPS}本の足まで追います。期間を短くするか、長い足にするか、max_bars などで持つ長さを限ってください"
                    ),
                ));
            }
        }
    }
    let group = |which: &[Side]| {
        let (mut strategy, mut expected) = (Means::default(), Means::default());
        let mut count = 0.0;
        for side in which {
            for hour in 0..24 {
                let (mine, others) = (&own[side.index()][hour], &candidates[side.index()][hour]);
                if mine.weight > 0.0 && others.weight > 0.0 {
                    strategy.add(mine.weight, &mine.mean());
                    expected.add(mine.weight, &others.mean());
                    count += others.weight;
                }
            }
        }
        if strategy.weight == 0.0 {
            return json!({"trades": 0, "candidates": 0, "strategy": null, "expected": null, "difference": null});
        }
        let (strategy, expected) = (strategy.mean(), expected.mean());
        let difference = Means {
            weight: 1.0,
            pips: strategy.pips - expected.pips,
            outcome: strategy.outcome - expected.outcome,
            wins: strategy.wins - expected.wins,
            bars: strategy.bars - expected.bars,
        };
        json!({
            "trades": which.iter().map(|s| own[s.index()].iter().map(|m| m.weight).sum::<f64>()).sum::<f64>() as u64,
            "candidates": count as u64,
            "strategy": strategy.json(),
            "expected": expected.json(),
            "difference": difference.json(),
        })
    };
    let mut hours = Vec::new();
    for side in Side::BOTH {
        for hour in 0..24 {
            let (mine, others) = (&own[side.index()][hour], &candidates[side.index()][hour]);
            if mine.weight > 0.0 {
                let (strategy, expected) = (mine.mean().pips, others.mean().pips);
                hours.push(json!([
                    side.name(),
                    hour,
                    mine.weight as u64,
                    others.weight as u64,
                    known(strategy),
                    known(expected),
                    known(strategy - expected),
                ]));
            }
        }
    }
    let of = |side: Side| sides[side.index()].map(|_| group(&[side]));
    Ok(json!({
        "by": ["side", "entry_hour"],
        "all": group(&Side::BOTH),
        "long": of(Side::Long),
        "short": of(Side::Short),
        "hours": {
            "columns": ["side", "entry_hour", "trades", "candidates", "mean_pips", "expected_mean_pips", "difference_pips"],
            "rows": hours,
        },
        "bars_followed": steps,
        "bars_followed_limit": MAX_EXPECTED_STEPS,
    }))
}

/// A trade read again a fixed number of bars on, whatever closed it: in pips of the entry
/// price at the side the position leaves at (a long's BID, a short's ASK). The bars are
/// counted from the entry's (or the exit's) as 1, and the value is the close of the last of
/// them. NaN where the series ends before it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Later {
    /// The gain had the position been closed at the close of the `n`th bar from the entry's.
    after_entry: f64,
    /// The furthest for and against it in those bars (their highs and lows).
    best: f64,
    worst: f64,
    /// What keeping the position to the close of the `n`th bar from the exit's would have
    /// added to what the exit took (below 0: the exit was the better price).
    after_exit: f64,
}

impl Later {
    fn values(self) -> [f64; 4] {
        [self.after_entry, self.best, self.worst, self.after_exit]
    }
}

fn later(bars: Placed<'_>, t: &Trade, pip: f64, n: usize) -> Later {
    let quotes = match t.side {
        Side::Long => &bars.bid,
        Side::Short => &bars.ask,
    };
    let gain = |price: f64| match t.side {
        Side::Long => (price - t.entry_price) / pip,
        Side::Short => (t.entry_price - price) / pip,
    };
    let last = t.entry_bar + n - 1;
    let (after_entry, best, worst) = if last < bars.len() {
        let (mut best, mut worst) = (f64::NEG_INFINITY, f64::INFINITY);
        for bar in t.entry_bar..=last {
            for of_bar in &quotes[..3] {
                let g = gain(of_bar[bar]);
                (best, worst) = (best.max(g), worst.min(g));
            }
        }
        (gain(quotes[3][last]), best, worst)
    } else {
        (f64::NAN, f64::NAN, f64::NAN)
    };
    let kept = t.exit_bar + n - 1;
    let after_exit = if kept < bars.len() {
        gain(quotes[3][kept]) - t.pips(pip)
    } else {
        f64::NAN
    };
    Later {
        after_entry,
        best,
        worst,
        after_exit,
    }
}

/// The share of the furthest the price went for a trade that its exit took: the gain over
/// `best_pips` (NaN when the price never went for it).
fn captured(t: &Trade, best: f64, pip: f64) -> f64 {
    if best > 0.0 {
        t.pips(pip) / best
    } else {
        f64::NAN
    }
}

/// A number, or null where it is not known.
fn known(value: f64) -> Value {
    if value.is_finite() {
        number(value)
    } else {
        Value::Null
    }
}

/// The table `trade_stats` asks for, over every trade (not bound by `limit`).
fn stats_table(
    spec: &TradeStats,
    horizons: &[usize],
    // The values of `trade_stats.columns` at every bar, and whether each is a condition.
    own: &[(Vec<f64>, bool)],
    series: &Bars<'_>,
    trades: &[Trade],
    pair: &str,
    pip: f64,
) -> Value {
    let days: Vec<String> = trades
        .iter()
        .map(|t| {
            let bars = series.near(t.entry_bar);
            Date(fx_clock(bars.open_times[t.entry_bar]).day).to_string()
        })
        .collect();
    let rows: Vec<StatRow> =
        trades
            .iter()
            .zip(&days)
            .map(|(t, day)| {
                let bars = series.near(t.entry_bar);
                let e = excursion(bars, t, pip);
                let (entered, left) = (
                    fx_clock(bars.open_times[t.entry_bar]),
                    fx_clock(bars.open_times[t.exit_bar]),
                );
                let held = (t.exit_bar - t.entry_bar + 1) as f64;
                let flag = |b: bool| f64::from(u8::from(b));
                let reason = Reason::ALL
                    .iter()
                    .position(|r| *r == t.reason)
                    .expect("a reason");
                StatRow {
                    instrument: pair,
                    buy_date: day,
                    ret: t.outcome(),
                    sessions: held,
                    open: false,
                    drawdown: e.worst * pip / t.entry_price,
                    runup: e.best * pip / t.entry_price,
                    close_drawdown: f64::NAN,
                    // In the order of `stat_names`.
                    cells: [
                        t.side.index() as f64,
                        reason as f64,
                        t.pips(pip),
                        held,
                        e.best,
                        e.best_bar as f64,
                        e.worst,
                        e.worst_bar as f64,
                        spread_pips(bars, t.entry_bar, pip),
                        spread_pips(bars, t.exit_bar, pip),
                        f64::from(entered.minute_of_day / 60),
                        f64::from(left.minute_of_day / 60),
                        f64::from(entered.weekday),
                        flag(t.pips(pip) > 0.0),
                        flag(both_reached(t)),
                        captured(t, e.best, pip),
                        waited_bars(t),
                        decided_spread_pips(bars, t, pip),
                    ]
                    .into_iter()
                    .chain(
                        horizons
                            .iter()
                            .flat_map(|n| later(bars, t, pip, *n).values()),
                    )
                    // At the bar the entry was decided at: for a limit order the bar it was put
                    // at, not the one before its fill (what came while it waited was not known).
                    .chain(own.iter().map(|(values, _)| {
                        t.decided_bar.map_or(f64::NAN, |decided| values[decided])
                    }))
                    .collect(),
                }
            })
            .collect();
    let conditions: Vec<bool> = STAT_COLUMNS
        .iter()
        .map(|(_, c)| *c)
        .chain(std::iter::repeat_n(false, 4 * horizons.len()))
        .chain(own.iter().map(|(_, condition)| *condition))
        .collect();
    let mut table = trade_stats::run(spec, &rows, &conditions);
    // The side and the reason are shown by their names.
    let named = |label: &str| {
        table["group_by"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|k| k == label))
    };
    let (by_side, by_reason) = (named("side"), named("reason"));
    for row in table["rows"].as_array_mut().into_iter().flatten() {
        if by_side && let Some(code) = row["side"].as_f64() {
            row["side"] = json!(if code == 0.0 { Side::Long } else { Side::Short }.name());
        }
        if by_reason && let Some(code) = row["reason"].as_f64() {
            row["reason"] = json!(Reason::ALL[code as usize].code());
        }
    }
    table
}

/// The numbers of a set of trades, in the order they were closed.
/// How far a trade's price went for it and against it while it was held, in pips of the entry
/// price, and at which bar of the trade (1 is the entry's bar). Read at the side the position
/// leaves at (a long's BID, a short's ASK): the highs and lows of the bars before the exit's,
/// then of the exit's bar only its open and the exit price (what the bar did after a stop or a
/// take-profit was filled, or before it in an order the bar does not tell, is not counted).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Excursion {
    best: f64,
    best_bar: usize,
    worst: f64,
    worst_bar: usize,
}

fn excursion<'a>(bars: impl Into<Placed<'a>>, t: &Trade, pip: f64) -> Excursion {
    let bars = bars.into();
    let quotes = match t.side {
        Side::Long => &bars.bid,
        Side::Short => &bars.ask,
    };
    excursion_over(quotes, t, pip, extremes(quotes, t, pip))
}

/// The gain of a price for a trade, in pips of the entry price: a long gains when the price
/// rises, a short when it falls.
fn gain_of(t: &Trade, pip: f64, price: f64) -> f64 {
    match t.side {
        Side::Long => (price - t.entry_price) / pip,
        Side::Short => (t.entry_price - price) / pip,
    }
}

/// The three quotes of each bar a trade was held over (before its exit's), each bar in turn,
/// in pieces of memory: the open, the high and the low of the bars `[from, to)`, where the
/// closure is called with the bar of the first and the three pieces, of one length.
fn each_piece<'a>(
    quotes: &[Cells<'a, f64>; 4],
    from: usize,
    to: usize,
    mut call: impl FnMut(usize, [&'a [f64]; 3]) -> bool,
) {
    let mut bar = from;
    while bar < to {
        let mut pieces = [
            quotes[0].piece(bar, to),
            quotes[1].piece(bar, to),
            quotes[2].piece(bar, to),
        ];
        let n = pieces[0].len().min(pieces[1].len()).min(pieces[2].len());
        for piece in &mut pieces {
            *piece = &piece[..n];
        }
        if !call(bar, pieces) {
            return;
        }
        bar += n;
    }
}

/// The best and the worst gain of the bars before the exit's, and the bar of each, found
/// without a gain made for each price: the highest and the lowest price of those bars (open,
/// high, low) are read at once, and the best and the worst gain are the gains of those (a gain
/// is a non-decreasing function of the price for a long and a non-increasing one for a
/// short, so the gain of an extreme price is the extreme gain). The bar of each is the first
/// (bar by bar, open, high, low) with the same gain, which is the first with a price from the
/// extreme to the nearest price of another gain, found by steps of one place of the number.
/// What [`excursion_walk`] makes, to the bit. `None` where that is not so plain: no bar
/// before the exit's, a price that is not a finite number above zero (a missing one is
/// skipped as the walk skips it, a bar of nothing else is none), a gain that is not finite,
/// or more than 64 prices of one gain; the walk is made then.
fn extremes(quotes: &[Cells<'_, f64>; 4], t: &Trade, pip: f64) -> Option<Excursion> {
    let (from, to) = (t.entry_bar, t.exit_bar);
    if from >= to {
        return None;
    }
    // A missing price (NaN) is greater and less than none (it is passed), and the first bar (of the trade, 1 at
    // its entry) of the highest price and of the lowest is kept with them: a price replaces them only when it is
    // beyond them, so the bar is that of the first.
    let (mut hi, mut lo) = (f64::NEG_INFINITY, f64::INFINITY);
    let (mut hi_bar, mut lo_bar) = (0, 0);
    each_piece(quotes, from, to, |bar, [open, high, low]| {
        let first_bar = bar - from + 1;
        for (i, ((&a, &b), &c)) in open.iter().zip(high).zip(low).enumerate() {
            // The highest and the lowest of the bar's three prices (a missing one is passed by `max` and `min`),
            // so that each bar asks the two kept values once, not once for each price: the bar is the first with a
            // price beyond them either way.
            let (up, down) = (a.max(b).max(c), a.min(b).min(c));
            if up > hi {
                (hi, hi_bar) = (up, first_bar + i);
            }
            if down < lo {
                (lo, lo_bar) = (down, first_bar + i);
            }
        }
        true
    });
    if !(lo > 0.0 && hi.is_finite()) {
        return None;
    }
    let long = matches!(t.side, Side::Long);
    let (best_price, worst_price) = if long { (hi, lo) } else { (lo, hi) };
    let (best_kept, worst_kept) = if long {
        (hi_bar, lo_bar)
    } else {
        (lo_bar, hi_bar)
    };
    let (best, worst) = (gain_of(t, pip, best_price), gain_of(t, pip, worst_price));
    if !(best.is_finite() && worst.is_finite()) {
        return None;
    }
    // The first bar (of the trade, 1 at its entry) with a price of the gain `gain`, those
    // prices being `price` and the ones next to it, up (`upwards`) or down, of that gain.
    let first = |price: f64, gain: f64, upwards: bool, kept: usize| -> Option<usize> {
        let mut edge = price;
        for step in 0..=64 {
            if step == 64 {
                return None;
            }
            let bits = if upwards {
                edge.to_bits() + 1
            } else {
                edge.to_bits() - 1
            };
            let next = f64::from_bits(bits);
            if next.is_finite() && next > 0.0 && gain_of(t, pip, next) == gain {
                edge = next;
            } else {
                break;
            }
        }
        if edge == price {
            // The first bar with a price at or beyond the extreme is the first bar of the extreme.
            return Some(kept);
        }
        let mut found = None;
        each_piece(quotes, from, to, |bar, pieces| {
            for i in 0..pieces[0].len() {
                for piece in pieces {
                    let x = piece[i];
                    if (upwards && x <= edge) || (!upwards && x >= edge) {
                        found = Some(bar + i - from + 1);
                        return false;
                    }
                }
            }
            true
        });
        found
    };
    // The best price is the highest for a long (steps down), the lowest for a short (up);
    // the worst the other way round.
    Some(Excursion {
        best,
        best_bar: first(best_price, best, !long, best_kept)?,
        worst,
        worst_bar: first(worst_price, worst, long, worst_kept)?,
    })
}

/// [`excursion`], the bars before the exit's read price by price (`ranged` none) or the
/// result of [`extremes`] for them (`ranged`), then the exit's bar's open and the exit price.
fn excursion_over(
    quotes: &[Cells<'_, f64>; 4],
    t: &Trade,
    pip: f64,
    ranged: Option<Excursion>,
) -> Excursion {
    let mut found = ranged.unwrap_or(Excursion {
        best: f64::NEG_INFINITY,
        best_bar: 1,
        worst: f64::INFINITY,
        worst_bar: 1,
    });
    let mut see = |price: f64, bar: usize| {
        let g = gain_of(t, pip, price);
        if g > found.best {
            (found.best, found.best_bar) = (g, bar - t.entry_bar + 1);
        }
        if g < found.worst {
            (found.worst, found.worst_bar) = (g, bar - t.entry_bar + 1);
        }
    };
    if ranged.is_none() {
        for bar in t.entry_bar..t.exit_bar {
            for of_bar in &quotes[..3] {
                see(of_bar[bar], bar);
            }
        }
    }
    see(quotes[0][t.exit_bar], t.exit_bar);
    see(t.exit_price, t.exit_bar);
    found
}

/// [`excursion`] by the walk over every price of every bar before the exit's: what the
/// quicker reading of [`extremes`] is to give the same as.
#[cfg(test)]
fn excursion_walk<'a>(bars: impl Into<Placed<'a>>, t: &Trade, pip: f64) -> Excursion {
    let bars = bars.into();
    let quotes = match t.side {
        Side::Long => &bars.bid,
        Side::Short => &bars.ask,
    };
    excursion_over(quotes, t, pip, None)
}

/// A trade that ended inside a bar whose range reached the stop and the take-profit both
/// (a bar that opened beyond one of them is not one).
fn both_reached(t: &Trade) -> bool {
    t.order.is_some()
}

/// The BID–ASK spread of a bar's open, in pips.
fn spread_pips(bars: Placed<'_>, bar: usize, pip: f64) -> f64 {
    (bars.ask[0][bar] - bars.bid[0][bar]) / pip
}

/// The bars a trade's entry waited over after the first it could fill in: 0 for a fill at
/// the next open and for a limit order filled in the bar after the one it was decided at.
fn waited_bars(t: &Trade) -> f64 {
    t.decided_bar
        .map_or(f64::NAN, |decided| (t.entry_bar - decided - 1) as f64)
}

/// The spread at the close of the bar a trade's entry was decided at: what was known when
/// the order was put.
fn decided_spread_pips(bars: Placed<'_>, t: &Trade, pip: f64) -> f64 {
    t.decided_bar.map_or(f64::NAN, |decided| {
        (bars.ask[3][decided] - bars.bid[3][decided]) / pip
    })
}

/// The time of the bar a trade's entry was decided at the close of.
fn decided_time(bars: Placed<'_>, t: &Trade) -> Value {
    t.decided_bar.map_or(Value::Null, |decided| {
        json!(jst_text(bars.open_times[decided]))
    })
}

#[cfg(test)]
fn summary(bars: &Bars<'_>, trades: &[&Trade], pip: f64, flags: (bool, bool, bool)) -> Value {
    let read: Vec<(&Trade, Excursion)> = trades
        .iter()
        .map(|t| (*t, excursion(bars.near(t.entry_bar), t, pip)))
        .collect();
    summary_of(&read, pip, flags)
}

/// The summary of trades with their excursions already read ([`excursion`]): a trade is in
/// the summary of all and of its side, and its excursion is read once.
fn summary_of(trades: &[(&Trade, Excursion)], pip: f64, flags: (bool, bool, bool)) -> Value {
    let mut tally = Tally::new(pip);
    for (trade, excursion) in trades {
        tally.push_read(trade, *excursion);
    }
    tally.said(flags)
}

/// A sum of values taken one at a time, in order: what summing them in a list gives.
#[derive(Clone, Copy)]
struct Summed {
    sum: f64,
    n: usize,
}

impl Summed {
    fn new() -> Summed {
        Summed {
            sum: [0.0f64; 0].iter().sum(),
            n: 0,
        }
    }

    fn push(&mut self, value: f64) {
        self.sum += value;
        self.n += 1;
    }

    fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / self.n as f64)
    }
}

/// The summary of trades taken one at a time in the order closed ([`summary`] of the list
/// of them): of a trade it keeps its return and its gain in pips (the medians read them
/// all), and counts and sums beside.
struct Tally {
    pip: f64,
    outcomes: Vec<f64>,
    pips: Vec<f64>,
    /// The run of losing trades one after another now, and the longest.
    streak: u64,
    longest: u64,
    win_pips: Summed,
    loss_pips: Summed,
    /// The running sum of the pips, its highest point so far and the deepest fall from it.
    pips_run: (f64, f64, f64),
    wins: Summed,
    losses: Summed,
    /// As `pips_run`, of the returns.
    run: (f64, f64, f64),
    bars: Summed,
    reasons: [usize; Reason::COUNT],
    best: Summed,
    worst: Summed,
    both: usize,
    orders: [usize; 4],
    moved: usize,
    /// The pips of the trades stopped out after their stop was moved.
    stopped_after_move: Summed,
}

impl Tally {
    fn new(pip: f64) -> Tally {
        Tally {
            pip,
            outcomes: Vec::new(),
            pips: Vec::new(),
            streak: 0,
            longest: 0,
            win_pips: Summed::new(),
            loss_pips: Summed::new(),
            pips_run: (0.0, 0.0, 0.0),
            wins: Summed::new(),
            losses: Summed::new(),
            run: (0.0, 0.0, 0.0),
            bars: Summed::new(),
            reasons: [0; Reason::COUNT],
            best: Summed::new(),
            worst: Summed::new(),
            both: 0,
            orders: [0; 4],
            moved: 0,
            stopped_after_move: Summed::new(),
        }
    }

    /// The next trade closed. `bars`: those the trade's bars are of.
    fn push<'a>(&mut self, bars: impl Into<Placed<'a>>, t: &Trade) {
        let excursion = excursion(bars, t, self.pip);
        self.push_read(t, excursion);
    }

    /// The next trade closed, with its excursion read (what [`excursion`] gives for it).
    fn push_read(&mut self, t: &Trade, excursion: Excursion) {
        let follow = |(total, peak, drawdown): &mut (f64, f64, f64), value: f64| {
            *total += value;
            *peak = peak.max(*total);
            *drawdown = drawdown.max(*peak - *total);
        };
        let (outcome, pips) = (t.outcome(), t.pips(self.pip));
        // The longest run of losing trades one after another, in the order closed.
        self.streak = if pips < 0.0 { self.streak + 1 } else { 0 };
        self.longest = self.longest.max(self.streak);
        // The same statistics of the gains in pips (a win in the return is a win in pips).
        if pips > 0.0 {
            self.win_pips.push(pips);
        }
        if pips < 0.0 {
            self.loss_pips.push(pips);
        }
        follow(&mut self.pips_run, pips);
        if outcome > 0.0 {
            self.wins.push(outcome);
        }
        if outcome < 0.0 {
            self.losses.push(outcome);
        }
        // The deepest fall of the running sum of the returns from its highest point so far
        // (the sum starts at 0).
        follow(&mut self.run, outcome);
        self.outcomes.push(outcome);
        self.pips.push(pips);
        self.bars.push((t.exit_bar - t.entry_bar + 1) as f64);
        for (count, reason) in self.reasons.iter_mut().zip(Reason::ALL) {
            *count += usize::from(t.reason == reason);
        }
        self.best.push(excursion.best);
        self.worst.push(excursion.worst);
        self.both += usize::from(both_reached(t));
        for (count, basis) in self.orders.iter_mut().zip(Basis::ALL) {
            *count += usize::from(t.order == Some(basis));
        }
        self.moved += usize::from(t.moved);
        if t.moved && t.reason == Reason::Stop {
            self.stopped_after_move.push(pips);
        }
    }

    fn said(self, (closes, moves, timed): (bool, bool, bool)) -> Value {
        let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
        let n = self.outcomes.len();
        let (mean_return, mean_pips) = (mean(&self.outcomes), mean(&self.pips));
        // What is told of the outcomes and of the pips is the middle one and the two ends: they are picked out
        // (the order of the values is not needed), the same figures as the ones of the values sorted.
        let (mut sorted_pips, mut sorted) = (self.pips, self.outcomes);
        let (median_pips, median) = (median_of(&mut sorted_pips), median_of(&mut sorted));
        let ends = |values: &[f64]| {
            (
                values.iter().copied().min_by(f64::total_cmp),
                values.iter().copied().max_by(f64::total_cmp),
            )
        };
        let ((worst_pips, best_pips), (worst, best)) = (ends(&sorted_pips), ends(&sorted));
        let (gross_profit, gross_loss) = (self.wins.sum, -self.losses.sum);
        // The exits by the close are counted when a side has such a level (the summary of a
        // query without one stays what it was).
        let reasons: Map<String, Value> = Reason::ALL
            .iter()
            .zip(self.reasons)
            .filter(|(reason, _)| {
                closes || !matches!(reason, Reason::StopClose | Reason::TakeClose)
            })
            .filter(|(reason, _)| timed || **reason != Reason::Time)
            // What only a trade of several lots ends with: written when there is one.
            .filter(|(reason, count)| *count > 0 || !Reason::OF_LOTS.contains(reason))
            .map(|(reason, count)| (reason.code().to_owned(), json!(count)))
            .collect();
        let mut summary = json!({
            "trades": n,
            "wins": self.wins.n,
            "losses": self.losses.n,
            "win_rate": (n > 0).then(|| self.wins.n as f64 / n as f64),
            "sum_return": self.run.0,
            "mean_return": mean_return,
            "median_return": (n > 0).then_some(median),
            "mean_win": self.wins.mean(),
            "mean_loss": self.losses.mean(),
            "gross_profit": gross_profit,
            "gross_loss": gross_loss,
            "profit_factor": (gross_loss > 0.0).then(|| gross_profit / gross_loss),
            "best": best,
            "worst": worst,
            "max_drawdown": self.run.2,
            "sum_pips": self.pips_run.0,
            "mean_pips": mean_pips,
            "median_pips": (n > 0).then_some(median_pips),
            "mean_win_pips": self.win_pips.mean(),
            "mean_loss_pips": self.loss_pips.mean(),
            "best_pips": best_pips,
            "worst_pips": worst_pips,
            "max_drawdown_pips": self.pips_run.2,
            "mean_bars": self.bars.mean(),
            "reasons": reasons,
            "max_losing_streak": self.longest,
            "mean_best_pips": self.best.mean(),
            "mean_worst_pips": self.worst.mean(),
            "stop_and_take_in_one_bar": self.both,
            "in_bar_order": Basis::ALL
                .into_iter()
                .zip(self.orders)
                .map(|(basis, told)| (basis.code().to_owned(), json!(told)))
                .collect::<Map<String, Value>>(),
        });
        // Counted when a side moves its stop (the summary of a query without stays what it
        // was).
        if moves {
            summary["stop_moves"] = json!({
                "moved": self.moved,
                "stopped_after_move": self.stopped_after_move.n,
                "mean_pips_stopped_after_move": self.stopped_after_move.mean(),
            });
        }
        summary
    }
}

/// The trial's bars and what the rules did on them.
struct Outcome<'a> {
    bars: Bars<'a>,
    trades: Vec<Trade>,
    open: Option<Open>,
    counts: Counts,
    /// The first bar of the period and the one after its last.
    period: std::ops::Range<usize>,
    held_bytes: usize,
    carried: Carried,
    /// The stop and the take-profit of the entry the last bar decided ([`Pending::Entry`]),
    /// as distances from the price it will be filled at.
    waiting: (Option<f64>, Option<f64>),
    /// The values of `trade_stats.columns` at every bar, and whether each is a condition.
    stat_columns: Vec<(Vec<f64>, bool)>,
    /// `expected`, when the query asks for it and the caller reads it.
    expected: Option<Value>,
    /// The legs of the trades the answer shows (by their place among all the trades), when a
    /// side may hold several lots and the series is held whole.
    legs: Vec<(usize, Vec<crate::fx_book::Leg>)>,
    /// The series of the period by their fills, the one still held last (for the calls of
    /// lots).
    series: Vec<Series>,
    spent: Spent,
    /// With `intrabar`: the entries decided in a bar of the frame that has ended, and how
    /// many of them the bar's close would not have decided (its cell at the bar's last minute
    /// is not true).
    repaint: Option<(u64, u64)>,
}

/// Where the time of working out the calls went ([`calls_resumed_timed`]), in microseconds,
/// and over how many bars of the frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Spent {
    pub bars: usize,
    /// Reading the bars (the view's, the tail's and those of the longer frames).
    pub bars_us: u64,
    /// Evaluating the expressions over them.
    pub columns_us: u64,
    /// Following the rules.
    pub rules_us: u64,
}

/// What a run that goes on from a recorded call ([`calls_resumed`]) took over from it.
#[derive(Default)]
struct Carried {
    /// The recorded call again, with its fill once the bar is there.
    calls: Vec<Call>,
    /// The entry bar of the position taken over: its entry is the record's, not a new call.
    entry: Option<usize>,
}

fn outcome<'a>(
    view: &'a View,
    query: &FxTrial,
    tails: &Tails<'_>,
    last: Option<&Call>,
    // Whether `expected` is worked out (only the result reads it).
    baseline: bool,
    times: Option<Times<'_>>,
) -> Result<Outcome<'a>, QqlError> {
    outcome_over(view, query, tails, last, baseline, times, Hand::Read)
}

/// The bars an outcome is worked out over.
enum Hand<'a> {
    /// Read here, into a copy.
    Read,
    /// The view's own where they are when they can be read so ([`Runs`]: 1-minute bars,
    /// expressions that read only the last bars of that series, no `until`, no `expected`),
    /// read into a copy otherwise.
    Where,
    /// Those another read, from a bar on, with the trial's expressions already worked out
    /// over them (a column of each of its programs, in order).
    Lent(FxBarsRef<'a>, Vec<BarColumn>),
    /// The 1-minute bars of a trial that judges a bar in the making (`intrabar`), the cells of
    /// its expressions at each of them (a column of each program, in order), and the bar of
    /// the longer frame each minute is made into.
    Made(FxBars, Vec<BarColumn>, Vec<u32>),
}

/// The bars an outcome is over: read for it, or those of the one who read them, where they
/// are.
enum Bars<'a> {
    Own(FxBars),
    Lent(FxBarsRef<'a>),
    /// The 1-minute bars where the view holds them, not copied.
    Where(Runs<'a>),
}

impl Bars<'_> {
    /// The bars, when they are held whole.
    fn whole(&self) -> Option<FxBarsRef<'_>> {
        match self {
            Bars::Own(bars) => Some(bars.as_ref()),
            Bars::Lent(bars) => Some(*bars),
            Bars::Where(_) => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Bars::Own(bars) => bars.len(),
            Bars::Lent(bars) => bars.len(),
            Bars::Where(runs) => runs.len(),
        }
    }

    /// The bars that begin before `time`.
    fn before(&self, time: i64) -> usize {
        match (self.whole(), self) {
            (Some(bars), _) => bars.open_times.partition_point(|open| *open < time),
            (None, Bars::Where(runs)) => runs.before(time),
            (None, _) => 0,
        }
    }

    /// The series read by place, with the bars around bar `bar` at hand: all of a series
    /// held whole, those of `bar`'s run of one read where it is.
    fn near(&self, bar: usize) -> Placed<'_> {
        match self {
            Bars::Own(bars) => bars.as_ref().into(),
            Bars::Lent(bars) => (*bars).into(),
            Bars::Where(runs) => runs.near(bar),
        }
    }
}

/// The outcome of a trial that judges a bar in the making (`intrabar`, docs/spec/qql.md
/// 2.11e): its expressions are worked out at every minute with the bar of the frame made so
/// far as the last bar ([`crate::fx_forming`]), and the rules are followed over the minutes,
/// an entry decided once in each bar of the frame.
fn intrabar_over<'a>(
    view: &'a View,
    query: &FxTrial,
    tails: &Tails<'_>,
    last: Option<&Call>,
    baseline: bool,
    times: Option<Times<'_>>,
) -> Result<Outcome<'a>, QqlError> {
    let unwalled = tails;
    let tails = &query.walled(tails);
    let span = &query.span;
    span.check(view)?;
    let programs: Vec<&BarProgram> = query.programs.iter().collect();
    let primary = tails.bars(view, span, (span.pair, span.frame), (i64::MIN, i64::MAX));
    // Gone on from a record: the bars from the minute the last call was judged in on (the
    // expressions are worked out from there, not from the period's first minute).
    let mut worked = *span;
    if let Some(last) = last {
        let judged = last.decided - 60_000_000;
        worked.from = worked
            .from
            .max(last.filled.map_or(judged, |f| f.min(judged)));
    }
    // The minutes read are those of the period, from the start of the bar of the frame that
    // holds its first minute (the bars before are the frame's own bars): a short period of a
    // long history is read short.
    let first = primary
        .open_times
        .partition_point(|b| *b <= worked.from)
        .saturating_sub(1);
    let began = primary.open_times.get(first).copied().unwrap_or(i64::MIN);
    let mut minutes = tails.bars(view, span, (span.pair, FxFrame::M1), (began, span.to));
    // What the minutes and their cells take is the trial's own: refuse before working it out.
    let held_bytes = minutes.open_times.len()
        * (BAR_BYTES + CELL_BYTES * programs.len() + CELL_BYTES * TRANSIENT_COLUMNS);
    if held_bytes > HELD_BYTES {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "intrabar は{}本の1分足と式の列を持つと約{}MBの見込みで、上限の{}MBを超えます。期間を短くします",
                minutes.open_times.len(),
                held_bytes / 1_000_000,
                HELD_BYTES / 1_000_000
            ),
        ));
    }
    let (skip, end, columns) =
        crate::fx_forming::evaluate_forming(view, &worked, &primary, minutes.as_ref(), &programs)?;
    minutes.open_times.truncate(end);
    minutes.minutes.truncate(end);
    for v in 0..4 {
        minutes.bid[v].truncate(end);
        minutes.ask[v].truncate(end);
    }
    minutes.open_times.drain(..skip);
    minutes.minutes.drain(..skip);
    for v in 0..4 {
        minutes.bid[v].drain(..skip);
        minutes.ask[v].drain(..skip);
    }
    let groups: Vec<u32> = minutes
        .open_times
        .iter()
        .map(|t| (primary.open_times.partition_point(|b| b <= t) - 1) as u32)
        .collect();
    drop(primary);
    outcome_over(
        view,
        query,
        unwalled,
        last,
        baseline,
        times,
        Hand::Made(minutes, columns, groups),
    )
}

/// The bars a trial reads, read once for the trials that read the same ([`briefs`]).
struct Read {
    bars: FxBars,
    upper: Vec<crate::fx_search::Beside>,
}

impl Read {
    fn of(view: &View, query: &FxTrial, tails: &Tails<'_>) -> Result<Read, QqlError> {
        let tails = &query.walled(tails);
        let span = &query.span;
        span.check(view)?;
        let programs: Vec<&BarProgram> = query.programs.iter().collect();
        Ok(Read {
            // Every bar the view holds, as in `fx_search`: a condition's value at a bar does
            // not depend on the period.
            bars: tails.bars(view, span, (span.pair, span.frame), (i64::MIN, i64::MAX)),
            upper: upper_bars(view, span, &programs, tails)?,
        })
    }
}

impl Read {
    /// The bars from bar `from` on, where they are: for a trial followed over them alone
    /// with its expressions worked out for those bars
    /// ([`crate::fx_search::evaluate_from`]).
    fn window_from(&self, from: usize) -> FxBarsRef<'_> {
        self.bars.as_ref().from(from)
    }
}

/// Reads the bars a judgement of `query` reads (its frame's and the longer frames', over
/// everything the view holds), so that what the Data Plane keeps of them once made is there
/// before the first judgement. How many bars of the frame.
pub fn read_ahead(view: &View, query: &FxTrial) -> Result<usize, QqlError> {
    Read::of(view, query, &Tails::default()).map(|read| read.bars.len())
}

/// A side's rules read from the columns of the trial's programs (in order).
fn signals_of<'a>(rules: &Option<Rules>, columns: &'a [BarColumn]) -> Option<Signals<'a>> {
    signals_over(rules, columns, 1, None, None)
}

/// Whether a rule that moves its stop while the position is held (`stop_trail`, `stop_breakeven`) leaves the entry
/// and the exit as signs. Not on aarch64: measured on an Apple M1 (旧Issue 2280, the same answers), such a sweep is
/// 6 to 8% slower from signs than from columns of cells (the held bars read a sign each, no stretch is passed), and
/// 1 to 2% over the columns of cells. On x86-64 it is 0.87 (Linux) and 0.82 (Windows) of the time of the columns of
/// cells. Which of the two roads is taken does not change the answer (`tests/fx_sweep_packed.rs`).
const PACK_MOVING_STOPS: bool = !cfg!(target_arch = "aarch64");

/// [`PACK_MOVING_STOPS`], for the tests.
pub fn packs_moving_stops() -> bool {
    PACK_MOVING_STOPS
}

/// Whether a side's rules read nothing of the columns but the entry and the exit (no level of its own made
/// from an expression, no lots): the entry and the exit can then be left as signs ([`packed_signals_of`]).
fn packable(rules: &Option<Rules>) -> bool {
    let fixed = |level: Option<Level>| !matches!(level, Some(Level::Expr(_)));
    rules.as_ref().is_none_or(|rules| {
        rules.lots.is_none()
            && (PACK_MOVING_STOPS || (rules.trail.is_none() && rules.breakeven.is_none()))
            && [
                rules.stop,
                rules.take,
                rules.stop_close,
                rules.take_close,
                rules.trail,
                rules.breakeven,
            ]
            .into_iter()
            .all(fixed)
            && rules.limit.is_none_or(|limit| fixed(Some(limit.offset)))
    })
}

/// [`signals_of`] for the columns of a [`qrp_dsl::PackedSet`] (`first` is the first of the trial's columns
/// in it): the side's rules, which must be [`packable`], with its entry and exit as signs.
fn packed_signals_of<'a>(
    rules: &Option<Rules>,
    set: &'a qrp_dsl::PackedSet,
    first: usize,
) -> Option<Signals<'a>> {
    let mut signals = signals_over(rules, &[], 1, None, None)?;
    let rules = rules.as_ref()?;
    signals.packed = Some(PackedSignals {
        entry: set.column(first + rules.entry),
        exit: rules.exit.map(|p| set.column(first + p)),
    });
    Some(signals)
}

/// [`signals_of`] for rules of a longer frame followed over its minutes (`intrabar`): the
/// bars they count (`max_bars`, the bars an order waits, `max_bars_all`) are `scale` bars
/// each, and an entry is decided once in each of the `once` groups.
fn signals_over<'a>(
    rules: &Option<Rules>,
    columns: &'a [BarColumn],
    scale: usize,
    once: Option<&'a [u32]>,
    once_from: Option<u32>,
) -> Option<Signals<'a>> {
    rules.as_ref().map(|rules| {
        let distance = |level: Option<Level>| {
            level.map(|level| match level {
                Level::Fixed(v) => Distance::Fixed(v),
                Level::Expr(p) => Distance::Column(&columns[p].values),
            })
        };
        Signals {
            // (No columns are given for a side left as signs: [`packed_signals_of`].)
            entry: columns.get(rules.entry).map_or(&[], |c| &c.values),
            exit: rules
                .exit
                .and_then(|p| columns.get(p))
                .map(|c| c.values.as_slice()),
            packed: None,
            stop: distance(rules.stop),
            take: distance(rules.take),
            stop_close: distance(rules.stop_close),
            take_close: distance(rules.take_close),
            trail: distance(rules.trail),
            breakeven: distance(rules.breakeven),
            step: rules.step,
            max_bars: rules.max_bars.map(|bars| bars * scale),
            limit: rules.limit.map(|l| Limit {
                from: l.from,
                stop: l.stop,
                offset: distance(Some(l.offset)).expect("a level"),
                beyond: l.beyond,
                bars: l.bars * scale,
            }),
            lots: rules.lots.as_ref().map(|lots| LotSignals {
                add: lots
                    .add
                    .map(|(p, qty, most)| (columns[p].values.as_slice(), qty, most)),
                scale_out: std::array::from_fn(|stage| {
                    lots.scale_out
                        .get(stage)
                        .map(|(p, qty)| (columns[*p].values.as_slice(), *qty))
                }),
                stop_all: distance(lots.stop_all),
                take_all: distance(lots.take_all),
                max_bars_all: lots.max_bars_all.map(|bars| bars * scale),
            }),
            once,
            once_from,
        }
    })
}

/// The minutes inside a bar of `bars` (of `span`'s frame) whose range reached a stop and a
/// take-profit both, read when one is met and kept (the candidates of `expected` meet the
/// same bars again). A bar of one minute has none inside it.
fn minutes_inside<'a>(
    view: &'a View,
    span: &'a Span,
    tails: &'a Tails<'a>,
    bars: Placed<'a>,
    times: Option<Times<'a>>,
) -> impl Fn(usize, Side) -> Vec<Minute> + 'a {
    let minutes: std::cell::RefCell<BTreeMap<usize, FxBars>> = Default::default();
    let width = span.frame.micros();
    move |bar: usize, side: Side| -> Vec<Minute> {
        let known = |open_time: i64| times.and_then(|times| times(open_time)?.high_first(side));
        if span.frame == FxFrame::M1 {
            let quotes = match side {
                Side::Long => &bars.bid,
                Side::Short => &bars.ask,
            };
            return vec![(
                [0, 1, 2, 3].map(|v| quotes[v][bar]),
                known(bars.open_times[bar]),
            )];
        }
        let mut minutes = minutes.borrow_mut();
        let inside = minutes.entry(bar).or_insert_with(|| {
            let from = bars.open_times[bar];
            tails.bars(view, span, (span.pair, FxFrame::M1), (from, from + width))
        });
        let quotes = match side {
            Side::Long => &inside.bid,
            Side::Short => &inside.ask,
        };
        (0..inside.len())
            .map(|m| {
                (
                    [0, 1, 2, 3].map(|v| quotes[v][m]),
                    known(inside.open_times[m]),
                )
            })
            .collect()
    }
}

/// [`outcome`], over the bars `hand` says.
fn outcome_over<'a>(
    view: &'a View,
    query: &FxTrial,
    tails: &Tails<'_>,
    last: Option<&Call>,
    baseline: bool,
    times: Option<Times<'_>>,
    hand: Hand<'a>,
) -> Result<Outcome<'a>, QqlError> {
    if query.intrabar && matches!(hand, Hand::Read | Hand::Where) {
        return intrabar_over(view, query, tails, last, baseline, times);
    }
    let unwalled = tails;
    let tails = &query.walled(tails);
    // A trial that judges a bar in the making is followed over minutes.
    let minutes_span;
    let span = match hand {
        Hand::Made(..) => {
            minutes_span = query.span.in_frame(FxFrame::M1);
            &minutes_span
        }
        _ => &query.span,
    };
    let began = std::time::Instant::now();
    let programs: Vec<&BarProgram> = query.programs.iter().collect();
    let mut made_bars: Option<FxBars> = None;
    let mut groups: Option<Vec<u32>> = None;
    let (lent, worked, there) = match hand {
        Hand::Lent(bars, worked) => (Some(bars), Some(worked), None),
        Hand::Made(bars, worked, of) => {
            made_bars = Some(bars);
            groups = Some(of);
            (None, Some(worked), None)
        }
        Hand::Read => (None, None, None),
        Hand::Where => {
            // What is read where it is: the pair's own 1-minute bars alone, all the view
            // holds, by expressions that tell a bar's cell from the last bars.
            let plain = last.is_none()
                && !(baseline && query.expected)
                && tails.own.is_empty()
                && tails.until.is_none()
                && !BARS_COPIED_HERE.get()
                && crate::fx_search::frames_read(span.frame, programs.iter().copied())?.is_empty()
                && programs.iter().all(|program| program.pairs().is_empty())
                && qrp_dsl::bars_read_back(&programs).is_some();
            let there = if plain {
                span.check(view)?;
                Runs::of(view, span)
            } else {
                None
            };
            (None, None, there)
        }
    };
    let in_place = there.is_some();
    // A bar of the longer frame is how many bars of the frame the trial is followed over.
    let (scale, once) = match &groups {
        Some(groups) => (query.span.frame.minutes() as usize, Some(groups.as_slice())),
        None => (1, None),
    };
    let (over, own_upper) = match (there, lent) {
        (Some(runs), _) => (Bars::Where(runs), None),
        (None, Some(lent)) => (Bars::Lent(lent), None),
        (None, None) if made_bars.is_some() => (
            Bars::Own(made_bars.take().expect("made bars")),
            Some(Vec::new()),
        ),
        (None, None) => {
            let read = Read::of(view, query, tails)?;
            (Bars::Own(read.bars), Some(read.upper))
        }
    };
    let whole = over.whole();
    let all = over.near(0);
    let n = over.len();
    let upper: &[crate::fx_search::Beside] = own_upper.as_deref().unwrap_or(&[]);
    let too_large = |held_bytes: usize| {
        QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "{n}本の足と式の列を持つと約{}MBの見込みで、上限の{}MBを超えます。長い足にしてください",
                held_bytes / 1_000_000,
                HELD_BYTES / 1_000_000
            ),
        )
    };
    // The columns worked with are as long as the bars, or a chunk of them long when the
    // expressions read only the last bars (`evaluate_in_chunks`).
    let cells = CELL_BYTES * query.programs.len();
    let working = BAR_BYTES + cells + CELL_BYTES * TRANSIENT_COLUMNS;
    let whole_bytes = n * working + upper_bytes(upper);
    let chunk = crate::fx_search::chunk_bars();
    let read_back = (worked.is_none() && upper.is_empty() && (in_place || n > chunk))
        .then(|| qrp_dsl::bars_read_back(&programs))
        .flatten();
    // The opens of every bar, for the hours of a series read where it is.
    let opens: Option<Vec<i64>> = match (&over, &query.hours) {
        (Bars::Where(runs), Some(_)) => Some(runs.open_times.concat()),
        _ => None,
    };
    let mut held_bytes = match (read_back, in_place) {
        // No bar is held: the columns of every bar, and what a chunk works with (measured
        // 2026-12-18 with `fx_sma`: a bar more adds 35 bytes that are not the file's, with
        // four columns of 9 bytes).
        (Some(back), true) => {
            n * cells
                + opens.as_ref().map_or(0, |opens| 8 * opens.len())
                + chunk.saturating_add(back + 1).min(n) * working
        }
        (Some(back), false) => n * (BAR_BYTES_IN_CHUNKS + cells) + (chunk + back + 1) * working,
        (None, _) => whole_bytes,
    };
    if held_bytes > HELD_BYTES {
        return Err(too_large(held_bytes));
    }
    let loaded = began.elapsed();
    let in_chunks = match (read_back, whole, &over) {
        (Some(_), Some(bars), _) => {
            crate::fx_search::evaluate_in_chunks(view, span, bars, &programs, chunk)?
        }
        (Some(_), None, Bars::Where(runs)) => columns_where(view, span, runs, &programs, chunk)?,
        _ => None,
    };
    let columns: Vec<BarColumn> = match (worked, in_chunks, whole) {
        (Some(columns), _, _) | (None, Some(columns), _) => columns,
        (None, None, Some(bars)) => {
            // What the chunks could not tell is worked out over every bar at once.
            held_bytes = whole_bytes;
            if held_bytes > HELD_BYTES {
                return Err(too_large(held_bytes));
            }
            evaluate(view, span, bars, upper, &programs)?
        }
        // And for that the bars are read into a copy.
        (None, None, None) => {
            return outcome_over(view, query, unwalled, last, baseline, times, Hand::Read);
        }
    };
    drop(own_upper);
    let evaluated = began.elapsed();
    let lo = over.before(span.from);
    let hi = over.before(span.to);
    // Gone on from a record: the group its last call was judged in (the minute before the
    // call's `decided`), for the side it is of.
    let preset: Option<(usize, u32)> = last.zip(groups.as_deref()).and_then(|(last, groups)| {
        let side = Side::BOTH.into_iter().find(|s| s.name() == last.side)?;
        let judged = last.decided - 60_000_000;
        let at = over.before(judged);
        (at < n).then(|| (side.index(), groups[at]))
    });
    let from_of = |side: usize| preset.filter(|(s, _)| *s == side).map(|(_, g)| g);
    let sides = [
        signals_over(&query.sides[0], &columns, scale, once, from_of(0)),
        signals_over(&query.sides[1], &columns, scale, once, from_of(1)),
    ];
    // Going on from the record's last call: the position it left (held, or flat) and the bar
    // to go on from, instead of flat from the period's first bar.
    let mut carried = Carried::default();
    let mut start = lo;
    let mut held = None;
    let mut turned: Option<Side> = None;
    let resumed = last.and_then(|last| {
        let side = Side::BOTH.into_iter().find(|s| s.name() == last.side)?;
        Some((last, side, sides[side.index()]?))
    });
    if let Some((last, side, rules)) = resumed {
        let at = |t: i64| over.before(t);
        let away = match side {
            Side::Long => -1.0,
            Side::Short => 1.0,
        };
        // The levels are read at the bar before the entry's, as when it was decided.
        let position = |bar: usize, price: f64| {
            let ratio = |distance: Option<Distance<'_>>| {
                distance
                    .filter(|_| bar > 0)
                    .map(|d| d.at(bar - 1))
                    .filter(|d| d.is_finite() && *d > 0.0)
            };
            let level = |distance: Option<Distance<'_>>, sign: f64| {
                distance
                    .filter(|_| bar > 0)
                    .map(|d| d.at(bar - 1))
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .map(|d| price * (1.0 + sign * d))
            };
            Position {
                side,
                entry_bar: bar,
                entry_price: price,
                stop: level(rules.stop, away),
                take: level(rules.take, -away),
                stop_close: level(rules.stop_close, away),
                take_close: level(rules.take_close, -away),
                breakeven: level(rules.breakeven, -away),
                moved: false,
                by_limit: false,
                decided: bar.checked_sub(1),
                max_bars: rules.max_bars,
                stop_all: ratio(rules.lots.and_then(|l| l.stop_all)),
                take_all: ratio(rules.lots.and_then(|l| l.take_all)),
            }
        };
        match (last.entry, last.filled, last.price) {
            // Held since a bar before: the bars from it on (those of the period) are followed.
            (true, Some(filled), Some(price)) => {
                let bar = at(filled);
                if bar < n {
                    held = Some(position(bar, price));
                    carried.entry = Some(bar);
                }
                start = bar.max(lo);
            }
            // An entry that waited for the next bar: filled at the first bar after it.
            (true, _, _) => {
                let bar = at(last.decided);
                start = bar;
                if bar < n {
                    let price = match side {
                        Side::Long => all.ask[0][bar] * (1.0 + query.slippage),
                        Side::Short => all.bid[0][bar] * (1.0 - query.slippage),
                    };
                    held = Some(position(bar, price));
                    carried.entry = Some(bar);
                    carried.calls.push(Call {
                        filled: Some(all.open_times[bar]),
                        price: Some(price),
                        ..last.clone()
                    });
                } else {
                    carried.calls.push(last.clone());
                }
            }
            // Flat since an exit: entries are decided from the bar it was filled in.
            (false, Some(filled), _) => start = at(filled).max(lo),
            // An exit that waited for the next bar. The bar it was decided on also looked at the
            // entry of the other side (rule 4b): it is followed again from there, with the
            // side that was closed.
            (false, None, _) => {
                let bar = at(last.decided);
                start = bar.max(lo);
                if bar > lo {
                    start = bar - 1;
                    turned = Some(side);
                }
                if bar < n {
                    let price = match side {
                        Side::Long => all.bid[0][bar] * (1.0 - query.slippage),
                        Side::Short => all.ask[0][bar] * (1.0 + query.slippage),
                    };
                    carried.calls.push(Call {
                        filled: Some(all.open_times[bar]),
                        price: Some(price),
                        ..last.clone()
                    });
                } else {
                    carried.calls.push(last.clone());
                    if turned.is_none() {
                        start = n;
                    }
                }
            }
        }
    }
    let width = span.frame.micros();
    let read = minutes_inside(view, span, tails, all, times);
    let inside: Option<Inside<'_>> = if query.stop_first { None } else { Some(&read) };
    let open_times: &[i64] = match (whole, &opens) {
        (Some(bars), _) => bars.open_times,
        (None, Some(opens)) => opens,
        (None, None) => &[],
    };
    let marks = query
        .hours
        .as_ref()
        .map(|hours| hours.marks(open_times, width));
    let costs = (query.slippage, query.fee, query.carry);
    // The trades of lots are told by their fills, not by the trade made of them, for the calls.
    let record = !baseline && query.sides.iter().flatten().any(Rules::lotted);
    let mut series: Vec<Series> = Vec::new();
    let (trades, open, counts) = match (whole, &over) {
        (Some(bars), _) if !record => {
            let mut follow = Follow::from(start, held);
            follow.turned = turned;
            follow.over(
                bars.into(),
                (sides, 0),
                costs,
                (hi, bars.len()),
                inside,
                marks.as_ref(),
            );
            follow.end()
        }
        // A run of the series at a time, its bars at hand where they are.
        _ => {
            let mut follow = Follow::from(start, held);
            follow.turned = turned;
            follow.record = record.then(Vec::new);
            while follow.at < n && !follow.done(hi) {
                let run_end = match &over {
                    Bars::Where(runs) => runs.run_of(follow.at).0,
                    _ => n,
                };
                let near = over.near(follow.at);
                follow.over(
                    near,
                    (sides, 0),
                    costs,
                    (hi, run_end),
                    inside,
                    marks.as_ref(),
                );
            }
            if let (Some(record), Some(book)) = (follow.record.as_mut(), follow.position.as_ref()) {
                record.push(book.so_far());
            }
            series = follow.record.take().unwrap_or_default();
            follow.end()
        }
    };
    // Read at the last bar, as the fill at the next open will read them.
    let waiting = match counts.pending {
        Some(Pending::Entry(side) | Pending::Add(side, _) | Pending::Reverse(_, _, side))
            if n > 0 =>
        {
            let at = |level: Option<Distance<'_>>| level.map(|d| d.at(n - 1));
            match sides[side.index()] {
                Some(rules) => (at(rules.stop), at(rules.take)),
                None => (None, None),
            }
        }
        _ => (None, None),
    };
    let spent = Spent {
        bars: n,
        bars_us: loaded.as_micros() as u64,
        columns_us: (evaluated - loaded).as_micros() as u64,
        rules_us: (began.elapsed() - evaluated).as_micros() as u64,
    };
    // (A series read where it is is not asked for `expected`: [`Hand::Where`].)
    let expected = match whole {
        Some(bars) if baseline && query.expected => Some(expected_json(
            bars,
            sides,
            costs,
            lo..hi,
            &trades,
            crate::fx::pip_of(span.source, span.pair),
            (inside, marks.as_ref()),
        )?),
        _ => None,
    };
    // The legs of the trades the answer lists, when a side may hold several lots.
    let legs = if baseline && query.sides.iter().flatten().any(Rules::lotted) {
        let at: Vec<usize> = if query.newest_first {
            (trades.len().saturating_sub(query.limit)..trades.len())
                .rev()
                .collect()
        } else {
            (0..trades.len().min(query.limit)).collect()
        };
        at.into_iter()
            .filter_map(|k| {
                legs_of(&over, n, sides, costs, &trades[k], inside, marks.as_ref())
                    .map(|legs| (k, legs))
            })
            .collect()
    } else {
        Vec::new()
    };
    drop(read);
    let mut columns = columns;
    let stat_columns = query
        .stat_columns
        .iter()
        .map(|c| (std::mem::take(&mut columns[c.program].values), c.condition))
        .collect();
    // The entries a bar's end takes back: decided inside a bar, not true at its last minute.
    let repaint = groups.as_deref().map(|groups| {
        let (mut decided, mut gone) = (0u64, 0u64);
        for trade in &trades {
            let (Some(at), Some(rules)) =
                (trade.decided_bar, query.sides[trade.side.index()].as_ref())
            else {
                continue;
            };
            let end = groups.partition_point(|g| *g <= groups[at]);
            // Only a bar that has ended (a later one is in the minutes).
            if end < groups.len() {
                decided += 1;
                gone += u64::from(columns[rules.entry].values[end - 1] != 1.0);
            }
        }
        (decided, gone)
    });
    Ok(Outcome {
        bars: over,
        trades,
        open,
        counts,
        period: lo..hi,
        held_bytes,
        carried,
        waiting,
        stat_columns,
        expected,
        legs,
        series,
        spent,
        repaint,
    })
}

/// One thing a trial calls for (docs/spec/qql.md §2.11a, the signals of the currency screen):
/// an entry or an exit, of a side. Times are UTC microseconds.
#[derive(Clone, PartialEq, Debug)]
pub struct Call {
    pub entry: bool,
    pub side: &'static str,
    /// When the bars told it: the end of the bar judged (an entry, an exit by the rule or by
    /// `max_bars`), or the end of the bar a stop or a take-profit was reached in.
    pub decided: i64,
    /// The start of the bar it was filled in; `None` while the next bar is not there.
    pub filled: Option<i64>,
    pub price: Option<f64>,
    /// Why an exit (STOP, TAKE, EXIT, MAX_BARS).
    pub reason: Option<&'static str>,
    /// With lots (docs/spec/qql.md 2.11d): the quantity the call adds (an entry that is not the
    /// first) or closes without ending the position (a partial close, or a lot's own stop),
    /// as a multiple of the first entry. `None`: the first entry, or the call that closes
    /// what is left.
    pub qty: Option<f64>,
}

/// What a trial calls for over its period, in the order decided, and the last bar read.
#[derive(Clone, PartialEq, Debug)]
pub struct Calls {
    pub calls: Vec<Call>,
    /// The start of the last bar of the frame held, and whether its minutes reach its end
    /// (a bar still being made decides nothing here).
    pub last_bar: Option<(i64, bool)>,
    /// The position held after the last bar, with the prices a rate reaching them ends it at.
    pub held: Option<Held>,
    /// The entry the last bar decided, while the bar it is filled at is not there (the last
    /// of `calls`, its `filled` none): what an order sent for it now is made of.
    pub waiting: Option<Waiting>,
}

/// An entry decided on the last bar, to be filled at the next bar's open: its side, and the
/// stop and the take-profit the rules give it there, as distances from the entry price (a
/// ratio of it: a long's stop is at `price × (1 − stop)`, its take-profit at
/// `price × (1 + take)`; a short's the other way). The trial's fill reads the same distances
/// at the same bar, so a position entered at another price (an order's own) has its levels
/// by the same rule.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Waiting {
    pub side: &'static str,
    pub stop: Option<f64>,
    pub take: Option<f64>,
}

/// A position held after the last bar read: the prices it leaves at when a rate reaches them
/// (the bars would say so at the end of the bar the rate is in), and how the bars of the frame
/// are cut, to name that bar.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Held {
    pub side: &'static str,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    /// The length of a bar of the frame, and where its days begin (microseconds).
    pub bar_micros: i64,
    pub day_start: i64,
}

impl Held {
    /// What a rate (`bid`, `ask`) at `t` (UTC microseconds) ends the position with, if it
    /// reaches a level: the call the bars give once the bar `t` is in is whole, known now. A
    /// long leaves at the BID, a short at the ASK; a rate that reaches both levels at once is
    /// the stop's, as in a bar where the order is not known.
    pub fn reached(&self, bid: f64, ask: f64, t: i64) -> Option<Call> {
        let (price, sign) = if self.side == Side::Long.name() {
            (bid, 1.0)
        } else {
            (ask, -1.0)
        };
        let (level, reason) = match (self.stop, self.take) {
            (Some(stop), _) if (stop - price) * sign >= 0.0 => (stop, Reason::Stop),
            (_, Some(take)) if (price - take) * sign >= 0.0 => (take, Reason::Take),
            _ => return None,
        };
        let bar =
            (t - self.day_start).div_euclid(self.bar_micros) * self.bar_micros + self.day_start;
        Some(Call {
            entry: false,
            side: self.side,
            decided: bar + self.bar_micros,
            filled: Some(bar),
            price: Some(level),
            reason: Some(reason.code()),
            qty: None,
        })
    }
}

/// The entries and the exits the rules of `query` call for over its period, those decided on
/// the last bar (to be filled at the next bar's open) included once that bar is complete.
/// The same rules and fills as [`run`]; nothing is ordered.
pub fn calls(view: &View, query: &FxTrial) -> Result<Calls, QqlError> {
    calls_with_tail(view, query, &[])
}

/// [`calls`] over the view's bars and, after the last minute it holds, the 1-minute bars of
/// `tail` (in time order; [`View::fx_bars_with_tail`]): the bars made from the live rates,
/// for the time the source's own bars are not in yet.
pub fn calls_with_tail(view: &View, query: &FxTrial, tail: &[FxBar]) -> Result<Calls, QqlError> {
    calls_resumed(view, query, tail, None)
}

impl Call {
    /// A call read back from a record: `side` and `reason` as [`Call`] writes them. `None`
    /// when they are not among those.
    pub fn recorded(
        entry: bool,
        side: &str,
        decided: i64,
        filled: Option<i64>,
        price: Option<f64>,
        reason: Option<&str>,
    ) -> Option<Call> {
        let side = Side::BOTH.into_iter().find(|s| s.name() == side)?.name();
        let reason = match reason {
            None => None,
            Some(code) => Some(Reason::ALL.into_iter().find(|r| r.code() == code)?.code()),
        };
        Some(Call {
            entry,
            side,
            decided,
            filled,
            price,
            reason,
            qty: None,
        })
    }
}

/// The call of `written` (the calls written down for these rules, in their order) that
/// [`calls_resumed`] goes on from: the last one, but for a position turned over, whose close and
/// whose entry the other way wait for the next bar together (rule 4b of docs/spec/qql.md 2.11):
/// the close, from which the run knows to look at that entry again and give both their fills.
pub fn resume_point(written: &[Call]) -> Option<&Call> {
    let (last, before) = match written {
        [.., before, last] => (last, Some(before)),
        [last] => (last, None),
        [] => return None,
    };
    match before {
        Some(before)
            if last.entry
                && last.filled.is_none()
                && !before.entry
                && before.filled.is_none()
                && before.decided == last.decided
                && before.side != last.side =>
        {
            Some(before)
        }
        _ => Some(last),
    }
}

/// [`calls_with_tail`] that goes on from `last`, the last call written down for these rules
/// (`None`: flat from the period's first bar): the position it left is kept (held after an
/// entry, with the price it was filled at; flat after an exit), a call that waited for its
/// bar is given again with its fill, and only what the bars after it call for is added. So
/// what is written down stays one entry, one exit, one entry, whatever the earlier bars or
/// the period have become since. With the same bars and period, the calls of every run put
/// together are those of [`calls_with_tail`].
pub fn calls_resumed(
    view: &View,
    query: &FxTrial,
    tail: &[FxBar],
    last: Option<&Call>,
) -> Result<Calls, QqlError> {
    let tails = Tails {
        own: tail,
        ..Tails::default()
    };
    calls_resumed_timed(view, query, &tails, last).map(|(calls, _)| calls)
}

/// [`calls_resumed`], and where its time went. `tails`: the live bars of the pair traded
/// and of the pairs the rules read by name ([`FxTrial::pairs_read`]). A rule reads another
/// pair at its bar that ended by the end of the bar judged, so the caller sets `tails.until`
/// to the end of the last minute past which no pair read gets a bar any more: then the calls
/// are those of a view that holds the minutes of every pair up to there and none after.
pub fn calls_resumed_timed(
    view: &View,
    query: &FxTrial,
    tails: &Tails<'_>,
    last: Option<&Call>,
) -> Result<(Calls, Spent), QqlError> {
    calls_resumed_carried(view, query, tails, last, None)
}

/// [`calls_resumed_timed`] whose functions since a start (`wilder_mean`, a swing, …) go on
/// from the states the judgement before of the same rules and pair kept in `carried`, and
/// keep theirs there: the same calls (`qrp_dsl::evaluate_frames_carried` gives the same
/// cells bit for bit, whatever was kept).
pub fn calls_resumed_carried(
    view: &View,
    query: &FxTrial,
    tails: &Tails<'_>,
    last: Option<&Call>,
    carried: Option<&mut qrp_dsl::Carried>,
) -> Result<(Calls, Spent), QqlError> {
    let span = &query.span;
    // A stop that has been moved is not in the record the calls go on from.
    if query.sides.iter().flatten().any(Rules::moves) {
        return Err(QqlError::new(
            "QQL_INVALID_QUERY",
            "持っている間に損切りを動かす規則（stop_trail・stop_breakeven）は、まだ売買の合図には使えません（動かした後の値を記録に残す形が決まっていません）。fx_trial では使えます",
        ));
    }
    // The lots held and the stages fired are not in the record the calls go on from: the
    // bars are followed again from the first entry of the trade held, which the caller hands
    // over as `last`; a call that adds or closes a part is not a place to go on from.
    let lotted = query.sides.iter().flatten().any(Rules::lotted);
    if lotted && last.is_some_and(|last| last.qty.is_some()) {
        return Err(QqlError::new(
            "QQL_INVALID_QUERY",
            "積み増し・部分決済の規則では、合図の続きは、持っている取引の最初の建ての合図（数量なし）から始めます",
        ));
    }
    if let Some(refused) = query.intrabar_refusal() {
        return Err(refused);
    }
    // An order waiting is not in the record the calls go on from.
    if query.sides.iter().flatten().any(|r| r.limit.is_some()) {
        return Err(QqlError::new(
            "QQL_INVALID_QUERY",
            "entry_limit（指値で入る）・entry_stop（逆指値で入る）は、まだ売買の合図には使えません（待っている注文を記録に残す形が決まっていません）。fx_trial・fx_trial_vary では使えます",
        ));
    }
    // The bars are followed from the record's last call (or the period's first bar) on, so
    // the expressions are given for the bars from just before it only: the same cells as
    // over every bar ([`crate::fx_search::evaluate_from`]), which a judgement of every
    // minute over years of bars need not work out again.
    let began = std::time::Instant::now();
    let read_kept;
    let (outcome, n, loaded, evaluated) = if query.intrabar {
        // Over the minutes, the bar of the frame in the making the last of its bars.
        let outcome = intrabar_over(view, query, tails, last, false, None)?;
        let n = outcome.bars.len();
        let took = began.elapsed();
        (outcome, n, took, took)
    } else {
        read_kept = Read::of(view, query, tails)?;
        let read = &read_kept;
        let n = read.bars.len();
        let at = |t: i64| read.bars.open_times.partition_point(|o| *o < t);
        let from = last
            .into_iter()
            .flat_map(|last| [Some(last.decided), last.filled])
            .flatten()
            .chain([span.from])
            .map(at)
            .min()
            .unwrap_or(0)
            .saturating_sub(BEFORE_PERIOD);
        let loaded = began.elapsed();
        let programs: Vec<&BarProgram> = query.programs.iter().collect();
        let worked = crate::fx_search::evaluate_from(
            view,
            span,
            read.bars.as_ref(),
            &read.upper,
            &programs,
            from,
            carried,
        )?;
        let window = read.window_from(from);
        let evaluated = began.elapsed();
        let outcome = outcome_over(
            view,
            query,
            tails,
            last,
            false,
            None,
            Hand::Lent(window, worked),
        )?;
        (outcome, n, loaded, evaluated)
    };
    let Outcome {
        bars: own,
        trades,
        open,
        counts,
        carried,
        waiting: levels,
        series,
        spent,
        ..
    } = outcome;
    let bars = own.near(0);
    let spent = Spent {
        bars: n,
        bars_us: loaded.as_micros() as u64,
        columns_us: (evaluated - loaded).as_micros() as u64,
        rules_us: spent.bars_us + spent.columns_us + spent.rules_us,
    };
    // Over the minutes, a bar is a minute.
    let width = if query.intrabar {
        60_000_000
    } else {
        span.frame.minutes() * 60_000_000
    };
    let end = |i: usize| bars.open_times[i] + width;
    let Carried {
        mut calls,
        entry: taken_over,
    } = carried;
    let entry = |side: Side, bar: usize, price: f64| Call {
        entry: true,
        side: side.name(),
        decided: end(bar - 1),
        filled: Some(bars.open_times[bar]),
        price: Some(price),
        reason: None,
        qty: None,
    };
    if lotted {
        for series in &series {
            calls.extend(lot_calls(series, taken_over, bars, width));
        }
    }
    for t in trades.iter().filter(|_| !lotted) {
        if taken_over != Some(t.entry_bar) {
            calls.push(entry(t.side, t.entry_bar, t.entry_price));
        }
        calls.push(Call {
            entry: false,
            side: t.side.name(),
            decided: match t.reason {
                Reason::Stop | Reason::Take | Reason::StopAll | Reason::TakeAll => end(t.exit_bar),
                Reason::Exit
                | Reason::MaxBars
                | Reason::StopClose
                | Reason::TakeClose
                | Reason::Time
                | Reason::ScaleOut
                | Reason::MaxBarsAll => end(t.exit_bar - 1),
            },
            filled: Some(bars.open_times[t.exit_bar]),
            price: Some(t.exit_price),
            reason: Some(t.reason.code()),
            qty: None,
        });
    }
    if let Some(p) = open.filter(|p| !lotted && taken_over != Some(p.entry_bar)) {
        calls.push(entry(p.side, p.entry_bar, p.entry_price));
    }
    let n = bars.len();
    let last_bar = (n > 0).then(|| {
        let start = bars.open_times[n - 1];
        let minutes = tails.bars(view, span, (span.pair, FxFrame::M1), (start, i64::MAX));
        // A bar of the reference rates is one value: whole as soon as it is there.
        let complete = matches!(span.source, crate::fx::Source::Ecb { .. })
            || minutes
                .open_times
                .last()
                .is_some_and(|t| t + 60_000_000 >= start + width);
        (start, complete)
    });
    let mut waiting = None;
    if let (Some((_, true)), Some(pending)) = (last_bar, counts.pending) {
        // What waits for the next bar: one call, or two when a position turns over (its close
        // and the entry the other way).
        let said: Vec<(bool, Side, Option<&'static str>, Option<f64>)> = match pending {
            Pending::Entry(side) => vec![(true, side, None, None)],
            Pending::Exit(side, reason) => vec![(false, side, Some(reason.code()), None)],
            Pending::Add(side, qty) => vec![(true, side, None, Some(qty))],
            Pending::Part(side, reason, qty) => {
                vec![(false, side, Some(reason.code()), Some(qty))]
            }
            Pending::Reverse(from, reason, to) => vec![
                (false, from, Some(reason.code()), None),
                (true, to, None, None),
            ],
        };
        for (entry, side, reason, qty) in said {
            if entry {
                waiting = Some(Waiting {
                    side: side.name(),
                    stop: levels.0,
                    take: levels.1,
                });
            }
            calls.push(Call {
                entry,
                side: side.name(),
                decided: end(n - 1),
                filled: None,
                price: None,
                reason,
                qty,
            });
        }
    }
    calls.sort_by_key(|c| (c.decided, c.entry));
    // (With lots the levels are many, and a rate is not told against them: a close waits for
    // its bar.)
    let held = open.filter(|_| !lotted).map(|p| Held {
        side: p.side.name(),
        stop: p.stop,
        take: p.take,
        bar_micros: width,
        day_start: span.day_start,
    });
    Ok((
        Calls {
            calls,
            last_bar,
            held,
            waiting,
        },
        spent,
    ))
}

/// The calls of a trade of lots (docs/spec/qql.md 2.11d): its first entry (not when `taken_over`
/// is its bar: the record has it), each lot added, and each close, the legs of one bar and one
/// reason being one call. A close that leaves something held says its quantity; the one that
/// ends the trade does not.
fn lot_calls(
    series: &Series,
    taken_over: Option<usize>,
    bars: Placed<'_>,
    width: i64,
) -> Vec<Call> {
    let end = |i: usize| bars.open_times[i] + width;
    let side = series.side.name();
    // Each lot: its entry, and the quantity it was entered with (what its legs closed, and
    // what is held of it still).
    let mut lots: BTreeMap<usize, (usize, f64, f64)> = BTreeMap::new();
    for leg in &series.legs {
        let lot = lots
            .entry(leg.lot)
            .or_insert((leg.entry_bar, leg.entry_price, 0.0));
        lot.2 += leg.qty;
    }
    for lot in &series.open {
        let held = lots
            .entry(lot.id)
            .or_insert((lot.entry_bar, lot.entry_price, 0.0));
        held.2 += lot.qty;
    }
    let mut calls = Vec::new();
    for (k, (id, (bar, price, qty))) in lots.iter().enumerate() {
        let first = k == 0 && *id == 0;
        if first && taken_over == Some(*bar) {
            continue;
        }
        calls.push(Call {
            entry: true,
            side,
            decided: end(bar - 1),
            filled: Some(bars.open_times[*bar]),
            price: Some(*price),
            reason: None,
            qty: (!first).then_some(*qty),
        });
    }
    // The legs of one bar, in the order they were made, those closed at its open (decided at
    // the close before) apart from those a level reached inside it: the reason is the first
    // leg's, as the close the last bar decides says it before the next bar is there.
    let inside = |reason: LegReason| {
        matches!(
            Reason::of_leg(reason),
            Reason::Stop | Reason::Take | Reason::StopAll | Reason::TakeAll
        )
    };
    let mut groups: Vec<(usize, LegReason, f64, f64)> = Vec::new();
    for leg in &series.legs {
        match groups
            .iter_mut()
            .find(|(bar, reason, ..)| *bar == leg.exit_bar && inside(*reason) == inside(leg.reason))
        {
            Some(group) => {
                group.2 += leg.qty;
                group.3 += leg.qty * leg.exit_price;
            }
            None => groups.push((leg.exit_bar, leg.reason, leg.qty, leg.qty * leg.exit_price)),
        }
    }
    let over = series.open.is_empty();
    let last = groups.len().saturating_sub(1);
    for (k, (bar, reason, qty, paid)) in groups.into_iter().enumerate() {
        let reason = Reason::of_leg(reason);
        calls.push(Call {
            entry: false,
            side,
            decided: match reason {
                Reason::Stop | Reason::Take | Reason::StopAll | Reason::TakeAll => end(bar),
                _ => end(bar - 1),
            },
            filled: Some(bars.open_times[bar]),
            price: Some(paid / qty),
            reason: Some(reason.code()),
            qty: (!(over && k == last)).then_some(qty),
        });
    }
    calls
}

const DAY_MICROS: i64 = 86_400_000_000;
const JST_MICROS: i64 = 9 * 3_600_000_000;

/// The first instant of the trading day `t` is in: the days are cut at the query's
/// `day_start`, and a day is named by the date (Japan's) it starts on.
fn day_start_of(span: &Span, t: i64) -> i64 {
    (t - span.day_start).div_euclid(DAY_MICROS) * DAY_MICROS + span.day_start
}

fn trade_json(bars: Placed<'_>, t: &Trade, pip: f64) -> Value {
    json!({
        "entry_time": jst_text(bars.open_times[t.entry_bar]),
        "side": t.side.name(),
        "entry_price": t.entry_price,
        "exit_time": jst_text(bars.open_times[t.exit_bar]),
        "exit_price": t.exit_price,
        "reason": t.reason.code(),
        "bars": t.exit_bar - t.entry_bar + 1,
        "return": number(t.outcome()),
        "pips": number(t.pips(pip)),
        "stop_price": t.stop,
        "take_price": t.take,
        "decided_time": decided_time(bars, t),
        "waited_bars": known(waited_bars(t)),
    })
}

/// One trading day of the trial `query` (docs/spec/qql.md §2.11, `fx_day`): the bars of `day`
/// (`YYYY-MM-DD`, the date the day starts on) in `frame` (the one-minute bars when `None`),
/// and every trade held in it, those carried in from the day before or out to the next
/// included. Run again from the query, so it is not bound by the result's `limit`.
pub fn day(
    view: &View,
    query: &FxTrial,
    day: &str,
    frame: Option<&str>,
) -> Result<Value, QqlError> {
    day_with_times(view, query, day, frame, None)
}

/// [`day`] of the trial run with `times` ([`run_with_times`]).
pub fn day_with_times(
    view: &View,
    query: &FxTrial,
    day: &str,
    frame: Option<&str>,
    times: Option<Times<'_>>,
) -> Result<Value, QqlError> {
    let span = &query.span;
    let date = Date::parse(day)
        .ok_or_else(|| invalid("day は `YYYY-MM-DD`（その日が始まる日本の日付）です"))?;
    let frame = match frame {
        None => qrp_data::FxFrame::M1,
        Some(name) => qrp_data::FxFrame::from_name(name).ok_or_else(|| {
            invalid(format!(
                "frame は {} のどれかです",
                qrp_data::FxFrame::ALL
                    .map(qrp_data::FxFrame::name)
                    .join("、")
            ))
        })?,
    };
    let from =
        i64::from(date.0) * DAY_MICROS - JST_MICROS + i64::from(span.day_start_jst) * 60_000_000;
    let to = from + DAY_MICROS;
    let Outcome {
        bars: own,
        trades,
        open,
        ..
    } = outcome(view, query, &Tails::default(), None, false, times)?;
    let Some(bars) = own.whole() else {
        return Err(QqlError::new("QQL_INTERNAL", "その日の足が手元にない"));
    };
    let pip = crate::fx::pip_of(span.source, span.pair);
    // A trade is in the day when it was held at any instant of it: its exit bar's open is the
    // last instant known of it (a stop fills inside that bar).
    let held: Vec<Value> = trades
        .iter()
        .filter(|t| bars.open_times[t.entry_bar] < to && bars.open_times[t.exit_bar] >= from)
        .map(|t| trade_json(bars.into(), t, pip))
        .collect();
    let open = open.filter(|p| bars.open_times[p.entry_bar] < to).map(|p| {
        json!({
            "entry_time": jst_text(bars.open_times[p.entry_bar]),
            "side": p.side.name(),
            "entry_price": p.entry_price,
        })
    });
    let lines = lines(view, query, bars, from..to)?;
    drop(own);
    let shown = Tails::default().bars(view, span, (span.pair, frame), (from, to));
    let rows: Vec<Value> = (0..shown.len())
        .map(|i| {
            json!([
                jst_text(shown.open_times[i]),
                shown.bid[0][i],
                shown.bid[1][i],
                shown.bid[2][i],
                shown.bid[3][i],
                shown.ask[0][i],
                shown.ask[1][i],
                shown.ask[2][i],
                shown.ask[3][i],
            ])
        })
        .collect();
    Ok(json!({
        "kind": "fx_day",
        "asset": span.asset(),
        "pair": span.pair,
        "frame": frame.name(),
        "trial_frame": span.frame.name(),
        "pip_size": pip,
        "day": date.to_string(),
        "from": jst_text(from),
        "to": jst_text(to),
        "bars": {
            "columns": ["t", "bid_open", "bid_high", "bid_low", "bid_close", "ask_open", "ask_high", "ask_low", "ask_close"],
            "rows": rows,
        },
        "trades": held,
        "open_position": open,
        "lines": lines,
    }))
}

/// The trial's `let`s as lines of the day `within`: each name's value at the trial's own bars
/// (the value known when that bar closed; a condition is 1 or 0, an unknown value null).
/// A `let` reads the bars before the day too, so each is evaluated over every bar and cut;
/// one at a time, so that no more than one column is held beside the bars.
fn lines(
    view: &View,
    query: &FxTrial,
    bars: FxBarsRef<'_>,
    within: std::ops::Range<i64>,
) -> Result<Vec<Value>, QqlError> {
    let lets = strings(&query.canonical["let"], "let")?;
    let expanded = Lets::of(&lets)?;
    let lo = bars.open_times.partition_point(|t| *t < within.start);
    let hi = bars.open_times.partition_point(|t| *t < within.end);
    let mut lines = Vec::with_capacity(lets.len());
    for (name, text) in &lets {
        let (program, condition) = expanded.program(&format!("let `{name}`"), name, None)?;
        let upper = upper_bars(view, &query.span, &[&program], &Tails::default())?;
        let column = evaluate(view, &query.span, bars, &upper, &[&program])?
            .pop()
            .expect("one column of one program");
        let rows: Vec<Value> = (lo..hi)
            .map(|i| {
                let known = column.reasons[i].is_none() && column.values[i].is_finite();
                json!([
                    jst_text(bars.open_times[i]),
                    known.then_some(column.values[i])
                ])
            })
            .collect();
        lines.push(json!({
            "name": name,
            "text": text,
            "condition": condition,
            "frame": query.span.frame.name(),
            "columns": ["t", "value"],
            "rows": rows,
        }));
    }
    Ok(lines)
}

/// Runs an `fx_trial` over `view`.
/// What each of `trials` says of all its trades (`summary.all` of its result, with the
/// `asset`, `pair`, `frame` and `pip_size` every result names), given to `each` in order:
/// for trials that read the same bars (one pair, one frame, the same longer frames and other
/// pairs), which are read once. The numbers are those of [`run_with_times`] of each trial;
/// its list of trades and its tables are not made. With `days`, each also says its trades by
/// the trading day (as `trade_days`), `days`: `[day, trades, sum_return, sum_pips, entered,
/// entered_sum_return, entered_sum_pips, cost_return, cost_pips]` of each day a trade was
/// closed or entered on (three figures of the trades closed on it, three of those entered on
/// it, and what the trades closed on it paid, [`Trade::paid`]), the day in days since
/// 1970-01-01; and the first trial says `bar_days`, the trading days of the
/// period that have a bar, in order. When `stop` becomes true, the trials not begun yet are
/// not run and the answer is `QQL_CANCELLED` (the rows before them are given first).
pub fn briefs(
    view: &View,
    trials: &[&FxTrial],
    planned: usize,
    days: bool,
    times: Option<Times<'_>>,
    stop: Option<&std::sync::atomic::AtomicBool>,
    each: &mut dyn FnMut(Value),
) -> Result<(), QqlError> {
    let Some(first) = trials.first() else {
        return Ok(());
    };
    if trials.iter().any(|trial| trial.intrabar) {
        return Err(invalid(
            "intrabar（足の途中で判断する）は、fx_trial の1本の問い合わせだけで使えます（値を振る・ペアを並べる・探索ではまだ使えません）",
        ));
    }
    let reads = |trial: &FxTrial| -> Result<_, QqlError> {
        let programs: Vec<&BarProgram> = trial.programs.iter().collect();
        let span = &trial.span;
        Ok((
            (span.pair, span.frame, span.day_start, trial.until),
            crate::fx_search::frames_read(span.frame, programs.iter().copied())?,
            programs
                .iter()
                .flat_map(|p| p.pairs())
                .collect::<std::collections::BTreeSet<_>>(),
        ))
    };
    let shared = reads(first)?;
    // When every trial's expressions read only the last bars, the trials of a group are
    // worked out and followed a chunk of bars at a time ([`chunked_rows`]): a thread's
    // columns are a chunk long whatever the period, so the threads are as many as the job
    // has rooms.
    let chunk = crate::fx_search::chunk_bars();
    let back = if !WHOLE_COLUMNS_HERE.get() && shared.1.is_empty() && shared.2.is_empty() {
        trials.iter().try_fold(0usize, |most, trial| {
            let programs: Vec<&BarProgram> = trial.programs.iter().collect();
            Some(most.max(qrp_dsl::bars_read_back(&programs)?))
        })
    } else {
        None
    };
    // The 1-minute bars of the Data Plane are then read where they are ([`Runs`]): no
    // copy of them is held, however long the series.
    let there = match back {
        Some(_) if first.until.is_none() && !BARS_COPIED_HERE.get() => {
            first.span.check(view)?;
            Runs::of(view, &first.span)
        }
        _ => None,
    };
    let read = match there {
        Some(_) => None,
        None => Some(Read::of(view, first, &Tails::default())?),
    };
    let held_whole = read.as_ref().map(|read| read.bars.as_ref());
    let series = match (there, held_whole) {
        (Some(runs), _) => runs,
        (None, Some(bars)) => Runs::whole(bars),
        (None, None) => return Ok(()),
    };
    let upper: &[crate::fx_search::Beside] = read.as_ref().map_or(&[], |read| &read.upper);
    for trial in trials {
        if reads(trial)? != shared {
            return Err(QqlError::new(
                "QQL_INTERNAL",
                "同じ足を読まない試算をまとめて流そうとした",
            ));
        }
    }
    // The trials are followed over the bars from just before the period on, and their
    // expressions are given for those bars only (the same cells as over every bar): a short
    // period late in a long history costs the functions that read every bar, once, and
    // little more.
    let n = series.len();
    let from = series.before(first.span.from).saturating_sub(BEFORE_PERIOD);
    let most = crate::fx_trial_vary::MAX_RUN_BARS;
    let planned = planned.max(trials.len());
    if planned > 1 && planned.saturating_mul(n - from) > most {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "{}通り × 期間の足 {}本は多すぎます（通りの数 × 足の数は{}まで。この期間では{}通りまで）。期間を短くするか、大きい足にするか、通りを減らします",
                planned,
                n - from,
                most,
                most / (n - from).max(1),
            ),
        ));
    }
    // The expressions of as many trials as the estimate lets be held at once are worked out
    // together: what several of them read alike (a mean no name of `vary` is in) is worked
    // out once. A column worked out with others is the column worked out alone.
    //
    // The groups are worked out on the job's free rooms too ([`schedule::lanes`]), a group a
    // thread at a time. What is held together is shared between the threads (smaller groups
    // each), so the memory is that of one thread's larger groups; the rows are given to `each`
    // in the trials' order whichever thread made them.
    let most = trials.iter().map(|t| t.programs.len()).max().unwrap_or(0);
    // The bars a thread's columns are of.
    let (whole, wide) = match back {
        // Bars read where they are are not held.
        Some(back) => (
            held_whole.map_or(0, |_| n * BAR_BYTES_IN_CHUNKS),
            chunk.saturating_add(back + 1).min(n.max(1)),
        ),
        None => (
            n * (BAR_BYTES + CELL_BYTES * TRANSIENT_COLUMNS) + upper_bytes(upper),
            (n - from).max(1),
        ),
    };
    // A thread holds the columns of one trial at least, whatever its share. Columns a
    // chunk long are a thread's own unit of work (AGENTS.md §6: the estimate bounds what
    // one unit holds, and the units are not summed), so every free room works; columns as
    // long as the bars are held by no more threads than half of what is left of the
    // estimate holds of those.
    let left = HELD_BYTES.saturating_sub(whole);
    let alone = wide * CELL_BYTES * (most + TRANSIENT_COLUMNS);
    if back.is_some() && whole + alone > HELD_BYTES {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "{n}本の足を持つと約{}MBの見込みで、上限の{}MBを超えます。長い足にしてください",
                (whole + alone) / 1_000_000,
                HELD_BYTES / 1_000_000
            ),
        ));
    }
    let threads = match back {
        Some(_) => trials.len().max(1),
        None => (left / 2 / alone).clamp(1, HELPERS_HERE.get().unwrap_or(HELPERS) + 1),
    };
    let helpers = schedule::lanes((threads - 1).min(trials.len() - 1));
    THREADS_LAST.set(helpers.len() + 1);
    let together = match back {
        Some(_) => TOGETHER_BYTES_HERE.get().unwrap_or(TOGETHER_BYTES),
        None => TOGETHER_BYTES,
    };
    let room = left.min(together) / (helpers.len() + 1) / wide / CELL_BYTES;
    let mut groups: Vec<&[&FxTrial]> = Vec::new();
    let mut rest = trials;
    while !rest.is_empty() {
        let mut taken = 1;
        let mut programs = rest[0].programs.len();
        while taken < rest.len() && programs + rest[taken].programs.len() <= room {
            programs += rest[taken].programs.len();
            taken += 1;
        }
        let (group, after) = rest.split_at(taken);
        rest = after;
        groups.push(group);
    }
    // The groups worked out on the other threads sum windows as this one does
    // ([`qrp_dsl::with_running_sums`]: the previews of a sweep).
    let running = qrp_dsl::running_sums();
    // The first trial says the period's trading days too.
    let with_bar_days = |trial: &FxTrial, mut said: Value| {
        if days && std::ptr::eq(trial, *first) {
            let mut each: Vec<i32> = series
                .open_times
                .iter()
                .flat_map(|times| times.iter())
                .filter(|t| (first.span.from..first.span.to).contains(*t))
                .map(|t| fx_clock(day_start_of(&first.span, *t)).day)
                .collect();
            each.dedup();
            said["bar_days"] = json!(each);
        }
        said
    };
    // A group whose cells the chunks could not tell is worked out over every bar of the
    // period, one such group at a time (the threads were counted for columns a chunk long).
    // (Bars read where they are are read whole then, once.)
    let over_every_bar = Mutex::new(None::<Read>);
    let group_rows = |group: &[&FxTrial]| -> Result<Vec<Value>, QqlError> {
        let together: Vec<&BarProgram> = group.iter().flat_map(|t| t.programs.iter()).collect();
        let mut one = None;
        if back.is_some() {
            let kept = crate::fx_search::kept_bytes(wide, together.len());
            let rows = qrp_dsl::with_buffers_kept(kept, || {
                qrp_dsl::with_running_sums(running, || {
                    chunked_rows(
                        view,
                        (group, &together),
                        (&series, held_whole),
                        (from, chunk),
                        (days, times),
                    )
                })
            })?;
            if let Some(rows) = rows {
                return Ok(group
                    .iter()
                    .zip(rows)
                    .map(|(trial, said)| with_bar_days(trial, said))
                    .collect());
            }
            one = Some(over_every_bar.lock().unwrap_or_else(|e| e.into_inner()));
        }
        let unread = || QqlError::new("QQL_INTERNAL", "足を読めなかった");
        let read = match (&read, &mut one) {
            (Some(read), _) => read,
            (None, Some(lazily)) => {
                if lazily.is_none() {
                    let bytes = n * (BAR_BYTES + CELL_BYTES * (most + TRANSIENT_COLUMNS));
                    if bytes > HELD_BYTES {
                        return Err(QqlError::new(
                            "QQL_TOO_LARGE",
                            format!(
                                "{n}本の足を持つと約{}MBの見込みで、上限の{}MBを超えます。長い足にしてください",
                                bytes / 1_000_000,
                                HELD_BYTES / 1_000_000
                            ),
                        ));
                    }
                    **lazily = Some(Read::of(view, first, &Tails::default())?);
                }
                lazily.as_ref().ok_or_else(unread)?
            }
            (None, None) => return Err(unread()),
        };
        // The columns are as long as the bars from `from` on here. A group made for
        // columns a chunk long is worked out as many trials at a time as
        // [`TOGETHER_BYTES`] holds of those (one at least).
        let most_cells = TOGETHER_BYTES / CELL_BYTES / (n - from).max(1);
        let mut rows = Vec::with_capacity(group.len());
        let mut rest = group;
        while !rest.is_empty() {
            let mut taken = 1;
            let mut programs = rest[0].programs.len();
            while taken < rest.len() && programs + rest[taken].programs.len() <= most_cells {
                programs += rest[taken].programs.len();
                taken += 1;
            }
            let (part, after) = match back {
                Some(_) => rest.split_at(taken),
                None => rest.split_at(rest.len()),
            };
            rest = after;
            let together: Vec<&BarProgram> = part.iter().flat_map(|t| t.programs.iter()).collect();
            let mut columns = qrp_dsl::with_running_sums(running, || {
                crate::fx_search::evaluate_from(
                    view,
                    &first.span,
                    read.bars.as_ref(),
                    &read.upper,
                    &together,
                    from,
                    None,
                )
            })?
            .into_iter();
            for trial in part {
                // A safe point between the trials: a judgment of today's that waits for a
                // room gets this thread's.
                schedule::checkpoint();
                let worked: Vec<BarColumn> = columns.by_ref().take(trial.programs.len()).collect();
                let said = brief(view, trial, days, times, read.window_from(from), worked)?;
                rows.push(with_bar_days(trial, said));
            }
        }
        Ok(rows)
    };
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(usize::MAX));
    let done: Vec<Mutex<Option<GroupRows>>> = groups.iter().map(|_| Mutex::new(None)).collect();
    // A group after one that failed is not started, and the error is the first failing
    // group's, as one after another.
    let work = |told: &mut dyn FnMut()| {
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at >= groups.len() || at > failed.load(Ordering::Relaxed) {
                break;
            }
            schedule::checkpoint();
            // Asked to stop: the trials not begun yet are not run.
            let rows = if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
                Err(QqlError::new(
                    "QQL_CANCELLED",
                    "途中で止めました（止める指示があったので、残りの通りは流していません）",
                ))
            } else {
                group_rows(groups[at])
            };
            if rows.is_err() {
                failed.fetch_min(at, Ordering::Relaxed);
            }
            *done[at].lock().unwrap_or_else(|e| e.into_inner()) = Some(rows);
            told();
        }
    };
    // The rows of the groups done so far, in order, up to the first not done yet.
    let mut given = 0;
    let mut give = |each: &mut dyn FnMut(Value)| -> Result<(), QqlError> {
        while given < done.len() {
            let Some(rows) = done[given].lock().unwrap_or_else(|e| e.into_inner()).take() else {
                break;
            };
            given += 1;
            rows?.into_iter().for_each(&mut *each);
        }
        Ok(())
    };
    let mut early = Ok(());
    std::thread::scope(|scope| {
        for helper in helpers {
            let work = &work;
            scope.spawn(move || helper.run(|| work(&mut || {})));
        }
        work(&mut || {
            if early.is_ok() {
                early = give(each);
            }
        });
    });
    early?;
    give(each)
}

thread_local! {
    /// Whether the sweeps of this thread read a copy of the bars ([`with_bars_copied`]).
    static BARS_COPIED_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the sweeps ([`briefs`]) and the trials ([`run`]) of this thread reading a
/// copy of the bars, where they would read the Data Plane's 1-minute bars where they are: the rows are the same (a
/// test tells so, a measurement compares the two).
pub fn with_bars_copied<T>(f: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            BARS_COPIED_HERE.set(self.0);
        }
    }
    let _back = Back(BARS_COPIED_HERE.replace(true));
    f()
}

/// The most threads beside its own that [`briefs`] works on.
const HELPERS: usize = 3;

thread_local! {
    /// [`HELPERS`] of the sweeps of this thread ([`with_helpers`]).
    static HELPERS_HERE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Whether the sweeps of this thread work out columns as long as the bars
    /// ([`with_whole_columns`]).
    static WHOLE_COLUMNS_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The threads the last sweep of this thread worked on ([`threads_last`]).
    static THREADS_LAST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with the sweeps ([`briefs`]) of this thread that work out columns as long as
/// the bars working on `helpers` threads beside their own at most, in place of
/// [`HELPERS`]: the estimate of the memory still lets fewer work, and the rows are the
/// same whatever the threads (a measurement tries numbers of threads).
pub fn with_helpers<T>(helpers: usize, f: impl FnOnce() -> T) -> T {
    struct Back(Option<usize>);
    impl Drop for Back {
        fn drop(&mut self) {
            HELPERS_HERE.set(self.0);
        }
    }
    let _back = Back(HELPERS_HERE.replace(Some(helpers)));
    f()
}

/// Runs `f` with the sweeps ([`briefs`]) of this thread working out columns as long as the
/// bars, where they would work them out a chunk of bars at a time: the rows are the same
/// (a measurement of the sweeps that cannot be worked out in chunks, whose threads
/// [`HELPERS`] and the estimate of the memory bound).
pub fn with_whole_columns<T>(f: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            WHOLE_COLUMNS_HERE.set(self.0);
        }
    }
    let _back = Back(WHOLE_COLUMNS_HERE.replace(true));
    f()
}

/// The threads the last sweep ([`briefs`]) of this thread worked on, its own among them (0
/// before any): what the rooms, [`HELPERS`] and the estimate of the memory left of them.
pub fn threads_last() -> usize {
    THREADS_LAST.get()
}

/// The rows of the trials of one group of [`briefs`], or why the group failed.
type GroupRows = Result<Vec<Value>, QqlError>;

/// The most bytes of columns [`briefs`] works out together. Far under what the estimate
/// leaves: the process's peak was measured well over the estimate when the trials filled it
/// (docs/spec/qql.md §2.11c), and a heavy job's own limit is 500MB.
const TOGETHER_BYTES: usize = 60_000_000;

thread_local! {
    /// [`TOGETHER_BYTES`] of the sweeps of this thread that are worked out a chunk of bars
    /// at a time ([`with_together_bytes`]).
    static TOGETHER_BYTES_HERE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with the sweeps of this thread that are worked out a chunk of bars at a time
/// ([`chunked_rows`]) working out `bytes` of columns together, in place of
/// [`TOGETHER_BYTES`]: the rows are the same whatever the groups (a measurement tries
/// sizes, with [`crate::fx_search::with_chunk_bars`]).
pub fn with_together_bytes<T>(bytes: usize, f: impl FnOnce() -> T) -> T {
    struct Back(Option<usize>);
    impl Drop for Back {
        fn drop(&mut self) {
            TOGETHER_BYTES_HERE.set(self.0);
        }
    }
    let _back = Back(TOGETHER_BYTES_HERE.replace(Some(bytes)));
    f()
}

/// The bars before a period's first that a trial is given with it: a rule reads the bar
/// before the one it decides at.
const BEFORE_PERIOD: usize = 2;

/// The rows of a group of [`briefs`] (`group`, and the programs of its trials `together`),
/// worked out and followed a chunk of bars at a time: the columns held are a chunk long
/// whatever the period. `bars`: every bar read; `from`: the first bar the trials are given
/// (as the window of [`brief`]). `None` when the cells cannot be told a chunk at a time
/// ([`crate::fx_search::evaluate_chunk`]).
///
/// The chunks are of `chunk` bars from the series' first bar. The rows do not depend on
/// them, nor on the trials worked out together: a cell is told by the bars it reads and,
/// for a window summed as a running total ([`qrp_dsl::with_running_sums`]), by the place of
/// its bar in the series, which [`crate::fx_search::evaluate_chunk`] tells the evaluation.
fn chunked_rows(
    view: &View,
    (group, together): (&[&FxTrial], &[&BarProgram]),
    (series, whole): (&Runs<'_>, Option<FxBarsRef<'_>>),
    (from, chunk): (usize, usize),
    (days, times): (bool, Option<Times<'_>>),
) -> Result<Option<Vec<Value>>, QqlError> {
    let Some(back) = qrp_dsl::bars_read_back(together) else {
        return Ok(None);
    };
    let Some(first) = group.first() else {
        return Ok(Some(Vec::new()));
    };
    let calendar = crate::fx_search::calendar(view, &first.span, together)?;
    let n = series.len();
    let chunk = chunk.max(1);
    let walls: Vec<Tails<'_>> = group
        .iter()
        .map(|trial| trial.walled(&Tails::default()))
        .collect();
    // (Of a series held whole. One read where it is is of 1-minute bars: the minute
    // inside a bar is the bar, [`minute_at`].)
    let insides: Option<Vec<_>> = whole.map(|bars| {
        group
            .iter()
            .zip(&walls)
            .map(|(trial, tails)| minutes_inside(view, &trial.span, tails, bars.into(), times))
            .collect()
    });
    // The bars at hand of a chunk that is not of one run are copied here; a bar read where
    // it is is made of one minute.
    let mut copied = FxBars::default();
    let ones = match whole {
        Some(_) => Vec::new(),
        None => vec![1u32; chunk.saturating_add(back + 1).min(n)],
    };
    // Each trial's run, the bar entries are decided before, and its columns among those
    // of the group.
    let at = |t: i64| series.before(t).max(from);
    let mut columns_before = 0;
    let mut runs: Vec<(Follow, usize, std::ops::Range<usize>)> = group
        .iter()
        .map(|trial| {
            let columns = columns_before..columns_before + trial.programs.len();
            columns_before = columns.end;
            (
                Follow::from(at(trial.span.from), None),
                at(trial.span.to),
                columns,
            )
        })
        .collect();
    // What each trial says, of its trades as they are closed: the trades are not kept.
    let mut briefs: Vec<Brief> = group.iter().map(|trial| Brief::new(trial, days)).collect();
    let all_packable = group.iter().all(|trial| trial.sides.iter().all(packable));
    let mut lo = from / chunk * chunk;
    while lo < n && runs.iter().any(|(follow, end, _)| !follow.done(*end)) {
        // A safe point between the chunks: a judgment of today's that waits for a room gets
        // this thread's.
        schedule::checkpoint();
        // The bars at hand: the chunk's ([`Runs::chunk_end`]), and before them those the
        // expressions read back and one more.
        let back_to = lo.saturating_sub(back + 1);
        let hi = series.chunk_end(lo, back, chunk);
        let window = series.window(back_to..hi, &mut copied, &ones);
        // The entries and the exits that are all a cross of two means are left as the signs of the means
        // when the rules read nothing else of the columns: a byte a bar for a pair, not a cell of eight bytes and
        // its reason for each (the same cells, [`qrp_dsl::PackedColumn::at`]).
        let packed = if all_packable && packing() {
            crate::fx_search::evaluate_window_packed(
                &calendar,
                &first.span,
                (window, back_to),
                together,
                lo,
            )?
        } else {
            None
        };
        let columns = if packed.is_some() {
            PACKED_CHUNKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Vec::new()
        } else {
            let Some(columns) = crate::fx_search::evaluate_window(
                &calendar,
                &first.span,
                (window, back_to),
                together,
                lo,
            )?
            else {
                return Ok(None);
            };
            columns
        };
        let bars = series.placed(window, back_to);
        let minute = |bar: usize, side: Side| minute_at(bars, times, bar, side);
        let each = runs.iter_mut().zip(&mut briefs).zip(group).enumerate();
        for (which, (((follow, end, own), brief), trial)) in each {
            if follow.done(*end) {
                continue;
            }
            let sides = match &packed {
                Some(set) => [
                    packed_signals_of(&trial.sides[0], set, own.start),
                    packed_signals_of(&trial.sides[1], set, own.start),
                ],
                None => {
                    let worked = &columns[own.clone()];
                    [
                        signals_of(&trial.sides[0], worked),
                        signals_of(&trial.sides[1], worked),
                    ]
                }
            };
            let marks = trial.hours.as_ref().map(|hours| {
                // The bars from the one before the chunk's first, and the bar after its
                // last (a bar's marks are told from its own open and the next bar's).
                let before = lo.saturating_sub(1);
                let open_times: Vec<i64> = (before..(hi + 1).min(n))
                    .map(|bar| bars.open_times[bar])
                    .collect();
                let mut marks =
                    hours.marks_of(&open_times, 0..hi - before, trial.span.frame.micros());
                marks.first = before;
                marks
            });
            let inside: Option<Inside<'_>> = match (&insides, trial.stop_first) {
                (_, true) => None,
                (Some(insides), false) => Some(&insides[which]),
                (None, false) => Some(&minute),
            };
            follow.over(
                bars,
                (sides, lo),
                (trial.slippage, trial.fee, trial.carry),
                (*end, hi),
                inside,
                marks.as_ref(),
            );
            for trade in follow.trades.drain(..) {
                brief.push(trial, bars, &trade);
            }
        }
        qrp_dsl::give_back(columns);
        lo = hi;
    }
    Ok(Some(
        briefs
            .into_iter()
            .zip(group)
            .map(|(brief, trial)| brief.said(trial))
            .collect(),
    ))
}

/// A column of each of `programs` over every bar of `series`, read where it is: the cells
/// [`crate::fx_search::evaluate_in_chunks`] tells of a copy of the bars, a chunk at a time
/// ([`Runs::chunk_end`]). `None` as there.
fn columns_where(
    view: &View,
    span: &Span,
    series: &Runs<'_>,
    programs: &[&BarProgram],
    chunk: usize,
) -> Result<Option<Vec<BarColumn>>, QqlError> {
    let Some(back) = qrp_dsl::bars_read_back(programs) else {
        return Ok(None);
    };
    let calendar = crate::fx_search::calendar(view, span, programs)?;
    let n = series.len();
    let chunk = chunk.max(1);
    let mut columns: Vec<BarColumn> = programs
        .iter()
        .map(|_| BarColumn {
            values: Vec::with_capacity(n),
            reasons: Vec::with_capacity(n),
        })
        .collect();
    let wide = chunk.saturating_add(back + 1).min(n);
    let mut copied = FxBars::default();
    let ones = vec![1u32; wide];
    let kept = crate::fx_search::kept_bytes(wide, programs.len());
    qrp_dsl::with_buffers_kept(kept, || {
        let mut lo = 0;
        while lo < n {
            let back_to = lo.saturating_sub(back + 1);
            let hi = series.chunk_end(lo, back, chunk);
            let window = series.window(back_to..hi, &mut copied, &ones);
            let Some(cells) = crate::fx_search::evaluate_window(
                &calendar,
                span,
                (window, back_to),
                programs,
                lo,
            )?
            else {
                return Ok(None);
            };
            for (column, cells) in columns.iter_mut().zip(&cells) {
                column.values.extend_from_slice(&cells.values);
                column.reasons.extend_from_slice(&cells.reasons);
            }
            qrp_dsl::give_back(cells);
            lo = hi;
        }
        Ok(Some(columns))
    })
}

/// The minute inside a 1-minute bar ([`minutes_inside`]): the bar itself.
fn minute_at(bars: Placed<'_>, times: Option<Times<'_>>, bar: usize, side: Side) -> Vec<Minute> {
    let quotes = match side {
        Side::Long => &bars.bid,
        Side::Short => &bars.ask,
    };
    vec![(
        [0, 1, 2, 3].map(|v| quotes[v][bar]),
        times.and_then(|times| times(bars.open_times[bar])?.high_first(side)),
    )]
}

/// One trial's part of [`briefs`].
fn brief(
    view: &View,
    trial: &FxTrial,
    days: bool,
    times: Option<Times<'_>>,
    read: FxBarsRef<'_>,
    worked: Vec<BarColumn>,
) -> Result<Value, QqlError> {
    {
        let Outcome {
            bars: own, trades, ..
        } = outcome_over(
            view,
            trial,
            &Tails::default(),
            None,
            false,
            times,
            Hand::Lent(read, worked),
        )?;
        Ok(brief_said(trial, own.near(0), &trades, days))
    }
}

/// What [`briefs`] says of a trial whose trades over `bars` are `trades`.
fn brief_said(trial: &FxTrial, bars: Placed<'_>, trades: &[Trade], days: bool) -> Value {
    let mut brief = Brief::new(trial, days);
    for trade in trades {
        brief.push(trial, bars, trade);
    }
    brief.said(trial)
}

/// What [`briefs`] says of a trial, of its trades taken one at a time in the order closed.
struct Brief {
    tally: Tally,
    /// By the trading day (cut at `day_start`, as `trade_days`): the trades closed on it
    /// (what the day said is known when it is over), and the trades entered on it with what
    /// they came to in the end.
    by_day: Option<BTreeMap<i64, [f64; 8]>>,
}

impl Brief {
    fn new(trial: &FxTrial, days: bool) -> Brief {
        Brief {
            tally: Tally::new(crate::fx::pip_of(trial.span.source, trial.span.pair)),
            by_day: days.then(BTreeMap::new),
        }
    }

    fn push<'a>(&mut self, trial: &FxTrial, bars: impl Into<Placed<'a>>, trade: &Trade) {
        let bars = bars.into();
        let (span, pip) = (&trial.span, self.tally.pip);
        self.tally.push(bars, trade);
        if let Some(by_day) = &mut self.by_day {
            for (which, bar) in [trade.exit_bar, trade.entry_bar].into_iter().enumerate() {
                let of = by_day
                    .entry(day_start_of(span, bars.open_times[bar]))
                    .or_default();
                of[which * 3] += 1.0;
                of[which * 3 + 1] += trade.outcome();
                of[which * 3 + 2] += trade.pips(pip);
                if which == 0 {
                    // What the trade paid, by the day it was closed on.
                    let paid = trade.paid_at(bars, trial.slippage);
                    of[6] += paid / trade.entry_price;
                    of[7] += paid / pip;
                }
            }
        }
    }

    fn said(self, trial: &FxTrial) -> Value {
        let span = &trial.span;
        let closes = trial.sides.iter().flatten().any(Rules::closes);
        let moves = trial.sides.iter().flatten().any(Rules::moves);
        let timed = trial.hours.as_ref().is_some_and(|h| h.flat.is_some());
        let mut said = json!({
            "asset": span.asset(),
            "pair": span.pair,
            "frame": span.frame.name(),
            "pip_size": self.tally.pip,
            "summary": {
                "all": self.tally.said((closes, moves, timed)),
            },
        });
        if let Some(by_day) = self.by_day {
            said["days"] = by_day
                .into_iter()
                .map(|(start, of)| {
                    let mut row = vec![json!(fx_clock(start).day)];
                    row.extend(of.iter().map(|figure| json!(figure)));
                    Value::Array(row)
                })
                .collect();
        }
        said
    }
}

pub fn run(view: &View, query: &FxTrial) -> Result<Value, QqlError> {
    run_with_times(view, query, None)
}

/// [`run`], where a minute that reached a stop and a take-profit both is told by `times`
/// which it reached first, when they hold that minute.
pub fn run_with_times(
    view: &View,
    query: &FxTrial,
    times: Option<Times<'_>>,
) -> Result<Value, QqlError> {
    run_spent(view, query, times).map(|(result, _)| result)
}

/// [`run_with_times`], and where the time of working out the trades went (reading the bars,
/// the expressions, following the rules). Making the answer of them comes after and is not
/// in it.
pub fn run_spent(
    view: &View,
    query: &FxTrial,
    times: Option<Times<'_>>,
) -> Result<(Value, Spent), QqlError> {
    let span = &query.span;
    let Outcome {
        bars: own,
        trades,
        open,
        counts,
        period,
        held_bytes,
        stat_columns,
        expected,
        spent,
        legs: leg_lists,
        repaint,
        ..
    } = outcome_over(
        view,
        query,
        &Tails::default(),
        None,
        true,
        times,
        Hand::Where,
    )?;
    let bars = own.near(0);
    let (lo, hi) = (period.start, period.end);
    let n = bars.len();
    let pip = crate::fx::pip_of(span.source, span.pair);
    let shown: Vec<&Trade> = if query.newest_first {
        trades.iter().rev().take(query.limit).collect()
    } else {
        trades.iter().take(query.limit).collect()
    };
    let lotted = query.sides.iter().flatten().any(Rules::lotted);
    let rows: Vec<Value> = shown
        .iter()
        .map(|t| {
            let bars = own.near(t.entry_bar);
            let e = excursion(bars, t, pip);
            let row = [
                json!(jst_text(bars.open_times[t.entry_bar])),
                json!(t.side.name()),
                json!(t.entry_price),
                json!(jst_text(bars.open_times[t.exit_bar])),
                json!(t.exit_price),
                json!(t.reason.code()),
                json!(t.exit_bar - t.entry_bar + 1),
                number(t.outcome()),
                number(t.pips(pip)),
                number(e.best),
                json!(e.best_bar),
                number(e.worst),
                json!(e.worst_bar),
                number(spread_pips(bars, t.entry_bar, pip)),
                number(spread_pips(bars, t.exit_bar, pip)),
            ];
            let later = query
                .horizons
                .iter()
                .flat_map(|n| later(bars, t, pip, *n).values().map(known));
            // What was known when the order was put, after the columns there were before.
            let decided = [
                decided_time(bars, t),
                known(waited_bars(t)),
                known(decided_spread_pips(bars, t, pip)),
            ];
            // What the trade was made of, when a side may hold several lots.
            let made = lotted
                .then(|| [json!(t.legs), json!(t.lots), number(t.max_qty)])
                .into_iter()
                .flatten();
            Value::Array(
                row.into_iter()
                    .chain(later)
                    .chain(decided)
                    .chain(made)
                    .collect(),
            )
        })
        .collect();
    // The fills of the trades listed, one row each (docs/spec/qql.md 2.11d): the row of the
    // trade in `rows`, the lot, its quantity (the first entry is 1), and the fill.
    let leg_rows: Vec<Value> = leg_lists
        .iter()
        .flat_map(|(k, legs)| {
            let row = if query.newest_first {
                trades.len() - 1 - k
            } else {
                *k
            };
            let side = trades[*k].side;
            let own = &own;
            legs.iter().map(move |leg| {
                let times = |bar: usize| json!(jst_text(own.near(bar).open_times[bar]));
                json!([
                    row,
                    leg.lot,
                    number(leg.qty),
                    times(leg.entry_bar),
                    leg.entry_price,
                    times(leg.exit_bar),
                    leg.exit_price,
                    Reason::of_leg(leg.reason).code(),
                    number(leg.outcome(side)),
                ])
            })
        })
        .collect();
    // A trade's excursion is read once, for the summary of all and the one of its side.
    let read: Vec<(&Trade, Excursion)> = trades
        .iter()
        .map(|t| (t, excursion(own.near(t.entry_bar), t, pip)))
        .collect();
    let of = |side: Side| -> Vec<(&Trade, Excursion)> {
        read.iter()
            .filter(|(t, _)| t.side == side)
            .copied()
            .collect()
    };
    // By the month (Japan's) the trade was closed in.
    let mut months: BTreeMap<i32, [(u64, f64, f64); 2]> = BTreeMap::new();
    for t in &trades {
        let month = Date(fx_clock(bars.open_times[t.exit_bar]).day).month();
        let cell = &mut months.entry(month).or_default()[t.side.index()];
        cell.0 += 1;
        cell.1 += t.outcome();
        cell.2 += t.pips(pip);
    }
    let monthly: Vec<Value> = months
        .into_iter()
        .map(|(month, [long, short])| {
            let (year, m, _) = Date::first_of_month(month).ymd();
            json!([
                format!("{year:04}-{m:02}"),
                long.0 + short.0,
                long.1 + short.1,
                long.0,
                long.1,
                short.0,
                short.1,
                long.2 + short.2,
                long.2,
                short.2,
            ])
        })
        .collect();
    // By the trading day the trade was closed in, over every trade (not bound by `limit`).
    // Whether a side looks at a level by the close: the tables then count those exits too.
    let closes = query.sides.iter().flatten().any(Rules::closes);
    let moves = query.sides.iter().flatten().any(Rules::moves);
    // Whether the query closes at a time of day: the tables then count those exits too.
    let timed = query.hours.as_ref().is_some_and(|h| h.flat.is_some());
    let mut day_columns = vec![
        "day",
        "trades",
        "sum_pips",
        "sum_return",
        "stop",
        "take",
        "exit",
        "max_bars",
    ];
    if closes {
        day_columns.extend(["stop_close", "take_close"]);
    }
    if timed {
        day_columns.push("time");
    }
    let mut days: BTreeMap<i64, (u64, f64, f64, [u64; Reason::COUNT])> = BTreeMap::new();
    for t in &trades {
        let cell = days
            .entry(day_start_of(span, bars.open_times[t.exit_bar]))
            .or_default();
        cell.0 += 1;
        cell.1 += t.pips(pip);
        cell.2 += t.outcome();
        cell.3[Reason::ALL
            .iter()
            .position(|r| *r == t.reason)
            .expect("a reason")] += 1;
    }
    let trade_days: Vec<Value> = days
        .into_iter()
        .map(|(start, (count, pips, sum, reasons))| {
            let mut row = json!([
                Date(fx_clock(start).day).to_string(),
                count,
                number(pips),
                number(sum),
                reasons[0],
                reasons[1],
                reasons[2],
                reasons[3],
            ]);
            if closes {
                let row = row.as_array_mut().expect("an array");
                row.extend([json!(reasons[4]), json!(reasons[5])]);
            }
            if timed {
                row.as_array_mut()
                    .expect("an array")
                    .push(json!(reasons[6]));
            }
            row
        })
        .collect();
    let open = open.map(|p| {
        let last = n - 1;
        let (mark, unrealised, unrealised_pips) = match p.side {
            Side::Long => (
                bars.bid[3][last],
                bars.bid[3][last] / p.entry_price - 1.0,
                (bars.bid[3][last] - p.entry_price) / pip,
            ),
            Side::Short => (
                bars.ask[3][last],
                1.0 - bars.ask[3][last] / p.entry_price,
                (p.entry_price - bars.ask[3][last]) / pip,
            ),
        };
        json!({
            "side": p.side.name(),
            "entry_time": jst_text(bars.open_times[p.entry_bar]),
            "entry_price": p.entry_price,
            "last_time": jst_text(bars.open_times[last]),
            "last_price": mark,
            "unrealised_return": number(unrealised),
            "unrealised_pips": number(unrealised_pips),
        })
    });
    let stats = query.stats.as_ref().map(|spec| {
        stats_table(
            spec,
            &query.horizons,
            &stat_columns,
            &own,
            &trades,
            span.pair,
            pip,
        )
    });
    let columns: Vec<String> = [
        "entry_time",
        "side",
        "entry_price",
        "exit_time",
        "exit_price",
        "reason",
        "bars",
        "return",
        "pips",
        "best_pips",
        "best_bar",
        "worst_pips",
        "worst_bar",
        "entry_spread_pips",
        "exit_spread_pips",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(query.horizons.iter().flat_map(|n| horizon_names(*n)))
    .chain(["decided_time", "waited_bars", "decided_spread_pips"].map(str::to_owned))
    .chain(
        lotted
            .then(|| ["legs", "lots", "max_qty"].map(str::to_owned))
            .into_iter()
            .flatten(),
    )
    .collect();
    let mut result = json!({
        "kind": "fx_trial",
        "asset": span.asset(),
        "pair": span.pair,
        "frame": span.frame.name(),
        "pip_size": pip,
        "summary": {
            "all": summary_of(&read, pip, (closes, moves, timed)),
            "long": query.sides[0].as_ref().map(|_| summary_of(&of(Side::Long), pip, (closes, moves, timed))),
            "short": query.sides[1].as_ref().map(|_| summary_of(&of(Side::Short), pip, (closes, moves, timed))),
        },
        "columns": columns,
        "rows": rows,
        "total_rows": trades.len(),
        "truncated": trades.len() > shown.len(),
        "monthly": {
            "columns": ["month", "trades", "sum_return", "long_trades", "long_sum_return", "short_trades", "short_sum_return", "sum_pips", "long_sum_pips", "short_sum_pips"],
            "rows": monthly,
        },
        "trade_days": {
            "columns": day_columns,
            "rows": trade_days,
        },
        "legs": lotted.then(|| json!({
            "columns": ["trade", "lot", "qty", "entry_time", "entry_price", "exit_time", "exit_price", "reason", "return"],
            "rows": leg_rows,
        })),
        "open_position": open,
        "bars_in_period": hi - lo,
        "bars_evaluated": n,
        "flat_bars": counts.flat_bars,
        "unknown_entries": counts.unknown_entries,
        "unknown_exits": counts.unknown_exits,
        "unknown_levels": counts.unknown_levels,
        "conflicts": counts.conflicts,
        "unfilled": counts.unfilled,
        "held_mb": held_bytes / 1_000_000,
        "held_limit_mb": HELD_BYTES / 1_000_000,
        "held": held(view, span.source, span.pair, span.day_start),
        "notes": [
            "判断は足の終値のあと、約定は次の足の始値。買いは ASK、売りは BID（買いから入った建玉は BID で売り、売りから入った建玉は ASK で買い戻す）",
            "stop_loss・take_profit は建てた値に対する比。足の中の高値・安値で届いたかを見て、同じ足で両方に届くなら、中の1分足・足の実体の順で先に届いた方を決め、決まらなければ損切りを先にします（stop_first: true なら必ず損切りが先）。足の始値がすでに越えていれば、その始値で約定します",
            "建玉は同時に1つ、1単位。return は建てた値に対する損益の比で、sum_return はその単純な合計（複利ではありません）。max_drawdown は合計の山からの最大の落ち込み",
            if query.fee > 0.0 {
                "証拠金・スワップ・ロスカットは入っていません。手数料は commission_rate（約定金額に対する割合）を、建てと決済の約定ごとに引いています（利確の約定にも掛かります。return・pips に入っています）。slippage_bps は成行の約定（建て・条件での決済・損切り）にだけ掛けます"
            } else {
                "証拠金・スワップ・ロスカット・手数料は入っていません（手数料は commission_rate で入れられます。GMOコインの API 経由の注文は 0.00002）。slippage_bps は成行の約定（建て・条件での決済・損切り）にだけ掛けます"
            },
            "建てる判断は期間の足だけ。建てた建玉は期間を越えても決済まで追います。月は決済した足の日本時間の月",
        ],
    });
    if let Some(stats) = stats {
        result["trade_stats"] = stats;
    }
    if let Some(expected) = expected {
        result["expected"] = expected;
    }
    if let Some(note) = crate::fx::source_note(span.source) {
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!(note));
    }
    if matches!(span.source, crate::fx::Source::Crypto { .. }) {
        result["notes"].as_array_mut().expect("the notes").push(json!(format!(
            "持ち越しの費用は carry_bps_per_day（{}）を、建玉が日本時間 6:00 をまたぐたびに、建てた値に対する割合として引いています（return・pips に入っています。6:00 ちょうどに始まる足で建てた分はその 6:00 を数えず、6:00 ちょうどに始まる足で決済した分は数えます。足の中で損切り・利確になった決済は、その足の始まりの時刻で数えます）。持ったままの建玉の含み（unrealised）には入れていません",
            query.canonical["carry_bps_per_day"]
        )));
    }
    let mut pairs = vec![span.pair];
    pairs.extend(query.pairs_read());
    if let Some(note) =
        crate::fx_search::rates_note(view, &pairs, &query.programs.iter().collect::<Vec<_>>())
    {
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!(note));
    }
    if let Some(note) =
        crate::fx_search::swaps_note(view, &pairs, &query.programs.iter().collect::<Vec<_>>())
    {
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!(note));
    }
    if let Some(note) =
        crate::fx_search::cot_note(view, &pairs, &query.programs.iter().collect::<Vec<_>>())
    {
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!(note));
    }
    if query.intrabar {
        let (entries, gone) = repaint.unwrap_or_default();
        result["intrabar"] = json!({
            "frame": span.frame.name(),
            "minutes_per_bar": span.frame.minutes(),
            "minutes": hi - lo,
            "entries_in_ended_bars": entries,
            "entries_not_true_at_the_bars_end": gone,
        });
        result["notes"].as_array_mut().expect("the notes").push(json!(
            "intrabar（足の途中で判断する）: frame の足が終わるのを待たず、1分足が終わるたびに、その足の始まりからそこまでを最後の1本として規則を判断します（過去の足は終わった足。持ち越す値の状態は終わった足でだけ進みます）。条件が立った最初の1分足の次の1分足の始値で約定し、1つの足につき1つの向きに最大1回です。約定・損切り・利確・足の数（max_bars・待つ足の数は frame の足の数×その足の分数の1分足）は1分足で数え、取引の行の足の番号と時刻も1分足のものです。足の途中の判断が足の確定時に外れたかは、取引の判断のうち終わった足の分を数えて intrabar.entries_not_true_at_the_bars_end に出します（足の最後の分で、その向きの建ての条件が真でない件数）"
        ));
    }
    if query
        .sides
        .iter()
        .flatten()
        .any(|r| r.limit.is_some_and(|l| l.stop))
    {
        result["stop_orders"] = json!(counts.stop_orders);
        result["stop_unfilled"] = json!(counts.stop_unfilled);
        result["notes"].as_array_mut().expect("the notes").push(json!(
            "entry_stop（逆指値で入る）: level は判断した足の終値でわかっている価格（足の式。確定した山・谷の価格など）で、次の足から bars 本のあいだ待ちます。買いは ASK がレベルまで上がった足、売りは BID がレベルまで下がった足で約定し、値はレベル、足がレベルを越えて始まった時はその足の始値で、どちらも slippage_bps を掛けます（成行と同じ）。レベルがすでに越えられている時は次の足の始値で約定します。待っているあいだは次の判断をしません（flat_bars に入りません）。約定しなかった注文は stop_unfilled、置いた数は stop_orders。足の中で約定した足では、損切りに届いていれば損切りにし、利確は見ません（その足の高値・安値が約定の前か後か分からないため）。hours があれば、時間帯の外で始まる足で注文を取り消します。届けば必ず全部約定するものとしています（実際の約定拒否・一部約定は数えません）"
        ));
    }
    if query
        .sides
        .iter()
        .flatten()
        .any(|r| r.limit.is_some_and(|l| !l.stop))
    {
        result["limit_orders"] = json!(counts.limit_orders);
        result["limit_unfilled"] = json!(counts.limit_unfilled);
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(json!("entry_limit（指値で入る）: 判断した足の終値の from（bid・ask・mid）から、有利な側へ offset だけ離した値に指値を置き、次の足から bars 本のあいだ待ちます。買いは ASK、売りは BID が、指値を beyond だけ越えた足で約定し、値はいつも指値の値です（足がそれより有利に始まっても指値の値。slippage_bps は掛けません）。待っているあいだは次の判断をしません（flat_bars に入りません）。約定しなかった指値は limit_unfilled、置いた数は limit_orders。足の中で約定した足では、損切りに届いていれば損切りにし、利確は見ません（その足の高値・安値が約定の前か後か分からないため）。hours があれば、時間帯の外で始まる足で指値を取り消します。届けば必ず全部約定するものとしています（実際の約定拒否・一部約定は数えません）"));
    }
    if lotted {
        result["notes"].as_array_mut().expect("the notes").push(json!(
            "積み増し・部分決済（docs/spec/qql.md 2.11d）: 取引は、最初のロットを建ててから持っている数量が0になるまでの一連で、勝ち・負けと本数は取引の単位で数えます。return は、明細（ロットを閉じた1回の約定）で勝った金額（数量×（決済値−建値）、手数料・持った費用を引く）の合計を、建てた金額（数量×建値の合計）で割った値です。entry_price は建てた数量加重の平均建値、exit_price は決済した数量加重の平均決済価格（個々の約定の値ではありません）。reason は取引の最後の明細の理由です。legs は明細の数、lots は建てたロットの数、max_qty は同時に持った数量の最大（最初の建てを1とした倍数）。足の中で複数のロットの損切り・利確に届いた時は、先の種類だけをその足で約定します（known-limits R50）"
        ));
    }
    if query.hours.is_some() {
        result["outside_hours"] = json!(counts.outside_hours);
        result["notes"]
            .as_array_mut()
            .expect("the notes")
            .push(match query.hours.as_ref().map(|hours| hours.zone) {
                Some(zone) if zone != Zone::Japan => json!(format!(
                    "hours（{} の時計。夏時間の切り替えはその土地の規則）: entry の外で始まる足では建てません（outside_hours はその回数。損切り・利確・決済の条件は時間帯の外でも見続けます）。flat の時刻以後の最初の足の始値で、持っている建玉を決済します（理由は TIME。その足では建てません）。足が無い時間をまたいだら、次に来た足の始値です",
                    zone.name()
                )),
                _ => json!("hours（日本時間）: entry_jst の外で始まる足では建てません（outside_hours はその回数。損切り・利確・決済の条件は時間帯の外でも見続けます）。flat_jst の時刻以後の最初の足の始値で、持っている建玉を決済します（理由は TIME。その足では建てません）。足が無い時間をまたいだら、次に来た足の始値です"),
            });
    }
    Ok((result, spent))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trade of several lots shows, as a trade, the return its book gives (costs included),
    /// and the exit price shown is the average of the prices left at.
    #[test]
    fn a_trade_of_several_lots_has_the_return_of_its_book() {
        use crate::fx_book::{Book, Lot, Said};
        let lot = |bar: usize, price: f64, qty: f64| Lot {
            id: 0,
            qty,
            entered: qty,
            entry_bar: bar,
            entry_price: price,
            stop: None,
            take: None,
            stop_close: None,
            take_close: None,
            breakeven: None,
            moved: false,
            max_bars: None,
            by_limit: false,
            decided: None,
        };
        for side in [Side::Long, Side::Short] {
            let mut book = Book::open(side, lot(1, 100.0, 3.0), None, None);
            assert!(book.add(lot(2, 110.0, 1.0)));
            let said = Said {
                exit: true,
                ..Said::default()
            };
            let decision = book.at_close(4, 104.9, &said);
            // A commission of 0.1% of each price and a holding cost of 1 bp per bar held.
            book.fill(
                &decision,
                5,
                104.9,
                (0.001, &|from, to| 0.0001 * (to - from) as f64),
            );
            let series = book.finish();
            let trade = Trade::of_series(&series);
            assert!(
                (trade.outcome() - series.ratio()).abs() < 1e-12,
                "{side:?}: {} != {}",
                trade.outcome(),
                series.ratio()
            );
            // The quantity-weighted entry, and the exit price of the single fill price.
            assert!((trade.entry_price - 102.5).abs() < 1e-12);
            assert!((trade.exit_price - 104.9).abs() < 1e-12);
        }
    }

    /// Bars one minute apart whose BID is `[open, high, low, close]`, the ASK 0.02 above it.
    fn bars(bid: &[[f64; 4]]) -> FxBars {
        let column = |value: usize, add: f64| bid.iter().map(|b| b[value] + add).collect();
        FxBars {
            open_times: (0..bid.len() as i64).map(|i| i * 60_000_000).collect(),
            bid: [0, 1, 2, 3].map(|v| column(v, 0.0)),
            ask: [0, 1, 2, 3].map(|v| column(v, 0.02)),
            minutes: vec![1; bid.len()],
        }
    }

    fn flat(level: f64) -> [f64; 4] {
        [level; 4]
    }

    /// `HH:MM` of Japan on a day, as an instant.
    fn jst(day: i64, hour: i64, minute: i64) -> i64 {
        day * DAY_MICROS + (hour * 60 + minute) * 60_000_000 - JST_MICROS
    }

    /// A limit order waits at its price from the bar after the one it is decided at, is
    /// filled at that price in the bar whose quote came to it, and is taken off after its
    /// bars.
    #[test]
    fn a_limit_order_is_filled_at_its_price_in_the_bar_the_quote_came_to_it() {
        // Decided at bar 0: a buy at the BID's close, 100. The ASK (0.02 above) comes to it
        // in bar 2 (its low 99.92), not in bar 1 (100.01).
        let series = bars(&[
            flat(100.0),
            [100.0, 100.5, 99.99, 100.2],
            [100.2, 100.3, 99.9, 100.1],
            flat(100.1),
            flat(100.4),
        ]);
        let entry = lit(&[0], 5);
        let waits = |bars: usize, beyond: f64| Signals {
            max_bars: Some(2),
            limit: Some(Limit {
                from: Quote::Bid,
                offset: Distance::Fixed(0.0),
                stop: false,
                beyond,
                bars,
            }),
            ..only(&entry)
        };
        // Slippage moves the market exit, not the limit's fill.
        let (trades, open, counts) = simulate(&series, [Some(waits(2, 0.0)), None], 0.001, 0..5);
        assert_eq!(
            trades,
            vec![Trade {
                legs: 1,
                lots: 1,
                max_qty: 1.0,
                side: Side::Long,
                entry_bar: 2,
                entry_price: 100.0,
                exit_bar: 4,
                exit_price: 100.4 * (1.0 - 0.001),
                reason: Reason::MaxBars,
                stop: None,
                take: None,
                order: None,
                moved: false,
                fee: 0.0,
                carry: 0.0,
                by_limit: true,
                decided_bar: Some(0),
            }]
        );
        assert!(open.is_none());
        assert_eq!((counts.limit_orders, counts.limit_unfilled), (1, 0));
        // The bars it waited over are not flat bars: 0 (decided), and 4 after the exit.
        assert_eq!(counts.flat_bars, 2);
        // What it paid: half the spread at both bars, and the exit's slippage only.
        let paid = trades[0].paid(series.as_ref(), 0.001);
        assert!((paid - (0.02 + 100.4 * 0.001)).abs() < 1e-9, "{paid}");
        // One bar of waiting: taken off unfilled. So is one the ASK has to go 0.2% beyond.
        for rules in [waits(1, 0.0), waits(2, 0.002)] {
            let (trades, open, counts) = simulate(&series, [Some(rules), None], 0.0, 0..5);
            assert!(trades.is_empty() && open.is_none());
            assert_eq!((counts.limit_orders, counts.limit_unfilled), (1, 1));
        }
        // Inside the bar of the fill: a stop the bar reached is taken (the BID's low 99.9),
        // a take-profit is not (its high may be from before the fill).
        let stopped = Signals {
            stop: Some(Distance::Fixed(0.001)),
            ..waits(2, 0.0)
        };
        let (trades, ..) = simulate(&series, [Some(stopped), None], 0.0, 0..5);
        assert_eq!(
            (trades[0].exit_bar, trades[0].exit_price, trades[0].reason),
            (2, 100.0 * (1.0 - 0.001), Reason::Stop)
        );
        let taken = Signals {
            take: Some(Distance::Fixed(0.002)),
            ..waits(2, 0.0)
        };
        let (trades, ..) = simulate(&series, [Some(taken), None], 0.0, 0..5);
        assert_eq!((trades[0].exit_bar, trades[0].reason), (4, Reason::MaxBars));
        // Outside the hours: the order is taken off at the bar that begins outside them.
        let marks = Marks {
            first: 0,
            entry: vec![true, false, true, true, true],
            flat: vec![false; 5],
        };
        let (trades, _, counts) = simulate_from(
            series.as_ref(),
            [Some(waits(2, 0.0)), None],
            (0.0, 0.0, 0.0),
            0..5,
            None,
            None,
            Some(&marks),
        );
        assert!(trades.is_empty());
        assert_eq!((counts.limit_orders, counts.limit_unfilled), (1, 1));
        // An order the series ends on has no bar to be filled in.
        let (_, _, counts) = simulate(&series, [Some(waits(2, 0.0)), None], 0.0, 0..1);
        assert_eq!(counts.limit_unfilled, 0);
        let last = lit(&[4], 5);
        let (_, _, counts) = simulate(
            &series,
            [
                Some(Signals {
                    entry: &last,
                    ..waits(2, 0.0)
                }),
                None,
            ],
            0.0,
            0..5,
        );
        assert_eq!((counts.unfilled, counts.limit_orders), (1, 0));
    }

    /// A sell waits above the quote; a bar that opens beyond the order is filled at the
    /// order's price, not the better open, and the whole bar is the position's.
    #[test]
    fn a_limit_order_a_bar_opens_beyond_is_filled_at_the_orders_price() {
        // Decided at bar 0: a sell 0.1% above the ASK's close (100.02), at 100.12002. Bar 1's
        // BID opens at 100.2.
        let series = bars(&[flat(100.0), [100.2, 100.2, 99.9, 100.0], flat(100.0)]);
        let entry = lit(&[0], 3);
        let short = Signals {
            take: Some(Distance::Fixed(0.001)),
            limit: Some(Limit {
                from: Quote::Ask,
                offset: Distance::Fixed(0.001),
                stop: false,
                beyond: 0.0,
                bars: 1,
            }),
            ..only(&entry)
        };
        let (trades, ..) = simulate(&series, [None, Some(short)], 0.0, 0..3);
        let price = 100.02 * 1.001;
        assert_eq!(trades.len(), 1);
        let t = trades[0];
        assert_eq!((t.side, t.entry_bar, t.exit_bar), (Side::Short, 1, 1));
        assert_eq!((t.entry_price, t.reason), (price, Reason::Take));
        assert_eq!(t.exit_price, price * (1.0 - 0.001));
        // An unknown distance, or one below 0: no order.
        let unknown = [f64::NAN, -0.001, 0.0];
        let (_, _, counts) = simulate(
            &series,
            [
                None,
                Some(Signals {
                    limit: Some(Limit {
                        offset: Distance::Column(&unknown),
                        ..short.limit.unwrap()
                    }),
                    ..short
                }),
            ],
            0.0,
            0..1,
        );
        assert_eq!((counts.unknown_levels, counts.limit_orders), (1, 0));
    }

    /// A stop order waits at its level from the bar after the one it is decided at, is
    /// filled in the bar whose ASK rose (a sell: BID fell) to it, at the level, or at the
    /// open of a bar that opens beyond it, and is a market order once reached: it pays
    /// `slippage`.
    #[test]
    fn a_stop_order_is_filled_at_its_level_or_at_the_open_beyond_it() {
        let entry = lit(&[0], 5);
        let waits = |level: f64, bars: usize| Signals {
            max_bars: Some(2),
            limit: Some(Limit {
                from: Quote::Mid,
                offset: Distance::Fixed(level),
                stop: true,
                beyond: 0.0,
                bars,
            }),
            ..only(&entry)
        };
        // The ASK's high is 100.32 in bar 1 (the level 100.5 is not reached) and 100.62 in
        // bar 2, which opens at 100.22: filled inside the bar, at the level.
        let series = bars(&[
            flat(100.0),
            [100.0, 100.3, 99.95, 100.2],
            [100.2, 100.6, 100.1, 100.5],
            flat(100.5),
            flat(100.9),
        ]);
        let (trades, open, counts) = simulate(&series, [Some(waits(100.5, 2)), None], 0.001, 0..5);
        assert!(open.is_none());
        assert_eq!((counts.stop_orders, counts.stop_unfilled), (1, 0));
        assert_eq!((counts.limit_orders, counts.limit_unfilled), (0, 0));
        assert_eq!(trades.len(), 1);
        let t = trades[0];
        assert_eq!((t.side, t.entry_bar, t.exit_bar), (Side::Long, 2, 4));
        assert_eq!(t.entry_price, 100.5 * (1.0 + 0.001));
        assert_eq!((t.decided_bar, t.by_limit), (Some(0), false));
        // What it paid: half the spread at both bars and the slippage of both fills.
        let paid = t.paid(series.as_ref(), 0.001);
        let moved = |p: f64, up: bool| if up { p - p / 1.001 } else { p / 0.999 - p };
        let want = 0.02 + moved(t.entry_price, true) + moved(t.exit_price, false);
        assert!((paid - want).abs() < 1e-9, "{paid} != {want}");
        // Waiting one bar only: taken off unfilled.
        let (trades, _, counts) = simulate(&series, [Some(waits(100.5, 1)), None], 0.0, 0..5);
        assert!(trades.is_empty());
        assert_eq!((counts.stop_orders, counts.stop_unfilled), (1, 1));
        // A bar that opens beyond the level (the ASK 101.02) is filled at its open, the
        // whole bar the position's; so is a level already below the market.
        let gap = bars(&[
            flat(100.0),
            [101.0, 101.2, 100.9, 101.1],
            flat(101.1),
            flat(101.1),
        ]);
        for level in [100.5, 99.0] {
            let entry = lit(&[0], 4);
            let rules = Signals {
                entry: &entry,
                ..waits(level, 1)
            };
            let (trades, ..) = simulate(&gap, [Some(rules), None], 0.0, 0..4);
            assert_eq!(
                (trades[0].entry_bar, trades[0].entry_price),
                (1, 101.02),
                "level {level}"
            );
        }
        // A sell is filled when the BID falls to the level; the stop-loss of the fill bar
        // counts (the ASK's high 100.22 is 0.2% above 100.0, so the position is stopped).
        let down = bars(&[
            flat(100.0),
            [100.0, 100.2, 99.4, 99.6],
            flat(99.6),
            flat(99.6),
        ]);
        let sell = |stop: Option<f64>| Signals {
            stop: stop.map(Distance::Fixed),
            ..waits(99.5, 2)
        };
        let (trades, ..) = simulate(&down, [None, Some(sell(None))], 0.0, 0..4);
        assert_eq!(
            (trades[0].side, trades[0].entry_bar, trades[0].entry_price),
            (Side::Short, 1, 99.5)
        );
        let (trades, ..) = simulate(&down, [None, Some(sell(Some(0.002)))], 0.0, 0..4);
        assert_eq!(
            (trades[0].exit_bar, trades[0].reason, trades[0].exit_price),
            (1, Reason::Stop, 99.5 * 1.002)
        );
        // An unknown level, or one at or below 0: no order.
        let unknown = [f64::NAN, 0.0, -1.0];
        let rules = Signals {
            limit: Some(Limit {
                offset: Distance::Column(&unknown),
                ..waits(100.5, 1).limit.unwrap()
            }),
            ..waits(100.5, 1)
        };
        let (_, _, counts) = simulate(&series, [Some(rules), None], 0.0, 0..1);
        assert_eq!((counts.unknown_levels, counts.stop_orders), (1, 0));
    }

    #[test]
    fn an_entry_is_taken_inside_the_hours_and_what_is_held_is_closed_at_the_time_of_day() {
        // Bars of one minute from 09:00 of Japan (`bars` begins at 00:00 UTC), the entry lit
        // at every bar. Entries from 09:02 to 09:04 (out), closed at 09:05.
        let series = bars(&[
            flat(100.0),
            flat(100.0),
            flat(101.0),
            flat(102.0),
            flat(103.0),
            flat(104.0),
            flat(105.0),
            flat(106.0),
        ]);
        let hours = Hours {
            zone: Zone::Japan,
            entry: Some(vec![(9 * 60 + 2, 9 * 60 + 4)]),
            flat: Some(9 * 60 + 5),
        };
        let marks = hours.marks(&series.open_times, 60_000_000);
        // By the bar decided at: the next open is 09:02 or 09:03; 09:05 is the open after
        // bar 4. The last bar is judged by its end (09:08).
        assert_eq!(
            marks.entry,
            [false, true, true, false, false, false, false, false]
        );
        assert_eq!(
            marks.flat,
            [false, false, false, false, true, false, false, false]
        );
        let entry = vec![1.0; 8];
        let run = |marks: Option<&Marks>| {
            simulate_from(
                series.as_ref(),
                [Some(only(&entry)), None],
                (0.0, 0.0, 0.0),
                0..8,
                None,
                Some(&|_, _| Vec::new()),
                marks,
            )
        };
        let (trades, open, counts) = run(Some(&marks));
        // Bar 0's entry is outside; bar 1's fills at bar 2's open (ASK) and is sold at bar
        // 5's open (BID); the entries of bars 5, 6 and 7 are outside.
        assert_eq!(trades.len(), 1);
        assert_eq!(
            (trades[0].entry_bar, trades[0].exit_bar, trades[0].reason),
            (2, 5, Reason::Time)
        );
        assert_eq!(
            (trades[0].entry_price, trades[0].exit_price),
            (101.02, 104.0)
        );
        assert_eq!(open, None);
        assert_eq!(counts.outside_hours, 4);
        assert_eq!(counts.unfilled, 0);
        // Without the hours: entered at bar 1 and held to the end, as before.
        let (trades, open, counts) = run(None);
        assert!(trades.is_empty());
        assert_eq!(open.map(|p| p.entry_bar), Some(1));
        assert_eq!(counts.outside_hours, 0);
    }

    #[test]
    fn the_hours_go_over_midnight_and_a_time_no_bar_opens_at_is_the_next_bars() {
        let hours = Hours {
            zone: Zone::Japan,
            entry: Some(vec![(23 * 60, 60)]),
            flat: Some(5 * 60 + 30),
        };
        // 15-minute bars: the bar before 23:00, 23:00, the bar before 00:45, before 01:00;
        // then 05:00, 05:15 and nothing until 07:00.
        let times = [
            jst(3, 22, 45),
            jst(3, 23, 0),
            jst(4, 0, 30),
            jst(4, 0, 45),
            jst(4, 5, 0),
            jst(4, 5, 15),
            jst(4, 7, 0),
        ];
        let marks = hours.marks(&times, 900_000_000);
        // By the open after each: 23:00 in, 00:30 in, 00:45 in, 05:00 out, 05:15 out, 07:00
        // out (and closing), 07:15 out.
        assert_eq!(marks.entry, [true, true, true, false, false, false, false]);
        // 05:30 is after the 05:15 bar's open and not after 07:00: closed at the 07:00 open.
        assert_eq!(marks.flat, [false, false, false, false, false, true, false]);
        // No hours of entry: any time but the bar that closes.
        let any = Hours {
            zone: Zone::Japan,
            entry: None,
            flat: Some(5 * 60 + 30),
        }
        .marks(&times, 900_000_000);
        assert_eq!(any.entry, [true, true, true, true, true, false, true]);
    }

    #[test]
    fn the_hours_are_written_as_read_and_a_wrong_shape_is_refused() {
        let (hours, written) = hours_of(
            &json!({"entry_jst": [["09:00", "15:00"], ["21:00", "02:00"]], "flat_jst": "05:30"}),
        )
        .expect("hours")
        .expect("some");
        assert_eq!(hours.entry, Some(vec![(540, 900), (1260, 120)]));
        assert_eq!(hours.flat, Some(330));
        assert_eq!(
            written,
            json!({"entry_jst": [["09:00", "15:00"], ["21:00", "02:00"]], "flat_jst": "05:30"})
        );
        assert_eq!(hours_of(&Value::Null).expect("none"), None);
        for wrong in [
            json!({}),
            json!({"entry_jst": []}),
            json!({"entry_jst": [["09:00", "09:00"]]}),
            json!({"entry_jst": [["9:00", "15:00"]]}),
            json!({"flat_jst": "24:00"}),
            json!({"flat": "05:30"}),
            json!("09:00"),
            json!({"zone": "Europe/London"}),
            json!({"zone": "Europe/London", "flat_jst": "05:30"}),
            json!({"zone": "Asia/Tokyo", "flat": "05:30"}),
            json!({"zone": "Europe/Paris", "flat": "05:30"}),
            json!({"zone": "Europe/London", "flat": "05:30", "entry_jst": [["09:00", "15:00"]]}),
        ] {
            assert!(hours_of(&wrong).is_err(), "{wrong}");
        }
        // On a clock of another land: the zone and the times as written.
        let local =
            json!({"zone": "America/New_York", "entry": [["08:00", "11:30"]], "flat": "16:00"});
        let (hours, written) = hours_of(&local).expect("hours").expect("some");
        assert_eq!(
            (hours.zone, hours.entry, hours.flat),
            (Zone::NewYork, Some(vec![(480, 690)]), Some(960))
        );
        assert_eq!(written, local);
    }

    fn utc(day: &str, hour: i64, minute: i64) -> i64 {
        i64::from(Date::parse(day).unwrap().0) * DAY_MICROS + (hour * 60 + minute) * 60_000_000
    }

    #[test]
    fn a_zones_clock_changes_at_the_instants_of_its_summer_time() {
        let all = (utc("1996-01-01", 0, 0), utc("2030-01-01", 0, 0));
        let london = Zone::London.clock(all.0, all.1);
        for (day, hour, before, after) in [
            ("2025-03-30", 1, 0, 1),
            ("2025-10-26", 1, 1, 0),
            ("2024-03-31", 1, 0, 1),
            ("2024-10-27", 1, 1, 0),
            ("1996-10-27", 1, 1, 0),
        ] {
            let at = utc(day, hour, 0);
            assert_eq!(london.offset(at - 1), before * HOUR_MICROS, "{day}");
            assert_eq!(london.offset(at), after * HOUR_MICROS, "{day}");
        }
        let new_york = Zone::NewYork.clock(all.0, all.1);
        for (day, hour, before, after) in [
            ("2025-03-09", 7, -5, -4),
            ("2025-11-02", 6, -4, -5),
            ("2007-03-11", 7, -5, -4),
            ("2006-04-02", 7, -5, -4),
            ("2006-10-29", 6, -4, -5),
        ] {
            let at = utc(day, hour, 0);
            assert_eq!(new_york.offset(at - 1), before * HOUR_MICROS, "{day}");
            assert_eq!(new_york.offset(at), after * HOUR_MICROS, "{day}");
        }
        assert_eq!(london.minute(utc("2025-07-01", 7, 5)), 8 * 60 + 5);
        assert_eq!(new_york.minute(utc("2025-01-15", 14, 30)), 9 * 60 + 30);
        // The day the clock goes forward (London, 2025-03-30): 00:30 is before the change,
        // 01:30 is never shown (read on the winter clock: 02:30 of the summer's), 03:00 is
        // 02:00 UTC.
        let night = utc("2025-03-30", 12, 0);
        assert_eq!(london.last(30, night), utc("2025-03-30", 0, 30));
        assert_eq!(london.last(90, night), utc("2025-03-30", 1, 30));
        assert_eq!(london.last(180, night), utc("2025-03-30", 2, 0));
        // The day it goes back (2025-10-26): 01:30 is shown twice, and is its first.
        let night = utc("2025-10-26", 12, 0);
        assert_eq!(london.last(90, night), utc("2025-10-26", 0, 30));
        assert_eq!(london.last(180, night), utc("2025-10-26", 3, 0));
        assert_eq!(london.last(780, night), utc("2025-10-25", 12, 0));
        // Japan's clock never changes.
        let japan = Zone::Japan.clock(all.0, all.1);
        assert_eq!(japan.last(330, jst(4, 7, 0)), jst(4, 5, 30));
        assert_eq!(japan.last(330, jst(4, 5, 29)), jst(3, 5, 30));
    }

    /// A year run once on London's clock (and on New York's) is the year cut in three at
    /// the changes of the clock, each part run on Japan's clock with the times moved by
    /// hand: the same bars take entries and the same bars close what is held.
    #[test]
    fn a_year_on_a_zones_clock_is_its_three_parts_on_japans_with_the_times_moved() {
        // 15-minute bars of 2025, Monday to Friday (UTC), as a market's week.
        let width = 900_000_000;
        let (first, end) = (utc("2025-01-01", 0, 0), utc("2026-01-01", 0, 0));
        let times: Vec<i64> = (0..)
            .map(|k| first + k * width)
            .take_while(|t| *t < end)
            .filter(|t| !matches!((t.div_euclid(DAY_MICROS) + 4).rem_euclid(7), 0 | 6))
            .collect();
        for (zone, winter, begins, ends) in [
            (
                Zone::London,
                0,
                utc("2025-03-30", 1, 0),
                utc("2025-10-26", 1, 0),
            ),
            (
                Zone::NewYork,
                -5,
                utc("2025-03-09", 7, 0),
                utc("2025-11-02", 6, 0),
            ),
        ] {
            for (entry, flat) in [
                (Some(vec![(8 * 60, 16 * 60 + 30)]), Some(17 * 60)),
                (
                    Some(vec![(20 * 60, 2 * 60 + 15), (9 * 60 + 30, 11 * 60)]),
                    None,
                ),
                (None, Some(45)),
            ] {
                let once = Hours {
                    zone,
                    entry: entry.clone(),
                    flat,
                }
                .marks(&times, width);
                // Japan is `9 - winter` hours ahead of the zone in winter, an hour less in
                // summer.
                let moved = |summer: i64| {
                    let by = ((9 - winter - summer) * 60) as u32;
                    let at = |minute: u32| (minute + by) % 1440;
                    Hours {
                        zone: Zone::Japan,
                        entry: entry
                            .as_ref()
                            .map(|ranges| ranges.iter().map(|(a, b)| (at(*a), at(*b))).collect()),
                        flat: flat.map(at),
                    }
                };
                let cuts = [
                    times.partition_point(|t| *t < begins),
                    times.partition_point(|t| *t < ends),
                ];
                let parts = [
                    (0..cuts[0], 0),
                    (cuts[0]..cuts[1], 1),
                    (cuts[1]..times.len(), 0),
                ];
                assert!(parts.iter().all(|(part, _)| part.len() > 3_000));
                for (part, summer) in parts {
                    let own = moved(summer).marks(&times[part.clone()], width);
                    assert_eq!(once.entry[part.clone()], own.entry[..], "{zone:?} entry");
                    // A part's last bar does not know the open after it (the weekend its
                    // cut is in): run once, the year does.
                    let known = part.start..part.end - 1;
                    assert_eq!(
                        once.flat[known.clone()],
                        own.flat[..known.len()],
                        "{zone:?} flat"
                    );
                }
            }
        }
    }

    fn lit(at: &[usize], n: usize) -> Vec<f64> {
        (0..n).map(|i| f64::from(at.contains(&i))).collect()
    }

    fn only(entry: &[f64]) -> Signals<'_> {
        Signals {
            lots: None,
            entry,
            exit: None,
            packed: None,
            stop: None,
            take: None,
            stop_close: None,
            take_close: None,
            trail: None,
            breakeven: None,
            step: 0.0,
            max_bars: None,
            limit: None,
            once: None,
            once_from: None,
        }
    }

    /// A rate reaches a level by the side the position leaves at: a long by the BID, a short
    /// by the ASK; both at once is the stop's; the call is of the bar the rate is in.
    #[test]
    fn a_rate_reaches_the_stop_or_the_take_by_the_side_the_position_leaves_at() {
        let held = |side: Side| Held {
            side: side.name(),
            stop: Some(if side == Side::Long { 99.0 } else { 101.0 }),
            take: Some(if side == Side::Long { 101.0 } else { 99.0 }),
            bar_micros: 900_000_000,
            day_start: 0,
        };
        let t = 2 * 900_000_000 + 5;
        let reason = |side: Side, bid: f64, ask: f64| {
            held(side).reached(bid, ask, t).map(|c| {
                (
                    c.reason.unwrap(),
                    c.price.unwrap(),
                    c.filled.unwrap(),
                    c.decided,
                )
            })
        };
        let (bar, end) = (2 * 900_000_000, 3 * 900_000_000);
        assert_eq!(reason(Side::Long, 99.5, 101.5), None);
        assert_eq!(
            reason(Side::Long, 99.0, 99.2),
            Some(("STOP", 99.0, bar, end))
        );
        assert_eq!(
            reason(Side::Long, 101.2, 101.4),
            Some(("TAKE", 101.0, bar, end))
        );
        // A short leaves at the ASK: the BID beyond a level says nothing.
        assert_eq!(reason(Side::Short, 98.5, 100.5), None);
        assert_eq!(
            reason(Side::Short, 100.8, 101.0),
            Some(("STOP", 101.0, bar, end))
        );
        assert_eq!(
            reason(Side::Short, 98.8, 99.0),
            Some(("TAKE", 99.0, bar, end))
        );
        let both = Held {
            stop: Some(100.0),
            take: Some(100.0),
            ..held(Side::Long)
        };
        assert_eq!(both.reached(100.0, 100.1, t).unwrap().reason, Some("STOP"));
        let none = Held {
            stop: None,
            take: None,
            ..held(Side::Long)
        };
        assert_eq!(none.reached(1.0, 1.1, t), None);
    }

    #[test]
    fn an_entry_fills_at_the_next_open_and_an_exit_at_the_open_after_its_signal() {
        let series = bars(&[
            flat(100.0),
            flat(101.0),
            flat(102.0),
            flat(103.0),
            flat(104.0),
        ]);
        let (entry, exit) = (lit(&[0], 5), lit(&[2], 5));
        let long = Signals {
            exit: Some(&exit),
            ..only(&entry)
        };
        let (trades, open, counts) = simulate(&series, [Some(long), None], 0.0, 0..5);
        // Decided on bar 0, bought at bar 1's ASK open; the exit of bar 2 sells at bar 3's
        // BID open.
        assert_eq!(
            trades,
            vec![Trade {
                legs: 1,
                lots: 1,
                max_qty: 1.0,
                side: Side::Long,
                entry_bar: 1,
                entry_price: 101.0 + 0.02,
                exit_bar: 3,
                exit_price: 103.0,
                reason: Reason::Exit,
                stop: None,
                take: None,
                order: None,
                moved: false,
                fee: 0.0,
                carry: 0.0,
                by_limit: false,
                decided_bar: Some(0),
            }]
        );
        assert!((trades[0].outcome() - (103.0 / (101.0 + 0.02) - 1.0)).abs() < 1e-15);
        assert_eq!(open, None);
        // Flat at the close of bars 0, 3 and 4 (the exit filled at bar 3's open).
        assert_eq!(counts.flat_bars, 3);
        // A short sells at the BID and buys back at the ASK; slippage moves both against it.
        let short = Signals {
            exit: Some(&exit),
            ..only(&entry)
        };
        let (trades, ..) = simulate(&series, [None, Some(short)], 0.001, 0..5);
        assert_eq!(trades[0].side, Side::Short);
        assert_eq!(trades[0].entry_price, 101.0 * (1.0 - 0.001));
        assert_eq!(trades[0].exit_price, (103.0 + 0.02) * (1.0 + 0.001));
        assert!(trades[0].outcome() < 0.0);
    }

    #[test]
    fn a_level_looked_at_by_the_close_leaves_at_the_next_open_and_a_wick_does_not_reach_it() {
        // Entered at bar 1's open (ASK 100.02); 1% away is 101.0202 above and 99.0198 below.
        let entry = lit(&[0], 5);
        let by_close = Signals {
            stop: Some(Distance::Fixed(0.03)),
            stop_close: Some(Distance::Fixed(0.01)),
            take_close: Some(Distance::Fixed(0.01)),
            ..only(&entry)
        };
        let run = |bid: &[[f64; 4]]| simulate(&bars(bid), [Some(by_close), None], 0.0, 0..1);
        // A wick above the take-profit that closes below it: still held. The next bar closes
        // above it: sold at the open of the bar after, whatever that open is.
        let (trades, ..) = run(&[
            flat(100.0),
            [100.0, 101.5, 99.9, 100.8],
            [100.8, 101.3, 100.7, 101.2],
            [101.4, 101.5, 101.3, 101.4],
            flat(101.4),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::TakeClose, 3, 101.4)
        );
        // The same wick with the level watched inside the bar is sold in that bar.
        let touched = Signals {
            take: Some(Distance::Fixed(0.01)),
            ..only(&entry)
        };
        let (trades, ..) = simulate(
            &bars(&[
                flat(100.0),
                [100.0, 101.5, 99.9, 100.8],
                flat(100.8),
                flat(100.8),
                flat(100.8),
            ]),
            [Some(touched), None],
            0.0,
            0..1,
        );
        assert_eq!((trades[0].reason, trades[0].exit_bar), (Reason::Take, 1));
        // A wick below the stop by the close that closes above it: held. A close below it:
        // sold at the next open.
        let (trades, ..) = run(&[
            flat(100.0),
            [100.0, 100.1, 98.8, 99.9],
            [99.9, 100.0, 98.9, 99.0],
            [98.7, 98.8, 98.6, 98.7],
            flat(98.7),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::StopClose, 3, 98.7)
        );
        // The stop watched inside the bar (3% away, 97.0194) is still there: a bar that
        // reaches it sells in the bar, before any close is looked at.
        let (trades, ..) = run(&[
            flat(100.0),
            [100.0, 100.1, 96.9, 97.5],
            flat(97.5),
            flat(97.5),
            flat(97.5),
        ]);
        assert_eq!((trades[0].reason, trades[0].exit_bar), (Reason::Stop, 1));
        // A close beyond the level on the last bar waits for the next bar's open.
        let (trades, open, counts) = run(&[
            flat(100.0),
            flat(100.0),
            flat(100.0),
            flat(100.0),
            [100.0, 101.3, 100.0, 101.2],
        ]);
        assert!(trades.is_empty() && open.is_some());
        assert_eq!(
            counts.pending,
            Some(Pending::Exit(Side::Long, Reason::TakeClose))
        );
        // A short is the mirror: its levels are read at the ASK (the BID and 0.02).
        let sold = lit(&[0], 4);
        let short = Signals {
            take_close: Some(Distance::Fixed(0.01)),
            ..only(&sold)
        };
        let (trades, ..) = simulate(
            &bars(&[
                flat(100.0),
                [100.0, 100.1, 98.5, 98.9],
                flat(98.9),
                flat(98.9),
            ]),
            [None, Some(short)],
            0.0,
            0..1,
        );
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar),
            (Reason::TakeClose, 2)
        );
    }

    #[test]
    fn the_stop_is_moved_by_the_close_towards_the_price_only_and_from_the_next_bar() {
        // Bought at bar 1's open (ASK 100.02) with a stop 1% below (99.0198).
        let entry = lit(&[0], 6);
        let bought = 100.0 + 0.02;
        let series = bars(&[
            flat(100.0),
            [100.0, 100.2, 99.9, 100.1],
            [100.1, 101.1, 100.0, 101.0],
            [101.0, 101.0, 100.4, 100.6],
            [100.6, 100.6, 99.9, 100.0],
            flat(100.0),
        ]);
        let run = |rules: Signals<'_>| simulate(&series, [Some(rules), None], 0.0, 0..1).0;
        let stopped = Signals {
            stop: Some(Distance::Fixed(0.01)),
            ..only(&entry)
        };
        // Trailed 0.5% behind each close: 99.5995 after bar 1, 100.495 after bar 2. Bar 2's
        // own low (100.0) is above the stop that stood during it; bar 3's low reaches the
        // moved one, and the trade ends with a gain.
        let trail = Signals {
            trail: Some(Distance::Fixed(0.005)),
            ..stopped
        };
        let trades = run(trail);
        assert_eq!(
            (
                trades[0].reason,
                trades[0].exit_bar,
                trades[0].exit_price,
                trades[0].moved
            ),
            (Reason::Stop, 3, 101.0 * (1.0 - 0.005), true)
        );
        // Without it the first stop stands, and nothing reaches it.
        assert!(run(stopped).is_empty());
        // Bar 3 closes lower (100.6): the stop is not moved back. A step of 1% of the entry
        // price skips the first move (0.58) and makes the second (1.47 from the first stop).
        let stepped = run(Signals {
            step: 0.01,
            ..trail
        });
        assert_eq!(
            (stepped[0].exit_bar, stepped[0].stop),
            (3, Some(101.0 * (1.0 - 0.005)))
        );
        let never = run(Signals {
            step: 0.02,
            ..trail
        });
        assert!(never.is_empty());
        // To the entry price once a close is 0.5% beyond it (bar 2): bar 3's low stays
        // above it, bar 4's reaches it, and the trade ends where it began.
        let even = run(Signals {
            breakeven: Some(Distance::Fixed(0.005)),
            ..stopped
        });
        assert_eq!(
            (
                even[0].reason,
                even[0].exit_bar,
                even[0].exit_price,
                even[0].moved
            ),
            (Reason::Stop, 4, bought, true)
        );
        // A short is the mirror: sold at the BID (100.0), its stop 1% above, trailed 0.5%
        // above the ASK's close (99.62 after bar 1) and reached by bar 2's high.
        let sold = lit(&[0], 4);
        let short = Signals {
            stop: Some(Distance::Fixed(0.01)),
            trail: Some(Distance::Fixed(0.005)),
            ..only(&sold)
        };
        let (trades, ..) = simulate(
            &bars(&[
                flat(100.0),
                [100.0, 100.1, 99.5, 99.6],
                [99.6, 100.2, 99.5, 100.0],
                flat(100.0),
            ]),
            [None, Some(short)],
            0.0,
            0..1,
        );
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::Stop, 2, (99.6 + 0.02) * (1.0 + 0.005))
        );
    }

    #[test]
    fn the_stop_and_the_take_profit_are_watched_inside_the_bar_in_the_order_read() {
        // Entered at bar 1's open (ASK 100.02); 1% away is 99.0198 below and 101.0202 above.
        let entry = lit(&[0], 4);
        let levels = Signals {
            stop: Some(Distance::Fixed(0.01)),
            take: Some(Distance::Fixed(0.01)),
            ..only(&entry)
        };
        let run = |bid: &[[f64; 4]]| simulate(&bars(bid), [Some(levels), None], 0.0, 0..1).0;
        let bought = 100.0 + 0.02;
        let (stop, take) = (bought * (1.0 - 0.01), bought * (1.0 + 0.01));
        // The low reaches the stop: sold at the stop.
        let trades = run(&[
            flat(100.0),
            [100.0, 100.5, 98.9, 99.5],
            flat(99.5),
            flat(99.5),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::Stop, 1, stop)
        );
        // The high reaches the take-profit: sold at it.
        let trades = run(&[
            flat(100.0),
            [100.0, 101.1, 99.9, 101.0],
            flat(101.0),
            flat(101.0),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::Take, 1, take)
        );
        // Both in one bar that closed where it opened: nothing tells the order, the stop.
        let trades = run(&[
            flat(100.0),
            [100.0, 101.5, 98.5, 100.0],
            flat(100.0),
            flat(100.0),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_price, trades[0].order),
            (Reason::Stop, stop, Some(Basis::StopFirst))
        );
        // One that closed below its open made its high first: the take-profit. One that
        // closed above made its low first: the stop.
        let trades = run(&[
            flat(100.0),
            [100.0, 101.5, 98.5, 99.9],
            flat(99.9),
            flat(99.9),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_price, trades[0].order),
            (Reason::Take, take, Some(Basis::Body))
        );
        let trades = run(&[
            flat(100.0),
            [100.0, 101.5, 98.5, 100.1],
            flat(100.1),
            flat(100.1),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_price, trades[0].order),
            (Reason::Stop, stop, Some(Basis::Body))
        );
        // A short is the mirror (its stop is above): the bar that closed below its open
        // reached the stop first.
        let sold = lit(&[0], 4);
        let short = Signals {
            stop: Some(Distance::Fixed(0.01)),
            take: Some(Distance::Fixed(0.01)),
            ..only(&sold)
        };
        let (trades, ..) = simulate(
            &bars(&[
                flat(100.0),
                [100.0, 101.5, 98.5, 99.9],
                flat(99.9),
                flat(99.9),
            ]),
            [None, Some(short)],
            0.0,
            0..1,
        );
        assert_eq!(
            (trades[0].reason, trades[0].order),
            (Reason::Stop, Some(Basis::Body))
        );
        // The minutes inside a bar: the first that reached a level, one that opens beyond a
        // level reaching that one; no minute reaching any, the bar's body.
        let told = |side: Side, minutes: &[[f64; 4]], high_first: Option<bool>| {
            let minutes: Vec<Minute> = minutes.iter().map(|m| (*m, high_first)).collect();
            let (stop, take) = match side {
                Side::Long => (99.0, 101.0),
                Side::Short => (101.0, 99.0),
            };
            first_reached(side, stop, take, [100.0, 101.5, 98.5, 100.0], &minutes)
        };
        let first = |minutes: &[[f64; 4]]| told(Side::Long, minutes, None);
        assert_eq!(
            first(&[
                flat(100.0),
                [100.0, 101.2, 99.5, 100.0],
                [100.0, 100.0, 98.5, 100.0]
            ]),
            (Reason::Take, Basis::Minutes)
        );
        assert_eq!(
            first(&[[100.0, 100.0, 98.9, 100.0], [101.5, 101.5, 100.0, 100.0]]),
            (Reason::Stop, Basis::Minutes)
        );
        assert_eq!(
            first(&[flat(100.0), [101.2, 101.5, 98.5, 101.3]]),
            (Reason::Take, Basis::Minutes)
        );
        assert_eq!(
            first(&[flat(100.0), [100.0, 101.5, 98.5, 100.2]]),
            (Reason::Stop, Basis::Body)
        );
        assert_eq!(first(&[flat(100.0)]), (Reason::Stop, Basis::StopFirst));
        // The times the minute's high and low were made at tell before its body does: the
        // minute closed above its open (by the body, the low first), and its high was first.
        let both = [flat(100.0), [100.0, 101.5, 98.5, 100.2]];
        assert_eq!(
            told(Side::Long, &both, Some(true)),
            (Reason::Take, Basis::HighLowTime)
        );
        assert_eq!(
            told(Side::Long, &both, Some(false)),
            (Reason::Stop, Basis::HighLowTime)
        );
        // A short's stop is above: the high first is its stop.
        assert_eq!(
            told(Side::Short, &both, Some(true)),
            (Reason::Stop, Basis::HighLowTime)
        );
        // A minute that reached one level only is told by that, whatever the times say.
        assert_eq!(
            told(Side::Long, &[[100.0, 100.0, 98.9, 100.0]], Some(true)),
            (Reason::Stop, Basis::Minutes)
        );
        // Times that are not sure, or the same, tell nothing.
        let times = |ms, sure| HighLowTimes { ms, sure };
        assert_eq!(
            times([5, 9, 7, 3], [true; 4]).high_first(Side::Long),
            Some(true)
        );
        assert_eq!(
            times([5, 9, 7, 3], [true; 4]).high_first(Side::Short),
            Some(false)
        );
        assert_eq!(
            times([5, 9, 7, 3], [true, false, true, true]).high_first(Side::Long),
            None
        );
        assert_eq!(times([5, 5, 7, 3], [true; 4]).high_first(Side::Long), None);
        // A later bar that opens below the stop sells at its open, not at the stop.
        let trades = run(&[
            flat(100.0),
            flat(100.0),
            [98.0, 98.2, 97.9, 98.1],
            flat(98.0),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_bar, trades[0].exit_price),
            (Reason::Stop, 2, 98.0)
        );
        // One that opens above the take-profit sells at its open.
        let trades = run(&[
            flat(100.0),
            flat(100.0),
            [102.0, 102.2, 101.9, 102.1],
            flat(102.0),
        ]);
        assert_eq!(
            (trades[0].reason, trades[0].exit_price),
            (Reason::Take, 102.0)
        );
        // A short's stop is above, watched on the ASK: entered at the BID 100.0, stopped
        // when the ASK's high (BID high + 0.02) reaches 101.0.
        let short = simulate(
            &bars(&[
                flat(100.0),
                [100.0, 100.99, 99.9, 100.0],
                flat(100.0),
                flat(100.0),
            ]),
            [None, Some(levels)],
            0.0,
            0..1,
        )
        .0;
        assert_eq!(
            (short[0].reason, short[0].exit_bar, short[0].exit_price),
            (Reason::Stop, 1, 100.0 * (1.0 + 0.01))
        );
    }

    #[test]
    fn one_position_at_a_time_and_what_is_unknown_is_counted_not_guessed() {
        let n = 8;
        let series = bars(&(0..n).map(|i| flat(100.0 + i as f64)).collect::<Vec<_>>());
        // Long entries on bars 0, 1 and 4; held for two bars each.
        let entry = lit(&[0, 1, 4], n);
        let long = Signals {
            max_bars: Some(2),
            ..only(&entry)
        };
        let (trades, open, counts) = simulate(&series, [Some(long), None], 0.0, 0..n);
        // Bar 0 → in at 1, two bars (1, 2) → out at 3. Bar 1's entry is not taken (held).
        // Bar 4 → in at 5, out at 7.
        assert_eq!(
            trades
                .iter()
                .map(|t| (t.entry_bar, t.exit_bar, t.reason))
                .collect::<Vec<_>>(),
            vec![(1, 3, Reason::MaxBars), (5, 7, Reason::MaxBars)]
        );
        assert_eq!(open, None);
        // Flat at the close of bars 0, 3, 4 and 7.
        assert_eq!(counts.flat_bars, 4);

        // Both sides lit on the same bar: no entry. An unknown entry is no entry.
        let both = lit(&[0], n);
        let mut sells = lit(&[0, 3], n);
        sells[2] = f64::NAN;
        let (trades, _, counts) = simulate(
            &series,
            [
                Some(Signals {
                    max_bars: Some(1),
                    ..only(&both)
                }),
                Some(Signals {
                    max_bars: Some(1),
                    ..only(&sells)
                }),
            ],
            0.0,
            0..n,
        );
        assert_eq!((counts.conflicts, counts.unknown_entries), (1, 1));
        assert_eq!(
            trades
                .iter()
                .map(|t| (t.side, t.entry_bar))
                .collect::<Vec<_>>(),
            vec![(Side::Short, 4)]
        );

        // An unknown exit keeps the position; one decided on the last bar is not filled; a
        // position with no bar left stays open; an unknown distance takes no entry.
        let mut exit = vec![f64::NAN; n];
        exit[5] = 0.0;
        let held = Signals {
            exit: Some(&exit),
            ..only(&entry)
        };
        let (trades, open, counts) = simulate(&series, [Some(held), None], 0.0, 0..n);
        assert!(trades.is_empty());
        assert_eq!(open.map(|p| p.entry_bar), Some(1));
        assert_eq!(counts.unknown_exits, 6);
        let last = lit(&[n - 1], n);
        let (trades, open, counts) = simulate(
            &series,
            [
                Some(Signals {
                    max_bars: Some(1),
                    ..only(&last)
                }),
                None,
            ],
            0.0,
            0..n,
        );
        assert!(trades.is_empty() && open.is_none());
        assert_eq!(counts.unfilled, 1);
        let distances = vec![f64::NAN, 0.0, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01];
        let (trades, _, counts) = simulate(
            &series,
            [
                Some(Signals {
                    stop: Some(Distance::Column(&distances)),
                    max_bars: Some(1),
                    ..only(&lit(&[0, 1, 2], n))
                }),
                None,
            ],
            0.0,
            0..n,
        );
        assert_eq!(counts.unknown_levels, 2);
        assert_eq!(
            trades.iter().map(|t| t.entry_bar).collect::<Vec<_>>(),
            vec![3]
        );

        // Entries are decided inside the range only; a position is followed past it.
        let (trades, ..) = simulate(&series, [Some(long), None], 0.0, 0..1);
        assert_eq!(
            trades
                .iter()
                .map(|t| (t.entry_bar, t.exit_bar))
                .collect::<Vec<_>>(),
            vec![(1, 3)]
        );
    }

    #[test]
    fn how_far_a_trade_went_for_and_against_it_and_a_bar_that_reached_both_levels() {
        // BID bars; a long bought at 100.00 at the open of bar 1 and stopped in bar 3.
        let series = bars(&[
            flat(100.0),
            [100.0, 100.3, 99.9, 100.2],
            [100.2, 100.6, 100.1, 100.5],
            [100.5, 101.2, 99.4, 99.6],
        ]);
        let long = Trade {
            legs: 1,
            lots: 1,
            max_qty: 1.0,
            side: Side::Long,
            entry_bar: 1,
            entry_price: 100.0,
            exit_bar: 3,
            exit_price: 99.5,
            reason: Reason::Stop,
            stop: Some(99.5),
            take: Some(101.0),
            order: Some(Basis::StopFirst),
            moved: false,
            fee: 0.0,
            carry: 0.0,
            by_limit: false,
            decided_bar: Some(0),
        };
        // A commission of 0.01% a fill: the two fills pay it on their own prices.
        let charged = Trade {
            fee: 0.0001,
            carry: 0.0,
            by_limit: false,
            ..long
        };
        let commission = 0.0001 * (100.0 + 99.5);
        assert!((long.outcome() - charged.outcome() - commission / 100.0).abs() < 1e-15);
        assert!((long.pips(0.01) - charged.pips(0.01) - commission / 0.01).abs() < 1e-9);
        assert!(
            (charged.paid(series.as_ref(), 0.0) - long.paid(series.as_ref(), 0.0) - commission)
                .abs()
                < 1e-12
        );
        let e = excursion(series.as_ref(), &long, 0.01);
        // Best: bar 2's high (60 pips, the trade's second bar); the exit bar's high, after
        // or before the stop nobody knows, is not counted. Worst: the stop itself.
        assert!((e.best - 60.0).abs() < 1e-9 && e.best_bar == 2);
        assert!((e.worst + 50.0).abs() < 1e-9 && e.worst_bar == 3);
        // A short reads the ASK (0.02 above) and gains when the price falls.
        let short = Trade {
            legs: 1,
            lots: 1,
            max_qty: 1.0,
            side: Side::Short,
            entry_bar: 1,
            entry_price: 100.0,
            exit_bar: 2,
            exit_price: 100.22,
            reason: Reason::Exit,
            stop: None,
            take: None,
            order: None,
            moved: false,
            fee: 0.0,
            carry: 0.0,
            by_limit: false,
            decided_bar: Some(0),
        };
        let e = excursion(series.as_ref(), &short, 0.01);
        assert!((e.best - 8.0).abs() < 1e-9 && e.best_bar == 1);
        assert!((e.worst + 32.0).abs() < 1e-9 && e.worst_bar == 1);
        assert!((spread_pips(series.as_ref().into(), 1, 0.01) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn the_summary_is_plain_arithmetic_over_the_trades() {
        let trade = |entry: f64, exit: f64, reason| Trade {
            legs: 1,
            lots: 1,
            max_qty: 1.0,
            side: Side::Long,
            entry_bar: 0,
            entry_price: entry,
            exit_bar: 1,
            exit_price: exit,
            reason,
            stop: None,
            take: None,
            order: None,
            moved: false,
            fee: 0.0,
            carry: 0.0,
            by_limit: false,
            decided_bar: None,
        };
        let trades = [
            trade(100.0, 102.0, Reason::Take),
            trade(100.0, 99.0, Reason::Stop),
            trade(100.0, 97.0, Reason::Stop),
            trade(100.0, 101.0, Reason::Exit),
        ];
        let series = bars(&[flat(100.0), flat(100.0)]);
        let s = summary(
            &Bars::Lent(series.as_ref()),
            &trades.iter().collect::<Vec<_>>(),
            0.01,
            (false, false, false),
        );
        // Two losses one after the other.
        assert_eq!(s["max_losing_streak"], 2);
        assert_eq!(s["stop_and_take_in_one_bar"], 0);
        let close = |name: &str, want: f64| {
            let got = s[name].as_f64().unwrap();
            assert!((got - want).abs() < 1e-12, "{name}: {got} vs {want}");
        };
        assert_eq!(
            (&s["trades"], &s["wins"], &s["losses"]),
            (&json!(4), &json!(2), &json!(2))
        );
        close("win_rate", 0.5);
        close("sum_return", -0.01);
        close("mean_return", -0.0025);
        close("gross_profit", 0.03);
        close("gross_loss", 0.04);
        close("profit_factor", 0.75);
        close("mean_win", 0.015);
        close("mean_loss", -0.02);
        close("best", 0.02);
        close("worst", -0.03);
        // +2% → +1% → −2% → −1%: from the peak 0.02 down to −0.02.
        close("max_drawdown", 0.04);
        close("mean_bars", 2.0);
        // The same in pips of 0.01: +200, −100, −300, +100.
        let pips = |name: &str, want: f64| {
            let got = s[name].as_f64().unwrap();
            assert!((got - want).abs() < 1e-9, "{name}: {got} vs {want}");
        };
        pips("sum_pips", -100.0);
        pips("mean_pips", -25.0);
        pips("median_pips", 0.0);
        pips("mean_win_pips", 150.0);
        pips("mean_loss_pips", -200.0);
        pips("best_pips", 200.0);
        pips("worst_pips", -300.0);
        pips("max_drawdown_pips", 400.0);
        // A short's gain is the fall of the price.
        let short = Trade {
            side: Side::Short,
            ..trade(1.1000, 1.0950, Reason::Exit)
        };
        assert!((short.pips(0.0001) - 50.0).abs() < 1e-9);
        assert_eq!(
            s["reasons"],
            json!({"STOP": 2, "TAKE": 1, "EXIT": 1, "MAX_BARS": 0})
        );
        let none = summary(
            &Bars::Lent(series.as_ref()),
            &[],
            0.01,
            (false, false, false),
        );
        assert!(none["mean_best_pips"].is_null());
        assert_eq!(none["trades"], 0);
        assert!(none["mean_return"].is_null() && none["profit_factor"].is_null());
    }

    /// The quicker reading of a trade's best and worst gain ([`extremes`]) is the walk over
    /// every price ([`excursion_walk`]) to the bit: the gains, and the first bar of each, over
    /// prices on a coarse grid (many equal), on a grid of one place of the number (gains
    /// that round to the same), with holes (NaN), a series held whole and in runs, a long
    /// and a short, a trade of one bar and of none before the exit's.
    #[test]
    fn the_excursion_read_at_once_is_the_walk_to_the_bit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        let (mut quick, mut walked) = (0, 0);
        for round in 0..4000 {
            let n = 2 + next() % 40;
            // Some rounds hold prices far from the entry price, where the difference rounds
            // coarser than the prices differ (many prices of one gain).
            let far_entry = round % 5 == 4;
            // And some where the entry price is such that a few prices next to one another (up to 32 places of the
            // number) make the same gain: the first bar with a gain of the extreme is then earlier than the first
            // with the extreme price.
            let near_entry = round % 5 == 3;
            let base = if far_entry || near_entry {
                1.0
            } else {
                150.0_f64
            };
            let grid = match round % 4 {
                _ if far_entry => 1e-9,
                _ if near_entry => 5.0 * f64::EPSILON,
                0 => 0.01,
                1 => 1e-5,
                2 => base * f64::EPSILON,
                _ => 3e-14,
            };
            let hole = round % 7 == 0;
            let mut column = |lift: f64| -> Vec<f64> {
                (0..n)
                    .map(|_| {
                        if hole && next() % 9 == 0 {
                            f64::NAN
                        } else {
                            base + lift + (next() % 9) as f64 * grid
                        }
                    })
                    .collect()
            };
            let bid = [column(0.0), column(0.0), column(0.0), column(0.0)];
            let ask = [column(0.5), column(0.5), column(0.5), column(0.5)];
            let times = vec![0_i64; n];
            let entry_bar = next() % n;
            let exit_bar = entry_bar + next() % (n - entry_bar).min(24);
            let side = if next() % 2 == 0 {
                Side::Long
            } else {
                Side::Short
            };
            let trade = Trade {
                legs: 1,
                lots: 1,
                max_qty: 1.0,
                side,
                entry_bar,
                entry_price: match (far_entry, near_entry, side) {
                    (true, _, Side::Long) => -1e8,
                    (true, _, Side::Short) => 1e8,
                    (_, true, Side::Long) => -40.0,
                    (_, true, Side::Short) => 42.0,
                    _ => base + (next() % 9) as f64 * grid,
                },
                exit_bar,
                exit_price: base + (next() % 9) as f64 * grid,
                reason: Reason::Exit,
                stop: None,
                take: None,
                order: None,
                moved: false,
                fee: 0.0,
                carry: 0.0,
                by_limit: false,
                decided_bar: Some(0),
            };
            let pip = if far_entry || near_entry {
                1.0
            } else {
                [0.01, 1e-5, 1.0][round % 3]
            };
            // The same series held whole and in runs (cuts at random), the bars at hand a
            // run among them (or none).
            let cuts: Vec<usize> = {
                let mut at: Vec<usize> = (0..next() % 4).map(|_| 1 + next() % (n - 1)).collect();
                at.sort_unstable();
                at.dedup();
                at
            };
            let mut starts = vec![0];
            starts.extend(&cuts);
            starts.push(n);
            fn split<'a>(column: &'a [f64], starts: &[usize]) -> Vec<&'a [f64]> {
                starts.windows(2).map(|w| &column[w[0]..w[1]]).collect()
            }
            let (far_bid, far_ask) = (
                [0, 1, 2, 3].map(|q| split(&bid[q], &starts)),
                [0, 1, 2, 3].map(|q| split(&ask[q], &starts)),
            );
            let near_run = next() % (starts.len() - 1);
            let begins = &starts[..starts.len() - 1];
            fn cells<'a>(
                far: &'a [&'a [f64]],
                begins: &'a [usize],
                near_run: Option<usize>,
            ) -> Cells<'a, f64> {
                match near_run {
                    Some(run) => Cells {
                        near: far[run],
                        base: begins[run],
                        far,
                        starts: begins,
                    },
                    None => Cells {
                        near: &[],
                        base: 0,
                        far,
                        starts: begins,
                    },
                }
            }
            let near_run = (next() % 5 != 0).then_some(near_run);
            let in_runs = Placed {
                open_times: Cells::whole(&times),
                bid: [0, 1, 2, 3].map(|q| cells(&far_bid[q], begins, near_run)),
                ask: [0, 1, 2, 3].map(|q| cells(&far_ask[q], begins, near_run)),
                bars: n,
            };
            let whole = Placed {
                open_times: Cells::whole(&times),
                bid: [0, 1, 2, 3].map(|q| Cells::whole(&bid[q])),
                ask: [0, 1, 2, 3].map(|q| Cells::whole(&ask[q])),
                bars: n,
            };
            let reference = excursion_walk(whole, &trade, pip);
            for placed in [whole, in_runs] {
                let got = excursion(placed, &trade, pip);
                let same = |a: f64, b: f64| a.to_bits() == b.to_bits();
                assert!(
                    same(got.best, reference.best)
                        && same(got.worst, reference.worst)
                        && got.best_bar == reference.best_bar
                        && got.worst_bar == reference.worst_bar,
                    "round {round}: {got:?} against the walk's {reference:?}; trade {trade:?}"
                );
            }
            let quotes = match side {
                Side::Long => &whole.bid,
                Side::Short => &whole.ask,
            };
            if extremes(quotes, &trade, pip).is_some() {
                quick += 1;
            } else {
                walked += 1;
            }
        }
        // Both the quick reading and the fall back to the walk were tried.
        assert!(
            quick > 1000 && walked > 50,
            "{quick} quick, {walked} walked"
        );
    }

    /// A held position's stretches that change nothing are passed in one loop; every trade, the open position
    /// and every count are those of following each bar one by one, over random bars, signals (lit, off,
    /// unknown), stops, take-profits, closes' levels, most bars, trails, breakevens, hours marks, slippage and
    /// sides.
    #[test]
    fn the_stretches_a_hold_passes_in_one_loop_are_the_bars_followed_one_by_one() {
        let mut seed = 0x1234_5678_9abc_def0_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        let chance = |x: usize, percent: usize| x % 100 < percent;
        let mut passed = 0;
        for round in 0..3000 {
            let n = 20 + next() % 100;
            let mut price = 100.0_f64;
            let bid: Vec<[f64; 4]> = (0..n)
                .map(|_| {
                    let open = price;
                    let close = open + ((next() % 21) as f64 - 10.0) * 0.01;
                    let high = open.max(close) + (next() % 6) as f64 * 0.01;
                    let low = open.min(close) - (next() % 6) as f64 * 0.01;
                    price = close;
                    [open, high, low, close]
                })
                .collect();
            let series = bars(&bid);
            let mut column = |lit: usize, unknown: usize| -> Vec<f64> {
                (0..n)
                    .map(|_| {
                        let x = next();
                        if chance(x, unknown) {
                            f64::NAN
                        } else if chance(x / 100, lit) {
                            1.0
                        } else {
                            0.0
                        }
                    })
                    .collect()
            };
            let entries = [column(12, 2), column(12, 2)];
            let exits = [column(6, 2), column(6, 2)];
            let level = |x: usize, percent: usize, size: f64| {
                chance(x, percent).then_some(Distance::Fixed(size * (1 + x % 3) as f64))
            };
            let mut rules: Vec<Signals<'_>> = Vec::new();
            for side in 0..2 {
                let x = next();
                let mut signals = only(&entries[side]);
                signals.exit = chance(x, 70).then_some(exits[side].as_slice());
                signals.stop = level(next(), 50, 0.004);
                signals.take = level(next(), 40, 0.004);
                signals.stop_close = level(next(), 10, 0.004);
                signals.take_close = level(next(), 10, 0.004);
                signals.trail = level(next(), 12, 0.003);
                signals.breakeven = level(next(), 12, 0.003);
                signals.step = if chance(next(), 50) { 0.0 } else { 0.00002 };
                signals.max_bars = chance(next(), 30).then(|| 2 + next() % 15);
                // A limit order's fill inside its bar (the first bar's range is not all after the entry).
                signals.limit = chance(next(), 25).then(|| Limit {
                    from: Quote::Bid,
                    offset: Distance::Fixed(0.0002 * (next() % 4) as f64 / 100.0),
                    stop: false,
                    beyond: 0.0,
                    bars: 1 + next() % 3,
                });
                rules.push(signals);
            }
            let sides = [
                chance(next(), 85).then_some(rules[0]),
                chance(next(), 60).then_some(rules[1]),
            ];
            let marks = chance(round, 50).then(|| Marks {
                first: 0,
                entry: (0..n).map(|_| !chance(next(), 10)).collect(),
                flat: (0..n).map(|_| chance(next(), 5)).collect(),
            });
            let slippage = if chance(next(), 50) { 0.0 } else { 0.0002 };
            let decide_end = if chance(next(), 80) {
                n
            } else {
                1 + next() % n
            };
            let run = |off: bool| {
                NO_HOLD_SKIP.with(|c| c.set(off));
                let out = simulate_from(
                    series.as_ref(),
                    sides,
                    (slippage, 0.0001, 0.0),
                    0..decide_end,
                    None,
                    Some(&|_, _| Vec::new()),
                    marks.as_ref(),
                );
                NO_HOLD_SKIP.with(|c| c.set(false));
                out
            };
            let (quick, walked) = (run(false), run(true));
            assert_eq!(quick, walked, "round {round}");
            passed += quick.0.len();
        }
        assert!(passed > 2000, "too few trades to mean anything: {passed}");
    }

    /// A bar inside a block of bars that is looked at together reaches the stop or the take-profit exactly (its
    /// range touches the level, neither short of it nor beyond), of a long and of a short whose rules are left as
    /// signs: the position is closed in that bar, as when the bars are followed one by one.
    #[test]
    fn a_bar_that_touches_a_level_ends_the_stretch_inside_a_block_of_bars() {
        use qrp_data::FxFrame;
        use qrp_dsl::{BarProgram, FrameBars, JpDays};
        let n = 90;
        // Prices are binary fractions, so the levels are exact and on the grid of the integer road.
        let series_of = |dir: f64, touch: Option<(usize, f64, bool)>| {
            let rows: Vec<[f64; 4]> = (0..n)
                .map(|i| {
                    if i < 8 {
                        let o = 100.0 + dir * i as f64 / 64.0;
                        [o, o + 1.0 / 128.0, o - 1.0 / 128.0, o + dir / 64.0]
                    } else {
                        let c = 100.0 + dir * 8.0 / 64.0;
                        match touch {
                            Some((at, level, true)) if at == i => [c, level, c - 1.0 / 32.0, c],
                            Some((at, level, false)) if at == i => [c, c + 1.0 / 32.0, level, c],
                            _ => [c, c + 1.0 / 32.0, c - 1.0 / 32.0, c],
                        }
                    }
                })
                .collect();
            let column = |v: usize| -> Vec<f64> { rows.iter().map(|b| b[v]).collect() };
            FxBars {
                open_times: (0..n as i64).map(|i| i * 60_000_000).collect(),
                bid: [0, 1, 2, 3].map(column),
                ask: [0, 1, 2, 3].map(column),
                minutes: vec![1; n],
            }
        };
        let programs: Vec<BarProgram> = [
            "rolling_mean(c.close, 2) > rolling_mean(c.close, 5)",
            "rolling_mean(c.close, 2) < rolling_mean(c.close, 5)",
        ]
        .iter()
        .map(|rule| BarProgram::compile(&format!("input primary c: fx_bar\n{rule}"), &[]).unwrap())
        .collect();
        let refs: Vec<&BarProgram> = programs.iter().collect();
        let run = |series: &FxBars, side: Side, skip: bool, marks: Option<&Marks>| {
            let frame = FrameBars {
                pair: None,
                frame: FxFrame::M1,
                bars: series.as_ref(),
            };
            let set = qrp_dsl::evaluate_frames_from_packed(&refs, frame, &JpDays::default(), 0)
                .unwrap()
                .expect("the signs are taken");
            let cell = |k: usize| Signals {
                entry: &[],
                packed: Some(PackedSignals {
                    entry: set.column(k),
                    exit: None,
                }),
                stop: Some(Distance::Fixed(0.0625)),
                take: Some(Distance::Fixed(0.125)),
                ..only(&[])
            };
            let sides = match side {
                Side::Long => [Some(cell(0)), None],
                Side::Short => [None, Some(cell(1))],
            };
            NO_HOLD_SKIP.with(|c| c.set(skip));
            let out = simulate_from(
                series.as_ref(),
                sides,
                (0.0, 0.0, 0.0),
                0..n,
                None,
                Some(&|_, _| Vec::new()),
                marks,
            );
            NO_HOLD_SKIP.with(|c| c.set(false));
            out
        };
        for (side, dir) in [(Side::Long, 1.0), (Side::Short, -1.0)] {
            // Where the levels stand (the position's, from a run that reaches neither).
            let held = run(&series_of(dir, None), side, true, None)
                .1
                .expect("held to the end");
            let (stop, take) = (
                held.stop.expect("a stop"),
                held.take.expect("a take-profit"),
            );
            // The range touches the stop (the low of a long, the high of a short) or the take-profit.
            let (stop_is_high, take_is_high) = (side == Side::Short, side == Side::Long);
            // Bars at every place of a block of 8 (the first bar of a stretch is looked at alone).
            for at in 8..n - 1 {
                for (level, high, name) in
                    [(stop, stop_is_high, "stop"), (take, take_is_high, "take")]
                {
                    let series = series_of(dir, Some((at, level, high)));
                    let (quick, walked) = (
                        run(&series, side, false, None),
                        run(&series, side, true, None),
                    );
                    assert_eq!(quick, walked, "{side:?} {name} at {at}");
                    assert_eq!(quick.0.len(), 1, "{side:?} {name} at {at}");
                    assert_eq!(quick.0[0].exit_bar, at, "{side:?} {name} at {at}");
                }
                // The hours say flat at the bar: the position is closed there, by the same bar.
                let marks = Marks {
                    first: 0,
                    entry: vec![true; n],
                    flat: (0..n).map(|i| i == at).collect(),
                };
                let series = series_of(dir, None);
                let (quick, walked) = (
                    run(&series, side, false, Some(&marks)),
                    run(&series, side, true, Some(&marks)),
                );
                assert_eq!(quick, walked, "{side:?} flat at {at}");
                assert_eq!(quick.0.len(), 1, "{side:?} flat at {at}");
            }
        }
    }

    /// The entry and the exit left as the signs of the means they cross ([`Signals::packed`]) are followed to the
    /// same trades, the same open position and the same counts as the columns of cells of the same rules, over random
    /// bars (the cells of the first bars, where the means are not known, are among those followed), rules of
    /// every form of a cross, stops, take-profits, trails, most bars and both sides.
    #[test]
    fn the_signs_of_the_means_are_followed_as_the_columns_of_cells_are() {
        use qrp_data::FxFrame;
        use qrp_dsl::{BarProgram, FrameBars, JpDays};
        fn sides_of<'a>(signals: &[Signals<'a>], round: usize) -> [Option<Signals<'a>>; 2] {
            [
                (round % 100 < 90).then_some(signals[0]),
                ((round / 2) % 100 < 80).then_some(signals[1]),
            ]
        }
        let mut seed = 0x0123_4567_89ab_cdef_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        let chance = |x: usize, percent: usize| x % 100 < percent;
        let text = |x: f64| -> f64 { format!("{x:.5}").parse().unwrap() };
        let (mut packed_rounds, mut trades, mut breakevens) = (0, 0, 0);
        for round in 0..1500 {
            let n = 30 + next() % 170;
            let mut count = 150_000_i64;
            let bid: Vec<[f64; 4]> = (0..n)
                .map(|_| {
                    let open = count;
                    count += (next() % 21) as i64 - 10;
                    let high = open.max(count) + (next() % 6) as i64;
                    let low = open.min(count) - (next() % 6) as i64;
                    [open, high, low, count].map(|c| text(c as f64 * 0.001))
                })
                .collect();
            let mut series = bars(&bid);
            series.ask = [0, 1, 2, 3].map(|v| bid.iter().map(|b| text(b[v] + 0.004)).collect());
            let (a, b) = (2 + next() % 8, 3 + next() % 25);
            let (fast, slow) = (
                format!("rolling_mean(c.close, {a})"),
                format!("rolling_mean(c.close, {b})"),
            );
            let lagged = |x: &str| format!("lag({x}, 1)");
            let forms = [
                format!(
                    "(({fast} > {slow}) & ({} <= {}))",
                    lagged(&fast),
                    lagged(&slow)
                ),
                format!(
                    "(({fast} < {slow}) & ({} >= {}))",
                    lagged(&fast),
                    lagged(&slow)
                ),
                format!("({fast} > {slow})"),
                format!("({fast} < {slow})"),
            ];
            // Which form each of the four rules is: an entry and an exit of each side.
            let picks: Vec<usize> = (0..4).map(|_| next() % 4).collect();
            let programs: Vec<BarProgram> = picks
                .iter()
                .map(|&k| {
                    BarProgram::compile(&format!("input primary c: fx_bar\n{}", forms[k]), &[])
                        .unwrap()
                })
                .collect();
            let refs: Vec<&BarProgram> = programs.iter().collect();
            let frame = FrameBars {
                pair: None,
                frame: FxFrame::M1,
                bars: series.as_ref(),
            };
            let calendar = JpDays::default();
            let cells = qrp_dsl::evaluate_frames_from(&refs, frame, &[], &calendar, 0).unwrap();
            let set = qrp_dsl::evaluate_frames_from_packed(&refs, frame, &calendar, 0).unwrap();
            let has_exit = [chance(next(), 70), chance(next(), 70)];
            let level = |x: usize, percent: usize, size: f64| {
                chance(x, percent).then_some(Distance::Fixed(size * (1 + x % 3) as f64))
            };
            let mut plain: Vec<Signals<'_>> = Vec::new();
            for side in 0..2 {
                let mut signals = only(&cells[side * 2].values);
                signals.exit = has_exit[side].then_some(cells[side * 2 + 1].values.as_slice());
                signals.stop = level(next(), 50, 0.004);
                signals.take = level(next(), 40, 0.004);
                signals.trail = level(next(), 12, 0.003);
                signals.breakeven = level(next(), 12, 0.003);
                signals.step = if chance(next(), 50) { 0.0 } else { 0.00002 };
                signals.max_bars = chance(next(), 30).then(|| 2 + next() % 15);
                plain.push(signals);
            }
            let want = simulate_from(
                series.as_ref(),
                sides_of(&plain, round),
                (0.0002 * (round % 2) as f64, 0.0001, 0.0),
                0..n,
                None,
                Some(&|_, _| Vec::new()),
                None,
            );
            trades += want.0.len();
            breakevens += plain.iter().filter(|s| s.breakeven.is_some()).count();
            let Some(set) = set else { continue };
            packed_rounds += 1;
            let packed: Vec<Signals<'_>> = (0..2)
                .map(|side| Signals {
                    entry: &[],
                    exit: None,
                    packed: Some(PackedSignals {
                        entry: set.column(side * 2),
                        exit: has_exit[side].then(|| set.column(side * 2 + 1)),
                    }),
                    ..plain[side]
                })
                .collect();
            let got = simulate_from(
                series.as_ref(),
                sides_of(&packed, round),
                (0.0002 * (round % 2) as f64, 0.0001, 0.0),
                0..n,
                None,
                Some(&|_, _| Vec::new()),
                None,
            );
            assert_eq!(got, want, "round {round}: {a}/{b} {picks:?}");
        }
        assert!(
            packed_rounds > 1400 && trades > 3000,
            "{packed_rounds} {trades}"
        );
        // A breakeven is among the rules followed (the stop moves to the entry price), as a trail is.
        assert!(breakevens > 200, "{breakevens}");
    }

    /// The middle and the two ends picked out of the outcomes of a run ([`median_of`], the least and the greatest by
    /// `total_cmp`) are the figures of the values sorted, to the bit: over lists of every length, with
    /// equal values, both zeros and values that are not numbers.
    #[test]
    fn the_median_and_the_ends_picked_out_are_those_of_the_values_sorted() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize
        };
        for round in 0..3000 {
            let n = round % 41;
            let values: Vec<f64> = (0..n)
                .map(|_| match next() % 12 {
                    0 => f64::NAN,
                    1 => -0.0,
                    2 => 0.0,
                    _ => (next() % 9) as f64 * 0.25 - 1.0,
                })
                .collect();
            let mut sorted = values.clone();
            sorted.sort_unstable_by(f64::total_cmp);
            let mut picked = values.clone();
            let got = median_of(&mut picked);
            let want = crate::run::quantile(&sorted, 0.5);
            assert_eq!(got.to_bits(), want.to_bits(), "{values:?}");
            assert_eq!(
                values
                    .iter()
                    .copied()
                    .min_by(f64::total_cmp)
                    .map(f64::to_bits),
                sorted.first().copied().map(f64::to_bits)
            );
            assert_eq!(
                values
                    .iter()
                    .copied()
                    .max_by(f64::total_cmp)
                    .map(f64::to_bits),
                sorted.last().copied().map(f64::to_bits)
            );
        }
    }
}
