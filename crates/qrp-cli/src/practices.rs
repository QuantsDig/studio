//! The practice's HTTP API (docs/spec/practice.md §7): practices of a saved Strategy, in
//! which a person chooses among the purchase candidates day by day. Nothing here answers
//! with a day after the one the person is at: a question holds that day's state only, and
//! the result is read only from a finished practice.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use qrp_data::schedule::{Priority, Weight};
use qrp_dsl::ParamValue;
use qrp_strategy::practice::Question;
use qrp_strategy::practice_store::{
    Answer, Checked, DefinitionCopy, PickRecord, Practice, PracticeDefinition, PracticeError,
    PracticeStore, Progress, Record, Stamp, question_context,
};
use qrp_strategy::{PreviewRequest, SettingsRecord, StrategyStore};
use serde_json::{Value, json};

use crate::clock;
use crate::features::{self, Previews};
use crate::http::Response;
use crate::run_setup::run_setup;

type Answered = Result<Response, Response>;

pub fn route(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answered> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", []) => create(data_root, previews, body),
        ("GET", [id]) => detail(data_root, id),
        ("GET", [id, "question"]) => question(data_root, previews, id),
        ("POST", [id, "estimate"]) => estimate(data_root, previews, id, body),
        ("POST", [id, "decide"]) => decide(data_root, previews, build_id, id, body),
        ("POST", [id, "stand-aside"]) => stand_aside(data_root, previews, build_id, id, body),
        ("POST", [id, "resume"]) => resume(data_root, previews, build_id, id, body),
        ("GET", [id, "result"]) => result(data_root, id),
        ("GET", [id, "shadow"]) => shadow(data_root, previews, id),
        ("GET", [id, "comparison"]) => comparison(data_root, previews, id),
        ("GET", [id, "answers"]) => answers(data_root, previews, id),
        ("POST", [id, "finish"]) => finish(data_root, previews, id, body),
        ("POST", [id, "delete"]) => delete(data_root, id, body),
        _ => return None,
    })
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

