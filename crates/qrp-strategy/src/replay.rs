//! Several operations on one account's cash, replayed over the past (design
//! `2026-11-25-shared-cash` §2): what the rules of an operation bound to an account
//! ([`bound_proposals`], 案A) would have sent and left out, had the operations run side by
//! side on one account.
//!
//! Each operation's twin is its own run from its allotment (a Preview), made beforehand and
//! not changed here: the computation leads. Day by day the twin's fills are the orders it
//! gave; they are corrected by what the operation really holds and held to the money, the
//! SELLs always sent, the BUYs in the order of the operations' `priority` (smaller first,
//! then the order given) and within an operation in its purchase order. What is sent fills
//! at the twin's own price and cost. A BUY left out is not bought later, and the twin goes
//! on as if it had been: its later SELL of it sells nothing.
//!
//! When the account's cash covers every allotment and the shares are fixed, nothing is ever
//! left out and the account is the sum of the twins: operations take from each other only
//! where the allotments overlap (their sum is more than the account's cash).
//!
//! Pure: it reads nothing and writes nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::area::{OpenHolding, OpenOrder};
use crate::bound::{BoundInput, BoundNote, BoundSide, bound_proposals};

/// One fill of a twin: an order it gave at the day's open.
#[derive(Clone, PartialEq, Debug)]
pub struct TwinFill {
    /// The day it filled (`YYYY-MM-DD`).
    pub day: String,
    pub instrument_id: String,
    pub side: BoundSide,
    pub quantity: u64,
    pub price: f64,
    /// The commission and tax of the fill.
    pub cost: f64,
    /// A BUY's place in the twin's purchase order.
    pub rank: Option<u32>,
}

/// A conversion of a twin's shares (a split or a consolidation) at a day's open, before the
/// day's fills.
#[derive(Clone, PartialEq, Debug)]
pub struct TwinAdjustment {
    pub day: String,
    pub instrument_id: String,
    pub quantity_before: u64,
    pub quantity_after: u64,
    /// The cash paid for the fraction cut off, less its tax.
    pub cash: f64,
}

/// A delisted holding of a twin, settled in cash at the day's open (quantity-engine.md §4.6a).
#[derive(Clone, PartialEq, Debug)]
pub struct TwinSettlement {
    pub day: String,
    pub instrument_id: String,
    pub quantity: u64,
    /// The cash the settlement gave, less its tax.
    pub cash: f64,
}

/// One operation: its twin's run.
#[derive(Clone, PartialEq, Debug)]
pub struct Twin {
    /// The order among the operations when the account's money is short (smaller first).
    pub priority: u32,
    /// Its initial cash.
    pub allotment: f64,
    /// In execution order.
    pub fills: Vec<TwinFill>,
    /// In day order.
    pub adjustments: Vec<TwinAdjustment>,
    /// In day order: the holdings paid out at a delisting.
    pub settlements: Vec<TwinSettlement>,
    /// The close of each instrument it held at each day's valuation: (day, instrument, close).
    pub closes: Vec<(String, String, f64)>,
    /// Its equity at each day's valuation, in day order. The days of the replay are these.
    pub equity: Vec<(String, f64)>,
}

/// How the operations share the account's cash.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Share {
    /// Each operation buys within its own cash (its allotment and what it made), as an
    /// operation bound to an account does.
    Fixed,
    /// Only the account's cash limits the BUYs: who comes first takes it.
    Pool,
}

/// One operation at a day's valuation.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct ReplayTwinDay {
    /// Its allotment and what its own fills cost and brought.
    pub cash: f64,
    /// `cash` and what it really holds at the close.
    pub equity: f64,
    /// The twin's own equity (the operation alone, everything bought).
    pub twin_equity: f64,
}

#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct ReplayDay {
    pub day: String,
    pub account_cash: f64,
    pub account_equity: f64,
    pub twins: Vec<ReplayTwinDay>,
    /// The largest share of the account's equity one instrument has, over the operations.
    pub largest_instrument_share: f64,
    /// The instruments two or more operations hold.
    pub shared_instruments: u32,
}

/// A BUY of a twin that was not sent.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct ReplayDrop {
    pub day: String,
    /// The operation, as given.
    pub twin: usize,
    pub instrument_id: String,
    /// What the twin paid for it (the price and the cost).
    pub amount: f64,
    pub note: BoundNote,
}

