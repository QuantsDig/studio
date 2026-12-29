//! Decimal amounts and share conversion ratios (quantity-engine.md §4.3, §4.5).

use std::str::FromStr;

use rust_decimal::Decimal;

use crate::EngineError;

/// The decimal of a Data Plane float: its shortest round-trip decimal representation
/// (the digits Python's `str(float)` writes).
pub(crate) fn decimal(value: f64) -> Result<Decimal, EngineError> {
    if !value.is_finite() {
        return Err(EngineError::Arithmetic);
    }
    Decimal::from_str(&format!("{value}")).map_err(|_| EngineError::Arithmetic)
}

/// The float of a decimal amount, correctly rounded.
pub(crate) fn float(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}

pub(crate) fn checked(value: Option<Decimal>) -> Result<Decimal, EngineError> {
    value.ok_or(EngineError::Arithmetic)
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

/// The fraction closest to `n / d` (positive, in lowest terms) whose denominator is at
/// most `max`, as Python's `Fraction.limit_denominator` chooses it.
fn limit_denominator(n: i128, d: i128, max: i128) -> (i128, i128) {
    if d <= max {
        return (n, d);
    }
    let (mut p0, mut q0, mut p1, mut q1) = (0i128, 1i128, 1i128, 0i128);
    let (mut num, mut den) = (n, d);
    loop {
        let a = num / den;
        let q2 = q0 + a * q1;
        if q2 > max {
            break;
        }
        (p0, q0, p1, q1) = (p1, q1, p0 + a * p1, q2);
        (num, den) = (den, num - a * den);
    }
    let k = (max - q0) / q1;
    let lower = (p0 + k * p1, q0 + k * q1);
    let upper = (p1, q1);
    // |p/q - n/d| = |p·d - n·q| / (q·d); compare the two candidates without division.
    let distance = |(p, q): (i128, i128)| (p * d - n * q).abs();
    if distance(upper) * lower.1 <= distance(lower) * upper.1 {
        upper
    } else {
        lower
    }
}

/// New shares per held share for a provider factor (`1/factor`), as the nearest ratio with
/// a denominator of at most 1000 within a relative difference of 1e-5.
pub fn share_ratio(factor: f64) -> Result<(u64, u64), EngineError> {
    let not_a_ratio = EngineError::ShareFactorNotARatio { factor };
    let value = decimal(factor).map_err(|_| not_a_ratio.clone())?;
    if value <= Decimal::ZERO {
        return Err(not_a_ratio);
    }
    // factor = m / 10^s, so 1/factor = 10^s / m.
    let m = value.mantissa();
    let s = 10i128.pow(value.scale());
    let g = gcd(s, m);
    let (n, d) = (s / g, m / g);
    let (p, q) = limit_denominator(n, d, 1000);
    // |n/d - p/q| > (p/q)·1e-5  ⇔  |n·q - p·d|·10^5 > p·d
    if (n * q - p * d).abs() * 100_000 > p * d {
        return Err(not_a_ratio);
    }
    Ok((
        u64::try_from(p).map_err(|_| not_a_ratio.clone())?,
        u64::try_from(q).map_err(|_| not_a_ratio)?,
    ))
}

/// A conversion of the shares held at a session's open (a split or a consolidation): `p` new
/// shares for `q` held, the nearest ratio of a provider factor ([`share_ratio`]). The engine
/// and the paths that follow a position without it (QQL's `exit_return` and the `instruments`
/// overview) convert by it, so that they agree to the bit: shares are cut off whole, prices are
/// restated in decimal, extremes and per-share values by the float `q / p`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareConversion {
    pub p: u64,
    pub q: u64,
}

impl ShareConversion {
    /// The conversion a session's `factor` makes; `None` when the shares do not change
    /// (`p == q`).
    pub fn of(factor: f64) -> Result<Option<ShareConversion>, EngineError> {
        let (p, q) = share_ratio(factor)?;
        Ok((p != q).then_some(ShareConversion { p, q }))
    }

    /// `quantity` shares converted: the whole new shares and what is left over (in units of
    /// `1 / q` new shares).
    pub fn shares(self, quantity: u64) -> (u128, u64) {
        let scaled = u128::from(quantity) * u128::from(self.p);
        (
            scaled / u128::from(self.q),
            (scaled % u128::from(self.q)) as u64,
        )
    }

    /// `price` per new share, in decimal: `price · q / p`.
    pub fn price(self, price: Decimal) -> Option<Decimal> {
        price
            .checked_mul(Decimal::from(self.q))
            .and_then(|v| v.checked_div(Decimal::from(self.p)))
    }

    /// The factor a price per share held as a float (an extreme, a snapshot) is multiplied by.
    pub fn per_share(self) -> f64 {
        self.q as f64 / self.p as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_follow_the_provider_rounding() {
        assert_eq!(share_ratio(0.5), Ok((2, 1)));
        assert_eq!(share_ratio(0.333333), Ok((3, 1)));
        assert_eq!(share_ratio(0.25), Ok((4, 1)));
        assert_eq!(share_ratio(2.0), Ok((1, 2)));
        assert_eq!(share_ratio(1.0), Ok((1, 1)));
        assert_eq!(share_ratio(0.37), Ok((100, 37)));
        assert_eq!(
            share_ratio(1000.5),
            Err(EngineError::ShareFactorNotARatio { factor: 1000.5 })
        );
    }

    #[test]
    fn limit_denominator_matches_python() {
        // Fraction(3141592653589793, 10**15).limit_denominator(1000) == Fraction(355, 113)
        assert_eq!(
            limit_denominator(3_141_592_653_589_793, 1_000_000_000_000_000, 1000),
            (355, 113)
        );
        // Fraction(1000000, 333333).limit_denominator(1000) == Fraction(3, 1)
        assert_eq!(limit_denominator(1_000_000, 333_333, 1000), (3, 1));
    }

    #[test]
    fn floats_convert_through_their_shortest_decimal() {
        assert_eq!(decimal(120.12).unwrap().to_string(), "120.12");
        assert_eq!(
            decimal(0.1 + 0.2).unwrap().to_string(),
            "0.30000000000000004"
        );
        assert_eq!(float(Decimal::from_str("2943.04").unwrap()), 2943.04);
    }
}
