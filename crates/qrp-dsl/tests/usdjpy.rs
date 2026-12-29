//! The USD/JPY rate input (`usdjpy` / `boj.fx.usdjpy`, docs/spec/dsl.md §3).

mod common;

use common::*;
use qrp_dsl::{Mode, Program, Targets};

const A: &str = "13010";
const B: &str = "72030";

/// Six sessions (2024-01-08..=2024-01-15); A and B priced every day; the rate of the four
/// weekdays before them and of the sessions, a holiday of the 日本銀行 (NULL) on 01-10.
fn world() -> (tempfile::TempDir, qrp_data::View, Vec<qrp_data::Date>) {
    let mut w = World::new("2024-01-01", "2024-01-15");
    let n = w.sessions.len();
    w.closes(A, &vec![Some(10.0); n]);
    w.closes(B, &vec![Some(20.0); n]);
    w.classify(A, Some("0050"));
    w.classify(B, Some("3700"));
    for (k, d) in w.sessions.clone().into_iter().enumerate() {
        w.usdjpy(d, (d != day("2024-01-10")).then_some(140.0 + k as f64));
    }
    let s = w.sessions.clone();
    let (root, view) = w.open();
    (root, view, s)
}

#[test]
fn a_day_reads_the_rate_of_two_sessions_before() {
    let (_root, view, s) = world();
    let out = run_with(
        &view,
        &compile("input fx: usdjpy\nfx.rate"),
        s[2],
        s[s.len() - 1],
        Targets::Market,
    )
    .unwrap();
    // Session k reads the rate of session k-2: 140+k-2; 01-10 (session 7) is NULL.
    let expected: Vec<Result<f64, &str>> = (2..s.len())
        .map(|k| {
            if s[k - 2] == day("2024-01-10") {
                Err("MISSING_VALUE")
            } else {
                Ok(140.0 + (k - 2) as f64)
            }
        })
        .collect();
    assert_values(&out[0], &expected);
    // The first two sessions of the calendar have no session two days before.
    let out = run_with(
        &view,
        &compile("input fx: usdjpy\nfx.rate"),
        s[0],
        s[1],
        Targets::Market,
    )
    .unwrap();
    assert_values(&out[0], &[Err("MISSING_ROW"), Err("MISSING_ROW")]);
}

#[test]
fn the_rate_is_given_to_every_instrument() {
    let (_root, view, s) = world();
    let last = s.len() - 1;
    let out = run(
        &view,
        "input primary c: equity_bar\ninput fx: usdjpy\nc.close / fx.rate",
        s[last],
        s[last],
        &["JP_1301", "JP_7203"],
    );
    let rate = 140.0 + (last - 2) as f64;
    assert_values(&out[0], &[Ok(10.0 / rate)]);
    assert_values(&out[1], &[Ok(20.0 / rate)]);
    // A history function of the rate skips the holiday like any other missing day.
    let out = run_with(
        &view,
        &compile("input fx: usdjpy\npct_change(fx.rate, 1)"),
        s[3],
        s[last],
        Targets::Market,
    )
    .unwrap();
    let holiday = s.iter().position(|d| *d == day("2024-01-10")).unwrap();
    let expected: Vec<Result<f64, &str>> = (3..=last)
        .map(|k| {
            let source = k - 2;
            let previous = if source - 1 == holiday {
                source - 2
            } else {
                source - 1
            };
            if source == holiday {
                Err("MISSING_VALUE")
            } else {
                Ok((140.0 + source as f64) / (140.0 + previous as f64) - 1.0)
            }
        })
        .collect();
    assert_values(&out[0], &expected);
}

#[test]
fn a_strategy_imports_the_rate() {
    let program = Program::compile(
        "import primary jquants.equity.daily as s\nimport boj.fx.usdjpy as fx\ns.close * fx.rate > 1000",
        Mode::Strategy,
        &[],
    );
    assert!(program.is_ok(), "{program:?}");
}

#[test]
fn the_rate_is_neither_a_primary_nor_a_price() {
    let codes = |source: &str| match Program::compile(source, Mode::Feature, &[]) {
        Ok(_) => Vec::new(),
        Err(d) => d.iter().map(|d| d.code).collect(),
    };
    assert_eq!(
        codes("input primary fx: usdjpy\nfx.rate"),
        ["DSL_INVALID_PRIMARY"]
    );
    assert_eq!(
        codes("input fx: usdjpy\nfx.close"),
        ["DSL_UNKNOWN_ASSET_FIELD"]
    );
    // JPY/USD is its own unit: it does not add to a price.
    assert_eq!(
        codes("input primary c: equity_bar\ninput fx: usdjpy\nc.close + fx.rate"),
        ["DSL_UNIT_MISMATCH"]
    );
}
