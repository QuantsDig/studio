//! The Strategy quantity Preview (strategy.md §3–4): role evaluation over one view, then
//! one quantity-engine step per observation day, every fact written to the preview's
//! temporary area as it is produced.
//!
//! Each role is evaluated once for every instrument over the period; the evaluator's lanes
//! go straight to the role's file in the area (nothing period-wide is kept in memory). The
//! day loop then reads those memory-mapped files [`FACT_DAYS`] days at a time, instrument by
//! instrument, into the days' facts that do not depend on the engine; each day it touches
//! only that day's admitted instruments and the held or pending ones (and, when the cash is
//! short, every qualified close), and keeps only the engine state (cash, holdings, pending
//! signals) and running totals.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::ops::{ControlFlow, Range};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use qrp_data::{
    BarColumns, CalendarColumns, Date, DayRows, DelistingGate, FactorColumns, NullableF64,
    Relations, Selection, View, Window, month_windows, profile, schedule,
};
use qrp_dsl::{
    LaneOutput, ParamValue, Program, Request, Restriction, Root, STATE_CELL_BYTES, Settings,
    Targets, UNIT, Units, Universe, candidate_matrix, evaluate, evaluate_many_unordered_in_blocks,
    lane_states,
};
use qrp_engine::{
    Account, AddBuy, Allocation, Bar, Costs, Decimal, Engine, EngineError, FactorRow, GateHandle,
    Instrument, Quotes, SettlementReason, Sizing,
};

use crate::area::{
    EquityPoint, FillRow, Layout, META, Meta, QUALIFICATION, RoleWriter, Summary,
    qualification_byte,
};
use crate::blocks::{SharedFacts, SharedWindows, WindowBlocks};
use crate::day_loop::{CELL_BY_CELL, run_days};
use crate::definition::{Definition, Role, RoleDiagnostic, Strategy};
use crate::position::Layer;
use crate::providers::Provider;

/// One Preview: observation days `from..=to`, the initial cash, costs and the Settings
/// snapshot used for qualification.
#[derive(Clone, PartialEq, Debug)]
pub struct PreviewRequest {
    pub from: Date,
    pub to: Date,
    pub initial_cash: Decimal,
    pub costs: Costs,
    pub settings: Settings,
    /// When the BUYs' lots are decided (quantity-engine.md §4.1): at D for the screens, the
    /// MCP tools and Paper; at the open only in tests.
    pub sizing: Sizing,
    /// The broker's commission table (costs.md §3): `Rate` uses `costs.commission_rate`,
    /// the others a zero rate and their table.
    pub provider: Provider,
    /// What the run holds (quantity-engine.md §4.8, §4.9); the default is no limit and the
    /// adds of §4.1.
    pub holding: Holding,
    /// Whether the run records how the session's volume bounded each BUY
    /// (`volume_limits.ndjson`, quantity-engine.md §4.2a). Only the screens that read it ask;
    /// the other runs (windows, Paper, sweeps) do not do the work.
    pub record_volume: bool,
}

/// What a run holds: the most instruments held at once and the explicit rule for a BUY of an
/// instrument already held and for the cash kept back for adds (quantity-engine.md §4.8,
/// §4.9). The Strategy has neither: they are the run's (strategy.md §2.1). With a rule set
/// the run holds no limit, so `max_positions` is not given with one.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Holding {
    /// At most this many instruments held, the cash split evenly over the day's BUYs (method
    /// M, quantity-engine.md §4.8); `None` buys the most lots in order. At least 1.
    pub max_positions: Option<u32>,
    /// The most a new BUY spends on one instrument, in yen (quantity-engine.md §4.8b); `None`
    /// for no such bound. At least 1. Alone or with `max_positions`; not with `add_buy` or
    /// `reserve_ratio`.
    pub position_budget: Option<u64>,
    pub add_buy: Option<AddBuy>,
    pub reserve_ratio: Option<f64>,
    /// The rules of the account the run trades in (quantity-engine.md §4.1a): the run's, like
    /// the rest. The default is the account every run had before.
    pub account: Account,
}

/// The code of a run that gives `max_positions` with `add_buy` or `reserve_ratio`.
pub const HOLDING_WITH_MAX_POSITIONS: &str = "RUN_MAX_POSITIONS_WITH_HOLDING_RULE";

/// The code of a run that gives `position_budget` with `add_buy` or `reserve_ratio`.
pub const HOLDING_WITH_POSITION_BUDGET: &str = "RUN_POSITION_BUDGET_WITH_HOLDING_RULE";

impl Holding {
    /// The allocation of a run with this holding: the Strategy's own `allocation` (the sizing of
    /// its first stage) with the slots and the rule ([`Allocation::holding`]). Refused: a limit
    /// of 0, and a limit given with `add_buy` or `reserve_ratio` (a run that sets a holding rule
    /// holds no limit; it is not dropped silently).
    pub fn apply(self, allocation: Allocation) -> Result<Allocation, PreviewError> {
        if self.max_positions == Some(0) {
            return Err(PreviewError::new(
                "STRATEGY_MAX_POSITIONS",
                "保有銘柄数の上限は1以上の整数にしてください",
            ));
        }
        if self.max_positions.is_some() && (self.add_buy.is_some() || self.reserve_ratio.is_some())
        {
            return Err(PreviewError::new(
                HOLDING_WITH_MAX_POSITIONS,
                "保有銘柄数の上限(max_positions)は、買い増しの扱い(add_buy)・買い増し用に残す現金(reserve_ratio)と一緒には指定できません",
            ));
        }
        if self.position_budget == Some(0) {
            return Err(PreviewError::new(
                "STRATEGY_POSITION_BUDGET",
                "1銘柄あたりの予算は1円以上の整数にしてください",
            ));
        }
        if self.position_budget.is_some()
            && (self.add_buy.is_some() || self.reserve_ratio.is_some())
        {
            return Err(PreviewError::new(
                HOLDING_WITH_POSITION_BUDGET,
                "1銘柄あたりの予算(position_budget)は、買い増しの扱い(add_buy)・買い増し用に残す現金(reserve_ratio)と一緒には指定できません",
            ));
        }
        Ok(Allocation {
            max_positions: self.max_positions,
            position_budget: self.position_budget,
            ..allocation
        }
        .holding(self.add_buy, self.reserve_ratio))
    }
}

/// A Preview that produced no result.
#[derive(Clone, PartialEq, Debug)]
pub struct PreviewError {
    pub code: &'static str,
    pub message: String,
    pub diagnostics: Vec<RoleDiagnostic>,
    /// The observation day whose day loop stopped, when it was one (a run that failed before
    /// its days, or one of the data, has none).
    pub session: Option<Date>,
    /// Whether the stop was in the day's decision (after its open, close and population
    /// check): only that can be avoided by a day that submits no BUY.
    pub in_decision: bool,
}

impl PreviewError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> PreviewError {
        PreviewError {
            code,
            message: message.into(),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        }
    }

    /// This error as the one of `session`'s day loop.
    pub(crate) fn at(mut self, session: Date, in_decision: bool) -> PreviewError {
        self.session = Some(session);
        self.in_decision = in_decision;
        self
    }
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PreviewError {}

pub(super) fn io_error(error: io::Error) -> PreviewError {
    PreviewError::new(
        "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
        format!("試算の一時領域に書けません: {error}"),
    )
}

pub(super) fn engine_error(error: EngineError) -> PreviewError {
    PreviewError::new(error.code(), error.to_string())
}

/// The progress of one observation day: the valuation and fills since the previous event.
#[derive(Clone, PartialEq, Debug)]
pub struct DayEvent<'a> {
    /// 1-based and consecutive.
    pub day_index: usize,
    pub total_days: usize,
    pub observation_time: String,
    pub decision_time: String,
    pub equity: Option<&'a EquityPoint>,
    pub fills: &'a [FillRow],
}

/// One session's rows with every open read as the close: the next open's estimate of the
/// orders pending after the last decision. A row's NULL-or-absent factor is no conversion.
pub(super) struct AtClose<'q, Q>(pub(super) &'q Q);

impl<Q: Quotes> Quotes for AtClose<'_, Q> {
    fn settlement_year(&self, session: Date) -> i32 {
        self.0.settlement_year(session)
    }

    fn bar(&self, instrument: Instrument) -> Option<Bar> {
        self.0.bar(instrument).map(|bar| Bar {
            open: bar.close,
            high: bar.close,
            low: bar.close,
            close: bar.close,
        })
    }

    fn factor(&self, instrument: Instrument) -> FactorRow {
        if self.0.bar(instrument).is_some() {
            FactorRow::Null
        } else {
            FactorRow::Absent
        }
    }
}

/// The Data Plane rows of one session, looked up per instrument for the engine (the held
/// and pending instruments only).
pub(crate) struct SessionQuotes<'s, 'v> {
    /// The calendar year of the session's settlement date (two sessions later).
    settlement_year: i32,
    bars: Option<SessionBars<'s, 'v>>,
    factors: Option<(DayRows<'s, 'v>, NullableF64<'v>)>,
    /// The delisting notices of the run's instruments (in instrument order) and the session,
    /// when the run settles the holdings of delisted instruments.
    notices: Option<(&'s DelistingGate, Date)>,
    /// Whether the exchange traded nothing the whole session (known-limits K37).
    halted: bool,
}

/// The rows of one session, and the segment's open, high and close columns.
struct SessionBars<'s, 'v> {
    rows: DayRows<'s, 'v>,
    open: &'v [f64],
    high: &'v [f64],
    low: &'v [f64],
    close: &'v [f64],
    volume: NullableF64<'v>,
}

impl<'s, 'v> SessionQuotes<'s, 'v> {
    pub(crate) fn new(
        bars: &'s Selection<'v>,
        factors: &'s Selection<'v>,
        day: Date,
        settlement_year: i32,
    ) -> Self {
        SessionQuotes {
            settlement_year,
            notices: None,
            halted: false,
            bars: bars.on_day(day).map(|rows| {
                let columns = BarColumns::new(&bars.segment(rows.segment()));
                SessionBars {
                    rows,
                    open: columns.open,
                    high: columns.high,
                    low: columns.low,
                    close: columns.close,
                    volume: columns.volume,
                }
            }),
            factors: factors.on_day(day).map(|rows| {
                let columns = FactorColumns::new(&factors.segment(rows.segment()));
                (rows, columns.adjustment_factor)
            }),
        }
    }
}

impl SessionQuotes<'_, '_> {
    /// Marks the session as one the exchange stopped trading in all day ([`Quotes::market_halted`]).
    pub(crate) fn with_halt(mut self, halted: bool) -> Self {
        self.halted = halted;
        self
    }
}

impl<'s> SessionQuotes<'s, '_> {
    /// The run's delisting notices, for the settlement of a holding whose instrument is
    /// delisted (quantity-engine.md §4.6a).
    pub(crate) fn with_notices(mut self, gate: &'s DelistingGate, session: Date) -> Self {
        self.notices = Some((gate, session));
        self
    }
}

impl Quotes for SessionQuotes<'_, '_> {
    fn settlement_year(&self, _session: Date) -> i32 {
        self.settlement_year
    }

