//! The 分析指標 screen's HTTP API (docs/spec/runtime.md §1.2, feature.md): saved
//! definitions, the editor's analysis and Help, and Feature Preview. Previews run as jobs of
//! the Service's scheduler (runtime.md §3): one heavy job runs at a time, so the Service's
//! peak RSS stays bounded.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use qrp_data::peak_rss::peak_rss_bytes;
use qrp_data::schedule::{Priority, Scheduler, Ticket, Weight};
use qrp_data::{DataPlane, Date, View};
use qrp_dsl::expand::{FeatureLookup, Lookup};
use qrp_dsl::{ParamValue, Program, Settings};
use qrp_feature::{
    FeatureStore, NewVersion, PreviewError, PreviewRequest, StoreError, Target, Version,
};
use qrp_strategy::providers::Provider;
use serde_json::{Value, json};

use crate::clock;
use crate::error::Error;
use crate::http::Response;
use crate::setup;

type Answer = Result<Response, Response>;

/// The Service's compute work (runtime.md §3): Feature and Strategy Previews, sweeps, the
/// derived store's daily build and today's judgement run as jobs of one scheduler, by
/// priority, within the parallel limit and with one heavy job running at a time.
pub struct Previews {
    pub(crate) scheduler: Arc<Scheduler>,
}

impl Previews {
    pub fn new(scheduler: Arc<Scheduler>) -> Previews {
        Previews { scheduler }
    }

    /// Runs `f` on this thread as a job of `priority` once its turn comes (none of the
    /// Service's jobs is cancelled before it starts).
    pub(crate) fn run<R>(
        &self,
        priority: Priority,
        weight: Weight,
        f: impl FnOnce(&Ticket) -> R,
    ) -> R {
        self.scheduler
            .submit(priority, weight)
            .run(f)
            .expect("the Service does not cancel a job before it starts")
    }

    /// [`run`](Self::run) for a read whose answer is for a peer that may give it up while it waits (a screen that moved on and
    /// aborted the request): when the turn comes and the peer has gone, `f` is not run and nothing is opened or read (499
    /// `REQUEST_CANCELLED`, which no one reads). A request that is not for a peer on a socket (a call from within the
    /// Service) is never cancelled.
    pub(crate) fn run_read<T>(
        &self,
        priority: Priority,
        weight: Weight,
        f: impl FnOnce(&Ticket) -> Result<T, Response>,
    ) -> Result<T, Response> {
        self.run(priority, weight, |ticket| {
            if crate::http::peer_gone() {
                return Err(Response::error(
                    499,
                    "REQUEST_CANCELLED",
                    "要求した側が待たずに切ったので、読みません",
                ));
            }
            f(ticket)
        })
    }
}

pub fn route(
    data_root: &Path,
    previews: &Previews,
    method: &str,
    segments: &[&str],
    query: &str,
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        ("GET", []) => list(data_root),
        ("POST", []) => save(data_root, body),
        ("GET", ["help"]) => help(data_root, query),
        ("POST", ["analyze"]) => analyze(data_root, body),
        ("GET", ["context"]) => context(data_root),
        ("POST", ["preview"]) => run_preview(data_root, previews, body),
        ("POST", ["preview", "evidence"]) => run_evidence(data_root, previews, body),
        ("POST", [id, "versions", version, "hide"]) => hide(data_root, id, version),
        _ => return None,
    })
}

fn store(data_root: &Path) -> FeatureStore {
    FeatureStore::new(data_root)
}

fn store_error(error: StoreError) -> Response {
    match error {
        StoreError::NotFound => {
            Response::error(404, "FEATURE_NOT_FOUND", "指定した分析指標の版はありません")
        }
        other => internal(Error::Op(other.to_string())),
    }
}

pub(crate) fn internal(error: Error) -> Response {
    eprintln!("qrp service: {error}");
    Response::error(500, "INTERNAL", "the Service failed; see logs/service.log")
}

fn bad(code: &str, message: &str) -> Response {
    Response::error(400, code, message)
}

