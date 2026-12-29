//! Expressions over a series of bars (`input primary m: fx_bar`, `qrp_dsl::evaluate_bars`):
//! the same expression over the same numbers gives, bit for bit, the values and the reasons
//! of the evaluation over market days, because both call the same kernels; the fields of
//! the bar and of its time are what the series holds; and what a series cannot answer is
//! refused when the expression is checked.

mod common;

use common::*;
use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{BarProgram, FrameBars, JpDays, Mode, Program, evaluate_bars, evaluate_frames};

const CODE: &str = "13010";

/// A deterministic open, high, low and close for observation `t`: a wandering level with a
/// range around it, the same numbers for the instrument's days and for the bars.
fn ohlc(t: usize) -> [f64; 4] {
    let level = 150.0 + (t as f64 * 0.37).sin() * 3.0 + (t % 11) as f64 * 0.05;
    let open = level - 0.1 + (t % 7) as f64 * 0.03;
    let close = level + 0.1 - (t % 5) as f64 * 0.04;
    // To 3 decimals: the days' numbers go through the ingestion's JSON, which reads short
    // decimals exactly.
    [open, open.max(close) + 0.2, open.min(close) - 0.15, close]
        .map(|v| (v * 1000.0).round() / 1000.0)
}

/// One instrument priced on every session of fourteen months, and the series of as many
/// bars with the same numbers on both sides (so that the middle is the number itself).
fn worlds() -> (
    tempfile::TempDir,
    qrp_data::View,
    Vec<qrp_data::Date>,
    FxBars,
) {
    let mut w = World::new("2023-11-01", "2024-12-27");
    let sessions = w.sessions.clone();
    for (t, d) in sessions.iter().enumerate() {
        w.ohlc(CODE, *d, ohlc(t), 1000.0);
    }
    w.classify(CODE, Some("0050"));
    let (root, view) = w.open();
    let n = sessions.len();
    let side = |v: usize| (0..n).map(|t| ohlc(t)[v]).collect::<Vec<f64>>();
    let sides = [side(0), side(1), side(2), side(3)];
    let bars = FxBars {
        // One bar every 5 minutes from 2024-01-01 00:00 UTC.
        open_times: (0..n as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid: sides.clone(),
        ask: sides,
        minutes: vec![5; n],
    };
    (root, view, sessions, bars)
}

fn bar_program(expression: &str) -> BarProgram {
    BarProgram::compile(&format!("input primary c: fx_bar\n{expression}"), &[])
        .unwrap_or_else(|d| panic!("{expression}: {d:?}"))
}

#[test]
fn an_expression_over_bars_is_the_expression_over_market_days_bit_for_bit() {
    let (_root, view, sessions, bars) = worlds();
    let expressions = [
        "c.close",
        "(c.high + c.low) / 2 - c.open",
        "lag(c.close, 3)",
        "difference(c.close, 2)",
        "pct_change(c.close, 5)",
        "rolling_mean(c.close, 20)",
        "wma(c.close, 9)",
        "rolling_sum(c.high - c.low, 14)",
        "rolling_min(c.low, 10)",
        "rolling_max(c.high, 10)",
        "rolling_std(pct_change(c.close, 1), 20)",
        "rolling_mean_abs_dev(c.close, 12)",
        "rolling_zscore(c.close, 25)",
        "rolling_rank(c.close, 15)",
        "rci(c.close, 9)",
        "rolling_corr(c.close, c.open, 20)",
        "rolling_beta(pct_change(c.close, 1), pct_change(c.open, 1), 30)",
        "ema(c.close, 12, start=first)",
        "ema(c.close, 12, start=first) - ema(c.close, 26, start=first)",
        // RSI: Wilder's means of the gains and the losses.
        "100 * wilder_mean(max(difference(c.close, 1), 0), 14, start=first) / (wilder_mean(max(difference(c.close, 1), 0), 14, start=first) + wilder_mean(max(-difference(c.close, 1), 0), 14, start=first))",
        "cumulative_max(c.high, start=first)",
        "cumulative_sum(pct_change(c.close, 1), start=first)",
        "bars_since(c.close > rolling_mean(c.close, 20), start=first)",
        "value_when(c.close > lag(c.close, 1), c.low, start=first)",
        "value_when(c.close > lag(c.close, 1), c.low, start=first, nth=3)",
        "max_since(c.close < lag(c.close, 1), c.high, start=first)",
        "mean_since(c.close < lag(c.close, 1), c.close, start=first)",
        "if(c.close > c.open, c.close - c.open, 0 * c.close)",
        "clip(pct_change(c.close, 1), -0.001, 0.001)",
        "log(c.close / lag(c.close, 1))",
        // Reasons of their own: a zero divisor and a logarithm of a negative number.
        "c.close / (c.close - c.close)",
        "log((c.low - c.high) / c.close)",
        "is_known(lag(c.close, 30))",
        "c.close > rolling_mean(c.close, 5) & c.close < rolling_max(c.high, 5)",
    ];
    // The days are evaluated from the 61st session on (the expressions read up to 31
    // observations before a day, and the calendar has them); the bars from their first, so
    // the bars' first 60 values are the warm-up the days' evaluation read.
    const WARMUP: usize = 60;
    let (first, last) = (sessions[WARMUP], sessions[sessions.len() - 1]);
    for expression in expressions {
        let days = run(
            &view,
            &format!("input primary c: equity_bar\n{expression}"),
            first,
            last,
            &["JP_1301"],
        );
        let program = bar_program(expression);
        let column = &evaluate_bars(&[&program], &bars, &JpDays::default()).unwrap()[0];
        assert_eq!(column.values.len(), sessions.len(), "{expression}");
        assert_eq!(
            days[0].values.len(),
            sessions.len() - WARMUP,
            "{expression}"
        );
        let mut known = 0;
        for t in WARMUP..sessions.len() {
            let reason = column.reasons[t].map(|r| r.code());
            assert_eq!(
                reason,
                days[0].reasons[t - WARMUP],
                "{expression}, observation {t}"
            );
            match days[0].values[t - WARMUP] {
                Some(value) => {
                    known += 1;
                    assert_eq!(
                        column.values[t].to_bits(),
                        value.to_bits(),
                        "{expression}, observation {t}"
                    );
                }
                None => assert!(column.values[t].is_nan(), "{expression}, observation {t}"),
            }
        }
        // The comparison is of values, except for the two expressions that have none.
        let unknown =
            expression.contains("c.close - c.close") || expression.contains("c.low - c.high");
        assert_eq!(known == 0, unknown, "{expression}: {known} known");
    }
}

#[test]
fn several_expressions_share_one_pass_and_give_what_each_gives_alone() {
    let (_root, _view, _sessions, bars) = worlds();
    let programs = [
        bar_program("rolling_mean(c.close, 20)"),
        bar_program("c.close > rolling_mean(c.close, 20)"),
        bar_program("rolling_mean(c.close, 20) - rolling_mean(c.close, 5)"),
    ];
    let together = evaluate_bars(
        &programs.iter().collect::<Vec<_>>(),
        &bars,
        &JpDays::default(),
    )
    .unwrap();
    for (program, column) in programs.iter().zip(&together) {
        let alone = &evaluate_bars(&[program], &bars, &JpDays::default()).unwrap()[0];
        assert_eq!(alone.reasons, column.reasons);
        let bits =
            |c: &qrp_dsl::BarColumn| c.values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(alone), bits(column));
    }
}

/// The previews of a sweep sum the windows of more than 8 bars as running totals
/// (`qrp_dsl::with_running_sums`): the same reasons, the values all but the windows summed
/// alone (not the same last digits) where the values are sums of floats, as a column of its own
/// and inside a chain, the windows of up to 8 bars and the other functions unchanged; and
/// outside it, the windows summed alone again. A mean of prices that are decimals (the
/// middles of the bars here are) is the one nearest to the decimal mean whichever way the
/// window is summed (旧番号 1384): the two give the same bits for it, where they gave other last
/// digits before.
#[test]
fn long_windows_summed_as_running_totals_are_all_but_the_windows_summed_alone() {
    let (_root, _view, _sessions, bars) = worlds();
    // (the expression, whether the running totals give other last digits than the windows
    // summed alone)
    let expressions = [
        // Windows of up to 8 bars: the same.
        ("rolling_mean(c.close, 8)", false),
        // Means of decimals: the decimal mean either way.
        ("rolling_mean(c.close, 50)", false),
        // A sum of floats that are not decimals: the totals are used.
        ("rolling_sum(c.high - c.close / 2, 30)", true),
        // A chain: the windows inside it, the means of decimals.
        (
            "(rolling_mean(c.close, 40) - rolling_mean(c.close, 12)) * 2",
            false,
        ),
        // A mean of values that are not decimals: the totals are used.
        ("rolling_mean(c.close * 1.0000003, 50)", true),
        ("rolling_mean(c.close, 5)", false),
        ("rolling_max(c.high, 30)", false),
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|(e, _)| bar_program(e)).collect();
    let refs: Vec<&BarProgram> = programs.iter().collect();
    let alone = evaluate_bars(&refs, &bars, &JpDays::default()).unwrap();
    let running =
        qrp_dsl::with_running_sums(true, || evaluate_bars(&refs, &bars, &JpDays::default()))
            .unwrap();
    assert!(!qrp_dsl::running_sums());
    let again = evaluate_bars(&refs, &bars, &JpDays::default()).unwrap();
    let bits = |c: &qrp_dsl::BarColumn| c.values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    for (k, (expression, other_digits)) in expressions.iter().enumerate() {
        let mut differ = 0;
        let (a, r) = (&alone[k], &running[k]);
        assert_eq!(a.reasons, r.reasons, "{expression}");
        assert_eq!(bits(a), bits(&again[k]), "{expression}");
        for (x, y) in a.values.iter().zip(&r.values) {
            if x.to_bits() != y.to_bits() {
                differ += 1;
                assert!(
                    (x - y).abs() <= 1e-12 * x.abs().max(1.0),
                    "{expression}: {x} {y}"
                );
            }
        }
        if *other_digits {
            assert!(differ > 0, "{expression}: the running totals were used");
        } else {
            assert_eq!(differ, 0, "{expression}");
        }
    }
}

