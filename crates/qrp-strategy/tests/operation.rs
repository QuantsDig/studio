//! Operations: an operation advances with the very
//! `advance` of the Paper Trading, so an operation and a Trading of the same definition
//! record the same journal and area, bit for bit; a stopped operation is not advanced.

mod common;

use common::*;
use qrp_strategy::{
    AccountKind, OperationAccount, OperationDefinition, OperationStore, PreviewArea,
    SettingsRecord, SettingsRequest, TradingDefinition, TradingStore, advance, advance_operation,
};
use serde_json::Map;

const VOLUME_ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const VOLUME_EXIT: &str = "s.volume > 5000";

fn world(last: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=last {
        let close = 1000.0 + k as f64 * 100.0;
        let volume = if k == 3 { 9000.0 } else { 1000.0 };
        w.row(A, k, 1000.0, close, Some(volume), Some(1.0));
    }
    w.classify(A);
    w
}

const SETTINGS: SettingsRecord = SettingsRecord {
    target_gross_budget_jpy: 10_000_000,
    minimum_purchasable_lots: 1,
    withholding_tax: false,
    budget_follows_cash: false,
    max_positions: None,
    add_buy: None,
    reserve_ratio: None,
    position_budget: None,
    account_spec: None,
};

struct Both {
    root: tempfile::TempDir,
    trading_id: String,
    operation_id: String,
}

fn both(from: &str) -> Both {
    let root = tempfile::tempdir().unwrap();
    let saved = qrp_strategy::StrategyStore::new(root.path())
        .save(
            None,
            "出来高で売買",
            &qrp_strategy::script::lift(&definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5)),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let trading = TradingStore::new(root.path())
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: from.to_owned(),
            initial_cash: "400000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    let operation = OperationStore::new(root.path())
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: from.to_owned(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "400000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            budget_jpy: "400000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    Both {
        root,
        trading_id: trading.trading_id,
        operation_id: operation.operation_id,
    }
}

#[test]
fn an_operation_records_the_journal_and_area_of_the_same_trading_bit_for_bit() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let now = "2024-06-07T10:00:00Z";
    let paper = advance(&view, b.root.path(), &b.trading_id, "build-1", now).unwrap();
    let op = advance_operation(&view, b.root.path(), &b.operation_id, "build-1", now).unwrap();
    assert_eq!(
        (paper.outcome, paper.day, paper.recorded),
        (op.outcome, op.day, op.recorded)
    );
    assert_eq!(op.outcome, "RECORDED");

    let trading_store = TradingStore::new(b.root.path());
    let store = OperationStore::new(b.root.path());
    let (pj, oj) = (
        trading_store.journal(&b.trading_id).unwrap(),
        store.journal(&b.operation_id).unwrap(),
    );
    assert!(!pj.is_empty());
    assert_eq!(pj, oj);
    let (pa, oa) = (
        PreviewArea::open(&trading_store.area(&b.trading_id)).unwrap(),
        PreviewArea::open(&store.area(&b.operation_id)).unwrap(),
    );
    assert_eq!(pa.summary().unwrap(), oa.summary().unwrap());
    assert_eq!(pa.equity_curve().unwrap(), oa.equity_curve().unwrap());
    assert_eq!(pa.fills().unwrap(), oa.fills().unwrap());
    assert_eq!(pa.orders().unwrap(), oa.orders().unwrap());

    // A second advance on the same view is up to date for both, and neither restates.
    let again = advance_operation(&view, b.root.path(), &b.operation_id, "build-1", now).unwrap();
    assert_eq!((again.outcome, again.recorded), ("UP_TO_DATE", 0));
    assert!(store.restated_now(&b.operation_id).is_none());
    // The files are under operations/, apart from tradings/.
    assert!(b.root.path().join("operations/o1/journal.ndjson").exists());
}

#[test]
fn the_materials_of_the_effective_budget_come_from_the_latest_journal_line() {
    let w = world(2);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    assert!(store.materials(&b.operation_id).unwrap().is_none());
    advance_operation(
        &view,
        b.root.path(),
        &b.operation_id,
        "build-1",
        "2024-06-05T10:00:00Z",
    )
    .unwrap();
    let line = store.journal(&b.operation_id).unwrap().pop().unwrap();
    let (book, effective) = store.materials(&b.operation_id).unwrap().unwrap();
    assert_eq!(book.day, line.day);
    assert_eq!(book.cash, line.cash);
    assert_eq!(book.equity, line.equity);
    assert_eq!(effective.operation_cash, line.cash);
    // 3 lots bought at 1000 (the journal test of the Paper Trading): the cost held.
    assert_eq!(effective.held_cost, 300_000.0);
    assert_eq!(effective.usable, line.cash);
    assert_eq!(effective.effective, line.cash);
    assert_eq!(effective.smaller_side, "equal");
}

#[test]
fn a_stopped_operation_is_not_advanced_and_its_record_stays() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    advance_operation(
        &view,
        b.root.path(),
        &b.operation_id,
        "build-1",
        "2024-06-05T10:00:00Z",
    )
    .unwrap();
    let before = store.journal(&b.operation_id).unwrap();
    store
        .change_settings(
            &b.operation_id,
            &SettingsRequest {
                batch_enabled: Some(false),
                ..Default::default()
            },
            "2024-06-06T00:00:00Z",
            "2024-06-07",
        )
        .unwrap();
    let advanced = advance_operation(
        &view,
        b.root.path(),
        &b.operation_id,
        "build-1",
        "2024-06-07T10:00:00Z",
    )
    .unwrap();
    assert_eq!(advanced.outcome, "STOPPED");
    assert_eq!(store.journal(&b.operation_id).unwrap(), before);
}

