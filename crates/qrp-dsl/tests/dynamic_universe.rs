//! The dynamic population of a Strategy's `universe(…)` (docs/spec/dsl.md §5): conditions over
//! the data in two stages — the first judged for each instrument on its own, the second
//! (cross-sectional functions) counted over the instruments the first lets in. The cross-sectional
//! functions of the roles count only the members.

mod common;

use common::*;
use qrp_dsl::{Mode, Program, Targets};

const A: &str = "13010";
const B: &str = "72030";
const C: &str = "67580";
const D: &str = "99840";

/// Four instruments with constant closes 10, 20, 30, 40 over three days, and a fourth day on which
/// A's close jumps to 50.
fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    w.closes(A, &[Some(10.0), Some(10.0), Some(10.0), Some(50.0)]);
    w.closes(B, &[Some(20.0); 4]);
    w.closes(C, &[Some(30.0); 4]);
    w.closes(D, &[Some(40.0); 4]);
    let days: Vec<_> = w.sessions.iter().copied().take(4).collect();
    for code in [A, B, C, D] {
        for d in &days {
            w.classified_row(code, *d, Some("3700"), None, None);
        }
    }
    w
}

const IMPORT: &str = "import primary jquants.equity.daily as s\n";

fn compile(expression: &str) -> Program {
    Program::compile_shared(&format!("{IMPORT}{expression}"), Mode::Strategy, &[])
        .unwrap_or_else(|d| panic!("{expression}: {d:?}"))
}

fn eval(
    view: &qrp_data::View,
    role: &Program,
    from: qrp_data::Date,
    to: qrp_data::Date,
) -> Vec<Out> {
    let targets = Targets::Instruments(
        ["JP_1301", "JP_7203", "JP_6758", "JP_9984"]
            .map(String::from)
            .to_vec(),
    );
    run_with(view, role, from, to, targets).unwrap()
}

const OUT: Result<f64, &str> = Err("OUTSIDE_PRIMARY_MEMBERSHIP");

#[test]
fn the_first_stage_limits_the_population_the_cross_sections_count() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // Without a population: all four are ranked.
    let plain = eval(&view, &compile("rank(s.close)"), s[0], s[2]);
    assert_values(&plain[0], &[Ok(0.0); 3]);
    assert_values(&plain[3], &[Ok(1.0); 3]);
    // Only the instruments with a close of 20 or more are members: A is outside, and the others are
    // ranked among themselves.
    let role = compile("rank(s.close)").with_population(Some(compile("s.close >= 20")), None);
    let out = eval(&view, &role, s[0], s[2]);
    assert_values(&out[0], &[OUT; 3]);
    assert_values(&out[1], &[Ok(0.0); 3]);
    assert_values(&out[2], &[Ok(0.5); 3]);
    assert_values(&out[3], &[Ok(1.0); 3]);
}

#[test]
fn the_second_stage_is_counted_over_the_first() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // The top two closes of the instruments with a close above 15: D and C. B and A are outside.
    let role = compile("rank(s.close)").with_population(
        Some(compile("s.close > 15")),
        Some(compile("top_n(s.close, 2)")),
    );
    let out = eval(&view, &role, s[0], s[2]);
    assert_values(&out[0], &[OUT; 3]);
    assert_values(&out[1], &[OUT; 3]);
    assert_values(&out[2], &[Ok(0.0); 3]);
    assert_values(&out[3], &[Ok(1.0); 3]);
    // The second stage alone counts the whole static population: the top 3 of all four.
    let role = compile("rank(s.close)").with_population(None, Some(compile("top_n(s.close, 3)")));
    let out = eval(&view, &role, s[0], s[2]);
    assert_values(&out[0], &[OUT; 3]);
    assert_values(&out[1], &[Ok(0.0); 3]);
    assert_values(&out[3], &[Ok(1.0); 3]);
}

#[test]
fn the_population_is_judged_again_every_day() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // A's close jumps to 50 on the fourth day: it takes the first place and B drops out of the top 3.
    let role = compile("rank(s.close)").with_population(None, Some(compile("top_n(s.close, 3)")));
    let out = eval(&view, &role, s[0], s[3]);
    assert_values(&out[0], &[OUT, OUT, OUT, Ok(1.0)]);
    assert_values(&out[1], &[Ok(0.0), Ok(0.0), Ok(0.0), OUT]);
    assert_values(&out[2], &[Ok(0.5), Ok(0.5), Ok(0.5), Ok(0.0)]);
    assert_values(&out[3], &[Ok(1.0), Ok(1.0), Ok(1.0), Ok(0.5)]);
}

#[test]
fn a_role_with_the_population_differs_from_the_plain_role_in_identity_only() {
    let plain = compile("s.close > 1");
    let limited = compile("s.close > 1").with_population(None, Some(compile("top_n(s.close, 3)")));
    assert_ne!(plain.digest(), limited.digest());
    assert!(limited.population_digest().is_some());
    assert!(plain.population_digest().is_none());
    // The same population has the same identity.
    let again = compile("s.close > 1").with_population(None, Some(compile("top_n(s.close, 3)")));
    assert_eq!(limited.digest(), again.digest());
    // A cross-sectional function is found in a term.
    assert!(compile("top_n(s.close, 3)").reads_cross_section());
    assert!(!compile("s.close >= 20").reads_cross_section());
}

fn declared(lines: &str, expression: &str) -> Result<Program, Vec<qrp_dsl::Diagnostic>> {
    Program::compile_shared(&format!("{IMPORT}{lines}{expression}"), Mode::Strategy, &[])
}

#[test]
fn universe_lines_of_the_declarations_make_the_two_stages() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // The same as `with_population(Some("s.close > 15"), Some("top_n(s.close, 2)"))`: each line is a term,
    // the terms without a cross-sectional function are the first stage.
    let role = declared(
        "universe top_n(s.close, 2)\nuniverse s.close > 15\n",
        "rank(s.close)",
    )
    .unwrap();
    assert!(role.population_digest().is_some());
    let out = eval(&view, &role, s[0], s[2]);
    assert_values(&out[0], &[OUT; 3]);
    assert_values(&out[1], &[OUT; 3]);
    assert_values(&out[2], &[Ok(0.0); 3]);
    assert_values(&out[3], &[Ok(1.0); 3]);
    // Two terms of one stage are both required.
    let role = declared(
        "universe s.close > 15\nuniverse s.close < 40\n",
        "rank(s.close)",
    )
    .unwrap();
    let out = eval(&view, &role, s[0], s[2]);
    assert_values(&out[0], &[OUT; 3]);
    assert_values(&out[1], &[Ok(0.0); 3]);
    assert_values(&out[2], &[Ok(1.0); 3]);
    assert_values(&out[3], &[OUT; 3]);
    // The population is part of the program's identity.
    let plain = declared("", "rank(s.close)").unwrap();
    assert_ne!(plain.digest(), role.digest());
}

#[test]
fn a_universe_term_that_is_not_a_condition_of_each_instrument_is_refused() {
    for (lines, code) in [
        ("universe s.close\n", "DSL_UNIVERSE_TERM_TYPE"),
        ("universe nothing(s.close)\n", "DSL_UNKNOWN_FUNCTION"),
    ] {
        let error = declared(lines, "rank(s.close)").unwrap_err();
        assert_eq!(error[0].code, code, "{lines}: {error:?}");
        // The refusal points at the line.
        assert_eq!(error[0].span.start, IMPORT.chars().count(), "{lines}");
    }
}