    fn market_halted(&self) -> bool {
        self.halted
    }

    fn delisting_settlement(&self, i: Instrument) -> Option<SettlementReason> {
        let (gate, session) = self.notices?;
        gate.settled(i as usize, session.0).map(|chance| {
            if chance {
                SettlementReason::NoticeUnsold
            } else {
                SettlementReason::NoNotice
            }
        })
    }

    fn volume(&self, i: Instrument) -> Option<f64> {
        let bars = self.bars.as_ref()?;
        let k = bars.rows.row(i as usize)?;
        bars.volume.get(k)
    }

    fn bar(&self, i: Instrument) -> Option<Bar> {
        let bars = self.bars.as_ref()?;
        let k = bars.rows.row(i as usize)?;
        Some(Bar {
            open: bars.open[k],
            high: bars.high[k],
            low: bars.low[k],
            close: bars.close[k],
        })
    }

    /// The rows first, then the opens, each in one tight pass, so that the reads of many
    /// instruments' rows overlap. Instrument by instrument when every day is decided cell
    /// by cell ([`decide_cell_by_cell`], which tests compare this with).
    fn opens(&self, instruments: &[Instrument], opens: &mut Vec<Option<f64>>) {
        opens.clear();
        if CELL_BY_CELL.load(Ordering::Relaxed) {
            opens.extend(instruments.iter().map(|&i| self.bar(i).map(|bar| bar.open)));
            return;
        }
        let Some(bars) = &self.bars else {
            opens.resize(instruments.len(), None);
            return;
        };
        let found: Vec<Option<usize>> = instruments
            .iter()
            .map(|&i| bars.rows.row(i as usize))
            .collect();
        opens.extend(found.into_iter().map(|k| k.map(|k| bars.open[k])));
    }

    fn factor(&self, i: Instrument) -> FactorRow {
        let Some((rows, factors)) = &self.factors else {
            return FactorRow::Absent;
        };
        match rows.row(i as usize) {
            Some(k) => match factors.get(k) {
                Some(f) => FactorRow::Value(f),
                None => FactorRow::Null,
            },
            None => FactorRow::Absent,
        }
    }
}

/// Checks a Preview request before any data is read: the definition under the explicit
/// binding (every declared parameter, nothing else), the cash and the costs, and that the
/// period has observed market days. The Service runs it to refuse a request before it
/// starts streaming; [`preview`] runs the same checks.
pub fn check(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
) -> Result<(), PreviewError> {
    prepare(view, definition, parameters, request).map(|_| ())
}

/// The first period start of a Preview of `definition` bound to `parameters` (checked as
/// [`check`] does) that needs no history before the calendar, up to the last day with
/// daily bars: the day `DSL_INSUFFICIENT_HISTORY` names, from the same grid as the
/// evaluation of the roles. `Ok(None)` when no daily bars are there or no start works.
/// The screen's 「取得済みの全期間」 starts the period there (strategy.md §1).
pub fn earliest_from(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
) -> Result<Option<Date>, PreviewError> {
    let strategy = bind(definition, parameters)?;
    let Some(coverage) = view.daily_market_coverage() else {
        return Ok(None);
    };
    let programs: Vec<&Program> = strategy.columns().iter().map(|c| c.program).collect();
    qrp_dsl::earliest_from(&programs, view, coverage.last)
        .map_err(|error| PreviewError::new(error.code, error.message))
}

fn prepare(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
) -> Result<(Strategy, Engine), PreviewError> {
    let strategy = bind(definition, parameters)?;
    let days = sessions(view, request.from, request.to);
    let Some(last) = days.last() else {
        return Err(PreviewError::new(
            "PRIMARY_POPULATION_PERIOD_EMPTY",
            "期間に観測市場日がありません",
        ));
    };
    let units = run_units(view, *last);
    let engine = engine_of(
        &strategy,
        request,
        request.initial_cash,
        request.settings,
        &units,
    )?;
    Ok((strategy, engine))
}

/// The trading units of a run whose last session is `last`, by the place of each instrument
/// among the view's instruments in id order (the run's lanes): the view's lot sizes in
/// force on that day (docs/spec/data.md §4.25). A view without lot sizes costs nothing here
/// while the build's table is empty.
fn run_units(view: &View, last: Date) -> Units {
    if view.declared(qrp_data::LOT_SIZE_RELATION).is_none()
        && qrp_data::bundled_lot_sizes().is_empty()
    {
        return Units::usual();
    }
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    Units::of(view, &ids, last)
}

/// The quantity engine of a Preview of `strategy` from `initial_cash`, whose pre-selection
/// needs the cash to buy the `settings`' minimum lots, with the run's trading `units`.
fn engine_of(
    strategy: &Strategy,
    request: &PreviewRequest,
    initial_cash: Decimal,
    settings: Settings,
    units: &Units,
) -> Result<Engine, PreviewError> {
    let engine = Engine::new(initial_cash, request.provider.costs(request.costs), UNIT)
        .map_err(engine_error)?
        .with_units(units.others().map(|(i, unit)| (i as Instrument, unit)))
        .map_err(engine_error)?
        .with_preselect_lots(settings.minimum_purchasable_lots)
        .with_snapshots(
            strategy
                .snapshots
                .iter()
                .map(|s| s.per_share)
                .chain(strategy.tracks.iter().map(|t| t.per_share))
                .collect(),
        )
        .with_allocation(request.holding.apply(strategy.allocation)?)
        .with_sizing(request.sizing)
        .with_account(request.holding.account)
        .with_volume_records(request.record_volume)
        .with_fees(request.provider.fees())
        .map_err(engine_error)?;
    // A margin account holds one position per instrument (quantity-engine.md §4.1b).
    if engine.on_margin() && engine.adds_lots() {
        return Err(engine_error(EngineError::HoldingRuleUnsupported));
    }
    Ok(engine)
}

/// `definition` compiled under the explicit binding (every declared parameter, nothing
/// else).
pub(crate) fn bind(
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
) -> Result<Strategy, PreviewError> {
    let strategy = Strategy::compile(definition, parameters).map_err(|diagnostics| {
        let first = diagnostics[0].diagnostic.clone();
        PreviewError {
            diagnostics,
            ..PreviewError::new(first.code, first.message)
        }
    })?;
    let declared: BTreeSet<&str> = strategy.parameter_names().into_iter().collect();
    let supplied: BTreeSet<&str> = parameters.iter().map(|(name, _)| *name).collect();
    if declared != supplied || supplied.len() != parameters.len() {
        return Err(PreviewError::new(
            "DSL_PARAMETER_BINDING_REQUIRED",
            binding_message(&declared, parameters),
        ));
    }
    Ok(strategy)
}

/// The parameters `definition` declares with their declared defaults, in declaration order.
pub(crate) fn declarations(
    definition: &Definition,
) -> Result<Vec<(String, ParamValue)>, PreviewError> {
    let strategy = Strategy::compile(definition, &[]).map_err(|diagnostics| {
        let first = diagnostics[0].diagnostic.clone();
        PreviewError {
            diagnostics,
            ..PreviewError::new(first.code, first.message)
        }
    })?;
    Ok(strategy
        .declared_parameters()
        .into_iter()
        .map(|(name, default)| (name.to_owned(), default))
        .collect())
}

/// The values among `values` of the parameters `definition` declares: a value of a name it
/// does not declare is left out (an operation's values outlive a version that dropped a
/// declaration); a declared name without a value stays missing and [`bind`] refuses it.
pub(crate) fn declared_values<'v>(
    definition: &Definition,
    values: &'v [(String, ParamValue)],
) -> Result<Vec<(&'v str, ParamValue)>, PreviewError> {
    let declared = declarations(definition)?;
    Ok(values
        .iter()
        .filter(|(name, _)| declared.iter().any(|(d, _)| d == name))
        .map(|(name, value)| (name.as_str(), *value))
        .collect())
}

