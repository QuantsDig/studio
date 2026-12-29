//! The holding limit of a run (strategy.md §2.1, quantity-engine.md §4.8): the new
//! BUYs up to the free slots in purchase order, the cash split evenly over them, no adds,
//! and the checks of the setting.

mod common;

use common::*;
use qrp_data::Date;
use qrp_engine::{AddBuy, Allocation};
use qrp_strategy::{Definition, Holding, PreviewRequest};

const C: &str = "13030";

/// Three instruments at a close of 100 (the opens 0.5 below) over January: on the first
/// session the volumes rank A, B, C; after that every volume is 1000.
fn world() -> World {
    world_at([100.0, 100.0, 100.0])
}

/// The same with A's, B's and C's closes.
fn world_at(closes: [f64; 3]) -> World {
    let mut w = World::new("2024-01-01", "2024-01-31");
    for ((code, first), close) in [(A, 3000.0), (B, 2000.0), (C, 1000.0)]
        .into_iter()
        .zip(closes)
    {
        for k in 0..w.sessions.len() {
            let volume = if k == 0 { first } else { 1000.0 };
            w.row(code, k, close - 0.5, close, Some(volume), Some(1.0));
        }
        w.classify(code);
    }
    w
}

fn strategy() -> Definition {
    Definition {
        exit_signal: None,
        exit_threshold: None,
        ..definition("linear_score(s.volume, 0, 3000)", "s.close < 0", 0.2)
    }
}

/// `req` with the run's holding limit.
fn slots(mut req: PreviewRequest, max_positions: Option<u32>) -> PreviewRequest {
    req.holding.max_positions = max_positions;
    req
}

fn fills(run: &Run) -> Vec<(String, i64)> {
    run.read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.instrument_id, f.quantity))
        .collect()
}

#[test]
fn the_top_buys_up_to_the_slots_share_the_cash_and_held_ones_are_not_added_to() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = request(s[0], s[5], "100000");
    // Two slots: A and B (the highest scores) share the cash, 5 lots each of 9,950; C waits.
    let run = run(&view, &strategy(), &slots(req.clone(), Some(2)));
    assert_eq!(
        fills(&run),
        vec![("JP_1301".into(), 500), ("JP_1302".into(), 500)]
    );
    // Day 0: C has no slot; the 500 yen left buys no lot after that.
    let decisions = &run.summary.decisions;
    assert_eq!(decisions.outcomes["POSITION_LIMIT_REACHED"], 1);
    assert_eq!(decisions.buys.signals, 2);
    assert_eq!(decisions.buys.filled, 2);
    // Without the setting the first BUY takes the cash and later days add to holdings.
    let unlimited = fills(&common::run(&view, &strategy(), &req));
    assert_eq!(unlimited[0], ("JP_1301".into(), 1000));
}

#[test]
fn a_candidate_beyond_the_share_gives_its_slot_to_the_next() {
    // A's lot at its close (60,000) is beyond half of 100,000: B and C take the two slots.
    let w = world_at([600.0, 100.0, 100.0]);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = common::run(
        &view,
        &strategy(),
        &slots(request(s[0], s[2], "100000"), Some(2)),
    );
    assert_eq!(
        fills(&run),
        vec![("JP_1302".into(), 500), ("JP_1303".into(), 500)]
    );
    let first = run
        .read()
        .decisions_page(
            &qrp_strategy::Filter {
                to: Some(s[0].to_string()),
                ..qrp_strategy::Filter::default()
            },
            0,
        )
        .unwrap()
        .rows;
    let outcomes: Vec<&str> = first.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        ["ALLOCATION_SHARE_INSUFFICIENT", "CANDIDATE", "CANDIDATE"]
    );
}

#[test]
fn the_setting_is_checked() {
    let rule = Holding {
        max_positions: Some(3),
        ..Holding::default()
    };
    let base = Allocation::default();
    assert_eq!(rule.apply(base).unwrap().max_positions, Some(3));
    assert_eq!(Holding::default().apply(base).unwrap(), base);
    let zero = Holding {
        max_positions: Some(0),
        ..Holding::default()
    };
    assert_eq!(zero.apply(base).unwrap_err().code, "STRATEGY_MAX_POSITIONS");
    // A holding rule holds no limit: the two are not given together, and nothing is dropped
    // silently.
    for with in [
        Holding {
            add_buy: Some(AddBuy::Merge),
            ..rule
        },
        Holding {
            reserve_ratio: Some(0.2),
            ..rule
        },
    ] {
        assert_eq!(
            with.apply(base).unwrap_err().code,
            "RUN_MAX_POSITIONS_WITH_HOLDING_RULE"
        );
    }
    // The rule alone holds no limit.
    let merge = Holding {
        add_buy: Some(AddBuy::Merge),
        ..Holding::default()
    };
    assert_eq!(merge.apply(base).unwrap().max_positions, None);
}

/// `req` sized at the decision (the rule of the Service), with the run's spend per instrument and
/// holding limit.
fn budgeted(
    mut req: PreviewRequest,
    position_budget: Option<u64>,
    max_positions: Option<u32>,
) -> PreviewRequest {
    req.sizing = qrp_engine::Sizing::AtDecision(qrp_engine::BuyHold::UpperLimit);
    req.holding.position_budget = position_budget;
    req.holding.max_positions = max_positions;
    req
}

fn outcomes_of_day_0(run: &Run, day: Date) -> Vec<&'static str> {
    run.read()
        .decisions_page(
            &qrp_strategy::Filter {
                to: Some(day.to_string()),
                ..qrp_strategy::Filter::default()
            },
            0,
        )
        .unwrap()
        .rows
        .iter()
        .map(|r| r.outcome)
        .collect()
}

