//! The operations' HTTP API (docs/spec/operations.md): a saved Strategy version run on a
//! virtual account of its own from a start day, advanced to the Data Plane's last day at
//! creation and by the daily batch (compute.rs). The successor of `/api/tradings`.
//!
//! Every answer is facts only: the stop of an advance and the days that went on without BUYs
//! are told as they are (`notice`), with the line saying what to check by hand, and no
//! verdict.

use std::path::Path;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use qrp_dsl::ParamValue;
use qrp_strategy::{
    AccountKind, EffectiveBudget, Operation, OperationAccount, OperationDefinition, OperationStore,
    PreviewRequest, SettingsRecord, SettingsRequest, StoreError, StrategyStore, TradingError,
    operation_notice,
};
use serde_json::{Value, json};

use crate::clock;
use crate::features::{self, Previews};
use crate::http::Response;
use crate::run_setup::{RunSetup, run_setup};

type Answer = Result<Response, Response>;

pub fn route(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", []) => create(data_root, previews, build_id, body),
        ("GET", [id]) => detail(data_root, id),
        ("POST", [id, "settings"]) => settings(data_root, id, body),
        ("POST", [id, "switch", "check"]) => switch_check(data_root, id, body),
        ("POST", [id, "switch"]) => switch(data_root, build_id, id, body),
        ("POST", [id, "stop"]) => stop(data_root, id, body),
        ("POST", [id, "delete"]) => delete(data_root, id, body),
        _ => return None,
    })
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

fn confirmed(body: &Value) -> Result<(), Response> {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    Ok(())
}

fn operation_error(error: TradingError) -> Response {
    let status = match error.code {
        "OPERATION_NOT_FOUND" | "STRATEGY_NOT_FOUND" => 404,
        "OPERATION_STORE_UNAVAILABLE" => 500,
        "CANNOT_RESUME_VIRTUAL" | "OPERATION_ACTIVE" | "OPERATION_SWITCH_REFUSED" => 409,
        _ => 400,
    };
    Response::error(status, error.code, &error.message)
}

/// The name of an operation: the name it was given, else its Strategy version's name.
pub(crate) fn strategy_name(data_root: &Path, definition: &OperationDefinition) -> Option<String> {
    StrategyStore::new(data_root)
        .get(&definition.strategy_id, definition.version)
        .ok()
        .map(|saved| saved.name().to_owned())
}

/// A yen amount as a decimal string (`300000`, not `300000.0`).
fn yen(value: f64) -> String {
    format!("{value}")
}

fn effective_json(e: &EffectiveBudget) -> Value {
    json!({
        "as_of_day": e.as_of_day,
        "operation_cash": yen(e.operation_cash),
        "held_cost": yen(e.held_cost),
        "usable": yen(e.usable),
        "account_available": e.account_available.map(yen),
        "account_available_source": {
            "method": if e.account_available.is_some() { json!(e.account_available_source) } else { Value::Null },
            "read_at": Value::Null,
        },
        "earlier_in_order": yen(e.earlier_in_order),
        "effective": yen(e.effective),
        "smaller_side": e.smaller_side,
    })
}

/// The state of an operation: `STOPPED` once stopped, `WAITING` while nothing is recorded
/// (the start day is after the Data Plane's last day, or no advance has run), else `RUNNING`.
fn state(operation: &Operation, recorded: bool) -> &'static str {
    if operation.stopped_at.is_some() {
        "STOPPED"
    } else if recorded {
        "RUNNING"
    } else {
        "WAITING"
    }
}

