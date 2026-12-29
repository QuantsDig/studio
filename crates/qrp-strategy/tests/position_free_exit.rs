//! An Exit whose terms the market alone decides, next to `exit_held` or `exit1` (旧Issue 1692):
//! `exit` and `exit_held` are one expression, `exit | exit_held`, and a run of two or more
//! neighbouring terms that read no `position` at its head used to be folded into one market
//! subexpression, whose terms were then never evaluated; the held decision of the day loop
//! (Preview, a sweep, a Paper Trading, an operation) stopped on `evaluated with the root` the
//! first day an instrument was held. Every form here runs to the end on each way a run is
//! made, and sells where `!(!a & !b)` (De Morgan, the same truth table over known and unknown
//! cells, and no `|` chain to fold) does.

mod common;

use common::*;
use qrp_dsl::ParamValue;
use qrp_strategy::{
    AccountKind, Definition, OperationAccount, OperationDefinition, OperationStore, PreviewArea,
    PreviewSet, Progress, SettingsRecord, TradingDefinition, TradingStore, advance,
    advance_operation, preview_sets,
};
use serde_json::Map;
use std::ops::ControlFlow;

/// Entry holds on the first session (volume 1000, at most 1500) and not after (3000).
const ENTRY: &str = "digital_score(s.volume, 0, 1500)";

/// A's rows: the close rises by 1 a session from 10, the volume is 1000 on the first session and
/// 3000 on the others.
fn world(last: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=last {
        let volume = if k == 0 { 1000.0 } else { 3000.0 };
        w.row(
            A,
            k,
            10.0 + k as f64,
            10.0 + k as f64,
            Some(volume),
            Some(1.0),
        );
    }
    w.classify(A);
    w
}

/// Terms: two of the market that hold from the second session (`UP`, `BIG`), one that holds
/// from the fourth (`LATE`), one that never holds (`NEVER`), and one that reads the position
/// (`HELD`: held two sessions).
const UP: &str = "s.volume > 2500";
const BIG: &str = "s.close > 10.5";
const LATE: &str = "s.close > 12.5";
const NEVER: &str = "s.close < 0";
const HELD: &str = "position.bars_held >= 2";
const NEVER_HELD: &str = "position.bars_held >= 100";

/// `a | b` of the market, and the same truth table without a `|`.
fn either(a: &str, b: &str) -> (String, String) {
    (format!("{a} | {b}"), format!("!(!({a}) & !({b}))"))
}

struct Form {
    label: &'static str,
    exit: String,
    held: String,
    exit1: Option<String>,
    /// The same Exit written without a `|` of terms of the market that are next to each other.
    exit_ref: String,
    held_ref: String,
    exit1_ref: Option<String>,
}

