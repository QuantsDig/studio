//! The chart's lines as expressions (`qrp_dsl::chart_lines`): every one is an expression
//! over bars, and their values over made-up bars are the file the screen's own calculation
//! is held to (`frontend/src/indicators.same.json`, read by
//! `frontend/src/indicators.same.test.ts`). Parameters are short ones, so that every line
//! has values early and a difference in a start fades within the bars.

use qrp_data::{FX_MINUTE_MICROS, FxBars};
use qrp_dsl::{BarProgram, CHART_INDICATORS, JpDays, chart_lines, evaluate_bars};
use std::fmt::Write as _;

const BARS: usize = 160;
/// Bars that do not move at all (one price): where a range or a deviation is zero.
const STILL: std::ops::Range<usize> = 60..80;

/// The parameters the lines are worked out with, by indicator.
const WITH: [(&str, &[f64]); 17] = [
    ("sma", &[5.0]),
    ("sma2", &[30.0]),
    ("ema", &[10.0]),
    ("wma", &[7.0]),
    ("bb", &[10.0, 2.0, 3.0, 1.0]),
    ("env", &[12.0, 1.5]),
    ("kc", &[5.0, 1.5]),
    ("dc", &[10.0]),
    ("ichimoku", &[5.0, 9.0, 18.0]),
    ("macd", &[5.0, 12.0, 4.0]),
    ("rsi", &[6.0]),
    ("stoch", &[8.0, 3.0, 3.0]),
    ("wr", &[8.0]),
    ("cci", &[10.0]),
    ("roc", &[6.0]),
    ("atr", &[5.0]),
    ("adx", &[5.0]),
];

fn ohlc(t: usize) -> [f64; 4] {
    if STILL.contains(&t) {
        return [150.5; 4];
    }
    let level = 150.0 + (t as f64 * 0.37).sin() * 3.0 + (t % 11) as f64 * 0.05;
    let open = level - 0.1 + (t % 7) as f64 * 0.03;
    let close = level + 0.1 - (t % 5) as f64 * 0.04;
    [open, open.max(close) + 0.2, open.min(close) - 0.15, close]
        .map(|v| (v * 1000.0).round() / 1000.0)
}

fn bars() -> FxBars {
    let side = |v: usize| (0..BARS).map(|t| ohlc(t)[v]).collect::<Vec<f64>>();
    let sides = [side(0), side(1), side(2), side(3)];
    FxBars {
        // One bar every 5 minutes from 2024-01-01 00:00 UTC.
        open_times: (0..BARS as i64)
            .map(|t| (19_723 * 1440 + t * 5) * FX_MINUTE_MICROS)
            .collect(),
        bid: sides.clone(),
        ask: sides,
        minutes: vec![5; BARS],
    }
}

/// Numbers as JSON reads them back to the same bits; a bar without a value is `null`.
fn numbers(values: &[f64]) -> String {
    let each: Vec<String> = values
        .iter()
        .map(|v| {
            if v.is_finite() {
                serde_json::to_string(v).unwrap()
            } else {
                "null".to_string()
            }
        })
        .collect();
    format!("[{}]", each.join(","))
}

/// The file: the bars, then every line with its expression and its values, a line each.
fn file() -> String {
    let bars = bars();
    let mut text = String::from("{\n\"bars\": {\n");
    let millis: Vec<f64> = bars.open_times.iter().map(|t| (t / 1000) as f64).collect();
    writeln!(text, "\"t\": {},", numbers(&millis)).unwrap();
    for (name, side) in ["o", "h", "l", "c"].iter().zip(&bars.bid) {
        let end = if *name == "c" { "" } else { "," };
        writeln!(text, "\"{name}\": {}{end}", numbers(side)).unwrap();
    }
    text.push_str("},\n\"lines\": [\n");
    let mut rows = Vec::new();
    for (id, p) in WITH {
        for line in chart_lines(id, p).unwrap() {
            let source = format!("input primary m: fx_bar\n{}", line.expression);
            let program = BarProgram::compile(&source, &[])
                .unwrap_or_else(|d| panic!("{id}.{}: {d:?}", line.key));
            let column = evaluate_bars(&[&program], &bars, &JpDays::default())
                .unwrap()
                .remove(0);
            assert!(
                column.values[BARS - 1].is_finite(),
                "{id}.{} has no value at the last bar",
                line.key
            );
            rows.push(format!(
                "{{\"id\": {}, \"p\": {}, \"key\": {}, \"expression\": {}, \"values\": {}}}",
                serde_json::to_string(id).unwrap(),
                numbers(p),
                serde_json::to_string(line.key).unwrap(),
                serde_json::to_string(&line.expression).unwrap(),
                numbers(&column.values),
            ));
        }
    }
    text.push_str(&rows.join(",\n"));
    text.push_str("\n]\n}\n");
    text
}

