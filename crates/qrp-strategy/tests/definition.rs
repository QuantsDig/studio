//! Strategy definition checks (strategy.md §2.1, §4.1).

use qrp_dsl::{ParamValue, Span};
use qrp_strategy::{Definition, Role, Strategy, Threshold};

const IMPORT: &str = "import primary jquants.equity.daily as stock";
const RSI: &str =
    "rolling_mean(100*wilder_mean(stock.close,$Day,start=\"2024-06-26T00:00:00+00:00\"),3)";

fn definition(entry: &str, exit: &str) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$Day:2\n{IMPORT}"),
        filter: None,
        entry: entry.to_owned(),
        exit: exit.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn codes(definition: &Definition) -> Vec<(Option<Role>, &'static str)> {
    match Strategy::compile(definition, &[]) {
        Ok(_) => Vec::new(),
        Err(diagnostics) => diagnostics
            .into_iter()
            .map(|d| (d.role, d.diagnostic.code))
            .collect(),
    }
}

#[test]
fn shared_declarations_need_only_be_used_by_some_role() {
    let entry = format!("linear_score({RSI},30,70)");
    // Case B: `$Day` is used by the Entry only.
    let strategy =
        Strategy::compile(&definition(&entry, "pct_change(stock.close,1)<-0.02"), &[]).unwrap();
    assert_eq!(strategy.entry_threshold, 0.4);
    assert!(strategy.filter.is_none());
    // Case A.
    assert!(Strategy::compile(&definition(&entry, &format!("{RSI}>70")), &[]).is_ok());
    let mut unused = definition(&entry, "stock.close > 0");
    unused.declarations = format!("$Day:2\n$k:1\n{IMPORT}");
    assert_eq!(codes(&unused), vec![(None, "DSL_UNUSED_PARAMETER")]);
}

#[test]
fn role_types_are_checked() {
    assert_eq!(
        codes(&definition("rank(stock.close)", "rank(stock.close)")),
        vec![
            (Some(Role::Exit), "STRATEGY_CONDITION"),
            (None, "DSL_UNUSED_PARAMETER")
        ]
    );
    let mut d = definition("stock.close > 0", "stock.close > 0");
    d.declarations = IMPORT.to_owned();
    assert_eq!(codes(&d), vec![(Some(Role::Entry), "STRATEGY_ENTRY_SCORE")]);
    d.entry = "stock.close".to_owned();
    assert_eq!(codes(&d), vec![(Some(Role::Entry), "STRATEGY_ENTRY_SCORE")]);
    d.entry = "rank(stock.close)".to_owned();
    d.filter = Some("stock.volume".to_owned());
    assert_eq!(codes(&d), vec![(Some(Role::Filter), "STRATEGY_CONDITION")]);
    // The Selection is a Condition too, and its diagnostics are its own.
    d.filter = None;
    d.selection = Some("stock.volume".to_owned());
    assert_eq!(
        codes(&d),
        vec![(Some(Role::Selection), "STRATEGY_CONDITION")]
    );
    d.selection = Some("stock.volume > 0".to_owned());
    assert!(Strategy::compile(&d, &[]).is_ok());
}

#[test]
fn diagnostics_are_located_in_their_role() {
    let mut d = definition("rank(stock.close)", "foo(stock.close) > 0");
    d.declarations = IMPORT.to_owned();
    let diagnostics = Strategy::compile(&d, &[]).unwrap_err();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].role, Some(Role::Exit));
    assert_eq!(diagnostics[0].diagnostic.code, "DSL_UNKNOWN_FUNCTION");
    assert_eq!(diagnostics[0].diagnostic.span, Span::new(0, 3));
}

#[test]
fn entry_scores_must_be_provably_within_0_and_1() {
    let check = |entry: &str| {
        let mut d = definition(entry, "stock.close > 0");
        d.declarations = if entry.contains("$w") {
            format!("$w:2\n{IMPORT}")
        } else {
            IMPORT.to_owned()
        };
        d.entry = entry.replace("$Day", "$w");
        codes(&d)
    };
    let unbounded = vec![(Some(Role::Entry), "STRATEGY_ENTRY_SCORE_UNBOUNDED")];
    for bounded in [
        "digital_score(stock.close, 0, 1) * 0.5 + linear_score(stock.close, 1, $w) * 0.5",
        "1 - rank(stock.close)",
        "(normal_score(stock.close, 5, 2) + digital_score(stock.close, 0, 10)) / 2",
        "clip(pct_change(stock.close, $w), 0, 1)",
        "abs(rci(stock.close, $w))",
        "rolling_max(normal_score(stock.close, 10, $w), 3)",
        "lag(rank(stock.close), $w)",
        "random(1)",
        "random($w) * 0.5",
        "min(digital_score(stock.close, 0, 1), digital_score(lag(stock.close, 1), 0, 1))",
        "max(rank(stock.close), 0.5)",
    ] {
        assert_eq!(check(bounded), vec![], "{bounded}");
    }
    for entry in [
        "pct_change(stock.close, $w)",
        "rank(stock.close) * $w",
        "rci(stock.close, $w)",
        "rank(stock.close) / (rank(stock.close) - 0.5)",
        "ema(rank(stock.close), $w, start=\"2024-01-04\")",
        "clip(pct_change(stock.close, $w), -1, 1)",
        "max(rank(stock.close), rank(stock.close) * $w)",
        "min(rank(stock.close), rank(stock.close) - $w)",
    ] {
        assert_eq!(check(entry), unbounded, "{entry}");
    }
    // The proof uses the bound parameter values.
    let mut d = definition("rank(stock.close) * $Day", "stock.close > 0");
    d.declarations = format!("$Day:1\n{IMPORT}");
    assert!(Strategy::compile(&d, &[]).is_ok());
    assert!(Strategy::compile(&d, &[("Day", ParamValue::Int(2))]).is_err());
}

