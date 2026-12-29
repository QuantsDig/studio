//! Strategy Preview over small Data Planes built through ingestion, with hand-checked
//! results (strategy.md §3–4, quantity-engine.md §4–7).

mod common;

use common::*;
use qrp_engine::Costs;
use qrp_strategy::{Filter, PreviewArea, PreviewRequest, Threshold};

/// Entry 1 while the volume is at most 5000, Exit when it is above.
const VOLUME_ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const VOLUME_EXIT: &str = "s.volume > 5000";

fn world() -> World {
    World::new("2024-06-03", "2024-06-28")
}

#[test]
fn entry_add_then_exit_reconciles_cash_equity_and_contributions() {
    let mut w = world();
    w.bar(A, 0, 3.0, 3.0);
    w.bar(A, 1, 3.1, 0.5);
    w.row(A, 2, 0.5, 0.6, Some(9000.0), Some(1.0));
    w.bar(A, 3, 2.0, 2.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let area = run.read();
    let fills: Vec<(String, i64, f64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity, f.price))
        .collect();
    assert_eq!(
        fills,
        vec![
            ("2024-06-04T00:00:00Z".into(), 300, 3.1),
            ("2024-06-05T00:00:00Z".into(), 100, 0.5),
            ("2024-06-06T00:00:00Z".into(), -400, 2.0),
        ]
    );
    let orders = area.orders().unwrap();
    let reasons: Vec<(u64, &str, &str, Option<f64>)> = orders
        .iter()
        .map(|o| {
            (
                o.order_id,
                o.reason.as_str(),
                o.status.as_str(),
                o.cash_after,
            )
        })
        .collect();
    assert_eq!(
        reasons,
        vec![
            (1, "ENTRY_NEW", "FILLED", Some(70.0)),
            (2, "ENTRY_ADD", "FILLED", Some(20.0)),
            (3, "EXIT_ALL", "FILLED", Some(820.0)),
        ]
    );
    assert_eq!(orders[0].decision_time, "2024-06-03T09:00:00Z");
    assert_eq!(orders[0].resolution_time, "2024-06-04T00:00:00Z");
    let curve: Vec<(String, f64, f64)> = area
        .equity_curve()
        .unwrap()
        .into_iter()
        .map(|p| (p.as_of, p.cash, p.equity))
        .collect();
    assert_eq!(
        curve,
        vec![
            ("2024-06-03T09:00:00Z".into(), 1000.0, 1000.0),
            ("2024-06-04T09:00:00Z".into(), 70.0, 220.0),
            ("2024-06-05T09:00:00Z".into(), 20.0, 260.0),
            ("2024-06-06T09:00:00Z".into(), 820.0, 820.0),
        ]
    );
    let contributions = area.contributions().unwrap();
    let total: f64 = contributions
        .iter()
        .flat_map(|c| &c.instruments)
        .map(|i| i.contribution)
        .sum();
    assert!((total - -180.0).abs() < 1e-9, "{total}");
    let a: Vec<f64> = contributions
        .iter()
        .flat_map(|c| &c.instruments)
        .map(|i| i.contribution)
        .collect();
    assert_eq!(a, vec![-780.0, 40.0, 560.0]);
    assert!(contributions.iter().all(|c| c.cash_adjustment.abs() < 1e-9));
    let holdings: Vec<(String, u64, f64)> = area
        .holdings()
        .unwrap()
        .into_iter()
        .map(|h| (h.as_of, h.quantity, h.price))
        .collect();
    assert_eq!(
        holdings,
        vec![
            ("2024-06-04T09:00:00Z".into(), 300, 0.5),
            ("2024-06-05T09:00:00Z".into(), 400, 0.6),
        ]
    );

    let summary = &run.summary;
    assert_eq!(summary.result.final_equity, 820.0);
    assert_eq!(summary.result.final_cash, 820.0);
    assert!((summary.result.total_return - -0.18).abs() < 1e-12);
    assert!((summary.result.maximum_drawdown - 0.78).abs() < 1e-12);
    assert_eq!(
        summary.result.maximum_drawdown_peak.as_deref(),
        Some("2024-06-03T09:00:00Z")
    );
    assert_eq!(
        summary.result.maximum_drawdown_trough.as_deref(),
        Some("2024-06-04T09:00:00Z")
    );
    // The one drawdown never recovers: 1000 (06-03) → 220 (06-04, −78%) → … 820 (06-06).
    let drawdowns = &summary.result.drawdowns;
    assert_eq!(drawdowns.len(), 1);
    assert_eq!(drawdowns[0].peak, "2024-06-03T09:00:00Z");
    assert_eq!(drawdowns[0].trough, "2024-06-04T09:00:00Z");
    assert_eq!(drawdowns[0].recovery, None);
    assert_eq!(drawdowns[0].days, 3);
    assert_eq!(drawdowns[0].depth, summary.result.maximum_drawdown);
    let years = &summary.result.years;
    assert_eq!(years.len(), 1);
    assert_eq!(years[0].year, 2024);
    assert!((years[0].total_return - -0.18).abs() < 1e-12);
    assert!((years[0].maximum_drawdown - 0.78).abs() < 1e-12);
    assert_eq!(years[0].fills, 3);
    assert_eq!(summary.counts.fills, 3);
    assert_eq!(summary.counts.orders.filled, 3);
    assert_eq!(summary.counts.orders.cancelled, 0);
    let marks: Vec<(&str, u64, u64)> = summary
        .trade_dates
        .iter()
        .map(|t| (t.date.as_str(), t.buys, t.sells))
        .collect();
    assert_eq!(
        marks,
        vec![
            ("2024-06-04", 1, 0),
            ("2024-06-05", 1, 0),
            ("2024-06-06", 0, 1)
        ]
    );
    // The BUY decided on the last day stays a pending signal, not an order.
    assert_eq!(orders.len(), 3);
    assert_eq!(summary.open_positions, 0);
    assert_eq!(summary.decision_end, "2024-06-06T09:00:00Z");
    // One event per day, in order, each with that day's valuation and fills.
    assert_eq!(
        run.days,
        vec![
            (1, 4, true, 0),
            (2, 4, true, 1),
            (3, 4, true, 1),
            (4, 4, true, 1)
        ]
    );
    assert_eq!(area.summary().unwrap(), run.summary);
}

