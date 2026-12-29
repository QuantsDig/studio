//! The Trading screen's HTTP API (docs/spec/trading.md §6): Paper Tradings of saved
//! Strategy versions, advanced to the Data Plane's last day at creation and by the daily
//! batch after each daily fetch (worker.rs).

use std::path::Path;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use qrp_dsl::ParamValue;
use qrp_strategy::{
    PreviewRequest, SettingsRecord, StoreError, StrategyStore, Trading, TradingDefinition,
    TradingError, TradingStore,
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
        ("POST", [id, "stop"]) => stop(data_root, id, body),
        ("POST", [id, "delete"]) => delete(data_root, id, body),
        _ => return None,
    })
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

fn trading_error(error: TradingError) -> Response {
    let status = match error.code {
        "TRADING_NOT_FOUND" | "STRATEGY_NOT_FOUND" => 404,
        "TRADING_STORE_UNAVAILABLE" => 500,
        _ => 400,
    };
    Response::error(status, error.code, &error.message)
}

/// The name of a Trading: its Strategy version's name.
pub(crate) fn strategy_name(data_root: &Path, definition: &TradingDefinition) -> Option<String> {
    StrategyStore::new(data_root)
        .get(&definition.strategy_id, definition.version)
        .ok()
        .map(|saved| saved.name().to_owned())
}

fn trading_json(data_root: &Path, trading: &Trading) -> Value {
    let d = &trading.definition;
    json!({
        "trading_id": d.trading_id,
        "name": strategy_name(data_root, d),
        "strategy_id": d.strategy_id,
        "version": d.version,
        "parameters": d.parameters,
        "from": d.from,
        "initial_cash": d.initial_cash,
        "provider": d.provider.id(),
        "commission_rate": d.commission_rate,
        "slippage_bps": d.slippage_bps,
        "settings": d.settings,
        "created_at": d.created_at,
        "stopped_at": trading.stopped_at,
    })
}

/// `GET /api/tradings`: every Trading with its latest journal line.
fn list(data_root: &Path) -> Answer {
    let store = TradingStore::new(data_root);
    let tradings = store.list().map_err(trading_error)?;
    let rows: Vec<Value> = tradings
        .iter()
        .map(|t| {
            let journal = store.journal(&t.definition.trading_id).unwrap_or_default();
            let mut row = trading_json(data_root, t);
            let restated = store.restated_now(&t.definition.trading_id);
            row["last"] = journal.last().map_or(Value::Null, |e| {
                json!({"day": e.day, "equity": e.equity, "cash": e.cash,
                       "holdings": e.holdings.len(), "next_orders": e.next_orders.len(),
                       "restated": restated})
            });
            row
        })
        .collect();
    Ok(Response::json(200, &json!({ "tradings": rows })))
}

/// `GET /api/tradings/{id}`: the definition, the journal (oldest first) and the latest
/// result (the area of the latest advance: its summary and equity curve; its detail tables
/// are read with `trading_id` by the Strategy detail APIs).
fn detail(data_root: &Path, trading_id: &str) -> Answer {
    let store = TradingStore::new(data_root);
    let trading = store.get(trading_id).map_err(trading_error)?;
    let journal = store.journal(trading_id).map_err(trading_error)?;
    let area = qrp_strategy::PreviewArea::open(&store.area(trading_id)).ok();
    let latest = area.and_then(|area| {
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
    });
    let mut out = trading_json(data_root, &trading);
    out["journal"] = json!(journal);
    out["restated"] = json!(store.restated_now(trading_id));
    out["latest"] = latest.unwrap_or(Value::Null);
    Ok(Response::json(200, &out))
}

