//! The evaluation of expressions over one series of bars (the bars of a currency pair in one
//! frame, docs/spec/dsl.md §9): the same plan and the same kernels as the evaluation over
//! instruments and market days, carried another way. There is one lane (the pair), no
//! population, no window and no stored state: the whole series is one pass, each node a
//! column, freed after its last reader.
//!
//! An observation is a bar. A bar with no 1-minute bar inside it is not in the series, so a
//! history function (`lag`, `rolling_*`, …) counts the bars that are there, as it counts the
//! days an instrument traded.

use std::collections::HashMap;
use std::sync::Arc;

use qrp_data::{FX_MINUTE_MICROS, FxBars, fx_clock};

use super::{
    Buf, EvalError, MonthStartState, NodeState, Op, Plan, PoolGuard, SinceState, ValueWhenNthState,
    ValueWhenState, apply, first_after, month_start, since, stateful, value_when, value_when_nth,
};
use crate::check::BarProgram;
use crate::functions::Function;
use crate::reason::Reason;
use crate::syntax::NodeKind;

/// A field of the `fx_bar` interface ([`crate::FX_BAR_FIELDS`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FxField {
    /// The middle of BID and ASK: open, high, low, close (0..4).
    Mid(u8),
    Bid(u8),
    Ask(u8),
    Spread,
    Minutes,
    Weekday,
    Hour,
    MinuteOfDay,
    /// The minute of the day on a centre's own clock, or (`true`) its hour.
    Local(qrp_data::FxCentre, bool),
    Gotobi,
    MonthEnd,
    JpBusinessDay,
    /// The bar is the first to read the frame's newest ended bar (of the primary itself:
    /// every bar).
    IsNew,
    /// The policy rate of the pair's base currency (`true`) or of its quote currency.
    Rate(bool),
    /// The swap told for the bar's day in Japan: of a bought position, of a sold one, or
    /// the days it is for.
    Swap(SwapPart),
    /// Of the latest report of the CFTC of the pair's base currency (`true`) or of its quote
    /// currency, or (the second `true`) of the report before it: a column of
    /// [`qrp_data::COT_COLUMNS`], or (`None`) the days since its date.
    Cot(bool, bool, Option<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum SwapPart {
    Buy,
    Sell,
    Days,
}

impl FxField {
    pub(crate) fn from_name(name: &str) -> FxField {
        let value = |name: &str| match name {
            "open" => Some(0),
            "high" => Some(1),
            "low" => Some(2),
            "close" => Some(3),
            _ => None,
        };
        if let Some(v) = value(name) {
            return FxField::Mid(v);
        }
        if let Some(v) = name.strip_prefix("bid_").and_then(value) {
            return FxField::Bid(v);
        }
        if let Some(v) = name.strip_prefix("ask_").and_then(value) {
            return FxField::Ask(v);
        }
        for (prefix, base) in [("base_cot_", true), ("quote_cot_", false)] {
            if let Some(column) = name.strip_prefix(prefix) {
                let before = column.strip_prefix("prev_");
                let at = qrp_data::COT_COLUMNS
                    .iter()
                    .position(|(name, _)| *name == before.unwrap_or(column));
                return FxField::Cot(base, before.is_some(), at.map(|at| at as u8));
            }
        }
        match name {
            "spread" => FxField::Spread,
            "minutes" => FxField::Minutes,
            "weekday" => FxField::Weekday,
            "hour" => FxField::Hour,
            "minute_of_day" => FxField::MinuteOfDay,
            "london_hour" => FxField::Local(qrp_data::FxCentre::London, true),
            "london_minute_of_day" => FxField::Local(qrp_data::FxCentre::London, false),
            "new_york_hour" => FxField::Local(qrp_data::FxCentre::NewYork, true),
            "new_york_minute_of_day" => FxField::Local(qrp_data::FxCentre::NewYork, false),
            "gotobi" => FxField::Gotobi,
            "month_end" => FxField::MonthEnd,
            "jp_business_day" => FxField::JpBusinessDay,
            "is_new" => FxField::IsNew,
            "base_rate" => FxField::Rate(true),
            "quote_rate" => FxField::Rate(false),
            "swap_buy" => FxField::Swap(SwapPart::Buy),
            "swap_sell" => FxField::Swap(SwapPart::Sell),
            "swap_days" => FxField::Swap(SwapPart::Days),
            _ => unreachable!("a checked field of fx_bar"),
        }
    }
}

/// One expression's values over the series: per bar, a known value or why it is unknown (the
/// value is then NaN). A Condition is 1 (true) or 0.
#[derive(Clone, PartialEq, Debug)]
pub struct BarColumn {
    pub values: Vec<f64>,
    pub reasons: Vec<Option<Reason>>,
}

/// The days of Japan's exchange calendar the view holds, and whether each is a day the
/// exchange is open (`jp_business_day` of `fx_bar`): the calendar the equities are read by
/// (docs/spec/data.md §4.4), so a day outside it is unknown, not closed. A view that holds no
/// calendar at all (of a person who fetches no Japanese equities) is answered by the rules of
/// the exchange's trading days instead ([`qrp_data::jp_is_session`]).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct JpDays {
    days: Vec<(i32, bool)>,
    /// The view holds no calendar: the days are answered by rule.
    by_rule: bool,
    /// The pair of the primary and the policy rates its fields `base_rate` and
    /// `quote_rate` read ([`JpDays::with_rates`]).
    rates: Option<(&'static str, std::sync::Arc<qrp_data::PolicyRates>)>,
    /// The pair of the primary and the swaps its fields `swap_buy`, `swap_sell` and
    /// `swap_days` read ([`JpDays::with_swaps`]).
    swaps: Option<(&'static str, std::sync::Arc<qrp_data::FxSwaps>)>,
    /// The pair of the primary and the reports of the CFTC its fields `base_cot_…` and
    /// `quote_cot_…` read ([`JpDays::with_cot`]).
    cot: Option<(&'static str, std::sync::Arc<qrp_data::Cot>)>,
}

impl JpDays {
    /// The calendar of `view`.
    pub fn of(view: &qrp_data::View) -> JpDays {
        let mut days = Vec::new();
        for chunk in view.calendar(qrp_data::Date(i32::MIN), qrp_data::Date(i32::MAX)) {
            let columns = qrp_data::CalendarColumns::new(&chunk);
            days.extend(
                columns
                    .session_dates
                    .iter()
                    .zip(columns.division)
                    .map(|(day, division)| (*day, matches!(division, 1 | 2))),
            );
        }
        days.sort_unstable_by_key(|(day, _)| *day);
        JpDays {
            by_rule: days.is_empty(),
            days,
            rates: None,
            swaps: None,
            cot: None,
        }
    }

    /// `days` as the calendar: each with whether the exchange is open.
    pub fn new(mut days: Vec<(i32, bool)>) -> JpDays {
        days.sort_unstable_by_key(|(day, _)| *day);
        JpDays {
            days,
            by_rule: false,
            rates: None,
            swaps: None,
            cot: None,
        }
    }

    /// With the policy rates the fields `base_rate` and `quote_rate` read, `pair` being the
    /// pair of the primary (a name of [`qrp_data::FX_REAL_PAIRS`]). Without them the two fields
    /// are unknown at every bar.
    pub fn with_rates(
        mut self,
        pair: &'static str,
        rates: std::sync::Arc<qrp_data::PolicyRates>,
    ) -> JpDays {
        self.rates = Some((pair, rates));
        self
    }

    /// With the swaps the fields `swap_buy`, `swap_sell` and `swap_days` read, `pair` being
    /// the pair of the primary. Without them the three fields are unknown at every bar.
    pub fn with_swaps(
        mut self,
        pair: &'static str,
        swaps: std::sync::Arc<qrp_data::FxSwaps>,
    ) -> JpDays {
        self.swaps = Some((pair, swaps));
        self
    }

    /// With the reports of the CFTC the fields `base_cot_…` and `quote_cot_…` read, `pair`
    /// being the pair of the primary. Without them the fields are unknown at every bar.
    pub fn with_cot(mut self, pair: &'static str, cot: std::sync::Arc<qrp_data::Cot>) -> JpDays {
        self.cot = Some((pair, cot));
        self
    }

    /// Of the latest report of the CFTC of the base (or the quote) currency of `pair`
    /// (`None`: the primary's) known by the day (UTC) a bar that begins at `open_time`
    /// begins on, or (`before`) of the report before that one: a column, or (`None`) the
    /// days from the report's date to that day.
    fn cot(
        &self,
        pair: Option<&str>,
        (base, before): (bool, bool),
        part: Option<u8>,
        open_time: i64,
    ) -> Option<f64> {
        let (own, cot) = self.cot.as_ref()?;
        let (b, q) = pair.unwrap_or(own).split_once('_')?;
        let day = open_time.div_euclid(1440 * FX_MINUTE_MICROS) as i32;
        let market = qrp_data::Cot::market_of(if base { b } else { q })?;
        let report = if before {
            cot.before(market, qrp_data::Date(day))?
        } else {
            cot.at(market, qrp_data::Date(day))?
        };
        match part {
            Some(column) => report.values[usize::from(column)],
            None => Some(f64::from(day - report.date.0)),
        }
    }

    fn open(&self, day: i32) -> Option<bool> {
        if self.by_rule {
            return qrp_data::jp_is_session(qrp_data::Date(day));
        }
        self.days
            .binary_search_by_key(&day, |(d, _)| *d)
            .ok()
            .map(|k| self.days[k].1)
    }

    /// The policy rate of the base (or the quote) currency of `pair` (`None`: the
    /// primary's) a bar that begins at `open_time` reads: what is known by that day (UTC).
    fn rate(&self, pair: Option<&str>, base: bool, open_time: i64) -> Option<f64> {
        let (own, rates) = self.rates.as_ref()?;
        let (b, q) = qrp_data::fx_pair_currencies(pair.unwrap_or(own))?;
        let day = open_time.div_euclid(1440 * FX_MINUTE_MICROS) as i32;
        rates.at(if base { b } else { q }, qrp_data::Date(day))
    }
}

impl JpDays {
    /// The swap of `pair` (`None`: the primary's) a bar that begins at `open_time` reads:
    /// the one told for the bar's day in Japan (UTC+9), as known by the day (UTC) the bar
    /// begins.
    fn swap(&self, pair: Option<&str>, part: SwapPart, open_time: i64) -> Option<f64> {
        const DAY: i64 = 1440 * FX_MINUTE_MICROS;
        let (own, swaps) = self.swaps.as_ref()?;
        let date = (open_time + 540 * FX_MINUTE_MICROS).div_euclid(DAY) as i32;
        let day = open_time.div_euclid(DAY) as i32;
        let row = swaps.at(
            pair.unwrap_or(own),
            qrp_data::Date(date),
            qrp_data::Date(day),
        )?;
        Some(match part {
            SwapPart::Buy => row.buy,
            SwapPart::Sell => row.sell,
            SwapPart::Days => f64::from(row.days),
        })
    }
}

/// The column of an `fx_bar` field.
fn field(of: &FrameBars<'_>, days: &[i32], calendar: &JpDays, field: FxField) -> Buf {
    let bars = of.bars;
    let n = bars.len();
    let mut out = Buf::filled(n, 0.0);
    let clock = |f: fn(qrp_data::FxClock) -> f64, out: &mut Buf| {
        for (cell, open_time) in out.v.iter_mut().zip(bars.open_times) {
            *cell = f(fx_clock(*open_time));
        }
    };
    match field {
        FxField::Mid(v) => {
            for t in 0..n {
                out.v[t] = bars.middle(v as usize, t);
            }
        }
        FxField::Bid(v) => out.v.copy_from_slice(bars.bid[v as usize]),
        FxField::Ask(v) => out.v.copy_from_slice(bars.ask[v as usize]),
        FxField::Spread => {
            for t in 0..n {
                out.v[t] = bars.ask[3][t] - bars.bid[3][t];
            }
        }
        FxField::Minutes => {
            for t in 0..n {
                out.v[t] = f64::from(bars.minutes[t]);
            }
        }
        FxField::Weekday => {
            for (cell, day) in out.v.iter_mut().zip(days) {
                *cell = f64::from((day + 3).rem_euclid(7) + 1);
            }
        }
        FxField::Hour => clock(|c| f64::from(c.minute_of_day / 60), &mut out),
        FxField::MinuteOfDay => clock(|c| f64::from(c.minute_of_day), &mut out),
        FxField::Local(centre, hour) => {
            for (cell, open_time) in out.v.iter_mut().zip(bars.open_times) {
                let minute = qrp_data::fx_local_minute(*open_time, centre);
                *cell = f64::from(if hour { minute / 60 } else { minute });
            }
        }
        FxField::Gotobi => clock(|c| f64::from(c.gotobi), &mut out),
        FxField::MonthEnd => clock(|c| f64::from(c.month_end), &mut out),
        // Of the bars themselves every bar is new (a longer frame's: `evaluate_frames`).
        FxField::IsNew => out.v.fill(1.0),
        FxField::JpBusinessDay => {
            for (t, day) in days.iter().enumerate() {
                match calendar.open(*day) {
                    Some(open) => out.v[t] = f64::from(open),
                    None => (out.v[t], out.r[t]) = (f64::NAN, Some(Reason::MissingRow)),
                }
            }
        }
        FxField::Rate(base) => {
            for (t, open_time) in bars.open_times.iter().enumerate() {
                match calendar.rate(of.pair, base, *open_time) {
                    Some(percent) => out.v[t] = percent,
                    None => (out.v[t], out.r[t]) = (f64::NAN, Some(Reason::MissingRow)),
                }
            }
        }
        FxField::Swap(part) => {
            for (t, open_time) in bars.open_times.iter().enumerate() {
                match calendar.swap(of.pair, part, *open_time) {
                    Some(value) => out.v[t] = value,
                    None => (out.v[t], out.r[t]) = (f64::NAN, Some(Reason::MissingRow)),
                }
            }
        }
        FxField::Cot(base, before, part) => {
            for (t, open_time) in bars.open_times.iter().enumerate() {
                match calendar.cot(of.pair, (base, before), part, *open_time) {
                    Some(value) => out.v[t] = value,
                    None => (out.v[t], out.r[t]) = (f64::NAN, Some(Reason::MissingRow)),
                }
            }
        }
    }
    out
}

/// The bars of a pair in one frame.
#[derive(Clone, Copy)]
pub struct FrameBars<'a> {
    /// The pair an expression reads the bars by (`eurusd.close`: `EUR_USD`); `None`: the
    /// pair of the primary, read by the frame (`m`, `d1.close`).
    pub pair: Option<&'a str>,
    pub frame: qrp_data::FxFrame,
    pub bars: qrp_data::FxBarsRef<'a>,
}

/// What an input that is not the primary reads: a longer frame of the primary's pair, or
/// the bars of a pair in the primary's frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum FxOther {
    Frame(qrp_data::FxFrame),
    Pair(&'static str),
}

impl FxOther {
    /// By the name of the input: a frame's (`h1`) or a pair's (`eurusd`).
    pub(crate) fn from_name(name: &str) -> Option<FxOther> {
        qrp_data::FxFrame::from_name(name)
            .map(FxOther::Frame)
            .or_else(|| qrp_data::fx_pair_of_input(name).map(FxOther::Pair))
    }

    fn is(self, of: &FrameBars<'_>) -> bool {
        match self {
            FxOther::Frame(frame) => of.pair.is_none() && of.frame == frame,
            FxOther::Pair(pair) => of.pair == Some(pair),
        }
    }

    fn name(self) -> String {
        match self {
            FxOther::Frame(frame) => frame.name().to_owned(),
            FxOther::Pair(pair) => pair.replace('_', "").to_ascii_lowercase(),
        }
    }
}

/// A series the nodes of a plan are computed over: the bars of one frame, Japan's date of
/// each bar's beginning (what the calendar functions read), and where each `start` falls.
struct Series<'a> {
    of: FrameBars<'a>,
    days: Vec<i32>,
    starts: HashMap<i64, usize>,
}

impl Series<'_> {
    fn len(&self) -> usize {
        self.of.bars.len()
    }
}

