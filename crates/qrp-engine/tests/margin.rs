//! A margin account ([`Funding::Margin`], quantity-engine.md §4.1b): what it can open, the
//! interest of its loans, the margin call and the end of the term.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Account, Bar, BuyHold, Candidate, Costs, Decimal, Engine, FactorRow, Funding, Instrument,
    Margin, Opening, Quotes, Sizing, Submission, next_nominal_session,
};

const A: Instrument = 0;
const B: Instrument = 1;

/// Monday 2024-06-03 and the days after it.
fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

fn amount(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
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

fn hold(i: Instrument) -> Candidate {
    Candidate {
        instrument: i,
        exit: Some(false),
        buy_rank: None,
        exit1: false,
        delisting: false,
    }
}

fn buy(i: Instrument, rank: u32) -> Candidate {
    Candidate {
        buy_rank: Some(rank),
        ..hold(i)
    }
}

fn everywhere(_: Instrument) -> bool {
    true
}

fn fills(opening: &Opening) -> Vec<(Instrument, i64, Submission)> {
    opening
        .orders
        .iter()
        .filter_map(|o| o.fill.map(|f| (o.instrument, f.quantity, o.submission)))
        .collect()
}

/// 30% of margin for a position, 300,000 at least, positions closed below 20%, 3.65% of
/// interest a year (a 365th of a percent of the loan a day).
fn terms(term_months: u32) -> Margin {
    Margin {
        rate: amount("0.30"),
        min_margin: amount("300000"),
        maintenance: amount("0.20"),
        interest: amount("0.0365"),
        term_months,
        max_leverage: None,
    }
}

fn engine(cash: &str, term_months: u32) -> Engine {
    let costs = Costs {
        commission_rate: 0.0,
        slippage_bps: 0.0,
        withholding_tax: false,
    };
    Engine::new(amount(cash), costs, 100)
        .unwrap()
        .with_account(Account {
            funding: Funding::Margin(terms(term_months)),
            ..Account::default()
        })
}

/// A is ranked on Monday and bought at Tuesday's open of 1,000, which then closes there.
fn bought(cash: &str, term_months: u32) -> Engine {
    let mut engine = engine(cash, term_months);
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let session = Session::default().bar(A, 1000.0, 1000.0);
    let opening = engine.open(day(1), &session).unwrap();
    // 1,000,000 of margin opens 1,000,000 / 0.30 = 3,333,333: 33 lots of 100,000.
    assert_eq!(fills(&opening), [(A, 3300, Submission::EntryNew)]);
    engine.close(&session).unwrap();
    engine
}

#[test]
fn the_margin_opens_its_multiple_and_the_cash_is_what_is_left_of_the_loan() {
    let engine = bought("1000000", 6);
    assert_eq!(engine.cash(), amount("-2300000"));
    // A day of interest so far (bought and settled on the same days): 3,300,000 × 0.0365 / 365.
    let (margin, owed) = engine.margin().unwrap().unwrap();
    assert_eq!(margin, amount("999670"));
    assert_eq!(owed, amount("3300000"));
    assert!(!engine.margin_called());
    // The equity is the cash and the holdings as ever.
    assert_eq!(engine.valuate().unwrap().equity, 1_000_000.0);
}

#[test]
fn a_sell_pays_the_interest_from_settlement_to_settlement() {
    let mut engine = bought("1000000", 6);
    let flat = Session::default().bar(A, 1000.0, 1000.0);
    engine.decide(day(1), &[hold(A)], everywhere).unwrap();
    engine.open(day(2), &flat).unwrap();
    engine.close(&flat).unwrap();
    let exit = Candidate {
        exit: Some(true),
        ..hold(A)
    };
    engine.decide(day(2), &[exit], everywhere).unwrap();
    // Bought on Tuesday (settled on Thursday), sold on Thursday (settled on Monday): five
    // days, both ends counted. 3,300,000 × 0.0365 × 5 / 365 = 1,650.
    let opening = engine.open(day(3), &flat).unwrap();
    let fill = opening.orders[0].fill.unwrap();
    assert_eq!(
        (fill.quantity, fill.interest, fill.cost),
        (-3300, 1650.0, 0.0)
    );
    assert_eq!(engine.cash(), amount("998350"));
    assert_eq!(
        engine.margin().unwrap().unwrap(),
        (amount("998350"), Decimal::ZERO)
    );
}

#[test]
fn a_first_stage_repays_its_share_of_the_loan() {
    let mut engine = bought("1000000", 6);
    let flat = Session::default().bar(A, 1000.0, 1000.0);
    let stage1 = Candidate {
        exit1: true,
        ..hold(A)
    };
    engine.decide(day(1), &[stage1], everywhere).unwrap();
    // Half of 33 lots, rounded down.
    let opening = engine.open(day(2), &flat).unwrap();
    assert_eq!(fills(&opening), [(A, -1600, Submission::ExitStage1)]);
    let (_, owed) = engine.margin().unwrap().unwrap();
    assert_eq!(owed.round_dp(6), amount("1700000"));
}

#[test]
fn a_close_below_the_maintenance_rate_closes_everything_three_sessions_later() {
    let mut engine = bought("1000000", 6);
    engine.decide(day(1), &[hold(A)], everywhere).unwrap();
    // Wednesday closes at 890: the loss is 363,000 and two days of interest 660, the margin
    // 636,340, below 20% of the 3,300,000 owed.
    let fallen = Session::default()
        .bar(A, 1000.0, 890.0)
        .bar(B, 100.0, 100.0);
    engine.open(day(2), &fallen).unwrap();
    engine.close(&fallen).unwrap();
    assert!(engine.margin_called());
    assert_eq!(engine.margin().unwrap().unwrap().0, amount("636340"));
    // No position is opened while the call stands, though the price comes back.
    engine
        .decide(day(2), &[hold(A), buy(B, 1)], everywhere)
        .unwrap();
    let back = Session::default()
        .bar(A, 1000.0, 1000.0)
        .bar(B, 100.0, 100.0);
    let thursday = engine.open(day(3), &back).unwrap();
    assert!(fills(&thursday).is_empty());
    assert_eq!(thursday.released_buys, 1);
    engine.close(&back).unwrap();
    engine
        .decide(day(3), &[hold(A), hold(B)], everywhere)
        .unwrap();
    assert!(fills(&engine.open(day(4), &back).unwrap()).is_empty());
    engine.close(&back).unwrap();
    // Friday's decision closes the position at the open of the third session after the call.
    engine
        .decide(day(4), &[hold(A), hold(B)], everywhere)
        .unwrap();
    let monday = engine.open(day(7), &back).unwrap();
    assert_eq!(fills(&monday), [(A, -3300, Submission::ExitMarginCall)]);
    engine.close(&back).unwrap();
    assert!(!engine.margin_called());
    // The margin opens positions again.
    engine
        .decide(day(7), &[hold(A), buy(B, 1)], everywhere)
        .unwrap();
    let tuesday = engine.open(day(8), &back).unwrap();
    assert_eq!(fills(&tuesday).len(), 1);
    assert_eq!(fills(&tuesday)[0].2, Submission::EntryNew);
}

#[test]
fn a_position_is_closed_at_the_last_open_before_the_end_of_its_term() {
    // Bought on Tuesday 2024-06-04 for a month: closed at the open of Wednesday 2024-07-03.
    let mut engine = bought("1000000", 1);
    let flat = Session::default().bar(A, 1000.0, 1000.0);
    let mut decided = day(1);
    let closed = loop {
        engine.decide(decided, &[hold(A)], everywhere).unwrap();
        let session = next_nominal_session(decided);
        let opening = engine.open(session, &flat).unwrap();
        engine.close(&flat).unwrap();
        if let Some(&(_, quantity, submission)) = fills(&opening).first() {
            break (session, quantity, submission);
        }
        decided = session;
        assert!(session < day(60), "never closed");
    };
    assert_eq!(
        closed,
        (
            Date::parse("2024-07-03").unwrap(),
            -3300,
            Submission::ExitMarginTerm
        )
    );
}

#[test]
fn less_than_the_least_margin_opens_nothing() {
    let mut engine = engine("200000", 6);
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let opening = engine
        .open(day(1), &Session::default().bar(A, 1000.0, 1000.0))
        .unwrap();
    assert!(fills(&opening).is_empty());
    assert_eq!(opening.released_buys, 1);
}

#[test]
fn the_lots_decided_at_d_are_held_at_the_upper_limit_against_the_room() {
    let mut engine = engine("1000000", 6).with_sizing(Sizing::AtDecision(BuyHold::UpperLimit));
    // A closes at 1,000: the upper limit is 1,300, a lot holds 130,000 of the 3,333,333.
    let mut ranked = [buy(A, 1)];
    let withheld = engine.limit_buys(day(0), &mut ranked, |_| 1000.0).unwrap();
    assert!(withheld.is_empty());
    assert!(engine.affordable(A, 1000.0).unwrap());
    engine.decide(day(0), &ranked, everywhere).unwrap();
    let opening = engine
        .open(day(1), &Session::default().bar(A, 1000.0, 1000.0))
        .unwrap();
    assert_eq!(fills(&opening), [(A, 2500, Submission::EntryNew)]);
}

#[test]
fn a_leverage_limit_opens_less_than_the_rate_allows() {
    let costs = Costs {
        commission_rate: 0.0,
        slippage_bps: 0.0,
        withholding_tax: false,
    };
    let mut engine = Engine::new(amount("1000000"), costs, 100)
        .unwrap()
        .with_account(Account {
            funding: Funding::Margin(Margin {
                max_leverage: Some(amount("2")),
                ..terms(6)
            }),
            ..Account::default()
        });
    engine.decide(day(0), &[buy(A, 1)], everywhere).unwrap();
    let session = Session::default().bar(A, 1000.0, 1000.0);
    // Twice the 1,000,000 of margin, where the rate alone allows 3,333,333.
    let opening = engine.open(day(1), &session).unwrap();
    assert_eq!(fills(&opening), [(A, 2000, Submission::EntryNew)]);
    engine.close(&session).unwrap();
    // Nothing more is opened at the limit.
    engine
        .decide(day(1), &[hold(A), buy(B, 1)], everywhere)
        .unwrap();
    let next = engine
        .open(
            day(2),
            &Session::default()
                .bar(A, 1000.0, 1000.0)
                .bar(B, 100.0, 100.0),
        )
        .unwrap();
    assert!(fills(&next).is_empty());
}