/// The binding refusal naming the declared parameters and what is missing or given twice,
/// so a caller can correct the request from the message alone (an undeclared name is
/// refused earlier, as `DSL_UNDECLARED_PARAMETER`).
fn binding_message(declared: &BTreeSet<&str>, parameters: &[(&str, ParamValue)]) -> String {
    let names = |names: Vec<&str>| {
        names
            .iter()
            .map(|n| format!("${n}"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let supplied: BTreeSet<&str> = parameters.iter().map(|(name, _)| *name).collect();
    let mut parts = vec![format!(
        "宣言: {}",
        if declared.is_empty() {
            "なし".to_owned()
        } else {
            names(declared.iter().copied().collect())
        }
    )];
    let missing: Vec<&str> = declared.difference(&supplied).copied().collect();
    if !missing.is_empty() {
        parts.push(format!("不足: {}", names(missing)));
    }
    let mut twice: Vec<&str> = supplied
        .iter()
        .copied()
        .filter(|n| parameters.iter().filter(|(p, _)| p == n).count() > 1)
        .collect();
    twice.dedup();
    if !twice.is_empty() {
        parts.push(format!("重複: {}", names(twice)));
    }
    format!(
        "parameterは全ての宣言と一致する明示の値が必要です（{}）",
        parts.join("。")
    )
}

/// Observed market days (`HolDiv` 1 or 2) of the calendar in `from..=to`.
/// The session after `day`: the next one in the calendar, or, when the calendar does not
/// reach it yet, the next day the exchange is nominally open (a weekday other than
/// 31 December to 3 January: known-limits R17).
pub(crate) fn next_session(view: &View, day: Date) -> Date {
    or_nominal(
        sessions(view, day.next(), Date(day.0 + 31))
            .first()
            .copied(),
        day,
    )
}

/// `next`, the calendar's session after `day`, or the nominal one where it has none.
fn or_nominal(next: Option<Date>, day: Date) -> Date {
    next.unwrap_or_else(|| qrp_engine::next_nominal_session(day))
}

/// The last session of `from..=to`: the day whose trading units a run of that period counts
/// in (docs/spec/data.md §4.25). `None` for a period without a session.
pub fn last_session(view: &View, from: Date, to: Date) -> Option<Date> {
    sessions(view, from, to).last().copied()
}

pub(crate) fn sessions(view: &View, from: Date, to: Date) -> Vec<Date> {
    let mut out = Vec::new();
    for chunk in view.calendar(from, to) {
        let columns = CalendarColumns::new(&chunk);
        out.extend(
            columns
                .session_dates
                .iter()
                .zip(columns.division)
                .filter(|(_, d)| **d == 1 || **d == 2)
                .map(|(d, _)| Date(*d)),
        );
    }
    out
}

/// Runs a Preview of `definition` bound to `parameters` (an explicit value for every
/// declared parameter) and writes its result to `area` (a directory owned by this
/// Preview). `on_day` receives each day's progress as soon as the day is computed;
/// `ControlFlow::Break` stops the Preview at that day boundary
/// (`STRATEGY_PREVIEW_CANCELLED`). The returned summary is also in the area; an error
/// leaves the area without a summary.
pub fn preview(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    area: &Path,
    on_day: impl FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    preview_gated(view, definition, parameters, request, None, area, on_day)
}

/// [`preview`] with a person who chooses among the day's new BUYs (`gate`: the practice,
/// docs/spec/practice.md). Without a gate it is [`preview`] itself. When the gate has no
/// answer for a day, the Preview stops there with `PRACTICE_DECISION_PENDING`.
pub fn preview_gated(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    gate: Option<&GateHandle>,
    area: &Path,
    on_day: impl FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    struct One<F>(F);
    impl<F: FnMut(DayEvent<'_>) -> ControlFlow<()>> Progress for One<F> {
        fn day(&mut self, _: usize, event: DayEvent<'_>) -> ControlFlow<()> {
            (self.0)(event)
        }
    }
    let set = PreviewSet {
        definition,
        parameters,
        area,
    };
    preview_sets_gated(view, &[set], request, gate, &[], &mut One(on_day))
        .pop()
        .expect("one result per set")
}

/// [`preview`] on which the decisions of the days `halted` submit no BUY: a SELL is decided
/// as on any day, no Filter, Entry or Selection cell of the day is read and a pending BUY
/// is cancelled, so that a run a decision of those days would stop goes on. The days are the
/// caller's input (a daily run and a run of the whole period given the same days agree bit
/// for bit); `preview` itself stops where it always did.
pub fn preview_halted(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    halted: &[Date],
    area: &Path,
    on_day: impl FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    struct One<F>(F);
    impl<F: FnMut(DayEvent<'_>) -> ControlFlow<()>> Progress for One<F> {
        fn day(&mut self, _: usize, event: DayEvent<'_>) -> ControlFlow<()> {
            (self.0)(event)
        }
    }
    let set = PreviewSet {
        definition,
        parameters,
        area,
    };
    preview_sets_gated(view, &[set], request, None, halted, &mut One(on_day))
        .pop()
        .expect("one result per set")
}

/// One version of [`preview_versions`]: the definition (bound to its parameters) that decides
/// from the observation day `from` on, until the next version's.
#[derive(Clone, Copy, Debug)]
pub struct PreviewVersion<'a> {
    pub from: Date,
    pub definition: &'a Definition,
    pub parameters: &'a [(&'a str, ParamValue)],
}

/// [`preview_halted`] of a Strategy whose definition changes over the period: version `i`
/// decides the days from its `from` (the first version from the period's first day, whatever
/// its `from`) until the next version's, `versions` in `from` order. A day's roles come from
/// its version's programs and so does the held side of the Exit, exit1 and tracks; the held
/// positions, the orders not yet filled and the engine's state go across a switch unchanged.
/// Versions must have one structure ([`Strategy::same_structure`], else
/// `STRATEGY_VERSION_STRUCTURE_DIFFERS`); a version no day falls on is not looked at. The
/// sell reasons are the last version's texts, counted by the terms' places.
///
/// One version is [`preview_halted`] itself (the same code, so the same result bit for bit).
pub fn preview_versions(
    view: &View,
    versions: &[PreviewVersion<'_>],
    request: &PreviewRequest,
    halted: &[Date],
    area: &Path,
    mut on_day: impl FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    let Some(first) = versions.first() else {
        return Err(PreviewError::new(
            "STRATEGY_VERSIONS_EMPTY",
            "版が1つもありません",
        ));
    };
    if versions.windows(2).any(|w| w[0].from >= w[1].from) {
        return Err(PreviewError::new(
            "STRATEGY_VERSIONS_UNORDERED",
            "版の効く日が昇順に並んでいません",
        ));
    }
    let days = sessions(view, request.from, request.to);
    // The days each version decides: from the first day not before its `from`, to the next's.
    let starts: Vec<usize> = (0..versions.len())
        .map(|i| {
            if i == 0 {
                0
            } else {
                days.partition_point(|d| *d < versions[i].from)
            }
        })
        .collect();
    let used: Vec<usize> = (0..versions.len())
        .filter(|&i| starts[i] < days.len() && starts.get(i + 1).is_none_or(|n| *n > starts[i]))
        .collect();
    if let [only] = used[..] {
        let v = &versions[only];
        return preview_halted(
            view,
            v.definition,
            v.parameters,
            request,
            halted,
            area,
            on_day,
        );
    }
    if used.is_empty() {
        // No observation day: the refusal of a Preview of the first version.
        return preview_halted(
            view,
            first.definition,
            first.parameters,
            request,
            halted,
            area,
            on_day,
        );
    }
    let (mut strategies, mut engines) = (Vec::new(), Vec::new());
    for &i in &used {
        let v = &versions[i];
        let (strategy, engine) = prepare(view, v.definition, v.parameters, request)?;
        strategies.push(strategy);
        engines.push(engine);
    }
    for (n, strategy) in strategies.iter().enumerate().skip(1) {
        if let Err(difference) = strategies[0].same_structure(strategy) {
            return Err(PreviewError::new(
                "STRATEGY_VERSION_STRUCTURE_DIFFERS",
                format!(
                    "{} からの版は {} からの版と構造が違うため、切り替えて試算できません: {difference}",
                    versions[used[n]].from, versions[used[0]].from
                ),
            ));
        }
    }
    fs::create_dir_all(area).map_err(io_error)?;
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let layout = layout(view, &ids, &days);
    let cells = layout.instruments * layout.days;
    // Where each used version's days end.
    let ends: Vec<usize> = (0..used.len())
        .map(|n| used.get(n + 1).map_or(days.len(), |&next| starts[next]))
        .collect();
    let columns: Vec<_> = strategies.iter().map(Strategy::columns).collect();
    for (c, first) in columns[0].iter().enumerate() {
        let started = profile::start();
        let writer = RoleWriter::create(area, first.stem, &layout).map_err(io_error)?;
        let mut written: io::Result<()> = Ok(());
        for (n, &i) in used.iter().enumerate() {
            let (from, to) = (starts[i], ends[n]);
            let column = columns[n][c];
            let evaluation_request = Request {
                from: days[from],
                to: days[to - 1],
                targets: Targets::Instruments(ids.iter().map(|s| (*s).to_owned()).collect()),
                primary_admission: column.admission,
            };
            // The lanes number their days from the version's first.
            let evaluation = evaluate(column.program, view, &evaluation_request, |lane| {
                if written.is_ok() {
                    written = writer.lane(&LaneOutput {
                        first_day: lane.first_day + from,
                        ..lane
                    });
                }
            })
            .map_err(|e| PreviewError::new(e.code, e.message))?;
            if evaluation.sessions != days[from..to] {
                return Err(PreviewError::new(
                    "DSL_UNRESOLVED_CALENDAR",
                    format!(
                        "暦が {} まで欠けなく揃っていないため評価できません",
                        days[to - 1]
                    ),
                ));
            }
        }
        written.map_err(io_error)?;
        writer.finish(cells).map_err(io_error)?;
        profile::phase(format_args!("preview.role.{}", first.stem), started);
    }
    let last = &strategies[strategies.len() - 1];
    if last.exit_reads_position() && last.buy_exit.is_none() {
        write_not_held_exit(area, cells).map_err(io_error)?;
    }
    qualify(
        view,
        area,
        &ids,
        request.settings,
        last.restriction(),
        &days,
        &layout,
    )?;
    write_meta(area, &ids, &days, last, &layout).map_err(io_error)?;
    let held: Vec<(usize, &Strategy)> = used
        .iter()
        .zip(&strategies)
        .map(|(&i, strategy)| (starts[i], strategy))
        .collect();
    let engine = match engines.swap_remove(0) {
        engine if halted.is_empty() => engine,
        engine => engine.with_halted_buys(halted.to_vec()),
    };
    run_days(
        view,
        engine,
        request.initial_cash,
        area,
        area,
        &ids,
        &days,
        0..days.len(),
        &layout,
        last,
        &held,
        None,
        None,
        Records::Saved,
        &mut on_day,
    )
}

/// One Preview of [`preview_sets`]: a definition bound to its parameters, and the area
/// (a directory owned by this Preview) its result is written to.
#[derive(Clone, Copy, Debug)]
pub struct PreviewSet<'a> {
    pub definition: &'a Definition,
    pub parameters: &'a [(&'a str, ParamValue)],
    pub area: &'a Path,
}

/// What [`preview_sets`] reports as it runs, set by set in order.
pub trait Progress {
    /// Set `set` starts its own steps (its day loop). `Break` cancels it and every later
    /// set (`STRATEGY_PREVIEW_CANCELLED`).
    fn start(&mut self, set: usize) -> ControlFlow<()> {
        let _ = set;
        ControlFlow::Continue(())
    }

    /// One day of set `set` (as `on_day` of [`preview`]). `Break` stops the set at that
    /// day boundary and cancels every later set.
    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()>;

    /// Set `set` finished with `result` (also returned at the end). A set refused before
    /// it starts (definition, binding, period) reports only this.
    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        let _ = (set, result);
    }
}