#[test]
fn the_threshold_is_a_number_or_a_number_parameter_in_0_to_1() {
    let mut d = definition("rank(stock.close)", "stock.close > 0");
    d.declarations = IMPORT.to_owned();
    d.entry_threshold = Threshold::Value(1.5);
    assert_eq!(codes(&d), vec![(None, "STRATEGY_ENTRY_THRESHOLD_RANGE")]);
    d.entry_threshold = Threshold::Parameter("th".into());
    assert_eq!(
        codes(&d),
        vec![(None, "STRATEGY_ENTRY_THRESHOLD_REFERENCE")]
    );
    d.declarations = format!("$th:3\n{IMPORT}");
    assert_eq!(
        codes(&d),
        vec![(None, "STRATEGY_ENTRY_THRESHOLD_REFERENCE")]
    );
    d.declarations = format!("$th:1.5\n{IMPORT}");
    assert_eq!(codes(&d), vec![(None, "STRATEGY_ENTRY_THRESHOLD_RANGE")]);
    d.declarations = format!("$th:0.5\n{IMPORT}");
    // The threshold parameter counts as used.
    assert_eq!(Strategy::compile(&d, &[]).unwrap().entry_threshold, 0.5);
    let bound = Strategy::compile(&d, &[("th", ParamValue::Number(0.75))]).unwrap();
    assert_eq!(bound.entry_threshold, 0.75);
    assert_eq!(
        Strategy::compile(&d, &[("th", ParamValue::Number(2.0))])
            .unwrap_err()
            .into_iter()
            .map(|d| d.diagnostic.code)
            .collect::<Vec<_>>(),
        vec!["STRATEGY_ENTRY_THRESHOLD_RANGE"]
    );
}

#[test]
fn a_threshold_parameter_is_not_reported_when_no_role_compiled() {
    // Both roles fail (an unknown function, a non-positive window): the declared `$th` is
    // not reported as undeclared, only the roles' own diagnostics.
    let mut d = definition(
        "clip(rsi(stock.close, 14), 0, 1)",
        "rsi(stock.close, 14) > 0.7",
    );
    d.declarations = format!("$th:0.6\n{IMPORT}");
    d.entry_threshold = Threshold::Parameter("th".into());
    assert_eq!(
        codes(&d),
        vec![
            (Some(Role::Entry), "DSL_UNKNOWN_FUNCTION"),
            (Some(Role::Exit), "DSL_UNKNOWN_FUNCTION")
        ]
    );
    let mut d = definition(
        "linear_score(rolling_mean(stock.close, $n) / stock.close, 0.9, 1.1)",
        "stock.close > rolling_mean(stock.close, $n)",
    );
    d.declarations = format!("$n:5\n$th:0.6\n{IMPORT}");
    d.entry_threshold = Threshold::Parameter("th".into());
    let bad = Strategy::compile(
        &d,
        &[("n", ParamValue::Int(0)), ("th", ParamValue::Number(0.6))],
    )
    .unwrap_err();
    assert!(
        bad.iter()
            .all(|d| d.diagnostic.code == "DSL_INVALID_WINDOW"),
        "{bad:?}"
    );
    // An undeclared reference is still reported once a role compiles.
    d.declarations = format!("$n:5\n{IMPORT}");
    assert_eq!(
        codes(&d),
        vec![(None, "STRATEGY_ENTRY_THRESHOLD_REFERENCE")]
    );
}

#[test]
fn an_empty_signal_leaves_the_condition_to_decide() {
    let mut only_condition = definition("", "stock.close < 1");
    only_condition.declarations = IMPORT.to_owned();
    only_condition.filter = Some("stock.close > 100".to_owned());
    only_condition.entry_threshold = Threshold::Value(1.0);
    assert_eq!(codes(&only_condition), []);

    let mut any_threshold = only_condition.clone();
    any_threshold.entry_threshold = Threshold::Value(0.5);
    assert_eq!(
        codes(&any_threshold),
        [(None, "STRATEGY_ENTRY_THRESHOLD_WITHOUT_SIGNAL")]
    );

    // Neither a score nor a condition (the script's `entry()`): every candidate is bought.
    let mut neither = only_condition;
    neither.filter = None;
    assert_eq!(codes(&neither), []);
}

