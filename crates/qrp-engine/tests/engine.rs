//! The hand-computed examples of quantity-engine.md §7 and the rules of §4.2–4.6.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    AddBuy, Allocation, At, Bar, BuyGate, BuyHold, Candidate, Choice, Costs, Decimal, Direction,
    Engine, EngineError, FactorRow, Fees, GateAnswer, GateCandidate, GateDay, GateHandle,
    Instrument, Quotes, Sizing, Status, Submission, Withheld, upper_limit,
};

const A: Instrument = 0;
const B: Instrument = 1;
const C: Instrument = 2;
const D: Instrument = 3;

fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

fn cash(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn no_costs() -> Costs {
    Costs {
        commission_rate: 0.0,
        slippage_bps: 0.0,
        withholding_tax: false,
    }
}

#[derive(Default)]
struct Session {
    bars: HashMap<Instrument, Bar>,
    factors: HashMap<Instrument, FactorRow>,
    halted: bool,
}

impl Session {
    fn bar(mut self, i: Instrument, open: f64, close: f64) -> Session {
        self.bars.insert(
            i,
            Bar {
                open,
                high: open.max(close),
                low: open.min(close),
                close,
            },
        );
        self.factors.entry(i).or_insert(FactorRow::Value(1.0));
        self
    }

    fn factor(mut self, i: Instrument, factor: FactorRow) -> Session {
        self.factors.insert(i, factor);
        self
    }

    /// The exchange traded nothing all session (no row, and said so).
    fn halted(mut self) -> Session {
        self.halted = true;
        self
    }
}

impl Quotes for Session {
    fn bar(&self, i: Instrument) -> Option<Bar> {
        self.bars.get(&i).copied()
    }

    fn factor(&self, i: Instrument) -> FactorRow {
        self.factors.get(&i).copied().unwrap_or(FactorRow::Absent)
    }

    fn market_halted(&self) -> bool {
        self.halted
    }
}

fn buy(i: Instrument, rank: u32) -> Candidate {
    Candidate {
        instrument: i,
        exit: Some(false),
        buy_rank: Some(rank),
        exit1: false,
        delisting: false,
    }
}

fn hold(i: Instrument, exit: Option<bool>) -> Candidate {
    Candidate {
        instrument: i,
        exit,
        buy_rank: None,
        exit1: false,
        delisting: false,
    }
}

fn everywhere(_: Instrument) -> bool {
    true
}

#[test]
fn buy_quantity_price_fee_and_cash_with_costs() {
    let costs = Costs {
        commission_rate: 0.01,
        slippage_bps: 10.0,
        withholding_tax: false,
    };
    let mut engine = Engine::new(cash("100000"), costs, 100).unwrap();
    // Pre-selection at D uses the latest known price (S close 100), never the next open.
    assert!(engine.affordable(0, 100.0).unwrap());
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let opening = engine
        .open(day(1), &Session::default().bar(A, 120.0, 121.0))
        .unwrap();
    let order = &opening.orders[0];
    let fill = order.fill.unwrap();
    assert_eq!(
        (fill.quantity, fill.price, fill.cost),
        (800, 120.12, 960.96)
    );
    assert_eq!(engine.cash().normalize().to_string(), "2943.04");
    assert_eq!(order.cash_before, Some(100000.0));
    assert_eq!(order.cash_after, Some(2943.04));
    assert_eq!(order.submission, Submission::EntryNew);
    assert_eq!(order.status, Status::Filled);
    assert_eq!(order.resolution.at, At::Open);
    assert_eq!(order.resolution.to_string(), "2024-06-04T00:00:00Z");
}

#[test]
fn the_pre_selection_needs_the_cash_to_buy_the_minimum_lots() {
    // One lot at 100 costs 10,000.
    let engine = Engine::new(cash("45000"), no_costs(), 100).unwrap();
    assert!(engine.affordable(0, 100.0).unwrap());
    let four = engine.with_preselect_lots(4);
    assert!(four.affordable(0, 100.0).unwrap());
    assert!(
        !four
            .clone()
            .with_preselect_lots(5)
            .affordable(0, 100.0)
            .unwrap()
    );
    assert!(!four.clearly_affordable(120.0));
}

#[test]
fn entry_add_then_exit_all_without_costs() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let first = engine
        .open(day(1), &Session::default().bar(A, 3.1, 0.5))
        .unwrap();
    assert_eq!(first.orders[0].fill.unwrap().quantity, 300);
    assert_eq!(engine.cash().to_string(), "70.0");
    engine.close(&Session::default().bar(A, 3.1, 0.5)).unwrap();
    assert!(engine.affordable(0, 0.5).unwrap());
    engine.decide(day(1), &[buy(A, 1)], everywhere).unwrap();
    let second = engine
        .open(day(2), &Session::default().bar(A, 0.5, 0.6))
        .unwrap();
    assert_eq!(second.orders[0].submission, Submission::EntryAdd);
    assert_eq!(second.orders[0].fill.unwrap().quantity, 100);
    assert_eq!(engine.cash().to_string(), "20.0");
    engine.close(&Session::default().bar(A, 0.5, 0.6)).unwrap();
    engine
        .decide(day(2), &[hold(A, Some(true))], everywhere)
        .unwrap();
    let third = engine
        .open(day(3), &Session::default().bar(A, 2.0, 2.0))
        .unwrap();
    let sell = &third.orders[0];
    assert_eq!(sell.direction, Direction::Sell);
    assert_eq!(sell.submission, Submission::ExitAll);
    assert_eq!(sell.fill.unwrap().quantity, -400);
    assert_eq!(engine.cash().to_string(), "820.0");
    assert_eq!(engine.holding(A), None);
    let valuation = engine.valuate().unwrap();
    assert_eq!(valuation.equity - 1000.0, -180.0);
    // Order ids belong to the D-time intents, in order.
    let ids: Vec<u64> = [&first, &second, &third]
        .iter()
        .map(|o| o.orders[0].order_id)
        .collect();
    assert_eq!(ids, vec![1, 2, 3]);
}

/// The exchange carried none of the orders accepted before an all-day halt into the later
/// days (known-limits K37): a SELL decided before the session is cancelled at its open and the
/// holding goes on; without the halt, a session with no row only waits, and the SELL fills at
/// the next session's open.
#[test]
fn an_order_accepted_before_an_all_day_halt_is_not_carried() {
    for halted in [false, true] {
        let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
        engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
        engine
            .open(day(1), &Session::default().bar(A, 3.0, 3.0))
            .unwrap();
        engine.close(&Session::default().bar(A, 3.0, 3.0)).unwrap();
        // The Exit is decided at the close of day 1, for the open of day 2.
        engine
            .decide(day(1), &[hold(A, Some(true))], everywhere)
            .unwrap();
        let mut empty = Session::default();
        if halted {
            empty = empty.halted();
        }
        let second = engine.open(day(2), &empty).unwrap();
        assert!(second.orders.iter().all(|o| o.fill.is_none()));
        engine.close(&empty).unwrap();
        if halted {
            // The order is a cancelled one, nothing is pending, and the holding goes on.
            assert_eq!(second.orders.len(), 1);
            assert_eq!(second.orders[0].status, Status::Cancelled);
            assert_eq!(second.orders[0].direction, Direction::Sell);
            assert_eq!(engine.pending_direction(A), None);
            // The next decision is made at the close of the next session.
            engine
                .decide(day(3), &[hold(A, Some(false))], everywhere)
                .unwrap();
            let third = engine
                .open(day(4), &Session::default().bar(A, 4.0, 4.0))
                .unwrap();
            assert!(third.orders.is_empty());
            assert!(engine.holding(A).is_some());
        } else {
            assert!(second.orders.is_empty());
            assert_eq!(engine.pending_direction(A), Some(Direction::Sell));
            let third = engine
                .open(day(3), &Session::default().bar(A, 4.0, 4.0))
                .unwrap();
            assert_eq!(third.orders[0].fill.unwrap().quantity, -300);
            assert_eq!(engine.holding(A), None);
        }
    }
}