/// Runs the Previews of several sets (a parameter sweep, or Strategies) over the same
/// request as one plan, and returns each set's result in order; each result and area is
/// the one [`preview`] gives that set alone.
///
/// The universe and the candidate qualification are built once, and the roles of every
/// set are evaluated in one pass over the instruments in which a node with the same
/// canonical form (parameters substituted by their values) is computed once: an Exit
/// without parameters, the price reads, and every node of two sets with the same values.
/// A role whose values another set already wrote is linked into the set's area instead
/// of written again. The day loops then run one set after another, each with only its
/// own role files mapped.
///
/// When the shared evaluation cannot run (a role that would be refused, a calendar that
/// does not resolve), every set is run alone instead, so that each gets the refusal it
/// would get alone.
pub fn preview_sets(
    view: &View,
    sets: &[PreviewSet<'_>],
    request: &PreviewRequest,
    progress: &mut dyn Progress,
) -> Vec<Result<Summary, PreviewError>> {
    preview_sets_gated(view, sets, request, None, &[], progress)
}

/// [`preview_sets`] whose engines have a person choosing among the day's new BUYs
/// ([`preview_gated`]).
fn preview_sets_gated(
    view: &View,
    sets: &[PreviewSet<'_>],
    request: &PreviewRequest,
    gate: Option<&GateHandle>,
    halted: &[Date],
    progress: &mut dyn Progress,
) -> Vec<Result<Summary, PreviewError>> {
    let mut results: Vec<Option<Result<Summary, PreviewError>>> = vec![None; sets.len()];
    let mut runs: Vec<(usize, Strategy, Engine)> = Vec::new();
    for (k, set) in sets.iter().enumerate() {
        schedule::checkpoint();
        match prepare(view, set.definition, set.parameters, request).and_then(|prepared| {
            fs::create_dir_all(set.area)
                .map_err(io_error)
                .map(|()| prepared)
        }) {
            Ok((strategy, engine)) => {
                let engine = match gate {
                    Some(gate) => engine.with_gate(gate.clone()),
                    None => engine,
                };
                let engine = if halted.is_empty() {
                    engine
                } else {
                    engine.with_halted_buys(halted.to_vec())
                };
                runs.push((k, strategy, engine));
            }
            Err(error) => results[k] = Some(Err(error)),
        }
    }
    let days = sessions(view, request.from, request.to);
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let mut layout = layout(view, &ids, &days);
    let shared = if runs.is_empty() {
        None
    } else {
        shared_roles(view, sets, &runs, request, &ids, &days, &mut layout)
    };
    let mut todo: Vec<Option<(Strategy, Engine)>> = (0..sets.len()).map(|_| None).collect();
    let ready = runs.len();
    for (k, strategy, engine) in runs {
        todo[k] = Some((strategy, engine));
    }
    // The day loops of the sets after the current one run ahead on the job's free rooms
    // ([`schedule::lanes`]); their events are passed on in order ([`Ahead`]).
    let lanes = match &shared {
        Some(_) if ready > 1 => schedule::lanes(ready - 1),
        _ => Vec::new(),
    };
    let board = Board {
        state: Mutex::new(BoardState {
            todo,
            ahead: (0..sets.len()).map(|_| Ahead::default()).collect(),
        }),
        changed: Condvar::new(),
        stop_from: AtomicUsize::new(usize::MAX),
    };
    let context = SetContext {
        view,
        sets,
        request,
        ids: &ids,
        days: &days,
        layout: &layout,
    };
    std::thread::scope(|scope| {
        for lane in lanes {
            let (board, context, shared) = (&board, &context, shared.as_ref());
            scope.spawn(move || {
                lane.run(|| {
                    if let Some(shared) = shared {
                        run_ahead(board, context, shared);
                    }
                });
            });
        }
        let mut cancelled = false;
        for (k, slot) in results.iter_mut().enumerate() {
            // A safe point between the sets ([`schedule::checkpoint`]).
            schedule::checkpoint();
            let result = match slot.take() {
                Some(refused) => refused,
                None => {
                    let result = if cancelled || progress.start(k).is_break() {
                        cancelled = true;
                        board.stop(k);
                        // A lane that ran ahead into this set stops; its area is the set's
                        // until `done`.
                        board.discard(k);
                        Err(PreviewError::new(
                            "STRATEGY_PREVIEW_CANCELLED",
                            "試算を開始前に中断しました",
                        ))
                    } else {
                        match board.claim(k) {
                            Some((strategy, engine)) => {
                                let mut on_day = |event: DayEvent<'_>| progress.day(k, event);
                                context.run(shared.as_ref(), k, strategy, engine, &mut on_day)
                            }
                            None => board.replay(
                                k,
                                &days,
                                shared.as_ref().map(|shared| (&context, shared)),
                                &mut |event| progress.day(k, event),
                            ),
                        }
                    };
                    if result
                        .as_ref()
                        .is_err_and(|e| e.code == "STRATEGY_PREVIEW_CANCELLED")
                    {
                        cancelled = true;
                        board.stop(k + 1);
                    }
                    result
                }
            };
            // A safe point before and after the caller's own work on the result.
            schedule::checkpoint();
            progress.done(k, &result);
            schedule::checkpoint();
            *slot = Some(result);
        }
    });
    results
        .into_iter()
        .map(|r| r.expect("every set decided"))
        .collect()
}

/// One window of [`preview_windows`]: its observation days `from..=to` (within the
/// period), its initial cash, the Settings its candidates are qualified under, the
/// allocation in place of the definition's (`None`: the definition's; checked by the
/// caller as a definition's is), and the area (a directory owned by this window) its result
/// is written to.
#[derive(Clone, Copy, Debug)]
pub struct PreviewWindow<'a> {
    pub from: Date,
    pub to: Date,
    pub initial_cash: Decimal,
    pub settings: Settings,
    pub allocation: Option<Allocation>,
    pub area: &'a Path,
    pub records: WindowRecords<'a>,
}

/// What a window leaves. The summary does not depend on it (but for the cells
/// [`WindowRecords::ValuesWithoutCells`] leaves out), and the records it writes are the ones
/// of [`WindowRecords::All`].
#[derive(Clone, Copy, Debug)]
pub enum WindowRecords<'a> {
    /// Every record of a Preview in its area.
    All,
    /// Its [`WindowValues`] alone: nothing in its area.
    Values(&'a OnceLock<WindowValues>),
    /// Its [`WindowValues`], and every record in its area.
    ValuesAndAll(&'a OnceLock<WindowValues>),
    /// As [`WindowRecords::Values`], with a summary whose `unknown_cells` are left empty: they
    /// grow with the window's days and instruments, and a caller that keeps the summaries of
    /// many windows and does not read the cells would hold them all until the last window.
    ValuesWithoutCells(&'a OnceLock<WindowValues>),
}

/// What a window that writes no curve gives of it, over its valuations.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct WindowValues {
    /// The equity at each valuation.
    pub equity: Vec<f64>,
    /// Over the valuations with a positive equity: how many, the sum of the cash over the
    /// equity, and the sum and the largest of the largest holding over the equity.
    pub positive_valuations: usize,
    pub cash_ratio_sum: f64,
    pub top_weight_sum: f64,
    pub top_weight_max: f64,
}

/// The records of a run of the day loop: a Preview's are read later (and after a restart), a
/// window's only by the run that made them, whose scratch directory goes with it.
#[derive(Clone, Copy)]
pub(super) enum Records<'a> {
    Saved,
    Window(WindowRecords<'a>),
}

impl<'a> Records<'a> {
    pub(super) fn durable(self) -> bool {
        matches!(self, Records::Saved)
    }

    pub(super) fn all(self) -> bool {
        !matches!(
            self,
            Records::Window(WindowRecords::Values(_) | WindowRecords::ValuesWithoutCells(_))
        )
    }

    /// Whether the summary lists its unknown cells.
    pub(super) fn cells(self) -> bool {
        !matches!(self, Records::Window(WindowRecords::ValuesWithoutCells(_)))
    }

    pub(super) fn values(self) -> Option<&'a OnceLock<WindowValues>> {
        match self {
            Records::Window(
                WindowRecords::Values(v)
                | WindowRecords::ValuesAndAll(v)
                | WindowRecords::ValuesWithoutCells(v),
            ) => Some(v),
            _ => None,
        }
    }
}

/// Runs the Previews of `definition` bound to `parameters` over several windows of the
/// request's period (its initial cash is not used), and returns each window's result in
/// order: the summary [`preview`] gives over the window's days from its cash and Settings,
/// with the window's records in its area (no `meta`: the area is not opened by the detail
/// views).
///
/// The roles are written once over the period into `area` (a directory owned by this run),
/// with the candidate qualification under the request's Settings; each other Settings of
/// the windows has its qualification in a directory of `area` beside links to the roles.
/// The windows' day loops read them there; the days' facts that do not depend on the
/// engine are built once per block and Settings for every window that has days in it. The day loops run one window after another on this thread and the
/// job's free lanes. `Err` when the definition, the binding, the period or the evaluation
/// is refused (as [`preview`] would refuse each window).
pub fn preview_windows(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    request: &PreviewRequest,
    area: &Path,
    windows: &[PreviewWindow<'_>],
) -> Result<Vec<Result<Summary, PreviewError>>, PreviewError> {
    let set = WindowSet {
        definition,
        parameters,
        area,
        windows,
    };
    preview_window_sets(view, &[set], request)
        .map(|mut sets| sets.pop().expect("one set"))
        .map_err(|(_, error)| error)
}

/// Each window's result of one set, in order.
pub type WindowResults = Vec<Result<Summary, PreviewError>>;

/// One set of [`preview_window_sets`]: a definition bound to its parameters, the directory
/// its roles are written to and the windows run over them.
#[derive(Clone, Copy)]
pub struct WindowSet<'a> {
    pub definition: &'a Definition,
    pub parameters: &'a [(&'a str, ParamValue)],
    pub area: &'a Path,
    pub windows: &'a [PreviewWindow<'a>],
}

