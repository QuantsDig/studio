//! The delisting rule (strategy.md §4.3a): a usable notice bans a purchase and sells a
//! holding; what cannot be sold stays, valued at its last close and told apart by cause.

mod common;

use common::*;
use qrp_strategy::{Definition, Summary};

/// Entry 1 while the volume is at most 5000 (always, here), never an Exit.
const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "s.volume > 5000";

fn world() -> World {
    World::new("2024-06-03", "2024-06-28")
}

fn strategy() -> Definition {
    definition(ENTRY, NEVER, 0.5)
}

/// A priced A (open 10, close 10) on sessions `rows`, classified.
fn priced(w: &mut World, rows: std::ops::Range<usize>) {
    for k in rows {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify(A);
    // Another instrument (not classified) is priced every day, so a day without A is still
    // a day of the Preview.
    for k in 0..w.sessions.len() {
        w.bar(B, k, 1.0, 1.0);
    }
}

fn fills(run: &Run) -> Vec<(String, i64)> {
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time[..10].to_owned(), f.quantity))
        .collect()
}

fn reasons(run: &Run) -> Vec<(String, String, String)> {
    run.read()
        .orders()
        .unwrap()
        .into_iter()
        .map(|o| (o.decision_time[..10].to_owned(), o.reason, o.status))
        .collect()
}

fn outcome(summary: &Summary, code: &str) -> u64 {
    summary.decisions.outcomes.get(code).copied().unwrap_or(0)
}

#[test]
fn a_purchase_before_the_notice_stands_and_the_holding_is_sold_when_the_notice_is_usable() {
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    // Decided on s1 (06-04): usable in the decision of s2 (06-05).
    w.delisting_decided("1301", s[1], s[10]);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[8], "10000"));
    // Bought on the decision of s0 (before the notice); sold at the open after the decision
    // of s2, the first that uses the notice; never bought again.
    assert_eq!(
        fills(&run),
        vec![("2024-06-04".into(), 1000), ("2024-06-06".into(), -1000)]
    );
    assert_eq!(
        reasons(&run),
        vec![
            ("2024-06-03".into(), "ENTRY_NEW".into(), "FILLED".into()),
            (
                "2024-06-05".into(),
                "EXIT_DELISTING".into(),
                "FILLED".into()
            ),
        ]
    );
    let summary = &run.summary;
    assert_eq!(outcome(summary, "DELISTING_SELL"), 1);
    // The decisions of s3..s8 find the instrument banned (not held any more).
    assert_eq!(summary.decisions.not_qualified["DELISTING_ANNOUNCED"], 6);
    assert_eq!(summary.decisions.sells.signals, 1);
    assert_eq!(summary.decisions.sells.filled, 1);
    assert_eq!(summary.decisions.buys.signals, 1);
    let delisting = summary
        .sell_reasons
        .iter()
        .find(|r| r.reason == "delisting")
        .expect("the delisting sale is a reason");
    assert_eq!((delisting.sells, delisting.trades), (1, 1));
    assert!(summary.unquoted_holdings.is_empty());
}

#[test]
fn without_a_notice_nothing_is_sold_and_no_ban_is_counted() {
    // The control of the test above: no notice, no delisting sale and no ban.
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[8], "10000"));
    assert_eq!(fills(&run), vec![("2024-06-04".into(), 1000)]);
    assert_eq!(outcome(&run.summary, "DELISTING_SELL"), 0);
    assert!(
        !run.summary
            .decisions
            .not_qualified
            .contains_key("DELISTING_ANNOUNCED")
    );
    assert!(
        run.summary
            .sell_reasons
            .iter()
            .all(|r| r.reason != "delisting" || r.sells == 0)
    );
}

#[test]
fn a_notice_known_only_later_does_not_remove_an_earlier_purchase() {
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    // Decided on s6, long after the first purchase: the run still buys on s0.
    w.delisting_decided("1301", s[6], s[10]);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[4], "10000"));
    assert_eq!(fills(&run), vec![("2024-06-04".into(), 1000)]);
    assert_eq!(outcome(&run.summary, "DELISTING_SELL"), 0);
    assert!(
        !run.summary
            .decisions
            .not_qualified
            .contains_key("DELISTING_ANNOUNCED")
    );
}

