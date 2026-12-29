//! The record streams and running totals of one Preview (strategy.md §3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use qrp_data::{Date, DelistingGate, View};
use qrp_dsl::Reason;
use qrp_engine::{
    Decimal, Direction, Engine, Instrument, Moment, OrderFact, Quotes, Settlement, Status,
    Submission,
};

use crate::area::{
    ADJUSTMENTS, AdjustmentRow, CONTRIBUTIONS, Contribution, Counts, DecisionCounts, EQUITY,
    EquityPoint, FILLS, FillRow, HOLDINGS, HoldingRow, InstrumentContribution, ORDERS,
    OUTCOME_CODES, OpenHolding, OpenOrder, OrderCounts, OrderRow, QUALIFICATIONS, ResultSummary,
    SETTLEMENT_UNKNOWN, SUMMARY, SellReason, SettlementRow, Stream, Summary, TradeDate,
    TradeTotals, UNQUOTED_DELISTED, UNQUOTED_MISSING, UNQUOTED_SOURCE_NULL, UnknownCell,
    UnquotedHolding, VOLUME_LIMITS,
};
use crate::definition::{Role, Strategy};
use crate::facts::OutcomeCounts;
use crate::periods::Periods;
use crate::preview::{AtClose, PreviewError, Records, WindowValues, engine_error, io_error};

/// The `sell_reasons` entry of the SELLs a delisting notice caused (`EXIT_DELISTING`).
const DELISTING_SELL_REASON: &str = "delisting";
/// The `sell_reasons` entries of a margin account's own closes (`EXIT_MARGIN_CALL`,
/// `EXIT_MARGIN_TERM`); only a run on margin has them.
const MARGIN_CALL_SELL_REASON: &str = "margin_call";
const MARGIN_TERM_SELL_REASON: &str = "margin_term";

/// The record streams and running totals of one Preview.
pub(super) struct Report<'a> {
    ids: &'a [&'a str],
    orders: Stream,
    fills: Stream,
    pub(super) adjustments: Stream,
    pub(super) volume_limits: Stream,
    equity: Stream,
    holdings: Stream,
    contributions: Stream,
    /// A window's values, when it writes no curve.
    pub(super) values: Option<WindowValues>,
    write_summary: bool,
    initial_cash: f64,
    /// The tax withheld by the fills so far (negative: refunded).
    pub(super) taxes_paid: f64,
    previous: BTreeMap<Instrument, (f64, f64)>,
    previous_equity: f64,
    previous_cash: f64,
    /// Signed cash flow and cost per instrument since the previous valuation.
    pub(super) interval: BTreeMap<Instrument, (f64, f64)>,
    periods: Periods,
    pub(super) last: Option<EquityPoint>,
    counts: Counts,
    /// Decision rows by outcome byte (index 0 = no row) and NOT_QUALIFIED rows by
    /// qualification byte; the signals' fates (`decisions.outcomes` / `not_qualified` are
    /// filled at the end).
    pub(super) outcomes: OutcomeCounts,
    not_qualified: [u64; QUALIFICATIONS.len()],
    pub(super) decisions: DecisionCounts,
    trade_dates: Vec<TradeDate>,
    /// Per instrument: first and last observation, days, and on the last day it had no
    /// price row the shares and their mark, and the equity of the last valuation before it
    /// (the value and its share are worked out once, in `finish`).
    unquoted: BTreeMap<Instrument, (Date, Date, u64, u64, Decimal, f64)>,
    /// The role cells the decisions could not use ([`UnknownCell`]): instrument, day, role,
    /// reason; in day order, then instrument order, then role order.
    pub(super) unknown_cells: Vec<(Instrument, Date, Role, Reason)>,
    /// Whether the cells are kept for the summary ([`Records::cells`]).
    pub(super) keeps_cells: bool,
    /// The share conversions that left a fraction of a share, paid in cash.
    pub(super) fractional: Vec<AdjustmentRow>,
    /// The holdings of delisted instruments cashed in at the latest known close.
    settlements: Vec<SettlementRow>,
    /// The last decision's pending signals and their estimate ([`OpenOrder`]).
    open_orders: Vec<OpenOrder>,
    /// [`Summary::sell_reasons`]: per reason (the Exit's, then the exit1's when there is
    /// one, then the delisting's), and per held instrument what its trade's BUYs and SELLs
    /// came to.
    sell_reasons: Vec<SellReason>,
    exit1_reason: Option<usize>,
    /// The margin call's entry of `sell_reasons` (the term's is the next); a run on margin.
    margin_reasons: Option<usize>,
    /// The delisting's entry of `sell_reasons` (the last, in every Preview: the windows of
    /// one run line up by position).
    delisting_reason: usize,
    trades: HashMap<Instrument, Lot>,
    /// [`Summary::trades`] so far.
    closed: TradeTotals,
}

