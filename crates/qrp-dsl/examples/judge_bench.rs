//! Where the time of one judgement's columns goes (`evaluate_frames_from` at the last bars
//! of a long series), by the kind of expression. Synthetic bars only.
//!
//! `cargo run --release -p qrp-dsl --example judge_bench [bars] [runs]`

use std::time::Instant;

use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{
    BarProgram, Carried, FrameBars, JpDays, evaluate_frames_carried, evaluate_frames_from,
};

/// `n` bars of `minutes` each from 2022-01-03 00:00 UTC: a wandering level with a range.
fn wandering(n: usize, minutes: i64) -> FxBars {
    let price = |t: usize, v: usize| {
        let x = t as f64;
        let level =
            150.0 + (x * 0.011).sin() * 6.0 + (x * 0.37).sin() * 0.8 + (t % 13) as f64 * 0.02;
        let open = level - 0.05 + (t % 7) as f64 * 0.01;
        let close = level + 0.04 - (t % 5) as f64 * 0.015;
        [open, open.max(close) + 0.08, open.min(close) - 0.07, close][v]
    };
    let side = |v: usize| (0..n).map(|t| price(t, v)).collect::<Vec<f64>>();
    let sides = [side(0), side(1), side(2), side(3)];
    FxBars {
        open_times: (0..n as i64)
            .map(|t| (18_995 * 1440 + t * minutes) * FX_MINUTE_MICROS)
            .collect(),
        bid: sides.clone(),
        ask: sides,
        minutes: vec![minutes as u32; n],
    }
}

fn program(expression: &str) -> BarProgram {
    BarProgram::compile(&format!("input primary c: fx_bar\n{expression}"), &[])
        .unwrap_or_else(|d| panic!("{expression}: {d:?}"))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let n: usize = args.next().map_or(19_151, |a| a.parse().expect("bars"));
    let runs: usize = args.next().map_or(200, |a| a.parse().expect("runs"));
    let bars = wandering(n, 60);
    let days = wandering(n / 24 + 1, 1440);
    let primary = FrameBars {
        pair: None,
        frame: FxFrame::H1,
        bars: bars.as_ref(),
    };
    let upper = [FrameBars {
        pair: None,
        frame: FxFrame::D1,
        bars: days.as_ref(),
    }];
    let swings = [
        "swing_price(c.high, c.low, 5, 1)",
        "swing_price(c.high, c.low, 5, 2)",
        "swing_price(c.high, c.low, 5, 3)",
        "swing_price(c.high, c.low, 5, 4)",
        "swing_bars(c.high, c.low, 5, 1)",
        "swing_bars(c.high, c.low, 5, 2)",
        "swing_side(c.high, c.low, 5)",
    ];
    let wilder = ["wilder_mean(max(c.high - c.low, abs(c.high - lag(c.close, 1))), 14, first)"];
    let field = ["c.close"];
    let last = ["rolling_mean(c.close, 20) - lag(c.close, 5)"];
    let all: Vec<&str> = [&swings[..], &wilder, &field, &last].concat();
    let sets: [(&str, &[&str]); 5] = [
        ("field", &field),
        ("last-k", &last),
        ("swing", &swings),
        ("wilder", &wilder),
        ("all", &all),
    ];
    let calendar = JpDays::default();
    println!("bars {n}, runs {runs}, from the last 3 bars");
    for (name, expressions) in sets {
        let programs: Vec<BarProgram> = expressions.iter().map(|e| program(e)).collect();
        let together: Vec<&BarProgram> = programs.iter().collect();
        let mut micros: Vec<u128> = (0..runs)
            .map(|_| {
                let began = Instant::now();
                let columns =
                    evaluate_frames_from(&together, primary, &upper, &calendar, n - 3).unwrap();
                std::hint::black_box(columns);
                began.elapsed().as_micros()
            })
            .collect();
        micros.sort_unstable();
        // The same with the states of the judgement before kept (the first run keeps them).
        let mut carried = Carried::new(8 << 20);
        let mut kept: Vec<u128> = (0..runs + 1)
            .map(|_| {
                let began = Instant::now();
                let columns = evaluate_frames_carried(
                    &together,
                    primary,
                    &upper,
                    &calendar,
                    n - 3,
                    &mut carried,
                )
                .unwrap();
                std::hint::black_box(columns);
                began.elapsed().as_micros()
            })
            .skip(1)
            .collect();
        kept.sort_unstable();
        println!(
            "{name:8} median {:>6} us, p95 {:>6} us | carried median {:>6} us, p95 {:>6} us, {} bytes kept",
            micros[runs / 2],
            micros[runs * 95 / 100],
            kept[runs / 2],
            kept[runs * 95 / 100],
            carried.bytes()
        );
    }
}