/// The reference of a Strategy script (strategy.md §2.2): the calls and their named
/// arguments, the other lines, the terms of `universe(…)` and the hindsight functions of
/// `chart(…)`, from the tables beside the script's reader. One shape for the editor's Help,
/// the handbook (`quantsdig handbook-data`) and the tools (`strategy_check` with `help`).
pub fn script_help() -> Value {
    use qrp_strategy::script_reference::{
        HINDSIGHT_NOTE, LINE_HELP, UNIVERSE_TERM_HELP, hindsight_help,
    };
    json!({
        "statements": qrp_strategy::script::CALL_HELP
            .iter()
            .map(|call| json!({
                "name": call.name,
                "detail": call.detail,
                "args": call.args.iter().map(|(name, detail)| json!({"name": name, "detail": detail})).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "lines": LINE_HELP
            .iter()
            .map(|line| json!({
                "name": line.name, "form": line.form, "detail": line.detail, "example": line.example,
            }))
            .collect::<Vec<_>>(),
        "universe_terms": UNIVERSE_TERM_HELP
            .iter()
            .map(|term| json!({
                "name": term.name, "form": term.form, "detail": term.detail, "example": term.example,
            }))
            .collect::<Vec<_>>(),
        "hindsight": {
            "note": HINDSIGHT_NOTE,
            "functions": hindsight_help()
                .iter()
                .map(|h| json!({
                    "name": h.kind.name(),
                    "form": format!("{}(式, k)", h.kind.name()),
                    "detail": h.detail,
                }))
                .collect::<Vec<_>>(),
        },
    })
}

/// `GET /api/features/help`: the editor's Help (functions and data) and the saved Features
/// a formula can call (docs/spec/dsl.md §9). `?lang=en` gives the texts of the Help in
/// English (functions, keywords, interfaces and fields, the fixed fields of `position`,
/// operators and reasons; 旧Issue 2242); without it, or with `lang=ja`, they are the Japanese
/// ones as they were. The script reference (`script`) and the Features' own texts are not
/// translated. Any other `lang` is refused.
fn help(data_root: &Path, query: &str) -> Answer {
    let lang = match query
        .split('&')
        .filter_map(|part| part.split_once('='))
        .find(|(key, _)| *key == "lang")
        .map(|(_, value)| value)
    {
        None => qrp_feature::Lang::Ja,
        Some(value) => qrp_feature::Lang::parse(value).ok_or_else(|| {
            Response::error(
                400,
                "INVALID_LANG",
                "lang は ja か en です / lang is `ja` or `en`",
            )
        })?,
    };
    let mut help = json!(qrp_feature::help_in(lang));
    help["features"] = json!(callable(data_root)?);
    help["script"] = script_help();
    Ok(Response::json(200, &help))
}

/// Whether a Feature name can be written as a call (a plain identifier).
fn is_call_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The Features a call can name: each one's latest shown version, when its name is a plain
/// identifier that only it has (the others cannot be called by name), with the inputs and
/// parameters a call binds.
fn callable(data_root: &Path) -> Result<Vec<Value>, Response> {
    let library = library(data_root)?;
    let mut found = Vec::new();
    for feature in store(data_root).list().map_err(store_error)? {
        let Some(latest) = feature.versions.iter().rev().find(|v| !v.hidden) else {
            continue;
        };
        if !is_call_name(&latest.name) {
            continue;
        }
        let Lookup::Found(source) = library.find(&latest.name, None) else {
            continue;
        };
        if source.feature_id != latest.feature_id || source.version != latest.version {
            continue;
        }
        let analysis = qrp_feature::analyze(&latest.source, &library);
        if !analysis.diagnostics.is_empty() {
            continue;
        }
        found.push(json!({
            "name": latest.name,
            "feature_id": latest.feature_id,
            "version": latest.version,
            "description": latest.description,
            "inputs": analysis.inputs,
            "parameters": analysis.parameters,
            "output": analysis.output,
        }));
    }
    Ok(found)
}

/// `GET /api/features`: every Feature with every version, hidden ones flagged.
fn list(data_root: &Path) -> Answer {
    let features = store(data_root).list().map_err(store_error)?;
    Ok(Response::json(200, &json!({ "features": features })))
}

/// `POST /api/features` `{"feature_id"?, "name", "description", "purpose", "source",
/// "human_confirmed": true}`: appends a version (a new Feature without `feature_id`).
pub(crate) fn save(data_root: &Path, body: &Value) -> Answer {
    if body["human_confirmed"] != Value::Bool(true) {
        return Err(bad(
            "HUMAN_CONFIRMATION_REQUIRED",
            "human_confirmed: true が必要です",
        ));
    }
    write(data_root, body)
}

/// Saves the Features a distribution carries (`<dist>/samples/features/*.json`, runtime.md
/// §1.5) into `data_root`, in the order of the file names, as the desktop app does on a new
/// machine; a public demo (`serve-demo`) has no app to do it. A file that cannot be read or is
/// refused is reported on the log and skipped. Returns how many were saved (0 when the store has
/// as many Features as there are files already).
pub fn place_samples(data_root: &Path, dist: &Path) -> usize {
    let dir = dist.join("samples/features");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    // A home that kept them (a restart) has them: not saved again, nor reported refused.
    // One a start stopped in the middle of saving is saved on, the saved ones refused.
    if store(data_root)
        .list()
        .is_ok_and(|saved| saved.len() >= files.len())
    {
        return 0;
    }
    let mut saved = 0;
    for file in files {
        let body = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let Some(mut body) = body else {
            eprintln!("qrp service: sample feature unreadable: {}", file.display());
            continue;
        };
        body["human_confirmed"] = Value::Bool(true);
        match save(data_root, &body) {
            Ok(_) => saved += 1,
            Err(refused) => eprintln!(
                "qrp service: sample feature refused: {}: {}",
                file.display(),
                String::from_utf8_lossy(&refused.body)
            ),
        }
    }
    saved
}

/// The checks of a save, and the save.
fn write(data_root: &Path, body: &Value) -> Answer {
    let text = |name: &str| body[name].as_str().unwrap_or_default().trim();
    let (name, description, purpose) = (text("name"), text("description"), text("purpose"));
    let source = body["source"].as_str().unwrap_or_default();
    if name.is_empty() {
        return Err(bad("INVALID_FEATURE", "名前を入力してください"));
    }
    let library = library(data_root)?;
    let analysis = qrp_feature::analyze(source, &library);
    if let Some(first) = analysis
        .diagnostics
        .first()
        .or(analysis.save_diagnostics.first())
    {
        return Err(bad(first.code, &first.message));
    }
    let feature_id = match &body["feature_id"] {
        Value::Null => None,
        Value::String(id) => Some(id.as_str()),
        _ => return Err(bad("INVALID_FEATURE", "feature_id は文字列です")),
    };
    // A name that can be written as a call (docs/spec/dsl.md §9) names one Feature only, and
    // is not a built-in function's.
    if is_call_name(name) {
        if qrp_dsl::Function::from_name(name).is_some() {
            return Err(bad(
                "FEATURE_NAME_TAKEN",
                "この名前は組込み関数の名前です。式から呼べなくなるため、別の名前にしてください",
            ));
        }
        if library.name_taken_by(name, feature_id).is_some() {
            return Err(bad(
                "FEATURE_NAME_TAKEN",
                "この名前は別の分析指標が使っています。式から呼べなくなるため、別の名前にしてください",
            ));
        }
    }
    let saved = store(data_root)
        .save(
            feature_id,
            &NewVersion {
                name,
                description,
                purpose,
                source,
                digest: analysis.digest.as_deref().unwrap_or_default(),
                saved_at: &clock::now_utc(),
            },
        )
        .map_err(store_error)?;
    Ok(Response::json(
        200,
        &json!({"feature_id": saved.feature_id, "version": saved.version}),
    ))
}

/// `POST /api/features/{id}/versions/{version}/hide` `{}`: hides one version (not a deletion).
fn hide(data_root: &Path, id: &str, version: &str) -> Answer {
    let version: u32 = version
        .parse()
        .map_err(|_| store_error(StoreError::NotFound))?;
    let hidden = store(data_root).hide(id, version).map_err(store_error)?;
    Ok(Response::json(
        200,
        &json!({"feature_id": hidden.feature_id, "version": hidden.version, "hidden": true}),
    ))
}

/// `POST /api/features/analyze` `{"source"}`.
fn analyze(data_root: &Path, body: &Value) -> Answer {
    let source = body["source"]
        .as_str()
        .ok_or_else(|| bad("INVALID_SOURCE", "source は文字列です"))?;
    let library = library(data_root)?;
    Ok(Response::json(
        200,
        &json!(qrp_feature::analyze(source, &library)),
    ))
}

/// The saved Features, which Feature calls are expanded against.
fn library(data_root: &Path) -> Result<qrp_feature::Library, Response> {
    qrp_feature::Library::load(data_root).map_err(store_error)
}

/// The Data Plane's view could not be opened. A view of an older format is the person's to
/// act on, not a failure of the Service: 409 `DATA_PLANE_FORMAT_OUTDATED` with the way out.
/// So is a sealed Data Plane without its key: 409 `DATA_KEY_MISSING`.
/// Anything else is the Service's (500, logged).
pub(crate) fn data_plane_error(error: qrp_data::Error) -> Response {
    if matches!(error, qrp_data::Error::Outdated) {
        return Response::error(409, "DATA_PLANE_FORMAT_OUTDATED", OUTDATED_MESSAGE);
    }
    if key_missing(&error) {
        return Response::error(409, "DATA_KEY_MISSING", KEY_MISSING_MESSAGE);
    }
    internal(Error::Op(format!("open the Data Plane: {error}")))
}

/// Whether the Data Plane's sealed files cannot be opened here: its key is not in this
/// machine's key store, or is not the one they were sealed with.
pub(crate) fn key_missing(error: &qrp_data::Error) -> bool {
    matches!(
        error,
        qrp_data::Error::KeyMissing | qrp_data::Error::KeyMismatch
    )
}

pub(crate) const KEY_MISSING_MESSAGE: &str = "このデータは暗号化されていて、開くための鍵がこの機械(このユーザー)にありません。別の機械やユーザーからコピーしたデータは読めません。データ設定画面(/setup)で実データを取り直してください";

pub(crate) const OUTDATED_MESSAGE: &str = "Data Planeが前の版の形式で、この版では読めません。データ設定画面(/setup)で実データを取り直してください。移せる形式なら `quantsdig upgrade-data-plane` でも移せます";

pub(crate) fn open_view(data_root: &Path) -> Result<View, Response> {
    DataPlane::new(&crate::demo::read_root(data_root))
        .open_view()
        .map_err(data_plane_error)
}

pub(crate) fn settings(data_root: &Path) -> Result<Option<Settings>, Response> {
    Ok(setup::settings(data_root)
        .map_err(internal)?
        .map(|s| Settings {
            target_gross_budget_jpy: s.target_gross_budget_jpy,
            minimum_purchasable_lots: s.minimum_purchasable_lots,
        }))
}

/// The Settings the runs (Preview, Paper, QQL) qualify the candidates under: the saved
/// ones, with the budget following the Strategy's cash when the saved Settings say so.
pub(crate) fn run_settings(data_root: &Path) -> Result<Option<Settings>, Response> {
    Ok(setup::settings(data_root).map_err(internal)?.map(|s| {
        Settings {
            target_gross_budget_jpy: s.target_gross_budget_jpy,
            minimum_purchasable_lots: s.minimum_purchasable_lots,
        }
        .following_cash(s.budget_follows_cash)
    }))
}

/// What a run's request body says about what it may buy: `target_gross_budget_jpy` (a whole
/// number of at least 1), `minimum_purchasable_lots` (the same), `budget_follows_cash` (a
/// boolean) and `max_positions` (a whole number of at least 1, or `null` for no limit; the key
/// itself may not be left out). They are conditions of the run and decide its result, so the request names all
/// three and the Service reads none of them from the saved Settings, whose values are only the
/// first ones the screen shows in its fields (docs/spec/qql.md, the line between a query's
/// conditions and its id).
pub(crate) struct RunConditions {
    /// The fixed budget and lots the record keeps.
    pub saved: Settings,
    /// The Settings the run qualifies under (the budget following the cash when it says so).
    pub run: Settings,
    pub budget_follows_cash: bool,
    /// The most instruments the run holds at once; none for no limit.
    pub max_positions: Option<u32>,
    /// The most a new BUY spends on one instrument, in yen (quantity-engine.md §4.8b); none for
    /// no such bound. The key may be left out.
    pub position_budget: Option<u64>,
}

/// The run's conditions of a request body. 400 `RUN_CONDITIONS_REQUIRED` naming what the body
/// leaves out, with the saved Settings' values to copy; `invalid` is the code of a bad value.
pub(crate) fn run_conditions(
    data_root: &Path,
    body: &Value,
    invalid: &str,
) -> Result<RunConditions, Response> {
    const NAMES: [&str; 3] = [
        "target_gross_budget_jpy",
        "minimum_purchasable_lots",
        "budget_follows_cash",
    ];
    let mut missing: Vec<&str> = NAMES
        .iter()
        .copied()
        .filter(|name| body[*name].is_null())
        .collect();
    // A null `max_positions` is an answer (no limit); only a key that is not there is missing.
    if body.get("max_positions").is_none() {
        missing.push("max_positions");
    }
    if !missing.is_empty() {
        let offered = match setup::settings(data_root).map_err(internal)? {
            Some(s) => format!(
                "いまのデータ設定は予算 {} 円・最低単元数 {}・予算を現金に追従させる: {} です（画面の入力欄の初めの値にするだけの値で、省略時には使われません）",
                s.target_gross_budget_jpy, s.minimum_purchasable_lots, s.budget_follows_cash
            ),
            None => "データ設定はまだ保存されていません".to_owned(),
        };
        return Err(Response::error(
            400,
            "RUN_CONDITIONS_REQUIRED",
            &format!(
                "買付対象の条件は省略できません。要求に {} を書いてください（max_positions は保有銘柄数の上限で、上限なしは null）。{offered}",
                missing.join("・")
            ),
        ));
    }
    let whole = |name: &str, label: &str| {
        body[name].as_u64().filter(|n| *n >= 1).ok_or_else(|| {
            Response::error(
                400,
                invalid,
                &format!("{label}（{name}）は1以上の整数にしてください"),
            )
        })
    };
    let budget = whole("target_gross_budget_jpy", "予算")?;
    let lots = whole("minimum_purchasable_lots", "最低単元数")?;
    let Some(budget_follows_cash) = body["budget_follows_cash"].as_bool() else {
        return Err(Response::error(
            400,
            invalid,
            "budget_follows_cash は真偽値です",
        ));
    };
    let max_positions = max_positions(body, invalid)?;
    let position_budget = position_budget(body, invalid)?;
    let fixed = Settings {
        target_gross_budget_jpy: budget,
        minimum_purchasable_lots: lots,
    };
    Ok(RunConditions {
        saved: fixed,
        run: fixed.following_cash(budget_follows_cash),
        budget_follows_cash,
        max_positions,
        position_budget,
    })
}

/// The run's `position_budget` of a request body: a whole number of yen, at least 1, or absent
/// or `null` for none (quantity-engine.md §4.8b).
pub(crate) fn position_budget(body: &Value, invalid: &str) -> Result<Option<u64>, Response> {
    match body.get("position_budget") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().filter(|n| *n >= 1).map(Some).ok_or_else(|| {
            Response::error(
                400,
                invalid,
                "1銘柄あたりの予算（position_budget）は1円以上の整数にしてください",
            )
        }),
        Some(_) => Err(Response::error(
            400,
            invalid,
            "1銘柄あたりの予算（position_budget）は1円以上の整数にしてください",
        )),
    }
}

/// The run's `max_positions` of a request body: a whole number of at least 1, or `null` for no
/// limit. The key itself is required (400 `RUN_CONDITIONS_REQUIRED`): it decides the result.
pub(crate) fn max_positions(body: &Value, invalid: &str) -> Result<Option<u32>, Response> {
    let Some(value) = body.get("max_positions") else {
        return Err(Response::error(
            400,
            "RUN_CONDITIONS_REQUIRED",
            "保有銘柄数の上限は省略できません。要求に max_positions を書いてください（1以上の整数、上限なしは null）",
        ));
    };
    let refused = || {
        Response::error(
            400,
            invalid,
            "保有銘柄数の上限（max_positions）は1以上の整数か null（上限なし）にしてください",
        )
    };
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => n
            .as_u64()
            .filter(|n| *n >= 1)
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(refused),
        _ => Err(refused()),
    }
}

/// Whether the saved Settings make the budget follow the Strategy's cash.
pub(crate) fn budget_follows_cash(data_root: &Path) -> Result<bool, Response> {
    Ok(setup::settings(data_root)
        .map_err(internal)?
        .is_some_and(|s| s.budget_follows_cash))
}

/// Whether the trial calculations withhold the tax (docs/spec/costs.md): the saved
/// Settings' choice, on before the first save.
pub(crate) fn withholding_tax(data_root: &Path) -> Result<bool, Response> {
    Ok(setup::settings(data_root)
        .map_err(internal)?
        .is_none_or(|s| s.withholding_tax))
}

/// The `provider` of a request (docs/spec/costs.md §3): `RATE` when absent.
pub(crate) fn provider(body: &Value) -> Result<Provider, Response> {
    match &body["provider"] {
        Value::Null => Ok(Provider::Rate),
        Value::String(id) => Provider::from_id(id).ok_or_else(|| {
            bad(
                "INVALID_PROVIDER",
                "provider は RATE・TACHIBANA・IB_FIXED・MOOMOO・KABU_SOR・KABU_NO_SOR のどれかです",
            )
        }),
        _ => Err(bad("INVALID_PROVIDER", "provider は文字列で指定します")),
    }
}

/// `GET /api/features/context`: the sessions, targets and the initial instrument.
fn context(data_root: &Path) -> Answer {
    let view = open_view(data_root)?;
    let settings = settings(data_root)?;
    let withholding_tax = withholding_tax(data_root)?;
    let budget_follows_cash = budget_follows_cash(data_root)?;
    let context = qrp_feature::context(&view);
    Ok(Response::json(
        200,
        &json!({"context": context, "demo": crate::demo::active(data_root), "showcase": qrp_data::showcase::is_showcase(data_root), "settings": settings.map(|s| json!({
            "target_gross_budget_jpy": s.target_gross_budget_jpy,
            "minimum_purchasable_lots": s.minimum_purchasable_lots,
            "withholding_tax": withholding_tax,
            "budget_follows_cash": budget_follows_cash,
        }))}),
    ))
}

fn preview_error(error: PreviewError) -> Response {
    let status = match error.code {
        "FEATURE_DEFINITION_INVALID" => 409,
        _ => 400,
    };
    Response::error(status, error.code, &error.message)
}

/// The source of a Preview request: the entered `source`, or a saved `feature_id` /
/// `version`. Returns the checked program and the saved version when there is one.
/// The explicit `parameters` mapping of a Preview request (absent or null is empty).
/// Values keep their JSON type: an integer is `Int`, any other number `Number`.
pub(crate) fn parameter_values(body: &Value) -> Result<Vec<(String, ParamValue)>, Response> {
    let mut values = Vec::new();
    if let Some(parameters) = body.get("parameters").filter(|p| !p.is_null()) {
        let map = parameters
            .as_object()
            .ok_or_else(|| bad("INVALID_PARAMETERS", "parameters はobjectです"))?;
        for (name, value) in map {
            let value = match value {
                Value::Bool(b) => ParamValue::Bool(*b),
                Value::Number(n) => match n.as_i64() {
                    Some(i) => ParamValue::Int(i),
                    None => ParamValue::Number(n.as_f64().unwrap_or(f64::NAN)),
                },
                _ => {
                    return Err(bad(
                        "INVALID_PARAMETERS",
                        &format!("`${name}` の値は数値または真偽値です"),
                    ));
                }
            };
            values.push((name.clone(), value));
        }
    }
    Ok(values)
}

fn program(data_root: &Path, body: &Value) -> Result<(Program, Option<Version>), Response> {
    let values = parameter_values(body)?;
    let library = library(data_root)?;
    match (&body["source"], &body["feature_id"]) {
        (Value::String(source), Value::Null) => qrp_feature::compile(source, &values, &library)
            .map(|c| (c.program, None))
            .map_err(preview_error),
        (Value::Null, Value::String(id)) => {
            let version = body["version"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| store_error(StoreError::NotFound))?;
            let saved = store(data_root).get(id, version).map_err(store_error)?;
            let program = qrp_feature::compile_saved(&saved, &values, &library)
                .map_err(preview_error)?
                .program;
            Ok((program, Some(saved)))
        }
        _ => Err(bad(
            "INVALID_PREVIEW",
            "source または feature_id と version のどちらか一方を指定します",
        )),
    }
}

fn target(body: &Value) -> Result<Target, Response> {
    let target = &body["target"];
    let id = target["id"].as_str().filter(|s| !s.is_empty());
    match (target["kind"].as_str(), id) {
        (Some("instrument"), Some(id)) => Ok(Target::Instrument(id.to_owned())),
        (Some("group"), Some(key)) => Ok(Target::Group(key.to_owned())),
        (Some("market"), _) => Ok(Target::Market),
        _ => Err(bad(
            "INVALID_TARGET",
            "表示する対象（銘柄、業種キー、または市場）を指定します",
        )),
    }
}

pub(crate) fn day(body: &Value, name: &str) -> Result<Date, Response> {
    body[name]
        .as_str()
        .and_then(Date::parse)
        .ok_or_else(|| bad("INVALID_RANGE", &format!("{name} はYYYY-MM-DDで指定します")))
}

/// One line of the Service log per Preview: what ran, how long, and the peak RSS so far.
pub(crate) fn log(kind: &str, started: Instant, outcome: &str) {
    let line = json!({
        "event": kind,
        "outcome": outcome,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "peak_rss_bytes": peak_rss_bytes().ok(),
    });
    eprintln!("{line}");
}

/// [`log`] for a job of the scheduler, with its priority, how long it waited to start
/// (`queued_ms`), how long it was paused for higher priorities (`paused_ms`) and how many times
/// (`pauses`, its lanes included).
pub(crate) fn log_job(kind: &str, started: Instant, outcome: &str, job: &Ticket) {
    log_job_with(kind, started, outcome, job, json!({}));
}

/// [`log_job`] with the job's own facts beside it (the keys of `detail`, an object, are added
/// to the line). For the currency views these are counts and times only, never a price.
pub(crate) fn log_job_with(
    kind: &str,
    started: Instant,
    outcome: &str,
    job: &Ticket,
    detail: Value,
) {
    eprintln!("{}", job_line(kind, started, outcome, job, detail));
}

/// The line [`log_job_with`] writes.
pub(crate) fn job_line(
    kind: &str,
    started: Instant,
    outcome: &str,
    job: &Ticket,
    detail: Value,
) -> Value {
    let mut line = json!({
        "event": kind,
        "outcome": outcome,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "priority": job.priority().code(),
        "queued_ms": job.queued().as_millis() as u64,
        "paused_ms": job.paused().as_millis() as u64,
        "pauses": job.pauses(),
        "peak_rss_bytes": peak_rss_bytes().ok(),
    });
    if let Some(held) = job.held() {
        line["held"] = json!({"heavy": held.heavy, "lanes": held.lanes, "light": held.light,
            "ahead": held.ahead});
    }
    if let (Some(fields), Value::Object(detail)) = (line.as_object_mut(), detail) {
        fields.extend(detail);
    }
    line
}

/// `POST /api/features/preview` `{"source" | "feature_id"+"version", "parameters", "from",
/// "to", "target": {"kind": "instrument"|"group"|"market", "id"}}`.
fn run_preview(data_root: &Path, previews: &Previews, body: &Value) -> Answer {
    let started = Instant::now();
    let (program, saved) = program(data_root, body)?;
    let request = PreviewRequest {
        from: day(body, "from")?,
        to: day(body, "to")?,
        target: target(body)?,
    };
    // The view is opened in the job's turn, not before it (see `Previews::run`): a request that waits holds no view.
    let result = previews.run(
        Priority::Interactive,
        Weight::Heavy,
        |job| -> Result<_, Response> {
            let view = open_view(data_root)?;
            let result = qrp_feature::preview(&view, &program, &request);
            log_job(
                "feature_preview",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
            );
            Ok(result)
        },
    )?;
    let preview = result.map_err(preview_error)?;
    Ok(Response::json(
        200,
        &json!({
            "output": qrp_feature::output(&program),
            "points": preview.points,
            "source_close": preview.source_close,
            "range_hint": preview.range_hint,
            "saved": saved.map(|s| json!({"feature_id": s.feature_id, "version": s.version, "digest": s.digest})),
        }),
    ))
}

/// `POST /api/features/preview/evidence`: the Preview request and `"day"`.
fn run_evidence(data_root: &Path, previews: &Previews, body: &Value) -> Answer {
    let started = Instant::now();
    let (program, _) = program(data_root, body)?;
    let target = target(body)?;
    let day = day(body, "day")?;
    let result = previews.run(
        Priority::Interactive,
        Weight::Heavy,
        |job| -> Result<_, Response> {
            let view = open_view(data_root)?;
            let result = qrp_feature::evidence(&view, &program, &target, day);
            log_job(
                "feature_preview_evidence",
                started,
                result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                job,
            );
            Ok(result)
        },
    )?;
    Ok(Response::json(200, &json!(result.map_err(preview_error)?)))
}

#[cfg(test)]
mod sample_tests {
    use super::*;

    /// The Features a distribution carries (`samples/features/`, runtime.md §1.5): on a new
    /// machine every one is saved, in the order of the file names, by the door the desktop
    /// app posts them to. Each file is the request's body, and nothing but a definition.
    /// A public demo has no app to save the samples: the Service does, by the same door.
    #[test]
    fn the_samples_of_a_dist_are_placed_by_the_service_for_a_public_demo() {
        let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        let dist = tempfile::tempdir().unwrap();
        assert_eq!(
            place_samples(dist.path(), dist.path()),
            0,
            "no samples: none"
        );
        let into = dist.path().join("samples/features");
        std::fs::create_dir_all(&into).unwrap();
        let mut files = 0;
        for entry in std::fs::read_dir(samples.join("features")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                std::fs::copy(&path, into.join(path.file_name().unwrap())).unwrap();
                files += 1;
            }
        }
        // A file that is not JSON is skipped and the rest are saved.
        std::fs::write(into.join("999-broken.json"), "{").unwrap();
        let root = tempfile::tempdir().unwrap();
        assert_eq!(place_samples(root.path(), dist.path()), files);
        assert_eq!(store(root.path()).list().unwrap().len(), files);
        // A restart on the same home saves nothing more (and has nothing to refuse).
        assert_eq!(place_samples(root.path(), dist.path()), 0);
        assert_eq!(store(root.path()).list().unwrap().len(), files);
    }

    #[test]
    fn the_sample_features_are_all_saved_on_a_new_machine() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/features");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        assert!(!files.is_empty());
        let root = tempfile::tempdir().unwrap();
        let mut names = std::collections::BTreeSet::new();
        for file in &files {
            let mut body: Value =
                serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
            let keys: Vec<&str> = body
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                ["description", "name", "purpose", "source"],
                "{file:?}"
            );
            assert!(
                names.insert(body["name"].as_str().unwrap().to_owned()),
                "{file:?}: the name is another sample's"
            );
            body["human_confirmed"] = Value::Bool(true);
            let answer = save(root.path(), &body).unwrap_or_else(|refused| refused);
            assert_eq!(
                answer.status,
                200,
                "{file:?}: {}",
                String::from_utf8_lossy(&answer.body)
            );
        }
        let saved = store(root.path()).list().unwrap();
        assert_eq!(saved.len(), files.len());
        // No sample calls another by its name: a sample skipped because the person has a
        // Feature of that name (runtime.md §1.5) cannot change what another sample computes.
        for file in &files {
            let body: Value =
                serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
            let source = body["source"].as_str().unwrap();
            for name in names.iter().filter(|name| **name != body["name"]) {
                let called = source.match_indices(&format!("{name}(")).any(|(at, _)| {
                    !source[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
                });
                assert!(!called, "{file:?} calls the sample {name}");
            }
        }
    }
}

