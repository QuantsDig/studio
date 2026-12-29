//! The grade of a Strategy's Entry and Exit apart (docs/spec/qql.md §2.8, `grade`): what
//! `instruments` shows beside the distribution of E, so that the Entry and the Exit can be
//! looked at one at a time. Nothing here judges (no label, no threshold): it measures and
//! shows.
//!
//! * Entry, apart from the Exit: every day the Entry held for a qualified instrument (held or
//!   not, whatever the Exit says) is a sample, bought at the next open as `fwd_return(h)` is
//!   (qql.md §2.1): the return after `h` sessions, the worst and best the position was
//!   (`fwd_min_return`, `fwd_max_return`), the gap from the signal day's close to that open
//!   (`open_gap`), and each return minus the average of the same day's qualified instruments
//!   (what a random pick of that day gives on average).
//! * Exit, with the Entry fixed: the trades the followed run made (their buys are the
//!   Entry's), each also sold at the open `h` sessions after its fill, or held to the last
//!   close, and what the instrument did after the real sale.
//!
//! Prices are adjusted and costs are those of the run (the commission and the slippage of the
//! fills; the Entry's own measures take none). The values are collected as the days stream
//! past, with a ring of the last sessions, so nothing the size of the instrument-days is kept:
//! the Entry's samples go into [`Summary`], which keeps every value while there are few and
//! bins them beyond that.

use std::collections::VecDeque;

use qrp_data::Date;
use serde_json::{Value, json};

use crate::portfolio::{distribution, number, share};

/// The sessions after the signal day (Entry) or the fill (Exit) the grade looks at.
pub(crate) const HORIZONS: [usize; 4] = [3, 5, 10, 20];
const LONGEST: usize = 20;

/// Values kept as they are; past this many a [`Summary`] bins them.
const RAW_CAP: usize = 8192;
/// A bin is one `2^-SUB`-th of an octave of |v| wide (0.4% of the value), read off the bits of
/// the float; |v| under `LOW` falls in the middle bin, over `HIGH` in the last.
const SUB: u32 = 8;
const SHIFT: u32 = 52 - SUB;
const LOW: f64 = 1e-6;
const HIGH: f64 = 1e6;

/// The bins of one sign, and the middle one for what is under `LOW`.
fn octave_bins() -> usize {
    ((HIGH.to_bits() >> SHIFT) - (LOW.to_bits() >> SHIFT) + 1) as usize
}

/// The distribution of a stream of values in a bounded memory: the count, mean, extremes and
/// the share above 0 are exact; the quantiles are exact up to `RAW_CAP` values and, beyond,
/// those of the bin they fall in (its middle).
#[derive(Default)]
struct Summary {
    n: u64,
    sum: f64,
    min: f64,
    max: f64,
    positive: u64,
    raw: Vec<f64>,
    bins: Vec<u32>,
}

impl Summary {
    /// The bin of `v`: the middle one for a value near 0, then one per `2^-SUB` of an octave
    /// of |v|, upward for a positive value and downward for a negative one.
    fn bin(v: f64) -> usize {
        let middle = octave_bins();
        let m = v.abs();
        if m < LOW {
            return middle;
        }
        let k = (m.min(HIGH).to_bits() >> SHIFT) - (LOW.to_bits() >> SHIFT);
        if v > 0.0 {
            middle + 1 + k as usize
        } else {
            middle - 1 - k as usize
        }
    }

    /// The middle of bin `at`.
    fn middle_of(at: usize) -> f64 {
        let middle = octave_bins();
        if at == middle {
            return 0.0;
        }
        let k = (at.abs_diff(middle) - 1) as u64 + (LOW.to_bits() >> SHIFT);
        let (low, high) = (f64::from_bits(k << SHIFT), f64::from_bits((k + 1) << SHIFT));
        let value = (low + high) / 2.0;
        if at > middle { value } else { -value }
    }