#[test]
fn nothing_is_bought_once_the_notice_is_usable() {
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    w.delisting_decided("1301", s[0], s[10]);
    let (_root, view) = w.open();
    // The run starts after the notice is usable (s1): every decision is banned.
    let run = run(&view, &strategy(), &request(s[3], s[8], "10000"));
    assert_eq!(fills(&run), Vec::<(String, i64)>::new());
    assert_eq!(
        run.summary.decisions.not_qualified["DELISTING_ANNOUNCED"],
        6
    );
    assert_eq!(run.summary.decisions.buys.signals, 0);
}

#[test]
fn a_holding_the_notice_could_not_sell_is_cashed_in_at_its_last_close_on_the_delisting_day() {
    let mut w = world();
    // Priced on s0..s2 only: the notice (decided s1, usable s2) is usable in the decision
    // of s2, the last day with a row. The sale waits for a price row that never comes, and
    // on the delisting day (s6) the holding is cashed in at its last close (§4.6a).
    priced(&mut w, 0..3);
    let s = w.sessions.clone();
    w.delisting_decided("1301", s[1], s[6]);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[9], "10000"));
    // The only fill is the purchase: the settlement is not a fill.
    assert_eq!(fills(&run), vec![("2024-06-04".into(), 1000)]);
    let settled = &run.summary.settlements;
    assert_eq!(settled.len(), 1);
    let x = &settled[0];
    assert!(
        x.effective_time.starts_with("2024-06-11"),
        "{}",
        x.effective_time
    );
    assert_eq!(
        (x.quantity, x.price, x.cash_in, x.tax, x.reason.as_str()),
        (1000, 10.0, 10000.0, 0.0, "NOTICE_UNSOLD")
    );
    // Nothing is left unresolved: the cash is back and the slot is free.
    assert!(run.summary.unquoted_holdings.iter().all(|h| !h.unresolved));
    assert_eq!(run.summary.open_positions, 0);
    assert_eq!(run.summary.result.final_cash, 10000.0);
    assert_eq!(run.summary.result.final_equity, 10000.0);
    // The settlement is the instrument's trading cash flow, so the cash adjustment of every
    // valuation stays a rounding residue (quantity-engine.md §5).
    let contributions = run.read().contributions().unwrap();
    assert!(contributions.iter().all(|c| c.cash_adjustment.abs() < 1e-9));
    // The delisting day is not valued itself (no instrument has a row): the flow waits for the
    // next valuation, which also shows the position gone.
    let a = contributions
        .iter()
        .flat_map(|c| &c.instruments)
        .find(|i| i.instrument_id == "JP_1301" && i.quantity_after == 0.0)
        .expect("the valuation after the settlement");
    assert_eq!(
        (a.quantity_before, a.trading_cashflow, a.cost),
        (1000.0, 10000.0, 0.0)
    );
    // The pending sale was cancelled with the position, and the trade closed as the
    // delisting's.
    assert_eq!(run.summary.decisions.sells.cancelled, 1);
    let delisting = run.summary.sell_reasons.last().unwrap();
    assert_eq!(
        (delisting.reason.as_str(), delisting.trades),
        ("delisting", 1)
    );
}

#[test]
fn a_delisting_with_no_decision_day_is_cashed_in_as_no_notice() {
    let mut w = world();
    priced(&mut w, 0..3);
    let s = w.sessions.clone();
    // On the JPX list only: its decision day is unknown, the notice usable from the
    // delisting day (s6), after the last price row: nothing can be sold, and the holding is
    // cashed in on the delisting day.
    w.delisting_listed("1301", s[6]);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[9], "10000"));
    let settled = &run.summary.settlements;
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].reason, "NO_NOTICE");
    assert!(settled[0].effective_time.starts_with("2024-06-11"));
    assert!(run.summary.unquoted_holdings.iter().all(|h| !h.unresolved));
    assert_eq!(run.summary.open_positions, 0);
    assert_eq!(run.summary.result.final_cash, 10000.0);
}

