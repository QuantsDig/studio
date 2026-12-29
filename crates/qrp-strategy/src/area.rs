//! The per-preview temporary area (strategy.md §3.3 既定): a directory the Preview writes as
//! it runs and the detail views read afterwards. Record streams are NDJSON files appended
//! as facts are produced; `summary.json` is written last, so an area without it is
//! incomplete. Role values and the qualification are binary files of blocks of days, each
//! block lane-major (see [`Layout`]).

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use memmap2::Mmap;
use qrp_data::fsys::FileExt;
use qrp_dsl::{ChunkOutput, LaneOutput, QualificationReason, Reason};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::periods::{DrawdownPeriod, YearRow};

pub(crate) const ORDERS: &str = "orders.ndjson";
pub(crate) const FILLS: &str = "fills.ndjson";
pub(crate) const ADJUSTMENTS: &str = "share_adjustments.ndjson";
pub(crate) const VOLUME_LIMITS: &str = "volume_limits.ndjson";
pub(crate) const EQUITY: &str = "equity_curve.ndjson";
pub(crate) const HOLDINGS: &str = "holdings.ndjson";
pub(crate) const CONTRIBUTIONS: &str = "contributions.ndjson";
pub(crate) const SUMMARY: &str = "summary.json";
pub(crate) const META: &str = "area.json";
pub(crate) const QUALIFICATION: &str = "qualification.bin";
pub(crate) const DECISIONS: &str = "decisions.bin";
pub(crate) const POSITIONS: &str = "positions.ndjson";

/// Rows of one page of a detail table (strategy.md §3.3).
pub const PAGE_ROWS: usize = 50;
/// The most decisions the instrument view returns (strategy.md §1).
pub const INSTRUMENT_DECISIONS: usize = 1024;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OrderRow {
    pub order_id: u64,
    pub instrument_id: String,
    pub decision_time: String,
    pub resolution_time: String,
    /// `BUY` / `SELL`.
    pub direction: String,
    pub priority: Option<u32>,
    /// `ENTRY_NEW` / `ENTRY_ADD` / `EXIT_ALL` / `EXIT_STAGE1`.
    pub reason: String,
    /// `FILLED` / `REJECTED` / `UNFILLED` / `CANCELLED`.
    pub status: String,
    pub cash_before: Option<f64>,
    pub cash_after: Option<f64>,
    /// The lot the order buys or sells, in a run that adds lots (`add_buy: lots`); 0 and not
    /// written otherwise (a line without it is lot 0).
    #[serde(default, skip_serializing_if = "is_first_lot")]
    pub lot: u16,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct FillRow {
    pub order_id: u64,
    pub instrument_id: String,
    pub fill_time: String,
    /// Negative for a SELL.
    pub quantity: i64,
    pub price: f64,
    /// The commission and the tax withheld by the fill (negative: refunded).
    pub cost: f64,
    /// The part of `cost` that is tax; 0 in a line from before the tax option.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tax: f64,
    /// The interest a SELL of a margin position paid for its loan (quantity-engine.md
    /// §4.1b; not in `cost`); 0 for a cash account, and not written then.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub interest: f64,
    /// The lot bought or sold, as [`OrderRow::lot`].
    #[serde(default, skip_serializing_if = "is_first_lot")]
    pub lot: u16,
}

/// How the session's volume bounded one BUY (quantity-engine.md §4.2a), as the engine
/// recorded it: facts only. A BUY of a session without a volume, or one the cash left did
/// not buy a lot of, has no row.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct VolumeLimitRow {
    pub order_id: u64,
    pub instrument_id: String,
    /// The session (`YYYY-MM-DD`) of the fill.
    pub day: String,
    /// The shares wanted before the volume bound: the fewest of the plan and what the cash
    /// left buys, in whole lots.
    pub quantity_before: u64,
    /// The shares filled; 0 for a BUY released because the volume allowed no lot.
    pub quantity_filled: u64,
    /// The session's traded volume in shares (unadjusted).
    pub session_volume: f64,
    /// The shares of one lot.
    pub unit: u64,
    /// The price of the fill (the open with the slippage, as the fill's `price`); null for a
    /// BUY released because the volume allowed no lot.
    pub fill_price: Option<f64>,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AdjustmentRow {
    pub instrument_id: String,
    pub effective_time: String,
    pub factor: f64,
    pub quantity_before: u64,
    pub quantity_after: u64,
    /// The new shares cut off by rounding the conversion down (below 1; 0 without a
    /// fraction), and the cash paid for them (quantity-engine.md §4.5).
    #[serde(default)]
    pub fraction: f64,
    #[serde(default)]
    pub cash_in_lieu: f64,
    /// The tax withheld from `cash_in_lieu` (negative: refunded); 0, and not written, without
    /// `withholding_tax` or in a line from before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tax: f64,
}

/// A holding of a delisted instrument that the engine cashed in at its latest known close
/// (quantity-engine.md §4.6a): an estimate of what the holder received, not a fill.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SettlementRow {
    pub instrument_id: String,
    /// The delisting day's open, when the cash is booked.
    pub effective_time: String,
    pub quantity: u64,
    /// The latest known close (per share of that day).
    pub price: f64,
    pub cash_in: f64,
    /// The tax withheld from `cash_in` (negative: refunded); 0, and not written, without
    /// `withholding_tax`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tax: f64,
    /// The interest a margin position paid for its loan out of `cash_in`
    /// (quantity-engine.md §4.1b); 0, and not written, for a cash account.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub interest: f64,
    /// `NO_NOTICE` (the decision day is unknown: no sale could have been decided before the
    /// delisting day) or `NOTICE_UNSOLD` (a notice was usable earlier; the holding was not sold).
    pub reason: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct EquityPoint {
    pub as_of: String,
    pub cash: f64,
    pub equity: f64,
}

/// One held position at a valuation.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct HoldingRow {
    pub as_of: String,
    pub instrument_id: String,
    pub quantity: u64,
    pub price: f64,
    pub market_value: f64,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct InstrumentContribution {
    pub instrument_id: String,
    pub quantity_before: f64,
    pub quantity_after: f64,
    pub holding_value_change: f64,
    pub trading_cashflow: f64,
    pub cost: f64,
    pub contribution: f64,
}

/// The change of one valuation interval (from the previous valuation, or the initial
/// cash), split by instrument.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Contribution {
    pub as_of: String,
    pub total_change: f64,
    pub cash_adjustment: f64,
    pub instruments: Vec<InstrumentContribution>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ResultSummary {
    pub initial_cash: f64,
    pub final_cash: f64,
    pub initial_equity: f64,
    pub final_equity: f64,
    /// The tax withheld over the period (negative: refunded); 0 without `withholding_tax`.
    /// `final_equity + taxes_paid` is the equity before tax.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub taxes_paid: f64,
    pub total_return: f64,
    pub maximum_drawdown: f64,
    /// `as_of` of the valuation where the maximum drawdown's peak was last reached (the
    /// first valuation when the peak is the initial cash); null without a drawdown.
    pub maximum_drawdown_peak: Option<String>,
    /// `as_of` of the valuation at the bottom of the maximum drawdown; null without one.
    pub maximum_drawdown_trough: Option<String>,
    /// The deepest drawdown periods, deepest first (the first is the maximum drawdown).
    pub drawdowns: Vec<DrawdownPeriod>,
    /// One row per calendar year of the valuations.
    pub years: Vec<YearRow>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct OrderCounts {
    #[serde(rename = "FILLED")]
    pub filled: u64,
    #[serde(rename = "REJECTED")]
    pub rejected: u64,
    #[serde(rename = "UNFILLED")]
    pub unfilled: u64,
    #[serde(rename = "CANCELLED")]
    pub cancelled: u64,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Counts {
    pub fills: u64,
    pub orders: OrderCounts,
}

/// Buys and sells filled on one Tokyo date; `time` is the first fill time of that date.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TradeDate {
    pub date: String,
    pub time: String,
    pub buys: u64,
    pub sells: u64,
}

/// A holding carried over observation days without its price row.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct UnquotedHolding {
    pub instrument_id: String,
    pub first_observation: String,
    pub last_observation: String,
    pub days: u64,
    /// The quantity, its market value (at the last price) and the value's share of the
    /// equity at the last valuation of a day without a price row. Zero in a result
    /// written before they were kept.
    #[serde(default)]
    pub quantity: u64,
    #[serde(default)]
    pub market_value: f64,
    #[serde(default)]
    pub equity_share: f64,
    /// The price the shares are valued at (the last known close). Zero in an older result.
    #[serde(default)]
    pub last_price: f64,
    /// Why the price row is missing on the last such day: [`UNQUOTED_DELISTED`],
    /// [`UNQUOTED_SOURCE_NULL`] or [`UNQUOTED_MISSING`]. Empty in an older result.
    #[serde(default)]
    pub cause: String,
    /// The delisting day and the day the delisting was decided, from the delisting notices
    /// (strategy.md §3.2). `announced_on` null with a `delisting_date` is a decision day
    /// unknown (a delisting read from the JPX list only).
    #[serde(default)]
    pub delisting_date: Option<String>,
    #[serde(default)]
    pub announced_on: Option<String>,
    /// The holding is still held at the end and the price row is still missing on the last
    /// day of the run: it is neither sold nor settled in the result.
    #[serde(default)]
    pub unresolved: bool,
    /// For an unresolved holding: the cash its purchase took (the average fill price ×
    /// the shares; the commission is not in it), which stays tied up. Zero otherwise.
    #[serde(default)]
    pub committed_cost: f64,
    /// For an unresolved holding: the SELL (the Exit's or the delisting's) waits for a price
    /// row; no fill is made up.
    #[serde(default)]
    pub sell_pending: bool,
    /// For an unresolved holding of a delisted instrument: the cash the delisting pays and
    /// when are not in the data ([`SETTLEMENT_UNKNOWN`]); the result neither cashes it nor
    /// values it at zero. Empty otherwise.
    #[serde(default)]
    pub settlement: String,
}

/// [`UnquotedHolding::cause`]: the last price-less day is on or after the delisting day.
pub const UNQUOTED_DELISTED: &str = "DELISTED";
/// [`UnquotedHolding::cause`]: the source has a row for the last such day with no price
/// (a trading halt or no trade; the data does not say which).
pub const UNQUOTED_SOURCE_NULL: &str = "SOURCE_NULL_PRICE";
/// [`UnquotedHolding::cause`]: no row at all for the last such day.
pub const UNQUOTED_MISSING: &str = "PRICE_MISSING";
/// [`UnquotedHolding::settlement`].
pub const SETTLEMENT_UNKNOWN: &str = "UNKNOWN";

/// The sums over the holdings of one cause (or all of them) in [`UnquotedTotals`]: facts
/// and numbers only, no label.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct UnquotedCauseTotals {
    /// [`UNQUOTED_DELISTED`], [`UNQUOTED_SOURCE_NULL`] or [`UNQUOTED_MISSING`]; null for the
    /// row of all the holdings.
    pub cause: Option<String>,
    /// The holdings that went without a price row (those whose price came back included).
    pub instruments: u64,
    /// The days they went without a price row, summed.
    pub days: u64,
    /// The delisted ones whose decision day the data does not give (`announced_on` null).
    pub delisting_decision_unknown: u64,
    /// The ones still held at the end with the row still missing on the last day.
    pub unresolved_instruments: u64,
    pub unresolved_quantity: u64,
    /// The shares at the last price, summed (a reference, not what a sale brings).
    pub unresolved_market_value: f64,
    /// The cash their purchases took, summed (average fill price × shares; no commission).
    pub unresolved_committed_cost: f64,
    /// `unresolved_market_value` over the final equity of the run (0 when it is not above 0).
    pub unresolved_share_of_final_equity: f64,
}

