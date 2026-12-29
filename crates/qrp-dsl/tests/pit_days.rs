//! No expression over market days reads a day after the one it is evaluated on (point in
//! time): for expressions made at random, the values and the reasons up to a day are the
//! same whether the Data Plane holds other rows after that day (other prices, other missing
//! days, another split) or the same, and whether the evaluation ends on that day or later.
//!
//! The expressions are made from the functions of days, the instrument's own and those
//! across instruments, nested; one the checker refuses, or whose windows reach before the
//! calendar, is not counted (the count of those evaluated is asserted). The rows are
//! synthetic. The same for a series of bars: `pit.rs`.

mod common;

use common::*;
use qrp_data::View;
use qrp_dsl::{Function, Mode, Program, Targets};

/// splitmix64: the same expressions and rows on every run.
struct Random(u64);

fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// A whole number in `low..=high`.
    fn within(&mut self, low: usize, high: usize) -> usize {
        low + (self.next() % (high - low + 1) as u64) as usize
    }

    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.within(0, of.len() - 1)]
    }
}

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];
const IDS: [&str; 5] = ["JP_1301", "JP_1302", "JP_1303", "JP_1304", "JP_1305"];
/// The sessions before the first day evaluated.
const WARMUP: usize = 80;

/// A number in 0..1 of a row: of the seed, the instrument, the session and what it is for.
fn cell(seed: u64, code: usize, t: usize, what: u64) -> f64 {
    let h = mix(mix(mix(seed) ^ code as u64) ^ (t as u64) << 8 ^ what);
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// The Data Plane whose rows are those of `seed` up to session `cut` and those of `after`
/// from the next session on: prices, volumes and turnover, days without a row, and for the
/// last instrument one price a day with a split before the cut and another after it whose
/// day and ratio are `after`'s.
fn world(seed: u64, cut: usize, after: u64) -> (tempfile::TempDir, View, Vec<qrp_data::Date>) {
    let mut w = World::new("2023-11-01", "2024-12-27");
    let sessions = w.sessions.clone();
    let later_split = cut + 3 + (mix(after) % 20) as usize;
    for (i, code) in CODES.iter().enumerate() {
        w.classify(code, Some(if i < 3 { "0050" } else { "3050" }));
        for (t, date) in sessions.iter().enumerate() {
            let seed = if t > cut { after } else { seed };
            if cell(seed, i, t, 0) < 0.04 {
                continue;
            }
            let level =
                800.0 + 300.0 * i as f64 + ((seed % 7) as f64 + t as f64 * 0.13).sin() * 60.0;
            // Whole yen: equal prices across days and instruments are where the ranks and the
            // extremes have rules of their own.
            let price = |what: u64| (level + cell(seed, i, t, what) * 40.0).round();
            let volume = (1000.0 + cell(seed, i, t, 5) * 9000.0).round();
            if i == CODES.len() - 1 {
                let factor = match t {
                    40 => 0.5,
                    t if t == later_split => [0.5, 0.2, 2.0][(after % 3) as usize],
                    _ => 1.0,
                };
                w.bar(code, *date, Some(price(1)), Some(volume), Some(factor));
            } else {
                let (open, close) = (price(1), price(2));
                let ohlc = [
                    open,
                    open.max(close) + (cell(seed, i, t, 3) * 10.0).round(),
                    open.min(close) - (cell(seed, i, t, 4) * 10.0).round(),
                    close,
                ];
                w.ohlc(code, *date, ohlc, volume);
            }
            w.turnover(code, *date, Some(price(2) * volume));
        }
    }
    let (root, view) = w.open();
    (root, view, sessions)
}

fn start(random: &mut Random) -> &'static str {
    match random.within(0, 2) {
        // Inside the days evaluated, and before the calendar.
        0 => "start=\"2024-04-01T00:00:00Z\"",
        1 => "start=\"2023-01-01T00:00:00Z\"",
        _ => "start=first",
    }
}

/// The units a field has: an expression keeps to one of them where the checker asks for
/// the same unit on both sides, and the last is the numbers without one.
const FAMILIES: [&[&str]; 5] = [
    &["c.open", "c.high", "c.low", "c.close"],
    &["c.adj_open", "c.adj_high", "c.adj_low", "c.adj_close"],
    &["c.volume"],
    &["c.turnover"],
    &["0.5", "1", "2", "c.adjustment_factor"],
];
const RATIO: usize = 4;

