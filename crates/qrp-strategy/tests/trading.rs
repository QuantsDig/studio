//! Paper Trading (trading.md): an advance is the Preview from the start day to the last
//! day, its journal gets one line per new last day with the next open's orders, and a
//! later run that no longer reproduces a recorded day says so.

mod common;

use common::*;
use qrp_data::View;
use qrp_strategy::{
    PreviewArea, PreviewRequest, SettingsRecord, TradingDefinition, TradingStore, advance, preview,
    providers,
};
use serde_json::Map;

/// Entry 1 while the volume is at most 5000, Exit when it is above.
const VOLUME_ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const VOLUME_EXIT: &str = "s.volume > 5000";

/// A's prices on sessions `0..=last` (open 1000, close 1000 + 100 k but `close_on_2` on
/// session 2); the volume is above 5000 (an Exit) on session 3.
fn world(last: usize, close_on_2: f64) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=last {
        let close = if k == 2 {
            close_on_2
        } else {
            1000.0 + k as f64 * 100.0
        };
        let volume = if k == 3 { 9000.0 } else { 1000.0 };
        w.row(A, k, 1000.0, close, Some(volume), Some(1.0));
    }
    w.classify(A);
    w
}

struct Paper {
    root: tempfile::TempDir,
    trading_id: String,
}

fn paper(from: &str) -> Paper {
    paper_with(from, false)
}

fn paper_with(from: &str, withholding_tax: bool) -> Paper {
    paper_full(from, withholding_tax, Default::default())
}

fn paper_full(from: &str, withholding_tax: bool, provider: providers::Provider) -> Paper {
    let root = tempfile::tempdir().unwrap();
    let saved = qrp_strategy::StrategyStore::new(root.path())
        .save(
            None,
            "出来高で売買",
            &qrp_strategy::script::lift(&definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5)),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let created = TradingStore::new(root.path())
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: from.to_owned(),
            initial_cash: "400000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider,
            settings: SettingsRecord {
                target_gross_budget_jpy: 10_000_000,
                minimum_purchasable_lots: 1,
                withholding_tax,
                budget_follows_cash: false,
                max_positions: None,
                add_buy: None,
                reserve_ratio: None,
                position_budget: None,
                account_spec: None,
            },
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    Paper {
        root,
        trading_id: created.trading_id,
    }
}

impl Paper {
    fn advance(&self, view: &View, now: &str) -> qrp_strategy::Advance {
        advance(view, self.root.path(), &self.trading_id, "build-1", now).unwrap()
    }

    fn store(&self) -> TradingStore {
        TradingStore::new(self.root.path())
    }
}

#[test]
fn an_advance_is_the_preview_from_the_start_day_and_records_the_next_opens_orders() {
    let w = world(2, 1200.0);
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let p = paper("2024-06-03");
    let advanced = p.advance(&view, "2024-06-05T10:00:00Z");
    assert_eq!(advanced.outcome, "RECORDED");
    assert_eq!(advanced.day, Some(s[2]));

    // The same Preview, run directly, gives the same result and area.
    let direct = run(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &PreviewRequest {
            sizing: providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            ..request(s[0], s[2], "400000")
        },
    );
    let kept = PreviewArea::open(&p.store().area(&p.trading_id)).unwrap();
    assert_eq!(kept.summary().unwrap(), direct.read().summary().unwrap());
    assert_eq!(
        kept.equity_curve().unwrap(),
        direct.read().equity_curve().unwrap()
    );
    assert_eq!(kept.orders().unwrap(), direct.read().orders().unwrap());

    let journal = p.store().journal(&p.trading_id).unwrap();
    assert_eq!(journal.len(), 1);
    let line = &journal[0];
    assert_eq!(line.day, "2024-06-05");
    assert_eq!(line.build_id, "build-1");
    assert_eq!(line.equity, direct.summary.result.final_equity);
    // Bought on 06-04 at 1000 the lots that 400,000 holds at the upper limit of 06-03's
    // close (1000 + 300 a share): 3 lots, still held.
    let held: Vec<(&str, u64)> = line
        .holdings
        .iter()
        .map(|h| (h.instrument_id.as_str(), h.quantity))
        .collect();
    assert_eq!(held, vec![("JP_1301", 300)]);
    assert_eq!(line.holdings[0].bars_held, 1);
    assert_eq!(line.holdings[0].entry_price, 1000.0);
    assert!(line.fills.is_empty(), "06-05 opened with no order due");
    // 06-05's Entry holds again, but the 100,000 left buys no lot at 1200: no order.
    assert!(line.next_orders.is_empty());
    assert_eq!(line.restated, None);

    // The same last day again: the latest result is refreshed, the journal is not.
    let again = p.advance(&view, "2024-06-05T11:00:00Z");
    assert_eq!(again.outcome, "UP_TO_DATE");
    assert_eq!(p.store().journal(&p.trading_id).unwrap().len(), 1);
}

