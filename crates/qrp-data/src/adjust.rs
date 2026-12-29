//! Split-adjusted values computed on read (`adj_*` in the DSL). They are never stored.
//!
//! `C_t` is the product of the instrument's `adjustment_factor` over every stored day up to
//! and including `t`; no factor after `t` is used. A NULL or absent factor counts as 1 and the
//! day is reported. `adj_price = price / C_t`, `adj_volume = volume * C_t`.

use std::borrow::Borrow;

use crate::date::Date;
use crate::relation::{BarColumns, Chunk, FactorColumns};

/// `C_t` for each price row of one instrument, in the order of the given chunks.
#[derive(Debug, PartialEq)]
pub struct CumulativeFactors {
    pub values: Vec<f64>,
    /// Days whose factor was NULL or absent and was taken as 1, ascending.
    pub assumed_one: Vec<Date>,
}

impl CumulativeFactors {
    /// `factors` must cover the instrument's whole history up to the last price day (its
    /// chunks from the first stored day), so that `C_t` includes every earlier factor.
    pub fn new<'a, P, F>(prices: P, factors: F) -> CumulativeFactors
    where
        P: IntoIterator,
        P::Item: Borrow<Chunk<'a>>,
        F: IntoIterator,
        F::Item: Borrow<Chunk<'a>>,
    {
        CumulativeFactors::resume(prices, factors, 1.0).0
    }

    /// `C_t` for the price rows of one window of days, from `product`, the product of every
    /// factor dated before the window (in date order). `factors` are the window's factor
    /// rows. Also returns the product with every factor row of the window, the `product`
    /// of the next window.
    pub fn resume<'a, P, F>(prices: P, factors: F, product: f64) -> (CumulativeFactors, f64)
    where
        P: IntoIterator,
        P::Item: Borrow<Chunk<'a>>,
        F: IntoIterator,
        F::Item: Borrow<Chunk<'a>>,
    {
        let mut factor_days = factors.into_iter().flat_map(|chunk| {
            let columns = FactorColumns::new(chunk.borrow());
            let factor = columns.adjustment_factor;
            columns
                .session_dates
                .iter()
                .enumerate()
                .map(move |(i, &day)| (day, factor.get(i)))
        });
        let mut next_factor = factor_days.next();
        let mut cumulative = product;
        let mut values = Vec::new();
        let mut assumed_one = Vec::new();
        for chunk in prices {
            for &day in BarColumns::new(chunk.borrow()).session_dates {
                let mut found = false;
                while let Some((factor_day, factor)) = next_factor.filter(|(d, _)| *d <= day) {
                    match factor {
                        Some(factor) => cumulative *= factor,
                        None => assumed_one.push(Date(factor_day)),
                    }
                    found |= factor_day == day;
                    next_factor = factor_days.next();
                }
                if !found {
                    assumed_one.push(Date(day));
                }
                values.push(cumulative);
            }
        }
        let cumulative_factors = CumulativeFactors {
            values,
            assumed_one,
        };
        // The factors after the window's last price row.
        while let Some((_, factor)) = next_factor {
            if let Some(factor) = factor {
                cumulative *= factor;
            }
            next_factor = factor_days.next();
        }
        (cumulative_factors, cumulative)
    }

    pub fn adjust_price(&self, row: usize, price: f64) -> f64 {
        price / self.values[row]
    }

    pub fn adjust_volume(&self, row: usize, volume: f64) -> f64 {
        volume * self.values[row]
    }
}
