//! The Strategy screen's HTTP API (docs/spec/runtime.md §1.2, strategy.md §6): saved
//! definitions, the editor's analysis, the quantity Preview streamed as NDJSON, and the
//! detail tables and instrument view read back from the Preview's temporary area, and
//! today's judgement of a saved Strategy. Previews (interactive), sweeps (batch) and the
//! judgement (live) are jobs of the Service's scheduler (runtime.md §3).

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use qrp_data::schedule::{Priority, Ticket, Weight};
use qrp_data::versions::StoreError;
use qrp_dsl::{NodeKind, ParamValue, Program};
use qrp_engine::{Costs, Decimal};
use qrp_feature::{OutlineNode, SpanOut, outline, param_json};
use qrp_qql::QqlError;
use qrp_strategy::providers::Provider;
use qrp_strategy::script::{Call, Lowered};
use qrp_strategy::{
    Definition, Filter, PreviewArea, PreviewError, PreviewRequest, PreviewSet, Progress, Role,
    RoleDiagnostic, Strategy, StrategyStore, Threshold,
};
use serde_json::{Map, Value, json};

use crate::clock;
use crate::error::Error;
use crate::features::{self, Previews};
use crate::http::Response;

type Answer = Result<Response, Response>;

/// Completed Preview areas kept; older ones are removed when a Preview starts (the
/// current result and the one before it stay readable).
const KEPT_AREAS: usize = 2;

/// Distinguishes Previews started in the same millisecond.
static AREA_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The areas of the Previews and sweeps that have started and not finished (one may be
/// paused for a job of a higher priority): another Preview's start does not remove them.
static IN_USE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn in_use() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    IN_USE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Areas marked in use until this is dropped.
struct InUse(Vec<String>);

impl Drop for InUse {
    fn drop(&mut self) {
        let mut set = in_use();
        for id in &self.0 {
            set.remove(id);
        }
    }
}

pub fn route(
    data_root: &Path,
    previews: &Arc<Previews>,
    build_id: &str,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", ["runspec"]) => runspec(data_root, build_id, body),
        ("POST", []) => save(data_root, body),
        ("POST", ["analyze"]) => analyze(data_root, body),
        ("POST", ["data-check"]) => crate::data_check::data_check(data_root, body),
        ("POST", ["preview"]) => run_preview(data_root, previews, body),
        ("POST", ["preview", "earliest"]) => earliest(data_root, body),
        ("POST", ["preview", "details"]) => details(data_root, body),
        ("POST", ["preview", "latest"]) => latest(data_root, body),
        ("POST", ["preview", "instrument"]) => instrument(data_root, body),
        ("POST", ["preview", "trace"]) => trace(data_root, previews, body),
        ("POST", ["preview", "charts"]) => charts(data_root, previews, body),
        ("POST", ["preview", "overview"]) => overview(data_root, previews, body),
        ("POST", ["instruments", "search"]) => search_instruments(data_root, body),
        ("POST", ["today"]) => today(data_root, previews, body),
        ("POST", [id, "delete"]) => delete(data_root, id, body),
        _ => return None,
    })
}

pub(crate) fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

pub fn store_error(error: StoreError) -> Response {
    match error {
        StoreError::NotFound => Response::error(
            404,
            "STRATEGY_NOT_FOUND",
            "指定したStrategyの版はありません",
        ),
        StoreError::Changed(latest) => Response::error(
            409,
            "STRATEGY_CHANGED",
            &format!(
                "元にした内容の後に、版{latest}が保存されています。上書きすると見ていない内容を隠すため、保存しませんでした。開き直して確かめてください"
            ),
        ),
        StoreError::Corrupt(path) => {
            // The file name only: where the data root is stays out of the answer.
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            Response::error(
                409,
                "STRATEGY_VERSION_UNREADABLE",
                &format!(
                    "{name} をStrategyとして読めません（旧い形式の可能性があります。`quantsdig upgrade-strategies --check`・`quantsdig split-strategy-exits --check` で確かめられます）"
                ),
            )
        }
        other => features::internal(Error::Op(other.to_string())),
    }
}

/// `STRATEGY_NOT_FOUND` for `strategy_id` (+ `version`): the message names the saved
/// Strategies and versions to choose from (runtime.md §1.3).
pub fn version_not_found(data_root: &Path, strategy_id: &str, version: Option<u32>) -> Response {
    let saved = StrategyStore::new(data_root).list().unwrap_or_default();
    let message = match saved.iter().find(|s| s.strategy_id == strategy_id) {
        Some(s) => {
            let versions: Vec<String> = s.versions.iter().map(|v| v.version.to_string()).collect();
            let asked = version.map_or("指定した版".to_owned(), |v| format!("版{v}"));
            format!(
                "{strategy_id} に{asked}はありません。保存済みの版: {}",
                versions.join(", ")
            )
        }
        None if saved.is_empty() => {
            format!("{strategy_id} というStrategyはありません。保存済みのStrategyはありません")
        }
        None => {
            let listed: Vec<String> = saved
                .iter()
                .take(20)
                .map(|s| match (s.versions.first(), s.versions.last()) {
                    (Some(a), Some(b)) if a.version != b.version => {
                        format!("{}（版{}〜{}）", s.strategy_id, a.version, b.version)
                    }
                    (Some(a), _) => format!("{}（版{}）", s.strategy_id, a.version),
                    _ => s.strategy_id.clone(),
                })
                .collect();
            let more = if saved.len() > 20 { " ほか" } else { "" };
            format!(
                "{strategy_id} というStrategyはありません。保存済み: {}{more}（strategy_list で中身を確かめられます）",
                listed.join(", ")
            )
        }
    };
    Response::error(404, "STRATEGY_NOT_FOUND", &message)
}

/// The previews directory of the data root. Areas do not outlive the Service.
fn areas(data_root: &Path) -> PathBuf {
    data_root.join("previews")
}

/// Removes every Preview area (at Service start: an area does not survive a restart).
pub fn clear_areas(data_root: &Path) {
    let _ = fs::remove_dir_all(areas(data_root));
}

/// A new area directory, in use until the guard is dropped: the `KEPT_AREAS - 1` newest
/// areas stay, older ones are removed (not those in use).
fn new_area(data_root: &Path) -> std::io::Result<(String, PathBuf, InUse)> {
    new_areas(data_root, 1).map(|(mut areas, guard)| {
        let (id, path) = areas.remove(0);
        (id, path, guard)
    })
}

/// `count` new area directories, in the order their ids sort, in use until the guard is
/// dropped; the `KEPT_AREAS - 1` newest existing areas stay, older ones are removed (not
/// those in use).
fn new_areas(data_root: &Path, count: usize) -> std::io::Result<(Vec<(String, PathBuf)>, InUse)> {
    let dir = areas(data_root);
    fs::create_dir_all(&dir)?;
    keep_newest(&dir, &[], KEPT_AREAS - 1)?;
    let mut guard = InUse(Vec::with_capacity(count));
    let areas = (0..count)
        .map(|_| {
            let id = format!(
                "{:012x}{:04x}",
                clock::now_millis(),
                AREA_COUNTER.fetch_add(1, Ordering::Relaxed) & 0xffff
            );
            // Marked before it exists, so another start never sees it unmarked.
            in_use().insert(id.clone());
            guard.0.push(id.clone());
            let path = dir.join(&id);
            fs::create_dir(&path)?;
            Ok((id, path))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    Ok((areas, guard))
}

/// Removes every area but the `KEPT_AREAS` newest, those of `pending` (the sets of a
/// sweep still to run) and those in use.
fn prune_areas(data_root: &Path, pending: &[String]) {
    let _ = keep_newest(&areas(data_root), pending, KEPT_AREAS);
}

fn keep_newest(dir: &Path, pending: &[String], keep: usize) -> std::io::Result<()> {
    let busy = in_use().clone();
    let mut existing: Vec<String> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| valid_preview_id(name) && !pending.contains(name))
        .collect();
    existing.sort();
    let remove = existing.len().saturating_sub(keep);
    for name in &existing[..remove] {
        if !busy.contains(name) {
            let _ = fs::remove_dir_all(dir.join(name));
        }
    }
    Ok(())
}

fn valid_preview_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A saved version as the screen lists it: the stored fields and the name (the first
/// line of the description).
fn version_json(saved: &qrp_strategy::SavedStrategy) -> Value {
    let mut value = serde_json::to_value(saved).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("name".into(), json!(saved.name()));
        map.insert("hidden".into(), json!(saved.hidden));
        // The market the script trades: `fx` for a script that names it, else the stock market.
        let market = if qrp_strategy::fx_script::is_fx(&saved.script) {
            "fx"
        } else {
            "jp"
        };
        map.insert("market".into(), json!(market));
        // The pair (null for a script that names none) and the frame of an FX script, so the
        // screen need not read the script itself.
        if let Ok(script) = qrp_strategy::fx_script::parse(&saved.script) {
            let (parameters, variables) = fx_names(&script);
            map.insert(
                "fx".into(),
                json!({"asset": script.asset, "frame": script.frame,
                    "parameters": parameters, "variables": variables}),
            );
        }
    }
    value
}

/// What an FX script names, for the screen: its parameters (`name`, the number `value`, and
/// the `comment` or null) and its variables (`name` and the `comment` or null), in written
/// order. The `carry` rows are names read as the variables are: they come after the
/// variables, each with `"carry": true`.
fn fx_names(script: &qrp_strategy::fx_script::FxScript) -> (Vec<Value>, Vec<Value>) {
    let parameters = script
        .parameters
        .iter()
        .map(|p| {
            let value = match p.value.parse::<i64>() {
                Ok(whole) => json!(whole),
                Err(_) => json!(p.value.parse::<f64>().ok()),
            };
            json!({"name": p.name, "value": value, "comment": p.comment})
        })
        .collect();
    let variables = script
        .variables
        .iter()
        .map(|(name, _)| {
            let comment = script
                .comments
                .iter()
                .find(|(of, _)| of == name)
                .map(|(_, text)| text);
            json!({"name": name, "comment": comment})
        })
        .chain(script.carries.iter().map(|(name, _, _)| {
            let comment = script
                .comments
                .iter()
                .find(|(of, _)| of == name)
                .map(|(_, text)| text);
            json!({"name": name, "comment": comment, "carry": true})
        }))
        .collect();
    (parameters, variables)
}

/// A script of the FX market checked as its trial checks it (docs/spec/strategy.md §2.2a): the
/// keys of the `fx_trial` it stands for, or the first thing refused. A refusal of an
/// expression names the side and the rule, or the variable (``let `name` ``); the one of a
/// variable is placed at the variable's statement ([`let_place`]), the others at the top.
pub(crate) fn fx_checked(
    script: &str,
) -> Result<serde_json::Map<String, Value>, qrp_strategy::script::ScriptDiagnostic> {
    fx_compiled(script).map(|(keys, _)| keys)
}

/// [`fx_checked`], and the trial the keys compile to (on the pair the script names, or the
/// first pair that gives every rate it writes).
pub(crate) fn fx_compiled(
    script: &str,
) -> Result<
    (serde_json::Map<String, Value>, qrp_qql::fx_trial::FxTrial),
    qrp_strategy::script::ScriptDiagnostic,
> {
    let keys = qrp_strategy::fx_script::parse(script)?.trial_keys();
    // Any period and no slippage: only the script's own keys are under test.
    let check = |asset: Value| {
        let mut query = keys.clone();
        query.insert("asset".into(), asset);
        query.insert("kind".into(), json!("fx_trial"));
        query.insert("from".into(), json!("2000-01-03"));
        query.insert("to".into(), json!("2000-01-04"));
        query.insert("slippage_bps".into(), json!(0));
        qrp_qql::fx_trial::compile(&Value::Object(query))
    };
    // A script that names no pair is checked on a pair. The check of an expression does not
    // read the pair, but a `rate(x, y)` is a pair's close only on some pairs (fx_rate.rs): the
    // script is taken when some pair gives every rate it writes, and what a pair lacks is
    // said when it is run on that pair.
    let checked = if keys["asset"].is_null() {
        let mut first = None;
        qrp_data::FX_REAL_PAIRS
            .into_iter()
            .find_map(|pair| match check(json!(qrp_qql::fx::asset_of(pair))) {
                Err(error) if error.code == qrp_qql::fx_rate::NO_PAIR => {
                    first.get_or_insert(error);
                    None
                }
                other => Some(other),
            })
            .unwrap_or_else(|| Err(first.expect("a pair was tried")))
    } else {
        check(keys["asset"].clone())
    };
    let trial = checked.map_err(|error| qrp_strategy::script::ScriptDiagnostic {
        code: error.code,
        span: let_place(script, &error.message),
        message: error.message,
    })?;
    Ok((keys, trial))
}

/// Where the script writes the variable a refusal names (a message that begins
/// ``let `name` ``): the statement `name = …`, from the name to the line's end, in
/// characters. The top of the script when the message names no variable or the script
/// writes none of that name.
fn let_place(script: &str, message: &str) -> qrp_dsl::Span {
    let top = qrp_dsl::Span::new(0, 0);
    let Some(name) = message
        .strip_prefix("let `")
        .and_then(|rest| rest.split_once('`'))
        .map(|(name, _)| name)
    else {
        return top;
    };
    let mut at = 0;
    for line in script.split('\n') {
        let length = line.chars().count();
        let written = line.trim_start();
        // `carry name = …` is the statement of the row `name`.
        let row = written
            .strip_prefix(qrp_strategy::fx_script::CARRY)
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map(str::trim_start);
        let assigns = row
            .unwrap_or(written)
            .strip_prefix(name)
            .is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with('=') && !rest.starts_with("==")
            });
        if assigns {
            let start = at + length - written.chars().count();
            return qrp_dsl::Span::new(start, at + line.trim_end().chars().count());
        }
        at += length + 1;
    }
    top
}

