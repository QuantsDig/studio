//! Prices that are decimals of a fixed grid (a rate quoted to its tick, a stock's close to a
//! tenth of a yen), and what is exact about them.
//!
//! A price read from its decimal text is the `f64` nearest to that decimal. Where it is, the
//! price is a whole count of [`SCALE`]ths, and sums of counts are exact where sums of the
//! `f64`s are not: two means of the same number (7 prices at 0.001 and 10 at 0.001, summed
//! differently) are then the same `f64`, and not one or two units in the last place apart,
//! where a comparison of them is decided by rounding.

/// The grid: whole counts of this fraction of a yen (or a dollar).
pub const SCALE: f64 = 1e7;

/// What [`key`] gives for a value that is not on the grid.
pub const OFF: i64 = i64::MIN;

/// 1.5 × 2^52: adding and taking it away rounds a number below 2^51 to the nearest integer
/// (no instruction beyond SSE2, so a loop of [`key`]s can be vectorized).
const MAGIC: f64 = 6_755_399_441_055_744.0;

/// `v` as a count of [`SCALE`]ths when it is the `f64` nearest to that decimal, else [`OFF`].
#[inline(always)]
pub fn key(v: f64) -> i64 {
    let scaled = v * SCALE;
    let count = (scaled + MAGIC) - MAGIC;
    if scaled.abs() < 2.0e15 && count / SCALE == v {
        count as i64
    } else {
        OFF
    }
}

/// `v` as a count of [`SCALE`]ths when it is the `f64` nearest to that decimal, else `None`.
#[inline]
pub fn count(v: f64) -> Option<i64> {
    let k = key(v);
    (k != OFF).then_some(k)
}

/// The middle of two prices: the `f64` nearest to the mean of their decimals when both are
/// decimals of the grid, else `(a + b) / 2` as it always was (a price with float noise in it,
/// `149.89000000000001`, is not moved).
#[inline]
pub fn middle(a: f64, b: f64) -> f64 {
    // The counts as floats (exact: below 2^51), checked by the two divisions that give the
    // values back, and summed as floats (below 2^53, so exact): as [`key`] of each and the
    // sum of the two as integers, with no conversion between.
    let (sa, sb) = (a * SCALE, b * SCALE);
    let (ca, cb) = ((sa + MAGIC) - MAGIC, (sb + MAGIC) - MAGIC);
    if ca / SCALE == a && cb / SCALE == b && sa.abs().max(sb.abs()) < 2.0e15 {
        let sum = ca + cb;
        if sum != 0.0 {
            return sum / (2.0 * SCALE);
        }
    }
    (a + b) / 2.0
}