/// The final equity and the total return of the run under one valuation of the unresolved
/// holdings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
pub struct UnquotedValuation {
    pub final_equity: f64,
    pub total_return: f64,
}

/// The range of the final equity over the valuation of the unresolved holdings: the last
/// close (the run's own valuation) and zero.
#[derive(Clone, Copy, PartialEq, Debug, Serialize)]
pub struct UnresolvedRange {
    /// The unresolved holdings' value at the last close, which the zero valuation takes off.
    pub reduced_by: f64,
    pub at_last_price: UnquotedValuation,
    pub at_zero: UnquotedValuation,
    /// The tax change from the zero valuation: always 0 (the loss is not realised, so the
    /// tax withheld is the run's own).
    pub tax_change: f64,
}

/// What [`Summary::unquoted_totals`] sums up from the run's holdings that went without a
/// price row (strategy.md §3.2): one row for each cause in a fixed order (zeros included),
/// the row of all of them, and the range of the final equity. Derived from the summary on
/// read: it is not stored, so results written before have it too.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct UnquotedTotals {
    /// The last decision day of the run.
    pub as_of: String,
    pub initial_cash: f64,
    pub final_equity: f64,
    /// [`UNQUOTED_DELISTED`], [`UNQUOTED_SOURCE_NULL`], [`UNQUOTED_MISSING`], in this order.
    pub by_cause: Vec<UnquotedCauseTotals>,
    pub all: UnquotedCauseTotals,
    /// Null without an unresolved holding.
    pub unresolved_range: Option<UnresolvedRange>,
}

fn cause_totals(
    cause: Option<&str>,
    holdings: &[&UnquotedHolding],
    final_equity: f64,
) -> UnquotedCauseTotals {
    let unresolved: Vec<&&UnquotedHolding> = holdings.iter().filter(|h| h.unresolved).collect();
    let market_value: f64 = unresolved.iter().map(|h| h.market_value).sum();
    UnquotedCauseTotals {
        cause: cause.map(str::to_owned),
        instruments: holdings.len() as u64,
        days: holdings.iter().map(|h| h.days).sum(),
        delisting_decision_unknown: holdings
            .iter()
            .filter(|h| h.cause == UNQUOTED_DELISTED && h.announced_on.is_none())
            .count() as u64,
        unresolved_instruments: unresolved.len() as u64,
        unresolved_quantity: unresolved.iter().map(|h| h.quantity).sum(),
        unresolved_market_value: market_value,
        unresolved_committed_cost: unresolved.iter().map(|h| h.committed_cost).sum(),
        unresolved_share_of_final_equity: if final_equity > 0.0 {
            market_value / final_equity
        } else {
            0.0
        },
    }
}

impl UnquotedTotals {
    /// The sums over `holdings` at the end of a run whose result is `result`; `None` when
    /// there are none.
    pub fn of(
        holdings: &[UnquotedHolding],
        result: &ResultSummary,
        as_of: &str,
    ) -> Option<UnquotedTotals> {
        if holdings.is_empty() {
            return None;
        }
        let final_equity = result.final_equity;
        let initial_cash = result.initial_cash;
        let all: Vec<&UnquotedHolding> = holdings.iter().collect();
        let by_cause = [UNQUOTED_DELISTED, UNQUOTED_SOURCE_NULL, UNQUOTED_MISSING]
            .into_iter()
            .map(|cause| {
                let of: Vec<&UnquotedHolding> =
                    all.iter().copied().filter(|h| h.cause == cause).collect();
                cause_totals(Some(cause), &of, final_equity)
            })
            .collect();
        let all_totals = cause_totals(None, &all, final_equity);
        let unresolved_range = (all_totals.unresolved_instruments > 0).then(|| {
            let reduced_by = all_totals.unresolved_market_value;
            let zero_equity = final_equity - reduced_by;
            UnresolvedRange {
                reduced_by,
                at_last_price: UnquotedValuation {
                    final_equity,
                    total_return: result.total_return,
                },
                at_zero: UnquotedValuation {
                    final_equity: zero_equity,
                    total_return: if initial_cash > 0.0 {
                        zero_equity / initial_cash - 1.0
                    } else {
                        0.0
                    },
                },
                tax_change: 0.0,
            }
        });
        Some(UnquotedTotals {
            as_of: as_of.to_owned(),
            initial_cash,
            final_equity,
            by_cause,
            all: all_totals,
            unresolved_range,
        })
    }
}

impl Summary {
    /// The sums over the holdings that went without a price row; `None` when there are none.
    pub fn unquoted_totals(&self) -> Option<UnquotedTotals> {
        UnquotedTotals::of(&self.unquoted_holdings, &self.result, &self.decision_end)
    }
}

#[cfg(test)]
mod unquoted_totals_tests {
    use super::*;

    fn holding(
        cause: &str,
        days: u64,
        quantity: u64,
        price: f64,
        unresolved: bool,
        announced: Option<&str>,
    ) -> UnquotedHolding {
        UnquotedHolding {
            instrument_id: "JP_0000".into(),
            first_observation: String::new(),
            last_observation: String::new(),
            days,
            quantity,
            market_value: quantity as f64 * price,
            equity_share: 0.0,
            last_price: price,
            cause: cause.into(),
            delisting_date: None,
            announced_on: announced.map(str::to_owned),
            unresolved,
            committed_cost: if unresolved {
                quantity as f64 * price * 2.0
            } else {
                0.0
            },
            sell_pending: false,
            settlement: String::new(),
        }
    }

    fn result(initial: f64, last: f64, total_return: f64) -> ResultSummary {
        ResultSummary {
            initial_cash: initial,
            final_cash: 0.0,
            initial_equity: initial,
            final_equity: last,
            taxes_paid: 0.0,
            total_return,
            maximum_drawdown: 0.0,
            maximum_drawdown_peak: None,
            maximum_drawdown_trough: None,
            drawdowns: Vec::new(),
            years: Vec::new(),
        }
    }

    #[test]
    fn none_without_holdings() {
        assert!(UnquotedTotals::of(&[], &result(100.0, 100.0, 0.0), "2026-01-05").is_none());
    }

    #[test]
    fn sums_by_cause_with_zero_rows_and_the_range() {
        // Final equity 1,000,000 from 1,000,000: total return 0.
        // DELISTED: 100 sh × 300 = 30,000 (unresolved, decision unknown) and a returned one (4 days).
        // PRICE_MISSING: 200 sh × 50 = 10,000 (unresolved).  SOURCE_NULL_PRICE: none.
        let holdings = vec![
            holding(UNQUOTED_DELISTED, 7, 100, 300.0, true, None),
            holding(UNQUOTED_DELISTED, 4, 100, 10.0, false, Some("2026-01-01")),
            holding(UNQUOTED_MISSING, 3, 200, 50.0, true, None),
        ];
        let totals = UnquotedTotals::of(
            &holdings,
            &result(1_000_000.0, 1_000_000.0, 0.0),
            "2026-01-05",
        )
        .unwrap();
        let causes: Vec<_> = totals
            .by_cause
            .iter()
            .map(|c| c.cause.clone().unwrap())
            .collect();
        assert_eq!(causes, ["DELISTED", "SOURCE_NULL_PRICE", "PRICE_MISSING"]);
        let d = &totals.by_cause[0];
        assert_eq!(
            (d.instruments, d.days, d.delisting_decision_unknown),
            (2, 11, 1)
        );
        assert_eq!((d.unresolved_instruments, d.unresolved_quantity), (1, 100));
        assert_eq!(d.unresolved_market_value, 30_000.0);
        assert_eq!(d.unresolved_committed_cost, 60_000.0);
        assert_eq!(d.unresolved_share_of_final_equity, 0.03);
        let s = &totals.by_cause[1];
        assert_eq!((s.instruments, s.days, s.unresolved_instruments), (0, 0, 0));
        assert_eq!(s.unresolved_market_value, 0.0);
        let m = &totals.by_cause[2];
        assert_eq!(
            (
                m.instruments,
                m.unresolved_instruments,
                m.unresolved_market_value
            ),
            (1, 1, 10_000.0)
        );
        assert_eq!(totals.all.cause, None);
        assert_eq!(
            (
                totals.all.instruments,
                totals.all.days,
                totals.all.unresolved_instruments
            ),
            (3, 14, 2)
        );
        assert_eq!(totals.all.unresolved_market_value, 40_000.0);
        // At zero: 1,000,000 − 40,000 = 960,000 → −4%.
        let range = totals.unresolved_range.unwrap();
        assert_eq!(range.reduced_by, 40_000.0);
        assert_eq!(range.at_last_price.final_equity, 1_000_000.0);
        assert_eq!(range.at_zero.final_equity, 960_000.0);
        assert!((range.at_zero.total_return + 0.04).abs() < 1e-12);
        assert_eq!(range.tax_change, 0.0);
    }