#[test]
fn costs_and_pre_selection_use_the_latest_known_close() {
    let mut w = world();
    w.bar(A, 0, 100.0, 100.0);
    w.bar(A, 1, 120.0, 120.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[1], "100000");
    request.costs = Costs {
        commission_rate: 0.01,
        slippage_bps: 10.0,
        withholding_tax: false,
    };
    let run = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &request);
    let fills = run.read().fills().unwrap();
    assert_eq!(
        (fills[0].quantity, fills[0].price, fills[0].cost),
        (800, 120.12, 960.96)
    );
    assert_eq!(run.summary.result.final_cash, 2943.04);
}

#[test]
fn an_instrument_with_entry_and_exit_on_the_same_day_is_not_bought() {
    let mut w = world();
    for k in 0..4 {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition("digital_score(s.close, 0, 1000000)", "s.close > 0", 0.4),
        &request(s[0], s[3], "1000000"),
    );
    assert_eq!(run.summary.counts.fills, 0);
    assert!(run.read().orders().unwrap().is_empty());
    assert_eq!(run.summary.result.final_equity, 1_000_000.0);
}

#[test]
fn equal_scores_buy_in_code_order_from_the_cash_left() {
    let mut w = world();
    for k in 0..2 {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 5.0, 5.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[1], "2500"),
    );
    let orders = run.read().orders().unwrap();
    let bought: Vec<(&str, Option<u32>, Option<f64>)> = orders
        .iter()
        .map(|o| (o.instrument_id.as_str(), o.priority, o.cash_after))
        .collect();
    assert_eq!(
        bought,
        vec![
            ("JP_1301", Some(1), Some(500.0)),
            ("JP_1302", Some(2), Some(0.0))
        ]
    );
}

#[test]
fn an_unknown_order_qualification_keeps_the_holding_without_adding() {
    let mut w = world();
    w.bar(A, 0, 3.0, 3.0);
    w.bar(A, 1, 3.0, 3.0);
    w.bar(A, 2, 3.0, 3.0);
    w.row(A, 3, 3.0, 3.0, Some(9000.0), Some(1.0));
    w.bar(A, 4, 4.0, 4.0);
    // No classification row on sessions 1–3: qualification is UNKNOWN there.
    w.master(A, 0);
    w.master(A, 4);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[4], "1000"),
    );
    let orders = run.read().orders().unwrap();
    let kinds: Vec<(&str, &str)> = orders
        .iter()
        .map(|o| (o.reason.as_str(), o.resolution_time.as_str()))
        .collect();
    // Bought on session 1, held without ENTRY_ADD while UNKNOWN, sold after the Exit of
    // session 3 (decided for the holding regardless of qualification).
    assert_eq!(
        kinds,
        vec![
            ("ENTRY_NEW", "2024-06-04T00:00:00Z"),
            ("EXIT_ALL", "2024-06-07T00:00:00Z")
        ]
    );
}

#[test]
fn an_unquoted_holding_is_carried_at_its_last_close_and_recorded() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 12.0);
    // Sessions 2 and 3 have no row for A (suspended): no decision, carried at 12.
    w.bar(A, 4, 11.0, 11.0);
    w.row(A, 5, 11.0, 11.0, Some(9000.0), Some(1.0));
    w.bar(A, 6, 9.0, 9.0);
    w.bar(B, 2, 1.0, 1.0);
    w.bar(B, 3, 1.0, 1.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[6], "1000"),
    );
    let unquoted = &run.summary.unquoted_holdings;
    assert_eq!(unquoted.len(), 1);
    assert_eq!(unquoted[0].instrument_id, "JP_1301");
    assert_eq!(unquoted[0].first_observation, "2024-06-05T00:00:00Z");
    assert_eq!(unquoted[0].last_observation, "2024-06-06T00:00:00Z");
    assert_eq!(unquoted[0].days, 2);
    // 100 shares at the last close 12, all of the equity (cash 0).
    assert_eq!(unquoted[0].quantity, 100);
    assert_eq!(unquoted[0].market_value, 1200.0);
    assert_eq!(unquoted[0].equity_share, 1.0);
    let curve = run.read().equity_curve().unwrap();
    let equity: Vec<f64> = curve.iter().map(|p| p.equity).collect();
    // 100 shares bought at 10 (cash 0). Sessions 2 and 3 have neither a member nor a
    // quoted holding, so they have no valuation; the holding keeps its last close 12.
    assert_eq!(equity, vec![1000.0, 1200.0, 1100.0, 1100.0, 900.0]);
    let fills = run.read().fills().unwrap();
    assert_eq!(fills.last().unwrap().quantity, -100);
    assert_eq!(fills.last().unwrap().fill_time, "2024-06-11T00:00:00Z");
}

/// A held 100 shares of A bought at 10 on session 2; no row for A on session 3 (skipped:
/// its pct_change on session 4 is from session 2), a close of 11 on session 4 at which
/// [`HALVED_EXIT`] cannot be computed (ZERO_DENOMINATOR).
fn unknown_exit_world(last: usize) -> World {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.bar(A, 2, 10.0, 10.0);
    w.bar(A, 4, 10.0, 11.0);
    if last > 4 {
        w.bar(A, 5, 11.0, 10.0);
        // Exit at D of session 6 (the close halves), sold at the open of session 7.
        w.bar(A, 6, 10.0, 4.0);
        w.bar(A, 7, 5.0, 5.0);
    }
    w.bar(B, 3, 1.0, 1.0);
    w.bar(B, 4, 1.0, 1.0);
    w.classify(A);
    w
}

