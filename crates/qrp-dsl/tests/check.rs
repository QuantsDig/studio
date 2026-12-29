//! Grammar, declarations, types / units and the canonical form (docs/spec/dsl.md §2–4).

use qrp_dsl::{Kind, Mode, ParamValue, Program, Scope, Span, Type, Unit};

const BAR: &str = "input primary c: equity_bar\n";

fn compile(source: &str) -> Result<Program, Vec<qrp_dsl::Diagnostic>> {
    Program::compile(source, Mode::Feature, &[])
}

fn codes(source: &str) -> Vec<&'static str> {
    match compile(source) {
        Ok(_) => Vec::new(),
        Err(diagnostics) => diagnostics.iter().map(|d| d.code).collect(),
    }
}

#[track_caller]
fn rejects(source: &str, code: &str) {
    let found = codes(source);
    assert!(
        found.contains(&code),
        "{source:?}: expected {code}, got {found:?}"
    );
}

#[track_caller]
fn accepts(source: &str) -> Program {
    compile(source).unwrap_or_else(|d| panic!("{source:?}: {d:?}"))
}

fn canonical(source: &str) -> String {
    accepts(source)
        .canonical()
        .lines()
        .last()
        .unwrap()
        .to_owned()
}

#[test]
fn operator_precedence_and_grouping() {
    assert_eq!(
        canonical(&format!("{BAR}c.close + c.open * c.high / c.low - c.low")),
        "((c.close + ((c.open * c.high) / c.low)) - c.low)"
    );
    assert_eq!(
        canonical(&format!("{BAR}c.close > 1 & c.open < 2 | !(c.high >= 3)")),
        "(((c.close > 1) & (c.open < 2)) | !((c.high >= 3)))"
    );
    assert_eq!(canonical(&format!("{BAR}-c.close * 2")), "(-(c.close) * 2)");
}

#[test]
fn not_binds_tighter_than_comparisons_and_is_rejected_there() {
    rejects(&format!("{BAR}!c.close > 1"), "DSL_NOT_PRECEDENCE");
    accepts(&format!("{BAR}!(c.close > 1)"));
}

#[test]
fn comparisons_do_not_chain() {
    rejects(&format!("{BAR}1 < c.close < 2"), "DSL_UNEXPECTED_TOKEN");
}

#[test]
fn nesting_is_bounded() {
    let deep = format!("{BAR}{}c.close{}", "(".repeat(64), ")".repeat(64));
    rejects(&deep, "DSL_NESTING_TOO_DEEP");
    let ok = format!("{BAR}{}c.close{}", "(".repeat(63), ")".repeat(63));
    accepts(&ok);
    let long = format!("{BAR}{}", vec!["c.close"; 258].join(" + "));
    rejects(&long, "DSL_NESTING_TOO_DEEP");
}

#[test]
fn function_arguments_are_positional_or_named() {
    let named = canonical(&format!("{BAR}rolling_mean(window=5, x=c.close)"));
    assert_eq!(named, "rolling_mean(c.close, 5)");
    assert_eq!(
        canonical(&format!("{BAR}pct_change(c.close)")),
        "pct_change(c.close, 1)"
    );
    rejects(
        &format!("{BAR}rolling_mean(x=c.close, x=c.open, window=5)"),
        "DSL_DUPLICATE_ARGUMENT",
    );
    rejects(
        &format!("{BAR}rolling_mean(x=c.close, 5)"),
        "DSL_ARGUMENT_ORDER",
    );
    rejects(
        &format!("{BAR}rolling_mean(c.close, size=5)"),
        "DSL_INVALID_ARGUMENTS",
    );
    rejects(
        &format!("{BAR}rolling_mean(c.close)"),
        "DSL_INVALID_ARGUMENTS",
    );
    rejects(
        &format!("{BAR}rolling_mean(c.close, 5, 6)"),
        "DSL_INVALID_ARGUMENTS",
    );
    rejects(
        &format!("{BAR}rolling_mean(c.close, x=c.open)"),
        "DSL_INVALID_ARGUMENTS",
    );
    rejects(
        &format!("{BAR}rolling_mean(c.close, 5,)"),
        "DSL_EXPECTED_EXPRESSION",
    );
    rejects(
        &format!("{BAR}moving_average(c.close, 5)"),
        "DSL_UNKNOWN_FUNCTION",
    );
}

#[test]
fn function_and_argument_names_are_not_alias_references() {
    // `x` and `window` name arguments; `rank` names a function even with an alias `x`.
    accepts("input primary x: equity_bar\nrolling_mean(x=x.close, window=3)");
}