/// Which series each node of `plan` is computed over (`None`: a constant, of any): 0 is the
/// primary, `1 + k` the frame `index` gives `k` for. A node whose operands are all of one
/// longer frame is of that frame (a function of bars counts that frame's bars); one whose
/// operands are of different series is of the primary (the longer frames' values are
/// brought to its bars first, and a function of bars counts the primary's).
fn series_of(
    plan: &Plan,
    index: &dyn Fn(FxOther) -> Option<usize>,
) -> Result<Vec<Option<usize>>, EvalError> {
    let mut of: Vec<Option<usize>> = Vec::with_capacity(plan.nodes.len());
    for node in &plan.nodes {
        let own = match &node.op {
            Op::Const(_) => None,
            Op::FxFrameBar(other, field) => Some(
                // Whether a bar is the first to read the other's bar is told of the
                // primary's bars.
                usize::from(*field != FxField::IsNew)
                    * (1 + index(*other).ok_or_else(|| {
                        EvalError::new(
                            "DSL_FX_FRAME_MISSING",
                            format!("`{}` の足は、この評価には渡されていません", other.name()),
                        )
                    })?),
            ),
            Op::FxBar(_) | Op::Weekday | Op::WeekIndex | Op::MonthIndex => Some(0),
            // A group of carried rows is followed over the primary's bars, whatever it reads.
            Op::Carry(..) => Some(0),
            _ => {
                let mut operands = node.args.iter().filter_map(|&a| of[a]);
                let first = operands.next().unwrap_or(0);
                Some(if operands.all(|other| other == first) {
                    first
                } else {
                    0
                })
            }
        };
        of.push(own);
    }
    Ok(of)
}

impl BarProgram {
    /// The longer frames the expression reads (`d1.close` reads `d1`), in the order of
    /// [`qrp_data::FxFrame::ALL`].
    pub fn frames(&self) -> Vec<qrp_data::FxFrame> {
        self.reads().frames.clone()
    }