#[test]
fn lots_are_the_largest_affordable_integer_with_commission() {
    let costs = Costs {
        commission_rate: 0.01,
        slippage_bps: 0.0,
        withholding_tax: false,
    };
    for (money, expected) in [("1009.99", None), ("1010", Some(100)), ("2020", Some(200))] {
        let mut engine = Engine::new(cash(money), costs, 100).unwrap();
        engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
        let opening = engine
            .open(day(1), &Session::default().bar(A, 10.0, 10.0))
            .unwrap();
        let quantity = opening.orders.first().map(|o| o.fill.unwrap().quantity);
        assert_eq!(quantity, expected, "cash {money}");
        // A zero quantity creates no order, fill or rejection and releases the signal.
        assert_eq!(engine.pending_direction(A), None);
    }
}

#[test]
fn buys_follow_the_given_order_with_the_cash_actually_left() {
    let mut engine = Engine::new(cash("2500"), no_costs(), 100).unwrap();
    // Same score; the caller's order is B then A.
    engine
        .decide(day(0), &[buy(A, 2), buy(B, 1)], everywhere)
        .unwrap();
    let opening = engine
        .open(
            day(1),
            &Session::default().bar(A, 10.0, 10.0).bar(B, 5.0, 5.0),
        )
        .unwrap();
    assert_eq!(opening.orders.len(), 1);
    assert_eq!(opening.orders[0].instrument, B);
    assert_eq!(opening.orders[0].fill.unwrap().quantity, 500);
    assert_eq!(engine.cash(), Decimal::ZERO);
    assert_eq!(engine.holding(A), None);
    // The intents were numbered in instrument order at D: A=1, B=2.
    assert_eq!(opening.orders[0].order_id, 2);
}

#[test]
fn sells_settle_before_buys_at_the_same_open() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    engine
        .open(day(1), &Session::default().bar(A, 10.0, 10.0))
        .unwrap();
    engine
        .close(&Session::default().bar(A, 10.0, 10.0))
        .unwrap();
    assert_eq!(engine.cash(), Decimal::ZERO);
    // A sells and B buys at the next open: B is sized from A's proceeds.
    engine
        .decide(day(1), &[hold(A, Some(true)), buy(B, 1)], everywhere)
        .unwrap();
    let opening = engine
        .open(
            day(2),
            &Session::default().bar(A, 12.0, 12.0).bar(B, 6.0, 6.0),
        )
        .unwrap();
    let quantities: Vec<(Instrument, i64)> = opening
        .orders
        .iter()
        .map(|o| (o.instrument, o.fill.unwrap().quantity))
        .collect();
    assert_eq!(quantities, vec![(A, -100), (B, 200)]);
}

#[test]
fn an_unknown_qualification_keeps_the_holding_without_adding() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    engine
        .open(day(1), &Session::default().bar(A, 5.0, 5.0))
        .unwrap();
    engine.close(&Session::default().bar(A, 5.0, 5.0)).unwrap();
    // Order qualification UNKNOWN: the caller gives no BUY rank; Exit false keeps it.
    engine
        .decide(day(1), &[hold(A, Some(false))], everywhere)
        .unwrap();
    let opening = engine
        .open(day(2), &Session::default().bar(A, 4.0, 4.0))
        .unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(engine.holding(A), Some(200));
    engine
        .decide(day(2), &[hold(A, Some(true))], everywhere)
        .unwrap();
    let opening = engine
        .open(day(3), &Session::default().bar(A, 4.0, 4.0))
        .unwrap();
    assert_eq!(opening.orders[0].fill.unwrap().quantity, -200);
}

#[test]
fn an_unheld_signal_without_an_open_expires_without_an_order() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let opening = engine.open(day(1), &Session::default()).unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(engine.pending_direction(A), None);
    // A later open does not revive the expired signal.
    let opening = engine
        .open(day(2), &Session::default().bar(A, 1.0, 1.0))
        .unwrap();
    assert!(opening.orders.is_empty());
    // A new signal gets a new id.
    engine.decide(day(2), &[buy(A, 1)], everywhere).unwrap();
    let opening = engine
        .open(day(3), &Session::default().bar(A, 1.0, 1.0))
        .unwrap();
    assert_eq!(opening.orders[0].order_id, 2);
}

#[test]
fn a_pending_order_is_replaced_by_the_latest_decision() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    engine
        .open(day(1), &Session::default().bar(A, 2.0, 2.0))
        .unwrap();
    engine.close(&Session::default().bar(A, 2.0, 2.0)).unwrap();
    // An ENTRY_ADD on the holding that finds no open stays pending (the holding is
    // carried) until the instrument is decided again.
    engine.decide(day(1), &[buy(A, 1)], everywhere).unwrap();
    assert!(
        engine
            .open(day(2), &Session::default())
            .unwrap()
            .orders
            .is_empty()
    );
    assert_eq!(engine.pending_direction(A), Some(Direction::Buy));
    let cancelled = engine
        .decide(day(2), &[hold(A, Some(false))], everywhere)
        .unwrap();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].status, Status::Cancelled);
    assert_eq!(cancelled[0].order_id, 2);
    assert_eq!(cancelled[0].resolution.at, At::Decision);
    assert_eq!(engine.pending_direction(A), None);
}

#[test]
fn signals_left_at_the_end_stay_signals() {
    let mut engine = Engine::new(cash("1000"), no_costs(), 100).unwrap();
    let resolved = engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    assert!(resolved.is_empty());
    assert_eq!(engine.pending_direction(A), Some(Direction::Buy));
    assert_eq!(engine.valuate().unwrap().equity, 1000.0);
}

