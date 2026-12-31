//! `GET /api/fx/book?account=&from=&to=&pair=` (docs/spec/live.md §7): every position of the
//! account in one table, whoever opened it: an order sent for a signal (`auto`), an order
//! pressed for at the screen (`manual`) or neither (`outside`: another app, the broker's own
//! screen).
//!
//! The two ledgers stay apart on disk (the orders pressed for, the orders sent for signals):
//! this reads both and joins their fills by the broker's position. Nothing is stored and
//! nobody is asked: a fill the ledgers have not noted yet (one made outside is noted when
//! the list of orders is read) is not here, and what is held now is the broker's to say
//! (`GET /api/fx/positions`). The answer holds prices, as the ledgers do: it is given where
//! the orders are.

use std::collections::BTreeMap;

use super::*;

/// The days before `to` the table goes back when `from` is not given.
const DAYS_BEFORE: i64 = 30;
const DAY_MS: i64 = 86_400_000;

/// The step of `plans` that sent the order `client_id`, with its plan.
fn step_of<'a>(plans: &'a [PlanState], client_id: &Value) -> Option<(&'a PlanState, &'a Value)> {
    if client_id.is_null() {
        return None;
    }
    plans.iter().find_map(|plan| {
        let step = plan.steps.iter().find(|s| s["client_id"] == *client_id)?;
        Some((plan, step))
    })
}

/// When a fill was made (the broker's time), else when the ledger noted it. UTC ms.
fn at_of(fill: &Value) -> Option<i64> {
    ms_of(&fill["filled_at"])
        .as_i64()
        .or_else(|| fill["at"].as_i64())
}

/// The size of the fills and their average price by size.
fn sized(fills: &[&Value]) -> (Decimal, Option<Decimal>) {
    let size: Decimal = fills.iter().filter_map(|f| dec(&f["size"])).sum();
    let paid: Decimal = fills
        .iter()
        .filter_map(|f| Some(dec(&f["size"])? * dec(&f["price"])?))
        .sum();
    (size, (!size.is_zero()).then(|| paid / size))
}

/// The bindings of the pairs as they stand: which send orders for this account's signals
/// (`auto`), and which only write their calls down (`manual`).
fn modes(data_root: &Path, account: &str) -> Vec<Value> {
    let Ok(watch) = crate::fx_watch::read_watch(data_root) else {
        return Vec::new();
    };
    watch
        .pairs
        .iter()
        .flat_map(|(pair, bindings)| bindings.iter().map(move |binding| (pair, binding)))
        .map(|(pair, binding)| {
            let mark = binding.auto.as_ref().filter(|a| a.account == account);
            json!({
                "pair": pair,
                "strategy": {"id": binding.strategy.id, "version": binding.strategy.version},
                "signal": binding.signal,
                "mode": if mark.is_some() { "auto" } else { "manual" },
                // Since when: the mark's own time, else the binding's last change.
                "since": mark.map_or(binding.changed, |a| a.marked_at),
            })
        })
        .collect()
}