/// [`preview_windows`] of several sets (a parameter grid) over the same request, with the
/// roles of every set evaluated in one pass as [`preview_sets`] does (a node with the same
/// canonical form, parameters substituted by their values, is computed once): each set's
/// results are the ones [`preview_windows`] gives it alone. `Err` names the set refused
/// first (its definition, binding, or the period); when the shared evaluation cannot run,
/// each set is evaluated alone, so that each gets the refusal it would get alone.
///
/// The roles are shared (read only) once written; each set's day loop (holdings, decisions,
/// fills) is its own, and the day loops of several sets run at once on this thread and the
/// job's free lanes, as many as [`SET_LOOP_BYTES`] of block data allows ([`set_loops`]), so
/// that the memory does not grow with the number of sets. A set's results do not depend on
/// the others', so they are the ones it gives alone.
pub fn preview_window_sets(
    view: &View,
    sets: &[WindowSet<'_>],
    request: &PreviewRequest,
) -> Result<Vec<WindowResults>, (usize, PreviewError)> {
    let mut runs = Vec::with_capacity(sets.len());
    for (k, set) in sets.iter().enumerate() {
        let (strategy, engine) =
            prepare(view, set.definition, set.parameters, request).map_err(|e| (k, e))?;
        fs::create_dir_all(set.area).map_err(|e| (k, io_error(e)))?;
        runs.push((k, strategy, engine));
    }
    let days = sessions(view, request.from, request.to);
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let mut layout = layout(view, &ids, &days);
    let shared: Vec<PreviewSet<'_>> = sets
        .iter()
        .map(|set| PreviewSet {
            definition: set.definition,
            parameters: set.parameters,
            area: set.area,
        })
        .collect();
    if shared_roles(view, &shared, &runs, request, &ids, &days, &mut layout).is_none() {
        for (k, strategy, _) in &runs {
            evaluate_alone(view, strategy, request, sets[*k].area, &ids, &days, &layout)
                .map_err(|e| (*k, e))?;
        }
    }
    // The sets' day loops run on this thread and the job's free lanes, up to the bytes their
    // blocks may take together ([`set_loops`]); a set's own windows take the lanes left.
    let width = set_loops(&runs, &layout);
    // The mapped bars of a block are the same for every set: the sets reading it share them.
    let maps = Arc::new(SharedWindows::new(layout.blocks.len()));
    let strategies: Vec<Mutex<Option<Strategy>>> = runs
        .into_iter()
        .map(|(_, strategy, _)| Mutex::new(Some(strategy)))
        .collect();
    let results: Vec<Mutex<Option<Result<WindowResults, PreviewError>>>> =
        sets.iter().map(|_| Mutex::new(None)).collect();
    // The first set refused: the sets after it are not run, as when they ran one after another.
    let refused = AtomicUsize::new(usize::MAX);
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            if k >= sets.len() || k > refused.load(Ordering::Relaxed) {
                return;
            }
            schedule::checkpoint();
            let strategy = strategies[k]
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .expect("a set is taken once");
            let set = &sets[k];
            let result = run_windows(
                view,
                strategy,
                request,
                set.area,
                set.windows,
                &ids,
                &days,
                &layout,
                &maps,
            );
            if result.is_err() {
                refused.fetch_min(k, Ordering::Relaxed);
            }
            *results[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        }
    };
    let lanes = schedule::lanes(width.min(sets.len()).saturating_sub(1));
    std::thread::scope(|scope| {
        for lane in lanes {
            let work = &work;
            scope.spawn(move || lane.run(work));
        }
        work();
    });
    let mut out = Vec::with_capacity(sets.len());
    for (k, result) in results.into_iter().enumerate() {
        match result.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(Ok(windows)) => out.push(windows),
            Some(Err(error)) => return Err((k, error)),
            None => unreachable!("a set before the first refused one is run"),
        }
    }
    Ok(out)
}

/// The bytes of block data (role cells and qualification) the day loops of the sets that run
/// at once may read together: each set reads one block of them at a time
/// ([`BlockFiles::load`]), so the sets running at once take their sum however many sets there
/// are. A set's mapped bars are not counted: they are file pages of the Data Plane, which the
/// sets read the same way.
const SET_LOOP_BYTES: usize = 128 << 20;

thread_local! {
    /// The bytes [`set_loops`] lets the day loops of the sets running at once take on this
    /// thread ([`with_set_loop_bytes`]).
    static SET_LOOPS: Cell<usize> = const { Cell::new(SET_LOOP_BYTES) };
}

/// Runs `f` with the day loops of the sets of [`preview_window_sets`] on this thread limited
/// to `bytes` of block data instead of [`SET_LOOP_BYTES`], for testing the split. The values
/// are the same.
#[doc(hidden)]
pub fn with_set_loop_bytes<R>(bytes: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            SET_LOOPS.with(|b| b.set(self.0));
        }
    }
    let _restore = Restore(SET_LOOPS.with(|b| b.replace(bytes)));
    f()
}

/// How many sets' day loops may run at once: as many as [`SET_LOOP_BYTES`] allows over the
/// largest block of the sets' role cells (at least one).
fn set_loops(runs: &[(usize, Strategy, Engine)], layout: &Layout) -> usize {
    let cells = layout.instruments
        * (0..layout.blocks.len())
            .map(|b| layout.block(b).len())
            .max()
            .unwrap_or(0);
    // Per cell: a value (8 bytes) and a reason for each column read, and a qualification byte.
    let per_set = runs
        .iter()
        .map(|(_, strategy, _)| cells * (strategy.columns().len() * 9 + 1))
        .max()
        .unwrap_or(0);
    (SET_LOOPS.with(Cell::get) / per_set.max(1)).max(1)
}

/// The bytes [`passes`] lets the states of one pass's evaluation take: what one
/// evaluation carries per instrument from one window to the next ([`lane_states`]) grows
/// with every set whose nodes differ (a parameter in a window), while the rest of the
/// evaluation does not; with the Data Plane's maps and the day loops it keeps a grid under
/// the peak RSS limit (500MB).
const PASS_STATE_BYTES: usize = 128 << 20;

thread_local! {
    /// The bytes [`passes`] lets one pass's states take on this thread
    /// ([`with_pass_state_bytes`]).
    static PASS_BYTES: Cell<usize> = const { Cell::new(PASS_STATE_BYTES) };
}

/// Runs `f` with the grids it evaluates on this thread split into passes of at most
/// `bytes` of states instead of [`PASS_STATE_BYTES`], for testing the split. The values
/// are the same.
#[doc(hidden)]
pub fn with_pass_state_bytes<R>(bytes: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            PASS_BYTES.with(|b| b.set(self.0));
        }
    }
    let _restore = Restore(PASS_BYTES.with(|b| b.replace(bytes)));
    f()
}

/// The prepared sets in consecutive groups evaluated in one pass each, every group as
/// large as [`PASS_STATE_BYTES`] allows over `lanes` instruments (a set alone always runs).
fn passes(runs: &[(usize, Strategy, Engine)], lanes: usize) -> Vec<Range<usize>> {
    let programs: Vec<&Program> = runs
        .iter()
        .flat_map(|(_, strategy, _)| strategy.columns().into_iter().map(|c| c.program))
        .collect();
    // Per run: the index of its first program.
    let mut first = Vec::with_capacity(runs.len() + 1);
    first.push(0);
    for (_, strategy, _) in runs {
        first.push(first.last().unwrap() + strategy.columns().len());
    }
    // Per run: the states its programs read (index into `states`).
    let states = lane_states(&programs);
    let mut read: Vec<Vec<usize>> = vec![Vec::new(); runs.len()];
    for (s, (_, readers)) in states.iter().enumerate() {
        for &p in readers {
            let run = first.partition_point(|&f| f <= p) - 1;
            if read[run].last() != Some(&s) {
                read[run].push(s);
            }
        }
    }
    let limit = PASS_BYTES.with(Cell::get) / STATE_CELL_BYTES / lanes.max(1);
    let mut out = Vec::new();
    let mut counted = vec![false; states.len()];
    let (mut start, mut cells) = (0, 0);
    for (r, read) in read.iter().enumerate() {
        let more: usize = read
            .iter()
            .filter(|&&s| !counted[s])
            .map(|&s| states[s].0)
            .sum();
        // A pass shares one universe, so a run of other markets or another price band starts another pass.
        let other_markets = runs[r].1.restriction() != runs[start].1.restriction()
            || runs[r].1.population_digest() != runs[start].1.population_digest();
        if r > start && (other_markets || cells + more > limit) {
            out.push(start..r);
            counted.iter_mut().for_each(|c| *c = false);
            (start, cells) = (r, read.iter().map(|&s| states[s].0).sum());
        } else {
            cells += more;
        }
        read.iter().for_each(|&s| counted[s] = true);
    }
    if start < runs.len() {
        out.push(start..runs.len());
    }
    out
}