fn holding(quantity_cash: &str, open: f64) -> Engine {
    let mut engine = Engine::new(cash(quantity_cash), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    engine
        .open(day(1), &Session::default().bar(A, open, open))
        .unwrap();
    engine
        .close(&Session::default().bar(A, open, open))
        .unwrap();
    engine
}

#[test]
fn splits_and_consolidations_convert_holdings_before_trading() {
    // 1:2 split: 100 shares become 200; the known close is restated per new share.
    let mut engine = holding("1000", 10.0);
    engine
        .decide(day(1), &[hold(A, Some(false))], everywhere)
        .unwrap();
    let session = Session::default()
        .factor(A, FactorRow::Value(0.5))
        .bar(A, 5.0, 6.0);
    let opening = engine.open(day(2), &session).unwrap();
    assert_eq!(opening.adjustments.len(), 1);
    assert_eq!(
        (
            opening.adjustments[0].quantity_before,
            opening.adjustments[0].quantity_after
        ),
        (100, 200)
    );
    assert_eq!(engine.valuate().unwrap().positions[0].price, 5.0);
    engine.close(&session).unwrap();
    assert_eq!(engine.valuate().unwrap().equity, 1200.0);

    // 1:3 split with the provider's rounded factor.
    let mut engine = holding("1000", 10.0);
    let opening = engine
        .open(
            day(2),
            &Session::default()
                .factor(A, FactorRow::Value(0.333333))
                .bar(A, 3.0, 3.0),
        )
        .unwrap();
    assert_eq!(opening.adjustments[0].quantity_after, 300);

    // A NULL factor is 1: no conversion.
    let mut engine = holding("1000", 10.0);
    let opening = engine
        .open(
            day(2),
            &Session::default()
                .factor(A, FactorRow::Null)
                .bar(A, 5.0, 5.0),
        )
        .unwrap();
    assert!(opening.adjustments.is_empty());
    assert_eq!(engine.holding(A), Some(100));

    // A factor that is not a small ratio stops.
    let mut engine = holding("1000", 10.0);
    let error = engine
        .open(
            day(2),
            &Session::default()
                .factor(A, FactorRow::Value(1000.5))
                .bar(A, 5.0, 5.0),
        )
        .unwrap_err();
    assert_eq!(error.code(), "ORDER_SHARE_FACTOR_NOT_A_RATIO");

    // A conversion that leaves a fractional share keeps the whole shares and pays the
    // fraction in cash at the last close restated per new share (user decision 2026-10-24):
    // 100 × 100/37 = 270 + 10/37 shares; the close 10 restated is 3.7, and 10/37 × 3.7 = 1.
    let mut engine = holding("1000", 10.0);
    let opening = engine
        .open(
            day(2),
            &Session::default()
                .factor(A, FactorRow::Value(0.37))
                .bar(A, 5.0, 5.0),
        )
        .unwrap();
    let adjustment = opening.adjustments[0];
    assert_eq!(
        (adjustment.quantity_before, adjustment.quantity_after),
        (100, 270)
    );
    assert!((adjustment.fraction - 10.0 / 37.0).abs() < 1e-12);
    assert_eq!(adjustment.cash_in_lieu, 1.0);
    assert_eq!(engine.cash(), cash("1"));
    assert_eq!(engine.holding(A), Some(270));
    assert_eq!(engine.valuate().unwrap().positions[0].price, 3.7);

    // A conversion without a fraction pays nothing.
    let mut engine = holding("1000", 10.0);
    let opening = engine
        .open(
            day(2),
            &Session::default()
                .factor(A, FactorRow::Value(0.5))
                .bar(A, 5.0, 5.0),
        )
        .unwrap();
    assert_eq!(
        (
            opening.adjustments[0].fraction,
            opening.adjustments[0].cash_in_lieu
        ),
        (0.0, 0.0)
    );
    assert_eq!(engine.cash(), cash("0"));

    // A consolidation that leaves no whole share closes the position out: 1:1000 makes the
    // 100 shares 0.1 share, paid at 10 × 1000 (the whole holding, 1000), and the pending
    // SELL of the instrument is cancelled at the open.
    let mut engine = holding("1000", 10.0);
    engine
        .decide(day(1), &[hold(A, Some(true))], everywhere)
        .unwrap();
    let session = Session::default()
        .factor(A, FactorRow::Value(1000.0))
        .bar(A, 9000.0, 9000.0);
    let opening = engine.open(day(2), &session).unwrap();
    let adjustment = opening.adjustments[0];
    assert_eq!(adjustment.quantity_after, 0);
    assert!((adjustment.fraction - 0.1).abs() < 1e-12);
    assert_eq!(adjustment.cash_in_lieu, 1000.0);
    assert_eq!(opening.orders.len(), 1);
    assert_eq!(opening.orders[0].status, Status::Cancelled);
    assert_eq!(opening.orders[0].direction, Direction::Sell);
    assert_eq!(opening.orders[0].resolution.at, At::Open);
    assert!(opening.orders[0].fill.is_none());
    assert_eq!(engine.holding(A), None);
    assert_eq!(engine.pending_direction(A), None);
    assert!(engine.position(A).is_none());
    engine.close(&session).unwrap();
    let valuation = engine.valuate().unwrap();
    assert!(valuation.positions.is_empty());
    assert_eq!((valuation.cash, valuation.equity), (1000.0, 1000.0));

    // A price row without a factor row stops.
    let mut engine = holding("1000", 10.0);
    let error = engine
        .open(
            day(2),
            &Session::default()
                .bar(A, 5.0, 5.0)
                .factor(A, FactorRow::Absent),
        )
        .unwrap_err();
    assert_eq!(error.code(), "ORDER_SHARE_FACTOR_UNAVAILABLE");
}

#[test]
fn an_unquoted_holding_is_carried_at_its_last_close() {
    let mut engine = holding("1000", 10.0);
    // No row and no factor row: no conversion, no decision needed, valued at 10.
    engine.open(day(2), &Session::default()).unwrap();
    engine.close(&Session::default()).unwrap();
    engine.decide(day(2), &[], |_| false).unwrap();
    assert_eq!(engine.valuate().unwrap().equity, 1000.0);
    // A factor row without a price row still converts the holding.
    let opening = engine
        .open(day(3), &Session::default().factor(A, FactorRow::Value(0.5)))
        .unwrap();
    assert_eq!(opening.adjustments[0].quantity_after, 200);
    assert_eq!(engine.valuate().unwrap().positions[0].price, 5.0);
}

#[test]
fn an_unknown_exit_of_a_held_instrument_keeps_the_holding() {
    let mut engine = holding("1000", 10.0);
    // An unknown Exit is no Exit on the day: nothing is sold, the holding is valued at its
    // close.
    let resolved = engine.decide(day(1), &[hold(A, None)], everywhere).unwrap();
    assert!(resolved.is_empty());
    assert_eq!(engine.pending_direction(A), None);
    engine
        .open(day(2), &Session::default().bar(A, 11.0, 12.0))
        .unwrap();
    engine
        .close(&Session::default().bar(A, 11.0, 12.0))
        .unwrap();
    assert_eq!(engine.holding(A), Some(100));
    assert_eq!(engine.valuate().unwrap().equity, 1200.0);
    // A later Exit sells as usual.
    engine
        .decide(day(2), &[hold(A, Some(true))], everywhere)
        .unwrap();
    let opening = engine
        .open(day(3), &Session::default().bar(A, 13.0, 13.0))
        .unwrap();
    assert_eq!(opening.orders[0].fill.unwrap().quantity, -100);
    assert_eq!(engine.holding(A), None);
}

#[test]
fn an_unknown_exit_keeps_a_pending_order_unchanged() {
    let mut engine = holding("1000", 10.0);
    // A SELL that finds no open stays pending.
    engine
        .decide(day(1), &[hold(A, Some(true))], everywhere)
        .unwrap();
    assert!(
        engine
            .open(day(2), &Session::default())
            .unwrap()
            .orders
            .is_empty()
    );
    assert_eq!(engine.pending_direction(A), Some(Direction::Sell));
    // The Exit unknown at the next decision neither cancels nor replaces it.
    let resolved = engine.decide(day(2), &[hold(A, None)], everywhere).unwrap();
    assert!(resolved.is_empty());
    assert_eq!(engine.pending_direction(A), Some(Direction::Sell));
    let opening = engine
        .open(day(3), &Session::default().bar(A, 9.0, 9.0))
        .unwrap();
    assert_eq!(opening.orders[0].order_id, 2);
    assert_eq!(opening.orders[0].submission, Submission::ExitAll);
    assert_eq!(engine.holding(A), None);
}

#[test]
fn a_held_instrument_without_a_decision_stops() {
    let mut engine = holding("1000", 10.0);
    let error = engine.decide(day(1), &[], everywhere).unwrap_err();
    assert_eq!(error.code(), "ORDER_HELD_OR_PENDING_INPUT_MISSING");
    let EngineError::InputMissing { instruments, .. } = error else {
        unreachable!()
    };
    assert_eq!(instruments, vec![A]);
}

#[test]
fn invalid_costs_and_cash_are_refused() {
    let costs = |commission_rate, slippage_bps| Costs {
        commission_rate,
        slippage_bps,
        withholding_tax: false,
    };
    for (c, s) in [(1.0, 0.0), (0.0, 10_000.0), (-0.1, 0.0), (f64::NAN, 0.0)] {
        assert_eq!(
            Engine::new(cash("1"), costs(c, s), 100)
                .err()
                .map(|e| e.code()),
            Some("ORDER_COST_MODEL_UNSUPPORTED")
        );
    }
    assert_eq!(
        Engine::new(cash("0"), no_costs(), 100)
            .err()
            .map(|e| e.code()),
        Some("TRADING_INITIAL_CASH_INVALID")
    );
}

#[test]
fn pre_selection_compares_one_lot_with_costs_exactly() {
    let costs = Costs {
        commission_rate: 0.01,
        slippage_bps: 10.0,
        withholding_tax: false,
    };
    // 100 × 100 × 1.001 × 1.01 = 10110.1
    let engine = Engine::new(cash("10110.1"), costs, 100).unwrap();
    assert!(engine.affordable(0, 100.0).unwrap());
    let engine = Engine::new(cash("10110.09"), costs, 100).unwrap();
    assert!(!engine.affordable(0, 100.0).unwrap());
    assert!(!engine.affordable(0, f64::NAN).unwrap());
}

fn limited(cash_text: &str, max_positions: u32) -> Engine {
    Engine::new(cash(cash_text), no_costs(), 100)
        .unwrap()
        .with_allocation(Allocation {
            max_positions: Some(max_positions),
            exit1_ratio: None,
            ..Allocation::default()
        })
}

fn filled(opening: &qrp_engine::Opening) -> Vec<(Instrument, i64)> {
    opening
        .orders
        .iter()
        .filter_map(|o| o.fill.map(|f| (o.instrument, f.quantity)))
        .collect()
}

/// The decision at `d` under the holding limit, with the candidates' latest closes:
/// [`Engine::limit_buys`], then [`Engine::decide`]. Returns what was withheld.
fn submit(
    engine: &mut Engine,
    d: Date,
    candidates: &[Candidate],
    closes: &[(Instrument, f64)],
) -> Vec<(Instrument, Withheld)> {
    let mut limited = candidates.to_vec();
    let close = |i: Instrument| {
        closes
            .iter()
            .find(|(c, _)| *c == i)
            .map_or(f64::NAN, |(_, close)| *close)
    };
    let withheld = engine.limit_buys(d, &mut limited, close).unwrap();
    engine.decide(d, &limited, everywhere).unwrap();
    withheld
}

#[test]
fn the_cash_is_split_evenly_and_the_rest_buys_one_lot_each_in_order() {
    let quotes = Session::default()
        .bar(A, 100.0, 100.0)
        .bar(B, 150.0, 150.0)
        .bar(C, 70.0, 70.0);
    let closes = [(A, 100.0), (B, 150.0), (C, 70.0)];
    let candidates = [buy(A, 1), buy(B, 2), buy(C, 3)];
    // A third of 100,000 each: 3, 2 and 4 lots (30,000 + 30,000 + 28,000); the 12,000 left
    // buys one more lot of A only (B's costs 15,000, C's 7,000 after A's).
    let mut engine = limited("100000", 3);
    assert_eq!(submit(&mut engine, day(0), &candidates, &closes), vec![]);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 400), (B, 200), (C, 400)]);
    assert_eq!(engine.cash().to_string(), "2000");
    // Without the setting the first BUY takes all the cash, as before.
    let mut engine = Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_allocation(Allocation::default());
    let mut unchanged = candidates;
    assert_eq!(
        engine
            .limit_buys(day(0), &mut unchanged, |_| 100.0)
            .unwrap(),
        vec![]
    );
    assert_eq!(unchanged, candidates);
    engine.decide(day(0), &candidates, everywhere).unwrap();
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 1000)]);
}

