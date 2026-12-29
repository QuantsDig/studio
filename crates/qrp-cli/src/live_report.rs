//! The live report in one read: `GET /api/live-report` (docs/spec/operations.md). What each
//! running operation decided on its last recorded day (the orders for the next open and the
//! holdings), the proposals of the accounts they are bound to, and what needs a look. It
//! reads what the night's advance and the ledgers recorded and computes nothing again; it
//! writes nothing. Facts only: no notice says whether something is good or bad.

use std::collections::BTreeSet;
use std::path::Path;

use qrp_data::Date;
use qrp_strategy::{AccountKind, JournalEntry, OpenOrder, OperationStore, operation_notice};
use serde_json::{Value, json};

use crate::http::Response;
use crate::{clock, features};

type Answer = Result<Response, Response>;

/// The first session of the exchange after `day` by the rule calendar (at most two weeks on).
/// The exchange's own calendar has no day after the data's last, so the day is an estimate.
fn session_after(day: Date) -> Option<Date> {
    (1..=14)
        .map(|on| Date(day.0 + on))
        .find(|d| qrp_data::jp_is_session(*d) == Some(true))
}

/// The sessions after `from` up to `to` by the rule calendar (weekends and the holidays it
/// knows left out): how many sessions the data is behind.
fn sessions_between(from: Date, to: Date) -> i64 {
    (from.0 + 1..=to.0)
        .filter(|day| qrp_data::jp_is_session(Date(*day)) == Some(true))
        .count() as i64
}

fn order(order: &OpenOrder) -> Value {
    json!({
        "order_id": order.order_id,
        "instrument_id": order.instrument_id,
        "rank": order.rank,
        "estimated_quantity": order.estimated_quantity,
        "estimated_price": order.estimated_price,
        "reason": order.reason,
    })
}

fn orders(last: &JournalEntry, direction: &str) -> Vec<Value> {
    last.next_orders
        .iter()
        .filter(|o| o.direction == direction)
        .map(order)
        .collect()
}