/// `GET /api/strategies`: every Strategy that was not deleted, with every version, oldest
/// first (a version left out of the change history by an overwrite has `hidden`). A version
/// that was saved with a holding limit, from before the limit became the run's, also has
/// `former_max_positions` (read from the record of the removed values; a version without it
/// is not known to have had one).
fn list(data_root: &Path) -> Answer {
    let store = StrategyStore::new(data_root);
    let strategies = store.list().map_err(store_error)?;
    let former = store
        .slots_by_version()
        .map_err(|e| features::internal(Error::Op(e)))?;
    let listed: Vec<Value> = strategies
        .iter()
        .map(|s| {
            json!({
                "strategy_id": s.strategy_id,
                "versions": s.versions.iter().map(|v| {
                    let mut value = version_json(v);
                    if let (Value::Object(map), Some(n)) =
                        (&mut value, former.get(&(s.strategy_id.clone(), v.version)))
                    {
                        map.insert("former_max_positions".into(), json!(n));
                    }
                    value
                }).collect::<Vec<_>>(),
                // Versions that cannot be read stay in the list as such.
                "unreadable": s.unreadable,
            })
        })
        .collect();
    Ok(Response::json(200, &json!({ "strategies": listed })))
}

/// The Strategy of a request: its `script` (docs/spec/strategy.md §2.2), lowered. The
/// Strategy holds no limit on the instruments held: a body that gives `max_positions` or
/// `max_position_ratio` is refused (400 `STRATEGY_SLOTS_REMOVED`; the run names the limit,
/// strategy.md §2.1).
pub(crate) fn lowered(value: &Value) -> Result<Lowered, Response> {
    if !value["max_positions"].is_null() || !value["max_position_ratio"].is_null() {
        return Err(bad(
            "STRATEGY_SLOTS_REMOVED",
            "保有銘柄数の上限（max_positions）と1銘柄あたりの上限（max_position_ratio）は Strategy が持ちません。上限は試算・運用・練習の条件として指定します",
        ));
    }
    let script = match &value["script"] {
        Value::String(script) => script,
        _ => return Err(bad("INVALID_DEFINITION", "script は文字列です")),
    };
    qrp_strategy::script::lower(script).map_err(|found| bad(found.code, &found.message))
}

/// The saved Features, which a Strategy's Feature calls are expanded against.
fn library(data_root: &Path) -> Result<qrp_feature::Library, Response> {
    qrp_feature::Library::load(data_root).map_err(|e| features::internal(Error::Op(e.to_string())))
}

/// The definition with the Feature calls of its roles expanded (docs/spec/dsl.md §9), or
/// the first diagnostic of the expansion as a refusal.
pub(crate) fn expanded(data_root: &Path, definition: Definition) -> Result<Definition, Response> {
    let library = library(data_root)?;
    definition
        .expand(&library)
        .map(|expansion| expansion.definition)
        .map_err(|found| {
            let first = &found[0].diagnostic;
            bad(first.code, &first.message)
        })
}

/// Where a diagnostic belongs on the screen: the role's expression, the threshold field, the
/// allocation fields, the share exit1 sells, or (null) the shared declarations.
fn role_of(d: &RoleDiagnostic) -> Value {
    match d.role {
        Some(role) => json!(role.code()),
        None if d.diagnostic.code.starts_with("STRATEGY_ENTRY_THRESHOLD") => json!("threshold"),
        None if d.diagnostic.code.starts_with("STRATEGY_MAX_POSITION") => {
            json!("allocation")
        }
        None if d.diagnostic.code == "STRATEGY_EXIT1_RATIO" => json!("exit1_ratio"),
        None => Value::Null,
    }
}

/// A diagnostic of the lowered definition, its span put back to the script (what a Preview
/// refusal and the editor show).
fn diagnostic_json(lowered: Option<&Lowered>, d: &RoleDiagnostic) -> Value {
    // A threshold or a share is a named argument of its call: the diagnostic is put on the value
    // as written (it has no expression of its own to locate in).
    let named = lowered.and_then(|lowered| {
        let (call, name) = match d.diagnostic.code {
            "STRATEGY_ENTRY_THRESHOLD_RANGE"
            | "STRATEGY_ENTRY_THRESHOLD_REFERENCE"
            | "STRATEGY_ENTRY_THRESHOLD_WITHOUT_SIGNAL" => (Call::Entry, "threshold"),
            "STRATEGY_EXIT_THRESHOLD_RANGE" | "STRATEGY_EXIT_THRESHOLD_WITHOUT_SIGNAL" => {
                (Call::Exit, "threshold")
            }
            "STRATEGY_EXIT_THRESHOLD_REQUIRED" => (Call::Exit, "signal"),
            "STRATEGY_EXIT1_RATIO" => (Call::Exit1, "ratio"),
            _ => return None,
        };
        lowered.named_span(call, name)
    });
    let span = match (named, lowered, role_of(d)) {
        (Some(span), _, _) => Some(span),
        (None, lowered, role) => match (lowered, role) {
            (Some(lowered), role) if role.is_null() || d.role.is_some() => {
                lowered.locate(d.role, d.diagnostic.span)
            }
            _ => None,
        },
    }
    .unwrap_or(d.diagnostic.span);
    // An unknown field's message ends with the alias's fields: the editor shows the short
    // message and the names go to `known_fields`.
    let (message, known) = d.diagnostic.known_fields();
    let mut out = json!({
        "role": role_of(d),
        "code": d.diagnostic.code,
        "message": message,
        "span": {"start": span.start, "end": span.end},
    });
    if !known.is_empty() {
        out["known_fields"] = json!(known);
    }
    out
}

/// A refusal of the script itself, as the editor shows it.
fn script_diagnostic_json(d: &qrp_strategy::script::ScriptDiagnostic) -> Value {
    json!({
        "role": Value::Null,
        "code": d.code,
        "message": d.message,
        "span": {"start": d.span.start, "end": d.span.end},
    })
}

/// Shifts an outline of `declarations + "\n" + expression` to the expression's offsets.
fn shifted(mut node: OutlineNode, offset: usize) -> OutlineNode {
    node.span = SpanOut {
        start: node.span.start.saturating_sub(offset),
        end: node.span.end.saturating_sub(offset),
    };
    node.children = node
        .children
        .into_iter()
        .map(|(name, child)| (name, shifted(child, offset)))
        .collect();
    node
}

/// An outline of the expanded text as an outline of the text as written.
fn written(mut node: OutlineNode, map: &dyn Fn(&qrp_dsl::Span) -> qrp_dsl::Span) -> OutlineNode {
    let span = map(&qrp_dsl::Span::new(node.span.start, node.span.end));
    node.span = SpanOut {
        start: span.start,
        end: span.end,
    };
    node.children = node
        .children
        .into_iter()
        .map(|(name, child)| (name, written(child, map)))
        .collect();
    node
}

/// `fn（fields）` for a function root, else `fieldsの式`.
fn root_label(program: &Program) -> String {
    let ast = &program.source().ast;
    let mut fields: Vec<String> = Vec::new();
    for node in &ast.nodes {
        if let NodeKind::Field { field, .. } = &node.kind {
            let name = field_label(field.as_deref().unwrap_or("value"));
            if !fields.contains(&name) {
                fields.push(name);
            }
        }
    }
    let data = fields.join("・");
    match &ast.nodes[ast.root].kind {
        NodeKind::Call(function, _) => format!("{}（{data}）", function.name()),
        _ => format!("{data}の式"),
    }
}

/// A column as a name draft says it (旧番号 1433: 「adj_closeの式で購入」 read as the column's name):
/// the prices and the volume of the daily bars in words, any other column as it is.
fn field_label(field: &str) -> String {
    match field {
        "open" => "始値",
        "high" => "高値",
        "low" => "安値",
        "close" => "終値",
        "adj_open" => "調整後始値",
        "adj_high" => "調整後高値",
        "adj_low" => "調整後安値",
        "adj_close" => "調整後終値",
        "volume" => "出来高",
        other => other,
    }
    .to_owned()
}