/// One operation as the list and the detail show it.
fn operation_json(data_root: &Path, store: &OperationStore, operation: &Operation) -> Value {
    let d = &operation.definition;
    let id = &d.operation_id;
    let now = operation.settings_as_of(None);
    let journal = store.journal(id).unwrap_or_default();
    let materials = store.materials(id).ok().flatten();
    let notice = operation_notice(store, id).ok().flatten();
    json!({
        "operation_id": id,
        "created_at": d.created_at,
        "name": d.name,
        "strategy_id": d.strategy_id,
        "version": operation.version_in_force(),
        // The newer version a following operation waits for (it could not be switched to).
        "wanted_version": operation.waiting_version().filter(|_| now.follow).map(|(version, _, _)| version),
        "follow": now.follow,
        "strategy_name": strategy_name(data_root, d),
        "parameters": now.parameters,
        "from": d.from,
        "account": {
            "kind": d.account.kind,
            "account_id": d.account.account_id,
            "label": match &d.account.account_id {
                Some(account_id) => crate::accounts::bound(data_root, account_id)
                    .map_or_else(|_| account_id.clone(), |a| a.name),
                None => "仮想口座(この運用専用)".to_owned(),
            },
            "initial_cash": d.account.initial_cash,
        },
        "batch_enabled": operation.batch_enabled(),
        "stopped_at": operation.stopped_at,
        "can_resume": false,
        "budget_jpy": now.budget_jpy,
        "reinvest": now.reinvest,
        "priority": now.priority,
        "settings_version": now.settings_version,
        "provider": d.provider.id(),
        "commission_rate": d.commission_rate,
        "slippage_bps": d.slippage_bps,
        "settings": d.settings,
        "effective": materials.as_ref().map_or(Value::Null, |(_, e)| effective_json(e)),
        "book": materials.as_ref().map_or(Value::Null, |(b, _)| json!({
            "day": b.day, "cash": yen(b.cash), "holdings_value": yen(b.holdings_value),
            "equity": yen(b.equity),
        })),
        "last": journal.last().map_or(Value::Null, |e| json!({
            "day": e.day, "equity": yen(e.equity), "cash": yen(e.cash),
            "holdings": e.holdings.len(), "next_orders": e.next_orders.len(),
            "restated": store.restated_now(id),
        })),
        "state": state(operation, !journal.is_empty()),
        "notice": notice,
    })
}

/// `GET /api/operations`: every operation that was not deleted, by number.
fn list(data_root: &Path) -> Answer {
    let store = OperationStore::new(data_root);
    let operations = store.list().map_err(operation_error)?;
    let rows: Vec<Value> = operations
        .iter()
        .map(|o| operation_json(data_root, &store, o))
        .collect();
    Ok(Response::json(200, &json!({ "operations": rows })))
}

/// The latest result of a run, as the detail of an operation gives it: the summary of the
/// area with its equity curve, and what stands at its last day (the orders not yet filled,
/// the holdings). A Preview's area is read the same way (`POST
/// /api/strategies/preview/latest`), so a run from a start day to the last day of the data
/// shows what an operation started that day would.
pub(crate) fn latest_of(area: &qrp_strategy::PreviewArea) -> Option<Value> {
    let summary = area.summary().ok()?;
    let mut result = serde_json::to_value(&summary.result).ok()?;
    result["equity_curve"] = json!(area.equity_curve_with_book().unwrap_or_default());
    Some(json!({
        "decision_start": summary.decision_start,
        "decision_end": summary.decision_end,
        "result": result,
        "counts": summary.counts,
        "decisions": summary.decisions,
        "unquoted_holdings": summary.unquoted_holdings,
        "unquoted_totals": summary.unquoted_totals(),
        "unknown_cells": summary.unknown_cells,
        "fractional_adjustments": summary.fractional_adjustments,
        "settlements": summary.settlements,
        "open_orders": summary.open_orders,
        "open_holdings": summary.open_holdings,
        "trades": summary.trades,
    }))
}

/// `GET /api/operations/{id}`: the row, the journal (oldest first), the latest result (the
/// area of the latest advance: its summary and equity curve; its detail tables are read with
/// `operation_id` by the Strategy detail APIs) and the settings history.
fn detail(data_root: &Path, operation_id: &str) -> Answer {
    let store = OperationStore::new(data_root);
    let operation = store.get(operation_id).map_err(operation_error)?;
    let journal = store.journal(operation_id).map_err(operation_error)?;
    let area = qrp_strategy::PreviewArea::open(&store.area(operation_id)).ok();
    let latest = area.and_then(|area| latest_of(&area));
    let mut out = operation_json(data_root, &store, &operation);
    out["journal"] = json!(journal);
    out["restated"] = json!(store.restated_now(operation_id));
    out["latest"] = latest.unwrap_or(Value::Null);
    out["settings_history"] = json!(operation.history);
    out["versions"] = json!(operation.version_history());
    // A bound operation: its ledger (the orders proposed and what became of them) and what
    // it really holds by the ledger alone. A virtual one has neither.
    if operation.definition.account.kind == AccountKind::Bound {
        let rows = store.ledger(operation_id).map_err(operation_error)?;
        let allotment = operation
            .definition
            .account
            .initial_cash
            .parse()
            .unwrap_or(0.0);
        out["ledger_book"] = json!(qrp_strategy::ledger_book(&rows, allotment));
        out["ledger"] = json!(rows);
    }
    Ok(Response::json(200, &out))
}