    /// The pairs the expression reads by name (`eurusd.close` reads `EUR_USD`), in the
    /// order of [`qrp_data::FX_REAL_PAIRS`].
    pub fn pairs(&self) -> Vec<&'static str> {
        self.reads().pairs.clone()
    }

    /// Whether the expression reads a policy rate (`m.base_rate`, `eurusd.quote_rate`).
    pub fn reads_rates(&self) -> bool {
        self.reads().rates
    }

    /// Whether the expression reads a swap (`m.swap_buy`, `eurusd.swap_days`).
    pub fn reads_swaps(&self) -> bool {
        self.reads().swaps
    }

    /// Whether the expression reads a report of the CFTC (`m.quote_cot_lev_long`).
    pub fn reads_cot(&self) -> bool {
        self.reads().cot
    }

    /// What the planned expression reads beside its own bars. A branch a constant condition
    /// never takes is not planned ([`Plan::add`]), so not read; an expression of constants
    /// alone names no input.
    fn reads(&self) -> &crate::check::BarReads {
        self.1.get_or_init(|| {
            let program = &self.0;
            let ast = &program.source.ast;
            let mut read: Vec<FxOther> = Vec::new();
            let mut rates = false;
            let mut swaps = false;
            let mut cot = false;
            let mut seen = vec![false; ast.nodes.len()];
            let mut left = vec![ast.root];
            while let Some(id) = left.pop() {
                if std::mem::replace(&mut seen[id], true) || program.static_value(id).is_some() {
                    continue;
                }
                match &ast.nodes[id].kind {
                    NodeKind::Field { alias, field } => {
                        rates |= matches!(field.as_deref(), Some("base_rate" | "quote_rate"));
                        swaps |= matches!(
                            field.as_deref(),
                            Some("swap_buy" | "swap_sell" | "swap_days")
                        );
                        cot |= field.as_deref().is_some_and(|field| {
                            field.starts_with("base_cot_") || field.starts_with("quote_cot_")
                        });
                        let primary = program
                            .decl(alias)
                            .is_some_and(|decl| program.source.decls[decl].primary);
                        if let (false, Some(other)) = (primary, FxOther::from_name(alias)) {
                            read.push(other);
                        }
                    }
                    NodeKind::Unary(_, x) => left.push(*x),
                    NodeKind::Binary(_, a, b) => left.extend([*a, *b]),
                    // A row read reads what every row of the group does (the group is
                    // followed whole).
                    NodeKind::Prev { .. } | NodeKind::Carried(_) => {
                        left.extend(
                            program
                                .source
                                .carries
                                .iter()
                                .flat_map(|row| [row.root, row.from]),
                        );
                    }
                    NodeKind::Call(Function::If, args) => {
                        let condition = args[0].expect("a condition");
                        match program.static_value(condition) {
                            Some(taken) => {
                                left.push(args[if taken != 0.0 { 1 } else { 2 }].expect("a branch"))
                            }
                            None => left.extend(args.iter().flatten()),
                        }
                    }
                    NodeKind::Call(_, args) => left.extend(args.iter().flatten()),
                    NodeKind::Literal(_)
                    | NodeKind::Timestamp(_)
                    | NodeKind::FirstDay
                    | NodeKind::Param(_) => {}
                }
            }
            let reads = crate::check::BarReads {
                frames: qrp_data::FxFrame::ALL
                    .into_iter()
                    .filter(|frame| read.contains(&FxOther::Frame(*frame)))
                    .collect(),
                pairs: qrp_data::FX_REAL_PAIRS
                    .into_iter()
                    .filter(|pair| read.contains(&FxOther::Pair(pair)))
                    .collect(),
                rates,
                swaps,
                cot,
            };
            // The same as the nodes of the plan say.
            debug_assert!({
                let plan = Plan::build_many(&[program]);
                let planned = |other: FxOther| {
                    plan.nodes
                        .iter()
                        .any(|node| matches!(&node.op, Op::FxFrameBar(read, _) if *read == other))
                };
                qrp_data::FxFrame::ALL
                    .into_iter()
                    .all(|frame| planned(FxOther::Frame(frame)) == reads.frames.contains(&frame))
                    && qrp_data::FX_REAL_PAIRS
                        .into_iter()
                        .all(|pair| planned(FxOther::Pair(pair)) == reads.pairs.contains(&pair))
            });
            reads
        })
    }
}

/// For each bar of `primary`, the last bar of `upper` that has ended by the end of it
/// (`usize::MAX`: none has). A bar ends a frame's length after it begins, whatever minutes
/// it holds, so a bar still being made is not read.
fn ended(primary: &Series<'_>, upper: &Series<'_>) -> Vec<usize> {
    let (width, upper_width) = (primary.of.frame.micros(), upper.of.frame.micros());
    let opens = &upper.of.bars.open_times;
    let mut done = 0;
    primary
        .of
        .bars
        .open_times
        .iter()
        .map(|open| {
            while done < opens.len() && opens[done] + upper_width <= open + width {
                done += 1;
            }
            done.checked_sub(1).unwrap_or(usize::MAX)
        })
        .collect()
}

/// The values of `programs` over `bars`, in order. A prefix function's `start` is the first
/// bar that begins at or after it (`first`: the series' first bar, once its input can be
/// read); `weekday()`, `week_index()` and `month_index()` are of the bar's beginning in
/// Japan's time, and `month_start(x)` is `x` at the last bar before that month.
/// `jp_business_day` is read from `calendar`. An expression that reads a longer frame is
/// refused (`DSL_FX_FRAME_MISSING`): [`evaluate_frames`] is given them.
pub fn evaluate_bars(
    programs: &[&BarProgram],
    bars: &FxBars,
    calendar: &JpDays,
) -> Result<Vec<BarColumn>, EvalError> {
    // The frame only measures a bar against a longer frame's, and there is none.
    let primary = FrameBars {
        pair: None,
        frame: qrp_data::FxFrame::M1,
        bars: bars.as_ref(),
    };
    evaluate_frames(programs, primary, &[], calendar)
}

/// [`evaluate_bars`] over the bars of `primary`, where the expressions may read the longer
/// frames `upper` of the same pair (`d1.close`). A function of bars over a longer frame's
/// values counts that frame's bars; where its value meets the primary's (an operation bar by
/// bar, or the expression's result), a bar of the primary reads the last bar of the longer
/// frame that has ended by its own end, and is unknown (`MISSING_ROW`) before the first.
pub fn evaluate_frames(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    upper: &[FrameBars<'_>],
    calendar: &JpDays,
) -> Result<Vec<BarColumn>, EvalError> {
    Ok(
        frames(programs, primary, upper, calendar, 0, None)?
            .expect("every bar is worked out whole"),
    )
}

/// [`evaluate_frames`], but only the bars of `primary` from bar `from` on are given (a
/// column's first cell is that bar's): the same values and reasons, bit for bit, as those
/// cells of [`evaluate_frames`].
///
/// What reads every bar since a start (`ema`, `cumulative_sum`, `value_when`, a swing, …)
/// and whatever such a function reads are worked out over every bar, as are the bars' own
/// fields and the longer frames; an operation bar by bar and a function of the last `k` bars
/// (`lag`, `rolling_*`, …) above them are worked out only from as many bars before `from` as
/// they read. A function of the last `k` bars counts the bars its input is known at: where
/// its input is unknown at a bar it is given, the count cannot be told from those bars
/// alone, and everything is worked out over every bar instead.
pub fn evaluate_frames_from(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    upper: &[FrameBars<'_>],
    calendar: &JpDays,
    from: usize,
) -> Result<Vec<BarColumn>, EvalError> {
    let from = from.min(primary.bars.len());
    if let Some(columns) = frames(programs, primary, upper, calendar, from, None)? {
        return Ok(columns);
    }
    let whole = frames(programs, primary, upper, calendar, 0, None)?.expect("worked out whole");
    Ok(whole
        .into_iter()
        .map(|column| BarColumn {
            values: column.values[from..].to_vec(),
            reasons: column.reasons[from..].to_vec(),
        })
        .collect())
}

/// [`evaluate_frames_from`] for rules that are all a cross of two means of a price of the bars, left as the
/// signs of the pairs of means ([`super::mean_cross::PackedSet`]): the same cells, bit for bit, one byte a bar
/// for a pair where a column of cells is eight a bar and its reasons. `None` when the evaluator is to work
/// them out (then [`evaluate_frames_from`] is called), or when the cells are not told on the road of integers.
pub fn evaluate_frames_from_packed(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    calendar: &JpDays,
    from: usize,
) -> Result<Option<super::mean_cross::PackedSet>, EvalError> {
    let from = from.min(primary.bars.len());
    packed_frames(programs, primary, calendar, from)
}

/// [`evaluate_frames_window`] left as signs ([`evaluate_frames_from_packed`]).
pub fn evaluate_frames_window_packed(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    calendar: &JpDays,
    from: usize,
) -> Result<Option<super::mean_cross::PackedSet>, EvalError> {
    match bars_read_back(programs) {
        Some(back) if from > back && from <= primary.bars.len() => {
            packed_frames(programs, primary, calendar, from)
        }
        _ => Ok(None),
    }
}

fn packed_frames(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    calendar: &JpDays,
    from: usize,
) -> Result<Option<super::mean_cross::PackedSet>, EvalError> {
    let plan = plan_of(programs);
    let first = |n: usize| {
        let head = FrameBars {
            bars: primary.bars.slice(0..n),
            ..primary
        };
        Ok::<_, EvalError>(
            frames_evaluated(&plan, head, &[], calendar, 0, None)?
                .expect("every bar is worked out whole"),
        )
    };
    super::mean_cross::packed(&plan, primary.bars, from, &mut { first })
}

/// The plan last made of some expressions evaluated together, kept with the first of them
/// (and shared by its clones): a judgement of every minute evaluates the same expressions
/// again and again, and making their plan anew each time was more than half of working
/// their columns out (measured 2026-12-19: rules of some 130 nodes over hourly bars, 2.2 ms
/// of which the plan 1.2 ms). The plan is what the expressions say and nothing else, so the
/// one kept is the one that would be made. One plan a program at most, let go of with it;
/// the programs it is of are held with it, so that they are told by where they are.
#[derive(Default)]
pub(crate) struct KeptPlan(std::sync::Mutex<Option<PlanOf>>);

/// The programs a plan is of, and the plan.
type PlanOf = (Vec<Arc<crate::Program>>, Arc<Plan>);

impl std::fmt::Debug for KeptPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeptPlan")
    }
}

/// The plan of `programs` ([`Plan::build_many`]): the one kept with the first of them when
/// it is of these very programs, or made now and kept there.
fn plan_of(programs: &[&BarProgram]) -> Arc<Plan> {
    let build = || {
        let inner: Vec<&crate::Program> = programs.iter().map(|p| &*p.0).collect();
        Arc::new(Plan::build_many(&inner))
    };
    let Some(first) = programs.first() else {
        return build();
    };
    let mut kept = first.2.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((of, plan)) = &*kept
        && of.len() == programs.len()
        && of.iter().zip(programs).all(|(a, b)| Arc::ptr_eq(a, &b.0))
    {
        return Arc::clone(plan);
    }
    let plan = build();
    *kept = Some((
        programs.iter().map(|p| Arc::clone(&p.0)).collect(),
        Arc::clone(&plan),
    ));
    plan
}