#[test]
fn the_file_the_screen_is_held_to_is_what_the_expressions_say() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontend/src/indicators.same.json");
    let text = file();
    // Written anew only when asked: `QRP_CHART_LINES_WRITE=1 cargo test -p qrp-dsl --test chart_lines`.
    if std::env::var_os("QRP_CHART_LINES_WRITE").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(
        kept == text,
        "frontend/src/indicators.same.json is not what the expressions say now: write it anew \
         (QRP_CHART_LINES_WRITE=1) and run the screen's test"
    );
}

#[test]
fn every_indicator_with_expressions_is_worked_out_and_others_have_none() {
    let names: Vec<&str> = WITH.iter().map(|(id, _)| *id).collect();
    let listed: Vec<&str> = CHART_INDICATORS.iter().map(|(id, _)| *id).collect();
    assert_eq!(names, listed);
    for ((_, p), (id, takes)) in WITH.iter().zip(CHART_INDICATORS) {
        assert_eq!(p.len(), takes, "{id}");
    }
    // Drawn by the screen alone: a level of the range shown, marks, and what the DSL has no
    // function for yet.
    for id in ["fib", "psar", "pivot", "swing", "spread", "nothing"] {
        assert_eq!(chart_lines(id, &[]), None, "{id}");
    }
}

#[test]
fn parameters_that_are_not_as_many_or_not_counts_give_no_lines() {
    assert_eq!(chart_lines("sma", &[]), None);
    assert_eq!(chart_lines("sma", &[20.0, 1.0]), None);
    assert_eq!(chart_lines("sma", &[0.0]), None);
    assert_eq!(chart_lines("sma", &[2.5]), None);
    assert_eq!(chart_lines("sma", &[f64::NAN]), None);
    // A deviation needs two values.
    assert_eq!(chart_lines("bb", &[1.0, 2.0, 0.0, 0.0]), None);
    assert_eq!(chart_lines("bb", &[20.0, 2.0]), None);
    assert_eq!(chart_lines("bb", &[20.0, 2.0, -1.0, 0.0]), None);
}

#[test]
fn a_band_has_a_line_for_each_further_width_that_is_one_of_its_own() {
    let keys = |p: &[f64]| -> Vec<&str> {
        let lines = chart_lines("bb", p).unwrap();
        lines.iter().map(|l| l.key).collect()
    };
    // 0 is no line; a width any number.
    assert_eq!(keys(&[20.0, 2.5, 0.0, 0.0]), ["middle", "upper", "lower"]);
    // The narrower first, whichever was written first.
    let lines = chart_lines("bb", &[20.0, 2.0, 3.0, 1.0]).unwrap();
    assert_eq!(lines.len(), 7);
    assert!(
        lines[3].expression.contains("+ 1 * sqrt"),
        "{}",
        lines[3].expression
    );
    assert!(
        lines[5].expression.contains("+ 3 * sqrt"),
        "{}",
        lines[5].expression
    );
    // The band's own width again, or the same one twice, is not a line of its own.
    assert_eq!(keys(&[20.0, 2.0, 2.0, 0.0]), ["middle", "upper", "lower"]);
    assert_eq!(
        keys(&[20.0, 2.0, 3.0, 3.0]),
        ["middle", "upper", "lower", "upper2", "lower2"]
    );
}
