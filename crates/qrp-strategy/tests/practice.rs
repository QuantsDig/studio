//! The practice (docs/spec/practice.md): a person chooses among the purchase candidates,
//! and the engine does the rest.

mod common;

use std::ops::ControlFlow;

use common::*;
use qrp_data::Date;
use qrp_engine::{BuyHold, Sizing};
use qrp_strategy::practice::{DECISION_PENDING, Decisions, Pick, Question, Step, practice_step};
use qrp_strategy::{Definition, PreviewRequest, Summary};

/// Three instruments at a close of 100 (the opens 0.5 below) over January: on the first
/// session the volumes rank A, B, C; after that every volume is 1000 (so ties go by code).
fn world() -> World {
    world_with_a_at(100.0)
}

/// The same with A's close.
fn world_with_a_at(a_close: f64) -> World {
    let mut w = World::new("2024-01-01", "2024-01-31");
    for (code, first) in [(A, 3000.0), (B, 2000.0), (C, 1000.0)] {
        let close = if code == A { a_close } else { 100.0 };
        for k in 0..w.sessions.len() {
            let volume = if k == 0 { first } else { 1000.0 };
            w.row(code, k, close - 0.5, close, Some(volume), Some(1.0));
        }
        w.classify(code);
    }
    w
}

const A: &str = "13010";
const B: &str = "13020";
const C: &str = "13030";

fn strategy() -> Definition {
    definition("linear_score(s.volume, 0, 3000)", "s.close < 0", 0.2)
}

/// `req` with the run's holding limit.
fn slots(mut req: PreviewRequest, max_positions: Option<u32>) -> PreviewRequest {
    req.holding.max_positions = max_positions;
    req
}

/// What a person who passes over `passes` and buys the rest, up to the free slots, answers.
fn answer(question: &Question, passes: &[&str]) -> Vec<(String, Pick)> {
    let mut bought = 0;
    let mut out = Vec::new();
    for c in &question.candidates {
        if question.free_slots.is_some_and(|free| bought >= free) {
            break;
        }
        if passes.contains(&c.instrument_id.as_str()) {
            out.push((c.instrument_id.clone(), Pick::Pass));
        } else {
            bought += 1;
            out.push((c.instrument_id.clone(), Pick::Buy));
        }
    }
    out
}

/// Plays the practice to its end: each question is answered by `policy`.
fn play(
    view: &qrp_data::View,
    definition: &Definition,
    request: &PreviewRequest,
    mut decisions: Decisions,
    policy: impl Fn(&Question) -> Vec<(String, Pick)>,
) -> (Summary, Decisions, tempfile::TempDir) {
    for _ in 0..100 {
        let area = tempfile::tempdir().unwrap();
        let run = practice_step(
            view,
            definition,
            &[],
            request,
            &decisions,
            area.path(),
            |_| ControlFlow::Continue(()),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        match run.step {
            Step::Finished(summary) => return (*summary, decisions, area),
            Step::Question(question) => {
                decisions.days.insert(question.decision, policy(&question));
            }
        }
    }
    panic!("the practice did not finish");
}

fn fills(summary: &Summary, area: &tempfile::TempDir) -> Vec<(String, i64)> {
    let _ = summary;
    qrp_strategy::PreviewArea::open(area.path())
        .unwrap()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.instrument_id, f.quantity))
        .collect()
}

#[test]
fn buying_every_candidate_is_the_preview() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    for sizing in [Sizing::AtOpen, Sizing::AtDecision(BuyHold::UpperLimit)] {
        for max_positions in [None, Some(2)] {
            let mut req = slots(request(s[0], s[10], "100000"), max_positions);
            req.sizing = sizing;
            let definition = strategy();
            let plain = run(&view, &definition, &req);
            let (summary, _, area) = play(&view, &definition, &req, Decisions::default(), |q| {
                answer(q, &[])
            });
            assert_eq!(
                fills(&summary, &area),
                fills(&plain.summary, &plain.area),
                "{sizing:?} {max_positions:?}"
            );
            assert_eq!(summary.result, plain.summary.result);
            assert_eq!(summary.counts, plain.summary.counts);
        }
    }
}

#[test]
fn a_passed_candidate_gives_its_slot_to_the_next_in_the_order() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = slots(request(s[0], s[5], "100000"), Some(2));
    let definition = strategy();
    // Without the person: A and B, and C waits for a slot.
    let plain = run(&view, &definition, &req);
    assert_eq!(
        fills(&plain.summary, &plain.area),
        vec![("JP_1301".into(), 500), ("JP_1302".into(), 500)]
    );
    let (summary, decisions, area) = play(&view, &definition, &req, Decisions::default(), |q| {
        answer(q, &["JP_1301"])
    });
    // The person passes over A on every day it is a candidate: B and C share the cash.
    assert_eq!(
        fills(&summary, &area),
        vec![("JP_1302".into(), 500), ("JP_1303".into(), 500)]
    );
    assert_eq!(decisions.days[&s[0]][0], ("JP_1301".to_owned(), Pick::Pass));
    let outcomes = &summary.decisions.outcomes;
    assert_eq!(outcomes["HUMAN_PASSED"], 1);
    assert_eq!(summary.decisions.buys.signals, 2);
    assert_eq!(summary.decisions.buys.filled, 2);
}