#[test]
fn the_buys_stop_at_the_free_slots_and_a_full_exit_frees_one() {
    let mut engine = limited("100000", 2);
    let at_100 = [(A, 100.0), (B, 100.0), (C, 100.0)];
    let mut day0 = [buy(A, 2), buy(B, 1), buy(C, 3)];
    assert_eq!(
        engine.limit_buys(day(0), &mut day0, |_| 100.0).unwrap(),
        vec![(C, Withheld::Slots)]
    );
    assert_eq!(day0.map(|c| c.buy_rank), [Some(2), Some(1), None]);
    engine.decide(day(0), &day0, everywhere).unwrap();
    let quotes = Session::default()
        .bar(A, 100.0, 100.0)
        .bar(B, 100.0, 100.0)
        .bar(C, 100.0, 100.0);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(B, 500), (A, 500)]);
    engine.close(&quotes).unwrap();
    // A's Exit holds: one slot is free for C; B, held, is not added to. The cash expected
    // at the open (A's 500 shares at its close) buys C's lot.
    let day1 = [hold(A, Some(true)), buy(B, 1), buy(C, 2)];
    assert_eq!(
        submit(&mut engine, day(1), &day1, &at_100),
        vec![(B, Withheld::Slots)]
    );
    let opening = engine
        .open(
            day(2),
            &Session::default()
                .bar(A, 110.0, 110.0)
                .bar(B, 100.0, 100.0)
                .bar(C, 100.0, 100.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, -500), (C, 500)]);
    assert_eq!(opening.orders[1].submission, Submission::EntryNew);
    assert_eq!(engine.cash().to_string(), "5000");
    engine.close(&quotes).unwrap();
    // Two held, no Exit: no slot is free.
    let mut full = [hold(B, Some(false)), buy(A, 1), hold(C, Some(false))];
    full.sort_by_key(|c| c.instrument);
    assert_eq!(
        engine.limit_buys(day(0), &mut full, |_| 100.0).unwrap(),
        vec![(A, Withheld::Slots)]
    );
    // The first stage of C (half of its 5 lots) does not free C's slot.
    let mut half = [buy(A, 1), hold(B, Some(false)), hold(C, Some(false))];
    half[2].exit1 = true;
    assert_eq!(
        engine.limit_buys(day(0), &mut half, |_| 100.0).unwrap(),
        vec![(A, Withheld::Slots)]
    );
}

