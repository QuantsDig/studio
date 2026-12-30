//! A cross of two exponential means of a price of the bars is worked out once for each mean and told by
//! the sign of the difference (`eval/ema_cross.rs`): the cells are those of the evaluator, bit for bit
//! (the values and the reasons), in every scene, whatever the spans and the form of the rule; what is
//! not taken is counted.

use std::sync::Mutex;

use qrp_data::{FX_MINUTE_MICROS, FxBars, FxFrame};
use qrp_dsl::{
    BarColumn, BarProgram, FrameBars, JpDays, ema_stats, evaluate_bars, evaluate_frames_from,
    reset_ema_stats, use_ema_cross,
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
        Scene {
            name: "short",
            bars: bars_of(&walk(30, 150_000, 5, 0.001, 8), 0.002),
            taken: false,
        },
    ];
    let mut noisy = walk(n, 150_000, 5, 0.001, 6);
    for t in [700, 701, 1500, 2600] {
        noisy[t] += 1e-9;
    }
    scenes.push(Scene {
        name: "off_grid",
        bars: bars_of(&noisy, 0.002),
        taken: true,
    });
    let mut missing = walk(n, 150_000, 5, 0.001, 7);
    missing[1200] = f64::NAN;
    scenes.push(Scene {
        name: "nan",
        bars: bars_of(&missing, 0.002),
        taken: false,
    });
    scenes.push(Scene {
        name: "zero",
        bars: bars_of(&vec![0.0; n], 0.0),
        taken: true,
    });
    scenes
}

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

fn rules(a: usize, b: usize, start: &str) -> Vec<BarProgram> {
    rules_of("c.close", a, b, start)
}

/// The four rules of a cross of `ema(field, a)` and `ema(field, b)`.
fn rules_of(field: &str, a: usize, b: usize, start: &str) -> Vec<BarProgram> {
    let (fast, slow) = (
        format!("ema({field}, {a}{start})"),
        format!("ema({field}, {b}{start})"),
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
    use_ema_cross(false);
    let out = f();
    use_ema_cross(true);
    out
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
            for start in [", start=first", ", start=\"2024-01-02\""] {
                let programs = rules(a, b, start);
                let refs: Vec<&BarProgram> = programs.iter().collect();
                let whole = by_evaluator(|| evaluate_bars(&refs, bars, &cal).unwrap());
                reset_ema_stats();
                let mine = evaluate_bars(&refs, bars, &cal).unwrap();
                same(
                    &mine,
                    &whole,
                    &format!("{} {a}/{b}{start} whole", scene.name),
                );
                let stats = ema_stats();
                taken_somewhere += stats.taken;
                if scene.taken && stats.taken == 0 && a.max(b) + 2 < n {
                    eprintln!("not taken: {} {a}/{b}{start}: {stats:?}", scene.name);
                }
                for from in [0, 1, a.max(b), n / 2, n] {
                    let cells =
                        evaluate_frames_from(&refs, primary(bars), &[], &cal, from).unwrap();
                    let theirs = by_evaluator(|| {
                        evaluate_frames_from(&refs, primary(bars), &[], &cal, from).unwrap()
                    });
                    same(
                        &cells,
                        &theirs,
                        &format!("{} {a}/{b}{start} from {from}", scene.name),
                    );
                }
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
    }
    assert!(taken_somewhere > 0);
}

/// Rules of the same price and spans whose `start`s differ are not the same cross: each is told by the
/// means of its own `start` (the signs are held for the pair of spans *and* the start).
#[test]
fn rules_of_the_same_spans_and_other_starts_keep_their_own_signs() {
    let _one = lock();
    let cal = JpDays::default();
    let bars = bars_of(&walk(3000, 150_000, 5, 0.001, 1), 0.002);
    for (a, b) in [(30, 600), (5, 20), (2, 3)] {
        let mut programs = rules(a, b, ", start=first");
        programs.extend(rules(a, b, ", start=\"2024-01-02\""));
        // The other order, and three starts at once.
        let mut reversed = rules(a, b, ", start=\"2024-01-02\"");
        reversed.extend(rules(a, b, ", start=first"));
        reversed.extend(rules(a, b, ", start=\"2024-01-03\""));
        for set in [&programs, &reversed] {
            let refs: Vec<&BarProgram> = set.iter().collect();
            let whole = by_evaluator(|| evaluate_bars(&refs, &bars, &cal).unwrap());
            reset_ema_stats();
            let mine = evaluate_bars(&refs, &bars, &cal).unwrap();
            same(&mine, &whole, &format!("mixed starts {a}/{b}"));
            assert_eq!(
                ema_stats().taken,
                1,
                "mixed starts {a}/{b}: the road is taken"
            );
        }
    }
}

/// Every input of a mean is part of what its signs are held for: the price, the spans (one span in
/// several pairs), the `start`. Worked out together in one evaluation, in any order, each rule is still
/// the evaluator's.
#[test]
fn every_input_of_a_mean_tells_its_signs_apart() {
    let _one = lock();
    let cal = JpDays::default();
    // Each of the four prices (open, high, low, close) is a walk of its own, and the ASK is the BID
    // and a spread that is not the same at every bar, so that no two prices tell the same signs.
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
    for field in ["c.close", "c.bid_close", "c.ask_close", "c.open"] {
        for start in [
            ", start=first",
            ", start=\"2024-01-02\"",
            ", start=\"2024-01-03\"",
        ] {
            for (a, b) in [(5, 20), (20, 50), (5, 50), (50, 5)] {
                programs.extend(rules_of(field, a, b, start));
            }
        }
    }
    let mut orders: Vec<Vec<usize>> = vec![(0..programs.len()).collect()];
    orders.push((0..programs.len()).rev().collect());
    // An order that is neither: every seventh rule first.
    let mut stepped: Vec<usize> = (0..programs.len()).step_by(7).collect();
    stepped.extend((0..programs.len()).filter(|i| i % 7 != 0));
    orders.push(stepped);
    for order in orders {
        let refs: Vec<&BarProgram> = order.iter().map(|&i| &programs[i]).collect();
        let whole = by_evaluator(|| evaluate_bars(&refs, &bars, &cal).unwrap());
        reset_ema_stats();
        let mine = evaluate_bars(&refs, &bars, &cal).unwrap();
        same(&mine, &whole, "every input");
        assert_eq!(ema_stats().taken, 1, "the road is taken");
    }
}