/// `POST /api/strategies/analyze` `{script}`:
/// diagnostics (spans in the script), parameters, imports, per-role outlines (spans in the
/// script), the variables, the arguments of the calls, the comments, and a name /
/// description draft. Diagnostics are a 200 answer.
fn analyze(data_root: &Path, body: &Value) -> Answer {
    // A script of the FX market: its diagnostics, and the trial's keys it stands for
    // (`fx`). The stock market's parts of the answer are empty.
    if let Some(script) = body["script"]
        .as_str()
        .filter(|s| qrp_strategy::fx_script::is_fx(s))
    {
        let (diagnostics, keys) = match fx_checked(script) {
            Ok(keys) => (Vec::new(), Value::Object(keys)),
            Err(found) => (vec![script_diagnostic_json(&found)], Value::Null),
        };
        // The names and their comments, when the script can be read (the expressions may
        // still be wrong).
        let (parameters, variables) = qrp_strategy::fx_script::parse(script)
            .map(|script| fx_names(&script))
            .unwrap_or_default();
        return Ok(Response::json(
            200,
            &json!({
                "market": "fx",
                "fx": keys,
                "diagnostics": diagnostics,
                "parameters": parameters, "imports": [], "outlines": {},
                "variables": variables, "arguments": [], "annotations": [],
                "charts": [], "calls": [], "parts": [], "draft": null,
            }),
        ));
    }
    let lowered = match lowered(body) {
        Ok(lowered) => lowered,
        Err(response) => {
            // A script that cannot be lowered is a diagnostic for the editor, not a refusal
            // (only a body that is not a script is refused).
            return match body["script"].as_str() {
                Some(script) => match qrp_strategy::script::lower(script) {
                    Err(found) => Ok(Response::json(
                        200,
                        &json!({
                            "diagnostics": [script_diagnostic_json(&found)],
                            "parameters": [], "imports": [], "outlines": {},
                            "variables": [], "arguments": [], "annotations": [],
                            "charts": [], "calls": [], "parts": [], "draft": null,
                        }),
                    )),
                    Ok(_) => Err(response),
                },
                None => Err(response),
            };
        }
    };
    let definition = lowered.definition();
    let library = library(data_root)?;
    let (expansion, mut found) = match definition.expand(&library) {
        Ok(expansion) => (Some(expansion), Vec::new()),
        Err(found) => (None, found),
    };
    let checked = match &expansion {
        Some(expansion) => {
            let mut checked = Strategy::check(&expansion.definition, &[]);
            checked.diagnostics = std::mem::take(&mut checked.diagnostics)
                .into_iter()
                .map(|d| expansion.locate(d))
                .collect();
            checked
        }
        // A role whose call cannot be expanded is not checked (the checker would only say
        // that the call is not an expression).
        None => {
            let mut checked = Strategy::check(&definition, &[]);
            checked.diagnostics.retain(|d| {
                d.role
                    .is_none_or(|role| !found.iter().any(|f| f.role == Some(role)))
            });
            checked
        }
    };
    found.extend(checked.diagnostics.iter().cloned());
    let mut diagnostics: Vec<Value> = found
        .iter()
        .map(|d| diagnostic_json(Some(&lowered), d))
        .collect();
    // The `chart(…)` expressions are checked (not evaluated) under the declarations; they
    // are not part of the definition, so the roles' checks do not see them.
    let (_, chart_faults) = chart_plans(&definition, &lowered, &[], &library);
    diagnostics.extend(chart_faults.iter().map(|fault| {
        json!({
            "role": Value::Null,
            "code": fault.code,
            "message": fault.message,
            "span": {"start": fault.span.start, "end": fault.span.end},
        })
    }));
    // The programs were made from the declarations as checked: the expanded ones, which are
    // longer than the written when a `snapshot` or `track` line calls a Feature.
    let offset = expansion
        .as_ref()
        .map_or(&definition, |e| &e.definition)
        .declarations
        .trim_end()
        .chars()
        .count()
        + 1;
    let first = checked.programs.first().map(|(_, p)| p);
    let parameters: Vec<Value> = first
        .map(|p| {
            p.parameters()
                .iter()
                .map(|d| {
                    let mut out = json!({
                        "name": d.name,
                        "kind": match d.default {
                            ParamValue::Int(_) => "Int",
                            ParamValue::Number(_) => "Number",
                            ParamValue::Bool(_) => "Bool",
                        },
                        "default": param_json(d.default),
                    });
                    // The `@comment` written before the `$parameter` line (a note only).
                    if let Some((_, comment)) = lowered
                        .parameter_comments
                        .iter()
                        .find(|(n, _)| *n == d.name)
                    {
                        out["comment"] = json!(comment);
                    }
                    // The `@range` written before it: the range a search varies it over.
                    if let Some((_, from, to)) = lowered
                        .parameter_ranges
                        .iter()
                        .find(|(n, _, _)| *n == d.name)
                        && let (Ok(from), Ok(to)) = (from.parse::<f64>(), to.parse::<f64>())
                    {
                        out["range"] = json!({"from": from, "to": to});
                    }
                    out
                })
                .collect()
        })
        .unwrap_or_default();
    let imports: Vec<Value> = first
        .map(|p| {
            p.source()
                .decls
                .iter()
                .map(|d| {
                    json!({
                        "alias": d.alias,
                        "asset_id": d.interface.asset_id(),
                        "interface_id": d.interface.interface_id(),
                        "primary": d.primary,
                        // The market divisions of a restricted primary (111, 112, 113);
                        // null: every market.
                        "markets": (!d.restriction.markets.is_all())
                            .then(|| d.restriction.markets.codes()),
                        // The industry codes and size category words of a restricted
                        // primary; null: every industry, every size category.
                        "sectors": (!d.restriction.sectors.is_all())
                            .then(|| d.restriction.sectors.codes()),
                        "scales": (!d.restriction.scales.is_all())
                            .then(|| d.restriction.scales.words()),
                        // The price band of a restricted primary (yen, either side may be
                        // null: open); null: every price.
                        "price_band": (!d.restriction.band.is_none()).then(|| json!({
                            "min": d.restriction.band.lo(),
                            "max": d.restriction.band.hi(),
                        })),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut outlines = Map::new();
    for (role, program) in &checked.programs {
        if *role == Role::Entry && definition.omits_signal() {
            continue;
        }
        let outline = shifted(outline(program, program.source().ast.root), offset);
        let outline = match &expansion {
            Some(expansion) => written(outline, &|span| expansion.written_span(*role, *span)),
            None => outline,
        };
        let outline = written(outline, &|span| {
            lowered.locate(Some(*role), *span).unwrap_or(*span)
        });
        outlines.insert(role.code().into(), json!(outline));
    }
    let program = |role: Role| {
        checked
            .programs
            .iter()
            .find(|(r, _)| *r == role)
            .map(|(_, p)| p)
    };
    let buying = match definition.omits_signal() {
        true => program(Role::Filter),
        false => program(Role::Entry),
    };
    let draft = match (buying, program(Role::Exit)) {
        (Some(buying), Some(exit)) => {
            let mut lines = Vec::new();
            if !definition.omits_signal() {
                lines.push(format!(
                    "購入スコア: {}（閾値 {}）",
                    definition.entry.trim(),
                    match &definition.entry_threshold {
                        Threshold::Value(v) => v.to_string(),
                        Threshold::Parameter(name) => format!("${name}"),
                    }
                ));
            }
            lines.push(format!("売却条件: {}", definition.exit.trim()));
            if let (Some(signal), Some(threshold)) =
                (&definition.exit_signal, definition.exit_threshold)
            {
                lines.push(format!(
                    "売却のSignal（閾値 {threshold} 以上で売る）: {}",
                    signal.trim()
                ));
            }
            if let Some(exit1) = &definition.exit1 {
                let share = definition.exit1_ratio.map_or_else(
                    || "半分".to_owned(),
                    |r| format!("{}%", (r * 100.0 * 1e6).round() / 1e6),
                );
                lines.push(format!("{share}売却の条件: {}", exit1.trim()));
            }
            if let Some(filter) = &definition.filter {
                lines.push(format!("新規購入の絞り込み: {}", filter.trim()));
            }
            if let Some(selection) = &definition.selection {
                lines.push(format!(
                    "選別（購入候補の最後の条件）: {}",
                    selection.trim()
                ));
            }
            Some(json!({
                "name": format!("{}で購入・{}で売却", root_label(buying), root_label(exit)),
                "description": lines.join("\n"),
            }))
        }
        _ => None,
    };
    let span = |span: qrp_dsl::Span| json!({"start": span.start, "end": span.end});
    let variables: Vec<Value> = lowered
        .variables
        .iter()
        .map(|v| {
            json!({
                "name": v.name,
                "span": span(v.span),
                "body": span(v.body),
                "kind": if v.reads_position { "position" } else { "market" },
                "used": v.used,
                "comment": v.comment,
                "label": v.label,
                "color": v.color,
            })
        })
        .collect();
    let arguments: Vec<Value> = lowered
        .arguments
        .iter()
        .map(|a| {
            json!({
                "call": a.call.name(),
                "index": a.index,
                "name": a.name,
                "span": span(a.span),
                "expanded": a.expanded,
            })
        })
        .collect();
    let annotations: Vec<Value> = lowered
        .annotations
        .iter()
        .map(|a| json!({"text": a.text, "span": span(a.span), "trailing": a.trailing}))
        .collect();
    let series = |s: &qrp_strategy::script::ChartSeries| json!({"name": s.name, "span": span(s.span), "expanded": s.expanded, "label": s.label, "color": s.color, "hindsight": s.hindsight.map(|h| json!({"function": h.kind.name(), "k": h.k}))});
    let charts: Vec<Value> = lowered
        .charts
        .iter()
        .map(|c| {
            json!({
                "span": span(c.span),
                "pane": c.pane,
                "log": c.log,
                "hline": c.hline,
                "ymin": c.ymin,
                "ymax": c.ymax,
                "mark": c.mark.map(qrp_strategy::script::ChartMark::name),
                "band": c.band,
                "lines": c.lines.iter().map(series).collect::<Vec<_>>(),
                "bars": c.bars.as_ref().map(series),
            })
        })
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "diagnostics": diagnostics,
            "parameters": parameters,
            "imports": imports,
            "outlines": outlines,
            "variables": variables,
            "arguments": arguments,
            "annotations": annotations,
            "charts": charts,
            "parts": crate::parts::uses_json(data_root, &lowered),
            "calls": expansion.as_ref().map_or_else(Vec::new, |e| {
                e.calls()
                    .iter()
                    .map(|(role, call)| {
                        let mut out = json!(qrp_feature::CallOut::from(call));
                        if let Some(located) = lowered.locate(Some(*role), call.span) {
                            out["span"] = json!({"start": located.start, "end": located.end});
                        }
                        out["role"] = json!(role.code());
                        out
                    })
                    .collect()
            }),
            "draft": draft,
            "entry_threshold": checked.threshold,
        }),
    ))
}

/// `POST /api/strategies/runspec` `{strategy_id, version, period: {from, to}, parameters?, max_positions}`
/// (`max_positions` the run's holding limit, or null for none; it is a key of `settings`):
/// the `runspec/v1` of one run (docs/spec/cross-check.md §3): the saved version's script and the
/// Features its roles call (`before`, for a person to read), the definition with the Feature
/// calls expanded (`definition`, what a checker reads), the period, the markets of the primary
/// import and every declared parameter (the request's value, else the declared default), and the
/// build id. It reads; nothing is saved or run, and the AI sees no market data through it.
fn runspec(data_root: &Path, build_id: &str, body: &Value) -> Answer {
    let (Some(id), Some(version)) = (
        body["strategy_id"].as_str(),
        body["version"].as_u64().and_then(|v| u32::try_from(v).ok()),
    ) else {
        return Err(bad(
            "INVALID_RUNSPEC",
            "strategy_id と version を指定します",
        ));
    };
    let date = |key: &str| {
        body["period"][key]
            .as_str()
            .and_then(qrp_data::Date::parse)
            .ok_or_else(|| {
                bad(
                    "INVALID_RUNSPEC",
                    &format!("period.{key} は YYYY-MM-DD で指定します"),
                )
            })
    };
    let (from, to) = (date("from")?, date("to")?);
    if from > to {
        return Err(bad(
            "INVALID_RUNSPEC",
            "period.from が period.to より後です",
        ));
    }
    let max_positions = features::max_positions(body, "INVALID_RUNSPEC")?;
    let saved = StrategyStore::new(data_root)
        .get(id, version)
        .map_err(|error| match error {
            StoreError::NotFound => version_not_found(data_root, id, Some(version)),
            other => store_error(other),
        })?;
    let library = library(data_root)?;
    let definition = saved_definition(&saved)?;
    let expansion = definition.expand(&library).map_err(|found| {
        let first = &found[0].diagnostic;
        bad(first.code, &first.message)
    })?;
    let expanded = &expansion.definition;
    let checked = Strategy::check(expanded, &[]);
    let program = checked.programs.first().map(|(_, p)| p);
    // Every declared parameter: the request's value over the declared default.
    let asked = match &body["parameters"] {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err(bad("INVALID_RUNSPEC", "parameters はオブジェクトです")),
    };
    let declared = program.map(|p| p.parameters().to_vec()).unwrap_or_default();
    if let Some(unknown) = asked
        .keys()
        .find(|name| !declared.iter().any(|d| &d.name == *name))
    {
        return Err(bad(
            "INVALID_RUNSPEC",
            &format!("parameters の `{unknown}` は宣言されていません"),
        ));
    }
    let mut parameters = Map::new();
    for d in &declared {
        parameters.insert(
            d.name.clone(),
            asked.get(&d.name).cloned().unwrap_or(param_json(d.default)),
        );
    }
    let markets: Value = program
        .and_then(|p| p.source().decls.iter().find(|d| d.primary))
        .filter(|d| !d.restriction.markets.is_all())
        .map_or(Value::Null, |d| json!(d.restriction.markets.codes()));
    // The price band of the primary import (yen, either side may be null: open); null: every
    // price. It is in the declarations too; this field is what a checker reads, as `markets`.
    let price_band: Value = program
        .and_then(|p| p.source().decls.iter().find(|d| d.primary))
        .filter(|d| !d.restriction.band.is_none())
        .map_or(
            Value::Null,
            |d| json!({"min": d.restriction.band.lo(), "max": d.restriction.band.hi()}),
        );
    // The Features the roles call, once each, as saved (name, version, source).
    let mut features: Vec<Value> = Vec::new();
    for (_, call) in expansion.calls() {
        if features
            .iter()
            .any(|f| f["name"] == call.name && f["version"] == call.version)
        {
            continue;
        }
        if let qrp_dsl::expand::Lookup::Found(found) =
            qrp_dsl::expand::FeatureLookup::find(&library, &call.name, Some(call.version))
        {
            features.push(json!({
                "name": found.name, "version": found.version, "source": found.source,
            }));
        }
    }
    let mut definition = json!({
        "declarations": expanded.declarations,
        "filter": expanded.filter,
        "entry": expanded.entry,
        "selection": expanded.selection,
        "exit": expanded.exit,
        "exit1": expanded.exit1,
        "exit_signal": expanded.exit_signal,
        "exit_threshold": expanded.exit_threshold,
        "entry_threshold": expanded.entry_threshold,
        "exit1_ratio": expanded.exit1_ratio,
    });
    // Only a staged Exit has the later stages' ratios (the RunSpec of any other is as it was).
    if !expanded.exit_more_ratios.is_empty() {
        definition["exit_more_ratios"] = json!(expanded.exit_more_ratios);
    }
    Ok(Response::json(
        200,
        &json!({
            "format": "runspec/v1",
            "strategy": {"id": id, "version": version},
            "build_id": build_id,
            "settings": {
                "from": from.to_string(),
                "to": to.to_string(),
                "markets": markets,
                "price_band": price_band,
                "parameters": parameters,
                "max_positions": max_positions,
            },
            "before": {"script": saved.script, "features": features},
            "definition": definition,
        }),
    ))
}

/// `POST /api/strategies` `{strategy_id?, name, description, script, overwrite?, replaces?,
/// human_confirmed: true}`: appends a version. With `overwrite: true`
/// (and a `strategy_id` and `replaces`, the version the edit started from) that version is
/// also left out of the change history (hidden, not removed); 409 `STRATEGY_CHANGED` when it
/// is no longer the latest. The stored description is the name, then the description (strategy.md §2.1).
fn save(data_root: &Path, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let name = body["name"].as_str().unwrap_or_default().trim();
    if name.is_empty() || name.contains('\n') {
        return Err(bad("INVALID_STRATEGY", "名前を1行で入力してください"));
    }
    let description = body["description"].as_str().unwrap_or_default().trim();
    // The script as written is what is saved; it must expand and check now. A script of the
    // FX market is checked as its trial checks it.
    if let Some(script) = body["script"]
        .as_str()
        .filter(|s| qrp_strategy::fx_script::is_fx(s))
    {
        fx_checked(script).map_err(|found| bad(found.code, &found.message))?;
    } else {
        let definition = lowered(body)?.definition();
        if let Err(diagnostics) = Strategy::compile(&expanded(data_root, definition)?, &[]) {
            let first = &diagnostics[0].diagnostic;
            return Err(bad(first.code, &first.message));
        }
    }
    let strategy_id = match &body["strategy_id"] {
        Value::Null => None,
        Value::String(id) => Some(id.as_str()),
        _ => return Err(bad("INVALID_STRATEGY", "strategy_id は文字列です")),
    };
    let stored = if description.is_empty() {
        name.to_owned()
    } else {
        format!("{name}\n{description}")
    };
    let overwrite = match &body["overwrite"] {
        Value::Null => false,
        Value::Bool(overwrite) => *overwrite,
        _ => return Err(bad("INVALID_STRATEGY", "overwrite は真偽値です")),
    };
    let replaces = match &body["replaces"] {
        Value::Null => None,
        value => match value.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(version) if version >= 1 => Some(version),
            _ => return Err(bad("INVALID_STRATEGY", "replaces は1以上の版の番号です")),
        },
    };
    let store = StrategyStore::new(data_root);
    let script = body["script"].as_str().unwrap_or_default();
    let saved = match (overwrite, strategy_id) {
        (false, _) => store.save(strategy_id, &stored, script, &clock::now_utc()),
        (true, Some(id)) => match replaces {
            Some(replaces) => store.overwrite(id, replaces, &stored, script, &clock::now_utc()),
            None => {
                return Err(bad(
                    "INVALID_STRATEGY",
                    "overwrite には、元にした版 replaces が必要です",
                ));
            }
        },
        (true, None) => {
            return Err(bad(
                "INVALID_STRATEGY",
                "overwrite には上書きする strategy_id が必要です",
            ));
        }
    }
    .map_err(store_error)?;
    Ok(Response::json(
        200,
        &json!({"strategy_id": saved.strategy_id, "version": saved.version}),
    ))
}

/// `POST /api/strategies/{id}/delete` `{human_confirmed: true}`: deletes the Strategy and the
/// Paper Tradings of it (409 `STRATEGY_IN_USE` with the operations while the daily batch
/// advances one of them) (a marker: they leave the lists and are not advanced any more;
/// nothing is removed from the disk). Answers the Tradings deleted with it.
fn delete(data_root: &Path, strategy_id: &str, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    let strategies = StrategyStore::new(data_root);
    // The daily batch still advances an operation of this Strategy: it is stopped first (the
    // operations are not deleted with the Strategy; operations.md §2).
    let in_use: Vec<Value> = qrp_strategy::OperationStore::new(data_root)
        .list()
        .map_err(|e| features::internal(Error::Op(e.to_string())))?
        .into_iter()
        .filter(|o| o.definition.strategy_id == strategy_id && o.batch_enabled())
        .map(|o| {
            json!({
                "operation_id": o.definition.operation_id,
                "name": o.definition.name,
                "account_kind": "virtual",
                "batch_enabled": true,
            })
        })
        .collect();
    if !in_use.is_empty() {
        return Err(Response::json(
            409,
            &json!({"error": {
                "code": "STRATEGY_IN_USE",
                "message": "日バッチの対象の運用があるStrategyは削除できません。先に運用を停止してください",
            }, "operations": in_use}),
        ));
    }
    strategies.delete(strategy_id).map_err(store_error)?;
    let tradings = qrp_strategy::TradingStore::new(data_root);
    let mut deleted = Vec::new();
    for trading in tradings
        .list()
        .map_err(|e| features::internal(Error::Op(e.to_string())))?
    {
        if trading.definition.strategy_id == strategy_id {
            let id = trading.definition.trading_id;
            tradings
                .delete(&id, &clock::now_utc())
                .map_err(|e| features::internal(Error::Op(e.to_string())))?;
            deleted.push(id);
        }
    }
    Ok(Response::json(
        200,
        &json!({"strategy_id": strategy_id, "deleted_tradings": deleted}),
    ))
}

/// A view of an older format is told as such (409), not as the area being unavailable.
fn outdated_or(error: &qrp_data::Error, other: PreviewError) -> PreviewError {
    if matches!(error, qrp_data::Error::Outdated) {
        PreviewError {
            code: "DATA_PLANE_FORMAT_OUTDATED",
            message: features::OUTDATED_MESSAGE.into(),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        }
    } else if features::key_missing(error) {
        PreviewError {
            code: "DATA_KEY_MISSING",
            message: features::KEY_MISSING_MESSAGE.into(),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        }
    } else {
        other
    }
}

fn preview_status(code: &str) -> u16 {
    match code {
        "SETTINGS_REQUIRED" | "DATA_PLANE_FORMAT_OUTDATED" | "DATA_KEY_MISSING" => 409,
        "STRATEGY_PREVIEW_AREA_UNAVAILABLE" | "STRATEGY_PREVIEW_INTERNAL" => 500,
        _ => 400,
    }
}

/// The error object of a refused or stopped Preview (strategy.md §3.5).
fn error_json(error: &PreviewError) -> Value {
    json!({
        "code": error.code,
        "message": error.message,
        // Without a span: it would lie in the lowered roles, not in the script (the editor's
        // spans come from `analyze`).
        "diagnostics": error.diagnostics.iter().map(|d| {
            json!({"role": role_of(d), "code": d.diagnostic.code, "message": d.diagnostic.known_fields().0})
        }).collect::<Vec<_>>(),
    })
}

/// A number field of the Preview request; absent or null is 未設定 and refused.
fn required_number(body: &Value, name: &str, label: &str) -> Result<f64, Response> {
    match &body[name] {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        Value::Null => Err(bad(
            "PREVIEW_CONDITION_REQUIRED",
            &format!("{label}が未設定です（0の場合も明示してください）"),
        )),
        _ => Err(bad(
            "INVALID_PREVIEW",
            &format!("{label}は数値で指定します"),
        )),
    }
}

/// The definition of a Preview request: `definition` (`{script, ...}`), or the saved
/// `strategy_id` + `version`.
pub(crate) fn preview_definition(data_root: &Path, body: &Value) -> Result<Definition, Response> {
    Ok(resolve(data_root, body)?.definition)
}

/// The source a strategy is written from: `{"script"}`.
fn source_json(script: &str) -> Value {
    json!({"script": script})
}

/// A Preview request's strategy, with the source it is written from and the definition
/// (Feature calls expanded).
fn resolve(data_root: &Path, body: &Value) -> Result<qrp_qql::portfolio::Resolved, Response> {
    let (source, definition) = match (&body["definition"], &body["strategy_id"]) {
        (Value::Object(_), Value::Null) => {
            let lowered = lowered(&body["definition"])?;
            let script = body["definition"]["script"].as_str().unwrap_or_default();
            (source_json(script), lowered.definition())
        }
        (Value::Null, Value::String(id)) => {
            let version = body["version"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| version_not_found(data_root, id, None))?;
            let saved =
                StrategyStore::new(data_root)
                    .get(id, version)
                    .map_err(|error| match error {
                        StoreError::NotFound => version_not_found(data_root, id, Some(version)),
                        other => store_error(other),
                    })?;
            (source_json(&saved.script), saved_definition(&saved)?)
        }
        _ => {
            return Err(bad(
                "INVALID_PREVIEW",
                "definition または strategy_id と version のどちらか一方を指定します",
            ));
        }
    };
    Ok(qrp_qql::portfolio::Resolved {
        source,
        definition: expanded(data_root, definition)?,
    })
}

/// The definition a saved version's script lowers to (a refusal here means the rules of the
/// script changed since it was saved).
pub(crate) fn saved_definition(
    saved: &qrp_strategy::SavedStrategy,
) -> Result<Definition, Response> {
    saved.definition().map_err(|found| {
        bad(
            found.code,
            &format!(
                "{} 版{}のscriptを読めません: {}",
                saved.strategy_id, saved.version, found.message
            ),
        )
    })
}

/// The definition of a QQL `portfolio` query's `strategy`: `{"definition": {...}}`, or the
/// saved `{"id", "version"}`, with its entry threshold (as [`preview_definition`]).
pub fn portfolio_definition(
    data_root: &Path,
    strategy: &Value,
) -> Result<qrp_qql::portfolio::Resolved, QqlError> {
    let body = match &strategy["definition"] {
        Value::Null => json!({"strategy_id": strategy["id"], "version": strategy["version"]}),
        definition => json!({"definition": definition}),
    };
    resolve(data_root, &body).map_err(|response| {
        const CODES: [&str; 3] = [
            "STRATEGY_NOT_FOUND",
            "INVALID_DEFINITION",
            "INVALID_PREVIEW",
        ];
        let error: Value = serde_json::from_slice(&response.body).unwrap_or_default();
        let code = error["error"]["code"].as_str().unwrap_or_default();
        let message = error["error"]["message"].as_str().unwrap_or_default();
        match CODES.iter().find(|c| **c == code) {
            Some(code) => QqlError::new(code, message),
            // A refusal of the script or of its definition: the code stays in the message.
            None if code.starts_with("STRATEGY_") || code.starts_with("DSL_") => {
                QqlError::new("INVALID_DEFINITION", format!("{code}: {message}"))
            }
            None => QqlError::new("QQL_INTERNAL", message),
        }
    })
}

/// The conditions of a Preview request: initial cash, costs, the Settings (with the request's
/// own minimum lots) and the period.
fn preview_conditions(data_root: &Path, body: &Value) -> Result<PreviewRequest, Response> {
    let initial_cash = match &body["initial_cash"] {
        Value::String(text) => text.trim().parse::<Decimal>().ok(),
        Value::Number(n) => n.to_string().parse::<Decimal>().ok(),
        Value::Null => {
            return Err(bad("PREVIEW_CONDITION_REQUIRED", "初期資金が未設定です"));
        }
        _ => None,
    }
    .ok_or_else(|| bad("INVALID_PREVIEW", "初期資金は数値で指定します"))?;
    let provider = features::provider(body)?;
    // Only `RATE` takes the commission rate; the others charge their broker's table.
    let commission_rate = if provider == Provider::Rate {
        required_number(body, "commission_rate", "手数料率")?
    } else {
        0.0
    };
    let costs = Costs {
        commission_rate,
        slippage_bps: required_number(body, "slippage_bps", "slippage")?,
        withholding_tax: features::withholding_tax(data_root)?,
    };
    let conditions = features::run_conditions(data_root, body, "INVALID_PREVIEW")?;
    Ok(PreviewRequest {
        holding: qrp_strategy::Holding {
            max_positions: conditions.max_positions,
            position_budget: conditions.position_budget,
            account: crate::run_setup::account_spec(body, "INVALID_PREVIEW")?
                .as_ref()
                .map(Into::into)
                .unwrap_or_default(),
            ..Default::default()
        },
        from: features::day(body, "from")?,
        to: features::day(body, "to")?,
        initial_cash,
        costs,
        settings: conditions.run,
        sizing: qrp_strategy::providers::TACHIBANA,
        provider,
        // The result screens read the volume records (details `volume_limits`).
        record_volume: true,
    })
}

/// The conditions the Service used, echoed in `complete`.
fn echo(request: &PreviewRequest, parameters: &[(String, ParamValue)], taken: &Taken) -> Value {
    let mut echo = json!({
        "from": request.from,
        "to": request.to,
        "initial_cash": request.initial_cash.to_string(),
        "provider": request.provider.id(),
        "commission_rate": request.costs.commission_rate,
        "slippage_bps": request.costs.slippage_bps,
        "withholding_tax": request.costs.withholding_tax,
        "parameters": parameters.iter().map(|(n, v)| (n.clone(), param_json(*v))).collect::<Map<_, _>>(),
        "settings": {
            "target_gross_budget_jpy": request.settings.target_gross_budget_jpy,
            "minimum_purchasable_lots": request.settings.minimum_purchasable_lots,
        },
    });
    // Only a run with a spend per instrument has the key (the echo of every other run is unchanged).
    if let Some(budget) = request.holding.position_budget {
        echo["position_budget"] = json!(budget);
    }
    // Only a run in another account than the default one has the key.
    if request.holding.account.proceeds == qrp_engine::Proceeds::SameMorning {
        echo["account_spec"] = json!({"proceeds": "same_morning"});
    }
    if let qrp_engine::Funding::Margin(terms) = request.holding.account.funding {
        let number = |value: qrp_engine::Decimal| value.to_string().parse::<f64>().ok();
        echo["account_spec"] = json!({
            "kind": "margin",
            "interest_rate": number(terms.interest),
            "margin_rate": number(terms.rate),
            "min_margin_jpy": number(terms.min_margin),
            "maintenance_rate": number(terms.maintenance),
            "term_months": terms.term_months,
        });
        if let Some(leverage) = terms.max_leverage {
            echo["account_spec"]["max_leverage"] = json!(number(leverage));
        }
    }
    // Where the terms were taken from and the day of those rules (quantity-engine.md §4.1c).
    if let (Some((from, as_of)), Some(account)) = (taken, echo.get_mut("account_spec")) {
        account["from"] = json!(from);
        if let Some(as_of) = as_of {
            account["as_of"] = json!(as_of);
        }
    }
    echo
}

/// The declared rules a request's account took its terms from: the broker or provider
/// (`from`) and the day of its rules (`as_of`), as the run records them
/// (quantity-engine.md §4.1c). `None` when every term is the request's own or a default.
type Taken = Option<(String, Option<String>)>;

/// The trading unit the run counts each instrument the Strategy names in (`code_in`), and
/// who said it (docs/spec/data.md §4.25): the unit in force on the run's last session.
/// `None` for a Strategy that names none, or a period without a session.
fn named_units(
    view: &qrp_data::View,
    definition: &Definition,
    request: &PreviewRequest,
) -> Option<Value> {
    let restriction = definition.restriction();
    if restriction.codes.is_all() {
        return None;
    }
    let last = qrp_strategy::last_session(view, request.from, request.to)?;
    Some(json!(crate::lot_sizes::units_on(
        view,
        restriction.codes.codes(),
        last
    )))
}

fn taken(body: &Value) -> Result<Taken, Response> {
    Ok(crate::run_setup::account_spec(body, "INVALID_PREVIEW")?
        .and_then(|account| account.from.map(|from| (from, account.as_of))))
}

/// `POST /api/strategies/preview`: `{definition | strategy_id+version, parameters |
/// parameter_sets, from, to, initial_cash, commission_rate, slippage_bps}`. With
/// `parameters` (one run), a request that cannot run is a 4xx JSON answer; otherwise the
/// answer is an NDJSON stream of `started`, one `day` per observation day, then `complete`
/// or `error`. With `parameter_sets` (1 to 20 objects), see [`run_sweep`].
fn run_preview(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    match (&body["parameters"], &body["parameter_sets"]) {
        (_, Value::Null) => {}
        (Value::Null, Value::Array(sets)) => return run_sweep(data_root, previews, body, sets),
        (Value::Null, _) => {
            return Err(bad(
                "INVALID_PARAMETERS",
                "parameter_sets はobjectの配列です",
            ));
        }
        _ => {
            return Err(bad(
                "INVALID_PREVIEW",
                "parameters と parameter_sets のどちらか一方を指定します",
            ));
        }
    }
    let definition = preview_definition(data_root, body)?;
    let parameters = features::parameter_values(body)?;
    let request = preview_conditions(data_root, body)?;
    let view = features::open_view(data_root)?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    if let Err(error) = qrp_strategy::check(&view, &definition, &named, &request) {
        return Err(Response::json(
            preview_status(error.code),
            &json!({ "error": error_json(&error) }),
        ));
    }
    let named_units = named_units(&view, &definition, &request);
    drop(view);
    let mut echo = echo(&request, &parameters, &taken(body)?);
    // Only a run of a Strategy that names its instruments has the key.
    if let Some(units) = named_units {
        echo["named_units"] = units;
    }
    let data_root = data_root.to_owned();
    let previews = Arc::clone(previews);
    Ok(Response::ndjson(Box::new(move |out: &mut dyn Write| {
        let started = Instant::now();
        previews.run(Priority::Interactive, Weight::Heavy, |job| {
            let outcome = stream_preview(out, &data_root, &definition, &parameters, &request, echo);
            features::log_job("strategy_preview", started, outcome, job);
        });
    })))
}

/// `POST /api/strategies/preview/earliest`: `{definition | strategy_id+version,
/// parameters}` → `{"from"}`: the first period start that needs no history before the
/// calendar, up to the last day with daily bars (`qrp_strategy::earliest_from`), or null
/// when there are no daily bars or no start works. A definition or binding that a Preview
/// would refuse is the same 4xx answer as a Preview's refusal.
fn earliest(data_root: &Path, body: &Value) -> Answer {
    let definition = preview_definition(data_root, body)?;
    let parameters = features::parameter_values(body)?;
    let view = features::open_view(data_root)?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    match qrp_strategy::earliest_from(&view, &definition, &named) {
        Ok(from) => Ok(Response::json(200, &json!({ "from": from }))),
        Err(error) => Err(Response::json(
            preview_status(error.code),
            &json!({ "error": error_json(&error) }),
        )),
    }
}

/// A refusal of a Preview request: the status and the body `{"error": ...}`.
type Refused = (u16, Value);

fn refused(response: Response) -> Refused {
    let body = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    (response.status, body)
}

/// One set of a sweep that passed the checks.
struct SweepSet {
    /// Its index in `parameter_sets`.
    index: usize,
    parameters: Vec<(String, ParamValue)>,
}

/// `POST /api/strategies/preview` with `parameter_sets`: every set with the same definition
/// and conditions, as one sweep (`qrp_strategy::preview_sets`: what the sets share is
/// computed once), the results per set in order.
///
/// Each set is checked as a `parameters` request would be. When every set is refused the
/// same way, that is the 4xx answer. Otherwise the answer is one NDJSON stream whose
/// events carry `set` (the index in `parameter_sets`): per set in order either an `error`
/// (a set refused before it starts, without `started`), or `started`, its `day` events and
/// `complete` or `error`. As with single runs, only the 2 newest previews' areas stay.
fn run_sweep(data_root: &Path, previews: &Arc<Previews>, body: &Value, sets: &[Value]) -> Answer {
    if sets.is_empty() || sets.len() > crate::explore::MAX_PARAMETER_SETS {
        return Err(bad(
            "INVALID_PARAMETERS",
            &format!(
                "parameter_sets は1〜{}個です",
                crate::explore::MAX_PARAMETER_SETS
            ),
        ));
    }
    // The checks of a single request, in its order, per set.
    let definition = preview_definition(data_root, body).map_err(refused);
    let request = preview_conditions(data_root, body).map_err(refused);
    // A body whose account is refused is refused by `request` above, per set.
    let taken = taken(body).unwrap_or(None);
    let mut view: Option<Result<qrp_data::View, Refused>> = None;
    let mut checked: Vec<Result<SweepSet, Refused>> = Vec::with_capacity(sets.len());
    for (index, set) in sets.iter().enumerate() {
        let outcome = (|| {
            let definition = definition.as_ref().map_err(Clone::clone)?;
            let parameters =
                features::parameter_values(&json!({ "parameters": set })).map_err(refused)?;
            let request = request.as_ref().map_err(Clone::clone)?;
            let view = view
                .get_or_insert_with(|| features::open_view(data_root).map_err(refused))
                .as_ref()
                .map_err(Clone::clone)?;
            let named: Vec<(&str, ParamValue)> =
                parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
            qrp_strategy::check(view, definition, &named, request).map_err(|error| {
                (
                    preview_status(error.code),
                    json!({ "error": error_json(&error) }),
                )
            })?;
            Ok(SweepSet { index, parameters })
        })();
        checked.push(outcome);
    }
    drop(view);
    if let Some(Err(first)) = checked.first()
        && checked
            .iter()
            .all(|c| c.as_ref().err().is_some_and(|r| r == first))
    {
        return Err(Response::json(first.0, &first.1));
    }
    let (definition, request) = match (definition, request) {
        (Ok(definition), Ok(request)) => (definition, request),
        _ => unreachable!("a set passed the checks"),
    };
    let data_root = data_root.to_owned();
    let previews = Arc::clone(previews);
    Ok(Response::ndjson(Box::new(move |out: &mut dyn Write| {
        previews.run(Priority::Batch, Weight::Heavy, |job| {
            stream_sweep(out, &data_root, &definition, &request, &taken, checked, job);
        });
    })))
}

/// Writes a sweep's events (see [`run_sweep`]).
fn stream_sweep(
    out: &mut dyn Write,
    data_root: &Path,
    definition: &Definition,
    request: &PreviewRequest,
    taken: &Taken,
    checked: Vec<Result<SweepSet, Refused>>,
    job: &Ticket,
) {
    let mut refusals: Vec<(usize, Refused)> = Vec::new();
    let mut valid: Vec<SweepSet> = Vec::new();
    for (index, outcome) in checked.into_iter().enumerate() {
        match outcome {
            Ok(set) => valid.push(set),
            Err(refusal) => refusals.push((index, refusal)),
        }
    }
    let unavailable = |message: String| PreviewError {
        code: "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
        message,
        diagnostics: Vec::new(),
        session: None,
        in_decision: false,
    };
    // Areas for every set to run; the older areas are removed as for a single run.
    let prepared = qrp_data::DataPlane::new(&crate::demo::read_root(data_root))
        .open_view()
        .map_err(|error| {
            eprintln!("qrp service: open the Data Plane: {error}");
            outdated_or(&error, unavailable("Data Planeを読めません".into()))
        })
        .and_then(|view| {
            new_areas(data_root, valid.len())
                .map(|(areas, guard)| (view, areas, guard))
                .map_err(|error| unavailable(format!("試算の一時領域を作れません: {error}")))
        });
    let mut sweep = Sweep {
        out,
        data_root,
        request,
        taken,
        refusals,
        next_refusal: 0,
        valid: &valid,
        areas: Vec::new(),
        started: Instant::now(),
        job,
    };
    let (view, areas, _in_use) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            for set in &valid {
                sweep.refuse_before(set.index);
                sweep.send_error(set.index, &error);
                features::log_job("strategy_preview", sweep.started, error.code, job);
            }
            sweep.refuse_before(usize::MAX);
            return;
        }
    };
    let named: Vec<Vec<(&str, ParamValue)>> = valid
        .iter()
        .map(|s| s.parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect())
        .collect();
    let sets: Vec<PreviewSet<'_>> = named
        .iter()
        .zip(&areas)
        .map(|(parameters, (_, area))| PreviewSet {
            definition,
            parameters,
            area,
        })
        .collect();
    sweep.areas = areas.iter().map(|(id, _)| id.clone()).collect();
    sweep.started = Instant::now();
    qrp_strategy::preview_sets(&view, &sets, request, &mut SweepProgress(&mut sweep));
    sweep.refuse_before(usize::MAX);
}