    #[test]
    fn no_range_when_every_price_came_back() {
        let holdings = vec![holding(UNQUOTED_MISSING, 1, 100, 50.0, false, None)];
        let totals = UnquotedTotals::of(&holdings, &result(100.0, 110.0, 0.1), "d").unwrap();
        assert!(totals.unresolved_range.is_none());
        assert_eq!(totals.all.instruments, 1);
        assert_eq!(totals.all.unresolved_market_value, 0.0);
    }
}

/// A role value the decision at D could not use (strategy.md §4.3, quantity-engine.md
/// §4.6): a held or pending instrument's unknown Exit (whatever the reason: no Exit on the
/// day, the holding and its pending order kept), or a Filter, Entry or Exit that could not
/// be computed (a reason other than root input absence) for an instrument the day skipped
/// (not bought, not exited). One per instrument, day and role.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct UnknownCell {
    pub instrument_id: String,
    pub decision_time: String,
    /// `filter`, `entry` or `exit`.
    pub role: String,
    /// Why the value is unknown (a DSL missing reason, e.g. `ZERO_STANDARD_DEVIATION`).
    pub reason: String,
}

/// What became of the BUY signals (CANDIDATE decisions) of the run. Every signal ends in
/// exactly one of the fields after `signals`.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct BuySignals {
    pub signals: u64,
    pub filled: u64,
    /// The cash left at the next open did not buy one lot with costs (no order).
    pub insufficient_cash_at_open: u64,
    /// No price row at the next open for an instrument not held (no order).
    pub no_open_price: u64,
    /// The next open was stuck at the upper price limit (a single price at or above it): the
    /// BUY did not fill and was not carried (quantity-engine.md §4.2a). An `UNFILLED` order.
    #[serde(default)]
    pub limit_day_unfilled: u64,
    /// The next session's volume did not allow one lot ([`VOLUME_SHARE`](qrp_engine::VOLUME_SHARE),
    /// quantity-engine.md §4.2a): no order.
    #[serde(default)]
    pub insufficient_volume: u64,
    /// Replaced by a later decision before it was filled.
    pub cancelled: u64,
    /// Still waiting for an open at the end of the period.
    pub pending: u64,
}

/// What became of the SELL signals (EXIT_SELL decisions of a holding) of the run.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct SellSignals {
    pub signals: u64,
    pub filled: u64,
    pub cancelled: u64,
    pub pending: u64,
}

/// The decisions table counted once while the Preview runs (persona round 9, P2): rows by
/// outcome code, the NOT_QUALIFIED rows by qualification reason, and the BUY and SELL
/// signals by what became of them. The maps hold only codes that occurred.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct DecisionCounts {
    /// Rows of the decisions table; the sum of `outcomes`.
    pub total: u64,
    pub outcomes: BTreeMap<String, u64>,
    pub not_qualified: BTreeMap<String, u64>,
    pub buys: BuySignals,
    pub sells: SellSignals,
    /// Of the filled BUYs, those cut to fewer lots by the session's volume. Not an end of a
    /// signal: they are counted in `buys.filled` too.
    #[serde(default)]
    pub volume_capped: u64,
    /// The pending SELLs and ADD BUYs that waited a session because the open was stuck at a
    /// price limit (one per order and session). Not an end of a signal.
    #[serde(default)]
    pub limit_day_waits: u64,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub total_days: u64,
    pub decision_start: String,
    pub decision_end: String,
    pub result: ResultSummary,
    pub counts: Counts,
    pub decisions: DecisionCounts,
    pub trade_dates: Vec<TradeDate>,
    pub unquoted_holdings: Vec<UnquotedHolding>,
    /// In day order, then instrument order, then Filter, Entry, Exit.
    pub unknown_cells: Vec<UnknownCell>,
    /// The share conversions that left a fraction of a share, paid in cash, in the order
    /// they happened (quantity-engine.md §4.5).
    #[serde(default)]
    pub fractional_adjustments: Vec<AdjustmentRow>,
    /// The holdings of delisted instruments cashed in at the latest known close, in the order
    /// they happened (quantity-engine.md §4.6a). A run from before has none.
    #[serde(default)]
    pub settlements: Vec<SettlementRow>,
    pub open_positions: u64,
    /// The signals of the last decision still to execute at the next open, in instrument
    /// order, with what that open would do were it the last close (trading.md).
    #[serde(default)]
    pub open_orders: Vec<OpenOrder>,
    /// The holdings after the last day, in instrument order.
    #[serde(default)]
    pub open_holdings: Vec<OpenHolding>,
    /// The filled SELLs and closed trades by why they sold: each top-level `|` operand of an
    /// Exit that reads the held position (in written order; the first that held), or the
    /// Exit as one; then the exit1's first stage when there is one.
    #[serde(default)]
    pub sell_reasons: Vec<SellReason>,
    /// The run's trades in total ([`TradeTotals`]); a run from before has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trades: Option<TradeTotals>,
}

/// The trades of a run added up: a trade is a lot, from its first BUY to the `EXIT_ALL` (or
/// the delisting's sale) that sold the rest, as [`SellReason`] counts it. Money is yen after
/// the commissions and the tax of every fill of the trade (proceeds minus what was paid for
/// the shares). A holding not yet sold is `open` and is in none of the sums.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct TradeTotals {
    pub closed: u64,
    /// The lots still held after the last day.
    pub open: u64,
    /// Closed trades that made money (above 0), and that lost (below 0); a trade of exactly 0
    /// is in neither.
    pub wins: u64,
    pub losses: u64,
    /// The sum of the closed trades' profit and loss, and of the winners' and the losers'
    /// (the loss sum is 0 or below).
    pub pnl_sum: f64,
    pub win_pnl_sum: f64,
    pub loss_pnl_sum: f64,
    /// The sum over the closed trades of the calendar days from the session of the first BUY
    /// fill to the session of the final SELL fill.
    pub holding_days_sum: u64,
    /// `pnl_sum / closed`; null without a closed trade.
    pub average_pnl: Option<f64>,
    /// `win_pnl_sum / wins` and `loss_pnl_sum / losses`; null without one.
    pub average_win: Option<f64>,
    pub average_loss: Option<f64>,
    /// `average_win / -average_loss`; null unless there is a winner and a loser.
    pub payoff_ratio: Option<f64>,
    /// `holding_days_sum / closed`; null without a closed trade.
    pub average_days: Option<f64>,
}

impl TradeTotals {
    /// Adds one closed trade: its profit and loss and its calendar days held.
    pub(crate) fn close(&mut self, pnl: f64, days: u64) {
        self.closed += 1;
        self.pnl_sum += pnl;
        self.holding_days_sum += days;
        if pnl > 0.0 {
            self.wins += 1;
            self.win_pnl_sum += pnl;
        } else if pnl < 0.0 {
            self.losses += 1;
            self.loss_pnl_sum += pnl;
        }
    }

    /// Fills in the averages from the sums.
    pub(crate) fn finish(mut self, open: u64) -> TradeTotals {
        let per = |sum: f64, n: u64| (n > 0).then(|| sum / n as f64);
        self.open = open;
        self.average_pnl = per(self.pnl_sum, self.closed);
        self.average_win = per(self.win_pnl_sum, self.wins);
        self.average_loss = per(self.loss_pnl_sum, self.losses);
        self.payoff_ratio = match (self.average_win, self.average_loss) {
            (Some(win), Some(loss)) => Some(win / -loss),
            _ => None,
        };
        self.average_days = per(self.holding_days_sum as f64, self.closed);
        self
    }
}

/// The filled SELLs of one reason ([`Summary::sell_reasons`]), and the trades they closed
/// (a trade: from the first BUY of a holding to the `EXIT_ALL` that sold the rest).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SellReason {
    /// The operand's text, `exit` for an Exit taken as one, or `exit1`.
    pub reason: String,
    pub sells: u64,
    pub trades: u64,
    /// The closed trades that made money: proceeds after costs above the buys' with costs.
    pub wins: u64,
    /// The sum over the closed trades of proceeds over buys minus 1.
    pub trade_return_sum: f64,
}

/// A signal pending at the end of the period: decided at the last D, executed at the next
/// open (quantity-engine.md §4.4). The estimate is what the engine would do were the next
/// open the last close (none when it would not fill: no close, or no cash for one lot).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OpenOrder {
    pub order_id: u64,
    pub instrument_id: String,
    pub decision_time: String,
    pub direction: String,
    pub reason: String,
    /// The BUY's position in the purchase order.
    pub rank: Option<u32>,
    /// Shares (positive for both directions) and the fill price (slippage included).
    pub estimated_quantity: Option<u64>,
    pub estimated_price: Option<f64>,
}

/// One holding after the last day, with what the decisions read of it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OpenHolding {
    pub instrument_id: String,
    pub quantity: u64,
    /// The latest known close and the value at it.
    pub price: f64,
    pub market_value: f64,
    pub bars_held: u64,
    pub entry_price: f64,
    pub first_entry_price: f64,
    pub high_since_entry: f64,
    pub stage: u8,
}

/// An NDJSON record stream being appended, or one nobody reads ([`Stream::off`]).
pub(crate) struct Stream {
    out: Option<BufWriter<File>>,
}

impl Stream {
    pub(crate) fn create(dir: &Path, name: &str) -> io::Result<Stream> {
        Ok(Stream {
            out: Some(BufWriter::new(File::create(dir.join(name))?)),
        })
    }