/// The account a bound operation is created on and its allotment (`budget_jpy`): the
/// account orders (stage 3 or more) and counts in yen. The allotment is the operation's own
/// and grows with what it earns; the account's `budget` does not cap it (what the account
/// can really pay is read as its buying power when the orders are sent).
fn bound_account(data_root: &Path, body: &Value) -> Result<(String, String), Response> {
    let account_id = body["account"]["account_id"].as_str().ok_or_else(|| {
        bad(
            "INVALID_OPERATION",
            "account.account_id(QuantsDig の口座)を指定します",
        )
    })?;
    let account = crate::accounts::bound(data_root, account_id)?;
    if account.stage < 3 {
        return Err(Response::error(
            409,
            "ACCOUNT_STAGE_TOO_LOW",
            "この口座は発注の段階(3以上)になっていません。口座の画面で段階を上げてください",
        ));
    }
    if account.currency != "JPY" {
        return Err(bad(
            "ACCOUNT_CURRENCY_MISMATCH",
            "運用は円で数えます。通貨が JPY の口座を指定します",
        ));
    }
    let allotment = yen_field(body, "budget_jpy")?.ok_or_else(|| {
        bad(
            "INVALID_OPERATION",
            "budget_jpy(この運用への割り付け)を指定します",
        )
    })?;
    Ok((account_id.to_owned(), allotment))
}

/// A yen field of a body as a decimal string (a string or a number), if present.
fn yen_field(body: &Value, name: &str) -> Result<Option<String>, Response> {
    match &body[name] {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().parse::<f64>().is_ok() => Ok(Some(s.trim().to_owned())),
        Value::Number(n) => Ok(Some(n.to_string())),
        _ => Err(bad(
            "INVALID_OPERATION",
            &format!("{name} は円の数値で指定します"),
        )),
    }
}

fn not_supported(message: &str) -> Response {
    bad("OPERATION_SETTING_NOT_SUPPORTED", message)
}