#[test]
fn each_new_last_day_appends_one_line_with_the_fills_of_its_open() {
    let p = paper("2024-06-03");
    for last in [2, 3, 4] {
        let (_data, view) = world(last, 1200.0).open();
        p.advance(&view, "2024-06-10T10:00:00Z");
    }
    let journal = p.store().journal(&p.trading_id).unwrap();
    let days: Vec<&str> = journal.iter().map(|e| e.day.as_str()).collect();
    assert_eq!(days, vec!["2024-06-05", "2024-06-06", "2024-06-07"]);
    // 06-06 (session 3) has the Exit: a SELL of the 300 shares for the next open, estimated
    // at that day's close.
    let exit = &journal[1].next_orders;
    assert_eq!(exit.len(), 1);
    assert_eq!(
        (exit[0].direction.as_str(), exit[0].reason.as_str()),
        ("SELL", "EXIT_ALL")
    );
    assert_eq!(exit[0].estimated_quantity, Some(300));
    assert_eq!(exit[0].estimated_price, Some(1300.0));
    // It filled at the open of 06-07 at that day's open, and a new BUY is announced.
    let filled: Vec<(i64, f64)> = journal[2]
        .fills
        .iter()
        .map(|f| (f.quantity, f.price))
        .collect();
    assert_eq!(filled, vec![(-300, 1000.0)]);
    assert!(journal[2].holdings.is_empty());
    let buy = &journal[2].next_orders[0];
    assert_eq!(
        (buy.direction.as_str(), buy.reason.as_str()),
        ("BUY", "ENTRY_NEW")
    );
    // 400,000 of cash at the upper limit of the close 1400 (1700 a share): 2 lots.
    assert_eq!(buy.estimated_quantity, Some(200));
    assert_eq!(buy.estimated_price, Some(1400.0));
    assert!(journal.iter().all(|e| e.restated.is_none()));
}

#[test]
fn a_run_that_values_a_recorded_day_differently_says_so_and_keeps_the_line() {
    let p = paper("2024-06-03");
    let (_data, view) = world(2, 1200.0).open();
    p.advance(&view, "2024-06-05T10:00:00Z");
    let recorded = p.store().journal(&p.trading_id).unwrap()[0].clone();
    // 06-05's close is received again with another value.
    let (_data2, view2) = world(3, 1900.0).open();
    let advanced = p.advance(&view2, "2024-06-06T10:00:00Z");
    let restated = advanced.restated.expect("06-05 is valued differently");
    assert_eq!(restated.day, "2024-06-05");
    assert_eq!(restated.recorded_equity, recorded.equity);
    assert_ne!(restated.equity, Some(recorded.equity));
    let journal = p.store().journal(&p.trading_id).unwrap();
    assert_eq!(journal.len(), 2);
    assert_eq!(journal[0], recorded, "the recorded line is never rewritten");
    assert_eq!(journal[1].restated, Some(restated));
}