    /// A stream that writes nothing.
    pub(crate) fn off() -> Stream {
        Stream { out: None }
    }

    /// Whether the records are written, for not making the ones that are not.
    pub(crate) fn is_on(&self) -> bool {
        self.out.is_some()
    }

    pub(crate) fn append(&mut self, record: &impl Serialize) -> io::Result<()> {
        let Some(out) = &mut self.out else {
            return Ok(());
        };
        serde_json::to_writer(&mut *out, record)?;
        out.write_all(b"\n")
    }

    /// Flushes the records; `durable`: they outlive the run, so they are synced too.
    pub(crate) fn finish(self, durable: bool) -> io::Result<()> {
        let Some(mut out) = self.out else {
            return Ok(());
        };
        out.flush()?;
        if durable {
            out.get_ref().sync_all()?;
        }
        Ok(())
    }
}

/// How the per-cell files of an area (`<role>.values`, `<role>.reasons` and
/// `qualification.bin`) are laid out: the period's days in blocks (the period's days split
/// into time windows by `qrp_data::month_windows`), one block after another, and in a block
/// the instruments' cells lane-major. A block is read as the day loop reaches it.
///
/// The blocks are the windows of the Preview's first evaluation of its roles (their output
/// days), which the evaluator gives before any lane, so that each window's cells are one
/// run per chunk of lanes. An evaluation's windows split its grid, which starts before the
/// period (warm-up, `start=`), and its months are absolute: blocks of the period's own
/// months would make a period within one window's months whose grid is longer than a window
/// one block here and two windows there, written lane by lane. Another evaluation into the
/// same layout (a later pass of a sweep, a set evaluated alone) may still split it
/// elsewhere: the writers place each window's cells at their place in these blocks,
/// whatever the window.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Layout {
    pub instruments: usize,
    pub days: usize,
    /// The first day of each block, ascending from 0.
    pub blocks: Vec<usize>,
}

impl Layout {
    /// The days of block `b`.
    pub(crate) fn block(&self, b: usize) -> Range<usize> {
        self.blocks[b]..self.blocks.get(b + 1).copied().unwrap_or(self.days)
    }

    /// The blocks that hold days `days` (not empty).
    pub(crate) fn blocks_of(&self, days: Range<usize>) -> Range<usize> {
        let first = self.blocks.partition_point(|start| *start <= days.start) - 1;
        first..self.blocks.partition_point(|start| *start < days.end)
    }

    /// The position of instrument `lane`'s cell of day `day` in the files.
    fn cell(&self, lane: usize, day: usize) -> usize {
        let block = self.block(self.blocks.partition_point(|start| *start <= day) - 1);
        self.instruments * block.start + lane * block.len() + (day - block.start)
    }

    /// The parts of days `days` in the blocks, in day order: each part's days (within one
    /// block) and the position in the files of lane 0's cell of its first day; lane `i`'s
    /// cells of the part follow from `at + i × block length`.
    fn parts(&self, days: Range<usize>) -> impl Iterator<Item = (Range<usize>, usize, usize)> {
        let first = self.blocks.partition_point(|start| *start <= days.start) - 1;
        (first..self.blocks.len())
            .map(|b| self.block(b))
            .take_while(move |block| block.start < days.end)
            .map(move |block| {
                let part = block.start.max(days.start)..block.end.min(days.end);
                let at = self.instruments * block.start + (part.start - block.start);
                (part, at, block.len())
            })
    }
}

/// One role's values over the output sessions, written as the evaluator produces them:
/// `<role>.values` holds little-endian f64 values and `<role>.reasons` one byte per value
/// (0 = known, k = `Reason::ALL[k - 1]`), both in the cell order of [`Layout`].
pub(crate) struct RoleWriter {
    ordered: Mutex<Ordered>,
    /// The same files, for lanes written at their place from any thread.
    values_at: File,
    reasons_at: File,
    layout: Layout,
    /// The cells written so far.
    written: AtomicU64,
    paths: (PathBuf, PathBuf),
}

/// The files' buffered writers for lanes that come in order, and the cell they are at.
struct Ordered {
    values: BufWriter<File>,
    reasons: BufWriter<File>,
    next: u64,
    /// One lane's bytes, reused.
    scratch: Vec<u8>,
}

fn map(path: &Path) -> io::Result<Mmap> {
    let file = File::open(path)?;
    // SAFETY: the file belongs to this preview's area and is not modified while mapped.
    unsafe { Mmap::map(&file) }
}

/// The buffer of a role's values file (its reasons file has an eighth of it): a sweep's
/// writers write about 100 KB per instrument and window, so that each write call moves many
/// lanes.
const WRITE_BUFFER: usize = 128 << 10;

/// `values` as little-endian bytes: the values' own bytes on a little-endian host, else
/// converted into `scratch`.
fn le_bytes<'a>(values: &'a [f64], scratch: &'a mut Vec<u8>) -> &'a [u8] {
    if cfg!(target_endian = "little") {
        // SAFETY: f64 has no padding and any byte pattern is a valid u8; the slice covers
        // exactly the values' memory, which is little-endian on this host.
        unsafe { std::slice::from_raw_parts(values.as_ptr().cast::<u8>(), size_of_val(values)) }
    } else {
        scratch.clear();
        for v in values {
            scratch.extend_from_slice(&v.to_le_bytes());
        }
        scratch
    }
}

/// The reason byte of a role cell.
/// The reason of a reason byte that is not 0 ([`reason_byte`]); 0 (a known value) has none,
/// and every caller reads the value instead.
pub(crate) fn reason_of(byte: u8) -> Reason {
    debug_assert_ne!(byte, 0, "a known value has no reason");
    Reason::ALL[usize::from(byte).saturating_sub(1)]
}

pub(crate) fn reason_byte(reason: Option<Reason>) -> u8 {
    reason.map_or(0, |r| {
        // `Reason::ALL` is in declaration order.
        debug_assert_eq!(Reason::ALL[r as usize], r);
        r as u8 + 1
    })
}

impl RoleWriter {
    /// The writer of a role's cells laid out as `layout`.
    pub(crate) fn create(dir: &Path, role: &str, layout: &Layout) -> io::Result<RoleWriter> {
        let paths = (
            dir.join(format!("{role}.values")),
            dir.join(format!("{role}.reasons")),
        );
        let (values, reasons) = (File::create(&paths.0)?, File::create(&paths.1)?);
        Ok(RoleWriter {
            values_at: values.try_clone()?,
            reasons_at: reasons.try_clone()?,
            ordered: Mutex::new(Ordered {
                values: BufWriter::with_capacity(WRITE_BUFFER, values),
                reasons: BufWriter::with_capacity(WRITE_BUFFER / 8, reasons),
                next: 0,
                scratch: Vec::new(),
            }),
            layout: layout.clone(),
            written: AtomicU64::new(0),
            paths,
        })
    }