/// The stream of a sweep while it runs.
struct Sweep<'a> {
    out: &'a mut dyn Write,
    data_root: &'a Path,
    request: &'a PreviewRequest,
    taken: &'a Taken,
    /// Sets refused before the sweep, by index in `parameter_sets`, and how many of them
    /// were sent.
    refusals: Vec<(usize, Refused)>,
    next_refusal: usize,
    valid: &'a [SweepSet],
    /// The preview ids of the valid sets' areas.
    areas: Vec<String>,
    /// When the current set began (its log line's time).
    started: Instant,
    job: &'a Ticket,
}

impl Sweep<'_> {
    /// Sends the refusals of the sets before `index`, in order.
    fn refuse_before(&mut self, index: usize) {
        while let Some((at, (status, body))) = self.refusals.get(self.next_refusal)
            && *at < index
        {
            let line =
                json!({"event": "error", "set": at, "status": status, "error": body["error"]});
            let _ = send(self.out, &line);
            self.next_refusal += 1;
        }
    }

    fn send_error(&mut self, index: usize, error: &PreviewError) {
        let _ = send(
            self.out,
            &json!({"event": "error", "set": index, "status": preview_status(error.code), "error": error_json(error)}),
        );
    }
}

struct SweepProgress<'s, 'a>(&'s mut Sweep<'a>);