#[cfg(all(test, unix))]
mod peer_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    /// A screen that moved on aborts the read it asked for; the read that waited for its turn is then not made. Here: one room, taken;
    /// two reads wait on connections of their own, one whose peer closed and one whose peer is still there; the room is let go of.
    #[test]
    fn a_read_whose_peer_went_while_it_waited_is_not_made_and_one_whose_peer_waits_is() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let connect = || {
            let client = TcpStream::connect(address).unwrap();
            let (server, _) = listener.accept().unwrap();
            (client, server)
        };
        let previews = Arc::new(Previews::new(Scheduler::new(1)));
        // The room is taken until `release`.
        let (taken, taken_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let holder = {
            let previews = previews.clone();
            std::thread::spawn(move || {
                previews.run(Priority::Interactive, Weight::Light, |_| {
                    taken.send(()).unwrap();
                    release_rx.recv().unwrap();
                });
            })
        };
        taken_rx.recv().unwrap();
        let made = Arc::new(AtomicUsize::new(0));
        let waiting = |server: TcpStream| {
            let (previews, made) = (previews.clone(), made.clone());
            std::thread::spawn(move || {
                let _peer = crate::http::watch_peer(&server);
                previews
                    .run_read(Priority::Interactive, Weight::Light, |_| {
                        made.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .map_err(|r| r.status)
            })
        };
        let (gone_client, gone_server) = connect();
        let (here_client, here_server) = connect();
        let gone = waiting(gone_server);
        let here = waiting(here_server);
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(gone_client);
        std::thread::sleep(std::time::Duration::from_millis(200));
        release.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(gone.join().unwrap(), Err(499));
        assert_eq!(here.join().unwrap(), Ok(()));
        assert_eq!(
            made.load(Ordering::SeqCst),
            1,
            "only the read whose peer is there"
        );
        drop(here_client);
        // A read that is not for a socket (no peer watched) is always made.
        assert!(
            previews
                .run_read(Priority::Interactive, Weight::Light, |_| Ok(()))
                .is_ok()
        );
    }
}
