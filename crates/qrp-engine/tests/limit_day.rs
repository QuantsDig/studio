//! Orders that cannot fill at an open stuck at a price limit, and the BUY lots bounded by the
//! session's volume (quantity-engine.md §4.2a), with the hand-computed price limits of the
//! JPX table.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Bar, BuyHold, Candidate, Costs, Decimal, Engine, FactorRow, Instrument, Quotes, Sizing, Status,
    Submission, lower_limit, price_limits, stuck_at_price_limit, upper_limit,
};

const A: Instrument = 0;

fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

fn cash(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

/// The 制限値幅 of https://www.jpx.co.jp/equities/trading/domestic/06.html (read 2026-11-10,
/// updated 2026/11/09): the base price is below the bound, the width; the last row is for the
/// base prices at and above 50,000,000.
const JPX: [(i64, i64); 34] = [
    (100, 30),
    (200, 50),
    (500, 80),
    (700, 100),
    (1_000, 150),
    (1_500, 300),
    (2_000, 400),
    (3_000, 500),
    (5_000, 700),
    (7_000, 1_000),
    (10_000, 1_500),
    (15_000, 3_000),
    (20_000, 4_000),
    (30_000, 5_000),
    (50_000, 7_000),
    (70_000, 10_000),
    (100_000, 15_000),
    (150_000, 30_000),
    (200_000, 40_000),
    (300_000, 50_000),
    (500_000, 70_000),
    (700_000, 100_000),
    (1_000_000, 150_000),
    (1_500_000, 300_000),
    (2_000_000, 400_000),
    (3_000_000, 500_000),
    (5_000_000, 700_000),
    (7_000_000, 1_000_000),
    (10_000_000, 1_500_000),
    (15_000_000, 3_000_000),
    (20_000_000, 4_000_000),
    (30_000_000, 5_000_000),
    (50_000_000, 7_000_000),
    (i64::MAX, 10_000_000),
];

#[test]
fn every_band_boundary_gives_the_jpx_width_on_both_sides() {
    let half = cash("0.5");
    for (k, &(below, width)) in JPX.iter().enumerate() {
        if below != i64::MAX {
            // Just below the bound: this band's width.
            let base = Decimal::from(below) - half;
            assert_eq!(
                upper_limit(base).unwrap(),
                base + Decimal::from(width),
                "{below}"
            );
            // At the bound: the next band's.
            let base = Decimal::from(below);
            let next = JPX[k + 1].1;
            assert_eq!(
                upper_limit(base).unwrap(),
                base + Decimal::from(next),
                "{below}"
            );
            assert_eq!(
                lower_limit(base).unwrap(),
                base - Decimal::from(next),
                "{below}"
            );
        }
        // The first base of the band has the band's own width.
        let first = if k == 0 { 1 } else { JPX[k - 1].0 };
        let base = Decimal::from(first);
        let (lower, upper) = price_limits(base).unwrap();
        assert_eq!(upper, base + Decimal::from(width), "{first}");
        assert_eq!(
            lower,
            (base - Decimal::from(width)).max(Decimal::ONE),
            "{first}"
        );
    }
}

#[test]
fn a_lower_limit_under_one_yen_is_one_yen() {
    assert_eq!(lower_limit(cash("20")).unwrap(), cash("1"));
    assert_eq!(lower_limit(cash("31")).unwrap(), cash("1"));
    assert_eq!(lower_limit(cash("32")).unwrap(), cash("2"));
    assert_eq!(lower_limit(cash("100")).unwrap(), cash("50"));
    assert_eq!(
        price_limits(cash("1000")).unwrap(),
        (cash("700"), cash("1300"))
    );
}

#[test]
fn the_float_entry_point_follows_the_decimal_limits() {
    // A BUY at or above 1300 and a SELL at or below 700 for the base 1000.
    assert!(stuck_at_price_limit(true, 1000.0, 1300.0));
    assert!(stuck_at_price_limit(true, 1000.0, 1400.0));
    assert!(!stuck_at_price_limit(true, 1000.0, 1299.0));
    assert!(stuck_at_price_limit(false, 1000.0, 700.0));
    assert!(!stuck_at_price_limit(false, 1000.0, 701.0));
    // The float error of a restated base is absorbed.
    assert!(stuck_at_price_limit(true, 1000.0000000000002, 1300.0));
    assert!(stuck_at_price_limit(true, 999.9999999999999, 1300.0));
    // Not prices: nothing stops.
    assert!(!stuck_at_price_limit(true, f64::NAN, 1300.0));
    assert!(!stuck_at_price_limit(true, 0.0, 1300.0));
    assert!(!stuck_at_price_limit(false, 1000.0, f64::NAN));
}

#[derive(Default)]
struct Session {
    bars: HashMap<Instrument, Bar>,
    factors: HashMap<Instrument, FactorRow>,
    volumes: HashMap<Instrument, f64>,
}

impl Session {
    /// A session of a single price: open = high = low = close.
    fn flat(self, i: Instrument, price: f64) -> Session {
        self.ohlc(i, price, price, price, price)
    }

    fn ohlc(mut self, i: Instrument, open: f64, high: f64, low: f64, close: f64) -> Session {
        self.bars.insert(
            i,
            Bar {
                open,
                high,
                low,
                close,
            },
        );
        self.factors.entry(i).or_insert(FactorRow::Value(1.0));
        self
    }

    fn volume(mut self, i: Instrument, volume: f64) -> Session {
        self.volumes.insert(i, volume);
        self
    }

    fn factor(mut self, i: Instrument, factor: f64) -> Session {
        self.factors.insert(i, FactorRow::Value(factor));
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

    fn volume(&self, i: Instrument) -> Option<f64> {
        self.volumes.get(&i).copied()
    }
}

fn buy() -> Candidate {
    Candidate {
        instrument: A,
        exit: Some(false),
        buy_rank: Some(1),
        exit1: false,
        delisting: false,
    }
}

fn hold(exit: bool) -> Candidate {
    Candidate {
        instrument: A,
        exit: Some(exit),
        buy_rank: None,
        exit1: false,
        delisting: false,
    }
}

fn everywhere(_: Instrument) -> bool {
    true
}

fn engine(cash_text: &str) -> Engine {
    Engine::new(
        cash(cash_text),
        Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        100,
    )
    .unwrap()
    .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
}

/// The BUY of `candidates` sized at D with A's close `close`, then decided.
fn decide_buy(engine: &mut Engine, d: Date, close: f64) {
    let mut candidates = vec![buy()];
    engine.limit_buys(d, &mut candidates, |_| close).unwrap();
    engine.decide(d, &candidates, everywhere).unwrap();
}

fn filled(opening: &qrp_engine::Opening) -> Vec<i64> {
    opening
        .orders
        .iter()
        .filter_map(|o| o.fill.map(|f| f.quantity))
        .collect()
}

/// A holding of A bought at 100 with 1,000,000 (66 lots at the upper limit 150), its close 100.
fn holding() -> Engine {
    let mut engine = engine("1000000");
    decide_buy(&mut engine, day(0), 100.0);
    let session = Session::default().ohlc(A, 100.0, 105.0, 95.0, 100.0);
    let opening = engine.open(day(1), &session).unwrap();
    assert!(filled(&opening)[0] > 0);
    engine.close(&session).unwrap();
    engine
}

#[test]
fn a_buy_at_the_upper_limit_in_a_single_price_session_does_not_fill_and_is_not_carried() {
    // The close 100: the limit is 150.
    let mut engine = engine("100000");
    decide_buy(&mut engine, day(0), 100.0);
    let opening = engine
        .open(day(1), &Session::default().flat(A, 150.0))
        .unwrap();
    assert!(filled(&opening).is_empty());
    assert_eq!(opening.orders.len(), 1);
    let order = &opening.orders[0];
    assert_eq!(order.status, Status::Unfilled);
    assert_eq!(order.submission, Submission::EntryNew);
    assert!(order.fill.is_none());
    assert_eq!(engine.cash(), cash("100000"));
    assert_eq!(opening.limit_day_waits, 0);
    // Not carried: the next open has nothing to fill.
    let opening = engine
        .open(day(2), &Session::default().flat(A, 120.0))
        .unwrap();
    assert!(opening.orders.is_empty());
}

#[test]
fn a_buy_below_the_limit_or_in_a_session_that_moved_fills() {
    for session in [
        Session::default().flat(A, 149.0),
        // Opened at the limit and traded lower: not a single price.
        Session::default().ohlc(A, 150.0, 150.0, 140.0, 145.0),
        // A single price at the lower limit: a BUY there fills.
        Session::default().flat(A, 50.0),
    ] {
        let mut engine = engine("100000");
        decide_buy(&mut engine, day(0), 100.0);
        let opening = engine.open(day(1), &session).unwrap();
        assert_eq!(opening.orders[0].status, Status::Filled);
    }
}

#[test]
fn a_sell_at_the_lower_limit_in_a_single_price_session_stays_pending_and_is_decided_again() {
    let mut engine = holding();
    engine.decide(day(1), &[hold(true)], everywhere).unwrap();
    // The close 100: the lower limit is 50.
    let stuck = Session::default().flat(A, 50.0);
    let opening = engine.open(day(2), &stuck).unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(opening.limit_day_waits, 1);
    engine.close(&stuck).unwrap();
    // The held shares are valued at the day's close.
    let valuation = engine.valuate().unwrap();
    assert_eq!(valuation.positions[0].price, 50.0);
    // The order is decided again: the Exit no longer holds, and the holding is kept.
    let cancelled = engine.decide(day(2), &[hold(false)], everywhere).unwrap();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].status, Status::Cancelled);
    let opening = engine
        .open(day(3), &Session::default().ohlc(A, 55.0, 60.0, 55.0, 58.0))
        .unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(engine.valuate().unwrap().positions.len(), 1);
}