/// The Exit Signal, its threshold and the Exit: sold when either says so.
fn with_exit_signal(signal: &str, threshold: Option<f64>, exit: &str) -> Definition {
    Definition {
        exit: exit.to_owned(),
        exit_signal: Some(signal.to_owned()),
        exit_threshold: threshold,
        ..exit_signal_base()
    }
}

fn exit_signal_base() -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "linear_score(s.close, 0, 100)".into(),
        exit: "s.close < 0".into(),
        exit1: None,
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn exit_codes(definition: &Definition) -> Vec<(Option<&'static str>, &'static str)> {
    Strategy::check(definition, &[])
        .diagnostics
        .iter()
        .map(|d| (d.role.map(Role::code), d.diagnostic.code))
        .collect()
}

#[test]
fn an_exit_signal_sells_at_its_threshold_or_by_the_exit() {
    let signal = "linear_score(s.close, 0, 100)";
    let strategy =
        Strategy::compile(&with_exit_signal(signal, Some(0.6), "s.close < 1"), &[]).unwrap();
    assert!(
        strategy
            .exit
            .canonical()
            .ends_with("((s.close < 1) | (linear_score(s.close, 0, 100) >= 0.6))"),
        "{}",
        strategy.exit.canonical()
    );
    assert_eq!(strategy.exit_threshold, Some(0.6));
    assert!(strategy.exit_signal.is_some());
    // The Exit may be left empty.
    let alone = Strategy::compile(&with_exit_signal(signal, Some(0.6), ""), &[]).unwrap();
    assert!(
        alone
            .exit
            .canonical()
            .ends_with("(linear_score(s.close, 0, 100) >= 0.6)")
    );
    // The same Exit as a hand-written one.
    let written = Definition {
        exit: format!("s.close < 1 | ({signal}) >= 0.6"),
        ..exit_signal_base()
    };
    assert_eq!(
        Strategy::compile(&written, &[]).unwrap().exit.digest(),
        strategy.exit.digest()
    );
}

#[test]
fn an_exit_signal_is_a_bounded_score_with_a_threshold_and_no_position() {
    let signal = "linear_score(s.close, 0, 100)";
    assert_eq!(
        exit_codes(&with_exit_signal(signal, None, "s.close < 1")),
        [(Some("exit_signal"), "STRATEGY_EXIT_THRESHOLD_REQUIRED")]
    );
    assert_eq!(
        exit_codes(&with_exit_signal(signal, Some(1.5), "s.close < 1")),
        [(Some("exit_signal"), "STRATEGY_EXIT_THRESHOLD_RANGE")]
    );
    assert_eq!(
        exit_codes(&with_exit_signal(
            "s.close / s.open",
            Some(0.5),
            "s.close < 1"
        )),
        [(Some("exit_signal"), "STRATEGY_EXIT_SIGNAL_UNBOUNDED")]
    );
    assert_eq!(
        exit_codes(&with_exit_signal("s.close > 0", Some(0.5), "s.close < 1")),
        [(Some("exit_signal"), "STRATEGY_EXIT_SIGNAL_SCORE")]
    );
    assert_eq!(
        exit_codes(&with_exit_signal(
            "linear_score(position.bars_held, 0, 10)",
            Some(0.5),
            ""
        ))[0]
            .0,
        Some("exit_signal")
    );
    assert_eq!(
        exit_codes(&Definition {
            exit_threshold: Some(0.5),
            ..exit_signal_base()
        }),
        [(
            Some("exit_signal"),
            "STRATEGY_EXIT_THRESHOLD_WITHOUT_SIGNAL"
        )]
    );
}

/// A diagnostic of the Exit points into the Exit's own field, past nothing the Signal adds.
#[test]
fn a_diagnostic_of_the_exit_stays_in_its_field() {
    let found = Strategy::check(
        &with_exit_signal("linear_score(s.close, 0, 100)", Some(0.5), "s.nope < 1"),
        &[],
    )
    .diagnostics;
    let exit = found.iter().find(|d| d.role == Some(Role::Exit)).unwrap();
    assert_eq!(
        (exit.diagnostic.span.start, exit.diagnostic.span.end),
        (0, 6)
    );
}

/// A saved version is a script: one without a signal has none, one with `signal` and
/// `threshold` has both.
#[test]
fn an_exit_signal_survives_the_store_and_a_script_without_one_has_none() {
    let saved: qrp_strategy::SavedStrategy = serde_json::from_value(serde_json::json!({
        "strategy_id": "s1", "version": 1, "description": "x",
        "script": "import primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 0)",
        "saved_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap();
    assert_eq!(saved.definition().unwrap().exit_signal, None);
    let text = serde_json::to_value(&saved).unwrap();
    assert!(text.get("exit_signal").is_none());
    let with: qrp_strategy::SavedStrategy = serde_json::from_value(serde_json::json!({
        "strategy_id": "s1", "version": 1, "description": "x",
        "script": "import primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(signal = linear_score(s.close, 0, 100), threshold = 0.6)",
        "saved_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap();
    let definition = with.definition().unwrap();
    assert_eq!(
        definition.exit_signal.as_deref(),
        Some("linear_score(s.close, 0, 100)")
    );
    assert_eq!(definition.exit_threshold, Some(0.6));
}
