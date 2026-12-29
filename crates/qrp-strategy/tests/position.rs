//! An Exit and an exit1 that read the held position (strategy.md §4.5): the position's
//! fields, the snapshots taken at the entry, the first stage that sells half of the lots
//! once, the Exit before the exit1 on the same day, a split restating the prices, and the
//! checks of the definition.

mod common;

use common::*;
use qrp_strategy::{Definition, Filter, OrderRow, Strategy, Threshold};

/// One instrument over two months whose closes are `closes` (the opens 0.5 below; a row
/// on every session given; a volume of 2000 on the first session, 1000 after), with a
/// 2-for-1 split taking effect on session `split`.
fn world(closes: &[f64], split: Option<usize>) -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    for (k, close) in closes.iter().enumerate() {
        let factor = if Some(k) == split { 0.5 } else { 1.0 };
        let volume = if k == 0 { 2000.0 } else { 1000.0 };
        w.row(A, k, close - 0.5, *close, Some(volume), Some(factor));
    }
    w.classify(A);
    w
}

/// Bought on the first day only (the Entry is 1 at the volume of 2000, else 0).
fn definition(declarations: &str, exit: &str, exit1: Option<&str>) -> Definition {
    qrp_strategy::script::split_held(&Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("{IMPORT}\n{declarations}"),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: exit.into(),
        exit1: exit1.map(str::to_owned),
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    })
}

fn orders(run: &Run) -> Vec<(String, String, String)> {
    run.read()
        .orders()
        .unwrap()
        .into_iter()
        .map(|o: OrderRow| (o.decision_time[..10].to_owned(), o.reason, o.status))
        .collect()
}

fn fills(run: &Run) -> Vec<(String, i64, f64)> {
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time[..10].to_owned(), f.quantity, f.price))
        .collect()
}

/// Closes: 100 for the decision and the fill, then up to 111 on session 4, then 107.
const RISING: [f64; 20] = [
    100.0, 100.0, 106.0, 108.0, 111.0, 112.0, 109.0, 107.0, 107.0, 107.0, 107.0, 107.0, 107.0,
    107.0, 107.0, 107.0, 107.0, 107.0, 107.0, 107.0,
];

fn run_on(w: World, definition: &Definition, cash: &str, last: usize) -> Run {
    run_from(w, definition, cash, 0, last)
}

/// `run_on` from session `first` (a look-back such as `rolling_max(…, 10)` needs the
/// sessions before it).
fn run_from(w: World, definition: &Definition, cash: &str, first: usize, last: usize) -> Run {
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(&view, definition, &request(s[first], s[last], cash));
    drop(view);
    run
}

