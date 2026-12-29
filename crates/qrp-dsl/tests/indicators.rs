//! The indicator Features (RSI, RCI, CCI, ±DI, ADX, WaveTrend) written in the DSL, checked against
//! textbook implementations on a deterministic price series. The sources are the ones in
//! `fixtures/indicator_features.json`, which are what gets saved as Features: each is evaluated
//! as a Feature and must agree with the plain-loop definition on every day, including which
//! days are not yet known.

mod common;

use common::*;
use serde_json::Value;

const CODE: &str = "13010";
const ID: &str = "JP_1301";
const DAYS: usize = 120;

fn features() -> Vec<(String, String)> {
    let text = include_str!("fixtures/indicator_features.json");
    let list: Vec<Value> = serde_json::from_str(text).unwrap();
    list.iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().to_owned(),
                f["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A random walk with distinct values: (open, high, low, close).
fn bars() -> Vec<[f64; 4]> {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut close = 1000.0;
    (0..DAYS)
        .map(|_| {
            let open = close * (1.0 + (next() - 0.5) * 0.01);
            close = open * (1.0 + (next() - 0.5) * 0.04);
            let high = open.max(close) * (1.0 + next() * 0.015);
            let low = open.min(close) * (1.0 - next() * 0.015);
            [open, high, low, close]
        })
        .collect()
}

type Series = Vec<Option<f64>>;

/// Wilder's smoothing: the mean of the first `n` known values, then `(prev * (n - 1) + x) / n`.
fn wilder(x: &Series, n: usize) -> Series {
    let mut out = vec![None; x.len()];
    let (mut seen, mut sum, mut prev) = (0usize, 0.0, None::<f64>);
    for (t, v) in x.iter().enumerate() {
        let Some(v) = *v else { continue };
        let value = match prev {
            Some(p) => (p * (n as f64 - 1.0) + v) / n as f64,
            None => {
                seen += 1;
                sum += v;
                if seen < n {
                    continue;
                }
                sum / n as f64
            }
        };
        prev = Some(value);
        out[t] = Some(value);
    }
    out
}

/// An exponential average seeded with the mean of the first `n` known values.
fn ema(x: &Series, n: usize) -> Series {
    let alpha = 2.0 / (n as f64 + 1.0);
    let mut out = vec![None; x.len()];
    let (mut seen, mut sum, mut prev) = (0usize, 0.0, None::<f64>);
    for (t, v) in x.iter().enumerate() {
        let Some(v) = *v else { continue };
        let value = match prev {
            Some(p) => (1.0 - alpha) * p + alpha * v,
            None => {
                seen += 1;
                sum += v;
                if seen < n {
                    continue;
                }
                sum / n as f64
            }
        };
        prev = Some(value);
        out[t] = Some(value);
    }
    out
}

/// The mean of the last `n` days once all of them are known.
fn window_mean(x: &Series, n: usize) -> Series {
    (0..x.len())
        .map(|t| {
            let window = x.get(t + 1 - n.min(t + 1)..=t)?;
            (t + 1 >= n)
                .then(|| window.iter().copied().collect::<Option<Vec<f64>>>())
                .flatten()
                .map(|w| w.iter().sum::<f64>() / n as f64)
        })
        .collect()
}

fn zip(a: &Series, b: &Series, f: impl Fn(f64, f64) -> f64) -> Series {
    a.iter()
        .zip(b)
        .map(|(a, b)| Some(f((*a)?, (*b)?)))
        .collect()
}

fn map(a: &Series, f: impl Fn(f64) -> f64) -> Series {
    a.iter().map(|a| a.map(&f)).collect()
}

fn column(bars: &[[f64; 4]], k: usize) -> Series {
    bars.iter().map(|b| Some(b[k])).collect()
}

/// `x(t) - x(t - 1)`; unknown on the first day.
fn change(x: &Series) -> Series {
    (0..x.len())
        .map(|t| (t > 0).then(|| Some(x[t]? - x[t - 1]?)).flatten())
        .collect()
}

fn rsi(bars: &[[f64; 4]], n: usize) -> Series {
    let d = change(&column(bars, 3));
    let up = wilder(&map(&d, |v| v.max(0.0)), n);
    let down = wilder(&map(&d, |v| (-v).max(0.0)), n);
    zip(&up, &down, |u, d| 100.0 * u / (u + d))
}

fn directional(bars: &[[f64; 4]], n: usize) -> (Series, Series, Series) {
    let (high, low) = (column(bars, 1), column(bars, 2));
    let up = change(&high);
    let down = map(&change(&low), |v| -v);
    let plus = zip(&up, &down, |u, d| if u > d && u > 0.0 { u } else { 0.0 });
    let minus = zip(&up, &down, |u, d| if d > u && d > 0.0 { d } else { 0.0 });
    let range: Series = (0..bars.len())
        .map(|t| {
            (t > 0).then(|| {
                let (h, l, pc) = (bars[t][1], bars[t][2], bars[t - 1][3]);
                (h - l).max((h - pc).abs()).max((l - pc).abs())
            })
        })
        .collect();
    let range = wilder(&range, n);
    let plus_di = zip(&wilder(&plus, n), &range, |m, r| 100.0 * m / r);
    let minus_di = zip(&wilder(&minus, n), &range, |m, r| 100.0 * m / r);
    let dx = zip(&plus_di, &minus_di, |p, m| 100.0 * (p - m).abs() / (p + m));
    (plus_di, minus_di, wilder(&dx, n))
}

fn typical(bars: &[[f64; 4]]) -> Series {
    bars.iter()
        .map(|b| Some((b[1] + b[2] + b[3]) / 3.0))
        .collect()
}

fn cci(bars: &[[f64; 4]], n: usize) -> Series {
    let tp = typical(bars);
    let mean = window_mean(&tp, n);
    (0..tp.len())
        .map(|t| {
            let m = mean[t]?;
            let deviation: f64 = tp[t + 1 - n..=t]
                .iter()
                .map(|v| (v.unwrap() - m).abs())
                .sum::<f64>()
                / n as f64;
            Some((tp[t].unwrap() - m) / (0.015 * deviation))
        })
        .collect()
}

fn wave_trend(bars: &[[f64; 4]], n1: usize, n2: usize, n3: usize) -> (Series, Series) {
    let ap = typical(bars);
    let esa = ema(&ap, n1);
    let d = ema(&zip(&ap, &esa, |a, e| (a - e).abs()), n1);
    let ci = (0..ap.len())
        .map(|t| Some((ap[t]? - esa[t]?) / (0.015 * d[t]?)))
        .collect::<Series>();
    let wt1 = ema(&ci, n2);
    let wt2 = window_mean(&wt1, n3);
    (wt1, wt2)
}

/// `1 - 6 Σd² / (n (n² - 1))` between the window's closes and their order in time (no ties).
fn rci_100(bars: &[[f64; 4]], n: usize) -> Series {
    (0..bars.len())
        .map(|t| {
            (t + 1 >= n).then(|| {
                let w: Vec<f64> = bars[t + 1 - n..=t].iter().map(|b| b[3]).collect();
                let sum: f64 = (0..n)
                    .map(|i| {
                        let price_rank = w.iter().filter(|v| **v <= w[i]).count() as f64;
                        (i as f64 + 1.0 - price_rank).powi(2)
                    })
                    .sum();
                100.0 * (1.0 - 6.0 * sum / (n as f64 * ((n * n) as f64 - 1.0)))
            })
        })
        .collect()
}

fn agree(name: &str, out: &Out, expected: &Series) {
    assert_eq!(out.values.len(), expected.len(), "{name}");
    let known = expected.iter().flatten().count();
    assert!(known > 20, "{name}: only {known} known days");
    for (t, want) in expected.iter().enumerate() {
        match (out.values[t], want) {
            (Some(got), Some(want)) => assert!(
                (got - want).abs() <= 1e-8 * want.abs().max(1.0),
                "{name} day {t}: {got} vs {want}"
            ),
            (None, None) => {}
            (got, want) => panic!("{name} day {t}: {got:?} ({:?}) vs {want:?}", out.reasons[t]),
        }
    }
}

#[test]
fn the_indicator_features_agree_with_the_textbook_definitions() {
    let bars = bars();
    let mut world = World::new("2024-01-01", "2024-09-30");
    let sessions: Vec<_> = world.sessions.iter().copied().take(DAYS).collect();
    for (day, bar) in sessions.iter().zip(&bars) {
        world.ohlc(CODE, *day, *bar, 1000.0);
    }
    world.classify(CODE, Some("0050"));
    let (_root, view) = world.open();
    let last = sessions[DAYS - 1];

    let (plus_di, minus_di, adx) = directional(&bars, 14);
    let (wt1, wt2) = wave_trend(&bars, 10, 21, 4);
    // The first day each is asked for: a window function needs its look-back before it.
    let expected: Vec<(&str, usize, Series)> = vec![
        ("rsi", 0, rsi(&bars, 14)),
        ("rci_100", 8, rci_100(&bars, 9)),
        ("cci", 19, cci(&bars, 20)),
        ("plus_di", 0, plus_di),
        ("minus_di", 0, minus_di),
        ("adx", 0, adx),
        ("wt1", 0, wt1),
        ("wt2", 3, wt2),
    ];
    let sources = features();
    assert_eq!(sources.len(), expected.len());
    for (name, from, series) in &expected {
        let source = &sources
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("{name} is not in the fixture"))
            .1;
        let out = run(&view, source, sessions[*from], last, &[ID]);
        agree(name, &out[0], &series[*from..].to_vec());
    }
}

#[test]
fn the_values_have_the_ranges_the_indicators_promise() {
    let bars = bars();
    let (plus_di, minus_di, adx) = directional(&bars, 14);
    for v in rsi(&bars, 14)
        .iter()
        .chain(&plus_di)
        .chain(&minus_di)
        .chain(&adx)
        .flatten()
    {
        assert!((0.0..=100.0).contains(v), "{v}");
    }
    for v in rci_100(&bars, 9).iter().flatten() {
        assert!((-100.0..=100.0).contains(v), "{v}");
    }
}
