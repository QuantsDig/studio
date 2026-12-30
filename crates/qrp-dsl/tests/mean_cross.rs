//! A cross of two simple means of a price of the bars is worked out from integers where the
//! prices are decimals of the grid (`qrp_dsl::use_integer_cross`, `eval/mean_cross.rs`): the
//! cells are those of the evaluator, bit for bit (the values and the reasons), whichever bars
//! the cells are asked from, and whatever the bars are: the scenes below are the ones where
//! the integer road ends (ties, a price off the grid, a price that is not a number, a sum of
//! zero, a tick that changes, a range too large, the first bars, the edges of a period) as
//! well as those where it is taken, and what is not taken is counted.

use std::sync::Mutex;

use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{
    BarColumn, BarProgram, CrossStats, FrameBars, JpDays, cross_stats, evaluate_bars,
    evaluate_frames_from, evaluate_frames_from_packed, evaluate_frames_window,
    evaluate_frames_window_packed, reset_cross_stats, use_integer_cross,
};

/// The switch and the counts are the process's: one test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bars whose BID closes are `bid` and whose ASK closes are `bid + spread` (the other
/// values the same).
fn bars_of(bid: &[f64], spread: f64) -> FxBars {
    let n = bid.len();
    // The ASK as the decimal text of the sum, read back (the float nearest to the decimal).
    let ask: Vec<f64> = bid
        .iter()
        .map(|b| format!("{:.5}", b + spread).parse().unwrap())
        .collect();
    FxBars {
        open_times: (0..n as i64)
            .map(|t| (19_723 * 1440 + t * 3 + t / 100) * FX_MINUTE_MICROS)
            .collect(),
        bid: std::array::from_fn(|_| bid.to_vec()),
        ask: std::array::from_fn(|_| ask.clone()),
        minutes: vec![1; n],
    }
}

/// A walk of `n` steps of at most `step` counts of `tick`, from `start` counts.
fn walk(n: usize, start: i64, step: u64, tick: f64, seed: u64) -> Vec<f64> {
    let mut s = seed;
    let mut x = start;
    (0..n)
        .map(|_| {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            x += ((s >> 33) % (2 * step + 1)) as i64 - step as i64;
            // The decimal text of the count, read back: the float nearest to the decimal.
            format!("{:.*}", 5, x as f64 * tick).parse().unwrap()
        })
        .collect()
}

struct Scene {
    name: &'static str,
    bars: FxBars,
    /// Whether every window of the scene is expected on the integer road.
    taken: bool,
}

fn scenes() -> Vec<Scene> {
    let n = 3000;
    let mut scenes = vec![
        Scene {
            name: "walk_usdjpy",
            bars: bars_of(&walk(n, 150_000, 5, 0.001, 1), 0.002),
            taken: true,
        },
        Scene {
            name: "walk_eurusd",
            bars: bars_of(&walk(n, 108_000, 3, 0.00001, 2), 0.00002),
            taken: true,
        },
        Scene {
            name: "half_tick",
            bars: bars_of(&walk(n, 150_000, 4, 0.001, 3), 0.001),
            taken: true,
        },
        Scene {
            name: "flat",
            bars: bars_of(&vec![150.123; n], 0.002),
            taken: true,
        },
        Scene {
            name: "periodic",
            bars: bars_of(
                &(0..n)
                    .map(|t| 150.0 + [0.0, 0.001, 0.002, 0.003, 0.002, 0.001, 0.0][t % 7])
                    .collect::<Vec<_>>(),
                0.002,
            ),
            taken: true,
        },
        Scene {
            name: "ramp_and_back",
            bars: bars_of(
                &(0..n)
                    .map(|t| 150.0 + (t.min(n - t)) as f64 * 0.001)
                    .collect::<Vec<_>>(),
                0.002,
            ),
            taken: true,
        },
    ];
    // The tick changes in the middle: 3 decimals, then 5.
    let mut changed = walk(n / 2, 150_000, 5, 0.001, 4);
    changed.extend(walk(n - n / 2, 15_000_000, 40, 0.00001, 5));
    scenes.push(Scene {
        name: "tick_change",
        bars: bars_of(&changed, 0.002),
        taken: true,
    });
    // A price off the grid (float noise, a ninth decimal) in a few bars.
    let mut noisy = walk(n, 150_000, 5, 0.001, 6);
    for t in [700, 701, 1500, 2600] {
        noisy[t] += 1e-9;
    }
    scenes.push(Scene {
        name: "off_grid",
        bars: bars_of(&noisy, 0.002),
        taken: false,
    });
    // A price that is not a number.
    let mut missing = walk(n, 150_000, 5, 0.001, 7);
    missing[1200] = f64::NAN;
    scenes.push(Scene {
        name: "nan",
        bars: bars_of(&missing, 0.002),
        taken: false,
    });
    // Prices of 0: the sums of the windows are zero.
    scenes.push(Scene {
        name: "zero_sums",
        bars: bars_of(&vec![0.0; n], 0.0),
        taken: false,
    });
    // A range where the sums are no longer exact in a float, and one where two means could
    // be a float apart.
    scenes.push(Scene {
        name: "range_edge",
        bars: bars_of(&walk(n, 40_000_000_000, 5, 0.001, 8), 0.002),
        taken: false,
    });
    scenes
}