/// The middle high (`high`) or low of a bar when the prices it is made of are all decimals of
/// the grid, worked out in integers (units of half a count): the plain middle, kept within
/// half the narrower spread of the open's and the close's of the BID's high (the ASK's low) and
/// outside the open and the close, as `FxBarsRef::middle` works it out with floats, where a
/// bound that is the plain middle in the decimals could be a unit in the last place away from
/// it and win. `None` when a price is off the grid: the floats then.
#[allow(clippy::too_many_arguments)]
pub fn clamped_middle(
    high: bool,
    (bid_open, ask_open): (f64, f64),
    (bid_close, ask_close): (f64, f64),
    (bid, ask): (f64, f64),
) -> Option<f64> {
    let keys = [
        key(bid_open),
        key(ask_open),
        key(bid_close),
        key(ask_close),
        key(bid),
        key(ask),
    ];
    if keys.contains(&OFF) {
        return None;
    }
    let [kbo, kao, kbc, kac, kb, ka] = keys;
    // Half-counts: a count is two of them, the half of a spread of n counts is n.
    let half = (kao - kbo).min(kac - kbc).max(0);
    let (open, close, middle) = (kbo + kao, kbc + kac, kb + ka);
    let value = if high {
        middle.min(2 * kb + half).max(open).max(close)
    } else {
        middle.max(2 * ka - half).min(open).min(close)
    };
    (value.unsigned_abs() < 1 << 53).then(|| value as f64 / (2.0 * SCALE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counts_of_decimals_read_from_text_are_the_decimals() {
        for text in ["150.123", "150.1235", "1.10001", "0.001", "1234567.8"] {
            let v: f64 = text.parse().unwrap();
            let c = count(v).unwrap();
            assert_eq!(c as f64 / SCALE, v, "{text}");
        }
        assert_eq!(count(0.1 + 0.2), None);
        assert_eq!(count(f64::NAN), None);
        assert_eq!(count(1e300), None);
    }

    #[test]
    fn the_middle_is_the_decimal_nearest_to_the_mean() {
        let (bid, ask): (f64, f64) = ("150.123".parse().unwrap(), "150.126".parse().unwrap());
        assert_eq!(middle(bid, ask), "150.1245".parse::<f64>().unwrap());
        // Off the grid, and not near a half-count: as it was.
        assert_eq!(
            middle(1.234_567_890_12, 2.0),
            (1.234_567_890_12 + 2.0) / 2.0
        );
        // Of the counts of a tick of 0.001 and of 0.00001, every pair: the decimal nearest to
        // the mean of the decimals (a count over the grid of halves, one division).
        for (tick, base) in [(1000.0, 150_000i64), (100_000.0, 110_000)] {
            for i in 0..4000i64 {
                let (a, b) = (
                    base + (i * 7919) % 900 - 450,
                    base + (i * 104_729) % 900 - 450,
                );
                let want = (a + b) as f64 / (2.0 * tick);
                assert_eq!(
                    middle(a as f64 / tick, b as f64 / tick),
                    want,
                    "{a} {b} {tick}"
                );
            }
        }
    }

    /// The middle as it is worked out with [`key`] of each and an integer sum, over prices of
    /// the grid, prices with float noise, zeros, huge and not-a-number ones.
    #[test]
    fn the_middle_is_the_one_made_of_the_keys_of_its_two_prices() {
        let by_keys = |a: f64, b: f64| {
            let (x, y) = (key(a), key(b));
            if x != OFF && y != OFF {
                let sum = x + y;
                if sum != 0 && sum.unsigned_abs() < 1 << 53 {
                    return sum as f64 / (2.0 * SCALE);
                }
            }
            (a + b) / 2.0
        };
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let special = [
            0.0,
            -0.0,
            f64::NAN,
            f64::INFINITY,
            -1e300,
            1e300,
            1.5e8,
            -149.5,
        ];
        for i in 0..200_000u64 {
            let tick = [1e3, 1e5, 1e7, 10.0][next(4) as usize];
            let price = |next: &mut dyn FnMut(u64) -> u64| {
                let v = (next(3_000_000) as f64 - 1_000_000.0) / tick;
                match next(10) {
                    0 => v + 1e-13 * (next(5) as f64 - 2.0),
                    1 => special[next(8) as usize],
                    _ => v,
                }
            };
            let (a, b) = (price(&mut next), price(&mut next));
            let (got, want) = (middle(a, b), by_keys(a, b));
            assert!(
                got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                "{i}: {a:e} {b:e}: {got:e} {want:e}"
            );
        }
    }

    #[test]
    fn the_clamped_middle_is_the_floats_one_to_a_few_units_in_the_last_place() {
        // The same rule written with floats (`FxBarsRef::middle`), over counts of 0.001.
        let float = |high: bool, o: (f64, f64), c: (f64, f64), v: (f64, f64)| {
            let (open, close) = ((o.0 + o.1) / 2.0, (c.0 + c.1) / 2.0);
            let half = (o.1 - o.0).min(c.1 - c.0).max(0.0) / 2.0;
            if high {
                ((v.0 + v.1) / 2.0).min(v.0 + half).max(open).max(close)
            } else {
                ((v.0 + v.1) / 2.0).max(v.1 - half).min(open).min(close)
            }
        };
        let price = |count: i64| count as f64 / 1000.0;
        let mut clamped = 0;
        for i in 0..6000i64 {
            let base = 150_000 + (i * 7919) % 400 - 200;
            let spread = |k: i64| 1 + (i * k) % 5;
            let (bo, bc) = (base, base + (i * 31) % 9 - 4);
            let (so, sc) = (spread(3), spread(7));
            let (bh, sh) = (base.max(bc) + (i * 13) % 6, spread(11));
            let (bl, sl) = (base.min(bc) - (i * 17) % 6, spread(5));
            for (high, b, s) in [(true, bh, sh), (false, bl, sl)] {
                let (o, c, v) = (
                    (price(bo), price(bo + so)),
                    (price(bc), price(bc + sc)),
                    (price(b), price(b + s)),
                );
                let exact = clamped_middle(high, o, c, v).unwrap();
                let floats = float(high, o, c, v);
                assert!(
                    (exact - floats).abs() <= 4.0 * f64::EPSILON * floats.abs(),
                    "{i} {exact} {floats}"
                );
                clamped += usize::from((exact - (v.0 + v.1) / 2.0).abs() > 1e-9);
            }
        }
        assert!(clamped > 500, "the bounds are used in some: {clamped}");
        // Off the grid: the floats.
        assert_eq!(
            clamped_middle(true, (1.0, 1.1), (1.0, 1.1), (0.1 + 0.2, 1.0)),
            None
        );
    }
}