/// `POST /api/operations` (docs/spec/operations.md): checks the request as a Preview of
/// `from` to the last day would be, saves the operation with the current Settings, and
/// advances it (an interactive job). Answers the detail.
fn create(data_root: &Path, previews: &Previews, build_id: &str, body: &Value) -> Answer {
    let started = Instant::now();
    crate::demo::refuse_while_active(data_root, "運用")?;
    confirmed(body)?;
    let Some(strategy_id) = body["strategy_id"].as_str() else {
        return Err(bad(
            "INVALID_OPERATION",
            "保存したStrategyの strategy_id を指定します（version は省略すると最新の版）",
        ));
    };
    let strategies = StrategyStore::new(data_root);
    // The version the operation starts on: the one named, else the Strategy's latest.
    let version = match &body["version"] {
        Value::Null => strategies
            .saved_times(strategy_id)
            .ok()
            .and_then(|saved| saved.iter().map(|(n, _)| *n).max())
            .ok_or_else(|| crate::strategies::version_not_found(data_root, strategy_id, None))?,
        other => other
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                bad(
                    "INVALID_OPERATION",
                    "version は整数です（省略すると最新の版）",
                )
            })?,
    };
    // Whether it follows the Strategy's latest version (the default) or stays on `version`.
    let account = &body["account"];
    // An operation bound to an account stays on its version unless asked to follow: a save
    // alone does not change what the account trades (docs/spec/live.md §3).
    let follow = match &body["follow"] {
        Value::Null => account["kind"] != "bound",
        Value::Bool(b) => *b,
        _ => return Err(bad("INVALID_OPERATION", "follow は真偽値です")),
    };
    // The account is chosen at creation: the operation's own virtual one, or a QRP account
    // bound to a broker's.
    let bound_to = match account["kind"].as_str() {
        Some("virtual") => None,
        Some("bound") => Some(bound_account(data_root, body)?),
        Some("real") => {
            return Err(Response::error(
                409,
                "REAL_ACCOUNT_NOT_READY",
                "実口座の運用はまだ使えません",
            ));
        }
        _ => {
            return Err(bad(
                "INVALID_OPERATION",
                "account.kind は virtual か bound を指定します",
            ));
        }
    };
    // A bound operation computes from its allotment; a virtual one from its account's cash.
    let initial_cash = match &bound_to {
        Some((_, allotment)) => allotment.clone(),
        None => yen_field(account, "initial_cash")?.ok_or_else(|| {
            bad(
                "INVALID_OPERATION",
                "account.initial_cash(仮想口座の初期資金)を指定します",
            )
        })?,
    };
    // In this stage the budget is the account's whole cash and the profit is reinvested.
    if let Some(budget) = yen_field(body, "budget_jpy")?
        && budget.parse::<f64>().ok() != initial_cash.parse::<f64>().ok()
    {
        return Err(not_supported(
            "予算は口座の初期資金と同じ額だけを指定できます（予算の変更はまだ使えません）",
        ));
    }
    if body["reinvest"] == Value::Bool(false) {
        return Err(not_supported(
            "再投資の切り替えはまだ使えません（利益は再投資されます）",
        ));
    }
    if body["batch_enabled"] == Value::Bool(false) {
        return Err(not_supported(
            "日バッチの対象にしない運用は作れません（作ったあとの停止は一方通行です）",
        ));
    }
    let saved = strategies
        .get(strategy_id, version)
        .map_err(|error| match error {
            StoreError::NotFound => {
                crate::strategies::version_not_found(data_root, strategy_id, Some(version))
            }
            other => crate::strategies::store_error(other),
        })?;
    // A deleted Strategy is not run as a new operation (an old one's versions stay readable).
    if strategies.is_deleted(strategy_id) {
        return Err(crate::strategies::version_not_found(
            data_root,
            strategy_id,
            Some(version),
        ));
    }
    let from = features::day(body, "from")?;
    // The run reads the cash from the account's field.
    let mut setup_body = body.clone();
    setup_body["initial_cash"] = json!(initial_cash);
    let RunSetup {
        parameters,
        values,
        initial_cash: cash,
        costs,
        provider,
        saved_settings,
        settings,
        withholding_tax,
        budget_follows_cash,
        max_positions,
        position_budget,
    } = run_setup(data_root, &setup_body, "INVALID_OPERATION")?;
    // An operation may name its own tax (an account that withholds none, a broker's paper
    // account); without the key it is the Service's Settings, as it always was.
    let withholding_tax = match body.get("withholding_tax") {
        None | Some(Value::Null) => withholding_tax,
        Some(Value::Bool(on)) => *on,
        Some(_) => {
            return Err(bad(
                "INVALID_OPERATION",
                "withholding_tax は真偽値で指定します（省略すると設定の値）",
            ));
        }
    };
    let costs = qrp_engine::Costs {
        withholding_tax,
        ..costs
    };
    // The most one instrument may cost decides the result, so the request names it (a number
    // of yen, or null for none): a body without the key is refused, not read as none.
    if body.get("position_budget").is_none() {
        return Err(bad(
            "RUN_CONDITIONS_REQUIRED",
            "position_budget（1銘柄あたりの予算、円の整数。使わないなら null）を指定します",
        ));
    }
    let (add_buy, reserve_ratio) = crate::run_setup::holding_rule(body, "INVALID_OPERATION")?;
    crate::run_setup::refuse_account_spec(body, "INVALID_OPERATION")?;
    let record = SettingsRecord::new(saved_settings, withholding_tax, budget_follows_cash)
        .with_max_positions(max_positions)
        .with_position_budget(position_budget)
        .with_holding(add_buy, reserve_ratio);
    let view = features::open_view(data_root)?;
    let to = view
        .daily_market_coverage()
        .map_or(from, |c| c.last.max(from));
    // What an account traded cannot be made up afterwards: a bound operation starts at the
    // data's last day or later (an earlier start is a computation, not an operation).
    if bound_to.is_some()
        && let Some(last) = view.daily_market_coverage().map(|c| c.last)
        && from < last
    {
        return Err(bad(
            "INVALID_OPERATION",
            &format!("口座に結び付けた運用の from は、データの最後の日（{last}）以降を指定します"),
        ));
    }
    let named: Vec<(&str, ParamValue)> = values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let request = PreviewRequest {
        holding: record.holding(),
        from,
        to,
        initial_cash: cash,
        costs,
        settings,
        sizing: qrp_strategy::providers::TACHIBANA,
        provider,
        record_volume: false,
    };
    // The Feature calls of the Strategy are expanded as every run does (docs/spec/dsl.md §9).
    let expanded =
        crate::strategies::expanded(data_root, crate::strategies::saved_definition(&saved)?)?;
    if let Err(error) = qrp_strategy::check(&view, &expanded, &named, &request) {
        return Err(Response::json(
            400,
            &json!({"error": {"code": error.code, "message": error.message}}),
        ));
    }
    let created_at = clock::now_utc();
    let name = body["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let initial_text = cash.to_string();
    let account_id = bound_to.map(|(id, _)| id);
    let definition = OperationStore::new(data_root)
        .create(|id| OperationDefinition {
            operation_id: id.to_owned(),
            name: name.clone(),
            strategy_id: strategy_id.to_owned(),
            version,
            parameters: parameters.clone(),
            from: from.to_string(),
            account: OperationAccount {
                kind: if account_id.is_some() {
                    AccountKind::Bound
                } else {
                    AccountKind::Virtual
                },
                account_id: account_id.clone(),
                initial_cash: initial_text.clone(),
            },
            commission_rate: costs.commission_rate,
            slippage_bps: costs.slippage_bps,
            provider,
            settings: record.clone(),
            budget_jpy: initial_text.clone(),
            reinvest: true,
            priority: 1,
            created_at: created_at.clone(),
        })
        .map_err(operation_error)?;
    let id = definition.operation_id.clone();
    if follow {
        OperationStore::new(data_root)
            .follow_from_creation(&id, &created_at, &definition.from)
            .map_err(operation_error)?;
    }
    let advanced = previews.run(Priority::Interactive, Weight::Heavy, |job| {
        let advanced =
            qrp_strategy::advance_operation(&view, data_root, &id, build_id, &created_at);
        let outcome = match &advanced {
            Ok(a) => a.outcome,
            Err(e) => e.code,
        };
        features::log_job("operation_advance", started, outcome, job);
        advanced
    });
    if let Err(error) = advanced {
        // The operation stays (append-only); its detail shows no result until an advance runs.
        eprintln!("qrp service: advance {id}: {error}");
    }
    detail(data_root, &id)
}

