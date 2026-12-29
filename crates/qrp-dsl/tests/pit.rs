//! No expression over bars reads a bar that had not ended (point in time): for expressions
//! and bars made at random, the value and the reason at a bar are the same, bit for bit,
//! when the bars after it are cut off and when they are replaced by other numbers. The
//! longer frames are made of the primary's bars each time, so a bar of a longer frame that
//! is still being made is one of the things that change.
//!
//! The expressions are made from every function a series of bars can answer, nested, over
//! every field; one the checker refuses is not counted (the count of those it accepts is
//! asserted). The numbers are synthetic.

use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{BarColumn, BarProgram, FrameBars, JpDays, evaluate_frames};

/// splitmix64: the same expressions and bars on every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A whole number in `low..=high`.
    fn within(&mut self, low: usize, high: usize) -> usize {
        low + (self.next() % (high - low + 1) as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.within(0, of.len() - 1)]
    }
}

const PRIMARY: FxFrame = FxFrame::M15;
const UPPER: [FxFrame; 2] = [FxFrame::H1, FxFrame::H4];
const INPUTS: &str =
    "input primary m: fx_bar\ninput h1: fx_bar\ninput h4: fx_bar\ninput eurusd: fx_bar\n";
const ALIASES: [&str; 5] = ["m", "m", "h1", "h4", "eurusd"];
const PRICES: [&str; 13] = [
    "open",
    "high",
    "low",
    "close",
    "bid_open",
    "bid_high",
    "bid_low",
    "bid_close",
    "ask_open",
    "ask_high",
    "ask_low",
    "ask_close",
    "spread",
];
const INTS: [&str; 8] = [
    "minutes",
    "weekday",
    "hour",
    "minute_of_day",
    "london_hour",
    "london_minute_of_day",
    "new_york_hour",
    "new_york_minute_of_day",
];
const FLAGS: [&str; 4] = ["gotobi", "month_end", "jp_business_day", "is_new"];
/// The first bar is 2024-02-29 15:00 UTC (the month turns inside the series, in Japan's
/// time and in UTC).
const FIRST_MINUTE: i64 = 19_782 * 1440 + 15 * 60;

/// The four prices of one side of a bar around `level`, in order: open, high, low, close.
fn prices(random: &mut Random, level: f64) -> [f64; 4] {
    let (open, close) = (level + random.unit() - 0.5, level + random.unit() - 0.5);
    let (up, down) = (random.unit() * 0.3, random.unit() * 0.3);
    // Every fourth bar or so repeats a level exactly: equal highs and lows are where the
    // swing points and the ranks have rules of their own.
    let whole = random.within(0, 3) == 0;
    let round = |v: f64| {
        if whole {
            v.round()
        } else {
            (v * 1000.0).round() / 1000.0
        }
    };
    let (open, close) = (round(open), round(close));
    [
        open,
        round(open.max(close) + up),
        round(open.min(close) - down),
        close,
    ]
}

/// `n` bars of the primary frame: a wandering level, a spread, bars that are missing (single
/// ones and a run like a weekend) and bars made of fewer minutes.
fn primary(random: &mut Random, n: usize) -> FxBars {
    let mut bars = FxBars::default();
    let (mut minute, mut level) = (FIRST_MINUTE, 150.0);
    for _ in 0..n {
        minute += PRIMARY.minutes()
            * match random.within(0, 39) {
                0 => random.within(2, 5) as i64,
                1 => random.within(40, 200) as i64,
                _ => 1,
            };
        level += (random.unit() - 0.5) * 0.8;
        bars.open_times.push(minute * FX_MINUTE_MICROS);
        let bid = prices(random, level);
        let spread = (random.unit() * 20.0).round() / 1000.0;
        for (v, price) in bid.into_iter().enumerate() {
            bars.bid[v].push(price);
            bars.ask[v].push(price + spread);
        }
        bars.minutes.push(if random.within(0, 9) == 0 {
            random.within(1, 14) as u32
        } else {
            15
        });
    }
    bars
}

/// The first `len` bars.
fn cut(bars: &FxBars, len: usize) -> FxBars {
    let side = |of: &[Vec<f64>; 4]| [0, 1, 2, 3].map(|v| of[v][..len].to_vec());
    FxBars {
        open_times: bars.open_times[..len].to_vec(),
        bid: side(&bars.bid),
        ask: side(&bars.ask),
        minutes: bars.minutes[..len].to_vec(),
    }
}

