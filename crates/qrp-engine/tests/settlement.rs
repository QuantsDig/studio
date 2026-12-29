//! A holding of a delisted instrument is cashed in at its latest close on the delisting
//! day (quantity-engine.md §4.6a): the cash, the tax, the pending orders and the default.

use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Bar, Candidate, Costs, Decimal, Engine, FactorRow, Instrument, Quotes, SettlementReason, Status,
};

const A: Instrument = 0;

fn ymd(y: i32, m: u32, d: u32) -> Date {
    Date::from_ymd(y, m, d).unwrap()
}

fn cash(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn costs(withholding_tax: bool) -> Costs {
    Costs {
        commission_rate: 0.0,
        slippage_bps: 0.0,
        withholding_tax,
    }
}

/// A's rows of a session (`open`, `close`; none for a session without a row) and what the
/// session says of its delisting.
struct Session {
    bar: Option<(f64, f64)>,
    settle: Option<SettlementReason>,
}

impl Quotes for Session {
    fn bar(&self, _: Instrument) -> Option<Bar> {
        self.bar.map(|(open, close)| Bar {
            open,
            high: open.max(close),
            low: open.min(close),
            close,
        })
    }

    fn factor(&self, _: Instrument) -> FactorRow {
        if self.bar.is_some() {
            FactorRow::Value(1.0)
        } else {
            FactorRow::Absent
        }
    }

    fn delisting_settlement(&self, _: Instrument) -> Option<SettlementReason> {
        self.settle
    }
}

fn priced(open: f64, close: f64) -> Session {
    Session {
        bar: Some((open, close)),
        settle: None,
    }
}

fn delisted(reason: Option<SettlementReason>) -> Session {
    Session {
        bar: None,
        settle: reason,
    }
}

fn candidate(exit: bool, buy: bool) -> Candidate {
    Candidate {
        instrument: A,
        exit: Some(exit),
        buy_rank: buy.then_some(1),
        exit1: false,
        delisting: false,
    }
}

/// One lot (100 shares) bought at 10 on 2024-06-04, its last close 20.
fn held(withholding_tax: bool) -> Engine {
    let mut engine = Engine::new(cash("1500"), costs(withholding_tax), 100).unwrap();
    let everywhere = |_: Instrument| true;
    engine
        .decide(ymd(2024, 6, 3), &[candidate(false, true)], everywhere)
        .unwrap();
    engine.open(ymd(2024, 6, 4), &priced(10.0, 20.0)).unwrap();
    engine.close(&priced(10.0, 20.0)).unwrap();
    assert_eq!(engine.holding(A), Some(100));
    engine
}

#[test]
fn a_holding_of_a_delisted_instrument_is_cashed_in_at_its_latest_close() {
    let mut engine = held(false);
    let opening = engine
        .open(ymd(2024, 6, 5), &delisted(Some(SettlementReason::NoNotice)))
        .unwrap();
    assert_eq!(opening.settlements.len(), 1);
    let s = opening.settlements[0];
    assert_eq!(
        (s.quantity, s.price, s.cash_in, s.tax),
        (100, 20.0, 2000.0, 0.0)
    );
    assert_eq!(s.reason, SettlementReason::NoNotice);
    assert_eq!(s.session, ymd(2024, 6, 5));
    // The 500 left after the purchase and the 2000 of the settlement; no position remains.
    assert_eq!(engine.cash().normalize().to_string(), "2500");
    assert_eq!(engine.holding(A), None);
    assert!(engine.valuate().unwrap().positions.is_empty());
}

#[test]
fn the_settlement_is_a_sale_for_the_tax() {
    let mut engine = held(true);
    let opening = engine
        .open(
            ymd(2024, 6, 5),
            &delisted(Some(SettlementReason::NoticeUnsold)),
        )
        .unwrap();
    // Gain 2000 − 1000 = 1000: 153 income tax and 50 resident tax (costs.md §4).
    let s = opening.settlements[0];
    assert_eq!((s.cash_in, s.tax), (2000.0, 203.0));
    assert_eq!(s.reason, SettlementReason::NoticeUnsold);
    assert_eq!(engine.cash().normalize().to_string(), "2297");
}

#[test]
fn a_pending_sale_of_the_settled_holding_is_cancelled() {
    let mut engine = held(false);
    let everywhere = |_: Instrument| true;
    engine
        .decide(ymd(2024, 6, 4), &[candidate(true, false)], everywhere)
        .unwrap();
    assert_eq!(
        engine.pending_direction(A),
        Some(qrp_engine::Direction::Sell)
    );
    let opening = engine
        .open(
            ymd(2024, 6, 5),
            &delisted(Some(SettlementReason::NoticeUnsold)),
        )
        .unwrap();
    assert_eq!(opening.settlements.len(), 1);
    assert_eq!(opening.orders.len(), 1);
    assert_eq!(opening.orders[0].status, Status::Cancelled);
    assert!(opening.orders[0].fill.is_none());
    assert_eq!(engine.pending_direction(A), None);
}

#[test]
fn a_holding_without_a_row_is_carried_unless_the_quotes_settle_it() {
    let mut engine = held(false);
    let opening = engine.open(ymd(2024, 6, 5), &delisted(None)).unwrap();
    assert!(opening.settlements.is_empty());
    assert_eq!(engine.holding(A), Some(100));
    assert_eq!(engine.cash().normalize().to_string(), "500");
    // A priced session is never settled, whatever the quotes say.
    let mut priced_day = priced(10.0, 10.0);
    priced_day.settle = Some(SettlementReason::NoNotice);
    let opening = engine.open(ymd(2024, 6, 6), &priced_day).unwrap();
    assert!(opening.settlements.is_empty());
    assert_eq!(engine.holding(A), Some(100));
}
