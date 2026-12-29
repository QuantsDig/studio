//! A run that adds lots (quantity-engine.md §4.9a): each BUY of a held instrument is a lot of its
//! own, and an Exit sells the lots it holds for.

use std::collections::HashMap;

use qrp_data::Date;
use qrp_engine::{
    AddBuy, Allocation, Bar, BuyHold, Candidate, Costs, Decimal, Direction, Engine, FactorRow,
    Instrument, LotDecision, Opening, Quotes, Sizing, SnapshotCell, Status, Submission,
};

const A: Instrument = 0;

fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

#[derive(Default)]
struct Session {
    bars: HashMap<Instrument, Bar>,
    factor: Option<f64>,
}

impl Session {
    fn at(price: f64) -> Session {
        let mut s = Session::default();
        s.bars.insert(
            A,
            Bar {
                open: price,
                high: price,
                low: price,
                close: price,
            },
        );
        s
    }

    fn split(mut self, factor: f64) -> Session {
        self.factor = Some(factor);
        self
    }
}

impl Quotes for Session {
    fn bar(&self, i: Instrument) -> Option<Bar> {
        self.bars.get(&i).copied()
    }

    fn factor(&self, _: Instrument) -> FactorRow {
        FactorRow::Value(self.factor.unwrap_or(1.0))
    }
}

fn candidate(exit: Option<bool>, buy_rank: Option<u32>) -> Candidate {
    Candidate {
        instrument: A,
        exit,
        buy_rank,
        exit1: false,
        delisting: false,
    }
}

fn engine(add_buy: AddBuy) -> Engine {
    engine_with(3_000_000, add_buy)
}

fn engine_with(cash: u64, add_buy: AddBuy) -> Engine {
    Engine::new(
        Decimal::from(cash),
        Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        100,
    )
    .unwrap()
    .with_allocation(Allocation {
        exit1_ratio: Some(0.5),
        ..Allocation::default().holding(Some(add_buy), None)
    })
    .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
    .with_snapshots(vec![false])
}

/// The decision at `d`: the BUY of A (when asked) sized at `close`, then the judged lots.
fn decide(engine: &mut Engine, d: Date, close: f64, candidate: Candidate, lots: Vec<LotDecision>) {
    let mut candidates = [candidate];
    engine.limit_buys(d, &mut candidates, |_| close).unwrap();
    // The candidate's `exit1` is the first stage judged for the holding.
    if !lots.is_empty() || candidate.exit1 {
        engine.set_lot_decisions(A, lots, candidate.exit1);
    }
    engine.decide(d, &candidates, |_| true).unwrap();
}

fn open(engine: &mut Engine, d: Date, quotes: &Session) -> Opening {
    let opening = engine.open(d, quotes).unwrap();
    engine.close(quotes).unwrap();
    opening
}

fn judged(lot: u16, exit: bool, term: u8) -> LotDecision {
    LotDecision {
        lot,
        exit,
        exit_term: term,
    }
}

/// Two lots: 600 yen, then 552 yen (8% lower). Returns the engine and the shares of each lot.
fn two_lots(add_buy: AddBuy) -> (Engine, u64, u64) {
    two_lots_with(3_000_000, add_buy)
}

fn two_lots_with(cash: u64, add_buy: AddBuy) -> (Engine, u64, u64) {
    two_lots_at(cash, (600.0, 552.0), add_buy)
}