    fn add(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        if self.n == 0 {
            (self.min, self.max) = (v, v);
        }
        self.n += 1;
        self.sum += v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.positive += u64::from(v > 0.0);
        if self.bins.is_empty() {
            self.raw.push(v);
            if self.raw.len() > RAW_CAP {
                self.bins = vec![0; 2 * octave_bins() + 1];
                for v in std::mem::take(&mut self.raw) {
                    self.bins[Self::bin(v)] += 1;
                }
            }
        } else {
            self.bins[Self::bin(v)] += 1;
        }
    }

    fn mean(&self) -> f64 {
        if self.n == 0 {
            f64::NAN
        } else {
            self.sum / self.n as f64
        }
    }

    /// The value of the sample at `rank` (0 the smallest), from the bins: the extremes exactly, any
    /// other as the middle of its bin.
    fn at_rank(&self, rank: u64) -> f64 {
        if rank == 0 {
            return self.min;
        }
        if rank + 1 >= self.n {
            return self.max;
        }
        let mut seen = 0_u64;
        for (at, count) in self.bins.iter().enumerate() {
            seen += u64::from(*count);
            if seen > rank {
                return Self::middle_of(at).clamp(self.min, self.max);
            }
        }
        self.max
    }

    /// The `q` quantile, from the bins, as [`distribution`] takes it: between the values at the ranks
    /// either side of `q * (n - 1)`, in proportion (a single rank would be off by the whole step at a
    /// step of the distribution).
    fn binned(&self, q: f64) -> f64 {
        let pos = q * (self.n - 1) as f64;
        let lo = pos.floor() as u64;
        let hi = (lo + 1).min(self.n - 1);
        let (below, above) = (self.at_rank(lo), self.at_rank(hi));
        below + (above - below) * (pos - lo as f64)
    }

    fn json(&self) -> Value {
        if self.bins.is_empty() {
            return distribution(&self.raw);
        }
        json!({
            "count": self.n,
            "mean": self.mean(),
            "min": self.min,
            "p05": self.binned(0.05),
            "p25": self.binned(0.25),
            "median": self.binned(0.5),
            "p75": self.binned(0.75),
            "p95": self.binned(0.95),
            "max": self.max,
            "positive": share(self.positive as usize, self.n as usize),
            "binned": true,
        })
    }
}

/// What the grade keeps of a session: the opens (to enter at), who was qualified, and how many
/// the Entry held for.
struct Slot {
    opens: Vec<f64>,
    qualified: Vec<bool>,
    fired: usize,
}

/// The samples of one signal day: the days the Entry held for an instrument, from the next
/// open on (column by column, for the loops over the days after).
struct Cohort {
    day: usize,
    instrument: Vec<u32>,
    open: Vec<f64>,
    /// The lowest low and the highest high since the open (infinite while none is known).
    low: Vec<f64>,
    high: Vec<f64>,
}

#[derive(Default)]
struct Horizon {
    returns: Summary,
    excess: Summary,
    drawdown: Summary,
    runup: Summary,
    /// The average, over the known samples, of the same day's qualified instruments' return.
    pool_sum: f64,
    pool_n: u64,
}

/// A trade of the followed run, and what other exits would have made of its buy.
struct Trade {
    k: u32,
    fill: usize,
    /// The adjusted price the buy filled at (slippage included).
    entry: f64,
    /// What the run made of it, as a return (NaN until it ends).
    actual: f64,
    closed: bool,
    /// Whether the first stage (exit1) sold part of it.
    staged: bool,
    /// The sessions from the fill to the sale (or to the last session, when still held).
    days: usize,
    /// The lowest low and the highest high since the fill, over the entry price, minus 1.
    drawdown: f64,
    runup: f64,
    /// The sale's open over the highest high since the fill (NaN when still held).
    versus_high: f64,
    /// The return of selling all at the open `HORIZONS[i]` sessions after the fill.
    fixed: [f64; HORIZONS.len()],
    /// The return of holding to the last close.
    hold: f64,
    /// The traded prices of the buy and the sale (slippage in), the sale NaN while held.
    buy_price: f64,
    sale_price: f64,
    /// The Entry's score on the day it was decided.
    score: f64,
}