fn practice_error(error: PracticeError) -> Response {
    let status = match error.code {
        "PRACTICE_NOT_FOUND" | "STRATEGY_NOT_FOUND" => 404,
        "PRACTICE_FINISHED"
        | "PRACTICE_NOT_FINISHED"
        | "PRACTICE_DAY_MISMATCH"
        | "PRACTICE_UNDECIDED_DAY"
        | "PRACTICE_NOT_STANDING_ASIDE" => 409,
        "PRACTICE_STORE_UNAVAILABLE" => 500,
        _ => 400,
    };
    Response::error(status, error.code, &error.message)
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

fn practice_json(practice: &Practice) -> Value {
    let d = &practice.definition;
    json!({
        "practice_id": d.practice_id,
        "name": d.name,
        "strategy_id": d.strategy_id,
        "strategy_saved_at": d.strategy_saved_at,
        "definition_digest": d.definition_digest,
        "parameters": d.parameters,
        "from": d.from,
        "to": d.to,
        "initial_cash": d.initial_cash,
        "provider": d.provider.id(),
        "commission_rate": d.commission_rate,
        "slippage_bps": d.slippage_bps,
        "settings": d.settings,
        "blind": d.blind,
        "repeat": d.repeat,
        "created_at": d.created_at,
        "finished": practice.finished,
    })
}

/// A question as the screen reads it: the day, the state of the account on it and the
/// candidates in purchase order. Nothing of any later day.
fn question_json(q: &Question) -> Value {
    json!({
        "decision": q.decision.to_string(),
        "cash": q.cash.to_string(),
        "free_slots": q.free_slots,
        "holdings": q.holdings,
        "selling": q.selling,
        "candidates": q.candidates.iter().map(|c| json!({
            "instrument_id": c.instrument_id,
            "rank": c.rank,
            "lot_cost": c.lot_cost.map(|d| d.to_string()),
        })).collect::<Vec<_>>(),
    })
}

/// The market's equal-weight index (`mkt_return`'s level) on each of `days`, none for a day
/// after `until` or one the index does not value. The index is built forward from the first
/// day, so a value does not depend on later days.
fn market_json(view: &mut qrp_data::View, days: &[qrp_data::Date], until: qrp_data::Date) -> Value {
    let Ok(levels) = qrp_qql::benchmark::levels(view, None, qrp_dsl::Restriction::ALL) else {
        return Value::Null;
    };
    let market = &levels.series[qrp_qql::benchmark::Benchmark::Market as usize];
    json!(
        days.iter()
            .map(|d| {
                levels
                    .dates
                    .binary_search(d)
                    .ok()
                    .and_then(|k| market.get(k).copied())
                    .filter(|v| v.is_finite() && *d <= until)
            })
            .collect::<Vec<_>>()
    )
}

/// `GET /api/practices`: every practice.
fn list(data_root: &Path) -> Answered {
    let store = PracticeStore::new(data_root);
    let practices = store.list().map_err(practice_error)?;
    let rows: Vec<Value> = practices
        .iter()
        .map(|p| {
            let mut row = practice_json(p);
            let records = store.records(&p.definition.practice_id).unwrap_or_default();
            row["decided_days"] = json!(
                records
                    .iter()
                    .filter(|r| matches!(r, Record::Decision { .. }))
                    .count()
            );
            row
        })
        .collect();
    Ok(Response::json(200, &json!({ "practices": rows })))
}

/// `GET /api/practices/{id}`: the definition and the lines recorded so far (no run).
fn detail(data_root: &Path, practice_id: &str) -> Answered {
    detail_value(data_root, practice_id).map(|out| Response::json(200, &out))
}

fn detail_value(data_root: &Path, practice_id: &str) -> Result<Value, Response> {
    let store = PracticeStore::new(data_root);
    let practice = store.get(practice_id).map_err(practice_error)?;
    let records = store.records(practice_id).map_err(practice_error)?;
    let mut out = practice_json(&practice);
    out["records"] = json!(records);
    Ok(out)
}

/// The state of an unfinished practice: `{state: "question", question}` at the first
/// undecided day, or `{state: "complete"}` when every day to the last is decided.
fn progress_json(data_root: &Path, previews: &Previews, practice_id: &str) -> Answered {
    progress_value(data_root, previews, practice_id).map(|out| Response::json(200, &out))
}

fn progress_value(
    data_root: &Path,
    previews: &Previews,
    practice_id: &str,
) -> Result<Value, Response> {
    let started = Instant::now();
    let mut view = features::open_view(data_root)?;
    let (progress, unmatched) = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let asked = qrp_strategy::practice_store::ask(&view, data_root, practice_id);
            let outcome = match &asked {
                Ok(_) => "ASKED",
                Err(e) => e.code,
            };
            features::log_job("practice_ask", started, outcome, job);
            asked
        })
        .map_err(practice_error)?;
    let unmatched: Vec<Value> = unmatched
        .iter()
        .map(|u| json!({"day": u.day.to_string(), "instrument_id": u.instrument_id}))
        .collect();
    let mut out = match progress {
        Progress::Question(q) => {
            let from = PracticeStore::new(data_root)
                .get(practice_id)
                .and_then(|p| p.definition.from_day())
                .map_err(practice_error)?;
            let mut question = question_json(&q);
            // What the screen draws beside the question: up to the day asked about only.
            let ids: Vec<String> = q
                .candidates
                .iter()
                .map(|c| c.instrument_id.clone())
                .collect();
            let context = question_context(&view, from, q.decision, &ids);
            question["previous_day"] = json!(context.previous_day.map(|d| d.to_string()));
            question["days"] = json!(
                context
                    .days
                    .iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
            );
            for (c, id) in question["candidates"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .zip(&ids)
            {
                c["closes"] = json!(context.closes.get(id));
                c["bars"] = json!(context.bars.get(id));
                c["volumes"] = json!(context.volumes.get(id));
                c["shape"] = shape_json(context.shapes.get(id).and_then(Option::as_ref));
            }
            question["market"] = market_json(&mut view, &context.days, q.decision);
            json!({"state": "question", "question": question})
        }
        Progress::Complete { outcomes } => json!({"state": "complete", "outcomes": outcomes}),
    };
    out["unmatched"] = json!(unmatched);
    Ok(out)
}

/// A candidate's recent moves: `{stop_width, d, f, m, returns: {d, f, m}}` (levels -3..=3 and
/// returns of the last three bars of a day, a week and about a month, oldest first), or null
/// when they cannot be told (the screen says unknown).
fn shape_json(shape: Option<&qrp_strategy::practice_store::Shape>) -> Value {
    let Some(shape) = shape else {
        return Value::Null;
    };
    json!({
        "stop_width": shape.stop_width,
        "d": shape.levels[0], "f": shape.levels[1], "m": shape.levels[2],
        "returns": {"d": shape.returns[0], "f": shape.returns[1], "m": shape.returns[2]},
    })
}