/// The windows of one set of [`preview_window_sets`] over its roles in `area`.
#[allow(clippy::too_many_arguments)]
fn run_windows<'v>(
    view: &'v View,
    strategy: Strategy,
    request: &PreviewRequest,
    area: &Path,
    windows: &[PreviewWindow<'_>],
    ids: &[&str],
    days: &[Date],
    layout: &Layout,
    maps: &Arc<SharedWindows<'v>>,
) -> Result<Vec<Result<Summary, PreviewError>>, PreviewError> {
    // The Settings of the windows (the request's first) and the directory of each one's
    // roles and qualification.
    let mut groups = vec![request.settings];
    let group_of: Vec<usize> = windows
        .iter()
        .map(|w| match groups.iter().position(|s| *s == w.settings) {
            Some(g) => g,
            None => {
                groups.push(w.settings);
                groups.len() - 1
            }
        })
        .collect();
    let mut roles = vec![area.to_path_buf()];
    for (g, settings) in groups.iter().enumerate().skip(1) {
        schedule::checkpoint();
        let dir = area.join(format!("settings-{g}"));
        fs::create_dir_all(&dir).map_err(io_error)?;
        for entry in fs::read_dir(area).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if entry.file_type().map_err(io_error)?.is_file() && entry.file_name() != QUALIFICATION
            {
                link_or_copy(&entry.path(), &dir.join(entry.file_name())).map_err(io_error)?;
            }
        }
        qualify(
            view,
            &dir,
            ids,
            *settings,
            strategy.restriction(),
            days,
            layout,
        )?;
        roles.push(dir);
    }
    // Each window's days in the period, or why it has none.
    let spans: Vec<Result<Range<usize>, PreviewError>> = windows
        .iter()
        .map(|w| {
            let span = days.partition_point(|d| *d < w.from)..days.partition_point(|d| *d <= w.to);
            if w.from < request.from || w.to > request.to {
                Err(PreviewError::new(
                    "INVALID_RANGE",
                    format!("窓 {}〜{} が期間の外にあります", w.from, w.to),
                ))
            } else if span.is_empty() {
                Err(PreviewError::new(
                    "PRIMARY_POPULATION_PERIOD_EMPTY",
                    "期間に観測市場日がありません",
                ))
            } else {
                Ok(span)
            }
        })
        .collect();
    let mut waiting = vec![vec![0; layout.blocks.len()]; groups.len()];
    for (span, g) in spans.iter().zip(&group_of) {
        if let Ok(span) = span {
            for b in layout.blocks_of(span.clone()) {
                waiting[*g][b] += 1;
            }
        }
    }
    let facts: Vec<SharedFacts> = waiting.iter().cloned().map(SharedFacts::waiting).collect();
    let blocks: Vec<WindowBlocks<'_>> = waiting
        .into_iter()
        .map(|waiting| WindowBlocks {
            windows: Some(Arc::clone(maps)),
            ..WindowBlocks::new(waiting)
        })
        .collect();
    let results: Vec<Mutex<Option<Result<Summary, PreviewError>>>> =
        windows.iter().map(|_| Mutex::new(None)).collect();
    // One run: its windows trade in the units of the period's last session.
    let units = days
        .last()
        .map_or_else(Units::usual, |last| run_units(view, *last));
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            if k >= windows.len() {
                return;
            }
            schedule::checkpoint();
            let window = &windows[k];
            let result = spans[k].clone().and_then(|span| {
                if !matches!(
                    window.records,
                    WindowRecords::Values(_) | WindowRecords::ValuesWithoutCells(_)
                ) {
                    fs::create_dir_all(window.area).map_err(io_error)?;
                }
                let engine = engine_of(
                    &strategy,
                    request,
                    window.initial_cash,
                    window.settings,
                    &units,
                )?;
                run_days(
                    view,
                    match window.allocation {
                        Some(allocation) => engine.with_allocation(allocation),
                        None => engine,
                    },
                    window.initial_cash,
                    &roles[group_of[k]],
                    window.area,
                    ids,
                    days,
                    span,
                    layout,
                    &strategy,
                    &[],
                    Some(&facts[group_of[k]]),
                    Some(&blocks[group_of[k]]),
                    Records::Window(window.records),
                    &mut |_| ControlFlow::Continue(()),
                )
            });
            *results[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        }
    };
    let lanes = schedule::lanes(windows.len().saturating_sub(1));
    std::thread::scope(|scope| {
        for lane in lanes {
            let work = &work;
            scope.spawn(move || lane.run(work));
        }
        work();
    });
    Ok(results
        .into_iter()
        .map(|r| {
            r.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every window run")
        })
        .collect())
}

/// What every set's day loop of [`preview_sets`] reads.
struct SetContext<'a> {
    view: &'a View,
    sets: &'a [PreviewSet<'a>],
    request: &'a PreviewRequest,
    ids: &'a [&'a str],
    days: &'a [Date],
    layout: &'a Layout,
}

impl SetContext<'_> {
    /// Set `k`'s own steps: its day loop over the shared roles, or its whole Preview alone.
    fn run(
        &self,
        shared: Option<&SharedRoles>,
        k: usize,
        strategy: Strategy,
        engine: Engine,
        on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
    ) -> Result<Summary, PreviewError> {
        let (view, request, area) = (self.view, self.request, self.sets[k].area);
        let (ids, days, layout) = (self.ids, self.days, self.layout);
        match shared {
            Some(shared) => run_shared(
                view, shared, k, strategy, engine, request, area, ids, days, layout, on_day,
            ),
            None => run_alone(
                view, strategy, engine, request, area, ids, days, layout, on_day,
            ),
        }
    }
}

/// The sets of [`preview_sets`] still to run, and the sets run ahead on extra lanes.
struct Board {
    state: Mutex<BoardState>,
    changed: Condvar,
    /// The first set cancelled: a lane running a set from it on stops at its next day.
    stop_from: AtomicUsize,
}

struct BoardState {
    /// Per set: its strategy and engine until a thread takes the set.
    todo: Vec<Option<(Strategy, Engine)>>,
    ahead: Vec<Ahead>,
}

/// A set run ahead on a lane: its day events not yet passed on, then its result.
#[derive(Default)]
struct Ahead {
    events: VecDeque<OwnedDayEvent>,
    result: Option<Result<Summary, PreviewError>>,
}

/// A [`DayEvent`] kept until the caller takes it; `day` indexes the period's days.
struct OwnedDayEvent {
    day: usize,
    total_days: usize,
    observation_time: String,
    decision_time: String,
    equity: Option<EquityPoint>,
    fills: Vec<FillRow>,
}

/// How long the thread that passes events on waits before a safe point of its own.
const AHEAD_WAIT: std::time::Duration = std::time::Duration::from_millis(5);

impl Board {
    fn lock(&self) -> std::sync::MutexGuard<'_, BoardState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cancels the sets from `k` on.
    fn stop(&self, k: usize) {
        self.stop_from.fetch_min(k, Ordering::Release);
    }

    /// Takes set `k` for this thread when no lane has taken it.
    fn claim(&self, k: usize) -> Option<(Strategy, Engine)> {
        self.lock().todo[k].take()
    }

    /// Waits, with this thread's safe points, until `ready` holds for set `k`.
    fn wait_for(
        &self,
        k: usize,
        mut ready: impl FnMut(&mut Ahead) -> bool,
    ) -> std::sync::MutexGuard<'_, BoardState> {
        let mut state = self.lock();
        while !ready(&mut state.ahead[k]) {
            state = self
                .changed
                .wait_timeout(state, AHEAD_WAIT)
                .unwrap_or_else(|e| e.into_inner())
                .0;
            drop(state);
            schedule::checkpoint();
            state = self.lock();
        }
        state
    }

    /// Set `k` is cancelled before it starts: a lane that took it is waited for (it stops at
    /// its next day) and what it did is dropped.
    fn discard(&self, k: usize) {
        let mut state = self.lock();
        if state.todo[k].take().is_some() {
            return;
        }
        drop(state);
        state = self.wait_for(k, |ahead| ahead.result.is_some());
        state.ahead[k] = Ahead::default();
    }

    /// Passes on set `k`'s events as a lane makes them, then returns its result; `Break`
    /// from `on_day` cancels the set at that day as if it had run here. While set `k` has
    /// no event to pass on, this thread runs the first set no thread has taken as a lane
    /// would ([`run_ahead`]), passing on set `k`'s events after each of its days.
    fn replay(
        &self,
        k: usize,
        days: &[Date],
        help: Option<(&SetContext<'_>, &SharedRoles)>,
        on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
    ) -> Result<Summary, PreviewError> {
        // The day at which `on_day` returned `Break`.
        let mut broken: Option<usize> = None;
        // Passes on the events set `k` has now; false after a `Break`.
        let mut pass = |board: &Board, broken: &mut Option<usize>| -> bool {
            loop {
                let Some(event) = board.lock().ahead[k].events.pop_front() else {
                    return true;
                };
                let flow = on_day(DayEvent {
                    day_index: event.day + 1,
                    total_days: event.total_days,
                    observation_time: event.observation_time,
                    decision_time: event.decision_time,
                    equity: event.equity.as_ref(),
                    fills: &event.fills,
                });
                if flow.is_break() {
                    board.stop(k);
                    *broken = Some(event.day);
                    return false;
                }
            }
        };
        loop {
            if !pass(self, &mut broken) {
                break;
            }
            let mut state = self.lock();
            if let Some(result) = state.ahead[k].result.take() {
                if state.ahead[k].events.is_empty() {
                    return result;
                }
                state.ahead[k].result = Some(result);
                continue;
            }
            let next = help.and_then(|_| self.untaken(&mut state));
            drop(state);
            match (next, help) {
                (Some((m, strategy, engine)), Some((context, shared))) => {
                    run_set_ahead(self, context, shared, m, strategy, engine, &mut || {
                        if broken.is_none() {
                            pass(self, &mut broken);
                        }
                    });
                    if broken.is_some() {
                        break;
                    }
                }
                _ => {
                    drop(self.wait_for(k, |ahead| {
                        !ahead.events.is_empty() || ahead.result.is_some()
                    }));
                }
            }
        }
        let day = broken.expect("left the loop on a Break");
        let mut state = self.wait_for(k, |ahead| ahead.result.is_some());
        state.ahead[k] = Ahead::default();
        Err(cancelled_at(days[day]))
    }

    /// Takes the first set no thread has taken, before the first set cancelled.
    fn untaken(&self, state: &mut BoardState) -> Option<(usize, Strategy, Engine)> {
        let stop_from = self.stop_from.load(Ordering::Acquire);
        let k = (0..stop_from.min(state.todo.len())).find(|k| state.todo[*k].is_some())?;
        let (strategy, engine) = state.todo[k].take().expect("found");
        Some((k, strategy, engine))
    }
}

/// An extra lane's work: the first set no thread has taken, then the next, until none is
/// left. Its events and result wait in the board for the thread that passes them on.
fn run_ahead(board: &Board, context: &SetContext<'_>, shared: &SharedRoles) {
    loop {
        // The board is unlocked before the set runs.
        let taken = board.untaken(&mut board.lock());
        let Some((k, strategy, engine)) = taken else {
            return;
        };
        run_set_ahead(board, context, shared, k, strategy, engine, &mut || {});
    }
}

