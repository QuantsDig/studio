//! The book of an FX trial's position (docs/spec/qql.md 2.11d): the examples of the spec,
//! with the numbers worked out by hand.

use qrp_qql::fx_book::{Book, Decision, LegReason, Lot, MAX_LOTS, Quotes, Said};
use qrp_qql::fx_trial::{Basis, Reason, Side, Trade};

type Costs<'a> = (f64, &'a dyn Fn(usize, usize) -> f64);

const FREE: Costs<'static> = (0.0, &|_, _| 0.0);

fn lot(entry_bar: usize, price: f64, qty: f64) -> Lot {
    Lot {
        id: 0,
        qty,
        entered: qty,
        entry_bar,
        entry_price: price,
        stop: None,
        take: None,
        stop_close: None,
        take_close: None,
        breakeven: None,
        moved: false,
        max_bars: None,
        by_limit: false,
        decided: None,
    }
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} != {b}");
}

/// Follows a bar of quotes with no slippage: the stop is taken when a bar reached both.
fn inside(book: &mut Book, bar: usize, ohlc: [f64; 4]) {
    book.inside(
        bar,
        Quotes { bar: ohlc },
        &|price| price,
        &|_, _| (true, Basis::StopFirst),
        FREE,
    );
}

/// The close of a bar said `said`, filled at the open `next` of the bar after it.
fn close_of(book: &mut Book, bar: usize, close: f64, said: &Said, next: f64) -> Decision {
    let decision = book.at_close(bar, close, said);
    book.fill(&decision, bar + 1, next, FREE);
    decision
}

fn scale(stage: usize, qty: f64) -> Said {
    Said {
        scale_out: vec![(stage, qty)],
        ..Said::default()
    }
}

#[test]
fn a_partial_close_twice_leaves_nothing_and_a_third_does_nothing() {
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    close_of(&mut book, 4, 101.0, &scale(0, 0.5), 102.0);
    approx(book.held(), 0.5);
    close_of(&mut book, 6, 103.0, &scale(1, 0.5), 104.0);
    assert!(book.is_flat());
    // A third statement on a flat book has nothing to close.
    let third = book.at_close(8, 105.0, &scale(2, 0.5));
    assert_eq!(third, Decision::default());
    let series = book.finish();
    assert_eq!(series.legs.len(), 2);
    assert!(series.legs.iter().all(|l| l.reason == LegReason::ScaleOut));
    assert_eq!((series.legs[0].qty, series.legs[1].qty), (0.5, 0.5));
    assert_eq!((series.legs[0].exit_bar, series.legs[1].exit_bar), (5, 7));
    // (0.5 × 2% + 0.5 × 4%) over the 1 entered.
    approx(series.ratio(), 0.03);
}

#[test]
fn a_statement_fires_once_in_a_trade_and_never_closes_more_than_is_held() {
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    close_of(&mut book, 2, 101.0, &scale(0, 0.5), 101.0);
    // The same statement true again: nothing.
    let again = book.at_close(3, 101.0, &scale(0, 0.5));
    assert_eq!(again.scale_out, 0.0);
    // Another that asks for more than what is left closes what is left.
    let more = book.at_close(3, 101.0, &scale(1, 2.0));
    assert_eq!(more.scale_out, 0.5);
    // Two true at once: added, and capped by what is held.
    let both = book.at_close(
        3,
        101.0,
        &Said {
            scale_out: vec![(1, 0.4), (2, 0.4)],
            ..Said::default()
        },
    );
    assert_eq!(both.scale_out, 0.5);
}

