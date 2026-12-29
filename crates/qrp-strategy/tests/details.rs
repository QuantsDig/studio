//! The detail tables and the instrument view read back from a Preview's area
//! (strategy.md §3.3), and stopping a Preview at a day boundary.

mod common;

use std::ops::ControlFlow;

use common::*;
use qrp_strategy::{Filter, PreviewArea, instrument_prices, preview};

const VOLUME_ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const VOLUME_EXIT: &str = "s.volume > 5000";

/// The roles are computed on the universe, as a Feature is; the unit rule period and the
/// budget gate only the candidates (user decision 2026-10-21).
#[test]
fn roles_are_computed_on_the_universe_and_the_budget_gates_candidates() {
    let mut w = World::new("2018-09-27", "2018-10-05");
    // A is cheap; B at 200,000 yen is over the budget of 10 million yen for one unit.
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 200_000.0, 200_000.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition("rank(s.close)", "s.close < 0", 0.4),
        &request(s[0], s[3], "1000000"),
    );
    let area = run.read();
    let all = area.decisions_page(&Filter::default(), 0).unwrap();
    let rows: Vec<(&str, &str, &str, &str, Option<f64>)> = all
        .rows
        .iter()
        .map(|r| {
            (
                r.observation_day.as_str(),
                r.instrument_id.as_str(),
                r.qualification,
                r.outcome,
                r.entry.value,
            )
        })
        .collect();
    // B is ranked although it cannot be bought, so A ranks 0 (with the budget-filtered
    // population A alone would rank 0.5 and be a candidate). Before the unit rule
    // (2018-10-01) nobody is a candidate, but the values are still computed.
    let unit = "UNIT_RULE_OUTSIDE_APPLICABILITY";
    let budget = "INSUFFICIENT_GROSS_BUDGET";
    assert_eq!(
        rows,
        vec![
            ("2018-09-27", "JP_1301", unit, "NOT_QUALIFIED", Some(0.0)),
            ("2018-09-27", "JP_1302", unit, "NOT_QUALIFIED", Some(1.0)),
            ("2018-09-28", "JP_1301", unit, "NOT_QUALIFIED", Some(0.0)),
            ("2018-09-28", "JP_1302", unit, "NOT_QUALIFIED", Some(1.0)),
            (
                "2018-10-01",
                "JP_1301",
                "QUALIFIED",
                "ENTRY_BELOW_THRESHOLD",
                Some(0.0)
            ),
            ("2018-10-01", "JP_1302", budget, "NOT_QUALIFIED", Some(1.0)),
            (
                "2018-10-02",
                "JP_1301",
                "QUALIFIED",
                "ENTRY_BELOW_THRESHOLD",
                Some(0.0)
            ),
            ("2018-10-02", "JP_1302", budget, "NOT_QUALIFIED", Some(1.0)),
        ]
    );
    assert_eq!(run.summary.result.final_cash, 1_000_000.0);
}