fn two_lots_at(cash: u64, (p0, p1): (f64, f64), add_buy: AddBuy) -> (Engine, u64, u64) {
    let mut engine = engine_with(cash, add_buy);
    decide(
        &mut engine,
        day(0),
        p0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let first = open(&mut engine, day(1), &Session::at(p0));
    let q0 = first.orders[0].fill.unwrap().quantity as u64;
    decide(
        &mut engine,
        day(1),
        p1,
        candidate(Some(false), Some(1)),
        vec![],
    );
    engine.set_snapshot(
        day(1),
        A,
        vec![SnapshotCell {
            value: p1,
            unknown: 0,
        }]
        .into_boxed_slice(),
    );
    let second = open(&mut engine, day(2), &Session::at(p1));
    let q1 = second.orders[0].fill.unwrap().quantity as u64;
    (engine, q0, q1)
}

#[test]
fn an_add_is_a_lot_of_its_own_and_a_merge_is_one_average() {
    let (lots, q0, q1) = two_lots(AddBuy::Lots);
    assert!(q0 > 0 && q1 > 0);
    assert_eq!(lots.holding(A), Some(q0 + q1));
    let held = lots.lots(A);
    assert_eq!(held.len(), 2);
    assert_eq!((held[0].0, held[1].0), (0, 1));
    assert_eq!(held[0].1.entry_price, 600.0);
    assert_eq!(held[1].1.entry_price, 552.0);
    assert_eq!(held[1].1.first_entry_price, 552.0);
    assert_eq!(held[1].1.lots, q1 / 100);
    // The second lot has its own snapshots and its own days held.
    assert_eq!(held[1].1.snapshot[0].value, 552.0);
    assert!(held[0].1.snapshot.is_empty());
    assert_eq!((held[0].1.bars_held, held[1].1.bars_held), (1, 0));

    // A merge is one position at the average price.
    let (merge, m0, m1) = two_lots(AddBuy::Merge);
    let merged = merge.lots(A);
    assert_eq!(merged.len(), 1);
    let average = (600.0 * m0 as f64 + 552.0 * m1 as f64) / (m0 + m1) as f64;
    assert!((merged[0].1.entry_price - average).abs() < 1e-9);
}

#[test]
fn the_fill_of_an_add_names_its_lot() {
    let mut engine = engine(AddBuy::Lots);
    decide(
        &mut engine,
        day(0),
        600.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let first = open(&mut engine, day(1), &Session::at(600.0));
    assert_eq!(first.orders[0].submission, Submission::EntryNew);
    assert_eq!(first.orders[0].lot, 0);
    decide(
        &mut engine,
        day(1),
        600.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let add = open(&mut engine, day(2), &Session::at(600.0));
    assert_eq!(add.orders[0].submission, Submission::EntryAdd);
    assert_eq!(add.orders[0].lot, 1);
    decide(
        &mut engine,
        day(2),
        600.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let again = open(&mut engine, day(3), &Session::at(600.0));
    assert_eq!(again.orders[0].lot, 2);
}

#[test]
fn an_exit_sells_the_lots_it_holds_for_and_keeps_the_others() {
    let (mut engine, q0, q1) = two_lots(AddBuy::Lots);
    // The lower lot's Exit holds (term 2), the first lot's does not.
    decide(
        &mut engine,
        day(2),
        500.0,
        candidate(Some(true), None),
        vec![judged(0, false, 0), judged(1, true, 2)],
    );
    let sold = open(&mut engine, day(3), &Session::at(500.0));
    assert_eq!(sold.orders.len(), 1);
    let order = &sold.orders[0];
    assert_eq!(order.submission, Submission::ExitAll);
    assert_eq!((order.lot, order.exit_term), (1, 2));
    assert_eq!(order.status, Status::Filled);
    assert_eq!(order.direction, Direction::Sell);
    assert_eq!(order.fill.unwrap().quantity, -(q1 as i64));
    assert_eq!(engine.holding(A), Some(q0));
    let left = engine.lots(A);
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].0, left[0].1.entry_price), (0, 600.0));
}

#[test]
fn the_first_lot_sold_lets_a_later_lot_stand_in_its_place() {
    let (mut engine, q0, q1) = two_lots(AddBuy::Lots);
    decide(
        &mut engine,
        day(2),
        500.0,
        candidate(Some(true), None),
        vec![judged(0, true, 0), judged(1, false, 0)],
    );
    let sold = open(&mut engine, day(3), &Session::at(500.0));
    assert_eq!(sold.orders[0].lot, 0);
    assert_eq!(sold.orders[0].fill.unwrap().quantity, -(q0 as i64));
    assert_eq!(engine.holding(A), Some(q1));
    let left = engine.lots(A);
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].0, left[0].1.entry_price, left[0].1.lots),
        (1, 552.0, q1 / 100)
    );
    assert_eq!(left[0].1.snapshot[0].value, 552.0);
    // The next add takes the next number, not a number again.
    decide(
        &mut engine,
        day(3),
        500.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let add = open(&mut engine, day(4), &Session::at(500.0));
    assert_eq!(add.orders[0].lot, 2);
}

