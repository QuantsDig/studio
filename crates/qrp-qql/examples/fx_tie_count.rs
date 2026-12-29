//! Counts, over the 1-minute bars of a data root, the bars where two moving means of the
//! middle close are the same number (an exact tie) and what the `f64` comparison says there
//! (旧番号 1384). Reads only: it opens the data root's current view as any query does (the shared
//! lock files of a reader are the one thing written) and writes nothing else.
//!
//! ```text
//! cargo run --release -p qrp-qql --example fx_tie_count -- <data-root> <PAIR> <scale> [fast:slow ...]
//! ```
//! `scale` is how many of the pair's least steps are in one unit of price (USD_JPY 1000: a
//! step of 0.001; EUR_USD 100000). The prices must be whole counts of the step: the number
//! of bars where BID or ASK (open or close) is not is printed (`not_whole`), and the bars of
//! those are left out of the counts of ties. Without pairs of means it counts 5:20, 20:100
//! and 3:12.
//!
//! Output, one line per pair of means, `TIES|…`:
//! - `defined`: bars with both means defined. `ties`: bars where the exact means are equal
//!   (`Sf * Ls == Ss * Lf`, sums of twice the middle in counts, `i128`).
//! - `one_value`: ties whose slow window (the fast is inside it) is one value bit for bit
//!   (the mean is then that value: dsl.md `rolling_mean`). `different_values`: the others.
//! - `f64_gt` / `f64_lt` / `f64_eq`: what the engine's `fast > slow` / `fast < slow` / neither
//!   says on those ties, by class. The means are worked out here as the engine did before
//!   旧番号 1384 (the window summed oldest first, divided by its length, one value giving itself),
//!   so these three count what that arithmetic said. The engine now gives the `f64` nearest
//!   to the exact mean for prices that are decimals (qrp-data `decimal`), where every tie is
//!   `==`: `fx_exact_reference` pins that against the integers.

use qrp_data::{DataPlane, FxFrame};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: fx_tie_count <data-root> <PAIR> <scale> [fast:slow ...]");
        std::process::exit(2);
    }
    let scale: f64 = args[2].parse().expect("scale");
    let pairs: Vec<(usize, usize)> = if args.len() > 3 {
        args[3..]
            .iter()
            .map(|a| {
                let (f, s) = a.split_once(':').expect("fast:slow");
                (f.parse().expect("fast"), s.parse().expect("slow"))
            })
            .collect()
    } else {
        vec![(5, 20), (20, 100), (3, 12)]
    };
    let view = DataPlane::new(std::path::Path::new(&args[0]))
        .open_view()
        .expect("open the view");
    let bars = view.fx_bars(&args[1], FxFrame::M1, i64::MIN, i64::MAX, 0);
    let n = bars.open_times.len();
    // Twice the middle close, in counts of the step (`None` where a price is not whole), and
    // the middle as the engine works it out.
    let whole = |v: f64| {
        let c = (v * scale).round();
        ((c / scale) == v || (v * scale - c).abs() < 1e-6).then_some(c as i64)
    };
    let mut doubled = Vec::with_capacity(n);
    let mut not_whole = 0u64;
    for t in 0..n {
        let (b, a) = (bars.bid[3][t], bars.ask[3][t]);
        let all = [bars.bid[0][t], bars.ask[0][t], b, a].map(whole);
        if all.iter().any(Option::is_none) {
            not_whole += 1;
        }
        doubled.push(match (whole(b), whole(a)) {
            (Some(x), Some(y)) => Some(x + y),
            _ => None,
        });
    }
    let middle: Vec<f64> = (0..n)
        .map(|t| (bars.bid[3][t] + bars.ask[3][t]) / 2.0)
        .collect();
    println!(
        "TIES|pair={}|bars={n}|scale={scale}|not_whole={not_whole}",
        args[1]
    );
    for (fast, slow) in pairs {
        let mean = |t: usize, len: usize| -> f64 {
            let w = &middle[t + 1 - len..=t];
            if w.iter().all(|v| v.to_bits() == w[0].to_bits()) {
                w[0]
            } else {
                w.iter().sum::<f64>() / len as f64
            }
        };
        let (mut defined, mut ties) = (0u64, 0u64);
        let mut one = [0u64; 4]; // ties, f64 >, f64 <, f64 ==
        let mut different = [0u64; 4];
        for t in slow.max(fast) - 1..n {
            // Both windows whole, every count whole.
            let window = |len: usize| {
                doubled[t + 1 - len..=t]
                    .iter()
                    .copied()
                    .sum::<Option<i64>>()
            };
            let (Some(sf), Some(ss)) = (window(fast), window(slow)) else {
                continue;
            };
            defined += 1;
            let diff = sf as i128 * slow as i128 - ss as i128 * fast as i128;
            if diff != 0 {
                continue;
            }
            ties += 1;
            let (f, s) = (mean(t, fast), mean(t, slow));
            let class = if middle[t + 1 - slow..=t]
                .iter()
                .all(|v| v.to_bits() == middle[t].to_bits())
            {
                &mut one
            } else {
                &mut different
            };
            class[0] += 1;
            class[if f > s {
                1
            } else if f < s {
                2
            } else {
                3
            }] += 1;
        }
        println!(
            "TIES|pair={}|fast={fast}|slow={slow}|defined={defined}|ties={ties}|one_value={}|one_value_f64_gt={}|one_value_f64_lt={}|one_value_f64_eq={}|different_values={}|different_values_f64_gt={}|different_values_f64_lt={}|different_values_f64_eq={}",
            args[1],
            one[0],
            one[1],
            one[2],
            one[3],
            different[0],
            different[1],
            different[2],
            different[3]
        );
    }
}