pub(crate) fn read(
    data_root: &Path,
    account: &BoundAccount,
    (from, to): (Option<&str>, Option<&str>),
    pair: Option<&str>,
    now: i64,
) -> Answer {
    let pair = pair.map(crate::fx_view::pair_of).transpose()?;
    let range = || {
        refuse(
            400,
            "INVALID_RANGE",
            "from と to は UTC のミリ秒（整数）で、from は to より前にします",
        )
    };
    let ms = |text: Option<&str>| match text {
        None => Ok(None),
        Some(text) => text
            .parse::<i64>()
            .ok()
            .filter(|v| v.unsigned_abs() < 1 << 50)
            .map(Some)
            .ok_or_else(range),
    };
    let to = ms(to)?.unwrap_or(now);
    let from = ms(from)?.unwrap_or(to - DAYS_BEFORE * DAY_MS);
    if from >= to {
        return Err(range());
    }
    let manual = Ledger::new(data_root, &account.account_id);
    let (pressed, mut fills) = fold(&manual.lines()?);
    let (signalled, sent) = fold(&auto::ledger(data_root, &account.account_id).lines()?);
    // A fill is in the ledger of the order that made it, and may be noted in the other as
    // one from outside: once here.
    for fill in sent {
        if fill["fill_id"].is_null() || !fills.iter().any(|f| f["fill_id"] == fill["fill_id"]) {
            fills.push(fill);
        }
    }
    let mut by_position: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for fill in &fills {
        if let Some(position) = fill["position"].as_str() {
            by_position.entry(position).or_default().push(fill);
        }
    }
    let mut rows: Vec<(i64, Value)> = Vec::new();
    for (position, of) in by_position {
        let (opens, closes): (Vec<&Value>, Vec<&Value>) =
            of.iter().partition(|f| f["position_effect"] == "OPEN");
        let first = opens.first().or(closes.first()).copied();
        let Some(symbol) = first.and_then(|f| f["pair"].as_str()) else {
            continue;
        };
        if pair.is_some_and(|only| only != symbol) {
            continue;
        }
        // The side held: the opening fill's, else the opposite of the closing one's.
        let side = match (opens.first(), closes.first()) {
            (Some(open), _) => open["side"].as_str().map(str::to_owned),
            (None, Some(close)) => close["side"].as_str().map(|s| opposite(s).to_owned()),
            (None, None) => None,
        };
        let (opened, open_price) = sized(&opens);
        let (closed, close_price) = sized(&closes);
        let opened_at = opens.iter().filter_map(|f| at_of(f)).min();
        let last_close = closes.iter().filter_map(|f| at_of(f)).max();
        // Over once as much was closed as was opened; one whose opening the ledgers do not
        // have is over at any close they have.
        let over = !closes.is_empty() && (opens.is_empty() || closed >= opened);
        let closed_at = last_close.filter(|_| over);
        if closed_at.is_some_and(|at| at < from) || opened_at.is_some_and(|at| at > to) {
            continue;
        }
        let entry = opens
            .iter()
            .find_map(|f| step_of(&signalled, &f["client_id"]));
        let by_hand = opens
            .iter()
            .any(|f| step_of(&pressed, &f["client_id"]).is_some());
        let origin = match (&entry, by_hand) {
            (Some(_), _) => "auto",
            (None, true) => "manual",
            (None, false) => "outside",
        };
        // What closed it, fill by fill: an order sent because the Strategy's record moved on
        // (`RULE`), one pressed for (`PERSON`), a stop or a limit left with the broker
        // (`RESTING`: of the entry sent for a signal, or put by hand), or none of QRP's.
        let ends: Vec<Value> = closes
            .iter()
            .map(|fill| {
                let id = &fill["client_id"];
                let by = match (step_of(&signalled, id), step_of(&pressed, id)) {
                    (Some((plan, _)), _) if plan.plan["auto"]["role"] == "exit" => "RULE",
                    (Some(_), _) => "RESTING",
                    (None, Some((_, step)))
                        if step["stop_price"].is_string() || step["take_price"].is_string() =>
                    {
                        "RESTING"
                    }
                    (None, Some(_)) => "PERSON",
                    (None, None) => "OUTSIDE",
                };
                json!({"at": at_of(fill), "size": fill["size"], "price": fill["price"], "by": by,
                    "realized_pnl": fill["realized_pnl"]})
            })
            .collect();
        let pip = pip_of(symbol);
        let moved =
            open_price
                .zip(close_price)
                .zip(side.as_deref())
                .map(|((open, close), side)| {
                    if side == "BUY" {
                        close - open
                    } else {
                        open - close
                    }
                });
        let pnl: Vec<Decimal> = closes
            .iter()
            .filter_map(|f| dec(&f["realized_pnl"]))
            .collect();
        let row = json!({
            "position": position, "pair": symbol, "side": side,
            "size": (!opens.is_empty()).then(|| text(opened)),
            "closed_size": text(closed),
            "opened_at": opened_at, "closed_at": closed_at,
            "open_price": open_price.map(|p| text(price_of(symbol, p))),
            "close_price": close_price.map(|p| text(price_of(symbol, p))),
            "pips": moved.map(|m| text((m / pip).round_dp(1))),
            "realized_pnl": (!pnl.is_empty()).then(|| text(pnl.iter().sum())),
            "origin": origin,
            // Who watches for its end: the Strategy's rules for one sent for a signal, the
            // person for one pressed for.
            "keeper": match origin {
                "auto" => json!("strategy"),
                "manual" => json!("person"),
                _ => Value::Null,
            },
            "strategy": entry.map(|(plan, _)| plan.plan["auto"]["strategy"].clone()),
            "closes": ends,
            "closed_by": ends.last().map(|end| end["by"].clone()).filter(|_| over),
        });
        rows.push((opened_at.or(last_close).unwrap_or(0), row));
    }
    // The newest first.
    rows.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let noted = fills.iter().filter_map(|f| f["at"].as_i64()).max();
    Ok(Response::json(
        200,
        &json!({
            "account": account.account_id,
            "from": from, "to": to,
            "bindings": modes(data_root, &account.account_id),
            "positions": rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
            // The last time a fill was noted in either ledger: what came after is not here.
            "fills_noted_at": noted,
            "as_of": now,
        }),
    ))
}
