//! A staged Exit (`exit1` to `exit4`, strategy.md §4.5): the stages sell in order, once each, a
//! share of the lots of the first BUY, and a run with one stage is what it was.

mod common;

use std::collections::HashMap;

use common::*;
use qrp_engine::{AddBuy, BuyHold, Sizing};
use qrp_strategy::Holding;

/// 100 for four sessions, then 110, 125 and 135 (each held for two sessions), then 135.
fn rising() -> Vec<f64> {
    let mut closes = vec![100.0; 4];
    for close in [110.0, 110.0, 125.0, 125.0, 135.0, 135.0] {
        closes.push(close);
    }
    closes.extend([135.0; 4]);
    closes
}

fn world(closes: &[f64]) -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    for (k, close) in closes.iter().enumerate() {
        w.row(A, k, close - 0.5, *close, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    w
}

/// The script of a three-stage Exit: 5%, 20% and 30% over the fill price.
const SCRIPT: &str = "\
import primary jquants.equity.daily as s
entry(score = linear_score(s.volume, 500, 1000), threshold = 0.5)
exit(s.close < 0)
exit1(s.close > position.entry_price * 1.05, ratio = 0.5)
exit2(s.close > position.entry_price * 1.2, ratio = 0.25)
exit3(s.close > position.entry_price * 1.3)
";

fn run_script(script: &str, add_buy: Option<AddBuy>) -> Run {
    let definition = qrp_strategy::script::lower(script).unwrap().definition();
    let w = world(&rising());
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[12], "2000000");
    request.sizing = Sizing::AtDecision(BuyHold::UpperLimit);
    request.holding = Holding {
        add_buy,
        ..Holding::default()
    };
    run(&view, &definition, &request)
}

#[test]
fn the_stages_sell_in_order_once_each_from_the_lots_of_the_first_buy() {
    let run = run_script(SCRIPT, Some(AddBuy::Forbid));
    let read = run.read();
    let fills = read.fills().unwrap();
    let orders = read.orders().unwrap();
    let reason: HashMap<u64, &str> = orders
        .iter()
        .map(|o| (o.order_id, o.reason.as_str()))
        .collect();
    let bought: i64 = fills
        .iter()
        .filter(|f| f.quantity > 0)
        .map(|f| f.quantity)
        .sum();
    assert_eq!(
        fills.iter().filter(|f| f.quantity > 0).count(),
        1,
        "bought once"
    );
    let units = bought / 100;
    let sells: Vec<_> = fills.iter().filter(|f| f.quantity < 0).collect();
    let reasons: Vec<&str> = sells.iter().map(|f| reason[&f.order_id]).collect();
    assert_eq!(
        reasons,
        ["EXIT_STAGE1", "EXIT_STAGE2", "EXIT_STAGE3"],
        "{sells:?}"
    );
    // 0.5 and 0.25 of the first BUY's lots; the third stage a half again (no ratio), and each
    // leaves at least one lot.
    let want = [units / 2, units / 4, units / 2];
    let mut left = units;
    for (sold, want) in sells.iter().zip(want) {
        let want = want.min(left - 1);
        assert_eq!(-sold.quantity, want * 100, "{sold:?}");
        left -= want;
    }
    // The days: each stage waits for its own price and the stage before it.
    let days: Vec<&str> = sells.iter().map(|f| &f.fill_time[..10]).collect();
    assert!(days.windows(2).all(|d| d[0] < d[1]), "{days:?}");
}

#[test]
fn a_run_with_one_stage_sells_once_as_it_did() {
    let one = SCRIPT
        .replace(
            "exit2(s.close > position.entry_price * 1.2, ratio = 0.25)\n",
            "",
        )
        .replace("exit3(s.close > position.entry_price * 1.3)\n", "");
    let run = run_script(&one, Some(AddBuy::Forbid));
    let read = run.read();
    let sells = read
        .fills()
        .unwrap()
        .into_iter()
        .filter(|f| f.quantity < 0)
        .count();
    assert_eq!(sells, 1, "the first stage only");
}

#[test]
fn the_stages_of_a_run_that_adds_lots_are_the_holdings_too() {
    // Bought again every day, the average fill price follows the close: the stages read the
    // oldest lot's price (`first_entry_price`).
    let script = SCRIPT.replace("position.entry_price", "position.first_entry_price");
    let run = run_script(&script, Some(AddBuy::Lots));
    let read = run.read();
    let fills = read.fills().unwrap();
    let orders = read.orders().unwrap();
    let reason: HashMap<u64, &str> = orders
        .iter()
        .map(|o| (o.order_id, o.reason.as_str()))
        .collect();
    let mut seen: Vec<&str> = Vec::new();
    for fill in fills.iter().filter(|f| f.quantity < 0) {
        let why = reason[&fill.order_id];
        if seen.last() != Some(&why) {
            assert!(!seen.contains(&why), "{why} sold again: {seen:?}");
            seen.push(why);
        }
    }
    assert_eq!(seen, ["EXIT_STAGE1", "EXIT_STAGE2", "EXIT_STAGE3"]);
}
