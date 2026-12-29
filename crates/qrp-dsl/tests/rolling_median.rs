//! `rolling_median(x, w)` (docs/spec/dsl.md §5): the middle of the last `w` observations, the
//! mean of the two middle ones when `w` is even, exactly the value of a window whose values
//! are all the same, and unknown for the first `w - 1` observations.

use qrp_data::{FX_MINUTE_MICROS, FxBars};
use qrp_dsl::{BarColumn, BarProgram, JpDays, evaluate_bars};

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

/// Closes that wander with no pattern, and repeat values now and then.
fn wandering(n: usize) -> Vec<f64> {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut level = 150.0;
    (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Steps of 0.05, some of them 0: the same value comes back.
            level += ((seed >> 40) % 5) as f64 * 0.05 - 0.1;
            level
        })
        .collect()
}

fn read(bars: &FxBars, text: &str) -> BarColumn {
    let program = BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[])
        .unwrap_or_else(|d| panic!("{text}: {d:?}"));
    evaluate_bars(&[&program], bars, &JpDays::default())
        .unwrap_or_else(|e| panic!("{text}: {e:?}"))
        .remove(0)
}

fn cells(column: &BarColumn) -> Vec<Option<f64>> {
    column
        .values
        .iter()
        .zip(&column.reasons)
        .map(|(v, r)| r.is_none().then_some(*v))
        .collect()
}

/// The median by sorting the window, written out.
fn reference(values: &[f64], w: usize) -> Vec<Option<f64>> {
    (0..values.len())
        .map(|t| {
            (t + 1 >= w).then(|| {
                let mut window = values[t + 1 - w..=t].to_vec();
                window.sort_by(f64::total_cmp);
                if w % 2 == 1 {
                    window[w / 2]
                } else {
                    window[w / 2 - 1] + (window[w / 2] - window[w / 2 - 1]) / 2.0
                }
            })
        })
        .collect()
}

#[test]
fn the_median_is_the_middle_of_the_window_of_every_width() {
    let closes = wandering(300);
    let bars = bars_of(&closes);
    // Odd and even widths, one bar, and widths past the 64 values kept on the stack.
    for w in (1..=9).chain([63, 64, 65, 66, 100]) {
        assert_eq!(
            cells(&read(&bars, &format!("rolling_median(c.close, {w})"))),
            reference(&closes, w),
            "w={w}"
        );
    }
}

#[test]
fn the_median_of_a_small_window_is_what_it_is_written_to_be() {
    let bars = bars_of(&[5.0, 1.0, 4.0, 2.0, 3.0]);
    let median = |w: usize| cells(&read(&bars, &format!("rolling_median(c.close, {w})")));
    assert_eq!(
        median(3),
        [None, None, Some(4.0), Some(2.0), Some(3.0)],
        "odd: the middle one"
    );
    assert_eq!(
        median(2),
        [None, Some(3.0), Some(2.5), Some(3.0), Some(2.5)],
        "even: the mean of the two middle ones"
    );
}

#[test]
fn a_window_of_one_value_gives_exactly_that_value() {
    // 150.123 ten times, then a step: the windows of the same value (odd and even widths)
    // give the bits of 150.123, not a mean that is a digit away.
    let mut closes = vec![150.123; 10];
    closes.extend([150.2, 150.2, 150.2]);
    let bars = bars_of(&closes);
    for w in [2, 3, 4, 5, 6] {
        let got = cells(&read(&bars, &format!("rolling_median(c.close, {w})")));
        for (t, cell) in got.iter().enumerate().take(10).skip(w - 1) {
            assert_eq!(
                cell.map(f64::to_bits),
                Some(150.123_f64.to_bits()),
                "w={w} t={t}"
            );
        }
    }
}

#[test]
fn unknown_bars_of_the_input_are_skipped_not_counted() {
    // `rolling_mean(c.close, 3)` is unknown for 2 bars; the median of 4 of its values starts
    // at the 4th known one (bar 5), and reads the known ones only.
    let closes = wandering(40);
    let bars = bars_of(&closes);
    let mean = cells(&read(&bars, "rolling_mean(c.close, 3)"));
    let known: Vec<f64> = mean.iter().flatten().copied().collect();
    let got = cells(&read(&bars, "rolling_median(rolling_mean(c.close, 3), 4)"));
    let want = reference(&known, 4);
    let mut at = 0;
    for (t, cell) in got.iter().enumerate() {
        if mean[t].is_some() {
            assert_eq!(*cell, want[at], "bar {t}");
            at += 1;
        } else {
            assert_eq!(*cell, None, "bar {t}");
        }
    }
}