impl Progress for SweepProgress<'_, '_> {
    fn start(&mut self, k: usize) -> ControlFlow<()> {
        let sweep = &mut *self.0;
        let index = sweep.valid[k].index;
        sweep.refuse_before(index);
        let line = json!({"event": "started", "set": index, "preview_id": sweep.areas[k]});
        match send(sweep.out, &line) {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    }

    fn day(&mut self, k: usize, event: qrp_strategy::DayEvent<'_>) -> ControlFlow<()> {
        let sweep = &mut *self.0;
        let line = json!({
            "event": "day",
            "set": sweep.valid[k].index,
            "day_index": event.day_index,
            "total_days": event.total_days,
            "observation_time": event.observation_time,
            "decision_time": event.decision_time,
            "equity": event.equity,
            "fills": event.fills,
        });
        match send(sweep.out, &line) {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    }

    fn done(&mut self, k: usize, result: &Result<qrp_strategy::Summary, PreviewError>) {
        let sweep = &mut *self.0;
        let set = &sweep.valid[k];
        sweep.refuse_before(set.index);
        let area = areas(sweep.data_root).join(&sweep.areas[k]);
        let outcome = match result {
            Ok(summary) => {
                let mut complete = complete_event(
                    &sweep.areas[k],
                    &area,
                    summary,
                    echo(sweep.request, &set.parameters, sweep.taken),
                );
                complete["set"] = json!(set.index);
                let _ = send(sweep.out, &complete);
                "OK"
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&area);
                sweep.send_error(set.index, error);
                error.code
            }
        };
        features::log_job("strategy_preview", sweep.started, outcome, sweep.job);
        sweep.started = Instant::now();
        // Only the newest areas of the sets done stay (as when the sets run one by one);
        // those of the sets still to run are kept. A set done is no longer in use.
        in_use().remove(&sweep.areas[k]);
        prune_areas(sweep.data_root, &sweep.areas[k + 1..]);
    }
}

/// One NDJSON line; an error means the client went away.
fn send(out: &mut dyn Write, value: &Value) -> std::io::Result<()> {
    out.write_all(value.to_string().as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

/// The `complete` event of a Preview whose summary and area are `summary` and `area`.
fn complete_event(
    preview_id: &str,
    area: &Path,
    summary: &qrp_strategy::Summary,
    echo: Value,
) -> Value {
    // With the book (the assets without the unrealized gain), rebuilt from the area's ledger.
    let equity_curve = PreviewArea::open(area)
        .and_then(|a| a.equity_curve_with_book())
        .unwrap_or_default();
    let mut result = serde_json::to_value(&summary.result).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut result {
        map.insert("equity_curve".into(), json!(equity_curve));
    }
    json!({
        "event": "complete",
        "preview_id": preview_id,
        "total_days": summary.total_days,
        "decision_start": summary.decision_start,
        "decision_end": summary.decision_end,
        "result": result,
        "counts": summary.counts,
        "decisions": summary.decisions,
        "trade_dates": summary.trade_dates,
        "unquoted_holdings": summary.unquoted_holdings,
        "unquoted_totals": summary.unquoted_totals(),
        "unknown_cells": summary.unknown_cells,
        "fractional_adjustments": summary.fractional_adjustments,
        "settlements": summary.settlements,
        "open_positions": summary.open_positions,
        "trades": summary.trades,
        "request": echo,
    })
}

/// Runs one Preview of a saved QQL result's window (`complete` event of the Preview
/// screen: its `preview_id` opens the detail tables) in a new area.
pub(crate) fn window_preview(
    data_root: &Path,
    view: &qrp_data::View,
    window: &qrp_qql::portfolio::WindowPreview,
) -> Result<Value, Response> {
    let (preview_id, area, _in_use) = new_area(data_root).map_err(|error| {
        Response::error(
            500,
            "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
            &format!("試算の一時領域を作れません: {error}"),
        )
    })?;
    let named: Vec<(&str, ParamValue)> = window
        .parameters
        .iter()
        .map(|(n, v)| (n.as_str(), *v))
        .collect();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        qrp_strategy::preview(
            view,
            &window.definition,
            &named,
            &window.request,
            &area,
            |_| ControlFlow::Continue(()),
        )
    }))
    .unwrap_or_else(|_| {
        Err(PreviewError {
            code: "STRATEGY_PREVIEW_INTERNAL",
            message: "試算の途中で内部エラーが起きました（Serviceのログを見てください）".into(),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        })
    });
    match result {
        Ok(summary) => Ok(complete_event(
            &preview_id,
            &area,
            &summary,
            echo(&window.request, &window.parameters, &None),
        )),
        Err(error) => {
            let _ = fs::remove_dir_all(&area);
            Err(Response::error(
                preview_status(error.code),
                error.code,
                &error.message,
            ))
        }
    }
}

/// Runs one Preview and writes its events; returns the outcome for the log line.
fn stream_preview(
    out: &mut dyn Write,
    data_root: &Path,
    definition: &Definition,
    parameters: &[(String, ParamValue)],
    request: &PreviewRequest,
    echo: Value,
) -> &'static str {
    let fail = |out: &mut dyn Write, error: &PreviewError| {
        let _ = send(
            out,
            &json!({"event": "error", "status": preview_status(error.code), "error": error_json(error)}),
        );
        error.code
    };
    let view = match qrp_data::DataPlane::new(&crate::demo::read_root(data_root)).open_view() {
        Ok(view) => view,
        Err(error) => {
            eprintln!("qrp service: open the Data Plane: {error}");
            return fail(
                out,
                &outdated_or(
                    &error,
                    PreviewError {
                        code: "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
                        message: "Data Planeを読めません".into(),
                        diagnostics: Vec::new(),
                        session: None,
                        in_decision: false,
                    },
                ),
            );
        }
    };
    let (preview_id, area, _in_use) = match new_area(data_root) {
        Ok(found) => found,
        Err(error) => {
            return fail(
                out,
                &PreviewError {
                    code: "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
                    message: format!("試算の一時領域を作れません: {error}"),
                    diagnostics: Vec::new(),
                    session: None,
                    in_decision: false,
                },
            );
        }
    };
    if send(out, &json!({"event": "started", "preview_id": preview_id})).is_err() {
        let _ = fs::remove_dir_all(&area);
        return "STRATEGY_PREVIEW_CANCELLED";
    }
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    // A panic inside the Preview ends this answer with an `error` event, not an empty body.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        qrp_strategy::preview(&view, definition, &named, request, &area, |event| {
            let line = json!({
                "event": "day",
                "day_index": event.day_index,
                "total_days": event.total_days,
                "observation_time": event.observation_time,
                "decision_time": event.decision_time,
                "equity": event.equity,
                "fills": event.fills,
            });
            match send(out, &line) {
                Ok(()) => ControlFlow::Continue(()),
                Err(_) => ControlFlow::Break(()),
            }
        })
    }))
    .unwrap_or_else(|_| {
        Err(PreviewError {
            code: "STRATEGY_PREVIEW_INTERNAL",
            message: "試算の途中で内部エラーが起きました（Serviceのログを見てください）".into(),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        })
    });
    let summary = match result {
        Ok(summary) => summary,
        Err(error) => {
            let _ = fs::remove_dir_all(&area);
            return fail(out, &error);
        }
    };
    let complete = complete_event(&preview_id, &area, &summary, echo);
    let _ = send(out, &complete);
    "OK"
}

/// The temporary areas of today's judgements (removed when each answer is made, and at
/// Service start).
fn live_areas(data_root: &Path) -> PathBuf {
    data_root.join("live")
}