/// A real sale, followed for the moves after it.
struct Left {
    k: u32,
    open: f64,
}

/// The prices of a session, adjusted for splits, by instrument.
pub(crate) struct Prices<'a> {
    pub(crate) date: Date,
    pub(crate) opens: &'a [f64],
    pub(crate) highs: &'a [f64],
    pub(crate) lows: &'a [f64],
    pub(crate) closes: &'a [f64],
}

pub(crate) struct Grade {
    /// What a sale keeps of its open over the fill price after the costs, and what a buy
    /// costs (the run's: `1 + commission`).
    keep: f64,
    buy_cost: f64,
    day: usize,
    /// The date of each session so far.
    dates: Vec<Date>,
    /// The instrument ids, once the run is over.
    ids: Vec<String>,
    ring: VecDeque<Slot>,
    ring_base: usize,
    spare: Vec<Slot>,
    qualified_now: Vec<bool>,
    /// The signal days of the session before: instrument and adjusted close.
    pending: Vec<(u32, f64)>,
    cohorts: VecDeque<Cohort>,
    qualified_days: u64,
    lit_days: u64,
    lit_by_instrument: Vec<bool>,
    gaps: Summary,
    horizons: Vec<Horizon>,
    trades: Vec<Trade>,
    /// The trades filled, and the sales made, on each of the last sessions (the front is the
    /// session `LONGEST` before the next one).
    young: VecDeque<Vec<u32>>,
    left: VecDeque<Vec<Left>>,
    after: Vec<Summary>,
}

impl Grade {
    pub(crate) fn new(n: usize, keep: f64, buy_cost: f64) -> Grade {
        Grade {
            keep,
            buy_cost,
            day: 0,
            dates: Vec::new(),
            ids: Vec::new(),
            ring: VecDeque::new(),
            ring_base: 0,
            spare: Vec::new(),
            qualified_now: vec![false; n],
            pending: Vec::new(),
            cohorts: VecDeque::new(),
            qualified_days: 0,
            lit_days: 0,
            lit_by_instrument: vec![false; n],
            gaps: Summary::default(),
            horizons: (0..HORIZONS.len()).map(|_| Horizon::default()).collect(),
            trades: Vec::new(),
            young: VecDeque::new(),
            left: VecDeque::new(),
            after: (0..HORIZONS.len()).map(|_| Summary::default()).collect(),
        }
    }