    /// Writes one lane's cells of one window (in each block it covers); lanes that come
    /// one after another in the files are appended through one buffer.
    pub(crate) fn lane(&self, lane: &LaneOutput<'_>) -> io::Result<()> {
        let (values, reasons) = (lane.values, lane.reasons);
        if values.len() != reasons.len() {
            return Err(io::Error::other("lane values and reasons differ in length"));
        }
        let mut ordered = self.ordered.lock().unwrap_or_else(|e| e.into_inner());
        let ordered = &mut *ordered;
        let days = lane.first_day..lane.first_day + values.len();
        for (part, at, block) in self.layout.parts(days) {
            let at = (at + lane.position * block) as u64;
            let cells = part.start - lane.first_day..part.end - lane.first_day;
            if at != ordered.next {
                ordered.values.seek(SeekFrom::Start(at * 8))?;
                ordered.reasons.seek(SeekFrom::Start(at))?;
            }
            ordered
                .values
                .write_all(le_bytes(&values[cells.clone()], &mut ordered.scratch))?;
            ordered.scratch.clear();
            ordered
                .scratch
                .extend(reasons[cells].iter().map(|r| reason_byte(*r)));
            ordered.reasons.write_all(&ordered.scratch)?;
            ordered.next = at + part.len() as u64;
        }
        self.written
            .fetch_add(values.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    /// Writes consecutive lanes' cells of one window at their place (in each block it
    /// covers), from any thread.
    pub(crate) fn chunk(&self, chunk: &ChunkOutput<'_>) -> io::Result<()> {
        let (values, reasons) = (chunk.values, chunk.reasons);
        if values.len() != reasons.len() || chunk.lanes == 0 || values.len() % chunk.lanes != 0 {
            return Err(io::Error::other(
                "chunk values and reasons differ in length",
            ));
        }
        let len = values.len() / chunk.lanes;
        let days = chunk.first_day..chunk.first_day + len;
        let mut scratch = Vec::new();
        for (part, at, block) in self.layout.parts(days) {
            if part.len() == len && (len == block || chunk.lanes == 1) {
                // The window is one whole block (or one lane within a block): the chunk's cells are
                // consecutive there. A window shorter than its block leaves the other days'
                // cells between its lanes, so each lane is written at its place below.
                let at = (at + chunk.position * block) as u64;
                self.values_at
                    .write_all_at(le_bytes(values, &mut scratch), at * 8)?;
                scratch.clear();
                scratch.extend(reasons.iter().map(|r| reason_byte(*r)));
                self.reasons_at.write_all_at(&scratch, at)?;
                break;
            }
            let cells = part.start - chunk.first_day..part.end - chunk.first_day;
            for lane in 0..chunk.lanes {
                let at = (at + (chunk.position + lane) * block) as u64;
                let from = lane * len;
                let range = from + cells.start..from + cells.end;
                scratch.clear();
                self.values_at
                    .write_all_at(le_bytes(&values[range.clone()], &mut scratch), at * 8)?;
                scratch.clear();
                scratch.extend(reasons[range].iter().map(|r| reason_byte(*r)));
                self.reasons_at.write_all_at(&scratch, at)?;
            }
        }
        self.written
            .fetch_add(values.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    /// Removes the files of a role whose values are written elsewhere.
    pub(crate) fn discard(self) -> io::Result<()> {
        drop(self.ordered);
        fs::remove_file(&self.paths.0)?;
        fs::remove_file(&self.paths.1)
    }

    /// Flushes the files and checks that they hold `cells` cells.
    pub(crate) fn finish(self, cells: usize) -> io::Result<()> {
        let mut ordered = self.ordered.into_inner().unwrap_or_else(|e| e.into_inner());
        ordered.values.flush()?;
        ordered.reasons.flush()?;
        let (values, reasons) = (&self.values_at, &self.reasons_at);
        if self.written.into_inner() != cells as u64
            || values.metadata()?.len() != cells as u64 * 8
            || reasons.metadata()?.len() != cells as u64
        {
            return Err(io::Error::other("role file size differs from the lanes"));
        }
        Ok(())
    }
}

/// One role's files opened for the day loop, which reads them one block at a time.
pub(crate) struct RoleReader {
    values: File,
    reasons: File,
}

impl RoleReader {
    pub(crate) fn open(dir: &Path, role: &str) -> io::Result<RoleReader> {
        Ok(RoleReader {
            values: File::open(dir.join(format!("{role}.values")))?,
            reasons: File::open(dir.join(format!("{role}.reasons")))?,
        })
    }

    /// Maps block `days` (of `instruments` lanes) into `block`, unmapping the block it held.
    /// Only the block's pages are mapped, so that the day loop holds one block of each role
    /// at a time (macOS releases file pages on unmap only).
    pub(crate) fn read(
        &self,
        instruments: usize,
        days: Range<usize>,
        block: &mut RoleBlock,
    ) -> io::Result<()> {
        let (first, cells) = (instruments * days.start, instruments * days.len());
        *block = RoleBlock::default();
        *block = RoleBlock {
            values: map_range(&self.values, first as u64 * 8, cells * 8)?,
            reasons: map_range(&self.reasons, first as u64, cells)?,
            days: days.len(),
        };
        Ok(())
    }
}

/// `len` bytes of `file` from byte `offset` (any offset; the mapping starts at the page
/// holding it). `None` for no bytes.
fn map_range(file: &File, offset: u64, len: usize) -> io::Result<Option<Mmap>> {
    if len == 0 {
        return Ok(None);
    }
    if file.metadata()?.len() < offset + len as u64 {
        return Err(io::Error::other("role file is shorter than the block"));
    }
    // SAFETY: area files are written once before the day loop reads them and are not
    // modified while mapped.
    unsafe {
        memmap2::MmapOptions::new()
            .offset(offset)
            .len(len)
            .map(file)
    }
    .map(Some)
}

/// One block of a role's cells, mapped ([`RoleReader::read`]).
#[derive(Default)]
pub(crate) struct RoleBlock {
    values: Option<Mmap>,
    reasons: Option<Mmap>,
    days: usize,
}

impl RoleBlock {
    /// The value of lane `lane` on the block's day `day`: `Ok(value)` or `Err(reason)`.
    pub(crate) fn get(&self, lane: usize, day: usize) -> Result<f64, Reason> {
        self.lane(lane, day, 1).get(0)
    }

    /// Lane `lane`'s cells of the block's days `from..from + len`, for reading them in
    /// order.
    pub(crate) fn lane(&self, lane: usize, from: usize, len: usize) -> RoleLane<'_> {
        let cell = lane * self.days + from;
        let (values, reasons) = (
            self.values.as_deref().unwrap_or_default(),
            self.reasons.as_deref().unwrap_or_default(),
        );
        RoleLane {
            values: &values[cell * 8..(cell + len) * 8],
            reasons: &reasons[cell..cell + len],
        }
    }
}

/// Consecutive days of one lane of a role.
pub(crate) struct RoleLane<'a> {
    values: &'a [u8],
    reasons: &'a [u8],
}

impl<'a> RoleLane<'a> {
    /// The lane's value bytes (little-endian, one array per day; unknown values are NaN)
    /// and reason bytes (0 = known).
    pub(crate) fn cells(&self) -> (&'a [[u8; 8]], &'a [u8]) {
        let (values, rest) = self.values.as_chunks::<8>();
        debug_assert!(rest.is_empty());
        (values, self.reasons)
    }

    /// The value on the lane's `day`-th day: `Ok(value)` or `Err(reason)`.
    pub(crate) fn get(&self, day: usize) -> Result<f64, Reason> {
        match self.reasons[day] {
            0 => {
                let bytes: [u8; 8] = self.values[day * 8..day * 8 + 8]
                    .try_into()
                    .expect("8 bytes");
                Ok(f64::from_le_bytes(bytes))
            }
            code => Err(Reason::ALL[usize::from(code) - 1]),
        }
    }
}

/// A completed preview's area, read back for the detail views.
pub struct PreviewArea {
    dir: PathBuf,
    /// The rows of a page of the detail tables ([`PAGE_ROWS`] unless asked otherwise).
    page_rows: usize,
}

impl PreviewArea {
    /// Opens a completed area; an area without `summary.json` is incomplete
    /// (`io::ErrorKind::NotFound`).
    pub fn open(dir: &Path) -> io::Result<PreviewArea> {
        if !dir.join(SUMMARY).is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the preview area is incomplete or expired",
            ));
        }
        Ok(PreviewArea {
            dir: dir.to_owned(),
            page_rows: PAGE_ROWS,
        })
    }

    /// The same area, its detail tables read `rows` to a page (at least one).
    #[must_use]
    pub fn with_page_rows(mut self, rows: usize) -> PreviewArea {
        self.page_rows = rows.max(1);
        self
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn summary(&self) -> io::Result<Summary> {
        let text = fs::read(self.dir.join(SUMMARY))?;
        serde_json::from_slice(&text).map_err(io::Error::other)
    }

    fn records<T: DeserializeOwned>(&self, name: &str) -> io::Result<Vec<T>> {
        let file = BufReader::new(File::open(self.dir.join(name))?);
        file.lines()
            .map(|line| serde_json::from_str(&line?).map_err(io::Error::other))
            .collect()
    }

    /// Calls `each` with every record of `name`, in file order, one at a time.
    fn each<T: DeserializeOwned>(&self, name: &str, mut each: impl FnMut(T)) -> io::Result<()> {
        let file = BufReader::new(File::open(self.dir.join(name))?);
        for line in file.lines() {
            each(serde_json::from_str(&line?).map_err(io::Error::other)?);
        }
        Ok(())
    }

    /// Calls `each` with every resolved order, in resolution order (not held in memory).
    pub fn each_order(&self, each: impl FnMut(OrderRow)) -> io::Result<()> {
        self.each(ORDERS, each)
    }

    /// Calls `each` with every fill in execution order (not held in memory).
    pub fn each_fill(&self, each: impl FnMut(FillRow)) -> io::Result<()> {
        self.each(FILLS, each)
    }

    /// Resolved orders in `order_id` order.
    pub fn orders(&self) -> io::Result<Vec<OrderRow>> {
        let mut orders: Vec<OrderRow> = self.records(ORDERS)?;
        orders.sort_by_key(|o| o.order_id);
        Ok(orders)
    }

    /// Fills in execution order.
    pub fn fills(&self) -> io::Result<Vec<FillRow>> {
        self.records(FILLS)
    }

    /// The decision of instrument `lane` (of `instruments`, in id order) on the area's day
    /// `day`: its outcome code, `None` without a decision row.
    pub fn outcome(
        &self,
        instruments: usize,
        day: usize,
        lane: usize,
    ) -> io::Result<Option<&'static str>> {
        let mut byte = [0u8];
        File::open(self.dir.join(DECISIONS))?
            .read_exact_at(&mut byte, (day * instruments + lane) as u64)?;
        Ok(Outcome::of(byte[0]).map(Outcome::code))
    }

    pub fn share_adjustments(&self) -> io::Result<Vec<AdjustmentRow>> {
        self.records(ADJUSTMENTS)
    }

    /// One page of the volume records, in execution order; the day range applies to the
    /// session. `None` for an area written before the records existed.
    pub fn volume_limits_page(
        &self,
        filter: &Filter,
        page: usize,
    ) -> io::Result<Option<Page<VolumeLimitRow>>> {
        if !self.dir.join(VOLUME_LIMITS).exists() {
            return Ok(None);
        }
        self.page_of(VOLUME_LIMITS, page, |r: &VolumeLimitRow| {
            filter.day(&r.day) && filter.instrument(&r.instrument_id)
        })
        .map(Some)
    }

    pub fn equity_curve(&self) -> io::Result<Vec<EquityPoint>> {
        self.records(EQUITY)
    }

    /// Held positions at each valuation, in time and instrument order.
    pub fn holdings(&self) -> io::Result<Vec<HoldingRow>> {
        self.records(HOLDINGS)
    }

    pub fn contributions(&self) -> io::Result<Vec<Contribution>> {
        self.records(CONTRIBUTIONS)
    }

    /// Streams the records of `name` that `keep` accepts, without collecting the file.
    fn scan<T: DeserializeOwned>(
        &self,
        name: &str,
        mut keep: impl FnMut(&T) -> bool,
        mut each: impl FnMut(T),
    ) -> io::Result<()> {
        let file = BufReader::new(File::open(self.dir.join(name))?);
        for line in file.lines() {
            let record: T = serde_json::from_str(&line?).map_err(io::Error::other)?;
            if keep(&record) {
                each(record);
            }
        }
        Ok(())
    }

    fn page_of<T: DeserializeOwned>(
        &self,
        name: &str,
        page: usize,
        keep: impl FnMut(&T) -> bool,
    ) -> io::Result<Page<T>> {
        let skip = page.saturating_mul(self.page_rows);
        let mut total = 0;
        let mut rows = Vec::new();
        self.scan(name, keep, |record| {
            if total >= skip && rows.len() < self.page_rows {
                rows.push(record);
            }
            total += 1;
        })?;
        Ok(Page {
            page,
            page_rows: self.page_rows,
            total,
            rows,
        })
    }

    /// Fills (the trades table) in execution order.
    pub fn trades_page(&self, filter: &Filter, page: usize) -> io::Result<Page<FillRow>> {
        self.page_of(FILLS, page, |f: &FillRow| {
            filter.day(&f.fill_time) && filter.instrument(&f.instrument_id)
        })
    }

    /// Resolved orders in resolution order; the day range applies to the decision time.
    pub fn orders_page(&self, filter: &Filter, page: usize) -> io::Result<Page<OrderRow>> {
        self.page_of(ORDERS, page, |o: &OrderRow| {
            filter.day(&o.decision_time)
                && filter.instrument(&o.instrument_id)
                && filter.status.as_deref().is_none_or(|s| s == o.status)
        })
    }

    /// Per-instrument contributions of each valuation interval, one row per instrument.
    pub fn contributions_page(
        &self,
        filter: &Filter,
        page: usize,
    ) -> io::Result<Page<ContributionRow>> {
        let skip = page.saturating_mul(self.page_rows);
        let mut total = 0;
        let mut rows = Vec::new();
        self.scan(
            CONTRIBUTIONS,
            |c: &Contribution| filter.day(&c.as_of),
            |c| {
                for i in c.instruments {
                    if !filter.instrument(&i.instrument_id) {
                        continue;
                    }
                    if total >= skip && rows.len() < self.page_rows {
                        rows.push(ContributionRow {
                            as_of: c.as_of.clone(),
                            total_change: c.total_change,
                            cash_adjustment: c.cash_adjustment,
                            instrument: i,
                        });
                    }
                    total += 1;
                }
            },
        )?;
        Ok(Page {
            page,
            page_rows: self.page_rows,
            total,
            rows,
        })
    }

    /// Contributions added up per instrument over the valuation intervals in the day range,
    /// the largest contribution first (ties by instrument id), with the instrument's fills
    /// in the range. The instruments' contributions and the cash adjustment add up to the
    /// equity change of the range (final − initial equity for the whole period).
    pub fn instruments_page(&self, filter: &Filter, page: usize) -> io::Result<InstrumentTotals> {
        let mut totals: BTreeMap<String, InstrumentTotal> = BTreeMap::new();
        let (mut total_change, mut cash_adjustment) = (0.0, 0.0);
        self.scan(
            CONTRIBUTIONS,
            |c: &Contribution| filter.day(&c.as_of),
            |c| {
                total_change += c.total_change;
                cash_adjustment += c.cash_adjustment;
                for i in c.instruments {
                    let t = totals
                        .entry(i.instrument_id.clone())
                        .or_insert_with(|| InstrumentTotal::new(i.instrument_id));
                    t.contribution += i.contribution;
                    t.holding_value_change += i.holding_value_change;
                    t.trading_cashflow += i.trading_cashflow;
                    t.cost += i.cost;
                    t.quantity_after = i.quantity_after;
                }
            },
        )?;
        self.scan(
            FILLS,
            |f: &FillRow| filter.day(&f.fill_time),
            |f| {
                if let Some(t) = totals.get_mut(&f.instrument_id) {
                    if f.quantity > 0 {
                        t.buys += 1;
                    } else {
                        t.sells += 1;
                    }
                }
            },
        )?;
        let mut rows: Vec<InstrumentTotal> = totals
            .into_values()
            .filter(|t| filter.instrument(&t.instrument_id))
            .collect();
        rows.sort_by(|a, b| {
            b.contribution
                .total_cmp(&a.contribution)
                .then_with(|| a.instrument_id.cmp(&b.instrument_id))
        });
        Ok(InstrumentTotals {
            page: paged(rows.into_iter(), page, self.page_rows),
            total_change,
            cash_adjustment,
        })
    }

    /// Held positions at each valuation.
    pub fn holdings_page(&self, filter: &Filter, page: usize) -> io::Result<Page<HoldingRow>> {
        self.page_of(HOLDINGS, page, |h: &HoldingRow| {
            filter.day(&h.as_of) && filter.instrument(&h.instrument_id)
        })
    }

    fn decisions(&self) -> io::Result<Decisions> {
        let meta: Meta =
            serde_json::from_slice(&fs::read(self.dir.join(META))?).map_err(io::Error::other)?;
        let days = meta.sessions.len();
        let decisions = Decisions {
            qualification: map(&self.dir.join(QUALIFICATION))?,
            decisions: map(&self.dir.join(DECISIONS))?,
            filter: if meta.has_filter {
                Some(RoleFile::open(&self.dir, "filter")?)
            } else {
                None
            },
            entry: RoleFile::open(&self.dir, "entry")?,
            selection: if meta.has_selection {
                Some(RoleFile::open(&self.dir, "selection")?)
            } else {
                None
            },
            exit: RoleFile::open(&self.dir, "exit")?,
            positions: match File::open(self.dir.join(POSITIONS)) {
                Ok(file) => {
                    // A run that adds lots has a line per lot: the decision row shows the
                    // first held (the lowest number).
                    let mut positions = HashMap::new();
                    for line in BufReader::new(file).lines() {
                        let record: PositionRecord =
                            serde_json::from_str(&line?).map_err(io::Error::other)?;
                        positions.entry((record.day, record.lane)).or_insert(record);
                    }
                    positions
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
                Err(e) => return Err(e),
            },
            layout: Layout {
                instruments: meta.instruments.len(),
                days,
                blocks: meta.blocks.clone(),
            },
            meta,
        };
        let cells = decisions.meta.instruments.len() * days;
        let blocks = &decisions.layout.blocks;
        let laid_out = (days == 0 && blocks.is_empty())
            || (blocks.first() == Some(&0) && blocks.is_sorted() && blocks.last() < Some(&days));
        if !laid_out || decisions.qualification.len() != cells || decisions.decisions.len() != cells
        {
            return Err(io::Error::other(
                "decision files differ from the area's size",
            ));
        }
        Ok(decisions)
    }

    /// The decisions table: rows by observation day, then instrument id.
    pub fn decisions_page(&self, filter: &Filter, page: usize) -> io::Result<Page<DecisionRow>> {
        let d = self.decisions()?;
        let lanes: Vec<usize> = match &filter.instrument_id {
            Some(id) => d
                .meta
                .instruments
                .binary_search(id)
                .map(|i| vec![i])
                .unwrap_or_default(),
            None => (0..d.meta.instruments.len()).collect(),
        };
        let days: Vec<usize> = (0..d.meta.sessions.len())
            .filter(|&k| filter.day(&d.meta.sessions[k]))
            .collect();
        let n = d.meta.instruments.len();
        let present = days
            .iter()
            .flat_map(|&k| lanes.iter().map(move |&i| (i, k)))
            .filter(|&(i, k)| {
                Outcome::of(d.decisions[k * n + i]).is_some_and(|o| {
                    filter
                        .outcome
                        .as_deref()
                        .is_none_or(|code| o.code() == code)
                })
            });
        let positions = paged(present, page, self.page_rows);
        Ok(Page {
            page: positions.page,
            page_rows: positions.page_rows,
            total: positions.total,
            rows: positions
                .rows
                .into_iter()
                .filter_map(|(i, k)| d.row(i, k))
                .collect(),
        })
    }

    /// Every decision row of the last observation day, by instrument id.
    pub fn last_day_decisions(&self) -> io::Result<Vec<DecisionRow>> {
        let d = self.decisions()?;
        let Some(k) = d.meta.sessions.len().checked_sub(1) else {
            return Ok(Vec::new());
        };
        Ok((0..d.meta.instruments.len())
            .filter_map(|i| d.row(i, k))
            .collect())
    }

    /// One instrument's decisions (at most [`INSTRUMENT_DECISIONS`], the earliest days)
    /// and whether more were left out.
    pub fn instrument_decisions(
        &self,
        instrument_id: &str,
    ) -> io::Result<(Vec<DecisionRow>, bool)> {
        let d = self.decisions()?;
        let Ok(i) = d.meta.instruments.binary_search(&instrument_id.to_owned()) else {
            return Ok((Vec::new(), false));
        };
        let mut rows = Vec::new();
        let mut more = false;
        for k in 0..d.meta.sessions.len() {
            if let Some(row) = d.row(i, k) {
                if rows.len() == INSTRUMENT_DECISIONS {
                    more = true;
                    break;
                }
                rows.push(row);
            }
        }
        Ok((rows, more))
    }

    /// One instrument's fills.
    pub fn instrument_fills(&self, instrument_id: &str) -> io::Result<Vec<FillRow>> {
        let mut out = Vec::new();
        self.scan(
            FILLS,
            |f: &FillRow| f.instrument_id == instrument_id,
            |f| out.push(f),
        )?;
        Ok(out)
    }

    /// The first and last observation day of the period.
    pub fn period(&self) -> io::Result<(String, String)> {
        let meta: Meta =
            serde_json::from_slice(&fs::read(self.dir.join(META))?).map_err(io::Error::other)?;
        match (meta.sessions.first(), meta.sessions.last()) {
            (Some(first), Some(last)) => Ok((first.clone(), last.clone())),
            _ => Err(io::Error::other("the area has no sessions")),
        }
    }
}

