//! `account`: several runs side by side on one account's cash (docs/spec/qql.md 2.11).
//!
//! Each operation is a `portfolio` query of one run over the whole period: its Preview from
//! its own initial cash is the operation's twin. The twins' fills are then replayed on one
//! account by the rules of an operation bound to an account (`qrp_strategy::replay`,
//! docs/spec/live.md §3): the SELLs always sent, the BUYs in the order of `priority` while
//! the money covers them, a BUY left out never bought later while its twin goes on as if it
//! had been. The answer says what was left out and how the account went beside the twins.

use std::collections::BTreeMap;
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use qrp_data::View;
use qrp_dsl::Settings;
use qrp_strategy::{
    BoundNote, BoundSide, PreviewArea, Replay, Share, Twin, TwinAdjustment, TwinFill,
    TwinSettlement, preview, replay,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::portfolio::{self, Portfolio, Resolved, number};
use crate::query::{hex, valid_name};

/// The most operations of one query.
pub const MAX_OPERATIONS: usize = 8;
/// The most left-out BUYs listed (all are counted).
const DROPS_LISTED: usize = 200;

const FIELDS: [&str; 4] = ["kind", "cash", "share", "operations"];

/// One operation of the account.
#[derive(Clone, Debug)]
pub struct AccountOperation {
    pub name: String,
    pub priority: u32,
    pub portfolio: Portfolio,
}

/// A checked `account` query.
#[derive(Clone, Debug)]
pub struct Account {
    pub canonical: Value,
    pub id: String,
    /// The account's cash at the start, yen.
    pub cash: f64,
    pub share: Share,
    pub operations: Vec<AccountOperation>,
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// Checks an `account` query. `resolve` gives the definitions of the operations' strategies,
/// as for `portfolio`.
pub fn compile(
    query: &Value,
    resolve: &dyn Fn(&Value) -> Result<Resolved, QqlError>,
) -> Result<Account, QqlError> {
    let Value::Object(map) = query else {
        return Err(invalid("問い合わせはJSONのobjectです"));
    };
    if let Some(unknown) = map.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(invalid(format!(
            "知らない項目 `{unknown}` があります（{}）",
            FIELDS.join(", ")
        )));
    }
    let cash = match &query["cash"] {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|c| c.is_finite() && *c > 0.0)
    .ok_or_else(|| invalid("cash（口座の最初の現金、円）は正の数で指定します"))?;
    let share = match query["share"].as_str() {
        Some("fixed") => Share::Fixed,
        Some("pool") => Share::Pool,
        _ => {
            return Err(invalid(
                "share は \"fixed\"（運用ごとの現金の内で買う）か \"pool\"（口座の現金だけで止める）を指定します",
            ));
        }
    };
    let listed = query["operations"]
        .as_array()
        .filter(|o| !o.is_empty() && o.len() <= MAX_OPERATIONS)
        .ok_or_else(|| {
            invalid(format!(
                "operations は1〜{MAX_OPERATIONS}件の配列です（{{name, priority, portfolio}}）"
            ))
        })?;
    let mut operations: Vec<AccountOperation> = Vec::with_capacity(listed.len());
    for (n, spec) in listed.iter().enumerate() {
        let place = format!("operations[{n}]");
        let Value::Object(spec) = spec else {
            return Err(invalid(format!(
                "{place} は {{name, priority, portfolio}} のobjectです"
            )));
        };
        if let Some(unknown) = spec
            .keys()
            .find(|k| !["name", "priority", "portfolio"].contains(&k.as_str()))
        {
            return Err(invalid(format!(
                "{place} に知らない項目 `{unknown}` があります（name, priority, portfolio）"
            )));
        }
        let name = spec
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| valid_name(name))
            .ok_or_else(|| invalid(format!("{place}.name は英字か_で始まる英数字と_です")))?;
        if operations.iter().any(|o| o.name == name) {
            return Err(invalid(format!("{place}.name `{name}` が重なっています")));
        }
        let priority = spec
            .get("priority")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .ok_or_else(|| {
                invalid(format!(
                    "{place}.priority（口座の現金が足りない朝に先に通す順。小さいほうが先）は0以上の整数で指定します"
                ))
            })?;
        let sub = spec.get("portfolio").unwrap_or(&Value::Null);
        if !sub["windows"].is_null() {
            return Err(invalid(format!(
                "{place}.portfolio に windows は書けません（期間全体を1回で流します）"
            )));
        }
        let portfolio = portfolio::compile(sub, resolve)
            .map_err(|e| QqlError::new(e.code, format!("{place}.portfolio: {}", e.message)))?;
        if portfolio.runs.len() != 1 {
            return Err(invalid(format!(
                "{place}.portfolio の流し方は1本にします（いま{}本。vary の選択肢は1つずつ）",
                portfolio.runs.len()
            )));
        }
        if let Some(first) = operations.first()
            && (first.portfolio.from, first.portfolio.to) != (portfolio.from, portfolio.to)
        {
            return Err(invalid(format!(
                "{place}.portfolio の period が operations[0] と違います（同じ期間にします）"
            )));
        }
        operations.push(AccountOperation {
            name: name.to_owned(),
            priority,
            portfolio,
        });
    }
    let listing = |of: &dyn Fn(&Portfolio) -> Value| -> Value {
        operations
            .iter()
            .map(|o| json!({"name": o.name, "priority": o.priority, "portfolio": of(&o.portfolio)}))
            .collect()
    };
    let share_name = json!(share);
    let canonical = json!({
        "kind": "account",
        "cash": cash,
        "share": share_name,
        "operations": listing(&|p| p.canonical.clone()),
    });
    // What decides the computation: the operations by the ids of their runs.
    let identity = json!({
        "kind": "account",
        "cash": cash,
        "share": share_name,
        "operations": listing(&|p| json!(p.id)),
    });
    Ok(Account {
        id: hex(&Sha256::digest(identity.to_string().as_bytes())),
        canonical,
        cash,
        share,
        operations,
    })
}

