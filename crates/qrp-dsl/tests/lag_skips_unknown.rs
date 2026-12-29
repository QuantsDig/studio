//! `lag(x, k)` counts the bars where `x` is known and skips the bars where `x` is unknown
//! for missing data (`MISSING_*`, `INCOMPLETE_*`), also when the unknown bars are the
//! warm-up of `x` itself (docs/spec/dsl.md §6, the user's decision of 2026-10-24; Issue
//! 旧番号 1523, 旧番号 1526). So `lag(x, k)` is not `x` shifted by `k` bars where `x` is unknown after
//! a known bar, which `&`, `|` and `if` make with branches of different warm-up. Pine's
//! `x[k]` counts every bar. The cells that differ are the first bars only.

use qrp_data::{FX_MINUTE_MICROS, FxBars};
use qrp_dsl::{BarColumn, BarProgram, JpDays, Reason, evaluate_bars};

fn bars_of(closes: &[f64]) -> FxBars {
    let side = || -> [Vec<f64>; 4] { std::array::from_fn(|_| closes.to_vec()) };
    FxBars {
        open_times: (0..closes.len() as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid: side(),
        ask: side(),
        minutes: vec![5; closes.len()],
    }
}

/// Bars that wander with no pattern (a fixed sequence, no clock).
fn wandering(n: usize) -> FxBars {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut level = 150.0;
    let closes: Vec<[f64; 4]> = (0..n)
        .map(|_| {
            let open = level;
            let close = open + (next() - 0.5) * 0.4;
            let high = open.max(close) + next() * 0.1;
            let low = open.min(close) - next() * 0.1;
            level = close;
            [open, high, low, close]
        })
        .collect();
    let side =
        || -> [Vec<f64>; 4] { std::array::from_fn(|v| closes.iter().map(|c| c[v]).collect()) };
    FxBars {
        open_times: (0..n as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid: side(),
        ask: side(),
        minutes: vec![5; n],
    }
}

fn read(bars: &FxBars, text: &str) -> BarColumn {
    let program = BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[])
        .unwrap_or_else(|d| panic!("{text}: {d:?}"));
    evaluate_bars(&[&program], bars, &JpDays::default())
        .unwrap_or_else(|e| panic!("{text}: {e:?}"))
        .remove(0)
}

/// `Some(value)` where known, `None` where unknown.
fn cells(column: &BarColumn) -> Vec<Option<u64>> {
    column
        .values
        .iter()
        .zip(&column.reasons)
        .map(|(v, r)| r.is_none().then_some(v.to_bits()))
        .collect()
}

fn skipped(reason: Option<Reason>) -> bool {
    reason.is_some_and(|r| !r.is_fatal())
}

/// The rule of the specification written out bar by bar: a skipped bar of `x` gives its
/// own reason, any other bar gives the value `k` observations before (unknown when there
/// are fewer).
fn skipping_lag(x: &BarColumn, k: usize) -> Vec<Option<u64>> {
    let mut seen: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for t in 0..x.values.len() {
        if skipped(x.reasons[t]) {
            out.push(None);
            continue;
        }
        out.push(
            (seen.len() >= k)
                .then(|| seen[seen.len() - k])
                .and_then(|s| x.reasons[s].is_none().then_some(x.values[s].to_bits())),
        );
        seen.push(t);
    }
    out
}

const EXPRESSIONS: [&str; 6] = [
    "c.close > lag(c.close, 1) | c.high > rolling_max(c.high, 5) - 0.05",
    "c.close > lag(c.close, 1) & c.high > rolling_max(c.high, 5) - 0.05",
    "c.close > lag(c.close, 1) | c.high > lag(c.high, 4)",
    "if(c.close > lag(c.close, 1), 1, rolling_max(c.high, 5))",
    "if(c.close > c.open, c.close, lag(c.close, 3))",
    "max(lag(c.close, 1), rolling_max(c.high, 5))",
];

#[test]
fn lag_of_a_column_that_is_unknown_after_a_known_bar_skips_the_unknown_bars() {
    // x = unknown, false, unknown, false, false: `false & unknown` is false (bar 1), and
    // `true & unknown` is unknown (bar 2).
    let bars = bars_of(&[10.0, 9.0, 10.0, 9.0, 8.0, 8.0, 8.0]);
    let x = "c.close > lag(c.close, 1) & c.high > rolling_max(c.high, 5) - 0.05";
    let column = read(&bars, x);
    let false_bits = Some(0.0_f64.to_bits());
    assert_eq!(
        cells(&column)[..5],
        [None, false_bits, None, false_bits, false_bits]
    );
    // Skipping: bar 3 reads bar 1 (the bar before the unknown bar 2), not bar 2.
    assert_eq!(
        cells(&read(&bars, &format!("lag({x}, 1)")))[..5],
        [None, None, None, false_bits, false_bits]
    );
}

#[test]
fn lag_is_the_skipping_rule_for_every_expression_and_k() {
    let bars = wandering(300);
    for text in EXPRESSIONS {
        let x = read(&bars, text);
        for k in 1..=3 {
            assert_eq!(
                cells(&read(&bars, &format!("lag({text}, {k})"))),
                skipping_lag(&x, k),
                "{text} k={k}"
            );
        }
    }
}

#[test]
fn after_the_first_bars_lag_is_the_shift() {
    let bars = wandering(300);
    for text in EXPRESSIONS {
        let x = cells(&read(&bars, text));
        for k in 1..=2 {
            let lagged = cells(&read(&bars, &format!("lag({text}, {k})")));
            // Every bar from the 8th: x is known there, so the observations are the bars.
            for t in 8..300 {
                assert_eq!(lagged[t], x[t - k], "{text} k={k} bar {t}");
            }
        }
    }
}