/// The bars with other numbers from bar `len` on (the times stay).
fn replaced(random: &mut Random, bars: &FxBars, len: usize) -> FxBars {
    let mut other = bars.clone();
    for t in len..bars.len() {
        let level = 140.0 + random.unit() * 20.0;
        let bid = prices(random, level);
        let spread = (random.unit() * 20.0).round() / 1000.0;
        for (v, price) in bid.into_iter().enumerate() {
            other.bid[v][t] = price;
            other.ask[v][t] = price + spread;
        }
        other.minutes[t] = random.within(1, 15) as u32;
    }
    other
}

/// The bars of a longer frame made of the primary's: a bar begins on the frame's edge and
/// holds the bars inside it, the last one too when the series ends inside it.
fn longer(bars: &FxBars, frame: FxFrame) -> FxBars {
    let mut out = FxBars::default();
    for t in 0..bars.len() {
        let edge = frame.bar_of(bars.open_times[t], 0);
        if out.open_times.last() != Some(&edge) {
            out.open_times.push(edge);
            for v in 0..4 {
                out.bid[v].push(bars.bid[v][t]);
                out.ask[v].push(bars.ask[v][t]);
            }
            out.minutes.push(0);
        }
        let last = out.len() - 1;
        for (of, from) in [(&mut out.bid, &bars.bid), (&mut out.ask, &bars.ask)] {
            of[1][last] = of[1][last].max(from[1][t]);
            of[2][last] = of[2][last].min(from[2][t]);
            of[3][last] = from[3][t];
        }
        out.minutes[last] += bars.minutes[t];
    }
    out
}

/// How many bars of `pair` (another pair's, in the primary's frame) have ended by the end of
/// the primary's bar `len - 1`: those that begin no later than it.
fn ended(pair: &FxBars, bars: &FxBars, len: usize) -> usize {
    pair.open_times
        .partition_point(|t| *t <= bars.open_times[len - 1])
}

fn evaluate(programs: &[&BarProgram], bars: &FxBars, pair: &FxBars) -> Vec<BarColumn> {
    let upper = UPPER.map(|frame| longer(bars, frame));
    // The calendar is known ahead: every other day of the series' days is a business day.
    let calendar = JpDays::new((19_780..19_800).map(|day| (day, day % 2 == 0)).collect());
    evaluate_frames(
        programs,
        FrameBars {
            pair: None,
            frame: PRIMARY,
            bars: bars.as_ref(),
        },
        &[
            FrameBars {
                pair: None,
                frame: UPPER[0],
                bars: upper[0].as_ref(),
            },
            FrameBars {
                pair: None,
                frame: UPPER[1],
                bars: upper[1].as_ref(),
            },
            FrameBars {
                pair: Some("EUR_USD"),
                frame: PRIMARY,
                bars: pair.as_ref(),
            },
        ],
        &calendar,
    )
    .unwrap()
}

fn start(random: &mut Random) -> String {
    match random.within(0, 3) {
        // Inside the series, before it, and after most of it.
        0 => "start=\"2024-03-01T06:00:00+00:00\"".into(),
        1 => "start=\"2024-02-01T00:00:00+00:00\"".into(),
        _ => "start=first".into(),
    }
}

