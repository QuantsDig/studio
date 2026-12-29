//! A restriction of the primary input to industries and size categories (docs/spec/dsl.md §5,
//! population.md rules 4c, 4d): the universe, so the cross-sectional functions count only the
//! chosen instruments, judged by the classification row in force on each day.

mod common;

use common::*;
use qrp_dsl::{Mode, Program, ScaleSet, SectorSet, Targets};

const A: &str = "13010";
const B: &str = "72030";
const C: &str = "67580";

/// A: foods, Core30 → Small 1 on the second day. B: transport equipment, Large70. C: electric
/// appliances, no size category.
fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-02-29");
    w.closes(A, &[Some(10.0); 3]);
    w.closes(B, &[Some(20.0); 3]);
    w.closes(C, &[Some(30.0); 3]);
    let days: Vec<_> = w.sessions.iter().copied().take(3).collect();
    let scales = [
        ("TOPIX Core30", "TOPIX Small 1", "TOPIX Small 1"),
        ("TOPIX Large70", "TOPIX Large70", "TOPIX Large70"),
        ("", "", ""),
    ];
    for (k, (code, s33)) in [(A, "0050"), (B, "3700"), (C, "3650")]
        .into_iter()
        .enumerate()
    {
        for (t, d) in days.iter().enumerate() {
            let scale = [scales[k].0, scales[k].1, scales[k].2][t];
            w.classified_row(
                code,
                *d,
                Some(s33),
                (!scale.is_empty()).then_some(scale),
                None,
            );
        }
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
fn sectors_keep_only_the_chosen_industries_and_cross_sections_count_only_them() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // Transport equipment and electric appliances: B and C are ranked, A is outside.
    let two = eval(
        &view,
        "input primary c: equity_bar sectors 3700,3650\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(&two[0], &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"); 3]);
    assert_values(&two[1], &[Ok(0.0); 3]);
    assert_values(&two[2], &[Ok(1.0); 3]);
    // One industry: its only member has no one to be ranked against.
    let one = eval(
        &view,
        "input primary c: equity_bar sectors 3700\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(&one[0], &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"); 3]);
    assert_values(&one[2], &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"); 3]);
}

#[test]
fn scales_follow_the_classification_row_of_each_day() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // Core30 and Large70: A is a member on the first day only (it becomes Small 1), B always;
    // C has no size category, so it is never in a restricted set.
    let top = eval(
        &view,
        "input primary c: equity_bar scales core30,large70\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(
        &top[0],
        &[
            Ok(0.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    assert_values(&top[1], &[Ok(1.0), Ok(0.5), Ok(0.5)]);
    assert_values(&top[2], &[Err("OUTSIDE_PRIMARY_MEMBERSHIP"); 3]);
}

#[test]
fn the_axes_are_an_and() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // Foods or transport equipment, and Core30 or Large70: A on the first day, B always.
    let both = eval(
        &view,
        "input primary c: equity_bar sectors 0050,3700 scales core30,large70\nrank(c.close)",
        s[0],
        s[2],
    );
    assert_values(
        &both[0],
        &[
            Ok(0.0),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
            Err("OUTSIDE_PRIMARY_MEMBERSHIP"),
        ],
    );
    assert_values(&both[1], &[Ok(1.0), Ok(0.5), Ok(0.5)]);
}

#[test]
fn every_choice_is_the_unrestricted_import_and_the_text_is_canonical() {
    let plain = Program::compile_shared("input primary c: equity_bar\nc.close", Mode::Feature, &[])
        .unwrap();
    let all_scales = Program::compile_shared(
        "input primary c: equity_bar scales small2,small1,mid400,large70,core30\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_eq!(all_scales.digest(), plain.digest());
    assert_eq!(all_scales.restriction().scales, ScaleSet::ALL);
    let two = Program::compile_shared(
        "input primary c: equity_bar scales large70 , core30 sectors 3700,0050 markets 111\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap();
    assert_ne!(two.digest(), plain.digest());
    assert_eq!(two.restriction().sectors.codes(), vec!["0050", "3700"]);
    assert_eq!(two.restriction().scales.words(), vec!["core30", "large70"]);
    assert_eq!(
        two.canonical().lines().next(),
        Some("input primary c: equity_bar markets 111 sectors 0050,3700 scales core30,large70")
    );
    assert!(SectorSet::ALL.is_all());
    assert!(SectorSet::ALL.contains(None));
    assert!(!SectorSet::from_codes(&["0050"]).unwrap().contains(None));
}

#[test]
fn a_bad_clause_is_refused_and_inputs_are_normalized() {
    for (source, code) in [
        (
            "input primary c: equity_bar sectors 9999\nc.close",
            "DSL_INVALID_SECTORS",
        ),
        (
            "input primary c: equity_bar sectors 3700,\nc.close",
            "DSL_INVALID_SECTORS",
        ),
        (
            "input primary c: equity_bar scales huge\nc.close",
            "DSL_INVALID_SCALES",
        ),
        (
            "input primary c: equity_bar scales core30 scales mid400\nc.close",
            "DSL_INVALID_RESTRICTION",
        ),
        (
            "input primary c: equity_bar sectors\nc.close",
            "DSL_MALFORMED_INPUT",
        ),
    ] {
        let error = Program::compile_shared(source, Mode::Feature, &[]).unwrap_err();
        assert_eq!(error[0].code, code, "{source}");
    }
    let error = Program::compile(
        "input primary c: equity_bar sectors 3700\nc.close",
        Mode::Feature,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_IN_FEATURE");
    let error = Program::compile_shared(
        "import primary jquants.equity.daily as s\nimport jquants.equity.daily as t scales core30\ns.close",
        Mode::Strategy,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_RESTRICTION_NOT_PRIMARY");
    assert_eq!(
        qrp_dsl::normalize_inputs(
            "input primary s: equity_bar price 500.. scales large70,core30 sectors 3700,0050"
        ),
        "input primary s: equity_bar sectors 0050,3700 scales core30,large70 price 500.."
    );
    // A strategy's import carries them (as `markets`), alias spelled like a clause word.
    let strategy = qrp_dsl::declared_restriction(
        "import primary jquants.equity.daily as sectors sectors 3050 scales mid400",
    );
    assert_eq!(strategy.sectors.codes(), vec!["3050"]);
    assert_eq!(strategy.scales.words(), vec!["mid400"]);
}