/// The first judgment day a change made now applies to: the day after the later of the data's
/// last day and the journal's last day (a change never reaches back to a recorded day).
fn effective_from(data_root: &Path, store: &OperationStore, operation: &Operation) -> String {
    let id = &operation.definition.operation_id;
    let journal_last = store
        .journal(id)
        .ok()
        .and_then(|j| j.last().and_then(|e| qrp_data::Date::parse(&e.day)));
    let data_last = features::open_view(data_root)
        .ok()
        .and_then(|view| view.daily_market_coverage().map(|c| c.last));
    let start = operation.definition.from.clone();
    [journal_last, data_last, qrp_data::Date::parse(&start)]
        .into_iter()
        .flatten()
        .max()
        .map_or(start, |d| d.next().to_string())
}

/// `POST /api/operations/{id}/settings` `{budget_jpy?, reinvest?, batch_enabled?, priority?,
/// parameters?, follow?, effective_from?, memo?, human_confirmed: true}`: changes only the fields named; the change is appended to
/// the history and applies from the next judgment day. Answers the detail.
fn settings(data_root: &Path, operation_id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    let request = SettingsRequest {
        budget_jpy: yen_field(body, "budget_jpy")?,
        reinvest: match &body["reinvest"] {
            Value::Null => None,
            Value::Bool(b) => Some(*b),
            _ => return Err(bad("INVALID_OPERATION", "reinvest は真偽値です")),
        },
        batch_enabled: match &body["batch_enabled"] {
            Value::Null => None,
            Value::Bool(b) => Some(*b),
            _ => return Err(bad("INVALID_OPERATION", "batch_enabled は真偽値です")),
        },
        priority: match &body["priority"] {
            Value::Null => None,
            other => Some(
                other
                    .as_u64()
                    .and_then(|p| u32::try_from(p).ok())
                    .ok_or_else(|| bad("INVALID_OPERATION", "priority は0以上の整数です"))?,
            ),
        },
        parameters: match &body["parameters"] {
            Value::Null => None,
            Value::Object(given) => Some(given.clone()),
            _ => {
                return Err(bad(
                    "INVALID_OPERATION",
                    "parameters は {名前: 値} の形で、変える名前だけを指定します",
                ));
            }
        },
        follow: match &body["follow"] {
            Value::Null => None,
            Value::Bool(b) => Some(*b),
            _ => return Err(bad("INVALID_OPERATION", "follow は真偽値です")),
        },
        memo: body["memo"].as_str().map(str::to_owned),
    };
    let store = OperationStore::new(data_root);
    let operation = store.get(operation_id).map_err(operation_error)?;
    let mut from = effective_from(data_root, &store, &operation);
    // A change may begin on a later day (`effective_from`), never on a recorded one.
    match &body["effective_from"] {
        Value::Null => {}
        Value::String(day) => match qrp_data::Date::parse(day) {
            Some(day) if day.to_string() >= from => from = day.to_string(),
            Some(_) => {
                return Err(bad(
                    "OPERATION_SETTING_INVALID",
                    &format!("effective_from は記録した日より後（{from} 以後）にします"),
                ));
            }
            None => return Err(bad("INVALID_OPERATION", "effective_from は日付です")),
        },
        _ => return Err(bad("INVALID_OPERATION", "effective_from は日付です")),
    }
    store
        .change_settings(operation_id, &request, &clock::now_utc(), &from)
        .map_err(operation_error)?;
    detail(data_root, operation_id)
}