/// Runs set `k` for the thread that passes events on, keeping its events and result in
/// the board; `after_day` runs after each of its days.
fn run_set_ahead(
    board: &Board,
    context: &SetContext<'_>,
    shared: &SharedRoles,
    k: usize,
    strategy: Strategy,
    engine: Engine,
    after_day: &mut dyn FnMut(),
) {
    let mut on_day = |event: DayEvent<'_>| {
        board.lock().ahead[k].events.push_back(OwnedDayEvent {
            day: event.day_index - 1,
            total_days: event.total_days,
            observation_time: event.observation_time,
            decision_time: event.decision_time,
            equity: event.equity.cloned(),
            fills: event.fills.to_vec(),
        });
        board.changed.notify_all();
        after_day();
        if board.stop_from.load(Ordering::Acquire) <= k {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let result = context.run(Some(shared), k, strategy, engine, &mut on_day);
    board.lock().ahead[k].result = Some(result);
    board.changed.notify_all();
}

/// The error of a Preview cancelled at the boundary of `session`.
pub(crate) fn cancelled_at(session: Date) -> PreviewError {
    PreviewError::new(
        "STRATEGY_PREVIEW_CANCELLED",
        format!("試算を {session} の日の境界で中断しました"),
    )
}

/// The roles of every prepared set, evaluated once (`preview_sets`); the candidate
/// qualification they share is in the first set's area and linked into the others'.
struct SharedRoles {
    /// Per set index: the day facts it shares with the other sets of its Exit (one Exit
    /// file, linked), when there are such sets.
    facts: Vec<Option<Arc<SharedFacts>>>,
}

/// The blocks of the per-cell files ([`Layout`]) until an evaluation gives its own: the
/// period's days split by the month windows of the view's budget. The first evaluation of
/// the roles replaces them with its windows ([`evaluate_shared`]): the evaluator's windows
/// split its grid (from before the period) and may split the period elsewhere, and a
/// window shorter than its block is written lane by lane (a write and a seek per lane).
fn layout(view: &View, ids: &[&str], days: &[Date]) -> Layout {
    let session_days: Vec<i32> = days.iter().map(|d| d.0).collect();
    let months = view.window_months(view.instrument_ids().count());
    Layout {
        instruments: ids.len(),
        days: days.len(),
        blocks: month_windows(&session_days, months)
            .into_iter()
            .map(|block| block.start)
            .collect(),
    }
}

pub(crate) fn data_error(error: qrp_data::Error) -> PreviewError {
    PreviewError::new(
        "DATA_PLANE_UNAVAILABLE",
        format!("Data Planeのファイルを読めません: {error}"),
    )
}

/// Evaluates every prepared set's roles into the sets' areas and writes the candidate
/// qualification: in one plan per pass ([`passes`]), so that the states the evaluation
/// carries stay bounded however many sets there are. `None` when any step fails; the sets
/// then run alone.
fn shared_roles(
    view: &View,
    sets: &[PreviewSet<'_>],
    runs: &[(usize, Strategy, Engine)],
    request: &PreviewRequest,
    ids: &[&str],
    days: &[Date],
    layout: &mut Layout,
) -> Option<SharedRoles> {
    let passes = passes(runs, ids.len());
    if profile::enabled() {
        profile::emit(
            "preview.passes",
            std::time::Duration::ZERO,
            passes.len() as u64,
        );
    }
    let mut shared = Some(SharedRoles {
        facts: vec![None; sets.len()],
    });
    for (p, pass) in passes.into_iter().enumerate() {
        let Some(all) = shared.as_mut() else { break };
        // The first pass lays the files out in its evaluation's windows; the later passes
        // (and the sets evaluated alone after a failure) write into the same layout.
        match evaluate_shared(view, sets, &runs[pass], request, ids, days, layout, p == 0) {
            // A pass's day facts are shared by its sets of one Exit.
            Some(one) => {
                for (all, one) in all.facts.iter_mut().zip(one.facts) {
                    if one.is_some() {
                        *all = one;
                    }
                }
            }
            None => shared = None,
        }
    }
    if shared.is_none() {
        // Column files of a failed attempt are removed so that each set writes its own.
        for (k, strategy, _) in runs {
            let mut stems: Vec<&str> = strategy.columns().iter().map(|c| c.stem).collect();
            stems.push(Role::Exit.code());
            for stem in stems {
                for ext in ["values", "reasons"] {
                    let _ = fs::remove_file(sets[*k].area.join(format!("{stem}.{ext}")));
                }
            }
            let _ = fs::remove_file(sets[*k].area.join(QUALIFICATION));
        }
    }
    shared
}

/// Writes the candidate qualification (the universe with the buying rules 3 and 8,
/// applied here only; user decision 2026-10-21) block by block, as the evaluation's
/// windows give their universe.
struct Candidates<'a> {
    out: BufWriter<File>,
    ids: &'a [&'a str],
    /// Per lane (`ids`): its row in the universe (the view's order).
    rows: Vec<usize>,
    view_ids: Vec<&'a str>,
    settings: Settings,
    /// The trading unit of each of `ids` (rule 8).
    units: Units,
    /// The market divisions of the Strategy's primary (the universe is restricted to them).
    restriction: Restriction,
    /// The first day of each block written.
    blocks: Vec<usize>,
    /// The delisting notices of `ids`: an instrument they ban is not a candidate from the
    /// decision day its notice is usable on.
    gate: DelistingGate,
    time: std::time::Duration,
}

