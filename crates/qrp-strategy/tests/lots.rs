//! A run that adds lots (quantity-engine.md §4.9a): the Exit is judged per lot by the lot's own
//! position, a trade is the holding (from the first BUY to the day nothing is held), and the
//! fills and orders name their lot.

mod common;

use std::collections::HashMap;

use common::*;
use qrp_engine::{AddBuy, BuyHold, Sizing};
use qrp_strategy::{Definition, Holding, Threshold};

/// One instrument whose closes are `closes` (the opens 0.5 below), a volume of 1000 on every
/// session (the Entry is lit every day).
fn world(closes: &[f64]) -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    for (k, close) in closes.iter().enumerate() {
        w.row(A, k, close - 0.5, *close, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    w
}

/// Bought every day the cash allows; sold lot by lot when the close is 5% under the lot's own
/// fill price.
fn stop_loss() -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: Some("s.close < position.entry_price * 0.95".into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: IMPORT.to_owned(),
        filter: None,
        entry: "linear_score(s.volume, 500, 1000)".into(),
        exit: String::new(),
        exit1: None,
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn run_with(w: World, add_buy: Option<AddBuy>, cash: &str, last: usize) -> Run {
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[last], cash);
    request.sizing = Sizing::AtDecision(BuyHold::UpperLimit);
    request.holding = Holding {
        add_buy,
        ..Holding::default()
    };
    run(&view, &stop_loss(), &request)
}

/// 100 for six sessions, then a fall to 90 that stays.
fn falling() -> Vec<f64> {
    let mut closes = vec![100.0; 6];
    closes.extend([90.0; 10]);
    closes
}

#[test]
fn each_lot_is_stopped_by_its_own_price_and_a_lot_bought_after_the_fall_stays() {
    let run = run_with(world(&falling()), Some(AddBuy::Lots), "4000000", 14);
    let read = run.read();
    let fills = read.fills().unwrap();
    let orders = read.orders().unwrap();
    let reason: HashMap<u64, &str> = orders
        .iter()
        .map(|o| (o.order_id, o.reason.as_str()))
        .collect();
    // The buys: lot 0, 1, 2, … in the order bought, each at its own open.
    let buys: Vec<_> = fills.iter().filter(|f| f.quantity > 0).collect();
    assert!(buys.len() >= 6, "{buys:?}");
    for (n, f) in buys.iter().enumerate() {
        assert_eq!(f.lot as usize, n, "{f:?}");
    }
    assert_eq!(reason[&buys[0].order_id], "ENTRY_NEW");
    assert_eq!(reason[&buys[1].order_id], "ENTRY_ADD");
    // A lot's sale is that lot's quantity, at the day's open, and each lot is sold once.
    let sells: Vec<_> = fills.iter().filter(|f| f.quantity < 0).collect();
    assert!(!sells.is_empty());
    let mut sold = std::collections::HashSet::new();
    for s in &sells {
        assert_eq!(reason[&s.order_id], "EXIT_ALL");
        assert!(sold.insert(s.lot), "lot {} sold twice", s.lot);
        let bought = buys.iter().find(|b| b.lot == s.lot).expect("a bought lot");
        assert_eq!(s.quantity, -bought.quantity);
        // The lot fell under 95% of its own price.
        assert!(s.price < bought.price * 0.95 + 1e-9, "{s:?} {bought:?}");
    }
    // The lots bought at 90 or below the fall are over their own stop (89.5 × 0.95): not sold.
    let last_bought_high = buys
        .iter()
        .filter(|b| b.price > 95.0)
        .map(|b| b.lot)
        .max()
        .unwrap();
    assert!(
        buys.iter()
            .filter(|b| b.price < 95.0)
            .all(|b| !sold.contains(&b.lot))
    );
    assert!(sold.iter().all(|lot| *lot <= last_bought_high));
    assert!(sold.contains(&0));
}

#[test]
fn the_merged_position_has_one_average_and_is_stopped_at_once_or_not_at_all() {
    let merge = run_with(world(&falling()), Some(AddBuy::Merge), "4000000", 14);
    let fills = merge.read().fills().unwrap();
    // One position: every sale is the whole of it, with lot 0 only.
    assert!(fills.iter().all(|f| f.lot == 0));
    let lots = run_with(world(&falling()), Some(AddBuy::Lots), "4000000", 14);
    let by_lots = lots.read().fills().unwrap();
    assert!(by_lots.iter().any(|f| f.lot > 0));
    // The same buys before the fall: the first fill is the same in both.
    assert_eq!(fills[0].quantity, by_lots[0].quantity);
    assert_ne!(
        merge.summary.result.final_equity, lots.summary.result.final_equity,
        "per-lot stops are not the average's"
    );
}

#[test]
fn the_trades_of_a_run_that_adds_lots_are_the_holdings() {
    let run = run_with(world(&falling()), Some(AddBuy::Lots), "300000", 14);
    let read = run.read();
    let fills = read.fills().unwrap();
    let sells = fills.iter().filter(|f| f.quantity < 0).count() as u64;
    let trades: u64 = run
        .summary
        .sell_reasons
        .iter()
        .map(|reason| reason.trades)
        .sum();
    // A trade is a holding, from its first BUY to the day nothing is held (as in a run that
    // adds none): the lots sold one by one are the sales of one trade, not a trade each.
    let mut held: HashMap<&str, i64> = HashMap::new();
    let mut closed = 0;
    for fill in &fills {
        let shares = held.entry(&fill.instrument_id).or_default();
        *shares += fill.quantity;
        closed += u64::from(*shares == 0);
    }
    assert_eq!(trades, closed);
    assert!(sells > closed, "{sells} sales close {closed} trades");
}

/// Bought every day; the Exit never holds; the holding's first stage sells half of the lots of
/// the first BUY once, 5% over the holding's average fill price.
fn staged() -> Definition {
    Definition {
        exit: "s.close < 0".into(),
        exit1: Some("s.close > position.entry_price * 1.05".into()),
        ..stop_loss()
    }
}

#[test]
fn the_first_stage_is_the_holdings_and_sells_half_of_the_first_buy_once_from_the_oldest_lot() {
    let mut closes = vec![100.0; 4];
    closes.extend([110.0; 10]);
    let w = world(&closes);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[12], "2000000");
    request.sizing = Sizing::AtDecision(BuyHold::UpperLimit);
    request.holding = Holding {
        add_buy: Some(AddBuy::Lots),
        ..Holding::default()
    };
    let run = run(&view, &staged(), &request);
    let read = run.read();
    let fills = read.fills().unwrap();
    let orders = read.orders().unwrap();
    let reason: HashMap<u64, &str> = orders
        .iter()
        .map(|o| (o.order_id, o.reason.as_str()))
        .collect();
    let sells: Vec<_> = fills.iter().filter(|f| f.quantity < 0).collect();
    // The stage is the holding's: sold once, whatever the lots added since, and from the oldest
    // lot (the first BUY's), which gives half of what it bought, in lots of 100 shares.
    assert_eq!(sells.len(), 1, "{sells:?}");
    let sold = sells[0];
    assert_eq!(reason[&sold.order_id], "EXIT_STAGE1");
    assert_eq!(sold.lot, 0);
    let first = fills
        .iter()
        .find(|f| f.quantity > 0 && f.lot == 0)
        .expect("the first BUY");
    assert_eq!(-sold.quantity, (first.quantity / 100 / 2) * 100, "{sold:?}");
    assert!(
        fills.iter().filter(|f| f.quantity > 0).count() >= 3,
        "lots were added"
    );
}