/// `POST /api/tradings` `{strategy_id, version, parameters, from, initial_cash,
/// commission_rate, slippage_bps, human_confirmed: true}`: checks the request as a Preview
/// of `from` to the last day would be, saves the Trading with the current Settings, and
/// advances it (an interactive job). Answers the detail.
fn create(data_root: &Path, previews: &Previews, build_id: &str, body: &Value) -> Answer {
    let started = Instant::now();
    crate::demo::refuse_while_active(data_root, "Paper")?;
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let (Some(strategy_id), Some(version)) = (
        body["strategy_id"].as_str(),
        body["version"].as_u64().and_then(|v| u32::try_from(v).ok()),
    ) else {
        return Err(bad(
            "INVALID_TRADING",
            "保存したStrategyの strategy_id と version を指定します",
        ));
    };
    let strategies = StrategyStore::new(data_root);
    let saved = strategies
        .get(strategy_id, version)
        .map_err(|error| match error {
            StoreError::NotFound => {
                crate::strategies::version_not_found(data_root, strategy_id, Some(version))
            }
            other => crate::strategies::store_error(other),
        })?;
    // A deleted Strategy is not run as a new Paper (an old one's versions stay readable).
    if strategies.is_deleted(strategy_id) {
        return Err(crate::strategies::version_not_found(
            data_root,
            strategy_id,
            Some(version),
        ));
    }
    let from = features::day(body, "from")?;
    let setup = run_setup(data_root, body, "INVALID_TRADING")?;
    crate::run_setup::refuse_position_budget(&setup)?;
    let RunSetup {
        parameters,
        values,
        initial_cash,
        costs,
        provider,
        saved_settings,
        settings,
        withholding_tax,
        budget_follows_cash,
        max_positions,
        position_budget: _,
    } = setup;
    let view = features::open_view(data_root)?;
    let to = view
        .daily_market_coverage()
        .map_or(from, |c| c.last.max(from));
    let named: Vec<(&str, ParamValue)> = values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let record = SettingsRecord::new(saved_settings, withholding_tax, budget_follows_cash)
        .with_max_positions(max_positions)
        .with_account_spec(crate::run_setup::account_spec(body, "INVALID_TRADING")?);
    let request = PreviewRequest {
        holding: record.holding(),
        from,
        to,
        initial_cash,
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
    let definition = TradingStore::new(data_root)
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: strategy_id.to_owned(),
            version,
            parameters: parameters.clone(),
            from: from.to_string(),
            initial_cash: initial_cash.to_string(),
            commission_rate: costs.commission_rate,
            slippage_bps: costs.slippage_bps,
            provider,
            settings: record.clone(),
            created_at: created_at.clone(),
        })
        .map_err(trading_error)?;
    let id = definition.trading_id.clone();
    let advanced = previews.run(Priority::Interactive, Weight::Heavy, |job| {
        let advanced = qrp_strategy::advance(&view, data_root, &id, build_id, &created_at);
        let outcome = match &advanced {
            Ok(a) => a.outcome,
            Err(e) => e.code,
        };
        features::log_job("trading_advance", started, outcome, job);
        advanced
    });
    if let Err(error) = advanced {
        // The Trading stays (append-only); its detail shows no result until an advance runs.
        eprintln!("qrp service: advance {id}: {error}");
    }
    detail(data_root, &id)
}

/// `POST /api/tradings/{id}/stop` `{human_confirmed: true}`: no more advances. The journal
/// and the latest result stay.
fn stop(data_root: &Path, trading_id: &str, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    TradingStore::new(data_root)
        .stop(trading_id, &clock::now_utc())
        .map_err(trading_error)?;
    detail(data_root, trading_id)
}

/// `POST /api/tradings/{id}/delete` `{human_confirmed: true}`: the Trading is no longer
/// listed or advanced (its files stay). Answers `{deleted: id}`.
fn delete(data_root: &Path, trading_id: &str, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    TradingStore::new(data_root)
        .delete(trading_id, &clock::now_utc())
        .map_err(trading_error)?;
    Ok(Response::json(200, &json!({ "deleted": trading_id })))
}

/// The daily compute's step after the derived store (runtime.md §2): every running Trading
/// advanced to the view's last day, one JSON log line each.
pub fn advance_all(data_root: &Path, build_id: &str) {
    let view = match qrp_data::DataPlane::new(data_root).open_view() {
        Ok(view) => view,
        Err(error) => {
            eprintln!(
                "{}",
                json!({"event": "trading_advance", "error": error.to_string()})
            );
            return;
        }
    };
    let tradings = match TradingStore::new(data_root).list() {
        Ok(tradings) => tradings,
        Err(error) => {
            eprintln!(
                "{}",
                json!({"event": "trading_advance", "error": error.to_string()})
            );
            return;
        }
    };
    let now = clock::now_utc();
    for trading in tradings.iter().filter(|t| t.stopped_at.is_none()) {
        let started = Instant::now();
        let id = &trading.definition.trading_id;
        // A panic outside the day loop's own guard stops this Trading only.
        let advanced = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            qrp_strategy::advance(&view, data_root, id, build_id, &now)
        }))
        .unwrap_or_else(|_| {
            Err(qrp_strategy::TradingError {
                code: qrp_strategy::ADVANCE_INTERNAL,
                message: "前進が内部エラーで止まりました（Serviceのログを見てください）".into(),
            })
        });
        let line = match advanced {
            Ok(a) => json!({
                "event": "trading_advance", "trading_id": id, "outcome": a.outcome,
                "day": a.day.map(|d| d.to_string()), "recorded": a.recorded, "restated": a.restated,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            }),
            Err(e) => json!({
                "event": "trading_advance", "trading_id": id, "outcome": e.code,
                "error": e.message, "elapsed_ms": started.elapsed().as_millis() as u64,
            }),
        };
        eprintln!("{line}");
    }
}
