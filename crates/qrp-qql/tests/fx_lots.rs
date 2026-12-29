//! A trial of positions of several lots (docs/spec/qql.md 2.11d), from the rules to the
//! trades, with the numbers worked out by hand.

use qrp_data::FxBars;
use qrp_qql::fx_trial::{Distance, LotSignals, MAX_STAGES, Reason, Signals, Trade, simulate};

/// Bars with no spread: each `[open, high, low, close]`.
fn bars(rows: &[[f64; 4]]) -> FxBars {
    let mut bars = FxBars::default();
    for (i, row) in rows.iter().enumerate() {
        bars.open_times.push(i as i64 * 60_000_000);
        bars.minutes.push(1);
        for (k, v) in row.iter().enumerate() {
            bars.bid[k].push(*v);
            bars.ask[k].push(*v);
        }
    }
    bars
}

/// A column that is 1 at the bars named and 0 elsewhere.
fn at(n: usize, ones: &[usize]) -> Vec<f64> {
    (0..n)
        .map(|i| f64::from(u8::from(ones.contains(&i))))
        .collect()
}

fn side<'a>(entry: &'a [f64], max_bars: usize, lots: LotSignals<'a>) -> Signals<'a> {
    Signals {
        entry,
        exit: None,
        packed: None,
        stop: None,
        take: None,
        stop_close: None,
        take_close: None,
        trail: None,
        breakeven: None,
        step: 0.0,
        max_bars: Some(max_bars),
        limit: None,
        lots: Some(lots),
        once: None,
        once_from: None,
    }
}

fn nothing<'a>() -> LotSignals<'a> {
    LotSignals {
        add: None,
        scale_out: [None; MAX_STAGES],
        stop_all: None,
        take_all: None,
        max_bars_all: None,
    }
}

fn run(rows: &[[f64; 4]], long: Signals<'_>) -> Vec<Trade> {
    simulate(&bars(rows), [Some(long), None], 0.0, 0..rows.len()).0
}

fn flat(price: f64) -> [f64; 4] {
    [price, price, price, price]
}

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} != {b}");
}

#[test]
fn a_partial_close_twice_ends_the_trade_and_a_third_stage_finds_nothing() {
    // Bought at the open of bar 1 (100). The first stage is true at bars 2 and 3: it fires
    // once, filled at the open of bar 3 (102). The second at bar 4: filled at the open of
    // bar 5 (104). The third at bar 6 finds nothing held.
    let rows = [
        flat(100.0),
        flat(100.0),
        flat(101.0),
        flat(102.0),
        flat(103.0),
        flat(104.0),
        flat(105.0),
        flat(106.0),
    ];
    let entry = at(8, &[0]);
    let (first, second, third) = (at(8, &[2, 3]), at(8, &[4]), at(8, &[6]));
    let lots = LotSignals {
        scale_out: [
            Some((&first[..], 0.5)),
            Some((&second[..], 0.5)),
            Some((&third[..], 0.5)),
            None,
        ],
        ..nothing()
    };
    let trades = run(&rows, side(&entry, 50, lots));
    assert_eq!(trades.len(), 1);
    let t = trades[0];
    assert_eq!((t.legs, t.lots, t.max_qty), (2, 1, 1.0));
    assert_eq!(
        (t.entry_bar, t.exit_bar, t.reason),
        (1, 5, Reason::ScaleOut)
    );
    // (0.5 × 2% + 0.5 × 4%) over the 1 entered.
    approx(t.outcome(), 0.03);
}

#[test]
fn an_added_lot_has_its_own_stop_and_the_other_stays() {
    // The first lot is bought at 100 (bar 1). The add is true at bar 2: a lot at the open of
    // bar 3 (104). Each has a stop 2% below its entry: 98 and 101.92. Bar 4's low (101.5)
    // reaches only the second's; bar 6's (97) the first's.
    let rows = [
        flat(100.0),
        flat(100.0),
        flat(103.0),
        flat(104.0),
        [103.0, 104.0, 101.5, 102.0],
        flat(102.0),
        [102.0, 102.0, 97.0, 98.0],
        flat(98.0),
    ];
    let entry = at(8, &[0]);
    let add = at(8, &[2]);
    let lots = LotSignals {
        add: Some((&add[..], 1.0, 4)),
        ..nothing()
    };
    let mut long = side(&entry, 50, lots);
    long.stop = Some(Distance::Fixed(0.02));
    let trades = run(&rows, long);
    assert_eq!(trades.len(), 1);
    let t = trades[0];
    assert_eq!((t.legs, t.lots, t.max_qty), (2, 2, 2.0));
    assert_eq!((t.entry_bar, t.exit_bar, t.reason), (1, 6, Reason::Stop));
    // ((101.92 / 104 − 1) + (98 / 100 − 1)) over the 2 entered.
    approx(
        t.outcome(),
        ((101.92 / 104.0 - 1.0) + (98.0 / 100.0 - 1.0)) / 2.0,
    );
}