    /// The first thing of a session: yesterday's signals are bought at today's open, the
    /// samples and the trades still looked at take today's prices.
    pub(crate) fn day_start(&mut self, prices: &Prices<'_>) {
        let day = self.day;
        let Prices {
            date,
            opens,
            highs,
            lows,
            closes,
        } = *prices;
        self.dates.push(date);
        if !self.pending.is_empty() {
            let mut cohort = Cohort {
                day: day - 1,
                instrument: Vec::with_capacity(self.pending.len()),
                open: Vec::with_capacity(self.pending.len()),
                low: Vec::new(),
                high: Vec::new(),
            };
            for &(k, close) in &self.pending {
                let open = opens[k as usize];
                if open > 0.0 && open.is_finite() {
                    if close.is_finite() && close > 0.0 {
                        self.gaps.add(open / close - 1.0);
                    }
                    cohort.instrument.push(k);
                    cohort.open.push(open);
                }
            }
            if !cohort.instrument.is_empty() {
                cohort.low = vec![f64::INFINITY; cohort.instrument.len()];
                cohort.high = vec![f64::NEG_INFINITY; cohort.instrument.len()];
                self.cohorts.push_back(cohort);
            }
            self.pending.clear();
        }
        // The average of the qualified instruments' return over the horizon, for the signal
        // days that reach it today.
        let mut pool = [f64::NAN; HORIZONS.len()];
        for (slot, &h) in pool.iter_mut().zip(&HORIZONS) {
            let Some(t) = day.checked_sub(h) else {
                continue;
            };
            if t < self.ring_base {
                continue;
            }
            let (signal_day, buy_day) = (
                &self.ring[t - self.ring_base],
                &self.ring[t + 1 - self.ring_base],
            );
            if signal_day.fired == 0 {
                continue;
            }
            let (mut sum, mut count) = (0.0, 0_u64);
            for ((&qualified, &open), &close) in
                signal_day.qualified.iter().zip(&buy_day.opens).zip(closes)
            {
                if qualified && open > 0.0 && open.is_finite() && close.is_finite() {
                    sum += close / open - 1.0;
                    count += 1;
                }
            }
            if count > 0 {
                *slot = sum / count as f64;
            }
        }
        for cohort in &mut self.cohorts {
            let age = day - cohort.day;
            let at = HORIZONS.iter().position(|&h| h == age);
            // `min` and `max` leave a missing (NaN) price out.
            for ((low, high), &k) in cohort
                .low
                .iter_mut()
                .zip(&mut cohort.high)
                .zip(&cohort.instrument)
            {
                *low = low.min(lows[k as usize]);
                *high = high.max(highs[k as usize]);
            }
            let Some(at) = at else {
                continue;
            };
            let horizon = &mut self.horizons[at];
            for (i, &k) in cohort.instrument.iter().enumerate() {
                let (open, low, high) = (cohort.open[i], cohort.low[i], cohort.high[i]);
                let close = closes[k as usize];
                if !close.is_finite() || !low.is_finite() || !high.is_finite() {
                    continue;
                }
                let value = close / open - 1.0;
                horizon.returns.add(value);
                if pool[at].is_finite() {
                    horizon.excess.add(value - pool[at]);
                    horizon.pool_sum += pool[at];
                    horizon.pool_n += 1;
                }
                horizon.drawdown.add(low / open - 1.0);
                horizon.runup.add(high / open - 1.0);
            }
        }
        while self
            .cohorts
            .front()
            .is_some_and(|cohort| day - cohort.day >= LONGEST)
        {
            self.cohorts.pop_front();
        }
        // `young[i]` and `left[i]` are those of session `day - len + i`.
        for (at, &h) in HORIZONS.iter().enumerate() {
            let Some(back) = self.young.len().checked_sub(h) else {
                continue;
            };
            // The trades sold, instead, at the open `h` sessions after the fill.
            for &id in &self.young[back] {
                let trade = &mut self.trades[id as usize];
                let open = opens[trade.k as usize];
                if open > 0.0 && open.is_finite() {
                    trade.fixed[at] = open / trade.entry * self.keep - 1.0;
                }
            }
            // The instruments `h` sessions after a real sale.
            for sale in &self.left[back] {
                let close = closes[sale.k as usize];
                if close.is_finite() {
                    self.after[at].add(close / sale.open - 1.0);
                }
            }
        }
        self.young.push_back(Vec::new());
        self.left.push_back(Vec::new());
        if self.young.len() > LONGEST {
            self.young.pop_front();
            self.left.pop_front();
        }
    }

    /// The instrument is in the population today (qualified, with a close).
    pub(crate) fn qualified(&mut self, k: usize) {
        self.qualified_now[k] = true;
        self.qualified_days += 1;
    }

    /// The Entry holds for the instrument today, whatever it holds or the Exit says; `close`
    /// is its adjusted close.
    pub(crate) fn signal(&mut self, k: usize, close: f64) {
        self.lit_days += 1;
        self.lit_by_instrument[k] = true;
        self.pending.push((k as u32, close));
    }