/// The passed candidates followed to the question's day, as the screen reads them.
fn shadow_json(shadow: &qrp_strategy::practice_store::Shadow) -> Value {
    use qrp_strategy::practice_store::ShadowState;
    json!({
        "truncated": shadow.truncated,
        "holdings": shadow.holdings.iter().map(|h| {
            let (state, sell_day, ret) = match &h.state {
                ShadowState::Open { ret } => ("open", None, *ret),
                ShadowState::Closed { sell_day, ret } => ("closed", Some(sell_day), Some(*ret)),
            };
            json!({
                "instrument_id": h.instrument_id, "rank": h.rank, "passed_day": h.passed_day,
                "buy_day": h.buy_day, "state": state, "sell_day": sell_day, "return": ret,
            })
        }).collect::<Vec<_>>(),
    })
}

/// `GET /api/practices/{id}/shadow`: the candidates passed over so far, followed to the day the
/// person is asked about now (`day`; none, with no holdings, when every day is decided). Kept
/// apart from the question so that the question does not wait for it.
fn shadow(data_root: &Path, previews: &Previews, practice_id: &str) -> Answered {
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    let shadowed = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::shadow_now(&view, data_root, practice_id);
            let outcome = match &done {
                Ok(_) => "SHADOWED",
                Err(e) => e.code,
            };
            features::log_job("practice_shadow", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    let mut out = match &shadowed {
        Some((_, shadow)) => shadow_json(shadow),
        None => json!({"truncated": 0, "holdings": []}),
    };
    out["day"] = json!(shadowed.map(|(day, _)| day.to_string()));
    Ok(Response::json(200, &out))
}

/// `GET /api/practices/{id}/question`.
fn question(data_root: &Path, previews: &Previews, practice_id: &str) -> Answered {
    progress_json(data_root, previews, practice_id)
}

/// `POST /api/practices` `{strategy_id, from, to, parameters, initial_cash, commission_rate,
/// slippage_bps, provider, blind, human_confirmed: true}`: checks the request as a Preview of
/// `from..=to` would be, saves a practice of the Strategy's latest version (a copy, its Feature
/// calls expanded) with the current Settings, and answers the first question.
fn create(data_root: &Path, previews: &Previews, body: &Value) -> Answered {
    crate::demo::refuse_while_active(data_root, "練習")?;
    confirmed(body)?;
    let Some(strategy_id) = body["strategy_id"].as_str() else {
        return Err(bad(
            "INVALID_PRACTICE",
            "保存したStrategyの strategy_id を指定します",
        ));
    };
    let strategies = StrategyStore::new(data_root);
    let saved = strategies
        .list()
        .map_err(crate::strategies::store_error)?
        .into_iter()
        .find(|s| s.strategy_id == strategy_id)
        .and_then(|s| s.versions.into_iter().next_back())
        .ok_or_else(|| crate::strategies::version_not_found(data_root, strategy_id, None))?;
    let (from, to) = (features::day(body, "from")?, features::day(body, "to")?);
    if to < from {
        return Err(bad("INVALID_PRACTICE", "終了日は開始日以降にします"));
    }
    let blind = body["blind"].as_bool().unwrap_or(false);
    let setup = run_setup(data_root, body, "INVALID_PRACTICE")?;
    crate::run_setup::refuse_position_budget(&setup)?;
    crate::run_setup::refuse_account_spec(body, "INVALID_PRACTICE")?;
    let view = features::open_view(data_root)?;
    let named: Vec<(&str, ParamValue)> =
        setup.values.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let record = SettingsRecord::new(
        setup.saved_settings,
        setup.withholding_tax,
        setup.budget_follows_cash,
    )
    .with_max_positions(setup.max_positions);
    let request = PreviewRequest {
        holding: record.holding(),
        from,
        to,
        initial_cash: setup.initial_cash,
        costs: setup.costs,
        settings: setup.settings,
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: setup.provider,
        record_volume: false,
    };
    // The Feature calls of the Strategy are expanded as every run does (docs/spec/dsl.md §9);
    // the practice keeps the expansion, so that it does not change under the person.
    let expanded =
        crate::strategies::expanded(data_root, crate::strategies::saved_definition(&saved)?)?;
    if let Err(error) = qrp_strategy::check(&view, &expanded, &named, &request) {
        return Err(Response::json(
            400,
            &json!({"error": {"code": error.code, "message": error.message}}),
        ));
    }
    let store = PracticeStore::new(data_root);
    let repeat = store
        .overlaps(strategy_id, from, to)
        .map_err(practice_error)?;
    let copy = DefinitionCopy::from(&expanded);
    let created_at = clock::now_utc();
    let definition = store
        .create(|id| PracticeDefinition {
            practice_id: id.to_owned(),
            strategy_id: strategy_id.to_owned(),
            name: saved.name().to_owned(),
            strategy_saved_at: saved.saved_at.clone(),
            definition_digest: copy.digest(),
            definition: copy.clone(),
            parameters: setup.parameters.clone(),
            from: from.to_string(),
            to: to.to_string(),
            initial_cash: setup.initial_cash.to_string(),
            commission_rate: setup.costs.commission_rate,
            slippage_bps: setup.costs.slippage_bps,
            provider: setup.provider,
            settings: record.clone(),
            blind,
            repeat,
            created_at: created_at.clone(),
        })
        .map_err(practice_error)?;
    // The practice stays (append-only) even if its first question cannot be made.
    let mut out = detail_value(data_root, &definition.practice_id)?;
    if let Ok(next) = progress_value(data_root, previews, &definition.practice_id) {
        out["next"] = next;
    }
    Ok(Response::json(200, &out))
}

fn stamp(view: &qrp_data::View, build_id: &str) -> Stamp {
    Stamp {
        decided_at: clock::now_utc(),
        build_id: build_id.to_owned(),
        view: view.number(),
    }
}

/// The `choices` of a request: `[{instrument_id, choice: "buy"|"pass", reason?}]`.
fn choices_of(body: &Value) -> Result<Vec<(String, PickRecord, Option<String>)>, Response> {
    body["choices"]
        .as_array()
        .ok_or_else(|| bad("INVALID_PRACTICE", "choices は配列です"))?
        .iter()
        .map(|c| {
            let id = c["instrument_id"].as_str()?.to_owned();
            let pick = match c["choice"].as_str()? {
                "buy" => PickRecord::Buy,
                "pass" => PickRecord::Pass,
                _ => return None,
            };
            Some((id, pick, c["reason"].as_str().map(str::to_owned)))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            bad(
                "INVALID_PRACTICE",
                "choices の各要素は instrument_id と choice（buy か pass）を持ちます",
            )
        })
}

/// The `buys` of a request in its short form: the instruments to buy, `["JP_7203", ...]`.
fn buys_of(body: &Value) -> Result<Vec<String>, Response> {
    body["buys"]
        .as_array()
        .ok_or_else(|| bad("INVALID_PRACTICE", "choices か buys が必要です"))?
        .iter()
        .map(|id| id.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| bad("INVALID_PRACTICE", "buys は銘柄IDの配列です"))
}

/// `POST /api/practices/{id}/estimate` `{day, choices: [{instrument_id, choice}]}` (or, short,
/// `{day, buys: [instrument_id]}`: a request has a size limit, and a day can have thousands of
/// candidates): what the
/// candidates chosen to buy on the day the person is asked about would become in the engine's
/// allocation (the one the Preview and Paper use), before the open: ordered with the shares
/// expected, or withheld, and whether the orders fill the free slots (the person may then go to
/// the confirmation without answering the later candidates). Records nothing, so it needs no
/// confirmation; it runs the Preview to that day, like a question.
fn estimate(data_root: &Path, previews: &Previews, practice_id: &str, body: &Value) -> Answered {
    let day = features::day(body, "day")?;
    let picks: Vec<(String, PickRecord)> = if body["choices"].is_null() {
        buys_of(body)?
            .into_iter()
            .map(|id| (id, PickRecord::Buy))
            .collect()
    } else {
        choices_of(body)?
            .into_iter()
            .map(|(id, pick, _)| (id, pick))
            .collect()
    };
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    let expected = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done =
                qrp_strategy::practice_store::expect(&view, data_root, practice_id, day, &picks);
            let outcome = match &done {
                Ok(_) => "ESTIMATED",
                Err(e) => e.code,
            };
            features::log_job("practice_estimate", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    Ok(Response::json(
        200,
        &json!({
            "day": expected.day.to_string(),
            "free_slots": expected.free_slots,
            "ordered": expected.ordered,
            "filled": expected.filled,
            "buys": expected.buys.iter().map(|b| json!({
                "instrument_id": b.instrument_id,
                "rank": b.rank,
                "ordered": b.order.as_ref().is_some_and(|o| o.quantity.is_some()),
                "quantity": b.order.as_ref().and_then(|o| o.quantity),
                "price": b.order.as_ref().and_then(|o| o.price),
                "outcome": b.outcome,
            })).collect::<Vec<_>>(),
        }),
    ))
}

/// How many candidates are answered, which are bought, and the reasons by instrument.
type ShortAnswer = (usize, Vec<String>, BTreeMap<String, String>);

/// The short form of `/decide`: `answered` (how many of the first candidates are answered),
/// `buys` (which of them are bought; the rest are passed) and `reasons` (`{instrument_id: text}`).
fn short_answer(body: &Value) -> Result<ShortAnswer, Response> {
    let answered = body["answered"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| bad("INVALID_PRACTICE", "choices か answered と buys が必要です"))?;
    let reasons = match &body["reasons"] {
        Value::Null => BTreeMap::new(),
        Value::Object(map) => map
            .iter()
            .map(|(id, text)| text.as_str().map(|t| (id.clone(), t.to_owned())))
            .collect::<Option<BTreeMap<_, _>>>()
            .ok_or_else(|| bad("INVALID_PRACTICE", "reasons の値は文字列です"))?,
        _ => return Err(bad("INVALID_PRACTICE", "reasons は銘柄IDごとの文字列です")),
    };
    Ok((answered, buys_of(body)?, reasons))
}

/// `POST /api/practices/{id}/decide` `{day, choices: [{instrument_id, choice: "buy"|"pass",
/// reason?}], human_confirmed: true}` (or, short, `{day, answered, buys, reasons?,
/// human_confirmed}`; see [`short_answer`]): records the day the person is asked about and
/// answers the next question. The choices are the first candidates of the purchase order; the
/// candidates left out are not asked (`HUMAN_UNASKED`), which is allowed when what was chosen
/// to buy fills the free slots (`/estimate`).
fn decide(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    practice_id: &str,
    body: &Value,
) -> Answered {
    confirmed(body)?;
    let day = features::day(body, "day")?;
    let short = if body["choices"].is_null() {
        Some(short_answer(body)?)
    } else {
        None
    };
    let choices = if short.is_none() {
        choices_of(body)?
    } else {
        Vec::new()
    };
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let answer = match &short {
                Some((answered, buys, reasons)) => qrp_strategy::practice_store::expand_answer(
                    &view,
                    data_root,
                    practice_id,
                    day,
                    *answered,
                    buys,
                    reasons,
                ),
                None => Ok(Answer { choices }),
            };
            let done = answer.and_then(|answer| {
                qrp_strategy::practice_store::decide(
                    &view,
                    data_root,
                    practice_id,
                    day,
                    &answer,
                    &stamp(&view, build_id),
                )
            });
            let outcome = match &done {
                Ok(()) => "DECIDED",
                Err(e) => e.code,
            };
            features::log_job("practice_decide", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    progress_json(data_root, previews, practice_id)
}

/// `POST /api/practices/{id}/stand-aside` `{day, days: n | null, reason?, human_confirmed:
/// true}`: the person stands aside from the day they are asked about for `days` sessions
/// (`null`: until they resume). Answers the next question.
fn stand_aside(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    practice_id: &str,
    body: &Value,
) -> Answered {
    confirmed(body)?;
    let day = features::day(body, "day")?;
    let days = match &body["days"] {
        Value::Null => None,
        Value::Number(n) => Some(
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| bad("INVALID_PRACTICE", "days は1以上の整数かnullです"))?,
        ),
        _ => return Err(bad("INVALID_PRACTICE", "days は1以上の整数かnullです")),
    };
    let reason = body["reason"].as_str().map(str::to_owned);
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::stand_aside(
                &view,
                data_root,
                practice_id,
                day,
                days,
                reason,
                &stamp(&view, build_id),
            );
            let outcome = match &done {
                Ok(()) => "STOOD_ASIDE",
                Err(e) => e.code,
            };
            features::log_job("practice_stand_aside", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    progress_json(data_root, previews, practice_id)
}

/// `POST /api/practices/{id}/resume` `{day, human_confirmed: true}`: the person is asked again
/// from `day`. Answers the next question.
fn resume(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    practice_id: &str,
    body: &Value,
) -> Answered {
    confirmed(body)?;
    let day = features::day(body, "day")?;
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::resume(
                &view,
                data_root,
                practice_id,
                day,
                &stamp(&view, build_id),
            );
            let outcome = match &done {
                Ok(()) => "RESUMED",
                Err(e) => e.code,
            };
            features::log_job("practice_resume", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    progress_json(data_root, previews, practice_id)
}

/// `POST /api/practices/{id}/finish` `{end_day?, human_confirmed: true}`: ends the practice
/// at `end_day` (default: its last day; every day up to it decided) and answers its
/// result, the only place a result is read.
fn finish(data_root: &Path, previews: &Previews, practice_id: &str, body: &Value) -> Answered {
    confirmed(body)?;
    let practice = PracticeStore::new(data_root)
        .get(practice_id)
        .map_err(practice_error)?;
    let end_day = match body["end_day"] {
        Value::Null => practice.definition.to_day().map_err(practice_error)?,
        _ => features::day(body, "end_day")?,
    };
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    let summary = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::finish(
                &view,
                data_root,
                practice_id,
                end_day,
                &clock::now_utc(),
            );
            let outcome = match &done {
                Ok(_) => "FINISHED",
                Err(e) => e.code,
            };
            features::log_job("practice_finish", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    result_response(data_root, practice_id, &summary)
}

/// `GET /api/practices/{id}/result`: the result of a finished practice, read again.
fn result(data_root: &Path, practice_id: &str) -> Answered {
    let summary =
        qrp_strategy::practice_store::result(data_root, practice_id).map_err(practice_error)?;
    result_response(data_root, practice_id, &summary)
}

fn result_response(
    data_root: &Path,
    practice_id: &str,
    summary: &qrp_strategy::Summary,
) -> Answered {
    let practice = PracticeStore::new(data_root)
        .get(practice_id)
        .map_err(practice_error)?;
    let mut out = practice_json(&practice);
    out["summary"] = json!({
        "decision_start": summary.decision_start,
        "decision_end": summary.decision_end,
        "result": summary.result,
        "counts": summary.counts,
        "decisions": summary.decisions,
        "trades": summary.trades,
    });
    Ok(Response::json(200, &out))
}

/// `GET /api/practices/{id}/comparison`: a finished practice beside the same period run fully
/// automatically (level 1 of docs/spec/practice.md §6): both results, both equity curves, and
/// the days on which the person did not just buy what the Strategy offered. The worlds
/// differ from the first such day on, so only that day is the same state for both.
fn comparison(data_root: &Path, previews: &Previews, practice_id: &str) -> Answered {
    let started = Instant::now();
    let human =
        qrp_strategy::practice_store::result(data_root, practice_id).map_err(practice_error)?;
    let view = features::open_view(data_root)?;
    let compared = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::comparison(&view, data_root, practice_id);
            let outcome = match &done {
                Ok(_) => "COMPARED",
                Err(e) => e.code,
            };
            features::log_job("practice_comparison", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    let store = PracticeStore::new(data_root);
    let practice = store.get(practice_id).map_err(practice_error)?;
    let end_day = practice
        .finished
        .as_ref()
        .map(|f| f.end_day.clone())
        .unwrap_or_default();
    let divergences: Vec<Value> = store
        .records(practice_id)
        .map_err(practice_error)?
        .iter()
        .filter_map(|record| divergence(record, &end_day))
        .collect();
    let curve = |points: &[qrp_strategy::EquityPoint]| {
        points
            .iter()
            .map(|p| json!({"as_of": p.as_of, "equity": p.equity}))
            .collect::<Vec<_>>()
    };
    Ok(Response::json(
        200,
        &json!({
            "practice_id": practice_id,
            "end_day": end_day,
            "first_divergence": divergences.first().map(|d| d["day"].clone()),
            "human": {"result": human.result, "fills": human.counts.fills, "trades": human.trades},
            "auto": {"result": compared.auto.result, "fills": compared.auto.counts.fills, "trades": compared.auto.trades},
            "human_curve": curve(&compared.human_curve),
            "auto_curve": curve(&compared.auto_curve),
            "divergences": divergences,
        }),
    ))
}

/// `GET /api/practices/{id}/answers`: what each candidate the person was shown became had it
/// been bought at the next open and held to the Strategy's exit (level 2 of
/// docs/spec/practice.md §6), with the average over those bought and over those passed.
/// Reads prices after the practice's end day, so only a finished practice has it.
fn answers(data_root: &Path, previews: &Previews, practice_id: &str) -> Answered {
    let started = Instant::now();
    let view = features::open_view(data_root)?;
    let answered = previews
        .run(Priority::Interactive, Weight::Heavy, |job| {
            let done = qrp_strategy::practice_store::check_answers(&view, data_root, practice_id);
            let outcome = match &done {
                Ok(_) => "CHECKED",
                Err(e) => e.code,
            };
            features::log_job("practice_answers", started, outcome, job);
            done
        })
        .map_err(practice_error)?;
    // (candidates, sold, sum of returns, sold with a gain) of those bought and of those passed.
    let mut tally = [(0u64, 0u64, 0.0f64, 0u64); 2];
    let rows: Vec<Value> = answered
        .candidates
        .iter()
        .map(|c| {
            let side = usize::from(c.choice == PickRecord::Pass);
            tally[side].0 += 1;
            let (status, buy_day, sell_day, ret) = match &c.checked {
                Checked::Closed {
                    buy_day,
                    sell_day,
                    ret,
                } => {
                    tally[side].1 += 1;
                    tally[side].2 += ret;
                    tally[side].3 += u64::from(*ret > 0.0);
                    ("closed", Some(buy_day), Some(sell_day), Some(*ret))
                }
                Checked::Open { buy_day } => ("open", Some(buy_day), None, None),
                Checked::HeldBefore => ("held_before", None, None, None),
                Checked::NotBought => ("not_bought", None, None, None),
            };
            json!({
                "day": c.day, "instrument_id": c.instrument_id, "rank": c.rank,
                "choice": c.choice, "reason": c.reason, "status": status,
                "buy_day": buy_day, "sell_day": sell_day, "return": ret,
            })
        })
        .collect();
    let side = |t: (u64, u64, f64, u64)| {
        json!({"candidates": t.0, "sold": t.1, "wins": t.3,
            "mean_return": (t.1 > 0).then(|| t.2 / t.1 as f64)})
    };
    Ok(Response::json(
        200,
        &json!({
            "practice_id": practice_id,
            "answers": rows,
            "bought": side(tally[0]),
            "passed": side(tally[1]),
            "unshown": answered.unshown,
        }),
    ))
}

/// A record up to `end_day` where the person did something other than buy what was offered:
/// a candidate passed over, or a stand-aside (and its resumption).
fn divergence(record: &Record, end_day: &str) -> Option<Value> {
    match record {
        Record::Decision {
            day,
            shown,
            choices,
            ..
        } if day.as_str() <= end_day => {
            let passed: Vec<Value> = choices
                .iter()
                .filter(|c| c.choice == PickRecord::Pass)
                .map(|c| {
                    let rank = shown
                        .iter()
                        .find(|s| s.instrument_id == c.instrument_id)
                        .map(|s| s.rank);
                    json!({"instrument_id": c.instrument_id, "rank": rank, "reason": c.reason})
                })
                .collect();
            (!passed.is_empty()).then(|| {
                json!({"kind": "decision", "day": day, "shown": shown.len(),
                    "bought": choices.len() - passed.len(), "passed": passed,
                    "unshown": record.unshown().len()})
            })
        }
        Record::StandAside {
            day, days, reason, ..
        } if day.as_str() <= end_day => {
            Some(json!({"kind": "stand_aside", "day": day, "days": days, "reason": reason}))
        }
        Record::Resume { day, .. } if day.as_str() <= end_day => {
            Some(json!({"kind": "resume", "day": day}))
        }
        _ => None,
    }
}

/// `POST /api/practices/{id}/delete` `{human_confirmed: true}`: the practice is no longer
/// listed or found (its files stay). Answers `{deleted: id}`.
fn delete(data_root: &Path, practice_id: &str, body: &Value) -> Answered {
    confirmed(body)?;
    PracticeStore::new(data_root)
        .delete(practice_id, &clock::now_utc())
        .map_err(practice_error)?;
    Ok(Response::json(200, &json!({ "deleted": practice_id })))
}