/// The `parameters` of a switch: `{name: value}` for names of the latest version.
fn switch_parameters(body: &Value) -> Result<serde_json::Map<String, Value>, Response> {
    match &body["parameters"] {
        Value::Null => Ok(serde_json::Map::new()),
        Value::Object(given) => Ok(given.clone()),
        _ => Err(bad(
            "INVALID_OPERATION",
            "parameters は {名前: 値} の形で、新しい内容の名前に入れる値だけを指定します",
        )),
    }
}

fn named(values: &[(String, ParamValue)]) -> Value {
    Value::Array(
        values
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    ParamValue::Bool(b) => json!(b),
                    ParamValue::Int(i) => json!(i),
                    ParamValue::Number(n) => json!(n),
                };
                json!({"name": name, "value": value})
            })
            .collect(),
    )
}

/// `POST /api/operations/{id}/switch/check` `{parameters?}`: what switching the operation to
/// its Strategy's latest saved version would do, without writing anything: `newer` (whether
/// a newer version was saved), `runnable` with `code` and `message` when it cannot run, and
/// the parameter values `carried` (taken as they are), `dropped` (used now, not declared by
/// the new version: they stop having any effect) and `filled` (newly declared, given the
/// declared default). `needs_approval`: an operation that follows waits for a person
/// (`POST …/switch`) because values are dropped.
fn switch_check(data_root: &Path, operation_id: &str, body: &Value) -> Answer {
    let given = switch_parameters(body)?;
    let plan = OperationStore::new(data_root)
        .switch_plan(operation_id, &given)
        .map_err(operation_error)?;
    let mut out = json!({
        "operation_id": operation_id,
        "version": plan.in_force,
        "latest_version": plan.latest,
        "saved_at": plan.saved_at,
        "newer": plan.outcome.is_some(),
        "runnable": Value::Null, "code": Value::Null, "message": Value::Null,
        "carried": [], "dropped": [], "filled": [], "needs_approval": false,
    });
    match &plan.outcome {
        None => {}
        Some(Ok(switch)) => {
            out["runnable"] = json!(true);
            out["carried"] = named(&switch.carried);
            out["dropped"] = named(&switch.dropped);
            out["filled"] = named(&switch.filled);
            out["needs_approval"] = json!(!switch.dropped.is_empty());
        }
        Some(Err(why)) => {
            out["runnable"] = json!(false);
            out["code"] = json!(why.code);
            out["message"] = json!(why.message);
        }
    }
    Ok(Response::json(200, &out))
}