#[test]
fn if_chooses_a_threshold_by_the_position() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The exit1 compares with the entry price × 1.5 until the 3rd session held, × 1.0 from
    // then on: the close of 108 on session 3 (held 2 sessions) does not sell, the 111 of
    // session 4 (held 3) does. With the 1.0 throughout it would sell on session 2.
    let strategy = definition(
        "",
        "position.bars_held >= 6",
        Some("s.close >= position.entry_price * if(position.bars_held >= 3, 1.0, 1.5)"),
    );
    let run = run_on(world(&RISING, None), &strategy, "45000", 12);
    assert_eq!(
        orders(&run),
        vec![
            (d(0), "ENTRY_NEW".into(), "FILLED".into()),
            (d(4), "EXIT_STAGE1".into(), "FILLED".into()),
            (d(7), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
}

#[test]
fn the_first_stage_sells_half_once_and_the_exit_sells_the_rest() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // 45,000 yen buys 4 lots at the open of 99.5 (the trading unit is 100 shares).
    let strategy = definition(
        "",
        "position.bars_held >= 6",
        Some("s.close >= position.entry_price * 1.1"),
    );
    let run = run_on(world(&RISING, None), &strategy, "45000", 12);
    // The fill of session 1 is held 0 sessions on that day; the close of 111 on session 4
    // reaches 99.5 × 1.1: half of the 4 lots are sold at the next open, once; the Exit holds
    // 6 sessions after the fill and sells the rest.
    assert_eq!(
        orders(&run),
        vec![
            (d(0), "ENTRY_NEW".into(), "FILLED".into()),
            (d(4), "EXIT_STAGE1".into(), "FILLED".into()),
            (d(7), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(
        fills(&run),
        vec![(d(1), 400, 99.5), (d(5), -200, 111.5), (d(8), -200, 106.5)]
    );
    let summary = &run.summary;
    assert_eq!(summary.decisions.sells.signals, 2);
    assert_eq!(summary.decisions.outcomes["EXIT_STAGE1"], 1);
    assert_eq!(summary.decisions.outcomes["EXIT_SELL"], 1);
    // The decision rows show what was read of the position.
    let area = run.read();
    let rows = area
        .decisions_page(
            &Filter {
                from: Some(d(4)),
                to: Some(d(5)),
                ..Filter::default()
            },
            0,
        )
        .unwrap()
        .rows;
    let stage1 = &rows[0];
    assert_eq!(stage1.outcome, "EXIT_STAGE1");
    assert_eq!(stage1.exit1.as_ref().unwrap().value, Some(1.0));
    assert_eq!(stage1.exit.value, Some(0.0));
    let position = stage1.position.as_ref().unwrap();
    assert_eq!(
        (position.bars_held, position.entry_price, position.lots),
        (3, 99.5, 4)
    );
    assert_eq!(position.high_since_entry, Some(111.0));
    // After the first stage the exit1 is not computed again.
    let after = &rows[1];
    assert_eq!(after.position.as_ref().unwrap().stage, 1);
    assert_eq!(after.exit1.as_ref().unwrap().value, None);
    assert_eq!(after.exit1.as_ref().unwrap().reason, None);
}

#[test]
fn the_exit_wins_over_the_exit1_on_the_same_day() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let both = "s.close >= position.entry_price * 1.1";
    let strategy = definition("", both, Some(both));
    let run = run_on(world(&RISING, None), &strategy, "45000", 12);
    assert_eq!(
        orders(&run),
        vec![
            (s[0].to_string(), "ENTRY_NEW".into(), "FILLED".into()),
            (s[4].to_string(), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
}

#[test]
fn the_exit1_ratio_sells_that_share_of_the_lots_rounded_down() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    let at = |ratio: Option<f64>| {
        let mut strategy = definition(
            "",
            "position.bars_held >= 6",
            Some("s.close >= position.entry_price * 1.1"),
        );
        strategy.exit1_ratio = ratio;
        // 45,000 yen buys 4 lots at the open of 99.5.
        run_on(world(&RISING, None), &strategy, "45000", 12)
    };
    // 30% of 4 lots is 1.2: one lot; the Exit sells the other three.
    assert_eq!(
        fills(&at(Some(0.3))),
        vec![(d(1), 400, 99.5), (d(5), -100, 111.5), (d(8), -300, 106.5)]
    );
    // 75% of 4 lots is 3.
    assert_eq!(
        fills(&at(Some(0.75))),
        vec![(d(1), 400, 99.5), (d(5), -300, 111.5), (d(8), -100, 106.5)]
    );
    // 20% of 4 lots is 0.8, under one lot: the first stage does not fire (and is not
    // computed), so the position waits for the Exit.
    let none = at(Some(0.2));
    let reasons: Vec<String> = orders(&none).into_iter().map(|o| o.1).collect();
    assert_eq!(reasons, ["ENTRY_NEW", "EXIT_ALL"]);
    assert!(!none.summary.decisions.outcomes.contains_key("EXIT_STAGE1"));
    let rows = none
        .read()
        .decisions_page(
            &Filter {
                from: Some(d(4)),
                to: Some(d(4)),
                ..Filter::default()
            },
            0,
        )
        .unwrap()
        .rows;
    assert_eq!(rows[0].exit1.as_ref().unwrap().value, None);
    assert_eq!(rows[0].exit1.as_ref().unwrap().reason, None);
}

#[test]
fn a_half_written_as_the_exit1_ratio_is_the_default_half() {
    let at = |ratio: Option<f64>, cash: &str| {
        let mut strategy = definition(
            "",
            "position.bars_held >= 6",
            Some("s.close >= position.entry_price * 1.1"),
        );
        strategy.exit1_ratio = ratio;
        run_on(world(&RISING, None), &strategy, cash, 12)
    };
    // Whatever the lots held (1 to 4), 0.5 gives what no ratio gives.
    for cash in ["15000", "25000", "35000", "45000"] {
        let (default, half) = (at(None, cash), at(Some(0.5), cash));
        assert_eq!(fills(&default), fills(&half), "{cash}");
        assert_eq!(orders(&default), orders(&half), "{cash}");
        assert_eq!(
            format!("{:?}", default.summary),
            format!("{:?}", half.summary),
            "{cash}"
        );
    }
}

#[test]
fn the_exit1_ratio_is_checked_with_the_exit1() {
    let at = |ratio: Option<f64>, exit1: Option<&str>| {
        let mut strategy = definition("", "position.bars_held >= 6", exit1);
        strategy.exit1_ratio = ratio;
        diagnostics(&strategy)
    };
    let one = Some("s.close >= position.entry_price * 1.1");
    assert_eq!(at(Some(0.3), one), vec![]);
    // 0.1% is the least: the lots followed without the engine round a share to it.
    assert_eq!(at(Some(0.001), one), vec![]);
    for bad in [0.0, 0.0009, 1.0, -0.2, 1.5, f64::NAN, f64::INFINITY] {
        assert_eq!(
            at(Some(bad), one),
            vec![(None, "STRATEGY_EXIT1_RATIO")],
            "{bad}"
        );
    }
    // Without an exit1 there is no first stage to size.
    assert_eq!(at(Some(0.3), None), vec![(None, "STRATEGY_EXIT1_RATIO")]);
}

#[test]
fn one_lot_has_no_first_stage() {
    let strategy = definition(
        "",
        "position.bars_held >= 6",
        Some("s.close >= position.entry_price * 1.1"),
    );
    // 15,000 yen buys one lot.
    let run = run_on(world(&RISING, None), &strategy, "15000", 12);
    let reasons: Vec<String> = orders(&run).into_iter().map(|o| o.1).collect();
    assert_eq!(reasons, ["ENTRY_NEW", "EXIT_ALL"]);
    assert!(!run.summary.decisions.outcomes.contains_key("EXIT_STAGE1"));
}

#[test]
fn a_snapshot_is_taken_at_the_entry_and_restated_by_a_split() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The stop is 97% of the close of the entry's decision (100): 97.
    let strategy = definition(
        "snapshot stop = s.close * 0.97",
        "s.close < position.snap.stop | position.bars_held >= 15",
        None,
    );
    let mut falling = RISING;
    falling[3] = 96.0;
    let run = run_on(world(&falling, None), &strategy, "45000", 12);
    assert_eq!(orders(&run)[1], (d(3), "EXIT_ALL".into(), "FILLED".into()));
    // The decision row shows which `|` operand held.
    let area = run.read();
    let row = area
        .decisions_page(
            &Filter {
                from: Some(d(3)),
                to: Some(d(3)),
                ..Filter::default()
            },
            0,
        )
        .unwrap()
        .rows
        .remove(0);
    let terms = &row.position.unwrap().exit_terms;
    assert_eq!(terms[0].text, "s.close < position.snap.stop");
    assert_eq!(
        (terms[0].value.value, terms[1].value.value),
        (Some(1.0), Some(0.0))
    );

    // A 2-for-1 split on session 3 halves the prices: the stop (a price per share) becomes
    // 48.5, the entry price 49.75 and the high 53, so that the half prices do not stop it.
    let halved: Vec<f64> = RISING
        .iter()
        .enumerate()
        .map(|(k, c)| if k >= 3 { c / 2.0 } else { *c })
        .collect();
    let strategy = definition(
        "snapshot stop = s.close * 0.97",
        "s.close < position.snap.stop | position.bars_held >= 6",
        Some("s.close >= position.entry_price * 1.1"),
    );
    let run = run_on(world(&halved, Some(3)), &strategy, "45000", 12);
    // 800 shares after the split; the close of 55.5 on session 4 reaches 49.75 × 1.1.
    assert_eq!(
        fills(&run),
        vec![(d(1), 400, 99.5), (d(5), -400, 55.5), (d(8), -400, 53.0)]
    );
    let row = run
        .read()
        .decisions_page(
            &Filter {
                from: Some(d(4)),
                to: Some(d(4)),
                ..Filter::default()
            },
            0,
        )
        .unwrap()
        .rows
        .remove(0);
    let position = row.position.unwrap();
    assert_eq!((position.entry_price, position.lots), (49.75, 8));
    assert_eq!(position.high_since_entry, Some(55.5));
}

#[test]
fn a_split_on_the_session_of_the_fill_restates_the_snapshot() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // Decided at the close of 100 (the stop 97 per share of that day), bought at the open
    // of session 1 on which a 2-for-1 split takes effect: the stop is 48.5 per new share,
    // so that the halved closes do not stop the position on its first day.
    let halved: Vec<f64> = RISING
        .iter()
        .enumerate()
        .map(|(k, c)| if k >= 1 { c / 2.0 } else { *c })
        .collect();
    let strategy = definition(
        "snapshot stop = s.close * 0.97",
        "s.close < position.snap.stop | position.bars_held >= 6",
        None,
    );
    let run = run_on(world(&halved, Some(1)), &strategy, "45000", 12);
    // The BUY fills at the halved open; the Exit holds 6 sessions after the fill (without
    // the restatement, the stop of 97 would sell at the first decision).
    assert_eq!(orders(&run)[1], (d(7), "EXIT_ALL".into(), "FILLED".into()));
    assert_eq!(fills(&run)[0], (d(1), 900, 49.5));
}

#[test]
fn an_exit_that_reads_the_position_does_not_stop_buying() {
    // The Exit is not computed for an instrument not held: its value and reason are empty,
    // and it never keeps the Entry from buying.
    let strategy = definition("", "s.close >= position.entry_price * 1.1", None);
    let run = run_on(world(&RISING, None), &strategy, "45000", 12);
    let rows = run
        .read()
        .decisions_page(&Filter::default(), 0)
        .unwrap()
        .rows;
    assert_eq!(rows[0].outcome, "CANDIDATE");
    assert_eq!((rows[0].exit.value, rows[0].exit.reason), (None, None));
    assert!(rows[0].position.is_none());
}

fn diagnostics(definition: &Definition) -> Vec<(Option<&'static str>, &'static str)> {
    Strategy::check(definition, &[])
        .diagnostics
        .iter()
        .map(|d| (d.role.map(|r| r.code()), d.diagnostic.code))
        .collect()
}

#[test]
fn the_position_is_read_by_the_exit_side_only_and_pointwise() {
    let ok = definition(
        "snapshot stop = s.adj_low * 0.99\nsnapshot entry_close = s.close",
        "s.adj_close < position.snap.stop | s.close <= position.entry_price * 0.95",
        Some("s.close >= position.snap.entry_close * 1.1 & position.lots >= 2"),
    );
    assert_eq!(diagnostics(&ok), vec![]);
    let in_entry = Definition {
        exit_signal: None,
        exit_threshold: None,
        entry: "clip(position.bars_held / 10, 0, 1)".into(),
        ..definition("", "s.close < 0", None)
    };
    assert_eq!(
        diagnostics(&in_entry),
        vec![(Some("entry"), "DSL_POSITION_CONTEXT_ROLE")]
    );
    let over_time = definition("", "rolling_mean(position.entry_price, 3) > s.close", None);
    assert_eq!(
        diagnostics(&over_time),
        vec![(Some("exit_held"), "DSL_POSITION_TIME_OPERATOR")]
    );
    // A price and a split-adjusted price are not compared.
    let units = definition("", "s.adj_close < position.entry_price", None);
    assert_eq!(diagnostics(&units)[0].0, Some("exit_held"));
    let unused = definition("snapshot stop = s.close", "s.close < 0", None);
    assert_eq!(
        diagnostics(&unused),
        vec![(None, "STRATEGY_SNAPSHOT_UNUSED")]
    );
    let malformed = definition("snapshot = s.close", "s.close < 0", None);
    assert_eq!(
        diagnostics(&malformed),
        vec![(None, "STRATEGY_SNAPSHOT_DECLARATION")]
    );
}

#[test]
fn a_stop_from_adjusted_prices_is_written_as_a_price() {
    // A support line of split-adjusted closes, restated as a price of the day (the memo's
    // example compared it with the entry price directly, which mixes the units).
    let support = "value_when(lag(s.adj_close, 3) == rolling_min(s.adj_close, 7), lag(s.adj_close, 3), start=\"2024-01-01T00:00:00Z\")";
    let ok = definition(
        &format!("snapshot stop = {support} * 0.99 * s.close / s.adj_close"),
        "s.close <= position.snap.stop | position.stage == 1 & s.close <= position.entry_price",
        Some("s.close >= position.entry_price * 2 - position.snap.stop"),
    );
    assert_eq!(diagnostics(&ok), vec![]);
    let mixed = definition(
        &format!("snapshot stop = {support} * 0.99"),
        "s.close <= position.snap.stop",
        None,
    );
    assert_eq!(diagnostics(&mixed)[0].0, Some("exit_held"));
}

#[test]
fn the_sells_are_counted_by_why_they_sold() {
    let reasons = |run: &Run| -> Vec<(String, u64, u64, u64, f64)> {
        run.summary
            .sell_reasons
            .iter()
            // The delisting's entry is last in every Preview (no notice here).
            .filter(|r| r.reason != "delisting")
            .map(|r| {
                (
                    r.reason.clone(),
                    r.sells,
                    r.trades,
                    r.wins,
                    r.trade_return_sum,
                )
            })
            .collect()
    };
    // The first stage sells half at 111.5, the second operand of the Exit the rest at
    // 106.5: one trade of 400 shares bought at 99.5.
    let strategy = definition(
        "",
        "s.close < 0 | position.bars_held >= 6",
        Some("s.close >= position.entry_price * 1.1"),
    );
    let run = run_on(world(&RISING, None), &strategy, "45000", 12);
    let r = (200.0 * 111.5 + 200.0 * 106.5) / (400.0 * 99.5) - 1.0;
    assert_eq!(
        reasons(&run),
        vec![
            ("s.close < 0".into(), 0, 0, 0, 0.0),
            ("position.bars_held >= 6".into(), 1, 1, 1, r),
            ("exit1".into(), 1, 0, 0, 0.0),
        ]
    );
    // The same trade in yen: 200 × 111.5 + 200 × 106.5 over 400 × 99.5 (no costs here), held
    // from the first BUY's session to the last SELL's.
    let trades = run.summary.trades.clone().unwrap();
    let read = run.read();
    let fills = read.fills().unwrap();
    let day = |text: &str| qrp_data::Date::parse(&text[..10]).unwrap().0;
    let held = day(&fills.last().unwrap().fill_time) - day(&fills[0].fill_time);
    assert!(held > 0);
    assert_eq!(
        (trades.closed, trades.open, trades.wins, trades.losses),
        (1, 0, 1, 0)
    );
    assert!((trades.pnl_sum - 3800.0).abs() < 1e-6, "{trades:?}");
    assert_eq!(trades.average_win, Some(trades.pnl_sum));
    assert_eq!(trades.average_loss, None);
    assert_eq!(trades.payoff_ratio, None);
    assert_eq!(trades.average_days, Some(held as f64));
    // When several operands hold, the first written is the reason.
    let both = definition(
        "",
        "position.bars_held >= 5 & s.close > 0 | position.bars_held >= 5",
        None,
    );
    let run = run_on(world(&RISING, None), &both, "45000", 12);
    let counted: Vec<u64> = run.summary.sell_reasons.iter().map(|r| r.sells).collect();
    assert_eq!(counted, [1, 0, 0]);
    // An Exit that does not read the position is one reason.
    let plain = definition("", "s.close > 110", None);
    let run = run_on(world(&RISING, None), &plain, "45000", 12);
    let r = (400.0 * 111.5) / (400.0 * 99.5) - 1.0;
    assert_eq!(reasons(&run), vec![("exit".into(), 1, 1, 1, r)]);
}

#[test]
fn the_low_since_entry_is_restated_by_a_split() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // Bought at the open of 99.5 on session 1; the lows fall to 89.5 on session 3 (the
    // open), and the close of 95 on session 5 is the first above 89.5 × 1.05 = 93.975.
    let falling = [
        100.0, 100.0, 95.0, 90.0, 92.0, 95.0, 96.0, 96.0, 96.0, 96.0, 96.0, 96.0, 96.0,
    ];
    let strategy = definition(
        "",
        "s.close > position.low_since_entry * 1.05 | position.bars_held >= 15",
        None,
    );
    let run = run_on(world(&falling, None), &strategy, "45000", 12);
    assert_eq!(fills(&run), vec![(d(1), 400, 99.5), (d(6), -400, 95.5)]);
    // A 2-for-1 split on session 3 halves the lows before it (94.5 becomes 47.25), so the
    // low is 44.75 and the close of 47.5 on session 5 is the first above 46.9875.
    let halved: Vec<f64> = falling
        .iter()
        .enumerate()
        .map(|(k, c)| if k >= 3 { c / 2.0 } else { *c })
        .collect();
    let run = run_on(world(&halved, Some(3)), &strategy, "45000", 12);
    assert_eq!(fills(&run), vec![(d(1), 400, 99.5), (d(6), -800, 47.5)]);
}

/// The Exit of a shipped QQL example (crates/qrp-cli/src/qql_examples.json), with an
/// entry that buys on session 12 only (the volume is 2000 there, 1000 before).
fn example(name: &str) -> Definition {
    let all: serde_json::Value =
        serde_json::from_str(include_str!("../../qrp-cli/src/qql_examples.json")).unwrap();
    let e = all["examples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .unwrap();
    let script = e["query"]["strategy"]["definition"]["script"]
        .as_str()
        .unwrap();
    let lowered = qrp_strategy::script::lower(script).unwrap();
    Definition {
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        entry_threshold: Threshold::Value(0.5),
        selection: None,
        ..lowered.definition()
    }
}

/// Twelve flat sessions of 100, the buy decision on session 12, then `path` as
/// (open, high, low, close) from session 13 (the fill day).
fn ohlc_world(decision: (f64, f64, f64, f64), path: &[(f64, f64, f64, f64)]) -> World {
    let mut w = World::new("2024-01-01", "2024-03-29");
    for k in 0..12 {
        w.ohlc(A, k, 100.0, 100.0, 100.0, 100.0);
    }
    w.ohlcv(A, 12, decision, 2000.0);
    for (i, (o, h, l, c)) in path.iter().enumerate() {
        w.ohlc(A, 13 + i, *o, *h, *l, *c);
    }
    w.classify(A);
    w
}

#[test]
fn the_fixed_stop_example_compares_the_close_with_the_decision_days_low() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The stop is the low of session 12 (98). Session 14 dips to 95 but closes at 99:
    // no sale. Session 15 closes at 97: sold at the open of session 16.
    let path = [
        (101.0, 103.0, 100.0, 102.0),
        (101.0, 103.0, 95.0, 99.0),
        (99.0, 100.0, 96.0, 97.0),
        (96.0, 97.0, 94.0, 95.0),
        (95.0, 96.0, 94.0, 95.0),
    ];
    let run = run_on(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &path),
        &example("portfolio_exit_fixed_stop"),
        "45000",
        17,
    );
    assert_eq!(
        orders(&run),
        vec![
            (d(12), "ENTRY_NEW".into(), "FILLED".into()),
            (d(15), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0), (d(16), -400, 96.0)]);
}

#[test]
fn the_breakeven_example_is_armed_by_an_intraday_high_over_the_ten_day_high() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The line is the 10-session high on session 12 (102). Session 14 reaches 103 in the
    // day but closes at 102 (never above the line): the stop moves to the entry price
    // (101). Session 15 closes at 100: sold at the open of session 16. Session 13 only
    // touches 102, which is not above the line.
    let path = [
        (101.0, 102.0, 100.5, 101.5),
        (101.5, 103.0, 100.0, 102.0),
        (102.0, 104.0, 99.0, 100.0),
        (100.0, 100.5, 98.5, 99.0),
        (99.0, 100.0, 98.5, 99.0),
    ];
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &path),
        &example("portfolio_exit_breakeven_stop"),
        "45000",
        10,
        17,
    );
    assert_eq!(
        orders(&run),
        vec![
            (d(12), "ENTRY_NEW".into(), "FILLED".into()),
            (d(15), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0), (d(16), -400, 100.0)]);
    // Without the breakout the same close (100) stays above the stop (98): no sale.
    let quiet = [
        (101.0, 101.5, 100.5, 101.0),
        (101.0, 101.5, 100.0, 101.0),
        (101.0, 101.5, 99.0, 100.0),
        (100.0, 100.5, 99.0, 100.0),
        (100.0, 100.5, 99.0, 100.0),
    ];
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &quiet),
        &example("portfolio_exit_breakeven_stop"),
        "45000",
        10,
        17,
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0)]);
}