/// One lot's trade so far: what its BUYs cost, what its SELLs brought (both after costs and tax),
/// the shares held and the session of the first BUY.
struct Lot {
    bought: f64,
    sold: f64,
    held: i64,
    opened: Date,
}

impl<'a> Report<'a> {
    pub(super) fn create(
        dir: &Path,
        ids: &'a [&'a str],
        initial_cash: f64,
        strategy: &Strategy,
        records: Records<'_>,
        volume_records: bool,
        margin: bool,
    ) -> io::Result<Report<'a>> {
        let kept = |keep: bool, name: &str| {
            if keep {
                Stream::create(dir, name)
            } else {
                Ok(Stream::off())
            }
        };
        let mut reasons: Vec<&str> = match &strategy.exit_layer {
            Some(layer) => layer.term_texts_ref().collect(),
            None => vec!["exit"],
        };
        if reasons.is_empty() {
            reasons.push("exit");
        }
        // One reason per stage, side by side (`exit1`, then `exit2`… when the Exit has them).
        let exit1_reason = strategy.exit1.is_some().then(|| {
            let first = reasons.len();
            reasons.push("exit1");
            for later in ["exit2", "exit3", "exit4"]
                .into_iter()
                .take(usize::from(strategy.allocation.exit_stages.max(1)) - 1)
            {
                reasons.push(later);
            }
            first
        });
        // A margin account's own closes (the delisting's entry stays the last).
        let margin_reasons = margin.then(|| {
            reasons.push(MARGIN_CALL_SELL_REASON);
            reasons.push(MARGIN_TERM_SELL_REASON);
            reasons.len() - 2
        });
        reasons.push(DELISTING_SELL_REASON);
        let delisting_reason = reasons.len() - 1;
        Ok(Report {
            ids,
            orders: kept(records.all(), ORDERS)?,
            fills: kept(records.all(), FILLS)?,
            adjustments: kept(records.all(), ADJUSTMENTS)?,
            volume_limits: kept(records.all() && volume_records, VOLUME_LIMITS)?,
            equity: kept(records.all(), EQUITY)?,
            holdings: kept(records.all(), HOLDINGS)?,
            contributions: kept(records.all(), CONTRIBUTIONS)?,
            values: records.values().map(|_| WindowValues::default()),
            write_summary: records.all(),
            keeps_cells: records.cells(),
            initial_cash,
            taxes_paid: 0.0,
            previous: BTreeMap::new(),
            previous_equity: initial_cash,
            previous_cash: initial_cash,
            interval: BTreeMap::new(),
            periods: Periods::new(initial_cash),
            last: None,
            counts: Counts {
                fills: 0,
                orders: OrderCounts {
                    filled: 0,
                    rejected: 0,
                    unfilled: 0,
                    cancelled: 0,
                },
            },
            outcomes: OutcomeCounts::new(),
            not_qualified: [0; QUALIFICATIONS.len()],
            decisions: DecisionCounts::default(),
            trade_dates: Vec::new(),
            unquoted: BTreeMap::new(),
            unknown_cells: Vec::new(),
            fractional: Vec::new(),
            settlements: Vec::new(),
            open_orders: Vec::new(),
            sell_reasons: reasons
                .into_iter()
                .map(|reason| SellReason {
                    reason: reason.to_owned(),
                    sells: 0,
                    trades: 0,
                    wins: 0,
                    trade_return_sum: 0.0,
                })
                .collect(),
            exit1_reason,
            delisting_reason,
            margin_reasons,
            trades: HashMap::new(),
            closed: TradeTotals::default(),
        })
    }

    /// The signals pending after the last decision, with what the next open would do were
    /// it the session's close (the engine's own open on a copy; the run is unchanged).
    pub(super) fn open_orders(
        &mut self,
        next_session: Date,
        engine: &Engine,
        quotes: &impl Quotes,
    ) -> Result<(), PreviewError> {
        let estimate = engine
            .estimate_open(next_session, &AtClose(quotes))
            .map_err(engine_error)?;
        self.open_orders = engine
            .open_signals()
            .into_iter()
            .map(|signal| {
                // A SELL of a run that adds lots is one order per lot sold, numbered from the
                // signal's id up (the engine's `sell_lots`): the estimate is all of them, the
                // shares added up, at the price of the first (one open).
                let mut fills = estimate
                    .orders
                    .iter()
                    .filter(|o| {
                        o.order_id >= signal.order_id
                            && o.instrument == signal.instrument
                            && o.decision == signal.decision
                            && o.direction == signal.direction
                            && o.submission == signal.submission
                    })
                    .filter_map(|o| o.fill);
                let fill = fills.next().map(|first| {
                    let rest: i64 = fills.map(|f| f.quantity).sum();
                    (first.quantity + rest, first.price)
                });
                OpenOrder {
                    order_id: signal.order_id,
                    instrument_id: self.ids[signal.instrument as usize].to_owned(),
                    decision_time: Moment::decision(signal.decision).to_string(),
                    direction: signal.direction.code().to_owned(),
                    reason: signal.submission.code().to_owned(),
                    rank: signal.priority,
                    estimated_quantity: fill.map(|(quantity, _)| quantity.unsigned_abs()),
                    estimated_price: fill.map(|(_, price)| price),
                }
            })
            .collect();
        Ok(())
    }

    /// Counts one day's NOT_QUALIFIED rows by qualification byte (its decision bytes are
    /// counted into `outcomes` as the row is made).
    pub(super) fn not_qualified(&mut self, not_qualified: &[u32; QUALIFICATIONS.len()]) {
        for (total, count) in self.not_qualified.iter_mut().zip(not_qualified) {
            *total += u64::from(*count);
        }
    }

    /// A holding cashed in at the delisting day's open. Its cash is the instrument's trading
    /// cash flow (so that the cash adjustment stays a rounding residue), its tax a cost of
    /// it, and it closes the instrument's trade as the delisting's sale.
    pub(super) fn settlement(&mut self, s: &Settlement) {
        self.settlements.push(SettlementRow {
            instrument_id: self.ids[s.instrument as usize].to_owned(),
            effective_time: Moment::open(s.session).to_string(),
            quantity: s.quantity,
            price: s.price,
            cash_in: s.cash_in,
            tax: s.tax,
            interest: s.interest,
            reason: s.reason.code().to_owned(),
        });
        let flow = self.interval.entry(s.instrument).or_insert((0.0, 0.0));
        flow.0 += s.cash_in;
        flow.1 += s.tax + s.interest;
        self.taxes_paid += s.tax;
        // The holding closes the instrument's trade: one trade, from the first BUY to the day
        // nothing is held, whatever the lots it took (a run that adds lots).
        if let Some(Lot {
            bought,
            sold,
            opened,
            ..
        }) = self.trades.remove(&s.instrument)
        {
            let proceeds = sold + s.cash_in - s.tax - s.interest;
            let r = proceeds / bought - 1.0;
            self.closed
                .close(proceeds - bought, (s.session.0 - opened.0).max(0) as u64);
            let reason = &mut self.sell_reasons[self.delisting_reason];
            reason.trades += 1;
            reason.wins += u64::from(r > 0.0);
            reason.trade_return_sum += r;
        }
    }

    pub(super) fn order(
        &mut self,
        order: &OrderFact,
        day_fills: &mut Vec<FillRow>,
    ) -> io::Result<()> {
        let id = self.ids[order.instrument as usize];
        let counts = &mut self.counts.orders;
        *match order.status {
            Status::Filled => &mut counts.filled,
            Status::Rejected => &mut counts.rejected,
            Status::Unfilled => &mut counts.unfilled,
            Status::Cancelled => &mut counts.cancelled,
        } += 1;
        let (buys, sells) = (&mut self.decisions.buys, &mut self.decisions.sells);
        match (order.direction, order.status) {
            (Direction::Buy, Status::Filled) => buys.filled += 1,
            (Direction::Buy, Status::Cancelled) => buys.cancelled += 1,
            (Direction::Buy, Status::Unfilled) => buys.limit_day_unfilled += 1,
            (Direction::Sell, Status::Filled) => sells.filled += 1,
            (Direction::Sell, Status::Cancelled) => sells.cancelled += 1,
            _ => {}
        }
        if self.orders.is_on() {
            self.orders.append(&OrderRow {
                order_id: order.order_id,
                instrument_id: id.to_owned(),
                decision_time: Moment::decision(order.decision).to_string(),
                resolution_time: order.resolution.to_string(),
                direction: order.direction.code().to_owned(),
                priority: order.priority,
                reason: order.submission.code().to_owned(),
                status: order.status.code().to_owned(),
                cash_before: order.cash_before,
                cash_after: order.cash_after,
                lot: order.lot,
            })?;
        }
        let Some(fill) = order.fill else {
            return Ok(());
        };
        let row = FillRow {
            order_id: order.order_id,
            instrument_id: id.to_owned(),
            fill_time: Moment::open(fill.session).to_string(),
            quantity: fill.quantity,
            price: fill.price,
            cost: fill.cost,
            tax: fill.tax,
            interest: fill.interest,
            lot: order.lot,
        };
        if fill.tax != 0.0 {
            self.taxes_paid += fill.tax;
        }
        self.fills.append(&row)?;
        self.counts.fills += 1;
        // The trade's flows, as QQL portfolio counts a trade from the fills; an EXIT_ALL
        // closes it.
        let value = fill.price * fill.quantity.unsigned_abs() as f64;
        let trade = self.trades.entry(fill.instrument).or_insert(Lot {
            bought: 0.0,
            sold: 0.0,
            held: 0,
            opened: fill.session,
        });
        trade.held += fill.quantity;
        if order.direction == Direction::Buy {
            trade.bought += value + fill.cost;
        } else {
            trade.sold += value - fill.cost - fill.interest;
            let k = match order.submission {
                Submission::ExitStage1
                | Submission::ExitStage2
                | Submission::ExitStage3
                | Submission::ExitStage4 => self
                    .exit1_reason
                    .map(|k| k + usize::from(order.submission.stage().unwrap_or(0))),
                Submission::ExitDelisting => Some(self.delisting_reason),
                Submission::ExitMarginCall => self.margin_reasons,
                Submission::ExitMarginTerm => self.margin_reasons.map(|k| k + 1),
                _ => None,
            }
            .unwrap_or_else(|| usize::from(order.exit_term).min(self.sell_reasons.len() - 1));
            let reason = &mut self.sell_reasons[k];
            reason.sells += 1;
            if matches!(
                order.submission,
                Submission::ExitAll
                    | Submission::ExitDelisting
                    | Submission::ExitMarginCall
                    | Submission::ExitMarginTerm
            ) && trade.held <= 0
                && let Some(lot) = self.trades.remove(&fill.instrument)
            {
                let r = lot.sold / lot.bought - 1.0;
                self.closed.close(
                    lot.sold - lot.bought,
                    (fill.session.0 - lot.opened.0).max(0) as u64,
                );
                reason.trades += 1;
                reason.wins += u64::from(r > 0.0);
                reason.trade_return_sum += r;
            }
        }
        self.periods.fill(fill.session);
        let flow = self.interval.entry(fill.instrument).or_insert((0.0, 0.0));
        flow.0 -= fill.quantity as f64 * fill.price;
        flow.1 += fill.cost + fill.interest;
        // Fills happen at the session's open, 09:00 JST of the same Tokyo date.
        let date = fill.session.to_string();
        if self.trade_dates.last().is_none_or(|t| t.date != date) {
            self.trade_dates.push(TradeDate {
                date,
                time: row.fill_time.clone(),
                buys: 0,
                sells: 0,
            });
        }
        let mark = self.trade_dates.last_mut().expect("pushed");
        if fill.quantity > 0 {
            mark.buys += 1;
        } else {
            mark.sells += 1;
        }
        day_fills.push(row);
        Ok(())
    }

    pub(super) fn valuation(&mut self, session: Date, engine: &Engine) -> Result<(), PreviewError> {
        let as_of = Moment::decision(session).to_string();
        let valuation = engine.valuate().map_err(engine_error)?;
        if let Some(values) = &mut self.values {
            values.equity.push(valuation.equity);
            if valuation.equity > 0.0 {
                let top = valuation
                    .positions
                    .iter()
                    .fold(0.0_f64, |top, p| top.max(p.market_value))
                    / valuation.equity;
                values.positive_valuations += 1;
                values.cash_ratio_sum += valuation.cash / valuation.equity;
                values.top_weight_sum += top;
                values.top_weight_max = values.top_weight_max.max(top);
            }
        }
        let mut current = BTreeMap::new();
        if self.holdings.is_on() {
            for p in &valuation.positions {
                self.holdings
                    .append(&HoldingRow {
                        as_of: as_of.clone(),
                        instrument_id: self.ids[p.instrument as usize].to_owned(),
                        quantity: p.quantity,
                        price: p.price,
                        market_value: p.market_value,
                    })
                    .map_err(io_error)?;
                current.insert(p.instrument, (p.quantity as f64, p.market_value));
            }
        }
        // A contribution is the only reader of the interval and the day before.
        if self.contributions.is_on() {
            let interval = std::mem::take(&mut self.interval);
            let entities: BTreeSet<Instrument> = current
                .keys()
                .chain(self.previous.keys())
                .chain(interval.keys())
                .copied()
                .collect();
            let mut instruments = Vec::with_capacity(entities.len());
            for i in entities {
                let (quantity_before, before) = self.previous.get(&i).copied().unwrap_or_default();
                let (quantity_after, after) = current.get(&i).copied().unwrap_or_default();
                let (cashflow, cost) = interval.get(&i).copied().unwrap_or_default();
                instruments.push(InstrumentContribution {
                    instrument_id: self.ids[i as usize].to_owned(),
                    quantity_before,
                    quantity_after,
                    holding_value_change: after - before,
                    trading_cashflow: cashflow,
                    cost,
                    contribution: after - before + cashflow - cost,
                });
            }
            let flows: f64 = interval.values().map(|f| f.0).sum();
            let costs: f64 = interval.values().map(|f| f.1).sum();
            self.contributions
                .append(&Contribution {
                    as_of: as_of.clone(),
                    total_change: valuation.equity - self.previous_equity,
                    cash_adjustment: valuation.cash - self.previous_cash - flows + costs,
                    instruments,
                })
                .map_err(io_error)?;
            self.previous = current;
        }
        let point = EquityPoint {
            as_of,
            cash: valuation.cash,
            equity: valuation.equity,
        };
        self.equity.append(&point).map_err(io_error)?;
        self.periods.valuation(session, point.equity);
        self.previous_equity = valuation.equity;
        self.previous_cash = valuation.cash;
        self.last = Some(point);
        Ok(())
    }

    /// `i`, held (or only ordered) on `session`, has no price row: its dates and days, and
    /// the shares and mark of the day (`held`; none when only an order is pending).
    pub(super) fn unquoted(&mut self, i: Instrument, session: Date, held: Option<(u64, Decimal)>) {
        let equity = self.previous_equity;
        let entry = self
            .unquoted
            .entry(i)
            .or_insert((session, session, 0, 0, Decimal::ZERO, 0.0));
        entry.1 = session;
        entry.2 += 1;
        if let Some((quantity, mark)) = held {
            entry.3 = quantity;
            entry.4 = mark;
            entry.5 = equity;
        }
    }

    pub(super) fn finish(
        self,
        view: &View,
        dir: &Path,
        days: &[Date],
        engine: &Engine,
        durable: bool,
    ) -> io::Result<Summary> {
        for stream in [
            self.orders,
            self.fills,
            self.adjustments,
            self.volume_limits,
            self.equity,
            self.holdings,
            self.contributions,
        ] {
            stream.finish(durable)?;
        }
        let last = self.last.expect("the last day is valued");
        let mut decisions = self.decisions;
        for i in engine.carried() {
            match engine.pending_direction(i) {
                Some(Direction::Buy) => decisions.buys.pending += 1,
                Some(Direction::Sell) => decisions.sells.pending += 1,
                None => {}
            }
        }
        let codes = |counts: &[u64], code: &dyn Fn(usize) -> &'static str| {
            counts
                .iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(k, n)| (code(k).to_owned(), *n))
                .collect()
        };
        let totals = self.outcomes.totals();
        let outcomes = &totals[1..=OUTCOME_CODES.len()];
        decisions.total = outcomes.iter().sum();
        decisions.outcomes = codes(outcomes, &|k| OUTCOME_CODES[k]);
        decisions.not_qualified = codes(&self.not_qualified, &|k| QUALIFICATIONS[k].code());
        let (drawdowns, years) = self.periods.finish();
        let deepest = drawdowns.first();
        let summary = Summary {
            total_days: days.len() as u64,
            decision_start: Moment::decision(days[0]).to_string(),
            decision_end: Moment::decision(days[days.len() - 1]).to_string(),
            result: ResultSummary {
                initial_cash: self.initial_cash,
                final_cash: last.cash,
                initial_equity: self.initial_cash,
                final_equity: last.equity,
                taxes_paid: self.taxes_paid,
                total_return: last.equity / self.initial_cash - 1.0,
                maximum_drawdown: deepest.map_or(0.0, |d| d.depth),
                maximum_drawdown_peak: deepest.map(|d| d.peak.clone()),
                maximum_drawdown_trough: deepest.map(|d| d.trough.clone()),
                drawdowns,
                years,
            },
            counts: self.counts,
            decisions,
            trade_dates: self.trade_dates,
            unquoted_holdings: unquoted_holdings(view, self.ids, self.unquoted, days, engine),
            unknown_cells: self
                .unknown_cells
                .into_iter()
                .map(|(i, session, role, reason)| UnknownCell {
                    instrument_id: self.ids[i as usize].to_owned(),
                    decision_time: Moment::decision(session).to_string(),
                    role: role.code().to_owned(),
                    reason: reason.code().to_owned(),
                })
                .collect(),
            fractional_adjustments: self.fractional,
            settlements: self.settlements,
            open_positions: engine.valuate().map_or(0, |v| v.positions.len() as u64),
            open_orders: self.open_orders,
            sell_reasons: self.sell_reasons,
            trades: Some(self.closed.finish(self.trades.len() as u64)),
            open_holdings: engine
                .valuate()
                .map(|v| v.positions)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| {
                    let held = engine.position(p.instrument)?;
                    Some(OpenHolding {
                        instrument_id: self.ids[p.instrument as usize].to_owned(),
                        quantity: p.quantity,
                        price: p.price,
                        market_value: p.market_value,
                        bars_held: held.bars_held,
                        entry_price: held.entry_price,
                        first_entry_price: held.first_entry_price,
                        high_since_entry: held.high_since_entry,
                        stage: held.stage,
                    })
                })
                .collect(),
        };
        if self.write_summary {
            let partial = dir.join(format!("{SUMMARY}.partial"));
            fs::write(
                &partial,
                serde_json::to_vec(&summary).map_err(io::Error::other)?,
            )?;
            fs::rename(&partial, dir.join(SUMMARY))?;
        }
        Ok(summary)
    }
}