/// A number: a field, a constant, or a function of numbers and conditions.
fn number(random: &mut Random, depth: usize) -> String {
    let alias = random.pick(&ALIASES);
    if depth == 0 || random.within(0, 5) == 0 {
        return match random.within(0, 9) {
            0 => format!("{alias}.{}", random.pick(&INTS)),
            1 => ["0", "1", "2", "0.5", "150"][random.within(0, 4)].into(),
            2 => random
                .pick(&["weekday()", "week_index()", "month_index()"])
                .into(),
            _ => format!("{alias}.{}", random.pick(&PRICES)),
        };
    }
    let d = depth - 1;
    let window = random.within(1, 24);
    let (x, y) = (number(random, d), number(random, d));
    match random.within(0, 42) {
        0 => format!("abs({x})"),
        1 => format!("sign({x})"),
        2 => format!("log({x})"),
        3 => format!("sqrt({x})"),
        4 => format!("clip({x}, 149, 151)"),
        5 => format!("max({x}, {y})"),
        6 => format!("min({x}, {y})"),
        7 => format!("if({}, {x}, {y})", condition(random, d)),
        8 => format!("digital_score({x}, 149, 151)"),
        9 => format!("linear_score({x}, 149, 151)"),
        10 => format!("normal_score({x}, 150, 2)"),
        11 => format!("lag({x}, {window})"),
        12 => format!("difference({x}, {window})"),
        13 => format!("pct_change({x})"),
        14 => format!(
            "{}({x}, {})",
            random.pick(&[
                "rolling_mean",
                "wma",
                "rolling_sum",
                "rolling_min",
                "rolling_max",
                "rolling_median",
                "rolling_std",
                "rolling_mean_abs_dev",
                "rolling_zscore",
                "rolling_rank",
                "rci",
            ]),
            window + 1
        ),
        15 => format!("rolling_corr({x}, {y}, {})", window + 2),
        16 => format!("rolling_beta({x}, {y}, {})", window + 2),
        17 => format!(
            "rolling_corr_when({}, {x}, {y}, {})",
            condition(random, d),
            window + 2
        ),
        18 => format!(
            "rolling_beta_when({}, {x}, {y}, {})",
            condition(random, d),
            window + 2
        ),
        19 => format!("ema({x}, {}, {})", window + 1, start(random)),
        20 => format!("wilder_mean({x}, {}, {})", window + 1, start(random)),
        21 => format!("cumulative_max({x}, {})", start(random)),
        22 => format!("cumulative_sum({x}, {})", start(random)),
        23 => format!("bars_since({}, {})", condition(random, d), start(random)),
        24 => format!(
            "value_when({}, {x}, {}, nth={})",
            condition(random, d),
            start(random),
            random.within(1, 8)
        ),
        25 => format!(
            "{}({}, {x}, {})",
            random.pick(&["min_since", "max_since", "mean_since", "value_when"]),
            condition(random, d),
            start(random)
        ),
        26 => match random.within(0, 2) {
            0 => format!("month_start({x})"),
            // The weights of a window, written out: where they peak and how narrowly.
            _ => format!(
                "alma({x}, {}, {}, {})",
                window + 1,
                random.pick(&["0.85", "0.5", "1", "0"]),
                random.pick(&["6", "3", "0.5"])
            ),
        },
        27..=31 => {
            // The swing points of a frame's highs and lows, and of other numbers.
            let (high, low) = match random.within(0, 2) {
                0 => (x, y),
                _ => (format!("{alias}.high"), format!("{alias}.low")),
            };
            let k = random.within(1, 6);
            match random.within(0, 6) {
                0 => format!("swing_price({high}, {low}, {k}, {})", random.within(1, 8)),
                1 => format!("swing_side({high}, {low}, {k}, {})", random.within(1, 8)),
                2 => format!("swing_bars({high}, {low}, {k})"),
                3 => format!("swing_event({high}, {low}, {k})"),
                4 => format!("swing_open({high}, {low}, {k})"),
                // The line that follows two bands of a close.
                5 => format!("supertrend_line({high}, {low}, {alias}.close)"),
                _ => format!("supertrend_side({high}, {low}, {alias}.close)"),
            }
        }
        41 | 42 => {
            // The nearest shapes of the past, and what another series did after them.
            let (m, step, h) = (
                random.within(2, 4),
                random.within(1, 3),
                random.within(1, 5),
            );
            format!(
                "{}({x}, {y}, {m}, {step}, {h}, {}, {}, {})",
                random.pick(&["knn_embed", "knn_count", "knn_distance"]),
                random.within(1, 4),
                random.within(10, 60),
                random.within(0, 6)
            )
        }
        32 => format!("-{x}"),
        _ => format!("({x} {} {y})", random.pick(&["+", "-", "*", "/"])),
    }
}

fn condition(random: &mut Random, depth: usize) -> String {
    let alias = random.pick(&ALIASES);
    if depth == 0 {
        return match random.within(0, 2) {
            0 => format!("{alias}.{}", random.pick(&FLAGS)),
            _ => format!(
                "{alias}.{} {} {alias}.{}",
                random.pick(&PRICES),
                random.pick(&["<", ">", "<=", ">="]),
                random.pick(&PRICES)
            ),
        };
    }
    let d = depth - 1;
    let (x, y) = (number(random, d), number(random, d));
    match random.within(0, 8) {
        0 => format!("({} & {})", condition(random, d), condition(random, d)),
        1 => format!("({} | {})", condition(random, d), condition(random, d)),
        2 => format!("between({x}, 149, 151)"),
        3 => format!("is_known({x})"),
        4 => format!("is_finite({x})"),
        5 => format!("{alias}.{}", random.pick(&FLAGS)),
        _ => format!(
            "({x} {} {y})",
            random.pick(&["<", ">", "<=", ">=", "==", "!="])
        ),
    }
}