#[test]
fn the_stop_of_the_whole_position_is_from_the_average_entry() {
    // Lots at 100 and 104: the average is 102, the whole's stop 1% under it, 100.98. Bar 4's
    // low (101.0) does not reach it; bar 5's (100.9) does, and both lots leave there.
    let rows = [
        flat(100.0),
        flat(100.0),
        flat(103.0),
        flat(104.0),
        [102.0, 103.0, 101.0, 102.0],
        [102.0, 102.5, 100.9, 101.0],
        flat(101.0),
    ];
    let entry = at(7, &[0]);
    let add = at(7, &[2]);
    let lots = LotSignals {
        add: Some((&add[..], 1.0, 4)),
        stop_all: Some(Distance::Fixed(0.01)),
        ..nothing()
    };
    let trades = run(&rows, side(&entry, 50, lots));
    assert_eq!(trades.len(), 1);
    let t = trades[0];
    assert_eq!(
        (t.legs, t.lots, t.reason, t.exit_bar),
        (2, 2, Reason::StopAll, 5)
    );
    // The money lost, (100.98 − 100) + (100.98 − 104), over what was put in, 100 + 104: the
    // whole's stop of 1% under the average entry is a trade of −1%.
    approx(t.outcome(), (0.98 - 3.02) / 204.0);
    approx(t.outcome(), -0.01);
}

#[test]
fn the_most_bars_of_the_trade_closes_every_lot_at_the_next_open() {
    // Entered at bar 1, a lot added at bar 3's open; `max_bars_all` of 5 counts from bar 1:
    // the close of bar 5 decides it, filled at bar 6's open (107).
    let rows = [
        flat(100.0),
        flat(100.0),
        flat(101.0),
        flat(102.0),
        flat(103.0),
        flat(104.0),
        flat(107.0),
        flat(108.0),
    ];
    let entry = at(8, &[0]);
    let add = at(8, &[2]);
    let lots = LotSignals {
        add: Some((&add[..], 1.0, 4)),
        max_bars_all: Some(5),
        ..nothing()
    };
    let trades = run(&rows, side(&entry, 50, lots));
    assert_eq!(trades.len(), 1);
    let t = trades[0];
    assert_eq!(
        (t.legs, t.lots, t.reason, t.exit_bar),
        (2, 2, Reason::MaxBarsAll, 6)
    );
    // The money won, (107 − 100) + (107 − 102), over what was put in, 100 + 102.
    approx(t.outcome(), (7.0 + 5.0) / 202.0);
    // The average entry is 101 and the exit price shown is the price left at.
    approx(t.entry_price, 101.0);
    approx(t.exit_price, 107.0);
}

#[test]
fn how_often_a_partial_close_was_made_does_not_change_the_count_of_trades_or_wins() {
    // Half is closed at +1%, the rest at −4%: one trade, and a loss.
    let rows = [
        flat(100.0),
        flat(100.0),
        flat(101.0),
        flat(101.0),
        flat(99.0),
        flat(96.0),
        flat(96.0),
    ];
    let entry = at(7, &[0, 4]);
    let scale = at(7, &[2]);
    let lots = LotSignals {
        scale_out: [Some((&scale[..], 0.5)), None, None, None],
        ..nothing()
    };
    let mut long = side(&entry, 4, lots);
    long.exit = None;
    let trades = run(&rows, long);
    assert_eq!(trades.len(), 1);
    let t = trades[0];
    assert_eq!(t.legs, 2);
    // Closed at 101 (half), then by its most bars (4) at bar 5's open (96).
    approx(t.outcome(), 0.5 * 0.01 + 0.5 * (96.0 / 100.0 - 1.0));
    assert!(t.outcome() < 0.0);
}