    /// A buy fills at today's open, `entry` (adjusted, slippage included). Returns the trade's
    /// number, which its sale and the end of the period name it by (an instrument can hold
    /// several trades at once with `reentry`).
    pub(crate) fn bought(&mut self, k: usize, entry: f64, buy_price: f64, score: f64) -> u32 {
        let id = self.trades.len() as u32;
        self.trades.push(Trade {
            k: k as u32,
            fill: self.day,
            entry,
            actual: f64::NAN,
            closed: false,
            staged: false,
            days: 0,
            drawdown: f64::NAN,
            runup: f64::NAN,
            versus_high: f64::NAN,
            fixed: [f64::NAN; HORIZONS.len()],
            hold: f64::NAN,
            buy_price,
            sale_price: f64::NAN,
            score,
        });
        if let Some(today) = self.young.back_mut() {
            today.push(id);
        }
        id
    }

    /// The rest of the holding of trade `id` sells at today's adjusted `open`, for `multiple`
    /// times the money (costs in); `high` and `low` are the extremes since the fill.
    pub(crate) fn sold(
        &mut self,
        id: u32,
        k: usize,
        (open, sale_price): (f64, f64),
        multiple: f64,
        staged: bool,
        (high, low): (f64, f64),
    ) {
        let trade = &mut self.trades[id as usize];
        trade.actual = multiple - 1.0;
        trade.closed = true;
        trade.staged = staged;
        trade.days = self.day - trade.fill;
        trade.drawdown = low / trade.entry - 1.0;
        trade.runup = high / trade.entry - 1.0;
        trade.versus_high = open / high;
        trade.sale_price = sale_price;
        if let Some(today) = self.left.back_mut() {
            today.push(Left { k: k as u32, open });
        }
    }

    /// The last thing of a session: what the next sessions look back at.
    pub(crate) fn day_end(&mut self, opens: &[f64]) {
        let mut slot = self.spare.pop().unwrap_or_else(|| Slot {
            opens: Vec::new(),
            qualified: Vec::new(),
            fired: 0,
        });
        slot.opens.clear();
        slot.opens.extend_from_slice(opens);
        slot.qualified.clear();
        slot.qualified.extend_from_slice(&self.qualified_now);
        slot.fired = self.pending.len();
        self.qualified_now.fill(false);
        if self.ring.is_empty() {
            self.ring_base = self.day;
        }
        self.ring.push_back(slot);
        while self.ring.len() > LONGEST {
            if let Some(old) = self.ring.pop_front() {
                self.spare.push(old);
            }
            self.ring_base += 1;
        }
        self.day += 1;
    }

    /// The end of the period: the positions still held (`multiple` at the last close, with
    /// their `high` and `low`) and what holding to the last close would have made.
    pub(crate) fn finish(
        &mut self,
        last_close: &[f64],
        still_held: impl Iterator<Item = (u32, f64, f64, f64, bool)>,
        ids: &[String],
    ) {
        self.ids = ids.to_vec();
        for (id, multiple, high, low, staged) in still_held {
            let trade = &mut self.trades[id as usize];
            trade.actual = multiple - 1.0;
            trade.staged = staged;
            // To the last session (`day` counts the sessions).
            trade.days = self.day - 1 - trade.fill;
            trade.drawdown = low / trade.entry - 1.0;
            trade.runup = high / trade.entry - 1.0;
        }
        for trade in &mut self.trades {
            let close = last_close[trade.k as usize];
            if close.is_finite() {
                trade.hold = close / trade.entry / self.buy_cost - 1.0;
            }
        }
    }

