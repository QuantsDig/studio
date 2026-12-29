//! `alma(x, w, offset, sigma)` (docs/spec/dsl.md §5): the Gaussian-weighted mean of the last
//! `w` observations of Pine's `ta.alma`, with `offset` and `sigma` written out.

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

fn wandering(n: usize) -> Vec<f64> {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut level = 150.0;
    (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            level += (((seed >> 11) as f64 / (1u64 << 53) as f64) - 0.5) * 0.4;
            level
        })
        .collect()
}

fn compile(text: &str) -> Result<BarProgram, Vec<qrp_dsl::Diagnostic>> {
    BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[])
}

fn read(bars: &FxBars, text: &str) -> BarColumn {
    let program = compile(text).unwrap_or_else(|d| panic!("{text}: {d:?}"));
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

/// Pine's own definition of `ta.alma`, as its reference code writes it: the weight of
/// `series[length - i - 1]` is `exp(-(i - m)² / (2 s²))`, `i` from 0 to `length - 1`.
fn pine_alma(series: &[f64], length: usize, offset: f64, sigma: f64) -> Vec<Option<f64>> {
    let m = offset * (length as f64 - 1.0);
    let s = length as f64 / sigma;
    (0..series.len())
        .map(|t| {
            (t + 1 >= length).then(|| {
                let (mut norm, mut sum) = (0.0, 0.0);
                for i in 0..length {
                    let weight = (-(i as f64 - m).powi(2) / (2.0 * s * s)).exp();
                    norm += weight;
                    // series[0] is the newest bar: `series[length - i - 1]` back from `t`.
                    sum += series[t - (length - i - 1)] * weight;
                }
                sum / norm
            })
        })
        .collect()
}

fn close(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= 1e-12 * a.abs().max(1.0),
        (None, None) => true,
        _ => false,
    }
}

#[test]
fn alma_is_pines_weighted_mean() {
    let closes = wandering(200);
    let bars = bars_of(&closes);
    for (w, offset, sigma) in [
        (9, 0.85, 6.0),
        (1, 0.85, 6.0),
        (2, 0.5, 6.0),
        (20, 0.0, 3.0),
        (20, 1.0, 6.0),
        (50, 0.85, 6.0),
    ] {
        let got = cells(&read(
            &bars,
            &format!("alma(c.close, {w}, {offset}, {sigma})"),
        ));
        let want = pine_alma(&closes, w, offset, sigma);
        assert_eq!(got.len(), want.len());
        for t in 0..got.len() {
            assert!(
                close(got[t], want[t]),
                "w={w} offset={offset} sigma={sigma} bar {t}: {:?} vs {:?}",
                got[t],
                want[t]
            );
        }
    }
}

#[test]
fn offset_one_weighs_the_newest_most_and_offset_zero_the_oldest() {
    let bars = bars_of(&[1.0, 1.0, 1.0, 1.0, 9.0]);
    let newest = cells(&read(&bars, "alma(c.close, 5, 1, 6)"))[4].unwrap();
    let oldest = cells(&read(&bars, "alma(c.close, 5, 0, 6)"))[4].unwrap();
    assert!(newest > oldest, "{newest} vs {oldest}");
}

#[test]
fn a_window_of_one_value_gives_exactly_that_value() {
    let bars = bars_of(&[150.123; 12]);
    let got = cells(&read(&bars, "alma(c.close, 9, 0.85, 6)"));
    for (t, cell) in got.iter().enumerate().skip(8) {
        assert_eq!(
            cell.map(f64::to_bits),
            Some(150.123_f64.to_bits()),
            "bar {t}"
        );
    }
    assert_eq!(got[..8], [None; 8]);
}

#[test]
fn offset_and_sigma_must_be_numbers_written_out_and_in_range() {
    for text in [
        "alma(c.close, 9, 1.5, 6)",
        "alma(c.close, 9, -0.1, 6)",
        "alma(c.close, 9, 0.85, 0)",
        "alma(c.close, 9, c.close, 6)",
        "alma(c.close, 0, 0.85, 6)",
        "alma(c.close, 9)",
    ] {
        assert!(compile(text).is_err(), "{text} was accepted");
    }
    assert!(compile("alma(c.close, 9, 0.85, 6)").is_ok());
    assert!(compile("alma(c.close, 9, 1, 6)").is_ok());
}