const HALVED_EXIT: &str = "pct_change(s.close) < -0.5 | 1 / (s.close - 11) < -100";

#[test]
fn an_unknown_exit_of_a_holding_keeps_it_and_is_recorded() {
    let s = unknown_exit_world(7).sessions.clone();
    let (_root, view) = unknown_exit_world(7).open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, HALVED_EXIT, 0.5),
        &request(s[1], s[7], "1000"),
    );
    // The Preview goes on: no Exit on session 4, the holding valued at its close 11.
    let unknown = &run.summary.unknown_cells;
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].instrument_id, "JP_1301");
    assert_eq!(unknown[0].decision_time, "2024-06-07T09:00:00Z");
    assert_eq!(unknown[0].role, "exit");
    assert_eq!(unknown[0].reason, "ZERO_DENOMINATOR");
    let area = run.read();
    let curve: Vec<(String, f64)> = area
        .equity_curve()
        .unwrap()
        .into_iter()
        .map(|p| (p.as_of, p.equity))
        .collect();
    assert!(curve.contains(&("2024-06-07T09:00:00Z".into(), 1100.0)));
    // The decision row keeps the unknown Exit with its reason.
    let (rows, _) = area.instrument_decisions("JP_1301").unwrap();
    let row = rows
        .iter()
        .find(|r| r.decision_time == "2024-06-07T09:00:00Z")
        .unwrap();
    assert!(row.held);
    assert_eq!(row.exit.value, None);
    assert_eq!(row.exit.reason, Some("ZERO_DENOMINATOR"));
    assert_ne!(row.outcome, "EXIT_SELL");
    // The later Exit sells the holding as usual.
    let fills: Vec<(String, i64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity))
        .collect();
    assert_eq!(
        fills,
        vec![
            ("2024-06-05T00:00:00Z".into(), 100),
            ("2024-06-12T00:00:00Z".into(), -100),
        ]
    );
    // The same over a period that ends on that day (the daily batch's last day).
    let short = run_short(&view, s[4]);
    assert_eq!(short.summary.unknown_cells, run.summary.unknown_cells);
}

/// A holding without a row on a day: the Exit of the next day reads its observation before
/// that day (the day is skipped, dsl.md §6), is known and sells as usual.
#[test]
fn an_exit_the_day_after_a_missing_row_reads_past_it() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.bar(A, 2, 10.0, 10.0);
    // No row on session 3; on session 4 the close is less than half session 2's.
    w.bar(A, 4, 10.0, 4.0);
    w.bar(A, 5, 5.0, 5.0);
    w.bar(B, 3, 1.0, 1.0);
    w.bar(B, 4, 1.0, 1.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, HALVED_EXIT, 0.5),
        &request(s[1], s[5], "1000"),
    );
    assert!(run.summary.unknown_cells.is_empty());
    let area = run.read();
    let (rows, _) = area.instrument_decisions("JP_1301").unwrap();
    let row = rows
        .iter()
        .find(|r| r.decision_time == "2024-06-07T09:00:00Z")
        .unwrap();
    assert!(row.held);
    assert_eq!(row.exit.reason, None);
    assert_eq!(row.outcome, "EXIT_SELL");
    let fills: Vec<(String, i64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity))
        .collect();
    assert_eq!(
        fills,
        vec![
            ("2024-06-05T00:00:00Z".into(), 100),
            ("2024-06-10T00:00:00Z".into(), -100),
        ]
    );
}

fn run_short(view: &qrp_data::View, to: qrp_data::Date) -> Run {
    let s = world().sessions;
    run(
        view,
        &definition(VOLUME_ENTRY, HALVED_EXIT, 0.5),
        &request(s[1], to, "1000"),
    )
}

#[test]
fn todays_judgement_on_a_day_of_an_unknown_exit_matches_the_backtest() {
    let s = unknown_exit_world(4).sessions.clone();
    let (_root, view) = unknown_exit_world(4).open();
    let definition = definition(VOLUME_ENTRY, HALVED_EXIT, 0.5);
    let backtest = run_short(&view, s[4]);
    assert_eq!(backtest.summary.unknown_cells.len(), 1);
    let area = tempfile::tempdir().unwrap();
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    };
    let judged = qrp_strategy::judge(&view, &definition, &[], settings, None, area.path()).unwrap();
    assert_eq!(judged.day, s[4]);
    assert!(judged.exits.is_empty());
    // Per instrument: the qualifications and the role values of the day, bit for bit.
    let values = |rows: Vec<qrp_strategy::DecisionRow>| -> Vec<String> {
        rows.into_iter()
            .map(|r| {
                let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
                format!(
                    "{} {} {} {:?} {:?}",
                    r.instrument_id,
                    r.qualification,
                    r.order_qualification,
                    bits(&r.entry),
                    bits(&r.exit)
                )
            })
            .collect()
    };
    let today = values(
        PreviewArea::open(area.path())
            .unwrap()
            .last_day_decisions()
            .unwrap(),
    );
    let last = values(backtest.read().last_day_decisions().unwrap());
    assert_eq!(today, last);
    assert!(
        today.iter().any(|r| r.contains("ZERO_DENOMINATOR")),
        "{today:?}"
    );
}

#[test]
fn an_unknown_entry_is_not_a_purchase() {
    let mut w = world();
    w.row(A, 0, 10.0, 10.0, None, Some(1.0));
    w.row(A, 1, 10.0, 10.0, None, Some(1.0));
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // volume NULL: Entry is MISSING_VALUE (NULL), the Exit is unknown too.
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[1], "1000"),
    );
    assert_eq!(run.summary.counts.fills, 0);
}