#[test]
fn comments_strings_and_unknown_characters_are_rejected() {
    rejects(&format!("{BAR}c.close # note"), "DSL_UNRECOGNIZED_TOKEN");
    rejects(&format!("{BAR}c.close + \"abc\""), "DSL_INVALID_START");
    rejects(&format!("{BAR}c.close + first"), "DSL_INVALID_START");
    rejects(&format!("{BAR}lag(c.close, first)"), "DSL_INVALID_START");
    rejects(&format!("{BAR}c.close; c.open"), "DSL_UNRECOGNIZED_TOKEN");
}

#[test]
fn value_when_nth_is_a_whole_number_of_one_to_eight() {
    let call = |nth: &str| format!("{BAR}value_when(c.close > 1, c.close, start=first{nth})");
    accepts(&call(""));
    accepts(&call(", nth=1"));
    accepts(&call(", nth=8"));
    // Positionally, it follows `start`.
    accepts(&format!("{BAR}value_when(c.close > 1, c.close, first, 2)"));
    rejects(&call(", nth=0"), "DSL_INVALID_PARAMETER");
    rejects(&call(", nth=9"), "DSL_INVALID_PARAMETER");
    rejects(&call(", nth=c.close"), "DSL_INVALID_PARAMETER");
    // An omitted `nth` is not in the canonical form: the digests of the saved expressions stay.
    assert!(
        !canonical(&call("")).contains(", 1)"),
        "{}",
        canonical(&call(""))
    );
    assert!(canonical(&call(", nth=2")).ends_with(", 2)"));
    // The other event functions have no `nth`.
    rejects(
        &format!("{BAR}min_since(c.close > 1, c.close, start=first, nth=2)"),
        "DSL_INVALID_ARGUMENTS",
    );
}

