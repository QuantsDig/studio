//! When an Exit is first read after a buy, and on which open the sale fills (strategy.md
//! §4, quantity-engine.md §4.1): a buy decided on D fills at the open of D+1; the Exit is
//! read at the close of D+1 (the fill day, `bars_held` 0) and a sale decided there fills at
//! the open of D+2. Nothing is counted from the fill day's open as if the first read were D+2.

mod common;

use common::*;

/// Entry holds while the volume is at most 1500; Exit when it is above 5000.
const ENTRY: &str = "digital_score(s.volume, 0, 1500)";

/// The fills of one instrument over the volumes `volumes` (session 0 first, one bar each at
/// the price 10): `(session index of the fill, quantity)`.
fn fills(volumes: &[f64], exit: &str) -> Vec<(usize, i64)> {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for (k, volume) in volumes.iter().enumerate() {
        w.row(A, k, 10.0, 10.0, Some(*volume), Some(1.0));
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(ENTRY, exit, 0.5),
        &request(s[0], s[volumes.len() - 1], "10000"),
    );
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| {
            let at = s
                .iter()
                .position(|d| f.fill_time.starts_with(&d.to_string()))
                .unwrap();
            (at, f.quantity)
        })
        .collect()
}

#[test]
fn an_exit_true_at_the_close_of_the_fill_day_sells_at_the_next_open() {
    // Session 0: Entry holds (decision), session 1: the fill day, the Exit holds at its close.
    let got = fills(&[1000.0, 9000.0, 9000.0, 9000.0], "s.volume > 5000");
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(
        got[0].0, 1,
        "the buy fills at the open of the day after the decision"
    );
    assert!(got[0].1 > 0);
    assert_eq!(
        got[1].0, 2,
        "the sale decided at the close of the fill day fills at the next open: {got:?}"
    );
    assert_eq!(got[1].1, -got[0].1);
}

#[test]
fn an_exit_true_from_the_second_day_sells_one_open_after() {
    let got = fills(&[1000.0, 3000.0, 9000.0, 9000.0], "s.volume > 5000");
    assert_eq!(
        got.iter().map(|f| f.0).collect::<Vec<_>>(),
        vec![1, 3],
        "{got:?}"
    );
}

#[test]
fn bars_held_counts_the_fill_day_as_zero() {
    // `>= 0` holds at the close of the fill day, `>= 1` one day later.
    let at_fill = fills(&[1000.0, 3000.0, 3000.0, 3000.0], "position.bars_held >= 0");
    assert_eq!(
        at_fill.iter().map(|f| f.0).collect::<Vec<_>>(),
        vec![1, 2],
        "{at_fill:?}"
    );
    let next = fills(&[1000.0, 3000.0, 3000.0, 3000.0], "position.bars_held >= 1");
    assert_eq!(
        next.iter().map(|f| f.0).collect::<Vec<_>>(),
        vec![1, 3],
        "{next:?}"
    );
}

/// `fills` for a definition with an `exit1` (the first stage) and an Exit that never holds.
fn fills_with_exit1(exit1: &str) -> Vec<(usize, i64)> {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..4 {
        w.row(A, k, 10.0, 10.0, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut definition = definition("digital_score(s.close, 0, 1000000)", "s.close < 0", 0.4);
    definition.exit1 = Some(exit1.to_owned());
    let run = run(&view, &definition, &request(s[0], s[3], "10000"));
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| {
            let at = s
                .iter()
                .position(|d| f.fill_time.starts_with(&d.to_string()))
                .unwrap();
            (at, f.quantity)
        })
        .collect()
}

#[test]
fn an_exit_true_on_the_decision_day_with_the_entry_does_not_buy() {
    // strategy.md 4.3: Entry and Exit both hold on D and the instrument is not held: no buy.
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..4 {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition("digital_score(s.close, 0, 1000000)", "s.close > 0", 0.4),
        &request(s[0], s[3], "10000"),
    );
    assert!(run.read().fills().unwrap().is_empty());
}

#[test]
fn an_exit1_true_on_the_decision_day_does_not_stop_the_buy_today() {
    // Observed, not specified (strategy.md 4.3 names the Exit only): with the first stage's
    // condition true on D as well, the buy fills on D+1, the half is sold at D+2 (decided at the
    // close of the fill day) and the rest at D+3. If the same-day rule is widened to exit1,
    // this is the test to change.
    assert_eq!(
        fills_with_exit1("s.close > 0"),
        vec![(1, 1000), (2, -500), (3, 500)]
    );
}

/// The fills when the sale decided on the fill day meets a lower-limit one-price day (session
/// 2: open = high = low = close = 700, the limit of the close 1,000) and the Exit reads
/// `after_stuck` volumes on and after it (volume above 5000 is the Exit).
fn fills_through_a_stuck_day(volumes_from_stuck: &[f64]) -> Vec<(usize, i64)> {
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.ohlcv(A, 0, (1000.0, 1000.0, 1000.0, 1000.0), 1000.0);
    w.ohlcv(A, 1, (1000.0, 1000.0, 1000.0, 1000.0), 9000.0);
    for (k, volume) in volumes_from_stuck.iter().enumerate() {
        w.ohlcv(A, 2 + k, (700.0, 700.0, 700.0, 700.0), *volume);
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let last = 1 + volumes_from_stuck.len();
    let run = run(
        &view,
        &definition(ENTRY, "s.volume > 5000", 0.5),
        &request(s[0], s[last], "10000000"),
    );
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| {
            let at = s
                .iter()
                .position(|d| f.fill_time.starts_with(&d.to_string()))
                .unwrap();
            (at, f.quantity)
        })
        .collect()
}

#[test]
fn a_sale_waits_through_a_stuck_day_and_goes_out_only_if_the_exit_still_holds() {
    // The Exit still holds at the close of the stuck day: the pending sale is decided again and
    // fills on the next open.
    let kept = fills_through_a_stuck_day(&[9000.0, 3000.0]);
    assert_eq!(
        kept.iter().map(|f| f.0).collect::<Vec<_>>(),
        vec![1, 3],
        "{kept:?}"
    );
    // The Exit is false at the close of the stuck day: the pending sale is replaced by that
    // day's decision (quantity-engine.md 4.2a, "次のDの判断で置き換える"), so nothing is sold
    // and the holding goes on. A sale that waits is not a promise to sell.
    let dropped = fills_through_a_stuck_day(&[3000.0, 3000.0]);
    assert_eq!(dropped, vec![(1, 9000)]);
}