#[test]
fn held_shares_are_converted_by_the_split_factor() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.row(A, 2, 5.0, 6.0, Some(1000.0), Some(0.5));
    // A NULL factor is 1.
    w.row(A, 3, 6.0, 6.0, Some(1000.0), None);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let area = run.read();
    let adjustments = area.share_adjustments().unwrap();
    assert_eq!(adjustments.len(), 1);
    assert_eq!(
        (
            adjustments[0].effective_time.as_str(),
            adjustments[0].quantity_before,
            adjustments[0].quantity_after
        ),
        ("2024-06-05T00:00:00Z", 100, 200)
    );
    let equity: Vec<f64> = area
        .equity_curve()
        .unwrap()
        .iter()
        .map(|p| p.equity)
        .collect();
    assert_eq!(equity, vec![1000.0, 1000.0, 1200.0, 1200.0]);
}

/// Every valuation's change is its instruments' contributions plus a cash adjustment that
/// is only a rounding residue.
fn assert_contributions_add_up(area: &PreviewArea) {
    for c in area.contributions().unwrap() {
        let sum: f64 = c.instruments.iter().map(|i| i.contribution).sum();
        assert!(
            (sum + c.cash_adjustment - c.total_change).abs() < 1e-9,
            "{c:?}"
        );
        assert!(c.cash_adjustment.abs() < 1e-9, "{c:?}");
    }
}

#[test]
fn a_fraction_of_a_share_left_by_a_split_is_paid_in_cash() {
    // User decision 2026-10-24: 100 shares × 100/37 = 270 + 10/37 shares. The 270 are kept
    // and the 10/37 share is paid at the last close restated per new share (10 × 37/100 =
    // 3.7), 1 yen, and the run goes on.
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.row(A, 2, 3.5, 4.0, Some(1000.0), Some(0.37));
    w.bar(A, 3, 4.0, 4.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let area = run.read();
    let adjustments = area.share_adjustments().unwrap();
    assert_eq!(adjustments.len(), 1);
    let a = &adjustments[0];
    assert_eq!(
        (
            a.effective_time.as_str(),
            a.quantity_before,
            a.quantity_after
        ),
        ("2024-06-05T00:00:00Z", 100, 270)
    );
    assert!((a.fraction - 10.0 / 37.0).abs() < 1e-12);
    assert_eq!(a.cash_in_lieu, 1.0);
    assert_eq!(run.summary.fractional_adjustments, adjustments);
    let curve: Vec<(f64, f64)> = area
        .equity_curve()
        .unwrap()
        .iter()
        .map(|p| (p.cash, p.equity))
        .collect();
    assert_eq!(
        curve,
        vec![
            (1000.0, 1000.0),
            (0.0, 1000.0),
            (1.0, 1081.0),
            (1.0, 1081.0)
        ]
    );
    // The cash is the instrument's: its contribution on the day is 270 × 4 − 100 × 10 + 1.
    let day = &area.contributions().unwrap()[2];
    assert_eq!(day.instruments.len(), 1);
    assert_eq!(day.instruments[0].trading_cashflow, 1.0);
    assert_eq!(day.instruments[0].contribution, 81.0);
    assert_eq!(day.total_change, 81.0);
    assert_contributions_add_up(&area);
    let totals = area
        .instruments_page(&qrp_strategy::Filter::default(), 0)
        .unwrap();
    assert_eq!(totals.total_change, 81.0);
    assert_eq!(totals.page.rows[0].trading_cashflow, -1000.0 + 1.0);
}

#[test]
fn a_consolidation_below_one_share_closes_the_position_out_in_cash() {
    // 1:1000 makes the 100 shares 0.1 share: no whole share is left, the position is closed
    // out and the 0.1 share is paid at the last close restated (10 × 1000), 1000 yen.
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.row(A, 2, 9000.0, 9000.0, Some(1000.0), Some(1000.0));
    w.bar(A, 3, 9000.0, 9000.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let area = run.read();
    let fractional = &run.summary.fractional_adjustments;
    assert_eq!(fractional.len(), 1);
    assert_eq!(
        (fractional[0].quantity_after, fractional[0].cash_in_lieu),
        (0, 1000.0)
    );
    let holdings: Vec<String> = area
        .holdings()
        .unwrap()
        .into_iter()
        .map(|h| h.as_of)
        .collect();
    assert_eq!(holdings, vec!["2024-06-04T09:00:00Z".to_owned()]);
    assert_eq!(run.summary.open_positions, 0);
    let curve: Vec<(f64, f64)> = area
        .equity_curve()
        .unwrap()
        .iter()
        .map(|p| (p.cash, p.equity))
        .collect();
    assert_eq!(
        curve,
        vec![
            (1000.0, 1000.0),
            (0.0, 1000.0),
            (1000.0, 1000.0),
            (1000.0, 1000.0)
        ]
    );
    let day = &area.contributions().unwrap()[2];
    assert_eq!(day.instruments.len(), 1);
    let a = &day.instruments[0];
    assert_eq!(
        (a.quantity_after, a.holding_value_change, a.trading_cashflow),
        (0.0, -1000.0, 1000.0)
    );
    assert_contributions_add_up(&area);
}

/// The fraction paid in cash by a consolidation is a sale (costs.md 4.1): with the tax
/// withheld, its tax is in the cash, in the total of the tax paid and in the instrument's cost,
/// so that the contributions still add up.
#[test]
fn the_tax_withheld_on_a_fraction_paid_in_cash_is_counted_with_the_other_taxes() {
    // 100 shares bought at 10 (1,000 yen), the last close 20; 1:1000 leaves 0.1 new share, paid
    // at 20 × 1000 per new share: 2,000 yen for a cost of 1,000 yen, a gain of 1,000 yen taxed
    // at 20.315% (203 yen).
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 20.0);
    w.row(A, 2, 20_000.0, 20_000.0, Some(1000.0), Some(1000.0));
    w.bar(A, 3, 20_000.0, 20_000.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[3], "1000");
    request.costs.withholding_tax = true;
    let run = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &request);
    let area = run.read();
    let fractional = &run.summary.fractional_adjustments;
    assert_eq!(fractional.len(), 1);
    assert_eq!(fractional[0].cash_in_lieu, 2000.0);
    // Withheld in whole yen: 203.15 is 203.
    let tax = 203.0;
    // The cash holds the tax.
    assert!(
        (run.summary.result.final_cash - (2000.0 - tax)).abs() < 1e-9,
        "final_cash {} taxes {} {:?}",
        run.summary.result.final_cash,
        run.summary.result.taxes_paid,
        area.equity_curve().unwrap()
    );
    // And so do the total of the tax paid and the instrument's cost on the day.
    assert!(
        (run.summary.result.taxes_paid - tax).abs() < 1e-9,
        "taxes_paid {}",
        run.summary.result.taxes_paid
    );
    let day = &area.contributions().unwrap()[2];
    assert!((day.instruments[0].cost - tax).abs() < 1e-9, "{day:?}");
    assert_contributions_add_up(&area);
}