#[test]
fn decisions_show_qualification_role_values_and_outcomes() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 3.0, 3.0);
    w.bar(A, 1, 3.1, 0.5);
    w.row(A, 2, 0.5, 0.6, Some(9000.0), Some(1.0));
    w.bar(A, 3, 2.0, 2.0);
    w.classify(A);
    // B is priced but never classified: not qualified, never evaluated for Entry.
    for k in 0..4 {
        w.bar(B, k, 1.0, 1.0);
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let area = run.read();

    let all = area.decisions_page(&Filter::default(), 0).unwrap();
    assert_eq!(all.total, 8);
    let rows: Vec<(&str, &str, &str, &str, bool)> = all
        .rows
        .iter()
        .map(|r| {
            (
                r.observation_day.as_str(),
                r.instrument_id.as_str(),
                r.qualification,
                r.outcome,
                r.held,
            )
        })
        .collect();
    // `held`: held or pending when D's decision is made.
    assert_eq!(
        rows,
        vec![
            ("2024-06-03", "JP_1301", "QUALIFIED", "CANDIDATE", false),
            (
                "2024-06-03",
                "JP_1302",
                "CLASSIFICATION_COVERAGE_UNAVAILABLE",
                "NOT_QUALIFIED",
                false
            ),
            ("2024-06-04", "JP_1301", "QUALIFIED", "CANDIDATE", true),
            (
                "2024-06-04",
                "JP_1302",
                "CLASSIFICATION_COVERAGE_UNAVAILABLE",
                "NOT_QUALIFIED",
                false
            ),
            // Held and Exit is true: the sell outcome, not the buy side's pre-selection
            // (0.5 yen × 100 > the 20 yen left would say INSUFFICIENT_CURRENT_CASH).
            ("2024-06-05", "JP_1301", "QUALIFIED", "EXIT_SELL", true),
            (
                "2024-06-05",
                "JP_1302",
                "CLASSIFICATION_COVERAGE_UNAVAILABLE",
                "NOT_QUALIFIED",
                false
            ),
            ("2024-06-06", "JP_1301", "QUALIFIED", "CANDIDATE", false),
            (
                "2024-06-06",
                "JP_1302",
                "CLASSIFICATION_COVERAGE_UNAVAILABLE",
                "NOT_QUALIFIED",
                false
            ),
        ]
    );
    let first = &all.rows[0];
    assert_eq!(first.decision_time, "2024-06-03T09:00:00Z");
    assert_eq!(first.entry.value, Some(1.0));
    assert_eq!(first.exit.value, Some(0.0));
    assert!(first.filter.is_none());
    assert!(first.adopted);
    assert_eq!(first.order_qualification, "QUALIFIED");
    // The not-qualified instrument's Entry is outside the primary membership.
    assert_eq!(all.rows[1].entry.reason, Some("OUTSIDE_PRIMARY_MEMBERSHIP"));
    assert_eq!(all.rows[4].exit.value, Some(1.0));

    let filtered = area
        .decisions_page(
            &Filter {
                from: Some("2024-06-04".into()),
                to: Some("2024-06-05".into()),
                instrument_id: Some("JP_1301".into()),
                ..Filter::default()
            },
            0,
        )
        .unwrap();
    assert_eq!(filtered.total, 2);
    let (mine, more) = area.instrument_decisions("JP_1301").unwrap();
    assert_eq!((mine.len(), more), (4, false));

    let sells = area
        .trades_page(
            &Filter {
                from: Some("2024-06-06".into()),
                ..Filter::default()
            },
            0,
        )
        .unwrap();
    assert_eq!(sells.total, 1);
    assert_eq!(sells.rows[0].quantity, -400);
    let filled = area
        .orders_page(
            &Filter {
                status: Some("FILLED".into()),
                ..Filter::default()
            },
            0,
        )
        .unwrap();
    assert_eq!(filled.total, 3);
    let cancelled = area
        .orders_page(
            &Filter {
                status: Some("CANCELLED".into()),
                ..Filter::default()
            },
            0,
        )
        .unwrap();
    assert_eq!(cancelled.total, 0);
    let contributions = area.contributions_page(&Filter::default(), 0).unwrap();
    assert_eq!(contributions.total, 3);
    assert_eq!(contributions.rows[0].instrument.contribution, -780.0);
    let holdings = area.holdings_page(&Filter::default(), 0).unwrap();
    assert_eq!(holdings.total, 2);
    // A later page past the end is empty with the same total.
    assert!(
        area.holdings_page(&Filter::default(), 1)
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(area.instrument_fills("JP_1301").unwrap().len(), 3);

    // Prices around the period: the period has every day of A's rows (4 sessions).
    let window = instrument_prices(&view, "JP_1301", s[1], s[2]);
    assert_eq!(window.prices.len(), 4);
    assert!(window.splits.is_empty());

    // The decisions table filtered by outcome.
    let candidates = area
        .decisions_page(
            &Filter {
                outcome: Some("CANDIDATE".into()),
                ..Filter::default()
            },
            0,
        )
        .unwrap();
    assert_eq!(candidates.total, 3);
    assert!(candidates.rows.iter().all(|r| r.outcome == "CANDIDATE"));
}

#[test]
fn the_instrument_view_marks_split_days() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 10.0, 10.0);
    w.row(A, 1, 5.0, 5.0, Some(2000.0), Some(0.5));
    w.row(A, 2, 5.0, 5.0, Some(2000.0), None);
    w.bar(A, 3, 5.0, 5.0);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let window = instrument_prices(&view, "JP_1301", s[0], s[3]);
    assert_eq!(window.prices.len(), 4);
    // A NULL factor is not a split; only stored factors other than 1 are marked.
    assert_eq!(window.splits.len(), 1);
    assert_eq!(window.splits[0].day, s[1].to_string());
    assert_eq!(window.splits[0].factor, 0.5);
}

#[test]
fn pages_hold_fifty_rows() {
    let mut w = World::new("2024-06-03", "2024-08-30");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[s.len() - 1], "1000"),
    );
    let area = run.read();
    let first = area.decisions_page(&Filter::default(), 0).unwrap();
    assert_eq!((first.total, first.rows.len()), (s.len(), 50));
    let second = area.decisions_page(&Filter::default(), 1).unwrap();
    assert_eq!(second.rows.len(), s.len() - 50);
    assert_eq!(second.rows[0].observation_day, s[50].to_string());
}

#[test]
fn a_break_stops_at_the_day_boundary_without_a_result() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..5 {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let area = tempfile::tempdir().unwrap();
    let mut seen = 0;
    let error = preview(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &[],
        &request(s[0], s[4], "1000"),
        area.path(),
        |event| {
            seen = event.day_index;
            if event.day_index == 2 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        },
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "STRATEGY_PREVIEW_CANCELLED");
    assert_eq!(seen, 2);
    assert!(PreviewArea::open(area.path()).is_err());
}
