//! The trades of a position of one lot, followed by the book (docs/spec/qql.md 2.11d), are
//! what the position followed before it gave: 300 random series, every combination of exit,
//! stop, take-profit, the levels looked at by the close, trailing, breakeven, most bars and
//! limit entries. The expected values were taken from `fx_trial` before the book followed
//! its positions (every field of each trade hashed with the digits of its floats), and they
//! change only when a rule of the trial changes on purpose.
//!
//! With one side only (18,163 trades) the values are those from before a position turned over
//! (rule 4b of 2.11): nothing else changed. With both sides they are those with it: a close of
//! the whole position and the entry the other way at the same open.

use qrp_data::FxBars;
use qrp_qql::fx_trial::{Distance, Limit, Quote, Signals, simulate};

/// How many trades the 300 series come to with one side, and the hash of their fields.
const ONE_SIDE: (usize, u64) = (18_163, 10449745990962918610);
/// The same with both sides (a position turned over).
const BOTH_SIDES: (usize, u64) = (31_594, 8737313394864245555);

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[test]
fn one_lot_followed_by_the_book_is_the_position_of_before() {
    assert_eq!(followed(false), ONE_SIDE);
    assert_eq!(followed(true), BOTH_SIDES);
}

fn followed(both: bool) -> (usize, u64) {
    let mut hash: u64 = 1469598103934665603;
    let mut total = 0usize;
    for seed in 1..=300u64 {
        let mut rng = Rng(seed * 7919 + 13);
        let n = 600;
        let mut bars = FxBars::default();
        let mut price = 100.0;
        for i in 0..n {
            let open = price;
            let mv = (rng.next() - 0.5) * 0.02 * price;
            let close = open + mv;
            let high = open.max(close) * (1.0 + rng.next() * 0.004);
            let low = open.min(close) * (1.0 - rng.next() * 0.004);
            let spread = 0.01;
            bars.open_times.push(i as i64 * 60_000_000);
            bars.minutes.push(1);
            for (k, v) in [open, high, low, close].into_iter().enumerate() {
                bars.bid[k].push(v - spread / 2.0);
                bars.ask[k].push(v + spread / 2.0);
            }
            price = close;
        }
        let col = |p: f64, rng: &mut Rng| -> Vec<f64> {
            (0..n)
                .map(|_| {
                    if rng.next() < p {
                        1.0
                    } else if rng.next() < 0.03 {
                        f64::NAN
                    } else {
                        0.0
                    }
                })
                .collect()
        };
        let entry = [col(0.06, &mut rng), col(0.06, &mut rng)];
        let exit = [col(0.05, &mut rng), col(0.05, &mut rng)];
        let var: Vec<f64> = (0..n).map(|_| 0.002 + rng.next() * 0.01).collect();
        let pick = |rng: &mut Rng| rng.next();
        let flags: Vec<f64> = (0..12).map(|_| pick(&mut rng)).collect();
        let dist = |on: bool, col: bool, fixed: f64| -> Option<Distance> {
            on.then(|| {
                if col {
                    Distance::Column(&var)
                } else {
                    Distance::Fixed(fixed)
                }
            })
        };
        let side = |s: usize| Signals {
            lots: None,
            entry: &entry[s],
            exit: (flags[0] < 0.7).then_some(&exit[s][..]),
            packed: None,
            stop: dist(flags[1] < 0.8, flags[2] < 0.3, 0.006),
            take: dist(flags[3] < 0.7, flags[4] < 0.3, 0.008),
            stop_close: dist(flags[5] < 0.3, false, 0.004),
            take_close: dist(flags[6] < 0.3, false, 0.012),
            trail: dist(flags[7] < 0.4, flags[8] < 0.5, 0.005),
            breakeven: dist(flags[9] < 0.4, false, 0.004),
            step: if flags[10] < 0.3 { 0.0005 } else { 0.0 },
            max_bars: (flags[11] < 0.5).then_some(40),
            limit: (seed % 3 == 0).then_some(Limit {
                from: Quote::Mid,
                offset: Distance::Fixed(0.001),
                stop: false,
                beyond: 0.0,
                bars: 5,
            }),
            once: None,
            once_from: None,
        };
        let sides = [Some(side(0)), both.then(|| side(1))];
        for slippage in [0.0, 0.0002] {
            let (trades, open, counts) = simulate(&bars, sides, slippage, 0..n);
            total += trades.len();
            // The stop orders' counts came after the hash was pinned; none is placed here.
            assert_eq!((counts.stop_orders, counts.stop_unfilled), (0, 0));
            let counts = format!("{counts:?}").replace(", stop_orders: 0, stop_unfilled: 0", "");
            let mut text = format!("{open:?}{counts}");
            for t in &trades {
                text += &format!(
                    "{:?}|{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{}|{:?};",
                    t.side,
                    t.entry_bar,
                    t.entry_price,
                    t.exit_bar,
                    t.exit_price,
                    t.reason,
                    t.stop,
                    t.take,
                    t.order,
                    t.moved,
                    t.fee,
                    t.carry,
                    t.by_limit,
                    t.decided_bar
                );
            }
            for b in text.bytes() {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(1099511628211);
            }
        }
    }
    (total, hash)
}