/// The first place where the two columns differ in their first `len` bars: a NaN is a NaN,
/// any other value is compared bit for bit, and the reasons are compared.
fn differs(whole: &BarColumn, other: &BarColumn, len: usize) -> Option<usize> {
    (0..len).find(|&t| {
        let (a, b) = (whole.values[t], other.values[t]);
        !((a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits())
            || whole.reasons[t] != other.reasons[t]
    })
}

#[test]
fn no_expression_reads_a_bar_that_has_not_ended() {
    const BARS: usize = 260;
    const SERIES: usize = 6;
    const PER_SERIES: usize = 500;
    const CUTS: usize = 6;
    let mut random = Random(0x5eed);
    let (mut accepted, mut known, mut functions) =
        (0usize, 0usize, std::collections::BTreeSet::new());
    for _ in 0..SERIES {
        let bars = primary(&mut random, BARS);
        // Another pair's bars: its own times (bars missing elsewhere) and numbers.
        let pair = primary(&mut random, BARS);
        let sources: Vec<String> = (0..PER_SERIES)
            .map(|_| {
                let depth = random.within(1, 4);
                if random.within(0, 2) == 0 {
                    condition(&mut random, depth)
                } else {
                    number(&mut random, depth)
                }
            })
            .collect();
        let compiled: Vec<(&String, BarProgram)> = sources
            .iter()
            .filter_map(|s| Some((s, BarProgram::compile(&format!("{INPUTS}{s}"), &[]).ok()?)))
            .collect();
        accepted += compiled.len();
        for (source, _) in &compiled {
            // The names called: an identifier before a `(`.
            let mut name = String::new();
            for c in source.chars() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    name.push(c);
                    continue;
                }
                if c == '('
                    && let Some(function) = qrp_dsl::Function::from_name(&name)
                {
                    functions.insert(function.name());
                }
                name.clear();
            }
        }
        let programs: Vec<&BarProgram> = compiled.iter().map(|(_, p)| p).collect();
        let whole = evaluate(&programs, &bars, &pair);
        known += whole
            .iter()
            .filter(|c| c.reasons.iter().any(Option::is_none))
            .count();
        // The series' last bars, bars at random, and the first bars.
        let mut cuts: Vec<usize> = (0..CUTS).map(|_| random.within(1, BARS - 1)).collect();
        cuts.extend([1, 2, BARS - 1]);
        for len in cuts {
            let done = ended(&pair, &bars, len);
            let short = evaluate(&programs, &cut(&bars, len), &cut(&pair, done));
            let other = evaluate(
                &programs,
                &replaced(&mut random, &bars, len),
                &replaced(&mut random, &pair, done),
            );
            for (i, (source, _)) in compiled.iter().enumerate() {
                assert_eq!(short[i].values.len(), len, "{source}");
                for (what, column) in [("cut off", &short[i]), ("replaced", &other[i])] {
                    if let Some(t) = differs(&whole[i], column, len) {
                        panic!(
                            "`{source}` at bar {t} with the bars from {len} on {what}: {:?} {:?}, \
                             over the whole series {:?} {:?}",
                            column.values[t],
                            column.reasons[t],
                            whole[i].values[t],
                            whole[i].reasons[t]
                        );
                    }
                }
            }
        }
    }
    // Most of what is made is an expression, most expressions have known values, and every
    // function a series of bars can answer is in one of them.
    assert!(accepted * 2 > SERIES * PER_SERIES, "{accepted} accepted");
    assert!(
        known * 2 > accepted,
        "{known} of {accepted} with a known value"
    );
    let missing: Vec<&str> = qrp_dsl::Function::ALL
        .into_iter()
        .filter(|f| !f.is_cross_sectional() && *f != qrp_dsl::Function::Random)
        .map(qrp_dsl::Function::name)
        .filter(|name| !functions.contains(name))
        .collect();
    assert!(missing.is_empty(), "never made: {missing:?}");
}
