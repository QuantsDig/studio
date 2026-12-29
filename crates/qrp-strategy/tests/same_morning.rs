//! `account_spec.proceeds: same_morning` with a first-stage SELL of a held instrument that the
//! day also has a BUY rank for (an add): does the SELL's expected cash count for the BUYs of the
//! other instruments?

mod common;

use common::*;

fn world(a_entry_on: bool) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=6 {
        // A: held from the start, at 1,000 yen; a volume spike on session 3.
        let va = if k == 3 { 9000.0 } else { 1000.0 };
        let ca = if k == 3 && !a_entry_on { 999.0 } else { 1000.0 };
        w.ohlcv(A, k, (ca, ca + 10.0, ca - 10.0, ca), va);
        // B: below 1,000 yen until session 2, then at 1,000: its entry turns on on session 3.
        let cb = if k < 3 { 900.0 } else { 1000.0 };
        w.ohlcv(B, k, (cb, cb + 10.0, cb - 10.0, cb), 100_000.0);
    }
    w.classify(A);
    w.classify(B);
    w
}

/// The fills of session 4 (2024-06-07, the open after the decision of session 3) of `run`, as
/// (instrument, shares).
fn session_four(proceeds: qrp_engine::Proceeds, a_entry_on: bool) -> Vec<(String, i64)> {
    let w = world(a_entry_on);
    let (first, last) = (w.sessions[0], w.sessions[6]);
    let (_data, view) = w.open();
    let mut d = definition("digital_score(s.close, 1000, 100000)", "s.close < 0", 0.5);
    d.exit1 = Some("s.volume > 5000".into());
    d.exit1_ratio = Some(0.5);
    let mut rq = request(first, last, "3000000");
    // The sizing of a Paper Trading (the BUY is sized at the decision, at the day's upper limit).
    rq.sizing = qrp_strategy::providers::TACHIBANA;
    rq.holding.account.proceeds = proceeds;
    let r = run(&view, &d, &rq);
    r.read()
        .fills()
        .unwrap()
        .into_iter()
        .filter(|f| f.fill_time.starts_with("2024-06-07"))
        .map(|f| (f.instrument_id, f.quantity))
        .collect()
}

#[test]
fn the_cash_of_a_first_stage_sell_sizes_the_buys_of_other_instruments_whether_or_not_it_could_add()
{
    for a_entry_on in [true, false] {
        // A's first stage sells 500 shares at 1,000 yen on the open of session 4; B's BUY is
        // sized at the decision from the cash left (300,000) and, same morning, from that
        // 500,000 too (at the upper limit of 1,150: 695 shares, 600 in lots of 100).
        let next = session_four(qrp_engine::Proceeds::NextDecision, a_entry_on);
        let same = session_four(qrp_engine::Proceeds::SameMorning, a_entry_on);
        let b = |fills: &[(String, i64)]| fills.iter().find(|(i, _)| i == "JP_1302").map(|f| f.1);
        let a = |fills: &[(String, i64)]| fills.iter().find(|(i, _)| i == "JP_1301").map(|f| f.1);
        assert_eq!(
            (a(&next), b(&next)),
            (Some(-500), Some(200)),
            "a_entry_on={a_entry_on}"
        );
        assert_eq!(
            (a(&same), b(&same)),
            (Some(-500), Some(600)),
            "a_entry_on={a_entry_on}"
        );
    }
}