/// The most bars before a bar that `programs` read to tell its cells, when the bars up to
/// it are all they read: every node is an operation bar by bar, a function of the last `k`
/// bars, a constant or a field of the bar itself. `None` when a node reads every bar since
/// a start (`ema`, `cumulative_sum`, a swing, …), a longer frame or another pair.
pub fn bars_read_back(programs: &[&BarProgram]) -> Option<usize> {
    let plan = &*plan_of(programs);
    let of_the_bar = |op: &Op| {
        matches!(
            op,
            Op::FxBar(_) | Op::Weekday | Op::WeekIndex | Op::MonthIndex | Op::Const(_)
        )
    };
    if !plan
        .nodes
        .iter()
        .all(|node| of_the_bar(&node.op) || node.op.history().is_some() || bar_by_bar(&node.op))
    {
        return None;
    }
    // As `frames` counts the bars before `from` its short nodes are worked out from.
    let mut back = vec![0usize; plan.nodes.len()];
    for (id, node) in plan.nodes.iter().enumerate().rev() {
        for &a in &node.args {
            back[a] = back[a].max(back[id] + node.op.history().unwrap_or(0));
        }
    }
    Some(back.into_iter().max().unwrap_or(0))
}

/// [`evaluate_frames_from`] given only some last bars of the series (`primary`'s first bar
/// is not the series' first; `from` is counted among the bars given): the same cells, bit
/// for bit, or `None` when they cannot be told from these bars alone. That is when the
/// expressions read more than the last bars ([`bars_read_back`] is `None`), when fewer bars
/// than they read back, and one more, come before `from`, and when a function of the last
/// `k` bars met an unknown input among the bars given (it counts the bars its input is
/// known at, which the bars before these would tell).
pub fn evaluate_frames_window(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    calendar: &JpDays,
    from: usize,
) -> Result<Option<Vec<BarColumn>>, EvalError> {
    match bars_read_back(programs) {
        Some(back) if from > back && from <= primary.bars.len() => {
            frames(programs, primary, &[], calendar, from, None)
        }
        _ => Ok(None),
    }
}