#[test]
fn a_lots_stop_closes_only_that_lot() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop = Some(98.0);
    let mut book = Book::open(Side::Long, first, None, None);
    let mut second = lot(4, 104.0, 1.0);
    second.stop = Some(102.0);
    assert!(book.add(second));
    // The low reached the second's stop (102), not the first's (98).
    inside(&mut book, 5, [103.0, 104.0, 101.5, 102.5]);
    assert_eq!(book.lots().len(), 1);
    assert_eq!(book.lots()[0].id, 0);
    let legs = book.legs();
    assert_eq!(legs.len(), 1);
    assert_eq!((legs[0].lot, legs[0].exit_price), (1, 102.0));
    assert_eq!(legs[0].reason, LegReason::Stop);
    // The first is stopped later, at its own level.
    inside(&mut book, 6, [102.0, 102.5, 97.0, 98.0]);
    let series = book.finish();
    assert_eq!(series.lots, 2);
    assert_eq!(series.entered, 2.0);
    assert_eq!(series.max_qty, 2.0);
    // The money lost, (102 − 104) + (98 − 100), over what was put in, 104 + 100.
    approx(series.ratio(), (-2.0 - 2.0) / (104.0 + 100.0));
}

#[test]
fn the_stop_of_the_whole_position_is_a_ratio_of_the_average_entry() {
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), Some(0.01), None);
    assert!(book.add(lot(3, 104.0, 1.0)));
    approx(book.average_entry(), 102.0);
    // 102 × (1 − 0.01) = 100.98: a low of 101.0 does not reach it.
    inside(&mut book, 4, [102.0, 103.0, 101.0, 102.0]);
    assert!(book.legs().is_empty());
    inside(&mut book, 5, [102.0, 102.5, 100.9, 101.0]);
    assert!(book.is_flat());
    let series = book.finish();
    assert!(series.legs.iter().all(|l| l.reason == LegReason::StopAll));
    assert!(
        series
            .legs
            .iter()
            .all(|l| (l.exit_price - 100.98).abs() < 1e-9)
    );
    // The average is by what is held: after a partial close it moves.
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    assert!(book.add(lot(3, 104.0, 1.0)));
    close_of(&mut book, 4, 105.0, &scale(0, 1.0), 105.0);
    // The oldest lot went first (FIFO): what is held is the 104 one.
    approx(book.average_entry(), 104.0);
    assert_eq!(book.legs()[0].lot, 0);
}

#[test]
fn a_short_is_the_mirror() {
    let mut book = Book::open(Side::Short, lot(1, 100.0, 1.0), Some(0.01), Some(0.02));
    // A short's stop is above: 101. The high reached it.
    inside(&mut book, 2, [100.0, 101.5, 99.9, 100.5]);
    assert!(book.is_flat());
    let series = book.finish();
    assert_eq!(series.legs[0].reason, LegReason::StopAll);
    approx(series.legs[0].exit_price, 101.0);
    approx(series.ratio(), 1.0 - 101.0 / 100.0);
}

#[test]
fn stops_reached_by_one_bar_fill_nearest_first_and_the_whole_takes_the_rest() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop = Some(98.0);
    let mut book = Book::open(Side::Long, first, Some(0.01), None);
    let mut second = lot(2, 104.0, 1.0);
    second.stop = Some(103.0);
    assert!(book.add(second));
    // Average 102: the whole stops at 100.98. The second's own (103) is nearer, the first's
    // (98) is below the whole's, which closes it first.
    inside(&mut book, 3, [103.5, 104.0, 97.0, 98.0]);
    assert!(book.is_flat());
    let legs = book.legs();
    assert_eq!(legs.len(), 2);
    assert_eq!((legs[0].lot, legs[0].reason), (1, LegReason::Stop));
    assert_eq!(legs[0].exit_price, 103.0);
    assert_eq!((legs[1].lot, legs[1].reason), (0, LegReason::StopAll));
    approx(legs[1].exit_price, 100.98);
}

#[test]
fn a_bar_that_opens_beyond_a_level_fills_at_its_open() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop = Some(98.0);
    first.take = Some(105.0);
    let mut book = Book::open(Side::Long, first, None, None);
    // Gapped down under the stop: the open, with the slippage.
    book.inside(
        2,
        Quotes {
            bar: [96.0, 97.0, 95.0, 96.5],
        },
        &|price| price * 0.999,
        &|_, _| (true, Basis::StopFirst),
        FREE,
    );
    let series = book.finish();
    approx(series.legs[0].exit_price, 96.0 * 0.999);
    assert_eq!(series.legs[0].reason, LegReason::Stop);
}

