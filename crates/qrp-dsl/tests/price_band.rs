//! A price-band restriction of the primary input (docs/spec/dsl.md §5, population.md rule
//! 4c): an instrument whose unadjusted close of the decision day is outside the band is
//! outside the universe that day, so the cross-sectional functions count only the in-band.

mod common;

use common::*;
use qrp_dsl::{MarketSet, Mode, PriceBand, Program, Targets};

const A: &str = "13010";
const B: &str = "72030";
const C: &str = "67580";

fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    // Day 1 nobody is in 500..5000; day 2 everybody is (B is on the lower bound);
    // day 3 only B (on the upper bound) is.
    w.closes(A, &[Some(100.0), Some(600.0), Some(6000.0)]);
    w.closes(B, &[Some(400.0), Some(500.0), Some(5000.0)]);
    w.closes(C, &[Some(10000.0), Some(3000.0), Some(20.0)]);
    for id in [A, B, C] {
        w.classify_market(id, &[Some("0111"); 3]);
    }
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
fn outside_the_band_is_outside_the_universe_and_cross_sections_count_only_members() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();

    let banded = eval(
        &view,
        "input primary c: equity_bar price 500..5000\nrank(c.close)",
        s[0],
        s[2],
    );
    // A: out, in (600), out (6000).
    assert_values(
        &banded[0],
        &[
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(0.5),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    // B: out (400), in on the lower bound, in on the upper bound.
    assert_values(
        &banded[1],
        &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"), Ok(0.0), Ok(0.5)],
    );
    // C: out (10000), in (3000), out (20).
    assert_values(
        &banded[2],
        &[
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(1.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
}

#[test]
fn history_is_not_cut_by_the_band() {
    // The band judges the decision day only: a function that looks back reads the
    // instrument's own past, in or out of the band on that day.
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let banded = eval(
        &view,
        "input primary c: equity_bar price 500..5000\nlag(c.close, 1)",
        s[1],
        s[2],
    );
    // A: day 2 in the band (looks back to 100, outside it), day 3 out.
    assert_values(&banded[0], &[Ok(100.0), Err("OUTSIDE_PRIMARY_MEMBERSHIP")]);
    // B: day 2 on the lower bound (looks back to 400), day 3 on the upper bound.
    assert_values(&banded[1], &[Ok(400.0), Ok(500.0)]);
}

#[test]
fn one_sided_bands() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let low = eval(
        &view,
        "input primary c: equity_bar price ..400\nc.close",
        s[0],
        s[2],
    );
    // A: 100 in, 600 out, 6000 out. B: 400 (the bound) in, then out.
    assert_values(
        &low[0],
        &[
            Ok(100.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    assert_values(
        &low[1],
        &[
            Ok(400.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    let high = eval(
        &view,
        "input primary c: equity_bar price 5000..\nc.close",
        s[0],
        s[2],
    );
    // C: 10000 in, then out. B: 5000 (the bound) on the last day.
    assert_values(
        &high[2],
        &[
            Ok(10000.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    assert_values(
        &high[1],
        &[
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Ok(5000.0),
        ],
    );
}

#[test]
fn the_band_text_is_canonical_and_an_unrestricted_import_is_unchanged() {
    let plain = Program::compile_shared("input primary c: equity_bar\nc.close", Mode::Feature, &[])
        .unwrap();
    assert!(plain.restriction().is_all());
    assert_eq!(plain.restriction().band, PriceBand::NONE);

    let banded = Program::compile_shared(
        "input primary c: equity_bar price 500 .. 5000\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_ne!(banded.digest(), plain.digest());
    assert_eq!(banded.restriction().markets, MarketSet::ALL);
    assert_eq!(
        banded.restriction().band,
        PriceBand::new(Some(500.0), Some(5000.0)).unwrap()
    );
    assert_eq!(
        banded.canonical().lines().next(),
        Some("input primary c: equity_bar price 500..5000")
    );

    // Whichever order the clauses are written in, the canonical text is markets first.
    let a = Program::compile_shared(
        "input primary c: equity_bar price 500..5000 markets 111\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    let b = Program::compile_shared(
        "input primary c: equity_bar markets 111 price 500..5000\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_eq!(a.digest(), b.digest());
    assert_eq!(
        a.canonical().lines().next(),
        Some("input primary c: equity_bar markets 111 price 500..5000")
    );

    let low = Program::compile_shared(
        "input primary c: equity_bar price ..5000\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_eq!(
        low.canonical().lines().next(),
        Some("input primary c: equity_bar price ..5000")
    );
}

#[test]
fn a_bad_clause_is_refused_and_a_feature_cannot_carry_one() {
    for source in [
        "input primary c: equity_bar price 5000..500\nc.close",
        "input primary c: equity_bar price ..\nc.close",
        "input primary c: equity_bar price 0..100\nc.close",
        "input primary c: equity_bar price -5..100\nc.close",
        "input primary c: equity_bar price 500\nc.close",
        "input primary c: equity_bar price abc..100\nc.close",
        "input primary c: equity_bar price\nc.close",
        "input primary c: equity_bar price 100..200 price 100..200\nc.close",
    ] {
        let error = Program::compile_shared(source, Mode::Feature, &[]).unwrap_err();
        assert!(
            [
                "DSL_INVALID_PRICE_BAND",
                "DSL_INVALID_RESTRICTION",
                "DSL_MALFORMED_INPUT"
            ]
            .contains(&error[0].code),
            "{source}: {}",
            error[0].code
        );
    }
    let error = Program::compile(
        "input primary c: equity_bar price 500..5000\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_IN_FEATURE");

    // The Strategy's import carries it; a non-primary import cannot.
    let strategy = Program::compile_shared(
        "import primary jquants.equity.daily as s markets 111,112 price 500..5000\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert_eq!(strategy.restriction().markets.codes(), vec![111, 112]);
    assert_eq!(
        strategy.restriction().band,
        PriceBand::new(Some(500.0), Some(5000.0)).unwrap()
    );
    let error = Program::compile_shared(
        "import primary jquants.equity.daily as s\nimport jquants.equity.daily as t price 500..5000\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_NOT_PRIMARY");
}

#[test]
fn an_alias_may_be_spelled_price() {
    let plain = Program::compile_shared(
        "import primary jquants.equity.daily as price\nprice.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert!(plain.restriction().is_all());
    let restricted = Program::compile_shared(
        "import primary jquants.equity.daily as price price 500..5000\nprice.close",
        Mode::Strategy,
        &[],
    )
    .unwrap();
    assert_eq!(
        restricted.restriction().band,
        PriceBand::new(Some(500.0), Some(5000.0)).unwrap()
    );
    assert_eq!(
        qrp_dsl::declared_restriction("import primary jquants.equity.daily as price price ..300")
            .band,
        PriceBand::new(None, Some(300.0)).unwrap()
    );
}

#[test]
fn inputs_are_normalized_before_they_are_hashed() {
    use qrp_dsl::normalize_inputs;
    assert_eq!(
        normalize_inputs("input primary s: equity_bar price 500 .. 5000 markets 112, 111"),
        "input primary s: equity_bar markets 111,112 price 500..5000"
    );
    assert_eq!(
        normalize_inputs("input primary s: equity_bar markets 113,111,112 price 500..5000"),
        "input primary s: equity_bar price 500..5000"
    );
    assert_eq!(
        normalize_inputs("input primary s: equity_bar price 9..1"),
        "input primary s: equity_bar price 9..1"
    );
}