/// [`evaluate_frames_from`] that goes on from what the judgement before kept in `carried`:
/// the same cells, bit for bit.
///
/// A function that reads every bar since a start (`wilder_mean`, `ema`, `cumulative_*`,
/// `bars_since`, a swing) and that nothing worked out over every bar reads is followed from
/// the state it had at the first bar worked out the last time, when its inputs up to there
/// are the same cells as then (compared cell by cell: a bar that changed, a start that
/// moved or other expressions make it be followed from the first bar again). `carried` is
/// of one series of bars and one set of expressions; it holds no more than the bytes it
/// was made with ([`Carried::new`]), and what does not fit is followed from the first bar
/// every time.
pub fn evaluate_frames_carried(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    upper: &[FrameBars<'_>],
    calendar: &JpDays,
    from: usize,
    carried: &mut Carried,
) -> Result<Vec<BarColumn>, EvalError> {
    let from = from.min(primary.bars.len());
    if let Some(columns) = frames(programs, primary, upper, calendar, from, Some(carried))? {
        return Ok(columns);
    }
    evaluate_frames_from(programs, primary, upper, calendar, from)
}

/// What the functions since a start were at a bar, for the next judgement to go on from
/// ([`evaluate_frames_carried`]).
#[derive(Debug)]
pub struct Carried {
    max_bytes: usize,
    kept: Vec<Kept>,
}

/// One function's (or one set of swing points') state after the bars before `upto`, and the
/// cells of its inputs before `upto` it came from.
#[derive(Debug)]
struct Kept {
    of: KeptOf,
    args: Vec<usize>,
    /// The bar the function's `start` is (none for swing points).
    start: Option<usize>,
    upto: usize,
    inputs: Vec<(Vec<f64>, Vec<Option<Reason>>)>,
    state: KeptState,
}

/// Whose state: the swing points of `k`, the line that follows two bands, or a function
/// since a start.
#[derive(Clone, PartialEq, Debug)]
enum KeptOf {
    Swing(usize),
    Supertrend(BandRead),
    Carry(Arc<CarryGroup>),
    Function(Op),
}

#[derive(Clone, Debug)]
enum KeptState {
    Swing(Swings),
    Supertrend(Bands),
    Carry(CarryState),
    Function(Option<NodeState>),
}

impl Kept {
    fn bytes(&self) -> usize {
        // The rows carried: the last bars of each ([`MAX_PREV_BACK`] cells at most).
        let rows = match &self.state {
            KeptState::Carry(state) => state
                .last
                .iter()
                .map(|last| {
                    std::mem::size_of_val(last)
                        + last.capacity() * std::mem::size_of::<(f64, Option<Reason>)>()
                })
                .sum(),
            _ => 0,
        };
        std::mem::size_of::<Kept>()
            + rows
            + self
                .inputs
                .iter()
                .map(|(v, r)| {
                    v.capacity() * std::mem::size_of::<f64>()
                        + r.capacity() * std::mem::size_of::<Option<Reason>>()
                })
                .sum::<usize>()
    }

    /// Whether the state is of these inputs: the same function of the same operands and
    /// start, kept at a bar not after `cut`, and every input cell before that bar the same
    /// (the values bit for bit).
    fn is_of(
        &self,
        of: &KeptOf,
        args: &[usize],
        start: Option<usize>,
        cut: usize,
        inputs: &[&Buf],
    ) -> bool {
        self.of == *of
            && self.args == args
            && self.start == start
            && self.upto <= cut
            && self.inputs.len() == inputs.len()
            && self.inputs.iter().zip(inputs).all(|((v, r), now)| {
                now.v.len() >= self.upto
                    && v.iter()
                        .zip(&now.v[..self.upto])
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                    && r[..] == now.r[..self.upto]
            })
    }
}

impl Carried {
    /// Nothing kept yet, and never more than `max_bytes` (the cells of the inputs before
    /// the bar the states are of: 9 bytes a bar and input).
    pub fn new(max_bytes: usize) -> Carried {
        Carried {
            max_bytes,
            kept: Vec::new(),
        }
    }

    /// From now on never more than `max_bytes`: what is held beyond it is let go of.
    pub fn set_room(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        while self.bytes() > max_bytes {
            self.kept.pop();
        }
    }

    /// The bytes held.
    pub fn bytes(&self) -> usize {
        self.kept.iter().map(Kept::bytes).sum()
    }

    /// Takes out the state of `of` over `args` when it is of `inputs` ([`Kept::is_of`]);
    /// one that is not is dropped.
    fn take(
        &mut self,
        of: &KeptOf,
        args: &[usize],
        start: Option<usize>,
        cut: usize,
        inputs: &[&Buf],
    ) -> Option<Kept> {
        let at = self
            .kept
            .iter()
            .position(|kept| kept.of == *of && kept.args == args)?;
        let kept = self.kept.swap_remove(at);
        kept.is_of(of, args, start, cut, inputs).then_some(kept)
    }

    /// Keeps `state`, of the bars before `cut` of `inputs`, going on from `before` (whose
    /// cells are those of `inputs` up to its bar): dropped when it does not fit.
    fn keep(
        &mut self,
        before: Option<Kept>,
        (of, args, start): (KeptOf, &[usize], Option<usize>),
        cut: usize,
        inputs: &[&Buf],
        state: KeptState,
    ) {
        let mut cells = match before {
            Some(before) => before.inputs,
            None => inputs.iter().map(|_| (Vec::new(), Vec::new())).collect(),
        };
        for ((v, r), now) in cells.iter_mut().zip(inputs) {
            let held = v.len();
            v.extend_from_slice(&now.v[held..cut]);
            r.extend_from_slice(&now.r[held..cut]);
        }
        let kept = Kept {
            of,
            args: args.to_vec(),
            start,
            upto: cut,
            inputs: cells,
            state,
        };
        if self.bytes() + kept.bytes() <= self.max_bytes {
            self.kept.push(kept);
        }
    }
}

/// Whether `op` is followed from a kept state ([`evaluate_frames_carried`]).
fn carries(op: &Op) -> bool {
    matches!(
        op,
        Op::Swing(..)
            | Op::Supertrend(_)
            | Op::Carry(..)
            | Op::Wilder(..)
            | Op::Ema(..)
            | Op::CumMax(_)
            | Op::CumSum(_)
            | Op::BarsSince(_)
    )
}

/// The cells `range` of `x`.
fn cells(x: &Buf, range: std::ops::Range<usize>) -> Buf {
    Buf {
        v: x.v[range.clone()].to_vec(),
        r: x.r[range].to_vec(),
    }
}

/// The cells of `x` from `at` on.
fn tail(x: &Buf, at: usize) -> Buf {
    Buf {
        v: x.v[at..].to_vec(),
        r: x.r[at..].to_vec(),
    }
}

/// The columns of `programs` from bar `from` on ([`evaluate_frames_from`]); `None` when a
/// function of the last `k` bars met an unknown input among the bars it was given, so that
/// only an evaluation of every bar (`from` 0, which always answers) tells its value.
fn frames(
    programs: &[&BarProgram],
    primary: FrameBars<'_>,
    upper: &[FrameBars<'_>],
    calendar: &JpDays,
    from: usize,
    carried: Option<&mut Carried>,
) -> Result<Option<Vec<BarColumn>>, EvalError> {
    let plan = plan_of(programs);
    // Rules that are all a cross of two means of a price of the bars: the same cells from
    // integers ([`super::mean_cross`]), the evaluator's when they cannot be.
    if upper.is_empty() && carried.is_none() && from <= primary.bars.len() {
        let first = |n: usize| {
            let head = FrameBars {
                bars: primary.bars.slice(0..n),
                ..primary
            };
            Ok::<_, EvalError>(
                frames_evaluated(&plan, head, upper, calendar, 0, None)?
                    .expect("every bar is worked out whole"),
            )
        };
        if let Some(columns) =
            super::mean_cross::columns(&plan, primary.bars, from, &mut { first })?
        {
            return Ok(Some(columns));
        }
        if let Some(columns) = super::ema_cross::columns(&plan, primary.bars, from, &mut { first })?
        {
            return Ok(Some(columns));
        }
    }
    frames_evaluated(&plan, primary, upper, calendar, from, carried)
}

/// [`frames`] by the evaluator alone, over the `plan` of its expressions.
fn frames_evaluated(
    plan: &Plan,
    primary: FrameBars<'_>,
    upper: &[FrameBars<'_>],
    calendar: &JpDays,
    from: usize,
    mut carried: Option<&mut Carried>,
) -> Result<Option<Vec<BarColumn>>, EvalError> {
    let _pool = PoolGuard;
    const JST: i64 = 9 * 60 * FX_MINUTE_MICROS;
    let mut series = Vec::with_capacity(1 + upper.len());
    for of in std::iter::once(primary).chain(upper.iter().copied()) {
        let n = of.bars.len();
        if u32::try_from(n).is_err() {
            return Err(EvalError::new(
                "DSL_TOO_MANY_BARS",
                format!("足が多すぎます（{n}本）。期間を短くするか、長い足にしてください"),
            ));
        }
        let days = of
            .bars
            .open_times
            .iter()
            .map(|t| (t + JST).div_euclid(1440 * FX_MINUTE_MICROS) as i32)
            .collect();
        let mut starts: HashMap<i64, usize> = HashMap::new();
        for node in &plan.nodes {
            if let Some(start) = node.op.start() {
                let index = match first_after(start) {
                    Some(after) => after.min(n),
                    None => of.bars.open_times.partition_point(|t| *t < start),
                };
                starts.insert(start, index);
            }
        }
        series.push(Series { of, days, starts });
    }
    let series_of = series_of(plan, &|other| upper.iter().position(|of| other.is(of)))?;
    let ended: Vec<Vec<usize>> = series[1..]
        .iter()
        .map(|upper| ended(&series[0], upper))
        .collect();
    // A node's column as the bars of the primary read it.
    let to_primary = |buf: &Buf, from: usize| {
        let mut out = Buf::of(series[0].len(), f64::NAN, Some(Reason::MissingRow));
        for (t, &bar) in ended[from - 1].iter().enumerate() {
            if bar != usize::MAX {
                (out.v[t], out.r[t]) = (buf.v[bar], buf.r[bar]);
            }
        }
        out
    };
    // Each node's last reader, to free its column after it.
    let mut last_reader: Vec<usize> = (0..plan.nodes.len()).collect();
    for (id, node) in plan.nodes.iter().enumerate() {
        for &a in &node.args {
            last_reader[a] = id;
        }
    }
    let mut is_root = vec![false; plan.nodes.len()];
    for &root in &plan.roots {
        is_root[root] = true;
    }
    // The nodes worked out over every bar: those of another series, those that are neither
    // an operation bar by bar nor a function of the last `k` bars (a field, a function since
    // a start), and whatever such a node reads. The others (`short`) are worked out from
    // bar `cut` on: `from` less the most bars the functions of the last `k` bars read on the
    // way to a root.
    // A field of the primary's own bars is one too: each cell is of its own bar.
    let short_op = |op: &Op| {
        op.history().is_some() || bar_by_bar(op) || matches!(op, Op::Const(_) | Op::FxBar(_))
    };
    // With a state kept from the judgement before, a function since a start over the
    // primary's bars is followed from that state (`resumed`) when no whole node reads it:
    // its operands are worked out over every bar as before, and it gives its cells from
    // `cut` on, as a short node does.
    let mut resumed: Vec<bool> = plan
        .nodes
        .iter()
        .enumerate()
        .map(|(id, node)| {
            carried.is_some()
                && from > 0
                && carries(&node.op)
                && series_of[id] == Some(0)
                && node.args.iter().all(|&a| series_of[a] == Some(0))
        })
        .collect();
    let mut whole: Vec<bool> = plan
        .nodes
        .iter()
        .enumerate()
        .map(|(id, node)| {
            !resumed[id] && (from == 0 || series_of[id].unwrap_or(0) != 0 || !short_op(&node.op))
        })
        .collect();
    let mut back = vec![0usize; plan.nodes.len()];
    for (id, node) in plan.nodes.iter().enumerate().rev() {
        if whole[id] {
            resumed[id] = false;
        }
        for &a in &node.args {
            if whole[id] || resumed[id] {
                whole[a] = true;
            } else {
                back[a] = back[a].max(back[id] + node.op.history().unwrap_or(0));
            }
        }
    }
    let cut = from.saturating_sub(back.iter().copied().max().unwrap_or(0));
    if cut == 0 {
        whole.fill(true);
        resumed.fill(false);
    }
    // A whole node's cells from `cut` on, for the short nodes that read it; and its last
    // reader among the whole nodes, after which its column over every bar is freed.
    let mut tails: Vec<Option<Buf>> = (0..plan.nodes.len()).map(|_| None).collect();
    let mut short_reader = vec![false; plan.nodes.len()];
    let mut last_whole_reader: Vec<usize> = (0..plan.nodes.len()).collect();
    for (id, node) in plan.nodes.iter().enumerate() {
        for &a in &node.args {
            // A resumed node reads its operands' columns over every bar, as a whole one.
            if whole[id] || resumed[id] {
                last_whole_reader[a] = id;
            } else if whole[a] {
                short_reader[a] = true;
            }
        }
    }
    // The first cell (of the series) from which a node's column is that of an evaluation
    // of every bar.
    let mut true_from = vec![0usize; plan.nodes.len()];
    let mut memo: Vec<Option<Buf>> = (0..plan.nodes.len()).map(|_| None).collect();
    // An operand of another series than its reader's, as the reader's series reads it: a
    // constant at its length, a longer frame's column at the primary's bars.
    let mut brought: HashMap<(usize, usize), Buf> = HashMap::new();
    let mut scratch = Buf::of(0, f64::NAN, None);
    // The readings of swing points worked out with an earlier node's, by the node.
    let mut swung: HashMap<usize, Buf> = HashMap::new();
    for (id, node) in plan.nodes.iter().enumerate() {
        // A safe point of the job between the nodes (a column over the bars each): what
        // waits with a higher priority gets the room here.
        super::schedule::checkpoint();
        let own = series_of[id].unwrap_or(0);
        let (bars, days, starts) = (series[own].of.bars, &series[own].days, &series[own].starts);
        let short = !whole[id] && !resumed[id];
        // A short node's cells are those from `cut` on.
        let n = bars.len() - if short { cut } else { 0 };
        if resumed[id] {
            true_from[id] = cut;
        }
        for &a in &node.args {
            if series_of[a] == Some(own) || (series_of[a].is_none() && own == 0) {
                continue;
            }
            let operand = memo[a].as_ref().expect("an evaluated operand");
            brought
                .entry((a, own))
                .or_insert_with(|| match (series_of[a], &plan.nodes[a].op) {
                    (None, Op::Const(value)) => Buf::filled(bars.len(), *value),
                    (Some(from), _) => to_primary(operand, from),
                    (None, _) => unreachable!("only a constant is of no series"),
                });
        }
        if short {
            for &a in &node.args {
                if tails[a].is_none() && whole[a] {
                    let over = brought
                        .get(&(a, 0))
                        .unwrap_or_else(|| memo[a].as_ref().expect("an evaluated operand"));
                    tails[a] = Some(tail(over, cut));
                }
            }
            // A function of the last `k` bars counts the bars its input is known at: an
            // unknown one among the bars given leaves the count untold.
            if let Some(k) = node.op.history() {
                let mut read_from = cut;
                for &a in &node.args {
                    let given = if whole[a] { &tails[a] } else { &memo[a] };
                    let given = given.as_ref().expect("an evaluated operand");
                    if given.r[true_from[a].saturating_sub(cut)..]
                        .iter()
                        .any(Option::is_some)
                    {
                        return Ok(None);
                    }
                    read_from = read_from.max(true_from[a]);
                }
                true_from[id] = read_from + k;
            } else {
                true_from[id] = node
                    .args
                    .iter()
                    .map(|&a| true_from[a].max(cut))
                    .max()
                    .unwrap_or(cut);
            }
        }
        let arg = |k: usize| {
            node.args.get(k).map(|&a| {
                if short && whole[a] {
                    return tails[a].as_ref().expect("the operand's cells from the cut");
                }
                brought
                    .get(&(a, own))
                    .unwrap_or_else(|| memo[a].as_ref().expect("an evaluated operand"))
            })
        };
        let (x, y, z) = (arg(0), arg(1), arg(2));
        // A short node's first cell is bar `cut` of the bars given.
        let _moved = super::OriginMoved::by(if short { cut } else { 0 });
        let buf = match &node.op {
            // Of the primary's length: a reader of another series is brought one of its own.
            Op::Const(value) => Buf::filled(n, *value),
            // True at the first bar of the primary that reads a bar of the frame: the bar
            // before it read an earlier one, or none.
            Op::FxFrameBar(other, FxField::IsNew) => {
                let at = upper
                    .iter()
                    .position(|of| other.is(of))
                    .expect("a frame given (`series_of`)");
                let read = &ended[at];
                let mut out = Buf::filled(n, 0.0);
                for t in 0..n {
                    let first = read[t] != usize::MAX && (t == 0 || read[t - 1] != read[t]);
                    out.v[t] = f64::from(u8::from(first));
                }
                out
            }
            Op::FxBar(f) | Op::FxFrameBar(_, f) => {
                let of = series[own].of;
                if short {
                    // Only the cells from `cut` on are asked: a middle price is not made
                    // again for the years before them.
                    let from = FrameBars {
                        bars: of.bars.from(cut),
                        ..of
                    };
                    field(&from, &days[cut..], calendar, *f)
                } else {
                    field(&of, days, calendar, *f)
                }
            }
            Op::Weekday => Buf {
                v: days
                    .iter()
                    .map(|&day| f64::from((day + 3).rem_euclid(7) + 1))
                    .collect(),
                r: vec![None; n],
            },
            Op::WeekIndex => Buf {
                v: days
                    .iter()
                    .map(|&day| f64::from((day - 4).div_euclid(7)))
                    .collect(),
                r: vec![None; n],
            },
            Op::MonthIndex => Buf {
                v: days
                    .iter()
                    .map(|&day| f64::from(qrp_data::Date(day).month() - 1970 * 12))
                    .collect(),
                r: vec![None; n],
            },
            // The one lane is the market: its value is the lane's.
            Op::Broadcast => x.expect("an operand").clone(),
            Op::MonthStart => month_start(
                x.expect("an operand"),
                days,
                &mut MonthStartState::default(),
            ),
            Op::Swing(read, k, nth) => match swung.remove(&id) {
                Some(buf) => buf,
                None if resumed[id] => {
                    // The readings of the same points that go on from the same state.
                    let mut ids = vec![id];
                    let mut reads = vec![(*nth, *read)];
                    for (other, of) in plan.nodes.iter().enumerate().skip(id + 1) {
                        if let Op::Swing(read, same, nth) = &of.op
                            && same == k
                            && of.args == node.args
                            && resumed[other]
                        {
                            ids.push(other);
                            reads.push((*nth, *read));
                        }
                    }
                    let (high, low) = (x.expect("a high"), y.expect("a low"));
                    let carried = carried.as_deref_mut().expect("a resumed node");
                    let of = KeptOf::Swing(*k);
                    let before = carried.take(&of, &node.args, None, cut, &[high, low]);
                    let (mut swings, at) = match &before {
                        Some(Kept {
                            state: KeptState::Swing(swings),
                            upto,
                            ..
                        }) => (swings.clone(), *upto),
                        _ => (Swings::new(*k, crate::functions::MAX_NTH as usize), 0),
                    };
                    for t in at..cut {
                        swings.step(&high.v, &low.v, t);
                    }
                    carried.keep(
                        before,
                        (of, &node.args, None),
                        cut,
                        &[high, low],
                        KeptState::Swing(swings.clone()),
                    );
                    let mut bufs = swing_on(high, low, &reads, &mut swings, cut);
                    for (other, buf) in ids[1..].iter().zip(bufs.drain(1..)) {
                        swung.insert(*other, buf);
                    }
                    bufs.pop().expect("the reading of this node")
                }
                None => {
                    // Every reading of the same points (the same high, low and `k`, read
                    // over the same bars) is taken in the one pass that follows them.
                    let together: Vec<(usize, usize, SwingRead)> = plan
                        .nodes
                        .iter()
                        .enumerate()
                        .skip(id + 1)
                        .filter(|(other, of)| {
                            of.args == node.args
                                && series_of[*other] == series_of[id]
                                && whole[*other] == whole[id]
                        })
                        .filter_map(|(other, of)| match &of.op {
                            Op::Swing(read, same, nth) if same == k => Some((other, *nth, *read)),
                            _ => None,
                        })
                        .collect();
                    let mut reads = vec![(*nth, *read)];
                    reads.extend(together.iter().map(|(_, nth, read)| (*nth, *read)));
                    let mut bufs = swing(x.expect("a high"), y.expect("a low"), *k, &reads);
                    for ((other, _, _), buf) in together.iter().zip(bufs.drain(1..)) {
                        swung.insert(*other, buf);
                    }
                    bufs.pop().expect("the reading of this node")
                }
            },
            Op::Carry(group, row) => match swung.remove(&id) {
                Some(buf) => buf,
                None => {
                    // Every row of the group read over the same bars is taken in the one
                    // pass that follows the group.
                    let together: Vec<(usize, usize)> = plan
                        .nodes
                        .iter()
                        .enumerate()
                        .skip(id + 1)
                        .filter(|(other, of)| {
                            of.args == node.args
                                && resumed[*other] == resumed[id]
                                && whole[*other] == whole[id]
                        })
                        .filter_map(|(other, of)| match &of.op {
                            Op::Carry(same, row) if same == group => Some((other, *row)),
                            _ => None,
                        })
                        .collect();
                    let inputs: Vec<&Buf> = node
                        .args
                        .iter()
                        .map(|&a| {
                            brought
                                .get(&(a, own))
                                .unwrap_or_else(|| memo[a].as_ref().expect("an evaluated operand"))
                        })
                        .collect();
                    let mut state = CarryState::new(group.rows.len());
                    let from = if resumed[id] {
                        let carried = carried.as_deref_mut().expect("a resumed node");
                        let of = KeptOf::Carry(group.clone());
                        let before = carried.take(&of, &node.args, None, cut, &inputs);
                        let at = match &before {
                            Some(Kept {
                                state: KeptState::Carry(kept),
                                upto,
                                ..
                            }) => {
                                state = kept.clone();
                                *upto
                            }
                            _ => 0,
                        };
                        carry(group, &inputs, &mut state, at..cut, &[]).clear();
                        carried.keep(
                            before,
                            (of, &node.args, None),
                            cut,
                            &inputs,
                            KeptState::Carry(state.clone()),
                        );
                        cut
                    } else {
                        0
                    };
                    let mut rows = vec![*row];
                    rows.extend(together.iter().map(|(_, row)| *row));
                    let mut bufs = carry(group, &inputs, &mut state, from..bars.len(), &rows);
                    for ((other, _), buf) in together.iter().zip(bufs.drain(1..)) {
                        swung.insert(*other, buf);
                    }
                    bufs.pop().expect("the row of this node")
                }
            },
            Op::Supertrend(read) => {
                let inputs = [
                    x.expect("an upper band"),
                    y.expect("a lower band"),
                    z.expect("a close"),
                ];
                let mut bands = Bands::default();
                let from = if resumed[id] {
                    let carried = carried.as_deref_mut().expect("a resumed node");
                    let of = KeptOf::Supertrend(*read);
                    let before = carried.take(&of, &node.args, None, cut, &inputs);
                    let at = match &before {
                        Some(Kept {
                            state: KeptState::Supertrend(kept),
                            upto,
                            ..
                        }) => {
                            bands = *kept;
                            *upto
                        }
                        _ => 0,
                    };
                    for t in at..cut {
                        bands.step(inputs, t);
                    }
                    carried.keep(
                        before,
                        (of, &node.args, None),
                        cut,
                        &inputs,
                        KeptState::Supertrend(bands),
                    );
                    cut
                } else {
                    0
                };
                supertrend(inputs, *read, &mut bands, from)
            }
            Op::Knn(read, spec) => knn(x.expect("a shape's series"), y.expect("an x"), spec, *read),
            Op::ValueWhen(start) => value_when(
                x.expect("a condition"),
                y.expect("an x"),
                starts[start],
                0,
                &mut ValueWhenState::default(),
            ),
            Op::ValueWhenNth(start, nth) => value_when_nth(
                x.expect("a condition"),
                y.expect("an x"),
                starts[start],
                0,
                *nth,
                &mut ValueWhenNthState::default(),
            ),
            Op::Since(fold, start) => since(
                *fold,
                x.expect("a condition"),
                y.expect("an x"),
                starts[start],
                0,
                &mut SinceState::default(),
            ),
            op if resumed[id] => {
                let x = x.expect("an operand");
                let start = starts[&op.start().expect("a function since a start")];
                let carried = carried.as_deref_mut().expect("a resumed node");
                let of = KeptOf::Function(op.clone());
                let before = carried.take(&of, &node.args, Some(start), cut, &[x]);
                let (mut state, at) = match &before {
                    Some(Kept {
                        state: KeptState::Function(state),
                        upto,
                        ..
                    }) => (state.clone(), *upto),
                    _ => (None, 0),
                };
                // The bars up to the cut first (none when the state is of the cut), then
                // the cells from it: the function over a window from the state before it,
                // as the evaluation over market days goes from window to window.
                if at < cut {
                    let mut next = None;
                    stateful(
                        op,
                        &cells(x, at..cut),
                        state.as_ref(),
                        at,
                        0,
                        starts,
                        &mut next,
                        &mut scratch,
                    )
                    .recycle();
                    state = next;
                }
                carried.keep(
                    before,
                    (of, &node.args, Some(start)),
                    cut,
                    &[x],
                    KeptState::Function(state.clone()),
                );
                let mut last = None;
                stateful(
                    op,
                    &cells(x, cut..x.v.len()),
                    state.as_ref(),
                    cut,
                    0,
                    starts,
                    &mut last,
                    &mut scratch,
                )
                .finish()
            }
            op if op.stateful() => {
                let mut state: Option<NodeState> = None;
                let side_by_side = (op.stride() > 1).then(|| {
                    let operands: Vec<&Buf> = [x, y, z].into_iter().flatten().collect();
                    super::zipped(&operands)
                });
                stateful(
                    op,
                    side_by_side.as_ref().or(x).expect("an operand"),
                    None,
                    0,
                    0,
                    starts,
                    &mut state,
                    &mut scratch,
                )
                .finish()
            }
            Op::Bar(_)
            | Op::Key
            | Op::UsdJpy
            | Op::Alt(_)
            | Op::FxSession(_)
            | Op::Random(_)
            | Op::Rank
            | Op::GroupRank
            | Op::Agg(_)
            | Op::GroupAgg(_)
            | Op::TopN(_)
            | Op::GroupTopN(_) => {
                unreachable!("a checked expression over bars has no such node")
            }
            op => apply(op, x.expect("an operand"), y, z, n),
        };
        if whole[id] && short_reader[id] && series_of[id].unwrap_or(0) == 0 {
            tails[id] = Some(tail(&buf, cut));
        }
        memo[id] = Some(buf);
        for a in node.args.iter().copied().chain(std::iter::once(id)) {
            // A whole node the short ones read is read by them from the cut: its column
            // over every bar is done with after its last whole reader (itself, with none).
            let last = if tails[a].is_some() && series_of[a].unwrap_or(0) == 0 {
                last_whole_reader[a]
            } else {
                last_reader[a]
            };
            if last == id
                && !is_root[a]
                && (a != id || tails[a].is_some())
                && let Some(done) = memo[a].take()
            {
                done.recycle();
            }
            if last_reader[a] == id
                && a != id
                && let Some(done) = tails[a].take()
            {
                done.recycle();
            }
        }
    }
    let mut columns: Vec<BarColumn> = Vec::with_capacity(plan.roots.len());
    for (at, &root) in plan.roots.iter().enumerate() {
        // A root given over every bar it was worked out for, and not given again later, is
        // handed over as it is: a copy would hold the column twice.
        let as_it_is = from == if whole[root] { 0 } else { cut }
            && series_of[root].unwrap_or(0) == 0
            && !plan.roots[at + 1..].contains(&root);
        if as_it_is {
            let Buf { mut v, mut r } = memo[root].take().expect("an evaluated root");
            if !super::buffers_kept() {
                v.shrink_to_fit();
                r.shrink_to_fit();
            }
            columns.push(BarColumn {
                values: v,
                reasons: r,
            });
            continue;
        }
        let buf = memo[root].as_ref().expect("an evaluated root");
        let (buf, first) = match series_of[root] {
            Some(of) if of > 0 => (std::borrow::Cow::Owned(to_primary(buf, of)), 0),
            _ if whole[root] => (std::borrow::Cow::Borrowed(buf), 0),
            _ => (std::borrow::Cow::Borrowed(buf), cut),
        };
        debug_assert!(
            whole[root] || true_from[root] <= from,
            "a root told from `from`"
        );
        let Buf { v, r } = buf.kept_from(from - first);
        columns.push(BarColumn {
            values: v,
            reasons: r,
        });
    }
    Ok(Some(columns))
}

/// Whether `op` is worked out bar by bar from its operands' cells of the same bar.
fn bar_by_bar(op: &Op) -> bool {
    matches!(
        op,
        Op::Neg
            | Op::Not
            | Op::Bin(_)
            | Op::Abs
            | Op::Sign
            | Op::Log
            | Op::Sqrt
            | Op::IsFinite
            | Op::IsKnown
            | Op::If
            | Op::Clip(..)
            | Op::Between(..)
            | Op::Digital(..)
            | Op::Linear(..)
            | Op::Normal(..)
            | Op::Joint
    )
}

/// What a `knn_*` function reads of the nearest shapes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum KnnRead {
    /// The mean of what `x` did over the `h` bars after them, as a ratio.
    Mean,
    /// How many were found (`k` at most).
    Count,
    /// The mean of their distances from the bar's shape.
    Distance,
}

/// The whole numbers of a `knn_*` function.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Knn {
    /// A shape is `m` values of `s`, `step` bars apart, the newest the bar's own.
    pub m: usize,
    pub step: usize,
    /// What `x` did is read over the `h` bars after a neighbour.
    pub h: usize,
    /// The most neighbours.
    pub k: usize,
    /// How many bars back a neighbour may be.
    pub lookback: usize,
    /// The fewest bars between two neighbours.
    pub gap: usize,
}

/// The readings of the nearest shapes of the past ([`Knn`]). At bar `t`, a neighbour is a
/// bar `u` with `u + h < t` (what `x` did after it is over before `t`), no more than
/// `lookback` bars back, whose shape and whose `x` at `u` and `u + h` are all there. The
/// neighbours are taken from the nearest on (of equal ones the older), leaving out one
/// less than `gap` bars from one taken, up to `k`. No neighbour, or a shape not all there
/// at the bar: nothing.
fn knn(s: &Buf, x: &Buf, spec: &Knn, read: KnnRead) -> Buf {
    let n = s.v.len();
    let mut out = Buf::missing(n, Reason::IncompleteWindow);
    let span = (spec.m - 1) * spec.step;
    // Whether the shape of a bar is all there, and what `x` did over the `h` bars after it.
    let whole: Vec<bool> = (0..n)
        .map(|t| t >= span && (0..spec.m).all(|j| s.v[t - j * spec.step].is_finite()))
        .collect();
    let after: Vec<f64> = (0..n)
        .map(|u| match x.v.get(u + spec.h) {
            Some(later) if x.v[u] != 0.0 => later / x.v[u] - 1.0,
            _ => f64::NAN,
        })
        .collect();
    let mut near: Vec<(f64, usize)> = Vec::new();
    let mut taken: Vec<usize> = Vec::with_capacity(spec.k);
    for t in 0..n {
        // A safe point of the job: a bar reads `lookback` shapes.
        if t % 256 == 0 {
            super::schedule::checkpoint();
        }
        if !whole[t] || t <= spec.h {
            continue;
        }
        near.clear();
        // `u + h < t`.
        for u in t.saturating_sub(spec.lookback).max(span)..t - spec.h {
            if !whole[u] || !after[u].is_finite() {
                continue;
            }
            let squares: f64 = (0..spec.m)
                .map(|j| {
                    let apart = s.v[t - j * spec.step] - s.v[u - j * spec.step];
                    apart * apart
                })
                .sum();
            near.push((squares, u));
        }
        // The nearest first, and of equal ones the older.
        near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        taken.clear();
        let (mut sum, mut far) = (0.0, 0.0);
        for &(squares, u) in &near {
            if taken.len() == spec.k {
                break;
            }
            if taken.iter().any(|other| other.abs_diff(u) < spec.gap) {
                continue;
            }
            taken.push(u);
            sum += after[u];
            far += squares.sqrt();
        }
        if taken.is_empty() {
            continue;
        }
        let count = taken.len() as f64;
        let value = match read {
            KnnRead::Mean => sum / count,
            KnnRead::Count => count,
            KnnRead::Distance => far / count,
        };
        (out.v[t], out.r[t]) = (value, None);
    }
    out
}

/// What a `supertrend_*` function reads of the line that follows two bands.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum BandRead {
    /// The band the line is on: the lower one while the close is above, the upper one below.
    Line,
    /// 1 while the line is the lower band (the close above it), -1 while it is the upper.
    Side,
}

