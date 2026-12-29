//! A restriction of the primary input to market divisions (docs/spec/dsl.md §5,
//! population.md rule 4b): the universe, so the cross-sectional functions, count only the
//! chosen markets.

mod common;

use common::*;
use qrp_dsl::{MarketSet, Mode, Program, Targets};

const A: &str = "13010";
const B: &str = "72030";
const C: &str = "67580";

fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    w.closes(A, &[Some(10.0); 3]);
    w.closes(B, &[Some(20.0); 3]);
    w.closes(C, &[Some(30.0); 3]);
    // A is Prime, B is Standard, C moves from Standard to Growth on the second day.
    w.classify_market(A, &[Some("0111"); 3]);
    w.classify_market(B, &[Some("0112"); 3]);
    w.classify_market(C, &[Some("0112"), Some("0113"), Some("0113")]);
    w
}

fn eval(view: &qrp_data::View, source: &str, from: qrp_data::Date, to: qrp_data::Date) -> Vec<Out> {
    let program = Program::compile_shared(source, Mode::Feature, &[]).unwrap_or_else(|d| {
        panic!("{source}: {d:?}");
    });
    let targets =
        Targets::Instruments(["JP_1301", "JP_7203", "JP_6758"].map(String::from).to_vec());
    run_with(view, &program, from, to, targets).unwrap()
}

#[test]
fn a_restriction_makes_the_other_markets_outside_and_cross_sections_count_only_members() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let all = eval(
        &view,
        "input primary c: equity_bar\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(&all[0], &[Ok(0.0); 3]);
    assert_values(&all[1], &[Ok(0.5); 3]);
    assert_values(&all[2], &[Ok(1.0); 3]);

    // Prime and Standard: C is a member on the first day only.
    let two = eval(
        &view,
        "input primary c: equity_bar markets 111,112\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(&two[0], &[Ok(0.0); 3]);
    assert_values(&two[1], &[Ok(0.5), Ok(1.0), Ok(1.0)]);
    assert_values(
        &two[2],
        &[
            Ok(1.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );

    // Growth only: nobody on the first day.
    let growth = eval(
        &view,
        "input primary c: equity_bar markets 113\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(&growth[0], &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"); 3]);
    assert_values(
        &growth[2],
        &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"), Ok(0.5), Ok(0.5)],
    );
}

#[test]
fn all_three_markets_are_the_unrestricted_import() {
    let a = Program::compile_shared(
        "input primary c: equity_bar markets 113,111,112\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    let b = Program::compile_shared("input primary c: equity_bar\nc.close", Mode::Feature, &[])
        .unwrap();
    assert_eq!(a.digest(), b.digest());
    assert_eq!(a.restriction().markets, MarketSet::ALL);
    let two = Program::compile_shared(
        "input primary c: equity_bar markets 112 , 111\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_ne!(two.digest(), b.digest());
    assert_eq!(two.restriction().markets.codes(), vec![111, 112]);
    assert_eq!(
        two.canonical().lines().next(),
        Some("input primary c: equity_bar markets 111,112")
    );
}

#[test]
fn a_bad_clause_is_refused_and_a_feature_cannot_carry_one() {
    for (source, code) in [
        (
            "input primary c: equity_bar markets 114\nc.close",
            "DSL_INVALID_MARKETS",
        ),
        (
            "input primary c: equity_bar markets\nc.close",
            "DSL_MALFORMED_INPUT",
        ),
        (
            "input primary c: equity_bar markets 111,\nc.close",
            "DSL_INVALID_MARKETS",
        ),
    ] {
        let error = Program::compile_shared(source, Mode::Feature, &[]).unwrap_err();
        assert_eq!(error[0].code, code, "{source}");
    }
    let error = Program::compile(
        "input primary c: equity_bar markets 111\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_IN_FEATURE");
    // The Strategy's import carries it; a non-primary import cannot.
    let strategy = Program::compile_shared(
        "import primary jquants.equity.daily as s markets 111\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert_eq!(strategy.restriction().markets.codes(), vec![111]);
    let error = Program::compile_shared(
        "import primary jquants.equity.daily as s\nimport jquants.equity.daily as t markets 111\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_NOT_PRIMARY");
}

/// An alias spelled `markets` was valid before the clause; the clause is read after
/// `asset as alias` by position.
#[test]
fn an_alias_may_be_spelled_markets() {
    let plain = Program::compile_shared(
        "import primary jquants.equity.daily as markets\nmarkets.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert_eq!(plain.restriction().markets, MarketSet::ALL);
    let restricted = Program::compile_shared(
        "import primary jquants.equity.daily as markets markets 111,113\nmarkets.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert_eq!(restricted.restriction().markets.codes(), vec![111, 113]);
    assert_eq!(
        qrp_dsl::declared_restriction("import primary jquants.equity.daily as markets markets 112")
            .markets
            .codes(),
        vec![112]
    );
    // What follows the alias must be the clause.
    let error = Program::compile_shared(
        "import primary jquants.equity.daily as s extra\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_MALFORMED_IMPORT");
}

#[test]
fn inputs_are_normalized_before_they_are_hashed() {
    use qrp_dsl::normalize_inputs;
    assert_eq!(
        normalize_inputs("input primary s: equity_bar markets 112, 111"),
        "input primary s: equity_bar markets 111,112"
    );
    assert_eq!(
        normalize_inputs("input primary s: equity_bar markets 113,111,112"),
        "input primary s: equity_bar"
    );
    // Other lines, and a line that does not parse, are unchanged.
    assert_eq!(
        normalize_inputs("input primary s: equity_bar\ninput g: sector33"),
        "input primary s: equity_bar\ninput g: sector33"
    );
    assert_eq!(
        normalize_inputs("input primary s: equity_bar markets 9"),
        "input primary s: equity_bar markets 9"
    );
}