#[test]
fn rolling_std_ddof_is_zero_or_one() {
    let call = |ddof: &str| format!("{BAR}rolling_std(c.close, 20{ddof})");
    accepts(&call(""));
    accepts(&call(", ddof=1"));
    accepts(&call(", ddof=0"));
    accepts(&call(", 0"));
    accepts(&format!("$d:0\n{BAR}rolling_std(c.close, 20, ddof=$d)"));
    rejects(&call(", ddof=2"), "DSL_INVALID_PARAMETER");
    rejects(&call(", ddof=-1"), "DSL_INVALID_PARAMETER");
    rejects(&call(", ddof=0.5"), "DSL_INVALID_PARAMETER");
    rejects(&call(", ddof=c.close"), "DSL_INVALID_PARAMETER");
    rejects(
        &format!("$d:2\n{BAR}rolling_std(c.close, 20, ddof=$d)"),
        "DSL_INVALID_PARAMETER",
    );
    // An omitted `ddof` is not in the canonical form: the digests of the saved expressions stay.
    assert_eq!(canonical(&call("")), "rolling_std(c.close, 20)");
    assert_eq!(canonical(&call(", ddof=0")), "rolling_std(c.close, 20, 0)");
    // The window still holds 2 values or more, and the other windows have no `ddof`.
    rejects(
        &format!("{BAR}rolling_std(c.close, 1, ddof=0)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(
        &format!("{BAR}rolling_zscore(c.close, 20, ddof=0)"),
        "DSL_INVALID_ARGUMENTS",
    );
}

#[test]
fn parameters_are_declared_typed_and_used() {
    let program = accepts(
        "$w:20\n$th:0.5\ninput primary c: equity_bar\nis_known(c.close) & (rolling_mean(c.close, $w) > $th) | (c.close > 0 & ($th > 0))",
    );
    let defaults: Vec<ParamValue> = program.parameters().iter().map(|p| p.default).collect();
    assert_eq!(defaults, vec![ParamValue::Int(20), ParamValue::Number(0.5)]);
    // A Bool parameter is a constant Condition: `&` takes it.
    accepts("$on:true\ninput primary c: equity_bar\n(c.close > 0) & $on");
    rejects(
        "$w:20\n$w:5\ninput primary c: equity_bar\nrolling_mean(c.close, $w)",
        "DSL_DUPLICATE_PARAMETER",
    );
    rejects(
        "$w:20\ninput primary c: equity_bar\nc.close",
        "DSL_UNUSED_PARAMETER",
    );
    rejects(
        "input primary c: equity_bar\nrolling_mean(c.close, $w)",
        "DSL_UNDECLARED_PARAMETER",
    );
    rejects(
        "$w:1e999\ninput primary c: equity_bar\nc.close * $w",
        "DSL_PARAMETER_NONFINITE",
    );
    rejects(
        "$w:abc\ninput primary c: equity_bar\nc.close * $w",
        "DSL_PARAMETER_TYPE",
    );
    rejects(
        "$w 20\ninput primary c: equity_bar\nc.close",
        "DSL_INPUT_REQUIRED",
    );
    rejects(
        "$w:2.5\ninput primary c: equity_bar\nrolling_mean(c.close, $w)",
        "DSL_INVALID_WINDOW",
    );
}

#[test]
fn parameter_values_bind_with_exact_types() {
    let source =
        "$w:3\n$th:0.5\ninput primary c: equity_bar\nrolling_mean(pct_change(c.close), $w) > $th";
    let base = Program::compile(source, Mode::Feature, &[]).unwrap();
    let bound = Program::compile(
        source,
        Mode::Feature,
        &[("w", ParamValue::Int(5)), ("th", ParamValue::Int(1))],
    )
    .unwrap();
    assert_eq!(
        base.digest(),
        bound.digest(),
        "values do not change the definition"
    );
    let err = |values: &[(&str, ParamValue)]| {
        Program::compile(source, Mode::Feature, values).unwrap_err()[0].code
    };
    assert_eq!(err(&[("w", ParamValue::Number(5.0))]), "DSL_PARAMETER_TYPE");
    assert_eq!(
        err(&[("x", ParamValue::Int(5))]),
        "DSL_UNDECLARED_PARAMETER"
    );
    assert_eq!(
        err(&[("th", ParamValue::Number(f64::INFINITY))]),
        "DSL_PARAMETER_NONFINITE"
    );
    assert_eq!(err(&[("w", ParamValue::Int(0))]), "DSL_INVALID_WINDOW");
}

#[test]
fn feature_and_strategy_headers() {
    rejects(
        "import primary jquants.equity.daily as c\nc.close",
        "DSL_FEATURE_IMPORT_NOT_ALLOWED",
    );
    let strategy = |s: &str| Program::compile(s, Mode::Strategy, &[]);
    let code = |s: &str| strategy(s).unwrap_err()[0].code;
    assert_eq!(
        code("input primary c: equity_bar\nc.close"),
        "DSL_INPUT_NOT_ALLOWED"
    );
    assert_eq!(code("c.close > 0"), "DSL_IMPORT_REQUIRED");
    assert_eq!(
        code("import primary nope.asset as c\nc.close"),
        "DSL_UNKNOWN_ASSET"
    );
    assert_eq!(
        code("import primary jquants.equity.daily c\nc.close"),
        "DSL_MALFORMED_IMPORT"
    );
    assert_eq!(
        code("import jquants.equity.daily as c\nc.close > 0"),
        "DSL_PRIMARY_REQUIRED"
    );
    let program =
        strategy("import primary jquants.equity.daily as c\nimport jquants.classification.sector33 as s\ngroup_rank(pct_change(c.close), s) > 0.5").unwrap();
    assert!(program.canonical().starts_with(
        "import primary jquants.equity.daily as c\nimport jquants.classification.sector33 as s\n"
    ));
    rejects("c.close", "DSL_INPUT_REQUIRED");
    rejects("input primary c equity_bar\nc.close", "DSL_MALFORMED_INPUT");
    rejects("input primary c: bars\nc.close", "DSL_UNKNOWN_INTERFACE");
    rejects(
        "input primary c: equity_bar\ninput c: equity_bar\nc.close",
        "DSL_DUPLICATE_IMPORT_ALIAS",
    );
    rejects(
        "input primary rank: equity_bar\nrank.close",
        "DSL_IMPORT_ALIAS_COLLISION",
    );
    rejects(
        "input primary c: equity_bar\ninput primary d: equity_bar\nc.close + d.close",
        "DSL_MULTIPLE_PRIMARY",
    );
    rejects("input primary c: equity_bar\n", "DSL_EMPTY_EXPRESSION");
    rejects("   \n", "DSL_EMPTY_EXPRESSION");
}

#[test]
fn inputs_aliases_and_fields_are_resolved() {
    rejects(&format!("{BAR}d.close"), "DSL_UNKNOWN_NAME");
    rejects(&format!("{BAR}c.vwap"), "DSL_UNKNOWN_ASSET_FIELD");
    accepts(&format!("{BAR}c.turnover > c.close * c.volume"));
    accepts(&format!("{BAR}c.market_cap / c.turnover"));
    rejects(&format!("{BAR}c.market_cap > c.close"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}c"), "DSL_BARE_RECORD_ASSET");
    rejects(&format!("{BAR}c.close.x"), "DSL_UNEXPECTED_TOKEN");
    rejects(
        "input primary c: equity_bar\ninput s: sector33\nc.close",
        "DSL_UNUSED_IMPORT",
    );
    let bare = canonical("input primary c: equity_bar\ninput s: sector33\ngroup_rank(c.volume, s)");
    assert_eq!(bare, "group_rank(c.volume, s.value)");
    accepts("input primary c: equity_bar\ninput s: sector33\ngroup_rank(c.volume, s.value)");
}

#[test]
fn primary_is_required_except_for_aggregations() {
    rejects("input c: equity_bar\nc.close", "DSL_PRIMARY_REQUIRED");
    let market = accepts("input c: equity_bar\nmean(pct_change(c.close))");
    assert_eq!(market.output_type().scope, Some(Scope::Market));
    let group =
        accepts("input c: equity_bar\ninput s: sector33\ngroup_mean(pct_change(c.close), s)");
    assert_eq!(group.output_type().scope, Some(Scope::Group("s".into())));
}

/// A unit refusal says how to write it, and the examples it gives compile (the alias of the
/// examples is `s`).
#[test]
fn a_unit_refusal_gives_an_example_that_compiles() {
    let bar = "input primary s: equity_bar\n";
    let message = |source: &str| -> String {
        let found = compile(&format!("{bar}{source}")).unwrap_err();
        assert_eq!(found[0].code, "DSL_UNIT_MISMATCH", "{source}");
        found[0].message.clone()
    };
    for (wrong, examples) in [
        (
            "s.close + s.volume",
            &[
                "s.close > rolling_mean(s.close, 20)",
                "s.close * s.volume",
                "s.close > 1000",
            ][..],
        ),
        (
            "s.close > s.adj_close",
            &["s.adj_close > rolling_mean(s.adj_close, 20)"][..],
        ),
        (
            "s.close > pct_change(s.close, 5)",
            &[
                "s.close / lag(s.close, 1) > 1.02",
                "pct_change(s.close, 5) > 0.02",
            ][..],
        ),
        (
            "if(s.close > 100, s.close, s.volume)",
            &["s.close > rolling_mean(s.close, 20)"][..],
        ),
        ("log(s.close)", &["log(s.close / lag(s.close, 1))"][..]),
    ] {
        let text = message(wrong);
        for example in examples {
            assert!(text.contains(&format!("`{example}`")), "{wrong}: {text}");
            accepts(&format!("{bar}{example}"));
        }
    }
}

#[test]
fn units_must_match_for_addition_and_comparison() {
    rejects(&format!("{BAR}c.close + c.volume"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}c.close > c.volume"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}c.close > c.adj_close"), "DSL_UNIT_MISMATCH");
    // Literals take the other operand's unit.
    accepts(&format!("{BAR}c.close > 100"));
    accepts(&format!("{BAR}c.close - 1.5 > 0"));
    let ratio = accepts(&format!("{BAR}c.close / lag(c.close, 1)"));
    assert_eq!(ratio.output_type().kind, Kind::Number(Unit::ratio()));
    let product = accepts(&format!("{BAR}c.close * c.volume"));
    assert_eq!(
        product.output_type().kind.to_owned(),
        Kind::Number(
            Unit::base(qrp_dsl::Base::Price).combine(&Unit::base(qrp_dsl::Base::Volume), 1)
        )
    );
    rejects(&format!("{BAR}log(c.close)"), "DSL_UNIT_MISMATCH");
    accepts(&format!("{BAR}log(c.close / lag(c.close, 1))"));
    // A dimensionless constant (an integer has no unit) is a Ratio for them: `sqrt(5)`, `log(2)`.
    for source in [
        "sqrt(5) * pct_change(c.close, 1)",
        "log(20) + pct_change(c.close, 1)",
        "sqrt(2.5) * pct_change(c.close, 1)",
        "sqrt(252) * pct_change(c.close, 1)",
        "rolling_std(pct_change(c.close, 5), 60) / (sqrt(5) * rolling_std(pct_change(c.close, 1), 60))",
    ] {
        let program = accepts(&format!("{BAR}{source}"));
        assert_eq!(
            program.output_type().kind,
            Kind::Number(Unit::ratio()),
            "{source}"
        );
    }
    // The calendar's day: an integer market value without arguments.
    let weekday = accepts(&format!("{BAR}weekday() != 5 & c.close > 0"));
    assert_eq!(weekday.output_type().kind, Kind::Condition);
    assert!(!codes(&format!("{BAR}weekday(1) > 0")).is_empty());
    rejects(&format!("{BAR}sqrt(c.close)"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}sqrt(c.volume)"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}c.close > 0 & c.close"), "DSL_TYPE_MISMATCH");
    rejects(&format!("{BAR}-(c.close > 0)"), "DSL_TYPE_MISMATCH");
    rejects(
        &format!("{BAR}bars_since(c.close > 1, start=\"2024-01-04T00:00:00Z\") + 0.5"),
        "DSL_UNIT_MISMATCH",
    );
    accepts(&format!(
        "{BAR}bars_since(c.close > 1, start=\"2024-01-04T00:00:00Z\") >= 2"
    ));
}