/// The line that follows an upper and a lower band of a close, after some bars (the rule of
/// Pine's `ta.supertrend`, over bands given). The lower band only rises while the close
/// before stays at or above it, and the upper one only falls while the close before stays
/// at or below it; the line is the upper band until a close above it, then the lower one
/// until a close below it. The first bar the three are known at starts on the upper band.
/// A bar one of them is unknown at is not a bar of the line: it changes nothing.
#[derive(Clone, Copy, Debug, Default)]
struct Bands {
    upper: f64,
    lower: f64,
    close: f64,
    above: bool,
    begun: bool,
}

impl Bands {
    /// Follows bar `t` of the upper band, the lower band and the close; the reason the bar
    /// is not one of the line, if it is not.
    fn step(&mut self, [upper, lower, close]: [&Buf; 3], t: usize) -> Option<Reason> {
        if let Some(reason) = upper.r[t].or(lower.r[t]).or(close.r[t]) {
            return Some(reason);
        }
        let (u, l, c) = (upper.v[t], lower.v[t], close.v[t]);
        if self.begun {
            if l > self.lower || self.close < self.lower {
                self.lower = l;
            }
            if u < self.upper || self.close > self.upper {
                self.upper = u;
            }
            self.above = if self.above {
                c >= self.lower
            } else {
                c > self.upper
            };
        } else {
            (self.upper, self.lower, self.above, self.begun) = (u, l, false, true);
        }
        self.close = c;
        None
    }
}

