//! The Exit in two columns (strategy.md §4.5): `exit` is the condition of the market (it also
//! stops a buy where nothing is held), `exit_held` is read only while held (it may read
//! `position` and never stops a buy). A held instrument is sold when either is true.

mod common;

use common::*;
use qrp_strategy::{Definition, Role, Strategy};

/// Entry holds while the volume is at most 1500.
const ENTRY: &str = "digital_score(s.volume, 0, 1500)";

/// The fills of one instrument over the volumes `volumes` (one bar each at the price 10, session
/// 0 first): `(session index of the fill, quantity)`.
fn fills(volumes: &[f64], exit: &str, exit_held: Option<&str>) -> Vec<(usize, i64)> {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for (k, volume) in volumes.iter().enumerate() {
        w.row(A, k, 10.0, 10.0, Some(*volume), Some(1.0));
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut definition = definition(ENTRY, exit, 0.5);
    definition.exit_held = exit_held.map(str::to_owned);
    let run = run(
        &view,
        &definition,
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

fn sessions_of(fills: &[(usize, i64)]) -> Vec<usize> {
    fills.iter().map(|f| f.0).collect()
}

#[test]
fn an_exit_held_term_never_stops_a_buy() {
    // True on every day from the fill day on, and true on the decision day too (bars_held is
    // read only for a held position): the buy fills, and the sale decided at the close of the
    // fill day fills at the next open.
    let got = fills(
        &[1000.0, 3000.0, 3000.0, 3000.0],
        "",
        Some("position.bars_held >= 0"),
    );
    assert_eq!(sessions_of(&got), vec![1, 2], "{got:?}");
}

#[test]
fn an_exit_term_of_the_market_true_on_the_decision_day_stops_the_buy() {
    // The same days with the term in `exit`: true on the decision day for an instrument not
    // held, so the Entry is not bought.
    let got = fills(&[1000.0, 3000.0, 3000.0, 3000.0], "s.close > 0", None);
    assert!(got.is_empty(), "{got:?}");
    // And a market term that does not hold on D leaves the buy alone, then sells when it holds.
    let got = fills(&[1000.0, 3000.0, 9000.0, 9000.0], "s.volume > 5000", None);
    assert_eq!(sessions_of(&got), vec![1, 3], "{got:?}");
}

#[test]
fn a_held_instrument_is_sold_by_either_column() {
    // The market's term holds on the third session (the decision at the close of session 2:
    // the sale fills at the open of 3), the held-only term would hold a day later: the first
    // one sells.
    let got = fills(
        &[1000.0, 3000.0, 9000.0, 9000.0, 9000.0],
        "s.volume > 5000",
        Some("position.bars_held >= 2"),
    );
    assert_eq!(sessions_of(&got), vec![1, 3], "{got:?}");
    // The held-only term first: bars_held >= 1 holds at the close of session 2, the market's
    // term only on session 3.
    let got = fills(
        &[1000.0, 3000.0, 3000.0, 9000.0, 9000.0],
        "s.volume > 5000",
        Some("position.bars_held >= 1"),
    );
    assert_eq!(sessions_of(&got), vec![1, 3], "{got:?}");
    // Only the held-only term.
    let got = fills(
        &[1000.0, 3000.0, 3000.0, 3000.0, 3000.0],
        "s.close < 0",
        Some("position.bars_held >= 2"),
    );
    assert_eq!(sessions_of(&got), vec![1, 4], "{got:?}");
}

#[test]
fn a_term_that_reads_the_position_is_refused_in_exit() {
    // (`definition` moves such a term to `exit_held`, so the literal is written here.)
    let refused = Strategy::check(
        &Definition {
            exit: "position.bars_held >= 2".into(),
            ..definition(ENTRY, "s.close < 0", 0.5)
        },
        &[],
    );
    let found: Vec<_> = refused
        .diagnostics
        .iter()
        .map(|d| (d.role, d.diagnostic.code))
        .collect();
    assert_eq!(
        found,
        vec![(Some(Role::Exit), "STRATEGY_EXIT_READS_POSITION")]
    );
    // The same text in `exit_held` is checked as the Exit that reads the position.
    let ok = Definition {
        exit: String::new(),
        exit_held: Some("position.bars_held >= 2".into()),
        ..definition(ENTRY, "s.close < 0", 0.5)
    };
    assert!(Strategy::check(&ok, &[]).diagnostics.is_empty());
    // An `exit_held` of the market alone is allowed (it is just not stopping a buy).
    let market = Definition {
        exit: String::new(),
        exit_held: Some("s.close > 0".into()),
        ..definition(ENTRY, "s.close < 0", 0.5)
    };
    assert!(Strategy::check(&market, &[]).diagnostics.is_empty());
}

#[test]
fn the_area_of_a_strategy_without_exit_held_has_no_new_key() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..4 {
        w.row(A, k, 10.0, 10.0, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let meta = |exit_held: Option<&str>| {
        let mut d = definition(ENTRY, "s.volume > 5000", 0.5);
        d.exit_held = exit_held.map(str::to_owned);
        let run = run(&view, &d, &request(s[0], s[3], "10000"));
        std::fs::read_to_string(run.area.path().join("area.json")).unwrap()
    };
    assert!(!meta(None).contains("exit_market"));
    assert!(meta(Some("position.bars_held >= 2")).contains("\"exit_market\":true"));
}
