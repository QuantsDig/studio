//! The withholding tax of costs.md §4: hand-computed examples.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{Bar, Candidate, Costs, Decimal, Engine, FactorRow, Instrument, Opening, Quotes};

const A: Instrument = 0;

fn ymd(y: i32, m: u32, d: u32) -> Date {
    Date::from_ymd(y, m, d).unwrap()
}

fn cash(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn costs(commission_rate: f64, withholding_tax: bool) -> Costs {
    Costs {
        commission_rate,
        slippage_bps: 0.0,
        withholding_tax,
    }
}

struct Quote(HashMap<Instrument, Bar>);

impl Quotes for Quote {
    fn bar(&self, i: Instrument) -> Option<Bar> {
        self.0.get(&i).copied()
    }

    fn factor(&self, i: Instrument) -> FactorRow {
        if self.0.contains_key(&i) {
            FactorRow::Value(1.0)
        } else {
            FactorRow::Absent
        }
    }
}

fn at(price: f64) -> Quote {
    Quote(HashMap::from([(
        A,
        Bar {
            open: price,
            high: price,
            low: price,
            close: price,
        },
    )]))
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

fn sell() -> Candidate {
    Candidate {
        instrument: A,
        exit: Some(true),
        buy_rank: None,
        exit1: false,
        delisting: false,
    }
}

/// One lot (100 shares) bought at the open of `buy_day` and sold at the open of `sell_day`.
fn round_trip(
    engine: &mut Engine,
    buy_day: Date,
    buy_price: f64,
    sell_day: Date,
    sell_price: f64,
) -> Opening {
    let everywhere = |_: Instrument| true;
    engine
        .decide(Date(buy_day.0 - 1), &[buy()], everywhere)
        .unwrap();
    engine.open(buy_day, &at(buy_price)).unwrap();
    engine.close(&at(buy_price)).unwrap();
    engine
        .decide(Date(sell_day.0 - 1), &[sell()], everywhere)
        .unwrap();
    engine
        .open(sell_day, &at(sell_price))
        .unwrap_or_else(|e| panic!("{e}"))
}

fn cash_of(engine: &Engine) -> String {
    engine.cash().normalize().to_string()
}

#[test]
fn a_gain_is_taxed_at_the_sell() {
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let opening = round_trip(&mut engine, ymd(2024, 6, 4), 10.0, ymd(2024, 6, 5), 20.0);
    let fill = opening.orders[0].fill.unwrap();
    // Gain 2000 − 1000 = 1000: income tax 15.315% = 153.15 → 153 and resident tax 5% =
    // 50 (each cut down to the yen).
    assert_eq!((fill.tax, fill.cost), (203.0, 203.0));
    assert_eq!(cash_of(&engine), "2297");
}

#[test]
fn the_option_off_takes_nothing() {
    let mut engine = Engine::new(cash("1500"), costs(0.0, false), 100).unwrap();
    let opening = round_trip(&mut engine, ymd(2024, 6, 4), 10.0, ymd(2024, 6, 5), 20.0);
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!((fill.tax, fill.cost), (0.0, 0.0));
    assert_eq!(cash_of(&engine), "2500");
}

#[test]
fn a_loss_the_same_year_refunds_the_tax_withheld() {
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    round_trip(&mut engine, ymd(2024, 6, 4), 10.0, ymd(2024, 6, 5), 20.0);
    // 2297 after the gain buys one lot at 20 (2000) and sells it at 15: a loss of 500 leaves
    // 500 for the year: 76.575 → 76 and 25, so 203 − 101 = 102 comes back.
    let opening = round_trip(&mut engine, ymd(2024, 6, 6), 20.0, ymd(2024, 6, 7), 15.0);
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!(fill.tax, -102.0);
    // 2297 − 2000 + 1500 + 102.
    assert_eq!(cash_of(&engine), "1899");
}

#[test]
fn a_loss_first_takes_nothing_and_offsets_the_later_gain() {
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let loss = round_trip(&mut engine, ymd(2024, 6, 4), 10.0, ymd(2024, 6, 5), 5.0);
    assert_eq!(loss.orders[0].fill.unwrap().tax, 0.0);
    // 1000 left: one lot at 10, sold at 20, gains 1000; with the loss of 500 the year's
    // total is 500 → tax 101.
    let gain = round_trip(&mut engine, ymd(2024, 6, 6), 10.0, ymd(2024, 6, 7), 20.0);
    assert_eq!(gain.orders[0].fill.unwrap().tax, 101.0);
}

#[test]
fn the_year_is_the_settlement_date_two_sessions_later() {
    // The exchange is closed from 31 December to 3 January. A gain sold Thursday
    // 2024-12-26 settles Monday 12-30 (2024); a loss sold the next day, Friday 12-27,
    // settles on Monday 2025-01-06 (2025): it takes no part of the 2024 tax back.
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let gain = round_trip(
        &mut engine,
        ymd(2024, 12, 24),
        10.0,
        ymd(2024, 12, 26),
        20.0,
    );
    assert_eq!(gain.orders[0].fill.unwrap().tax, 203.0);
    let loss = round_trip(
        &mut engine,
        ymd(2024, 12, 25),
        20.0,
        ymd(2024, 12, 27),
        15.0,
    );
    assert_eq!(loss.orders[0].fill.unwrap().tax, 0.0);
    // The 2025 loss does not come back later either: a 2025 gain is taxed on its own.
    let again = round_trip(&mut engine, ymd(2025, 1, 6), 10.0, ymd(2025, 1, 7), 20.0);
    assert!(again.orders[0].fill.unwrap().tax > 0.0);
    // Both settle in 2024 (sold Dec 24 and Dec 26): the loss refunds.
    let mut same = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    round_trip(&mut same, ymd(2024, 12, 20), 10.0, ymd(2024, 12, 24), 20.0);
    let loss = round_trip(&mut same, ymd(2024, 12, 25), 20.0, ymd(2024, 12, 26), 15.0);
    assert_eq!(loss.orders[0].fill.unwrap().tax, -102.0);
}

#[test]
fn the_buys_commission_is_part_of_the_acquisition_cost() {
    // Commission 1%: 100 shares at 10 cost 1000 + 10. Sold at 20 with a 1% fee: 2000 − 20.
    // Gain = 1980 − 1010 = 970: 148.5555 → 148 and 48.5 → 48.
    let mut engine = Engine::new(cash("1500"), costs(0.01, true), 100).unwrap();
    let opening = round_trip(&mut engine, ymd(2024, 6, 4), 10.0, ymd(2024, 6, 5), 20.0);
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!(fill.tax, 196.0);
    assert_eq!(fill.cost, 20.0 + 196.0);
}

#[test]
fn a_split_keeps_the_acquisition_cost() {
    // 100 shares bought at 10 become 200 at an adjustment factor of 0.5; sold at 10 each
    // (2000) they gain 1000, as without the split.
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let everywhere = |_: Instrument| true;
    engine
        .decide(ymd(2024, 6, 3), &[buy()], everywhere)
        .unwrap();
    engine.open(ymd(2024, 6, 4), &at(10.0)).unwrap();
    engine.close(&at(10.0)).unwrap();
    engine
        .decide(ymd(2024, 6, 4), &[sell()], everywhere)
        .unwrap();
    let mut split = at(10.0);
    split.0.insert(
        A,
        Bar {
            open: 10.0,
            high: 10.0,
            low: 10.0,
            close: 10.0,
        },
    );
    struct Halved(Quote);
    impl Quotes for Halved {
        fn bar(&self, i: Instrument) -> Option<Bar> {
            self.0.bar(i)
        }
        fn factor(&self, _: Instrument) -> FactorRow {
            FactorRow::Value(0.5)
        }
    }
    let opening = engine.open(ymd(2024, 6, 5), &Halved(split)).unwrap();
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!(fill.quantity, -200);
    assert_eq!(fill.tax, 203.0);
}

#[test]
fn a_fraction_of_a_share_is_a_sale_and_the_rest_keeps_the_cost() {
    // 100 shares bought at 10 (1,000) merge 3 into 1 at the factor 3: 33 shares and a
    // third of a share, paid 10 in cash (its cost 10: no gain). The 33 carry the other 990
    // (30 each); sold at 40 (1,320) they gain 330: 50.5395 → 50 and 16.5 → 16.
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let everywhere = |_: Instrument| true;
    engine
        .decide(ymd(2024, 6, 3), &[buy()], everywhere)
        .unwrap();
    engine.open(ymd(2024, 6, 4), &at(10.0)).unwrap();
    engine.close(&at(10.0)).unwrap();
    engine
        .decide(ymd(2024, 6, 4), &[sell()], everywhere)
        .unwrap();
    struct Merged(Quote);
    impl Quotes for Merged {
        fn bar(&self, i: Instrument) -> Option<Bar> {
            self.0.bar(i)
        }
        fn factor(&self, _: Instrument) -> FactorRow {
            FactorRow::Value(3.0)
        }
    }
    let opening = engine.open(ymd(2024, 6, 5), &Merged(at(40.0))).unwrap();
    assert_eq!(opening.adjustments[0].quantity_after, 33);
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!((fill.quantity, fill.tax), (-33, 66.0));
    // 500 + 10 (the fraction) + 1320 − 66.
    assert_eq!(cash_of(&engine), "1764");
}

// --- A9-5②: more hand-computed examples. The expected values below are worked out by hand
// from costs.md §4 (the working is in each comment); none is read off the engine.

const B: Instrument = 1;

fn bar_of(price: f64) -> Bar {
    Bar {
        open: price,
        high: price,
        low: price,
        close: price,
    }
}

/// Quotes with a row for `instrument` only.
fn only(instrument: Instrument, price: f64) -> Quote {
    Quote(HashMap::from([(instrument, bar_of(price))]))
}

fn call(instrument: Instrument, buy_rank: Option<u32>, exit: bool, exit1: bool) -> Candidate {
    Candidate {
        instrument,
        exit: Some(exit),
        buy_rank,
        exit1,
        delisting: false,
    }
}

/// One BUY decided on the day before `buy_day` and filled at its open, then `decision` on
/// the day before `sell_day`, filled at the open of `sell_day`.
fn trade(
    engine: &mut Engine,
    instrument: Instrument,
    (buy_day, buy_price): (Date, f64),
    (sell_day, sell_price): (Date, f64),
    decision: Candidate,
) -> Opening {
    let everywhere = |_: Instrument| true;
    engine
        .decide(
            Date(buy_day.0 - 1),
            &[call(instrument, Some(1), false, false)],
            everywhere,
        )
        .unwrap();
    engine.open(buy_day, &only(instrument, buy_price)).unwrap();
    engine.close(&only(instrument, buy_price)).unwrap();
    engine
        .decide(Date(sell_day.0 - 1), &[decision], everywhere)
        .unwrap();
    engine
        .open(sell_day, &only(instrument, sell_price))
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_loss_of_another_instrument_in_the_same_year_offsets_the_gain() {
    // Cash 1,500 buys one lot (100 shares) of A at 10 (1,000; a second would need 2,000),
    // sold at 20 (2,000): the gain 1,000 → 153 (153.15) + 50 = 203 withheld; cash
    // 500 + 2,000 − 203 = 2,297.
    let mut engine = Engine::new(cash("1500"), costs(0.0, true), 100).unwrap();
    let gain = trade(
        &mut engine,
        A,
        (ymd(2024, 6, 4), 10.0),
        (ymd(2024, 6, 5), 20.0),
        call(A, None, true, false),
    );
    assert_eq!(gain.orders[0].fill.unwrap().tax, 203.0);
    assert_eq!(cash_of(&engine), "2297");
    // B: 2,297 buys one lot at 20 (2,000), sold at 15 (1,500): the loss 500 leaves the
    // year's total at 500 → 76 (76.575) + 25 = 101, so 203 − 101 = 102 comes back. Cash
    // 297 + 1,500 + 102 = 1,899.
    let loss = trade(
        &mut engine,
        B,
        (ymd(2024, 6, 6), 20.0),
        (ymd(2024, 6, 7), 15.0),
        call(B, None, true, false),
    );
    assert_eq!(loss.orders[0].fill.unwrap().tax, -102.0);
    assert_eq!(cash_of(&engine), "1899");
}

#[test]
fn the_first_stage_of_a_two_stage_exit_sells_at_the_average_cost() {
    // Cash 2,500 buys two lots (200 shares) at 10: cost 2,000, 10 a share; cash 500.
    // The first stage (exit1) sells half, one lot, at 20 (2,000): the cost of the 100 sold
    // is 100 × 10 = 1,000, the gain 1,000 → 153 + 50 = 203; cash 500 + 2,000 − 203 = 2,297.
    let mut engine = Engine::new(cash("2500"), costs(0.0, true), 100).unwrap();
    let first = trade(
        &mut engine,
        A,
        (ymd(2024, 6, 4), 10.0),
        (ymd(2024, 6, 5), 20.0),
        call(A, None, false, true),
    );
    let fill = first.orders[0].fill.unwrap();
    assert_eq!((fill.quantity, fill.tax), (-100, 203.0));
    assert_eq!(cash_of(&engine), "2297");
    // The 100 left still cost 10 a share. Sold at 15 (1,500) they gain 500: the year's total
    // 1,500 → 229 (229.725) + 75 = 304, of which 203 is withheld: 101 more.
    // Cash 2,297 + 1,500 − 101 = 3,696.
    engine
        .decide(ymd(2024, 6, 5), &[call(A, None, true, false)], |_| true)
        .unwrap();
    engine.close(&only(A, 20.0)).unwrap();
    let rest = engine.open(ymd(2024, 6, 6), &only(A, 15.0)).unwrap();
    let fill = rest.orders[0].fill.unwrap();
    assert_eq!((fill.quantity, fill.tax), (-100, 101.0));
    assert_eq!(cash_of(&engine), "3696");
}

#[test]
fn an_add_averages_the_acquisition_cost_again() {
    // Cash 3,500 buys one lot at 25 (2,500; two would need 5,000): cash 1,000.
    let mut engine = Engine::new(cash("3500"), costs(0.0, true), 100).unwrap();
    let everywhere = |_: Instrument| true;
    engine
        .decide(
            ymd(2024, 6, 3),
            &[call(A, Some(1), false, false)],
            everywhere,
        )
        .unwrap();
    engine.open(ymd(2024, 6, 4), &only(A, 25.0)).unwrap();
    engine.close(&only(A, 25.0)).unwrap();
    // An add: a BUY of the held instrument. 1,000 buys one lot at 10: 200 shares for 3,500,
    // 17.5 a share; cash 0.
    engine
        .decide(
            ymd(2024, 6, 4),
            &[call(A, Some(1), false, false)],
            everywhere,
        )
        .unwrap();
    engine.open(ymd(2024, 6, 5), &only(A, 10.0)).unwrap();
    engine.close(&only(A, 10.0)).unwrap();
    assert_eq!(cash_of(&engine), "0");
    // All 200 sold at 30 (6,000): the gain 6,000 − 3,500 = 2,500 → 382 (382.875) + 125 = 507.
    // Cash 6,000 − 507 = 5,493.
    engine
        .decide(ymd(2024, 6, 5), &[call(A, None, true, false)], everywhere)
        .unwrap();
    let sold = engine.open(ymd(2024, 6, 6), &only(A, 30.0)).unwrap();
    let fill = sold.orders[0].fill.unwrap();
    assert_eq!((fill.quantity, fill.tax), (-200, 507.0));
    assert_eq!(cash_of(&engine), "5493");
}

#[test]
fn a_loss_of_one_year_is_not_carried_into_the_next_year() {
    // Sold on 2024-12-26 at 15 after buying at 20: a loss of 500, settled on 12-30 (2024),
    // with nothing withheld. The gain of 1,000 sold on 2025-01-07 (settled 01-09, 2025) is
    // taxed whole: 153 + 50 = 203, not the 101 that a carry of the 500 would leave.
    let mut engine = Engine::new(cash("2000"), costs(0.0, true), 100).unwrap();
    let loss = trade(
        &mut engine,
        A,
        (ymd(2024, 12, 24), 20.0),
        (ymd(2024, 12, 26), 15.0),
        call(A, None, true, false),
    );
    assert_eq!(loss.orders[0].fill.unwrap().tax, 0.0);
    // Cash 0 + 1,500 after the loss; one lot at 10 (1,000) leaves 500, sold at 20 → +2,000.
    let gain = trade(
        &mut engine,
        A,
        (ymd(2025, 1, 6), 10.0),
        (ymd(2025, 1, 7), 20.0),
        call(A, None, true, false),
    );
    assert_eq!(gain.orders[0].fill.unwrap().tax, 203.0);
    assert_eq!(cash_of(&engine), "2297");
}