/// `POST /api/operations/{id}/switch` `{parameters?, human_confirmed: true}`: switches the
/// operation to its Strategy's latest saved version from the next judgment day, the person
/// having seen `switch/check` (values the new version does not declare stop having any
/// effect). `parameters` gives values to names of the new version; its newly declared names
/// not given take their defaults. Answers the detail.
fn switch(data_root: &Path, build_id: &str, operation_id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    let given = switch_parameters(body)?;
    let store = OperationStore::new(data_root);
    let operation = store.get(operation_id).map_err(operation_error)?;
    let from = effective_from(data_root, &store, &operation);
    store
        .switch_version(operation_id, &given, &clock::now_utc(), &from, build_id)
        .map_err(operation_error)?;
    detail(data_root, operation_id)
}

/// `POST /api/operations/{id}/stop` `{human_confirmed: true}`: the same as
/// `batch_enabled: false`. One way; the journal and the latest result stay.
fn stop(data_root: &Path, operation_id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    let store = OperationStore::new(data_root);
    let operation = store.get(operation_id).map_err(operation_error)?;
    let from = effective_from(data_root, &store, &operation);
    store
        .stop(operation_id, &clock::now_utc(), &from)
        .map_err(operation_error)?;
    detail(data_root, operation_id)
}

/// `POST /api/operations/{id}/delete` `{human_confirmed: true}`: the operation is no longer
/// listed or advanced (its files stay). Answers `{deleted: id}`. 409 `OPERATION_ACTIVE`
/// while the daily batch still advances it.
fn delete(data_root: &Path, operation_id: &str, body: &Value) -> Answer {
    confirmed(body)?;
    OperationStore::new(data_root)
        .delete(operation_id, &clock::now_utc())
        .map_err(operation_error)?;
    Ok(Response::json(200, &json!({ "deleted": operation_id })))
}

/// The daily compute's step after the derived store (runtime.md §2): every operation the
/// daily batch advances, taken to the view's last day, one JSON log line each. A stop of one
/// operation does not hold back the others.
pub fn advance_all(data_root: &Path, build_id: &str) {
    let log = |value: Value| eprintln!("{value}");
    let view = match qrp_data::DataPlane::new(data_root).open_view() {
        Ok(view) => view,
        Err(error) => {
            log(json!({"event": "operation_advance", "error": error.to_string()}));
            return;
        }
    };
    let store = OperationStore::new(data_root);
    let operations = match store.list() {
        Ok(operations) => operations,
        Err(error) => {
            log(json!({"event": "operation_advance", "error": error.to_string()}));
            return;
        }
    };
    let now = clock::now_utc();
    for operation in operations.iter().filter(|o| o.batch_enabled()) {
        let started = Instant::now();
        let id = &operation.definition.operation_id;
        // A panic outside the day loop's own guard stops this operation only.
        let advanced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            qrp_strategy::advance_operation(&view, data_root, id, build_id, &now)
        }))
        .unwrap_or_else(|_| {
            let error = qrp_strategy::TradingError {
                code: qrp_strategy::ADVANCE_INTERNAL,
                message: "前進が内部エラーで止まりました（Serviceのログを見てください）".into(),
            };
            // The operation's state tells it too (the screen's notice, the morning report).
            if let Err(e) = store.note_failed(id, &error, build_id, &now) {
                log(json!({"event": "operation_advance", "operation_id": id, "error": format!("the state could not be written: {e}")}));
            }
            Err(error)
        });
        let line = match advanced {
            Ok(a) => json!({
                "event": "operation_advance", "operation_id": id, "outcome": a.outcome,
                "day": a.day.map(|d| d.to_string()), "recorded": a.recorded,
                "restated": a.restated, "elapsed_ms": started.elapsed().as_millis() as u64,
            }),
            Err(e) => json!({
                "event": "operation_advance", "operation_id": id, "outcome": e.code,
                "error": e.message, "elapsed_ms": started.elapsed().as_millis() as u64,
            }),
        };
        log(line);
    }
}