#[test]
fn the_trailing_example_never_lowers_its_line() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The highest high is 120 (session 14): the line is 108 and stays there when the
    // later highs are lower. Session 15 closes at 109 (above), session 16 at 107.5:
    // sold at the open of session 17.
    let path = [
        (100.0, 110.0, 99.0, 108.5),
        (108.5, 120.0, 108.0, 118.0),
        (118.0, 119.0, 108.5, 109.0),
        (109.0, 110.0, 107.0, 107.5),
        (107.0, 108.0, 105.0, 106.0),
    ];
    let run = run_on(
        ohlc_world((100.0, 102.0, 98.0, 100.0), &path),
        &example("portfolio_exit_trailing_from_high"),
        "45000",
        17,
    );
    assert_eq!(
        orders(&run),
        vec![
            (d(12), "ENTRY_NEW".into(), "FILLED".into()),
            (d(16), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 100.0), (d(17), -400, 107.0)]);
}

#[test]
fn the_close_high_since_entry_is_the_highest_close_and_is_restated_by_a_split() {
    let s = World::new("2024-01-01", "2024-02-29").sessions;
    let d = |k: usize| s[k].to_string();
    // Bought at the open of 99.5 on session 1. The closes rise to 110 on session 4 (the
    // intraday highs are above them); the first close under 110 × 0.95 = 104.5 is 104 on
    // session 6, sold at the open of session 7.
    let rising = [
        100.0, 100.0, 105.0, 108.0, 110.0, 106.0, 104.0, 103.0, 103.0, 103.0, 103.0, 103.0, 103.0,
    ];
    let strategy = definition(
        "",
        "s.close < position.close_high_since_entry * 0.95 | position.bars_held >= 15",
        None,
    );
    let run = run_on(world(&rising, None), &strategy, "45000", 12);
    assert_eq!(fills(&run), vec![(d(1), 400, 99.5), (d(7), -400, 102.5)]);
    // A 2-for-1 split on session 3 halves the closes before it: the highest close is 55
    // (session 4) and the line 52.25; the close of 52 on session 6 is the first under it.
    let halved: Vec<f64> = rising
        .iter()
        .enumerate()
        .map(|(k, c)| if k >= 3 { c / 2.0 } else { *c })
        .collect();
    let run = run_on(world(&halved, Some(3)), &strategy, "45000", 12);
    assert_eq!(fills(&run), vec![(d(1), 400, 99.5), (d(7), -800, 51.0)]);
}

