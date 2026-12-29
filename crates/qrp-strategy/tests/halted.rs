//! A day whose decision submits no BUY (`preview_halted`) and an operation's advance past a
//! stop of a decision: the run goes on, a held instrument is sold as on any other day, the
//! day is the run's input from then on (a daily run and a run of the whole period agree bit
//! for bit), the Preview itself and the stops of anything else stay stops.
//!
//! The decision failures are injected ([`fail_decision_on`] holds for the whole process), so
//! the tests take turns.

mod common;

use std::ops::ControlFlow;
use std::sync::{Mutex, MutexGuard};

use common::*;
use qrp_data::{Date, View};
use qrp_strategy::{
    AccountKind, OperationAccount, OperationDefinition, OperationStore, PreviewArea,
    PreviewRequest, SettingsRecord, StrategyStore, advance_operation, fail_decision_on, next_check,
    operation_notice, operation_notices, preview, preview_halted,
};
use serde_json::Map;

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const EXIT: &str = "s.volume > 5000";

static TURN: Mutex<()> = Mutex::new(());

/// Holds the turn, and takes the injected failure away when dropped.
struct Turn(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Turn {
    fn drop(&mut self) {
        fail_decision_on(None);
    }
}

fn turn() -> Turn {
    Turn(TURN.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A and B on sessions `0..=last`: both are candidates every day (volume 1000). A's volume is
/// above 5000 on session 3, which sells it (decided on 3, filled at the open of 4).
fn world(last: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=last {
        let volume = if k == 3 { 9000.0 } else { 1000.0 };
        w.row(
            A,
            k,
            1000.0,
            1000.0 + k as f64 * 10.0,
            Some(volume),
            Some(1.0),
        );
        w.row(B, k, 500.0, 500.0 + k as f64 * 5.0, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    w.classify(B);
    w
}

fn sessions() -> Vec<Date> {
    world(0).sessions
}

fn buys_decided_on(area: &PreviewArea, day: Date) -> usize {
    let at = qrp_engine::Moment::decision(day).to_string();
    area.orders()
        .unwrap()
        .iter()
        .filter(|o| o.decision_time == at && o.direction == "BUY")
        .count()
}

#[test]
fn a_halted_day_submits_no_buy_and_a_held_instrument_is_still_sold() {
    let _turn = turn();
    let s = sessions();
    let (_data, view) = world(5).open();
    let def = definition(ENTRY, EXIT, 0.5);
    let r = request(s[0], s[5], "400000");
    let plain = run(&view, &def, &r);
    let plain = plain.read();
    assert!(
        buys_decided_on(&plain, s[4]) > 0,
        "a BUY is decided on session 4"
    );

    // Halting the days 3 and 4: the BUY decided on 4 is gone, the SELL of A decided on 3
    // (its Exit holds) is not, and the days on which nothing is halted decide as before.
    let area = tempfile::tempdir().unwrap();
    let halted = [s[3], s[4]];
    let summary = preview_halted(&view, &def, &[], &r, &halted, area.path(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    let kept = PreviewArea::open(area.path()).unwrap();
    for d in halted {
        assert_eq!(buys_decided_on(&kept, d), 0, "no BUY decided on {d}");
    }
    let sold = kept
        .orders()
        .unwrap()
        .into_iter()
        .filter(|o| o.reason == "EXIT_ALL" && o.instrument_id.ends_with("1301"))
        .count();
    assert_eq!(sold, 1, "A is sold as on any day");
    assert!(summary.decisions.outcomes.contains_key("BUYS_HALTED"));
    // Without halted days it is the Preview itself.
    let none = tempfile::tempdir().unwrap();
    let again = preview_halted(&view, &def, &[], &r, &[], none.path(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(again, plain_summary(&view, &def, &r));
    let _ = plain;
}

fn plain_summary(
    view: &View,
    def: &qrp_strategy::Definition,
    r: &qrp_strategy::PreviewRequest,
) -> qrp_strategy::Summary {
    run(view, def, r).summary
}

#[test]
fn a_stopped_decision_stops_the_preview_and_a_halted_day_passes_it() {
    let _turn = turn();
    let s = sessions();
    let (_data, view) = world(5).open();
    let def = definition(ENTRY, EXIT, 0.5);
    let r = request(s[0], s[5], "400000");
    fail_decision_on(Some(s[2]));
    let area = tempfile::tempdir().unwrap();
    let error = preview(&view, &def, &[], &r, area.path(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap_err();
    assert_eq!(error.code, "TEST_INJECTED_DECISION_FAILURE");
    assert_eq!((error.session, error.in_decision), (Some(s[2]), true));
    let passed = preview_halted(&view, &def, &[], &r, &[s[2]], area.path(), |_| {
        ControlFlow::Continue(())
    });
    assert!(passed.is_ok());
}

struct Home {
    root: tempfile::TempDir,
    operation_id: String,
}

fn home() -> Home {
    let root = tempfile::tempdir().unwrap();
    let saved = StrategyStore::new(root.path())
        .save(
            None,
            "出来高で売買",
            &qrp_strategy::script::lift(&definition(ENTRY, EXIT, 0.5)),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let created = OperationStore::new(root.path())
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: "2024-06-03".into(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "400000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SettingsRecord {
                target_gross_budget_jpy: 10_000_000,
                minimum_purchasable_lots: 1,
                withholding_tax: false,
                budget_follows_cash: false,
                max_positions: None,
                add_buy: None,
                reserve_ratio: None,
                position_budget: None,
                account_spec: None,
            },
            budget_jpy: "400000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    Home {
        root,
        operation_id: created.operation_id,
    }
}

#[test]
fn an_operation_goes_past_a_stopped_decision_and_the_whole_period_agrees_with_the_days() {
    let _turn = turn();
    let s = sessions();
    let h = home();
    let store = OperationStore::new(h.root.path());
    let id = h.operation_id.as_str();
    // Day by day: the data grows by one session at a time; the decision of session 3 stops.
    fail_decision_on(Some(s[3]));
    let mut degraded = Vec::new();
    for last in 1..=5 {
        let (_data, view) = world(last).open();
        let now = format!("2024-06-{:02}T10:00:00Z", 3 + last);
        let advance = advance_operation(&view, h.root.path(), id, "build-1", &now).unwrap();
        assert_eq!(advance.outcome, "RECORDED");
        degraded.extend(advance.degraded);
    }
    assert_eq!(degraded, vec![s[3]]);
    let recorded = store.degraded_days(id).unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].day, s[3].to_string());
    assert_eq!(recorded[0].code, "TEST_INJECTED_DECISION_FAILURE");
    let status = store.status(id).unwrap().unwrap();
    assert_eq!((status.state.as_str(), status.error), ("ok", None));
    assert_eq!(status.last_success_day, Some(s[5].to_string()));

    // The notice tells the degraded day and no stop.
    let notice = operation_notice(&store, id).unwrap().unwrap();
    assert!(notice.stop.is_none());
    assert_eq!(notice.degraded.len(), 1);
    assert_eq!(notice.degraded[0].day, s[3].to_string());
    assert_eq!(operation_notices(&store).unwrap().len(), 1);

    // The journal line of the degraded day holds no BUY order for the next open, and A (whose
    // Exit holds on that day) is sold.
    let journal = store.journal(id).unwrap();
    let line = journal.iter().find(|e| e.day == s[3].to_string()).unwrap();
    assert!(line.next_orders.iter().all(|o| o.direction != "BUY"));
    assert!(line.next_orders.iter().any(|o| o.direction == "SELL"));

    // The whole period in one run, given the recorded days, is the area the days left.
    let (_data, view) = world(5).open();
    let def = definition(ENTRY, EXIT, 0.5);
    // The operation's own conditions: the lots are decided at D, as Paper and operations do.
    let r = PreviewRequest {
        holding: Default::default(),
        sizing: qrp_strategy::providers::TACHIBANA,
        ..request(s[0], s[5], "400000")
    };
    let whole = tempfile::tempdir().unwrap();
    let summary = preview_halted(&view, &def, &[], &r, &[s[3]], whole.path(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    let kept = PreviewArea::open(&store.area(id)).unwrap();
    let all = PreviewArea::open(whole.path()).unwrap();
    assert_eq!(kept.summary().unwrap(), all.summary().unwrap());
    let _ = summary;
    assert_eq!(kept.equity_curve().unwrap(), all.equity_curve().unwrap());
    assert_eq!(kept.orders().unwrap(), all.orders().unwrap());
    assert_eq!(kept.fills().unwrap(), all.fills().unwrap());
    // And the record is reproduced by the run that has the days: nothing is restated.
    assert!(store.restated_now(id).is_none());
}

#[test]
fn a_day_already_recorded_or_a_stop_elsewhere_stays_a_stop_and_is_written_down() {
    let _turn = turn();
    let s = sessions();
    let h = home();
    let store = OperationStore::new(h.root.path());
    let id = h.operation_id.as_str();
    let (_data, view) = world(2).open();
    advance_operation(&view, h.root.path(), id, "build-1", "2024-06-05T10:00:00Z").unwrap();
    // The decision of the recorded session 2 now stops, and the advance to 4 meets it: a day
    // already recorded is not turned into another one.
    fail_decision_on(Some(s[2]));
    let (_data, view) = world(4).open();
    let error =
        advance_operation(&view, h.root.path(), id, "build-2", "2024-06-07T10:00:00Z").unwrap_err();
    assert_eq!(error.code, "TEST_INJECTED_DECISION_FAILURE");
    assert!(store.degraded_days(id).unwrap().is_empty());
    let status = store.status(id).unwrap().unwrap();
    assert_eq!(status.state, "stopped");
    let stop = status.error.unwrap();
    assert_eq!(stop.code, "TEST_INJECTED_DECISION_FAILURE");
    assert_eq!(stop.session, Some(s[2].to_string()));
    assert!(stop.in_decision);
    assert_eq!(status.last_success_day, Some(s[2].to_string()));
    // The record stays as it was.
    assert_eq!(store.journal(id).unwrap().len(), 1);
    // The notice: the day, the code, the last day recorded and the line to check by hand.
    let notice = operation_notice(&store, id).unwrap().unwrap();
    let stop = notice.stop.unwrap();
    assert_eq!(stop.day, Some(s[2].to_string()));
    assert_eq!(stop.code, "TEST_INJECTED_DECISION_FAILURE");
    assert_eq!(stop.last_success_day, Some(s[2].to_string()));
    assert_eq!(
        stop.next_check,
        next_check("TEST_INJECTED_DECISION_FAILURE")
    );
    assert!(notice.degraded.is_empty());

    // A Strategy that is gone is a stop with no day, written down as well.
    fail_decision_on(None);
    let other = home();
    std::fs::remove_dir_all(other.root.path().join("strategies")).unwrap();
    let (_data, view) = world(2).open();
    let error = advance_operation(
        &view,
        other.root.path(),
        &other.operation_id,
        "b",
        "2024-06-05T10:00:00Z",
    )
    .unwrap_err();
    assert_eq!(error.code, "STRATEGY_NOT_FOUND");
    let status = OperationStore::new(other.root.path())
        .status(&other.operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(status.error.unwrap().session, None);
    let stop = operation_notice(&OperationStore::new(other.root.path()), &other.operation_id)
        .unwrap()
        .unwrap()
        .stop
        .unwrap();
    assert_eq!(
        (stop.day, stop.next_check),
        (None, next_check("STRATEGY_NOT_FOUND"))
    );
    // An operation that advanced to the last day has nothing to tell.
    let quiet = home();
    let (_data, view) = world(2).open();
    advance_operation(
        &view,
        quiet.root.path(),
        &quiet.operation_id,
        "b",
        "2024-06-05T10:00:00Z",
    )
    .unwrap();
    assert!(
        operation_notice(&OperationStore::new(quiet.root.path()), &quiet.operation_id)
            .unwrap()
            .is_none()
    );
}