fn forms() -> Vec<Form> {
    let (ab, ab_ref) = either(UP, LATE);
    let (cd, cd_ref) = either(NEVER, BIG);
    let one = |label, exit: &str, held: &str| Form {
        label,
        exit: exit.into(),
        held: held.into(),
        exit1: None,
        exit_ref: exit.into(),
        held_ref: held.into(),
        exit1_ref: None,
    };
    let mut out = vec![
        // The issue: nothing of the position, the Exit of the market beside it.
        one("exit and exit_held, both of the market", NEVER, LATE),
        one("exit_held alone, a term of the market", "", LATE),
    ];
    let both = |label, exit: &str, held: &str, exit_ref: &str, held_ref: &str| Form {
        label,
        exit: exit.into(),
        held: held.into(),
        exit1: None,
        exit_ref: exit_ref.into(),
        held_ref: held_ref.into(),
        exit1_ref: None,
    };
    out.extend([
        both(
            "exit_held of two terms of the market",
            NEVER,
            &ab,
            NEVER,
            &ab_ref,
        ),
        both(
            "exit of two terms of the market, exit_held of the position",
            &cd,
            HELD,
            &cd_ref,
            HELD,
        ),
        both(
            "exit of two terms, exit_held of the market",
            &cd,
            LATE,
            &cd_ref,
            LATE,
        ),
        both(
            "market, market, position",
            NEVER,
            &format!("{LATE} | {HELD}"),
            NEVER,
            &format!("{LATE} | {HELD}"),
        ),
        both(
            "two of the market then the position",
            &cd,
            &format!("{UP} | {HELD}"),
            &cd_ref,
            &format!("{UP} | {HELD}"),
        ),
        both(
            "the position then two of the market",
            NEVER,
            &format!("{HELD} | {ab}"),
            NEVER,
            &format!("{HELD} | {ab_ref}"),
        ),
        both(
            "the position then a parenthesized pair",
            NEVER,
            &format!("{HELD} | ({ab})"),
            NEVER,
            &format!("{HELD} | ({ab_ref})"),
        ),
        both(
            "a parenthesized pair then the position",
            NEVER,
            &format!("({ab}) | {HELD}"),
            NEVER,
            &format!("({ab_ref}) | {HELD}"),
        ),
        both(
            "a pair, and the position, under `&`",
            &cd,
            &format!("({ab}) & {HELD}"),
            &cd_ref,
            &format!("({ab_ref}) & {HELD}"),
        ),
        both(
            "a pair negated",
            NEVER,
            &format!("!({ab})"),
            NEVER,
            &format!("!({ab_ref})"),
        ),
        both(
            "a pair, a `&` of the position, a market term",
            &cd,
            &format!("({ab}) & {NEVER_HELD} | {LATE}"),
            &cd_ref,
            &format!("({ab_ref}) & {NEVER_HELD} | {LATE}"),
        ),
        both(
            "the position alone (as it always was)",
            NEVER,
            HELD,
            NEVER,
            HELD,
        ),
        both(
            "a market term and the position (as it always was)",
            NEVER,
            &format!("{LATE} | {HELD}"),
            NEVER,
            &format!("{LATE} | {HELD}"),
        ),
    ]);
    // exit1: always a layer.
    let exit1 = |label, e1: &str, e1_ref: &str| Form {
        label,
        exit: NEVER.into(),
        held: String::new(),
        exit1: Some(e1.into()),
        exit_ref: NEVER.into(),
        held_ref: String::new(),
        exit1_ref: Some(e1_ref.into()),
    };
    out.extend([
        exit1("exit1 of two terms of the market", &ab, &ab_ref),
        exit1(
            "exit1 of two terms of the market and the position",
            &format!("{UP} | {BIG} | {HELD}"),
            &format!("{} | {HELD}", either(UP, BIG).1),
        ),
    ]);
    out
}

fn definition_of(exit: &str, held: &str, exit1: Option<&str>) -> Definition {
    let mut d = definition(ENTRY, exit, 0.5);
    d.exit_held = (!held.is_empty()).then(|| held.to_owned());
    d.exit1 = exit1.map(str::to_owned);
    d
}

/// The fills `(session, quantity)` of the area.
fn fills_of(area: &PreviewArea, sessions: &[qrp_data::Date]) -> Vec<(usize, i64)> {
    area.fills()
        .unwrap()
        .into_iter()
        .map(|f| {
            let at = sessions
                .iter()
                .position(|d| f.fill_time.starts_with(&d.to_string()))
                .unwrap();
            (at, f.quantity)
        })
        .collect()
}

fn fills(view: &qrp_data::View, d: &Definition, sessions: &[qrp_data::Date]) -> Vec<(usize, i64)> {
    let last = sessions.len() - 1;
    let run = run(view, d, &request(sessions[0], sessions[last], "100000"));
    fills_of(&run.read(), sessions)
}

#[test]
fn every_form_runs_to_the_end_and_sells_as_its_truth_table_does() {
    let w = world(7);
    let sessions = w.sessions[..=7].to_vec();
    let (_root, view) = w.open();
    let mut sold = 0;
    for form in forms() {
        let got = fills(
            &view,
            &definition_of(&form.exit, &form.held, form.exit1.as_deref()),
            &sessions,
        );
        let expected = fills(
            &view,
            &definition_of(&form.exit_ref, &form.held_ref, form.exit1_ref.as_deref()),
            &sessions,
        );
        assert_eq!(got, expected, "{}", form.label);
        sold += usize::from(got.iter().any(|f| f.1 < 0));
    }
    // The forms are not all quiet: most of them sell somewhere.
    assert!(sold >= 10, "{sold}");
}

struct Quiet;