/// The path of `the_track_never_lowers_a_line_raised_after_a_breakout` from session 13 (the
/// fill day), as (open, high, low, close): the lows rise, then a close under the raised line
/// but over the lowest low of the last ten sessions.
const RISING_LOWS: [(f64, f64, f64, f64); 14] = [
    (101.0, 102.0, 100.5, 101.5),
    (101.5, 104.0, 101.0, 103.0),
    (103.0, 105.0, 102.0, 104.0),
    (104.0, 106.0, 103.0, 105.0),
    (105.0, 107.0, 104.0, 106.0),
    (106.0, 108.0, 105.0, 107.0),
    (107.0, 109.0, 106.0, 108.0),
    (108.0, 110.0, 107.0, 109.0),
    (109.0, 111.0, 108.0, 110.0),
    (110.0, 112.0, 109.0, 111.0),
    (111.0, 113.0, 110.0, 112.0),
    (112.0, 114.0, 111.0, 113.0),
    (112.0, 112.5, 100.0, 101.0),
    (100.5, 101.0, 99.0, 100.0),
];

#[test]
fn the_track_never_lowers_a_line_raised_after_a_breakout() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The line is the 10-session high on session 12 (102). The close of session 14 (103) is
    // the first above it: from then on the track keeps the highest 10-session low (98 at
    // first, 102 on session 24, when the lows of sessions 12 to 14 have left the window).
    // The close of 101 on session 25 is over that session's 10-session low (100) but
    // under the kept 102.
    let strategy = definition(
        "snapshot line = rolling_max(s.high, 10)\ntrack floor = max(rolling_min(s.low, 10)) when position.close_high_since_entry > position.snap.line",
        "is_known(position.track.floor) & s.close < position.track.floor",
        None,
    );
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &RISING_LOWS),
        &strategy,
        "45000",
        10,
        26,
    );
    assert_eq!(
        orders(&run),
        vec![
            (d(12), "ENTRY_NEW".into(), "FILLED".into()),
            (d(25), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0), (d(26), -400, 100.5)]);
    // Before the breakout the track is unknown, which is no Exit and no unknown cell.
    assert!(run.summary.unknown_cells.is_empty());
    // The same Exit on the 10-session low alone does not sell on session 25 (101 > 100).
    let plain = definition("", "s.close < rolling_min(s.low, 10)", None);
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &RISING_LOWS),
        &plain,
        "45000",
        10,
        26,
    );
    assert_eq!(fills(&run).len(), 1, "{:?}", fills(&run));
}