/// An advance to the day already recorded adds no line, so a recorded day valued differently
/// has no line to be written on: where the screen reads it (the journal) says nothing. The
/// store tells it from the latest run (`restated_now`), and a run that reproduces the record
/// takes it back.
#[test]
fn a_rerun_of_the_recorded_last_day_that_values_it_differently_is_told_where_the_screen_reads() {
    let p = paper("2024-06-03");
    let (_data, view) = world(2, 1200.0).open();
    p.advance(&view, "2024-06-05T10:00:00Z");
    let recorded = p.store().journal(&p.trading_id).unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(p.store().restated_now(&p.trading_id), None);
    // 06-05's close is received again with another value; the last day is still 06-05.
    let (_data2, view2) = world(2, 1900.0).open();
    let advanced = p.advance(&view2, "2024-06-05T20:00:00Z");
    assert_eq!(advanced.outcome, "UP_TO_DATE");
    let restated = advanced.restated.expect("06-05 is valued differently");
    // No line was added, and the recorded one is not rewritten (it says nothing).
    assert_eq!(p.store().journal(&p.trading_id).unwrap(), recorded);
    assert_eq!(p.store().restated_now(&p.trading_id), Some(restated));
    // The data is received as it was: the run reproduces the record again.
    let advanced = p.advance(&view, "2024-06-05T21:00:00Z");
    assert_eq!(advanced.restated, None);
    assert_eq!(p.store().restated_now(&p.trading_id), None);
}

#[test]
fn a_start_after_the_last_day_waits_and_a_stopped_trading_is_not_advanced() {
    let (_data, view) = world(2, 1200.0).open();
    let waiting = paper("2024-06-10");
    assert_eq!(
        waiting.advance(&view, "2024-06-05T10:00:00Z").outcome,
        "WAITING"
    );
    assert!(
        waiting
            .store()
            .journal(&waiting.trading_id)
            .unwrap()
            .is_empty()
    );

    let p = paper("2024-06-03");
    p.store()
        .stop(&p.trading_id, "2024-06-05T09:30:00Z")
        .unwrap();
    p.store()
        .stop(&p.trading_id, "2024-06-06T09:30:00Z")
        .unwrap();
    let trading = p.store().get(&p.trading_id).unwrap();
    assert_eq!(trading.stopped_at.as_deref(), Some("2024-06-05T09:30:00Z"));
    assert_eq!(p.advance(&view, "2024-06-05T10:00:00Z").outcome, "STOPPED");
    assert!(!p.store().area(&p.trading_id).exists());
}

#[test]
fn the_preview_reports_the_signals_pending_after_its_last_day() {
    let w = world(2, 1200.0);
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let area = tempfile::tempdir().unwrap();
    let summary = preview(
        &view,
        &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        &[],
        &PreviewRequest {
            sizing: providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            ..request(s[0], s[0], "400000")
        },
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap();
    // One day: the BUY of 06-03 waits for 06-04's open: 3 lots, decided at 06-03.
    assert!(summary.open_holdings.is_empty());
    assert_eq!(summary.open_orders.len(), 1);
    assert_eq!(summary.open_orders[0].estimated_quantity, Some(300));
    assert_eq!(summary.decisions.buys.pending, 1);
}

#[test]
fn an_advance_after_missed_days_catches_up_one_line_per_session() {
    // Day by day.
    let daily = paper("2024-06-03");
    for last in [2, 3, 4, 5] {
        let (_data, view) = world(last, 1200.0).open();
        daily.advance(&view, "2024-06-10T10:00:00Z");
    }
    // The batch stopped after 06-05 and ran again once 06-10 was in.
    let late = paper("2024-06-03");
    let (_data, view) = world(2, 1200.0).open();
    late.advance(&view, "2024-06-10T10:00:00Z");
    let (_data, view) = world(5, 1200.0).open();
    let advanced = late.advance(&view, "2024-06-10T10:00:00Z");
    assert_eq!((advanced.outcome, advanced.recorded), ("RECORDED", 3));
    let caught = late.store().journal(&late.trading_id).unwrap();
    let days: Vec<&str> = caught.iter().map(|e| e.day.as_str()).collect();
    assert_eq!(
        days,
        vec!["2024-06-05", "2024-06-06", "2024-06-07", "2024-06-10"]
    );
    // Each caught-up line is the line the day-by-day advances recorded (but its view).
    let same = |e: &qrp_strategy::JournalEntry| {
        let mut e = e.clone();
        e.view = 0;
        e
    };
    let by_day = daily.store().journal(&daily.trading_id).unwrap();
    assert_eq!(
        caught.iter().map(same).collect::<Vec<_>>(),
        by_day.iter().map(same).collect::<Vec<_>>()
    );
}

#[test]
fn a_last_line_cut_off_while_written_is_left_out_and_dropped_by_the_next_append() {
    let p = paper("2024-06-03");
    let (_data, view) = world(2, 1200.0).open();
    p.advance(&view, "2024-06-05T10:00:00Z");
    let path = p
        .root
        .path()
        .join("tradings")
        .join(&p.trading_id)
        .join("journal.ndjson");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, b"{\"day\":\"2024-06-06\",\"rec").unwrap();
    drop(file);
    assert_eq!(p.store().journal(&p.trading_id).unwrap().len(), 1);
    let (_data, view) = world(3, 1200.0).open();
    p.advance(&view, "2024-06-06T10:00:00Z");
    let journal = p.store().journal(&p.trading_id).unwrap();
    let days: Vec<&str> = journal.iter().map(|e| e.day.as_str()).collect();
    assert_eq!(days, vec!["2024-06-05", "2024-06-06"]);
    assert!(std::fs::read_to_string(&path).unwrap().ends_with("}\n"));
}