#[test]
fn the_exit_of_a_holding_outside_the_population_is_still_decided() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    // Over the budget (price × 100 > 10,000,000) on session 2: not qualified, Exit true.
    w.row(A, 2, 10.0, 200_000.0, Some(9000.0), Some(1.0));
    // Above the lower price limit of the close 200,000 (150,000): the sale fills.
    w.bar(A, 3, 160_000.0, 160_000.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[3], "1000"),
    );
    let fills = run.read().fills().unwrap();
    assert_eq!(fills.len(), 2);
    assert_eq!((fills[1].quantity, fills[1].price), (-100, 160_000.0));
}

#[test]
fn a_buy_on_a_day_stuck_at_the_upper_limit_is_not_filled_and_is_counted_apart() {
    let mut w = world();
    // The close 900 has the upper limit 1,050 (the width is 150 under 1,000): session 1 is a
    // one-price day at it.
    w.ohlc(A, 0, 900.0, 900.0, 900.0, 900.0);
    w.ohlc(A, 1, 1050.0, 1050.0, 1050.0, 1050.0);
    // Session 2 opens at 1,100, well under the limit of the close 1,050 (1,350): it fills.
    w.ohlc(A, 2, 1100.0, 1100.0, 1100.0, 1100.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition("digital_score(s.close, 0, 1000000)", "s.close < 0", 0.4),
        &PreviewRequest {
            holding: Default::default(),
            // The screens, Paper and the MCP size at D; the price of D is the base of the limit.
            sizing: qrp_engine::Sizing::AtDecision(qrp_engine::BuyHold::UpperLimit),
            ..request(s[0], s[2], "10000000")
        },
    );
    let area = run.read();
    let orders = area.orders().unwrap();
    assert_eq!(
        orders.iter().filter(|o| o.status == "UNFILLED").count(),
        1,
        "the buy decided at session 0 is not filled at the one-price open"
    );
    let fills = area.fills().unwrap();
    assert_eq!(
        fills.len(),
        1,
        "the buy decided at session 1 fills at session 2"
    );
    assert_eq!(fills[0].price, 1100.0);
    let b = &run.summary.decisions.buys;
    assert_eq!(b.limit_day_unfilled, 1);
    assert_eq!(b.filled, 1);
    // Every signal ends in exactly one place (the last one is still pending at the end).
    assert_eq!(b.signals, b.filled + b.limit_day_unfilled + b.pending);
}

#[test]
fn an_exit_that_cannot_be_computed_skips_the_instrument_and_is_recorded() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 10.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // The Entry permits a purchase, but the Exit divides by zero: the instrument is not
    // bought, and the Preview goes on (user decision 2026-10-22).
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, "s.close / (s.close - s.close) > 1", 0.5),
        &request(s[0], s[1], "1000"),
    );
    assert_eq!(run.summary.counts.fills, 0);
    assert_eq!(run.summary.decisions.outcomes["EXIT_INPUT_UNAVAILABLE"], 2);
    let unknown: Vec<(&str, &str, &str, &str)> = run
        .summary
        .unknown_cells
        .iter()
        .map(|c| {
            (
                c.instrument_id.as_str(),
                c.decision_time.as_str(),
                c.role.as_str(),
                c.reason.as_str(),
            )
        })
        .collect();
    assert_eq!(
        unknown,
        vec![
            (
                "JP_1301",
                "2024-06-03T09:00:00Z",
                "exit",
                "ZERO_DENOMINATOR"
            ),
            (
                "JP_1301",
                "2024-06-04T09:00:00Z",
                "exit",
                "ZERO_DENOMINATOR"
            ),
        ]
    );
}

#[test]
fn a_stopping_exit_of_an_instrument_neither_qualified_nor_held_is_not_read() {
    let mut w = world();
    for k in 0..3 {
        w.bar(A, k, 10.0, 10.0);
        // Over the budget (price × 100 > 10,000,000) on every session; its Exit divides
        // by zero.
        w.bar(B, k, 200_000.0, 200_000.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, "s.close / (s.close - 200000) > 1", 0.5),
        &request(s[0], s[2], "1000"),
    );
    assert_eq!(run.summary.decisions.outcomes["NOT_QUALIFIED"], 3);
    let fills = run.read().fills().unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(
        (fills[0].instrument_id.as_str(), fills[0].quantity),
        ("JP_1301", 100)
    );
}

/// Entry 0 while the close is below 20; at 20 it divides by zero.
const DIVIDING_ENTRY: &str = "clip(s.close / (s.close - 20), 0, 1)";