/// The windows tried: (fast, slow), the first longer than the second too, equal ones, and
/// ones the integer road does not take (`rolling_mean` of 1, of more than the evaluator
/// works out exactly).
const PAIRS: [(usize, usize); 8] = [
    (2, 3),
    (5, 50),
    (20, 100),
    (50, 200),
    (40, 5),
    (7, 7),
    (2, 2),
    (30, 600),
];

fn rules(a: usize, b: usize) -> Vec<BarProgram> {
    let (fast, slow) = (
        format!("rolling_mean(c.close, {a})"),
        format!("rolling_mean(c.close, {b})"),
    );
    let lagged = |x: &str| format!("lag({x}, 1)");
    [
        format!(
            "(({fast} > {slow}) & ({} <= {}))",
            lagged(&fast),
            lagged(&slow)
        ),
        format!("({fast} < {slow})"),
        format!(
            "(({fast} < {slow}) & ({} >= {}))",
            lagged(&fast),
            lagged(&slow)
        ),
        format!("({fast} > {slow})"),
    ]
    .iter()
    .map(|text| {
        BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[])
            .unwrap_or_else(|d| panic!("{text}: {d:?}"))
    })
    .collect()
}

fn primary(bars: &FxBars) -> FrameBars<'_> {
    FrameBars {
        pair: None,
        frame: FxFrame::M1,
        bars: bars.as_ref(),
    }
}

fn same(mine: &[BarColumn], theirs: &[BarColumn], what: &str) {
    assert_eq!(mine.len(), theirs.len(), "{what}: columns");
    for (k, (a, b)) in mine.iter().zip(theirs).enumerate() {
        assert_eq!(a.values.len(), b.values.len(), "{what}: rule {k}: cells");
        assert_eq!(a.reasons, b.reasons, "{what}: rule {k}: reasons");
        for (t, (x, y)) in a.values.iter().zip(&b.values).enumerate() {
            assert_eq!(x.to_bits(), y.to_bits(), "{what}: rule {k}: cell {t}");
        }
    }
}

fn by_evaluator<T>(f: impl FnOnce() -> T) -> T {
    use_integer_cross(false);
    let out = f();
    use_integer_cross(true);
    out
}

/// What the stats gained since `before`.
fn gained(before: CrossStats) -> CrossStats {
    let now = cross_stats();
    CrossStats {
        taken: now.taken - before.taken,
        cells: now.cells - before.cells,
        other_form: now.other_form - before.other_form,
        off_grid: now.off_grid - before.off_grid,
        window: now.window - before.window,
        too_large: now.too_large - before.too_large,
        short: now.short - before.short,
    }
}