#[test]
fn a_candidate_whose_lot_is_beyond_the_share_gives_its_slot_to_the_next() {
    // Two slots, 100,000: A's lot (60,000 at its close) is beyond the half; B and C buy.
    let mut engine = limited("100000", 2);
    let closes = [(A, 600.0), (B, 100.0), (C, 100.0)];
    let withheld = submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2), buy(C, 3)],
        &closes,
    );
    assert_eq!(withheld, vec![(A, Withheld::Share)]);
    let quotes = Session::default()
        .bar(A, 600.0, 600.0)
        .bar(B, 100.0, 100.0)
        .bar(C, 100.0, 100.0);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(B, 500), (C, 500)]);
    assert_eq!(opening.orders[0].priority, Some(1));
    // Three slots, lots of 40,000, 40,000, 40,000 and 10,000: a third (33,333) buys only D's,
    // so two BUYs share the cash (50,000 each): A and B, the first in purchase order; C and
    // D are passed over (a third BUY would leave a share too small for A's lot).
    let mut engine = limited("100000", 3);
    let closes = [(A, 400.0), (B, 400.0), (C, 400.0), (D, 100.0)];
    let withheld = submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2), buy(C, 3), buy(D, 4)],
        &closes,
    );
    assert_eq!(withheld, vec![(C, Withheld::Share), (D, Withheld::Share)]);
    let quotes = Session::default()
        .bar(A, 400.0, 400.0)
        .bar(B, 400.0, 400.0)
        .bar(C, 400.0, 400.0)
        .bar(D, 100.0, 100.0);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 100), (B, 100)]);
    // No candidate's lot is within the whole cash: none is submitted.
    let mut engine = limited("10000", 2);
    let withheld = submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 200.0)]);
    assert_eq!(withheld, vec![(A, Withheld::Share)]);
}

#[test]
fn the_upper_price_limit_is_the_base_plus_its_bands_width() {
    let limit = |base: &str| upper_limit(cash(base)).unwrap().to_string();
    assert_eq!(limit("99"), "129");
    assert_eq!(limit("100"), "150");
    assert_eq!(limit("999.5"), "1149.5");
    assert_eq!(limit("1000"), "1300");
    assert_eq!(limit("49999999"), "56999999");
    assert_eq!(limit("50000000"), "60000000");
}

fn at_decision(cash_text: &str) -> Engine {
    Engine::new(cash(cash_text), no_costs(), 100)
        .unwrap()
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
}

#[test]
fn at_decision_the_lots_fit_the_cash_at_the_upper_limit_of_the_close() {
    // A's close 100: a lot holds 100 × 150 = 15,000, so 6 lots of the 100,000; the 10,000
    // left holds no lot of B (close 200: 100 × 250).
    let mut engine = at_decision("100000");
    let withheld = submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 200.0)],
    );
    assert_eq!(withheld, vec![(B, Withheld::Cash)]);
    // The open fills the lots decided at D, not the most the cash buys at the open.
    let opening = engine
        .open(
            day(1),
            &Session::default().bar(A, 120.0, 121.0).bar(B, 200.0, 200.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 600)]);
    assert_eq!(engine.cash().to_string(), "28000");
    // The old rule buys the most at the open.
    let mut engine = Engine::new(cash("100000"), no_costs(), 100).unwrap();
    submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 200.0)],
    );
    let opening = engine
        .open(
            day(1),
            &Session::default().bar(A, 120.0, 121.0).bar(B, 200.0, 200.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 800)]);
}

#[test]
fn at_decision_the_days_sells_do_not_pay_for_its_buys() {
    let mut engine = at_decision("20000");
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    engine
        .close(&Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    assert_eq!(engine.cash().to_string(), "10000");
    // A is sold at the next open; its 10,000 would buy B's lot (15,000 at the limit) with
    // the cash, but the BUY is decided from D's 10,000 alone.
    let withheld = submit(
        &mut engine,
        day(1),
        &[hold(A, Some(true)), buy(B, 1)],
        &[(A, 100.0), (B, 100.0)],
    );
    assert_eq!(withheld, vec![(B, Withheld::Cash)]);
    let opening = engine
        .open(
            day(2),
            &Session::default().bar(A, 100.0, 100.0).bar(B, 100.0, 100.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, -100)]);
}

#[test]
fn at_decision_the_holding_limit_spreads_the_cash_at_the_upper_limit() {
    // Two slots: 50,000 each holds 3 lots at 15,000; the 10,000 left holds no more.
    let mut engine = limited("100000", 2).with_sizing(Sizing::AtDecision(BuyHold::UpperLimit));
    let withheld = submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2), buy(C, 3)],
        &[(A, 100.0), (B, 100.0), (C, 100.0)],
    );
    assert_eq!(withheld, vec![(C, Withheld::Slots)]);
    let quotes = Session::default()
        .bar(A, 100.0, 100.0)
        .bar(B, 100.0, 100.0)
        .bar(C, 100.0, 100.0);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 300), (B, 300)]);
    assert_eq!(engine.cash().to_string(), "40000");
}

#[test]
fn at_decision_a_buy_not_sized_before_the_decision_stops_the_run() {
    let mut engine = at_decision("100000");
    assert_eq!(
        engine.decide(day(0), &[buy(A, 1)], everywhere),
        Err(EngineError::BuyNotSized {
            decision: day(0),
            instrument: A,
        })
    );
}

#[test]
fn at_decision_the_buys_are_sized_in_rank_order_whatever_the_ranks() {
    // C first (close 50: a lot holds 100 × 80 = 8,000, 12 lots of the 100,000), then A
    // (close 100: 15,000 a lot) from the 4,000 left: none. The same with ranks 1, 2 and
    // with ranks that are not 1, 2, … (sorted then).
    for (a, c) in [(2, 1), (7, 3)] {
        let mut engine = at_decision("100000");
        let withheld = submit(
            &mut engine,
            day(0),
            &[buy(A, a), buy(C, c)],
            &[(A, 100.0), (C, 50.0)],
        );
        assert_eq!(withheld, vec![(A, Withheld::Cash)], "ranks {a}, {c}");
        let opening = engine
            .open(
                day(1),
                &Session::default().bar(A, 100.0, 100.0).bar(C, 50.0, 50.0),
            )
            .unwrap();
        assert_eq!(filled(&opening), vec![(C, 1200)], "ranks {a}, {c}");
    }
}

/// A commission by the order's gross (costs.md §3): 77 yen up to 100,000, 99 up to 200,000,
/// 187 up to 500,000, 341 beyond.
const TIERS: Fees = Fees::Tiered {
    tiers: &[(100_000, 77), (200_000, 99), (500_000, 187)],
    beyond: 341,
};

fn tiered(cash_text: &str) -> Engine {
    at_decision(cash_text).with_fees(TIERS).unwrap()
}

#[test]
fn a_tiered_commission_is_held_with_the_lots_and_charged_on_each_order() {
    // A lot at the upper limit of the close 100 holds 15,000: 6 lots with the 77 yen of
    // the 90,000 are 90,077 ≤ 100,000; 7 lots with the 99 yen of 105,000 are 105,099.
    let mut engine = tiered("100000");
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    let opening = engine
        .open(day(1), &Session::default().bar(A, 120.0, 130.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 600)]);
    // 72,000 + the 77 yen of the order.
    assert_eq!(engine.cash().to_string(), "27923");
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!(fill.cost.to_string(), "77");
    // The sell of 600 at 130 is 78,000 with 77 yen.
    engine
        .decide(day(1), &[hold(A, Some(true))], everywhere)
        .unwrap();
    let opening = engine
        .open(day(2), &Session::default().bar(A, 130.0, 130.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, -600)]);
    assert_eq!(engine.cash().to_string(), "105846");
}