#[test]
fn a_day_with_no_free_slot_is_not_asked() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = slots(request(s[0], s[10], "100000"), Some(1));
    let definition = strategy();
    let asked = std::cell::RefCell::new(Vec::new());
    let (summary, decisions, area) = play(&view, &definition, &req, Decisions::default(), |q| {
        asked.borrow_mut().push((q.decision, q.free_slots));
        answer(q, &[])
    });
    // The first day has the one slot; once A is held the other days have candidates (B, C)
    // but no slot, and the practice goes on through them without a question.
    assert_eq!(asked.into_inner(), vec![(s[0], Some(1))]);
    assert_eq!(decisions.days.len(), 1);
    assert_eq!(fills(&summary, &area), vec![("JP_1301".into(), 1000)]);
    // The Preview of the person who buys the first of each day is the same.
    let plain = run(&view, &definition, &req);
    assert_eq!(fills(&summary, &area), fills(&plain.summary, &plain.area));
    assert_eq!(summary.result, plain.summary.result);
}

#[test]
fn the_run_stops_at_the_first_undecided_day_with_what_the_person_is_asked() {
    // A's lot is 60,000 of the 100,000: what it leaves buys again on day 1.
    let w = world_with_a_at(600.0);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = slots(request(s[0], s[5], "100000"), Some(2));
    let definition = strategy();
    let area = tempfile::tempdir().unwrap();
    let mut seen = 0;
    let run = practice_step(
        &view,
        &definition,
        &[],
        &req,
        &Decisions::default(),
        area.path(),
        |_| {
            seen += 1;
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    // Nothing is decided before the first day: no day completed.
    assert_eq!(seen, 0);
    let Step::Question(q) = run.step else {
        panic!("a question")
    };
    assert_eq!(q.decision, s[0]);
    assert_eq!(q.free_slots, Some(2));
    assert_eq!(q.holdings, 0);
    assert_eq!(q.cash.to_string(), "100000");
    let order: Vec<(&str, u32)> = q
        .candidates
        .iter()
        .map(|c| (c.instrument_id.as_str(), c.rank))
        .collect();
    assert_eq!(order, [("JP_1301", 1), ("JP_1302", 2), ("JP_1303", 3)]);
    // One lot of 100 shares at 600 yen.
    assert_eq!(q.candidates[0].lot_cost.unwrap().to_string(), "60000");
    // Decide day 0 by buying only A: the next question is on day 1, where A is held and B
    // and C (passed over) are candidates again for the one free slot; the day before ran.
    let mut decisions = Decisions::default();
    decisions
        .days
        .insert(s[0], answer(&q, &["JP_1302", "JP_1303"]));
    let mut seen = 0;
    let area = tempfile::tempdir().unwrap();
    let run = practice_step(
        &view,
        &definition,
        &[],
        &req,
        &decisions,
        area.path(),
        |_| {
            seen += 1;
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    let q = match run.step {
        Step::Question(q) => q,
        Step::Finished(sm) => panic!("day 1 is undecided {:?}", sm.decisions.outcomes),
    };
    assert_eq!(q.decision, s[1]);
    assert_eq!(seen, 1);
    assert_eq!(q.holdings, 1);
    assert_eq!(q.free_slots, Some(1));
    let ids: Vec<&str> = q
        .candidates
        .iter()
        .map(|c| c.instrument_id.as_str())
        .collect();
    assert_eq!(ids, ["JP_1302", "JP_1303"]);
}

#[test]
fn standing_aside_asks_nothing_and_buys_nothing() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = slots(request(s[0], s[5], "100000"), Some(2));
    let decisions = Decisions {
        days: Default::default(),
        stand_aside: vec![(s[0], Date(s[5].0 + 100))],
    };
    let (summary, _, area) = play(&view, &strategy(), &req, decisions, |_| panic!("not asked"));
    assert!(fills(&summary, &area).is_empty());
    let outcomes = &summary.decisions.outcomes;
    assert_eq!(outcomes["HUMAN_UNASKED"], 3 * 6);
    assert!(!outcomes.contains_key("HUMAN_PASSED"));
    assert_eq!(summary.decisions.buys.signals, 0);
}

#[test]
fn a_choice_that_matches_no_candidate_is_reported() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = slots(request(s[0], s[1], "100000"), Some(2));
    let definition = strategy();
    let mut decisions = Decisions::default();
    decisions.days.insert(
        s[0],
        vec![("JP_1301".into(), Pick::Buy), ("JP_9999".into(), Pick::Buy)],
    );
    let area = tempfile::tempdir().unwrap();
    let run = practice_step(
        &view,
        &definition,
        &[],
        &req,
        &decisions,
        area.path(),
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    assert_eq!(run.unmatched.len(), 1);
    assert_eq!(run.unmatched[0].instrument_id, "JP_9999");
    assert_eq!(run.unmatched[0].day, s[0]);
}

#[test]
fn the_pending_stop_is_the_engines_code() {
    assert_eq!(DECISION_PENDING, "PRACTICE_DECISION_PENDING");
}