#[test]
fn the_cells_are_the_evaluators_bit_for_bit_in_every_scene() {
    let _one = lock();
    let cal = JpDays::default();
    let mut taken_somewhere = 0;
    for scene in scenes() {
        let bars = &scene.bars;
        let n = bars.open_times.len();
        for (a, b) in PAIRS {
            let programs = rules(a, b);
            let refs: Vec<&BarProgram> = programs.iter().collect();
            let reach = a.max(b);
            let whole = by_evaluator(|| evaluate_bars(&refs, bars, &cal).unwrap());
            let before = cross_stats();
            let mine = evaluate_bars(&refs, bars, &cal).unwrap();
            same(&mine, &whole, &format!("{} {a}/{b} whole", scene.name));
            taken_somewhere += gained(before).taken;
            // From each of the edges of the first bars and of the middle.
            for from in [0, 1, reach - 1, reach, reach + 1, n / 2, n - 1, n] {
                let before = cross_stats();
                let cells = evaluate_frames_from(&refs, primary(bars), &[], &cal, from).unwrap();
                let cut: Vec<BarColumn> = whole
                    .iter()
                    .map(|c| BarColumn {
                        values: c.values[from..].to_vec(),
                        reasons: c.reasons[from..].to_vec(),
                    })
                    .collect();
                same(&cells, &cut, &format!("{} {a}/{b} from {from}", scene.name));
                taken_somewhere += gained(before).taken;
            }
            // As the chunks of a search read them: only some bars, the series' bar `first`
            // the first of them.
            for (first, rel) in [
                (1, reach + 1),
                (n / 3, reach + 1),
                (n / 3, reach),
                (n / 3, 5),
                (0, reach),
            ] {
                let end = (first + 700).min(n);
                let part = bars.as_ref().slice(first..end);
                let frame = FrameBars {
                    bars: part,
                    ..primary(bars)
                };
                let before = cross_stats();
                if let Some(cells) = evaluate_frames_window(&refs, frame, &cal, rel).unwrap() {
                    let cut: Vec<BarColumn> = whole
                        .iter()
                        .map(|c| BarColumn {
                            values: c.values[first + rel..end].to_vec(),
                            reasons: c.reasons[first + rel..end].to_vec(),
                        })
                        .collect();
                    same(
                        &cells,
                        &cut,
                        &format!("{} {a}/{b} window {first}+{rel}", scene.name),
                    );
                }
                taken_somewhere += gained(before).taken;
            }
            // One rule alone, and a rule beside one that is not a cross.
            for one in refs.iter().map(|rule| [*rule]) {
                let theirs = by_evaluator(|| evaluate_bars(&one, bars, &cal).unwrap());
                same(
                    &evaluate_bars(&one, bars, &cal).unwrap(),
                    &theirs,
                    "one rule",
                );
            }
        }
    }
    assert!(taken_somewhere > 0);
}