#[test]
fn a_delisting_day_after_the_run_ends_leaves_the_holding_as_it_is() {
    let mut w = world();
    priced(&mut w, 0..3);
    let s = w.sessions.clone();
    w.delisting_listed("1301", s[6]);
    let (_root, view) = w.open();
    // The run ends on s5, before the delisting day: still carried, unresolved, unknown.
    let run = run(&view, &strategy(), &request(s[0], s[5], "10000"));
    assert!(run.summary.settlements.is_empty());
    let h = &run.summary.unquoted_holdings[0];
    assert!(h.unresolved);
    assert_eq!(h.cause, "PRICE_MISSING");
    assert_eq!(run.summary.open_positions, 1);
}

#[test]
fn a_halt_without_a_notice_is_not_a_delisting() {
    let mut w = world();
    priced(&mut w, 0..3);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[9], "10000"));
    let h = &run.summary.unquoted_holdings[0];
    assert!(h.unresolved);
    assert_eq!(h.cause, "PRICE_MISSING");
    assert_eq!(h.delisting_date, None);
    assert_eq!(h.settlement, "");
    assert_eq!(h.committed_cost, 10000.0);
}

#[test]
fn a_holding_whose_trading_resumes_is_sold_at_the_first_open_with_a_price() {
    let mut w = world();
    // s0..s2 priced, no rows on s3 and s4 (suspended), priced again from s5.
    priced(&mut w, 0..3);
    for k in 5..10 {
        w.bar(A, k, 10.0, 10.0);
    }
    let s = w.sessions.clone();
    w.delisting_decided("1301", s[1], s[12]);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[8], "10000"));
    // Ordered by the decision of s2; filled at the first open that has a price.
    assert_eq!(
        fills(&run),
        vec![("2024-06-04".into(), 1000), ("2024-06-10".into(), -1000)]
    );
    let h = &run.summary.unquoted_holdings[0];
    assert!(!h.unresolved, "it was sold before the run ended");
    assert_eq!(h.days, 2);
}

#[test]
fn the_exit_that_sells_a_holding_keeps_its_own_reason() {
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    w.delisting_decided("1301", s[1], s[10]);
    let (_root, view) = w.open();
    // An Exit that holds from the first day: the sale is the Exit's.
    let run = run(
        &view,
        &definition(ENTRY, "s.volume < 5000", 0.5),
        &request(s[0], s[8], "10000"),
    );
    assert_eq!(outcome(&run.summary, "DELISTING_SELL"), 0);
    assert!(
        reasons(&run)
            .iter()
            .all(|(_, reason, _)| reason != "EXIT_DELISTING")
    );
}

#[test]
fn nothing_is_bought_while_the_instrument_is_supervised_and_buying_resumes_at_the_release() {
    let mut w = world();
    priced(&mut w, 0..14);
    let s = w.sessions.clone();
    // Designated on s2 (usable from the decision of s3), released on s6 (usable from s7):
    // the decisions of s3..s6 find it supervised.
    w.supervised("1301", s[2], Some(s[6]));
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[3], s[10], "10000"));
    assert_eq!(
        run.summary.decisions.not_qualified["SUPERVISION_DESIGNATED"],
        4
    );
    assert!(
        !run.summary
            .decisions
            .not_qualified
            .contains_key("DELISTING_ANNOUNCED")
    );
    // The first purchase is the decision of s7, filled at the open of s8.
    assert_eq!(fills(&run), vec![(s[8].to_string(), 1000)]);
}

#[test]
fn a_supervised_holding_is_not_sold_for_it() {
    let mut w = world();
    priced(&mut w, 0..12);
    let s = w.sessions.clone();
    // Designated on s2 and never released: the holding bought on s0 stays held.
    w.supervised("1301", s[2], None);
    let (_root, view) = w.open();
    let run = run(&view, &strategy(), &request(s[0], s[8], "10000"));
    assert_eq!(fills(&run), vec![(s[1].to_string(), 1000)]);
    assert_eq!(outcome(&run.summary, "DELISTING_SELL"), 0);
    assert!(
        run.summary
            .sell_reasons
            .iter()
            .all(|r| r.reason != "delisting" || r.sells == 0)
    );
}
