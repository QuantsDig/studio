//! USD/JPY at two instants of the day (`fx_session`, docs/spec/dsl.md §3): 09:00 in Japan and
//! the exchange's close, read from the 1-minute bars by a QQL search's expressions only.

mod common;

use common::*;
use qrp_dsl::{Mode, Program, Targets};

const A: &str = "13010";

/// The sessions of 2024-10-30..=2024-11-07 (11-04 is left out of the bars as a day the
/// currency market's minutes are not held), A priced every day.
fn world(bars: &dyn Fn(&mut World)) -> (tempfile::TempDir, qrp_data::View, Vec<qrp_data::Date>) {
    let mut w = World::new("2024-10-30", "2024-11-07");
    let n = w.sessions.len();
    w.closes(A, &vec![Some(10.0); n]);
    w.classify(A, Some("0050"));
    bars(&mut w);
    let s = w.sessions.clone();
    let (root, view) = w.open();
    (root, view, s)
}

fn query(source: &str) -> Program {
    Program::compile_query(source).unwrap_or_else(|d| panic!("{source}: {d:?}"))
}

fn market(view: &qrp_data::View, source: &str, s: &[qrp_data::Date]) -> Out {
    run_with(view, &query(source), s[0], s[s.len() - 1], Targets::Market)
        .unwrap()
        .remove(0)
}

#[test]
fn a_day_reads_the_mid_at_nine_and_at_the_exchanges_close() {
    let (_root, view, s) = world(&|w| {
        for (k, d) in w.sessions.clone().into_iter().enumerate() {
            if d == day("2024-11-04") {
                continue;
            }
            let level = 150.0 + k as f64;
            // The minute before 09:00, the 09:00 minute, and the minutes around both closes.
            w.fx_minute(d, 8, 59, level - 0.5, level - 0.4);
            w.fx_minute(d, 9, 0, level, level + 0.1);
            w.fx_minute(d, 15, 0, level + 1.0, level + 1.1);
            w.fx_minute(d, 15, 30, level + 2.0, level + 2.1);
        }
    });
    let open = market(&view, "input fx: fx_session\nfx.open", &s);
    let close = market(&view, "input fx: fx_session\nfx.close", &s);
    let expected = |at_close: bool| -> Vec<Result<f64, &str>> {
        s.iter()
            .enumerate()
            .map(|(k, d)| {
                if *d == day("2024-11-04") {
                    return Err("MISSING_ROW");
                }
                // The mid of the opening BID and ASK (0.004 apart).
                let level = 150.0 + k as f64 + 0.002;
                Ok(match at_close {
                    false => level,
                    // 15:00 up to 2024-11-01, 15:30 from 2024-11-05.
                    true if *d < day("2024-11-05") => level + 1.0,
                    true => level + 2.0,
                })
            })
            .collect()
    };
    assert_values(&open, &expected(false));
    assert_values(&close, &expected(true));
}

#[test]
fn without_a_bar_at_the_instant_the_last_bar_of_the_five_minutes_before_stands_for_it() {
    let (_root, view, s) = world(&|w| {
        let s = w.sessions.clone();
        // Day 0: the last bar before 09:00 begins at 08:56 (inside the 5 minutes).
        w.fx_minute(s[0], 8, 54, 148.0, 148.5);
        w.fx_minute(s[0], 8, 56, 149.0, 149.5);
        // Day 1: the last one begins at 08:54 (outside), and one begins after 09:00.
        w.fx_minute(s[1], 8, 54, 149.0, 149.5);
        w.fx_minute(s[1], 9, 1, 160.0, 160.5);
        // Day 2: exactly 5 minutes before.
        w.fx_minute(s[2], 8, 55, 151.0, 151.5);
    });
    let open = market(&view, "input fx: fx_session\nfx.open", &s[..3]);
    // The mid of the closing BID and ASK of that bar.
    assert_values(&open, &[Ok(149.502), Err("MISSING_ROW"), Ok(151.502)]);
}

#[test]
fn the_value_is_given_to_every_instrument_and_is_a_history_like_any_other() {
    let (_root, view, s) = world(&|w| {
        for (k, d) in w.sessions.clone().into_iter().enumerate() {
            w.fx_minute(d, 9, 0, 150.0 + k as f64, 150.0);
            w.fx_minute(d, 15, 0, 151.0 + k as f64, 150.0);
            w.fx_minute(d, 15, 30, 151.0 + k as f64, 150.0);
        }
    });
    let last = s.len() - 1;
    let targets = Targets::Instruments(vec!["JP_1301".to_owned()]);
    let out = run_with(
        &view,
        &query(
            "input primary c: equity_bar\ninput fx: fx_session\nc.close * (fx.close / fx.open - 1)",
        ),
        s[last],
        s[last],
        targets,
    )
    .unwrap();
    let (open, close) = (150.002 + last as f64, 151.002 + last as f64);
    assert_values(&out[0], &[Ok(10.0 * (close / open - 1.0))]);
    let change = market(
        &view,
        "input fx: fx_session\npct_change(fx.close, 1)",
        &s[1..],
    );
    let expected: Vec<Result<f64, &str>> = (1..s.len())
        .map(|k| Ok((151.002 + k as f64) / (150.002 + k as f64) - 1.0))
        .collect();
    assert_values(&change, &expected);
}

#[test]
fn only_a_searchs_expression_reads_it() {
    let codes = |result: Result<Program, Vec<qrp_dsl::Diagnostic>>| match result {
        Ok(_) => Vec::new(),
        Err(d) => d.iter().map(|d| d.code).collect(),
    };
    let source = "input primary c: equity_bar\ninput fx: fx_session\nfx.close";
    assert_eq!(
        codes(Program::compile(source, Mode::Feature, &[])),
        ["DSL_FX_SESSION_ELSEWHERE"]
    );
    assert_eq!(
        codes(Program::compile_shared(source, Mode::Feature, &[])),
        ["DSL_FX_SESSION_ELSEWHERE"]
    );
    // A search's group key is compiled with the search's inputs: the declaration beside it
    // is not refused.
    assert_eq!(
        codes(Program::compile_group_key(
            "input primary c: equity_bar\ninput fx: fx_session\ninput g: sector33\ng"
        )),
        Vec::<&str>::new()
    );
    // A Strategy imports assets, and this is not one of them.
    assert!(
        Program::compile(
            "import primary jquants.equity.daily as s\nimport gmo.fx.usdjpy.session as fx\nfx.close > 150",
            Mode::Strategy,
            &[],
        )
        .is_err()
    );
    assert_eq!(
        codes(Program::compile_query(
            "input primary fx: fx_session\nfx.close"
        )),
        ["DSL_INVALID_PRIMARY"]
    );
    assert_eq!(
        codes(Program::compile_query("input fx: fx_session\nfx.high")),
        ["DSL_UNKNOWN_ASSET_FIELD"]
    );
    assert_eq!(
        codes(Program::compile_query("input fx: fx_session\nfx")),
        ["DSL_UNKNOWN_ASSET_FIELD"]
    );
    // A price of the currency is not a price of a share.
    assert_eq!(
        codes(Program::compile_query(
            "input primary c: equity_bar\ninput fx: fx_session\nc.close + fx.close"
        )),
        ["DSL_UNIT_MISMATCH"]
    );
}