#[test]
fn a_tiered_commission_can_cost_the_last_lot_at_a_tier_edge() {
    // 6 lots hold 90,077: with 1 yen less cash it is 5 lots (75,077).
    let mut engine = tiered("90076");
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    let opening = engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 500)]);
    assert_eq!(engine.cash().to_string(), "39999");
    let mut engine = tiered("90077");
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    let opening = engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 600)]);
    assert_eq!(engine.cash().to_string(), "30000");
}

#[test]
fn a_tiered_commission_spreads_the_cash_over_the_holding_limit() {
    // 100,000 over 2 slots: 50,000 each holds 3 lots (45,000 + 77); the 9,846 left holds
    // no more of the 15,000 lots.
    let mut engine = limited("100000", 2)
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
        .with_fees(TIERS)
        .unwrap();
    submit(
        &mut engine,
        day(0),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 100.0)],
    );
    let quotes = Session::default().bar(A, 100.0, 100.0).bar(B, 100.0, 100.0);
    let opening = engine.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 300), (B, 300)]);
    assert_eq!(engine.cash().to_string(), "39846");
}

#[test]
fn a_rate_with_a_minimum_charges_the_minimum_on_a_small_order() {
    // 0.088% of 15,000 is 13.2: the minimum 88 yen holds and is charged.
    let fees = Fees::RateMin {
        rate: Decimal::from_str("0.00088").unwrap(),
        min: Decimal::from(88),
    };
    let mut engine = at_decision("20000").with_fees(fees).unwrap();
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    let opening = engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![(A, 100)]);
    assert_eq!(engine.cash().to_string(), "9912");
}

#[test]
fn a_commission_by_the_gross_needs_a_zero_rate_and_sizing_at_the_decision() {
    let rated = Costs {
        commission_rate: 0.001,
        ..no_costs()
    };
    assert_eq!(
        Engine::new(cash("100000"), rated, 100)
            .unwrap()
            .with_fees(TIERS)
            .err(),
        Some(EngineError::CostModelUnsupported)
    );
    let mut engine = Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_fees(TIERS)
        .unwrap();
    let mut candidates = vec![buy(A, 1)];
    assert_eq!(
        engine.limit_buys(day(0), &mut candidates, |_| 100.0).err(),
        Some(EngineError::CostModelUnsupported)
    );
}

fn delisted(i: Instrument, exit: Option<bool>) -> Candidate {
    Candidate {
        delisting: true,
        ..hold(i, exit)
    }
}

#[test]
fn a_usable_delisting_notice_sells_the_whole_holding_at_the_next_open() {
    for exit in [Some(false), None] {
        let mut engine = holding("1000", 10.0);
        // The Exit does not hold (or is unknown): the notice sells all the same.
        engine
            .decide(day(1), &[delisted(A, exit)], everywhere)
            .unwrap();
        assert_eq!(engine.pending_direction(A), Some(Direction::Sell));
        let opening = engine
            .open(day(2), &Session::default().bar(A, 11.0, 12.0))
            .unwrap();
        let sell = &opening.orders[0];
        assert_eq!(sell.submission, Submission::ExitDelisting);
        assert_eq!(sell.submission.code(), "EXIT_DELISTING");
        assert_eq!(sell.fill.unwrap().quantity, -100);
        assert_eq!(engine.holding(A), None);
    }
}

#[test]
fn the_exit_that_holds_keeps_its_own_submission_over_the_notice() {
    let mut engine = holding("1000", 10.0);
    engine
        .decide(day(1), &[delisted(A, Some(true))], everywhere)
        .unwrap();
    let opening = engine
        .open(day(2), &Session::default().bar(A, 11.0, 12.0))
        .unwrap();
    assert_eq!(opening.orders[0].submission, Submission::ExitAll);
}

#[test]
fn a_delisting_sale_waits_for_a_price_row_and_makes_no_fill_up() {
    let mut engine = holding("1000", 10.0);
    engine
        .decide(day(1), &[delisted(A, None)], everywhere)
        .unwrap();
    // No row for two sessions (suspended): the order stays, nothing is filled, the holding
    // is valued at its last close.
    for n in 2..4 {
        let opening = engine.open(day(n), &Session::default()).unwrap();
        assert!(opening.orders.is_empty());
        engine.close(&Session::default()).unwrap();
        assert_eq!(engine.pending_direction(A), Some(Direction::Sell));
        assert_eq!(engine.holding(A), Some(100));
        assert_eq!(engine.valuate().unwrap().equity, 1000.0);
    }
    let opening = engine
        .open(day(4), &Session::default().bar(A, 9.0, 9.0))
        .unwrap();
    assert_eq!(opening.orders[0].fill.unwrap().quantity, -100);
}

#[test]
fn a_usable_delisting_notice_takes_a_pending_buy_back_and_buys_nothing() {
    let mut engine = Engine::new(cash("100000"), no_costs(), 100).unwrap();
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    assert_eq!(engine.pending_direction(A), Some(Direction::Buy));
    // The notice becomes usable before the BUY fills: the BUY is cancelled, and a buy rank
    // on the same candidate does not put it back.
    let resolved = engine
        .decide(
            day(0),
            &[Candidate {
                delisting: true,
                ..buy(A, 1)
            }],
            everywhere,
        )
        .unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].status, Status::Cancelled);
    assert_eq!(resolved[0].direction, Direction::Buy);
    assert_eq!(engine.pending_direction(A), None);
    let opening = engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(engine.holding(A), None);
}

#[test]
fn a_delisting_sale_frees_the_slot_for_the_days_buys() {
    let mut engine = Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_allocation(Allocation {
            max_positions: Some(1),
            exit1_ratio: None,
            ..Allocation::default()
        });
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    engine
        .open(day(1), &Session::default().bar(A, 100.0, 100.0))
        .unwrap();
    engine
        .close(&Session::default().bar(A, 100.0, 100.0).bar(B, 50.0, 50.0))
        .unwrap();
    // A is held (one slot of one) and sold by its notice: B may take the slot.
    let mut candidates = [delisted(A, Some(false)), buy(B, 1)];
    let dropped = engine
        .limit_buys(day(0), &mut candidates, |_| 50.0)
        .unwrap();
    assert!(dropped.is_empty(), "{dropped:?}");
    assert_eq!(candidates[1].buy_rank, Some(1));
}

/// A person who answers from a script and keeps what they were asked.
struct Scripted {
    answers: Vec<GateAnswer>,
    asked: Vec<(GateDay, Vec<GateCandidate>)>,
}

impl BuyGate for Scripted {
    fn answer(&mut self, day: &GateDay, candidates: &[GateCandidate]) -> GateAnswer {
        self.asked.push((day.clone(), candidates.to_vec()));
        self.answers.remove(0)
    }
}

fn gated(
    engine: Engine,
    answers: Vec<GateAnswer>,
) -> (Engine, std::sync::Arc<std::sync::Mutex<Scripted>>) {
    let gate = std::sync::Arc::new(std::sync::Mutex::new(Scripted {
        answers,
        asked: Vec::new(),
    }));
    let handle: GateHandle = gate.clone();
    (engine.with_gate(handle), gate)
}