#[test]
fn every_lot_sold_together_is_one_order_per_lot_with_their_own_ids() {
    let (mut engine, q0, q1) = two_lots(AddBuy::Lots);
    decide(
        &mut engine,
        day(2),
        500.0,
        candidate(Some(true), None),
        vec![judged(0, true, 1), judged(1, true, 3)],
    );
    let sold = open(&mut engine, day(3), &Session::at(500.0));
    assert_eq!(sold.orders.len(), 2);
    assert_eq!(
        sold.orders
            .iter()
            .map(|o| (o.lot, o.exit_term, o.fill.unwrap().quantity))
            .collect::<Vec<_>>(),
        vec![(0, 1, -(q0 as i64)), (1, 3, -(q1 as i64))]
    );
    assert_eq!(sold.orders[1].order_id, sold.orders[0].order_id + 1);
    // Sold out: the cash is back and nothing is held.
    assert_eq!(engine.holding(A), None);
    let (a, b) = (&sold.orders[0], &sold.orders[1]);
    assert_eq!(a.cash_after, b.cash_before);
    // A BUY after that is a first lot again.
    decide(
        &mut engine,
        day(3),
        500.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    let again = open(&mut engine, day(4), &Session::at(500.0));
    assert_eq!(
        (again.orders[0].submission, again.orders[0].lot),
        (Submission::EntryNew, 0)
    );
}

#[test]
fn the_first_stage_is_the_holdings_and_sells_a_share_of_the_first_buy_from_the_oldest_lot() {
    let (mut engine, q0, q1) = two_lots(AddBuy::Lots);
    let (u0, u1) = (q0 / 100, q1 / 100);
    assert!(u0 >= 2 && u1 >= 2, "{u0} {u1}");
    // The holding's first stage holds: a half of the lots of the FIRST buy, rounded down,
    // from the oldest lot (the second lot is not touched).
    let mut stage = candidate(Some(false), None);
    stage.exit1 = true;
    decide(
        &mut engine,
        day(2),
        700.0,
        stage,
        vec![judged(0, false, 0), judged(1, false, 0)],
    );
    let sold = open(&mut engine, day(3), &Session::at(700.0));
    assert_eq!(sold.orders.len(), 1);
    assert_eq!(sold.orders[0].submission, Submission::ExitStage1);
    assert_eq!(sold.orders[0].lot, 0);
    let half = (u0 / 2) * 100;
    assert_eq!(sold.orders[0].fill.unwrap().quantity, -(half as i64));
    // The stage is the holding's: every lot reads it as done, and it is sold once.
    let held = engine.lots(A);
    assert_eq!((held[0].1.stage, held[1].1.stage), (1, 1));
    assert_eq!(held[0].1.lots, (q0 - half) / 100);
    assert_eq!(held[1].1.lots, u1);
    let mut again = candidate(Some(false), None);
    again.exit1 = true;
    decide(
        &mut engine,
        day(3),
        700.0,
        again,
        vec![judged(0, false, 0), judged(1, false, 0)],
    );
    let nothing = open(&mut engine, day(4), &Session::at(700.0));
    assert!(nothing.orders.is_empty());
}

#[test]
fn the_first_stage_goes_on_to_the_next_lot_when_the_oldest_cannot_pay_it() {
    // Three lots; the first is sold by an Exit, so the second is the oldest, and the stage
    // (a half of the FIRST buy) is more than the second holds.
    let (mut engine, q0, q1) = two_lots_at(6_000_000, (600.0, 552.0), AddBuy::Lots);
    decide(
        &mut engine,
        day(2),
        500.0,
        candidate(Some(false), Some(1)),
        vec![],
    );
    engine.set_snapshot(
        day(2),
        A,
        vec![SnapshotCell {
            value: 500.0,
            unknown: 0,
        }]
        .into_boxed_slice(),
    );
    let third = open(&mut engine, day(3), &Session::at(500.0));
    let q2 = third.orders[0].fill.unwrap().quantity as u64;
    decide(
        &mut engine,
        day(3),
        500.0,
        candidate(Some(true), None),
        vec![judged(0, true, 0), judged(1, false, 0), judged(2, false, 0)],
    );
    let out = open(&mut engine, day(4), &Session::at(500.0));
    assert_eq!(out.orders.len(), 1);
    let (u0, u1, u2) = (q0 / 100, q1 / 100, q2 / 100);
    let owed = (u0 / 2).min(u1 + u2 - 1);
    assert!(
        owed > u1,
        "the test needs a stage larger than the oldest lot: {u0} {u1} {u2}"
    );
    let mut stage = candidate(Some(false), None);
    stage.exit1 = true;
    decide(
        &mut engine,
        day(4),
        500.0,
        stage,
        vec![judged(1, false, 0), judged(2, false, 0)],
    );
    let sold = open(&mut engine, day(5), &Session::at(500.0));
    // One order per lot it takes from: all of the second lot, then the rest from the third.
    assert_eq!(sold.orders.len(), 2);
    assert_eq!(
        (sold.orders[0].lot, sold.orders[0].fill.unwrap().quantity),
        (1, -(q1 as i64))
    );
    assert_eq!(
        (sold.orders[1].lot, sold.orders[1].fill.unwrap().quantity),
        (2, -(((owed - u1) * 100) as i64))
    );
    let held = engine.lots(A);
    assert_eq!(held.len(), 1);
    assert_eq!((held[0].0, held[0].1.stage), (2, 1));
    assert_eq!(held[0].1.lots, u2 - (owed - u1));
}

#[test]
fn an_exit_wins_the_day_over_a_first_stage_and_over_a_buy() {
    let (mut engine, _, q1) = two_lots(AddBuy::Lots);
    // The first lot's Exit holds; the second lot's first stage holds too, and the Entry is lit.
    let mut both = candidate(Some(true), Some(1));
    both.exit1 = true;
    let mut candidates = [both];
    engine
        .limit_buys(day(2), &mut candidates, |_| 700.0)
        .unwrap();
    engine.set_lot_decisions(A, vec![judged(0, true, 0), judged(1, false, 0)], true);
    engine.decide(day(2), &candidates, |_| true).unwrap();
    let sold = open(&mut engine, day(3), &Session::at(700.0));
    // Only the first lot is sold; the second lot's first stage waits a day; nothing is bought.
    assert_eq!(sold.orders.len(), 1);
    assert_eq!(sold.orders[0].submission, Submission::ExitAll);
    assert_eq!(sold.orders[0].lot, 0);
    let left = engine.lots(A);
    assert_eq!((left.len(), left[0].0, left[0].1.stage), (1, 1, 0));
    assert_eq!(engine.holding(A), Some(q1));
}

#[test]
fn a_conversion_converts_every_lot() {
    let (mut engine, q0, q1) = two_lots(AddBuy::Lots);
    // 2-for-1: the shares double and the prices halve, lot by lot.
    let opening = open(&mut engine, day(3), &Session::at(300.0).split(0.5));
    assert_eq!(opening.adjustments.len(), 1);
    assert_eq!(opening.adjustments[0].quantity_before, q0 + q1);
    assert_eq!(opening.adjustments[0].quantity_after, 2 * (q0 + q1));
    let held = engine.lots(A);
    assert_eq!(held[0].1.entry_price, 300.0);
    assert_eq!(held[1].1.entry_price, 276.0);
    assert_eq!(held[0].1.lots, 2 * q0 / 100);
    assert_eq!(held[1].1.lots, 2 * q1 / 100);
}

#[test]
fn a_reverse_split_that_leaves_a_lot_without_a_whole_share_drops_that_lot() {
    // 400,000 yen: 500 shares at 600, then 100 shares at 552.
    let (mut engine, q0, q1) = two_lots_with(400_000, AddBuy::Lots);
    assert_eq!((q0, q1), (500, 100));
    // One share for 200: the first lot keeps 2 shares, the second (100 / 200) none.
    let opening = open(&mut engine, day(3), &Session::at(120_000.0).split(200.0));
    assert_eq!(opening.adjustments.len(), 1);
    assert_eq!(opening.adjustments[0].quantity_before, 600);
    assert_eq!(opening.adjustments[0].quantity_after, 2);
    let held = engine.lots(A);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0, 0);
    assert_eq!(engine.holding(A), Some(2));
    // The fraction cut off lot by lot is paid in cash: (500 % 200 + 100 % 200) / 200 shares.
    assert_eq!(opening.adjustments[0].fraction, (100.0 + 100.0) / 200.0);
}