#[test]
fn a_bar_that_reached_both_kinds_fills_the_first_and_leaves_the_other() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop = Some(98.0);
    first.take = Some(103.0);
    let mut book = Book::open(Side::Long, first, None, None);
    let mut second = lot(1, 100.0, 1.0);
    second.stop = Some(99.0);
    second.take = Some(104.0);
    assert!(book.add(second));
    // The range reached both stops and both take-profits; the take-profits came first.
    book.inside(
        2,
        Quotes {
            bar: [100.0, 105.0, 97.0, 100.0],
        },
        &|price| price,
        &|_, _| (false, Basis::Body),
        FREE,
    );
    assert_eq!(book.legs().len(), 2);
    assert!(book.legs().iter().all(|l| l.reason == LegReason::Take));
    assert!(book.legs().iter().all(|l| l.order == Some(Basis::Body)));
    assert!(book.is_flat());
}

#[test]
fn the_exit_closes_everything_and_drops_the_rest_of_what_was_said() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop_close = Some(99.0);
    let mut book = Book::open(Side::Long, first, None, None);
    assert!(book.add(lot(2, 101.0, 1.0)));
    let said = Said {
        exit: true,
        scale_out: vec![(0, 0.5)],
        add: Some(1.0),
        ..Said::default()
    };
    // The close (98.5) is beyond the first lot's stop looked at by the close: that lot is
    // labelled by it, the other by the exit.
    let decision = book.at_close(3, 98.5, &said);
    assert_eq!(
        decision.lots,
        vec![(0, LegReason::StopClose), (1, LegReason::Exit)]
    );
    assert_eq!((decision.scale_out, decision.add), (0.0, None));
}

#[test]
fn a_lot_that_met_its_own_rule_goes_and_the_partial_close_takes_what_is_left() {
    let mut first = lot(1, 100.0, 1.0);
    first.take_close = Some(103.0);
    let mut book = Book::open(Side::Long, first, None, None);
    assert!(book.add(lot(2, 101.0, 1.0)));
    let said = Said {
        scale_out: vec![(0, 0.5)],
        add: Some(1.0),
        ..Said::default()
    };
    let decision = book.at_close(3, 103.5, &said);
    assert_eq!(decision.lots, vec![(0, LegReason::TakeClose)]);
    // What is left is the second lot (1): the partial close is 0.5 of it.
    assert_eq!(decision.scale_out, 0.5);
    // A bar that closes anything does not add (it would pay the costs twice).
    assert_eq!(decision.add, None);
    book.fill(&decision, 4, 103.6, FREE);
    approx(book.held(), 0.5);
    assert_eq!(book.lots()[0].id, 1);
    let reasons: Vec<_> = book.legs().iter().map(|l| (l.lot, l.reason)).collect();
    assert_eq!(
        reasons,
        vec![(0, LegReason::TakeClose), (1, LegReason::ScaleOut)]
    );
}

#[test]
fn nothing_is_added_when_the_close_leaves_nothing_or_the_book_is_full() {
    let mut first = lot(1, 100.0, 1.0);
    first.max_bars = Some(2);
    let book = Book::open(Side::Long, first, None, None);
    // The only lot has been held for its most bars: nothing is left to add to.
    let said = Said {
        add: Some(1.0),
        ..Said::default()
    };
    assert_eq!(book.at_close(2, 100.0, &said).add, None);
    assert_eq!(
        book.at_close(2, 100.0, &said).lots,
        vec![(0, LegReason::MaxBars)]
    );
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    for bar in 2..=MAX_LOTS {
        assert!(book.add(lot(bar, 100.0, 1.0)));
    }
    assert_eq!(book.lots().len(), MAX_LOTS);
    assert!(!book.add(lot(9, 100.0, 1.0)));
    assert_eq!(book.at_close(9, 100.0, &said).add, None);
    approx(book.held(), MAX_LOTS as f64);
}