/// Removes every judgement area left behind (at Service start).
pub fn clear_live_areas(data_root: &Path) {
    let _ = fs::remove_dir_all(live_areas(data_root));
}

/// `POST /api/strategies/today` `{strategy_id, version, parameters?}`: today's judgement
/// (strategy.md §6): the saved version's decisions on the Data Plane's last observation
/// day, with the declared parameter values unless `parameters` overrides some of them. A
/// live job: it goes ahead of Previews and sweeps (runtime.md §3). Writes nothing but a
/// temporary area that it removes.
fn today(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let started = Instant::now();
    if !body["strategy_id"].is_string() || !body["definition"].is_null() {
        return Err(bad(
            "INVALID_TODAY",
            "保存したStrategyの strategy_id と version を指定します",
        ));
    }
    let definition = preview_definition(data_root, body)?;
    let overrides = features::parameter_values(body)?;
    // The Settings the runs qualify under (the budget follows the cash when saved so), and
    // the saved fixed budget as the cash of the day.
    let features::RunConditions {
        saved,
        run: settings,
        max_positions,
        ..
    } = features::run_conditions(data_root, body, "INVALID_PREVIEW")?;
    let area = live_areas(data_root).join(format!(
        "{:012x}{:04x}",
        clock::now_millis(),
        AREA_COUNTER.fetch_add(1, Ordering::Relaxed) & 0xffff
    ));
    let (result, queued_ms) = previews.run(Priority::Live, Weight::Light, |job| {
        let (result, outcome) = match features::open_view(data_root) {
            Err(response) => (Err(response), "DATA_PLANE_UNAVAILABLE"),
            Ok(view) => {
                let named: Vec<(&str, ParamValue)> =
                    overrides.iter().map(|(n, v)| (n.as_str(), *v)).collect();
                let judged = fs::create_dir_all(&area)
                    .map_err(|error| PreviewError {
                        code: "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
                        message: format!("試算の一時領域を作れません: {error}"),
                        diagnostics: Vec::new(),
                        session: None,
                        in_decision: false,
                    })
                    .and_then(|()| {
                        qrp_strategy::judge_with_cash(
                            &view,
                            &definition,
                            &named,
                            settings,
                            Decimal::from(saved.target_gross_budget_jpy),
                            max_positions,
                            &area,
                        )
                    });
                let _ = fs::remove_dir_all(&area);
                match judged {
                    Ok(judgement) => (Ok(judgement), "OK"),
                    Err(error) => (
                        Err(Response::json(
                            preview_status(error.code),
                            &json!({ "error": error_json(&error) }),
                        )),
                        error.code,
                    ),
                }
            }
        };
        features::log_job("strategy_today", started, outcome, job);
        (result, job.queued().as_millis() as u64)
    });
    let judgement = result?;
    let role =
        |value: &qrp_strategy::RoleValue| json!({"value": value.value, "reason": value.reason});
    Ok(Response::json(
        200,
        &json!({
            "strategy_id": body["strategy_id"],
            "version": body["version"],
            "day": judgement.day,
            "parameters": judgement.parameters.iter().map(|(n, v)| (n.clone(), param_json(*v))).collect::<Map<_, _>>(),
            "entry_threshold": judgement.entry_threshold,
            "settings": {
                "target_gross_budget_jpy": settings.target_gross_budget_jpy,
                "minimum_purchasable_lots": settings.minimum_purchasable_lots,
            },
            "candidates": judgement.candidates.iter().map(|row| {
                let mut out = json!({
                    "instrument_id": row.instrument_id,
                    "entry": role(&row.entry),
                    "filter": row.filter.as_ref().map(role),
                    "exit": role(&row.exit),
                    "outcome": row.outcome,
                });
                // Only a Strategy with a Selection has the key.
                if let Some(selection) = &row.selection {
                    out["selection"] = role(selection);
                }
                out
            }).collect::<Vec<_>>(),
            "exit_matched": judgement.exits,
            "outcomes": judgement.outcomes,
            "queued_ms": queued_ms,
            "elapsed_ms": started.elapsed().as_millis() as u64,
        }),
    ))
}

/// The completed area of `preview_id`, or 409 `PREVIEW_EXPIRED`.
fn open_area(data_root: &Path, body: &Value) -> Result<(String, PreviewArea), Response> {
    let expired = || {
        Response::error(
            409,
            "PREVIEW_EXPIRED",
            "この試算の結果は保持期間を過ぎたか、Serviceの再起動で消えました。再試算してください",
        )
    };
    // An operation's latest result is read the same way (operations.md §2).
    if let Some(operation_id) = body["operation_id"].as_str() {
        let store = qrp_strategy::OperationStore::new(data_root);
        store
            .get(operation_id)
            .map_err(|_| Response::error(404, "OPERATION_NOT_FOUND", "指定した運用はありません"))?;
        let area = PreviewArea::open(&store.area(operation_id)).map_err(|_| {
            Response::error(
                409,
                "OPERATION_NOT_ADVANCED",
                "この運用にはまだ結果がありません（次の日次取得の後に流し直します）",
            )
        })?;
        return Ok((operation_id.to_owned(), area));
    }
    // A Paper Trading's latest result is read the same way (trading.md §6).
    if let Some(trading_id) = body["trading_id"].as_str() {
        let store = qrp_strategy::TradingStore::new(data_root);
        store.get(trading_id).map_err(|_| {
            Response::error(404, "TRADING_NOT_FOUND", "指定したTradingはありません")
        })?;
        let area = PreviewArea::open(&store.area(trading_id)).map_err(|_| {
            Response::error(
                409,
                "TRADING_NOT_ADVANCED",
                "このTradingにはまだ結果がありません（次の日次取得の後に流し直します）",
            )
        })?;
        return Ok((trading_id.to_owned(), area));
    }
    let id = body["preview_id"].as_str().unwrap_or_default();
    if !valid_preview_id(id) {
        return Err(expired());
    }
    let area = PreviewArea::open(&areas(data_root).join(id)).map_err(|_| expired())?;
    Ok((id.to_owned(), area))
}

fn read_error(error: std::io::Error) -> Response {
    if error.kind() == std::io::ErrorKind::NotFound {
        Response::error(
            409,
            "PREVIEW_EXPIRED",
            "この試算の結果は保持期間を過ぎたか、Serviceの再起動で消えました。再試算してください",
        )
    } else {
        features::internal(Error::Op(format!("read the preview area: {error}")))
    }
}

fn optional_text(body: &Value, name: &str) -> Option<String> {
    body[name]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// `POST /api/strategies/preview/latest` `{preview_id}`: what stands at the last day of a
/// Preview, as an operation's detail gives its `latest` (operations.md §2): the summary, the
/// equity curve, the orders of the last day's decision that are not filled yet, the holdings
/// and the trades. With a Preview from a start day to the last day of the data this is what
/// an operation started that day would show, without one being kept.
fn latest(data_root: &Path, body: &Value) -> Answer {
    let (preview_id, area) = open_area(data_root, body)?;
    let mut latest = crate::operations::latest_of(&area).ok_or_else(|| {
        Response::error(
            409,
            "PREVIEW_EXPIRED",
            "この試算の結果は保持期間を過ぎたか、Serviceの再起動で消えました。再試算してください",
        )
    })?;
    latest["preview_id"] = json!(preview_id);
    Ok(Response::json(200, &latest))
}

/// The most rows of a page of a detail table that may be asked for.
const DETAIL_PAGE_ROWS_MOST: u64 = 10_000;

/// The columns a detail table may be put in order by, by its kind (the tables with a row per
/// instrument and day, the decisions and the contributions, are not put in order: they are
/// read in their own order, filtered).
fn sortable(kind: &str) -> &'static [&'static str] {
    match kind {
        "trades" => &[
            "order_id",
            "instrument_id",
            "fill_time",
            "quantity",
            "price",
            "cost",
            "tax",
            "lot",
        ],
        "orders" => &[
            "order_id",
            "instrument_id",
            "decision_time",
            "resolution_time",
            "direction",
            "priority",
            "reason",
            "status",
            "cash_before",
            "cash_after",
            "lot",
        ],
        "holdings" => &[
            "as_of",
            "instrument_id",
            "quantity",
            "price",
            "market_value",
        ],
        "instruments" => &[
            "instrument_id",
            "contribution",
            "holding_value_change",
            "trading_cashflow",
            "cost",
            "buys",
            "sells",
            "quantity_after",
        ],
        _ => &[],
    }
}

/// `sort` of a details request: the column and whether the largest comes first.
fn sort_of(kind: &str, sort: &Value) -> Result<Option<(String, bool)>, Response> {
    if sort.is_null() {
        return Ok(None);
    }
    let key = sort["key"].as_str().unwrap_or_default();
    let desc = match &sort["desc"] {
        Value::Null => false,
        Value::Bool(desc) => *desc,
        _ => return Err(bad("INVALID_DETAILS", "sort.desc は true か false です")),
    };
    let columns = sortable(kind);
    if !columns.contains(&key) {
        return Err(bad(
            "INVALID_DETAILS",
            &if columns.is_empty() {
                format!("{kind} の表は並べ替えできません")
            } else {
                format!("sort.key は {} のどれかです", columns.join(" / "))
            },
        ));
    }
    Ok(Some((key.to_owned(), desc)))
}