#[test]
fn a_track_is_declared_read_and_checked_like_a_snapshot() {
    // A track reads the market, the position and the snapshots (not the tracks), under an
    // optional condition; the Exit reads it as `position.track.<name>`.
    let ok = definition(
        "snapshot line = rolling_max(s.high, 10)\ntrack floor = max(rolling_min(s.low, 10)) when position.high_since_entry > position.snap.line\ntrack top = min( s.close * 2 )",
        "is_known(position.track.floor) & s.close < position.track.floor | s.close > position.track.top",
        None,
    );
    assert_eq!(diagnostics(&ok), vec![]);
    let unused = definition("track top = max(s.close)", "s.close < 0", None);
    assert_eq!(diagnostics(&unused), vec![(None, "STRATEGY_TRACK_UNUSED")]);
    for (declaration, code) in [
        ("track top = s.close", "STRATEGY_TRACK_DECLARATION"),
        (
            "track top = max(s.close) s.close",
            "STRATEGY_TRACK_DECLARATION",
        ),
        (
            "track top = max(s.close) when",
            "STRATEGY_TRACK_DECLARATION",
        ),
        ("track = max(s.close)", "STRATEGY_TRACK_DECLARATION"),
        ("track top = max(s.close) + 1", "STRATEGY_TRACK_DECLARATION"),
        ("track top = max(s.close < 5)", "STRATEGY_TRACK_TYPE"),
        (
            "track top = max(s.close) when s.close",
            "STRATEGY_TRACK_TYPE",
        ),
    ] {
        let strategy = definition(declaration, "s.close < position.track.top", None);
        assert_eq!(
            diagnostics(&strategy).first().map(|d| d.1),
            Some(code),
            "{declaration}"
        );
    }
    let twice = definition(
        "track top = max(s.close)\ntrack top = min(s.close)",
        "s.close < position.track.top",
        None,
    );
    assert_eq!(
        diagnostics(&twice).first().map(|d| d.1),
        Some("STRATEGY_TRACK_DECLARATION")
    );
    // A track does not read a track.
    let chained = definition(
        "track top = max(s.close)\ntrack twice = max(position.track.top * 2)",
        "s.close < position.track.twice",
        None,
    );
    assert!(
        diagnostics(&chained)
            .iter()
            .any(|d| d.1 == "DSL_UNKNOWN_ASSET_FIELD"),
        "{:?}",
        diagnostics(&chained)
    );
    // The Exit side only, as for the snapshots.
    let in_entry = Definition {
        exit_signal: None,
        exit_threshold: None,
        entry: "clip(position.track.top, 0, 1)".into(),
        ..definition("track top = max(s.close)", "position.track.top > 0", None)
    };
    assert!(
        diagnostics(&in_entry)
            .iter()
            .any(|d| d.1 == "DSL_POSITION_CONTEXT_ROLE")
    );
}