/// The reading `read` of the line that follows the bands ([`Bands`]) at the bars from
/// `from` on (the column's first cell is that bar's), going on from `bands`, the line after
/// the bars before `from`.
fn supertrend(inputs: [&Buf; 3], read: BandRead, bands: &mut Bands, from: usize) -> Buf {
    let n = inputs[0].v.len();
    let mut out = Buf::of(n - from, f64::NAN, None);
    for t in from..n {
        match bands.step(inputs, t) {
            Some(reason) => out.r[t - from] = Some(reason),
            None => {
                out.v[t - from] = match read {
                    BandRead::Line if bands.above => bands.lower,
                    BandRead::Line => bands.upper,
                    BandRead::Side if bands.above => 1.0,
                    BandRead::Side => -1.0,
                }
            }
        }
    }
    out
}

/// The `carry` rows of a program, as they are followed bar by bar: `code` are the steps
/// that depend on a carried value (each an operation on the cells of one bar, in an order
/// that has every step after the ones it reads), `rows` each row's value and what it is
/// from, and `ends[i]` how many steps there are when row `i` is told (the rows are told in
/// order, so a row reads the rows above it at the same bar).
#[derive(Clone, PartialEq, Debug)]
pub(super) struct CarryGroup {
    pub code: Vec<(Op, Vec<CarryCell>)>,
    pub rows: Vec<(CarryCell, CarryCell)>,
    pub ends: Vec<usize>,
}

/// Where a value of the bar a group is at is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum CarryCell {
    Const(f64),
    /// The cell of the bar in the group's `n`-th column.
    Input(usize),
    /// What step `n` gave at this bar.
    Code(usize),
    /// Row `row`, `back` bars before: `prev.name`, `prev(name, back)`.
    Prev(usize, usize),
    /// Row `row` at this bar.
    Row(usize),
}