#[test]
fn split_adjusted_levels_are_restricted() {
    rejects(
        &format!("{BAR}c.adj_close > 100"),
        "DSL_ADJUSTED_SCALE_LITERAL",
    );
    rejects(
        &format!("{BAR}c.adj_close - 1"),
        "DSL_ADJUSTED_SCALE_LITERAL",
    );
    accepts(&format!("{BAR}c.adj_close - lag(c.adj_close, 1) > 0"));
    rejects(
        &format!("{BAR}rank(c.adj_close)"),
        "DSL_ADJUSTED_SCALE_CROSS_SECTION",
    );
    accepts(&format!("{BAR}rank(c.adj_close / lag(c.adj_close, 5))"));
    let level = accepts(&format!("{BAR}rolling_mean(c.adj_close, 5)"));
    assert_eq!(
        level.adjusted_scale_output().unwrap().code,
        "DSL_ADJUSTED_SCALE_OUTPUT"
    );
    assert!(
        accepts(&format!("{BAR}pct_change(c.adj_close)"))
            .adjusted_scale_output()
            .is_none()
    );
}

#[test]
fn scopes_must_match() {
    // A market or group value is given to each instrument; a market value to each group.
    for (source, scope) in [
        (
            "input c: equity_bar\nc.close / mean(c.close)",
            Scope::Instrument,
        ),
        (
            "input c: equity_bar\ninput s: sector33\nc.volume - group_mean(c.volume, s)",
            Scope::Instrument,
        ),
        (
            "input c: equity_bar\ninput s: sector33\ngroup_mean(c.volume, s) - mean(c.volume)",
            Scope::Group("s".to_owned()),
        ),
        (
            "input c: equity_bar\nrolling_corr(pct_change(c.close), mean(pct_change(c.close)), 5)",
            Scope::Instrument,
        ),
    ] {
        assert_eq!(accepts(source).output_type().scope, Some(scope), "{source}");
    }
    rejects(
        "input c: equity_bar\ninput s: sector33\ninput t: sector33\ngroup_mean(c.volume, s) - group_mean(c.volume, t)",
        "DSL_SCOPE_MISMATCH",
    );
    rejects(&format!("{BAR}rank(mean(c.volume))"), "DSL_TYPE_MISMATCH");
    rejects(
        &format!("{BAR}group_mean(c.volume, c.close)"),
        "DSL_TYPE_MISMATCH",
    );
    rejects(&format!("{BAR}lag(1, 2) + c.close"), "DSL_TYPE_MISMATCH");
    let out = accepts(&format!("{BAR}rank(c.volume)"));
    assert_eq!(
        out.output_type(),
        &Type {
            scope: Some(Scope::Instrument),
            kind: Kind::Number(Unit::base(qrp_dsl::Base::PercentileRank))
        }
    );
    accepts(&format!("{BAR}rank(c.volume) > 0.5"));
}