fn row(from: &str, version: u32, source: &str) -> qrp_strategy::VersionRow {
    qrp_strategy::VersionRow {
        n: 0,
        from: from.to_owned(),
        version,
        source: source.to_owned(),
        saved_at: None,
        wanted_version: None,
        code: None,
        message: None,
        at: "2024-06-04T10:00:00Z".into(),
        build_id: "build-1".into(),
    }
}

/// The versions an operation runs by day: none recorded reads the definition's version on
/// every day (every operation made before `versions.ndjson`); rows join the end, numbered
/// from 1, and the version of a day is the last row whose `from` is not after it.
#[test]
fn the_version_of_a_day_is_the_last_row_not_after_it_and_none_means_the_definitions() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let operation = store.get(&b.operation_id).unwrap();
    let first = operation.definition.version;
    assert!(operation.versions.is_empty());
    assert!(!b.root.path().join("operations/o1/versions.ndjson").exists());
    // Read as one row of the definition's, from its first day.
    let history = operation.version_history();
    assert_eq!(history.len(), 1);
    assert_eq!(
        (
            history[0].from.as_str(),
            history[0].version,
            history[0].source.as_str()
        ),
        ("2024-06-03", first, "created")
    );
    for day in ["2024-06-03", "2024-06-28", "2030-01-01"] {
        assert_eq!(operation.version_on(day), first);
    }
    assert_eq!(operation.version_in_force(), first);
    assert!(!operation.settings_as_of(None).follow);

    store
        .append_versions(
            &b.operation_id,
            vec![
                row("2024-06-03", first, "created"),
                row("2024-06-10", first + 1, "follow"),
            ],
        )
        .unwrap();
    store
        .append_versions(
            &b.operation_id,
            vec![row("2024-06-17", first + 2, "follow")],
        )
        .unwrap();
    let operation = store.get(&b.operation_id).unwrap();
    let numbers: Vec<u32> = operation.versions.iter().map(|r| r.n).collect();
    assert_eq!(numbers, [1, 2, 3]);
    assert_eq!(operation.version_on("2024-06-03"), first);
    assert_eq!(operation.version_on("2024-06-07"), first);
    assert_eq!(operation.version_on("2024-06-10"), first + 1);
    assert_eq!(operation.version_on("2024-06-14"), first + 1);
    assert_eq!(operation.version_on("2024-06-17"), first + 2);
    assert_eq!(operation.version_in_force(), first + 2);
    // Before the first row, the definition's version.
    assert_eq!(operation.version_on("2024-05-31"), first);
}

