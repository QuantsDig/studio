//! When a SELL's cash buys ([`Engine::with_account`]): from the next decision on (the
//! default, the run [`Engine::new`] gives), or at the same open.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Account, Bar, BuyHold, Candidate, Costs, Decimal, Engine, FactorRow, Instrument, Opening,
    Proceeds, Quotes, Sizing, Withheld,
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

/// 100,000 of cash, lots of 100 shares sized at D by the upper limit; A is bought on day 1
/// (100 shares at 500) and its Exit holds on day 1's decision, which also ranks a BUY of B.
/// Returns the engine after that decision's sizing, B's rank and the BUYs withheld.
fn sell_a_and_buy_b(
    proceeds: Proceeds,
    b_close: f64,
) -> (Engine, Option<u32>, Vec<(Instrument, Withheld)>) {
    let mut engine = Engine::new(cash("100000"), costs(0.0, 0.0), 100)
        .unwrap()
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
        .with_account(Account {
            proceeds,
            ..Account::default()
        });
    // A closes at 500: the upper limit is 600, a lot holds 60,000, one lot is bought.
    let mut first = [candidate(A, Some(1), false)];
    let withheld = engine.limit_buys(day(0), &mut first, |_| 500.0).unwrap();
    assert!(withheld.is_empty());
    engine.decide(day(0), &first, everywhere).unwrap();
    let session = Session::default()
        .bar(A, 500.0, 500.0)
        .bar(B, b_close, b_close);
    let opening = engine.open(day(1), &session).unwrap();
    assert_eq!(filled(&opening), [(A, 100)]);
    engine.close(&session).unwrap();
    assert_eq!(engine.cash().normalize().to_string(), "50000");
    let mut second = [
        Candidate {
            exit: Some(true),
            ..candidate(A, None, false)
        },
        candidate(B, Some(1), false),
    ];
    let withheld = engine
        .limit_buys(
            day(1),
            &mut second,
            |i| if i == A { 500.0 } else { b_close },
        )
        .unwrap();
    engine.decide(day(1), &second, everywhere).unwrap();
    (engine, second[1].buy_rank, withheld)
}

#[test]
fn by_default_the_cash_of_a_sell_buys_from_the_next_decision() {
    // B closes at 400: the upper limit is 480, a lot holds 48,000. 50,000 buys one.
    let (mut engine, rank, withheld) = sell_a_and_buy_b(Proceeds::NextDecision, 400.0);
    assert_eq!((rank, withheld.len()), (Some(1), 0));
    let opening = engine
        .open(
            day(2),
            &Session::default().bar(A, 500.0, 500.0).bar(B, 400.0, 400.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), [(A, -100), (B, 100)]);
    assert_eq!(engine.cash().normalize().to_string(), "60000");
}

#[test]
fn the_same_morning_rule_sizes_the_buys_with_the_sells_expected_cash() {
    // 50,000 of cash and A's 100 shares at its close of 500: 100,000 buys two lots of B.
    let (mut engine, rank, withheld) = sell_a_and_buy_b(Proceeds::SameMorning, 400.0);
    assert_eq!((rank, withheld.len()), (Some(1), 0));
    let opening = engine
        .open(
            day(2),
            &Session::default().bar(A, 500.0, 500.0).bar(B, 400.0, 400.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), [(A, -100), (B, 200)]);
    assert_eq!(engine.cash().normalize().to_string(), "20000");
}

#[test]
fn a_sell_that_brings_less_than_expected_buys_fewer_lots() {
    // A opens at 420 and B at 470: 50,000 and 42,000 buy one lot of B, not the two decided.
    let (mut engine, ..) = sell_a_and_buy_b(Proceeds::SameMorning, 400.0);
    let opening = engine
        .open(
            day(2),
            &Session::default().bar(A, 420.0, 430.0).bar(B, 470.0, 475.0),
        )
        .unwrap();
    assert_eq!(filled(&opening), [(A, -100), (B, 100)]);
    assert_eq!(engine.cash().normalize().to_string(), "45000");
}

#[test]
fn a_lot_beyond_the_cash_and_the_sells_is_withheld_either_way() {
    // B closes at 900: the upper limit is 1,050, a lot holds 105,000.
    for proceeds in [Proceeds::NextDecision, Proceeds::SameMorning] {
        let (_, rank, withheld) = sell_a_and_buy_b(proceeds, 900.0);
        assert_eq!(rank, None);
        assert_eq!(withheld, [(B, Withheld::Cash)]);
    }
}

#[test]
fn the_pre_selection_counts_what_the_holdings_could_bring() {
    // A lot of B at a close of 900 costs 90,000: beyond the cash of 50,000, within it and
    // A's 50,000.
    let (engine, ..) = sell_a_and_buy_b(Proceeds::NextDecision, 400.0);
    assert!(!engine.affordable(B, 900.0).unwrap());
    let (engine, ..) = sell_a_and_buy_b(Proceeds::SameMorning, 400.0);
    assert!(engine.affordable(B, 900.0).unwrap());
    assert!(!engine.affordable(B, 1100.0).unwrap());
}
