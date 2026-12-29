//! The decisions and the trades of a moving-average cross worked out with integers only (every
//! price is a count of the pair's least step, a window's sum an `i64`, a comparison of two
//! means the cross product of the sums, a return the ratio of two counts), set against what
//! `fx_search` and `fx_trial` give with their `f64` (旧番号 1384, the first step of the experiment
//! with exact values as the reference).
//!
//! What it says, and does not say:
//! - A bar where the two means are the same number (exact tie: a plateau of equal prices, a
//!   periodic pattern) is where the exact comparison is `neither greater nor less`. The means
//!   of prices that are decimals are the `f64` nearest to the exact mean (旧番号 1384), so a tie is
//!   `==` in the `f64` comparison too: for a cross of two means no bar is decided by rounding
//!   and the trades are the exact ones. (Before 旧番号 1384 the `f64` said `>` or `<` on some of them.)
//!   A band (`fast - slow > T`) can still be decided by rounding at a tie, and is counted.
//! - Where the means are not the same number, the `f64` and the exact comparison must agree
//!   (failure, always), and the means must be the nearest `f64` to the exact ones.
//! - The trades are those of the exact state machine (decide at the close, fill at the next
//!   open, a close and the opposite entry of one bar are one fill): the count, the bars, the
//!   prices, the sides must be the same. When they differ, the first bar that differs is told
//!   with whether it or the bar before was a tie.
//!
//! Lines `EXACT|…` go to the output (`--nocapture`). Synthetic bars only.

use std::collections::HashMap;

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::{fx_search, fx_trial};
use serde_json::{Value, json};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as u64) as i64
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Walk,
    /// Runs of one price; the spread changes from bar to bar, so the middle does too.
    Plateau,
    /// Runs of one price with the spread of every bar the same: a window in a run is made
    /// of one value, bit for bit.
    Flat,
    Periodic,
}

#[derive(Clone, Copy)]
struct Pair {
    name: &'static str,
    asset: &'static str,
    /// Counts of the least step in one unit of price.
    per_unit: i64,
    start: i64,
}

const USD_JPY: Pair = Pair {
    name: "USD_JPY",
    asset: "gmo.fx.usdjpy.m1",
    per_unit: 1000,
    start: 150_000,
};
const EUR_USD: Pair = Pair {
    name: "EUR_USD",
    asset: "gmo.fx.eurusd.m1",
    per_unit: 100_000,
    start: 110_000,
};

/// Every bar's counts: `[bid open, ask open, bid close, ask close]`.
struct World {
    pair: Pair,
    counts: Vec<[i64; 4]>,
    /// The minute of each bar (since 1970-01-01 UTC): the bars of a world with gaps are not
    /// one a minute.
    minutes: Vec<i64>,
}