/// Like [`world`] but every open is above the one before (1000 + 100 k), so that the sale
/// on session 4 (the Exit is decided on session 3) gains on the buy of session 1.
fn rising_world(last: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=last {
        let price = 1000.0 + k as f64 * 100.0;
        let volume = if k == 3 { 9000.0 } else { 1000.0 };
        w.row(A, k, price, price, Some(volume), Some(1.0));
    }
    w.classify(A);
    w
}

#[test]
fn the_tax_option_of_a_paper_trading_withholds_at_the_sell_and_off_changes_nothing() {
    // Bought 300 shares at the open of 06-04 (1100), sold at the open of 06-07 (1400): a
    // gain of 90,000 → 13,783 (15.315%, cut down) + 4,500 (5%).
    let (_data, view) = rising_world(4).open();
    let off = paper_with("2024-06-03", false);
    let on = paper_with("2024-06-03", true);
    off.advance(&view, "2024-06-07T10:00:00Z");
    on.advance(&view, "2024-06-07T10:00:00Z");
    let sell = |p: &Paper| {
        let journal = p.store().journal(&p.trading_id).unwrap();
        journal.last().unwrap().fills[0].clone()
    };
    let (sold_off, sold_on) = (sell(&off), sell(&on));
    assert_eq!(
        (sold_off.quantity, sold_off.tax, sold_off.cost),
        (-300, 0.0, 0.0)
    );
    assert_eq!(
        (sold_on.quantity, sold_on.tax, sold_on.cost),
        (-300, 18283.0, 18283.0)
    );
    let summary = |p: &Paper| {
        PreviewArea::open(&p.store().area(&p.trading_id))
            .unwrap()
            .summary()
            .unwrap()
    };
    let (off_result, on_result) = (summary(&off).result, summary(&on).result);
    assert_eq!(off_result.taxes_paid, 0.0);
    assert_eq!(on_result.taxes_paid, 18283.0);
    assert_eq!(on_result.final_equity, off_result.final_equity - 18283.0);
    // The same Preview, run directly with the option, gives the Paper's result.
    let mut request = PreviewRequest {
        sizing: providers::TACHIBANA,
        provider: qrp_strategy::providers::Provider::Rate,
        ..request(day("2024-06-03"), day("2024-06-07"), "400000")
    };
    request.costs.withholding_tax = true;
    let direct = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &request);
    assert_eq!(direct.summary.result, on_result);
}