#[test]
fn a_stuck_sell_that_is_decided_again_sells_when_the_open_is_free() {
    let mut engine = holding();
    engine.decide(day(1), &[hold(true)], everywhere).unwrap();
    let stuck = Session::default().flat(A, 50.0);
    engine.open(day(2), &stuck).unwrap();
    engine.close(&stuck).unwrap();
    engine.decide(day(2), &[hold(true)], everywhere).unwrap();
    // The base is now 50 (band 30..): the lower limit is 20; a price of 45 is free.
    let opening = engine
        .open(day(3), &Session::default().flat(A, 45.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![-6600]);
    assert!(engine.valuate().unwrap().positions.is_empty());
}

#[test]
fn a_sell_at_the_upper_limit_fills() {
    let mut engine = holding();
    engine.decide(day(1), &[hold(true)], everywhere).unwrap();
    let opening = engine
        .open(day(2), &Session::default().flat(A, 150.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![-6600]);
}

#[test]
fn the_base_price_follows_a_split_at_the_session() {
    // The close 1,000 and a 1:2 split (factor 0.5): the base per new share is 500 (band
    // 500..700, width 100), so 600 is the upper limit. Unrestated, 1,000 would put it at 1,300.
    let mut engine = engine("1000000");
    decide_buy(&mut engine, day(0), 1000.0);
    let opening = engine
        .open(day(1), &Session::default().flat(A, 600.0).factor(A, 0.5))
        .unwrap();
    assert_eq!(opening.orders[0].status, Status::Unfilled);
    let mut engine = self::engine("1000000");
    decide_buy(&mut engine, day(0), 1000.0);
    let opening = engine
        .open(day(1), &Session::default().flat(A, 599.0).factor(A, 0.5))
        .unwrap();
    assert_eq!(opening.orders[0].status, Status::Filled);
}

#[test]
fn a_held_position_converted_by_a_split_has_its_limits_per_new_share() {
    // Shares of A bought at 100; the close 100; a 1:2 split makes the base 50 (width
    // 30), the lower limit 20.
    let mut engine = holding();
    engine.decide(day(1), &[hold(true)], everywhere).unwrap();
    let stuck = Session::default().flat(A, 20.0).factor(A, 0.5);
    let opening = engine.open(day(2), &stuck).unwrap();
    assert!(filled(&opening).is_empty());
    assert_eq!(opening.limit_day_waits, 1);
}

#[test]
fn an_add_buy_of_a_holding_at_the_upper_limit_stays_pending() {
    let mut engine = holding();
    // The Strategy has no holding limit: the holding's Entry adds.
    decide_buy(&mut engine, day(1), 100.0);
    let opening = engine
        .open(day(2), &Session::default().flat(A, 150.0))
        .unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(opening.limit_day_waits, 1);
}

#[test]
fn a_carried_add_buy_keeps_its_base_as_restated_by_a_split() {
    // The holding's close 100 is the add BUY's base. A 1:2 split at the next session makes
    // it 50 (width 30): the upper limit is 80, the BUY is stuck and carried.
    let mut engine = holding();
    decide_buy(&mut engine, day(1), 100.0);
    let split = Session::default().flat(A, 80.0).factor(A, 0.5);
    let opening = engine.open(day(2), &split).unwrap();
    assert!(opening.orders.is_empty());
    assert_eq!(opening.limit_day_waits, 1);
    engine.close(&split).unwrap();
    // The next session has no split. The base stays 50 (upper limit 80): 80 is still stuck.
    // Back at the unrestated 100 the limit would be 130 and the BUY would fill at 80.
    let next = Session::default().flat(A, 80.0);
    let opening = engine.open(day(3), &next).unwrap();
    assert!(opening.orders.is_empty(), "{:?}", opening.orders);
    assert_eq!(opening.limit_day_waits, 1);
    engine.close(&next).unwrap();
    // Below the restated limit it fills.
    let free = Session::default().flat(A, 79.0);
    let opening = engine.open(day(4), &free).unwrap();
    assert!(filled(&opening)[0] > 0);
}

#[test]
fn an_add_buy_carried_through_a_session_without_a_price_row_keeps_its_restated_base() {
    // The same 1:2 split, on a session that has a factor row but no price row: the add BUY
    // stays pending (no open) and its base becomes 50.
    let mut engine = holding();
    decide_buy(&mut engine, day(1), 100.0);
    let split = Session::default().factor(A, 0.5);
    let opening = engine.open(day(2), &split).unwrap();
    assert!(opening.orders.is_empty());
    engine.close(&split).unwrap();
    // No split now: the upper limit of the base 50 is 80, so 80 is stuck. At the unrestated
    // 100 the limit would be 130 and the BUY would fill.
    let next = Session::default().flat(A, 80.0);
    let opening = engine.open(day(3), &next).unwrap();
    assert!(opening.orders.is_empty(), "{:?}", opening.orders);
    assert_eq!(opening.limit_day_waits, 1);
}

#[test]
fn a_session_without_volume_or_a_base_bounds_nothing() {
    let mut engine = engine("100000");
    decide_buy(&mut engine, day(0), 100.0);
    // 100,000 / 15,000 per lot at the upper limit: 6 lots.
    let opening = engine
        .open(day(1), &Session::default().flat(A, 100.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![600]);
    assert_eq!(opening.volume_capped, 0);
}

#[test]
fn the_volume_bounds_the_lots_of_a_buy() {
    for (volume, shares, capped, released) in [
        (10_000.0, 600, 0, 0),
        // Exactly the lots decided.
        (600.0, 600, 0, 0),
        // 350 shares of volume: 3 lots.
        (350.0, 300, 1, 0),
        // Less than one lot.
        (99.0, 0, 0, 1),
        (0.0, 0, 0, 1),
    ] {
        let mut engine = engine("100000");
        decide_buy(&mut engine, day(0), 100.0);
        let opening = engine
            .open(day(1), &Session::default().flat(A, 100.0).volume(A, volume))
            .unwrap();
        let fills = filled(&opening);
        assert_eq!(fills.first().copied().unwrap_or(0), shares, "{volume}");
        assert_eq!(opening.volume_capped, capped, "{volume}");
        assert_eq!(opening.volume_released, released, "{volume}");
        // The cash the volume left unused stays.
        assert_eq!(
            engine.cash(),
            cash("100000") - Decimal::from(shares * 100),
            "{volume}"
        );
        // A released signal is not an order.
        assert_eq!(opening.orders.len(), usize::from(released == 0), "{volume}");
    }
}

#[test]
fn a_sell_is_not_bounded_by_the_volume() {
    let mut engine = holding();
    engine.decide(day(1), &[hold(true)], everywhere).unwrap();
    let opening = engine
        .open(day(2), &Session::default().flat(A, 100.0).volume(A, 100.0))
        .unwrap();
    assert_eq!(filled(&opening), vec![-6600]);
}