/// One instrument's line of a valuation interval's contribution.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ContributionRow {
    pub as_of: String,
    pub total_change: f64,
    pub cash_adjustment: f64,
    #[serde(flatten)]
    pub instrument: InstrumentContribution,
}

/// One instrument's contributions added up over a day range (the instruments table).
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct InstrumentTotal {
    pub instrument_id: String,
    pub contribution: f64,
    pub holding_value_change: f64,
    pub trading_cashflow: f64,
    pub cost: f64,
    /// Filled BUYs and SELLs in the range.
    pub buys: u64,
    pub sells: u64,
    /// The quantity held at the range's last valuation that included the instrument.
    pub quantity_after: f64,
}

impl InstrumentTotal {
    fn new(instrument_id: String) -> InstrumentTotal {
        InstrumentTotal {
            instrument_id,
            contribution: 0.0,
            holding_value_change: 0.0,
            trading_cashflow: 0.0,
            cost: 0.0,
            buys: 0,
            sells: 0,
            quantity_after: 0.0,
        }
    }
}

/// One page of the instruments table, with the range's equity change and the cash
/// adjustment that is not any instrument's.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct InstrumentTotals {
    #[serde(flatten)]
    pub page: Page<InstrumentTotal>,
    pub total_change: f64,
    pub cash_adjustment: f64,
}