/// A number of one unit: a field, or a function that keeps its input's unit.
fn quantity(random: &mut Random, family: usize, depth: usize) -> String {
    if depth == 0 || random.within(0, 5) == 0 {
        return match (family, random.within(0, 3)) {
            (RATIO, 0) => format!("random({})", random.within(0, 3)),
            _ => random.pick(FAMILIES[family]).into(),
        };
    }
    let d = depth - 1;
    let window = random.within(1, 9);
    let x = quantity(random, family, d);
    if family == RATIO && random.within(0, 2) == 0 {
        // What gives a number without a unit from numbers of any.
        let other = random.within(0, 3);
        return match random.within(0, 11) {
            0 => format!(
                "({} / {})",
                quantity(random, other, d),
                quantity(random, other, d)
            ),
            1 => format!("pct_change({}, {window})", quantity(random, other, d)),
            2 => format!("pct_change({})", quantity(random, other, d)),
            3 => format!("log({x})"),
            4 => format!("sqrt({x})"),
            5 => format!(
                "{}({}, 900, 1500)",
                random.pick(&["digital_score", "linear_score"]),
                any(random, d)
            ),
            6 => format!("normal_score({}, 1200, 300)", any(random, d)),
            7 => format!(
                "rolling_corr({}, {}, {})",
                any(random, d),
                any(random, d),
                window + 2
            ),
            8 => format!(
                "rolling_corr_when({}, {}, {}, {})",
                condition(random, d),
                any(random, d),
                any(random, d),
                window + 2
            ),
            9 => format!(
                "rolling_beta({}, {}, {})",
                quantity(random, other, d),
                quantity(random, other, d),
                window + 2
            ),
            10 => format!(
                "rolling_beta_when({}, {}, {}, {})",
                condition(random, d),
                quantity(random, other, d),
                quantity(random, other, d),
                window + 2
            ),
            _ => format!("clip({x}, 0.9, 1.1)"),
        };
    }
    match random.within(0, 27) {
        0 => format!("abs({x})"),
        1 => format!("-{x}"),
        2 => format!("lag({x}, {window})"),
        3 => format!("difference({x}, {window})"),
        4 | 5 => format!(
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
            ]),
            window + 1
        ),
        6 => format!("ema({x}, {}, {})", window + 1, start(random)),
        7 => format!("wilder_mean({x}, {}, {})", window + 1, start(random)),
        8 => format!("cumulative_max({x}, {})", start(random)),
        9 => format!("cumulative_sum({x}, {})", start(random)),
        10 => match random.within(0, 2) {
            0 => format!("month_start({x})"),
            _ => format!(
                "alma({x}, {}, {}, {})",
                window + 1,
                random.pick(&["0.85", "0.5", "1", "0"]),
                random.pick(&["6", "3", "0.5"])
            ),
        },
        11 => format!(
            "value_when({}, {x}, {}, nth={})",
            condition(random, d),
            start(random),
            random.within(1, 8)
        ),
        12 | 13 => format!(
            "{}({}, {x}, {})",
            random.pick(&["min_since", "max_since", "mean_since", "value_when"]),
            condition(random, d),
            start(random)
        ),
        14 => format!(
            "{}({x}, {})",
            random.pick(&["max", "min"]),
            quantity(random, family, d)
        ),
        15 => format!(
            "if({}, {x}, {})",
            condition(random, d),
            quantity(random, family, d)
        ),
        // Across the instruments of the day.
        16 | 17 => format!("{}({x})", random.pick(&["sum", "mean"])),
        18 | 19 => format!("{}({x}, s)", random.pick(&["group_sum", "group_mean"])),
        20 => format!(
            "({x} {} {})",
            random.pick(&["*", "/"]),
            quantity(random, RATIO, d)
        ),
        21 => format!("clip({x}, 900, 1500)"),
        _ => format!(
            "({x} {} {})",
            random.pick(&["+", "-"]),
            quantity(random, family, d)
        ),
    }
}

/// A number of whatever unit: one of a family, or a count, a rank or a day's number.
fn any(random: &mut Random, depth: usize) -> String {
    let family = random.within(0, 4);
    if depth == 0 || random.within(0, 1) == 0 {
        return quantity(random, family, depth);
    }
    let d = depth - 1;
    let window = random.within(2, 10);
    let x = any(random, d);
    match random.within(0, 12) {
        0 => format!("rank({x})"),
        1 => format!("group_rank({x}, s)"),
        2 => format!("count({x})"),
        3 => format!("group_count({x}, s)"),
        4 => format!("bars_since({}, {})", condition(random, d), start(random)),
        5 => format!("rolling_rank({x}, {window})"),
        6 => format!("rci({x}, {window})"),
        7 => format!("rolling_zscore({x}, {window})"),
        8 => format!("sign({x})"),
        9 => random
            .pick(&["weekday()", "week_index()", "month_index()"])
            .into(),
        10 => format!("lag({x}, {window})"),
        _ => format!(
            "({} {} {})",
            quantity(random, family, d),
            random.pick(&["*", "/"]),
            quantity(random, random.0 as usize % 5, d)
        ),
    }
}