#[test]
fn max_and_min_are_pointwise_and_read_the_position_and_a_track_keeps_the_largest_true_range() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    let expected = vec![
        (d(12), "ENTRY_NEW".into(), "FILLED".into()),
        (d(25), "EXIT_ALL".into(), "FILLED".into()),
    ];
    // The sell line is the larger of the fill price and 8 under the highest high: 106 once
    // the highs have risen, so the close of 101 on session 25 sells (before it, the closes
    // are above it).
    let line = definition(
        "",
        "s.close < max(position.entry_price, position.high_since_entry - 8)",
        None,
    );
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &RISING_LOWS),
        &line,
        "45000",
        10,
        26,
    );
    assert_eq!(orders(&run), expected);
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0), (d(26), -400, 100.5)]);
    // The true range `max(high - low, |high - previous close|)` is a market value; the track
    // keeps its largest since the fill (`max(max(a, b))`: the inner call is the two-operand
    // function, the outer the aggregation). Session 25's range is 12.5, the first of 12 or more.
    let range = definition(
        "track range = max(max(s.high - s.low, abs(s.high - lag(s.close, 1))))",
        "is_known(position.track.range) & position.track.range >= 12",
        None,
    );
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &RISING_LOWS),
        &range,
        "45000",
        10,
        26,
    );
    assert_eq!(orders(&run), expected);
    assert!(run.summary.unknown_cells.is_empty());
    // `min` of a held price and a market value.
    let floor = definition(
        "",
        "s.close > min(position.entry_price * 1.1, s.high)",
        None,
    );
    assert_eq!(diagnostics(&floor), vec![]);
}