    /// The trades at one end of the returns: the `top` lowest (`worst`) or highest, ties by
    /// instrument and buy day.
    fn extremes(&self, top: usize, worst: bool) -> Vec<Value> {
        let mut order: Vec<u32> = (0..self.trades.len() as u32)
            .filter(|&id| self.trades[id as usize].actual.is_finite())
            .collect();
        let key = |a: &u32, b: &u32| {
            let (x, y) = (&self.trades[*a as usize], &self.trades[*b as usize]);
            let by_return = if worst {
                x.actual.total_cmp(&y.actual)
            } else {
                y.actual.total_cmp(&x.actual)
            };
            by_return
                .then(self.ids[x.k as usize].cmp(&self.ids[y.k as usize]))
                .then(x.fill.cmp(&y.fill))
        };
        if order.len() > top {
            order.select_nth_unstable_by(top, key);
            order.truncate(top);
        }
        order.sort_by(key);
        order
            .into_iter()
            .map(|id| {
                let trade = &self.trades[id as usize];
                let sale = trade.closed.then(|| self.dates[trade.fill + trade.days]);
                json!({
                    "instrument_id": self.ids[trade.k as usize],
                    "buy_date": self.dates[trade.fill].to_string(),
                    "sale_date": sale.map(|d| d.to_string()),
                    "buy_price": number(trade.buy_price),
                    "sale_price": number(trade.sale_price),
                    "return": number(trade.actual),
                    "max_drawdown": number(trade.drawdown),
                    "max_runup": number(trade.runup),
                    "days": trade.days,
                    "first_stage": trade.staged,
                    "entry_score": number(trade.score),
                })
            })
            .collect()
    }