#[test]
fn a_budget_alone_caps_each_buy_and_leaves_the_rest_of_the_cash() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = request(s[0], s[5], "100000");
    // A lot (100 shares) holds 15,000 at the upper limit of a close of 100 (a limit of 50).
    // Without a budget the first BUY takes the cash: 6 lots.
    let none = common::run(&view, &strategy(), &budgeted(req.clone(), None, None));
    assert_eq!(fills(&none)[0], ("JP_1301".into(), 600));
    // A budget of 30,000 buys 2 lots of each of the three; no count limit, and a held
    // instrument is not bought again.
    let run = common::run(
        &view,
        &strategy(),
        &budgeted(req.clone(), Some(30_000), None),
    );
    assert_eq!(
        fills(&run),
        vec![
            ("JP_1301".into(), 200),
            ("JP_1302".into(), 200),
            ("JP_1303".into(), 200)
        ]
    );
    // The cash is not spread over the rest: nothing more is bought.
    assert_eq!(run.summary.decisions.buys.filled, 3);
}

#[test]
fn a_candidate_beyond_the_budget_is_passed_over_and_the_cash_limits_the_rest() {
    // A's lot is beyond 30,000 (a close of 600); B and C buy within it.
    let w = world_at([600.0, 100.0, 100.0]);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = budgeted(request(s[0], s[2], "100000"), Some(30_000), None);
    let run = common::run(&view, &strategy(), &req);
    assert_eq!(
        fills(&run),
        vec![("JP_1302".into(), 200), ("JP_1303".into(), 200)]
    );
    assert_eq!(
        outcomes_of_day_0(&run, s[0]),
        ["ALLOCATION_SHARE_INSUFFICIENT", "CANDIDATE", "CANDIDATE"]
    );
    // A budget of one lot's hold buys exactly one lot.
    let one = common::run(
        &view,
        &strategy(),
        &budgeted(request(s[0], s[2], "100000"), Some(15_000), None),
    );
    assert_eq!(
        fills(&one),
        vec![("JP_1302".into(), 100), ("JP_1303".into(), 100)]
    );
}

#[test]
fn a_budget_with_slots_takes_the_smaller_of_the_share_and_the_budget() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = request(s[0], s[5], "100000");
    // Two slots alone: the cash is split evenly, 3 lots each (the share is 50,000).
    let slots_only = common::run(&view, &strategy(), &budgeted(req.clone(), None, Some(2)));
    assert_eq!(
        fills(&slots_only),
        vec![("JP_1301".into(), 300), ("JP_1302".into(), 300)]
    );
    // With a budget of 30,000 each BUY stops at 2 lots, and C waits for a slot.
    let both = common::run(
        &view,
        &strategy(),
        &budgeted(req.clone(), Some(30_000), Some(2)),
    );
    assert_eq!(
        fills(&both),
        vec![("JP_1301".into(), 200), ("JP_1302".into(), 200)]
    );
    assert_eq!(
        outcomes_of_day_0(&both, s[0]),
        ["CANDIDATE", "CANDIDATE", "POSITION_LIMIT_REACHED"]
    );
}

#[test]
fn a_budget_above_the_share_still_caps_the_rounds_of_the_cash_left() {
    // A and B hold 15,000 a lot, C 30,000 (a close of 200). Three slots over 200,000: the share is
    // 66,666, so A and B buy 4 lots and C 2 (60,000 each), and the 20,000 left buys one more lot
    // for A (quantity-engine.md §4.8: the cash split evenly, then one more lot each in order).
    let w = world_at([100.0, 100.0, 200.0]);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = request(s[0], s[2], "200000");
    let slots_only = common::run(&view, &strategy(), &budgeted(req.clone(), None, Some(3)));
    assert_eq!(
        fills(&slots_only),
        vec![
            ("JP_1301".into(), 500),
            ("JP_1302".into(), 400),
            ("JP_1303".into(), 200)
        ]
    );
    // A budget of 70,000 is above the share, so no BUY is passed over or cut back to it, but A's
    // extra lot would take it to 75,000: the rounds stop at the budget (4 lots), and the cash stays.
    let budget = common::run(&view, &strategy(), &budgeted(req, Some(70_000), Some(3)));
    assert_eq!(
        fills(&budget),
        vec![
            ("JP_1301".into(), 400),
            ("JP_1302".into(), 400),
            ("JP_1303".into(), 200)
        ]
    );
}

#[test]
fn the_budget_is_checked_and_not_given_with_a_holding_rule() {
    let base = Allocation::default();
    let budget = Holding {
        position_budget: Some(500_000),
        ..Holding::default()
    };
    assert_eq!(budget.apply(base).unwrap().position_budget, Some(500_000));
    assert_eq!(
        Holding::default().apply(base).unwrap().position_budget,
        None
    );
    let zero = Holding {
        position_budget: Some(0),
        ..Holding::default()
    };
    assert_eq!(
        zero.apply(base).unwrap_err().code,
        "STRATEGY_POSITION_BUDGET"
    );
    for with in [
        Holding {
            add_buy: Some(AddBuy::Merge),
            ..budget
        },
        Holding {
            reserve_ratio: Some(0.2),
            ..budget
        },
    ] {
        assert_eq!(
            with.apply(base).unwrap_err().code,
            "RUN_POSITION_BUDGET_WITH_HOLDING_RULE"
        );
    }
}

#[test]
fn a_budget_is_sized_at_the_decision_only() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[2], "100000");
    req.holding.position_budget = Some(30_000);
    // The test-only sizing at the open does not support it, and says so.
    let error = common::try_run(&view, &strategy(), &req)
        .err()
        .map(|e| e.code);
    assert_eq!(error, Some("ORDER_HOLDING_RULE_UNSUPPORTED"));
}