/// What the area needs to read its binary files back: the lane order (instrument ids,
/// ascending) and the observation days of the period.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct Meta {
    pub instruments: Vec<String>,
    pub sessions: Vec<String>,
    pub has_filter: bool,
    /// The Strategy has a Selection (its cells are in the `selection` file). Written only
    /// then, so that the area of a Strategy without one is what it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_selection: bool,
    /// The first day of each block of the per-cell files ([`Layout`]).
    pub blocks: Vec<usize>,
    /// The Exit reads the held position: its cells are in [`POSITIONS`] (held instruments
    /// only), not in the Exit file.
    #[serde(default)]
    pub exit_positional: bool,
    /// With [`Meta::exit_positional`]: the Exit file holds the Exit of the market (the one
    /// an instrument not held is decided by), so a row of an instrument not held reads it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exit_market: bool,
    /// The Strategy has an exit1 (its cells are in [`POSITIONS`]).
    #[serde(default)]
    pub has_exit1: bool,
    /// The texts of the top-level `|` operands of the Exit that reads the held position.
    #[serde(default)]
    pub exit_terms: Vec<String>,
}

/// A cell of [`PositionRecord`]: the value, or the reason byte of why it is unknown
/// ([`reason_byte`]).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct CellRecord(pub Option<f64>, pub u8);

impl CellRecord {
    pub(crate) fn of(cell: Result<f64, Reason>) -> CellRecord {
        match cell {
            Ok(v) => CellRecord(Some(v), 0),
            Err(reason) => CellRecord(None, reason_byte(Some(reason))),
        }
    }

    fn value(self) -> RoleValue {
        RoleValue {
            value: self.0,
            reason: (self.1 != 0).then(|| reason_of(self.1).code()),
        }
    }
}

/// One held instrument's decision at D that read the position ([`POSITIONS`], a line per
/// instrument and day in day order): the Exit's and exit1's cells and what the decision
/// read of the position.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct PositionRecord {
    pub day: usize,
    pub lane: usize,
    /// The lot (a run that adds lots has a line per lot held; otherwise 0, not written).
    #[serde(default, skip_serializing_if = "is_first_lot")]
    pub lot: u16,
    /// The Exit that reads the held position (absent otherwise), and its `|` operands.
    pub exit: Option<CellRecord>,
    pub terms: Vec<CellRecord>,
    /// The exit1, when the decision evaluated it (the first stage not sold yet, two lots or
    /// more).
    pub exit1: Option<CellRecord>,
    pub bars_held: u64,
    pub entry_price: f64,
    pub first_entry_price: f64,
    pub high_since_entry: Option<f64>,
    pub lots: u64,
    pub stage: u8,
}

fn is_first_lot(lot: &u16) -> bool {
    *lot == 0
}

/// What a decision row shows of the held position (strategy.md §3.3).
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct PositionView {
    pub bars_held: u64,
    pub entry_price: f64,
    pub first_entry_price: f64,
    pub high_since_entry: Option<f64>,
    pub lots: u64,
    pub stage: u8,
    /// The Exit's top-level `|` operands and their values (empty when the Exit is not an
    /// `|`, or does not read the position).
    pub exit_terms: Vec<TermValue>,
}

/// One operand of an Exit's top-level `|`.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct TermValue {
    pub text: String,
    #[serde(flatten)]
    pub value: RoleValue,
}

pub(crate) const QUALIFICATIONS: [QualificationReason; 13] = [
    QualificationReason::ClassificationCoverageUnavailable,
    QualificationReason::ClassificationAmbiguous,
    QualificationReason::UnitRuleOutsideApplicability,
    QualificationReason::UnsupportedClassificationUnitRule,
    QualificationReason::ClassificationCodeBindingMismatch,
    QualificationReason::PriceCoverageUnavailable,
    QualificationReason::PriceUnitContractUnavailable,
    QualificationReason::InsufficientGrossBudget,
    QualificationReason::Qualified,
    // After `Qualified`: the bytes of an earlier Preview's `qualification.bin` keep their
    // meaning.
    QualificationReason::DelistingAnnounced,
    QualificationReason::MarketNotSelected,
    QualificationReason::SupervisionDesignated,
    QualificationReason::PriceOutsideBand,
];

pub(crate) fn qualification_byte(reason: QualificationReason) -> u8 {
    QUALIFICATIONS
        .iter()
        .position(|r| *r == reason)
        .expect("listed") as u8
}

/// The outcome of one instrument's row on one decision day (the decisions table).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    /// Entry allowed: a ranked purchase signal.
    Candidate = 1,
    /// Not qualified on S (the qualification reason says why).
    NotQualified = 2,
    /// One unit at S's close plus costs is more than the cash at D (pre-selection).
    InsufficientCurrentCash = 3,
    FilterNotMatched = 4,
    FilterInputUnavailable = 5,
    EntryInputUnavailable = 6,
    EntryBelowThreshold = 7,
    /// Entry reached the threshold but Exit is true on the same D.
    ExitConditionMatched = 8,
    /// Held or pending without a price row on S (carried, valued at the last close).
    PriceRowMissing = 9,
    /// Held or pending, and Exit is true: the whole quantity is sold (Exit before Entry).
    ExitSell = 10,
    /// Qualified, and Exit could not be computed (a reason other than root input absence):
    /// not bought, and a holding is not sold (user decision 2026-10-22).
    ExitInputUnavailable = 11,
    /// Held, the Exit does not hold and the exit1 does: half of the lots are sold (the
    /// first stage of a two-stage Exit, strategy.md §4.5).
    ExitStage1 = 12,
    /// A BUY the holding limit does not let the day submit: no slot is free, or the
    /// instrument is held (no adds under the limit; strategy.md §2.1).
    PositionLimitReached = 13,
    /// A BUY passed over under the holding limit: one lot at S's close costs more than the
    /// even share of the cash (or the cap per instrument), and the next candidate took its
    /// slot.
    AllocationShareInsufficient = 14,
    /// Held, and a delisting notice is usable: the whole holding is sold at the next open
    /// (the Exit did not sell it; strategy.md §4.3a).
    DelistingSell = 15,
    /// A purchase candidate a person passed over in a practice (docs/spec/practice.md).
    HumanPassed = 16,
    /// A purchase candidate the person was not asked about (the free slots were full, or the
    /// person stood aside).
    HumanUnasked = 17,
    /// Entry allowed, and the Selection is not true (strategy.md §4.3): not bought.
    SelectionNotMatched = 18,
    /// Entry allowed, and the Selection could not be computed (or is NULL): not bought.
    SelectionInputUnavailable = 19,
    /// The day submits no BUY (the run was given the day as one on which only SELLs are
    /// decided): an instrument that could have been bought is left out unread, and a held
    /// instrument that is not sold is kept.
    BuysHalted = 20,
    /// The second, third and fourth stages of a staged Exit sell (as `ExitStage1` the first).
    ExitStage2 = 21,
    ExitStage3 = 22,
    ExitStage4 = 23,
}

/// Every decision outcome code, in the order of the decision byte.
pub const OUTCOME_CODES: [&str; 23] = [
    "CANDIDATE",
    "NOT_QUALIFIED",
    "INSUFFICIENT_CURRENT_CASH",
    "FILTER_NOT_MATCHED",
    "FILTER_INPUT_UNAVAILABLE",
    "ENTRY_INPUT_UNAVAILABLE",
    "ENTRY_BELOW_THRESHOLD",
    "EXIT_CONDITION_MATCHED",
    "PRICE_ROW_MISSING",
    "EXIT_SELL",
    "EXIT_INPUT_UNAVAILABLE",
    "EXIT_STAGE1",
    "POSITION_LIMIT_REACHED",
    "ALLOCATION_SHARE_INSUFFICIENT",
    "DELISTING_SELL",
    "HUMAN_PASSED",
    "HUMAN_UNASKED",
    "SELECTION_NOT_MATCHED",
    "SELECTION_INPUT_UNAVAILABLE",
    "BUYS_HALTED",
    "EXIT_STAGE2",
    "EXIT_STAGE3",
    "EXIT_STAGE4",
];

/// The held-or-pending (when D's decision is made) flag of a decision byte.
pub(crate) const HELD: u8 = 0x80;

impl Outcome {
    pub fn code(self) -> &'static str {
        OUTCOME_CODES[self as usize - 1]
    }

    /// Whether the decision read the Selection: only an Entry that allowed the buy does (strategy.md
    /// §4.3). A row it left out (the Filter, the Entry, the cash, the Exit decided first) shows
    /// the Selection as not evaluated, whatever the stored cell holds.
    fn read_selection(self) -> bool {
        matches!(
            self,
            Outcome::Candidate
                | Outcome::SelectionNotMatched
                | Outcome::SelectionInputUnavailable
                | Outcome::PositionLimitReached
                | Outcome::AllocationShareInsufficient
                | Outcome::HumanPassed
                | Outcome::HumanUnasked
        )
    }

    /// The outcome of the stage sold next, `stage` being the stages sold (0 for the first).
    pub(crate) fn stage(stage: u8) -> Outcome {
        match stage {
            0 => Outcome::ExitStage1,
            1 => Outcome::ExitStage2,
            2 => Outcome::ExitStage3,
            _ => Outcome::ExitStage4,
        }
    }

    fn of(byte: u8) -> Option<Outcome> {
        Some(match byte & !HELD {
            1 => Outcome::Candidate,
            2 => Outcome::NotQualified,
            3 => Outcome::InsufficientCurrentCash,
            4 => Outcome::FilterNotMatched,
            5 => Outcome::FilterInputUnavailable,
            6 => Outcome::EntryInputUnavailable,
            7 => Outcome::EntryBelowThreshold,
            8 => Outcome::ExitConditionMatched,
            9 => Outcome::PriceRowMissing,
            10 => Outcome::ExitSell,
            11 => Outcome::ExitInputUnavailable,
            12 => Outcome::ExitStage1,
            13 => Outcome::PositionLimitReached,
            14 => Outcome::AllocationShareInsufficient,
            15 => Outcome::DelistingSell,
            16 => Outcome::HumanPassed,
            17 => Outcome::HumanUnasked,
            18 => Outcome::SelectionNotMatched,
            19 => Outcome::SelectionInputUnavailable,
            20 => Outcome::BuysHalted,
            21 => Outcome::ExitStage2,
            22 => Outcome::ExitStage3,
            23 => Outcome::ExitStage4,
            _ => return None,
        })
    }
}