/// An operation whose rows say the version it was made with on every day advances as one
/// with no rows: the same journal and area, bit for bit.
#[test]
fn rows_that_name_the_definitions_version_on_every_day_change_nothing_in_the_record() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let first = store.get(&b.operation_id).unwrap().definition.version;
    // The same definition, made again, with its version written down.
    let other = store
        .create(|id| {
            let mut d = store.get(&b.operation_id).unwrap().definition;
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    store
        .append_versions(
            &other.operation_id,
            vec![
                row("2024-06-03", first, "created"),
                row("2024-06-05", first, "follow"),
            ],
        )
        .unwrap();
    let now = "2024-06-07T10:00:00Z";
    let plain = advance_operation(&view, b.root.path(), &b.operation_id, "build-1", now).unwrap();
    let written =
        advance_operation(&view, b.root.path(), &other.operation_id, "build-1", now).unwrap();
    assert_eq!(
        (plain.outcome, plain.day, plain.recorded),
        (written.outcome, written.day, written.recorded)
    );
    assert_eq!(plain.outcome, "RECORDED");
    let (a, c) = (
        store.journal(&b.operation_id).unwrap(),
        store.journal(&other.operation_id).unwrap(),
    );
    assert!(!a.is_empty());
    assert_eq!(a, c);
    let (pa, pb) = (
        PreviewArea::open(&store.area(&b.operation_id)).unwrap(),
        PreviewArea::open(&store.area(&other.operation_id)).unwrap(),
    );
    assert_eq!(pa.summary().unwrap(), pb.summary().unwrap());
    assert_eq!(pa.equity_curve().unwrap(), pb.equity_curve().unwrap());
    assert_eq!(pa.fills().unwrap(), pb.fills().unwrap());
    assert_eq!(pa.orders().unwrap(), pb.orders().unwrap());
}

/// Saves `definition` as the next version of the operation's Strategy.
fn save_next(
    root: &std::path::Path,
    strategy_id: &str,
    definition: &qrp_strategy::Definition,
) -> u32 {
    qrp_strategy::StrategyStore::new(root)
        .save(
            Some(strategy_id),
            "出来高で売買",
            &qrp_strategy::script::lift(definition),
            "2024-06-04T00:00:00Z",
        )
        .unwrap()
        .version
}

fn buys_decided_on(root: &std::path::Path, operation_id: &str, day: &str) -> usize {
    let at = qrp_engine::Moment::decision(common::day(day)).to_string();
    PreviewArea::open(&OperationStore::new(root).area(operation_id))
        .unwrap()
        .orders()
        .unwrap()
        .iter()
        .filter(|o| o.decision_time == at && o.direction == "BUY")
        .count()
}

/// An operation that runs another version of the same structure from some day decides each
/// day by its version: the days before the switch are those of the first version alone.
#[test]
fn an_operation_that_switches_to_a_version_of_the_same_structure_is_advanced_by_day() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let buys = definition.version;
    // The version saved next never buys; the operation runs it first and the buying one from
    // 06-05.
    let never = save_next(
        b.root.path(),
        &definition.strategy_id,
        &common::definition("digital_score(s.volume, 0, 500)", VOLUME_EXIT, 0.5),
    );
    let rows = || {
        vec![
            row("2024-06-03", never, "created"),
            row("2024-06-05", buys, "follow"),
        ]
    };
    let other = store
        .create(|id| {
            let mut d = definition.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    store.append_versions(&other.operation_id, rows()).unwrap();
    let now = "2024-06-07T10:00:00Z";
    let plain = advance_operation(&view, b.root.path(), &b.operation_id, "build-1", now).unwrap();
    let switched =
        advance_operation(&view, b.root.path(), &other.operation_id, "build-1", now).unwrap();
    assert_eq!((plain.outcome, switched.outcome), ("RECORDED", "RECORDED"));
    // The buying version alone buys on 06-03; run as the second it buys on its first day,
    // 06-05, and the version before it buys nothing.
    assert_eq!(
        buys_decided_on(b.root.path(), &b.operation_id, "2024-06-03"),
        1
    );
    for day in ["2024-06-03", "2024-06-04"] {
        assert_eq!(buys_decided_on(b.root.path(), &other.operation_id, day), 0);
    }
    assert_eq!(
        buys_decided_on(b.root.path(), &other.operation_id, "2024-06-05"),
        1
    );
    // Advancing day by day gives the same record as advancing at once (the daily run and the
    // run of the whole period agree).
    let daily = store
        .create(|id| {
            let mut d = definition.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    store.append_versions(&daily.operation_id, rows()).unwrap();
    for end in ["2024-06-05", "2024-06-06", "2024-06-07"] {
        let (_data, partial) = world_until(end).open();
        advance_operation(&partial, b.root.path(), &daily.operation_id, "build-1", now).unwrap();
    }
    // Each day's advance reproduced the days recorded before it (nothing restated), and the
    // last day's line is the one of the advance at once.
    let (daily_lines, once) = (
        store.journal(&daily.operation_id).unwrap(),
        store.journal(&other.operation_id).unwrap(),
    );
    assert_eq!(daily_lines.len(), 3);
    assert!(daily_lines.iter().all(|line| line.restated.is_none()));
    assert_eq!(daily_lines.last(), once.last());
}

/// The sessions of [`world`] up to `last` (a date).
fn world_until(last: &str) -> World {
    let w = world(4);
    let n = w
        .sessions
        .iter()
        .position(|d| d.to_string() == last)
        .unwrap();
    world(n)
}

/// A version of another structure is refused before anything is recorded.
#[test]
fn an_operation_that_switches_to_a_version_of_another_structure_is_not_advanced() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let mut held = common::definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    held.exit_held = Some("position.bars_held >= 2".into());
    let second = save_next(b.root.path(), &definition.strategy_id, &held);
    store
        .append_versions(&b.operation_id, vec![row("2024-06-05", second, "follow")])
        .unwrap();
    let error = advance_operation(
        &view,
        b.root.path(),
        &b.operation_id,
        "build-1",
        "2024-06-07T10:00:00Z",
    )
    .unwrap_err();
    assert_eq!(error.code, "STRATEGY_VERSION_STRUCTURE_DIFFERS");
    assert!(store.journal(&b.operation_id).unwrap().is_empty());
}

/// Saves `definition` as the next version of the Strategy, at `saved_at` (UTC, RFC 3339).
fn save_at(
    root: &std::path::Path,
    strategy_id: &str,
    definition: &qrp_strategy::Definition,
    saved_at: &str,
) -> u32 {
    qrp_strategy::StrategyStore::new(root)
        .save(
            Some(strategy_id),
            "出来高で売買",
            &qrp_strategy::script::lift(definition),
            saved_at,
        )
        .unwrap()
        .version
}

/// Makes the operation follow its Strategy from `effective_from`, as the settings API does.
fn follow_from(root: &std::path::Path, operation_id: &str, effective_from: &str) {
    let changed = OperationStore::new(root)
        .change_settings(
            operation_id,
            &SettingsRequest {
                follow: Some(true),
                ..SettingsRequest::default()
            },
            "2024-06-02T00:00:00Z",
            effective_from,
        )
        .unwrap();
    let change = changed.history.last().unwrap();
    assert_eq!(change.changes["follow"], serde_json::json!([false, true]));
    assert_eq!(change.source, "manual");
    assert!(changed.settings_as_of(None).follow);
    assert!(!changed.settings_as_of(Some("2024-01-01")).follow);
}

/// The sessions of [`world`] (06-03 to 06-12) up to `last`.
fn world_to(last: &str) -> World {
    let full = world(7);
    let n = full
        .sessions
        .iter()
        .position(|d| d.to_string() == last)
        .unwrap();
    world(n)
}

/// Advances the operation to each of `days` in turn, as the daily batch does.
fn advance_through(root: &std::path::Path, operation_id: &str, days: &[&str]) {
    for day in days {
        let (_data, view) = world_to(day).open();
        advance_operation(&view, root, operation_id, "build-1", "2024-06-13T10:00:00Z").unwrap();
    }
}

fn rows_of(root: &std::path::Path, operation_id: &str) -> Vec<qrp_strategy::VersionRow> {
    OperationStore::new(root).versions(operation_id).unwrap()
}

const DAYS: [&str; 8] = [
    "2024-06-04",
    "2024-06-05",
    "2024-06-06",
    "2024-06-07",
    "2024-06-10",
    "2024-06-11",
    "2024-06-12",
    "2024-06-12",
];

/// An operation that follows its Strategy switches to the version saved before 18:00 JST on a
/// judgment day from that day, a version saved after it from the next day; the row is written
/// before the day is run, once, and the daily record equals the one given the same rows at once.
#[test]
fn a_following_operation_writes_the_row_of_a_newly_saved_version_for_the_right_day() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let buys = definition.version;
    // 18:30 JST on 06-05: decides 06-06 and after.
    let never = save_at(
        b.root.path(),
        &definition.strategy_id,
        &common::definition("digital_score(s.volume, 0, 500)", VOLUME_EXIT, 0.5),
        "2024-06-05T09:30:00Z",
    );
    follow_from(b.root.path(), &b.operation_id, "2024-06-03");
    // An operation that does not follow gets no row.
    let still = store
        .create(|id| {
            let mut d = definition.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    advance_through(b.root.path(), &b.operation_id, &DAYS[..4]);
    advance_through(b.root.path(), &still.operation_id, &DAYS[..4]);
    assert!(rows_of(b.root.path(), &still.operation_id).is_empty());

    let rows = rows_of(b.root.path(), &b.operation_id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let first = &rows[0];
    assert_eq!(
        (
            first.n,
            first.from.as_str(),
            first.version,
            first.source.as_str()
        ),
        (1, "2024-06-06", never, "follow")
    );
    assert_eq!(first.saved_at.as_deref(), Some("2024-06-05T09:30:00Z"));
    assert_eq!(first.wanted_version, None);

    // Advancing again writes nothing; every day reproduced the record before it.
    advance_through(b.root.path(), &b.operation_id, &DAYS[3..4]);
    assert_eq!(rows_of(b.root.path(), &b.operation_id).len(), 1);
    let journal = store.journal(&b.operation_id).unwrap();
    assert_eq!(journal.len(), 4);
    assert!(journal.iter().all(|line| line.restated.is_none()));

    // The same rows given at once make the same last line.
    let given = store
        .create(|id| {
            let mut d = definition.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    store
        .append_versions(
            &given.operation_id,
            vec![
                row("2024-06-03", buys, "created"),
                row("2024-06-06", never, "follow"),
            ],
        )
        .unwrap();
    advance_through(b.root.path(), &given.operation_id, &DAYS[3..4]);
    assert_eq!(
        store.journal(&given.operation_id).unwrap().last(),
        journal.last()
    );
}

/// An operation made to follow at its creation switches as one told to later does; once the
/// follow is turned off, it stays on the version in force and a version saved later is not
/// switched to. Days already recorded do not change either way.
#[test]
fn a_follow_from_creation_switches_and_turning_it_off_keeps_the_version_in_force() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let made = store
        .follow_from_creation(&b.operation_id, &definition.created_at, &definition.from)
        .unwrap();
    let change = made.history.last().unwrap();
    assert_eq!(
        (
            change.n,
            change.source.as_str(),
            change.effective_from.as_str()
        ),
        (2, "created", definition.from.as_str())
    );
    assert!(made.settings_as_of(Some(&definition.from)).follow);
    // Saved at 18:30 JST on 06-05: decides 06-06 and after.
    let second = save_at(
        b.root.path(),
        &definition.strategy_id,
        &common::definition("digital_score(s.volume, 0, 500)", VOLUME_EXIT, 0.5),
        "2024-06-05T09:30:00Z",
    );
    advance_through(b.root.path(), &b.operation_id, &DAYS[..4]);
    let rows = rows_of(b.root.path(), &b.operation_id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (
            rows[0].from.as_str(),
            rows[0].version,
            rows[0].source.as_str()
        ),
        ("2024-06-06", second, "follow")
    );
    // Off from 06-10: the version saved on 06-07 is not switched to, and `second` goes on.
    store
        .change_settings(
            &b.operation_id,
            &SettingsRequest {
                follow: Some(false),
                ..SettingsRequest::default()
            },
            "2024-06-07T12:00:00Z",
            "2024-06-10",
        )
        .unwrap();
    save_at(
        b.root.path(),
        &definition.strategy_id,
        &common::definition("digital_score(s.volume, 0, 700)", VOLUME_EXIT, 0.5),
        "2024-06-07T12:30:00Z",
    );
    let before = store.journal(&b.operation_id).unwrap();
    advance_through(b.root.path(), &b.operation_id, &DAYS[4..]);
    assert_eq!(rows_of(b.root.path(), &b.operation_id).len(), 1);
    let operation = store.get(&b.operation_id).unwrap();
    assert_eq!(operation.version_in_force(), second);
    assert!(!operation.settings_as_of(None).follow);
    let journal = store.journal(&b.operation_id).unwrap();
    assert_eq!(journal.len(), 7);
    assert_eq!(&journal[..4], &before[..]);
    assert!(journal.iter().all(|line| line.restated.is_none()));
}

/// A version that cannot be switched to leaves the version in force going on, with one row
/// that says what was wanted and why, however many days it waits; a version that can be
/// switched to later is followed.
#[test]
fn a_following_operation_writes_one_fallback_row_for_a_version_that_cannot_run() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let buys = definition.version;
    let mut held = common::definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    held.exit_held = Some("position.bars_held >= 2".into());
    let different = save_at(
        b.root.path(),
        &definition.strategy_id,
        &held,
        "2024-06-05T00:00:00Z",
    );
    follow_from(b.root.path(), &b.operation_id, "2024-06-03");
    advance_through(b.root.path(), &b.operation_id, &DAYS[..4]);

    let rows = rows_of(b.root.path(), &b.operation_id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(
        (row.from.as_str(), row.version, row.source.as_str()),
        ("2024-06-05", buys, "fallback")
    );
    assert_eq!(row.wanted_version, Some(different));
    assert_eq!(
        row.code.as_deref(),
        Some("STRATEGY_VERSION_STRUCTURE_DIFFERS")
    );
    assert!(row.message.as_deref().is_some_and(|m| !m.is_empty()));

    // The next version has the structure in force: followed from the day it is saved.
    let never = save_at(
        b.root.path(),
        &definition.strategy_id,
        &common::definition("digital_score(s.volume, 0, 500)", VOLUME_EXIT, 0.5),
        "2024-06-10T00:00:00Z",
    );
    advance_through(b.root.path(), &b.operation_id, &DAYS[4..]);
    let rows = rows_of(b.root.path(), &b.operation_id);
    let seen: Vec<(&str, u32, &str)> = rows
        .iter()
        .map(|r| (r.from.as_str(), r.version, r.source.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("2024-06-05", buys, "fallback"),
            ("2024-06-10", never, "follow")
        ]
    );
    assert!(
        store
            .journal(&b.operation_id)
            .unwrap()
            .iter()
            .all(|line| line.restated.is_none())
    );
}

/// The declaration of the series `mock.visits.v1` (an entity named by a key), for the worlds
/// of the tests that read it.
fn visits() -> qrp_data::Declaration {
    qrp_data::Declaration {
        provider: "mock".to_owned(),
        dataset: "visits".to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: qrp_data::PeriodKind::Date,
        fields: vec![qrp_data::DeclaredField {
            name: "n".to_owned(),
            kind: qrp_data::FieldKind::Integer,
            unit: None,
        }],
        availability: qrp_data::Availability::Instant,
        sealed: false,
    }
}

/// `batches` rows of the series for the key X: the first period is 2024-06-03 and each row is
/// the next day's, received at 08:00 UTC the day after its period (before 18:00 JST).
fn visit_rows(batches: u64) -> Vec<qrp_data::DeclaredRow> {
    let first = qrp_data::Date::parse("2024-06-03").unwrap().0 as i64;
    (0..batches)
        .map(|k| {
            let at = (first + k as i64 + 1) * 86_400_000_000 + 8 * 3_600_000_000;
            qrp_data::DeclaredRow {
                entity: "X".to_owned(),
                period: first + k as i64,
                period_end: None,
                published_at: Some(at),
                fetched_at: at,
                batch: k + 1,
                usable_from: Some(at),
                fields: vec![Some(qrp_data::FieldValue::Integer(5 + k as i64))],
            }
        })
        .collect()
}

/// [`world_to`] with the series `mock.visits.v1` holding `batches` rows.
fn world_with_visits(last: &str, batches: u64) -> World {
    let mut w = world_to(last);
    w.declared(visits(), visit_rows(batches));
    w
}

/// An operation that follows its Strategy adopts a version that reads a series a provider
/// declared (`import alt`, 旧番号 1820): the journal line of each advance of such a version says what
/// the series held in the view of the advance (the rows, the last receipt, a fingerprint), a
/// line of a version that reads none has no such key, and rows added to the series change the
/// mark of the next advance and not the lines already written.
#[test]
fn a_following_operation_adopts_a_version_that_reads_a_declared_series_and_marks_its_journal() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let mut reads = common::definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5);
    reads.declarations = format!(
        "{}\nimport alt mock.visits.v1 key X max_age none as f",
        reads.declarations
    );
    reads.entry = "if(f.n > 0, digital_score(s.volume, 0, 5000), 0)".into();
    let alt = save_at(
        b.root.path(),
        &definition.strategy_id,
        &reads,
        "2024-06-05T00:00:00Z",
    );
    follow_from(b.root.path(), &b.operation_id, "2024-06-03");
    let advance = |day: &str, batches: u64| {
        let (_data, view) = world_with_visits(day, batches).open();
        advance_operation(
            &view,
            b.root.path(),
            &b.operation_id,
            "build-1",
            "2024-06-13T10:00:00Z",
        )
        .unwrap();
    };
    for day in &DAYS[..2] {
        advance(day, 3);
    }
    // The version that reads the series is in force from 06-05 (nothing is refused).
    let rows = rows_of(b.root.path(), &b.operation_id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(
        (
            row.from.as_str(),
            row.version,
            row.source.as_str(),
            row.code.as_deref()
        ),
        ("2024-06-05", alt, "follow", None),
        "{rows:?}"
    );
    let journal = store.journal(&b.operation_id).unwrap();
    let on = |day: &str| journal.iter().find(|line| line.day == day).unwrap();
    // 06-04 was computed by the version that reads no series: no mark. 06-05 was by the one
    // that does.
    assert!(on("2024-06-04").data_series.is_none());
    let mark = on("2024-06-05").data_series.clone().unwrap();
    let list = mark.as_array().unwrap();
    assert_eq!(list.len(), 1, "{mark}");
    assert_eq!(list[0]["relation"], "mock.visits.v1");
    assert_eq!(list[0]["read"], serde_json::json!({"key": "X"}));
    assert_eq!(list[0]["rows"], 3);
    let before = list[0]["fingerprint"].clone();
    // Two more rows arrive; the next day's line says so, and the lines written stay as they were.
    advance(DAYS[2], 5);
    let later = store.journal(&b.operation_id).unwrap();
    let next = later.iter().find(|line| line.day == "2024-06-06").unwrap();
    let after = &next.data_series.clone().unwrap()[0];
    assert_eq!(after["rows"], 5);
    assert_ne!(after["fingerprint"], before);
    let again = later.iter().find(|line| line.day == "2024-06-05").unwrap();
    assert_eq!(
        again.data_series.as_ref(),
        Some(&mark),
        "a line written is not rewritten"
    );
}

/// A journal line written before the mark was kept (no `data_series`) reads as it was, and a
/// line without the mark is written without the key (an earlier build reads the file).
#[test]
fn a_journal_line_without_the_series_mark_is_read_and_written_as_before() {
    let b = both("2024-06-03");
    advance_through(b.root.path(), &b.operation_id, &DAYS[..2]);
    let path = b
        .root
        .path()
        .join("operations")
        .join(&b.operation_id)
        .join("journal.ndjson");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.is_empty() && !text.contains("data_series"), "{text}");
    let journal = OperationStore::new(b.root.path())
        .journal(&b.operation_id)
        .unwrap();
    assert!(journal.iter().all(|line| line.data_series.is_none()));
    // A line of an earlier build (the same keys without `data_series`) is the same line.
    let first: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert!(first.get("data_series").is_none());
    let line: qrp_strategy::JournalEntry = serde_json::from_value(first).unwrap();
    assert_eq!(line, journal[0]);
}

/// A definition that reads the parameter `$vmax` (the volume below which it buys).
fn with_vmax() -> qrp_strategy::Definition {
    let mut d = common::definition("digital_score(s.volume, 0, $vmax)", VOLUME_EXIT, 0.5);
    d.declarations = format!("$vmax:5000\n{}", d.declarations);
    d
}

/// An operation of `with_vmax` from 06-03, holding `vmax = 5000`.
fn parameterized(root: &std::path::Path) -> qrp_strategy::OperationDefinition {
    let saved = qrp_strategy::StrategyStore::new(root)
        .save(
            None,
            "出来高で売買",
            &qrp_strategy::script::lift(&with_vmax()),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let mut held = Map::new();
    held.insert("vmax".into(), 5000.into());
    OperationStore::new(root)
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: held.clone(),
            from: "2024-06-03".into(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "400000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            budget_jpy: "400000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
}

fn change_parameters(
    store: &OperationStore,
    operation_id: &str,
    given: serde_json::Value,
    effective_from: &str,
) -> Result<qrp_strategy::Operation, qrp_strategy::TradingError> {
    store.change_settings(
        operation_id,
        &SettingsRequest {
            parameters: given.as_object().cloned(),
            ..SettingsRequest::default()
        },
        "2024-06-03T10:00:00Z",
        effective_from,
    )
}

/// A change of a parameter applies from its judgment day on: the days before it are decided
/// under the old value, the run is the same whether it advances day by day or at once, and a
/// change the version cannot bind (an undeclared name, a value of another type) is refused with
/// nothing written.
#[test]
fn a_parameter_change_applies_from_its_judgment_day() {
    let root = tempfile::tempdir().unwrap();
    let store = OperationStore::new(root.path());
    // Holding vmax = 500 (it never buys); the other is changed to 5000 from 06-05 (it buys).
    let mut never = parameterized(root.path());
    never.parameters.insert("vmax".into(), 500.into());
    let reference = store
        .create(|id| {
            let mut d = never.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();
    let changing = store
        .create(|id| {
            let mut d = never.clone();
            d.operation_id = id.to_owned();
            d
        })
        .unwrap();

    for (given, why) in [
        (serde_json::json!({"nope": 1}), "undeclared"),
        (serde_json::json!({"vmax": true}), "type"),
    ] {
        let error =
            change_parameters(&store, &changing.operation_id, given, "2024-06-05").expect_err(why);
        assert_eq!(error.code, "OPERATION_PARAMETER_REJECTED", "{why}");
    }
    assert!(store.history(&changing.operation_id).unwrap().is_empty());

    // A value the operation already holds changes nothing.
    change_parameters(
        &store,
        &changing.operation_id,
        serde_json::json!({"vmax": 500}),
        "2024-06-05",
    )
    .unwrap();
    assert!(store.history(&changing.operation_id).unwrap().is_empty());

    let operation = change_parameters(
        &store,
        &changing.operation_id,
        serde_json::json!({"vmax": 5000}),
        "2024-06-05",
    )
    .unwrap();
    let vmax = |day: Option<&str>| operation.settings_as_of(day).parameters["vmax"].clone();
    assert_eq!(vmax(Some("2024-06-04")), 500);
    assert_eq!(vmax(Some("2024-06-05")), 5000);
    assert_eq!(vmax(None), 5000);

    advance_through(root.path(), &reference.operation_id, &DAYS[..4]);
    advance_through(root.path(), &changing.operation_id, &DAYS[..4]);
    let (a, c) = (
        store.journal(&reference.operation_id).unwrap(),
        store.journal(&changing.operation_id).unwrap(),
    );
    assert_eq!((a.len(), c.len()), (4, 4));
    // The day before the change is the same; from its day the new value buys, the old one does
    // not, and each day's advance reproduced the record before it.
    assert_eq!(a[..1], c[..1]);
    assert!(c.iter().all(|line| line.restated.is_none()));
    let buys = |id: &str, day| buys_decided_on(root.path(), id, day);
    for day in ["2024-06-03", "2024-06-04"] {
        assert_eq!(buys(&changing.operation_id, day), 0, "{day}");
    }
    assert_eq!(buys(&changing.operation_id, "2024-06-05"), 1);
    assert_eq!(buys(&reference.operation_id, "2024-06-05"), 0);
}

/// A followed version that declares a parameter the operation does not hold gets the declared
/// default, written to the settings history on the day it is followed; a version that no longer
/// declares one the operation uses is not switched to by itself (the value would stop having
/// any effect without a word): it waits, and a person who has seen the plan switches to it.
#[test]
fn following_a_version_that_declares_new_parameters_writes_their_defaults() {
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let definition = store.get(&b.operation_id).unwrap().definition;
    let declares = save_at(
        b.root.path(),
        &definition.strategy_id,
        &with_vmax(),
        "2024-06-05T00:00:00Z",
    );
    let drops = save_at(
        b.root.path(),
        &definition.strategy_id,
        &common::definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5),
        "2024-06-10T00:00:00Z",
    );
    follow_from(b.root.path(), &b.operation_id, "2024-06-03");
    advance_through(b.root.path(), &b.operation_id, &DAYS[..5]);

    let operation = store.get(&b.operation_id).unwrap();
    let seen: Vec<(&str, u32, &str)> = operation
        .versions
        .iter()
        .map(|r| (r.from.as_str(), r.version, r.source.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("2024-06-05", declares, "follow"),
            ("2024-06-10", declares, "fallback")
        ]
    );
    let waiting = operation.versions.last().unwrap();
    assert_eq!(waiting.wanted_version, Some(drops));
    assert_eq!(waiting.code.as_deref(), Some("OPERATION_PARAMETER_DROPPED"));
    assert!(waiting.message.as_deref().unwrap().contains("$vmax"));
    // The default is written on the day of the version that declares it, by the follow rule.
    let fill = operation
        .history
        .iter()
        .find(|c| c.changes.contains_key("parameters"))
        .expect("the default is written down");
    assert_eq!(
        (fill.effective_from.as_str(), fill.source.as_str()),
        ("2024-06-05", "follow")
    );
    assert_eq!(
        operation
            .settings_as_of(Some("2024-06-04"))
            .parameters
            .get("vmax"),
        None
    );
    assert_eq!(
        operation.settings_as_of(Some("2024-06-05")).parameters["vmax"],
        5000
    );
    let journal = store.journal(&b.operation_id).unwrap();
    assert_eq!(journal.len(), 5);
    assert!(journal.iter().all(|line| line.restated.is_none()));

    // The plan of the switch says what is dropped; nothing is written by it.
    let none = Map::new();
    let plan = store.switch_plan(&b.operation_id, &none).unwrap();
    assert_eq!((plan.in_force, plan.latest), (declares, drops));
    let switch = plan.outcome.unwrap().unwrap();
    assert_eq!(
        switch.dropped,
        [("vmax".to_owned(), qrp_dsl::ParamValue::Int(5000))]
    );
    assert!(switch.carried.is_empty() && switch.filled.is_empty());
    assert_eq!(store.get(&b.operation_id).unwrap(), operation);
    // A name the new version does not declare cannot be given a value.
    let mut wrong = Map::new();
    wrong.insert("vmax".into(), serde_json::json!(1));
    assert_eq!(
        store
            .switch_version(
                &b.operation_id,
                &wrong,
                "2024-06-10T10:00:00Z",
                "2024-06-11",
                "b"
            )
            .unwrap_err()
            .code,
        "OPERATION_PARAMETER_REJECTED"
    );
    // The switch a person makes: a `manual` row from the next day, the days before unchanged,
    // and the operation waits for nothing.
    let switched = store
        .switch_version(
            &b.operation_id,
            &none,
            "2024-06-10T10:00:00Z",
            "2024-06-11",
            "b",
        )
        .unwrap();
    let last = switched.versions.last().unwrap();
    assert_eq!(
        (last.from.as_str(), last.version, last.source.as_str()),
        ("2024-06-11", drops, "manual")
    );
    assert_eq!(switched.waiting_version(), None);
    assert_eq!(switched.version_on("2024-06-10"), declares);
    assert_eq!(switched.version_in_force(), drops);
    advance_through(b.root.path(), &b.operation_id, &DAYS[5..]);
    let after = store.journal(&b.operation_id).unwrap();
    assert_eq!(after.len(), 7);
    assert_eq!(&after[..5], &journal[..]);
    assert!(after.iter().all(|line| line.restated.is_none()));
    assert_eq!(store.versions(&b.operation_id).unwrap().len(), 3);
    // Nothing newer is left to switch to.
    assert_eq!(
        store
            .switch_version(
                &b.operation_id,
                &none,
                "2024-06-12T10:00:00Z",
                "2024-06-13",
                "b"
            )
            .unwrap_err()
            .code,
        "OPERATION_SWITCH_REFUSED"
    );
}

fn operation_with(root: &std::path::Path, from: &str, settings: SettingsRecord) -> String {
    let saved = qrp_strategy::StrategyStore::new(root)
        .save(
            None,
            "出来高で売買",
            &qrp_strategy::script::lift(&definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5)),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    OperationStore::new(root)
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: from.to_owned(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "400000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: settings.clone(),
            budget_jpy: "400000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap()
        .operation_id
}

#[test]
fn a_record_without_a_holding_rule_reads_and_writes_as_before() {
    let old = r#"{"target_gross_budget_jpy":10000000,"minimum_purchasable_lots":1,"withholding_tax":false,"budget_follows_cash":false}"#;
    let record: SettingsRecord = serde_json::from_str(old).unwrap();
    assert_eq!((record.add_buy, record.reserve_ratio), (None, None));
    assert_eq!(record, SETTINGS);
    // Written without the keys: every record of an operation without a rule is what it was.
    assert_eq!(serde_json::to_string(&record).unwrap(), old);
    let ruled = SETTINGS.with_holding(Some(qrp_strategy::AddBuyRule::Forbid), Some(0.25));
    let text = serde_json::to_string(&ruled).unwrap();
    assert!(text.contains(r#""add_buy":"forbid""#) && text.contains(r#""reserve_ratio":0.25"#));
    assert_eq!(
        serde_json::from_str::<SettingsRecord>(&text).unwrap(),
        ruled
    );
    let lots = SETTINGS.with_holding(Some(qrp_strategy::AddBuyRule::Lots), None);
    let text = serde_json::to_string(&lots).unwrap();
    assert!(text.contains(r#""add_buy":"lots""#) && !text.contains("reserve_ratio"));
    assert_eq!(serde_json::from_str::<SettingsRecord>(&text).unwrap(), lots);
}

#[test]
fn merge_without_a_reserve_records_the_journal_of_the_legacy_rule_and_forbid_runs() {
    let w = world(6);
    let (_data, view) = w.open();
    let root = tempfile::tempdir().unwrap();
    let legacy = operation_with(root.path(), "2024-06-03", SETTINGS);
    let merge = operation_with(
        root.path(),
        "2024-06-03",
        SETTINGS.with_holding(Some(qrp_strategy::AddBuyRule::Merge), None),
    );
    let forbid = operation_with(
        root.path(),
        "2024-06-03",
        SETTINGS.with_holding(Some(qrp_strategy::AddBuyRule::Forbid), Some(0.1)),
    );
    let now = "2024-06-10T10:00:00Z";
    for id in [&legacy, &merge, &forbid] {
        let advanced = advance_operation(&view, root.path(), id, "build-1", now).unwrap();
        assert_eq!(advanced.outcome, "RECORDED", "{id}");
    }
    let store = OperationStore::new(root.path());
    let journal = |id: &str| store.journal(id).unwrap();
    assert!(!journal(&legacy).is_empty());
    assert_eq!(journal(&legacy), journal(&merge));
    let (a, b) = (
        PreviewArea::open(&store.area(&legacy)).unwrap(),
        PreviewArea::open(&store.area(&merge)).unwrap(),
    );
    assert_eq!(a.fills().unwrap(), b.fills().unwrap());
    assert_eq!(a.equity_curve().unwrap(), b.equity_curve().unwrap());
}

#[test]
fn a_bound_operation_runs_as_the_virtual_one_and_keeps_its_next_orders_in_its_ledger() {
    let w = world(4);
    let (_data, view) = w.open();
    let b = both("2024-06-03");
    let store = OperationStore::new(b.root.path());
    let twin = store.get(&b.operation_id).unwrap().definition;
    let bound = store
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            account: OperationAccount {
                kind: AccountKind::Bound,
                account_id: Some("a1".into()),
                initial_cash: "400000".into(),
            },
            ..twin.clone()
        })
        .unwrap();
    let now = "2024-06-07T10:00:00Z";
    advance_operation(&view, b.root.path(), &b.operation_id, "build-1", now).unwrap();
    advance_operation(&view, b.root.path(), &bound.operation_id, "build-1", now).unwrap();
    // The computation is the same: the account only receives its orders.
    assert_eq!(
        store.journal(&b.operation_id).unwrap(),
        store.journal(&bound.operation_id).unwrap()
    );
    let summary = PreviewArea::open(&store.area(&bound.operation_id))
        .unwrap()
        .summary()
        .unwrap();
    assert!(
        !summary.open_orders.is_empty(),
        "the world ends on a decision"
    );
    let day = &summary.decision_end[..10];
    let ledger = store.ledger(&bound.operation_id).unwrap();
    assert_eq!(ledger.len(), summary.open_orders.len());
    for (n, (row, order)) in ledger.iter().zip(&summary.open_orders).enumerate() {
        assert_eq!(row.n, n as u64 + 1);
        assert_eq!(row.kind, qrp_strategy::LedgerKind::Proposed);
        assert_eq!(row.decision_day, day);
        assert_eq!(row.instrument_id, order.instrument_id);
        assert_eq!(
            row.client_id,
            qrp_strategy::bound_client_id(&bound.operation_id, day, &order.instrument_id, row.side)
        );
        // Nothing is really held yet and the allotment covers the BUY.
        assert_eq!(Some(row.quantity), order.estimated_quantity);
        assert_eq!(row.note, Some(qrp_strategy::BoundNote::AsComputed));
    }
    // The same night again proposes nothing twice; a virtual operation has no ledger.
    advance_operation(&view, b.root.path(), &bound.operation_id, "build-1", now).unwrap();
    assert_eq!(store.ledger(&bound.operation_id).unwrap(), ledger);
    assert_eq!(store.ledger(&b.operation_id).unwrap(), []);
    assert!(
        !b.root
            .path()
            .join("operations")
            .join(&b.operation_id)
            .join("ledger.ndjson")
            .exists()
    );

    // The ledger alone says what is really held: fills change it, proposals do not.
    let mut filled = ledger[0].clone();
    filled.kind = qrp_strategy::LedgerKind::Filled;
    filled.price = Some("1000.5".into());
    filled.fee = Some("55".into());
    let mut rows = ledger.clone();
    rows.push(filled.clone());
    let book = qrp_strategy::ledger_book(&rows, 400_000.0);
    let cost = filled.quantity as f64 * 1000.5 + 55.0;
    assert_eq!(book.held.get(&filled.instrument_id), Some(&filled.quantity));
    assert_eq!((book.cash, book.fills), (400_000.0 - cost, 1));
    assert_eq!(qrp_strategy::ledger_book(&ledger, 400_000.0).held.len(), 0);

    // A choice is the order's last line: held over, and taken back.
    let mut held_over = ledger[0].clone();
    held_over.kind = qrp_strategy::LedgerKind::Skipped;
    held_over.reason = Some(qrp_strategy::LEDGER_HELD_OVER.into());
    let mut rows = ledger.clone();
    rows.push(held_over.clone());
    assert_eq!(
        qrp_strategy::ledger_held_over(&rows),
        [ledger[0].instrument_id.clone()]
    );
    rows.push(ledger[0].clone());
    assert_eq!(qrp_strategy::ledger_held_over(&rows), Vec::<String>::new());
    let mut passed = held_over;
    passed.reason = Some(qrp_strategy::LEDGER_PASSED.into());
    assert_eq!(
        qrp_strategy::ledger_held_over(&[passed]),
        Vec::<String>::new()
    );
}