/// The columns left as signs ([`qrp_dsl::PackedSet`]) tell the cells the evaluator tells, bit for bit (the cells
/// of the first bars where the means are not known too: they are told apart from a 0 and a 1), from every edge of
/// the first bars and of the middle, and over the bars of a chunk of a search; and they are given exactly when the
/// integer road is taken.
#[test]
fn the_cells_left_as_signs_are_the_evaluators_bit_for_bit_in_every_scene() {
    let _one = lock();
    let cal = JpDays::default();
    let (mut packed_whole, mut packed_window, mut unknown_head) = (0, 0, 0);
    for scene in scenes() {
        let bars = &scene.bars;
        let n = bars.open_times.len();
        for (a, b) in PAIRS {
            let programs = rules(a, b);
            let refs: Vec<&BarProgram> = programs.iter().collect();
            let reach = a.max(b);
            let whole = by_evaluator(|| evaluate_bars(&refs, bars, &cal).unwrap());
            for from in [0, 1, reach - 1, reach, reach + 1, n / 2, n - 1, n] {
                let before = cross_stats();
                let cells = evaluate_frames_from(&refs, primary(bars), &[], &cal, from).unwrap();
                let taken = gained(before).taken > 0;
                let Some(set) =
                    evaluate_frames_from_packed(&refs, primary(bars), &cal, from).unwrap()
                else {
                    assert!(
                        !taken,
                        "{} {a}/{b} from {from}: taken but not packed",
                        scene.name
                    );
                    continue;
                };
                assert!(
                    taken,
                    "{} {a}/{b} from {from}: packed but not taken",
                    scene.name
                );
                packed_whole += 1;
                assert_eq!(set.len(), whole.len());
                for (k, theirs) in whole.iter().enumerate() {
                    let column = set.column(k);
                    assert_eq!(
                        column.len(),
                        n - from,
                        "{} {a}/{b} from {from} rule {k}",
                        scene.name
                    );
                    for t in 0..column.len() {
                        let (mine, want) = (column.at(t), theirs.values[from + t]);
                        assert_eq!(
                            mine.to_bits(),
                            want.to_bits(),
                            "{} {a}/{b} from {from} rule {k} cell {t}",
                            scene.name
                        );
                        // The same as the cells of the road of floats.
                        assert_eq!(mine.to_bits(), cells[k].values[t].to_bits());
                        unknown_head += usize::from(mine.is_nan());
                    }
                    // Eight cells together: whether any is 1.0 or unknown, as the cells one by one say.
                    for t in 0..column.len().saturating_sub(7) {
                        let one_by_one =
                            (t..t + 8).any(|i| column.at(i) == 1.0 || column.at(i).is_nan());
                        assert_eq!(
                            column.any_one_or_nan::<8>(t),
                            one_by_one,
                            "{} {a}/{b} from {from} rule {k} eight cells from {t}",
                            scene.name
                        );
                    }
                }
            }
            for (first, rel) in [
                (1, reach + 1),
                (n / 3, reach + 1),
                (n / 3, reach),
                (n / 3, 5),
                (0, reach),
            ] {
                let end = (first + 700).min(n);
                let frame = FrameBars {
                    bars: bars.as_ref().slice(first..end),
                    ..primary(bars)
                };
                let columns = evaluate_frames_window(&refs, frame, &cal, rel).unwrap();
                let set = evaluate_frames_window_packed(&refs, frame, &cal, rel).unwrap();
                assert!(
                    set.is_none() || columns.is_some(),
                    "{} {a}/{b} window: packed but no cells",
                    scene.name
                );
                if let (Some(columns), Some(set)) = (&columns, &set) {
                    packed_window += 1;
                    for (k, column) in columns.iter().enumerate() {
                        let packed = set.column(k);
                        assert_eq!(packed.len(), column.values.len());
                        for (t, want) in column.values.iter().enumerate() {
                            assert_eq!(
                                packed.at(t).to_bits(),
                                want.to_bits(),
                                "{} {a}/{b} window {first}+{rel} rule {k} cell {t}",
                                scene.name
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(
        packed_whole > 100 && packed_window > 10,
        "{packed_whole} {packed_window}"
    );
    // Cells that are not known (the first bars) are among those told.
    assert!(unknown_head > 0);
}

#[test]
fn the_scenes_on_the_grid_are_taken_and_the_others_are_counted_by_their_reason() {
    let _one = lock();
    let cal = JpDays::default();
    for scene in scenes() {
        let programs = rules(5, 50);
        let refs: Vec<&BarProgram> = programs.iter().collect();
        let before = cross_stats();
        evaluate_bars(&refs, &scene.bars, &cal).unwrap();
        let got = gained(before);
        if scene.taken {
            assert_eq!(got.taken, 1, "{}: {got:?}", scene.name);
            assert_eq!(
                got.cells,
                4 * scene.bars.open_times.len() as u64,
                "{}",
                scene.name
            );
        } else {
            assert_eq!(got.taken, 0, "{}: {got:?}", scene.name);
            let reasons = got.off_grid + got.window + got.too_large + got.short + got.other_form;
            assert_eq!(reasons, 1, "{}: one reason: {got:?}", scene.name);
        }
    }
    // Each reason is the one counted.
    let count = |bars: &FxBars, a: usize, b: usize| {
        let programs = rules(a, b);
        let refs: Vec<&BarProgram> = programs.iter().collect();
        let before = cross_stats();
        evaluate_bars(&refs, bars, &cal).unwrap();
        gained(before)
    };
    let all = scenes();
    let named = |name: &str| &all.iter().find(|s| s.name == name).unwrap().bars;
    assert_eq!(count(named("off_grid"), 5, 50).off_grid, 1);
    assert_eq!(count(named("nan"), 5, 50).off_grid, 1);
    assert_eq!(count(named("zero_sums"), 5, 50).window, 1);
    assert_eq!(
        count(named("range_edge"), 5, 50).too_large + count(named("range_edge"), 5, 50).window,
        1
    );
    assert_eq!(count(named("walk_usdjpy"), 1, 50).window, 1);
    assert_eq!(count(named("walk_usdjpy"), 30, 600).taken, 1);
    assert_eq!(count(named("walk_usdjpy"), 30, 4000).window, 1);
    // Fewer bars than the longest window.
    let few = bars_of(&walk(1500, 150_000, 5, 0.001, 9), 0.002);
    assert_eq!(count(&few, 5, 2000).short, 1);
    assert_eq!(count(&few, 5, 1400).taken, 1);
}

#[test]
fn what_is_not_a_cross_of_two_means_of_a_price_is_the_evaluators() {
    let _one = lock();
    let cal = JpDays::default();
    let bars = &scenes()[0].bars;
    let cross = "((rolling_mean(c.close, 5) > rolling_mean(c.close, 20)) & (lag(rolling_mean(c.close, 5), 1) <= lag(rolling_mean(c.close, 20), 1)))";
    let others = [
        // Other forms.
        "rolling_mean(c.close, 5) > rolling_mean(c.close, 20) + 0.01",
        "(rolling_mean(c.close, 5) - rolling_mean(c.close, 20)) > 0.01",
        "rolling_mean(c.close, 5) / rolling_mean(c.close, 20) > 1.0001",
        "rolling_mean(c.close, 5) > rolling_mean(c.open, 20)",
        "rolling_mean(c.close, 5) >= rolling_mean(c.close, 20)",
        "rolling_mean(c.close, 5) > rolling_median(c.close, 20)",
        "(rolling_mean(c.close, 5) > rolling_mean(c.close, 20)) & (lag(rolling_mean(c.close, 5), 2) <= lag(rolling_mean(c.close, 20), 2))",
        "(rolling_mean(c.close, 5) > rolling_mean(c.close, 20)) & (lag(rolling_mean(c.close, 5), 1) < lag(rolling_mean(c.close, 20), 1))",
        "(rolling_mean(c.close, 5) > rolling_mean(c.close, 20)) & (c.hour == 9)",
        "(rolling_mean(c.close, 5) > rolling_mean(c.close, 20)) & (lag(rolling_mean(c.close, 20), 1) <= lag(rolling_mean(c.close, 5), 1))",
        "rolling_mean(c.close, 5) > c.close",
        "c.close",
    ];
    for other in others {
        // Alone, and beside a cross: the evaluator works both out.
        for texts in [vec![other], vec![cross, other], vec![other, cross]] {
            let programs: Vec<BarProgram> = texts
                .iter()
                .map(|t| {
                    BarProgram::compile(&format!("input primary c: fx_bar\n{t}"), &[])
                        .unwrap_or_else(|d| panic!("{t}: {d:?}"))
                })
                .collect();
            let refs: Vec<&BarProgram> = programs.iter().collect();
            reset_cross_stats();
            let mine = evaluate_bars(&refs, bars, &cal).unwrap();
            let got = cross_stats();
            assert_eq!(got.taken, 0, "{other}");
            assert_eq!(got.other_form, 1, "{other}");
            let theirs = by_evaluator(|| evaluate_bars(&refs, bars, &cal).unwrap());
            same(&mine, &theirs, other);
        }
    }
}

#[test]
fn the_prices_of_the_bars_the_means_are_of_are_read_as_the_evaluator_reads_them() {
    let _one = lock();
    let cal = JpDays::default();
    // The BID's and the ASK's closes, and the open (the middle of the two).
    for field in ["bid_close", "ask_close", "open", "bid_open"] {
        let (fast, slow) = (
            format!("rolling_mean(c.{field}, 5)"),
            format!("rolling_mean(c.{field}, 30)"),
        );
        let text = format!("(({fast} > {slow}) & (lag({fast}, 1) <= lag({slow}, 1)))");
        let program =
            BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[]).unwrap();
        for scene in scenes().iter().take(3) {
            let before = cross_stats();
            let mine = evaluate_bars(&[&program], &scene.bars, &cal).unwrap();
            assert_eq!(gained(before).taken, 1, "{field}");
            let theirs = by_evaluator(|| evaluate_bars(&[&program], &scene.bars, &cal).unwrap());
            same(&mine, &theirs, field);
        }
    }
}

/// The sums of a whole series are not held by the bound of a window: a price of 1e8 over 9,224
/// bars is past an i64 (and yen bitcoin, 1.8e7, over some 51,000 bars: 60,000 minutes are
/// about six weeks of a 1-minute frame). The integer road does not take them, with the reason
/// counted, and nothing wraps (the tests are built with the overflow checks on).
#[test]
fn a_series_whose_sums_pass_an_i64_is_the_evaluators_and_counted() {
    let _one = lock();
    let cal = JpDays::default();
    // (name, bars, windows tried). 1.8e7 passes a window's bound for (2, 3) so only the sums
    // of the series end it.
    let series = [
        (
            "price_1e8_9300_bars",
            bars_of(&walk(9_300, 100_000_000_000, 5, 0.001, 11), 0.002),
        ),
        (
            "price_1_8e7_60000_bars",
            bars_of(&walk(60_000, 18_000_000_000, 5, 0.001, 12), 0.002),
        ),
        (
            "price_1_5e7_70000_bars",
            bars_of(&walk(70_000, 15_000_000_000, 5, 0.001, 13), 0.002),
        ),
    ];
    for (name, bars) in &series {
        let n = bars.open_times.len();
        for (a, b) in [(2, 3), (5, 50), (3, 2)] {
            let programs = rules(a, b);
            let refs: Vec<&BarProgram> = programs.iter().collect();
            let whole = by_evaluator(|| evaluate_bars(&refs, bars, &cal).unwrap());
            let before = cross_stats();
            let mine = evaluate_bars(&refs, bars, &cal).unwrap();
            same(&mine, &whole, &format!("{name} {a}/{b} whole"));
            let got = gained(before);
            assert_eq!(
                (got.taken, got.too_large),
                (0, 1),
                "{name} {a}/{b}: {got:?}"
            );
            for from in [0, a.max(b), n / 2, n - 1] {
                let before = cross_stats();
                let cells = evaluate_frames_from(&refs, primary(bars), &[], &cal, from).unwrap();
                let cut: Vec<BarColumn> = whole
                    .iter()
                    .map(|c| BarColumn {
                        values: c.values[from..].to_vec(),
                        reasons: c.reasons[from..].to_vec(),
                    })
                    .collect();
                same(&cells, &cut, &format!("{name} {a}/{b} from {from}"));
                // The sums are of the bars read, from the first bar needed on: the tail of a
                // series that is short enough is taken (and is the evaluator's all the same).
                if from <= n / 2 {
                    assert_eq!(gained(before).taken, 0, "{name} {a}/{b} from {from}");
                }
            }
        }
    }
    // Sums that stay in range are still taken (a price of 3e5: 3e12 counts a bar).
    let near = bars_of(&walk(20_000, 300_000_000, 5, 0.001, 14), 0.002);
    let programs = rules(5, 50);
    let refs: Vec<&BarProgram> = programs.iter().collect();
    let before = cross_stats();
    let mine = evaluate_bars(&refs, &near, &cal).unwrap();
    assert_eq!(gained(before).taken, 1);
    same(
        &mine,
        &by_evaluator(|| evaluate_bars(&refs, &near, &cal).unwrap()),
        "price 3e5",
    );
}

/// Only the sums of the series end it: a price of 1e7 (1e14 counts a bar) with
/// the windows (2, 4) is under the window's bound (8e14 < 2^50), so nothing but the sum of the
/// whole series (an i64 is passed at the 92,234th bar, the road's own limit 2^62 at the
/// 46,117th) can send it back; the same series cut before that is taken.
#[test]
fn only_the_sum_of_the_series_sends_a_price_inside_the_windows_bound_back() {
    let _one = lock();
    let cal = JpDays::default();
    let programs = rules(2, 4);
    let refs: Vec<&BarProgram> = programs.iter().collect();
    let long = bars_of(&walk(100_000, 10_000_000_000, 5, 0.001, 21), 0.002);
    let bound = |bars: &FxBars| {
        let greatest = (0..bars.open_times.len())
            .map(|t| qrp_data::decimal::key(bars.as_ref().middle(3, t)).abs())
            .max()
            .unwrap();
        8 * greatest
    };
    assert!(bound(&long) < 1 << 50, "inside the windows' bound");
    let whole = by_evaluator(|| evaluate_bars(&refs, &long, &cal).unwrap());
    let before = cross_stats();
    let mine = evaluate_bars(&refs, &long, &cal).unwrap();
    same(&mine, &whole, "1e7 over 100,000 bars");
    let got = gained(before);
    assert_eq!(
        (
            got.taken,
            got.too_large,
            got.window,
            got.off_grid,
            got.short
        ),
        (0, 1, 0, 0, 0),
        "{got:?}"
    );
    // The first 40,000 bars: the same prices, sums under 2^62: taken, and the evaluator's.
    let cut = bars_of(
        &walk(100_000, 10_000_000_000, 5, 0.001, 21)[..40_000],
        0.002,
    );
    let theirs = by_evaluator(|| evaluate_bars(&refs, &cut, &cal).unwrap());
    let before = cross_stats();
    let mine = evaluate_bars(&refs, &cut, &cal).unwrap();
    same(&mine, &theirs, "1e7 over 40,000 bars");
    assert_eq!(gained(before).taken, 1);
}

/// Rules of several prices and several windows (one window in several pairs) worked out in one
/// evaluation, in any order: what the signs of a pair are held for (the price and the two
/// windows) tells them apart, and each rule is the evaluator's.
#[test]
fn rules_of_other_prices_and_windows_in_one_evaluation_keep_their_own_signs() {
    let _one = lock();
    let cal = JpDays::default();
    let mut bars = bars_of(&walk(3000, 150_000, 5, 0.001, 3), 0.004);
    for k in 0..4 {
        bars.bid[k] = walk(3000, 150_000, 5, 0.001, 30 + k as u64);
        bars.ask[k] = bars.bid[k]
            .iter()
            .enumerate()
            .map(|(t, b)| {
                format!("{:.5}", b + 0.001 * (1 + (t * 7 + k) % 5) as f64)
                    .parse()
                    .unwrap()
            })
            .collect();
    }
    let mut programs = Vec::new();
    for field in ["close", "bid_close", "ask_close", "open"] {
        for (a, b) in [(5, 20), (20, 50), (5, 50), (50, 5)] {
            let (fast, slow) = (
                format!("rolling_mean(c.{field}, {a})"),
                format!("rolling_mean(c.{field}, {b})"),
            );
            for text in [
                format!("(({fast} > {slow}) & (lag({fast}, 1) <= lag({slow}, 1)))"),
                format!("({fast} < {slow})"),
            ] {
                programs.push(
                    BarProgram::compile(&format!("input primary c: fx_bar\n{text}"), &[]).unwrap(),
                );
            }
        }
    }
    let mut stepped: Vec<usize> = (0..programs.len()).step_by(5).collect();
    stepped.extend((0..programs.len()).filter(|i| i % 5 != 0));
    let orders = [
        (0..programs.len()).collect::<Vec<_>>(),
        (0..programs.len()).rev().collect(),
        stepped,
    ];
    for order in orders {
        let refs: Vec<&BarProgram> = order.iter().map(|&i| &programs[i]).collect();
        let before = cross_stats();
        let mine = evaluate_bars(&refs, &bars, &cal).unwrap();
        assert_eq!(gained(before).taken, 1, "the integer road is taken");
        let theirs = by_evaluator(|| evaluate_bars(&refs, &bars, &cal).unwrap());
        same(&mine, &theirs, "prices and windows");
    }
}