/// The cells the rows of a group had at the last bars it was followed over (the newest
/// last, no more than a `prev` reads back), and how many bars that was.
#[derive(Clone, Debug)]
struct CarryState {
    last: Vec<std::collections::VecDeque<(f64, Option<Reason>)>>,
    seen: usize,
}

impl CarryState {
    fn new(rows: usize) -> CarryState {
        CarryState {
            last: vec![
                std::collections::VecDeque::with_capacity(crate::syntax::MAX_PREV_BACK);
                rows
            ],
            seen: 0,
        }
    }
}

/// Follows `group` over the bars `over` of its columns `inputs` from `state` (which is of
/// the bars before them), and gives the cells of `rows` at those bars.
///
/// At a bar every row is told from the cells the rows had at the bars before (`state` is
/// not touched until the last row is told, so the order of the rows does not change what a
/// `prev` reads); a bar that has no bar that far before it reads what the row is from, at
/// that bar. A cell that is unknown is carried as it is, with its reason: `prev` reads the
/// bar before, known or not. Each step is the operation the columns are worked out with, on
/// the cells of the one bar ([`super::scalar`]: the same values and reasons).
fn carry(
    group: &CarryGroup,
    inputs: &[&Buf],
    state: &mut CarryState,
    over: std::ops::Range<usize>,
    rows: &[usize],
) -> Vec<Buf> {
    use super::Cell;
    let cell_of = |(v, r): (f64, Option<Reason>)| -> Cell { r.map_or(Ok(v), Err) };
    let mut out: Vec<Buf> = rows
        .iter()
        .map(|_| Buf::of(over.len(), f64::NAN, None))
        .collect();
    let mut steps: Vec<Cell> = vec![Ok(f64::NAN); group.code.len()];
    let mut now: Vec<Cell> = vec![Ok(f64::NAN); group.rows.len()];
    let first = over.start;
    for t in over {
        let mut done = 0;
        for (row, end) in group.ends.iter().enumerate() {
            let read = |cell: CarryCell, steps: &[Cell], now: &[Cell]| -> Cell {
                let direct = |cell: CarryCell| match cell {
                    CarryCell::Const(value) => Ok(value),
                    CarryCell::Input(at) => cell_of((inputs[at].v[t], inputs[at].r[t])),
                    _ => unreachable!("what a row is from reads no carried value"),
                };
                match cell {
                    CarryCell::Code(step) => steps[step],
                    CarryCell::Row(row) => now[row],
                    CarryCell::Prev(row, back) if state.seen >= back => {
                        let last = &state.last[row];
                        cell_of(last[last.len() - back])
                    }
                    CarryCell::Prev(row, _) => direct(group.rows[row].1),
                    cell => direct(cell),
                }
            };
            for step in done..*end {
                let (op, cells) = &group.code[step];
                let x = read(cells[0], &steps, &now);
                steps[step] = match op {
                    // `if(c, a, b)` as the column is ([`super::select`]): the branch's cell
                    // as it is, or unknown for the condition's reason.
                    Op::If => match x {
                        Ok(c) => read(cells[if c != 0.0 { 1 } else { 2 }], &steps, &now),
                        Err(reason) => Err(reason),
                    },
                    op => {
                        let y = cells.get(1).map(|cell| read(*cell, &steps, &now));
                        super::scalar(op, x, y)
                    }
                };
            }
            done = *end;
            now[row] = read(group.rows[row].0, &steps, &now);
        }
        // A cell is kept as a column's cell is: no value under a reason.
        let kept = |cell: &Cell| match *cell {
            Ok(v) => (v, None),
            Err(reason) => (f64::NAN, Some(reason)),
        };
        for (last, cell) in state.last.iter_mut().zip(&now) {
            if last.len() == crate::syntax::MAX_PREV_BACK {
                last.pop_front();
            }
            last.push_back(kept(cell));
        }
        state.seen += 1;
        for (out, row) in out.iter_mut().zip(rows) {
            (out.v[t - first], out.r[t - first]) = kept(&now[*row]);
        }
    }
    out
}

/// What a `swing_*` function reads of the swing points.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum SwingRead {
    /// The price of the `n`-th newest point.
    Price,
    /// 1 when that point is a peak, -1 when it is a valley.
    Side,
    /// The bars since that point's bar.
    Bars,
    /// What the bar did to the points ([`SWING_NEW`], [`SWING_REPLACED`], [`SWING_DROPPED`];
    /// 0: nothing).
    Event,
    /// The extreme since the newest point, on the other side: the highest high after a
    /// valley, the lowest low after a peak.
    Open,
}

/// A point was confirmed and added.
const SWING_NEW: f64 = 1.0;
/// A point of the newest point's side was confirmed beyond it, and took its place.
const SWING_REPLACED: f64 = 2.0;
/// A point of the newest point's side was confirmed not beyond it, and was left out.
const SWING_DROPPED: f64 = 3.0;

/// A confirmed swing point.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SwingPoint {
    pub peak: bool,
    pub price: f64,
    /// The bar of the extreme (known `k` bars later).
    pub bar: usize,
}

/// The swing points of a high and a low series, followed bar by bar.
///
/// A peak is a bar `c` whose high is above every high of the `k` bars before it and not
/// below any of the `k` bars after it (of equal highs the first is the peak); it is known at
/// the end of bar `c + k`, and nothing of it is read before. A valley is the same of the
/// lows. The points alternate: a point of the newest point's side takes its place when it is
/// beyond it (a higher peak, a lower valley) and is left out otherwise, so only the newest
/// point ever changes. A bar that is both is a valley, then a peak. A bar whose window holds
/// an unknown value is no point.
#[derive(Clone, Debug)]
pub struct Swings {
    k: usize,
    keep: usize,
    /// The newest last.
    points: Vec<SwingPoint>,
    open: Option<(f64, usize)>,
}

impl Swings {
    /// Points confirmed `k` bars late, the newest `keep` of them kept.
    pub fn new(k: usize, keep: usize) -> Swings {
        Swings {
            k,
            keep,
            points: Vec::new(),
            open: None,
        }
    }

    /// Takes bar `t` (the bars before it taken, in order) and gives what it did to the
    /// points: 0 nothing, 1 a point added, 2 the newest replaced, 3 a point left out.
    pub fn step(&mut self, high: &[f64], low: &[f64], t: usize) -> f64 {
        let k = self.k;
        let mut event = 0.0;
        let mut changed = false;
        if t >= 2 * k {
            let c = t - k;
            for peak in [false, true] {
                let (x, sign) = if peak { (high, 1.0) } else { (low, -1.0) };
                let v = sign * x[c];
                if !((c - k..c).all(|i| v > sign * x[i]) && (c + 1..=t).all(|i| v >= sign * x[i])) {
                    continue;
                }
                let point = SwingPoint {
                    peak,
                    price: x[c],
                    bar: c,
                };
                match self.points.last_mut() {
                    Some(last) if last.peak == peak => {
                        if v > sign * last.price {
                            *last = point;
                            (event, changed) = (SWING_REPLACED, true);
                        } else {
                            event = SWING_DROPPED;
                        }
                    }
                    _ => {
                        self.points.push(point);
                        if self.points.len() > self.keep {
                            self.points.remove(0);
                        }
                        (event, changed) = (SWING_NEW, true);
                    }
                }
            }
        }
        if let Some(last) = self.points.last() {
            // The first of equal extremes is the open point.
            let (x, sign) = if last.peak { (low, -1.0) } else { (high, 1.0) };
            let from = if changed { last.bar + 1 } else { t };
            if changed {
                self.open = None;
            }
            for (i, value) in x.iter().enumerate().take(t + 1).skip(from) {
                if value.is_finite() && self.open.is_none_or(|(v, _)| sign * value > sign * v) {
                    self.open = Some((*value, i));
                }
            }
        }
        event
    }

    /// The points kept, the newest last.
    pub fn points(&self) -> &[SwingPoint] {
        &self.points
    }

    /// The extreme since the newest point, on the other side (the highest high after a
    /// valley, the lowest low after a peak), and its bar.
    pub fn open(&self) -> Option<(f64, usize)> {
        self.open
    }
}

/// The readings `reads` (of the `nth` newest point each) of the swing points of `high` and
/// `low` ([`Swings`]), the points followed once for all of them: following them is most of
/// the work (a Strategy that read them nine times followed them nine times, a third of a
/// judgement, as measured 2026-12-08).
fn swing(high: &Buf, low: &Buf, k: usize, reads: &[(usize, SwingRead)]) -> Vec<Buf> {
    let mut swings = Swings::new(k, crate::functions::MAX_NTH as usize);
    swing_on(high, low, reads, &mut swings, 0)
}

/// [`swing`]'s readings at the bars from `from` on (a column's first cell is that bar's),
/// going on from `swings`, the points after the bars before `from`.
fn swing_on(
    high: &Buf,
    low: &Buf,
    reads: &[(usize, SwingRead)],
    swings: &mut Swings,
    from: usize,
) -> Vec<Buf> {
    let n = high.v.len();
    let mut outs: Vec<Buf> = reads
        .iter()
        .map(|_| Buf::missing(n - from, Reason::NoEvent))
        .collect();
    for t in from..n {
        let event = swings.step(&high.v, &low.v, t);
        for (out, (nth, read)) in outs.iter_mut().zip(reads) {
            let point = swings
                .points()
                .len()
                .checked_sub(*nth)
                .map(|i| swings.points()[i]);
            let value = match read {
                SwingRead::Event => Some(event),
                SwingRead::Open => swings.open().map(|(v, _)| v),
                SwingRead::Price => point.map(|p| p.price),
                SwingRead::Side => point.map(|p| if p.peak { 1.0 } else { -1.0 }),
                SwingRead::Bars => point.map(|p| (t - p.bar) as f64),
            };
            if let Some(value) = value {
                (out.v[t - from], out.r[t - from]) = (value, None);
            }
        }
    }
    outs
}