#[test]
fn an_entry_that_cannot_be_computed_is_skipped_on_its_day_and_recorded() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 20.0, 20.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(DIVIDING_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[1], "10000"),
    );
    assert_eq!(run.summary.counts.fills, 0);
    assert_eq!(run.summary.unknown_cells.len(), 1);
    let cell = &run.summary.unknown_cells[0];
    assert_eq!(
        (
            cell.instrument_id.as_str(),
            cell.decision_time.as_str(),
            cell.role.as_str(),
            cell.reason.as_str()
        ),
        (
            "JP_1301",
            "2024-06-04T09:00:00Z",
            "entry",
            "ZERO_DENOMINATOR"
        )
    );
    let (rows, _) = run.read().instrument_decisions("JP_1301").unwrap();
    assert_eq!(rows[1].outcome, "ENTRY_INPUT_UNAVAILABLE");
    assert_eq!(rows[1].entry.reason, Some("ZERO_DENOMINATOR"));
}

#[test]
fn the_entry_of_an_instrument_beyond_the_cash_is_not_read() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    // One lot costs 2,000, more than the cash: the stopping Entry is not read.
    w.bar(A, 1, 20.0, 20.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(DIVIDING_ENTRY, VOLUME_EXIT, 0.5),
        &request(s[0], s[1], "1000"),
    );
    assert_eq!(
        run.summary.decisions.outcomes["INSUFFICIENT_CURRENT_CASH"],
        1
    );
    assert_eq!(run.summary.counts.fills, 0);
    // Not read, so not recorded.
    assert!(run.summary.unknown_cells.is_empty());
}

#[test]
fn the_cash_is_told_only_of_an_instrument_the_filter_lets_through() {
    let mut w = world();
    for k in 0..2 {
        // One lot costs 20,000 and 2,000: the cash 1,000 buys neither.
        w.bar(A, k, 200.0, 200.0);
        w.bar(B, k, 20.0, 20.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    d.filter = Some("s.close > 100".into());
    let run = run(&view, &d, &request(s[0], s[1], "1000"));
    // A passes the Filter but is beyond the cash; B does not pass the Filter.
    let outcome = |id: &str| run.read().instrument_decisions(id).unwrap().0[0].outcome;
    assert_eq!(outcome("JP_1301"), "INSUFFICIENT_CURRENT_CASH");
    assert_eq!(outcome("JP_1302"), "FILTER_NOT_MATCHED");
}

#[test]
fn the_cash_must_buy_the_minimum_lots_to_pre_select_an_instrument() {
    let mut w = world();
    w.bar(A, 0, 20.0, 20.0);
    w.bar(A, 1, 20.0, 20.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let outcome = |lots: u64| {
        let mut r = request(s[0], s[1], "6000");
        r.settings.minimum_purchasable_lots = lots;
        let run = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &r);
        run.read().instrument_decisions("JP_1301").unwrap().0[0].outcome
    };
    // One lot costs 2,000: the cash 6,000 buys three lots, not four.
    assert_eq!(outcome(3), "CANDIDATE");
    assert_eq!(outcome(4), "INSUFFICIENT_CURRENT_CASH");
}

#[test]
fn a_filter_limits_new_purchases() {
    let mut w = world();
    for k in 0..2 {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    d.filter = Some("s.close > 15".into());
    let run = run(&view, &d, &request(s[0], s[1], "10000"));
    let fills = run.read().fills().unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].instrument_id, "JP_1302");
}

#[test]
fn a_selection_limits_new_purchases_like_the_same_filter_and_says_so_in_the_decisions() {
    let mut w = world();
    for k in 0..2 {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut selected = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    selected.selection = Some("s.close > 15".into());
    let mut filtered = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    filtered.filter = Some("s.close > 15".into());
    let request = request(s[0], s[1], "10000");
    let (selected_run, filtered_run) = (
        run(&view, &selected, &request),
        run(&view, &filtered, &request),
    );
    // The buys are the Filter's: only the dearer instrument.
    let fills = selected_run.read().fills().unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].instrument_id, "JP_1302");
    assert_eq!(fills, filtered_run.read().fills().unwrap());
    assert_eq!(
        selected_run.summary.result.final_equity,
        filtered_run.summary.result.final_equity
    );
    // The decisions say which stage stopped the other: the Selection, not the Filter.
    let outcomes = &selected_run.summary.decisions.outcomes;
    assert_eq!(outcomes["SELECTION_NOT_MATCHED"], 1);
    assert!(!outcomes.contains_key("FILTER_NOT_MATCHED"));
    let rows = selected_run
        .read()
        .decisions_page(&Filter::default(), 0)
        .unwrap()
        .rows;
    let row = rows
        .iter()
        .find(|r| r.outcome == "SELECTION_NOT_MATCHED")
        .unwrap();
    assert_eq!(row.instrument_id, "JP_1301");
    assert_eq!(row.selection.as_ref().unwrap().value, Some(0.0));
    assert!(rows.iter().all(|r| r.selection.is_some()));
    // Without one the rows have no Selection.
    let plain = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &request);
    assert!(
        plain
            .read()
            .decisions_page(&Filter::default(), 0)
            .unwrap()
            .rows
            .iter()
            .all(|r| r.selection.is_none())
    );
}

/// A row the Selection was not read for (here the Filter stopped it) has the Selection key but
/// no value and no reason, whatever the stored cell holds (strategy.md §4.3).
#[test]
fn a_row_the_selection_was_not_read_for_shows_it_as_not_evaluated() {
    let mut w = world();
    for k in 0..2 {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
    }
    w.classify(A);
    w.classify(B);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    d.filter = Some("s.close > 15".into());
    d.selection = Some("s.close > 0".into());
    let run = run(&view, &d, &request(s[0], s[1], "10000"));
    let rows = run
        .read()
        .decisions_page(&Filter::default(), 0)
        .unwrap()
        .rows;
    let stopped = rows
        .iter()
        .find(|r| r.outcome == "FILTER_NOT_MATCHED")
        .unwrap();
    let value = stopped.selection.as_ref().expect("the key stays");
    assert_eq!((value.value, value.reason), (None, None));
    let read = rows.iter().find(|r| r.outcome == "CANDIDATE").unwrap();
    assert_eq!(read.selection.as_ref().unwrap().value, Some(1.0));
}

