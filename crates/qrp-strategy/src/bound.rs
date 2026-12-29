//! The orders of an operation bound to an account (design
//! `2026-11-24-account-bound-operations` §2, the rules of 案A): the computation leads and the
//! account follows. Each day the run of the operation's definition (its twin) gives the
//! orders it would place at the next open; what is sent is those orders corrected by what the
//! operation really holds (its ledger of fills) and by the money it may really use.
//!
//! - A SELL sells what is really held: nothing when nothing is held, never more than held.
//! - What is really held and the twin neither holds nor sells (a sale that did not fill
//!   earlier) is sold.
//! - A BUY is the twin's own; one that did not fill on its day is not chased later, so a
//!   holding of the twin that is not really held is only a difference.
//! - A BUY a person held over yesterday (保留: "a candidate tomorrow too") is proposed again
//!   for what is still missing of the twin's holding, before the day's own BUYs, as long as
//!   the twin still holds the instrument and does not sell it. One a person passed on
//!   (見送り) is not: it stays a difference.
//! - The BUYs must fit `min(the operation's cash, the account's buying power)`; the ones that
//!   do not are left out from the back of the purchase order, each with why.
//!
//! Pure: it reads nothing and writes nothing, and places no order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::area::{OpenHolding, OpenOrder};

/// The side of an order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum BoundSide {
    Buy,
    Sell,
}

/// Why an order of the twin is not sent as it is, or why one the twin does not have is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BoundNote {
    /// The twin's order, sent as it is.
    AsComputed,
    /// A SELL of fewer shares than the twin's: the operation really holds fewer.
    SellHeldOnly,
    /// A SELL of what is really held though the twin does not hold it.
    SellNotInComputation,
    /// A SELL of the twin left out: nothing is really held.
    NothingHeld,
    /// A BUY left out: the operation's cash does not cover it after the BUYs before it.
    OperationCashShort,
    /// A BUY left out: the account's buying power does not cover it after the BUYs before it.
    AccountPowerShort,
    /// The twin has no estimate for it (no price to fill at): not sent.
    NoEstimate,
    /// A BUY of an earlier day that a person held over, proposed again.
    HeldOver,
}

/// One order proposed for the next open, or one of the twin's that is left out
/// (`quantity` 0).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct BoundProposal {
    /// The order's id at the broker, the same for the same operation, decision day,
    /// instrument and side: sending it again places nothing new.
    pub client_id: String,
    pub instrument_id: String,
    pub side: BoundSide,
    /// Shares to send; 0 when the order is left out.
    pub quantity: u64,
    /// The shares the twin's order has (none for a SELL the twin does not have).
    pub computed_quantity: Option<u64>,
    /// The twin's estimate of the fill price (none where it has none).
    pub reference_price: Option<f64>,
    /// The BUY's place in the purchase order.
    pub rank: Option<u32>,
    pub note: BoundNote,
}

/// A holding of the twin that the operation does not really hold in full (a BUY that did not
/// fill): shown, never bought later.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct BoundShortfall {
    pub instrument_id: String,
    pub computed_quantity: u64,
    pub held_quantity: u64,
}

/// The day's proposals and what they were made from.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct BoundProposals {
    pub orders: Vec<BoundProposal>,
    pub shortfalls: Vec<BoundShortfall>,
    /// What the BUYs sent are estimated to cost, and the two limits they were held to.
    pub buy_cost: f64,
    pub operation_cash: f64,
    pub account_power: f64,
}

/// The id of an order: `q.<operation>.<decision day>.<instrument>.<B|S>` (printable ASCII,
/// 64 characters at most: what the providers take).
pub fn bound_client_id(
    operation_id: &str,
    decision_day: &str,
    instrument_id: &str,
    side: BoundSide,
) -> String {
    let side = match side {
        BoundSide::Buy => 'B',
        BoundSide::Sell => 'S',
    };
    format!("q.{operation_id}.{decision_day}.{instrument_id}.{side}")
}