/// A price as a count of 1e-7 when it is a decimal of at most seven digits, which its shortest
/// text (the one that reads back as the same `f64`) says: the way the engine's exact means
/// recognize a price, worked out here from the text, apart from the engine's arithmetic (旧番号 1384).
fn decimal_count(v: f64) -> Option<i64> {
    let text = format!("{v}");
    if text.contains(['e', 'E']) {
        return None;
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    if fraction.len() > 7 {
        return None;
    }
    format!("{whole}{fraction:0<7}").parse().ok()
}

/// The mean of values as the engine gives it: where every one is a decimal of at most seven
/// digits, the `f64` nearest to the decimal mean (the sum of the counts over the number of them
/// and 1e7); else the plain `sum / n` (what the two prices of a middle, or two middles, sum to
/// in either order).
fn mean_of(values: &[f64]) -> f64 {
    let counts: Option<Vec<i64>> = values.iter().map(|v| decimal_count(*v)).collect();
    match counts {
        Some(counts) if counts.iter().sum::<i64>() != 0 => {
            counts.iter().sum::<i64>() as f64 / (values.len() as f64 * 1e7)
        }
        _ => values.iter().sum::<f64>() / values.len() as f64,
    }
}

/// Bars of one hour from 2024-02-29 15:00 UTC (Friday 03-01 00:00 in Japan) for four days,
/// with a BID and an ASK apart.
fn hours() -> FxBars {
    let n = 96usize;
    let first = (19_782 * 1440 + 15 * 60) * FX_MINUTE_MICROS;
    let level = |t: usize| 150.0 + t as f64 * 0.01;
    let side = |shift: f64| {
        [0.0, 0.03, -0.02, 0.01].map(|d| (0..n).map(|t| level(t) + d + shift).collect::<Vec<f64>>())
    };
    FxBars {
        open_times: (0..n as i64)
            .map(|t| first + t * 60 * FX_MINUTE_MICROS)
            .collect(),
        bid: side(0.0),
        ask: side(0.004),
        minutes: (0..n).map(|t| if t == 5 { 42 } else { 60 }).collect(),
    }
}

fn values(expression: &str, bars: &FxBars) -> Vec<f64> {
    let program = BarProgram::compile(&format!("input primary m: fx_bar\n{expression}"), &[])
        .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
    let column = evaluate_bars(&[&program], bars, &JpDays::default())
        .unwrap()
        .remove(0);
    assert!(column.reasons.iter().all(Option::is_none), "{expression}");
    column.values
}

/// `jp_business_day` is the exchange calendar's answer for the day the bar begins on in
/// Japan: open, closed, or unknown outside the calendar the view holds.
#[test]
fn a_bar_knows_whether_japans_exchange_is_open_on_its_day() {
    // The calendar ends on Sunday 2024-03-03; the bars go on to Monday.
    let mut w = World::new("2024-02-26", "2024-03-03");
    let n = w.sessions.len();
    w.closes(CODE, &vec![Some(10.0); n]);
    w.classify(CODE, Some("0050"));
    let (_root, view) = w.open();
    let bars = hours();
    let program = BarProgram::compile("input primary m: fx_bar\nm.jp_business_day", &[]).unwrap();
    let column = evaluate_bars(&[&program], &bars, &JpDays::of(&view))
        .unwrap()
        .remove(0);
    // Friday 03-01 (bars 0..24) is open, Saturday and Sunday (24..72) closed, Monday unknown.
    assert!(column.values[..24].iter().all(|v| *v == 1.0));
    assert!(column.values[24..72].iter().all(|v| *v == 0.0));
    assert!(column.reasons[..72].iter().all(Option::is_none));
    assert!(
        column.reasons[72..]
            .iter()
            .all(|r| r.map(|r| r.code()) == Some("MISSING_ROW"))
    );
    // A condition of it reads like any other: a 5/10 day the exchange is open on.
    let both = BarProgram::compile(
        "input primary m: fx_bar\nm.jp_business_day & m.weekday == 5",
        &[],
    )
    .unwrap();
    let column = evaluate_bars(&[&both], &bars, &JpDays::of(&view))
        .unwrap()
        .remove(0);
    assert!(column.values[..24].iter().all(|v| *v == 1.0));
    assert!(column.values[24..72].iter().all(|v| *v == 0.0));
}

/// A view with no calendar at all (no Japanese equities were fetched) answers
/// `jp_business_day` by the rules of the exchange's trading days: the field is not unknown
/// for good to a person who uses currencies alone.
#[test]
fn without_any_calendar_japans_business_days_are_told_by_rule() {
    let root = tempfile::tempdir().unwrap();
    let view = qrp_data::DataPlane::new(root.path()).open_view().unwrap();
    let program = BarProgram::compile("input primary m: fx_bar\nm.jp_business_day", &[]).unwrap();
    let column = evaluate_bars(&[&program], &hours(), &JpDays::of(&view))
        .unwrap()
        .remove(0);
    // Friday 2024-03-01 open, Saturday and Sunday closed, Monday 03-04 open.
    assert!(column.reasons.iter().all(Option::is_none));
    assert!(column.values[..24].iter().all(|v| *v == 1.0));
    assert!(column.values[24..72].iter().all(|v| *v == 0.0));
    assert!(column.values[72..].iter().all(|v| *v == 1.0));
    // A calendar given as days (a test's, or a view's with rows) is not filled by rule.
    let column = evaluate_bars(&[&program], &hours(), &JpDays::new(Vec::new()))
        .unwrap()
        .remove(0);
    assert!(column.reasons.iter().all(Option::is_some));
}

#[test]
fn the_fields_are_the_bars_sides_their_middle_and_the_time_in_japan() {
    let bars = hours();
    let close = values("m.close", &bars);
    assert_eq!(close[7], (bars.bid[3][7] + bars.ask[3][7]) / 2.0);
    assert_eq!(values("m.bid_high", &bars)[7], bars.bid[1][7]);
    assert_eq!(values("m.ask_low", &bars)[7], bars.ask[2][7]);
    assert_eq!(
        values("m.spread", &bars)[7],
        bars.ask[3][7] - bars.bid[3][7]
    );
    assert_eq!(values("m.minutes", &bars)[5], 42.0);
    // The first bar begins at 00:00 on Friday 2024-03-01 in Japan.
    let hour = values("m.hour", &bars);
    assert_eq!(
        (hour[0], hour[9], hour[23], hour[24]),
        (0.0, 9.0, 23.0, 0.0)
    );
    assert_eq!(values("m.minute_of_day", &bars)[9], 540.0);
    // 00:00 in Japan on 2024-03-01 is 15:00 the day before in London and 10:00 in New York
    // (neither is on daylight saving time then).
    assert_eq!(values("m.london_hour", &bars)[..3], [15.0, 16.0, 17.0]);
    assert_eq!(values("m.new_york_hour", &bars)[14], 0.0);
    assert_eq!(values("m.london_minute_of_day", &bars)[9], 0.0);
    assert_eq!(values("m.new_york_minute_of_day", &bars)[0], 600.0);
    let weekday = values("m.weekday", &bars);
    assert_eq!(
        (weekday[0], weekday[24], weekday[48], weekday[72]),
        (5.0, 6.0, 7.0, 1.0)
    );
    // `weekday()` is the same day's: Monday 1 .. Sunday 7.
    assert!(
        values("weekday() == m.weekday", &bars)
            .iter()
            .all(|v| *v == 1.0)
    );
    // Friday 03-01 is not a 5/10 day; Monday 03-04 is not; the month's last weekday was
    // the day before the series. A condition is 1 or 0.
    assert!(values("m.gotobi", &bars).iter().all(|v| *v == 0.0));
    assert!(values("m.month_end", &bars).iter().all(|v| *v == 0.0));
    // A condition of the time selects bars: 09:00 to 10:00 on a weekday.
    let nine = values("m.hour == 9 & m.weekday <= 5", &bars);
    let at: Vec<usize> = (0..nine.len()).filter(|t| nine[*t] == 1.0).collect();
    assert_eq!(at, [9, 81]);
}

#[test]
fn a_prefix_starts_at_the_first_bar_at_or_after_its_start() {
    let bars = hours();
    // 2024-03-02 00:00 UTC is bar 9 (2024-02-29 15:00 UTC + 9 hours is 03-01 00:00 UTC; + 24).
    let program = BarProgram::compile(
        "input primary m: fx_bar\ncumulative_max(m.high, start=\"2024-03-02T00:00:00+00:00\")",
        &[],
    )
    .unwrap();
    let column = evaluate_bars(&[&program], &bars, &JpDays::default())
        .unwrap()
        .remove(0);
    let start = 33;
    assert!(column.reasons[..start].iter().all(Option::is_some));
    assert!(column.reasons[start..].iter().all(Option::is_none));
    let high = values("m.high", &bars);
    assert_eq!(column.values[start], high[start]);
    assert_eq!(column.values[95], high[95]);
    // An empty series gives empty columns.
    let none = FxBars::default();
    assert!(
        evaluate_bars(&[&program], &none, &JpDays::default()).unwrap()[0]
            .values
            .is_empty()
    );
}

#[test]
fn what_a_series_of_bars_cannot_answer_is_refused_when_checked() {
    let code = |source: &str| BarProgram::compile(source, &[]).unwrap_err()[0].code;
    // Functions across instruments, and the instrument's name.
    assert_eq!(
        code("input primary m: fx_bar\nrank(m.close)"),
        "DSL_FX_UNSUPPORTED"
    );
    assert_eq!(
        code("input primary m: fx_bar\ntop_n(m.close, 3)"),
        "DSL_FX_UNSUPPORTED"
    );
    assert_eq!(
        code("input primary m: fx_bar\nm.close * random(1)"),
        "DSL_FX_UNSUPPORTED"
    );
    // Other inputs.
    assert_eq!(
        code("input primary m: fx_bar\ninput s: equity_bar\nm.close / s.close"),
        "DSL_FX_UNSUPPORTED"
    );
    assert_eq!(
        code("input primary s: equity_bar\ns.close"),
        "DSL_FX_UNSUPPORTED"
    );
    assert_eq!(code("input m: fx_bar\nm.close"), "DSL_PRIMARY_REQUIRED");
    // Fields and units are checked as everywhere.
    assert_eq!(
        code("input primary m: fx_bar\nm.volume"),
        "DSL_UNKNOWN_ASSET_FIELD"
    );
    assert_eq!(
        code("input primary m: fx_bar\nm"),
        "DSL_UNKNOWN_ASSET_FIELD"
    );
    assert!(BarProgram::compile("input primary m: fx_bar\nm.close + m.minutes", &[]).is_err());
    // And the bars are read by no other evaluation: a Feature or a Strategy cannot name them.
    for mode in [Mode::Feature, Mode::Strategy] {
        let refused = Program::compile("input primary m: fx_bar\nm.close", mode, &[]);
        assert!(refused.is_err(), "{mode:?}");
    }
    assert_eq!(
        Program::compile("input primary m: fx_bar\nm.close", Mode::Feature, &[]).unwrap_err()[0]
            .code,
        "DSL_FX_BAR_ELSEWHERE"
    );
    assert_eq!(
        Program::compile_shared("input primary m: fx_bar\nm.close", Mode::Feature, &[])
            .unwrap_err()[0]
            .code,
        "DSL_FX_BAR_ELSEWHERE"
    );
}

/// The four-hour bars the hourly bars make, counted from the first; the last `drop` hours are
/// left out of the last bar (a bar still being made).
fn four_hours(hours: &FxBars, drop: usize) -> FxBars {
    let n = hours.len() - drop;
    let groups: Vec<std::ops::Range<usize>> =
        (0..n).step_by(4).map(|a| a..(a + 4).min(n)).collect();
    let side = |of: &[Vec<f64>; 4]| {
        [
            groups.iter().map(|g| of[0][g.start]).collect::<Vec<f64>>(),
            groups
                .iter()
                .map(|g| {
                    g.clone()
                        .map(|t| of[1][t])
                        .fold(f64::NEG_INFINITY, f64::max)
                })
                .collect(),
            groups
                .iter()
                .map(|g| g.clone().map(|t| of[2][t]).fold(f64::INFINITY, f64::min))
                .collect(),
            groups.iter().map(|g| of[3][g.end - 1]).collect(),
        ]
    };
    FxBars {
        open_times: groups.iter().map(|g| hours.open_times[g.start]).collect(),
        bid: side(&hours.bid),
        ask: side(&hours.ask),
        minutes: groups.iter().map(|g| 60 * g.len() as u32).collect(),
    }
}

const BESIDE: &str = "input primary m: fx_bar\ninput h4: fx_bar\ninput d1: fx_bar\n";

/// A longer frame of the pair is read by its name: its functions count its own bars, and a
/// bar of the primary reads the last of its bars that has ended.
#[test]
fn a_longer_frame_is_read_at_its_last_bar_that_has_ended() {
    let hours = hours();
    let upper = four_hours(&hours, 0);
    let run = |expression: &str, upper: &FxBars| {
        let program = BarProgram::compile(&format!("{BESIDE}{expression}"), &[])
            .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
        assert_eq!(program.frames(), [FxFrame::H4], "{expression}");
        evaluate_frames(
            &[&program],
            FrameBars {
                pair: None,
                frame: FxFrame::H1,
                bars: hours.as_ref(),
            },
            &[FrameBars {
                pair: None,
                frame: FxFrame::H4,
                bars: upper.as_ref(),
            }],
            &JpDays::default(),
        )
        .unwrap()
        .remove(0)
    };
    let mid = |bars: &FxBars, t: usize| mean_of(&[bars.bid[3][t], bars.ask[3][t]]);
    // The hours 0..=2 are inside the first four-hour bar: nothing has ended. Hour 3 ends
    // with it, and reads it; the hours 4..=6 still read it.
    let close = run("h4.close", &upper);
    assert_eq!(close.values.len(), hours.len());
    for t in 0..hours.len() {
        match (t + 1).checked_div(4).filter(|ended| *ended > 0) {
            Some(ended) => {
                assert_eq!(close.values[t], mid(&upper, ended - 1), "hour {t}");
                assert_eq!(close.reasons[t], None);
                // Never a value of an hour after `t`.
                assert_eq!(close.values[t], mid(&hours, 4 * ended - 1));
            }
            None => {
                assert!(close.values[t].is_nan());
                assert_eq!(close.reasons[t].map(|r| r.code()), Some("MISSING_ROW"));
            }
        }
    }
    // A window is of the frame's own bars: the mean of the last two four-hour closes.
    let mean = run("rolling_mean(h4.close, 2)", &upper);
    assert!(mean.values[6].is_nan());
    assert_eq!(mean.values[7], mean_of(&[mid(&upper, 0), mid(&upper, 1)]));
    assert_eq!(mean.values[10], mean.values[7]);
    assert_eq!(mean.values[11], mean_of(&[mid(&upper, 1), mid(&upper, 2)]));
    let lagged = run("lag(h4.close, 1)", &upper);
    assert_eq!(lagged.values[11], mid(&upper, 1));
    // Bar by bar the two frames meet at the primary's bars.
    let above = run("m.close > h4.close", &upper);
    let apart = run("m.close - h4.close + 1", &upper);
    for t in 3..hours.len() {
        let ended = (t + 1) / 4;
        assert_eq!(
            above.values[t],
            f64::from(mid(&hours, t) > mid(&upper, ended - 1))
        );
        assert_eq!(
            apart.values[t],
            mid(&hours, t) - mid(&upper, ended - 1) + 1.0
        );
    }
    assert!(above.values[2].is_nan());
    // A function over values of both frames counts the primary's bars: they met there.
    let spread = run("rolling_mean(m.close - h4.close, 2)", &upper);
    assert_eq!(
        spread.values[9],
        (apart.values[8] + apart.values[9]) / 2.0 - 1.0
    );
    let when = run("value_when(m.hour == 9, h4.close, start=first)", &upper);
    // 09:00 in Japan is hour 9: the four-hour bars 0 and 1 have ended by its end.
    assert_eq!(when.values[12], mid(&upper, 1));
    // A constant beside a longer frame's value, and a function over it.
    let scaled = run("rolling_max(h4.high * 2, 2)", &upper);
    assert_eq!(
        scaled.values[7],
        2.0 * ((upper.bid[1][0] + upper.ask[1][0]) / 2.0)
            .max((upper.bid[1][1] + upper.ask[1][1]) / 2.0)
    );

    // `is_new` is true at the first hour that reads each four-hour bar, and only there.
    let fresh = run("h4.is_new", &upper);
    for t in 0..hours.len() {
        assert_eq!(fresh.values[t], f64::from(u8::from(t % 4 == 3)), "hour {t}");
        assert_eq!(fresh.reasons[t], None);
    }
    // With hours missing after a four-hour bar ends (a weekend), the first hour that is
    // there is the one: the bars 3..=9 gone, hour 10 reads the bars that ended meanwhile.
    let gapped = FxBars {
        open_times: [&hours.open_times[..3], &hours.open_times[10..]].concat(),
        bid: hours.bid.clone().map(|c| [&c[..3], &c[10..]].concat()),
        ask: hours.ask.clone().map(|c| [&c[..3], &c[10..]].concat()),
        minutes: [&hours.minutes[..3], &hours.minutes[10..]].concat(),
    };
    let program = BarProgram::compile(&format!("{BESIDE}h4.is_new"), &[]).unwrap();
    let column = evaluate_frames(
        &[&program],
        FrameBars {
            pair: None,
            frame: FxFrame::H1,
            bars: gapped.as_ref(),
        },
        &[FrameBars {
            pair: None,
            frame: FxFrame::H4,
            bars: upper.as_ref(),
        }],
        &JpDays::default(),
    )
    .unwrap()
    .remove(0);
    // Hours 0..=2 read nothing; hour 10 (the fourth bar there) is the first to read a bar
    // (the one of hours 4..=7), hour 11 ends the next.
    assert_eq!(column.values[..6], [0.0, 0.0, 0.0, 1.0, 1.0, 0.0]);
    // Of the primary itself every bar is new.
    assert!(
        run("m.is_new & h4.close > 0", &upper).values[3..]
            .iter()
            .all(|v| *v == 1.0)
    );

    // A bar still being made is not read: with the last four-hour bar two hours short, the
    // hours it holds read what they read with it whole, and every hour before reads the same.
    let short = four_hours(&hours, 2);
    assert_eq!(short.len(), upper.len());
    let (whole, partial) = (run("h4.close", &upper), run("h4.close", &short));
    assert_eq!(
        whole.values[3..hours.len() - 1],
        partial.values[3..hours.len() - 1]
    );
    // (The last hour ends with the whole bar; the short series' last bar stands for it.)

    // What cannot be read is refused when the expression is checked.
    let refused = |source: &str| BarProgram::compile(source, &[]).err().unwrap()[0].code;
    assert_eq!(
        refused("input primary m: fx_bar\ninput other: fx_bar\nother.close"),
        "DSL_FX_UNSUPPORTED"
    );
    // A frame the evaluation is not given is told, not read as the primary.
    let program = BarProgram::compile(&format!("{BESIDE}h4.close"), &[]).unwrap();
    assert_eq!(
        evaluate_bars(&[&program], &hours, &JpDays::default())
            .err()
            .unwrap()
            .code,
        "DSL_FX_FRAME_MISSING"
    );
    // An expression of the primary alone reads no frame, whatever is declared.
    let plain = BarProgram::compile(&format!("{BESIDE}rolling_mean(m.close, 3)"), &[]).unwrap();
    assert!(plain.frames().is_empty());
    assert_eq!(
        evaluate_bars(&[&plain], &hours, &JpDays::default()).unwrap()[0].values[2..],
        evaluate_bars(
            &[
                &BarProgram::compile("input primary m: fx_bar\nrolling_mean(m.close, 3)", &[])
                    .unwrap()
            ],
            &hours,
            &JpDays::default()
        )
        .unwrap()[0]
            .values[2..]
    );
}

/// The swing points, worked out the plain way from the highs and lows up to bar `t` only:
/// (peak, price, bar) of the alternating points, the event of bar `t` and the open extreme.
fn swings_by_hand(
    high: &[f64],
    low: &[f64],
    k: usize,
    t: usize,
) -> (Vec<(bool, f64, usize)>, f64, f64) {
    let mut points: Vec<(bool, f64, usize)> = Vec::new();
    let mut event = 0.0;
    for end in 2 * k..=t {
        let c = end - k;
        event = 0.0;
        let valley = (c - k..c).all(|i| low[c] < low[i]) && (c + 1..=end).all(|i| low[c] <= low[i]);
        let peak =
            (c - k..c).all(|i| high[c] > high[i]) && (c + 1..=end).all(|i| high[c] >= high[i]);
        for (is_peak, found, price) in [(false, valley, low[c]), (true, peak, high[c])] {
            if !found {
                continue;
            }
            match points.last().copied() {
                Some((side, last, _)) if side == is_peak => {
                    if (is_peak && price > last) || (!is_peak && price < last) {
                        *points.last_mut().unwrap() = (is_peak, price, c);
                        event = 2.0;
                    } else {
                        event = 3.0;
                    }
                }
                _ => {
                    points.push((is_peak, price, c));
                    event = 1.0;
                }
            }
        }
    }
    let open = match points.last() {
        Some(&(true, _, bar)) => low[bar + 1..=t].iter().copied().fold(f64::NAN, f64::min),
        Some(&(false, _, bar)) => high[bar + 1..=t].iter().copied().fold(f64::NAN, f64::max),
        None => f64::NAN,
    };
    (points, event, open)
}

/// `knn_*` by hand at bar `t`, from the values up to `t` alone: the mean of what `x` did
/// after the neighbours, how many they are, and their mean distance.
fn knn_by_hand(
    s: &[f64],
    x: &[f64],
    (m, step, h, k, lookback, gap): (usize, usize, usize, usize, usize, usize),
    t: usize,
) -> Option<(f64, f64, f64)> {
    let (s, x) = (&s[..=t], &x[..=t]);
    let shape = |u: usize| -> Option<Vec<f64>> {
        (0..m)
            .map(|j| u.checked_sub(j * step).map(|at| s[at]))
            .collect()
    };
    let own = shape(t)?;
    let mut near: Vec<(f64, usize)> = (0..t)
        .filter(|u| u + h < t && t - u <= lookback)
        .filter_map(|u| {
            let other = shape(u)?;
            let squares: f64 = own.iter().zip(&other).map(|(a, b)| (a - b) * (a - b)).sum();
            Some((squares, u))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut taken: Vec<(f64, usize)> = Vec::new();
    for (squares, u) in near {
        if taken.len() == k {
            break;
        }
        if taken.iter().all(|(_, other)| other.abs_diff(u) >= gap) {
            taken.push((squares, u));
        }
    }
    if taken.is_empty() {
        return None;
    }
    let count = taken.len() as f64;
    Some((
        taken
            .iter()
            .map(|(_, u)| x[u + h] / x[*u] - 1.0)
            .sum::<f64>()
            / count,
        count,
        taken.iter().map(|(squares, _)| squares.sqrt()).sum::<f64>() / count,
    ))
}

/// `knn_embed`, `knn_count` and `knn_distance` read, at a bar, the bars of the past whose
/// shape is nearest: only those whose `h` bars after are over before the bar (`u + h < t`),
/// no more than `lookback` back and `gap` apart; the values are those of the bars up to the
/// bar alone, so a later bar changes none of them.
#[test]
fn the_nearest_shapes_are_bars_whose_outcome_is_over_before_the_bar() {
    let n = 320usize;
    let level = |t: usize| {
        let t = t as f64;
        150.0 + (t / 7.0).sin() + 0.5 * (t / 2.3).sin() + 0.4 * (t / 31.0).cos() + 0.003 * t
    };
    let first = (19_782 * 1440 + 15 * 60) * FX_MINUTE_MICROS;
    let side =
        || [0.0, 0.03, -0.02, 0.01].map(|d| (0..n).map(|t| level(t) + d).collect::<Vec<f64>>());
    let bars = FxBars {
        open_times: (0..n as i64)
            .map(|t| first + t * 60 * FX_MINUTE_MICROS)
            .collect(),
        bid: side(),
        ask: side(),
        minutes: vec![60; n],
    };
    let read = |bars: &FxBars, expression: &str| {
        let program = BarProgram::compile(&format!("input primary m: fx_bar\n{expression}"), &[])
            .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
        evaluate_bars(&[&program], bars, &JpDays::default())
            .unwrap()
            .remove(0)
    };
    // The shape is of the change of the close, the outcome of the close itself.
    let close = &bars.bid[3];
    let change: Vec<f64> = (0..n)
        .map(|t| {
            if t == 0 {
                f64::NAN
            } else {
                close[t] - close[t - 1]
            }
        })
        .collect();
    let mut some = 0;
    for (m, step, h, k, lookback, gap) in [
        (3usize, 2usize, 5usize, 4usize, 60usize, 0usize),
        (2, 1, 1, 1, 10, 1),
        (4, 3, 8, 6, 200, 12),
        (2, 1, 3, 64, 30, 2),
    ] {
        let written =
            format!("difference(m.close, 1), m.close, {m}, {step}, {h}, {k}, {lookback}, {gap}");
        let mean = read(&bars, &format!("knn_embed({written})"));
        let count = read(&bars, &format!("knn_count({written})"));
        let distance = read(&bars, &format!("knn_distance({written})"));
        // `gap` left out (0) is `h`.
        let spacing = if gap == 0 { h } else { gap };
        for t in 0..n {
            // A shape with the first bar's change (unknown) in it is no shape.
            let by_hand = if t > (m - 1) * step {
                knn_by_hand(
                    &change[1..],
                    &close[1..],
                    (m, step, h, k, lookback, spacing),
                    t - 1,
                )
            } else {
                None
            };
            match by_hand {
                Some((expected, found, far)) => {
                    some += 1;
                    assert!(
                        (mean.values[t] - expected).abs() < 1e-12,
                        "{written} bar {t}"
                    );
                    assert_eq!(count.values[t], found, "{written} bar {t}");
                    assert!(
                        (distance.values[t] - far).abs() < 1e-12,
                        "{written} bar {t}"
                    );
                    assert!(found <= k as f64);
                }
                None => {
                    assert!(
                        mean.values[t].is_nan(),
                        "{written} bar {t}: {}",
                        mean.values[t]
                    );
                    assert!(count.values[t].is_nan() && distance.values[t].is_nan());
                }
            }
        }
        // Nothing is read before a neighbour's outcome can be over.
        assert!(mean.values[..h + 1].iter().all(|v| v.is_nan()));
    }
    assert!(some > 800, "{some}");
    // A later bar changes no value before it: the series cut short says the same.
    let cut = 211;
    let short = FxBars {
        open_times: bars.open_times[..cut].to_vec(),
        bid: bars.bid.clone().map(|side| side[..cut].to_vec()),
        ask: bars.ask.clone().map(|side| side[..cut].to_vec()),
        minutes: bars.minutes[..cut].to_vec(),
    };
    let written = "knn_embed(difference(m.close, 1), m.close, 3, 2, 5, 4, 60)";
    let (whole, part) = (read(&bars, written), read(&short, written));
    for t in 0..cut {
        assert!(
            whole.values[t] == part.values[t]
                || (whole.values[t].is_nan() && part.values[t].is_nan()),
            "bar {t}"
        );
    }
    // The whole numbers are constants within their limits, and the functions are of bars.
    for wrong in [
        "knn_embed(m.close, m.close, 1, 1, 1, 1, 10)",
        "knn_embed(m.close, m.close, 17, 1, 1, 1, 10)",
        "knn_embed(m.close, m.close, 2, 0, 1, 1, 10)",
        "knn_embed(m.close, m.close, 2, 1, 0, 1, 10)",
        "knn_embed(m.close, m.close, 2, 1, 1, 65, 10)",
        "knn_embed(m.close, m.close, 2, 1, 1, 1, 5001)",
        "knn_embed(m.close, m.close, 2, 1, 1, 1, m.close)",
        "knn_embed(m.close > 1, m.close, 2, 1, 1, 1, 10)",
    ] {
        assert!(
            BarProgram::compile(&format!("input primary m: fx_bar\n{wrong}"), &[]).is_err(),
            "{wrong}"
        );
    }
}

/// The swing points read at a bar are those of the bars up to it alone (a peak is known `k`
/// bars after it), they alternate, and only the newest is ever replaced.
#[test]
fn the_swing_points_alternate_and_are_known_k_bars_late() {
    // Highs and lows that wander, with flat tops and repeated peaks before a valley.
    let n = 400usize;
    let level = |t: usize| {
        let t = t as f64;
        (150.0 + (t / 9.0).sin() + 0.6 * (t / 3.1).sin() + 0.002 * t)
            .mul_add(100.0, 0.0)
            .round()
            / 100.0
    };
    let first = (19_782 * 1440 + 15 * 60) * FX_MINUTE_MICROS;
    let side = |shift: f64| {
        [0.0, 0.03, -0.02, 0.01].map(|d| (0..n).map(|t| level(t) + d + shift).collect::<Vec<f64>>())
    };
    let bars = FxBars {
        open_times: (0..n as i64)
            .map(|t| first + t * 60 * FX_MINUTE_MICROS)
            .collect(),
        bid: side(0.0),
        ask: side(0.0),
        minutes: vec![60; n],
    };
    // The lows follow the slow wave alone: several peaks are confirmed between two valleys.
    let mut bars = bars;
    let slow: Vec<f64> = (0..n)
        .map(|t| ((149.0 + (t as f64 / 9.0).sin() + 0.002 * t as f64) * 100.0).round() / 100.0)
        .collect();
    (bars.bid[2], bars.ask[2]) = (slow.clone(), slow);
    let (high, low) = (&bars.bid[1], &bars.bid[2]);
    let read = |expression: &str| {
        let program = BarProgram::compile(&format!("input primary m: fx_bar\n{expression}"), &[])
            .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
        evaluate_bars(&[&program], &bars, &JpDays::default())
            .unwrap()
            .remove(0)
    };
    for k in [1usize, 2, 3, 5] {
        let event = read(&format!("swing_event(m.high, m.low, {k})"));
        let open = read(&format!("swing_open(m.high, m.low, {k})"));
        let columns: Vec<_> = (1..=3)
            .map(|nth| {
                (
                    read(&format!("swing_price(m.high, m.low, {k}, {nth})")),
                    read(&format!("swing_side(m.high, m.low, {k}, n={nth})")),
                    read(&format!("swing_bars(m.high, m.low, {k}, {nth})")),
                )
            })
            .collect();
        let (mut news, mut replaced, mut dropped) = (0, 0, 0);
        for t in 0..n {
            let (points, expected_event, expected_open) = if t >= 2 * k {
                swings_by_hand(high, low, k, t)
            } else {
                (Vec::new(), 0.0, f64::NAN)
            };
            assert_eq!(event.values[t], expected_event, "k {k}, bar {t}");
            match expected_event as i64 {
                1 => news += 1,
                2 => replaced += 1,
                3 => dropped += 1,
                _ => {}
            }
            if expected_open.is_nan() {
                assert_eq!(open.reasons[t].map(|r| r.code()), Some("NO_EVENT"));
            } else {
                assert_eq!(open.values[t], expected_open, "k {k}, bar {t}");
            }
            for (nth, (price, side, since)) in columns.iter().enumerate() {
                match points.len().checked_sub(nth + 1).map(|i| points[i]) {
                    Some((peak, value, bar)) => {
                        assert_eq!(price.values[t], value, "k {k}, bar {t}, n {nth}");
                        assert_eq!(side.values[t], if peak { 1.0 } else { -1.0 });
                        assert_eq!(since.values[t], (t - bar) as f64);
                        // Known `k` bars after its own bar, never sooner.
                        assert!(t - bar >= k);
                    }
                    None => {
                        assert!(price.values[t].is_nan());
                        assert_eq!(price.reasons[t].map(|r| r.code()), Some("NO_EVENT"));
                    }
                }
            }
            // The points alternate.
            assert!(points.windows(2).all(|w| w[0].0 != w[1].0));
        }
        assert!(news > 6, "k {k}: {news}");
        if k <= 3 {
            assert!(replaced > 0 && dropped > 0, "k {k}: {replaced} {dropped}");
        }
    }
    // A prefix of the bars gives the same values for its bars: nothing later is read.
    let cut = 250usize;
    let prefix = FxBars {
        open_times: bars.open_times[..cut].to_vec(),
        bid: bars.bid.clone().map(|c| c[..cut].to_vec()),
        ask: bars.ask.clone().map(|c| c[..cut].to_vec()),
        minutes: bars.minutes[..cut].to_vec(),
    };
    let program = BarProgram::compile(
        "input primary m: fx_bar\nswing_price(m.high, m.low, 3, 2)",
        &[],
    )
    .unwrap();
    let whole = evaluate_bars(&[&program], &bars, &JpDays::default())
        .unwrap()
        .remove(0);
    let part = evaluate_bars(&[&program], &prefix, &JpDays::default())
        .unwrap()
        .remove(0);
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
    assert_eq!(bits(&whole.values[..cut]), bits(&part.values));

    // What is refused: a window below 1, an `n` beyond 8, and an expression over market days.
    let code = |source: &str| BarProgram::compile(source, &[]).err().unwrap()[0].code;
    assert_eq!(
        code("input primary m: fx_bar\nswing_price(m.high, m.low, 0)"),
        "DSL_INVALID_WINDOW"
    );
    assert_eq!(
        code("input primary m: fx_bar\nswing_price(m.high, m.low, 3, 9)"),
        "DSL_INVALID_PARAMETER"
    );
    assert_eq!(
        qrp_dsl::Program::compile(
            "input primary s: equity_bar\nswing_price(s.high, s.low, 3)",
            qrp_dsl::Mode::Feature,
            &[]
        )
        .err()
        .unwrap()[0]
            .code,
        "DSL_SWING_ELSEWHERE"
    );
}

/// The end of the least-squares line over the last `n` bars is `3 * wma - 2 * mean`, and its
/// slope `6 * (wma - mean) / (n - 1)`: what the handbook and the skills say in place of a
/// function of its own (Pine's `ta.linreg`).
#[test]
fn the_regression_value_is_written_with_the_weighted_and_the_plain_mean() {
    let bars = wandering(300);
    let close: Vec<f64> = bars.bid[3]
        .iter()
        .zip(&bars.ask[3])
        .map(|(b, a)| (b + a) / 2.0)
        .collect();
    let read = |expression: &str| {
        evaluate_bars(&[&bar_program(expression)], &bars, &JpDays::default())
            .unwrap()
            .remove(0)
    };
    let mid = read("c.close");
    for n in [2usize, 5, 20] {
        let value = read(&format!(
            "3 * wma(c.close, {n}) - 2 * rolling_mean(c.close, {n})"
        ));
        let slope = read(&format!(
            "6 * (wma(c.close, {n}) - rolling_mean(c.close, {n})) / ({n} - 1)"
        ));
        for t in 0..close.len() {
            if t + 1 < n {
                assert!(value.reasons[t].is_some(), "bar {t} of {n}");
                continue;
            }
            // Least squares over the bars t-n+1..=t, the bar's place 0..n-1.
            let x = &mid.values[t + 1 - n..=t];
            let (mean_t, mean_x) = ((n - 1) as f64 / 2.0, x.iter().sum::<f64>() / n as f64);
            let (mut cov, mut var) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                cov += (i as f64 - mean_t) * (v - mean_x);
                var += (i as f64 - mean_t).powi(2);
            }
            let by_hand = cov / var;
            let end = mean_x + by_hand * ((n - 1) as f64 - mean_t);
            assert!((value.values[t] - end).abs() < 1e-9, "bar {t} of {n}");
            assert!((slope.values[t] - by_hand).abs() < 1e-9, "bar {t} of {n}");
        }
    }
    assert!((mid.values[7] - close[7]).abs() < 1e-12);
}

/// The line that follows two bands is, at every bar, what Pine's `ta.supertrend` rule gives
/// over the same bands (written here the way Pine's reference states it, with the line of
/// the bar before compared to the upper band of the bar before), from the bars up to it
/// alone; a bar where a band or the close is unknown is not a bar of the line.
#[test]
fn the_line_that_follows_two_bands_is_pines_rule_over_them() {
    let n = 500usize;
    let level = |t: usize| {
        let t = t as f64;
        ((150.0 + (t / 11.0).sin() + 0.5 * (t / 2.7).sin() + 0.001 * t) * 100.0).round() / 100.0
    };
    let first = (19_782 * 1440 + 15 * 60) * FX_MINUTE_MICROS;
    let side =
        || [0.0, 0.04, -0.03, 0.01].map(|d| (0..n).map(|t| level(t) + d).collect::<Vec<f64>>());
    let bars = FxBars {
        open_times: (0..n as i64)
            .map(|t| first + t * 60 * FX_MINUTE_MICROS)
            .collect(),
        bid: side(),
        ask: side(),
        minutes: vec![60; n],
    };
    let read = |bars: &FxBars, expression: &str| {
        let program = BarProgram::compile(&format!("input primary m: fx_bar\n{expression}"), &[])
            .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
        evaluate_bars(&[&program], bars, &JpDays::default())
            .unwrap()
            .remove(0)
    };
    // The bands: the mean of the last 5 highs and lows, 0.25 away. Unknown at the first 4 bars.
    let (upper, lower) = (
        "rolling_mean(m.high, 5) + 0.25",
        "rolling_mean(m.low, 5) - 0.25",
    );
    let (u, l) = (read(&bars, upper), read(&bars, lower));
    let close = &bars.bid[3];
    let line = read(
        &bars,
        &format!("supertrend_line({upper}, {lower}, m.close)"),
    );
    let side = read(
        &bars,
        &format!("supertrend_side({upper}, {lower}, m.close)"),
    );
    // Pine: the bands of the bar, the direction from the line of the bar before.
    let (mut ub, mut lb, mut st) = (f64::NAN, f64::NAN, f64::NAN);
    let (mut ups, mut downs) = (0, 0);
    for t in 0..n {
        if u.reasons[t].is_some() {
            assert_eq!(line.reasons[t], u.reasons[t], "bar {t}");
            assert_eq!(side.reasons[t], u.reasons[t], "bar {t}");
            continue;
        }
        let up = if st.is_nan() {
            (ub, lb) = (u.values[t], l.values[t]);
            false
        } else {
            let (ub_before, lb_before) = (ub, lb);
            lb = if l.values[t] > lb_before || close[t - 1] < lb_before {
                l.values[t]
            } else {
                lb_before
            };
            ub = if u.values[t] < ub_before || close[t - 1] > ub_before {
                u.values[t]
            } else {
                ub_before
            };
            if st.to_bits() == ub_before.to_bits() {
                close[t] > ub
            } else {
                close[t] >= lb
            }
        };
        if !st.is_nan() && up != (side.values[t - 1] > 0.0) {
            if up { ups += 1 } else { downs += 1 }
        }
        st = if up { lb } else { ub };
        assert_eq!(line.reasons[t], None, "bar {t}");
        assert_eq!(line.values[t].to_bits(), st.to_bits(), "bar {t}");
        assert_eq!(side.values[t], if up { 1.0 } else { -1.0 }, "bar {t}");
    }
    assert!(ups >= 3 && downs >= 3, "{ups} turns up, {downs} down");

    // From the bars up to a bar alone: the cells of a shorter series are the same.
    let cut = 317;
    let prefix = FxBars {
        open_times: bars.open_times[..cut].to_vec(),
        bid: bars.bid.clone().map(|c| c[..cut].to_vec()),
        ask: bars.ask.clone().map(|c| c[..cut].to_vec()),
        minutes: bars.minutes[..cut].to_vec(),
    };
    let part = read(
        &prefix,
        &format!("supertrend_line({upper}, {lower}, m.close)"),
    );
    let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
    assert_eq!(bits(&line.values[..cut]), bits(&part.values));

    // What is refused: a band that is not a series of numbers, bands of another unit than
    // the close's, and an expression over market days.
    let code = |source: &str| BarProgram::compile(source, &[]).err().unwrap()[0].code;
    assert_eq!(
        code("input primary m: fx_bar\nsupertrend_line(m.high, m.close > m.open, m.close)"),
        "DSL_TYPE_MISMATCH"
    );
    assert_eq!(
        code("input primary m: fx_bar\nsupertrend_side(m.high / m.low, m.low, m.close)"),
        "DSL_UNIT_MISMATCH"
    );
    assert_eq!(
        qrp_dsl::Program::compile(
            "input primary s: equity_bar\nsupertrend_line(s.high, s.low, s.close)",
            qrp_dsl::Mode::Feature,
            &[]
        )
        .err()
        .unwrap()[0]
            .code,
        "DSL_SUPERTREND_ELSEWHERE"
    );
}

/// The bars of another pair are read by the pair's name, in the primary's frame: a bar of
/// the primary reads the pair's bar of the same time (both have ended), the last one before
/// it where the pair has none, and nothing before the pair's first.
#[test]
fn another_pair_is_read_at_its_last_bar_that_has_ended() {
    const INPUTS: &str = "input primary m: fx_bar\ninput eurusd: fx_bar\n";
    let hours = hours();
    // The pair: its own level, no bars of the hours 0..=1 and 5..=7.
    let there: Vec<usize> = (2..hours.len()).filter(|t| !(5..=7).contains(t)).collect();
    let pick = |of: &[Vec<f64>; 4]| {
        of.clone().map(|c| {
            there
                .iter()
                .map(|&t| c[t] / 100.0 + 0.5)
                .collect::<Vec<f64>>()
        })
    };
    let pair = FxBars {
        open_times: there.iter().map(|&t| hours.open_times[t]).collect(),
        bid: pick(&hours.bid),
        ask: pick(&hours.ask),
        minutes: there.iter().map(|_| 60).collect(),
    };
    let run = |expression: &str| {
        let program = BarProgram::compile(&format!("{INPUTS}{expression}"), &[])
            .unwrap_or_else(|d| panic!("{expression}: {d:?}"));
        assert_eq!(program.pairs(), ["EUR_USD"], "{expression}");
        assert!(program.frames().is_empty());
        evaluate_frames(
            &[&program],
            FrameBars {
                pair: None,
                frame: FxFrame::H1,
                bars: hours.as_ref(),
            },
            &[FrameBars {
                pair: Some("EUR_USD"),
                frame: FxFrame::H1,
                bars: pair.as_ref(),
            }],
            &JpDays::default(),
        )
        .unwrap()
        .remove(0)
    };
    let mid = |bars: &FxBars, t: usize| mean_of(&[bars.bid[3][t], bars.ask[3][t]]);
    // The pair's bar the hour `t` reads: its own hour's, or the last before it.
    let read = |t: usize| there.iter().rposition(|&at| at <= t);
    let close = run("eurusd.close");
    let fresh = run("eurusd.is_new");
    for t in 0..hours.len() {
        match read(t) {
            Some(bar) => {
                assert_eq!(close.values[t], mid(&pair, bar), "hour {t}");
                assert_eq!(close.reasons[t], None);
                // New at the hour the pair has a bar of, not at one that reads an older bar.
                assert_eq!(fresh.values[t], f64::from(u8::from(there[bar] == t)));
            }
            None => {
                assert!(close.values[t].is_nan());
                assert_eq!(close.reasons[t].map(|r| r.code()), Some("MISSING_ROW"));
                assert_eq!(fresh.values[t], 0.0);
            }
        }
    }
    // A window counts the pair's own bars: at hour 8 the two last are those of 8 and 4.
    let mean = run("rolling_mean(eurusd.close, 2)");
    let at = |t: usize| read(t).unwrap();
    assert_eq!(
        mean.values[8],
        mean_of(&[mid(&pair, at(8)), mid(&pair, at(4))])
    );
    assert_eq!(at(8), at(4) + 1);
    // Bar by bar the two pairs meet at the primary's bars, and a window over both counts
    // the primary's.
    let apart = run("m.close - eurusd.close");
    let lagged = run("lag(m.close - eurusd.close, 1)");
    for t in 3..hours.len() {
        assert_eq!(apart.values[t], mid(&hours, t) - mid(&pair, at(t)), "{t}");
        assert_eq!(lagged.values[t], apart.values[t - 1], "{t}");
    }
    // The pair's bars not given, or a name that is neither a frame nor a pair.
    let program = BarProgram::compile(&format!("{INPUTS}eurusd.close"), &[]).unwrap();
    let error = evaluate_bars(&[&program], &hours, &JpDays::default())
        .err()
        .unwrap();
    assert_eq!(error.code, "DSL_FX_FRAME_MISSING");
    assert!(error.message.contains("eurusd"), "{}", error.message);
    let refused = BarProgram::compile(
        "input primary m: fx_bar\ninput eurxyz: fx_bar\nm.close",
        &[],
    )
    .err()
    .unwrap();
    assert_eq!(refused[0].code, "DSL_FX_UNSUPPORTED");
}

/// The expressions' `high` and `low` are the middle's (`FxBars::middle`, known-limits K21): a
/// spread that only widens is not a peak or a valley, so `swing_*` over them finds the points
/// the screen's shapes show.
#[test]
fn a_widening_spread_is_not_a_high_or_a_low_of_the_middle() {
    // The middle is 150.00 throughout. In the second bar the spread widens on both sides and
    // comes back; in the third both sides rise 10 pips with the spread unchanged.
    let bars = FxBars {
        open_times: (0..3)
            .map(|t| (19_723 * 1440 + t) * FX_MINUTE_MICROS)
            .collect(),
        bid: [
            vec![149.999, 149.999, 149.999],
            vec![149.999, 149.999, 150.099],
            vec![149.999, 149.920, 149.999],
            vec![149.999, 149.999, 150.099],
        ],
        ask: [
            vec![150.001, 150.001, 150.001],
            vec![150.001, 150.080, 150.101],
            vec![150.001, 150.001, 150.001],
            vec![150.001, 150.001, 150.101],
        ],
        minutes: vec![1; 3],
    };
    let value = |expression: &str| {
        let program = bar_program(expression);
        evaluate_bars(&[&program], &bars, &JpDays::default()).unwrap()[0]
            .values
            .clone()
    };
    let near = |a: &[f64], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9);
    // The plain middle of the second bar's highs would be 150.0395, of its lows 149.9605.
    assert!(near(&value("c.high"), [150.0, 150.0, 150.1]));
    assert!(near(&value("c.low"), [150.0, 150.0, 150.0]));
    // Each side's own high and low are untouched.
    assert!(near(&value("c.ask_high"), [150.001, 150.080, 150.101]));
    assert!(near(&value("c.bid_low"), [149.999, 149.920, 149.999]));
    for t in 0..3 {
        assert_eq!(value("c.high")[t].to_bits(), bars.middle(1, t).to_bits());
        assert_eq!(value("c.low")[t].to_bits(), bars.middle(2, t).to_bits());
    }
}

/// [`wandering`] bars whose bars `flat` all have the price `level` (both sides, the four
/// values).
fn flat_at(n: usize, flat: std::ops::Range<usize>, level: f64) -> FxBars {
    let mut bars = wandering(n);
    for v in 0..4 {
        bars.bid[v][flat.clone()].fill(level);
        bars.ask[v][flat.clone()].fill(level);
    }
    bars
}

/// An average of values that are all the same one is that value, bit for bit, and what is
/// left of the input after it exactly 0: `rolling_mean`, `wma`, and the recursive means
/// (`ema`, `wilder_mean`) seeded on such bars and for as long as the input stays on their
/// value. A division by what is left is `ZERO_DENOMINATOR`, not a value (the arithmetic alone
/// leaves about 1e-14 of 150.123: the sum of ten is not ten times it).
#[test]
fn an_average_of_bars_at_one_price_is_that_price() {
    let days = JpDays::default();
    let read = |bars: &FxBars, expression: &str| {
        evaluate_bars(&[&bar_program(expression)], bars, &days)
            .unwrap()
            .remove(0)
    };
    for level in [150.123, 0.1, 1234.7, 2511.0, 0.002, 1.0 / 3.0] {
        // Flat in the middle: the windows wholly inside it.
        let bars = flat_at(300, 100..200, level);
        for n in [2usize, 3, 7, 8, 9, 10, 20, 64, 100] {
            for (name, running) in [
                ("rolling_mean", false),
                ("rolling_mean", true),
                ("wma", false),
            ] {
                let expression = format!("c.close - {name}(c.close, {n})");
                let left = qrp_dsl::with_running_sums(running, || read(&bars, &expression));
                let mean = qrp_dsl::with_running_sums(running, || {
                    read(&bars, &format!("{name}(c.close, {n})"))
                });
                for t in 100 + n - 1..200 {
                    assert_eq!(left.reasons[t], None, "{expression} at {level}, bar {t}");
                    assert_eq!(left.values[t], 0.0, "{expression} at {level}, bar {t}");
                    assert_eq!(mean.values[t].to_bits(), level.to_bits());
                }
                // A window with one other bar in it is the arithmetic's.
                for t in [100 + n - 2, 200] {
                    assert_ne!(left.values[t], 0.0, "{expression} at {level}, bar {t}");
                }
            }
        }
        // Flat from the first bar: the seed, and the bars after it.
        let bars = flat_at(300, 0..120, level);
        for (expression, seed) in [
            ("c.close - ema(c.close, 10, start=first)", 10),
            ("c.close - ema(c.close, 1, start=first)", 1),
            ("c.close - wilder_mean(c.close, 14, start=first)", 14),
            ("c.close - ema(c.close, 26, start=first)", 26),
        ] {
            let left = read(&bars, expression);
            for t in seed - 1..120 {
                assert_eq!(left.reasons[t], None, "{expression} at {level}, bar {t}");
                assert_eq!(left.values[t], 0.0, "{expression} at {level}, bar {t}");
            }
            if seed > 1 {
                assert_ne!(left.values[120], 0.0, "{expression} at {level}");
            }
        }
        // The shape that showed it: an oscillator dividing by the mean of what is left.
        let wave = "(c.close - ema(c.close, 10, start=first)) \
                    / (0.015 * ema(abs(c.close - ema(c.close, 10, start=first)), 10, start=first))";
        let wave = read(&bars, wave);
        for t in 18..120 {
            assert_eq!(
                wave.reasons[t],
                Some(qrp_dsl::Reason::ZeroDenominator),
                "at {level}, bar {t}"
            );
        }
        assert_eq!(wave.reasons[140], None);
        // A mean that comes to bars at one price from elsewhere only nears it.
        let bars = flat_at(300, 100..200, level);
        let left = read(&bars, "c.close - ema(c.close, 10, start=first)");
        assert_ne!(left.values[120], 0.0);
    }
}

/// Over bars that all are at one price, every function of the last bars or of the bars since
/// a start gives what the price itself tells: an average, an extreme or a value read is
/// the price (what is left of the price after it exactly 0, and a division by that
/// `ZERO_DENOMINATOR`), a spread is exactly 0, and what divides by a spread says so. None
/// gives a value made of the arithmetic's last bits.
#[test]
fn bars_at_one_price_give_the_price_zero_or_a_reason() {
    use qrp_dsl::Reason;
    let days = JpDays::default();
    let hour = "c.hour != lag(c.hour, 1)";
    let the_price = [
        "rolling_mean(c.close, 10)".to_string(),
        "rolling_mean(c.close, 3)".to_string(),
        "wma(c.close, 10)".to_string(),
        "ema(c.close, 10, start=first)".to_string(),
        "wilder_mean(c.close, 14, start=first)".to_string(),
        "rolling_min(c.close, 10)".to_string(),
        "rolling_max(c.close, 10)".to_string(),
        "cumulative_max(c.close, start=first)".to_string(),
        "lag(c.close, 3)".to_string(),
        format!("value_when({hour}, c.close, start=first)"),
        format!("min_since({hour}, c.close, start=first)"),
        format!("max_since({hour}, c.close, start=first)"),
        format!("mean_since({hour}, c.close, start=first)"),
        "ema(rolling_mean(c.close, 5), 9, start=first)".to_string(),
    ];
    let zero = [
        "rolling_std(c.close, 10)",
        "rolling_std(c.close, 10, ddof=0)",
        "rolling_mean_abs_dev(c.close, 10)",
        "difference(c.close, 2)",
        "pct_change(c.close, 2)",
        "rolling_max(c.close, 10) - rolling_min(c.close, 10)",
    ];
    let reason = [
        ("rolling_zscore(c.close, 10)", Reason::ZeroStandardDeviation),
        ("rolling_corr(c.close, c.open, 10)", Reason::ZeroDenominator),
        ("rolling_beta(c.close, c.open, 10)", Reason::ZeroDenominator),
        (
            "(c.close - rolling_mean(c.close, 10)) / (0.015 * rolling_mean_abs_dev(c.close, 10))",
            Reason::ZeroDenominator,
        ),
        (
            "(c.close - rolling_mean(c.close, 20)) / rolling_std(c.close, 20)",
            Reason::ZeroDenominator,
        ),
    ];
    for level in [
        150.123,
        0.1,
        1234.7,
        2511.0,
        0.002,
        1.0 / 3.0,
        1e-7,
        98_765.432_1,
    ] {
        let bars = flat_at(200, 0..200, level);
        let read = |expression: &str| {
            evaluate_bars(&[&bar_program(expression)], &bars, &days)
                .unwrap()
                .remove(0)
        };
        // The bars before a window, a seed or an event is complete are not told.
        let known = |column: &qrp_dsl::BarColumn, what: &str| -> Vec<usize> {
            let known: Vec<usize> = (0..200).filter(|t| column.reasons[*t].is_none()).collect();
            assert!(known.len() > 150, "{what} at {level}");
            known
        };
        for expression in &the_price {
            let value = read(expression);
            for t in known(&value, expression) {
                assert_eq!(
                    value.values[t].to_bits(),
                    level.to_bits(),
                    "{expression}, bar {t}"
                );
            }
            let left = read(&format!("c.close - ({expression})"));
            for t in known(&left, expression) {
                assert_eq!(left.values[t], 0.0, "{expression} at {level}, bar {t}");
            }
            let divided = read(&format!("1 / (c.close - ({expression}))"));
            for t in known(&left, expression) {
                assert_eq!(
                    divided.reasons[t],
                    Some(Reason::ZeroDenominator),
                    "{expression} at {level}, bar {t}"
                );
            }
        }
        for expression in zero {
            let value = read(expression);
            for t in known(&value, expression) {
                assert_eq!(value.values[t], 0.0, "{expression} at {level}, bar {t}");
            }
        }
        for (expression, reason) in reason {
            let value = read(expression);
            let told = (0..200)
                .filter(|t| value.reasons[*t] == Some(reason))
                .count();
            assert!(told > 150, "{expression} at {level}: {told}");
            assert!(
                value.reasons.iter().all(Option::is_some),
                "{expression} at {level}"
            );
        }
    }
}

/// The seed of a recursive mean over bars at one price is the same from the states kept bar
/// by bar (the sum of the bars before the seed tells whether they were all at one price) as
/// over every bar, and from a later bar.
#[test]
fn a_seed_at_one_price_is_the_same_bar_by_bar() {
    let days = JpDays::default();
    let expressions = [
        "c.close - ema(c.close, 10, start=first)",
        "c.close - wilder_mean(c.close, 14, start=first)",
        "ema(c.close, 10, start=first) - wilder_mean(c.close, 14, start=first)",
        "c.close - rolling_mean(c.close, 10)",
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
    // Flat through the seed, flat but for one bar before it, and flat only after it began.
    for flat in [0..40, 1..40, 0..5, 3..40] {
        let all = flat_at(80, flat.clone(), 150.123);
        let whole = {
            let primary = FrameBars {
                pair: None,
                frame: FxFrame::H1,
                bars: all.as_ref(),
            };
            evaluate_frames(&together, primary, &[], &days).unwrap()
        };
        if flat == (0..40) {
            for t in 13..40 {
                assert_eq!(
                    bits(&[whole[0].values[t], whole[1].values[t]]),
                    bits(&[0.0, 0.0])
                );
            }
        }
        let mut carried = qrp_dsl::Carried::new(1 << 20);
        for n in 1..=80 {
            let bars = first_bars(&all, n);
            let primary = FrameBars {
                pair: None,
                frame: FxFrame::H1,
                bars: bars.as_ref(),
            };
            let from = n - 1;
            let given = qrp_dsl::evaluate_frames_carried(
                &together,
                primary,
                &[],
                &days,
                from,
                &mut carried,
            )
            .unwrap();
            let later =
                qrp_dsl::evaluate_frames_from(&together, primary, &[], &days, from).unwrap();
            for (k, expression) in expressions.iter().enumerate() {
                for column in [&given[k], &later[k]] {
                    assert_eq!(
                        column.reasons,
                        whole[k].reasons[from..n],
                        "{expression}, {n} bars, flat {flat:?}"
                    );
                    assert_eq!(
                        bits(&column.values),
                        bits(&whole[k].values[from..n]),
                        "{expression}, {n} bars, flat {flat:?}"
                    );
                }
            }
        }
    }
}

/// Bars that wander with no pattern a window could sit on (a fixed sequence, no clock).
fn wandering(n: usize) -> FxBars {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut level = 150.0;
    let mut bid: [Vec<f64>; 4] = Default::default();
    let mut ask: [Vec<f64>; 4] = Default::default();
    for _ in 0..n {
        let open = level;
        let close = open + (next() - 0.5) * 0.4;
        let high = open.max(close) + next() * 0.1;
        let low = open.min(close) - next() * 0.1;
        let spread = 0.002 + next() * 0.004;
        for (v, value) in [open, high, low, close].into_iter().enumerate() {
            bid[v].push(value - spread / 2.0);
            ask[v].push(value + spread / 2.0);
        }
        level = close;
    }
    FxBars {
        open_times: (0..n as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid,
        ask,
        minutes: vec![5; n],
    }
}

/// The bars from a bar on are worked out to the same values and reasons, bit for bit, as
/// every bar is: whatever the expressions read, alone or together, from wherever.
#[test]
fn the_bars_from_a_bar_on_are_those_of_every_bar() {
    let bars = wandering(400);
    let n = bars.len();
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::M5,
        bars: bars.as_ref(),
    };
    let expressions = [
        "c.close",
        "c.close > lag(c.close, 1)",
        "rolling_mean(c.close, 20) - rolling_mean(c.close, 50)",
        "rolling_std(c.close, 20)",
        "rolling_zscore(c.close, 30) > 1",
        "rolling_max(c.high, 10) - rolling_min(c.low, 10)",
        "rolling_sum(difference(c.close, 1), 7)",
        "wma(c.close, 9)",
        "rci(c.close, 9)",
        "rolling_rank(c.close, 12)",
        "pct_change(rolling_mean(c.close, 5), 3)",
        "ema(c.close, 12, start=first) > ema(c.close, 26, start=first)",
        "ema(c.close, 12, start=first) - lag(ema(c.close, 12, start=first), 3)",
        "rolling_mean(ema(c.close, 5, start=first), 4)",
        "ema(rolling_mean(c.close, 4), 5, start=first)",
        "wilder_mean(max(difference(c.close, 1), 0), 14, start=first)",
        "cumulative_max(c.high, start=first) - c.close",
        "bars_since(c.close > lag(c.close, 1), start=first)",
        "value_when(c.close > lag(c.close, 1), c.close, start=first)",
        "c.hour == 9 & c.close > rolling_mean(c.close, 3)",
        "if(c.close > c.open, 1, 0) + 2",
        // Unknown where the range is zero or the logarithm has no value: a function of the
        // last bars above it counts the known ones.
        "rolling_mean(log(pct_change(c.close, 1)), 3)",
        "rolling_sum(if(c.close > lag(c.close, 1), c.close, lag(c.close, 400)), 5)",
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let whole = evaluate_frames(&together, primary, &[], &JpDays::default()).unwrap();
    for from in [0, 1, 7, 120, 333, n - 1, n, n + 5] {
        let cells = from.min(n);
        let given =
            qrp_dsl::evaluate_frames_from(&together, primary, &[], &JpDays::default(), from)
                .unwrap();
        for (k, expression) in expressions.iter().enumerate() {
            let alone = &qrp_dsl::evaluate_frames_from(
                &[&programs[k]],
                primary,
                &[],
                &JpDays::default(),
                from,
            )
            .unwrap()[0];
            for column in [&given[k], alone] {
                assert_eq!(column.values.len(), n - cells, "{expression} from {from}");
                assert_eq!(
                    column.reasons,
                    whole[k].reasons[cells..],
                    "{expression} from {from}"
                );
                let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
                assert_eq!(
                    bits(&column.values),
                    bits(&whole[k].values[cells..]),
                    "{expression} from {from}"
                );
            }
        }
    }
}

/// A field of the bars (a middle price, a side's price, the spread, the time) is worked out for
/// the cells asked for only, from the bars it is given at that moment: after a bar was
/// corrected, after a bar went missing (a gap), after other bars of another pair or setting
/// were evaluated with the same programs, the cells are those of a fresh evaluation of every
/// bar, bit for bit.
#[test]
fn the_fields_from_a_bar_on_follow_the_bars_they_are_given() {
    let fields = [
        "c.open",
        "c.high",
        "c.low",
        "c.close",
        "c.bid_close",
        "c.ask_high",
        "c.spread",
        "c.minutes",
        "c.hour",
        "c.close - rolling_mean(c.close, 5)",
        "c.high - c.low + lag(c.close, 2)",
    ];
    let programs: Vec<BarProgram> = fields.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let calendar = JpDays::default();
    fn of(bars: &FxBars) -> FrameBars<'_> {
        FrameBars {
            pair: None,
            frame: FxFrame::M5,
            bars: bars.as_ref(),
        }
    }
    let same = |a: &[qrp_dsl::BarColumn], b: &[qrp_dsl::BarColumn], what: &str| {
        for (k, (a, b)) in a.iter().zip(b).enumerate() {
            assert_eq!(a.reasons, b.reasons, "{} {what}", fields[k]);
            let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
            assert_eq!(bits(&a.values), bits(&b.values), "{} {what}", fields[k]);
        }
    };
    let first = wandering(300);
    // The same bars with one corrected (a middle price before every `from` asked below, and
    // one after), one dropped (a gap in the times), and another series altogether.
    let mut corrected = first.clone();
    for (bar, side) in [(40, 0), (250, 1)] {
        corrected.bid[3][bar] += 0.017;
        corrected.ask[side + 2][bar] += 0.031;
    }
    let mut gap = first.clone();
    gap.open_times.remove(100);
    gap.minutes.remove(100);
    for v in 0..4 {
        gap.bid[v].remove(100);
        gap.ask[v].remove(100);
    }
    let other = wandering(120);
    // One pass through the series in turn, from different bars, the programs the same.
    for from in [0, 3, 60, 199, 250] {
        for (name, bars) in [
            ("first", &first),
            ("corrected", &corrected),
            ("gap", &gap),
            ("other", &other),
            ("first again", &first),
        ] {
            let n = bars.len();
            let cells = from.min(n);
            let fresh = evaluate_frames(&together, of(bars), &[], &calendar).unwrap();
            let given =
                qrp_dsl::evaluate_frames_from(&together, of(bars), &[], &calendar, from).unwrap();
            let tails: Vec<qrp_dsl::BarColumn> = fresh
                .iter()
                .map(|column| qrp_dsl::BarColumn {
                    values: column.values[cells..].to_vec(),
                    reasons: column.reasons[cells..].to_vec(),
                })
                .collect();
            same(&given, &tails, &format!("{name} from {from}"));
        }
    }
    // The corrected bar shows in the cells that read it, and in no others.
    let (a, b) = (
        evaluate_frames(&together, of(&first), &[], &calendar).unwrap(),
        evaluate_frames(&together, of(&corrected), &[], &calendar).unwrap(),
    );
    assert_ne!(a[3].values[40].to_bits(), b[3].values[40].to_bits());
    assert_eq!(a[3].values[41].to_bits(), b[3].values[41].to_bits());
}

/// The long windows summed as running totals (`qrp_dsl::with_running_sums`) are told by the
/// bars of the window and its place in the series alone: the same bits over every bar, from
/// a later bar, from some last bars of the series (`qrp_dsl::with_bars_origin`), and with
/// whatever other expressions they are worked out together.
#[test]
fn running_totals_are_the_same_bits_from_wherever_they_are_worked_out() {
    let bars = wandering(400);
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::M5,
        bars: bars.as_ref(),
    };
    let cut = |first: usize, to: usize| FxBars {
        open_times: bars.open_times[first..to].to_vec(),
        bid: [0, 1, 2, 3].map(|v| bars.bid[v][first..to].to_vec()),
        ask: [0, 1, 2, 3].map(|v| bars.ask[v][first..to].to_vec()),
        minutes: bars.minutes[first..to].to_vec(),
    };
    let expressions = [
        "rolling_mean(c.close, 20) - rolling_mean(c.close, 50)",
        "rolling_sum(c.high - c.close / 2, 13)",
        "rolling_mean(rolling_mean(c.high - c.low, 9), 31) - lag(c.close, 2) * 0",
        "rolling_mean(c.close, 120)",
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let days = JpDays::default();
    let running = |f: &dyn Fn() -> Vec<qrp_dsl::BarColumn>| qrp_dsl::with_running_sums(true, f);
    let whole = running(&|| evaluate_frames(&together, primary, &[], &days).unwrap());
    let exact = evaluate_frames(&together, primary, &[], &days).unwrap();
    let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
    // The running totals are in use (not the windows summed alone), and all but equal.
    for (k, expression) in expressions.iter().enumerate() {
        assert_eq!(whole[k].reasons, exact[k].reasons, "{expression}");
        assert_ne!(
            bits(&whole[k].values),
            bits(&exact[k].values),
            "{expression}"
        );
        for (x, y) in whole[k].values.iter().zip(&exact[k].values) {
            // The levels are about 150: a difference of two means keeps their error.
            assert!(
                (x - y).abs() <= 1e-10 || (x.is_nan() && y.is_nan()),
                "{expression}: {x} {y}"
            );
        }
    }
    // The groups the expressions are worked out in: all, each alone, two and two.
    let groups: [&[usize]; 7] = [&[0, 1, 2, 3], &[0], &[1], &[2], &[3], &[0, 3], &[1, 2]];
    for group in groups {
        let some: Vec<&BarProgram> = group.iter().map(|&k| &programs[k]).collect();
        let back = qrp_dsl::bars_read_back(&some).unwrap();
        for from in [0, 1, 130, 263, 399] {
            let cells = running(&|| {
                qrp_dsl::evaluate_frames_from(&some, primary, &[], &days, from).unwrap()
            });
            for (at, &k) in group.iter().enumerate() {
                assert_eq!(
                    bits(&cells[at].values),
                    bits(&whole[k].values[from..]),
                    "{} from {from} in {group:?}",
                    expressions[k]
                );
            }
        }
        for (from, to) in [(back + 2, 400), (200, 263), (263, 400), (399, 400)] {
            let first = from - back - 1;
            let window = cut(first, to);
            let given = FrameBars {
                pair: None,
                frame: FxFrame::M5,
                bars: window.as_ref(),
            };
            let cells = running(&|| {
                qrp_dsl::with_bars_origin(first, || {
                    qrp_dsl::evaluate_frames_window(&some, given, &days, from - first)
                        .unwrap()
                        .expect("told from the bars given")
                })
            });
            for (at, &k) in group.iter().enumerate() {
                assert_eq!(cells[at].reasons, whole[k].reasons[from..to]);
                assert_eq!(
                    bits(&cells[at].values),
                    bits(&whole[k].values[from..to]),
                    "{} of {from}..{to} in {group:?}",
                    expressions[k]
                );
            }
        }
    }
}

/// Given only some last bars of the series, the cells are those of every bar, bit for bit,
/// when the expressions read only the last bars and enough of them come before the first
/// cell; they are not told otherwise.
#[test]
fn the_cells_told_from_some_last_bars_are_those_of_every_bar() {
    let bars = wandering(400);
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::M5,
        bars: bars.as_ref(),
    };
    let cut = |first: usize, to: usize| FxBars {
        open_times: bars.open_times[first..to].to_vec(),
        bid: [0, 1, 2, 3].map(|v| bars.bid[v][first..to].to_vec()),
        ask: [0, 1, 2, 3].map(|v| bars.ask[v][first..to].to_vec()),
        minutes: bars.minutes[first..to].to_vec(),
    };
    // With the bars each reads back.
    let told = [
        ("c.close", 0),
        ("c.close > lag(c.close, 1)", 1),
        ("rolling_mean(c.close, 20) - rolling_mean(c.close, 50)", 49),
        ("rolling_zscore(c.close, 30) > 1", 29),
        ("rolling_max(c.high, 10) - rolling_min(c.low, 10)", 9),
        ("rolling_sum(difference(c.close, 1), 7)", 7),
        ("pct_change(rolling_mean(c.close, 5), 3)", 7),
        ("rci(c.close, 9)", 8),
        ("c.hour == 9 & c.close > rolling_mean(c.close, 3)", 2),
        ("if(c.close > c.open, 1, 0) + c.weekday", 0),
    ];
    let programs: Vec<BarProgram> = told.iter().map(|(e, _)| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let whole = evaluate_frames(&together, primary, &[], &JpDays::default()).unwrap();
    for (k, (expression, back)) in told.iter().enumerate() {
        assert_eq!(
            qrp_dsl::bars_read_back(&[&programs[k]]),
            Some(*back),
            "{expression}"
        );
    }
    assert_eq!(qrp_dsl::bars_read_back(&together), Some(49));
    let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
    for (first, from, to) in [(1, 51, 52), (30, 80, 200), (149, 199, 400), (350, 400, 400)] {
        let window = cut(first, to);
        let given = FrameBars {
            pair: None,
            frame: FxFrame::M5,
            bars: window.as_ref(),
        };
        let cells =
            qrp_dsl::evaluate_frames_window(&together, given, &JpDays::default(), from - first)
                .unwrap()
                .expect("told from the bars given");
        for (k, (expression, _)) in told.iter().enumerate() {
            assert_eq!(
                cells[k].reasons,
                whole[k].reasons[from..to],
                "{expression} from {from}"
            );
            assert_eq!(
                bits(&cells[k].values),
                bits(&whole[k].values[from..to]),
                "{expression} from {from}"
            );
        }
        // One bar fewer before the first cell than is read back, and one more: not told.
        for short in [from - first - 1, 0] {
            let none = qrp_dsl::evaluate_frames_window(&together, given, &JpDays::default(), short);
            assert_eq!(
                none.unwrap().map(|c| c.len()),
                None,
                "{short} of {first}..{to}"
            );
        }
    }
    // What reads every bar since a start, a swing, or a function of the last bars whose
    // input is unknown among the bars given.
    let not_told = [
        "ema(c.close, 12, start=first) > c.close",
        "rolling_mean(ema(c.close, 5, start=first), 4)",
        "cumulative_max(c.high, start=first) - c.close",
        "bars_since(c.close > lag(c.close, 1), start=first)",
        "supertrend_side(c.high + 0.2, c.low - 0.2, c.close)",
    ];
    for expression in not_told {
        let program = bar_program(expression);
        assert_eq!(qrp_dsl::bars_read_back(&[&program]), None, "{expression}");
        let window = cut(100, 300);
        let given = FrameBars {
            pair: None,
            frame: FxFrame::M5,
            bars: window.as_ref(),
        };
        let none = qrp_dsl::evaluate_frames_window(&[&program], given, &JpDays::default(), 150);
        assert_eq!(none.unwrap().map(|c| c.len()), None, "{expression}");
    }
    // An unknown input (the logarithm of a fall): told where none is among the bars read,
    // to the same cells, and not told where one is.
    let unknown = bar_program("rolling_mean(log(pct_change(c.close, 1)), 3)");
    let all = &evaluate_frames(&[&unknown], primary, &[], &JpDays::default()).unwrap()[0];
    let (mut some, mut none) = (0, 0);
    for first in 1..390 {
        let (from, to) = (first + 4, first + 5);
        let window = cut(first, to);
        let given = FrameBars {
            pair: None,
            frame: FxFrame::M5,
            bars: window.as_ref(),
        };
        match qrp_dsl::evaluate_frames_window(&[&unknown], given, &JpDays::default(), 4).unwrap() {
            Some(cells) => {
                some += 1;
                assert_eq!(cells[0].reasons, all.reasons[from..to], "from {from}");
                assert_eq!(bits(&cells[0].values), bits(&all.values[from..to]));
            }
            None => none += 1,
        }
    }
    assert!(some > 0 && none > 0, "{some} told, {none} not");
}

/// The readings of the same swing points are taken in one pass that follows the points:
/// each is, bit for bit, what it is worked out alone, whatever is read beside it.
#[test]
fn the_readings_of_the_same_swing_points_are_those_of_each_alone() {
    let bars = wandering(600);
    let n = bars.len();
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::H1,
        bars: bars.as_ref(),
    };
    let expressions = [
        "swing_price(c.high, c.low, 5, 1)",
        "swing_price(c.high, c.low, 5, 3)",
        "swing_bars(c.high, c.low, 5, 1)",
        "swing_side(c.high, c.low, 5)",
        "swing_bars(c.high, c.low, 5, 2) + swing_bars(c.high, c.low, 5, 1)",
        // The same reading twice, other points (another `k`, other series), and a reading
        // beside what is worked out from the last bars only.
        "swing_price(c.high, c.low, 5, 1) > swing_price(c.high, c.low, 3, 1)",
        "swing_price(c.close, c.close, 5, 2)",
        "swing_price(c.high, c.close, 5, 2) - swing_price(c.close, c.low, 5, 2)",
        "c.close > swing_price(c.high, c.low, 5, 2) & rolling_mean(c.close, 9) > c.open",
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
    for from in [0, 250, n - 1] {
        let days = JpDays::default();
        let given = qrp_dsl::evaluate_frames_from(&together, primary, &[], &days, from).unwrap();
        for (k, expression) in expressions.iter().enumerate() {
            let alone = &qrp_dsl::evaluate_frames_from(&[&programs[k]], primary, &[], &days, from)
                .unwrap()[0];
            assert_eq!(given[k].reasons, alone.reasons, "{expression} from {from}");
            assert_eq!(
                bits(&given[k].values),
                bits(&alone.values),
                "{expression} from {from}"
            );
        }
        // The points are there to be read: not every cell is unknown.
        assert!(given[0].reasons.last().unwrap().is_none());
    }
}

/// The plan kept with the first of some expressions is the plan of those very expressions:
/// evaluated again, with others after the same first one, alone, and through a clone, they
/// give what programs compiled anew give.
#[test]
fn expressions_evaluated_again_and_with_others_give_what_fresh_ones_give() {
    let bars = wandering(400);
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::H1,
        bars: bars.as_ref(),
    };
    let days = JpDays::default();
    let texts = [
        "rolling_mean(c.close, 9) > c.open",
        "swing_price(c.high, c.low, 5, 1)",
        "wilder_mean(c.high - c.low, 14, first)",
        "max(c.high - c.low, abs(c.high - lag(c.close, 1)))",
    ];
    let kept: Vec<BarProgram> = texts.iter().map(|e| bar_program(e)).collect();
    let cloned = kept[0].clone();
    let sets: [&[usize]; 7] = [
        &[0, 1],
        &[0, 2],
        &[0, 1],
        &[0],
        &[0, 1, 3],
        &[1, 0],
        &[0, 1],
    ];
    let cells = |programs: &[&BarProgram], from: usize| {
        qrp_dsl::evaluate_frames_from(programs, primary, &[], &days, from)
            .unwrap()
            .into_iter()
            .map(|c| {
                (
                    c.values.iter().map(|v| v.to_bits()).collect::<Vec<u64>>(),
                    c.reasons,
                )
            })
            .collect::<Vec<_>>()
    };
    for (turn, set) in sets.iter().enumerate() {
        let fresh: Vec<BarProgram> = set.iter().map(|k| bar_program(texts[*k])).collect();
        let fresh: Vec<&BarProgram> = fresh.iter().collect();
        // Through a clone of the first every other turn: the clones keep one plan.
        let again: Vec<&BarProgram> = set
            .iter()
            .map(|k| {
                if *k == 0 && turn % 2 == 1 {
                    &cloned
                } else {
                    &kept[*k]
                }
            })
            .collect();
        for from in [0, 390] {
            assert_eq!(
                cells(&again, from),
                cells(&fresh, from),
                "{set:?} from {from}"
            );
        }
        assert_eq!(
            qrp_dsl::bars_read_back(&again),
            qrp_dsl::bars_read_back(&fresh),
            "{set:?}"
        );
    }
}

/// The first `n` bars of `bars`.
fn first_bars(bars: &FxBars, n: usize) -> FxBars {
    FxBars {
        open_times: bars.open_times[..n].to_vec(),
        bid: std::array::from_fn(|v| bars.bid[v][..n].to_vec()),
        ask: std::array::from_fn(|v| bars.ask[v][..n].to_vec()),
        minutes: bars.minutes[..n].to_vec(),
    }
}

/// A judgement that goes on from the states the one before kept gives, bit for bit, the
/// cells of one that works every bar out: as the bars grow, as the first bar given moves
/// forward and back, after a bar of the past changed, with too little room to keep a state,
/// and where a function over every bar reads a function that could have gone on.
#[test]
fn a_judgement_from_the_states_kept_is_that_of_every_bar() {
    let all = wandering(700);
    let expressions = [
        "swing_price(c.high, c.low, 5, 1)",
        "swing_price(c.high, c.low, 5, 3)",
        "swing_bars(c.high, c.low, 5, 2) + swing_side(c.high, c.low, 5)",
        "swing_price(c.high, c.low, 3, 1) - rolling_mean(c.close, 9)",
        "wilder_mean(max(c.high - c.low, abs(c.high - lag(c.close, 1))), 14, start=first)",
        "c.close > ema(c.close, 12, start=first) & c.close > lag(swing_price(c.high, c.low, 5, 2), 2)",
        "cumulative_max(c.high, start=first) > c.close + cumulative_sum(difference(c.close, 1), start=first) / 100",
        "bars_since(c.close > lag(c.close, 1), start=first)",
        // Read by a function over every bar: worked out over every bar itself.
        "ema(swing_price(c.close, c.close, 4, 1), 5, start=first)",
        "rolling_max(wilder_mean(c.close, 7, start=first), 30)",
        // The line that follows two bands: its bands, the side, and one a function of the
        // last bars reads.
        "supertrend_line(c.high + 0.2, c.low - 0.2, c.close)",
        "supertrend_side(c.high + 0.2, c.low - 0.2, c.close) > 0 & c.close > c.open",
        "supertrend_line(rolling_mean(c.high, 3) + 0.1, rolling_mean(c.low, 3) - 0.1, c.close) - lag(c.close, 2)",
        "rolling_sum(supertrend_side(c.high + 0.2, c.low - 0.2, c.close), 6)",
        "ema(supertrend_line(c.high + 0.2, c.low - 0.2, c.close), 5, start=first)",
    ];
    let programs: Vec<BarProgram> = expressions.iter().map(|e| bar_program(e)).collect();
    let together: Vec<&BarProgram> = programs.iter().collect();
    let days = JpDays::default();
    let bits = |v: &[f64]| v.iter().map(|v| v.to_bits()).collect::<Vec<u64>>();
    let same = |bars: &FxBars, from: usize, carried: &mut qrp_dsl::Carried, what: &str| {
        let primary = FrameBars {
            pair: None,
            frame: FxFrame::H1,
            bars: bars.as_ref(),
        };
        let whole = qrp_dsl::evaluate_frames_from(&together, primary, &[], &days, from).unwrap();
        let given = qrp_dsl::evaluate_frames_carried(&together, primary, &[], &days, from, carried)
            .unwrap();
        for (k, expression) in expressions.iter().enumerate() {
            assert_eq!(given[k].reasons, whole[k].reasons, "{expression} {what}");
            assert_eq!(
                bits(&given[k].values),
                bits(&whole[k].values),
                "{expression} {what}"
            );
        }
    };
    for room in [1 << 20, 3_000, 0] {
        let mut carried = qrp_dsl::Carried::new(room);
        // The bars grow one by one, the first bar given staying, then moving forward.
        for n in 400..440 {
            same(
                &first_bars(&all, n),
                380,
                &mut carried,
                &format!("{n} bars, room {room}"),
            );
        }
        if room == 1 << 20 {
            assert!(carried.bytes() > 0, "states are kept");
        }
        assert!(carried.bytes() <= room);
        for (n, from) in [
            (450, 430),
            (451, 430),
            (470, 469),
            (480, 300),
            (481, 300),
            (481, 0),
        ] {
            same(
                &first_bars(&all, n),
                from,
                &mut carried,
                &format!("{n} bars from {from}"),
            );
        }
        // A bar of the past is another: the states kept are not of these bars.
        let mut other = first_bars(&all, 500);
        for side in [&mut other.bid, &mut other.ask] {
            side[1][120] += 3.0;
            side[2][200] -= 3.0;
            side[3][250] += 0.5;
        }
        same(
            &first_bars(&all, 499),
            480,
            &mut carried,
            "before the change",
        );
        same(&other, 480, &mut carried, "a bar changed");
        same(&other, 481, &mut carried, "after the change");
        same(
            &first_bars(&all, 501),
            481,
            &mut carried,
            "the bars as they were",
        );
        // Fewer bars than the states are of.
        same(&first_bars(&all, 100), 90, &mut carried, "fewer bars");
        same(&all, 690, &mut carried, "every bar");
    }
}