/// Puts `rows` in the order of the column `key` (numbers as numbers, texts as texts), the
/// largest first when `desc`. Rows of the same value keep the order they had, and a row
/// without the value comes last either way (`tax` and `lot` are left out of a row when 0, and
/// are 0 then).
fn sort_rows(rows: &mut [Value], key: &str, desc: bool) {
    use std::cmp::Ordering;
    let zero = json!(0);
    let value = |row: &Value| -> Option<Value> {
        match &row[key] {
            Value::Null if matches!(key, "tax" | "lot") => Some(zero.clone()),
            Value::Null => None,
            value => Some(value.clone()),
        }
    };
    let compare = |a: &Value, b: &Value| match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => a
            .as_str()
            .unwrap_or_default()
            .cmp(b.as_str().unwrap_or_default()),
    };
    rows.sort_by(|a, b| match (value(a), value(b)) {
        (Some(a), Some(b)) if desc => compare(&b, &a),
        (Some(a), Some(b)) => compare(&a, &b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
}

/// `POST /api/strategies/preview/details` `{preview_id, kind, from?, to?, instrument_id?,
/// status?, outcome?, page?, page_rows?, sort?}`: one page (50 rows unless `page_rows` says
/// otherwise) of a detail table, in the table's own order or in the order of `sort`
/// (`{key, desc?}`: all the rows are put in order, then the page is cut).
fn details(data_root: &Path, body: &Value) -> Answer {
    let started = Instant::now();
    let (preview_id, area) = open_area(data_root, body)?;
    let filter = Filter {
        from: optional_text(body, "from"),
        to: optional_text(body, "to"),
        instrument_id: optional_text(body, "instrument_id"),
        status: optional_text(body, "status"),
        outcome: optional_text(body, "outcome"),
    };
    if filter
        .outcome
        .as_deref()
        .is_some_and(|o| !qrp_strategy::OUTCOME_CODES.contains(&o))
    {
        return Err(bad("INVALID_DETAILS", "outcome は判断のcodeです"));
    }
    let asked_page = body["page"].as_u64().unwrap_or(0) as usize;
    let kind = body["kind"].as_str().unwrap_or_default();
    let page_rows = match &body["page_rows"] {
        Value::Null => qrp_strategy::PAGE_ROWS,
        rows => rows
            .as_u64()
            .filter(|rows| (1..=DETAIL_PAGE_ROWS_MOST).contains(rows))
            .ok_or_else(|| {
                bad(
                    "INVALID_DETAILS",
                    &format!("page_rows は 1〜{DETAIL_PAGE_ROWS_MOST} の整数です"),
                )
            })? as usize,
    };
    let sort = sort_of(kind, &body["sort"])?;
    // In the order of a column: every row is read, put in order, and the page cut from them.
    let (area, page) = match sort {
        Some(_) => (area.with_page_rows(usize::MAX), 0),
        None => (area.with_page_rows(page_rows), asked_page),
    };
    let page = match kind {
        "decisions" => area.decisions_page(&filter, page).map(|p| json!(p)),
        "trades" => area.trades_page(&filter, page).map(|p| json!(p)),
        "orders" => area.orders_page(&filter, page).map(|p| json!(p)),
        "volume_limits" => area.volume_limits_page(&filter, page).map(|p| match p {
            Some(p) => {
                let mut out = json!(p);
                out["recorded"] = json!(true);
                out
            }
            None => json!({"page": page, "page_rows": page_rows, "total": 0, "rows": [], "recorded": false}),
        }),
        "contributions" => area.contributions_page(&filter, page).map(|p| json!(p)),
        "holdings" => area.holdings_page(&filter, page).map(|p| json!(p)),
        "instruments" => area.instruments_page(&filter, page).map(|p| json!(p)),
        _ => {
            return Err(bad(
                "INVALID_DETAILS",
                "kind は decisions / trades / orders / volume_limits / contributions / holdings / instruments です",
            ));
        }
    };
    features::log(
        "strategy_preview_details",
        started,
        if page.is_ok() { "OK" } else { "FAILED" },
    );
    let mut page = page.map_err(read_error)?;
    if let Some((key, desc)) = &sort {
        let mut rows = match page["rows"].take() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        sort_rows(&mut rows, key, *desc);
        let cut: Vec<Value> = rows
            .into_iter()
            .skip(asked_page.saturating_mul(page_rows))
            .take(page_rows)
            .collect();
        page["rows"] = json!(cut);
        page["page"] = json!(asked_page);
        page["page_rows"] = json!(page_rows);
        page["sort"] = json!({"key": key, "desc": desc});
    }
    if kind == "decisions"
        && let Some(rows) = page["rows"].as_array_mut()
    {
        name_exit_terms(data_root, body, rows);
    }
    if let Value::Object(map) = &mut page {
        map.insert("preview_id".into(), json!(preview_id));
        map.insert("kind".into(), json!(kind));
    }
    Ok(Response::json(200, &page))
}

/// The script a result was made from, for naming what it shows: the `definition` or the
/// `strategy_id`+`version` of the body, or the Strategy version of the operation or Trading
/// whose result is read (the latest an operation used; a term the script does not lower to is
/// left unnamed, so an earlier version gives no wrong name).
fn script_of_result(data_root: &Path, body: &Value) -> Option<qrp_strategy::script::Lowered> {
    let saved = |id: &str, version: u32| {
        StrategyStore::new(data_root)
            .get(id, version)
            .ok()
            .and_then(|saved| saved.lowered().ok())
    };
    if body["definition"].is_object() {
        return lowered(&body["definition"]).ok();
    }
    if let (Some(id), Some(version)) = (
        body["strategy_id"].as_str(),
        body["version"].as_u64().and_then(|v| u32::try_from(v).ok()),
    ) {
        return saved(id, version);
    }
    if let Some(id) = body["operation_id"].as_str() {
        let operation = qrp_strategy::OperationStore::new(data_root).get(id).ok()?;
        let version = operation
            .versions
            .last()
            .map_or(operation.definition.version, |row| row.version);
        return saved(&operation.definition.strategy_id, version);
    }
    if let Some(id) = body["trading_id"].as_str() {
        let trading = qrp_strategy::TradingStore::new(data_root).get(id).ok()?;
        return saved(&trading.definition.strategy_id, trading.definition.version);
    }
    None
}

/// Tells where each of a QQL `trade_list.exit_terms` (the texts of the Exit's `|` terms) comes
/// from in the script of `strategy` (the query's `{id, version}` or `{definition}`): the list
/// `exit_term_sources`, one entry per text, `{call, index, name?, comment?}` as the decision
/// rows' terms (null when the texts are not what the script lowers to; the key is not written
/// then). It is added to the answer, never to the result the digest and the history hold.
pub(crate) fn name_trade_list_terms(data_root: &Path, strategy: &Value, trade_list: &mut Value) {
    use qrp_strategy::script::Call;
    let Some(texts) = trade_list["exit_terms"].as_array() else {
        return;
    };
    let mut terms: Vec<Value> = texts.iter().map(|t| json!({"text": t})).collect();
    if terms.is_empty() {
        return;
    }
    let body = match &strategy["definition"] {
        Value::Null => json!({"strategy_id": strategy["id"], "version": strategy["version"]}),
        definition => json!({"definition": definition}),
    };
    let Some(lowered) = script_of_result(data_root, &body) else {
        return;
    };
    name_terms(&lowered, &[Call::Exit, Call::ExitHeld], &mut terms, false);
    if terms.iter().any(|t| t.get("call").is_none()) {
        return;
    }
    for term in &mut terms {
        if let Value::Object(map) = term {
            map.remove("text");
        }
    }
    trade_list["exit_term_sources"] = json!(terms);
}

/// Names the terms of the Exit that each decision row read the held position with
/// (`position.exit_terms[]`): `name` and `comment` of the variable when the term is a bare
/// variable of the script, the `call` and `index` of the argument it is. A term of a script
/// that is not found, or whose text is not what the script lowers to, stays as it is.
fn name_exit_terms(data_root: &Path, body: &Value, rows: &mut [Value]) {
    use qrp_strategy::script::Call;
    if !rows.iter().any(|row| {
        row["position"]["exit_terms"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    }) {
        return;
    }
    let Some(lowered) = script_of_result(data_root, body) else {
        return;
    };
    for row in rows {
        if let Some(terms) = row["position"]["exit_terms"].as_array_mut() {
            name_terms(&lowered, &[Call::Exit, Call::ExitHeld], terms, false);
        }
    }
}

/// `POST /api/strategies/instruments/search` `{query, limit?}` → `{"instruments": [{"instrument_id",
/// "code", "name", "former_names"}]}`: the instruments whose code starts with `query` or whose
/// name (or a former one) contains it, with the latest names, at most `limit`
/// (default 20, at most 100).
fn search_instruments(data_root: &Path, body: &Value) -> Answer {
    let query =
        optional_text(body, "query").ok_or_else(|| bad("INVALID_SEARCH", "query を指定します"))?;
    let limit = match body.get("limit") {
        None | Some(Value::Null) => 20,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| bad("INVALID_SEARCH", "limit は1〜100の整数です"))?
            as usize,
    };
    let view = features::open_view(data_root)?;
    let found = qrp_strategy::instrument_search(&view, &query, qrp_data::Date(i32::MAX), limit);
    Ok(Response::json(200, &json!({ "instruments": found })))
}

/// `POST /api/strategies/preview/trace` `{definition | strategy_id+version, parameters?,
/// from, to, instrument_id, commission_rate?, slippage_bps?, parts?}`: the Entry and Exit run on
/// one instrument alone (QQL `instruments`: no ranking, limit or budget), as its days (close,
/// Entry score, Filter condition) and trades. The roles are evaluated over every instrument.
fn trace(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let started = Instant::now();
    let instrument_id = optional_text(body, "instrument_id")
        .ok_or_else(|| bad("INVALID_TRACE", "instrument_id を指定します"))?;
    let instruments = alone_query(data_root, body, 1)?;
    // The MACD is written as `chart(…)` statements in the script now (preview/charts).
    if !body["macd"].is_null() {
        return Err(bad(
            "INVALID_TRACE",
            "macd は廃止しました。script に chart(…) を書き、preview/charts で読みます（strategy.md 2.2）",
        ));
    }
    // With `parts: true` the answer also says, per day, whether each term of the Condition
    // and of the Exit held.
    let parts = match &body["parts"] {
        Value::Null => false,
        Value::Bool(on) => *on,
        _ => return Err(bad("INVALID_TRACE", "parts は true か false です")),
    };
    // Opened in the job's turn, not before it: a request that waits holds no view.
    let result = previews.run(
        Priority::Interactive,
        Weight::Heavy,
        |job| -> Result<_, Response> {
            let mut view = features::open_view(data_root)?;
            let result = if parts {
                qrp_qql::instruments::trace_with_parts(&mut view, &instruments, &instrument_id)
            } else {
                qrp_qql::instruments::trace(&mut view, &instruments, &instrument_id)
            };
            features::log_job(
                "strategy_trace",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
            );
            Ok(result)
        },
    )?;
    let mut traced = result.map_err(alone_failed)?;
    if parts {
        name_parts(data_root, body, &mut traced);
    }
    Ok(Response::json(200, &traced))
}

/// Gives the `parts` of a trace the argument they come from (`call`, `index`, `span` in the
/// script and, for a bare variable, its `name`), where the terms are what the script's
/// arguments lower to.
fn name_parts(data_root: &Path, body: &Value, traced: &mut Value) {
    let lowered = match (&body["definition"], &body["strategy_id"]) {
        (Value::Object(_), _) => lowered(&body["definition"]).ok(),
        (_, Value::String(id)) => body["version"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .and_then(|v| StrategyStore::new(data_root).get(id, v).ok())
            .and_then(|saved| saved.lowered().ok()),
        _ => None,
    };
    let Some(lowered) = lowered else { return };
    for (key, call) in [
        ("condition", qrp_strategy::script::Call::Entry),
        ("exit", qrp_strategy::script::Call::Exit),
    ] {
        let Some(terms) = traced["parts"][key].as_array_mut() else {
            continue;
        };
        name_terms(&lowered, &[call], terms, true);
    }
}

/// Gives each of `terms` (objects with a `text`) the argument of the script it comes from when
/// the texts are what the arguments of `calls` lower to: `call`, `index` and, when `located`,
/// `span` in the script, and for a bare variable its `name` and its `@comment` as `comment`.
fn name_terms(
    lowered: &qrp_strategy::script::Lowered,
    calls: &[qrp_strategy::script::Call],
    terms: &mut [Value],
    located: bool,
) {
    let texts: Vec<String> = terms
        .iter()
        .map(|t| t["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    let Some(assigned) = lowered.assign_terms(calls, &texts) else {
        return;
    };
    for (term, argument) in terms.iter_mut().zip(assigned) {
        term["call"] = json!(argument.call.name());
        term["index"] = json!(argument.index);
        if located {
            term["span"] = json!({"start": argument.span.start, "end": argument.span.end});
        }
        if let Some(name) = &argument.name {
            term["name"] = json!(name);
            if let Some(comment) = lowered
                .variables
                .iter()
                .find(|v| &v.name == name)
                .and_then(|v| v.comment.as_ref())
            {
                term["comment"] = json!(comment);
            }
        }
    }
}

/// `POST /api/strategies/preview/charts` `{definition | strategy_id+version, parameters?,
/// instrument_id, from, to}`: the values of the script's `chart(…)` statements for the
/// instrument alone over the days (QQL `instruments::charts`), for the screen to draw beside a
/// trace it already has: the Strategy is not evaluated again, and a script without a
/// statement gives no series. It reads one instrument's prices (and every instrument's, for
/// an expression that ranks them), a light job. An expression that does not check is the
/// refusal `STRATEGY_CHART`.
fn charts(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let started = Instant::now();
    let instrument_id = optional_text(body, "instrument_id")
        .ok_or_else(|| bad("INVALID_CHARTS", "instrument_id を指定します"))?;
    let day = |key: &str| {
        optional_text(body, key)
            .and_then(|text| qrp_data::Date::parse(&text))
            .ok_or_else(|| {
                bad(
                    "INVALID_CHARTS",
                    &format!("{key} を日付（YYYY-MM-DD）で指定します"),
                )
            })
    };
    let (from, to) = (day("from")?, day("to")?);
    let lowered = script_of(data_root, body)?;
    let definition = lowered.definition();
    let parameters = features::parameter_values(body)?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let library = library(data_root)?;
    let (plans, faults) = chart_plans(&definition, &lowered, &named, &library);
    if let Some(fault) = faults.first() {
        return Err(bad(fault.code, &fault.message));
    }
    let result = previews.run(
        Priority::Interactive,
        Weight::Light,
        |job| -> Result<_, Response> {
            let view = features::open_view(data_root)?;
            let result = qrp_qql::instruments::charts(&view, &plans, &instrument_id, from, to);
            features::log_job(
                "strategy_charts",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
            );
            Ok(result)
        },
    )?;
    let mut drawn = result.map_err(alone_failed)?;
    // Where each statement is written, for the screen to point at.
    if let Some(list) = drawn["charts"].as_array_mut() {
        for (shown, chart) in list.iter_mut().zip(&lowered.charts) {
            shown["span"] = json!({"start": chart.span.start, "end": chart.span.end});
            // What the script says of each line's look: the variable's `@label` and `@color`.
            if let Some(lines) = shown["lines"].as_array_mut() {
                for (line, series) in lines.iter_mut().zip(&chart.lines) {
                    line["label"] = json!(series.label);
                    line["color"] = json!(series.color);
                }
            }
            if let (Some(series), true) = (&chart.bars, shown["bars"].is_object()) {
                shown["bars"]["label"] = json!(series.label);
                shown["bars"]["color"] = json!(series.color);
            }
        }
    }
    Ok(Response::json(200, &drawn))
}

/// The script of a request's `definition`, or of the saved `strategy_id` and `version`,
/// lowered.
fn script_of(data_root: &Path, body: &Value) -> Result<Lowered, Response> {
    match (&body["definition"], &body["strategy_id"]) {
        (Value::Object(_), _) => lowered(&body["definition"]),
        (_, Value::String(id)) => {
            let version = body["version"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| bad("INVALID_CHARTS", "version を指定します"))?;
            let saved = StrategyStore::new(data_root)
                .get(id, version)
                .map_err(store_error)?;
            saved
                .lowered()
                .map_err(|found| bad(found.code, &found.message))
        }
        _ => Err(bad(
            "INVALID_CHARTS",
            "definition か strategy_id と version を指定します",
        )),
    }
}

/// A `chart(…)` expression that does not check: where it is written in the script, and why.
struct ChartFault {
    code: &'static str,
    message: String,
    span: qrp_dsl::Span,
}

/// The script's `chart(…)` statements compiled under its declarations (parameters, imports),
/// and the expressions that do not check. A line beside the price must be a price; the others a
/// number. The statements are not part of the definition, so nothing else reads them.
fn chart_plans(
    definition: &Definition,
    lowered: &Lowered,
    parameters: &[(&str, ParamValue)],
    library: &dyn qrp_dsl::expand::FeatureLookup,
) -> (Vec<qrp_qql::instruments::ChartPlan>, Vec<ChartFault>) {
    use qrp_dsl::{Base, Kind, Unit};
    use qrp_qql::instruments::{ChartExpression, ChartPlan};
    let mut faults = Vec::new();
    let mut plans = Vec::new();
    for chart in &lowered.charts {
        let mut compile = |series: &qrp_strategy::script::ChartSeries, price: bool| {
            let program = match definition.compile_expression(&series.expanded, parameters, library)
            {
                Ok((program, _)) => program,
                Err(found) => {
                    let first = &found[0];
                    faults.push(ChartFault {
                        code: first.code,
                        message: first.message.clone(),
                        span: series.span,
                    });
                    return None;
                }
            };
            let hindsight = series.hindsight;
            let condition = match hindsight {
                // The window's extreme is a number; whether the day is it is a condition.
                Some(h) => {
                    if matches!(program.output_type().kind, Kind::Condition) {
                        faults.push(ChartFault {
                            code: "STRATEGY_CHART",
                            message: format!(
                                "`{}` の第1引数は数の式です（真偽の式の窓は見られません）",
                                h.kind.name()
                            ),
                            span: series.span,
                        });
                        return None;
                    }
                    h.kind.is_condition()
                }
                None => matches!(program.output_type().kind, Kind::Condition),
            };
            let unit = match &program.output_type().kind {
                Kind::Number(unit) => Some(unit.clone()),
                _ => None,
            };
            // `hindsight_is_min(x, k)` is a condition although `x` is a number: it needs no
            // price unit (it is a mark, not a price).
            let unit = if condition && hindsight.is_some() {
                None
            } else {
                unit
            };
            let fault = match unit {
                None if condition => None,
                None => Some("chart(…) に描けるのは数の式か真偽の式です"),
                Some(unit)
                    if price
                        && unit != Unit::base(Base::Price)
                        && unit != Unit::base(Base::AdjustedPrice) =>
                {
                    Some(
                        "株価に重ねる線は価格の式です。価格でない式は `pane = true` で別段にします",
                    )
                }
                Some(_) => None,
            };
            if let Some(message) = fault {
                faults.push(ChartFault {
                    code: "STRATEGY_CHART",
                    message: message.to_owned(),
                    span: series.span,
                });
                return None;
            }
            Some(ChartExpression {
                name: series.name.clone(),
                program,
                condition,
                hindsight,
            })
        };
        // A condition beside the price is a band or marks, not a price: it needs no price unit.
        let lines: Vec<Option<ChartExpression>> = chart
            .lines
            .iter()
            .map(|series| compile(series, !chart.pane))
            .collect();
        let bars = chart.bars.as_ref().map(|series| compile(series, false));
        if lines.iter().any(Option::is_none) || bars.as_ref().is_some_and(Option::is_none) {
            continue;
        }
        let conditions = lines.iter().flatten().filter(|e| e.condition).count();
        let numbers = lines.len() - conditions;
        let mut refuse = |message: &str| {
            faults.push(ChartFault {
                code: "STRATEGY_CHART",
                message: message.to_owned(),
                span: qrp_dsl::Span::new(chart.span.start, chart.span.end),
            });
        };
        if conditions > 0 && numbers > 0 {
            refuse(
                "`chart(…)` に数の式と真偽の式は1文に混ぜられません（別の `chart(…)` に分けます）",
            );
            continue;
        }
        if conditions > 0 && bars.as_ref().is_some() {
            refuse("`bars` は数の式です（真偽の式は線として書きます）");
            continue;
        }
        if conditions == 0 && (chart.mark.is_some() || chart.band.is_some()) {
            refuse("`mark`・`band` は真偽の式の `chart(…)` にだけ書けます");
            continue;
        }
        plans.push(ChartPlan {
            pane: chart.pane,
            log: chart.log,
            hline: chart.hline,
            ymin: chart.ymin,
            ymax: chart.ymax,
            lines: lines.into_iter().flatten().collect(),
            bars: bars.flatten(),
            mark: chart.mark.map(qrp_strategy::script::ChartMark::name),
            // Neither written: a band, so that the condition is seen.
            band: chart.band.unwrap_or(chart.mark.is_none()),
        });
    }
    (plans, faults)
}

/// `POST /api/strategies/preview/overview` `{definition | strategy_id+version, parameters?,
/// from, to, commission_rate?, slippage_bps?, grade?}`: every instrument followed alone as in
/// [`trace`], as QQL `instruments` sums them up (the distribution of E, its histogram, and
/// the worst and best instruments), with what to compare it with (`compare`).
fn overview(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let started = Instant::now();
    let instruments = alone_query(data_root, body, OVERVIEW_CASES)?;
    let result = previews.run(
        Priority::Interactive,
        Weight::Heavy,
        |job| -> Result<_, Response> {
            let mut view = features::open_view(data_root)?;
            let result = qrp_qql::instruments::overview(&mut view, &instruments);
            features::log_job(
                "strategy_overview",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
            );
            Ok(result)
        },
    )?;
    Ok(Response::json(200, &result.map_err(alone_failed)?))
}

/// The worst and best instruments the overview names.
const OVERVIEW_CASES: u64 = 8;

fn alone_failed(error: QqlError) -> Response {
    let status = if error.code == "QQL_UNKNOWN_CODE" {
        404
    } else {
        400
    };
    Response::error(status, error.code, &error.message)
}

/// The `instruments` query of a trace or an overview request.
fn alone_query(
    data_root: &Path,
    body: &Value,
    top: u64,
) -> Result<qrp_qql::instruments::Instruments, Response> {
    let text = |name: &str| {
        optional_text(body, name)
            .ok_or_else(|| bad("INVALID_TRACE", &format!("{name} を指定します")))
    };
    let (from, to) = (text("from")?, text("to")?);
    let strategy = match &body["definition"] {
        Value::Null => json!({"id": body["strategy_id"], "version": body["version"]}),
        definition => json!({"definition": definition}),
    };
    let parameters = match &body["parameters"] {
        Value::Null => json!({}),
        parameters => parameters.clone(),
    };
    let number = |name: &str| match &body[name] {
        Value::Null => json!(0),
        value => value.clone(),
    };
    let mut query = json!({
        "kind": "instruments",
        "strategy": strategy,
        "parameters": parameters,
        "period": {"from": from, "to": to},
        "commission_rate": number("commission_rate"),
        "slippage_bps": number("slippage_bps"),
        "top": top,
    });
    // The grade of the Entry and the Exit costs a good part of the run again: only when asked for.
    if body["grade"] == json!(true) {
        query["grade"] = json!(true);
    }
    qrp_qql::instruments::compile(&query, &|strategy| {
        portfolio_definition(data_root, strategy)
    })
    .map_err(alone_failed)
}

/// `POST /api/strategies/preview/instrument` `{preview_id, instrument_id}`: the
/// instrument's decisions (at most 1,024), fills and closes around the period (display
/// only).
fn instrument(data_root: &Path, body: &Value) -> Answer {
    let started = Instant::now();
    let (preview_id, area) = open_area(data_root, body)?;
    let instrument_id = optional_text(body, "instrument_id")
        .ok_or_else(|| bad("INVALID_DETAILS", "instrument_id を指定します"))?;
    let (from, to) = area.period().map_err(read_error)?;
    let (decisions, truncated) = area
        .instrument_decisions(&instrument_id)
        .map_err(read_error)?;
    let mut decisions: Vec<Value> = decisions.iter().map(|d| json!(d)).collect();
    name_exit_terms(data_root, body, &mut decisions);
    let fills = area.instrument_fills(&instrument_id).map_err(read_error)?;
    let parse = |text: &str| {
        qrp_data::Date::parse(text).ok_or_else(|| read_error(std::io::Error::other("bad period")))
    };
    let (first, last) = (parse(&from)?, parse(&to)?);
    let view = features::open_view(data_root)?;
    let window = qrp_strategy::instrument_prices(&view, &instrument_id, first, last);
    let (code, name) = qrp_strategy::instrument_label(&view, &instrument_id, last);
    features::log("strategy_preview_instrument", started, "OK");
    Ok(Response::json(
        200,
        &json!({
            "preview_id": preview_id,
            "instrument_id": instrument_id,
            "code": code,
            "name": name,
            "period": {"from": from, "to": to},
            "decisions": decisions,
            "decisions_truncated": truncated,
            "fills": fills,
            "prices": window.prices,
            "splits": window.splits,
        }),
    ))
}

#[cfg(test)]
mod echo_tests {
    use super::*;

    /// A name draft says the daily bars' columns in words (旧番号 1433), other columns as they are.
    #[test]
    fn a_name_draft_says_the_prices_in_words() {
        assert_eq!(field_label("adj_close"), "調整後終値");
        assert_eq!(field_label("volume"), "出来高");
        assert_eq!(field_label("per"), "per");
    }

    /// A refusal of a variable's expression is placed at the variable's statement, not at
    /// the top of the script: a window that is not a whole number (as a value written back
    /// into a parameter the window reads).
    /// The statements of the stop moved while a position is held are checked as the trial
    /// checks its keys: with the stop they move, they are taken; without it, refused.
    #[test]
    fn an_fx_script_with_a_carried_row_is_checked_as_its_trial() {
        let head = "market(fx, frame = m15)\n$step: 0.01\n";
        let keys = fx_checked(&format!(
            "{head}@comment \"続いた本数\"\ncarry n = if(m.close > m.open + $step, prev.n + 1, 0) from 0\nentry(n >= 3)\nmax_bars(4)"
        ))
        .unwrap();
        assert_eq!(
            keys["let"]["n"],
            "carry if(m.close > m.open + 0.01, prev.n + 1, 0) from 0"
        );
        // What a row cannot say is refused at the row's line.
        let script = format!(
            "{head}carry n = rolling_mean(prev.n, 3) + 1 from 0\nentry(n >= 3)\nmax_bars(4)"
        );
        let found = fx_checked(&script).unwrap_err();
        assert_eq!(found.code, "DSL_CARRY_HISTORY");
        let line: String = script
            .chars()
            .skip(found.span.start)
            .take(found.span.end - found.span.start)
            .collect();
        assert_eq!(line, "carry n = rolling_mean(prev.n, 3) + 1 from 0");
        // The screen is told the row among the names, as a row.
        let script = qrp_strategy::fx_script::parse(&format!(
            "{head}up = m.close > m.open\n@comment \"続いた本数\"\ncarry n = if(up, prev.n + 1, 0) from 0\nentry(n >= 3)\nmax_bars(4)"
        ))
        .unwrap();
        assert_eq!(
            json!(fx_names(&script).1),
            json!([
                {"name": "up", "comment": null},
                {"name": "n", "comment": "続いた本数", "carry": true},
            ])
        );
    }

    #[test]
    fn an_fx_script_with_a_moving_stop_is_checked_as_its_trial() {
        let head = "market(fx, frame = m15)\nentry(m.close > lag(m.close, 1))\n";
        let keys = fx_checked(&format!(
            "{head}stop_loss(0.002)\nstop_trail(0.001)\nstop_breakeven(0.001)\nstop_step(0.0002)\nstop_loss_close(0.001)"
        ))
        .unwrap();
        assert_eq!(keys["long"]["stop_trail"], 0.001);
        for alone in [
            "stop_trail(0.001)\nmax_bars(3)",
            "stop_loss_close(0.001)\nmax_bars(3)",
        ] {
            let found = fx_checked(&format!("{head}{alone}")).unwrap_err();
            assert_eq!(found.code, "QQL_INVALID_QUERY", "{alone}");
            assert!(found.message.contains("stop_loss"), "{}", found.message);
        }
        let found = fx_checked(&format!("{head}stop_loss(0.002)\nstop_step(0.0002)")).unwrap_err();
        assert!(found.message.contains("stop_step"), "{}", found.message);
    }

    #[test]
    fn an_fx_script_with_entry_orders_and_intrabar_is_checked_as_its_trial() {
        let head = "market(fx, frame = m15)\nentry(m.close > lag(m.close, 1))\nstop_loss(0.002)\n";
        let keys = fx_checked(&format!(
            "{head}entry_stop(rolling_max(m.high, 5), bars = 3)\nintrabar()"
        ))
        .unwrap();
        assert_eq!(keys["intrabar"], true);
        assert_eq!(keys["long"]["entry_stop"]["bars"], 3);
        let keys = fx_checked(&format!("{head}entry_limit(0.0005, from = mid, bars = 2)")).unwrap();
        assert_eq!(keys["long"]["entry_limit"]["from"], "mid");
        // What the trial refuses is refused: the two orders together, an intrabar of the
        // minute frame.
        let found = fx_checked(&format!("{head}entry_stop(1.2)\nentry_limit(0.0005)")).unwrap_err();
        assert!(found.message.contains("entry_stop"), "{}", found.message);
        let found =
            fx_checked("market(fx, frame = m1)\nentry(m.close > m.open)\nmax_bars(3)\nintrabar()")
                .unwrap_err();
        assert!(found.message.contains("intrabar"), "{}", found.message);
    }

    #[test]
    fn a_refusal_of_an_fx_variable_is_placed_at_its_statement() {
        let script = "# 例\nmarket(fx, frame = h4)\n$bars: 4.5\n@comment \"上げ幅\"\ngain = max(m.close - lag(m.close, 1), 0)\n  mean = wilder_mean(gain, $bars, start=first)\nentry(mean > 0)\nexit(mean < 0)\n";
        let found = fx_checked(script).unwrap_err();
        assert_eq!(found.code, "DSL_INVALID_WINDOW");
        assert!(found.message.starts_with("let `mean`"), "{}", found.message);
        let written: String = script
            .chars()
            .skip(found.span.start)
            .take(found.span.end - found.span.start)
            .collect();
        assert_eq!(written, "mean = wilder_mean(gain, $bars, start=first)");
        // A name the script does not write, and a message that names no variable: the top.
        assert_eq!(
            let_place(script, "let `other`: x"),
            qrp_dsl::Span::new(0, 0)
        );
        assert_eq!(let_place(script, "long.entry: x"), qrp_dsl::Span::new(0, 0));
        // `gain == …` is not the statement of `gain`.
        assert_eq!(
            let_place("a = 1\ngain == 2\n", "let `gain`: x"),
            qrp_dsl::Span::new(0, 0)
        );
    }

    /// The conditions echoed in `complete` name where a margin account's terms were taken
    /// from and the day of those rules (quantity-engine.md §4.1c); an account whose terms
    /// are all the request's own names neither.
    #[test]
    fn the_echo_names_where_the_account_terms_were_taken_from() {
        let root = tempfile::tempdir().unwrap();
        let body = |account: Value| {
            json!({"from": "2024-01-04", "to": "2024-12-30", "initial_cash": "3000000",
                "provider": "KABU_SOR", "slippage_bps": 0.0, "minimum_purchasable_lots": 1,
                "target_gross_budget_jpy": 1_000_000, "budget_follows_cash": false, "max_positions": null,
                "account_spec": account})
        };
        let echoed = |account: Value| {
            let body = body(account);
            let request = preview_conditions(root.path(), &body)
                .unwrap_or_else(|r| panic!("{}", String::from_utf8_lossy(&r.body)));
            echo(&request, &[], &taken(&body).ok().unwrap())["account_spec"].clone()
        };
        let declared = echoed(json!({"margin": true, "max_leverage": 2.0}));
        assert_eq!(declared["kind"], "margin");
        assert_eq!(declared["interest_rate"], 0.028);
        assert_eq!(declared["max_leverage"], 2.0);
        assert_eq!(declared["from"], "KABU_SOR");
        assert_eq!(declared["as_of"], "2026-12-13");
        let written = echoed(json!({"kind": "margin", "interest_rate": 0.03}));
        assert_eq!(written["interest_rate"], 0.03);
        assert_eq!(
            (&written["from"], &written["as_of"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(echoed(Value::Null), Value::Null);
    }
}