#[test]
fn the_gate_is_asked_about_the_new_buys_only_and_the_kept_ones_are_renumbered() {
    let quotes = Session::default().bar(A, 600.0, 600.0);
    // A is held after day 0 (one lot of 60,000; 40,000 of cash is left): day 1 has A's BUY
    // (rank 1) and the new BUYs C, D, B.
    let mut engine = limited("100000", 4);
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 600.0)]);
    engine.open(day(1), &quotes).unwrap();
    let (mut engine, gate) = gated(
        engine,
        vec![GateAnswer::Choices(vec![
            Choice::Buy,
            Choice::Pass,
            Choice::Unasked,
        ])],
    );
    let mut candidates = [buy(A, 1), buy(B, 4), buy(C, 2), buy(D, 3)];
    let closes = [(A, 100.0), (B, 100.0), (C, 100.0), (D, 100.0)];
    let close = |i: Instrument| closes.iter().find(|(c, _)| *c == i).unwrap().1;
    let withheld = engine.limit_buys(day(1), &mut candidates, close).unwrap();
    // Asked in purchase order, and not about the held A.
    let asked = &gate.lock().unwrap().asked;
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0.decision, day(1));
    assert_eq!(asked[0].0.holdings, 1);
    assert_eq!(asked[0].0.free_slots, Some(3));
    assert!(asked[0].0.selling.is_empty());
    assert_eq!(
        asked[0]
            .1
            .iter()
            .map(|c| (c.instrument, c.rank))
            .collect::<Vec<_>>(),
        [(C, 2), (D, 3), (B, 4)]
    );
    assert_eq!(asked[0].1[0].lot_cost.unwrap().to_string(), "10000");
    // C kept; D passed over; B not asked. Under a holding limit A's add is not allowed.
    assert_eq!(
        withheld,
        vec![
            (A, Withheld::Slots),
            (B, Withheld::Unasked),
            (D, Withheld::Passed)
        ]
    );
    assert_eq!(candidates.map(|c| c.buy_rank), [None, None, Some(1), None]);
}

#[test]
fn nothing_is_asked_when_there_is_no_new_buy() {
    let (mut engine, gate) = gated(limited("100000", 3), vec![]);
    // An exit, and a sold-in-full instrument that also has a BUY: no question.
    let mut candidates = [hold(A, Some(false)), hold(B, Some(true))];
    candidates[1].buy_rank = Some(1);
    let withheld = engine
        .limit_buys(day(0), &mut candidates, |_| 100.0)
        .unwrap();
    assert!(gate.lock().unwrap().asked.is_empty());
    assert!(
        withheld
            .iter()
            .all(|&(_, why)| why != Withheld::Passed && why != Withheld::Unasked)
    );
}

#[test]
fn a_pending_day_stops_the_run_and_a_wrong_answer_is_refused() {
    let (mut engine, _) = gated(limited("100000", 3), vec![GateAnswer::Pending]);
    let mut candidates = [buy(A, 1)];
    let error = engine.limit_buys(day(7), &mut candidates, |_| 100.0).err();
    assert_eq!(
        error,
        Some(EngineError::DecisionPending { decision: day(7) })
    );
    assert_eq!(error.unwrap().code(), "PRACTICE_DECISION_PENDING");
    let (mut engine, _) = gated(
        limited("100000", 3),
        vec![GateAnswer::Choices(vec![Choice::Buy, Choice::Buy])],
    );
    let mut candidates = [buy(A, 1)];
    assert_eq!(
        engine.limit_buys(day(7), &mut candidates, |_| 100.0).err(),
        Some(EngineError::GateAnswerInvalid { decision: day(7) })
    );
}

#[test]
fn the_gate_is_told_which_holdings_are_sold_at_the_next_open() {
    // A is held after day 0; on day 1 its Exit holds, so its slot is free for B and the
    // person is told A is sold at the next open.
    let quotes = Session::default().bar(A, 600.0, 600.0);
    let mut engine = limited("100000", 1);
    submit(&mut engine, day(0), &[buy(A, 1)], &[(A, 600.0)]);
    engine.open(day(1), &quotes).unwrap();
    let (mut engine, gate) = gated(engine, vec![GateAnswer::Choices(vec![Choice::Pass])]);
    let mut candidates = [hold(A, Some(true)), buy(B, 1)];
    let close = |_: Instrument| 100.0;
    engine.limit_buys(day(1), &mut candidates, close).unwrap();
    let asked = &gate.lock().unwrap().asked;
    assert_eq!(asked[0].0.holdings, 1);
    assert_eq!(asked[0].0.free_slots, Some(1));
    assert_eq!(asked[0].0.selling, vec![A]);
}

#[test]
fn buying_every_candidate_leaves_the_allocation_as_without_a_gate() {
    let quotes = Session::default()
        .bar(A, 100.0, 100.0)
        .bar(B, 150.0, 150.0)
        .bar(C, 70.0, 70.0);
    let closes = [(A, 100.0), (B, 150.0), (C, 70.0)];
    let candidates = [buy(A, 1), buy(B, 2), buy(C, 3)];
    let mut plain = limited("100000", 2);
    let plain_withheld = submit(&mut plain, day(0), &candidates, &closes);
    let (mut engine, _) = gated(
        limited("100000", 2),
        vec![GateAnswer::Choices(vec![Choice::Buy; 3])],
    );
    let withheld = submit(&mut engine, day(0), &candidates, &closes);
    assert_eq!(withheld, plain_withheld);
    assert_eq!(
        filled(&engine.open(day(1), &quotes).unwrap()),
        filled(&plain.open(day(1), &quotes).unwrap())
    );
}

#[test]
fn the_first_stage_sells_its_share_of_the_lots_rounded_down() {
    use qrp_engine::first_stage_lots;
    // No ratio is a half, and 0.5 is the same half for every number of lots.
    for lots in 0..=1_000u64 {
        assert_eq!(first_stage_lots(lots, None), lots / 2);
        assert_eq!(first_stage_lots(lots, Some(0.5)), lots / 2);
    }
    // The product is exact in decimal: 10 × 0.3 is 3 (not 2.999…), 10 × 0.7 is 7.
    assert_eq!(first_stage_lots(10, Some(0.3)), 3);
    assert_eq!(first_stage_lots(10, Some(0.7)), 7);
    assert_eq!(first_stage_lots(100, Some(0.29)), 29);
    // A share under one lot sells nothing: the first stage does not fire.
    assert_eq!(first_stage_lots(3, Some(0.3)), 0);
    assert_eq!(first_stage_lots(1, Some(0.99)), 0);
    assert_eq!(first_stage_lots(4, Some(0.3)), 1);
    assert_eq!(first_stage_lots(3, Some(0.7)), 2);
}

// ---- A run's explicit holding rule (quantity-engine.md §4.9) ----

fn holding_rule(add_buy: Option<AddBuy>, reserve: Option<f64>) -> Engine {
    Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_allocation(Allocation::default().holding(add_buy, reserve))
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
}