#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Replay {
    pub share: Share,
    pub days: Vec<ReplayDay>,
    pub drops: Vec<ReplayDrop>,
    /// The mornings a BUY was left out because the account's money was short.
    pub short_mornings: u32,
    /// The BUYs sent, and those of them another operation bought the same morning.
    pub buys_sent: u32,
    pub buys_shared: u32,
}

/// Replays `twins` on an account that starts with `cash` (the module's rules).
pub fn replay(twins: &[Twin], cash: f64, share: Share) -> Replay {
    let days: Vec<&str> = {
        let all: BTreeSet<&str> = twins
            .iter()
            .flat_map(|t| t.equity.iter().map(|(day, _)| day.as_str()))
            .collect();
        all.into_iter().collect()
    };
    let mut order: Vec<usize> = (0..twins.len()).collect();
    order.sort_by_key(|&t| (twins[t].priority, t));
    // What each twin holds, what each operation really holds and its cash.
    let mut twin_held: Vec<BTreeMap<&str, u64>> = vec![BTreeMap::new(); twins.len()];
    let mut held: Vec<BTreeMap<String, u64>> = vec![BTreeMap::new(); twins.len()];
    let mut own_cash: Vec<f64> = twins.iter().map(|t| t.allotment).collect();
    let mut account_cash = cash;
    let mut last_close: BTreeMap<&str, f64> = BTreeMap::new();
    let mut next_fill = vec![0usize; twins.len()];
    let mut next_adjustment = vec![0usize; twins.len()];
    let mut next_settlement = vec![0usize; twins.len()];
    let mut next_close = vec![0usize; twins.len()];
    let mut next_equity = vec![0usize; twins.len()];
    let mut last_equity: Vec<f64> = twins.iter().map(|t| t.allotment).collect();
    let mut out = Replay {
        share,
        days: Vec::with_capacity(days.len()),
        drops: Vec::new(),
        short_mornings: 0,
        buys_sent: 0,
        buys_shared: 0,
    };
    for day in days {
        // The shares converted at the open: the twin's as it wrote them, the operation's own
        // in the same ratio (all of them where it holds what the twin does).
        for (t, twin) in twins.iter().enumerate() {
            while let Some(a) = twin.adjustments.get(next_adjustment[t])
                && a.day.as_str() <= day
            {
                next_adjustment[t] += 1;
                twin_held[t].insert(a.instrument_id.as_str(), a.quantity_after);
                let Some(own) = held[t].get_mut(&a.instrument_id) else {
                    continue;
                };
                let cash = if *own == a.quantity_before {
                    *own = a.quantity_after;
                    a.cash
                } else if a.quantity_before > 0 {
                    let part = *own as f64 / a.quantity_before as f64;
                    *own = (*own as u128 * a.quantity_after as u128 / a.quantity_before as u128)
                        as u64;
                    a.cash * part
                } else {
                    0.0
                };
                own_cash[t] += cash;
                account_cash += cash;
            }
            // The delisted holdings paid out, after the conversions and before the fills: the
            // operation gets the share of the cash its shares are of the twin's.
            while let Some(s) = twin.settlements.get(next_settlement[t])
                && s.day.as_str() <= day
            {
                next_settlement[t] += 1;
                twin_held[t].remove(s.instrument_id.as_str());
                let Some(own) = held[t].remove(&s.instrument_id) else {
                    continue;
                };
                let cash = if s.quantity == 0 {
                    0.0
                } else {
                    s.cash * (own as f64 / s.quantity as f64).min(1.0)
                };
                own_cash[t] += cash;
                account_cash += cash;
            }
            twin_held[t].retain(|_, quantity| *quantity > 0);
            held[t].retain(|_, quantity| *quantity > 0);
        }
        // The day's orders of each twin, as the night before gave them.
        let mut todays: Vec<&[TwinFill]> = Vec::with_capacity(twins.len());
        for (t, twin) in twins.iter().enumerate() {
            let from = next_fill[t];
            let to = from
                + twin.fills[from..]
                    .iter()
                    .take_while(|f| f.day.as_str() <= day)
                    .count();
            next_fill[t] = to;
            todays.push(&twin.fills[from..to]);
        }
        let inputs: Vec<(Vec<OpenOrder>, Vec<OpenHolding>)> = (0..twins.len())
            .map(|t| (orders_of(todays[t]), holdings_of(&twin_held[t])))
            .collect();
        let propose =
            |t: usize, held: &BTreeMap<String, u64>, operation_cash: f64, account_power: f64| {
                bound_proposals(&BoundInput {
                    operation_id: "o",
                    decision_day: day,
                    orders: &inputs[t].0,
                    holdings: &inputs[t].1,
                    held,
                    held_over: &[],
                    operation_cash,
                    account_power,
                })
            };
        // The SELLs are always sent; what they bring is the account's to buy with.
        let mut power = account_cash;
        for (t, held) in held.iter().enumerate() {
            for sell in propose(t, held, f64::INFINITY, f64::INFINITY)
                .orders
                .iter()
                .filter(|o| o.side == BoundSide::Sell)
            {
                power += sell.quantity as f64 * sell.reference_price.unwrap_or(0.0);
            }
        }
        let mut short = false;
        let mut bought: BTreeMap<String, u32> = BTreeMap::new();
        for &t in &order {
            let operation_cash = match share {
                Share::Fixed => own_cash[t],
                Share::Pool => f64::INFINITY,
            };
            let proposals = propose(t, &held[t], operation_cash, power);
            for proposal in &proposals.orders {
                // The net (a SELL) or gross (a BUY) price of a share, cost included.
                let price = proposal.reference_price.unwrap_or(0.0);
                let amount = proposal.quantity as f64 * price;
                match proposal.side {
                    BoundSide::Sell => {
                        let now = held[t].entry(proposal.instrument_id.clone()).or_default();
                        *now = now.saturating_sub(proposal.quantity);
                        own_cash[t] += amount;
                        account_cash += amount;
                    }
                    BoundSide::Buy if proposal.quantity > 0 => {
                        *held[t].entry(proposal.instrument_id.clone()).or_default() +=
                            proposal.quantity;
                        own_cash[t] -= amount;
                        account_cash -= amount;
                        power -= amount;
                        out.buys_sent += 1;
                        *bought.entry(proposal.instrument_id.clone()).or_default() += 1;
                    }
                    BoundSide::Buy => {
                        short |= proposal.note == BoundNote::AccountPowerShort;
                        out.drops.push(ReplayDrop {
                            day: day.to_owned(),
                            twin: t,
                            instrument_id: proposal.instrument_id.clone(),
                            amount: proposal.computed_quantity.unwrap_or(0) as f64 * price,
                            note: proposal.note,
                        });
                    }
                }
            }
            held[t].retain(|_, quantity| *quantity > 0);
        }
        out.short_mornings += u32::from(short);
        out.buys_shared += bought.values().filter(|n| **n > 1).sum::<u32>();
        // The twins go on as they did.
        for (t, fills) in todays.iter().enumerate() {
            for fill in *fills {
                let now = twin_held[t].entry(fill.instrument_id.as_str()).or_default();
                match fill.side {
                    BoundSide::Buy => *now += fill.quantity,
                    BoundSide::Sell => *now = now.saturating_sub(fill.quantity),
                }
            }
            twin_held[t].retain(|_, quantity| *quantity > 0);
        }
        // The valuation at the close.
        for (t, twin) in twins.iter().enumerate() {
            while let Some((at, instrument, close)) = twin.closes.get(next_close[t])
                && at.as_str() <= day
            {
                last_close.insert(instrument.as_str(), *close);
                next_close[t] += 1;
            }
            while let Some((at, equity)) = twin.equity.get(next_equity[t])
                && at.as_str() <= day
            {
                last_equity[t] = *equity;
                next_equity[t] += 1;
            }
        }
        let mut by_instrument: BTreeMap<&str, (f64, u32)> = BTreeMap::new();
        let mut rows = Vec::with_capacity(twins.len());
        let mut held_value = 0.0;
        for t in 0..twins.len() {
            let mut value = 0.0;
            for (instrument, quantity) in &held[t] {
                let worth =
                    *quantity as f64 * last_close.get(instrument.as_str()).copied().unwrap_or(0.0);
                value += worth;
                let entry = by_instrument.entry(instrument.as_str()).or_default();
                entry.0 += worth;
                entry.1 += 1;
            }
            held_value += value;
            rows.push(ReplayTwinDay {
                cash: own_cash[t],
                equity: own_cash[t] + value,
                twin_equity: last_equity[t],
            });
        }
        let account_equity = account_cash + held_value;
        let largest = by_instrument
            .values()
            .map(|(worth, _)| *worth)
            .fold(0.0, f64::max);
        out.days.push(ReplayDay {
            day: day.to_owned(),
            account_cash,
            account_equity,
            twins: rows,
            largest_instrument_share: if account_equity > 0.0 {
                largest / account_equity
            } else {
                0.0
            },
            shared_instruments: by_instrument.values().filter(|(_, n)| *n > 1).count() as u32,
        });
    }
    out
}