/// The twin of one operation: its Preview over the period, read back from `area`.
fn twin_of(
    view: &View,
    settings: Option<&Settings>,
    operation: &AccountOperation,
    area: &Path,
) -> Result<Twin, QqlError> {
    let place = |e: QqlError| QqlError::new(e.code, format!("{}: {}", operation.name, e.message));
    let run =
        portfolio::window_preview(view, settings, &operation.portfolio, 0, 0).map_err(place)?;
    let parameters: Vec<(&str, qrp_dsl::ParamValue)> = run
        .parameters
        .iter()
        .map(|(name, value)| (name.as_str(), *value))
        .collect();
    preview(
        view,
        &run.definition,
        &parameters,
        &run.request,
        area,
        |_| ControlFlow::Continue(()),
    )
    .map_err(|e| QqlError::new(e.code, format!("{}: {}", operation.name, e.message)))?;
    let unread = |e: std::io::Error| {
        QqlError::new(
            "QQL_INTERNAL",
            format!("{}: 試算の記録を読めません: {e}", operation.name),
        )
    };
    let records = PreviewArea::open(area).map_err(unread)?;
    let ranks: BTreeMap<u64, Option<u32>> = records
        .orders()
        .map_err(unread)?
        .into_iter()
        .map(|o| (o.order_id, o.priority))
        .collect();
    let fills = records
        .fills()
        .map_err(unread)?
        .into_iter()
        .map(|f| TwinFill {
            day: f.fill_time[..10].to_owned(),
            side: if f.quantity < 0 {
                BoundSide::Sell
            } else {
                BoundSide::Buy
            },
            quantity: f.quantity.unsigned_abs(),
            price: f.price,
            cost: f.cost,
            rank: ranks.get(&f.order_id).copied().flatten(),
            instrument_id: f.instrument_id,
        })
        .collect();
    Ok(Twin {
        priority: operation.priority,
        allotment: run
            .request
            .initial_cash
            .to_string()
            .parse()
            .unwrap_or(f64::NAN),
        fills,
        adjustments: records
            .share_adjustments()
            .map_err(unread)?
            .into_iter()
            .map(|a| TwinAdjustment {
                day: a.effective_time[..10].to_owned(),
                instrument_id: a.instrument_id,
                quantity_before: a.quantity_before,
                quantity_after: a.quantity_after,
                cash: a.cash_in_lieu - a.tax,
            })
            .collect(),
        settlements: records
            .summary()
            .map_err(unread)?
            .settlements
            .into_iter()
            .map(|s| TwinSettlement {
                day: s.effective_time[..10].to_owned(),
                instrument_id: s.instrument_id,
                quantity: s.quantity,
                cash: s.cash_in - s.tax,
            })
            .collect(),
        closes: records
            .holdings()
            .map_err(unread)?
            .into_iter()
            .map(|h| (h.as_of[..10].to_owned(), h.instrument_id, h.price))
            .collect(),
        equity: records
            .equity_curve()
            .map_err(unread)?
            .into_iter()
            .map(|p| (p.as_of[..10].to_owned(), p.equity))
            .collect(),
    })
}

/// Runs `account` over `view` under the Service's `settings` (where an operation names
/// none), in `scratch`, a directory owned by this run and removed afterwards.
pub fn run(
    view: &mut View,
    settings: Option<&Settings>,
    account: &Account,
    scratch: &Path,
) -> Result<Value, QqlError> {
    let twins: Result<Vec<Twin>, QqlError> = account
        .operations
        .iter()
        .enumerate()
        .map(|(n, operation)| twin_of(view, settings, operation, &scratch.join(n.to_string())))
        .collect();
    let _ = fs::remove_dir_all(scratch);
    let twins = twins?;
    let replayed = replay(&twins, account.cash, account.share);
    Ok(result_of(account, &twins, &replayed))
}