/// The holdings carried over days without a price row, with why the row is missing and what
/// the delisting notices say (strategy.md §3.2). A holding still held at the end whose row is
/// still missing on the last day is unresolved: its shares, the price they are valued at and
/// the cash tied up are given, and nothing is made up (no sale, no settlement, no zero).
fn unquoted_holdings(
    view: &View,
    ids: &[&str],
    unquoted: BTreeMap<Instrument, (Date, Date, u64, u64, Decimal, f64)>,
    days: &[Date],
    engine: &Engine,
) -> Vec<UnquotedHolding> {
    if unquoted.is_empty() {
        return Vec::new();
    }
    let names: Vec<&str> = unquoted.keys().map(|&i| ids[i as usize]).collect();
    let gate = DelistingGate::new(view, &names);
    let end = days[days.len() - 1];
    unquoted
        .into_iter()
        .enumerate()
        .map(
            |(k, (i, (first, last, gap_days, quantity, mark, equity)))| {
                let market_value = Decimal::from(quantity)
                    .checked_mul(mark)
                    .and_then(|v| f64::try_from(v).ok())
                    .unwrap_or(0.0);
                let equity_share = if equity > 0.0 {
                    market_value / equity
                } else {
                    0.0
                };
                // The delisting day is the first any row gives; the decision day, the first any
                // row gives (none: the source does not say).
                let notices = gate.notices(k);
                let delisting_date = notices.iter().find_map(|n| n.delisting_date);
                let announced_on = notices.iter().find_map(|n| n.announced_on);
                let cause = if delisting_date.is_some_and(|d| d <= last.0) {
                    UNQUOTED_DELISTED
                } else if view
                    .source_null_ohlc(&[names[k]], last, last)
                    .chunks(0)
                    .next()
                    .is_some()
                {
                    UNQUOTED_SOURCE_NULL
                } else {
                    UNQUOTED_MISSING
                };
                let held = engine.position(i);
                let unresolved = held.is_some() && last == end;
                UnquotedHolding {
                    instrument_id: names[k].to_owned(),
                    first_observation: Moment::open(first).to_string(),
                    last_observation: Moment::open(last).to_string(),
                    days: gap_days,
                    quantity,
                    market_value,
                    equity_share,
                    last_price: f64::try_from(mark).unwrap_or(0.0),
                    cause: cause.to_owned(),
                    delisting_date: delisting_date.map(|d| Date(d).to_string()),
                    announced_on: announced_on.map(|d| Date(d).to_string()),
                    unresolved,
                    committed_cost: held
                        .filter(|_| unresolved)
                        .map_or(0.0, |p| p.entry_price * quantity as f64),
                    sell_pending: unresolved
                        && engine.pending_direction(i) == Some(Direction::Sell),
                    settlement: if unresolved && cause == UNQUOTED_DELISTED {
                        SETTLEMENT_UNKNOWN.to_owned()
                    } else {
                        String::new()
                    },
                }
            },
        )
        .collect()
}