/// A twin's fills of a day as the orders the night before gave: the price is what a share
/// cost (a BUY) or brought (a SELL) with the fill's cost in it, so that the money the rules
/// hold the orders to is the money that moved.
fn orders_of(fills: &[TwinFill]) -> Vec<OpenOrder> {
    fills
        .iter()
        .enumerate()
        .filter(|(_, f)| f.quantity > 0)
        .map(|(n, f)| {
            let quantity = f.quantity as f64;
            let (direction, total) = match f.side {
                BoundSide::Buy => ("BUY", quantity * f.price + f.cost),
                BoundSide::Sell => ("SELL", quantity * f.price - f.cost),
            };
            OpenOrder {
                order_id: n as u64,
                instrument_id: f.instrument_id.clone(),
                decision_time: String::new(),
                direction: direction.to_owned(),
                reason: String::new(),
                rank: f.rank,
                estimated_quantity: Some(f.quantity),
                estimated_price: Some(total / quantity),
            }
        })
        .collect()
}

fn holdings_of(held: &BTreeMap<&str, u64>) -> Vec<OpenHolding> {
    held.iter()
        .map(|(instrument, quantity)| OpenHolding {
            instrument_id: (*instrument).to_owned(),
            quantity: *quantity,
            price: 0.0,
            market_value: 0.0,
            bars_held: 0,
            entry_price: 0.0,
            first_entry_price: 0.0,
            high_since_entry: 0.0,
            stage: 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(day: &str, instrument: &str, side: BoundSide, quantity: u64, price: f64) -> TwinFill {
        TwinFill {
            day: day.to_owned(),
            instrument_id: instrument.to_owned(),
            side,
            quantity,
            price,
            cost: 10.0,
            rank: Some(1),
        }
    }

    /// A twin that buys 100 shares of `instrument` at 900 on day 2 and sells them at 1,000 on
    /// day 4, from 100,000 yen; the close is 950 on days 2 and 3.
    fn twin(instrument: &str, priority: u32) -> Twin {
        let close = |day: &str| (day.to_owned(), instrument.to_owned(), 950.0);
        Twin {
            priority,
            allotment: 100_000.0,
            fills: vec![
                fill("2024-01-02", instrument, BoundSide::Buy, 100, 900.0),
                fill("2024-01-04", instrument, BoundSide::Sell, 100, 1000.0),
            ],
            adjustments: Vec::new(),
            settlements: Vec::new(),
            closes: vec![close("2024-01-02"), close("2024-01-03")],
            equity: vec![
                ("2024-01-01".to_owned(), 100_000.0),
                ("2024-01-02".to_owned(), 104_990.0),
                ("2024-01-03".to_owned(), 104_990.0),
                ("2024-01-04".to_owned(), 109_980.0),
            ],
        }
    }

    #[test]
    fn an_account_that_covers_every_allotment_is_the_sum_of_the_twins() {
        let twins = [twin("jp.a", 1), twin("jp.b", 2)];
        for share in [Share::Fixed, Share::Pool] {
            let out = replay(&twins, 200_000.0, share);
            assert_eq!(out.drops, []);
            assert_eq!(
                (out.short_mornings, out.buys_sent, out.buys_shared),
                (0, 2, 0)
            );
            assert_eq!(out.days.len(), 4);
            for day in &out.days {
                for row in &day.twins {
                    assert_eq!(row.equity, row.twin_equity, "{}", day.day);
                }
                let sum: f64 = day.twins.iter().map(|t| t.equity).sum();
                assert_eq!(day.account_equity, sum);
                assert_eq!(day.shared_instruments, 0);
            }
            assert_eq!(out.days[3].account_cash, 219_960.0);
            let share_of_one = out.days[1].largest_instrument_share;
            assert!((share_of_one - 95_000.0 / 209_980.0).abs() < 1e-12);
        }
    }

    #[test]
    fn overlapping_allotments_take_the_accounts_cash_in_the_order_of_priority() {
        // Both are sized as if the whole 100,000 were theirs.
        for (first, second) in [(0, 1), (1, 0)] {
            let mut twins = [twin("jp.a", 2), twin("jp.b", 2)];
            twins[first].priority = 1;
            let out = replay(&twins, 100_000.0, Share::Pool);
            assert_eq!(out.drops.len(), 1);
            let drop = &out.drops[0];
            assert_eq!((drop.twin, drop.day.as_str()), (second, "2024-01-02"));
            assert_eq!(drop.note, BoundNote::AccountPowerShort);
            assert_eq!(drop.amount, 90_010.0);
            assert_eq!((out.short_mornings, out.buys_sent), (1, 1));
            // The one left out stays in cash while its twin goes on; its twin's SELL sells
            // nothing, and the account is what the first made.
            let last = &out.days[3];
            assert_eq!(last.twins[second].equity, 100_000.0);
            assert_eq!(last.twins[second].twin_equity, 109_980.0);
            assert_eq!(last.twins[first].equity, 109_980.0);
            assert_eq!(last.account_cash, 109_980.0);
            assert_eq!(last.account_equity, 109_980.0);
        }
        // With fixed shares the money of the account is still the limit.
        let twins = [twin("jp.a", 1), twin("jp.b", 2)];
        let fixed = replay(&twins, 100_000.0, Share::Fixed);
        assert_eq!(fixed.drops.len(), 1);
        assert_eq!(fixed.drops[0].twin, 1);
    }

    #[test]
    fn the_same_instrument_bought_by_two_operations_is_counted_and_adds_up() {
        let twins = [twin("jp.a", 1), twin("jp.a", 2)];
        let out = replay(&twins, 200_000.0, Share::Fixed);
        assert_eq!((out.buys_sent, out.buys_shared), (2, 2));
        assert_eq!(out.days[1].shared_instruments, 1);
        assert!((out.days[1].largest_instrument_share - 190_000.0 / 209_980.0).abs() < 1e-12);
        assert_eq!(out.days[3].shared_instruments, 0);
        // A SELL sells only what the operation itself holds: with half the money the
        // second's BUY is left out and the first's holding is not touched by its SELL.
        let short = replay(&twins, 100_000.0, Share::Fixed);
        assert_eq!(short.drops.len(), 1);
        assert_eq!(short.days[3].twins[0].equity, 109_980.0);
        assert_eq!(short.days[3].twins[1].equity, 100_000.0);
    }

    #[test]
    fn shares_converted_while_held_are_converted_in_the_account_too() {
        // 100 shares become 10 on day 3 (and 5.5 yen for a fraction); the 10 are sold at
        // 10,000 on day 4.
        let mut one = twin("jp.a", 1);
        one.fills[1] = fill("2024-01-04", "jp.a", BoundSide::Sell, 10, 10_000.0);
        one.adjustments = vec![TwinAdjustment {
            day: "2024-01-03".to_owned(),
            instrument_id: "jp.a".to_owned(),
            quantity_before: 100,
            quantity_after: 10,
            cash: 5.5,
        }];
        one.closes[1].2 = 9_500.0;
        one.equity[2].1 = 104_995.5;
        one.equity[3].1 = 109_985.5;
        let out = replay(&[one], 100_000.0, Share::Fixed);
        assert_eq!(out.drops, []);
        for day in &out.days {
            assert_eq!(day.twins[0].equity, day.twins[0].twin_equity, "{}", day.day);
            assert_eq!(day.account_equity, day.twins[0].equity);
        }
        assert_eq!(out.days[3].account_cash, 109_985.5);
    }

    #[test]
    fn a_delisted_holding_paid_out_gives_its_cash_to_the_account() {
        // 100 shares are paid out for 95,000 at the open of day 3: no sale follows, and the
        // twin's cash is the account's.
        let mut one = twin("jp.a", 1);
        one.fills.truncate(1);
        one.settlements = vec![TwinSettlement {
            day: "2024-01-03".to_owned(),
            instrument_id: "jp.a".to_owned(),
            quantity: 100,
            cash: 95_000.0,
        }];
        one.equity[2].1 = 104_990.0;
        one.equity[3].1 = 104_990.0;
        let out = replay(&[one], 100_000.0, Share::Fixed);
        // 90,000 for the shares and 10 of cost out, 95,000 in.
        assert_eq!(out.days[2].account_cash, 100_000.0 - 90_010.0 + 95_000.0);
        assert_eq!(out.days[3].account_equity, out.days[3].account_cash);
    }
}