    /// The grade as `instruments` reports it, with `top` cases of the worst and best trades.
    pub(crate) fn json(&self, top: usize) -> Value {
        let horizons: Vec<Value> = HORIZONS
            .iter()
            .zip(&self.horizons)
            .map(|(h, horizon)| {
                json!({
                    "h": h,
                    "return": horizon.returns.json(),
                    "excess": horizon.excess.json(),
                    "same_day_mean": number(if horizon.pool_n == 0 {
                        f64::NAN
                    } else {
                        horizon.pool_sum / horizon.pool_n as f64
                    }),
                    "max_drawdown": horizon.drawdown.json(),
                    "max_runup": horizon.runup.json(),
                })
            })
            .collect();
        let lit_instruments = self.lit_by_instrument.iter().filter(|s| **s).count();
        let entry = json!({
            "qualified_days": self.qualified_days,
            "lit_days": self.lit_days,
            "lit_share": share(self.lit_days as usize, self.qualified_days as usize),
            "lit_instruments": lit_instruments,
            "gap": self.gaps.json(),
            "horizons": horizons,
        });

        // One pass over the trades into the summaries of the Exit.
        #[derive(Default)]
        struct Exit {
            closed: usize,
            first_stage: usize,
            all_return: Summary,
            all_days: Summary,
            all_drawdown: Summary,
            all_runup: Summary,
            closed_return: Summary,
            over_high: Summary,
            fixed: [Summary; HORIZONS.len()],
            fixed_diff: [Summary; HORIZONS.len()],
            hold: Summary,
            hold_diff: Summary,
        }
        let mut exit = Exit::default();
        for trade in &self.trades {
            exit.all_return.add(trade.actual);
            exit.all_days.add(trade.days as f64);
            exit.all_drawdown.add(trade.drawdown);
            exit.all_runup.add(trade.runup);
            exit.hold.add(trade.hold);
            if trade.closed {
                exit.closed += 1;
                exit.first_stage += usize::from(trade.staged);
                exit.closed_return.add(trade.actual);
                exit.over_high.add(trade.versus_high);
                exit.hold_diff.add(trade.actual - trade.hold);
            }
            for (at, alternative) in trade.fixed.iter().enumerate() {
                exit.fixed[at].add(*alternative);
                if trade.closed {
                    exit.fixed_diff[at].add(trade.actual - alternative);
                }
            }
        }
        let fixed: Vec<Value> = HORIZONS
            .iter()
            .enumerate()
            .map(|(at, h)| {
                json!({
                    "h": h,
                    "return": exit.fixed[at].json(),
                    "actual_minus": exit.fixed_diff[at].json(),
                })
            })
            .collect();
        let after: Vec<Value> = HORIZONS
            .iter()
            .zip(&self.after)
            .map(|(h, moves)| json!({"h": h, "move": moves.json()}))
            .collect();
        let exit = json!({
            "trades": {
                "total": self.trades.len(),
                "closed": exit.closed,
                "open": self.trades.len() - exit.closed,
                "first_stage": exit.first_stage,
            },
            "all_trades": {
                "return": exit.all_return.json(),
                "days": exit.all_days.json(),
                "max_drawdown": exit.all_drawdown.json(),
                "max_runup": exit.all_runup.json(),
            },
            "closed": {
                "return": exit.closed_return.json(),
                "sale_over_high": exit.over_high.json(),
                "after": after,
            },
            "fixed_days": fixed,
            "hold": {
                "return": exit.hold.json(),
                "actual_minus": exit.hold_diff.json(),
            },
            "worst": self.extremes(top, true),
            "best": self.extremes(top, false),
        });
        json!({"entry": entry, "exit": exit})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream longer than `RAW_CAP` is binned: the count, mean, extremes and share above 0
    /// stay exact, the quantiles within the bin's width.
    #[test]
    fn a_long_stream_is_binned_with_the_exact_moments() {
        let values: Vec<f64> = (0..50_000_u64)
            .map(|i| {
                // A deterministic spread around 0, from -60% to +300%, with some exact zeros.
                let x = (i.wrapping_mul(2_654_435_761) % 10_000) as f64 / 10_000.0;
                if i % 97 == 0 { 0.0 } else { -0.6 + 3.6 * x * x }
            })
            .collect();
        let mut summary = Summary::default();
        for v in &values {
            summary.add(*v);
        }
        assert!(!summary.bins.is_empty() && summary.raw.is_empty());
        let exact = distribution(&values);
        let binned = summary.json();
        assert_eq!(binned["binned"], json!(true));
        for key in ["count", "mean", "min", "max", "positive"] {
            let (a, b) = (exact[key].as_f64().unwrap(), binned[key].as_f64().unwrap());
            assert!((a - b).abs() < 1e-9, "{key}: {a} {b}");
        }
        for key in ["p05", "p25", "median", "p75", "p95"] {
            let (a, b) = (exact[key].as_f64().unwrap(), binned[key].as_f64().unwrap());
            // A bin is 0.4% of |v| wide (and 1e-6 around 0): the middle is within a bin of the value.
            assert!((a - b).abs() <= a.abs() * 0.004 + 2e-6, "{key}: {a} {b}");
        }
        // A short stream is the exact distribution.
        let mut short = Summary::default();
        for v in &values[..100] {
            short.add(*v);
        }
        assert_eq!(short.json(), distribution(&values[..100]));
    }

    /// At a step of the distribution the quantile lies between the two ranks either side of it, as
    /// `distribution` has it: 95% of the values 0 and 5% of them 1 puts the 95th percentile at 0.05.
    #[test]
    fn a_binned_quantile_interpolates_between_the_ranks_as_the_exact_one_does() {
        let values: Vec<f64> = (0..10_000)
            .map(|i| if i < 9_500 { 0.0 } else { 1.0 })
            .collect();
        let mut summary = Summary::default();
        for v in &values {
            summary.add(*v);
        }
        assert!(!summary.bins.is_empty());
        let (exact, binned) = (distribution(&values), summary.json());
        assert!((exact["p95"].as_f64().unwrap() - 0.05).abs() < 1e-9);
        for key in ["p05", "p25", "median", "p75", "p95"] {
            let (a, b) = (exact[key].as_f64().unwrap(), binned[key].as_f64().unwrap());
            assert!((a - b).abs() <= 0.004 + 1e-6, "{key}: {a} {b}");
        }
    }

    #[test]
    fn a_value_beyond_the_bins_is_held_at_the_edge_and_nan_is_ignored() {
        let mut summary = Summary::default();
        for i in 0..(RAW_CAP + 10) {
            summary.add(i as f64 * 1e-4);
        }
        summary.add(1e30);
        summary.add(f64::NAN);
        let json = summary.json();
        assert_eq!(json["count"].as_u64().unwrap(), RAW_CAP as u64 + 11);
        assert_eq!(json["max"].as_f64().unwrap(), 1e30);
        assert!(json["p95"].as_f64().unwrap() < 1.0);
    }
}