impl Progress for Quiet {
    fn day(&mut self, _set: usize, _event: qrp_strategy::DayEvent<'_>) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }
}

#[test]
fn a_sweep_runs_the_forms_as_a_single_run_does() {
    let w = world(7);
    let sessions = w.sessions[..=7].to_vec();
    let (_root, view) = w.open();
    let forms = forms();
    let definitions: Vec<Definition> = forms
        .iter()
        .map(|f| definition_of(&f.exit, &f.held, f.exit1.as_deref()))
        .collect();
    let areas = tempfile::tempdir().unwrap();
    let parameters: [(&str, ParamValue); 0] = [];
    let paths: Vec<_> = (0..definitions.len())
        .map(|k| areas.path().join(k.to_string()))
        .collect();
    let sets: Vec<PreviewSet<'_>> = definitions
        .iter()
        .zip(&paths)
        .map(|(definition, area)| PreviewSet {
            definition,
            parameters: &parameters,
            area,
        })
        .collect();
    let results = preview_sets(
        &view,
        &sets,
        &request(sessions[0], sessions[sessions.len() - 1], "100000"),
        &mut Quiet,
    );
    for ((form, definition), (path, result)) in forms
        .iter()
        .zip(&definitions)
        .zip(paths.iter().zip(results))
    {
        result.unwrap_or_else(|e| panic!("{}: {e}", form.label));
        let swept = fills_of(&PreviewArea::open(path).unwrap(), &sessions);
        assert_eq!(swept, fills(&view, definition, &sessions), "{}", form.label);
    }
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

/// A Paper Trading and an operation of the Strategy, made as the Service makes them (the
/// records, not advanced).
fn paper_and_operation(root: &std::path::Path, d: &Definition) -> (String, String) {
    let saved = qrp_strategy::StrategyStore::new(root)
        .save(
            None,
            "形",
            &qrp_strategy::script::lift(d),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let trading = TradingStore::new(root)
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: "2024-06-03".into(),
            initial_cash: "100000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    let operation = OperationStore::new(root)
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
                initial_cash: "100000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SETTINGS,
            budget_jpy: "100000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    (trading.trading_id, operation.operation_id)
}

#[test]
fn a_paper_trading_and_an_operation_advance_day_by_day_through_the_forms() {
    for form in forms() {
        let d = definition_of(&form.exit, &form.held, form.exit1.as_deref());
        let reference = definition_of(&form.exit_ref, &form.held_ref, form.exit1_ref.as_deref());
        let root = tempfile::tempdir().unwrap();
        let (trading_id, operation_id) = paper_and_operation(root.path(), &d);
        let other = tempfile::tempdir().unwrap();
        let (other_trading, _) = paper_and_operation(other.path(), &reference);
        // The records of a run that stopped half way (the area it was making) are left, as a
        // panic left them: the next advance makes its own.
        let store = TradingStore::new(root.path());
        std::fs::create_dir_all(store.area(&trading_id).with_extension("next")).unwrap();
        std::fs::write(
            store
                .area(&trading_id)
                .with_extension("next")
                .join("area.json"),
            b"{",
        )
        .unwrap();
        // The days one after another, as the daily compute reaches them.
        for last in [2, 4, 7] {
            let w = world(last);
            let sessions = w.sessions[..=last].to_vec();
            let (_r, view) = w.open();
            let day = sessions[last].to_string();
            let now = format!("{day}T10:00:00Z");
            let paper = advance(&view, root.path(), &trading_id, "build", &now)
                .unwrap_or_else(|e| panic!("{} paper {last}: {e}", form.label));
            let op = advance_operation(&view, root.path(), &operation_id, "build", &now)
                .unwrap_or_else(|e| panic!("{} operation {last}: {e}", form.label));
            advance(&view, other.path(), &other_trading, "build", &now).unwrap();
            assert_eq!(paper.outcome, op.outcome, "{}", form.label);
            let journal = store.journal(&trading_id).unwrap();
            assert_eq!(
                journal.last().map(|e| e.day.clone()),
                Some(day),
                "{} paper journal at {last}",
                form.label
            );
            // The Paper sells where the same Exit written without the `|` of terms does, and
            // the operation holds what the Paper holds.
            let area = |root: &std::path::Path, id: &str| {
                fills_of(
                    &PreviewArea::open(&TradingStore::new(root).area(id)).unwrap(),
                    &sessions,
                )
            };
            let paper_fills = area(root.path(), &trading_id);
            assert_eq!(
                paper_fills,
                area(other.path(), &other_trading),
                "{} at {last}",
                form.label
            );
            let operation_fills = fills_of(
                &PreviewArea::open(&OperationStore::new(root.path()).area(&operation_id)).unwrap(),
                &sessions,
            );
            assert_eq!(operation_fills, paper_fills, "{} at {last}", form.label);
        }
    }
}