#[test]
fn the_most_bars_of_the_trade_counts_from_the_first_lot() {
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    assert!(book.add(lot(4, 100.0, 1.0)));
    let said = Said {
        max_bars_all: Some(5),
        ..Said::default()
    };
    // Bar 5 is the fifth bar held from bar 1.
    assert!(book.at_close(4, 100.0, &said).lots.is_empty());
    assert_eq!(
        book.at_close(5, 100.0, &said).lots,
        vec![(0, LegReason::MaxBarsAll), (1, LegReason::MaxBarsAll)]
    );
}

#[test]
fn one_lot_closed_whole_gives_the_return_a_position_gave() {
    for side in [Side::Long, Side::Short] {
        for (fee, carry) in [(0.0, 0.0), (0.00002, 0.0), (0.0, 0.0003), (0.00002, 0.0003)] {
            let (entry, exit) = (1.23457, 1.24391);
            let mut book = Book::open(side, lot(3, entry, 1.0), None, None);
            let decision = book.at_close(
                9,
                exit,
                &Said {
                    exit: true,
                    ..Said::default()
                },
            );
            book.fill(&decision, 10, exit, (fee, &|_, _| carry));
            let ratio = book.finish().ratio();
            let trade = Trade {
                legs: 1,
                lots: 1,
                max_qty: 1.0,
                side,
                entry_bar: 3,
                entry_price: entry,
                exit_bar: 10,
                exit_price: exit,
                reason: Reason::Exit,
                stop: None,
                take: None,
                order: None,
                moved: false,
                fee,
                carry,
                by_limit: false,
                decided_bar: None,
            };
            assert_eq!(ratio.to_bits(), trade.outcome().to_bits(), "{side:?}");
        }
    }
}

#[test]
fn a_trade_is_the_series_the_win_does_not_depend_on_how_many_closes() {
    // Half is closed at +1%, the rest at −4%: one trade, and a loss (not a win and a loss).
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    close_of(&mut book, 2, 101.0, &scale(0, 0.5), 101.0);
    let said = Said {
        exit: true,
        ..Said::default()
    };
    close_of(&mut book, 3, 96.0, &said, 96.0);
    let split = book.finish();
    assert_eq!(split.legs.len(), 2);
    approx(split.ratio(), 0.5 * 0.01 + 0.5 * -0.04);
    assert!(split.ratio() < 0.0);
    // The same gain closed in one leg is the same one trade with the same sign.
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    close_of(&mut book, 3, 98.5, &said, 98.5);
    let whole = book.finish();
    assert_eq!(whole.legs.len(), 1);
    approx(whole.ratio(), split.ratio());
    // The quantity is what was entered, not what was held at the end: an add counts.
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    assert!(book.add(lot(2, 110.0, 1.0)));
    close_of(&mut book, 3, 105.0, &said, 105.0);
    let series = book.finish();
    assert_eq!(series.entered, 2.0);
    // +5 on the lot bought at 100 and −5 on the one bought at 110: no money won, so no win
    // (the returns, +5% and −4.5%, are not averaged: the second lot put in more).
    approx(series.ratio(), 0.0);
}

/// What `ratio` of two lots, bought at `a` and `b` (quantities `qa` and `qb`) and all closed at
/// `at`, is, for a position of the `side`.
fn two_lots(side: Side, (a, qa): (f64, f64), (b, qb): (f64, f64), at: f64) -> f64 {
    let mut book = Book::open(side, lot(1, a, qa), None, None);
    assert!(book.add(lot(2, b, qb)));
    let said = Said {
        exit: true,
        ..Said::default()
    };
    close_of(&mut book, 3, at, &said, at);
    book.finish().ratio()
}