/// A lot from the fills: paid, brought in, shares held, first and last day.
type Lot = (f64, f64, i64, qrp_data::Date, qrp_data::Date);

#[test]
fn the_trades_are_added_up_as_the_fills_say() {
    let run = run_with(world(&falling()), Some(AddBuy::Lots), "300000", 14);
    let read = run.read();
    let fills = read.fills().unwrap();
    // Per holding (a trade: from the first BUY to the day nothing is held), from the fills
    // alone: what the BUYs cost, what the SELLs brought (both after costs and tax), the
    // shares held and the first and last day.
    let mut now: HashMap<String, usize> = HashMap::new();
    let mut lots: Vec<Lot> = Vec::new();
    for fill in &fills {
        let day = qrp_data::Date::parse(&fill.fill_time[..10]).unwrap();
        let open = match now.get(&fill.instrument_id) {
            Some(&at) if lots[at].2 != 0 => at,
            _ => {
                lots.push((0.0, 0.0, 0, day, day));
                now.insert(fill.instrument_id.clone(), lots.len() - 1);
                lots.len() - 1
            }
        };
        let lot = &mut lots[open];
        let value = fill.price * fill.quantity.unsigned_abs() as f64;
        if fill.quantity > 0 {
            lot.0 += value + fill.cost;
        } else {
            lot.1 += value - fill.cost;
        }
        lot.2 += fill.quantity;
        lot.4 = day;
    }
    let closed: Vec<_> = lots.iter().filter(|l| l.2 == 0).collect();
    let totals = run.summary.trades.clone().expect("a run has its trades");
    assert!(!closed.is_empty());
    assert_eq!(totals.closed, closed.len() as u64);
    assert_eq!(totals.open, (lots.len() - closed.len()) as u64);
    let pnl: f64 = closed.iter().map(|l| l.1 - l.0).sum();
    assert!((totals.pnl_sum - pnl).abs() < 1e-6, "{totals:?} {pnl}");
    assert_eq!(
        totals.wins,
        closed.iter().filter(|l| l.1 - l.0 > 0.0).count() as u64
    );
    assert_eq!(
        totals.losses,
        closed.iter().filter(|l| l.1 - l.0 < 0.0).count() as u64
    );
    assert_eq!(
        totals.wins + totals.losses,
        totals.closed,
        "no flat trade here"
    );
    let days: i32 = closed.iter().map(|l| l.4.0 - l.3.0).sum();
    assert_eq!(totals.holding_days_sum, days as u64);
    // The averages are the sums over the counts; no winner means no payoff ratio.
    assert!((totals.average_pnl.unwrap() - pnl / closed.len() as f64).abs() < 1e-6);
    assert_eq!(totals.wins, 0, "a fall loses every trade closed");
    assert_eq!(totals.average_win, None);
    assert_eq!(totals.payoff_ratio, None);
    assert!(totals.average_loss.unwrap() < 0.0);
    assert_eq!(totals.average_days, Some(days as f64 / closed.len() as f64));
}

/// The SELL waiting for the next open, when several lots are stopped on the same day, is told
/// with the shares of all the lots it sells (the engine fills one order per lot), not with the
/// first lot's.
#[test]
fn the_sell_waiting_for_the_open_is_told_with_the_shares_of_all_its_lots() {
    // The run ends on the first day at 90: the lots bought at 100 are stopped at its close
    // (the lot bought at that day's open, under 90, is not).
    let run = run_with(world(&falling()), Some(AddBuy::Lots), "4000000", 6);
    let fills = run.read().fills().unwrap();
    let stopped: Vec<u64> = fills
        .iter()
        .filter(|f| f.quantity > 0 && 90.0 < f.price * 0.95)
        .map(|f| f.quantity.unsigned_abs())
        .collect();
    assert!(stopped.len() >= 2, "{stopped:?}");
    let sells: Vec<_> = run
        .summary
        .open_orders
        .iter()
        .filter(|o| o.direction == "SELL")
        .collect();
    assert_eq!(sells.len(), 1, "{:?}", run.summary.open_orders);
    assert_eq!(
        sells[0].estimated_quantity,
        Some(stopped.iter().sum::<u64>())
    );
}