#[test]
fn a_reverse_split_that_sells_out_the_first_lot_promotes_the_next() {
    // 100 shares at 600 (70,000 of the 100,000 held back), then 200 shares at 100.
    let (mut engine, q0, q1) = two_lots_at(100_000, (600.0, 100.0), AddBuy::Lots);
    assert_eq!((q0, q1), (100, 200));
    // One share for 150: the first lot (100) keeps none, the second keeps one.
    open(&mut engine, day(3), &Session::at(15_000.0).split(150.0));
    assert_eq!(engine.holding(A), Some(1));
    let held = engine.lots(A);
    assert_eq!(held.len(), 1);
    assert_eq!((held[0].0, held[0].1.entry_price), (1, 15_000.0));
    assert_eq!(held[0].1.snapshot[0].value, 100.0);
}

#[test]
fn a_reverse_split_that_leaves_no_lot_a_whole_share_closes_the_position() {
    let (mut engine, _, _) = two_lots_at(100_000, (600.0, 100.0), AddBuy::Lots);
    // 100 / 400 and 200 / 400 are both under one share, though the 300 together make none
    // either way; the position is closed with its fraction paid.
    let opening = open(&mut engine, day(3), &Session::at(40_000.0).split(400.0));
    assert_eq!(opening.adjustments[0].quantity_after, 0);
    assert_eq!(engine.holding(A), None);
}

#[test]
fn the_holding_read_by_the_first_stage_is_one_position_of_the_lots() {
    let (engine, q0, q1) = two_lots(AddBuy::Lots);
    let holding = engine.stage_position(A).unwrap();
    let average = (600.0 * q0 as f64 + 552.0 * q1 as f64) / (q0 + q1) as f64;
    assert!(
        (holding.entry_price - average).abs() < 1e-9,
        "{}",
        holding.entry_price
    );
    // The oldest lot is the first fill; the lots are all of them, and those of the first buy.
    assert_eq!(holding.first_entry_price, 600.0);
    assert_eq!(holding.lots, (q0 + q1) / 100);
    assert_eq!(holding.entered_lots, q0 / 100);
    assert_eq!(holding.stage, 0);
}