#[test]
fn the_ratchet_example_keeps_the_raised_floor() {
    let s = World::new("2024-01-01", "2024-03-29").sessions;
    let d = |k: usize| s[k].to_string();
    // The path of `the_track_never_lowers_a_line_raised_after_a_breakout`: the floor is
    // raised to 102 by session 24, the close of 101 on session 25 sells at the next open.
    let run = run_from(
        ohlc_world((100.0, 102.0, 98.0, 101.0), &RISING_LOWS),
        &example("portfolio_exit_ratchet_floor"),
        "45000",
        10,
        26,
    );
    assert_eq!(
        orders(&run),
        vec![
            (d(12), "ENTRY_NEW".into(), "FILLED".into()),
            (d(25), "EXIT_ALL".into(), "FILLED".into()),
        ]
    );
    assert_eq!(fills(&run), vec![(d(13), 400, 101.0), (d(26), -400, 100.5)]);
    assert!(run.summary.unknown_cells.is_empty());
}

#[test]
fn the_random_entry_example_enters_differently_for_each_seed() {
    let all: serde_json::Value =
        serde_json::from_str(include_str!("../../qrp-cli/src/qql_examples.json")).unwrap();
    let e = all["examples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "portfolio_random_entry_seeds")
        .unwrap();
    let script = e["query"]["strategy"]["definition"]["script"]
        .as_str()
        .unwrap();
    let seeds: Vec<i64> = e["query"]["vary"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    let entries: Vec<Vec<(String, i64, f64)>> = seeds
        .iter()
        .map(|seed| {
            // The seed is written in the entry (the test world binds no parameters), and the
            // threshold is lowered so that the one instrument of the world is bought.
            let written = script
                .replace("$seed:1\n", "")
                .replace("$seed", &seed.to_string())
                .replace("threshold = 0.98", "threshold = 0.8");
            let strategy = qrp_strategy::script::lower(&written).unwrap().definition();
            assert_eq!(diagnostics(&strategy), vec![]);
            let run = run_on(world(&RISING, None), &strategy, "45000", 19);
            fills(&run)
        })
        .collect();
    // As written in the example (`$seed` bound by a grid value), the definition checks.
    for seed in &seeds {
        let as_written = qrp_strategy::script::lower(script).unwrap().definition();
        let checked = Strategy::check(&as_written, &[("seed", qrp_dsl::ParamValue::Int(*seed))]);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    }
    // The same seed is the same run; the seeds do not all buy on the same days.
    assert!(entries.iter().all(|f| !f.is_empty()), "{entries:?}");
    let first_days: std::collections::BTreeSet<&String> = entries.iter().map(|f| &f[0].0).collect();
    assert!(first_days.len() >= 2, "{entries:?}");
}