fn condition(random: &mut Random, depth: usize) -> String {
    let family = random.within(0, 4);
    let compare = ["<", ">", "<=", ">=", "==", "!="][random.within(0, 5)];
    if depth == 0 {
        return format!(
            "({} {compare} {})",
            quantity(random, family, 0),
            quantity(random, family, 0)
        );
    }
    let d = depth - 1;
    let x = any(random, d);
    match random.within(0, 10) {
        0 => format!("({} & {})", condition(random, d), condition(random, d)),
        1 => format!("({} | {})", condition(random, d), condition(random, d)),
        2 => format!("between({x}, 900, 1500)"),
        3 => format!("is_known({x})"),
        4 => format!("is_finite({x})"),
        5 => format!("top_n({x}, {})", random.within(1, 3)),
        6 => format!("group_top_n({x}, s, {})", random.within(1, 2)),
        7 | 8 => format!("({x} {compare} {})", random.pick(&["0", "1", "1000", "3"])),
        _ => format!(
            "({} {compare} {})",
            quantity(random, family, d),
            quantity(random, family, d)
        ),
    }
}

/// The lanes with the days after the first `days` left out.
fn first(mut outs: Vec<Out>, days: usize) -> Vec<Out> {
    for out in &mut outs {
        out.values.truncate(days);
        out.reasons.truncate(days);
    }
    outs
}

#[test]
fn no_expression_reads_a_day_after_its_own() {
    const EXPRESSIONS: usize = 700;
    let mut random = Random(0xda15);
    // The output is the instruments': a number is given to each (times 1, where the
    // instrument has a price), a condition is met with one of the instrument's.
    let sources: Vec<String> = (0..EXPRESSIONS)
        .map(|_| {
            let depth = random.within(1, 3);
            if random.within(0, 2) == 0 {
                format!("{} & c.close == c.close", condition(&mut random, depth))
            } else {
                format!("{} * (c.close / c.close)", any(&mut random, depth))
            }
        })
        .collect();
    let programs: Vec<(&String, Program)> = sources
        .iter()
        .filter_map(|s| {
            let sector = if s.contains(", s)") || s.contains(", s,") {
                "input s: sector33\n"
            } else {
                ""
            };
            let source = format!("input primary c: equity_bar\n{sector}{s}");
            Some((s, Program::compile(&source, Mode::Feature, &[]).ok()?))
        })
        .collect();
    let mut functions = std::collections::BTreeSet::new();
    let (mut evaluated, mut known) = (0usize, 0usize);
    // The rows of one seed everywhere, and the same with other rows after a cut.
    const SEED: u64 = 11;
    let (_whole_root, whole, sessions) = world(SEED, usize::MAX - 30, SEED);
    let targets = || Targets::Instruments(IDS.iter().map(|s| (*s).to_owned()).collect());
    for (cut, after) in [(130, 12), (200, 13), (WARMUP + 1, 14)] {
        let (_root, other, _) = world(SEED, cut, after);
        let (from, to) = (sessions[WARMUP], sessions[cut]);
        let days = cut - WARMUP + 1;
        for (source, program) in &programs {
            // Windows that reach before the calendar are refused, the same in both.
            let Ok(expected) = run_with(&whole, program, from, to, targets()) else {
                assert!(
                    run_with(&other, program, from, to, targets()).is_err(),
                    "{source}"
                );
                continue;
            };
            evaluated += 1;
            known += usize::from(
                expected
                    .iter()
                    .any(|out| out.values.iter().any(Option::is_some)),
            );
            let mut name = String::new();
            for c in source.chars() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    name.push(c);
                    continue;
                }
                if c == '('
                    && let Some(function) = Function::from_name(&name)
                {
                    functions.insert(function.name());
                }
                name.clear();
            }
            assert!(expected.iter().all(|out| out.values.len() == days));
            let changed = run_with(&other, program, from, to, targets()).unwrap();
            assert_eq!(
                changed, expected,
                "`{source}` up to session {cut} with other rows after it"
            );
            // Ending the evaluation later gives the same days.
            let last = sessions[sessions.len() - 1];
            let longer = run_with(&whole, program, from, last, targets()).unwrap();
            assert_eq!(
                first(longer, days),
                first(expected, days),
                "`{source}` up to session {cut} of an evaluation to the last day"
            );
        }
    }
    // Most of what is made is evaluated, most of that has known values, and every function
    // of days is in an expression (the swing and nearest-shape functions are of a series of bars).
    assert!(evaluated * 2 > 3 * EXPRESSIONS, "{evaluated} evaluated");
    assert!(
        known * 2 > evaluated,
        "{known} of {evaluated} with a known value"
    );
    let missing: Vec<&str> = Function::ALL
        .into_iter()
        .filter(|f| !f.is_of_bars())
        .map(Function::name)
        .filter(|name| !functions.contains(name))
        .collect();
    assert!(missing.is_empty(), "never made: {missing:?}");
}