/// A held after day 0 (6 lots bought at 100 yen: 60,000 of the 100,000), the cash 40,000,
/// then under the given rule.
fn holding_a(add_buy: Option<AddBuy>, reserve: Option<f64>) -> Engine {
    let mut first = Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit));
    submit(&mut first, day(0), &[buy(A, 1)], &[(A, 100.0)]);
    let quotes = Session::default().bar(A, 100.0, 100.0);
    let opening = first.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 600)]);
    first.close(&quotes).unwrap();
    first.with_allocation(Allocation::default().holding(add_buy, reserve))
}

#[test]
fn without_an_explicit_rule_the_allocation_is_unchanged() {
    let m = Allocation {
        max_positions: Some(5),
        exit1_ratio: Some(0.5),
        ..Allocation::default()
    };
    assert_eq!(m.holding(None, None), m);
    assert!(!m.is_explicit());
    // An explicit rule drops the limit (method M is not used) and keeps exit1_ratio.
    let merged = m.holding(None, Some(0.2));
    assert_eq!(merged.max_positions, None);
    assert_eq!(merged.exit1_ratio, Some(0.5));
    assert_eq!(merged.add_buy, Some(AddBuy::Merge));
    assert!(merged.is_explicit());
}

#[test]
fn merge_without_a_reserve_buys_as_the_default_does() {
    let candidates = [buy(A, 1), buy(B, 2)];
    let closes = [(A, 100.0), (B, 100.0)];
    let mut legacy = holding_rule(None, None);
    let mut merge = holding_rule(Some(AddBuy::Merge), None);
    let a = submit(&mut legacy, day(0), &candidates, &closes);
    let b = submit(&mut merge, day(0), &candidates, &closes);
    assert_eq!(a, b);
    let quotes = Session::default().bar(A, 100.0, 100.0).bar(B, 100.0, 100.0);
    let (x, y) = (
        legacy.open(day(1), &quotes).unwrap(),
        merge.open(day(1), &quotes).unwrap(),
    );
    assert_eq!(filled(&x), filled(&y));
    assert_eq!(filled(&x), vec![(A, 600)]);
    assert_eq!(legacy.cash(), merge.cash());
}

#[test]
fn forbid_withholds_a_held_instrument_and_buys_the_next() {
    let mut engine = holding_a(Some(AddBuy::Forbid), None);
    // A is held (600 shares, 40,000 yen left); the top candidate A is passed over.
    let withheld = submit(
        &mut engine,
        day(1),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 50.0)],
    );
    assert_eq!(withheld, vec![(A, Withheld::Slots)]);
}

#[test]
fn merge_adds_to_a_held_instrument_when_it_is_the_top_candidate() {
    let mut engine = holding_a(Some(AddBuy::Merge), None);
    let withheld = submit(
        &mut engine,
        day(1),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 50.0), (B, 50.0)],
    );
    // A (close 50: a lot holds 80 × 100 = 8,000) takes the 40,000 yen: five lots; B has none left.
    assert_eq!(withheld, vec![(B, Withheld::Cash)]);
    let quotes = Session::default().bar(A, 50.0, 50.0).bar(B, 50.0, 50.0);
    let opening = engine.open(day(2), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 500)]);
}

#[test]
fn the_first_stage_counts_from_the_first_buy_not_from_what_is_held() {
    // 6 lots bought first (600 shares at 100), then 5 lots added at 50 (merge): 11 lots held.
    let mut engine = holding_a(Some(AddBuy::Merge), None);
    submit(&mut engine, day(1), &[buy(A, 1)], &[(A, 50.0)]);
    let quotes = Session::default().bar(A, 50.0, 50.0);
    assert_eq!(
        filled(&engine.open(day(2), &quotes).unwrap()),
        vec![(A, 500)]
    );
    engine.close(&quotes).unwrap();
    // A half: 3 lots (half of the first BUY's 6), not 5 (half of the 11 held).
    let stage = Candidate {
        exit1: true,
        ..hold(A, Some(false))
    };
    engine.decide(day(2), &[stage], everywhere).unwrap();
    let opening = engine.open(day(3), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, -300)]);
}

#[test]
fn a_stage_leaves_one_lot_and_counts_from_the_first_buy() {
    use qrp_engine::stage_lots;
    // Nothing added: the first stage is the share of what is held.
    for lots in 1..40_u64 {
        assert_eq!(
            stage_lots(lots, lots, Some(0.3)),
            qrp_engine::first_stage_lots(lots, Some(0.3))
        );
        assert_eq!(
            stage_lots(lots, lots, None),
            qrp_engine::first_stage_lots(lots, None)
        );
    }
    // Added: counted from the first BUY.
    assert_eq!(stage_lots(6, 11, Some(0.5)), 3);
    assert_eq!(stage_lots(6, 11, None), 3);
    // Sold down: never the last lot.
    assert_eq!(stage_lots(6, 2, Some(0.9)), 1);
    assert_eq!(stage_lots(6, 1, Some(0.9)), 0);
    assert_eq!(stage_lots(6, 0, Some(0.9)), 0);
}

#[test]
fn a_reserve_is_kept_back_from_a_new_instrument_only() {
    // Equity 100,000, reserve 30%:
    // 30,000 yen stay unspent by a BUY of an instrument not yet held; an add may use them.
    let mut new = holding_rule(Some(AddBuy::Merge), Some(0.3));
    let withheld = submit(
        &mut new,
        day(0),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 100.0)],
    );
    // A (new): 70,000 spendable = 4 lots of 15,000 (60,000), 40,000 left; B (new): 40,000
    // less the reserve 30,000 = 10,000: no lot.
    assert_eq!(withheld, vec![(B, Withheld::Cash)]);
    let quotes = Session::default().bar(A, 100.0, 100.0).bar(B, 100.0, 100.0);
    let opening = new.open(day(1), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 400)]);
    assert_eq!(new.cash().to_string(), "60000");
    new.close(&quotes).unwrap();
    // Day 1: equity 100,000, reserve 30,000. A is held: its add uses the whole 60,000 (4 lots
    // of 15,000); the new B finds nothing above the reserve.
    let withheld = submit(
        &mut new,
        day(1),
        &[buy(A, 1), buy(B, 2)],
        &[(A, 100.0), (B, 100.0)],
    );
    assert_eq!(withheld, vec![(B, Withheld::Cash)]);
    let opening = new.open(day(2), &quotes).unwrap();
    assert_eq!(filled(&opening), vec![(A, 400)]);
    assert_eq!(new.cash().to_string(), "20000");
}

#[test]
fn an_explicit_rule_is_sized_at_the_decision_only() {
    let mut engine = Engine::new(cash("100000"), no_costs(), 100)
        .unwrap()
        .with_allocation(Allocation::default().holding(Some(AddBuy::Forbid), None));
    let mut candidates = vec![buy(A, 1)];
    assert_eq!(
        engine.limit_buys(day(0), &mut candidates, |_| 100.0).err(),
        Some(EngineError::HoldingRuleUnsupported)
    );
}

#[test]
fn a_reserve_outside_zero_to_one_is_refused() {
    for ratio in [1.0, 1.5, -0.1, f64::NAN] {
        let mut engine = holding_rule(Some(AddBuy::Merge), Some(ratio));
        let mut candidates = vec![buy(A, 1)];
        assert_eq!(
            engine.limit_buys(day(0), &mut candidates, |_| 100.0).err(),
            Some(EngineError::ReserveRatioInvalid),
            "{ratio}"
        );
    }
}
