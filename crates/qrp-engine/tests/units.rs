//! The trading unit per instrument ([`Engine::with_units`]): an instrument that is named
//! trades in its own unit, the others in the run's, and a run that names none is the run
//! [`Engine::new`] gives.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Bar, Candidate, Costs, Decimal, Engine, EngineError, FactorRow, Instrument, Opening, Quotes,
};

const A: Instrument = 0;
const B: Instrument = 1;

fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

fn cash(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn costs(commission_rate: f64, slippage_bps: f64) -> Costs {
    Costs {
        commission_rate,
        slippage_bps,
        withholding_tax: false,
    }
}

#[derive(Default)]
struct Session {
    bars: HashMap<Instrument, Bar>,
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
        self
    }
}

impl Quotes for Session {
    fn bar(&self, i: Instrument) -> Option<Bar> {
        self.bars.get(&i).copied()
    }

    fn factor(&self, i: Instrument) -> FactorRow {
        if self.bars.contains_key(&i) {
            FactorRow::Value(1.0)
        } else {
            FactorRow::Absent
        }
    }
}

fn candidate(i: Instrument, buy_rank: Option<u32>, exit1: bool) -> Candidate {
    Candidate {
        instrument: i,
        exit: Some(false),
        buy_rank,
        exit1,
        delisting: false,
    }
}

fn everywhere(_: Instrument) -> bool {
    true
}

/// The shares each filled order of an opening traded, by instrument.
fn filled(opening: &Opening) -> Vec<(Instrument, i64)> {
    opening
        .orders
        .iter()
        .filter_map(|o| o.fill.map(|f| (o.instrument, f.quantity)))
        .collect()
}

#[test]
fn a_named_instrument_is_bought_in_its_own_unit() {
    // 100,000 at an open of 120: 800 shares in lots of 100, 830 in lots of 10, 833 one by one.
    for (unit, shares, left) in [(100, 800, "4000"), (10, 830, "400"), (1, 833, "40")] {
        let mut engine = Engine::new(cash("100000"), costs(0.0, 0.0), 100)
            .unwrap()
            .with_units([(A, unit)])
            .unwrap();
        assert_eq!(engine.unit_of(A), unit);
        assert_eq!(engine.unit_of(B), 100);
        engine
            .decide(day(0), &[candidate(A, Some(1), false)], everywhere)
            .unwrap();
        let opening = engine
            .open(day(1), &Session::default().bar(A, 120.0, 121.0))
            .unwrap();
        assert_eq!(filled(&opening), [(A, shares)]);
        assert_eq!(engine.cash().normalize().to_string(), left);
        assert_eq!(engine.position(A).unwrap().lots, shares as u64 / unit);
    }
}

#[test]
fn the_cost_of_a_lot_follows_the_unit() {
    // One share at 120 with 10 bps of slippage and a 1% commission costs 121.3212.
    let mut engine = Engine::new(cash("100000"), costs(0.01, 10.0), 100)
        .unwrap()
        .with_units([(A, 1)])
        .unwrap();
    engine
        .decide(day(0), &[candidate(A, Some(1), false)], everywhere)
        .unwrap();
    let opening = engine
        .open(day(1), &Session::default().bar(A, 120.0, 121.0))
        .unwrap();
    // 824 shares cost 99,968.6688; a 825th would pass 100,000.
    assert_eq!(filled(&opening), [(A, 824)]);
    assert_eq!(engine.cash().normalize().to_string(), "31.3312");
}

#[test]
fn instruments_of_different_units_share_the_cash_of_a_day() {
    let mut engine = Engine::new(cash("100000"), costs(0.0, 0.0), 100)
        .unwrap()
        .with_units([(B, 1)])
        .unwrap();
    engine
        .decide(
            day(0),
            &[candidate(A, Some(1), false), candidate(B, Some(2), false)],
            everywhere,
        )
        .unwrap();
    let session = Session::default().bar(A, 120.0, 121.0).bar(B, 30.0, 31.0);
    let opening = engine.open(day(1), &session).unwrap();
    // A takes 800 shares (96,000) in lots of 100; the 4,000 left buy 133 shares of B.
    assert_eq!(filled(&opening), [(A, 800), (B, 133)]);
    assert_eq!(engine.cash().normalize().to_string(), "10");
}

#[test]
fn the_pre_selection_reads_the_unit() {
    // 5,000 of cash and a price of 100: a lot of 100 costs 10,000, one of 10 costs 1,000.
    let engine = Engine::new(cash("5000"), costs(0.0, 0.0), 100)
        .unwrap()
        .with_units([(A, 10), (B, 1000)])
        .unwrap();
    assert!(engine.has_units());
    assert!(engine.affordable(A, 100.0).unwrap());
    assert!(!engine.affordable(B, 100.0).unwrap());
    assert!(!engine.affordable(2, 100.0).unwrap());
    assert_eq!(engine.affordable_by_float(A, 100.0), Some(true));
    assert_eq!(engine.affordable_by_float(B, 100.0), Some(false));
    // Exactly the cash: the float comparison leaves it to the decimal one.
    assert_eq!(engine.affordable_by_float(A, 500.0), None);
    assert!(engine.affordable(A, 500.0).unwrap());
    assert!(!engine.affordable(A, 500.01).unwrap());
    assert_eq!(engine.unit_scale(A), 0.1);
    assert_eq!(engine.unit_scale(2), 1.0);
}

#[test]
fn the_first_stage_sells_whole_lots_of_the_unit() {
    let mut engine = Engine::new(cash("100000"), costs(0.0, 0.0), 100)
        .unwrap()
        .with_units([(A, 1)])
        .unwrap();
    engine
        .decide(day(0), &[candidate(A, Some(1), false)], everywhere)
        .unwrap();
    let session = Session::default().bar(A, 120.0, 121.0);
    engine.open(day(1), &session).unwrap();
    engine.close(&session).unwrap();
    engine
        .decide(day(1), &[candidate(A, None, true)], everywhere)
        .unwrap();
    let opening = engine.open(day(2), &session).unwrap();
    // A half of 833 lots of one share, rounded down.
    assert_eq!(filled(&opening), [(A, -416)]);
    assert_eq!(engine.holding(A), Some(417));
}

#[test]
fn a_run_that_names_no_other_unit_is_the_run_without_units() {
    let run = |engine: Engine| {
        let mut engine = engine;
        let session = Session::default().bar(A, 120.0, 121.0).bar(B, 30.0, 31.0);
        engine
            .decide(
                day(0),
                &[candidate(A, Some(1), false), candidate(B, Some(2), false)],
                everywhere,
            )
            .unwrap();
        let first = engine.open(day(1), &session).unwrap();
        engine.close(&session).unwrap();
        engine
            .decide(day(1), &[candidate(A, None, true)], everywhere)
            .unwrap();
        let second = engine.open(day(2), &session).unwrap();
        (first.orders, second.orders, engine.cash())
    };
    let plain = Engine::new(cash("100000"), costs(0.01, 10.0), 100).unwrap();
    let named = plain.clone().with_units([(A, 100), (B, 100)]).unwrap();
    assert!(!named.has_units());
    assert_eq!(run(plain), run(named));
}

#[test]
fn a_unit_of_zero_is_refused() {
    let engine = Engine::new(cash("100000"), costs(0.0, 0.0), 100).unwrap();
    assert!(matches!(
        engine.with_units([(A, 0)]),
        Err(EngineError::CostModelUnsupported)
    ));
}