#[test]
fn a_definition_saved_before_the_tax_option_reads_as_off() {
    let record: SettingsRecord =
        serde_json::from_str(r#"{"target_gross_budget_jpy":1000000,"minimum_purchasable_lots":1}"#)
            .unwrap();
    assert!(!record.withholding_tax);
    // And an off record writes the same as before: the fill rows carry no tax either.
    let (_data, view) = rising_world(4).open();
    let p = paper_with("2024-06-03", false);
    p.advance(&view, "2024-06-07T10:00:00Z");
    let text = std::fs::read_to_string(
        p.root
            .path()
            .join("tradings")
            .join(&p.trading_id)
            .join("journal.ndjson"),
    )
    .unwrap();
    assert!(!text.contains("\"tax\""), "{text}");
    assert!(!text.contains("taxes_paid"));
}

#[test]
fn a_paper_trading_with_a_provider_charges_its_table_and_one_without_reads_as_rate() {
    // 300 shares bought at 1100 (330,000) and sold at 1400 (420,000): each order is in
    // 立花's 500,000 tier, 187 yen. Without a provider (no commission) the Paper ends 374 yen
    // higher; the same Preview run directly with the provider gives the Paper's result.
    let (_data, view) = rising_world(4).open();
    let p = paper_full("2024-06-03", false, providers::Provider::Tachibana);
    p.advance(&view, "2024-06-07T10:00:00Z");
    let result = PreviewArea::open(&p.store().area(&p.trading_id))
        .unwrap()
        .summary()
        .unwrap()
        .result;
    let rate = paper("2024-06-03");
    rate.advance(&view, "2024-06-07T10:00:00Z");
    let rate_result = PreviewArea::open(&rate.store().area(&rate.trading_id))
        .unwrap()
        .summary()
        .unwrap()
        .result;
    assert_eq!(result.final_equity, rate_result.final_equity - 374.0);
    let request = PreviewRequest {
        sizing: providers::TACHIBANA,
        provider: providers::Provider::Tachibana,
        ..request(day("2024-06-03"), day("2024-06-07"), "400000")
    };
    let direct = run(&view, &definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5), &request);
    assert_eq!(direct.summary.result, result);
    // A definition saved before the provider was chosen reads as RATE.
    let saved = serde_json::to_value(&p.store().get(&p.trading_id).unwrap().definition).unwrap();
    assert_eq!(saved["provider"], "TACHIBANA");
    let mut old = saved;
    old.as_object_mut().unwrap().remove("provider");
    let old: TradingDefinition = serde_json::from_value(old).unwrap();
    assert_eq!(old.provider, providers::Provider::Rate);
}

#[test]
fn a_deleted_trading_is_not_listed_found_or_advanced_and_its_number_is_not_reused() {
    let (_data, view) = rising_world(4).open();
    let p = paper("2024-06-03");
    let store = p.store();
    assert_eq!(store.list().unwrap().len(), 1);
    let definition = store.get(&p.trading_id).unwrap().definition;
    store.delete(&p.trading_id, "2024-06-07T10:00:00Z").unwrap();
    assert!(store.list().unwrap().is_empty());
    assert_eq!(
        store.get(&p.trading_id).unwrap_err().code,
        "TRADING_NOT_FOUND"
    );
    assert_eq!(
        store
            .delete(&p.trading_id, "2024-06-07T11:00:00Z")
            .unwrap_err()
            .code,
        "TRADING_NOT_FOUND"
    );
    let advanced = advance(
        &view,
        p.root.path(),
        &p.trading_id,
        "a",
        "2024-06-07T10:00:00Z",
    );
    assert_eq!(advanced.err().map(|e| e.code), Some("TRADING_NOT_FOUND"));
    // The files stay, and the next Trading gets the next number.
    assert!(
        p.root
            .path()
            .join("tradings")
            .join(&p.trading_id)
            .join("deleted")
            .exists()
    );
    let next = store
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            ..definition.clone()
        })
        .unwrap();
    assert_eq!(next.trading_id, "t2");
}

#[test]
fn a_definition_saved_before_the_budget_option_reads_as_the_fixed_budget() {
    let record: SettingsRecord = serde_json::from_str(
        r#"{"target_gross_budget_jpy":1000000,"minimum_purchasable_lots":5,"withholding_tax":true}"#,
    )
    .unwrap();
    assert!(!record.budget_follows_cash);
    let settings: qrp_dsl::Settings = record.clone().into();
    assert_eq!(settings.target_gross_budget_jpy, 1_000_000);
    // With the option, the run's budget has no cap; the record keeps the fixed budget.
    let follows = SettingsRecord {
        budget_follows_cash: true,
        max_positions: None,
        add_buy: None,
        reserve_ratio: None,
        ..record
    };
    let settings: qrp_dsl::Settings = follows.clone().into();
    assert_eq!(settings.target_gross_budget_jpy, qrp_dsl::NO_BUDGET_CAP);
    assert_eq!(follows.target_gross_budget_jpy, 1_000_000);
}