/// A role value of a decision row: the value, or why it is unknown.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct RoleValue {
    pub value: Option<f64>,
    pub reason: Option<&'static str>,
}

/// One row of the decisions table (strategy.md §3.3): S and D qualification, the role
/// values and why the instrument was or was not a purchase candidate.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct DecisionRow {
    pub observation_day: String,
    pub decision_time: String,
    pub instrument_id: String,
    /// Candidate qualification on S (`QUALIFIED` or the reason).
    pub qualification: &'static str,
    /// Order qualification at D. With the current Data Plane it is decided from the same
    /// values as the candidate qualification (strategy.md §4.3).
    pub order_qualification: &'static str,
    pub filter: Option<RoleValue>,
    pub entry: RoleValue,
    /// Present when the Strategy has a Selection; read for a row the Entry allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<RoleValue>,
    /// An Exit that reads the held position is computed for held instruments only: on
    /// other rows it has no value and no reason.
    pub exit: RoleValue,
    /// Present when the Strategy has an exit1; computed only for a held position that has
    /// not sold its first stage and holds two lots or more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit1: Option<RoleValue>,
    /// Held or with a pending order when D's decision is made.
    pub held: bool,
    /// What the decision read of the held position, when it read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<PositionView>,
    pub outcome: &'static str,
    /// Whether this row was used for the quantity decision (always, while S and D are one
    /// to one).
    pub adopted: bool,
}

/// One page of a detail table.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Page<T> {
    pub page: usize,
    pub page_rows: usize,
    pub total: usize,
    pub rows: Vec<T>,
}

/// A detail table's filter: JST days (inclusive), one instrument, an order status.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Filter {
    pub from: Option<String>,
    pub to: Option<String>,
    pub instrument_id: Option<String>,
    pub status: Option<String>,
    /// A decision outcome code ([`OUTCOME_CODES`]); only the decisions table reads it.
    pub outcome: Option<String>,
}

impl Filter {
    /// Whether a timestamp (`YYYY-MM-DDT...Z`) falls in the day range. Every time the
    /// Preview writes is 00:00Z (09:00 JST) or 09:00Z (18:00 JST), so its UTC date is its
    /// JST date.
    fn day(&self, time: &str) -> bool {
        let day = &time[..10.min(time.len())];
        self.from.as_deref().is_none_or(|f| day >= f) && self.to.as_deref().is_none_or(|t| day <= t)
    }

    fn instrument(&self, id: &str) -> bool {
        self.instrument_id.as_deref().is_none_or(|i| i == id)
    }
}

fn paged<T>(rows: impl Iterator<Item = T>, page: usize, page_rows: usize) -> Page<T> {
    let skip = page.saturating_mul(page_rows);
    let mut total = 0;
    let mut out = Vec::new();
    for row in rows {
        if total >= skip && out.len() < page_rows {
            out.push(row);
        }
        total += 1;
    }
    Page {
        page,
        page_rows,
        total,
        rows: out,
    }
}

/// A completed area's role files, memory-mapped for reading decision rows.
struct RoleFile {
    values: Mmap,
    reasons: Mmap,
}

impl RoleFile {
    fn open(dir: &Path, role: &str) -> io::Result<RoleFile> {
        Ok(RoleFile {
            values: map(&dir.join(format!("{role}.values")))?,
            reasons: map(&dir.join(format!("{role}.reasons")))?,
        })
    }

    fn value(&self, layout: &Layout, lane: usize, day: usize) -> RoleValue {
        let cell = layout.cell(lane, day);
        let lane = RoleLane {
            values: &self.values[cell * 8..cell * 8 + 8],
            reasons: &self.reasons[cell..cell + 1],
        };
        match lane.get(0) {
            Ok(v) => RoleValue {
                value: Some(v),
                reason: None,
            },
            Err(reason) => RoleValue {
                value: None,
                reason: Some(reason.code()),
            },
        }
    }
}

/// A role value the decision did not compute.
const NOT_EVALUATED: RoleValue = RoleValue {
    value: None,
    reason: None,
};

/// The binary files of a completed area, memory-mapped for reading decision rows.
struct Decisions {
    meta: Meta,
    qualification: Mmap,
    decisions: Mmap,
    filter: Option<RoleFile>,
    entry: RoleFile,
    selection: Option<RoleFile>,
    exit: RoleFile,
    layout: Layout,
    /// [`POSITIONS`] by (day, lane).
    positions: HashMap<(usize, usize), PositionRecord>,
}

impl Decisions {
    fn row(&self, i: usize, k: usize) -> Option<DecisionRow> {
        let n = self.meta.instruments.len();
        let byte = self.decisions[k * n + i];
        let outcome = Outcome::of(byte)?;
        let qualification =
            QUALIFICATIONS[usize::from(self.qualification[self.layout.cell(i, k)])].code();
        let day = &self.meta.sessions[k];
        let record = self.positions.get(&(k, i));
        Some(DecisionRow {
            observation_day: day.clone(),
            decision_time: format!("{day}T09:00:00Z"),
            instrument_id: self.meta.instruments[i].clone(),
            qualification,
            order_qualification: qualification,
            filter: self.filter.as_ref().map(|f| f.value(&self.layout, i, k)),
            entry: self.entry.value(&self.layout, i, k),
            selection: self.selection.as_ref().map(|f| {
                if outcome.read_selection() {
                    f.value(&self.layout, i, k)
                } else {
                    NOT_EVALUATED
                }
            }),
            exit: if self.meta.exit_positional {
                match record.and_then(|r| r.exit) {
                    Some(cell) => cell.value(),
                    None if self.meta.exit_market => self.exit.value(&self.layout, i, k),
                    None => NOT_EVALUATED,
                }
            } else {
                self.exit.value(&self.layout, i, k)
            },
            exit1: self.meta.has_exit1.then(|| {
                record
                    .and_then(|r| r.exit1)
                    .map_or(NOT_EVALUATED, CellRecord::value)
            }),
            held: byte & HELD != 0,
            position: record.map(|r| PositionView {
                bars_held: r.bars_held,
                entry_price: r.entry_price,
                first_entry_price: r.first_entry_price,
                high_since_entry: r.high_since_entry,
                lots: r.lots,
                stage: r.stage,
                exit_terms: self
                    .meta
                    .exit_terms
                    .iter()
                    .zip(&r.terms)
                    .map(|(text, cell)| TermValue {
                        text: text.clone(),
                        value: cell.value(),
                    })
                    .collect(),
            }),
            outcome: outcome.code(),
            adopted: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run by Miri too (scripts/check-memory.sh): the bytes are the values' own.
    #[test]
    fn miri_the_bytes_of_values_are_their_little_endian_bytes() {
        let values = [0.0, -1.5, f64::NAN, f64::INFINITY, 1e-300];
        let mut scratch = Vec::new();
        let bytes = le_bytes(&values, &mut scratch);
        let expected: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(bytes, expected);
        assert_eq!(le_bytes(&[], &mut Vec::new()), &[] as &[u8]);
    }

    /// Writes `lanes` lanes over windows of `window` days through [`RoleWriter::chunk`],
    /// in chunks of `per_chunk` lanes, and reads every cell back.
    fn round_trip(lanes: usize, blocks: Vec<usize>, days: usize, window: usize, per_chunk: usize) {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout {
            instruments: lanes,
            days,
            blocks,
        };
        let value = |lane: usize, day: usize| (lane * 1000 + day) as f64;
        let writer = RoleWriter::create(dir.path(), "entry", &layout).unwrap();
        for first_day in (0..days).step_by(window) {
            let len = window.min(days - first_day);
            for position in (0..lanes).step_by(per_chunk) {
                let count = per_chunk.min(lanes - position);
                let values: Vec<f64> = (position..position + count)
                    .flat_map(|lane| (first_day..first_day + len).map(move |day| value(lane, day)))
                    .collect();
                let reasons = vec![None; values.len()];
                let chunk = ChunkOutput {
                    position,
                    lanes: count,
                    first_day,
                    values: &values,
                    reasons: &reasons,
                };
                writer.chunk(&chunk).unwrap();
            }
        }
        writer.finish(lanes * days).unwrap();
        let reader = RoleReader::open(dir.path(), "entry").unwrap();
        let mut block = RoleBlock::default();
        for b in 0..layout.blocks.len() {
            let range = layout.block(b);
            reader.read(lanes, range.clone(), &mut block).unwrap();
            for lane in 0..lanes {
                for day in range.clone() {
                    assert_eq!(
                        block.get(lane, day - range.start),
                        Ok(value(lane, day)),
                        "lane {lane} day {day}"
                    );
                }
            }
        }
    }

    #[test]
    fn chunks_of_windows_shorter_than_the_block_land_at_each_lanes_place() {
        // 65 lanes, one stored block of 4 days, evaluated 2 days at a time.
        round_trip(65, vec![0], 4, 2, 65);
        round_trip(65, vec![0], 4, 2, 16);
        // Windows crossing block boundaries, and windows equal to the blocks.
        round_trip(7, vec![0, 3, 8], 10, 4, 3);
        round_trip(7, vec![0, 4, 8], 10, 4, 7);
        round_trip(1, vec![0], 4, 2, 1);
    }
}