/// What `GET /api/live-report` answers.
pub(crate) fn read(data_root: &Path) -> Result<Value, Response> {
    let view = features::open_view(data_root)?;
    let now = clock::now_secs();
    let (today, _) = clock::jst_day_hour(now);
    let data_last = view.daily_market_coverage().map(|c| c.last);
    let store = OperationStore::new(data_root);
    let listed = store
        .list()
        .map_err(|e| Response::error(500, "OPERATION_STORE_UNAVAILABLE", &e.to_string()))?;

    let mut notices: Vec<Value> = Vec::new();
    if let Some(last) = data_last.filter(|last| *last < today) {
        notices.push(json!({
            "kind": "DATA_BEHIND",
            "data_last_day": last.to_string(),
            "today": today.to_string(),
            "calendar_days": today.0 - last.0,
            // By the rule calendar, today included: the evening's fetch may not have run yet.
            "sessions": sessions_between(last, today),
        }));
    }

    let mut accounts: BTreeSet<String> = BTreeSet::new();
    let mut operations: Vec<Value> = Vec::new();
    for operation in listed.iter().filter(|o| o.batch_enabled()) {
        let d = &operation.definition;
        let id = &d.operation_id;
        let journal = store.journal(id).unwrap_or_default();
        let last = journal.last();
        let notice = operation_notice(&store, id).ok().flatten();
        let decision_day = last.and_then(|e| Date::parse(&e.day));
        let current = decision_day.is_some() && decision_day == data_last;
        if let Some(notice) = &notice {
            if let Some(stop) = &notice.stop {
                notices.push(json!({
                    "kind": "OPERATION_STOPPED", "operation_id": id, "day": stop.day,
                    "code": stop.code, "message": stop.message,
                    "in_decision": stop.in_decision,
                    "last_success_day": stop.last_success_day,
                    "next_check": stop.next_check,
                }));
            }
            if let (Some(first), Some(newest)) = (notice.degraded.first(), notice.degraded.last()) {
                notices.push(json!({
                    "kind": "OPERATION_DEGRADED", "operation_id": id,
                    "days": notice.degraded.len(), "first_day": first.day,
                    "last_day": newest.day, "last_code": newest.code,
                }));
            }
        }
        if !current {
            notices.push(json!({
                "kind": "OPERATION_NOT_CURRENT", "operation_id": id,
                "decision_day": last.map(|e| e.day.clone()),
                "data_last_day": data_last.map(|d| d.to_string()),
            }));
        }
        for o in last.into_iter().flat_map(|e| &e.next_orders) {
            if o.estimated_quantity.is_none() || o.estimated_price.is_none() {
                notices.push(json!({
                    "kind": "ORDER_WITHOUT_ESTIMATE", "operation_id": id,
                    "order_id": o.order_id, "instrument_id": o.instrument_id,
                    "direction": o.direction, "reason": o.reason,
                    "estimated_quantity": o.estimated_quantity,
                    "estimated_price": o.estimated_price,
                }));
            }
        }
        let bound = d.account.kind == AccountKind::Bound;
        if let (true, Some(account_id)) = (bound, &d.account.account_id) {
            accounts.insert(account_id.clone());
        }
        let book = if bound {
            store.ledger(id).ok().and_then(|rows| {
                let allotment = d.account.initial_cash.parse().unwrap_or(0.0);
                // The shares in the units of the last day of the data: converted by the splits
                // and consolidations the Data Plane has (the account has converted its own).
                // With fills and no day of data to read them by, the shares are not given
                // as the fills add up: the report says so.
                let fills = rows.iter().any(|r| r.kind == qrp_strategy::LedgerKind::Filled);
                let conversions = match data_last {
                    Some(until) => qrp_strategy::LedgerConversions::read(&view, &rows, until),
                    None if fills => {
                        notices.push(json!({
                            "kind": "LEDGER_CONVERSIONS_UNREADABLE", "operation_id": id,
                            "message": "データを開けず、分割・併合を換算できなかったので、台帳の保有は出していません",
                        }));
                        return None;
                    }
                    None => qrp_strategy::LedgerConversions::none(),
                };
                Some(json!(qrp_strategy::ledger_book_converted(
                    &rows,
                    allotment,
                    &conversions
                )))
            })
        } else {
            None
        };
        operations.push(json!({
            "operation_id": id,
            "name": d.name,
            "strategy_id": d.strategy_id,
            "strategy_name": crate::operations::strategy_name(data_root, d),
            "account": {
                "kind": d.account.kind,
                "account_id": d.account.account_id,
                "label": match &d.account.account_id {
                    Some(account_id) => crate::accounts::bound(data_root, account_id)
                        .map_or_else(|_| account_id.clone(), |a| a.name),
                    None => "仮想口座(この運用専用)".to_owned(),
                },
            },
            "decision_day": last.map(|e| e.day.clone()),
            "current": current,
            // Every order is a market order at the next session's open.
            "execution": decision_day.map(|day| json!({
                "kind": "OPEN_MARKET",
                "session": {
                    "day": session_after(day).map(|d| d.to_string()),
                    "estimated": true,
                },
            })),
            "buys": last.map(|e| orders(e, "BUY")),
            "sells": last.map(|e| orders(e, "SELL")),
            "holdings": last.map(|e| e.holdings.iter().map(|h| json!({
                "instrument_id": h.instrument_id, "quantity": h.quantity,
                "bars_held": h.bars_held, "entry_price": h.entry_price, "price": h.price,
            })).collect::<Vec<_>>()),
            "book": book,
            "notice": notice,
        }));
    }
    let accounts: Vec<Value> = accounts
        .iter()
        .filter_map(|account_id| crate::proposals::read(data_root, account_id).ok())
        .collect();
    Ok(json!({
        "frame": {
            "data_last_day": data_last.map(|d| d.to_string()),
            "today": today.to_string(),
            "calendar_days_behind": data_last.map(|last| today.0 - last.0),
            "generated_at": clock::utc_timestamp(now),
        },
        "accounts": accounts,
        "operations": operations,
        "notices": notices,
    }))
}

pub fn get(data_root: &Path) -> Answer {
    Ok(Response::json(200, &read(data_root)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_session_skips_the_weekend_and_the_count_is_of_sessions() {
        let friday = Date::parse("2026-12-04").unwrap();
        let monday = Date::parse("2026-12-07").unwrap();
        assert_eq!(session_after(friday), Some(monday));
        assert_eq!(sessions_between(friday, monday), 1);
        assert_eq!(sessions_between(friday, Date(friday.0 + 1)), 0);
        assert_eq!(sessions_between(monday, monday), 0);
    }
}