#[test]
fn preview_requests_are_checked_before_reading() {
    let mut w = world();
    w.bar(A, 0, 10.0, 10.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let area = tempfile::tempdir().unwrap();
    let mut d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    d.declarations = format!("$th:0.5\n{IMPORT}");
    d.entry_threshold = Threshold::Parameter("th".into());
    let error = qrp_strategy::preview(
        &view,
        &d,
        &[],
        &request(s[0], s[0], "1000"),
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "DSL_PARAMETER_BINDING_REQUIRED");
    // The message names the declarations and what is missing or given twice.
    assert_eq!(
        error.message,
        "parameterは全ての宣言と一致する明示の値が必要です（宣言: $th。不足: $th）"
    );
    let extra = qrp_strategy::preview(
        &view,
        &d,
        &[
            ("th", qrp_dsl::ParamValue::Number(0.5)),
            ("th", qrp_dsl::ParamValue::Number(0.6)),
        ],
        &request(s[0], s[0], "1000"),
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .err()
    .unwrap();
    assert_eq!(
        (extra.code, extra.message.as_str()),
        (
            "DSL_PARAMETER_BINDING_REQUIRED",
            "parameterは全ての宣言と一致する明示の値が必要です（宣言: $th。重複: $th）"
        )
    );
    let bound = [("th", qrp_dsl::ParamValue::Number(0.5))];
    qrp_strategy::preview(
        &view,
        &d,
        &bound,
        &request(s[0], s[0], "1000"),
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap();
    assert!(PreviewArea::open(area.path()).is_ok());
    let missing = qrp_strategy::preview(
        &view,
        &d,
        &bound,
        &request(s[10], s[10], "1000"),
        tempfile::tempdir().unwrap().path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .err()
    .unwrap();
    assert_eq!(missing.code, "PRIMARY_POPULATION_DAY_MISSING");
}

/// A session of the calendar on which no instrument has a row, with rows on later days (the
/// exchange did not trade: known-limits.md K37), does not stop a Preview: nothing is decided
/// and nothing fills that day. The same day as the last of the Data Plane's rows stops it (not ingested).
#[test]
fn a_session_nobody_traded_on_does_not_stop_a_preview() {
    let mut w = world();
    w.bar(A, 0, 3.0, 3.0);
    w.bar(A, 1, 3.0, 3.0);
    // Session 2: no row of any instrument.
    w.bar(A, 3, 4.0, 4.0);
    w.row(A, 4, 4.0, 4.0, Some(9000.0), Some(1.0));
    w.bar(A, 5, 5.0, 5.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    let run = run(&view, &d, &request(s[1], s[5], "1000"));
    let area = run.read();
    let fills: Vec<(String, i64, f64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity, f.price))
        .collect();
    // The BUY decided on session 1 has no open to fill at on session 2 and is not carried
    // (the rule of an instrument without a row on the fill day); the one decided on session 3
    // fills at the open of session 4, and the Exit of session 4 sells at the open of session 5.
    assert_eq!(fills.len(), 2, "{fills:?}");
    assert_eq!(fills[0], (format!("{}T00:00:00Z", s[4]), 200, 4.0));
    assert_eq!(fills[1].0, format!("{}T00:00:00Z", s[5]));
    // The day without rows is not valued (nothing is held or qualified on it).
    assert_eq!(area.equity_curve().unwrap().len(), 4);
    // A position bought before the day is held over it.
    run_ok(&view, &d, &request(s[0], s[5], "1000"));
    // A period that ends on the day itself is still that of a day with rows after it.
    run_ok(&view, &d, &request(s[1], s[2], "1000"));
    // After the last row of the Data Plane, a session without rows is a day not ingested.
    let missing = qrp_strategy::preview(
        &view,
        &d,
        &[],
        &request(s[5], s[6], "1000"),
        tempfile::tempdir().unwrap().path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .err()
    .unwrap();
    assert_eq!(missing.code, "PRIMARY_POPULATION_DAY_MISSING");
}

/// The orders accepted before such a day are not carried over it (known-limits.md K37: the
/// exchange carried none of them into the later days): a SELL decided at the close before the
/// halt is cancelled, and the Exit is judged again at the close of the next session, so that
/// the sale fills one session later than the order the halt would have carried.
#[test]
fn a_sell_decided_before_a_day_nobody_traded_is_not_carried_over_it() {
    let mut w = world();
    w.bar(A, 0, 3.0, 3.0);
    // The Exit holds at the close of session 1 (volume above 5000).
    w.row(A, 1, 3.0, 3.0, Some(9000.0), Some(1.0));
    // Session 2: no row of any instrument.
    w.row(A, 3, 4.0, 4.0, Some(9000.0), Some(1.0));
    w.bar(A, 4, 5.0, 5.0);
    w.bar(A, 5, 6.0, 6.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let d = definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    let run = run(&view, &d, &request(s[0], s[5], "1000"));
    let area = run.read();
    let fills: Vec<(String, i64, f64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity, f.price))
        .collect();
    // The BUY of session 0 fills at the open of session 1. The SELL decided on session 1 would
    // fill at the open of session 3 (the next session with rows); it is cancelled by the
    // halt, and the Exit decided on session 3 fills at the open of session 4.
    // (A buy decided on session 4, after the sale, fills on session 5.)
    assert_eq!(fills.len(), 3, "{fills:?}");
    assert_eq!(fills[0].0, format!("{}T00:00:00Z", s[1]));
    assert!(fills[0].1 > 0);
    assert_eq!(fills[1].0, format!("{}T00:00:00Z", s[4]), "{fills:?}");
    assert_eq!(fills[1].2, 5.0);
    assert_eq!(fills[1].1, -fills[0].1);
}

fn run_ok(view: &qrp_data::View, d: &qrp_strategy::Definition, request: &PreviewRequest) {
    qrp_strategy::preview(
        view,
        d,
        &[],
        request,
        tempfile::tempdir().unwrap().path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap();
}

/// Bollinger-like: the z-score of the close over 3 sessions. A's price never moves (its
/// standard deviation is 0 on every day: ZERO_STANDARD_DEVIATION); B's does.
const ZSCORE_ENTRY: &str = "normal_score(rolling_zscore(s.close, 3), -1, 1)";
const ZSCORE_EXIT: &str = "rolling_zscore(s.close, 3) > 1";

fn flat_world() -> World {
    let mut w = world();
    let b = [10.0, 12.0, 11.0, 9.0, 10.0, 12.0, 8.0, 9.0];
    for (k, close) in b.into_iter().enumerate() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, close, close);
    }
    w.classify(A);
    w.classify(B);
    w
}

#[test]
fn a_flat_price_instrument_is_skipped_with_a_warning_and_the_others_trade() {
    let s = flat_world().sessions.clone();
    let (_root, view) = flat_world().open();
    let run = run(
        &view,
        &definition(ZSCORE_ENTRY, ZSCORE_EXIT, 0.5),
        &request(s[2], s[7], "10000"),
    );
    // The Preview does not stop: A is skipped on every day (its Exit cannot be computed,
    // so it is neither bought nor exited), B trades.
    let summary = &run.summary;
    assert!(summary.counts.fills > 0);
    let fills = run.read().fills().unwrap();
    assert!(
        fills.iter().all(|f| f.instrument_id == "JP_1302"),
        "{fills:?}"
    );
    assert_eq!(summary.unknown_cells.len(), 6);
    for (cell, day) in summary.unknown_cells.iter().zip(&s[2..]) {
        assert_eq!(cell.instrument_id, "JP_1301");
        assert_eq!(cell.decision_time, format!("{day}T09:00:00Z"));
        assert_eq!(cell.role, "exit");
        assert_eq!(cell.reason, "ZERO_STANDARD_DEVIATION");
    }
    assert_eq!(summary.decisions.outcomes["EXIT_INPUT_UNAVAILABLE"], 6);
}

#[test]
fn todays_judgement_on_a_day_of_a_flat_price_instrument_matches_the_backtest() {
    let s = flat_world().sessions.clone();
    let (_root, view) = flat_world().open();
    let definition = definition(ZSCORE_ENTRY, ZSCORE_EXIT, 0.5);
    let backtest = run(&view, &definition, &request(s[2], s[7], "10000"));
    let area = tempfile::tempdir().unwrap();
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    };
    let judged = qrp_strategy::judge(&view, &definition, &[], settings, None, area.path()).unwrap();
    assert_eq!(judged.day, s[7]);
    assert_eq!(judged.outcomes["EXIT_INPUT_UNAVAILABLE"], 1);
    let rows = |rows: Vec<qrp_strategy::DecisionRow>| -> Vec<String> {
        rows.into_iter()
            .map(|r| {
                let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
                // The outcome of an instrument the backtest holds differs from the
                // judgement's (no holdings); A's is checked below.
                format!(
                    "{} {} {:?} {:?}",
                    r.instrument_id,
                    r.qualification,
                    bits(&r.entry),
                    bits(&r.exit),
                )
            })
            .collect()
    };
    let today = PreviewArea::open(area.path())
        .unwrap()
        .last_day_decisions()
        .unwrap();
    let last = backtest.read().last_day_decisions().unwrap();
    for day in [&today, &last] {
        let a = day.iter().find(|r| r.instrument_id == "JP_1301").unwrap();
        assert_eq!(a.outcome, "EXIT_INPUT_UNAVAILABLE");
        assert_eq!(a.exit.reason, Some("ZERO_STANDARD_DEVIATION"));
    }
    assert_eq!(rows(today), rows(last));
}

#[test]
fn a_holding_whose_exit_cannot_be_computed_is_kept_and_sold_by_a_later_exit() {
    let mut w = world();
    // Bought at the open of session 3; flat from session 2 to 4 (the z-score of 3 sessions
    // cannot be computed on session 4), then the close falls (the Exit holds on session 5).
    let closes = [10.0, 11.0, 12.0, 12.0, 12.0, 6.0, 6.0, 6.0];
    for (k, close) in closes.into_iter().enumerate() {
        w.bar(A, k, close, close);
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(VOLUME_ENTRY, "rolling_zscore(s.close, 3) < -1", 0.5),
        &request(s[2], s[6], "3000"),
    );
    let unknown: Vec<(&str, &str, &str)> = run
        .summary
        .unknown_cells
        .iter()
        .map(|c| (c.decision_time.as_str(), c.role.as_str(), c.reason.as_str()))
        .collect();
    assert_eq!(
        unknown,
        vec![("2024-06-07T09:00:00Z", "exit", "ZERO_STANDARD_DEVIATION")]
    );
    let area = run.read();
    let (rows, _) = area.instrument_decisions("JP_1301").unwrap();
    let row = rows
        .iter()
        .find(|r| r.decision_time == "2024-06-07T09:00:00Z")
        .unwrap();
    assert!(row.held);
    assert_eq!(row.outcome, "EXIT_INPUT_UNAVAILABLE");
    // No order is decided on that day; the later Exit sells the whole holding.
    let orders = area.orders().unwrap();
    assert!(
        orders
            .iter()
            .all(|o| o.decision_time != "2024-06-07T09:00:00Z"),
        "{orders:?}"
    );
    let fills: Vec<(String, i64)> = area
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| (f.fill_time, f.quantity))
        .collect();
    assert_eq!(
        fills,
        vec![
            ("2024-06-06T00:00:00Z".into(), 200),
            ("2024-06-11T00:00:00Z".into(), -200),
        ]
    );
}