/// The largest fall of `values` from an earlier high, as a (negative) share of that high.
fn max_drawdown(values: impl Iterator<Item = f64>) -> f64 {
    let (mut high, mut worst) = (f64::NEG_INFINITY, 0.0_f64);
    for value in values {
        high = high.max(value);
        if high > 0.0 {
            worst = worst.min(value / high - 1.0);
        }
    }
    worst
}

fn mean(values: impl Iterator<Item = f64>) -> Value {
    let (mut sum, mut n) = (0.0, 0usize);
    for value in values.filter(|v| v.is_finite()) {
        sum += value;
        n += 1;
    }
    if n == 0 {
        Value::Null
    } else {
        number(sum / n as f64)
    }
}

fn note_name(note: BoundNote) -> String {
    json!(note).as_str().unwrap_or_default().to_owned()
}

fn result_of(account: &Account, twins: &[Twin], replayed: &Replay) -> Value {
    let days = &replayed.days;
    let last = days.last();
    let operations: Vec<Value> = account
        .operations
        .iter()
        .enumerate()
        .map(|(t, operation)| {
            let allotment = twins[t].allotment;
            let drops: Vec<_> = replayed.drops.iter().filter(|d| d.twin == t).collect();
            let mut by_note: BTreeMap<String, (u64, f64)> = BTreeMap::new();
            for drop in &drops {
                let entry = by_note.entry(note_name(drop.note)).or_default();
                entry.0 += 1;
                entry.1 += drop.amount;
            }
            let of = |equity: f64| {
                json!({
                    "final_equity": number(equity),
                    "total_return": number(equity / allotment - 1.0),
                })
            };
            let mut alone = of(last.map_or(allotment, |d| d.twins[t].twin_equity));
            alone["max_drawdown"] =
                number(max_drawdown(days.iter().map(|d| d.twins[t].twin_equity)));
            let mut within = of(last.map_or(allotment, |d| d.twins[t].equity));
            within["max_drawdown"] = number(max_drawdown(days.iter().map(|d| d.twins[t].equity)));
            within["cash_share_mean"] =
                mean(days.iter().map(|d| d.twins[t].cash / d.twins[t].equity));
            json!({
                "name": operation.name,
                "priority": operation.priority,
                "initial_cash": number(allotment),
                "alone": alone,
                "in_account": within,
                "buys": twins[t].fills.iter().filter(|f| f.side == BoundSide::Buy).count(),
                "left_out": {
                    "count": drops.len(),
                    "amount": number(drops.iter().map(|d| d.amount).sum()),
                    "by_note": by_note.into_iter().map(|(note, (count, amount))| {
                        (note, json!({"count": count, "amount": number(amount)}))
                    }).collect::<serde_json::Map<_, _>>(),
                },
            })
        })
        .collect();
    let final_equity = last.map_or(account.cash, |d| d.account_equity);
    let listed: Vec<Value> = replayed
        .drops
        .iter()
        .take(DROPS_LISTED)
        .map(|d| {
            json!({
                "day": d.day,
                "operation": account.operations[d.twin].name,
                "instrument_id": d.instrument_id,
                "amount": number(d.amount),
                "note": d.note,
            })
        })
        .collect();
    json!({
        "kind": "account",
        "share": replayed.share,
        "days": days.len(),
        "period": {
            "from": days.first().map(|d| d.day.clone()),
            "to": last.map(|d| d.day.clone()),
        },
        "account": {
            "initial_cash": number(account.cash),
            "final_equity": number(final_equity),
            "total_return": number(final_equity / account.cash - 1.0),
            "max_drawdown": number(max_drawdown(days.iter().map(|d| d.account_equity))),
            "cash_share_mean": mean(days.iter().map(|d| d.account_cash / d.account_equity)),
            "largest_instrument_share": {
                "max": number(days.iter().map(|d| d.largest_instrument_share).fold(0.0, f64::max)),
                "mean": mean(days.iter().map(|d| d.largest_instrument_share)),
            },
            "days_sharing_an_instrument": days.iter().filter(|d| d.shared_instruments > 0).count(),
            "short_mornings": replayed.short_mornings,
            "buys_sent": replayed.buys_sent,
            "buys_shared": replayed.buys_shared,
        },
        "operations": operations,
        "left_out": {"count": replayed.drops.len(), "listed": listed},
        "assumptions": [
            "SELLS_FUND_SAME_MORNING_BUYS",
            "A_BUY_LEFT_OUT_IS_NOT_BOUGHT_LATER_AND_ITS_TWIN_GOES_ON",
        ],
    })
}