fn first() -> i64 {
    (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS
}

fn make(kind: Kind, pair: Pair, bars: usize, seed: u64) -> World {
    let mut rng = Rng(seed);
    let mut level = pair.start;
    let mut counts = Vec::with_capacity(bars);
    let period: Vec<i64> = (0..20).map(|_| rng.range(-6, 6)).collect();
    let mut hold = 0usize;
    for m in 0..bars {
        let open = level;
        let close = match kind {
            Kind::Walk => open + rng.range(-5, 5),
            Kind::Plateau | Kind::Flat => {
                if hold > 0 {
                    hold -= 1;
                    open
                } else {
                    if rng.below(3) == 0 {
                        hold = rng.below(60) as usize;
                    }
                    open + rng.range(-3, 3)
                }
            }
            // The close is the pattern's value: a mean of a window of the pattern is the
            // pattern's mean at some phases, exactly.
            Kind::Periodic => pair.start + period[m % 20],
        };
        let spread = if matches!(kind, Kind::Periodic | Kind::Flat) {
            2
        } else {
            rng.range(1, 4)
        };
        counts.push([open, open + spread, close, close + spread]);
        level = close;
    }
    let base = first() / FX_MINUTE_MICROS;
    let minutes = (0..counts.len() as i64).map(|m| base + m).collect();
    World {
        pair,
        counts,
        minutes,
    }
}

fn price(count: i64, pair: Pair) -> f64 {
    count as f64 / pair.per_unit as f64
}

fn bars_of(world: &World) -> Vec<FxBar> {
    world
        .counts
        .iter()
        .enumerate()
        .map(|(m, c)| {
            let (bo, ao, bc, ac) = (
                price(c[0], world.pair),
                price(c[1], world.pair),
                price(c[2], world.pair),
                price(c[3], world.pair),
            );
            let (high_b, low_b) = (bo.max(bc), bo.min(bc));
            FxBar {
                open_time: world.minutes[m] * FX_MINUTE_MICROS,
                bid: [bo, high_b, low_b, bc],
                ask: [ao, high_b + (ao - bo), low_b + (ao - bo), ac],
            }
        })
        .collect()
}

fn stored(world: &World) -> (tempfile::TempDir, View) {
    stored_bars(world.pair, &bars_of(world))
}

fn stored_bars(pair: Pair, bars: &[FxBar]) -> (tempfile::TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars(pair.name, bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// The time of bar `m` as the results write it (Japan time).
fn jst(m: usize) -> String {
    let minute = first() / FX_MINUTE_MICROS + m as i64 + 9 * 60;
    let day = Date(minute.div_euclid(1440) as i32);
    let of_day = minute.rem_euclid(1440);
    format!("{day}T{:02}:{:02}+09:00", of_day / 60, of_day % 60)
}

/// The middle of every bar's close: the `f64` nearest to the mean of the two decimals (their
/// counts over twice the count of a unit; one division, as the engine's middle of decimals is).
fn middles(world: &World) -> Vec<f64> {
    world
        .counts
        .iter()
        .map(|c| (c[2] + c[3]) as f64 / (2.0 * world.pair.per_unit as f64))
        .collect()
}

/// Whether the `length` middles ending at `t` are one value, bit for bit.
fn one_value(middle: &[f64], t: usize, length: usize) -> bool {
    t + 1 >= length
        && middle[t + 1 - length..=t]
            .iter()
            .all(|v| v.to_bits() == middle[t].to_bits())
}

/// The sums of the closes' middle (BID + ASK counts, twice the middle) of the windows ending
/// at each bar: `None` before the window is whole.
fn sums(world: &World, length: usize) -> Vec<Option<i64>> {
    let mid: Vec<i64> = world.counts.iter().map(|c| c[2] + c[3]).collect();
    (0..mid.len())
        .map(|t| (t + 1 >= length).then(|| mid[t + 1 - length..=t].iter().sum()))
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum Rule {
    /// `fast > slow & lag(fast, 1) <= lag(slow, 1)` in, `fast < slow` out, and the other way.
    Cross,
    /// `fast - slow > T` in (a count of steps), `fast - slow < 0` out, and the other way.
    Band(i64),
}

#[derive(Clone, Copy)]
struct Means {
    fast: usize,
    slow: usize,
}

/// The sign of `fast - slow - threshold` (counts of the step) of each bar, exactly: the
/// numerator is `Sf * Ls - Ss * Lf` against `2 * T * Lf * Ls` (the sums are twice the middle).
fn exact_signs(world: &World, means: Means, threshold: i64) -> Vec<Option<i32>> {
    let (sf, ss) = (sums(world, means.fast), sums(world, means.slow));
    let (lf, ls) = (means.fast as i128, means.slow as i128);
    (0..sf.len())
        .map(|t| match (sf[t], ss[t]) {
            (Some(f), Some(s)) => {
                let diff = f as i128 * ls - s as i128 * lf - 2 * threshold as i128 * lf * ls;
                Some(diff.signum() as i32)
            }
            _ => None,
        })
        .collect()
}

#[derive(Debug, PartialEq, Clone)]
struct ExactTrade {
    long: bool,
    entry: usize,
    exit: usize,
    entry_count: i64,
    exit_count: i64,
}

/// The trades of the rule, decided at a bar's close and filled at the next bar's open (a
/// buy at the ASK, a sell at the BID), with every comparison exact.
fn exact_trades(world: &World, means: Means, rule: Rule) -> Vec<ExactTrade> {
    let n = world.counts.len();
    let threshold = match rule {
        Rule::Cross => 0,
        Rule::Band(t) => t,
    };
    let up = exact_signs(world, means, threshold);
    let down = exact_signs(world, means, -threshold);
    let zero = exact_signs(world, means, 0);
    // `fast - slow < -T` is the sign of `fast - slow + T`.
    let mut trades = Vec::new();
    let mut open: Option<(bool, usize, i64)> = None;
    for t in 0..n.saturating_sub(1) {
        let (long_in, short_in, long_out, short_out) = match rule {
            Rule::Cross => {
                let now = zero[t];
                let before = if t > 0 { zero[t - 1] } else { None };
                (
                    now == Some(1) && matches!(before, Some(s) if s <= 0),
                    now == Some(-1) && matches!(before, Some(s) if s >= 0),
                    now == Some(-1),
                    now == Some(1),
                )
            }
            Rule::Band(_) => (
                up[t] == Some(1),
                down[t] == Some(-1),
                zero[t] == Some(-1),
                zero[t] == Some(1),
            ),
        };
        let fill_bid = world.counts[t + 1][0];
        let fill_ask = world.counts[t + 1][1];
        if let Some((long, entry, entry_count)) = open {
            let out = if long { long_out } else { short_out };
            if out {
                let exit_count = if long { fill_bid } else { fill_ask };
                trades.push(ExactTrade {
                    long,
                    entry,
                    exit: t + 1,
                    entry_count,
                    exit_count,
                });
                open = None;
            }
        }
        if open.is_none() {
            if long_in {
                open = Some((true, t + 1, fill_ask));
            } else if short_in {
                open = Some((false, t + 1, fill_bid));
            }
        }
    }
    trades
}

fn rule_json(means: Means, rule: Rule, world: &World) -> Value {
    let pair = world.pair;
    let text = |minute: i64| {
        let minute = minute + 9 * 60;
        let day = Date(minute.div_euclid(1440) as i32);
        let of_day = minute.rem_euclid(1440);
        format!("{day}T{:02}:{:02}", of_day / 60, of_day % 60)
    };
    let (from, to) = (
        text(world.minutes[0]),
        text(world.minutes[world.minutes.len() - 1] + 1),
    );
    let (f, s) = (means.fast, means.slow);
    let base = json!({
        "kind": "fx_trial", "asset": pair.asset, "frame": "m1",
        "from": from, "to": to,
        "let": {
            "fast": format!("rolling_mean(m.close, {f})"),
            "slow": format!("rolling_mean(m.close, {s})"),
        },
        "slippage_bps": 0, "limit": 5000,
    });
    let mut query = base;
    match rule {
        Rule::Cross => {
            query["long"] = json!({"entry": "fast > slow & lag(fast, 1) <= lag(slow, 1)", "exit": "fast < slow"});
            query["short"] = json!({"entry": "fast < slow & lag(fast, 1) >= lag(slow, 1)", "exit": "fast > slow"});
        }
        Rule::Band(t) => {
            let band = format!("{}", t as f64 / pair.per_unit as f64);
            query["long"] =
                json!({"entry": format!("fast - slow > {band}"), "exit": "fast - slow < 0"});
            query["short"] =
                json!({"entry": format!("fast - slow < -{band}"), "exit": "fast - slow > 0"});
        }
    }
    query
}

fn index_of_time(bars: usize) -> HashMap<String, usize> {
    (0..bars).map(|m| (jst(m), m)).collect()
}

#[derive(Default, Debug)]
struct Tally {
    bars: u64,
    ties: u64,
    cpu_greater_on_tie: u64,
    cpu_less_on_tie: u64,
    cpu_equal_on_tie: u64,
    /// The ties of which the slow window (the fast one is inside it) is one value, bit for
    /// bit, and what the `f64` said there.
    ties_one_value: u64,
    one_value_not_equal: u64,
    /// The ties of two means that are the same number made of different values.
    ties_different_values: u64,
    different_values_not_equal: u64,
    first_diff_one_value: u64,
    first_diff_different_values: u64,
    not_tie_mismatch: u64,
    /// Means that are not the `f64` nearest to the exact mean of the decimals, bit for bit.
    mean_not_the_decimal_mean: u64,
    mean_ulps_max: f64,
    trades_cpu: u64,
    trades_exact: u64,
    trades_mismatch: u64,
    first_mismatch_on_tie: u64,
    first_mismatch_not_tie: u64,
    worlds: u64,
    worlds_mismatch: u64,
    /// Worlds where the calls (what the signals of a binding write) are not the entries and
    /// exits of the trial's trades.
    calls_differ: u64,
    return_diff_max: f64,
}

fn relative(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs().max(f64::MIN_POSITIVE)
}

/// What `fx_search` gives of the two means and what the exact comparison says of them.
fn compare_means(world: &World, view: &View, means: Means, tally: &mut Tally) {
    let query = json!({
        "kind": "fx_search", "asset": world.pair.asset, "frame": "m1",
        "from": "2024-02-29T06:00", "to": "2024-03-30T06:00",
        "let": {
            "fast": format!("rolling_mean(m.close, {})", means.fast),
            "slow": format!("rolling_mean(m.close, {})", means.slow),
        },
        "limit": 5000,
    });
    let result = fx_search::run(view, &fx_search::compile(&query).unwrap()).unwrap();
    let columns = result["columns"].as_array().unwrap();
    let col = |name: &str| columns.iter().position(|c| c == name).unwrap();
    let (ct, cf, cs) = (col("t"), col("fast"), col("slow"));
    let at = index_of_time(world.counts.len());
    let (sf, ss) = (sums(world, means.fast), sums(world, means.slow));
    let signs = exact_signs(world, means, 0);
    let middle = middles(world);
    for row in result["rows"].as_array().unwrap() {
        let m = at[row[ct].as_str().unwrap()];
        let (Some(fast), Some(slow)) = (row[cf].as_f64(), row[cs].as_f64()) else {
            assert!(signs[m].is_none(), "a mean the search left out at {m}");
            continue;
        };
        let sign = signs[m].expect("the exact one has the means too");
        // The decimal mean: the sum of the counts over the window's length and the count of a
        // unit, one division (the `f64` nearest to the exact mean of the prices).
        let exact_fast =
            sf[m].unwrap() as f64 / (2.0 * means.fast as f64 * world.pair.per_unit as f64);
        let exact_slow =
            ss[m].unwrap() as f64 / (2.0 * means.slow as f64 * world.pair.per_unit as f64);
        if exact_fast.to_bits() != fast.to_bits() || exact_slow.to_bits() != slow.to_bits() {
            tally.mean_not_the_decimal_mean += 1;
        }
        tally.mean_ulps_max = tally
            .mean_ulps_max
            .max(relative(fast, exact_fast) / f64::EPSILON)
            .max(relative(slow, exact_slow) / f64::EPSILON);
        tally.bars += 1;
        let cpu = if fast > slow {
            1
        } else if fast < slow {
            -1
        } else {
            0
        };
        if sign == 0 {
            tally.ties += 1;
            if one_value(&middle, m, means.slow.max(means.fast)) {
                tally.ties_one_value += 1;
                if cpu != 0 {
                    tally.one_value_not_equal += 1;
                }
            } else {
                tally.ties_different_values += 1;
                if cpu != 0 {
                    tally.different_values_not_equal += 1;
                }
            }
            match cpu {
                1 => tally.cpu_greater_on_tie += 1,
                -1 => tally.cpu_less_on_tie += 1,
                _ => tally.cpu_equal_on_tie += 1,
            }
        } else if cpu != sign {
            tally.not_tie_mismatch += 1;
        }
    }
}

fn compare_trades(world: &World, view: &View, means: Means, rule: Rule, tally: &mut Tally) {
    let exact = exact_trades(world, means, rule);
    let result = fx_trial::run(
        view,
        &fx_trial::compile(&rule_json(means, rule, world)).unwrap(),
    )
    .unwrap();
    let columns = result["columns"].as_array().unwrap();
    let col = |name: &str| columns.iter().position(|c| c == name).unwrap();
    let (cet, cs, cep, cxt, cxp, cr) = (
        col("entry_time"),
        col("side"),
        col("entry_price"),
        col("exit_time"),
        col("exit_price"),
        col("return"),
    );
    let at = index_of_time(world.counts.len());
    let rows = result["rows"].as_array().unwrap();
    // Newest first is not the default: the rows are in order of entry.
    let cpu: Vec<(ExactTrade, f64)> = rows
        .iter()
        .map(|r| {
            let to_count =
                |p: &Value| (p.as_f64().unwrap() * world.pair.per_unit as f64).round() as i64;
            (
                ExactTrade {
                    long: r[cs] == "long",
                    entry: at[r[cet].as_str().unwrap()],
                    exit: at[r[cxt].as_str().unwrap()],
                    entry_count: to_count(&r[cep]),
                    exit_count: to_count(&r[cxp]),
                },
                r[cr].as_f64().unwrap(),
            )
        })
        .collect();
    tally.worlds += 1;
    // The signals (`calls`, which `fx_watch` and `crypto_watch` write down) work out the same
    // rules: their fills are the trial's entries and exits, in the order of the bars.
    let called = fx_trial::calls(
        view,
        &fx_trial::compile(&rule_json(means, rule, world)).unwrap(),
    )
    .unwrap();
    let fills: Vec<(bool, i64)> = called
        .calls
        .iter()
        .filter_map(|c| {
            c.price
                .map(|p| (c.entry, (p * world.pair.per_unit as f64).round() as i64))
        })
        .collect();
    let mut from_trades = Vec::new();
    for (t, _) in &cpu {
        from_trades.push((true, t.entry_count));
        from_trades.push((false, t.exit_count));
    }
    if fills.len() < from_trades.len() || fills[..from_trades.len()] != from_trades[..] {
        tally.calls_differ += 1;
    }
    tally.trades_cpu += cpu.len() as u64;
    tally.trades_exact += exact.len() as u64;
    let zero = exact_signs(world, means, 0);
    let first_difference =
        (0..cpu.len().max(exact.len())).find(|&i| cpu.get(i).map(|c| &c.0) != exact.get(i));
    if let Some(i) = first_difference {
        tally.worlds_mismatch += 1;
        tally.trades_mismatch += cpu.len().abs_diff(exact.len()).max(1) as u64;
        // The bar the first difference was decided at, one before the fill.
        // The first field that differs, and the earlier fill of the two: a fill is the bar
        // after the one that decided it.
        let fill = match (cpu.get(i), exact.get(i)) {
            (Some(c), Some(e)) => {
                if c.0.long != e.long || c.0.entry != e.entry || c.0.entry_count != e.entry_count {
                    c.0.entry.min(e.entry)
                } else {
                    c.0.exit.min(e.exit)
                }
            }
            (Some(c), None) => c.0.entry,
            (None, Some(e)) => e.entry,
            _ => 0,
        };
        let decided = fill.saturating_sub(1);
        if std::env::var("EXACT_DEBUG").is_ok() {
            let lo = decided.saturating_sub(3);
            println!(
                "EXACTDBG|i={i}|decided={decided}|signs={:?}|cpu={:?}|exact={:?}",
                (lo..decided + 3)
                    .map(|t| zero.get(t).copied().flatten())
                    .collect::<Vec<_>>(),
                cpu.get(i).map(|c| &c.0),
                exact.get(i),
            );
        }
        let near_tie = [decided, decided.saturating_sub(1)]
            .iter()
            .any(|&t| zero.get(t) == Some(&Some(0)));
        let band_tie = matches!(rule, Rule::Band(_)) && {
            let t = match rule {
                Rule::Band(t) => t,
                Rule::Cross => 0,
            };
            let up = exact_signs(world, means, t);
            let down = exact_signs(world, means, -t);
            [decided, decided.saturating_sub(1)]
                .iter()
                .any(|&b| up.get(b) == Some(&Some(0)) || down.get(b) == Some(&Some(0)))
        };
        let middle = middles(world);
        let tie_bar = [decided, decided.saturating_sub(1)].into_iter().find(|&t| {
            zero.get(t) == Some(&Some(0)) || { matches!(rule, Rule::Band(_)) && t < zero.len() }
        });
        let one = tie_bar.is_some_and(|t| one_value(&middle, t, means.slow.max(means.fast)));
        if near_tie || band_tie {
            if one {
                tally.first_diff_one_value += 1;
            } else {
                tally.first_diff_different_values += 1;
            }
            tally.first_mismatch_on_tie += 1;
        } else {
            tally.first_mismatch_not_tie += 1;
        }
    } else {
        for (c, e) in cpu.iter().zip(&exact) {
            let exact_return = if e.long {
                (e.exit_count - e.entry_count) as f64 / e.entry_count as f64
            } else {
                (e.entry_count - e.exit_count) as f64 / e.entry_count as f64
            };
            tally.return_diff_max = tally.return_diff_max.max((c.1 - exact_return).abs());
        }
    }
}

fn run_kind(kind: Kind, pair: Pair, rule: Rule, means: Means, seeds: u64, bars: usize) -> Tally {
    let mut tally = Tally::default();
    for seed in 1..=seeds {
        let world = make(kind, pair, bars, seed * 7919);
        let (_root, view) = stored(&world);
        compare_means(&world, &view, means, &mut tally);
        compare_trades(&world, &view, means, rule, &mut tally);
    }
    tally
}

fn seeds() -> u64 {
    std::env::var("EXACT_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12)
}

fn report(label: &str, tally: &Tally) {
    println!(
        "EXACT|{label}|worlds={}|bars={}|ties={}|ties_one_value={}|one_value_not_equal={}|ties_different_values={}|different_values_not_equal={}|first_diff_one_value={}|first_diff_different_values={}|cpu_gt_on_tie={}|cpu_lt_on_tie={}|cpu_eq_on_tie={}|not_tie_mismatch={}|mean_ulps_max={:.1}|trades_cpu={}|trades_exact={}|worlds_with_different_trades={}|calls_differ_from_trades={}|first_diff_on_tie={}|first_diff_not_tie={}|return_diff_max={:.2e}",
        tally.worlds,
        tally.bars,
        tally.ties,
        tally.ties_one_value,
        tally.one_value_not_equal,
        tally.ties_different_values,
        tally.different_values_not_equal,
        tally.first_diff_one_value,
        tally.first_diff_different_values,
        tally.cpu_greater_on_tie,
        tally.cpu_less_on_tie,
        tally.cpu_equal_on_tie,
        tally.not_tie_mismatch,
        tally.mean_ulps_max,
        tally.trades_cpu,
        tally.trades_exact,
        tally.worlds_mismatch,
        tally.calls_differ,
        tally.first_mismatch_on_tie,
        tally.first_mismatch_not_tie,
        tally.return_diff_max,
    );
}

#[test]
fn the_f64_comparison_is_the_exact_one_where_the_means_differ_and_the_trades_are_the_exact_ones() {
    let cases: [(&str, Kind, Pair, Rule, Means); 10] = [
        (
            "walk_usdjpy_cross_5_20",
            Kind::Walk,
            USD_JPY,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "walk_eurusd_cross_5_20",
            Kind::Walk,
            EUR_USD,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "walk_usdjpy_cross_20_100",
            Kind::Walk,
            USD_JPY,
            Rule::Cross,
            Means {
                fast: 20,
                slow: 100,
            },
        ),
        (
            "walk_usdjpy_band2_5_20",
            Kind::Walk,
            USD_JPY,
            Rule::Band(2),
            Means { fast: 5, slow: 20 },
        ),
        (
            "plateau_usdjpy_cross_5_20",
            Kind::Plateau,
            USD_JPY,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "plateau_eurusd_cross_5_20",
            Kind::Plateau,
            EUR_USD,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "flat_usdjpy_cross_5_20",
            Kind::Flat,
            USD_JPY,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "flat_eurusd_cross_5_20",
            Kind::Flat,
            EUR_USD,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "periodic_usdjpy_cross_5_20",
            Kind::Periodic,
            USD_JPY,
            Rule::Cross,
            Means { fast: 5, slow: 20 },
        ),
        (
            "periodic_eurusd_band3_5_20",
            Kind::Periodic,
            EUR_USD,
            Rule::Band(3),
            Means { fast: 5, slow: 20 },
        ),
    ];
    let mut failures = Vec::new();
    for (label, kind, pair, rule, means) in cases {
        let tally = run_kind(kind, pair, rule, means, seeds(), 3000);
        report(label, &tally);
        // Where the means are not the same number the two comparisons must agree, and the
        // `f64` means are the exact ones within a few ulps.
        if tally.not_tie_mismatch != 0 {
            failures.push(format!(
                "{label}: {} not-tie comparisons differ",
                tally.not_tie_mismatch
            ));
        }
        if tally.mean_not_the_decimal_mean != 0 {
            failures.push(format!(
                "{label}: {} means are not the decimal mean",
                tally.mean_not_the_decimal_mean
            ));
        }
        if tally.mean_ulps_max > 1.0 {
            failures.push(format!(
                "{label}: a mean is {} ulps from the exact one",
                tally.mean_ulps_max
            ));
        }
        // A cross of two means: a tie is "equal" (no entry, no exit on it), and the trades are the
        // exact ones. A band (`fast - slow > T`): the difference of two means that are the
        // nearest to the exact ones is compared with a threshold, which a tie of the two can
        // still land either side of by rounding (the band is not made exact, known-limits K38);
        // the trades differ there only where a tie is near.
        if matches!(rule, Rule::Cross) {
            if tally.worlds_mismatch > 0 || tally.cpu_greater_on_tie + tally.cpu_less_on_tie > 0 {
                failures.push(format!(
                    "{label}: the f64 decided where the exact comparison is a tie"
                ));
            }
        } else if tally.first_mismatch_not_tie > 0 {
            failures.push(format!(
                "{label}: trades differ where no tie is near ({})",
                tally.first_mismatch_not_tie
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// What the engine does where two means are the same number made of different values
/// (known-limits K38, 旧番号 1384): the means are the nearest `f64` to the exact ones, so the tie is
/// `==` and the trades of the cross are the exact ones. Pinned on a fixed world (12 seeds of
/// 3,000 bars of USD/JPY, a cross of 5 and 20; before 旧番号 1384: 19 `>`, 18 `<`, 30 `==` on the 67
/// ties, 2,256 trades against the exact 2,244).
#[test]
fn a_tie_of_different_values_is_equal_and_the_trades_are_the_exact_ones() {
    let tally = run_kind(
        Kind::Walk,
        USD_JPY,
        Rule::Cross,
        Means { fast: 5, slow: 20 },
        12,
        3000,
    );
    assert_eq!(
        (
            tally.ties,
            tally.ties_different_values,
            tally.ties_one_value
        ),
        (67, 67, 0)
    );
    assert_eq!(
        (
            tally.cpu_greater_on_tie,
            tally.cpu_less_on_tie,
            tally.cpu_equal_on_tie
        ),
        (0, 0, 67),
        "what the f64 says where the means are the same number"
    );
    assert_eq!((tally.trades_cpu, tally.trades_exact), (2244, 2244));
    assert_eq!(tally.worlds_mismatch, 0);
    assert_eq!(tally.not_tie_mismatch, 0);
}

// ---- The benchmarks' bars (`quantsdig bench`, crates/qrp-cli/src/bench_fx.rs) ----

fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn paused(minute: i64) -> bool {
    let weekday = (minute.div_euclid(1440) + 3).rem_euclid(7);
    let hour = minute.rem_euclid(1440) / 60;
    match weekday {
        4 => hour >= 21,
        5 => true,
        6 => hour < 21,
        _ => false,
    }
}

/// The bars of the benchmark's walk (a copy of `bench_fx::bars`: a hashed step per minute,
/// counts of 0.001, the ASK 0.002 over the BID, the week's pause left out) for `days` days.
fn bench_world(days: i64) -> World {
    const SEED: u64 = 0x5144_4245_4E43_4831;
    const BAND: [i64; 2] = [110_000, 180_000];
    let first = i64::from(Date::parse("2016-01-04").unwrap().0) * 1440;
    let mut level = 150_000i64;
    let (mut counts, mut minutes) = (Vec::new(), Vec::new());
    for minute in (first..first + days * 1440).filter(|m| !paused(*m)) {
        let h = mix(SEED ^ minute as u64);
        let part = |shift: u32, of: u64| ((h >> shift) % of) as i64;
        let pull = i64::from(level < BAND[0]) - i64::from(level > BAND[1]);
        let step = part(0, 29) + part(8, 29) + part(16, 29) + part(24, 29) - 56 + pull;
        let (open, close) = (level, level + step);
        counts.push([open, open + 2, close, close + 2]);
        minutes.push(minute);
        level = close;
    }
    World {
        pair: USD_JPY,
        counts,
        minutes,
    }
}

/// The ties of the exact comparison, and whether the trades of the `f64` are the exact ones,
/// of the benchmarks' cross.
fn bench_case(world: &World, view: &View, means: Means) -> (u64, u64, u64, f64) {
    let signs = exact_signs(world, means, 0);
    let ties = signs.iter().filter(|s| **s == Some(0)).count() as u64;
    let exact = exact_trades(world, means, Rule::Cross);
    let result = fx_trial::run(
        view,
        &fx_trial::compile(&rule_json(means, Rule::Cross, world)).unwrap(),
    )
    .unwrap();
    let all = &result["summary"]["all"];
    let cpu = all["trades"].as_u64().unwrap();
    let exact_sum: f64 = exact
        .iter()
        .map(|e| {
            let (x, n) = (e.exit_count as f64, e.entry_count as f64);
            if e.long { x / n - 1.0 } else { 1.0 - x / n }
        })
        .sum();
    (
        ties,
        cpu,
        exact.len() as u64,
        (all["sum_return"].as_f64().unwrap() - exact_sum).abs(),
    )
}

#[test]
#[ignore = "two minutes: the benchmarks' bars, a year of the grid and three of the single trial"]
fn the_benchmarks_cross_has_the_trades_the_exact_comparison_gives() {
    let year = bench_world(365);
    let (_root, view) = stored(&year);
    let mut grid = (0u64, 0u64, 0u64, 0u64, 0u64);
    for fast in [5usize, 8, 10, 13, 16, 20, 25, 30] {
        for slow in [40usize, 50, 60, 80, 100, 120, 150, 200] {
            let (ties, cpu, exact, _) = bench_case(&year, &view, Means { fast, slow });
            grid.0 += 1;
            grid.1 += ties;
            grid.2 += u64::from(cpu != exact);
            grid.3 += cpu;
            grid.4 += exact;
        }
    }
    println!(
        "EXACT|bench_fx_sma_mt_grid_1y|bars={}|runs={}|ties_total={}|runs_with_different_trade_count={}|trades_cpu={}|trades_exact={}",
        year.counts.len(),
        grid.0,
        grid.1,
        grid.2,
        grid.3,
        grid.4
    );
    assert_eq!(
        (grid.2, grid.3),
        (0, grid.4),
        "the grid's trades are the exact ones"
    );
    let (ties, cpu, exact, diff) = bench_case(&year, &view, Means { fast: 3, slow: 12 });
    println!(
        "EXACT|bench_fx_tick_means_3_12_on_the_sma_bars_1y|ties={ties}|trades_cpu={cpu}|trades_exact={exact}|sum_return_diff={diff:.2e}"
    );
    assert_eq!(cpu, exact);
    let three = bench_world(3 * 365);
    let (_root, view) = stored(&three);
    let (ties, cpu, exact, diff) = bench_case(
        &three,
        &view,
        Means {
            fast: 20,
            slow: 100,
        },
    );
    println!(
        "EXACT|bench_fx_sma_1_3y_20_100|bars={}|ties={ties}|trades_cpu={cpu}|trades_exact={exact}|sum_return_diff={diff:.2e}",
        three.counts.len()
    );
    assert_eq!(cpu, exact);
    assert!(diff < 1e-9, "{diff}");
}

/// The grid of `quantsdig bench --bench fx-sma-mt-1` over 30 days of the benchmark's bars (the
/// one `bench_fx`'s test pins the trades and the digest of): every run has the trades of the
/// exact comparison, and their total is the pinned 37,094.
#[test]
fn thirty_days_of_the_benchmarks_grid_have_the_exact_trades() {
    let world = bench_world(30);
    let (_root, view) = stored(&world);
    let (mut total, mut exact_total, mut ties) = (0, 0, 0);
    for fast in [5usize, 8, 10, 13, 16, 20, 25, 30] {
        for slow in [40usize, 50, 60, 80, 100, 120, 150, 200] {
            let (t, cpu, exact, _) = bench_case(&world, &view, Means { fast, slow });
            assert_eq!(cpu, exact, "{fast}/{slow}");
            (total, exact_total, ties) = (total + cpu, exact_total + exact, ties + t);
        }
    }
    println!("EXACT|bench_fx_sma_mt_30d|ties_total={ties}|trades={total}");
    assert_eq!((total, exact_total), (37_094, 37_094));
}

/// `fx_trial_vary` over the grid of two window lengths: the rows of a run by its `fast` and
/// `slow`, with the windows summed as the previews do (`running`) or each alone.
/// The `fx_trial_vary` query of the grid of two window lengths.
fn vary_query(world: &World, rule: Rule, fasts: &[i64], slows: &[i64]) -> Value {
    let mut query = rule_json(Means { fast: 5, slow: 20 }, rule, world);
    query["kind"] = json!("fx_trial_vary");
    query["let"] = json!({
        "fast": "rolling_mean(m.close, f)",
        "slow": "rolling_mean(m.close, s)",
    });
    query["vary"] = json!([
        {"name": "f", "values": fasts},
        {"name": "s", "values": slows},
    ]);
    query.as_object_mut().unwrap().remove("limit");
    query
}

/// The trades of each run of the grid, from a sweep (`qql/sweeps`, `fx_sweep::run`).
fn sweep_trades(
    world: &World,
    view: &View,
    rule: Rule,
    fasts: &[i64],
    slows: &[i64],
) -> HashMap<(i64, i64), u64> {
    use qrp_qql::fx_sweep::{Outcome, SweepPlan, Table, Work};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    let asked = vary_query(world, rule, fasts, slows);
    let plan = SweepPlan::new(&asked).unwrap();
    let table = Mutex::new(Table::new(&plan, "stamp"));
    let stop = AtomicBool::new(false);
    let work = Work {
        view,
        stamp: "stamp",
        times: None,
        stop: &stop,
        block: 4,
    };
    let outcome = qrp_qql::fx_sweep::run(&plan, &table, &work, &mut |_| {}).unwrap();
    assert_eq!(outcome, Outcome::Complete);
    let table = table.into_inner().unwrap();
    let columns = plan.columns();
    let col = |name: &str| columns.iter().position(|c| *c == name).unwrap();
    let (cf, cs, ct) = (col("f"), col("s"), col("trades"));
    (0..table.len())
        .map(|run| {
            let r = table.row(run).unwrap();
            (
                (r[cf].as_i64().unwrap(), r[cs].as_i64().unwrap()),
                r[ct].as_u64().unwrap(),
            )
        })
        .collect()
}

/// The fills `fx_watch` hands over come from `fx_trial::calls_with_tail`: the stored bars up
/// to the last `tail` bars and the bars of the live rates after them. Whether the entries and
/// exits it calls for are the exact trades' fills, in order (the first `fills` of them).
fn tail_calls_are_the_exact_fills(world: &World, means: Means, rule: Rule, tail: usize) -> bool {
    let bars = bars_of(world);
    let cut = bars.len() - tail;
    let (_root, view) = stored_bars(world.pair, &bars[..cut]);
    let query = fx_trial::compile(&rule_json(means, rule, world)).unwrap();
    let called = fx_trial::calls_with_tail(&view, &query, &bars[cut..]).unwrap();
    let fills: Vec<(bool, i64)> = called
        .calls
        .iter()
        .filter_map(|c| {
            c.price
                .map(|p| (c.entry, (p * world.pair.per_unit as f64).round() as i64))
        })
        .collect();
    let mut expected = Vec::new();
    for t in exact_trades(world, means, rule) {
        expected.push((true, t.entry_count));
        expected.push((false, t.exit_count));
    }
    fills.len() >= expected.len() && fills[..expected.len()] == expected[..]
}

fn vary_rows(
    world: &World,
    view: &View,
    rule: Rule,
    fasts: &[i64],
    slows: &[i64],
    running: bool,
) -> HashMap<(i64, i64), (u64, f64)> {
    let query = vary_query(world, rule, fasts, slows);
    let vary = qrp_qql::fx_trial_vary::compile(&query).unwrap();
    let made = vary.runs().unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    let mut rows = qrp_qql::fx_trial_vary::Rows::default();
    let mut at = 0;
    qrp_dsl::with_running_sums(running, || {
        fx_trial::briefs(
            view,
            &trials,
            vary.max_runs,
            false,
            None,
            None,
            &mut |one| {
                rows.add(&vary, &made[at].0, &one);
                at += 1;
            },
        )
    })
    .unwrap();
    let answer = rows.answer(&vary).unwrap()["runs"].clone();
    let columns = answer["columns"].as_array().unwrap_or_else(|| {
        panic!(
            "answer {}",
            answer.to_string().chars().take(600).collect::<String>()
        )
    });
    let col = |name: &str| {
        columns
            .iter()
            .position(|c| c == name)
            .unwrap_or_else(|| panic!("no column {name} in {columns:?}"))
    };
    let (cf, cs, ct, cp) = (col("f"), col("s"), col("trades"), col("sum_pips"));
    answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                (r[cf].as_i64().unwrap(), r[cs].as_i64().unwrap()),
                (r[ct].as_u64().unwrap(), r[cp].as_f64().unwrap_or(f64::NAN)),
            )
        })
        .collect()
}

/// The first comparison of 旧番号 1346 ②: the same synthetic worlds (plateaus and periodic runs
/// have exact ties; the two pairs have a step of 1e-3 and 1e-5), and for each pair of windows
/// the number of trades and the bars where the comparison of the two means is not the exact
/// one, from five roads: the exact integers (E), the means summed as an `f64` window alone
/// (what it was before 旧番号 1722: N), `fx_search` (S), `fx_trial` (T) and `fx_trial_vary` with the
/// previews' running totals (V) and without (W). Lines `EXACTV|…` go to the output.
fn roads(rule: Rule) -> (u64, u64, u64, u64, u64, u64) {
    let fasts = [5i64, 20];
    let slows = [20i64, 100, 300];
    let mut lines = Vec::new();
    let (mut bad_t, mut bad_v, mut bad_w, mut bad_s, mut naive_bars) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut runs = 0u64;
    let (mut bad_sweep, mut bad_tail, mut bad_whole, mut tails) = (0u64, 0u64, 0u64, 0u64);
    for pair in [USD_JPY, EUR_USD] {
        for kind in [Kind::Walk, Kind::Plateau, Kind::Flat, Kind::Periodic] {
            let (mut ties, mut naive_wrong, mut naive_wrong_tie) = (0u64, 0u64, 0u64);
            let (mut trades_e, mut diff_t, mut diff_v, mut diff_w) = (0u64, 0u64, 0u64, 0u64);
            let mut sum_diff_v = 0.0f64;
            for seed in 1..=3u64 {
                let world = make(kind, pair, 3000, seed * 7919);
                let (_root, view) = stored(&world);
                let middle = middles(&world);
                let v = vary_rows(&world, &view, rule, &fasts, &slows, true);
                let w = vary_rows(&world, &view, rule, &fasts, &slows, false);
                let swept = sweep_trades(&world, &view, rule, &fasts, &slows);
                for &f in &fasts {
                    for &s in &slows {
                        let means = Means {
                            fast: f as usize,
                            slow: s as usize,
                        };
                        runs += 1;
                        // The exact signs against N (the windows summed alone, oldest first).
                        let signs = exact_signs(&world, means, 0);
                        for t in (s as usize)..middle.len() {
                            let sum = |l: usize| {
                                let mut x = 0.0f64;
                                for v in &middle[t + 1 - l..=t] {
                                    x += v;
                                }
                                x / l as f64
                            };
                            let (a, b) = (sum(f as usize), sum(s as usize));
                            let naive = if a > b {
                                1
                            } else if a < b {
                                -1
                            } else {
                                0
                            };
                            naive_bars += 1;
                            if signs[t] == Some(0) {
                                ties += 1;
                            }
                            if Some(naive) != signs[t] {
                                naive_wrong += 1;
                                if signs[t] == Some(0) {
                                    naive_wrong_tie += 1;
                                }
                            }
                        }
                        let exact = exact_trades(&world, means, rule);
                        trades_e += exact.len() as u64;
                        let one = fx_trial::run(
                            &view,
                            &fx_trial::compile(&rule_json(means, rule, &world)).unwrap(),
                        )
                        .unwrap();
                        let t_trades = one["rows"].as_array().unwrap().len() as u64;
                        if t_trades != exact.len() as u64 {
                            diff_t += 1;
                            bad_t += 1;
                        }
                        let (vt, vp) = v[&(f, s)];
                        let (wt, wp) = w[&(f, s)];
                        if swept[&(f, s)] != exact.len() as u64 {
                            bad_sweep += 1;
                        }
                        if seed == 1 {
                            tails += 1;
                            if !tail_calls_are_the_exact_fills(&world, means, rule, 700) {
                                bad_tail += 1;
                            }
                            if !tail_calls_are_the_exact_fills(&world, means, rule, 0) {
                                bad_whole += 1;
                            }
                        }
                        if vt != exact.len() as u64 {
                            diff_v += 1;
                            bad_v += 1;
                        }
                        if wt != exact.len() as u64 {
                            diff_w += 1;
                            bad_w += 1;
                        }
                        if (vp - wp).abs() > 0.0 {
                            sum_diff_v = sum_diff_v.max((vp - wp).abs());
                        }
                    }
                }
                // `fx_search` for one pair of windows: the means are the exact ones (bits).
                let mut tally = Tally::default();
                compare_means(&world, &view, Means { fast: 5, slow: 20 }, &mut tally);
                bad_s += tally.not_tie_mismatch
                    + tally.one_value_not_equal
                    + tally.different_values_not_equal;
            }
            lines.push(format!(
                "EXACTV|{rule:?}|{:?}|{}|ties={ties}|N_wrong={naive_wrong}(on_ties={naive_wrong_tie})|trades_exact={trades_e}|runs_where_trades_differ T={diff_t} V={diff_v} W={diff_w}|V_vs_W_sum_pips_max_diff={sum_diff_v:e}",
                kind, pair.name,
            ));
        }
    }
    for l in &lines {
        println!("{l}");
    }
    println!(
        "EXACTV|{rule:?}|total|runs={runs}|bars={naive_bars}|T_differs={bad_t}|V_differs={bad_v}|W_differs={bad_w}|sweep_differs={bad_sweep}|tail_runs={tails}|tail_calls_differ={bad_tail}|whole_calls_differ={bad_whole}|S_means_not_exact={bad_s}"
    );
    (bad_s, bad_t, bad_v, bad_w, bad_sweep, bad_tail)
}

#[test]
fn the_roads_of_the_fx_trials_have_the_exact_trades_where_the_means_are_ties() {
    let got = roads(Rule::Cross);
    assert_eq!(got, (0, 0, 0, 0, 0, 0));
}

/// The band `fast - slow > T` is the case 旧番号 1384 leaves: counted, not asserted.
#[test]
fn the_roads_of_the_fx_trials_with_a_band_are_counted() {
    roads(Rule::Band(1));
}