/// What the proposals are made from.
pub struct BoundInput<'a> {
    pub operation_id: &'a str,
    /// The decision day of the twin's open orders (`YYYY-MM-DD`).
    pub decision_day: &'a str,
    /// The twin's orders for the next open and its holdings at the decision day's close.
    pub orders: &'a [OpenOrder],
    pub holdings: &'a [OpenHolding],
    /// The shares the operation really holds, by its ledger of fills.
    pub held: &'a BTreeMap<String, u64>,
    /// The instruments whose BUY a person held over on the day before.
    pub held_over: &'a [String],
    /// The operation's cash by its ledger (its allotment and what really came and went).
    pub operation_cash: f64,
    /// The account's buying power less what the operations before this one use.
    pub account_power: f64,
}

/// The orders to send for the next open (the module's rules).
pub fn bound_proposals(input: &BoundInput<'_>) -> BoundProposals {
    let id = |instrument: &str, side| {
        bound_client_id(input.operation_id, input.decision_day, instrument, side)
    };
    let held_of = |instrument: &str| input.held.get(instrument).copied().unwrap_or(0);
    let mut orders = Vec::new();
    // The SELLs first: what they are estimated to bring is cash of the operation the same
    // morning's BUYs may use, as in the computation.
    let mut proceeds = 0.0;
    let mut selling: BTreeMap<&str, u64> = BTreeMap::new();
    for order in input.orders.iter().filter(|o| o.direction == "SELL") {
        let held = held_of(&order.instrument_id);
        let (quantity, note) = match order.estimated_quantity {
            None => (0, BoundNote::NoEstimate),
            Some(_) if held == 0 => (0, BoundNote::NothingHeld),
            Some(computed) => {
                // The twin selling all it holds sells all that is really held.
                let all = input
                    .holdings
                    .iter()
                    .find(|h| h.instrument_id == order.instrument_id)
                    .is_none_or(|h| h.quantity <= computed);
                let quantity = if all { held } else { computed.min(held) };
                let note = if quantity == computed {
                    BoundNote::AsComputed
                } else {
                    BoundNote::SellHeldOnly
                };
                (quantity, note)
            }
        };
        proceeds += quantity as f64 * order.estimated_price.unwrap_or(0.0);
        *selling.entry(order.instrument_id.as_str()).or_default() += quantity;
        orders.push(BoundProposal {
            client_id: id(&order.instrument_id, BoundSide::Sell),
            instrument_id: order.instrument_id.clone(),
            side: BoundSide::Sell,
            quantity,
            computed_quantity: order.estimated_quantity,
            reference_price: order.estimated_price,
            rank: None,
            note,
        });
    }
    // What is really held that the twin neither holds nor sells.
    for (instrument, held) in input.held.iter().filter(|(_, held)| **held > 0) {
        let computed = input
            .holdings
            .iter()
            .any(|h| &h.instrument_id == instrument);
        if !computed && !selling.contains_key(instrument.as_str()) {
            orders.push(BoundProposal {
                client_id: id(instrument, BoundSide::Sell),
                instrument_id: instrument.clone(),
                side: BoundSide::Sell,
                quantity: *held,
                computed_quantity: None,
                reference_price: None,
                rank: None,
                note: BoundNote::SellNotInComputation,
            });
        }
    }
    // The BUYs in the purchase order, while both limits cover them.
    let operation_cash = input.operation_cash + proceeds;
    let mut buys: Vec<&OpenOrder> = input
        .orders
        .iter()
        .filter(|o| o.direction == "BUY")
        .collect();
    buys.sort_by_key(|o| (o.rank.unwrap_or(u32::MAX), o.order_id));
    let mut buy_cost = 0.0;
    let fits = |buy_cost: f64, cost: f64| {
        if buy_cost + cost > operation_cash {
            Err(BoundNote::OperationCashShort)
        } else if buy_cost + cost > input.account_power {
            Err(BoundNote::AccountPowerShort)
        } else {
            Ok(())
        }
    };
    // What a person held over: the rest of the twin's holding, at its last close.
    for instrument in input.held_over {
        let Some(holding) = input
            .holdings
            .iter()
            .find(|h| &h.instrument_id == instrument)
        else {
            continue;
        };
        let missing = holding.quantity.saturating_sub(held_of(instrument));
        if missing == 0
            || selling.contains_key(instrument.as_str())
            || buys.iter().any(|o| &o.instrument_id == instrument)
        {
            continue;
        }
        let cost = missing as f64 * holding.price;
        let (quantity, note) = match fits(buy_cost, cost) {
            Ok(()) => {
                buy_cost += cost;
                (missing, BoundNote::HeldOver)
            }
            Err(note) => (0, note),
        };
        orders.push(BoundProposal {
            client_id: id(instrument, BoundSide::Buy),
            instrument_id: instrument.clone(),
            side: BoundSide::Buy,
            quantity,
            computed_quantity: Some(missing),
            reference_price: Some(holding.price),
            rank: None,
            note,
        });
    }
    for order in buys {
        let (quantity, note) = match (order.estimated_quantity, order.estimated_price) {
            (Some(quantity), Some(price)) => {
                let cost = quantity as f64 * price;
                match fits(buy_cost, cost) {
                    Ok(()) => {
                        buy_cost += cost;
                        (quantity, BoundNote::AsComputed)
                    }
                    Err(note) => (0, note),
                }
            }
            _ => (0, BoundNote::NoEstimate),
        };
        orders.push(BoundProposal {
            client_id: id(&order.instrument_id, BoundSide::Buy),
            instrument_id: order.instrument_id.clone(),
            side: BoundSide::Buy,
            quantity,
            computed_quantity: order.estimated_quantity,
            reference_price: order.estimated_price,
            rank: order.rank,
            note,
        });
    }
    let shortfalls = input
        .holdings
        .iter()
        .filter(|h| held_of(&h.instrument_id) < h.quantity)
        .map(|h| BoundShortfall {
            instrument_id: h.instrument_id.clone(),
            computed_quantity: h.quantity,
            held_quantity: held_of(&h.instrument_id),
        })
        .collect();
    BoundProposals {
        orders,
        shortfalls,
        buy_cost,
        operation_cash,
        account_power: input.account_power,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(
        id: u64,
        instrument: &str,
        direction: &str,
        rank: Option<u32>,
        quantity: u64,
        price: f64,
    ) -> OpenOrder {
        OpenOrder {
            order_id: id,
            instrument_id: instrument.to_owned(),
            decision_time: "2026-11-24T15:30:00+09:00".to_owned(),
            direction: direction.to_owned(),
            reason: String::new(),
            rank,
            estimated_quantity: Some(quantity),
            estimated_price: Some(price),
        }
    }

    fn holding(instrument: &str, quantity: u64) -> OpenHolding {
        OpenHolding {
            instrument_id: instrument.to_owned(),
            quantity,
            price: 1_000.0,
            market_value: quantity as f64 * 1_000.0,
            bars_held: 3,
            entry_price: 1_000.0,
            first_entry_price: 1_000.0,
            high_since_entry: 1_000.0,
            stage: 0,
        }
    }

    fn proposals(
        orders: &[OpenOrder],
        holdings: &[OpenHolding],
        held: &[(&str, u64)],
        operation_cash: f64,
        account_power: f64,
    ) -> BoundProposals {
        proposals_with(orders, holdings, held, &[], operation_cash, account_power)
    }

    fn proposals_with(
        orders: &[OpenOrder],
        holdings: &[OpenHolding],
        held: &[(&str, u64)],
        held_over: &[&str],
        operation_cash: f64,
        account_power: f64,
    ) -> BoundProposals {
        let held = held.iter().map(|(i, q)| ((*i).to_owned(), *q)).collect();
        let held_over: Vec<String> = held_over.iter().map(|i| (*i).to_owned()).collect();
        bound_proposals(&BoundInput {
            held_over: &held_over,
            operation_id: "o26",
            decision_day: "2026-11-24",
            orders,
            holdings,
            held: &held,
            operation_cash,
            account_power,
        })
    }

    fn sent(proposals: &BoundProposals) -> Vec<(&str, BoundSide, u64, BoundNote)> {
        proposals
            .orders
            .iter()
            .map(|o| (o.instrument_id.as_str(), o.side, o.quantity, o.note))
            .collect()
    }

    #[test]
    fn the_computed_orders_are_sent_as_they_are_when_the_account_agrees() {
        let orders = [
            order(1, "JP_1111", "SELL", None, 100, 1_000.0),
            order(2, "JP_2222", "BUY", Some(1), 100, 900.0),
        ];
        let holdings = [holding("JP_1111", 100)];
        // The cash alone does not cover the BUY: the SELL's estimate does, as in the run.
        let made = proposals(&orders, &holdings, &[("JP_1111", 100)], 0.0, 1e9);
        assert_eq!(
            sent(&made),
            [
                ("JP_1111", BoundSide::Sell, 100, BoundNote::AsComputed),
                ("JP_2222", BoundSide::Buy, 100, BoundNote::AsComputed),
            ]
        );
        assert_eq!(made.orders[0].client_id, "q.o26.2026-11-24.JP_1111.S");
        assert_eq!(made.orders[1].client_id, "q.o26.2026-11-24.JP_2222.B");
        assert!(
            made.orders
                .iter()
                .all(|o| o.client_id.len() <= 64 && o.client_id.is_ascii())
        );
        assert_eq!((made.buy_cost, made.operation_cash), (90_000.0, 100_000.0));
        assert_eq!(made.shortfalls, []);
    }

    #[test]
    fn a_sell_sells_what_is_really_held_and_a_stray_holding_is_sold() {
        let orders = [
            // All of the twin's 200: all of the 100 really held.
            order(1, "JP_1111", "SELL", None, 200, 1_000.0),
            // Nothing really held: left out.
            order(2, "JP_2222", "SELL", None, 100, 1_000.0),
            // Part of the twin's 300 (a staged exit): no more than held.
            order(3, "JP_3333", "SELL", None, 100, 1_000.0),
            order(4, "JP_4444", "SELL", None, 200, 1_000.0),
        ];
        let holdings = [
            holding("JP_1111", 200),
            holding("JP_2222", 100),
            holding("JP_3333", 300),
            holding("JP_4444", 300),
            holding("JP_6666", 100),
        ];
        let held = [
            ("JP_1111", 100),
            ("JP_3333", 300),
            ("JP_4444", 100),
            // Sold by the twin days ago, the sale did not fill.
            ("JP_5555", 100),
        ];
        let made = proposals(&orders, &holdings, &held, 0.0, 0.0);
        assert_eq!(
            sent(&made),
            [
                ("JP_1111", BoundSide::Sell, 100, BoundNote::SellHeldOnly),
                ("JP_2222", BoundSide::Sell, 0, BoundNote::NothingHeld),
                ("JP_3333", BoundSide::Sell, 100, BoundNote::AsComputed),
                ("JP_4444", BoundSide::Sell, 100, BoundNote::SellHeldOnly),
                (
                    "JP_5555",
                    BoundSide::Sell,
                    100,
                    BoundNote::SellNotInComputation
                ),
            ]
        );
        // A BUY that did not fill is a difference, not an order.
        let short: Vec<(&str, u64, u64)> = made
            .shortfalls
            .iter()
            .map(|s| {
                (
                    s.instrument_id.as_str(),
                    s.computed_quantity,
                    s.held_quantity,
                )
            })
            .collect();
        assert_eq!(
            short,
            [
                ("JP_1111", 200, 100),
                ("JP_2222", 100, 0),
                ("JP_4444", 300, 100),
                ("JP_6666", 100, 0),
            ]
        );
    }

    #[test]
    fn the_buys_that_the_cash_or_the_account_does_not_cover_are_left_out_from_the_back() {
        let orders = [
            order(3, "JP_3333", "BUY", Some(3), 100, 500.0),
            order(1, "JP_1111", "BUY", Some(1), 100, 1_000.0),
            order(2, "JP_2222", "BUY", Some(2), 100, 2_000.0),
        ];
        // The cash covers the first and the third; the second does not fit after the first.
        let made = proposals(&orders, &[], &[], 160_000.0, 1e9);
        assert_eq!(
            sent(&made),
            [
                ("JP_1111", BoundSide::Buy, 100, BoundNote::AsComputed),
                ("JP_2222", BoundSide::Buy, 0, BoundNote::OperationCashShort),
                ("JP_3333", BoundSide::Buy, 100, BoundNote::AsComputed),
            ]
        );
        assert_eq!(made.buy_cost, 150_000.0);
        // The account's buying power is the smaller side.
        let made = proposals(&orders, &[], &[], 1e9, 100_000.0);
        assert_eq!(
            sent(&made),
            [
                ("JP_1111", BoundSide::Buy, 100, BoundNote::AsComputed),
                ("JP_2222", BoundSide::Buy, 0, BoundNote::AccountPowerShort),
                ("JP_3333", BoundSide::Buy, 0, BoundNote::AccountPowerShort),
            ]
        );
        // An order without an estimate is not sent.
        let mut blind = order(1, "JP_1111", "BUY", Some(1), 100, 1_000.0);
        blind.estimated_price = None;
        let made = proposals(&[blind], &[], &[], 1e9, 1e9);
        assert_eq!(
            sent(&made),
            [("JP_1111", BoundSide::Buy, 0, BoundNote::NoEstimate)]
        );
    }

    #[test]
    fn a_buy_a_person_held_over_is_proposed_again_while_the_computation_still_holds_it() {
        let orders = [
            order(1, "JP_1111", "SELL", None, 100, 1_000.0),
            order(2, "JP_5555", "BUY", Some(1), 100, 1_000.0),
        ];
        let holdings = [
            holding("JP_1111", 100),
            holding("JP_2222", 200),
            holding("JP_3333", 100),
        ];
        // 2222: half was filled, the rest held over. 3333: held over and already whole.
        // 1111: held over, but the twin sells it. 4444: held over, the twin does not hold it.
        let held = [("JP_2222", 100), ("JP_3333", 100)];
        let over = ["JP_1111", "JP_2222", "JP_3333", "JP_4444"];
        let made = proposals_with(&orders, &holdings, &held, &over, 250_000.0, 1e9);
        assert_eq!(
            sent(&made),
            [
                ("JP_1111", BoundSide::Sell, 0, BoundNote::NothingHeld),
                ("JP_2222", BoundSide::Buy, 100, BoundNote::HeldOver),
                ("JP_5555", BoundSide::Buy, 100, BoundNote::AsComputed),
            ]
        );
        // The one held over comes first: with less cash the day's own BUY is left out.
        let made = proposals_with(&orders, &holdings, &held, &over, 150_000.0, 1e9);
        assert_eq!(
            sent(&made)[1..],
            [
                ("JP_2222", BoundSide::Buy, 100, BoundNote::HeldOver),
                ("JP_5555", BoundSide::Buy, 0, BoundNote::OperationCashShort),
            ]
        );
        // Not held over: only a difference.
        let made = proposals_with(&orders, &holdings, &held, &[], 250_000.0, 1e9);
        assert!(!sent(&made).iter().any(|o| o.0 == "JP_2222"));
    }
}