impl<'a> Candidates<'a> {
    fn create(
        view: &'a View,
        area: &Path,
        ids: &'a [&'a str],
        settings: Settings,
        restriction: Restriction,
        last: Date,
    ) -> io::Result<Self> {
        let view_ids: Vec<&str> = view.instrument_ids().collect();
        let index: HashMap<&str, usize> = view_ids
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, i))
            .collect();
        Ok(Candidates {
            out: BufWriter::new(File::create(area.join(QUALIFICATION))?),
            ids,
            rows: ids.iter().map(|id| index[id]).collect(),
            view_ids,
            settings,
            units: Units::of(view, ids, last),
            restriction,
            blocks: Vec::new(),
            gate: DelistingGate::new(view, ids),
            time: std::time::Duration::ZERO,
        })
    }

    /// Appends the block of output days `sessions` (the block's first day is output day
    /// `first_day`), read from `window`. `universe` holds the days (the evaluation's
    /// universe of the window); without it, it is built here. `None` when the calendar does
    /// not resolve.
    fn block(
        &mut self,
        window: &Window<'_>,
        first_day: usize,
        sessions: &[i32],
        universe: Option<&Universe>,
    ) -> Option<io::Result<()>> {
        let started = std::time::Instant::now();
        let built;
        let universe = match universe {
            Some(universe) => universe,
            None => {
                built =
                    Universe::build(window, &self.view_ids, sessions.to_vec(), self.restriction);
                &built
            }
        };
        let (first, last) = (Date(sessions[0]), Date(sessions[sessions.len() - 1]));
        let market = window.daily_market(self.ids, first, last);
        let reasons = candidate_matrix(
            universe,
            &self.rows,
            sessions,
            &market,
            &self.settings,
            &self.units,
            &self.gate,
        )?;
        let bytes: Vec<u8> = reasons.into_iter().map(qualification_byte).collect();
        self.blocks.push(first_day);
        self.time += started.elapsed();
        Some(self.out.write_all(&bytes))
    }

    fn finish(mut self) -> io::Result<Vec<usize>> {
        self.out.flush()?;
        if profile::enabled() {
            profile::emit("preview.qualification", self.time, self.blocks.len() as u64);
        }
        Ok(self.blocks)
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_shared(
    view: &View,
    sets: &[PreviewSet<'_>],
    runs: &[(usize, Strategy, Engine)],
    request: &PreviewRequest,
    ids: &[&str],
    days: &[Date],
    layout: &mut Layout,
    adopt: bool,
) -> Option<SharedRoles> {
    let (first, last) = (*days.first()?, *days.last()?);
    let started = profile::start();
    // The sets of one Preview are one definition's: one market restriction.
    let restriction = runs.first()?.1.restriction();
    let mut roots: Vec<Root<'_>> = Vec::new();
    // Per root: the set index and the column's file stem.
    let mut owners: Vec<(usize, &str)> = Vec::new();
    for (k, strategy, _) in runs {
        for column in strategy.columns() {
            roots.push(Root {
                program: column.program,
                primary_admission: column.admission,
            });
            owners.push((*k, column.stem));
        }
    }
    let evaluation_request = Request {
        from: first,
        to: last,
        targets: Targets::Instruments(ids.iter().map(|s| (*s).to_owned()).collect()),
        primary_admission: true,
    };
    // The layout of the files: with `adopt`, the evaluation's windows (so that each window
    // writes whole blocks, one write per chunk of lanes), which it gives before any lane;
    // else `layout`. Writers are created then for every root; those of roots whose values
    // another root writes are removed after the evaluation.
    let chosen: OnceLock<Layout> = OnceLock::new();
    let writers: OnceLock<Option<Vec<Option<RoleWriter>>>> = OnceLock::new();
    let mut on_blocks = |blocks: &[usize]| {
        let chosen = chosen.get_or_init(|| match blocks.first() {
            Some(0) if adopt => Layout {
                blocks: blocks.to_vec(),
                ..layout.clone()
            },
            _ => layout.clone(),
        });
        writers.get_or_init(|| {
            owners
                .iter()
                .map(|(k, stem)| {
                    RoleWriter::create(sets[*k].area, stem, chosen)
                        .ok()
                        .map(Some)
                })
                .collect()
        });
    };
    // The qualification is written once, into the first set's area.
    let first_area = sets[runs[0].0].area;
    let mut candidates = Candidates::create(
        view,
        first_area,
        ids,
        request.settings,
        restriction,
        *days.last()?,
    )
    .ok()?;
    // The first error of a write, from any thread.
    let failed: Mutex<Option<io::Error>> = Mutex::new(None);
    let fail = |error: io::Error| {
        failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(error);
    };
    let mut qualified: Option<io::Result<()>> = Some(Ok(()));
    // The qualification is written as the windows come while each window is a block of the
    // layout (always when the layout is the evaluation's own); otherwise (a later pass whose
    // windows split the period elsewhere, see [`Layout`]) it is written block by block after
    // the evaluation.
    let mut aligned = true;
    let mut next_block = 0;
    let writer = |k: usize| {
        writers
            .get()
            .and_then(Option::as_ref)
            .and_then(|w| w[k].as_ref())
    };
    let (evaluation, same_as) = evaluate_many_unordered_in_blocks(
        &roots,
        view,
        &evaluation_request,
        |k, lane| match writer(k) {
            Some(writer) => {
                if let Err(error) = writer.lane(&lane) {
                    fail(error);
                }
            }
            None => fail(io::Error::other("no writer for the lane")),
        },
        &|k, chunk| match writer(k) {
            Some(writer) => {
                if let Err(error) = writer.chunk(&chunk) {
                    fail(error);
                }
            }
            None => fail(io::Error::other("no writer for the chunk")),
        },
        &mut on_blocks,
        |window| {
            let Some(layout) = chosen.get() else {
                aligned = false;
                return;
            };
            aligned &= next_block < layout.blocks.len()
                && layout.block(next_block)
                    == (window.first_day..window.first_day + window.sessions.len());
            next_block += 1;
            if aligned && let Some(Ok(())) = qualified {
                qualified = candidates.block(
                    window.window,
                    window.first_day,
                    window.sessions,
                    window.universe,
                );
            }
        },
    )
    .ok()?;
    if failed
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
    {
        return None;
    }
    // `None` when the calendar does not resolve.
    let resolved = qualified?.is_ok();
    schedule::checkpoint();
    let blocks = candidates.finish().ok()?;
    let writers = writers.into_inner().flatten()?;
    *layout = chosen.into_inner()?;
    let layout: &Layout = layout;
    let cells = layout.instruments * layout.days;
    if !resolved || evaluation.sessions != days {
        return None;
    }
    if !aligned {
        qualify(
            view,
            first_area,
            ids,
            request.settings,
            restriction,
            days,
            layout,
        )
        .ok()?;
    } else if blocks != layout.blocks {
        return None;
    }
    for (k, writer) in writers.into_iter().enumerate() {
        schedule::checkpoint();
        let writer = writer.expect("created");
        if same_as[k] == k {
            writer.finish(cells).ok()?;
        } else {
            writer.discard().ok()?;
            let ((from, from_stem), (to, to_stem)) = (owners[same_as[k]], owners[k]);
            let (from, to) = (sets[from].area, sets[to].area);
            for ext in ["values", "reasons"] {
                link_or_copy(
                    &from.join(format!("{from_stem}.{ext}")),
                    &to.join(format!("{to_stem}.{ext}")),
                )
                .ok()?;
            }
        }
    }
    for (k, _, _) in &runs[1..] {
        link_or_copy(
            &first_area.join(QUALIFICATION),
            &sets[*k].area.join(QUALIFICATION),
        )
        .ok()?;
    }
    // The Exits that read the held position share one file of known false cells.
    let mut positional: Option<&Path> = None;
    for (k, strategy, _) in runs {
        if strategy.exit_reads_position() && strategy.buy_exit.is_none() {
            let area = sets[*k].area;
            match positional {
                None => {
                    write_not_held_exit(area, cells).ok()?;
                    positional = Some(area);
                }
                Some(from) => {
                    for ext in ["values", "reasons"] {
                        let name = format!("{}.{ext}", Role::Exit.code());
                        link_or_copy(&from.join(&name), &area.join(&name)).ok()?;
                    }
                }
            }
        }
    }
    profile::phase("preview.roles", started);
    // The sets by their Exit file: one file (linked) holds one Exit's cells.
    let mut by_exit: BTreeMap<(u64, u64), Vec<usize>> = BTreeMap::new();
    for (k, _, _) in runs {
        let exit = qrp_data::fsys::file_identity(
            &sets[*k].area.join(format!("{}.values", Role::Exit.code())),
        )
        .ok()?;
        by_exit.entry(exit).or_default().push(*k);
    }
    let mut facts = vec![None; sets.len()];
    for group in by_exit.values().filter(|group| group.len() > 1) {
        let shared = Arc::new(SharedFacts::new(layout.blocks.len(), group.len()));
        for k in group {
            facts[*k] = Some(Arc::clone(&shared));
        }
    }
    Some(SharedRoles { facts })
}

/// The Exit file of a Strategy that has an `exit_held` and no `exit`: every cell known false.
/// Such an Exit is computed in the day loop for the held instruments only; there is no Exit of
/// the market, so none keeps an instrument that is not held from being bought (strategy.md
/// §4.5). With an `exit` its file holds the Exit of the market instead. The files are sparse.
fn write_not_held_exit(area: &Path, cells: usize) -> io::Result<()> {
    for (ext, size) in [("values", 8), ("reasons", 1)] {
        let file = File::create(area.join(format!("{}.{ext}", Role::Exit.code())))?;
        file.set_len((cells * size) as u64)?;
    }
    Ok(())
}

/// A hard link of `from` at `to` (the files are not modified once written), or a copy
/// where links are not supported.
fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    let _ = fs::remove_file(to);
    fs::hard_link(from, to).or_else(|_| fs::copy(from, to).map(|_| ()))
}

/// Set `k`'s day loop over the roles and qualification of [`shared_roles`].
#[allow(clippy::too_many_arguments)]
fn run_shared(
    view: &View,
    shared: &SharedRoles,
    k: usize,
    strategy: Strategy,
    engine: Engine,
    request: &PreviewRequest,
    area: &Path,
    ids: &[&str],
    days: &[Date],
    layout: &Layout,
    on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    let started = profile::start();
    write_meta(area, ids, days, &strategy, layout).map_err(io_error)?;
    profile::phase("preview.meta", started);
    schedule::checkpoint();
    run_days(
        view,
        engine,
        request.initial_cash,
        area,
        area,
        ids,
        days,
        0..days.len(),
        layout,
        &strategy,
        &[],
        shared.facts[k].as_deref(),
        None,
        Records::Saved,
        on_day,
    )
}

/// Writes the candidate qualification of the period block by block ([`Layout`]), each
/// block from its own window of the Data Plane.
fn qualify(
    view: &View,
    area: &Path,
    ids: &[&str],
    settings: Settings,
    restriction: Restriction,
    days: &[Date],
    layout: &Layout,
) -> Result<(), PreviewError> {
    let last = days[days.len() - 1];
    let mut candidates =
        Candidates::create(view, area, ids, settings, restriction, last).map_err(io_error)?;
    let session_days: Vec<i32> = days.iter().map(|d| d.0).collect();
    for b in 0..layout.blocks.len() {
        let block = layout.block(b);
        let window = view
            .window(
                days[block.start],
                days[block.end - 1],
                Relations {
                    daily_market: true,
                    classification: true,
                    ..Relations::default()
                },
            )
            .map_err(data_error)?;
        candidates
            .block(&window, block.start, &session_days[block], None)
            .ok_or_else(|| {
                PreviewError::new(
                    "DSL_UNRESOLVED_CALENDAR",
                    format!("暦が {last} まで欠けなく揃っていないため評価できません"),
                )
            })?
            .map_err(io_error)?;
    }
    candidates.finish().map_err(io_error)?;
    Ok(())
}

/// One set's whole Preview without sharing: its own roles (each evaluated alone) and
/// qualification.
#[allow(clippy::too_many_arguments)]
fn run_alone(
    view: &View,
    strategy: Strategy,
    engine: Engine,
    request: &PreviewRequest,
    area: &Path,
    ids: &[&str],
    days: &[Date],
    layout: &Layout,
    on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    evaluate_alone(view, &strategy, request, area, ids, days, layout)?;
    write_meta(area, ids, days, &strategy, layout).map_err(io_error)?;
    run_days(
        view,
        engine,
        request.initial_cash,
        area,
        area,
        ids,
        days,
        0..days.len(),
        layout,
        &strategy,
        &[],
        None,
        None,
        Records::Saved,
        on_day,
    )
}

/// The role files and the candidate qualification of one set over the period, each role
/// evaluated alone.
fn evaluate_alone(
    view: &View,
    strategy: &Strategy,
    request: &PreviewRequest,
    area: &Path,
    ids: &[&str],
    days: &[Date],
    layout: &Layout,
) -> Result<(), PreviewError> {
    let (first, last) = (days[0], days[days.len() - 1]);
    let cells = layout.instruments * layout.days;
    for column in strategy.columns() {
        let evaluation_request = Request {
            from: first,
            to: last,
            targets: Targets::Instruments(ids.iter().map(|s| (*s).to_owned()).collect()),
            primary_admission: column.admission,
        };
        let started = profile::start();
        let writer = RoleWriter::create(area, column.stem, layout).map_err(io_error)?;
        let mut written: io::Result<()> = Ok(());
        let evaluation = evaluate(column.program, view, &evaluation_request, |lane| {
            if written.is_ok() {
                written = writer.lane(&lane);
            }
        })
        .map_err(|e| PreviewError::new(e.code, e.message))?;
        if evaluation.sessions != days {
            return Err(PreviewError::new(
                "DSL_UNRESOLVED_CALENDAR",
                format!("暦が {last} まで欠けなく揃っていないため評価できません"),
            ));
        }
        written.map_err(io_error)?;
        writer.finish(cells).map_err(io_error)?;
        profile::phase(format_args!("preview.role.{}", column.stem), started);
    }
    if strategy.exit_reads_position() && strategy.buy_exit.is_none() {
        write_not_held_exit(area, cells).map_err(io_error)?;
    }

    qualify(
        view,
        area,
        ids,
        request.settings,
        strategy.restriction(),
        days,
        layout,
    )
}

/// The lane order, the period's days and the blocks of the per-cell files, for the
/// decisions table read back from the area.
fn write_meta(
    area: &Path,
    ids: &[&str],
    days: &[Date],
    strategy: &Strategy,
    layout: &Layout,
) -> io::Result<()> {
    let meta = Meta {
        instruments: ids.iter().map(|s| (*s).to_owned()).collect(),
        sessions: days.iter().map(Date::to_string).collect(),
        has_filter: strategy.filter.is_some(),
        has_selection: strategy.selection.is_some(),
        blocks: layout.blocks.clone(),
        exit_positional: strategy.exit_reads_position(),
        exit_market: strategy.buy_exit.is_some(),
        has_exit1: strategy.exit1.is_some(),
        exit_terms: strategy
            .exit_layer
            .as_ref()
            .map(Layer::term_texts)
            .unwrap_or_default(),
    };
    fs::write(
        area.join(META),
        serde_json::to_vec(&meta).map_err(io::Error::other)?,
    )
}

pub(crate) fn f64_of(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod next_session_tests {
    use super::*;

    /// Past the calendar's end the next session is a weekday other than 31 December to
    /// 3 January (R17): the year's last session is followed by January's first weekday after
    /// the 3rd, not by 31 December.
    #[test]
    fn the_session_after_the_calendars_end_is_not_in_the_year_end_days() {
        let day = |text: &str| Date::parse(text).unwrap();
        // 2026-12-30 is a Wednesday, 2027-01-04 a Monday.
        assert_eq!(or_nominal(None, day("2026-12-30")), day("2027-01-04"));
        assert_eq!(or_nominal(None, day("2026-12-29")), day("2026-12-30"));
        // A Friday is followed by the Monday.
        assert_eq!(or_nominal(None, day("2026-12-04")), day("2026-12-07"));
        // The calendar's own session wins where it has one.
        let known = Some(day("2026-12-31"));
        assert_eq!(or_nominal(known, day("2026-12-30")), day("2026-12-31"));
    }
}