#[test]
fn windows_lags_and_bounds_are_validated() {
    rejects(&format!("{BAR}lag(c.close, -1)"), "DSL_NEGATIVE_LAG");
    accepts(&format!("{BAR}lag(c.close, 0)"));
    rejects(
        &format!("{BAR}rolling_mean(c.close, 0)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(
        &format!("{BAR}rolling_std(c.close, 1)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(&format!("{BAR}rci(c.close, 1)"), "DSL_INVALID_WINDOW");
    rejects(&format!("{BAR}wma(c.close, 0)"), "DSL_INVALID_WINDOW");
    accepts(&format!("{BAR}wma(c.close, 1)"));
    rejects(
        &format!("{BAR}rolling_mean_abs_dev(c.close, 0)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(
        &format!("{BAR}rolling_rank(c.close, 1)"),
        "DSL_INVALID_WINDOW",
    );
    accepts(&format!(
        "{BAR}rolling_rank(mean(pct_change(c.adj_close)), 60) <= 0.05"
    ));
    rejects(
        &format!("{BAR}rolling_beta_when(c.close < 1, c.close, c.volume, 1)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(
        &format!("{BAR}rolling_beta_when(c.close, c.close, c.volume, 5)"),
        "DSL_TYPE_MISMATCH",
    );
    rejects(
        &format!("{BAR}rolling_corr_when(c.close < 1, c.close < 2, c.volume, 5)"),
        "DSL_TYPE_MISMATCH",
    );
    accepts(&format!(
        "{BAR}rolling_corr_when(c.close < 1, c.close, c.volume, 5)"
    ));
    // A market condition and value (the help's example: the beta of the market's down days).
    accepts(&format!(
        "{BAR}rolling_beta_when(mean(pct_change(c.adj_close)) < 0, pct_change(c.adj_close), mean(pct_change(c.adj_close)), 120)"
    ));
    rejects(
        &format!("{BAR}difference(c.close, 0)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(
        &format!("{BAR}ema(c.close, 0, start=\"2024-01-04\")"),
        "DSL_INVALID_WINDOW",
    );
    // `ema` is a prefix function: its `start` is required.
    rejects(&format!("{BAR}ema(c.close, 12)"), "DSL_INVALID_ARGUMENTS");
    rejects(
        &format!("{BAR}rolling_mean(c.close, 2.0)"),
        "DSL_INVALID_WINDOW",
    );
    rejects(&format!("{BAR}clip(c.close, 10, 5)"), "DSL_INVALID_BOUNDS");
    rejects(
        &format!("{BAR}linear_score(c.close, 5, 5)"),
        "DSL_INVALID_BOUNDS",
    );
    rejects(
        &format!("{BAR}normal_score(c.close, 5, 0)"),
        "DSL_INVALID_BOUNDS",
    );
    rejects(
        &format!("{BAR}clip(c.close, c.open, 5)"),
        "DSL_INVALID_PARAMETER",
    );
    rejects(
        &format!("{BAR}clip(c.close, 0.1, c.volume)"),
        "DSL_INVALID_PARAMETER",
    );
    accepts(&format!("{BAR}digital_score(c.close, 5, 5)"));
    // `random(seed)`: the seed is a nonnegative integer literal or parameter.
    accepts(&format!("{BAR}random(1) < 0.02"));
    accepts(&format!("$s:3\n{BAR}random($s)"));
    rejects(&format!("{BAR}random(-1)"), "DSL_INVALID_PARAMETER");
    rejects(&format!("{BAR}random(0.5)"), "DSL_INVALID_PARAMETER");
    rejects(&format!("{BAR}random(c.close)"), "DSL_INVALID_PARAMETER");
    rejects(&format!("{BAR}random()"), "DSL_INVALID_ARGUMENTS");
    // `max` / `min` take two values of the same unit.
    accepts(&format!(
        "{BAR}max(c.high - c.low, abs(c.high - lag(c.close, 1)))"
    ));
    accepts(&format!("{BAR}min(c.close, 100)"));
    rejects(&format!("{BAR}max(c.close, c.volume)"), "DSL_UNIT_MISMATCH");
    rejects(&format!("{BAR}max(c.close > 1, 2)"), "DSL_TYPE_MISMATCH");
    rejects(&format!("{BAR}max(c.close)"), "DSL_INVALID_ARGUMENTS");
    rejects(&format!("{BAR}min(c.close, 1, 2)"), "DSL_INVALID_ARGUMENTS");
}

#[test]
fn start_must_be_a_date_or_an_explicit_timestamp() {
    accepts(&format!(
        "{BAR}wilder_mean(pct_change(c.close), 14, start=\"2024-01-04T09:00:00+09:00\")"
    ));
    accepts(&format!(
        "{BAR}wilder_mean(pct_change(c.close), 14, start=\"2024-01-04\")"
    ));
    rejects(
        &format!("{BAR}wilder_mean(pct_change(c.close), 14, start=\"2024/01/04\")"),
        "DSL_INVALID_START",
    );
    rejects(
        &format!("{BAR}wilder_mean(pct_change(c.close), 14, start=\"2024-01-04T00:00:00\")"),
        "DSL_INVALID_START",
    );
    rejects(
        &format!("{BAR}cumulative_max(c.close, start=5)"),
        "DSL_INVALID_START",
    );
    rejects(
        &format!("{BAR}lag(c.close, \"2024-01-04T00:00:00Z\")"),
        "DSL_INVALID_START",
    );
    rejects(
        &format!("{BAR}bars_since(c.close, start=\"2024-01-04T00:00:00Z\")"),
        "DSL_TYPE_MISMATCH",
    );
}

#[test]
fn diagnostics_carry_source_spans() {
    let source = format!("{BAR}c.close + c.volume");
    let diagnostics = compile(&source).unwrap_err();
    let start = BAR.chars().count();
    assert_eq!(
        diagnostics[0].span,
        Span::new(start, start + "c.close + c.volume".len())
    );
    let all = compile(&format!("{BAR}(c.close + c.volume) + (c.open + c.volume)")).unwrap_err();
    assert_eq!(
        all.len(),
        2,
        "every independent diagnostic is reported: {all:?}"
    );
}

#[test]
fn canonical_form_and_digest() {
    let a = accepts("$w:20\ninput primary c: equity_bar\nrolling_mean(x=c.close,window=$w)");
    let b = accepts("\n$w : 20\n\ninput   primary c:equity_bar\n\n rolling_mean( c.close , $w )\n");
    assert_eq!(
        a.canonical(),
        "$w:20\ninput primary c: equity_bar\nrolling_mean(c.close, $w)"
    );
    assert_eq!(a.canonical(), b.canonical());
    assert_eq!(a.digest(), b.digest());
    assert_eq!(a.digest().len(), 64);
    let c = accepts("$w:21\ninput primary c: equity_bar\nrolling_mean(c.close, $w)");
    assert_ne!(
        a.digest(),
        c.digest(),
        "the declared default is part of the definition"
    );
    let start = accepts(&format!(
        "{BAR}cumulative_max(c.close, start=\"2024-01-04T09:00:00+09:00\")"
    ));
    assert!(
        start
            .canonical()
            .ends_with("cumulative_max(c.close, \"2024-01-04T00:00:00Z\")")
    );
}

#[test]
fn shared_declarations_may_be_unused_by_one_root() {
    let source = "$k:1\nimport primary jquants.equity.daily as s\nimport jquants.classification.sector33 as g\ns.close > 0";
    let codes: Vec<&str> = Program::compile(source, Mode::Strategy, &[])
        .unwrap_err()
        .iter()
        .map(|d| d.code)
        .collect();
    assert_eq!(codes, vec!["DSL_UNUSED_PARAMETER"]);
    let program = Program::compile_shared(source, Mode::Strategy, &[]).unwrap();
    assert_eq!(program.parameter_value("k"), Some(ParamValue::Int(1)));
}

#[test]
fn a_named_intermediate_expression_has_its_own_diagnostic() {
    let found = compile(&format!(
        "{BAR}rsi = wilder_mean(c.close, 14, start=\"2025-01-06T00:00:00Z\")"
    ))
    .unwrap_err();
    assert_eq!(found[0].code, "DSL_NAMED_EXPRESSION");
    assert!(
        found[0].message.contains("`rsi = ...`"),
        "{}",
        found[0].message
    );
}

#[test]
fn an_unknown_function_names_the_closest_one() {
    let found = compile(&format!(
        "{BAR}wilder_maen(c.close, 14, start=\"2025-01-06T00:00:00Z\")"
    ))
    .unwrap_err();
    assert_eq!(found[0].code, "DSL_UNKNOWN_FUNCTION");
    assert!(
        found[0].message.contains("`wilder_mean` のことですか"),
        "{}",
        found[0].message
    );
    // A name other tools use for a function here names that function.
    let elsewhere = compile(&format!("{BAR}moving_average(c.close, 5)")).unwrap_err();
    assert!(
        elsewhere[0].message.contains("`rolling_mean` のことですか"),
        "{}",
        elsewhere[0].message
    );
    let far = compile(&format!("{BAR}frobnicate(c.close, 5)")).unwrap_err();
    assert!(
        !far[0].message.contains("のことですか"),
        "{}",
        far[0].message
    );
}

#[test]
fn start_first_is_kept_in_the_canonical_text_and_first_stays_a_usable_alias() {
    let text = canonical(&format!("{BAR}cumulative_sum(c.close, start=first)"));
    assert_eq!(text, "cumulative_sum(c.close, first)");
    accepts("input primary first: equity_bar\ncumulative_max(first.close, start=first)");
}

#[test]
fn if_takes_a_condition_and_two_branches_of_one_type() {
    // Numbers of one unit (a literal takes the other branch's unit), or Conditions.
    accepts(&format!("{BAR}if(c.close > 100, c.close, 100)"));
    accepts(&format!(
        "{BAR}if(c.close > 100, 3, 1.5) * (c.close / c.open)"
    ));
    accepts(&format!(
        "{BAR}if(c.close > 100, c.close > 90, c.close < 90)"
    ));
    // The result has the finer scope of the three operands.
    let program = accepts(&format!("{BAR}if(c.close > 100, 3, 1.5)"));
    assert_eq!(
        program.node_type(program.source().ast.root),
        &Type {
            scope: Some(Scope::Instrument),
            kind: Kind::Number(Unit::ratio()),
        }
    );
    rejects(&format!("{BAR}if(c.close, 1, 2)"), "DSL_TYPE_MISMATCH");
    rejects(
        &format!("{BAR}if(c.close > 100, c.close > 1, 2)"),
        "DSL_TYPE_MISMATCH",
    );
    rejects(
        &format!("{BAR}if(c.close > 100, c.close, c.volume)"),
        "DSL_UNIT_MISMATCH",
    );
    rejects(
        &format!("{BAR}if(c.close > 100, 1)"),
        "DSL_INVALID_ARGUMENTS",
    );
    rejects(
        &format!("{BAR}if(c.close > 100, 1, 2, 3)"),
        "DSL_INVALID_ARGUMENTS",
    );
}

#[test]
fn a_bool_parameter_is_a_constant_condition_that_joins_the_logic() {
    let head = format!("$f:true\n{BAR}");
    for expression in [
        "!$f | c.close > 100",
        "$f | c.close > 100",
        "$f & c.close > 100",
        "if($f, c.close, c.open)",
        "if(c.close > 100, $f, c.close > 50)",
        "c.close * $f",
    ] {
        let program = accepts(&format!("{head}{expression}"));
        assert_eq!(
            program.output_type().scope,
            Some(Scope::Instrument),
            "{expression}"
        );
    }
    // `true` and `false` are constant Conditions too.
    accepts(&format!("{BAR}true & c.close > 100"));
    accepts(&format!("{BAR}!false | c.close > 100"));
    // A constant Condition has no series scope; a comparison of parameters is constant.
    let program = accepts(&format!("$k:1\n{BAR}$k == 1 | c.close > 100000"));
    assert_eq!(program.output_type().scope, Some(Scope::Instrument));
    let program = accepts(&format!("$k:1\n{BAR}if($k == 1, c.close, c.open)"));
    assert_eq!(program.output_type().scope, Some(Scope::Instrument));
    // A number is still not a Condition.
    rejects(&format!("{BAR}!1 | c.close > 100"), "DSL_TYPE_MISMATCH");
    rejects(
        &format!("$k:1\n{BAR}$k | c.close > 100"),
        "DSL_TYPE_MISMATCH",
    );
}

#[test]
fn an_if_on_parameters_alone_plans_only_the_branch_it_selects() {
    let source = |branch: &str| format!("$k:1\n{BAR}{branch}");
    let program = |text: &str, k: i64| {
        Program::compile(&source(text), Mode::Feature, &[("k", ParamValue::Int(k))]).unwrap()
    };
    let a = "rolling_mean(c.close, 5)";
    let b = "rolling_std(c.close, 7) + rolling_mean(c.close, 9)";
    let chosen = format!("if($k == 1, {a}, {b})");
    // `$k` must be used: the alone programs read it through a comparison that is constant.
    let alone_a = Program::compile(&format!("{BAR}{a}"), Mode::Feature, &[]).unwrap();
    let alone_b = Program::compile(&format!("{BAR}{b}"), Mode::Feature, &[]).unwrap();
    assert_eq!(
        qrp_dsl::plan_nodes(&[&program(&chosen, 1)]),
        qrp_dsl::plan_nodes(&[&alone_a])
    );
    assert_eq!(
        qrp_dsl::plan_nodes(&[&program(&chosen, 2)]),
        qrp_dsl::plan_nodes(&[&alone_b])
    );
    // A Bool parameter and `!` choose too.
    let flagged = |f: bool| {
        Program::compile(
            &format!("$f:true\n{BAR}if(!$f, {a}, {b})"),
            Mode::Feature,
            &[("f", ParamValue::Bool(f))],
        )
        .unwrap()
    };
    assert_eq!(
        qrp_dsl::plan_nodes(&[&flagged(false)]),
        qrp_dsl::plan_nodes(&[&alone_a])
    );
    assert_eq!(
        qrp_dsl::plan_nodes(&[&flagged(true)]),
        qrp_dsl::plan_nodes(&[&alone_b])
    );
    // A condition that reads data is not folded: both branches are planned.
    let data = Program::compile(
        &format!("{BAR}if(c.close > 100, {a}, {b})"),
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert!(qrp_dsl::plan_nodes(&[&data]) > qrp_dsl::plan_nodes(&[&alone_a]) + 3);
}