#[test]
fn the_return_of_a_trade_has_the_sign_of_the_money_it_won() {
    // Bought 1 at 100 and 1 at 110, all sold at 104.9: +4.9 and −5.1, a loss of 0.2 over 210
    // put in (averaging the returns, +4.9% and −4.636%, would have called it a win).
    let loss = two_lots(Side::Long, (100.0, 1.0), (110.0, 1.0), 104.9);
    approx(loss, -0.2 / 210.0);
    assert!(loss < 0.0);
    // At 105 the two sides cancel: nothing won.
    approx(two_lots(Side::Long, (100.0, 1.0), (110.0, 1.0), 105.0), 0.0);
    // Sold short on the same fills the money has the other sign.
    let short = two_lots(Side::Short, (100.0, 1.0), (110.0, 1.0), 104.9);
    approx(short, 0.2 / 210.0);
    // Other quantities: 3 at 100 and 1 at 110 sold at 104.9.
    approx(
        two_lots(Side::Long, (100.0, 3.0), (110.0, 1.0), 104.9),
        (3.0 * 4.9 - 5.1) / (300.0 + 110.0),
    );
    // The same fills in two closes (the lots go one after the other) are the same trade.
    let mut book = Book::open(Side::Long, lot(1, 100.0, 1.0), None, None);
    assert!(book.add(lot(2, 110.0, 1.0)));
    close_of(&mut book, 3, 104.9, &scale(0, 0.5), 104.9);
    close_of(
        &mut book,
        4,
        104.9,
        &Said {
            exit: true,
            ..Said::default()
        },
        104.9,
    );
    // Half of each lot first (0.5 of the older lot, then the rest): the money is the same.
    approx(book.finish().ratio(), -0.2 / 210.0);
}

#[test]
fn a_cost_can_turn_a_win_into_a_loss() {
    // +0.2 on two lots (−0.2 mirrored by a short), then a commission of 0.1% of each fill's
    // price on the entries and the exits: 0.001 × (100 + 110 + 2 × 104.9) = 0.4198 for 2 units.
    let mut book = Book::open(Side::Short, lot(1, 100.0, 1.0), None, None);
    assert!(book.add(lot(2, 110.0, 1.0)));
    let decision = book.at_close(
        3,
        104.9,
        &Said {
            exit: true,
            ..Said::default()
        },
    );
    book.fill(&decision, 4, 104.9, (0.001, &|_, _| 0.0));
    let ratio = book.finish().ratio();
    assert!(ratio < 0.0, "{ratio}");
    approx(
        ratio,
        (0.2 - 0.001 * (100.0 + 104.9 + 110.0 + 104.9)) / 210.0,
    );
}

#[test]
fn a_limit_entry_filled_inside_its_bar_looks_only_at_its_stop() {
    let mut first = lot(2, 100.0, 1.0);
    first.stop = Some(99.0);
    first.take = Some(101.0);
    let mut book = Book::open(Side::Long, first, None, None).fresh();
    // The high (102) may be from before the fill: the take-profit is not looked at.
    inside(&mut book, 2, [100.5, 102.0, 99.5, 100.2]);
    assert!(book.legs().is_empty());
    inside(&mut book, 3, [100.0, 100.5, 98.0, 99.0]);
    assert_eq!(book.legs()[0].reason, LegReason::Stop);
}

#[test]
fn stops_move_by_each_lot_towards_the_price_and_never_to_the_close() {
    let mut first = lot(1, 100.0, 1.0);
    first.stop = Some(98.0);
    let mut book = Book::open(Side::Long, first, None, None);
    let mut second = lot(2, 104.0, 1.0);
    second.stop = Some(102.0);
    second.breakeven = Some(106.0);
    assert!(book.add(second));
    // Trails 1% under a close of 105: 103.95 for the first (up from 98), for the second
    // (up from 102); the second's breakeven (106) is not reached.
    book.move_stops(105.0, Some(0.01), 0.0);
    approx(book.lots()[0].stop.unwrap(), 103.95);
    approx(book.lots()[1].stop.unwrap(), 103.95);
    assert!(book.lots()[0].moved && book.lots()[1].moved);
    // A close that brings the second's breakeven: its stop goes to its entry price.
    book.move_stops(106.5, None, 0.0);
    approx(book.lots()[1].stop.unwrap(), 104.0);
    approx(book.lots()[0].stop.unwrap(), 103.95);
}
